//! Network shares through the Windows SMB client.

use super::wide;
use std::io;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, NO_ERROR};
use windows_sys::Win32::NetworkManagement::NetManagement::{NetApiBufferFree, MAX_PREFERRED_LENGTH};
use windows_sys::Win32::NetworkManagement::WNet::{
    WNetAddConnection2W, WNetCancelConnection2W, CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_ANY,
    RESOURCETYPE_DISK,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetLogicalDrives, NetShareEnum, SHARE_INFO_1, STYPE_DEVICE, STYPE_DISKTREE, STYPE_IPC, STYPE_PRINTQ,
};

pub struct Login<'a> {
    pub username: &'a str,
    pub password: &'a str,
    /// Domain; empty and `WORKGROUP` mean an account of the server itself.
    pub domain: &'a str,
}

impl Login<'_> {
    /// `None` signs in as the current Windows user.
    pub fn account(&self) -> Option<String> {
        if self.username.is_empty() {
            None
        } else if self.domain.is_empty()
            || self.domain.eq_ignore_ascii_case("WORKGROUP")
            || self.username.contains(['\\', '@'])
        {
            Some(self.username.to_owned())
        } else {
            Some(format!("{}\\{}", self.domain, self.username))
        }
    }
}

/// The name of `host` in a UNC path. IPv6 addresses cannot contain colons there.
pub fn unc_host(host: &str) -> String {
    if host.contains(':') {
        format!("{}.ipv6-literal.net", host.replace(':', "-").replace('%', "s"))
    } else {
        host.to_owned()
    }
}

fn add(remote: &str, local: Option<&str>, kind: u32, login: &Login) -> io::Result<()> {
    let mut remote = wide(remote.as_ref())?;
    let mut local = local.map(|l| wide(l.as_ref())).transpose()?;
    let account = login.account().map(|a| wide(a.as_ref())).transpose()?;
    let mut password = account.is_some().then(|| wide(login.password.as_ref())).transpose()?;
    let status = unsafe {
        let mut resource: NETRESOURCEW = std::mem::zeroed();
        resource.dwType = kind;
        resource.lpRemoteName = remote.as_mut_ptr();
        resource.lpLocalName = local.as_mut().map_or(std::ptr::null_mut(), |l| l.as_mut_ptr());
        WNetAddConnection2W(
            &resource,
            password.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            account.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()),
            CONNECT_TEMPORARY,
        )
    };
    if let Some(password) = &mut password {
        for unit in password.iter_mut() {
            unsafe { std::ptr::write_volatile(unit, 0) };
        }
    }
    if status == NO_ERROR {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

/// Sign in to `\\host\share`. The connection belongs to the Windows session, so
/// files are then reachable through the returned UNC folder.
pub fn connect(host: &str, share: &str, login: &Login) -> io::Result<PathBuf> {
    let unc = format!("\\\\{}\\{share}", unc_host(host));
    add(&unc, None, RESOURCETYPE_DISK, login)?;
    Ok(PathBuf::from(unc + "\\"))
}

/// Connect a share as the last free drive letter, until sign-out.
pub fn map_drive(host: &str, share: &str, login: &Login) -> io::Result<PathBuf> {
    let used = unsafe { GetLogicalDrives() };
    let letter = ('D'..='Z')
        .rev()
        .find(|letter| used & (1 << (*letter as u32 - 'A' as u32)) == 0)
        .ok_or_else(|| io::Error::other("no free drive letter"))?;
    let drive = format!("{letter}:");
    add(&format!("\\\\{}\\{share}", unc_host(host)), Some(&drive), RESOURCETYPE_DISK, login)?;
    Ok(PathBuf::from(drive + "\\"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareKind {
    Disk,
    Printer,
    Device,
    Ipc,
}

/// Shares that `host` advertises: kind, name and comment.
pub fn shares(host: &str, login: &Login) -> io::Result<Vec<(ShareKind, String, String)>> {
    let server = format!("\\\\{}", unc_host(host));
    let ipc = format!("{server}\\IPC$");
    let connected = login.account().is_some();
    if connected {
        add(&ipc, None, RESOURCETYPE_ANY, login)?;
    }
    let result = enumerate(&server);
    if connected {
        // Without force: a share opened meanwhile keeps the connection.
        if let Ok(ipc) = wide(ipc.as_ref()) {
            unsafe { WNetCancelConnection2W(ipc.as_ptr(), 0, 0) };
        }
    }
    result
}

fn enumerate(server: &str) -> io::Result<Vec<(ShareKind, String, String)>> {
    unsafe fn text(mut p: *const u16) -> String {
        let mut out = Vec::new();
        while !p.is_null() && *p != 0 {
            out.push(*p);
            p = p.add(1);
        }
        String::from_utf16_lossy(&out)
    }
    let server = wide(server.as_ref())?;
    let mut out = Vec::new();
    let mut resume = 0u32;
    loop {
        let (mut buffer, mut read, mut total) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
        let status = unsafe {
            NetShareEnum(server.as_ptr(), 1, &mut buffer, MAX_PREFERRED_LENGTH, &mut read, &mut total, &mut resume)
        };
        if status != NO_ERROR && status != ERROR_MORE_DATA {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        if !buffer.is_null() {
            let rows = unsafe { std::slice::from_raw_parts(buffer.cast::<SHARE_INFO_1>(), read as usize) };
            for row in rows {
                // The high bits only mark administrative and temporary shares.
                let kind = match row.shi1_type & 0xff {
                    STYPE_DISKTREE => ShareKind::Disk,
                    STYPE_PRINTQ => ShareKind::Printer,
                    STYPE_DEVICE => ShareKind::Device,
                    STYPE_IPC => ShareKind::Ipc,
                    _ => continue,
                };
                out.push(unsafe { (kind, text(row.shi1_netname), text(row.shi1_remark)) });
            }
            unsafe { NetApiBufferFree(buffer.cast()) };
        }
        if status == NO_ERROR || read == 0 {
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_get_a_domain_only_when_one_is_meant() {
        let account = |username, domain| Login { username, password: "", domain }.account();
        assert_eq!(account("", "CORP"), None);
        assert_eq!(account("ann", "WORKGROUP").as_deref(), Some("ann"));
        assert_eq!(account("ann", "CORP").as_deref(), Some("CORP\\ann"));
        assert_eq!(account("ann@corp", "CORP").as_deref(), Some("ann@corp"));
        assert_eq!(unc_host("fe80::1"), "fe80--1.ipv6-literal.net");
        assert_eq!(unc_host("10.0.0.1"), "10.0.0.1");
    }
}
