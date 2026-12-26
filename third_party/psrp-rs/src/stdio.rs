//! BroSSH: PSRP with a PowerShell process on a pair of byte streams, as
//! `powershell.exe -s` speaks it on its standard input and output.

use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::{PsrpError, Result};
use crate::out_of_proc::{ACK_TIMEOUT, OutOfProcTransport, Pipe};
use crate::transport::PsrpTransport;

struct Streams<R, W> {
    reader: R,
    writer: W,
}

#[async_trait]
impl<R: AsyncRead + Unpin + Send, W: AsyncWrite + Unpin + Send> Pipe for Streams<R, W> {
    async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let lost = |e: std::io::Error| PsrpError::protocol(e.to_string());
        self.writer.write_all(bytes).await.map_err(lost)?;
        self.writer.flush().await.map_err(lost)
    }

    async fn read(&mut self) -> Result<Vec<u8>> {
        let mut buffer = vec![0; 32 * 1024];
        match self.reader.read(&mut buffer).await {
            Ok(0) => Err(PsrpError::protocol("PowerShell ended")),
            Ok(n) => {
                buffer.truncate(n);
                Ok(buffer)
            }
            Err(e) => Err(PsrpError::protocol(e.to_string())),
        }
    }
}

/// A transport that reads and writes these streams.
pub fn transport(
    reader: impl AsyncRead + Unpin + Send + 'static,
    writer: impl AsyncWrite + Unpin + Send + 'static,
) -> impl PsrpTransport + 'static {
    OutOfProcTransport::with_ack_timeout(Streams { reader, writer }, Duration::max(ACK_TIMEOUT, Duration::from_secs(60)))
}
