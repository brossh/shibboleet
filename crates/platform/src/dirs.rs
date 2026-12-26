//! Per-user directories.

use std::path::PathBuf;

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// `$HOME`, or the user profile folder on Windows. A `HOME` set by Git Bash or
/// MSYS is ignored there because it may not be a Windows path.
pub fn home() -> Option<PathBuf> {
    #[cfg(windows)]
    return var("USERPROFILE");
    #[cfg(not(windows))]
    return var("HOME");
}

/// The folder of the program below `base`. Until December 2026 the program was called BroSSH.
/// Who has a folder from that time keeps it: nothing is moved, and an older copy of the
/// program still finds its vault.
pub fn program_folder(base: &std::path::Path, name: &str, former: &str) -> PathBuf {
    let (now, before) = (base.join(name), base.join(former));
    if !now.is_dir() && before.is_dir() { before } else { now }
}

/// Base for secrets and state. Local, not Roaming: the vault must not be
/// copied to a domain server by roaming profiles.
pub fn data() -> Option<PathBuf> {
    if let Some(dir) = var("XDG_DATA_HOME") {
        return Some(dir);
    }
    #[cfg(windows)]
    return var("LOCALAPPDATA").or_else(|| home().map(|h| h.join("AppData").join("Local")));
    #[cfg(not(windows))]
    return home().map(|h| h.join(".local/share"));
}

pub fn config() -> Option<PathBuf> {
    if let Some(dir) = var("XDG_CONFIG_HOME") {
        return Some(dir);
    }
    #[cfg(windows)]
    return var("APPDATA").or_else(|| home().map(|h| h.join("AppData").join("Roaming")));
    #[cfg(not(windows))]
    return home().map(|h| h.join(".config"));
}
