//! Whom we trust, and how data connections prove that they belong to their
//! control connection.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use rustls_platform_verifier::Verifier;
use sha2::{Digest, Sha256};
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::client::Resumption;
use tokio_rustls::rustls::crypto::{aws_lc_rs, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{version, AlertDescription, CertificateError, ClientConfig, DigitallySignedStruct, Error, OtherError, SignatureScheme, SupportedProtocolVersion};

use crate::error::{FtpError, Result};

pub(crate) struct Tls {
    config: ClientConfig,
    /// Only TLS 1.2, whose sessions can be taken up any number of times.
    old: ClientConfig,
    pub name: ServerName<'static>,
}

impl Tls {
    pub fn new(host: &str, pinned: Option<[u8; 32]>) -> Result<Self> {
        let host = host.trim_matches(['[', ']']);
        let name = ServerName::try_from(host.to_owned()).map_err(|_| FtpError::Tls(format!("no certificate can be for {host:?}")))?;
        let provider = Arc::new(aws_lc_rs::default_provider());
        let trust = Arc::new(Trust::new(provider.clone(), pinned).map_err(|error| FtpError::Tls(error.to_string()))?);
        let config = |versions: &[&'static SupportedProtocolVersion]| -> Result<ClientConfig> {
            let builder = ClientConfig::builder_with_provider(provider.clone()).with_protocol_versions(versions).map_err(|error| FtpError::Tls(error.to_string()))?;
            Ok(builder.dangerous().with_custom_certificate_verifier(trust.clone()).with_no_client_auth())
        };
        Ok(Self { config: config(&[&version::TLS13, &version::TLS12])?, old: config(&[&version::TLS12])?, name })
    }

    /// The settings for one login and its data connections. Many servers want a
    /// data connection to take up the TLS session of its own control
    /// connection, so that nobody else can get in between. The sessions are kept
    /// in these settings, therefore no other login gets them.
    pub fn for_login(&self, old: bool) -> Arc<ClientConfig> {
        let mut config = if old { self.old.clone() } else { self.config.clone() };
        config.resumption = Resumption::in_memory_sessions(8);
        Arc::new(config)
    }
}

/// Travels through rustls as the reason why a certificate was refused.
#[derive(Debug, thiserror::Error)]
#[error("{reason}")]
struct Untrusted {
    sha256: [u8; 32],
    reason: String,
}

/// Trusts whom the system trusts, or exactly one certificate.
#[derive(Debug)]
struct Trust {
    system: Verifier,
    provider: Arc<CryptoProvider>,
    pinned: Option<[u8; 32]>,
    /// What was accepted before. A server that does not take up sessions shows
    /// its certificate for every file, and asking the system takes its time.
    accepted: Mutex<Option<CertificateDer<'static>>>,
}

impl Trust {
    fn new(provider: Arc<CryptoProvider>, pinned: Option<[u8; 32]>) -> Result<Self, Error> {
        Ok(Self { system: Verifier::new(provider.clone())?, provider, pinned, accepted: Mutex::new(None) })
    }
}

impl ServerCertVerifier for Trust {
    fn verify_server_cert(&self, certificate: &CertificateDer<'_>, others: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, Error> {
        let accepted = || self.accepted.lock().unwrap_or_else(PoisonError::into_inner);
        if accepted().as_ref() == Some(certificate) { return Ok(ServerCertVerified::assertion()); }
        let sha256: [u8; 32] = Sha256::digest(certificate).into();
        let verdict = match self.pinned {
            Some(pinned) if pinned == sha256 => Ok(()),
            Some(_) => Err("it is not the one that was accepted before".to_owned()),
            None => self.system.verify_server_cert(certificate, others, name, ocsp, now).map(drop).map_err(|error| reason(&error)),
        };
        verdict.map_err(|reason| Error::InvalidCertificate(CertificateError::Other(OtherError(Arc::new(Untrusted { sha256, reason })))))?;
        *accepted() = Some(certificate.clone().into_owned());
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(&self, message: &[u8], certificate: &CertificateDer<'_>, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, certificate, signature, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], certificate: &CertificateDer<'_>, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, certificate, signature, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn reason(error: &Error) -> String {
    use CertificateError as Bad;
    let Error::InvalidCertificate(bad) = error else { return error.to_string() };
    match bad {
        Bad::UnknownIssuer => "nobody this computer trusts has signed it".into(),
        Bad::Expired | Bad::ExpiredContext { .. } => "it has expired".into(),
        Bad::NotValidYet | Bad::NotValidYetContext { .. } => "it is not valid yet".into(),
        Bad::NotValidForName | Bad::NotValidForNameContext { .. } => "it belongs to another host".into(),
        Bad::Revoked => "it was revoked".into(),
        other => other.to_string(),
    }
}

/// Why no TLS connection came about.
pub(crate) fn problem(error: &io::Error) -> FtpError {
    let Some(inner) = error.get_ref().and_then(|inner| inner.downcast_ref::<Error>()) else {
        return FtpError::ConnectionLost("the server ended it while it was being secured".into());
    };
    match inner {
        Error::InvalidCertificate(CertificateError::Other(OtherError(other))) => match other.downcast_ref::<Untrusted>() {
            Some(untrusted) => FtpError::UntrustedCertificate { sha256: untrusted.sha256, reason: untrusted.reason.clone() },
            None => FtpError::Tls(other.to_string()),
        },
        Error::InvalidMessage(_) => FtpError::Tls("the server does not speak TLS here".into()),
        Error::AlertReceived(AlertDescription::ProtocolVersion) => FtpError::Tls("the server only knows versions of TLS that are not safe any more".into()),
        other => FtpError::Tls(other.to_string()),
    }
}

#[cfg(test)]
mod post_quantum {
    /// Without this rustls would offer it only after the classic groups.
    #[test]
    fn the_first_key_exchange_is_post_quantum() {
        use tokio_rustls::rustls::{crypto::aws_lc_rs::default_provider, NamedGroup};
        assert_eq!(default_provider().kx_groups[0].name(), NamedGroup::X25519MLKEM768);
    }
}
