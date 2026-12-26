//! Keeps other programs out of this process.
//!
//! This holds against programs without administrator rights. An administrator can switch on
//! the right to debug, and Windows then no longer looks at the access list of a process.

use super::{acl::Descriptor, sid::UserSid, wide};
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::Security::Authorization::{SetSecurityInfo, SE_KERNEL_OBJECT};
use windows_sys::Win32::Security::Cryptography::{CryptProtectMemory, CryptUnprotectMemory, CRYPTPROTECTMEMORY_SAME_PROCESS};
use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION};
use windows_sys::Win32::System::ErrorReporting::{WerSetFlags, WER_FAULT_REPORTING_FLAG_NOHEAP};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::ProcessStatus::{K32EnumProcessModules, K32GetModuleFileNameExW};
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy, SetProcessMitigationPolicy,
};

fn done(ok: i32) -> io::Result<()> { if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) } }

/// Everything that needs no knowledge of our own files. Says what Windows refused.
pub fn process() -> Vec<String> {
    let mut refused = Vec::new();
    let mut step = |what: &str, result: io::Result<()>| if let Err(error) = result { refused.push(format!("{what}: {error}")) };
    // No libraries from the network or written by programs of low trust, and those of
    // Windows from Windows. Started from a share, our own ones do come from the network.
    let remote = std::env::current_exe().and_then(|exe| exe.canonicalize()).is_ok_and(|exe| exe.to_string_lossy().starts_with(r"\\?\UNC\"));
    step("libraries", policy(ProcessImageLoadPolicy, if remote { 0b110 } else { 0b111 }));
    // Window hooks, AppInit_DLLs and old input methods bring foreign code into every window.
    step("hooks", policy(ProcessExtensionPointDisablePolicy, 1));
    step("crash reports", match unsafe { WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP) } { 0 => Ok(()), code => Err(io::Error::from_raw_os_error(code)) });
    step("access", close_access());
    refused
}

fn policy(which: i32, flags: u32) -> io::Result<()> {
    done(unsafe { SetProcessMitigationPolicy(which, (&raw const flags).cast(), size_of::<u32>()) })
}

/// Other programs of the same person may see that we run and end us, no more: not read or
/// write our memory, start a thread in it or copy our handles. "OW" keeps the owner from
/// giving these rights back.
fn close_access() -> io::Result<()> {
    const SEE_AND_END: u32 = 0x0010_1001;
    let user = UserSid::current()?.to_sddl()?;
    let descriptor = Descriptor::from_sddl(&format!("D:P(A;;{SEE_AND_END:#x};;;{user})(A;;{SEE_AND_END:#x};;;BA)(A;;{SEE_AND_END:#x};;;SY)(A;;RC;;;OW)"))?;
    let dacl = descriptor.owner_and_dacl()?.1;
    let status = unsafe {
        SetSecurityInfo(GetCurrentProcess(), SE_KERNEL_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(), std::ptr::null_mut(), dacl, std::ptr::null())
    };
    if status == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(status as i32)) }
}

/// From now on a library named without its folder comes from Windows only.
pub fn only_system_libraries() -> io::Result<()> {
    done(unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) })
}

/// Load one library by its full path; what it needs comes from its folder or from Windows.
pub fn load(path: &Path) -> io::Result<Library> {
    let name = wide(path.as_os_str())?;
    let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() { Err(io::Error::last_os_error()) } else { Ok(Library(module)) }
}

/// A loaded library; it stays until the program ends.
pub struct Library(HMODULE);

impl Library {
    /// OpenSSL reads a settings file, which can name further libraries to load, from the folder
    /// it was built for. On another computer anybody may be able to create that folder.
    pub fn openssl_without_settings_file(&self) -> bool {
        const NO_LOAD_CONFIG: u64 = 0x80;
        let Some(init) = (unsafe { GetProcAddress(self.0, c"OPENSSL_init_crypto".as_ptr().cast()) }) else { return false };
        // int OPENSSL_init_crypto(uint64_t, const OPENSSL_INIT_SETTINGS *)
        let init: unsafe extern "C" fn(u64, *const core::ffi::c_void) -> i32 = unsafe { std::mem::transmute(init) };
        unsafe { init(NO_LOAD_CONFIG, std::ptr::null()) == 1 }
    }
}

/// Whether only administrators and Windows can put a file there: the folders of Windows and
/// of installed programs, without the ones in them that are open to everybody.
pub fn is_protected_place(path: &Path) -> bool {
    let lower = |path: &Path| path.to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
    let path = lower(path);
    let within = |folder: &Path| path.strip_prefix(&lower(folder)).is_some_and(|rest| rest.starts_with('\\'));
    // Asked from Windows, not from variables that whoever starts us can set.
    let mut name = [0u16; 260];
    let length = unsafe { GetSystemWindowsDirectoryW(name.as_mut_ptr(), name.len() as u32) } as usize;
    let windows = PathBuf::from(OsString::from_wide(&name[..length.min(name.len())]));
    let drive = windows.parent().unwrap_or(Path::new("C:\\"));
    let open = ["Temp", "Tasks", "Tracing", r"System32\Tasks", r"System32\spool\drivers\color"];
    (within(&windows) && !open.iter().any(|folder| within(&windows.join(folder))))
        || within(&drive.join("Program Files")) || within(&drive.join("Program Files (x86)"))
}

/// The files of all libraries in this process.
pub fn libraries() -> Vec<PathBuf> {
    let process = unsafe { GetCurrentProcess() };
    let mut modules: Vec<HMODULE> = vec![std::ptr::null_mut(); 1024];
    let mut bytes = 0;
    let size = |count: usize| (count * size_of::<HMODULE>()) as u32;
    if unsafe { K32EnumProcessModules(process, modules.as_mut_ptr(), size(modules.len()), &mut bytes) } == 0 { return Vec::new(); }
    modules.truncate(bytes as usize / size_of::<HMODULE>());
    let mut name = vec![0u16; 32768];
    modules.into_iter().filter_map(|module| {
        let length = unsafe { K32GetModuleFileNameExW(process, module, name.as_mut_ptr(), name.len() as u32) } as usize;
        (length > 0).then(|| PathBuf::from(OsString::from_wide(&name[..length])))
    }).collect()
}

pub(crate) fn crypt_memory(secret: &mut [u8], seal: bool) -> bool {
    if secret.is_empty() || !secret.len().is_multiple_of(16) { return false; }
    let (at, length) = (secret.as_mut_ptr().cast(), secret.len() as u32);
    let work = if seal { CryptProtectMemory } else { CryptUnprotectMemory };
    unsafe { work(at, length, CRYPTPROTECTMEMORY_SAME_PROCESS) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::OpenProcess;

    /// PowerShell run by an administrator switches the right to debug on, and its children get it.
    fn without_the_right_to_debug() {
        use windows_sys::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES};
        use windows_sys::Win32::System::Threading::OpenProcessToken;
        unsafe {
            let mut token = std::ptr::null_mut();
            assert_ne!(OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token), 0);
            // Only this one: without the others not even a socket can be had.
            let mut off: TOKEN_PRIVILEGES = std::mem::zeroed();
            off.PrivilegeCount = 1;
            let name = wide("SeDebugPrivilege".as_ref()).expect("a name");
            assert_ne!(LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut off.Privileges[0].Luid), 0);
            assert_ne!(AdjustTokenPrivileges(token, 0, &off, 0, std::ptr::null_mut(), std::ptr::null_mut()), 0);
            CloseHandle(token);
        }
    }

    /// The other half of the next test: a process that closes itself and waits.
    #[test]
    #[ignore = "started by another test"]
    fn a_closed_process() {
        without_the_right_to_debug();
        assert_eq!(process(), Vec::<String>::new());
        // Our own work goes on: a copied socket, another program, a file.
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("a socket");
        let client = std::net::TcpStream::connect(server.local_addr().expect("an address")).expect("a connection");
        let mut other = server.accept().expect("the other end").0;
        let copy = crate::copy_stream(&client).expect("a copy of a socket");
        drop(client);
        std::io::Write::write_all(&mut &copy, b"copied").expect("sent");
        copy.shutdown(std::net::Shutdown::Both).expect("hung up");
        let mut text = String::new();
        std::io::Read::read_to_string(&mut other, &mut text).expect("received");
        assert_eq!(text, "copied");
        assert!(std::process::Command::new("cmd").args(["/c", "exit 0"]).status().expect("a program").success());
        println!("closed");
        std::io::stdin().read_line(&mut String::new()).expect("a line");
    }

    #[test]
    fn others_can_neither_read_nor_change_a_closed_process() {
        use std::io::{BufRead, Write};
        use std::process::{Command, Stdio};
        without_the_right_to_debug();
        let mut child = Command::new(std::env::current_exe().expect("exe")).args(["--ignored", "--nocapture", "--exact", "windows::harden::tests::a_closed_process"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("child");
        let mut lines = std::io::BufReader::new(child.stdout.take().expect("output")).lines();
        assert!(lines.any(|line| line.expect("line").contains("closed")), "it did not close itself");
        let opened = |rights: u32| unsafe {
            let handle = OpenProcess(rights, 0, child.id());
            if !handle.is_null() { CloseHandle(handle); }
            !handle.is_null()
        };
        // Read memory, write memory, work on it, start a thread, copy handles, change the access list.
        let denied: Vec<_> = [0x10, 0x20, 0x8, 0x2, 0x40, 0x4_0000].into_iter().map(|rights| (rights, opened(rights))).collect();
        let seen = opened(0x1000);
        child.stdin.take().expect("input").write_all(b"\n").expect("end");
        assert!(child.wait().expect("end").success());
        assert!(denied.iter().all(|(_, open)| !open), "{denied:x?}");
        assert!(seen, "it has to stay visible");
    }

    #[test]
    fn a_secret_is_unreadable_until_it_is_opened() {
        let mut secret = *b"0123456789abcdef0123456789abcdef";
        assert!(crypt_memory(&mut secret, true));
        assert_ne!(&secret, b"0123456789abcdef0123456789abcdef");
        assert!(crypt_memory(&mut secret, false));
        assert_eq!(&secret, b"0123456789abcdef0123456789abcdef");
        assert!(!crypt_memory(&mut [0; 15], true));
    }

    #[test]
    fn only_folders_of_administrators_count_as_protected() {
        for (path, yes) in [
            (r"C:\WINDOWS\system32\dwmapi.dll", true), (r"C:\Program Files\Git\x.dll", true), (r"C:\Program Files (x86)\A\x.dll", true),
            (r"C:\Windows\Temp\x.dll", false), (r"C:\Users\a\x.dll", false), (r"C:\WindowsX\x.dll", false), (r"C:\ProgramData\x.dll", false),
        ] {
            assert_eq!(is_protected_place(Path::new(path)), yes, "{path}");
        }
    }

    #[test]
    fn the_libraries_of_this_process_are_listed() {
        assert!(libraries().iter().any(|path| path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("kernel32.dll"))));
    }
}
