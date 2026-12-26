//! Hosts in a folder that several computers share (OneDrive, Syncthing, a network drive).
//! One encrypted `.vssh` file for each host; what happens is shown first, and where both
//! sides changed the person chooses.

use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const SECRET_ID: &str = "brossh-host-sync";
/// Files that somebody else put there are not read whole.
const FILE_LIMIT: u64 = 8 * 1024 * 1024;

/// Kept in the vault. The hashes cover passwords, so they are as secret as those.
#[derive(Default, Clone, Serialize, Deserialize)]
struct Remembered {
    folder: PathBuf,
    #[serde(with = "text")]
    password: Zeroizing<String>,
    /// What each host was after the last time, by name.
    hosts: BTreeMap<String, Known>,
}

/// `Zeroizing` itself cannot be written.
mod text {
    use serde::{Deserialize, Deserializer, Serializer};
    use zeroize::Zeroizing;

    pub fn serialize<S: Serializer>(text: &Zeroizing<String>, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(text) }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Zeroizing<String>, D::Error> { String::deserialize(d).map(Zeroizing::new) }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Known { file: String, here: String }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Difference { OnlyHere, OnlyThere, ChangedHere, ChangedThere, Both, DeletedHere, DeletedThere }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act { Upload, Download, DeleteHere, DeleteThere }

impl Difference {
    pub fn choices(self) -> &'static [Act] {
        match self {
            Self::OnlyHere | Self::ChangedHere => &[Act::Upload],
            Self::OnlyThere | Self::ChangedThere => &[Act::Download],
            Self::Both => &[Act::Upload, Act::Download],
            Self::DeletedHere => &[Act::DeleteThere, Act::Download],
            Self::DeletedThere => &[Act::DeleteHere, Act::Upload],
        }
    }

    /// Nothing is deleted or overwritten on a guess.
    pub fn usual(self) -> Option<Act> {
        match self {
            Self::Both | Self::DeletedHere | Self::DeletedThere => None,
            other => other.choices().first().copied(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostDifference {
    pub name: String,
    pub what: Difference,
    /// The file as it was when the list was made.
    file: Option<String>,
}

struct There { hash: String, print: Option<String> }

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn file_of(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{}.vssh", &hash(name.as_bytes())[..32]))
}

fn is_ours(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "vssh")
        && path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(FILE_LIMIT + 1).read_to_end(&mut bytes)).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > FILE_LIMIT { return Err(format!("{} is too large", path.display())); }
    Ok(bytes)
}

/// What belongs to one computer stays there.
fn keep_local(from: &vault_core::ProfilePreferences, to: &mut vault_core::ProfilePreferences) {
    to.follow = from.follow.clone();
    to.park.connect_on_startup = from.park.connect_on_startup;
    to.options.connect_interface = from.options.connect_interface.clone();
    let (own, sftp) = (&from.sftp, &mut to.sftp);
    sftp.local_directory = own.local_directory.clone();
    sftp.mountpoint = own.mountpoint.clone();
    (sftp.drive_mapping, sftp.assign_drive) = (own.drive_mapping, own.assign_drive);
    sftp.drive = own.drive.clone();
    sftp.unc_path = own.unc_path.clone();
    sftp.file_column_widths = own.file_column_widths;
}

/// The host without what differs from computer to computer.
fn common(mut p: PortableProfile) -> PortableProfile {
    p.origin.clear();
    p.profile.secret_id = None;
    keep_local(&Default::default(), &mut p.preferences);
    if let Some(key) = &mut p.client_key {
        key.name.clear();
        key.public_line = key.public_line.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    }
    p
}

fn print(p: &PortableProfile) -> Result<String, String> {
    let bytes = Zeroizing::new(serde_json::to_vec(&common(p.clone())).map_err(|e| e.to_string())?);
    Ok(hash(&bytes))
}

fn differences(here: &BTreeMap<String, String>, there: &BTreeMap<String, There>, known: &mut BTreeMap<String, Known>) -> Vec<HostDifference> {
    let names: std::collections::BTreeSet<_> = here.keys().chain(there.keys()).chain(known.keys()).cloned().collect();
    let mut out = Vec::new();
    for name in names {
        let (local, remote, old) = (here.get(&name), there.get(&name), known.get(&name));
        let what = match (local, remote, old) {
            (None, None, _) => { known.remove(&name); continue; }
            (Some(_), None, None) => Difference::OnlyHere,
            // Changed here after it was deleted there: that is worth keeping.
            (Some(local), None, Some(old)) => if *local == old.here { Difference::DeletedThere } else { Difference::OnlyHere },
            (None, Some(_), None) => Difference::OnlyThere,
            (None, Some(remote), Some(old)) => if remote.hash == old.file { Difference::DeletedHere } else { Difference::OnlyThere },
            (Some(local), Some(remote), old) => {
                if remote.print.as_ref() == Some(local) {
                    known.insert(name, Known { file: remote.hash.clone(), here: local.clone() });
                    continue;
                }
                match old {
                    None => Difference::Both,
                    Some(old) => match (*local != old.here, remote.hash != old.file) {
                        (false, false) => continue,
                        (true, false) => Difference::ChangedHere,
                        (false, true) => Difference::ChangedThere,
                        (true, true) => Difference::Both,
                    },
                }
            }
        };
        out.push(HostDifference { file: remote.map(|r| r.hash.clone()), name, what });
    }
    out
}

impl Core {
    fn remembered(&self) -> Result<Remembered, String> {
        self.with_vault(|v| match v.get_secret(SECRET_ID) {
            Ok(secret) => serde_json::from_slice(&secret.payload.0).map_err(|e| e.to_string()),
            Err(vault_core::Error::NotFound) => Ok(Remembered::default()),
            Err(e) => Err(vault_error(e)),
        })
    }

    fn remember(&self, r: &Remembered) -> Result<(), String> {
        let bytes = Zeroizing::new(serde_json::to_vec(r).map_err(|e| e.to_string())?);
        self.with_vault(|v| v.put_secret(SECRET_ID, "sync folder", &bytes).map_err(vault_error))
    }

    /// The shared folder, if one was set up.
    pub fn sync_folder(&self) -> Option<PathBuf> {
        self.remembered().ok().map(|r| r.folder).filter(|f| !f.as_os_str().is_empty())
    }

    pub fn forget_sync_folder(&self) -> Result<(), String> {
        self.with_vault(|v| v.delete_secret(SECRET_ID).map(|_| ()).map_err(vault_error))
    }

    /// Whether hosts are in the folder already, so that its password exists.
    pub fn sync_folder_is_used(folder: &Path) -> Result<bool, String> {
        Ok(std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?.flatten().any(|e| is_ours(&e.path())))
    }

    /// `password`: only when the folder is new for this computer. Reads and decrypts; blocks.
    pub fn compare_hosts(&self, folder: &Path, password: Option<Zeroizing<String>>) -> Result<Vec<HostDifference>, String> {
        if !folder.is_absolute() { return Err("Choose a folder first.".into()); }
        let mut memory = self.remembered()?;
        if memory.folder != folder { memory = Remembered { folder: folder.to_owned(), ..Default::default() }; }
        if let Some(password) = password { memory.password = password; }
        if memory.password.is_empty() { return Err("The password of the folder is needed.".into()); }
        let by_file: HashMap<PathBuf, String> = memory.hosts.keys().map(|name| (file_of(folder, name), name.clone())).collect();
        let mut there = BTreeMap::new();
        for entry in std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if !is_ours(&path) { continue; }
            let bytes = read_file(&path)?;
            let hash = hash(&bytes);
            // Not changed since the last time: opening each file again would take long.
            if let Some(name) = by_file.get(&path).filter(|name| memory.hosts[*name].file == hash) {
                there.insert(name.clone(), There { hash, print: None });
                continue;
            }
            let opened = ProfileFile::unseal(&bytes, &memory.password).map_err(|e| match e {
                vault_core::Error::Authentication => "The password does not fit the files in this folder.".to_owned(),
                e => format!("{}: {e}", path.display()),
            })?;
            let name = opened.profile.name.clone();
            if file_of(folder, &name) != path { return Err(format!("{} holds a host it does not belong to.", path.display())); }
            there.insert(name, There { hash, print: Some(print(&opened)?) });
        }
        // An empty folder is a new or missing one, not a wish to delete everything.
        if there.is_empty() { memory.hosts.clear(); }
        let mut here = BTreeMap::new();
        for profile in self.profiles()? {
            here.insert(profile.name.clone(), print(&self.portable_profile(&profile.name)?)?);
        }
        let out = differences(&here, &there, &mut memory.hosts);
        self.remember(&memory)?;
        Ok(out)
    }

    /// Do what was chosen. Every host stands for itself; the errors name theirs. Blocks.
    pub fn sync_hosts(&self, chosen: &[(HostDifference, Act)]) -> Result<(usize, Vec<String>), String> {
        let mut memory = self.remembered()?;
        let folder = memory.folder.clone();
        let (mut done, mut problems) = (0, Vec::new());
        for (difference, act) in chosen {
            let name = &difference.name;
            match self.sync_host(&folder, &memory.password, difference, *act) {
                Ok(Some(known)) => { memory.hosts.insert(name.clone(), known); done += 1; }
                Ok(None) => { memory.hosts.remove(name); done += 1; }
                Err(e) => problems.push(format!("{name}: {e}")),
            }
        }
        self.remember(&memory)?;
        self.notify(UiEvent::Changed);
        Ok((done, problems))
    }

    fn sync_host(&self, folder: &Path, password: &str, difference: &HostDifference, act: Act) -> Result<Option<Known>, String> {
        let path = file_of(folder, &difference.name);
        let bytes = if path.exists() { Some(read_file(&path)?) } else { None };
        if bytes.as_deref().map(hash) != difference.file {
            return Err("the folder has changed in the meantime; compare again".into());
        }
        match act {
            Act::Upload => {
                let portable = self.portable_profile(&difference.name)?;
                let here = print(&portable)?;
                let bytes = ProfileFile::new(common(portable)).seal(password).map_err(|e| e.to_string())?;
                // Another computer must never see half a file.
                let part = path.with_extension("part");
                std::fs::write(&part, &bytes).and_then(|()| std::fs::rename(&part, &path)).map_err(|e| { let _ = std::fs::remove_file(&part); e.to_string() })?;
                Ok(Some(Known { file: hash(&bytes), here }))
            }
            Act::Download => {
                let bytes = bytes.ok_or("the file is gone")?;
                let portable = ProfileFile::unseal(&bytes, password).map_err(|e| e.to_string())?;
                self.take_over(portable)?;
                Ok(Some(Known { file: hash(&bytes), here: print(&self.portable_profile(&difference.name)?)? }))
            }
            Act::DeleteHere => self.delete_profile(&difference.name).map(|()| None),
            Act::DeleteThere => std::fs::remove_file(&path).map(|()| None).map_err(|e| e.to_string()),
        }
    }

    /// Make the host here what the file says, new or not.
    fn take_over(&self, mut portable: PortableProfile) -> Result<(), String> {
        let name = portable.profile.name.clone();
        let exists = self.with_vault(|v| Ok(v.get_profile_record(&name).is_ok()))?;
        let (_, own) = if exists { self.get_profile_preferences(&name)? } else { Default::default() };
        keep_local(&own, &mut portable.preferences);
        // Everything is checked before the first change.
        validate_profile_preferences(&portable.preferences)?;
        let mut profile = portable.profile;
        validate_server(&profile)?;
        profile.secret_id = match (&profile.auth_method, &portable.client_key) {
            (AuthMethod::PublicKey, Some(key)) => Some(self.adopt_portable_key(key)?),
            _ => None,
        };
        self.save_profile(profile, portable.password.as_deref(), exists.then_some(name.as_str()))?;
        if portable.password.is_none() && self.has_stored_password(&name) { self.forget_password(&name)?; }
        let (revision, _) = self.get_profile_preferences(&name)?;
        self.save_profile_preferences(&name, revision, &portable.preferences)?;
        self.set_rdp_password(&name, portable.rdp_password.as_deref().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn computer() -> (tempfile::TempDir, tokio::runtime::Runtime, Arc<Core>) {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let core = Core::new(crate::paths::Paths::under(dir.path()), rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
        core.unlock(b"master of this computer").unwrap();
        (dir, rt, core)
    }

    fn host(core: &Core, name: &str, user: &str, password: Option<&str>) {
        let previous = core.profile(name).is_ok().then_some(name);
        core.save_profile(Profile {
            name: name.into(), host: format!("{name}.test"), port: 22, user: user.into(), auth_method: AuthMethod::Password, secret_id: None, certificate: None,
            forwarding: Vec::new(), terminal: vault_core::TerminalPreferences { terminal_type: "xterm".into(), columns: 80, rows: 24 },
        }, password, previous).unwrap();
    }

    fn list(core: &Core, folder: &Path) -> Vec<(String, Difference)> {
        core.compare_hosts(folder, Some(Zeroizing::new("shared words".to_owned()))).unwrap().into_iter().map(|d| (d.name, d.what)).collect()
    }

    fn run(core: &Core, folder: &Path, act: impl Fn(&HostDifference) -> Option<Act>) {
        let all = core.compare_hosts(folder, None).unwrap();
        let chosen: Vec<_> = all.into_iter().filter_map(|d| act(&d).map(|a| (d, a))).collect();
        let (_, problems) = core.sync_hosts(&chosen).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn two_computers_share_hosts_and_nothing_is_lost() {
        use Difference::*;
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let ((_a, _ra, one), (_b, _rb, two)) = (computer(), computer());
        host(&one, "web", "root", Some("s3cret-pass"));
        host(&one, "db", "root", None);
        assert_eq!(list(&one, folder), [("db".into(), OnlyHere), ("web".into(), OnlyHere)]);
        run(&one, folder, |d| d.what.usual());
        assert!(list(&one, folder).is_empty());
        for file in std::fs::read_dir(folder).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("web.test"), "only encrypted");
        }
        assert!(two.compare_hosts(folder, Some(Zeroizing::new("other words".to_owned()))).unwrap_err().contains("does not fit"));
        assert_eq!(list(&two, folder), [("db".into(), OnlyThere), ("web".into(), OnlyThere)]);
        run(&two, folder, |d| d.what.usual());
        assert!(list(&two, folder).is_empty());
        assert_eq!(two.portable_profile("web").unwrap().password.as_deref(), Some("s3cret-pass"));

        // A change travels; what belongs to the one computer does not.
        let (revision, mut p) = one.get_profile_preferences("web").unwrap();
        (p.notes, p.sftp.local_directory) = ("from one".into(), "C:/one".into());
        one.save_profile_preferences("web", revision, &p).unwrap();
        run(&one, folder, |d| { assert_eq!(d.what, ChangedHere); d.what.usual() });
        assert_eq!(list(&two, folder), [("web".into(), ChangedThere)]);
        run(&two, folder, |d| d.what.usual());
        let (_, p) = two.get_profile_preferences("web").unwrap();
        assert_eq!((p.notes.as_str(), p.sftp.local_directory.as_str()), ("from one", ""));

        // Both changed: the person decides.
        host(&one, "db", "alice", None);
        host(&two, "db", "bob", None);
        run(&one, folder, |d| d.what.usual());
        assert_eq!(list(&two, folder), [("db".into(), Both)]);
        run(&two, folder, |d| d.what.usual());
        assert_eq!(two.profile("db").unwrap().user, "bob", "nothing happens by itself");
        run(&two, folder, |_| Some(Act::Upload));
        run(&one, folder, |d| d.what.usual());
        assert_eq!(one.profile("db").unwrap().user, "bob");

        // Deleting is never the usual answer.
        one.delete_profile("db").unwrap();
        assert_eq!(list(&one, folder), [("db".into(), DeletedHere)]);
        run(&one, folder, |d| d.what.usual());
        run(&one, folder, |_| Some(Act::DeleteThere));
        assert_eq!(list(&two, folder), [("db".into(), DeletedThere)]);
        run(&two, folder, |d| d.what.usual());
        assert!(two.profile("db").is_ok());
        run(&two, folder, |_| Some(Act::DeleteHere));
        assert!(two.profile("db").is_err());

        // A folder that lost its files asks for nothing to be deleted.
        for file in std::fs::read_dir(folder).unwrap() { std::fs::remove_file(file.unwrap().path()).unwrap(); }
        assert_eq!(list(&two, folder), [("web".into(), OnlyHere)]);
    }

    #[test]
    fn a_file_that_changed_after_comparing_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let (_a, _ra, one) = computer();
        host(&one, "web", "root", None);
        let all = one.compare_hosts(folder.path(), Some(Zeroizing::new("shared words".to_owned()))).unwrap();
        std::fs::write(file_of(folder.path(), "web"), b"from another computer").unwrap();
        let (done, problems) = one.sync_hosts(&[(all[0].clone(), Act::Upload)]).unwrap();
        assert_eq!((done, problems.len()), (0, 1));
        assert_eq!(std::fs::read(file_of(folder.path(), "web")).unwrap(), b"from another computer");
    }
}
