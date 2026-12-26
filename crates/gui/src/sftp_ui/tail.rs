//! Only the end of a big file: a log of many gigabytes is rarely wanted as a whole.

use crate::i18n::tr;
use super::background::Progress;
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SIZES: [(u64, &str); 4] = [(1 << 20, "1 MB"), (10 << 20, "10 MB"), (100 << 20, "100 MB"), (1 << 30, "1 GB")];

/// `app.log` → `app (last 10 MB).log`, or with a number.
pub(super) fn target(folder: &Path, name: &str, size: &str, number: u32) -> PathBuf {
    let (stem, end) = match name.rfind('.') { Some(at) if at > 0 => name.split_at(at), _ => (name, "") };
    folder.join(if number == 1 { format!("{stem} (last {size}){end}") } else { format!("{stem} (last {size}, {number}){end}") })
}

/// Copy the last `bytes` of the file, starting with a whole line, into the first of `names`
/// that nothing has yet. Returns that name.
pub(super) async fn copy_end(sftp: &ssh_transport::SftpClient, remote: &str, bytes: u64, mut names: impl Iterator<Item = PathBuf>, progress: &Progress) -> Result<PathBuf, String> {
    let size = sftp.stat(remote).await.map_err(|e| e.to_string())?.size;
    let start = size.saturating_sub(bytes);
    // One byte earlier shows whether a line begins exactly here.
    let mut input = sftp.open_read(remote, start.saturating_sub(1)).await.map_err(|e| e.to_string())?;
    // A log goes on growing; stop where it ended at the start.
    let left = size - start.saturating_sub(1);
    progress.expect(left);
    let (local, output) = loop {
        let local = names.next().ok_or("no name is free")?;
        match tokio::fs::File::create_new(&local).await {
            Ok(file) => break (local, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", local.display())),
        }
    };
    let copied = fill(&mut input, output, start > 0, left, progress).await;
    if copied.is_err() { let _ = tokio::fs::remove_file(&local).await; }
    copied.map(|()| local)
}

/// Copy `left` bytes. `looking`: from the first line that begins in them.
async fn fill(input: &mut ssh_transport::sftp::RemoteFile, mut output: tokio::fs::File, mut looking: bool, mut left: u64, progress: &Progress) -> Result<(), String> {
    let mut buffer = vec![0; 256 * 1024];
    while left > 0 {
        if progress.stopped() { return Err("stopped".into()); }
        let wanted = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let mut count = input.read(&mut buffer[..wanted]).await.map_err(|e| e.to_string())?;
        if count == 0 { break; }
        // The first answers can be shorter than a line.
        while looking && count < wanted && !buffer[..count].contains(&b'\n') {
            let more = input.read(&mut buffer[count..wanted]).await.map_err(|e| e.to_string())?;
            if more == 0 { break; }
            count += more;
        }
        left -= count as u64;
        progress.add(count as u64);
        let mut part = &buffer[..count];
        if looking {
            // A file without line ends is kept as it is, apart from the extra byte.
            let cut = part.iter().position(|b| *b == b'\n').map_or(1, |at| at + 1);
            part = &part[cut.min(part.len())..];
            looking = false;
        }
        output.write_all(part).await.map_err(|e| e.to_string())?;
    }
    output.flush().await.map_err(|e| e.to_string())
}

impl SftpTab {
    /// The menu of sizes; only those smaller than the file.
    pub(super) fn end_menu(ui: &mut Ui, size: u64) -> Option<usize> {
        let mut chosen = None;
        crate::buttons::Button::new(crate::icons::FILE_ARROW_DOWN, tr("Download only the end")).anchor("menu.end_menu.download_only_the_end").menu(ui, |ui| {
            for (index, (_, label)) in SIZES.iter().enumerate().filter(|(_, (bytes, _))| *bytes < size) {
                if crate::automation::named(ui.button(tr!("Last {label}", label)), &format!("tail.{}", label.to_ascii_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_"))).clicked() { chosen = Some(index); ui.close(); }
            }
        });
        chosen
    }

    pub(super) fn has_end_menu(&self, row: &Row) -> bool { self.protocol == "SFTP" && !row.is_dir && row.size > SIZES[0].0 }

    pub(super) fn download_end(&mut self, row: &Row, index: usize) {
        let Some(sftp) = self.sftp_client() else { return; };
        let Some(name) = crate::mirror::local_name(&row.name) else { return self.note(tr!("Windows cannot store a file with the name “{}”.", row.name)); };
        let (bytes, label) = SIZES[index];
        let folder = self.local_dir.clone();
        let what = tr!("Downloading the last {label} of {}", row.name, label);
        self.note(format!("{what}…"));
        let progress = self.show_work(Progress::new(what, bytes).in_bytes());
        let (core, shared, ctx, remote) = (self.core.clone(), self.shared.clone(), self.ctx.clone(), row.path.clone());
        self.rt.spawn(async move {
            match copy_end(&sftp, &remote, bytes, (1..).map(|number| target(&folder, &name, label, number)), &progress).await {
                Ok(local) => core.info(format!("The end of {remote} is in {}.", local.display())),
                Err(e) => if !progress.stopped() { core.error(format!("Could not download the end of {remote}: {e}")); },
            }
            drop(progress);
            lock(&shared).changed_here();
            ctx.request_repaint();
        });
    }
}
