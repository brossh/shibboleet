use super::*;

/// Whoever follows the queue reads the whole list after each of these events.
const TRANSFERS_PUBLISHED_EVERY: Duration = Duration::from_millis(200);
/// Transfers often fail for one common reason, all within a moment.
const FAILURES_TOGETHER: Duration = Duration::from_secs(2);
/// Many small files end one after the other, and some of them share a frame.
const NEW_STATE_SHOWN_WITHIN: Duration = Duration::from_millis(50);
/// Not zero, because egui paints two frames for a request without a delay.
const PROGRESS_SHOWN_WITHIN: Duration = Duration::from_millis(1);

pub(super) fn transfer_info(j: &crate::transfers::Job) -> api::QueuedTransferInfo {
    use crate::transfers::{Direction, IfExists, JobState};
    let (state, error) = match &j.state {
        JobState::Queued => ("queued", None),
        JobState::Waiting => ("waiting", None),
        JobState::Paused => ("paused", None),
        JobState::Running => ("running", None),
        JobState::Done => ("done", None),
        JobState::Failed(e) => ("failed", Some(e.clone())),
        JobState::TargetExists => ("target_exists", None),
    };
    api::QueuedTransferInfo {
        id: j.id,
        session_id: j.session_id,
        direction: match j.direction {
            Direction::Upload => "upload",
            Direction::Download => "download",
        }
        .into(),
        local_path: j.other_side(),
        remote_path: j.remote.clone(),
        state: state.into(),
        error,
        if_exists: match j.if_exists {
            IfExists::Ask => "ask",
            IfExists::Overwrite => "overwrite",
            IfExists::Fail => "fail",
        }
        .into(),
        size: j.size,
        done: j.done,
        elapsed_secs: j.elapsed.as_secs_f64(),
        bytes_per_sec: j.speed,
    }
}



impl Core {
    pub(super) fn transfer_failure_notification(state: &str, remote: &str) -> Option<(String, String)> {
        let reason = audit::observe(
            state.strip_prefix("failed: "),
            "sftp",
            "transfer_failure_notification",
            file!(),
            line!(),
        )?;
        Some(("Transfer failed".into(), format!("{remote}: {reason}")))
    }

    /// One text for all of them: a thousand failures are not a thousand windows.
    pub(super) fn transfer_failures_notification(failures: &[(String, String)]) -> Option<(String, String)> {
        let (remote, reason) = failures.first()?;
        let (title, first) = Self::transfer_failure_notification(&format!("failed: {reason}"), remote)?;
        Some(match failures.len() - 1 {
            0 => (title, first),
            more => (format!("{} transfers failed", more + 1), format!("{first}, and {more} more")),
        })
    }

    pub fn transfers(&self) -> &Arc<TransferQueue> {
        &self.transfers
    }

    /// Pass on what happens in the queue: to the window that has to be drawn, to
    /// agents that follow the list, and as a notification if something failed.
    pub(super) fn watch_transfers(self: &Arc<Self>) {
        let (changed, mut changes) = tokio::sync::mpsc::channel::<()>(1);
        let (failed, mut failures) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
        let weak = Arc::downgrade(self);
        // What the last run left in the queue is no news.
        let seen = Mutex::new(self.transfers.revision());
        self.transfers.set_on_change(move |state_changed| {
            let Some(core) = weak.upgrade() else { return };
            if state_changed {
                // If the last one has not been published yet, it stands for this one too.
                let _ = changed.try_send(());
                let news = {
                    let mut seen = lock(&seen);
                    let news = core.transfers.changes_since(*seen);
                    *seen = news.revision;
                    news.jobs
                };
                for job in news {
                    if let crate::transfers::JobState::Failed(reason) = job.state { let _ = failed.send((job.remote, reason)); }
                }
            }
            let ctx = lock(&core.ctx).clone();
            if let Some(ctx) = ctx { ctx.request_repaint_after(if state_changed { NEW_STATE_SHOWN_WITHIN } else { PROGRESS_SHOWN_WITHIN }); }
        });
        let weak = Arc::downgrade(self);
        self.rt.spawn(async move {
            while changes.recv().await.is_some() {
                let Some(core) = weak.upgrade() else { return };
                core.publish(LifecycleKind::TransfersChanged, None);
                drop(core);
                tokio::time::sleep(TRANSFERS_PUBLISHED_EVERY).await;
            }
        });
        let weak = Arc::downgrade(self);
        self.rt.spawn(async move {
            while let Some(first) = failures.recv().await {
                tokio::time::sleep(FAILURES_TOGETHER).await;
                let mut all = vec![first];
                while let Ok(next) = failures.try_recv() { all.push(next); }
                let Some(core) = weak.upgrade() else { return };
                let Some((title, body)) = Self::transfer_failures_notification(&all) else { continue };
                core.notify(UiEvent::DesktopNotification { title, body, level: NotificationLevel::Error, reconnecting: false });
            }
        });
    }
}
