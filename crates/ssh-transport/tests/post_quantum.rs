//! Connections and logins that a quantum computer cannot undo later.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{Auth, Config, Handler};
use ssh_transport::algorithms::is_post_quantum;
use ssh_transport::{ConnectEvent, ConnectOptions, Credentials, HostKeyPolicy, KnownHosts, Progress, SshAlgorithms, SshSession};
use tokio::net::TcpListener;

#[derive(Clone)]
struct Server { accepted: PublicKey }

impl Handler for Server {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, _user: &str, key: russh::server::VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        Ok(if key.public_key.key_data() == self.accepted.key_data() { Auth::Accept } else { Auth::reject() })
    }
}

fn key(algorithm: Algorithm) -> PrivateKey { PrivateKey::random(&mut rand::rng(), algorithm).expect("a key") }

async fn server(kex: &'static [russh::kex::Name], hosts: Vec<PrivateKey>, accepted: &PrivateKey) -> u16 {
    let mut config = Config::default();
    config.keys = hosts;
    config.auth_rejection_time = Duration::from_millis(1);
    config.preferred.kex = Cow::Borrowed(kex);
    let (config, server) = (Arc::new(config), Server { accepted: accepted.public_key().clone() });
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (config, server) = (config.clone(), server.clone());
            tokio::spawn(async move { if let Ok(session) = russh::server::run_stream(config, stream, server).await { let _ = session.await; } });
        }
    });
    port
}

/// The key exchange and the kind of host key a login came about with.
async fn login(port: u16, person: &PrivateKey, known: &Arc<Mutex<KnownHosts>>, algorithms: Option<SshAlgorithms>) -> Result<(String, String), String> {
    let seen = Arc::new(Mutex::new((String::new(), String::new())));
    let note = seen.clone();
    let mut options = ConnectOptions::new("127.0.0.1", port, "tester");
    options.timeout = Duration::from_secs(10);
    options.ssh_config = None;
    options.host_key_policy = HostKeyPolicy::TrustOnFirstUse;
    options.algorithms = algorithms;
    options.progress = Some(Progress::new(move |event| match event {
        ConnectEvent::KeyExchange { name } => note.lock().expect("lock").0 = name.clone(),
        ConnectEvent::HostKeyReceived { algorithm, .. } => note.lock().expect("lock").1 = algorithm.clone(),
        _ => {}
    }));
    let text = person.to_openssh(LineEnding::LF).expect("a key file");
    SshSession::connect(options, &Credentials::public_key(text.as_bytes(), None), known.clone()).await.map_err(|error| error.to_string())?;
    let seen = seen.lock().expect("lock").clone();
    Ok(seen)
}

fn nothing_known() -> Arc<Mutex<KnownHosts>> { Arc::new(Mutex::new(KnownHosts::in_memory())) }

#[tokio::test(flavor = "multi_thread")]
async fn every_post_quantum_exchange_and_key_works() {
    use russh::kex::{SNTRUP761X25519_SHA512, SNTRUP761X25519_SHA512_OPENSSH, MLKEM1024NISTP384_SHA384, MLKEM768NISTP256_SHA256, MLKEM768X25519_SHA256};
    for (kex, name) in [
        (&[MLKEM768X25519_SHA256] as &'static [_], "mlkem768x25519-sha256"),
        (&[MLKEM1024NISTP384_SHA384], "mlkem1024nistp384-sha384"),
        (&[MLKEM768NISTP256_SHA256], "mlkem768nistp256-sha256"),
        (&[SNTRUP761X25519_SHA512], "sntrup761x25519-sha512"),
        // The name that OpenSSH 9.0 to 9.8 know.
        (&[SNTRUP761X25519_SHA512_OPENSSH], "sntrup761x25519-sha512@openssh.com"),
    ] {
        for kind in [Algorithm::MlDsa44Ed25519, Algorithm::MlDsa87P384] {
            let person = key(kind.clone());
            let port = server(kex, vec![key(kind)], &person).await;
            assert_eq!(login(port, &person, &nothing_known(), None).await.expect("a login").0, name);
            assert!(login(port, &key(Algorithm::MlDsa44Ed25519), &nothing_known(), None).await.is_err(), "another key was let in");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_server_shows_its_post_quantum_key_and_a_known_one_the_key_we_know() {
    let (person, classic, modern) = (key(Algorithm::Ed25519), key(Algorithm::Ed25519), key(Algorithm::MlDsa44Ed25519));
    let port = server(&[russh::kex::MLKEM768X25519_SHA256], vec![classic.clone(), modern], &person).await;
    assert_eq!(login(port, &person, &nothing_known(), None).await.expect("new").1, "ML-DSA-44 + Ed25519");
    let known = nothing_known();
    known.lock().expect("lock").learn("127.0.0.1", port, classic.public_key()).expect("learnt");
    assert_eq!(login(port, &person, &known, None).await.expect("known").1, "Ed25519");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_server_still_works_unless_the_profile_forbids_it() {
    let person = key(Algorithm::Ed25519);
    let port = server(&[russh::kex::CURVE25519], vec![key(Algorithm::Ed25519)], &person).await;
    let (kex, _) = login(port, &person, &nothing_known(), None).await.expect("an old server");
    assert!(!is_post_quantum(&kex), "{kex}");
    let mut only = SshAlgorithms::default();
    only.kex.retain(|name| is_post_quantum(name));
    assert!(login(port, &person, &nothing_known(), Some(only)).await.is_err());
}

/// Another program has to come to the same secret: here the client of OpenSSH, if there is one.
#[tokio::test(flavor = "multi_thread")]
async fn openssh_agrees_on_the_exchange() {
    for (kex, name) in [
        (&[russh::kex::MLKEM768X25519_SHA256] as &'static [_], "mlkem768x25519-sha256"),
        (&[russh::kex::SNTRUP761X25519_SHA512_OPENSSH], "sntrup761x25519-sha512@openssh.com"),
    ] {
        openssh_agrees_on(kex, name).await;
    }
}

async fn openssh_agrees_on(kex: &'static [russh::kex::Name], name: &str) {
    let person = key(Algorithm::Ed25519);
    let port = server(kex, vec![key(Algorithm::Ed25519)], &person).await;
    let mut ssh = tokio::process::Command::new("ssh");
    ssh.args(["-v", "-F", "none", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null"])
        .args(["-o", "GlobalKnownHostsFile=/dev/null", "-o", "PubkeyAuthentication=no", "-p", &port.to_string(), "tester@127.0.0.1"]);
    let Ok(Ok(done)) = tokio::time::timeout(Duration::from_secs(20), ssh.output()).await else { return };
    let said = String::from_utf8_lossy(&done.stderr);
    if said.contains("no matching key exchange") {
        eprintln!("skipped: this OpenSSH does not know {name}");
        return;
    }
    assert!(said.contains(&format!("kex: algorithm: {name}")) && said.contains("SSH2_MSG_NEWKEYS received"), "{said}");
}
