//! Whose certificate a server shows, before any password goes to it.

use std::sync::{Arc, Mutex, PoisonError};

use rustls_platform_verifier::Verifier;
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::crypto::{aws_lc_rs, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};

use crate::Problem;

/// The certificate, and why this computer does not trust it.
type Seen = Option<(String, Option<String>)>;

/// Writes down the certificate and what the system thinks of it.
#[derive(Debug)]
struct Look { system: Verifier, provider: Arc<CryptoProvider>, seen: Mutex<Seen> }

impl ServerCertVerifier for Look {
    fn verify_server_cert(&self, certificate: &CertificateDer<'_>, others: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, Error> {
        let sha256 = Sha256::digest(certificate).iter().map(|byte| format!("{byte:02x}")).collect();
        let verdict = self.system.verify_server_cert(certificate, others, name, ocsp, now).err().map(|error| reason(&error));
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = Some((sha256, verdict));
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(&self, message: &[u8], certificate: &CertificateDer<'_>, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, certificate, signature, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], certificate: &CertificateDer<'_>, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, certificate, signature, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { self.provider.signature_verification_algorithms.supported_schemes() }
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

/// `Ok(true)`: the system trusts the server. `Ok(false)`: it shows the certificate that was accepted before.
/// The connection ends after the handshake; nothing is sent through it.
pub(crate) async fn check(host: &str, port: u16, accepted: Option<&str>) -> Result<bool, Problem> {
    let other = |error: &dyn std::fmt::Display| Problem::Other(error.to_string());
    let host = host.trim_matches(['[', ']']);
    let name = ServerName::try_from(host.to_owned()).map_err(|_| Problem::Other(format!("no certificate can be for {host:?}")))?;
    let provider = Arc::new(aws_lc_rs::default_provider());
    let look = Arc::new(Look { system: Verifier::new(provider.clone()).map_err(|e| other(&e))?, provider: provider.clone(), seen: Mutex::default() });
    let config = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().map_err(|e| other(&e))?
        .dangerous().with_custom_certificate_verifier(look.clone()).with_no_client_auth();
    let stream = TcpStream::connect((host, port)).await.map_err(|error| Problem::Unreachable(error.to_string()))?;
    tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, stream).await.map_err(|error| Problem::Other(format!("no secure connection: {error}")))?;
    let (sha256, reason) = look.seen.lock().unwrap_or_else(PoisonError::into_inner).take().ok_or_else(|| Problem::Other("the server shows no certificate".into()))?;
    match (accepted, reason) {
        (Some(accepted), _) if accepted == sha256 => Ok(false),
        (Some(_), Some(_)) => Err(Problem::Certificate { sha256, reason: "it is not the one that was accepted before".into() }),
        (_, None) => Ok(true),
        (None, Some(reason)) => Err(Problem::Certificate { sha256, reason }),
    }
}
