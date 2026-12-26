//! FTP and FTPS for the file manager.
//!
//! FTP moves one thing at a time per login. A [`FtpClient`] therefore keeps
//! several logins to the same server: folders open while files are copied, many
//! small files travel next to each other, and one large file comes in several
//! parts at once. Work that breaks off because a connection died is repeated or
//! taken up at the same place where that can do no harm.
//!
//! With TLS the certificate is checked by the rules of the system, or it has to
//! be exactly the one somebody has accepted before. A connection that cannot be
//! protected as wanted is an error, never an unprotected connection.

mod client;
mod commands;
mod connection;
mod download;
mod error;
mod listing;
mod pool;
mod ramp;
mod reply;
mod server;
mod stream;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tls;
mod upload;
#[cfg(test)]
mod tests;

pub use client::FtpClient;
pub use error::{FtpError, Result};
pub use listing::{Entry, Kind};
pub use server::{FtpOptions, Security};
pub use upload::{Content, Stream};
