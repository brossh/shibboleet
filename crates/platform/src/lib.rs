//! Operating-system layer shared by the Shibboleet crates.
//!
//! Unix keeps its native primitives (mode bits, Unix sockets). Windows gets
//! equivalents with the same guarantees: a protected DACL instead of 0600 and
//! an owner-only named pipe instead of a 0600 socket.

pub mod dirs;
pub mod fs;
pub mod ipc;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{harden, console::RawConsole, job::Job, power::SleepInhibitor, registry, session::LockWatch, shell, smb, text};

use std::io;

/// Numeric id of the current user: the uid on Unix, the last sub-authority
/// (RID) of the user SID on Windows. Informational on Windows; access checks
/// there compare full SIDs.
pub fn current_uid() -> io::Result<u32> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").map(|m| m.uid())
    }
    #[cfg(windows)]
    {
        windows::sid::UserSid::current().map(|sid| sid.rid())
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

/// A second handle for a connection. That of the standard library opens our own process by
/// its number for this, which `harden` forbids to everybody.
pub fn copy_stream(stream: &std::net::TcpStream) -> io::Result<std::net::TcpStream> {
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsRawSocket, BorrowedHandle, FromRawSocket, IntoRawHandle};
        let handle = unsafe { BorrowedHandle::borrow_raw(stream.as_raw_socket() as _) }.try_clone_to_owned()?;
        Ok(unsafe { std::net::TcpStream::from_raw_socket(handle.into_raw_handle() as _) })
    }
    #[cfg(not(windows))]
    { stream.try_clone() }
}

/// Encrypt a secret where it lies, with a key that only Windows has and that is gone after a
/// restart: a copy of the memory, a crash dump or the page file then holds nothing of use.
/// The length must be a multiple of 16. False: it is unchanged (always so on other systems).
pub fn seal_memory(secret: &mut [u8]) -> bool {
    #[cfg(windows)]
    { windows::harden::crypt_memory(secret, true) }
    #[cfg(not(windows))]
    { let _ = secret; false }
}

/// Undo [`seal_memory`]; only the same process can.
pub fn open_memory(secret: &mut [u8]) -> bool {
    #[cfg(windows)]
    { windows::harden::crypt_memory(secret, false) }
    #[cfg(not(windows))]
    { let _ = secret; false }
}

/// Fill `buffer` from the operating system's secure random generator.
pub fn random(buffer: &mut [u8]) -> io::Result<()> {
    getrandom::fill(buffer).map_err(|error| io::Error::other(error.to_string()))
}

pub fn hostname() -> Option<String> {
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(not(windows))]
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").ok();
    name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty())
}
