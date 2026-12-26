use super::{sid, sid::UserSid, wide};
use std::io;
use std::path::Path;
use windows_sys::Win32::Foundation::{LocalFree, ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetAce, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID,
};

/// A security descriptor allocated by the system from an SDDL string.
pub struct Descriptor(PSECURITY_DESCRIPTOR);
unsafe impl Send for Descriptor {}
unsafe impl Sync for Descriptor {}

impl Descriptor {
    pub fn from_sddl(sddl: &str) -> io::Result<Self> {
        let text = wide(sddl.as_ref())?;
        let mut out: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // 1 = SDDL_REVISION_1
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), 1, &mut out, std::ptr::null_mut())
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(out))
    }

    pub fn as_ptr(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }

    pub(super) fn owner_and_dacl(&self) -> io::Result<(PSID, *mut ACL)> {
        let (mut owner, mut dacl): (PSID, *mut ACL) = (std::ptr::null_mut(), std::ptr::null_mut());
        let (mut present, mut defaulted) = (0, 0);
        unsafe {
            if GetSecurityDescriptorOwner(self.0, &mut owner, &mut defaulted) == 0
                || GetSecurityDescriptorDacl(self.0, &mut present, &mut dacl, &mut defaulted) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok((owner, if present != 0 { dacl } else { std::ptr::null_mut() }))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// Make the current user the owner and replace the DACL with one that grants
/// access to that user and SYSTEM only, without inheritance from the parent.
pub fn restrict(path: &Path, directory: bool) -> io::Result<()> {
    let user = UserSid::current()?.to_sddl()?;
    let inherit = if directory { "OICI" } else { "" };
    let descriptor = Descriptor::from_sddl(&format!("O:{user}D:P(A;{inherit};FA;;;{user})(A;{inherit};FA;;;SY)"))?;
    let (owner, dacl) = descriptor.owner_and_dacl()?;
    let name = wide(path.as_os_str())?;
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            owner,
            std::ptr::null_mut(),
            dacl,
            std::ptr::null(),
        )
    };
    match status {
        0 => Ok(()),
        // FAT/exFAT drives have no ACLs, as vfat has no modes on Linux.
        ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

pub fn is_private(path: &Path) -> io::Result<bool> {
    let user = UserSid::current()?;
    let name = wide(path.as_os_str())?;
    let (mut owner, mut dacl): (PSID, *mut ACL) = (std::ptr::null_mut(), std::ptr::null_mut());
    let mut raw: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut raw,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _descriptor = Descriptor(raw);
    let trusted = |sid: PSID| unsafe { !sid.is_null() && (user.is(sid) || sid::is_system(sid)) };
    // No DACL at all means full access for everyone.
    if !trusted(owner) || dacl.is_null() {
        return Ok(false);
    }
    const ALLOWED: u8 = 0;
    const DENIED: u8 = 1;
    for index in 0..unsafe { (*dacl).AceCount } {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        if unsafe { GetAce(dacl, u32::from(index), &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        match header.AceType {
            DENIED => {}
            ALLOWED => {
                let sid = unsafe { std::ptr::addr_of_mut!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart) };
                if !trusted(sid.cast()) {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}
