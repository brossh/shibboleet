//! Tells when Windows is locked.

use super::shell::ThreadLoop;
use std::cell::RefCell;
use std::io;
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, SetWindowLongPtrW, GWLP_WNDPROC, HWND_MESSAGE, WM_WTSSESSION_CHANGE,
    WTS_CONSOLE_DISCONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK,
};

thread_local! {
    static ON_LOCK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Calls back when the user locks Windows, switches to another user or leaves a
/// remote desktop session, until dropped.
pub struct LockWatch {
    thread: Option<(ThreadLoop, std::thread::JoinHandle<()>)>,
    #[cfg(test)]
    window: usize,
}

impl LockWatch {
    pub fn start(on_lock: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = move || {
            let window = match open_window() {
                Ok(window) => window,
                Err(error) => return drop(tx.send(Err(error))),
            };
            ON_LOCK.with(|slot| *slot.borrow_mut() = Some(Box::new(on_lock)));
            let registered = register(window);
            let failed = registered.is_err();
            let _ = tx.send(registered.map(|()| (ThreadLoop::current(), window as usize)));
            if !failed { ThreadLoop::run(|| {}); }
            unsafe {
                if !failed { WTSUnRegisterSessionNotification(window); }
                DestroyWindow(window);
            }
        };
        let handle = std::thread::Builder::new().name("brossh-lock-watch".into()).spawn(worker)?;
        let (thread, _window) = rx.recv().map_err(io::Error::other)??;
        Ok(Self { thread: Some((thread, handle)), #[cfg(test)] window: _window })
    }
}

impl Drop for LockWatch {
    fn drop(&mut self) {
        if let Some((thread, handle)) = self.thread.take() {
            thread.quit();
            let _ = handle.join();
        }
    }
}

/// Right after Windows starts the service behind this may not answer yet.
fn register(window: HWND) -> io::Result<()> {
    let mut tries = 0;
    loop {
        if unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) } != 0 { return Ok(()); }
        let error = io::Error::last_os_error();
        tries += 1;
        if tries == 5 { return Err(error); }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// An invisible window that only receives messages.
fn open_window() -> io::Result<HWND> {
    let class = super::wide("STATIC".as_ref())?;
    unsafe {
        let window = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
        if window.is_null() { return Err(io::Error::last_os_error()); }
        SetWindowLongPtrW(window, GWLP_WNDPROC, procedure as *const () as _);
        Ok(window)
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, reason: WPARAM, data: LPARAM) -> LRESULT {
    if message == WM_WTSSESSION_CHANGE && matches!(reason as u32, WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT) {
        // Unwinding out of a window procedure would end the program.
        let _ = std::panic::catch_unwind(|| ON_LOCK.with(|slot| if let Some(call) = &*slot.borrow() { call() }));
    }
    unsafe { DefWindowProcW(window, message, reason, data) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WTS_SESSION_UNLOCK};

    // The tests must not lock the computer they run on: Windows' own message is sent by hand.
    #[test]
    fn a_locked_session_is_reported_and_unlocking_is_not() {
        let (tx, rx) = std::sync::mpsc::channel();
        let watch = LockWatch::start(move || tx.send(()).unwrap()).unwrap();
        let send = |reason: u32| unsafe { SendMessageW(watch.window as HWND, WM_WTSSESSION_CHANGE, reason as WPARAM, 1); };
        send(WTS_SESSION_UNLOCK);
        assert!(rx.try_recv().is_err());
        for reason in [WTS_SESSION_LOCK, WTS_REMOTE_DISCONNECT, WTS_CONSOLE_DISCONNECT] {
            send(reason);
            rx.try_recv().unwrap();
        }
        drop(watch);
        assert!(rx.recv().is_err(), "nothing is left behind");
    }
}
