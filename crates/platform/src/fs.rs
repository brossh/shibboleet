//! Files and directories only their owner can read.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Root folders of the drives Windows knows about, such as `C:\\`; empty elsewhere.
pub fn drives() -> Vec<String> {
    #[cfg(windows)]
    {
        // SAFETY: takes no arguments and only returns a bit mask.
        let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        ('A'..='Z')
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .map(|(_, letter)| format!("{letter}:\\"))
            .collect()
    }
    #[cfg(not(windows))]
    Vec::new()
}

/// Bytes this user may still write in the folder, which need not exist yet.
/// `None` where nobody knows.
pub fn free_space(folder: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let folder = crate::windows::wide(folder.ancestors().find(|f| f.is_dir())?.as_os_str()).ok()?;
        let mut free = 0u64;
        // SAFETY: the name ends with a zero, and the other two values are optional.
        let ok = unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free)
    }
    #[cfg(not(windows))]
    {
        let _ = folder;
        None
    }
}

/// Open with `options`; the file ends up readable by the current user only.
/// On Windows the DACL is replaced right after opening, before any content is
/// written by the caller.
pub fn open_private(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).open(path)
    }
    #[cfg(windows)]
    {
        let file = options.open(path)?;
        restrict(path)?;
        Ok(file)
    }
}

/// Like [`open_private`], but never follows a symbolic link and fails when the
/// existing file belongs to, or can be read by, somebody else.
pub fn open_private_nofollow(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    let insecure = || io::Error::new(io::ErrorKind::PermissionDenied, "not an owner-only regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        #[cfg(target_os = "linux")]
        const NOFOLLOW: i32 = 0o400000;
        #[cfg(not(target_os = "linux"))]
        const NOFOLLOW: i32 = 0x100;
        let file = options.mode(0o600).custom_flags(NOFOLLOW).open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.uid() != crate::current_uid()? || meta.mode() & 0o077 != 0 {
            return Err(insecure());
        }
        Ok(file)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        let existed = path.symlink_metadata().is_ok();
        let file = options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(insecure());
        }
        if !existed {
            restrict(path)?;
        }
        if !crate::windows::acl::is_private(path)? {
            return Err(insecure());
        }
        Ok(file)
    }
}

/// Restrict an existing file to its owner (0600).
pub fn restrict(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(windows)]
    {
        crate::windows::acl::restrict(path, false)
    }
}

/// Restrict an existing directory, and what is created in it, to its owner (0700).
pub fn restrict_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    {
        crate::windows::acl::restrict(path, true)
    }
}

/// Like `Path::canonicalize`, without the `\\?\` prefix many Windows programs reject.
pub fn canonicalize(path: &Path) -> io::Result<std::path::PathBuf> {
    let full = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(text) = full.to_str() {
        if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
            return Ok(format!(r"\\{share}").into());
        }
        // Longer paths work only with the prefix.
        if let Some(plain) = text.strip_prefix(r"\\?\").filter(|p| p.as_bytes().get(1) == Some(&b':') && p.len() < 248) {
            return Ok(plain.into());
        }
    }
    Ok(full)
}

/// Keep the owner's read access only (0400, or the read-only attribute).
pub fn set_read_only(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o400))
    }
    #[cfg(windows)]
    {
        restrict(path)?;
        let mut permissions = std::fs::metadata(path)?.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(path, permissions)
    }
}

/// Whether only the current user (and the system itself) can access `path`.
pub fn is_private(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path)?;
        Ok(meta.uid() == crate::current_uid()? && meta.mode() & 0o077 == 0)
    }
    #[cfg(windows)]
    {
        crate::windows::acl::is_private(path)
    }
}

/// Flush a directory entry to disk. NTFS journals metadata and has no
/// directory fsync, so this does nothing on Windows.
pub fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return File::open(path)?.sync_all();
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Move a file or directory; fail instead of replacing `to`.
#[cfg(windows)]
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let (from, to) = (crate::windows::wide(from.as_os_str())?, crate::windows::wide(to.as_os_str())?);
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Create a symbolic link. Windows needs Developer Mode or administrator
/// rights for this and distinguishes file and directory links.
pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    {
        let resolved = link.parent().map_or_else(|| target.to_owned(), |p| p.join(target));
        if resolved.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn private_files_are_private_and_usable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        let mut file = open_private(OpenOptions::new().write(true).create_new(true), &path).unwrap();
        file.write_all(b"key").unwrap();
        drop(file);
        assert!(is_private(&path).unwrap());
        let mut text = String::new();
        File::open(&path).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "key");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn private_mode_survives_rename() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        open_private(OpenOptions::new().write(true).create_new(true), &a).unwrap();
        std::fs::rename(&a, &b).unwrap();
        assert!(is_private(&b).unwrap());
    }

    #[test]
    fn private_dir_is_inherited() {
        let dir = tempfile::tempdir().unwrap();
        restrict_dir(dir.path()).unwrap();
        assert!(is_private(dir.path()).unwrap());
        #[cfg(windows)]
        {
            std::fs::write(dir.path().join("child"), b"x").unwrap();
            assert!(is_private(&dir.path().join("child")).unwrap());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_file_shared_with_everyone_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared");
        std::fs::write(&path, b"x").unwrap();
        // S-1-1-0 is Everyone, independent of the Windows display language.
        let status = std::process::Command::new("icacls")
            .arg(&path).args(["/grant", "*S-1-1-0:R"])
            .stdout(std::process::Stdio::null()).status().unwrap();
        assert!(status.success());
        assert!(!is_private(&path).unwrap());
        assert!(open_private_nofollow(OpenOptions::new().append(true).create(true), &path).is_err());
        restrict(&path).unwrap();
        assert!(is_private(&path).unwrap());
    }
}
