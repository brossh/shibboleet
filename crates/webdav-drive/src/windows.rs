//! Drive letters through the WebDAV client that is part of Windows.
//!
//! Nothing here changes the registry or a service. Windows itself starts its
//! WebClient service when a program connects to a WebDAV address.

use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_ASSIGNED, ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME, ERROR_DEVICE_ALREADY_REMEMBERED,
    ERROR_FILE_NOT_FOUND, ERROR_NOT_CONNECTED, ERROR_NO_NETWORK, ERROR_NO_NET_OR_BAD_PATH, ERROR_SERVICE_DISABLED,
    NO_ERROR,
};
use windows_sys::Win32::NetworkManagement::WNet::{
    WNetAddConnection2W, WNetCancelConnection2W, WNetGetConnectionW, CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_DISK,
};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};

use crate::{Error, Result};

const SERVICE: &str = "SYSTEM\\CurrentControlSet\\Services\\WebClient";
const DISABLED: u32 = 4;
/// What Windows uses when the registry does not say.
const DEFAULT_SIZE_LIMIT: u32 = 50_000_000;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn number(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let (mut value, mut size) = (0u32, 4u32);
    let status = unsafe {
        let value = (&mut value as *mut u32).cast();
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, null_mut(), value, &mut size)
    };
    (status == NO_ERROR).then_some(value)
}

/// The name of the network provider, NUL included; it differs by language.
fn provider() -> Option<Vec<u16>> {
    let (key, name) = (wide(&format!("{SERVICE}\\NetworkProvider")), wide("Name"));
    let mut value = vec![0u16; 256];
    let mut size = (value.len() * 2) as u32;
    let status = unsafe {
        let value = value.as_mut_ptr().cast();
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), value, &mut size)
    };
    (status == NO_ERROR && value[0] != 0).then_some(value)
}

/// Whether the WebClient service is there and may start.
pub fn available() -> Result<()> {
    match number(SERVICE, "Start") {
        None => Err(Error::ServiceMissing),
        Some(DISABLED) => Err(Error::ServiceDisabled),
        Some(_) => Ok(()),
    }
}

pub fn size_limit() -> Option<u64> {
    number(SERVICE, "Start")?;
    let limit = number(&format!("{SERVICE}\\Parameters"), "FileSizeLimitInBytes").unwrap_or(DEFAULT_SIZE_LIMIT);
    Some(limit.into())
}

fn is_free(letter: char) -> bool {
    let used = unsafe { GetLogicalDrives() };
    used & (1 << (letter as u32 - 'A' as u32)) == 0
}

/// Connect `share` as `letter`, or as the last free letter.
pub fn map(share: &str, letter: Option<char>) -> Result<char> {
    available()?;
    if let Some(letter) = letter {
        let letter = letter.to_ascii_uppercase();
        if !letter.is_ascii_uppercase() || !is_free(letter) {
            return Err(Error::LetterInUse(letter));
        }
        return match add(share, letter) {
            NO_ERROR => Ok(letter),
            ERROR_ALREADY_ASSIGNED | ERROR_DEVICE_ALREADY_REMEMBERED => Err(Error::LetterInUse(letter)),
            code => Err(explain(code)),
        };
    }
    for letter in ('D'..='Z').rev().filter(|letter| is_free(*letter)) {
        match add(share, letter) {
            NO_ERROR => return Ok(letter),
            // Taken in the meantime, or kept for a share that is offline.
            ERROR_ALREADY_ASSIGNED | ERROR_DEVICE_ALREADY_REMEMBERED => {}
            code => return Err(explain(code)),
        }
    }
    Err(Error::NoFreeLetter)
}

fn explain(code: u32) -> Error {
    match code {
        ERROR_SERVICE_DISABLED => Error::ServiceDisabled,
        code => Error::Windows(code),
    }
}

fn add(share: &str, letter: char) -> u32 {
    let mut status = NO_ERROR;
    // The first connection starts the service, which can take a moment.
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        status = add_once(share, letter);
        let starting = [ERROR_NO_NET_OR_BAD_PATH, ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME, ERROR_NO_NETWORK];
        if !starting.contains(&status) {
            break;
        }
    }
    status
}

fn add_once(share: &str, letter: char) -> u32 {
    let (mut share, mut local) = (wide(share), wide(&format!("{letter}:")));
    let mut provider = provider();
    let resource = NETRESOURCEW {
        dwScope: 0,
        dwType: RESOURCETYPE_DISK,
        dwDisplayType: 0,
        dwUsage: 0,
        lpLocalName: local.as_mut_ptr(),
        lpRemoteName: share.as_mut_ptr(),
        lpComment: null_mut(),
        lpProvider: provider.as_mut().map_or(null_mut(), |name| name.as_mut_ptr()),
    };
    // Temporary: Windows does not try to connect it again after a restart.
    unsafe { WNetAddConnection2W(&resource, null(), null(), CONNECT_TEMPORARY) }
}

/// Where `letter` leads, if it is a network drive.
pub fn target(letter: char) -> Option<String> {
    let local = wide(&format!("{letter}:"));
    let mut remote = vec![0u16; 1024];
    let mut len = remote.len() as u32;
    if unsafe { WNetGetConnectionW(local.as_ptr(), remote.as_mut_ptr(), &mut len) } != NO_ERROR {
        return None;
    }
    let end = remote.iter().position(|unit| *unit == 0).unwrap_or(remote.len());
    Some(String::from_utf16_lossy(&remote[..end]))
}

/// Disconnect `letter`, but only while it still leads to `share`.
pub fn unmap(share: &str, letter: char) -> Result<()> {
    if !target(letter).is_some_and(|target| target.eq_ignore_ascii_case(share)) {
        return Ok(());
    }
    let local = wide(&format!("{letter}:"));
    // Politely first. An open window or folder on the drive needs force.
    let mut status = unsafe { WNetCancelConnection2W(local.as_ptr(), 0, 0) };
    if status != NO_ERROR {
        status = unsafe { WNetCancelConnection2W(local.as_ptr(), 0, 1) };
    }
    match status {
        NO_ERROR | ERROR_NOT_CONNECTED => Ok(()),
        code => Err(Error::Unmap(letter, code)),
    }
}

/// A short reason for the error numbers a person is likely to meet.
pub fn reason(code: u32) -> String {
    match code {
        ERROR_ACCESS_DENIED => "access was denied".into(),
        ERROR_BAD_NET_NAME | ERROR_BAD_NETPATH | ERROR_NO_NET_OR_BAD_PATH | ERROR_NO_NETWORK | ERROR_FILE_NOT_FOUND => {
            format!("the WebClient service did not find the folder, error {code}")
        }
        code => format!("Windows error {code}"),
    }
}
