//! Local byte-stream channel between processes of one user.

use std::io;

/// Who is on the other end of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub uid: u32,
    pub pid: Option<u32>,
    pub same_user: bool,
}

#[cfg(unix)]
mod imp {
    use super::*;
    pub use tokio::net::{UnixListener as Listener, UnixStream as Stream};

    pub fn peer(stream: &Stream) -> io::Result<Peer> {
        let cred = stream.peer_cred()?;
        Ok(Peer {
            uid: cred.uid(),
            pid: cred.pid().and_then(|p| u32::try_from(p).ok()),
            same_user: cred.uid() == crate::current_uid()?,
        })
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::windows::{acl::Descriptor, sid::UserSid, wide};
    use std::ffi::OsString;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle, RawHandle};
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use std::time::Duration;
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer};
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_DATA, ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
    use windows_sys::Win32::Security::{OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    };
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    };

    /// Pipe that stands for a socket path. Paths that already name a pipe are
    /// used as they are; others map to a stable name derived from the path.
    pub fn pipe_name(path: &Path) -> PathBuf {
        let text = path.to_string_lossy().replace('/', "\\");
        if text.to_ascii_lowercase().starts_with(r"\\.\pipe\") {
            return text.into();
        }
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        let hash = absolute.to_string_lossy().replace('/', "\\").to_lowercase().bytes()
            .fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
        let stem: String = path.file_stem().unwrap_or_default().to_string_lossy().chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).take(40).collect();
        format!(r"\\.\pipe\brossh-{stem}-{hash:016x}").into()
    }

    fn create(name: &Path, first: bool) -> io::Result<OwnedHandle> {
        let user = UserSid::current()?.to_sddl()?;
        let descriptor = Descriptor::from_sddl(&format!("O:{user}D:P(A;;GA;;;{user})"))?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.as_ptr(),
            bInheritHandle: 0,
        };
        let first = if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let name = wide(name.as_os_str())?;
        let raw = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                &attributes,
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    fn into_server(handle: OwnedHandle) -> io::Result<NamedPipeServer> {
        unsafe { NamedPipeServer::from_raw_handle(handle.into_raw_handle()) }
    }

    /// Windows keeps a pipe name while any client of a dead server still holds
    /// its end. Reuse such a name, but only if nobody serves it and it is ours.
    fn take_over(name: &Path) -> io::Result<OwnedHandle> {
        use std::os::windows::fs::OpenOptionsExt;
        let in_use = || io::Error::from(io::ErrorKind::AddrInUse);
        for _ in 0..5 {
            let probe = std::fs::OpenOptions::new().read(true).write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION).open(name);
            match probe {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if let Ok(handle) = create(name, true) {
                        return Ok(handle);
                    }
                }
                _ => return Err(in_use()),
            }
            // A live server lacks a free instance only for an instant after accepting.
            std::thread::sleep(Duration::from_millis(5));
        }
        let handle = create(name, false).map_err(|_| in_use())?;
        if !owned_by(handle.as_raw_handle(), &UserSid::current()?)? {
            return Err(in_use());
        }
        Ok(handle)
    }

    fn owned_by(pipe: RawHandle, user: &UserSid) -> io::Result<bool> {
        let (mut owner, mut descriptor): (PSID, _) = (std::ptr::null_mut(), std::ptr::null_mut());
        let status = unsafe {
            GetSecurityInfo(
                pipe, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner,
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut descriptor,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let ours = !owner.is_null() && unsafe { user.is(owner) };
        unsafe { LocalFree(descriptor.cast()) };
        Ok(ours)
    }

    /// A pipe whose name is taken but that needs no async runtime yet.
    pub struct Bound {
        name: PathBuf,
        first: OwnedHandle,
    }
    impl Bound {
        /// Fails with `AddrInUse` when another process serves this name.
        pub fn new(path: &Path) -> io::Result<Self> {
            let name = pipe_name(path);
            let first = match create(&name, true) {
                Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => take_over(&name)?,
                other => other?,
            };
            Ok(Self { name, first })
        }
        pub fn name(&self) -> &Path {
            &self.name
        }
    }

    pub struct Listener {
        name: PathBuf,
        next: tokio::sync::Mutex<NamedPipeServer>,
    }
    impl Listener {
        pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
            Self::from_bound(Bound::new(path.as_ref())?)
        }
        /// Must be called inside a Tokio runtime.
        pub fn from_bound(bound: Bound) -> io::Result<Self> {
            Ok(Self { next: tokio::sync::Mutex::new(into_server(bound.first)?), name: bound.name })
        }
        /// Cancel safe: an unfinished wait leaves the pipe instance in place.
        pub async fn accept(&self) -> io::Result<(Stream, PathBuf)> {
            let mut slot = self.next.lock().await;
            loop {
                let connected = slot.connect().await;
                // The name always keeps at least one instance, so nobody else can take it.
                let fresh = into_server(create(&self.name, false)?)?;
                let server = std::mem::replace(&mut *slot, fresh);
                match connected {
                    Ok(()) => return Ok((Stream(Inner::Server(server)), self.name.clone())),
                    // That client left before it was accepted.
                    Err(e) if e.raw_os_error() == Some(ERROR_NO_DATA as i32) => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }

    enum Inner {
        Client(NamedPipeClient),
        Server(NamedPipeServer),
    }
    pub struct Stream(Inner);

    macro_rules! each {
        ($self:expr, $pipe:ident => $body:expr) => {
            match $self {
                Inner::Client($pipe) => $body,
                Inner::Server($pipe) => $body,
            }
        };
    }

    /// The other side closing its handle is the end of the stream.
    fn eof(result: io::Result<usize>) -> io::Result<usize> {
        match result {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            other => other,
        }
    }

    impl Stream {
        pub async fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
            let name: OsString = pipe_name(path.as_ref()).into();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                match ClientOptions::new().open(&name) {
                    Ok(client) => return Ok(Self(Inner::Client(client))),
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                        && tokio::time::Instant::now() < deadline => {}
                    Err(e) => return Err(e),
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        pub fn pair() -> io::Result<(Self, Self)> {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let name = PathBuf::from(format!(
                r"\\.\pipe\brossh-pair-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let server = create(&name, true)?;
            let client = ClientOptions::new().open(&name)?;
            // Registered only once connected; before that the runtime gets no read events.
            let server = into_server(server)?;
            Ok((Self(Inner::Client(client)), Self(Inner::Server(server))))
        }

        pub async fn readable(&self) -> io::Result<()> {
            each!(&self.0, p => p.readable().await)
        }
        pub fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize> {
            eof(each!(&self.0, p => p.try_read(buffer)))
        }
    }

    impl AsyncRead for Stream {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            let result = std::task::ready!(each!(&mut self.0, p => Pin::new(p).poll_read(cx, buf)));
            Poll::Ready(eof(result.map(|()| 0)).map(|_| ()))
        }
    }
    impl AsyncWrite for Stream {
        fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            each!(&mut self.0, p => Pin::new(p).poll_write(cx, buf))
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            each!(&mut self.0, p => Pin::new(p).poll_flush(cx))
        }
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            each!(&mut self.0, p => Pin::new(p).poll_shutdown(cx))
        }
    }

    pub fn peer(stream: &Stream) -> io::Result<Peer> {
        let user = UserSid::current()?;
        let mut pid = 0u32;
        let (known, same_user) = match &stream.0 {
            // The pipe's DACL admits our own SID only, so any client is us.
            Inner::Server(p) => (unsafe { GetNamedPipeClientProcessId(p.as_raw_handle(), &mut pid) }, true),
            // Somebody else could have created the name first: check who owns it.
            Inner::Client(p) => {
                let ours = owned_by(p.as_raw_handle(), &user)?;
                (unsafe { GetNamedPipeServerProcessId(p.as_raw_handle(), &mut pid) }, ours)
            }
        };
        Ok(Peer { uid: user.rid(), pid: (known != 0).then_some(pid), same_user })
    }
}

pub use imp::*;

#[cfg(not(windows))]
pub const NO_AGENT: &str = "SSH_AUTH_SOCK is not set";
#[cfg(windows)]
pub const NO_AGENT: &str =
    "no SSH agent: start the Windows \"OpenSSH Authentication Agent\" service or set SSH_AUTH_SOCK";

/// The user's SSH agent: `SSH_AUTH_SOCK`, else the Windows OpenSSH agent
/// service when it is running.
pub fn default_agent() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("SSH_AUTH_SOCK").filter(|v| !v.is_empty()) {
        return Some(path.into());
    }
    #[cfg(windows)]
    {
        const SERVICE: &str = "openssh-ssh-agent";
        // Listing the pipe directory does not consume a pipe instance, unlike opening it.
        let running = std::fs::read_dir(r"\\.\pipe\").ok()?.flatten()
            .any(|entry| entry.file_name().eq_ignore_ascii_case(SERVICE));
        if running {
            return Some(format!(r"\\.\pipe\{SERVICE}").into());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn round_trip_eof_and_peer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = Listener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert!(peer(&stream).unwrap().same_user);
                let mut text = [0u8; 4];
                stream.read_exact(&mut text).await.unwrap();
                stream.write_all(&text).await.unwrap();
            }
        });
        for _ in 0..3 {
            let mut client = Stream::connect(&path).await.unwrap();
            let who = peer(&client).unwrap();
            assert!(who.same_user);
            assert_eq!(who.pid, Some(std::process::id()));
            client.write_all(b"ping").await.unwrap();
            let mut all = Vec::new();
            client.read_to_end(&mut all).await.unwrap();
            assert_eq!(all, b"ping", "data written before close must arrive, then EOF");
        }
        server.await.unwrap();
        assert!(Stream::connect(&path).await.is_err(), "nobody serves the name any more");
    }

    #[tokio::test]
    async fn a_name_has_one_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let _first = Listener::bind(&path).unwrap();
        assert_eq!(Listener::bind(&path).err().unwrap().kind(), std::io::ErrorKind::AddrInUse);
    }

    #[tokio::test]
    async fn a_name_is_free_once_its_server_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = Listener::bind(&path).unwrap();
        let (accepted, _lingering) = tokio::join!(listener.accept(), Stream::connect(&path));
        drop((accepted, listener));
        #[cfg(unix)]
        std::fs::remove_file(&path).unwrap();
        let second = Listener::bind(&path).unwrap();
        assert_eq!(Listener::bind(&path).err().unwrap().kind(), std::io::ErrorKind::AddrInUse);
        let (accepted, client) = tokio::join!(second.accept(), Stream::connect(&path));
        accepted.unwrap();
        client.unwrap();
    }

    #[tokio::test]
    async fn a_pair_reports_the_other_side_closing() {
        let (client, server) = Stream::pair().unwrap();
        drop(client);
        tokio::time::timeout(std::time::Duration::from_secs(2), server.readable()).await.unwrap().unwrap();
        assert_eq!(server.try_read(&mut [0]).unwrap(), 0);
    }

    #[tokio::test]
    async fn a_dropped_client_does_not_break_accept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = Listener::bind(&path).unwrap();
        drop(Stream::connect(&path).await.unwrap());
        let _ = listener.accept().await;
        let (accepted, client) = tokio::join!(listener.accept(), Stream::connect(&path));
        accepted.unwrap();
        client.unwrap();
    }
}
