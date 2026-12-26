//! What keeps foreign code out of the program on Windows: see [`platform::harden`] for the
//! process itself. Here are our own libraries, and a look at what came in all the same.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::core::{Core, UiEvent};

/// The libraries that are shipped with the program, with their SHA-256. `package.ps1` names
/// them to `build.rs`; a build for development has none and finds them through PATH.
const OURS: &[(&str, [u8; 32])] = include!(concat!(env!("OUT_DIR"), "/libraries.rs"));

/// OpenSSL loads it itself, once somebody logs in with NTLM.
const LATER: &str = "legacy.dll";

/// To be called before anything else. Err: a file next to the program is not the one it was
/// built with, and none of them was loaded.
pub fn raise() -> Result<(), String> {
    let refused = platform::harden::process();
    if !refused.is_empty() { eprintln!("Not all protection of the process is on: {}", refused.join("; ")); }
    if OURS.is_empty() { return Ok(()); }
    platform::harden::only_system_libraries().map_err(|error| error.to_string())?;
    // It would name another folder to load parts of OpenSSL from. No other thread runs yet.
    unsafe { std::env::remove_var("OPENSSL_MODULES") };
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    load_all(exe.parent().unwrap_or(Path::new(".")), OURS)
}

fn load_all(folder: &Path, libraries: &[(&str, [u8; 32])]) -> Result<(), String> {
    // As long as a file is open here nobody can replace it, so it is the one that was checked.
    let files: Vec<File> = libraries.iter().map(|(name, hash)| checked(&folder.join(name), hash)).collect::<Result<_, _>>()?;
    for (name, _) in libraries.iter().filter(|(name, _)| *name != LATER) {
        let library = platform::harden::load(&folder.join(name)).map_err(|error| format!("{name}: {error}"))?;
        if name.starts_with("libcrypto") && !library.openssl_without_settings_file() { return Err(format!("{name}: it cannot be started")); }
    }
    std::mem::forget(files);
    Ok(())
}

fn checked(path: &Path, expected: &[u8; 32]) -> Result<File, String> {
    const SHARE_READ: u32 = 1;
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut file = File::options().read(true).share_mode(SHARE_READ).open(path).map_err(|error| format!("{name}: {error}"))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|error| format!("{name}: {error}"))?;
    if Sha256::digest(&bytes)[..] != expected[..] { return Err(format!("{name} is not the file Shibboleet was built with")); }
    Ok(file)
}

/// Libraries that are neither ours nor from a folder only administrators can write to.
fn foreign(libraries: Vec<PathBuf>, ours: &Path) -> Vec<PathBuf> {
    let is_ours = |path: &Path| path.parent() == Some(ours) && path.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("shibboleet.exe") || OURS.iter().any(|(known, _)| name.eq_ignore_ascii_case(known))
    });
    libraries.into_iter().filter(|path| !is_ours(path) && !platform::harden::is_protected_place(path)).collect()
}

/// Says in the log which foreign library came into the program. It has run by then, so this
/// is a warning and no protection; a file dialog, for example, loads extensions of Explorer.
pub fn watch(core: &Arc<Core>) {
    if OURS.is_empty() { return; }
    let Some(ours) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_owned)) else { return };
    let core: Weak<Core> = Arc::downgrade(core);
    let work = move || {
        let mut told = HashSet::new();
        while let Some(core) = core.upgrade() {
            for path in foreign(platform::harden::libraries(), &ours) {
                if !told.insert(path.clone()) { continue; }
                let path = path.display();
                core.notify(UiEvent::Notice { text: format!("A foreign library is running inside Shibboleet: {path}. If you do not know it, lock the vault and check the computer."), error: true });
            }
            drop(core);
            std::thread::sleep(Duration::from_secs(5));
        }
    };
    if let Err(error) = std::thread::Builder::new().name("library-watch".into()).spawn(work) { log::warn!("foreign libraries are not looked for: {error}"); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_that_was_changed_or_is_missing_stops_the_program() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("ours.dll");
        std::fs::write(&path, b"built with this").expect("a file");
        let hash: [u8; 32] = Sha256::digest(b"built with this").into();
        let file = checked(&path, &hash).expect("the right one");
        assert!(std::fs::write(&path, b"replaced").is_err(), "it was replaced after the check");
        assert!(std::fs::remove_file(&path).is_err(), "it was deleted after the check");
        drop(file);
        std::fs::write(&path, b"replaced").expect("a change");
        assert!(load_all(folder.path(), &[("ours.dll", hash)]).unwrap_err().contains("ours.dll"));
        assert!(load_all(folder.path(), &[("missing.dll", hash)]).unwrap_err().contains("missing.dll"));
    }

    #[test]
    fn libraries_from_open_folders_are_named() {
        let ours = Path::new(r"C:\Users\a\Shibboleet");
        let seen = foreign([r"C:\Users\a\Shibboleet\shibboleet.exe", r"C:\Users\a\Shibboleet\version.dll", r"C:\Windows\System32\user32.dll", r"C:\Users\a\AppData\hook.dll"].map(PathBuf::from).to_vec(), ours);
        assert_eq!(seen, [r"C:\Users\a\Shibboleet\version.dll", r"C:\Users\a\AppData\hook.dll"].map(PathBuf::from));
    }
}
