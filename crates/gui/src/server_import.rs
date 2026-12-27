//! Servers that other programs on this computer already know. PuTTY, WinSCP and OpenSSH are
//! read here, the others by `oxideterm-import`. Saved passwords are held in
//! memory only until the servers are in the vault, and are never written to a log.

use crate::i18n::tr;
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

/// A password that does not show itself in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(Zeroizing<String>);

impl Password {
    pub fn new(text: String) -> Self { Self(Zeroizing::new(text)) }
    pub fn as_str(&self) -> &str { &self.0 }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("[REDACTED]") }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source { Putty, WinScp, OpenSsh, Other(oxideterm_import::Source) }

impl Source {
    pub fn label(self) -> &'static str {
        match self { Self::Putty => "PuTTY", Self::WinScp => "WinSCP", Self::OpenSsh => "OpenSSH config", Self::Other(source) => source.label() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Jump { pub host: String, pub port: u16, pub user: String }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub source: Source,
    pub name: String,
    pub folder: Option<String>,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// A private key file the program used.
    pub key: Option<String>,
    pub jump: Option<Jump>,
    pub password: PasswordState,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordState { None, Saved(Password), Unreadable }

impl Found {
    pub fn password(&self) -> Option<&str> {
        match &self.password { PasswordState::Saved(password) => Some(password.as_str()), _ => None }
    }

    pub fn address(&self) -> String {
        let user = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
        let port = if self.port == 22 { String::new() } else { format!(":{}", self.port) };
        format!("{user}{}{port}", self.host)
    }
}

/// The SSH servers in a file or folder of another program, and how many it has of other kinds.
pub fn from_program(source: oxideterm_import::Source, path: &Path, master_password: &str) -> Result<(Vec<Found>, usize), String> {
    let servers = if master_password.is_empty() { oxideterm_import::read(source, path) }
        else { oxideterm_import::read_with_master_password(source, path, master_password) }.map_err(|e| e.to_string())?;
    let all = servers.len();
    let found: Vec<Found> = servers.into_iter().filter(|s| s.protocol == oxideterm_import::Protocol::Ssh).map(|s| Found {
        source: Source::Other(source),
        name: if s.name.trim().is_empty() { s.host.clone() } else { s.name },
        folder: s.group,
        host: s.host,
        port: s.port,
        user: s.user.unwrap_or_default(),
        key: s.key_file.map(|key| key.display().to_string()),
        jump: s.jump.map(|(user, host, port)| Jump { host, port, user: user.unwrap_or_default() }),
        password: match s.password {
            Some(password) if !password.is_empty() => PasswordState::Saved(Password(password)),
            _ if s.password_unreadable => PasswordState::Unreadable,
            _ => PasswordState::None,
        },
        note: s.note,
    }).collect();
    let others = all - found.len();
    Ok((found, others))
}

/// Everything found on this computer, and what could not be read.
pub fn search() -> (Vec<Found>, Vec<String>) {
    let (mut found, mut problems) = (Vec::new(), Vec::new());
    #[cfg(windows)]
    {
        putty(&mut found, &mut problems);
        winscp(&mut found, &mut problems);
        if let Some(path) = std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("WinSCP.ini")).filter(|p| p.is_file()) {
            match std::fs::read(&path) {
                Ok(bytes) => found.extend(winscp_ini(&String::from_utf8_lossy(&bytes))),
                Err(e) => problems.push(format!("{}: {e}", path.display())),
            }
        }
    }
    if let Some(path) = ssh_transport::ssh_config::default_path().filter(|p| p.is_file()) {
        match read_ssh_config(&path) {
            Ok(entries) => found.extend(entries),
            Err(e) => problems.push(format!("{}: {e}", path.display())),
        }
    }
    for (source, path) in oxideterm_import::find_installed() {
        match from_program(source, &path, "") {
            Ok((servers, _)) => found.extend(servers),
            // A program that is installed but has no servers yet is no problem.
            Err(e) if e == oxideterm_import::Error::Empty.to_string() => {}
            Err(e) => problems.push(format!("{}: {e}", source.label())),
        }
    }
    found.sort_by(|a, b| (a.source, &a.folder, a.name.to_lowercase()).cmp(&(b.source, &b.folder, b.name.to_lowercase())));
    found.dedup();
    (found, problems)
}

/// Undo `%20`-style escaping, as raw bytes.
fn unescape(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        let code = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match code {
            Some(byte) => { out.push(byte); i += 3; }
            None => { out.push(bytes[i]); i += 1; }
        }
    }
    out
}

/// Names from before Unicode are in the code page of the system.
fn readable(text: &str) -> String {
    let bytes = unescape(text);
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").map(<[u8]>::to_vec).unwrap_or(bytes);
    let text = String::from_utf8(bytes).unwrap_or_else(|e| platform::text::from_system_code_page(e.as_bytes()));
    text.chars().filter(|c| !c.is_control()).collect()
}

/// A session of PuTTY or WinSCP; None when it is no SSH server.
fn session(source: Source, name: String, host: &str, port: Option<u32>, user: Option<String>, key: Option<String>) -> Option<Found> {
    let host = host.trim();
    if host.is_empty() || name.trim().is_empty() { return None; }
    let (login, host) = match host.rsplit_once('@') { Some((login, host)) => (Some(login.to_owned()), host), None => (None, host) };
    let (folder, name) = match name.rsplit_once('/') {
        Some((folder, name)) if source == Source::WinScp && !name.is_empty() => (Some(folder.to_owned()), name.to_owned()),
        _ => (None, name),
    };
    let user = login.or(user).unwrap_or_default().trim().to_owned();
    let port = port.and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(22);
    Some(Found { source, name, folder, host: host.to_owned(), port, user, key: key.filter(|k| !k.trim().is_empty()), jump: None, password: PasswordState::None, note: None })
}

#[cfg(windows)]
fn putty(found: &mut Vec<Found>, problems: &mut Vec<String>) {
    use platform::registry;
    const KEY: &str = "Software\\SimonTatham\\PuTTY\\Sessions";
    let names = match registry::subkeys(KEY) { Ok(names) => names, Err(e) => { problems.push(format!("PuTTY: {e}")); return; } };
    for raw in names {
        let name = readable(&raw);
        let key = format!("{KEY}\\{raw}");
        let text = |value: &str| registry::get(&key, value).ok().flatten();
        if name == "Default Settings" || text("Protocol").is_some_and(|p| !p.is_empty() && p != "ssh") { continue; }
        let port = registry::get_u32(&key, "PortNumber").ok().flatten();
        found.extend(session(Source::Putty, name, &text("HostName").unwrap_or_default(), port, text("UserName"), text("PublicKeyFile")));
    }
}

#[cfg(windows)]
fn winscp(found: &mut Vec<Found>, problems: &mut Vec<String>) {
    use platform::registry;
    const KEY: &str = "Software\\Martin Prikryl\\WinSCP 2\\Sessions";
    let names = match registry::subkeys(KEY) { Ok(names) => names, Err(e) => { problems.push(format!("WinSCP: {e}")); return; } };
    for raw in names {
        let key = format!("{KEY}\\{raw}");
        let text = |value: &str| registry::get(&key, value).ok().flatten().map(|v| readable(&v));
        let number = |value: &str| registry::get_u32(&key, value).ok().flatten();
        found.extend(winscp_session(&raw, text("HostName"), number("PortNumber"), text("UserName"), text("PublicKeyFile"), number("FSProtocol"), registry::get(&key, "Password").ok().flatten()));
    }
}

fn winscp_session(raw: &str, host: Option<String>, port: Option<u32>, user: Option<String>, key: Option<String>, protocol: Option<u32>, password: Option<String>) -> Option<Found> {
    let name = readable(raw);
    // 5 and up are FTP, WebDAV and S3.
    if name == "Default Settings" || protocol.is_some_and(|p| p >= 5) { return None; }
    let host = host?;
    let password = match password.map(Zeroizing::new).filter(|p| !p.trim().is_empty()) {
        None => PasswordState::None,
        Some(stored) => winscp_password(stored.trim(), &format!("{}{host}", user.as_deref().unwrap_or_default())).map_or(PasswordState::Unreadable, PasswordState::Saved),
    };
    let mut found = session(Source::WinScp, name, &host, port, user, key)?;
    found.password = password;
    Some(found)
}

/// Undo how WinSCP hides a password without a master password: every byte is inverted and
/// mixed with a constant, and the user and host names in front prove that it was read right.
/// None for a password under a master password, which only WinSCP can open.
fn winscp_password(stored: &str, account: &str) -> Option<Password> {
    const MARKED: u8 = 0xff;
    let hex = Zeroizing::new(hex::decode(stored).ok()?);
    let bytes = Zeroizing::new(hex.iter().map(|b| !(b ^ 0xa3)).collect::<Vec<u8>>());
    let mut rest = bytes.iter().copied();
    if rest.next()? != MARKED { return None; }
    let length = match rest.next()? {
        0 => rest.next()? as usize,
        2 => usize::from(rest.next()?) << 8 | usize::from(rest.next()?),
        _ => return None,
    };
    let start = bytes.len() - rest.len() + 1 + usize::from(rest.next()?);
    let text = std::str::from_utf8(bytes.get(start..start.checked_add(length)?)?).ok()?;
    Some(Password::new(text.strip_prefix(account)?.to_owned())).filter(|p| !p.as_str().is_empty())
}

fn winscp_ini(text: &str) -> Vec<Found> {
    let mut found = Vec::new();
    let mut current: Option<(String, std::collections::HashMap<String, String>)> = None;
    let mut finish = |current: Option<(String, std::collections::HashMap<String, String>)>| {
        let Some((name, mut values)) = current else { return; };
        let mut take = |key: &str| values.remove(key);
        let (host, port, user) = (take("HostName"), take("PortNumber"), take("UserName"));
        let (key, protocol, password) = (take("PublicKeyFile"), take("FSProtocol"), take("Password"));
        let number = |v: Option<String>| v.and_then(|v| v.trim().parse().ok());
        found.extend(winscp_session(&name, host.map(|v| readable(&v)), number(port), user.map(|v| readable(&v)), key.map(|v| readable(&v)), number(protocol), password));
    };
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            finish(current.take());
            current = section.strip_prefix("Sessions\\").map(|name| (name.to_owned(), Default::default()));
        } else if let (Some((_, values)), Some((key, value))) = (&mut current, line.split_once('=')) {
            if ["HostName", "PortNumber", "UserName", "PublicKeyFile", "FSProtocol", "Password"].contains(&key) { values.insert(key.to_owned(), value.to_owned()); }
        }
    }
    finish(current);
    found
}

fn read_ssh_config(path: &Path) -> Result<Vec<Found>, String> {
    let mut text = String::new();
    include(path, 0, &mut text)?;
    Ok(ssh_config(&text))
}

/// The text of the file with the files it includes put in their place.
fn include(path: &Path, depth: usize, out: &mut String) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    for line in text.lines() {
        match words(line) {
            Some((key, files)) if key == "include" && depth < 4 => {
                for file in files.split_whitespace() {
                    let file = file.trim_matches('"');
                    let file = match file.strip_prefix("~/") {
                        Some(rest) => platform::dirs::home().unwrap_or_default().join(rest),
                        None => path.parent().unwrap_or(Path::new("")).join(file),
                    };
                    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let mut files: Vec<PathBuf> = if name.contains(['*', '?']) {
                        std::fs::read_dir(file.parent().unwrap_or(Path::new("."))).into_iter().flatten().flatten()
                            .filter(|e| matches(&name, &e.file_name().to_string_lossy())).map(|e| e.path()).collect()
                    } else { vec![file] };
                    files.sort();
                    // An included file that is missing is no error for OpenSSH either.
                    for file in files { let _ = include(&file, depth + 1, out); }
                }
            }
            _ => { out.push_str(line); out.push('\n'); }
        }
    }
    Ok(())
}

fn words(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') { return None; }
    let (key, value) = line.split_once(|c: char| c.is_whitespace() || c == '=')?;
    Some((key.to_lowercase(), value.trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim().trim_matches('"').to_owned()))
}

/// `*` and `?` as in OpenSSH host patterns.
fn matches(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let mut row = vec![false; t.len() + 1];
    row[0] = true;
    for c in p {
        let mut next = vec![false; t.len() + 1];
        next[0] = row[0] && c == '*';
        for i in 1..=t.len() {
            next[i] = if c == '*' { row[i] || next[i - 1] } else { row[i - 1] && (c == '?' || c.eq_ignore_ascii_case(&t[i - 1])) };
        }
        row = next;
    }
    row[t.len()]
}

fn ssh_config(text: &str) -> Vec<Found> {
    // Blocks in order: their patterns and settings. For each setting the first match counts.
    let mut blocks: Vec<(Vec<String>, Vec<(String, String)>)> = vec![(vec!["*".into()], Vec::new())];
    for (key, value) in text.lines().filter_map(words) {
        match key.as_str() {
            "host" => blocks.push((value.split_whitespace().map(|w| w.trim_matches('"').to_owned()).collect(), Vec::new())),
            // Conditions cannot be told without connecting.
            "match" => blocks.push((Vec::new(), Vec::new())),
            _ => blocks.last_mut().expect("there is always one").1.push((key, value)),
        }
    }
    let mut names: Vec<&String> = Vec::new();
    for name in blocks.iter().flat_map(|(patterns, _)| patterns).filter(|p| !p.contains(['*', '?', '!'])) {
        if !names.contains(&name) { names.push(name); }
    }
    let lookup = |host: &str, key: &str| blocks.iter()
        .filter(|(patterns, _)| patterns.iter().any(|p| matches(p, host)) && !patterns.iter().filter_map(|p| p.strip_prefix('!')).any(|p| matches(p, host)))
        .flat_map(|(_, settings)| settings).find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let port = |text: Option<String>| text.and_then(|p| p.parse::<u16>().ok()).filter(|p| *p > 0).unwrap_or(22);
    names.into_iter().map(|name| {
        let host = lookup(name, "hostname").map_or_else(|| name.clone(), |h| h.replace("%h", name));
        // Only the first hop: Shibboleet has one jump host per profile.
        let jump = lookup(name, "proxyjump").filter(|j| !j.eq_ignore_ascii_case("none")).and_then(|chain| {
            let hop = chain.split(',').next()?.trim().trim_start_matches("ssh://").to_owned();
            let (user, rest) = match hop.rsplit_once('@') { Some((user, rest)) => (Some(user.to_owned()), rest.to_owned()), None => (None, hop) };
            let (alias, given) = match rest.rsplit_once(':') { Some((host, port)) if port.parse::<u16>().is_ok() => (host.to_owned(), Some(port.to_owned())), _ => (rest, None) };
            Some(Jump {
                host: lookup(&alias, "hostname").unwrap_or_else(|| alias.clone()),
                port: port(given.or_else(|| lookup(&alias, "port"))),
                user: user.or_else(|| lookup(&alias, "user")).unwrap_or_default(),
            })
        });
        Found {
            source: Source::OpenSsh, name: name.clone(), folder: None, host, port: port(lookup(name, "port")),
            user: lookup(name, "user").unwrap_or_default(), key: lookup(name, "identityfile"), jump, password: PasswordState::None, note: None,
        }
    }).collect()
}

/// A free name for `wanted`.
pub fn free_name(wanted: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let wanted = wanted.trim();
    if !taken(wanted) { return wanted.to_owned(); }
    (2..).map(|n| format!("{wanted} ({n})")).find(|name| !taken(name)).expect("numbers do not end")
}

impl Found {
    /// The profile to save under `name`, with everything that has no place in it as notes.
    pub fn profile(&self, name: String) -> (vault_core::Profile, vault_core::ProfilePreferences) {
        use vault_core::AuthMethod;
        let mut preferences = vault_core::ProfilePreferences::default();
        preferences.park.tag = self.folder.clone();
        let mut notes = tr!("Imported from {}.", self.source.label());
        // Shibboleet reads the key named in the OpenSSH config by itself, when asked for that name.
        let by_config = self.source == Source::OpenSsh && self.key.is_some();
        if let Some(key) = &self.key {
            notes.push_str(&if by_config { format!("\n{}", tr!("The key {key} is used through the entry {} of the OpenSSH config.", self.name, key)) }
                else { format!("\n{}", tr!("The server was used with the key {key}. Import it under Keys and choose it here.", key)) });
        }
        if let Some(jump) = &self.jump {
            preferences.proxy = Some(vault_core::ProfileProxySettings { jump_host: jump.host.clone(), jump_port: jump.port, jump_user: jump.user.clone(), ..Default::default() });
        }
        if let Some(note) = &self.note { notes.push_str("\n\n"); notes.push_str(note); }
        preferences.notes = notes;
        let user = if self.user.is_empty() { "root".to_owned() } else { self.user.clone() };
        if self.user.is_empty() { preferences.notes.push('\n'); preferences.notes.push_str(tr("No user name was saved there, so it is root here. Check it.")); }
        (vault_core::Profile {
            name, host: if by_config { self.name.clone() } else { self.host.clone() }, port: self.port, user,
            auth_method: if by_config { AuthMethod::None } else { AuthMethod::Password },
            secret_id: None, certificate: None, forwarding: Vec::new(), terminal: Default::default(),
        }, preferences)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openssh_hosts_get_their_settings_from_the_first_match() {
        let text = "Host web web2\n  HostName 10.0.0.%h\n  User deploy\n\nHost db\n  HostName=db.internal\n  Port 2222\n  ProxyJump admin@bastion\n  IdentityFile ~/.ssh/db\nHost bastion\n  HostName jump.example.com\n  Port 2200\nHost *.internal !secret.internal\n  User ops\nMatch exec \"test\"\n  User nobody\nHost *\n  User everyone\n  Port 22\n";
        let found = ssh_config(text);
        assert_eq!(found.iter().map(|f| f.address()).collect::<Vec<_>>(), ["deploy@10.0.0.web", "deploy@10.0.0.web2", "everyone@db.internal:2222", "everyone@jump.example.com:2200"]);
        assert_eq!(found[2].jump, Some(Jump { host: "jump.example.com".into(), port: 2200, user: "admin".into() }));
        let (profile, preferences) = found[2].profile("db".into());
        assert_eq!((profile.host.as_str(), profile.auth_method), ("db", vault_core::AuthMethod::None), "the entry brings its key");
        assert_eq!(preferences.proxy.unwrap().jump_port, 2200);
        assert!(matches("*.internal", "db.internal") && !matches("*.internal", "internal") && matches("web?", "WEB1"));
    }

    #[test]
    fn included_files_are_read_and_missing_ones_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conf.d")).unwrap();
        std::fs::write(dir.path().join("config"), "Include conf.d/*.conf nowhere\nHost own\n").unwrap();
        std::fs::write(dir.path().join("conf.d/a.conf"), "Host shared\n  Port 2022\n").unwrap();
        let found = read_ssh_config(&dir.path().join("config")).unwrap();
        assert_eq!(found.iter().map(|f| (f.name.as_str(), f.port)).collect::<Vec<_>>(), [("shared", 2022), ("own", 22)]);
    }

    #[test]
    fn winscp_sessions_keep_their_folders() {
        let text = "[Configuration\\Interface]\nHostName=no\n[Sessions\\Default%20Settings]\nHostName=skip\n[Sessions\\Clients/%EF%BB%BF%D0%A1%D0%B0%D0%B9%D1%82]\nHostName=example.com\nUserName=www\nPassword=A35C445A1B2C\nPublicKeyFile=C:%5Ckeys%5Cwww.ppk\n[Sessions\\old%20ftp]\nHostName=ftp.example.com\nFSProtocol=5\n[Sessions\\plain]\nHostName=10.1.1.1\nPortNumber=2200\n";
        let found = winscp_ini(text);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].folder.as_deref(), found[0].address().as_str(), found[0].key.as_deref()), (Some("Clients"), "www@example.com", Some("C:\\keys\\www.ppk")));
        assert_eq!((found[1].name.as_str(), found[1].port), ("plain", 2200));
        assert_eq!((found[0].password(), &found[0].password), (None, &PasswordState::Unreadable), "under a master password");
        assert_eq!(found[1].password, PasswordState::None);
        let (_, preferences) = found[0].profile("x".into());
        assert!(preferences.notes.contains("www.ppk") && preferences.park.tag.as_deref() == Some("Clients"));
    }

    /// As WinSCP writes it: `wide` for passwords of its newer versions.
    fn hidden(account: &str, password: &str, wide: bool, padding: usize) -> String {
        let text = format!("{account}{password}");
        let mut bytes = vec![0xff];
        if wide { bytes.extend([2, (text.len() >> 8) as u8, text.len() as u8]); } else { bytes.extend([0, text.len() as u8]); }
        bytes.push(padding as u8);
        bytes.extend(std::iter::repeat_n(0x55, padding));
        bytes.extend(text.as_bytes());
        bytes.extend([1, 2, 3]);
        bytes.iter().map(|b| format!("{:02X}", !b ^ 0xa3)).collect()
    }

    #[test]
    fn winscp_passwords_are_read_and_not_shown() {
        let long = "x".repeat(300);
        for (password, wide, padding) in [("pa ss=Ж%41", false, 0), ("short", true, 17), (long.as_str(), true, 3)] {
            let stored = hidden("wwwexample.com", password, wide, padding);
            assert_eq!(winscp_password(&stored, "wwwexample.com").unwrap().as_str(), password);
            assert_eq!(winscp_password(&stored, "wwwother.com"), None, "of another account");
        }
        let text = format!("[Sessions\\web]\nHostName=example.com\nUserName=www\nPassword={}\n", hidden("wwwexample.com", "Tr0ub4dor", true, 9));
        let found = winscp_ini(&text);
        assert_eq!(found[0].password(), Some("Tr0ub4dor"));
        assert!(!format!("{found:?}").contains("Tr0ub4dor"));
        for broken in ["", "zz", "A3", "5C", "5CA3", "5CA15C5C5C"] { assert_eq!(winscp_password(broken, ""), None, "{broken}"); }
    }

    #[test]
    fn a_file_of_another_program_brings_its_ssh_servers() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("servers.csv");
        std::fs::write(&file, "name,host,port,username,password,protocol\nweb,192.0.2.7,2222,deploy,Tr0ub4dor,ssh\ndesk,192.0.2.8,3389,x,,rdp\n").unwrap();
        let (found, others) = from_program(oxideterm_import::Source::Csv, &file, "").unwrap();
        assert_eq!((found.len(), others), (1, 1), "{found:?}");
        assert_eq!((found[0].address().as_str(), found[0].password(), found[0].source.label()), ("deploy@192.0.2.7:2222", Some("Tr0ub4dor"), "CSV"));
        std::fs::write(&file, "name,host,port,user,tag\nMail,mail.example.com,22,admin,Office\nBuild,build.example.com,22,ci,\"Dev,Test\"\nPlain,plain.example.com,22,x,\n").unwrap();
        let (found, _) = from_program(oxideterm_import::Source::Csv, &file, "").unwrap();
        let tags: Vec<_> = found.iter().map(|server| server.profile(server.name.clone()).1.park.tag).collect();
        assert_eq!(tags, [Some("Office".to_owned()), Some("Dev".to_owned()), None], "{found:?}");
        assert!(from_program(oxideterm_import::Source::Tabby, &dir.path().join("none.yaml"), "").is_err());
    }

    #[test]
    fn names_that_are_taken_get_a_number() {
        assert_eq!(free_name(" web ", &|n| n == "web" || n == "web (2)"), "web (3)");
        assert_eq!(String::from_utf8(unescape("a%20b%zz%")).unwrap(), "a b%zz%");
    }

    #[cfg(windows)]
    #[test]
    fn saved_putty_sessions_are_found_in_the_registry() {
        use platform::registry;
        let key = format!("Software\\brossh-import-test-{}", std::process::id());
        registry::set(&format!("{key}\\my%20server"), "HostName", "root@192.0.2.1").unwrap();
        registry::set(&format!("{key}\\other"), "HostName", "").unwrap();
        let mut names = registry::subkeys(&key).unwrap();
        names.sort();
        registry::delete_tree(&key).unwrap();
        assert_eq!(names, ["my%20server", "other"]);
        let found = session(Source::Putty, readable(&names[0]), "root@192.0.2.1", Some(0), Some("x".into()), Some(String::new())).unwrap();
        assert_eq!((found.name.as_str(), found.address().as_str(), found.key), ("my server", "root@192.0.2.1", None));
        assert!(registry::subkeys(&key).unwrap().is_empty(), "a program that is not installed");
    }
}
