use std::io::{self, IsTerminal, Read};
use tokio::sync::{mpsc, Mutex};

/// Standard input for interactive use. Windows cannot poll a console, so a
/// thread reads it; that thread ends with the process.
pub(crate) struct Input {
    chunks: Mutex<(mpsc::Receiver<io::Result<Vec<u8>>>, Vec<u8>)>,
    _raw: Option<platform::RawConsole>,
    pub(crate) terminal: bool,
}

impl Input {
    pub(crate) fn new() -> io::Result<Self> {
        let terminal = io::stdin().is_terminal();
        let raw = terminal.then(platform::RawConsole::enter).transpose()?;
        let (tx, rx) = mpsc::channel(16);
        std::thread::Builder::new().name("stdin".into()).spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                let chunk = match io::stdin().lock().read(&mut buffer) {
                    Ok(0) => return,
                    Ok(n) => Ok(buffer[..n].to_vec()),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => Err(error),
                };
                let failed = chunk.is_err();
                if tx.blocking_send(chunk).is_err() || failed {
                    return;
                }
            }
        })?;
        Ok(Self { chunks: Mutex::new((rx, Vec::new())), _raw: raw, terminal })
    }

    /// Returns 0 at the end of input. Safe to cancel: nothing read is lost.
    pub(crate) async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let (rx, rest) = &mut *self.chunks.lock().await;
        if rest.is_empty() {
            match rx.recv().await {
                Some(chunk) => *rest = chunk?,
                None => return Ok(0),
            }
        }
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        rest.drain(..n);
        Ok(n)
    }
}
