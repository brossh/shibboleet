use std::{io, path::Path};
#[cfg(target_os = "linux")]
use std::{ffi::CString, os::unix::ffi::OsStrExt};

pub(crate) fn clipboard() -> egui_winit::clipboard::Clipboard {

    unsafe { egui_winit::clipboard::Clipboard::new(None) }
}

/// Map a system font read-only. Installed fonts are not rewritten in place.
#[cfg(windows)]
pub(crate) fn map_file(path: &Path) -> Option<memmap2::Mmap> {
    let file = std::fs::File::open(path).ok()?;
    unsafe { memmap2::Mmap::map(&file) }.ok()
}

/// Rename, but only if nothing has the new name.
#[cfg(target_os = "linux")]
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let source = CString::new(from.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source path contains NUL"))?;
    let destination = CString::new(to.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "destination path contains NUL"))?;
    let result = unsafe {
        nix::libc::syscall(
            nix::libc::SYS_renameat2,
            nix::libc::AT_FDCWD,
            source.as_ptr(),
            nix::libc::AT_FDCWD,
            destination.as_ptr(),
            nix::libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 { return Ok(()); }
    let error = io::Error::last_os_error();
    // Not every file system can do that, such as some over the network.
    if matches!(error.raw_os_error(), Some(nix::libc::EINVAL | nix::libc::ENOSYS)) { return rename_if_free(from, to); }
    Err(error)
}

/// For systems that cannot look and rename in one step.
#[cfg(not(windows))]
fn rename_if_free(source: &Path, destination: &Path) -> io::Result<()> {
    if destination.symlink_metadata().is_ok() { return Err(io::ErrorKind::AlreadyExists.into()); }
    std::fs::rename(source, destination)
}

#[cfg(windows)]
pub(crate) fn rename_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    platform::fs::rename_no_replace(source, destination)
}

#[cfg(not(any(target_os = "linux", windows)))]
pub(crate) fn rename_no_replace(source: &Path, destination: &Path) -> io::Result<()> { rename_if_free(source, destination) }
