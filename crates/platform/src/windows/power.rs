use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Power::{PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest};
use windows_sys::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};

/// Keeps the computer awake until dropped; `powercfg /requests` shows the reason.
pub struct SleepInhibitor(#[allow(dead_code)] OwnedHandle);

impl SleepInhibitor {
    pub fn new(reason: &str) -> io::Result<Self> {
        let mut text = super::wide(reason.as_ref())?;
        let context = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: text.as_mut_ptr() },
        };
        unsafe {
            let raw = PowerCreateRequest(&context);
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let handle = OwnedHandle::from_raw_handle(raw);
            if PowerSetRequest(handle.as_raw_handle(), PowerRequestSystemRequired) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }
    }
}
