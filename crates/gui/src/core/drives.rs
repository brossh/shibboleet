//! Folders of a server as Windows drives. `webdav-drive` does the work; here are the
//! drives of each connection and what brings them back after it was lost.

use super::*;
use webdav_drive::Drive;

/// What was asked for, kept so that a lost connection can bring it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveWish {
    /// Empty for the folder the server starts in.
    pub folder: String,
    pub letter: Option<char>,
    pub read_only: bool,
}

pub struct RemoteDrive { pub wish: DriveWish, drive: Arc<Drive> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub session_id: u64,
    pub letter: char,
    pub folder: String,
    pub read_only: bool,
    /// Files whose last upload failed.
    pub unsaved: Vec<String>,
    /// Names Windows cannot show.
    pub skipped: usize,
}

/// `Auto` or a letter such as `R` or `R:`.
pub fn parse_letter(text: &str) -> Result<Option<char>, String> {
    let text = text.trim().trim_end_matches(['\\', '/']).trim_end_matches(':');
    if text.is_empty() || text.eq_ignore_ascii_case("auto") { return Ok(None); }
    match text.chars().collect::<Vec<_>>()[..] {
        [letter] if letter.is_ascii_alphabetic() => Ok(Some(letter.to_ascii_uppercase())),
        _ => Err(format!("'{text}' is not a drive letter")),
    }
}

impl Core {
    pub async fn connect_drive(self: &Arc<Self>, session_id: u64, wish: DriveWish) -> Result<char, String> {
        let live = self.session(session_id).ok_or("That session is gone.")?;
        let client = Arc::new(live.session.sftp().await.map_err(|e| e.to_string())?);
        let runtime = self.rt.clone();
        let asked = wish.clone();
        // Windows answers through the server this very process runs, so nothing here may wait for it.
        let (drive, letter) = tokio::task::spawn_blocking(move || {
            let drive = Drive::start(client, asked.folder, asked.read_only, runtime)?;
            let letter = drive.map(asked.letter)?;
            Ok::<_, webdav_drive::Error>((drive, letter))
        }).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let drive = Arc::new(drive);
        lock(&live.drives).push(RemoteDrive { wish, drive: drive.clone() });
        if live.session.is_closed() || self.session(session_id).is_none() {
            lock(&live.drives).retain(|d| !Arc::ptr_eq(&d.drive, &drive));
            let _ = tokio::task::spawn_blocking(move || drive.stop()).await;
            return Err("The connection was closed.".into());
        }
        Ok(letter)
    }

    pub fn drives(&self) -> Vec<DriveInfo> {
        self.sessions().iter().flat_map(|live| {
            lock(&live.drives).iter().filter_map(|d| Some(DriveInfo {
                session_id: live.id, letter: d.drive.letter()?, folder: d.wish.folder.clone(), read_only: d.wish.read_only,
                unsaved: d.drive.unsaved(), skipped: d.drive.skipped(),
            })).collect::<Vec<_>>()
        }).collect()
    }

    pub async fn disconnect_drive(&self, session_id: u64, letter: char) -> Result<(), String> {
        let live = self.session(session_id).ok_or("That session is gone.")?;
        let found = {
            let mut drives = lock(&live.drives);
            let at = drives.iter().position(|d| d.drive.letter() == Some(letter)).ok_or_else(|| format!("There is no drive {letter}: here."))?;
            drives.remove(at)
        };
        tokio::task::spawn_blocking(move || found.drive.stop()).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
    }

    /// Connect a drive and say how it went.
    pub fn connect_drive_soon(self: &Arc<Self>, session_id: u64, profile: String, wish: DriveWish) {
        let core = self.clone();
        self.rt.spawn(async move {
            let folder = if wish.folder.is_empty() { "the login folder".to_owned() } else { wish.folder.clone() };
            match core.connect_drive(session_id, wish).await {
                Ok(letter) => core.info(format!("{profile}: {folder} is now drive {letter}: in Windows.")),
                Err(e) => core.error(format!("{profile}: could not connect {folder} as a drive: {e}")),
            }
        });
    }

    /// Drives of the profile and those that a lost connection had.
    pub(super) fn start_drives(&self, live: &LiveSession, sftp: &vault_core::SftpPreferences) {
        if !cfg!(windows) { return; }
        let Some(core) = lock(&self.self_ref).upgrade() else { return; };
        let mut wishes = lock(&self.lost_drives).remove(&live.profile.name).unwrap_or_default();
        if sftp.drive_mapping {
            match parse_letter(&sftp.drive) {
                Ok(letter) => {
                    let folder = sftp.drive_folder.trim().to_owned();
                    if !wishes.iter().any(|w| w.folder == folder) { wishes.push(DriveWish { folder, letter, read_only: sftp.read_only }); }
                }
                Err(e) => self.error(format!("{}: {e}", live.profile.name)),
            }
        }
        for wish in wishes { core.connect_drive_soon(live.id, live.profile.name.clone(), wish); }
    }
}

/// Take all drives of a connection away; says what they were.
pub(super) async fn stop_drives(live: &LiveSession) -> Vec<DriveWish> {
    let drives: Vec<_> = lock(&live.drives).drain(..).collect();
    let mut wishes = Vec::new();
    for RemoteDrive { mut wish, drive } in drives {
        // The same letter again, not just any.
        wish.letter = drive.letter().or(wish.letter);
        wishes.push(wish);
        match tokio::task::spawn_blocking(move || drive.stop()).await {
            Ok(Err(e)) => log::warn!("drive: {e}"),
            Err(e) => log::warn!("drive: {e}"),
            Ok(Ok(())) => {}
        }
    }
    wishes
}

#[cfg(test)]
mod tests {
    #[test]
    fn letters_are_read_as_people_write_them() {
        use super::parse_letter;
        assert_eq!([" r:\\ ", "R", "auto", ""].map(|t| parse_letter(t).unwrap()), [Some('R'), Some('R'), None, None]);
        assert!(parse_letter("RR").is_err() && parse_letter("1:").is_err());
    }
}
