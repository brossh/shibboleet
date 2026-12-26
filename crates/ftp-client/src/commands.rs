//! Everything besides copying: what is where, and changes to names.

use crate::connection::{check, Connection};
use crate::error::{FtpError, Result};
use crate::listing::{facts, format_time, parse_list, parse_mlsd, parse_time, Entry, Kind, Listed};
use crate::reply::Reply;

/// What a file looks like, to notice when it is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub size: Option<u64>,
    pub modified: Option<i64>,
}

/// The folder a path is in, and its name there.
pub(crate) fn split(path: &str) -> (&str, &str) {
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some(found) => found,
        None => ("/", path),
    }
}

fn worked(reply: &Reply) -> Result<()> { if reply.is_done() { Ok(()) } else { Err(FtpError::refused(reply)) } }

impl Connection {
    pub async fn list(&mut self, folder: &str) -> Result<Vec<Entry>> {
        let server = self.server().clone();
        if server.features().mlst && !server.learned().no_mlsd {
            match self.fetch(Vec::new(), &format!("MLSD {folder}")).await {
                Ok(listing) => return Ok(parse_mlsd(&listing)),
                Err(FtpError::Unsupported(_)) => server.learn(|learned| learned.no_mlsd = true),
                Err(error) => return Err(error),
            }
        }
        // Without the option hidden files are missing. A server that does not know it takes it for a name.
        let all = server.learned().list_all;
        let mut found = Vec::new();
        let mut refused = false;
        if all != Some(false) {
            match self.table(folder, "LIST -a").await {
                Ok((listed, blank)) => {
                    if !blank { server.learn(|learned| learned.list_all = Some(true)); }
                    if !blank || all == Some(true) { return self.in_utc(folder, listed).await; }
                    found = listed;
                }
                // That says nothing about the option, and hidden files must not disappear for good.
                Err(error) if error.is_lost() || error.is_without_data() || all == Some(true) => return Err(error),
                Err(_) => refused = true,
            }
        }
        let (listed, blank) = self.table(folder, "LIST").await?;
        if refused || !blank { server.learn(|learned| learned.list_all = Some(false)); }
        if !blank { found = listed; }
        self.in_utc(folder, found).await
    }

    /// LIST in the folder itself: names with spaces or stars in an argument are
    /// understood differently everywhere. Also tells whether nothing came at all.
    async fn table(&mut self, folder: &str, command: &str) -> Result<(Vec<Listed>, bool)> {
        let listing = match self.fetch(vec![format!("CWD {folder}")], command).await {
            // Some servers do not call an empty folder a success.
            Err(FtpError::Server { text, .. } | FtpError::NotFound(text)) if text.to_lowercase().contains("no files") => Vec::new(),
            other => other?,
        };
        let blank = listing.split(|byte| *byte == b'\n').all(|line| line.trim_ascii().is_empty() || line.starts_with(b"total "));
        Ok((parse_list(&listing, chrono::Utc::now().timestamp()), blank))
    }

    /// LIST shows the time on the clock of the server. One question about one
    /// file tells how far that clock is away from UTC.
    async fn in_utc(&mut self, folder: &str, listed: Vec<Listed>) -> Result<Vec<Entry>> {
        let server = self.server().clone();
        let mut zone = server.learned().zone;
        let sample = listed.iter().find(|listed| listed.exact && listed.entry.kind == Kind::File);
        if let (None, true, Some((name, Some(shown)))) = (zone, server.features().mdtm, sample.map(|sample| (&sample.entry.name, sample.entry.modified))) {
            let reply = self.ask(&format!("MDTM {}/{name}", folder.trim_end_matches('/'))).await?;
            let ahead = parse_time(&reply.text()).filter(|_| reply.is_done()).map(|time| shown - time);
            // Time zones are whole quarters of an hour, and listings leave out the seconds.
            let quarters = ahead.map(|ahead| (ahead + 450).div_euclid(900) * 900);
            zone = Some(quarters.filter(|zone| (ahead.unwrap_or_default() - zone).abs() <= 60 && zone.abs() <= 14 * 3600).unwrap_or(0));
            server.learn(|learned| learned.zone = zone);
        }
        Ok(listed.into_iter().map(|Listed { mut entry, exact }| {
            if exact { entry.modified = entry.modified.map(|time| time - zone.unwrap_or(0)); }
            entry
        }).collect())
    }

    /// What the server says about a path when it is asked for this one only, or why it says nothing.
    async fn look(&mut self, path: &str) -> Result<Result<Entry, Vec<FtpError>>> {
        let server = self.server().clone();
        let name = match split(path).1 { "" => "/", name => name };
        if server.features().mlst {
            let reply = self.ask(&format!("MLST {path}")).await?;
            let found = reply.lines.iter().skip(1).find_map(|line| facts(line.trim_start()));
            if let (true, Some((entry, _))) = (reply.is_done(), found) { return Ok(Ok(Entry { name: name.into(), ..entry })); }
            match FtpError::refused(&reply) {
                _ if reply.is_done() || reply.is_unknown() || reply.code == 501 => {}
                error if error.is_missing() => return Err(FtpError::NotFound(reply.to_string())),
                error => return Err(error),
            }
        }
        // The answers are told apart by their form, because some servers do not keep their order.
        let (size, time, enter) = (format!("SIZE {path}"), format!("MDTM {path}"), format!("CWD {path}"));
        let replies = if server.takes_several() { self.ask_all(&[size, time, enter]).await? } else {
            let size = self.ask(&size).await?;
            let next = if size.is_done() { &time } else { &enter };
            vec![size, self.ask(next).await?]
        };
        let told: Vec<String> = replies.iter().filter(|reply| reply.code == 213).map(Reply::text).collect();
        let modified = told.iter().find_map(|text| parse_time(text));
        let size = told.iter().filter(|text| parse_time(text).is_none()).find_map(|text| text.parse().ok());
        let entry = Entry { name: name.into(), kind: Kind::Directory, size: None, modified, permissions: None, link_target: None };
        if replies.iter().any(|reply| matches!(reply.code, 200 | 250)) { return Ok(Ok(entry)); }
        if size.is_some() { return Ok(Ok(Entry { kind: Kind::File, size, ..entry })); }
        Ok(Err(replies.iter().filter(|reply| reply.code >= 400).map(FtpError::refused).collect()))
    }

    pub async fn stat(&mut self, path: &str) -> Result<Entry> {
        match self.look(path).await? {
            Ok(entry) => Ok(entry),
            Err(problems) => self.stat_in_list(path, problems).await,
        }
    }

    /// The list of the folder tells whether something is closed or not there at all.
    async fn stat_in_list(&mut self, path: &str, problems: Vec<FtpError>) -> Result<Entry> {
        let (folder, name) = split(path);
        if name.is_empty() || problems.iter().all(|error| matches!(error, FtpError::NotFound(_))) {
            return Err(problems.into_iter().next().unwrap_or(FtpError::NotFound(path.into())));
        }
        self.list(folder).await?.into_iter().find(|entry| entry.name == name).ok_or_else(|| FtpError::NotFound(path.into()))
    }

    /// What has this name, if anything has it. For a name that is free this is much cheaper
    /// than [`Self::stat`]: some servers tell nothing but "550 Could not get file size", and
    /// the list of a whole folder is not worth it to learn what they mean.
    pub async fn find(&mut self, path: &str) -> Result<Option<Entry>> {
        let found = match self.look(path).await {
            Ok(Err(problems)) if !problems.is_empty() && problems.iter().all(FtpError::is_missing) => return Ok(None),
            Ok(Err(problems)) => self.stat_in_list(path, problems).await,
            Ok(Ok(entry)) => Ok(entry),
            Err(error) => Err(error),
        };
        match found {
            Err(FtpError::NotFound(_)) => Ok(None),
            found => found.map(Some),
        }
    }

    pub async fn stamp(&mut self, path: &str) -> Result<Stamp> {
        if self.server().features().mlst {
            let reply = self.ask(&format!("MLST {path}")).await?;
            if let (true, Some((entry, _))) = (reply.is_done(), reply.lines.iter().skip(1).find_map(|line| facts(line.trim_start()))) {
                return Ok(Stamp { size: entry.size, modified: entry.modified });
            }
        }
        let size = self.ask(&format!("SIZE {path}")).await?;
        let modified = self.ask(&format!("MDTM {path}")).await?;
        Ok(Stamp { size: size.text().parse().ok().filter(|_| size.code == 213), modified: parse_time(&modified.text()).filter(|_| modified.code == 213) })
    }

    /// `None` when the server does not tell.
    pub async fn size(&mut self, path: &str) -> Result<Option<u64>> {
        let reply = self.ask(&format!("SIZE {path}")).await?;
        if reply.code == 213 { return Ok(reply.text().parse().ok()); }
        match FtpError::refused(&reply) {
            error @ FtpError::NotFound(_) => Err(error),
            _ => Ok(None),
        }
    }

    /// A folder that is there already is no error.
    pub async fn make_dir(&mut self, path: &str) -> Result<()> {
        let reply = self.ask(&format!("MKD {path}")).await?;
        if reply.is_done() || self.ask(&format!("CWD {path}")).await?.is_done() { return Ok(()); }
        Err(FtpError::refused(&reply))
    }

    pub async fn remove_file(&mut self, path: &str) -> Result<()> { worked(&self.ask(&format!("DELE {path}")).await?) }
    pub async fn remove_dir(&mut self, path: &str) -> Result<()> { worked(&self.ask(&format!("RMD {path}")).await?) }

    pub async fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        // Not both at once: a server that works on several commands at a time could take the new name for another file.
        check(to)?;
        let reply = self.ask(&format!("RNFR {from}")).await?;
        if !reply.wants_more() { return Err(FtpError::refused(&reply)); }
        worked(&self.ask(&format!("RNTO {to}")).await?)
    }

    /// Sets the time of a file that has just arrived. If possible nobody waits for the answer,
    /// which saves a round trip for every small file.
    pub async fn set_modified_behind(&mut self, path: &str, seconds: i64) {
        let told = self.server().features().mfmt && format_time(seconds).is_some_and(|time| self.tell(&format!("MFMT {time} {path}")));
        if !told { let _ = self.set_modified(path, seconds).await; }
    }

    /// `false`: the server cannot do it.
    pub async fn set_modified(&mut self, path: &str, seconds: i64) -> Result<bool> {
        let server = self.server().clone();
        let Some(time) = format_time(seconds) else { return Ok(false) };
        let features = server.features();
        if features.mfmt {
            let reply = self.ask(&format!("MFMT {time} {path}")).await?;
            return if reply.is_done() { Ok(true) } else if reply.is_unknown() { Ok(false) } else { Err(FtpError::refused(&reply)) };
        }
        // vsftpd knows no MFMT, but its MDTM takes a time as well. Others look for a file with that name.
        let sets = server.learned().mdtm_sets;
        if !features.mdtm || sets == Some(false) { return Ok(false); }
        let reply = self.ask(&format!("MDTM {time} {path}")).await?;
        let set = reply.is_done() && parse_time(&reply.text()).is_none_or(|told| told == seconds);
        if !set && sets == Some(true) { return Err(FtpError::refused(&reply)); }
        server.learn(|learned| learned.mdtm_sets = Some(set));
        Ok(set)
    }

    /// `false`: the server cannot do it.
    pub async fn set_permissions(&mut self, path: &str, mode: u32) -> Result<bool> {
        let server = self.server().clone();
        if server.learned().no_chmod { return Ok(false); }
        let reply = self.ask(&format!("SITE CHMOD {:03o} {path}", mode & 0o7777)).await?;
        if reply.is_unknown() || matches!(reply.code, 501 | 503) {
            server.learn(|learned| learned.no_chmod = true);
            return Ok(false);
        }
        worked(&reply).map(|()| true)
    }
}
