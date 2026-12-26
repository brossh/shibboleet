pub mod acl;
pub mod console;
pub mod harden;
pub mod job;
pub mod power;
pub mod registry;
pub mod session;
pub mod shell;
pub mod sid;
pub mod smb;
pub mod text;

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;

pub fn wide(text: &OsStr) -> io::Result<Vec<u16>> {
    let mut out: Vec<u16> = text.encode_wide().collect();
    if out.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "NUL in a name"));
    }
    out.push(0);
    Ok(out)
}
