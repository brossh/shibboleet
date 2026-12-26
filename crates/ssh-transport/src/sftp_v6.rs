

















use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use lftp_sftp_codec as codec;
use lftp_sftp_codec::{Attrs, Reply};

use crate::error::{Result, SftpErrorKind, TransportError};
use crate::sftp_wire::{handle_of, Asked, Lost, Pipe, Wire};
use std::task::{Context, Poll};

const SSH_FXP_EXTENDED: u8 = 200;
const SSH_FXP_EXTENDED_REPLY: u8 = 201;
const POSIX_RENAME: &str = "posix-rename@openssh.com";
const STATVFS: &str = "statvfs@openssh.com";
const COPY_DATA: &str = "copy-data";

/// How long the server may stay silent before a question counts as unanswered.
const PATIENCE: Duration = Duration::from_secs(20);
/// The same for a request that lets the disk of the server work for a while.
const PATIENCE_WITH_DISKS: Duration = Duration::from_secs(120);

/// Requests under way at once for a long folder.
const LIST_AHEAD: usize = 8;

/// What every server takes and sends in one packet.
pub const SAFE_CHUNK: u32 = 32 * 1024;
const LARGEST_CHUNK: u64 = 256 * 1024;

/// How much one request may carry, and how many files may be open at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub read: u32,
    pub write: u32,
    pub handles: Option<u64>,
    /// The server said so itself.
    pub told: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self { read: SAFE_CHUNK, write: SAFE_CHUNK, handles: None, told: false }
    }
}

impl Limits {
    /// The answer to limits@openssh.com; a zero means "not told".
    fn parse(frame: &[u8]) -> Option<Self> {
        if frame.get(4) != Some(&SSH_FXP_EXTENDED_REPLY) { return None; }
        let mut r = Reader(frame.get(9..)?);
        let (_packet, read, write, handles) = (r.u64()?, r.u64()?, r.u64()?, r.u64().unwrap_or(0));
        let chunk = |told: u64| if told == 0 { SAFE_CHUNK } else { told.min(LARGEST_CHUNK) as u32 };
        Some(Self { read: chunk(read), write: chunk(write), handles: (handles > 0).then_some(handles), told: true })
    }
}

/// A file or folder that is open on the server. It is closed there when this is dropped.
pub struct Handle {
    id: Box<[u8]>,
    wire: Wire,
    open: bool,
}

impl std::ops::Deref for Handle {
    type Target = [u8];
    fn deref(&self) -> &[u8] { &self.id }
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Handle") }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if self.open { self.wire.close_handle(&self.id); }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerInfo {
    pub version: u32,
    
    pub extensions: Vec<(String, Vec<u8>)>,
    
    pub supported: Option<Supported>,
    
    pub acl_capabilities: Option<u32>,
    
    pub versions: Option<String>,
    
    pub newline: Option<String>,
    
    pub vendor: Option<(String, String, String)>,
}


#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Supported {
    pub attribute_mask: u32,
    pub attribute_bits: u32,
    pub open_flags: u32,
    pub access_mask: u32,
    pub max_read_size: u32,
    
    pub open_block_vector: u16,
    pub block_vector: u16,
    pub attrib_extension_names: Vec<String>,
    pub extension_names: Vec<String>,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn u16(&mut self) -> Option<u16> {
        let (a, b) = (
            audit::observe(self.0.first(), "sftp", "u16", file!(), line!())?,
            audit::observe(self.0.get(1), "sftp", "u16", file!(), line!())?,
        );
        let v = u16::from_be_bytes([*a, *b]);
        self.0 = &self.0[2..];
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        let b: [u8; 4] = audit::observe(
            audit::observe(self.0.get(..4), "sftp", "u32", file!(), line!())?
                .try_into()
                .ok(),
            "sftp",
            "u32",
            file!(),
            line!(),
        )?;
        self.0 = &self.0[4..];
        Some(u32::from_be_bytes(b))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from(self.u32()?) << 32 | u64::from(self.u32()?))
    }
    fn bytes(&mut self) -> Option<Vec<u8>> {
        let n = audit::observe(self.u32(), "sftp", "bytes", file!(), line!())? as usize;
        let v = audit::observe(self.0.get(..n), "sftp", "bytes", file!(), line!())?.to_vec();
        self.0 = &self.0[n..];
        Some(v)
    }
    fn string(&mut self) -> Option<String> {
        self.bytes()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }
}

fn parse_supported2(data: &[u8]) -> Option<Supported> {
    let mut d = Reader(data);
    let mut s = Supported {
        attribute_mask: audit::observe(d.u32(), "sftp", "parse_supported2", file!(), line!())?,
        attribute_bits: audit::observe(d.u32(), "sftp", "parse_supported2", file!(), line!())?,
        open_flags: audit::observe(d.u32(), "sftp", "parse_supported2", file!(), line!())?,
        access_mask: audit::observe(d.u32(), "sftp", "parse_supported2", file!(), line!())?,
        max_read_size: audit::observe(d.u32(), "sftp", "parse_supported2", file!(), line!())?,
        open_block_vector: audit::observe(d.u16(), "sftp", "parse_supported2", file!(), line!())?,
        block_vector: audit::observe(d.u16(), "sftp", "parse_supported2", file!(), line!())?,
        ..Default::default()
    };
    for _ in 0..audit::observe(d.u32(), "sftp", "parse_supported2", file!(), line!())? {
        s.attrib_extension_names.push(audit::observe(
            d.string(),
            "sftp",
            "parse_supported2",
            file!(),
            line!(),
        )?);
    }
    for _ in 0..audit::observe(d.u32(), "sftp", "parse_supported2", file!(), line!())? {
        s.extension_names.push(audit::observe(
            d.string(),
            "sftp",
            "parse_supported2",
            file!(),
            line!(),
        )?);
    }
    Some(s)
}




fn parse_supported(data: &[u8]) -> Option<Supported> {
    let mut d = Reader(data);
    let mut s = Supported {
        attribute_mask: audit::observe(d.u32(), "sftp", "parse_supported", file!(), line!())?,
        attribute_bits: audit::observe(d.u32(), "sftp", "parse_supported", file!(), line!())?,
        open_flags: audit::observe(d.u32(), "sftp", "parse_supported", file!(), line!())?,
        access_mask: audit::observe(d.u32(), "sftp", "parse_supported", file!(), line!())?,
        max_read_size: audit::observe(d.u32(), "sftp", "parse_supported", file!(), line!())?,
        ..Default::default()
    };
    let rest = d.0;
    let mut to_end = Reader(rest);
    let mut names = Vec::new();
    let mut ok = true;
    while !to_end.0.is_empty() {
        match to_end.string() {
            Some(n) => names.push(n),
            None => {
                ok = false;
                break;
            }
        }
    }
    if ok {
        s.extension_names = names;
        return Some(s);
    }
    let mut c = Reader(rest);
    for _ in 0..audit::observe(c.u32(), "sftp", "parse_supported", file!(), line!())? {
        s.extension_names.push(audit::observe(
            c.string(),
            "sftp",
            "parse_supported",
            file!(),
            line!(),
        )?);
    }
    c.0.is_empty().then_some(s)
}





pub fn parse_version(body: &[u8]) -> Option<ServerInfo> {
    let mut r = Reader(body);
    let mut info = ServerInfo {
        version: audit::observe(r.u32(), "sftp", "parse_version", file!(), line!())?,
        ..Default::default()
    };
    while !r.0.is_empty() {
        let name = audit::observe(r.string(), "sftp", "parse_version", file!(), line!())?;
        let data = audit::observe(r.bytes(), "sftp", "parse_version", file!(), line!())?;
        let mut d = Reader(&data);
        match name.as_str() {
            "supported2" => info.supported = parse_supported2(&data).or(info.supported.take()),
            "supported" if info.supported.is_none() => info.supported = parse_supported(&data),
            "acl-supported" => info.acl_capabilities = d.u32(),
            "versions" => info.versions = Some(String::from_utf8_lossy(&data).into_owned()),
            "newline" => info.newline = Some(String::from_utf8_lossy(&data).into_owned()),
            "vendor-id" => {
                info.vendor = (|| {
                    Some((
                        audit::observe(d.string(), "sftp", "parse_version", file!(), line!())?,
                        audit::observe(d.string(), "sftp", "parse_version", file!(), line!())?,
                        audit::observe(d.string(), "sftp", "parse_version", file!(), line!())?,
                    ))
                })();
            }
            _ => {}
        }
        info.extensions.push((name, data));
    }
    Some(info)
}



fn draft_packet(kind: u8, id: u32, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(9 + body.len());
    p.extend_from_slice(&((5 + body.len()) as u32).to_be_bytes());
    p.push(kind);
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(body);
    p
}

fn put_string(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s);
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealpathControl {
    NoCheck = 1,
    StatIf = 2,
    StatAlways = 3,
}


pub const LOCK_READ: u32 = 0x40;
pub const LOCK_WRITE: u32 = 0x80;
pub const LOCK_DELETE: u32 = 0x100;
pub const LOCK_ADVISORY: u32 = 0x200;

/// The requests of SFTP versions 3 to 6. Named after the newest one.
pub struct V6Client {
    pub info: ServerInfo,
    wire: Wire,
    limits: Arc<OnceLock<Limits>>,
}

fn proto(msg: impl Into<String>) -> TransportError {
    TransportError::Protocol(msg.into())
}


fn status_kind(code: i32, message: String) -> SftpErrorKind {
    let text = if message.is_empty() { format!("status {code}") } else { message };
    match code {
        2 | 10 => SftpErrorKind::NotFound,
        3 => SftpErrorKind::PermissionDenied,
        8 => SftpErrorKind::Unsupported,
        6 | 7 => SftpErrorKind::Connection(text),
        5 => SftpErrorKind::Protocol(text),
        _ => SftpErrorKind::Failure(text),
    }
}

fn status_error(op: &'static str, path: &str, code: i32, message: String) -> TransportError {
    TransportError::Sftp { op, path: path.to_string(), kind: status_kind(code, message) }
}

fn lost_error(op: &'static str, path: &str, lost: Lost) -> TransportError {
    TransportError::Sftp {
        op,
        path: path.to_string(),
        kind: match lost {
            Lost::Closed(why) => SftpErrorKind::Connection(why.to_string()),
            Lost::Silent(_) => SftpErrorKind::Timeout,
        },
    }
}

/// The status in a STATUS packet. Old servers leave out the text.
fn status_of(frame: &[u8]) -> Option<(i32, String)> {
    if frame.get(4) != Some(&codec::SSH_FXP_STATUS) { return None; }
    let mut r = Reader(frame.get(9..)?);
    let code = r.u32()? as i32;
    Some((code, if r.0.is_empty() { String::new() } else { r.string().unwrap_or_default() }))
}

fn head(kind: u8, id: u32, length: usize) -> Vec<u8> {
    let mut packet = Vec::with_capacity(4 + length.min(4096));
    packet.extend_from_slice(&(length as u32).to_be_bytes());
    packet.push(kind);
    packet.extend_from_slice(&id.to_be_bytes());
    packet
}

/// The bytes a READ brought: `None` at the end of the file.
fn data_of(frame: Bytes) -> std::result::Result<Option<Bytes>, SftpErrorKind> {
    match frame.get(4) {
        Some(&codec::SSH_FXP_DATA) => {
            let length = frame.get(9..13).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
            match length {
                Some(length) if length > 0 && frame.len() >= 13 + length => Ok(Some(frame.slice(13..13 + length))),
                // No bytes and no error: only the end can be meant.
                Some(0) => Ok(None),
                _ => Err(SftpErrorKind::Protocol("a data packet shorter than it says".into())),
            }
        }
        _ => match status_of(&frame) {
            Some((codec::FX_EOF, _)) => Ok(None),
            Some((code, message)) => Err(status_kind(code, message)),
            None => Err(SftpErrorKind::Protocol("no data in the answer to a read".into())),
        },
    }
}

/// A read or write that is on its way. It is carried out even if this is dropped.
pub struct Reading(Asked);
pub struct Writing(Asked);
pub struct Statting(Asked, u32);

impl std::future::Future for Reading {
    type Output = std::result::Result<Option<Bytes>, SftpErrorKind>;
    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        std::pin::Pin::new(&mut self.0).poll(cx).map(|answer| match answer {
            Ok(frame) => data_of(frame),
            Err(lost) => Err(lost_kind(lost)),
        })
    }
}

impl std::future::Future for Writing {
    type Output = std::result::Result<(), SftpErrorKind>;
    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        std::pin::Pin::new(&mut self.0).poll(cx).map(|answer| answer.map_err(lost_kind).and_then(done))
    }
}

impl std::future::Future for Statting {
    type Output = std::result::Result<Attrs, SftpErrorKind>;
    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let version = self.1;
        std::pin::Pin::new(&mut self.0).poll(cx).map(|answer| {
            let frame = answer.map_err(lost_kind)?;
            if let Some((code, message)) = status_of(&frame) { return Err(status_kind(code, message)); }
            match codec::unpack(&frame, version) {
                Ok(Reply::Attrs { attrs, .. }) => Ok(attrs),
                _ => Err(SftpErrorKind::Protocol("no attributes in the answer".into())),
            }
        })
    }
}

/// The answer to a request that only succeeds or fails.
fn done(frame: Bytes) -> std::result::Result<(), SftpErrorKind> {
    match status_of(&frame) {
        Some((0, _)) => Ok(()),
        Some((code, message)) => Err(status_kind(code, message)),
        None => Err(SftpErrorKind::Protocol("no status in the answer".into())),
    }
}

fn lost_kind(lost: Lost) -> SftpErrorKind {
    match lost {
        Lost::Closed(why) => SftpErrorKind::Connection(why.to_string()),
        Lost::Silent(_) => SftpErrorKind::Timeout,
    }
}

impl V6Client {
    /// Start SFTP on a fresh channel and agree on a version between `min` and `max`.
    pub async fn connect(pipe: impl Into<Pipe>, min: u32, max: u32) -> Result<V6Client> {
        let (wire, hello) = audit::observe(
            Wire::open(pipe.into(), codec::pack_init(max)).await.map_err(|e| match e.kind() {
                // Something else than SFTP came, and it would be the same the next time.
                std::io::ErrorKind::InvalidData => proto(format!("sftp: {e}")),
                _ => TransportError::Sftp { op: "start", path: String::new(), kind: SftpErrorKind::Connection(e.to_string()) },
            }),
            "sftp", "connect", file!(), line!(),
        )?;
        if hello.get(4) != Some(&codec::SSH_FXP_VERSION) {
            return Err(proto("sftp: the server did not answer INIT with VERSION"));
        }
        let info = parse_version(&hello[5..]).ok_or_else(|| proto("sftp: malformed VERSION packet"))?;
        if info.version < min || info.version > max {
            return Err(proto(format!("sftp: the server speaks version {}, outside the profile's {min}-{max}", info.version)));
        }
        let limits = Arc::new(OnceLock::new());
        if info.extensions.iter().any(|(name, _)| name == "limits@openssh.com") {
            let told = limits.clone();
            wire.ask_then(
                |id| extended_packet(id, "limits@openssh.com", &[]),
                move |frame| if let Some(limits) = Limits::parse(frame) { let _ = told.set(limits); },
            );
        } else if let Some(supported) = &info.supported {
            let read = if supported.max_read_size == 0 { LARGEST_CHUNK as u32 } else { supported.max_read_size.min(LARGEST_CHUNK as u32) };
            let _ = limits.set(Limits { read: read.max(4096), ..Limits::default() });
        }
        Ok(V6Client { info, wire, limits })
    }

    pub fn version(&self) -> u32 {
        self.info.version
    }

    /// How much one request may carry. The server's answer is there before any later one.
    pub fn limits(&self) -> Limits {
        self.limits.get().copied().unwrap_or_default()
    }

    pub fn has_extension(&self, name: &str) -> bool {
        self.info.extensions.iter().any(|(known, _)| known == name)
    }

    /// The shortest time the server took for a request that had the channel to itself.
    pub fn round_trip(&self) -> Option<Duration> { self.wire.round_trip() }

    /// How long nothing at all moved on the channel.
    pub fn quiet_for(&self) -> Duration { self.wire.quiet_for() }

    pub fn is_closed(&self) -> bool { self.wire.is_closed() }

    /// Wait until the server has answered everything it was asked before now, also what
    /// nobody waits for any more.
    pub fn answered(&self) -> impl std::future::Future<Output = ()> + Send + 'static { self.wire.answered() }

    /// End the channel now. Whoever still waits for an answer hears `why`.
    pub fn give_up(&self, why: &str) { self.wire.close(why); }

    /// Read without waiting for earlier requests.
    pub fn read_at(&self, handle: &[u8], offset: u64, len: u32) -> Reading {
        Reading(self.wire.ask(|id| {
            let mut packet = head(codec::SSH_FXP_READ, id, 21 + handle.len());
            put_string(&mut packet, handle);
            packet.extend_from_slice(&offset.to_be_bytes());
            packet.extend_from_slice(&len.to_be_bytes());
            packet
        }, Bytes::new()))
    }

    /// Write without waiting for earlier requests.
    pub fn write_at(&self, handle: &[u8], offset: u64, data: Bytes) -> Writing {
        Writing(self.wire.ask(|id| {
            let mut packet = head(codec::SSH_FXP_WRITE, id, 21 + handle.len() + data.len());
            put_string(&mut packet, handle);
            packet.extend_from_slice(&offset.to_be_bytes());
            packet.extend_from_slice(&(data.len() as u32).to_be_bytes());
            packet
        }, data.clone()))
    }

    async fn ask(&self, op: &'static str, path: &str, build: impl FnOnce(u32) -> Vec<u8>) -> Result<Bytes> {
        // The request is queued here, before the first await.
        let asked = self.wire.ask(build, Bytes::new());
        audit::observe(
            asked.within(PATIENCE).await.map_err(|lost| lost_error(op, path, lost)),
            "sftp", "ask", file!(), line!(),
        )
    }

    async fn call(&self, op: &'static str, path: &str, build: impl FnOnce(u32) -> Vec<u8>) -> Result<Reply> {
        let frame = self.ask(op, path, build).await?;
        if let Some((code, message)) = status_of(&frame) {
            return Ok(Reply::Status { id: 0, code, message, code_text: String::new() });
        }
        codec::unpack(&frame, self.version()).map_err(|_| proto(format!("sftp {op}: the answer cannot be read")))
    }

    async fn ok(
        &self,
        op: &'static str,
        path: &str,
        build: impl FnOnce(u32) -> Vec<u8>,
    ) -> Result<()> {
        match audit::observe(
            self.call(op, path, build).await,
            "sftp",
            "ok",
            file!(),
            line!(),
        )? {
            Reply::Status { code: 0, .. } => Ok(()),
            Reply::Status { code, message, .. } => audit::observe(
                Err(status_error(op, path, code, message)),
                "sftp",
                "ok",
                file!(),
                line!(),
            ),
            other => audit::observe(
                Err(proto(format!("sftp {op}: unexpected {other:?}"))),
                "sftp",
                "ok",
                file!(),
                line!(),
            ),
        }
    }

    async fn attrs(
        &self,
        op: &'static str,
        path: &str,
        build: impl FnOnce(u32) -> Vec<u8>,
    ) -> Result<Attrs> {
        match audit::observe(
            self.call(op, path, build).await,
            "sftp",
            "attrs",
            file!(),
            line!(),
        )? {
            Reply::Attrs { attrs, .. } => Ok(attrs),
            Reply::Status { code, message, .. } => audit::observe(
                Err(status_error(op, path, code, message)),
                "sftp",
                "attrs",
                file!(),
                line!(),
            ),
            other => audit::observe(
                Err(proto(format!("sftp {op}: unexpected {other:?}"))),
                "sftp",
                "attrs",
                file!(),
                line!(),
            ),
        }
    }

    async fn handle(&self, op: &'static str, path: &str, build: impl FnOnce(u32) -> Vec<u8>) -> Result<Handle> {
        let frame = self.ask(op, path, build).await?;
        if let Some((code, message)) = status_of(&frame) {
            return audit::observe(Err(status_error(op, path, code, message)), "sftp", "handle", file!(), line!());
        }
        match handle_of(&frame).filter(|_| frame[4] == codec::SSH_FXP_HANDLE) {
            Some(id) => Ok(Handle { id: id.into(), wire: self.wire.clone(), open: true }),
            None => Err(proto(format!("sftp {op}: the server did not send a handle"))),
        }
    }

    fn wanted(&self) -> u32 {
        match self.version() {
            3 => codec::ATTR_MASK_V3,
            4 => codec::ATTR_MASK_V4,
            5 => codec::ATTR_MASK_V5,
            _ => codec::ATTR_MASK_V6,
        }
    }

    pub async fn stat(&self, path: &str) -> Result<Attrs> {
        let (v, w) = (self.version(), self.wanted());
        self.attrs("stat", path, |id| {
            codec::pack_stat(id, codec::SSH_FXP_STAT, path.as_bytes(), w, v)
        })
        .await
    }

    pub async fn lstat(&self, path: &str) -> Result<Attrs> {
        let (v, w) = (self.version(), self.wanted());
        self.attrs("lstat", path, |id| {
            codec::pack_stat(id, codec::SSH_FXP_LSTAT, path.as_bytes(), w, v)
        })
        .await
    }

    pub async fn fstat(&self, handle: &[u8]) -> Result<Attrs> {
        let (v, w) = (self.version(), self.wanted());
        self.attrs("fstat", "", |id| {
            codec::pack_stat(id, codec::SSH_FXP_FSTAT, handle, w, v)
        })
        .await
    }

    
    
    
    pub async fn realpath(
        &self,
        path: &str,
        control: Option<RealpathControl>,
        compose: &[&str],
    ) -> Result<(String, Attrs)> {
        let v6 = self.version() >= 6;
        let reply = audit::observe(
            self.call("realpath", path, |id| {
                let mut p = codec::pack_string(id, codec::SSH_FXP_REALPATH, path.as_bytes());
                
                
                
                if v6 {
                    p.push(control.unwrap_or(RealpathControl::NoCheck) as u8);
                    for c in compose {
                        put_string(&mut p, c.as_bytes());
                    }
                    let len = (p.len() - 4) as u32;
                    p[..4].copy_from_slice(&len.to_be_bytes());
                }
                p
            })
            .await,
            "sftp",
            "realpath",
            file!(),
            line!(),
        )?;
        match reply {
            Reply::Name { mut entries, .. } if !entries.is_empty() => {
                let e = entries.swap_remove(0);
                Ok((e.name, e.attrs))
            }
            Reply::Status { code, message, .. } => audit::observe(
                Err(status_error("realpath", path, code, message)),
                "sftp",
                "realpath",
                file!(),
                line!(),
            ),
            other => audit::observe(
                Err(proto(format!("sftp realpath: unexpected {other:?}"))),
                "sftp",
                "realpath",
                file!(),
                line!(),
            ),
        }
    }

    
    pub async fn open_dir(&self, path: &str) -> Result<Handle> {
        self.handle("opendir", path, |id| codec::pack_string(id, codec::SSH_FXP_OPENDIR, path.as_bytes())).await
    }

    pub async fn read_dir(
        &self,
        handle: &[u8],
        path: &str,
    ) -> Result<Option<Vec<codec::NameEntry>>> {
        match audit::observe(
            self.call("readdir", path, |id| {
                codec::pack_string(id, codec::SSH_FXP_READDIR, handle)
            })
            .await,
            "sftp",
            "read_dir",
            file!(),
            line!(),
        )? {
            Reply::Name { entries, .. } => Ok(Some(entries)),
            Reply::Status {
                code: codec::FX_EOF,
                ..
            } => Ok(None),
            Reply::Status { code, message, .. } => audit::observe(
                Err(status_error("readdir", path, code, message)),
                "sftp",
                "read_dir",
                file!(),
                line!(),
            ),
            other => audit::observe(
                Err(proto(format!("sftp readdir: unexpected {other:?}"))),
                "sftp",
                "read_dir",
                file!(),
                line!(),
            ),
        }
    }

    /// Close a file and hear whether everything written to it arrived.
    pub async fn close(&self, handle: Handle) -> Result<()> {
        self.close_at(handle).0.within(PATIENCE).await
            .map_err(lost_kind).and_then(done).map_err(|kind| TransportError::Sftp { op: "close", path: String::new(), kind })
    }

    /// Close without waiting for earlier requests; the server still finishes those first.
    pub fn close_at(&self, mut handle: Handle) -> Writing {
        handle.open = false;
        let id = std::mem::take(&mut handle.id);
        Writing(self.wire.ask(|n| codec::pack_string(n, codec::SSH_FXP_CLOSE, &id), Bytes::new()))
    }

    /// Everything in a folder. Several requests are under way at once, so a long list
    /// does not cost a round trip for every hundred names.
    pub async fn list(&self, path: &str) -> Result<Vec<codec::NameEntry>> {
        self.list_in_parts(path, |_| ()).await
    }

    /// Like `list`, but tells how many names are there so far.
    pub async fn list_in_parts(&self, path: &str, mut so_far: impl FnMut(usize)) -> Result<Vec<codec::NameEntry>> {
        match self.list_ahead(path, LIST_AHEAD, &mut so_far).await {
            // Some servers cannot answer two such requests at once.
            Err((true, _)) => self.list_ahead(path, 1, &mut so_far).await.map_err(|(_, error)| error),
            other => other.map_err(|(_, error)| error),
        }
    }

    /// The error comes with whether more than one request was under way.
    async fn list_ahead(&self, path: &str, most: usize, so_far: &mut impl FnMut(usize)) -> std::result::Result<Vec<codec::NameEntry>, (bool, TransportError)> {
        let folder = self.open_dir(path).await.map_err(|error| (false, error))?;
        let mut out = Vec::new();
        let mut asked = std::collections::VecDeque::new();
        // For most folders the first answer has all names and the second is the end. The
        // answers tell whether it is long enough for more at once.
        let mut wanted = most.min(2);
        let mut several = false;
        loop {
            while asked.len() < wanted {
                asked.push_back(self.wire.ask(|id| codec::pack_string(id, codec::SSH_FXP_READDIR, &folder), Bytes::new()));
            }
            several |= asked.len() > 1;
            let Some(next) = asked.pop_front() else { break };
            let frame = next.within(PATIENCE).await.map_err(|lost| (false, lost_error("readdir", path, lost)))?;
            match status_of(&frame) {
                // Answers that are still under way may hold names all the same.
                Some((codec::FX_EOF, _)) => { wanted = 0; continue; }
                Some(_) if wanted == 0 => continue,
                Some((code, message)) => return Err((several, status_error("readdir", path, code, message))),
                None => {}
            }
            let Ok(Reply::Name { entries, eof, .. }) = codec::unpack(&frame, self.version()) else {
                return Err((several, proto("sftp readdir: the answer cannot be read")));
            };
            out.extend(entries);
            so_far(out.len());
            if eof { wanted = 0; }
            wanted = (wanted * 2).min(most);
        }
        Ok(out)
    }

    /// Attributes of an open file, without waiting for earlier requests.
    pub fn fstat_at(&self, handle: &[u8]) -> Statting {
        let (v, w) = (self.version(), self.wanted());
        Statting(self.wire.ask(|id| codec::pack_stat(id, codec::SSH_FXP_FSTAT, handle, w, v), Bytes::new()), v)
    }

    /// Set attributes of an open file, without waiting for earlier requests.
    pub fn fsetstat_at(&self, handle: &[u8], attrs: &Attrs) -> Writing {
        let v = self.version();
        Writing(self.wire.ask(|id| codec::pack_attrs_request(id, codec::SSH_FXP_FSETSTAT, handle, attrs, v), Bytes::new()))
    }

    /// Whether `replace` can work.
    pub fn can_replace(&self) -> bool { self.version() >= 5 || self.has_extension(POSIX_RENAME) }

    /// Rename, taking the place of a file with the new name in one step.
    pub async fn replace(&self, from: &str, to: &str) -> Result<()> {
        if self.version() >= 5 {
            const OVERWRITE: u32 = 1;
            const ATOMIC: u32 = 2;
            return self.rename(from, to, OVERWRITE | ATOMIC).await;
        }
        if !self.can_replace() {
            return Err(status_error("rename", from, codec::FX_OP_UNSUPPORTED, String::new()));
        }
        let mut body = Vec::with_capacity(8 + from.len() + to.len());
        put_string(&mut body, from.as_bytes());
        put_string(&mut body, to.as_bytes());
        self.ok("rename", from, |id| extended_packet(id, POSIX_RENAME, &body)).await
    }

    /// Bytes the user may still write in the file system of `path`, if the server tells.
    pub async fn free_space(&self, path: &str) -> Option<u64> {
        if !self.has_extension(STATVFS) { return None; }
        let mut body = Vec::new();
        put_string(&mut body, path.as_bytes());
        let frame = self.ask("statvfs", path, |id| extended_packet(id, STATVFS, &body)).await.ok()?;
        if frame.get(4) != Some(&SSH_FXP_EXTENDED_REPLY) { return None; }
        let mut r = Reader(frame.get(9..)?);
        let (_block, fragment, _blocks, _free, available) = (r.u64()?, r.u64()?, r.u64()?, r.u64()?, r.u64()?);
        available.checked_mul(fragment)
    }

    /// Whether the server copies between its own files.
    pub fn can_copy(&self) -> bool { self.has_extension(COPY_DATA) }

    /// Let the server copy `length` bytes from one open file to another.
    pub async fn copy_data(&self, from: &[u8], to: &[u8], offset: u64, length: u64) -> Result<()> {
        let mut body = Vec::with_capacity(40 + from.len() + to.len());
        put_string(&mut body, from);
        body.extend_from_slice(&offset.to_be_bytes());
        body.extend_from_slice(&length.to_be_bytes());
        put_string(&mut body, to);
        body.extend_from_slice(&offset.to_be_bytes());
        let asked = self.wire.ask(|id| extended_packet(id, COPY_DATA, &body), Bytes::new());
        let answer = asked.within(PATIENCE_WITH_DISKS).await.map_err(lost_kind).and_then(done);
        answer.map_err(|kind| TransportError::Sftp { op: "copy", path: String::new(), kind })
    }

    pub async fn open(
        &self,
        path: &str,
        access: u32,
        flags: u32,
        attrs: &Attrs,
    ) -> Result<Handle> {
        let v = self.version();
        let pflags = if v <= 4 { pflags_for(access, flags) } else { 0 };
        self.handle("open", path, |id| {
            codec::pack_open(id, path, pflags, access, flags, attrs, v)
        })
        .await
    }

    
    pub async fn read(&self, handle: &[u8], offset: u64, len: u32) -> Result<Option<Bytes>> {
        let kind = |kind| TransportError::Sftp { op: "read", path: String::new(), kind };
        match self.read_at(handle, offset, len).0.within(PATIENCE).await {
            Ok(frame) => data_of(frame).map_err(kind),
            Err(lost) => Err(kind(lost_kind(lost))),
        }
    }

    pub async fn write(&self, handle: &[u8], offset: u64, data: &[u8]) -> Result<()> {
        self.write_at(handle, offset, Bytes::copy_from_slice(data)).await
            .map_err(|kind| TransportError::Sftp { op: "write", path: String::new(), kind })
    }

    pub async fn remove(&self, path: &str) -> Result<()> {
        self.ok("remove", path, |id| {
            codec::pack_string(id, codec::SSH_FXP_REMOVE, path.as_bytes())
        })
        .await
    }

    pub async fn rmdir(&self, path: &str) -> Result<()> {
        self.ok("rmdir", path, |id| {
            codec::pack_string(id, codec::SSH_FXP_RMDIR, path.as_bytes())
        })
        .await
    }

    pub async fn mkdir(&self, path: &str, attrs: &Attrs) -> Result<()> {
        let v = self.version();
        self.ok("mkdir", path, |id| {
            codec::pack_attrs_request(id, codec::SSH_FXP_MKDIR, path.as_bytes(), attrs, v)
        })
        .await
    }

    pub async fn setstat(&self, path: &str, attrs: &Attrs) -> Result<()> {
        let v = self.version();
        self.ok("setstat", path, |id| {
            codec::pack_attrs_request(id, codec::SSH_FXP_SETSTAT, path.as_bytes(), attrs, v)
        })
        .await
    }

    
    pub async fn rename(&self, from: &str, to: &str, flags: u32) -> Result<()> {
        let v = self.version();
        self.ok("rename", from, |id| {
            codec::pack_rename(id, from, to, flags, v)
        })
        .await
    }

    pub async fn readlink(&self, path: &str) -> Result<String> {
        match audit::observe(
            self.call("readlink", path, |id| {
                codec::pack_string(id, codec::SSH_FXP_READLINK, path.as_bytes())
            })
            .await,
            "sftp",
            "readlink",
            file!(),
            line!(),
        )? {
            Reply::Name { mut entries, .. } if !entries.is_empty() => {
                Ok(entries.swap_remove(0).name)
            }
            Reply::Status { code, message, .. } => audit::observe(
                Err(status_error("readlink", path, code, message)),
                "sftp",
                "readlink",
                file!(),
                line!(),
            ),
            other => audit::observe(
                Err(proto(format!("sftp readlink: unexpected {other:?}"))),
                "sftp",
                "readlink",
                file!(),
                line!(),
            ),
        }
    }

    
    
    
    
    
    
    
    
    
    
    
    pub async fn symlink(&self, target: &str, link_path: &str) -> Result<()> {
        if self.version() >= 6 {
            return self.link(target, link_path, true).await;
        }
        let (first, second) = if self.symlink_in_draft_order() {
            (link_path, target)
        } else {
            (target, link_path)
        };
        
        self.ok("symlink", link_path, |id| {
            codec::pack_symlink(id, first, second)
        })
        .await
    }

    
    
    
    
    async fn link(&self, existing: &str, new_link: &str, symbolic: bool) -> Result<()> {
        let op = if symbolic { "symlink" } else { "link" };
        let (a, b) = if self.vendor_is("org.apache.sshd", "") {
            (new_link, existing)
        } else {
            (existing, new_link)
        };
        
        self.ok(op, new_link, |id| codec::pack_link(id, a, b, symbolic))
            .await
    }

    
    fn symlink_in_draft_order(&self) -> bool {
        self.vendor_is("", "AsyncSSH")
    }

    
    
    fn vendor_is(&self, vendor: &str, product: &str) -> bool {
        self.info.vendor.as_ref().is_some_and(|(v, p, _)| {
            (vendor.is_empty() || v == vendor) && (product.is_empty() || p == product)
        })
    }

    
    pub async fn hard_link(&self, existing: &str, new_link: &str) -> Result<()> {
        if self.version() < 6 {
            return audit::observe(
                Err(status_error(
                    "link",
                    new_link,
                    codec::FX_OP_UNSUPPORTED,
                    String::new(),
                )),
                "sftp",
                "hard_link",
                file!(),
                line!(),
            );
        }
        self.link(existing, new_link, false).await
    }

    
    pub async fn block(
        &self,
        handle: &[u8],
        offset: u64,
        length: u64,
        lock_mask: u32,
    ) -> Result<()> {
        if self.version() < 6 {
            return audit::observe(
                Err(status_error(
                    "block",
                    "",
                    codec::FX_OP_UNSUPPORTED,
                    String::new(),
                )),
                "sftp",
                "block",
                file!(),
                line!(),
            );
        }
        let mut body = Vec::new();
        put_string(&mut body, handle);
        body.extend_from_slice(&offset.to_be_bytes());
        body.extend_from_slice(&length.to_be_bytes());
        body.extend_from_slice(&lock_mask.to_be_bytes());
        self.ok("block", "", |id| {
            draft_packet(codec::SSH_FXP_BLOCK, id, &body)
        })
        .await
    }

    
    pub async fn unblock(&self, handle: &[u8], offset: u64, length: u64) -> Result<()> {
        if self.version() < 6 {
            return audit::observe(
                Err(status_error(
                    "unblock",
                    "",
                    codec::FX_OP_UNSUPPORTED,
                    String::new(),
                )),
                "sftp",
                "unblock",
                file!(),
                line!(),
            );
        }
        let mut body = Vec::new();
        put_string(&mut body, handle);
        body.extend_from_slice(&offset.to_be_bytes());
        body.extend_from_slice(&length.to_be_bytes());
        self.ok("unblock", "", |id| {
            draft_packet(codec::SSH_FXP_UNBLOCK, id, &body)
        })
        .await
    }
}


fn pflags_for(access: u32, flags: u32) -> u32 {
    let mut p = 0;
    if access & codec::ACE4_READ_DATA != 0 {
        p |= codec::FXF_READ;
    }
    if access & (codec::ACE4_WRITE_DATA | codec::ACE4_APPEND_DATA) != 0 {
        p |= codec::FXF_WRITE;
    }
    if access & codec::ACE4_APPEND_DATA != 0 || flags & codec::FXF_ACCESS_APPEND_DATA != 0 {
        p |= codec::FXF_APPEND;
    }
    match flags & 0x7 {
        codec::FXF_CREATE_NEW => p |= codec::FXF_CREAT | codec::FXF_EXCL,
        codec::FXF_CREATE_TRUNCATE => p |= codec::FXF_CREAT | codec::FXF_TRUNC,
        codec::FXF_OPEN_OR_CREATE => p |= codec::FXF_CREAT,
        codec::FXF_TRUNCATE_EXISTING => p |= codec::FXF_TRUNC,
        _ => {}
    }
    p
}

fn extended_packet(id: u32, name: &str, body: &[u8]) -> Vec<u8> {
    let mut packet = head(SSH_FXP_EXTENDED, id, 9 + name.len() + body.len());
    put_string(&mut packet, name.as_bytes());
    packet.extend_from_slice(body);
    packet
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(out: &mut Vec<u8>, v: &[u8]) {
        put_string(out, v);
    }

    #[test]
    fn version_extensions_are_parsed_per_the_drafts() {
        let mut supported2 = Vec::new();
        for v in [0x8000_fffd_u32, 0x7, 0x3ff, 0x1f01ff, 262_144] {
            supported2.extend_from_slice(&v.to_be_bytes());
        }
        supported2.extend_from_slice(&0x1u16.to_be_bytes());
        supported2.extend_from_slice(&0x3u16.to_be_bytes());
        supported2.extend_from_slice(&0u32.to_be_bytes());
        supported2.extend_from_slice(&1u32.to_be_bytes());
        s(&mut supported2, b"check-file");
        let mut body = 6u32.to_be_bytes().to_vec();
        s(&mut body, b"supported2");
        s(&mut body, &supported2);
        s(&mut body, b"acl-supported");
        s(&mut body, &7u32.to_be_bytes());
        s(&mut body, b"newline");
        s(&mut body, b"\n");
        s(&mut body, b"versions");
        s(&mut body, b"3,4,5,6");
        let info = parse_version(&body).expect("parse");
        assert_eq!(info.version, 6);
        let sup = info.supported.expect("supported2");
        assert_eq!(
            (sup.attribute_mask, sup.max_read_size, sup.block_vector),
            (0x8000_fffd, 262_144, 3)
        );
        assert_eq!(sup.extension_names, ["check-file"]);
        assert_eq!(info.acl_capabilities, Some(7));
        assert_eq!(info.newline.as_deref(), Some("\n"));
        assert_eq!(info.versions.as_deref(), Some("3,4,5,6"));
        assert!(
            parse_version(&body[..body.len() - 2]).is_none(),
            "truncated"
        );

        
        let mut sup = Vec::new();
        for v in [0xad_u32, 0, 0x187, 0x1f, 0, 2] {
            sup.extend_from_slice(&v.to_be_bytes());
        }
        s(&mut sup, b"check-file");
        s(&mut sup, b"copy-data");
        let mut v5 = 5u32.to_be_bytes().to_vec();
        s(&mut v5, b"supported");
        s(&mut v5, &sup);
        let sup = parse_version(&v5)
            .expect("ProFTPD v5")
            .supported
            .expect("supported");
        assert_eq!((sup.attribute_mask, sup.open_flags), (0xad, 0x187));
        assert_eq!(sup.extension_names, ["check-file", "copy-data"]);
        
        let mut junk = 6u32.to_be_bytes().to_vec();
        s(&mut junk, b"supported2");
        s(&mut junk, &[1, 2, 3]);
        let info = parse_version(&junk).expect("junk tolerated");
        assert_eq!((info.version, info.supported), (6, None));
    }

    #[test]
    fn v4_pflags_match_the_v5_open_form() {
        use codec::*;
        assert_eq!(pflags_for(ACE4_READ_DATA, FXF_OPEN_EXISTING), FXF_READ);
        assert_eq!(
            pflags_for(ACE4_WRITE_DATA, FXF_CREATE_TRUNCATE),
            FXF_WRITE | FXF_CREAT | FXF_TRUNC
        );
        assert_eq!(
            pflags_for(ACE4_WRITE_DATA, FXF_CREATE_NEW),
            FXF_WRITE | FXF_CREAT | FXF_EXCL
        );
    }

    #[test]
    fn block_packet_follows_draft_13() {
        let mut body = Vec::new();
        put_string(&mut body, b"h1");
        body.extend_from_slice(&10u64.to_be_bytes());
        body.extend_from_slice(&5u64.to_be_bytes());
        body.extend_from_slice(&LOCK_WRITE.to_be_bytes());
        let p = draft_packet(codec::SSH_FXP_BLOCK, 9, &body);
        assert_eq!(
            u32::from_be_bytes(p[..4].try_into().unwrap()) as usize,
            p.len() - 4
        );
        assert_eq!(p[4], 22);
        assert_eq!(&p[5..9], &9u32.to_be_bytes());
        assert_eq!(&p[9..15], &[0, 0, 0, 2, b'h', b'1']);
    }
}

pub fn parse_versions(text: &str) -> std::result::Result<(u32, u32), String> {
    let t = text.trim();
    let bad = || format!("{text:?} is not an SFTP version range like 3-6");
    let (a, b) = t.split_once('-').unwrap_or((t, t));
    let (min, max): (u32, u32) = (
        audit::observe(
            audit::observe(
                a.trim().parse().map_err(|_| bad()),
                "sftp",
                "parse_versions",
                file!(),
                line!(),
            ),
            "sftp",
            "parse_versions",
            file!(),
            line!(),
        )?,
        audit::observe(
            audit::observe(
                b.trim().parse().map_err(|_| bad()),
                "sftp",
                "parse_versions",
                file!(),
                line!(),
            ),
            "sftp",
            "parse_versions",
            file!(),
            line!(),
        )?,
    );
    if !(3..=6).contains(&min) || !(3..=6).contains(&max) || min > max {
        return audit::observe(Err(bad()), "sftp", "parse_versions", file!(), line!());
    }
    Ok((min, max))
}

#[cfg(test)]
mod version_tests {
    #[test]
    fn version_ranges_parse_like_the_sftp_tab_shows_them() {
        assert_eq!(super::parse_versions("3-6"), Ok((3, 6)));
        assert_eq!(super::parse_versions(" 4 - 6 "), Ok((4, 6)));
        assert_eq!(super::parse_versions("5"), Ok((5, 5)));
        for bad in ["", "2-6", "3-7", "6-3", "x", "3-"] {
            assert!(super::parse_versions(bad).is_err(), "{bad:?}");
        }
    }
}
