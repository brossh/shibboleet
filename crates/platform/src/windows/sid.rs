use std::io;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    EqualSid, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsWellKnownSid, TokenUser,
    WinBuiltinAdministratorsSid, WinLocalSystemSid, PSID, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// SID of the user this process runs as.
pub struct UserSid {
    // u64 keeps the TOKEN_USER at the start of the buffer aligned.
    buffer: Vec<u64>,
}

impl UserSid {
    pub fn current() -> io::Result<Self> {
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut len = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
            let mut buffer = vec![0u64; (len as usize).div_ceil(8).max(1)];
            let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), len, &mut len);
            let error = io::Error::last_os_error();
            CloseHandle(token);
            if ok == 0 {
                return Err(error);
            }
            Ok(Self { buffer })
        }
    }

    pub fn as_psid(&self) -> PSID {
        unsafe { (*self.buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    pub fn rid(&self) -> u32 {
        unsafe {
            let count = *GetSidSubAuthorityCount(self.as_psid());
            *GetSidSubAuthority(self.as_psid(), u32::from(count) - 1)
        }
    }

    /// # Safety
    /// `other` must point to a valid SID.
    pub unsafe fn is(&self, other: PSID) -> bool {
        EqualSid(self.as_psid(), other) != 0
    }

    pub fn to_sddl(&self) -> io::Result<String> {
        unsafe {
            let mut text: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(self.as_psid(), &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(out)
        }
    }
}

/// The operating system itself: these principals can take ownership of any
/// file anyway, like root on Unix.
///
/// # Safety
/// `sid` must point to a valid SID.
pub unsafe fn is_system(sid: PSID) -> bool {
    IsWellKnownSid(sid, WinLocalSystemSid) != 0 || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
}
