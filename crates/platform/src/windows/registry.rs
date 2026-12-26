//! String values under `HKEY_CURRENT_USER`.

use super::wide;
use std::io;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteTreeW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER,
    KEY_ENUMERATE_SUB_KEYS, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};

fn check(status: u32) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

/// Read a string; an empty `name` is the key's default value.
pub fn get(key: &str, name: &str) -> io::Result<Option<String>> {
    let (key, name) = (wide(key.as_ref())?, wide(name.as_ref())?);
    let mut buffer = vec![0u16; 512];
    loop {
        let mut bytes = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        match status {
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA => buffer.resize((bytes as usize / 2 + 1).max(buffer.len() * 2), 0),
            status => {
                check(status)?;
                let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
                return Ok(Some(String::from_utf16_lossy(&buffer[..len])));
            }
        }
    }
}

/// Read a number.
pub fn get_u32(key: &str, name: &str) -> io::Result<Option<u32>> {
    let (key, name) = (wide(key.as_ref())?, wide(name.as_ref())?);
    let (mut value, mut bytes) = (0u32, 4u32);
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut bytes,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => Ok(None),
        status => check(status).map(|()| Some(value)),
    }
}

/// The names of the keys directly below `key`; none when it does not exist.
pub fn subkeys(key: &str) -> io::Result<Vec<String>> {
    let key = wide(key.as_ref())?;
    let mut handle: HKEY = std::ptr::null_mut();
    match unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_ENUMERATE_SUB_KEYS, &mut handle) } {
        ERROR_FILE_NOT_FOUND => return Ok(Vec::new()),
        status => check(status)?,
    }
    let mut names = Vec::new();
    let result = loop {
        // A key name has at most 255 characters.
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                handle,
                names.len() as u32,
                name.as_mut_ptr(),
                &mut len,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        match status {
            ERROR_NO_MORE_ITEMS => break Ok(names),
            ERROR_SUCCESS => names.push(String::from_utf16_lossy(&name[..len as usize])),
            status => break check(status).map(|()| Vec::new()),
        }
    };
    unsafe { RegCloseKey(handle) };
    result
}

/// Write a string, creating the key if needed. Returns whether it changed.
pub fn set(key: &str, name: &str, value: &str) -> io::Result<bool> {
    if get(key, name)?.as_deref() == Some(value) {
        return Ok(false);
    }
    let (key, name, value) = (wide(key.as_ref())?, wide(name.as_ref())?, wide(value.as_ref())?);
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        )
    })?;
    Ok(true)
}

/// Delete a key with everything below it.
pub fn delete_tree(key: &str) -> io::Result<()> {
    let key = wide(key.as_ref())?;
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        status => check(status),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip_and_report_changes() {
        let key = format!("Software\\brossh-test-{}", std::process::id());
        assert_eq!(get(&key, "").unwrap(), None);
        assert!(set(&key, "", "first").unwrap());
        assert!(!set(&key, "", "first").unwrap());
        let long = "д".repeat(3000);
        assert!(set(&key, "long", &long).unwrap());
        assert_eq!(get(&key, "").unwrap().as_deref(), Some("first"));
        assert_eq!(get(&key, "long").unwrap(), Some(long));
        assert_eq!(get_u32(&key, "missing").unwrap(), None);
        assert!(set(&format!("{key}\\one"), "", "x").unwrap());
        assert_eq!(subkeys(&key).unwrap(), ["one"]);
        delete_tree(&key).unwrap();
        assert_eq!(get(&key, "").unwrap(), None);
        assert!(subkeys(&key).unwrap().is_empty());
    }
}
