//! The tray icon: connection state, and quick access to live sessions.

#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod windows;
#[cfg(not(windows))]
pub use linux::TrayController;
#[cfg(windows)]
pub use windows::TrayController;

use crate::i18n::tr;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Snapshot {
    state: ConnectionState,
    sessions: usize,
    connecting: usize,
}

impl Snapshot {
    fn from_counts(sessions: usize, connecting: usize) -> Self {
        Self {
            sessions,
            connecting,
            state: if sessions > 0 {
                ConnectionState::Connected
            } else if connecting > 0 {
                ConnectionState::Connecting
            } else {
                ConnectionState::Disconnected
            },
        }
    }
    fn title(&self) -> String {
        match self.state {
            ConnectionState::Connected => tr!("Shibboleet — connected ({})", self.sessions),
            ConnectionState::Connecting => tr!("Shibboleet — connecting ({})", self.connecting),
            ConnectionState::Disconnected => tr("Shibboleet — disconnected").into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_state_prefers_live_sessions_then_connecting_attempts() {
        assert_eq!(
            Snapshot::from_counts(0, 0).state,
            ConnectionState::Disconnected
        );
        assert_eq!(
            Snapshot::from_counts(0, 1).state,
            ConnectionState::Connecting
        );
        assert_eq!(
            Snapshot::from_counts(2, 1).state,
            ConnectionState::Connected
        );
    }
}
