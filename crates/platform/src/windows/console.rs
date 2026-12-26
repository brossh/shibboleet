//! Raw console input, like a Unix terminal in raw mode.

use std::io;
use windows_sys::Win32::System::Console::{
    GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE,
};

/// Restores the previous console modes when dropped.
pub struct RawConsole {
    input: u32,
    output: Option<u32>,
}

fn mode(stream: STD_HANDLE) -> Option<u32> {
    let mut mode = 0;
    (unsafe { GetConsoleMode(GetStdHandle(stream), &mut mode) } != 0).then_some(mode)
}

fn set(stream: STD_HANDLE, mode: u32) -> io::Result<()> {
    if unsafe { SetConsoleMode(GetStdHandle(stream), mode) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl RawConsole {
    /// Keys arrive one at a time, without echo, as terminal escape sequences.
    pub fn enter() -> io::Result<Self> {
        let input = mode(STD_INPUT_HANDLE).ok_or_else(io::Error::last_os_error)?;
        let raw = input & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
        set(STD_INPUT_HANDLE, raw | ENABLE_VIRTUAL_TERMINAL_INPUT)?;
        let output = mode(STD_OUTPUT_HANDLE);
        if let Some(mode) = output {
            // Old consoles lack this; plain text still works there.
            let _ = set(STD_OUTPUT_HANDLE, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
        }
        Ok(Self { input, output })
    }
}

impl Drop for RawConsole {
    fn drop(&mut self) {
        let _ = set(STD_INPUT_HANDLE, self.input);
        if let Some(mode) = self.output {
            let _ = set(STD_OUTPUT_HANDLE, mode);
        }
    }
}
