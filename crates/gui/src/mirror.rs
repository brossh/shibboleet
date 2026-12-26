









use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use brossh_control::api::SftpMirrorInfo;
use brossh_control::TransferDirection;
use futures::stream::{FuturesUnordered, StreamExt};
use ssh_transport::SftpClient;


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    pub dir: bool,
    pub size: u64,
    
    pub mtime: Option<u64>,
}

pub type Tree = BTreeMap<String, Node>;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub create_dirs: Vec<String>,
    pub copy: Vec<String>,
    
    pub delete: Vec<String>,
    pub skipped: Vec<String>,
    pub unchanged: u64,
}

fn under(path: &str, dir: &str) -> bool {
    path.len() > dir.len() && path.starts_with(dir) && path.as_bytes()[dir.len()] == b'/'
}


pub fn plan(src: &Tree, dst: &Tree, delete_extra: bool) -> Plan {
    let mut p = Plan::default();
    
    let mut blocked: Vec<String> = Vec::new();
    for (path, s) in src {
        if blocked.iter().any(|b| under(path, b)) {
            continue;
        }
        match (s.dir, dst.get(path)) {
            (true, None) => p.create_dirs.push(path.clone()),
            (true, Some(d)) if d.dir => {}
            (false, None) => p.copy.push(path.clone()),
            (false, Some(d)) if !d.dir => {
                if d.size == s.size && d.mtime == s.mtime && s.mtime.is_some() {
                    p.unchanged += 1;
                } else {
                    p.copy.push(path.clone());
                }
            }
            _ => {
                let (want, have) = if s.dir {
                    ("folder", "file")
                } else {
                    ("file", "folder")
                };
                p.skipped
                    .push(format!("{path}: a {want} in the source, a {have} here"));
                blocked.push(path.clone());
            }
        }
    }
    if delete_extra {
        let mut extra: Vec<_> = dst
            .keys()
            .filter(|k| !src.contains_key(*k) && !blocked.iter().any(|b| under(k, b)))
            .cloned()
            .collect();
        extra.sort_by(|a, b| b.cmp(a));
        p.delete = extra;
    }
    p
}

/// Whether a file name chosen by the server can be used on this computer. A name
/// with a backslash or a colon could point outside the chosen folder.
pub fn local_name_ok(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit());
    !name.is_empty() && name != "." && name != ".." && !reserved
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|c| c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// The nearest name Windows can store. `None` for names that mean another folder.
pub fn local_name(name: &str) -> Option<String> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains('/') { return None; }
    let bad = |c: char| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
    let kept = name.trim_end_matches(['.', ' ']).len();
    let mut out: String = name.char_indices().map(|(at, c)| if at >= kept || bad(c) { '_' } else { c }).collect();
    // CON.txt is a device for Windows, CON_.txt is a file.
    if !local_name_ok(&out) { out.insert(out.find('.').unwrap_or(out.len()), '_'); }
    local_name_ok(&out).then_some(out)
}

/// Windows takes names for the same that differ in upper and lower case only.
fn same_on_disk(name: &str) -> String {
    if !cfg!(windows) { return name.to_owned(); }
    name.chars().map(|c| { let mut upper = c.to_uppercase(); upper.next().filter(|_| upper.next().is_none()).unwrap_or(c) }).collect()
}

/// Names on this computer for everything in one folder of a server, no two of
/// them the same. Names Windows can store stay; one without any is left out.
pub fn local_names(names: impl IntoIterator<Item = String>) -> std::collections::HashMap<String, String> {
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort();
    names.dedup();
    let mut taken = std::collections::HashSet::new();
    let (keep, change): (Vec<_>, Vec<_>) = names.into_iter().partition(|name| local_name_ok(name) && taken.insert(same_on_disk(name)));
    let mut out: std::collections::HashMap<_, _> = keep.into_iter().map(|name| (name.clone(), name)).collect();
    for name in change {
        let Some(near) = local_name(&name) else { continue; };
        let (stem, end) = match near.rfind('.') { Some(at) if at > 0 => near.split_at(at), _ => (near.as_str(), "") };
        let free = (1u32..).map(|n| if n == 1 { near.clone() } else { format!("{stem} ({n}){end}") }).find(|name| taken.insert(same_on_disk(name)));
        out.extend(free.map(|free| (name, free)));
    }
    out
}

fn local_join(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |p, part| p.join(part))
}

fn remote_join(root: &str, rel: &str) -> String {
    ssh_transport::sftp::join_remote(root, rel)
}


pub fn walk_local(root: &Path, skipped: &mut Vec<String>) -> Result<Tree, String> {
    let mut tree = Tree::new();
    if !root.exists() {
        return Ok(tree);
    }
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        let dir = if rel.is_empty() {
            root.to_path_buf()
        } else {
            local_join(root, &rel)
        };
        let rd = audit::observe(
            audit::observe(
                std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display())),
                "gui",
                "walk_local",
                file!(),
                line!(),
            ),
            "gui",
            "walk_local",
            file!(),
            line!(),
        )?;
        for ent in rd {
            let ent = audit::observe(
                audit::observe(
                    ent.map_err(|e| format!("{}: {e}", dir.display())),
                    "gui",
                    "walk_local",
                    file!(),
                    line!(),
                ),
                "gui",
                "walk_local",
                file!(),
                line!(),
            )?;
            let name = ent.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let meta = audit::observe(
                audit::observe(
                    std::fs::symlink_metadata(ent.path())
                        .map_err(|e| format!("{}: {e}", ent.path().display())),
                    "gui",
                    "walk_local",
                    file!(),
                    line!(),
                ),
                "gui",
                "walk_local",
                file!(),
                line!(),
            )?;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            if meta.is_dir() {
                tree.insert(
                    path.clone(),
                    Node {
                        dir: true,
                        size: 0,
                        mtime,
                    },
                );
                stack.push(path);
            } else if meta.is_file() {
                tree.insert(
                    path,
                    Node {
                        dir: false,
                        size: meta.len(),
                        mtime,
                    },
                );
            } else {
                skipped.push(format!("{path}: not a regular file or folder"));
            }
        }
    }
    audit::observe(Ok(tree), "gui", "walk_local", file!(), line!())
}


/// Folders of a server that are read at the same time.
const FOLDERS_AT_ONCE: usize = 32;
/// Nobody nests folders deeper than this, but a link on a Windows server that leads to a
/// folder above itself never ends.
const DEEPEST: usize = 100;

/// A name in a folder of a server. `None` is neither a file nor a folder.
pub type Found = (String, Option<Node>);

/// Why a folder could not be read.
pub enum Unread {
    Missing,
    /// This one folder is closed, others may be open.
    Closed(String),
    Failed(String),
}

/// A server whose folders can be read.
pub trait Folders: Sync {
    fn read(&self, folder: &str) -> impl Future<Output = Result<Vec<Found>, Unread>> + Send;
    fn is_there(&self, path: &str) -> impl Future<Output = Result<bool, String>> + Send;
}

/// What is below a folder of a server.
#[derive(Debug, Default)]
pub struct Walk {
    pub tree: Tree,
    /// What was left out, with the reason: links, and what else is neither a file nor a folder.
    pub skipped: Vec<(String, String)>,
    /// Folders nobody could look into, with the reason: what is in them is missing in `tree`.
    pub lost: Vec<(String, String)>,
}

/// A name and what is the matter with it.
pub fn remark((name, why): (String, String)) -> String { format!("{name}: {why}") }

/// Everything below a folder of a server. Reading one folder means waiting for the line
/// two times, so many are read at once.
pub async fn walk_remote(server: &impl Folders, root: &str) -> Result<Walk, String> {
    let read = async |rel: String| {
        let found = if rel.is_empty() { server.read(root).await } else { server.read(&remote_join(root, &rel)).await };
        (rel, found)
    };
    let Walk { mut tree, mut skipped, mut lost } = Walk::default();
    let mut waiting = Vec::new();
    let mut reading = FuturesUnordered::new();
    reading.push(read(String::new()));
    while let Some((rel, found)) = reading.next().await {
        let found = match found {
            Ok(found) => found,
            // Some servers say the same about a file.
            Err(Unread::Missing) if rel.is_empty() => {
                return match audit::observe(server.is_there(root).await, "gui", "walk_remote", file!(), line!())? {
                    false => Ok(Walk::default()),
                    true => Err(format!("{root} is not a folder")),
                };
            }
            // Its name is not UTF-8 and cannot be asked for, or somebody deleted it a moment ago.
            Err(Unread::Missing) => {
                tree.remove(&rel);
                lost.push((rel.clone(), "the server does not find this folder".into()));
                Vec::new()
            }
            Err(Unread::Closed(why)) if !rel.is_empty() => {
                lost.push((rel.clone(), why));
                Vec::new()
            }
            Err(Unread::Closed(why) | Unread::Failed(why)) => return audit::observe(Err(why), "gui", "walk_remote", file!(), line!()),
        };
        let deepest = rel.matches('/').count() >= DEEPEST;
        for (name, node) in found {
            let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            match node {
                Some(node) if node.dir && deepest => skipped.push((path, "too many folders in each other".into())),
                Some(node) => {
                    if node.dir { waiting.push(path.clone()); }
                    tree.insert(path, node);
                }
                None => skipped.push((path, "not a regular file or folder".into())),
            }
        }
        while reading.len() < FOLDERS_AT_ONCE {
            let Some(rel) = waiting.pop() else { break };
            reading.push(read(rel));
        }
    }
    // The answers come in any order.
    skipped.sort();
    lost.sort();
    Ok(Walk { tree, skipped, lost })
}


pub async fn mirror(
    sftp: &SftpClient,
    direction: TransferDirection,
    local: &Path,
    remote: &str,
    delete_extra: bool,
    dry_run: bool,
) -> Result<SftpMirrorInfo, String> {
    let upload = direction == TransferDirection::Upload;
    let source_exists = if upload {
        local.is_dir()
    } else {
        audit::observe(
            audit::observe(
                sftp.exists(remote).await.map_err(|e| e.to_string()),
                "gui",
                "mirror",
                file!(),
                line!(),
            ),
            "gui",
            "mirror",
            file!(),
            line!(),
        )?
    };
    if !source_exists {
        let source = if upload {
            local.display().to_string()
        } else {
            remote.to_string()
        };
        return audit::observe(
            Err(format!("the source folder {source} does not exist")),
            "gui",
            "mirror",
            file!(),
            line!(),
        );
    }
    let mut skipped = Vec::new();
    let local_tree = audit::observe(
        walk_local(local, &mut skipped),
        "gui",
        "mirror",
        file!(),
        line!(),
    )?;
    let mut local_tree = local_tree;
    let walk = audit::observe(
        walk_remote(sftp, remote).await,
        "gui",
        "mirror",
        file!(),
        line!(),
    )?;
    // What is in such a folder would be missing here without a word, or even be deleted.
    if let Some(lost) = walk.lost.first().filter(|_| !upload) {
        return audit::observe(Err(remark(lost.clone())), "gui", "mirror", file!(), line!());
    }
    let mut remote_tree = walk.tree;
    skipped.extend(walk.skipped.into_iter().chain(walk.lost).map(remark));
    if !upload && cfg!(windows) {
        remote_tree.retain(|path, _| {
            let usable = path.split('/').all(local_name_ok);
            if !usable {
                skipped.push(format!("{path}: the name cannot be used on this computer"));
            }
            usable
        });
    }
    if upload {
        // A script that was corrected when it was copied is shorter on the server.
        for (path, here) in &mut local_tree {
            let Some(there) = remote_tree.get(path).filter(|there| !here.dir && there.mtime == here.mtime && there.size < here.size) else { continue; };
            let name = path.rsplit('/').next().unwrap_or(path);
            if crate::line_endings::fixed_size(&local_join(local, path), name) == Some(there.size) { here.size = there.size; }
        }
    }
    let (src, dst) = if upload {
        (&local_tree, &remote_tree)
    } else {
        (&remote_tree, &local_tree)
    };
    let mut p = plan(src, dst, delete_extra);
    p.skipped.splice(0..0, skipped);
    if !dry_run {
        let err = |what: &str, path: &str, e: String| format!("{what} {path}: {e}");
        
        if upload {
            if !audit::observe(
                audit::observe(
                    sftp.exists(remote).await.map_err(|e| e.to_string()),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                ),
                "gui",
                "mirror",
                file!(),
                line!(),
            )? {
                audit::observe(
                    audit::observe(
                        sftp.create_dir(remote)
                            .await
                            .map_err(|e| err("create", remote, e.to_string())),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    ),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                )?;
            }
        } else {
            audit::observe(
                audit::observe(
                    std::fs::create_dir_all(local)
                        .map_err(|e| err("create", &local.display().to_string(), e.to_string())),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                ),
                "gui",
                "mirror",
                file!(),
                line!(),
            )?;
        }
        for d in &p.create_dirs {
            if upload {
                let r = remote_join(remote, d);
                audit::observe(
                    audit::observe(
                        sftp.create_dir(&r)
                            .await
                            .map_err(|e| err("create", &r, e.to_string())),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    ),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                )?;
            } else {
                let l = local_join(local, d);
                audit::observe(
                    audit::observe(
                        std::fs::create_dir(&l)
                            .map_err(|e| err("create", &l.display().to_string(), e.to_string())),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    ),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                )?;
            }
        }
        for f in &p.copy {
            let (l, r) = (local_join(local, f), remote_join(remote, f));
            let mtime = src.get(f).and_then(|n| n.mtime);
            if upload {
                let source = crate::line_endings::for_upload(&l, &r, false).await?;
                audit::observe(
                    audit::observe(
                        sftp.upload(source.path(), &r, &mut |_, _| {})
                            .await
                            .map_err(|e| err("upload", &r, e.to_string())),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    ),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                )?;
                if let Some(t) = mtime.and_then(|t| u32::try_from(t).ok()) {
                    audit::observe(
                        audit::observe(
                            sftp.set_modified(&r, t)
                                .await
                                .map_err(|e| err("set time of", &r, e.to_string())),
                            "gui",
                            "mirror",
                            file!(),
                            line!(),
                        ),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    )?;
                }
            } else {
                audit::observe(
                    audit::observe(
                        sftp.download(&r, &l, &mut |_, _| {})
                            .await
                            .map_err(|e| err("download", &r, e.to_string())),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    ),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                )?;
                if let Some(t) = mtime {
                    let when = UNIX_EPOCH + Duration::from_secs(t);
                    audit::observe(
                        audit::observe(
                            std::fs::File::options()
                                .write(true)
                                .open(&l)
                                .and_then(|f| {
                                    f.set_times(
                                        std::fs::FileTimes::new()
                                            .set_accessed(when)
                                            .set_modified(when),
                                    )
                                })
                                .map_err(|e| {
                                    err("set time of", &l.display().to_string(), e.to_string())
                                }),
                            "gui",
                            "mirror",
                            file!(),
                            line!(),
                        ),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    )?;
                }
            }
        }
        let is_dir = |x: &String| dst.get(x).is_some_and(|n| n.dir);
        let gone = if upload {
            let folders = p.delete.iter().filter(|x| is_dir(x)).map(|x| remote_join(remote, x));
            crate::junctions::Gone::from(folders, FOLDERS_AT_ONCE, |path| async move { sftp.remove_dir(&path).await.is_ok() }).await
        } else {
            Default::default()
        };
        for x in &p.delete {
            let dir = is_dir(x);
            if upload {
                let r = remote_join(remote, x);
                if gone.holds(&r) { continue; }
                let res = if dir {
                    sftp.remove_dir(&r).await
                } else {
                    sftp.remove_file(&r).await
                };
                audit::observe(
                    audit::observe(
                        res.map_err(|e| err("remove", &r, e.to_string())),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    ),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                )?;
            } else {
                let l = local_join(local, x);
                let res = if dir {
                    std::fs::remove_dir(&l)
                } else {
                    std::fs::remove_file(&l)
                };
                audit::observe(
                    audit::observe(
                        res.map_err(|e| err("remove", &l.display().to_string(), e.to_string())),
                        "gui",
                        "mirror",
                        file!(),
                        line!(),
                    ),
                    "gui",
                    "mirror",
                    file!(),
                    line!(),
                )?;
            }
        }
    }
    audit::observe(
        Ok(SftpMirrorInfo {
            direction,
            local_path: local.display().to_string(),
            remote_path: remote.to_string(),
            dry_run,
            created_folders: p.create_dirs,
            copied: p.copy,
            deleted: p.delete,
            skipped: p.skipped,
            unchanged: p.unchanged,
        }),
        "gui",
        "mirror",
        file!(),
        line!(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(entries: &[(&str, bool, u64, u64)]) -> Tree {
        entries
            .iter()
            .map(|&(p, dir, size, t)| {
                (
                    p.to_string(),
                    Node {
                        dir,
                        size,
                        mtime: Some(t),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn plan_copies_what_differs_and_deletes_only_when_asked() {
        let src = tree(&[
            ("a.txt", false, 3, 10),
            ("same.txt", false, 5, 20),
            ("newer.txt", false, 5, 30),
            ("sub", true, 0, 1),
            ("sub/b.txt", false, 1, 1),
            ("clash", true, 0, 1),
            ("clash/c.txt", false, 1, 1),
        ]);
        let dst = tree(&[
            ("same.txt", false, 5, 20),
            ("newer.txt", false, 5, 29),
            ("clash", false, 9, 1),
            ("old", true, 0, 1),
            ("old/x.txt", false, 1, 1),
        ]);
        let p = plan(&src, &dst, false);
        assert_eq!(p.create_dirs, ["sub"]);
        assert_eq!(p.copy, ["a.txt", "newer.txt", "sub/b.txt"]);
        assert_eq!(p.unchanged, 1);
        assert!(p.delete.is_empty());
        assert_eq!(p.skipped.len(), 1, "{:?}", p.skipped);
        assert!(p.skipped[0].starts_with("clash:"));

        let p = plan(&src, &dst, true);
        assert_eq!(
            p.delete,
            ["old/x.txt", "old"],
            "deepest first; the clash is kept"
        );
    }

    #[test]
    fn a_file_without_a_time_is_always_copied() {
        let mut src = tree(&[("a", false, 1, 0)]);
        src.get_mut("a").expect("a").mtime = None;
        let mut dst = src.clone();
        dst.get_mut("a").expect("a").mtime = None;
        assert_eq!(plan(&src, &dst, false).copy, ["a"]);
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_behind_a_junction_is_not_too_much() {
        use ssh_transport::testing;
        if !testing::sftp_server_available() { return; }
        let root = tempfile::tempdir().expect("root");
        for folder in ["here", "there/old", "outside"] { std::fs::create_dir_all(root.path().join(folder)).expect("folder"); }
        for file in ["here/a", "there/old/b", "outside/keep"] { std::fs::write(root.path().join(file), b"x").expect("file"); }
        crate::junctions::tests::junction(&root.path().join("there/link"), &root.path().join("outside"));
        let port = testing::spawn_server().await;
        let known = std::sync::Arc::new(std::sync::Mutex::new(ssh_transport::KnownHosts::in_memory()));
        let mut options = ssh_transport::ConnectOptions::new("127.0.0.1", port, "u");
        options.host_key_policy = ssh_transport::HostKeyPolicy::TrustOnFirstUse;
        let session = ssh_transport::SshSession::connect(options, &ssh_transport::Credentials::password(testing::PASSWORD), known).await.expect("session");
        let (here, there) = (root.path().join("here"), testing::remote_path(&root.path().join("there")));
        mirror(&session.sftp().await.expect("sftp"), TransferDirection::Upload, &here, &there, true, false).await.expect("mirror");
        assert!(root.path().join("there/a").exists() && !root.path().join("there/old").exists());
        assert!(root.path().join("outside/keep").exists());
    }

    #[tokio::test]
    async fn folders_nobody_can_look_into_are_named_and_the_others_are_read() {
        struct Server;
        impl Folders for Server {
            async fn read(&self, folder: &str) -> Result<Vec<Found>, Unread> {
                let node = |dir| Some(Node { dir, size: 1, mtime: None });
                match folder {
                    "/r" => Ok(vec![("a".into(), node(true)), ("\u{fffd}".into(), node(true)), ("shut".into(), node(true)), ("link".into(), None)]),
                    "/r/a" => Ok(vec![("file".into(), node(false))]),
                    "/r/shut" => Err(Unread::Closed("permission denied".into())),
                    "/shut" => Err(Unread::Closed("permission denied".into())),
                    "/away" => Err(Unread::Failed("connection lost".into())),
                    _ => Err(Unread::Missing),
                }
            }
            async fn is_there(&self, path: &str) -> Result<bool, String> { Ok(path == "/file") }
        }
        let walk = walk_remote(&Server, "/r").await.expect("a walk");
        assert_eq!(walk.tree.keys().collect::<Vec<_>>(), ["a", "a/file", "shut"]);
        assert_eq!(walk.lost.into_iter().map(remark).collect::<Vec<_>>(), ["shut: permission denied", "\u{fffd}: the server does not find this folder"]);
        assert_eq!(walk.skipped.len(), 1);
        assert_eq!(walk_remote(&Server, "/shut").await.expect_err("closed"), "permission denied");
        assert_eq!(walk_remote(&Server, "/away").await.expect_err("no connection"), "connection lost");
        assert_eq!(walk_remote(&Server, "/file").await.expect_err("a file"), "/file is not a folder");
        assert!(walk_remote(&Server, "/new").await.expect("nothing yet").tree.is_empty());
    }

    #[test]
    fn local_walk_lists_files_and_folders_and_skips_links() {
        let root = tempfile::tempdir().expect("root");
        std::fs::create_dir(root.path().join("d")).expect("d");
        std::fs::write(root.path().join("d/f"), b"xy").expect("f");
        platform::fs::symlink("d/f".as_ref(), &root.path().join("link")).expect("link");
        let mut skipped = Vec::new();
        let t = walk_local(root.path(), &mut skipped).expect("walk");
        assert_eq!(t.keys().collect::<Vec<_>>(), ["d", "d/f"]);
        assert_eq!(t["d/f"].size, 2);
        assert_eq!(skipped.len(), 1);
        assert!(walk_local(&root.path().join("missing"), &mut skipped)
            .expect("missing")
            .is_empty());
    }
}
