//! Where the bytes of a copy come from if that is another server. Every kind of server can
//! give what every other one takes.

use std::sync::Arc;

use ssh_transport::bulk::{Lanes, Seen, Stream};
use tokio_util::bytes::Bytes;

use super::copy::{fetch_small, text, Stamp, COMPARED, STEP_BACK};
use super::ftp::words;
use super::way::Way;

/// Gives the content of a file from this byte on.
pub(super) type Start = Arc<dyn Fn(u64) -> Stream + Send + Sync>;

impl Way {
    /// What the file looks like now.
    pub async fn look(&self, path: &str) -> Result<Stamp, String> {
        let folder = || "this is a folder now".to_owned();
        match self {
            Self::Ssh(lanes) => Ok(Stamp::seen(seen(lanes, path).await?)),
            Self::Ftp(client) => {
                let there = client.stat(path).await.map_err(words)?;
                if there.kind == ftp_client::Kind::Directory { return Err(folder()); }
                let size = match there.size {
                    Some(size) => size,
                    None => client.find_in_list(path).await.map_err(words)?.and_then(|listed| listed.size).ok_or("the server does not tell how long this file is")?,
                };
                Ok(Stamp { size, modified: there.modified.and_then(|time| u64::try_from(time).ok()) })
            }
            Self::Net(fs) => {
                let there = fs.find(path).await?.ok_or_else(|| format!("no such file: {path}"))?;
                if there.is_dir() { return Err(folder()); }
                Ok(Stamp { size: there.size, modified: there.modified.map(u64::from) })
            }
        }
    }

    /// At most so many bytes of a file.
    pub async fn bytes(&self, path: &str, from: u64, most: usize) -> Result<Vec<u8>, String> {
        match self {
            Self::Ssh(lanes) => {
                let lane = lanes.lane(false).await.map_err(text)?;
                let file = lane.sftp().open_read(path, from).await.map_err(text)?;
                let mut bytes = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut tokio::io::AsyncReadExt::take(file, most as u64), &mut bytes).await.map_err(text)?;
                Ok(bytes)
            }
            Self::Ftp(client) => client.read_from(path, from, most).await.map_err(words),
            Self::Net(fs) => {
                let (mut stream, mut bytes) = (fs.stream(path.to_owned(), from), Vec::new());
                while bytes.len() < most {
                    let Some(block) = stream.recv().await else { break };
                    bytes.extend_from_slice(&block.map_err(text)?);
                }
                bytes.truncate(most);
                Ok(bytes)
            }
        }
    }

    /// A small file in memory. `None` if it has not this size. `modified` is what a list of
    /// its folder said, and saves a question.
    pub async fn fetch(&self, path: &str, size: u64, modified: Option<u64>) -> Result<Option<(Bytes, Stamp)>, String> {
        if let Self::Ssh(lanes) = self { return fetch_small(lanes, path, size).await; }
        let stamp = match modified { Some(_) => Stamp { size, modified }, None => self.look(path).await? };
        if stamp.size != size { return Ok(None); }
        // One byte more tells whether it has grown.
        let content = self.bytes(path, 0, size as usize + 1).await?;
        Ok((content.len() as u64 == size).then(|| (content.into(), stamp)))
    }

    /// The content of the file that `stamp` describes. `None` if it is another one by now,
    /// as far as that is known already.
    pub async fn open(&self, path: &str, stamp: Stamp) -> Result<Option<Start>, String> {
        let path = path.to_owned();
        Ok(Some(match self {
            Self::Ssh(lanes) => {
                let seen = seen(lanes, &path).await?;
                if Stamp::seen(seen) != stamp { return Ok(None); }
                let lanes = lanes.clone();
                Arc::new(move |from| lanes.stream(path.clone(), from, seen))
            }
            Self::Ftp(client) => {
                let client = client.clone();
                Arc::new(move |from| client.stream(&path, Some(stamp.size), from))
            }
            Self::Net(fs) => {
                let fs = fs.clone();
                Arc::new(move |from| fs.stream(path.clone(), from))
            }
        }))
    }

    /// Whether the content of two files is the same just before `end`.
    pub async fn agrees(&self, path: &str, other: &Self, there: &str, end: u64) -> Result<bool, String> {
        let from = end.saturating_sub(COMPARED);
        let most = (end - from) as usize;
        let (one, two) = tokio::try_join!(self.bytes(path, from, most), other.bytes(there, from, most))?;
        Ok(one.len() == most && one == two)
    }

    /// From where a copy can go on that has brought `have` bytes: only if the end of what is
    /// there is the same as in the source.
    pub async fn goes_on_at(&self, path: &str, other: &Self, there: &str, have: u64) -> Result<u64, String> {
        let at = have.saturating_sub(STEP_BACK);
        if at < COMPARED { return Ok(0); }
        Ok(if self.agrees(path, other, there, at).await? { at } else { 0 })
    }
}

async fn seen(lanes: &Lanes, path: &str) -> Result<Seen, String> {
    let stat = lanes.lane(false).await.map_err(text)?.sftp().stat(path).await.map_err(text)?;
    if stat.is_dir() { return Err("this is a folder now".into()); }
    Ok(Seen::of(&stat))
}
