//! Text written by programs from before Unicode.

use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_ACP};

/// Decode bytes in the code page the system uses for old programs.
pub fn from_system_code_page(bytes: &[u8]) -> String {
    let Ok(len) = i32::try_from(bytes.len()) else { return String::new(); };
    if len == 0 {
        return String::new();
    }
    let size = unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0) };
    let mut wide = vec![0u16; size.max(0) as usize];
    let written = unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), size) };
    String::from_utf16_lossy(&wide[..written.max(0) as usize])
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_text_stays_as_it_is() {
        assert_eq!(super::from_system_code_page(b"web server"), "web server");
        assert_eq!(super::from_system_code_page(b""), "");
        assert_eq!(super::from_system_code_page(b"\xd1\xe5").chars().count(), 2);
    }
}
