//! More connections to a server that is open already, for the files that are copied. They
//! sign in exactly as the person did and ask nobody anything. Where that is not possible,
//! the files go over the connection that is there.

use ssh_transport::bulk::Connect;
use ssh_transport::Credentials;

use super::connection::knock_ports;
use super::sudo::connection_of;
use super::*;

/// Two that knock at the same time spoil each other's sequence.
static KNOCKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

impl Core {
    /// How the transfer queue opens another connection to the server of a session. `None`
    /// if somebody would have to type a code or touch a key once more.
    pub(super) fn further_connections(self: &Arc<Self>, session_id: u64) -> Option<Connect> {
        let live = self.session(session_id)?;
        if live.session.came_in_by_hand() { return None; }
        let core = Arc::downgrade(self);
        Some(Arc::new(move || {
            let core = core.clone();
            Box::pin(async move {
                let closed = || TransportError::ConnectionLost("the session is closed".into());
                let core = core.upgrade().ok_or_else(closed)?;
                let live = core.session(connection_of(session_id)).filter(|live| !live.session.is_closed()).ok_or_else(closed)?;
                let files = live.files(session_id).map_err(TransportError::AuthSetup)?;
                let creds = match live.session.login_again() {
                    Some(creds) => creds,
                    None => core.key_again(&live).map_err(TransportError::Key)?,
                };
                let options = live.session.options_for_files();
                let alone = if live.knock.enabled { Some(KNOCKING.lock().await) } else { None };
                knock_ports(&options.host, &live.knock, options.timeout).await;
                let session = SshSession::connect(options, &creds, core.known_hosts.clone()).await?;
                drop(alone);
                if !live.further.swap(true, Ordering::Relaxed) {
                    core.info(format!("{}: files are copied over further connections, as many as make it faster.", live.profile.name));
                }
                Ok(session.with_files_of(&files))
            })
        }))
    }

    /// The private key of a profile. A session does not keep it, so it has to be unlocked
    /// still.
    fn key_again(&self, live: &LiveSession) -> Result<Credentials, String> {
        let (_, mut creds) = self.with_vault(|vault| ssh_transport::resolve(&*vault, &live.profile.name).map_err(|e| e.to_string()))?;
        match &mut creds {
            Credentials::PublicKey { private_key, passphrase } => if keyring::Key::openssh_is_encrypted(private_key).map_err(|e| e.to_string())? {
                let id = live.profile.secret_id.as_deref().unwrap_or_default();
                *passphrase = Some(lock(&self.key_passphrases).get(id).cloned().ok_or("the key is locked again")?);
            },
            // `None`: the key that ~/.ssh/config names. It is read again when it connects.
            Credentials::PublicKeyCertificate { .. } | Credentials::None => {}
            _ => return Err("the profile signs in in another way now".into()),
        }
        Ok(creds)
    }
}
