//! Explorer integration.

use super::wide;
use std::io;
use std::path::Path;
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MessageBoxW, MB_ICONERROR, MB_OK, PeekMessageW, PostThreadMessageW, TranslateMessage, MSG, PM_NOREMOVE, WM_APP,
    WM_QUIT,
};
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
    SHChangeNotify, SHOpenWithDialog, OAIF_EXEC, OAIF_HIDE_REGISTRATION, OPENASINFO, SHCNE_ASSOCCHANGED,
    SHCNF_IDLIST,
};

/// Say why the program does not start, when it has no window of its own yet.
pub fn error_box(title: &str, text: &str) {
    let (Ok(title), Ok(text)) = (wide(title.as_ref()), wide(text.as_ref())) else { return };
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// Delete files and folders the way Explorer does: into the Recycle Bin where the drive has one.
pub fn recycle(paths: &[std::path::PathBuf]) -> io::Result<()> {
    let mut list: Vec<u16> = Vec::new();
    for path in paths {
        // A relative name would go past the Recycle Bin, and `*` or `?` would match other files.
        if !path.is_absolute() || path.as_os_str().to_string_lossy().contains(['*', '?']) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("not a full path: {}", path.display())));
        }
        list.extend(wide(path.as_os_str())?);
    }
    if list.is_empty() { return Ok(()); }
    list.push(0);
    let mut operation: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    operation.wFunc = FO_DELETE;
    operation.pFrom = list.as_ptr();
    operation.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
    let result = unsafe { SHFileOperationW(&mut operation) };
    if result != 0 {
        return Err(io::Error::other(format!("Windows could not delete it (code {result:#x}); it may be open in another program or need other rights")));
    }
    if operation.fAnyOperationsAborted != 0 { return Err(io::Error::other("Windows left some of the files where they are")); }
    Ok(())
}

/// Ask which application should open `path`, then start it. Blocks while the
/// dialog is open; closing it without a choice is not an error.
pub fn open_with(path: &Path) -> io::Result<()> {
    const CANCELLED: i32 = 0x8007_04C7_u32 as i32;
    let file = wide(path.as_os_str())?;
    let info = OPENASINFO {
        pcszFile: file.as_ptr(),
        pcszClass: std::ptr::null(),
        oaifInFlags: OAIF_EXEC | OAIF_HIDE_REGISTRATION,
    };
    let result = unsafe {
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let result = SHOpenWithDialog(std::ptr::null_mut(), &info);
        if com >= 0 {
            CoUninitialize();
        }
        result
    };
    if result >= 0 || result == CANCELLED {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result))
    }
}

/// Message loop of one thread, controlled from others.
#[derive(Clone, Copy)]
pub struct ThreadLoop(u32);

const WAKE: u32 = WM_APP + 0x42;

impl ThreadLoop {
    /// The calling thread, ready to receive `wake` and `quit`.
    pub fn current() -> Self {
        unsafe {
            // A thread has no message queue until it first asks for messages.
            let mut message = std::mem::zeroed();
            PeekMessageW(&mut message, std::ptr::null_mut(), WM_APP, WM_APP, PM_NOREMOVE);
            Self(GetCurrentThreadId())
        }
    }

    /// Dispatch messages until `quit`; `on_wake` runs for every `wake`.
    pub fn run(mut on_wake: impl FnMut()) {
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                if message.hwnd.is_null() && message.message == WAKE {
                    on_wake();
                    continue;
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    pub fn wake(&self) {
        unsafe { PostThreadMessageW(self.0, WAKE, 0, 0) };
    }

    pub fn quit(&self) {
        unsafe { PostThreadMessageW(self.0, WM_QUIT, 0, 0) };
    }
}

pub fn beep() {
    unsafe { MessageBeep(0) };
}

/// Tell Explorer that file associations changed.
pub fn associations_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
}

/// Let a program without its own console print to the terminal it was started
/// from. Does nothing when there is none.
pub fn attach_parent_console() {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_loop_wakes_and_quits() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (woken_tx, woken) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tx.send(ThreadLoop::current()).unwrap();
            ThreadLoop::run(|| woken_tx.send(()).unwrap());
        });
        let control = rx.recv().unwrap();
        control.wake();
        woken.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        control.quit();
        thread.join().unwrap();
    }
}
