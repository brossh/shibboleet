//! What the next connections for files know from the first one, against a server that asks
//! for codes, and one that leads to another.

use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::{Algorithm, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Msg, Response, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use ssh_transport::{
    Answer, AuthAnswer, AuthQuestion, ChallengeKind, Challenges, ConnectOptions, Credentials, JumpHost, KnownHosts, PromptContext, SshSession,
};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

#[derive(Default)]
struct Log {
    refused: AtomicUsize,
    opened: AtomicUsize,
    closed: AtomicUsize,
    /// Milliseconds until a channel opens.
    pause: AtomicU64,
}

#[derive(Clone)]
struct Server {
    log: Arc<Log>,
    password: &'static str,
    /// What is asked after the password, and "code" is the answer.
    second: Option<&'static str>,
    answers: usize,
}

fn ask(prompt: &'static str) -> Auth {
    Auth::Partial { name: Cow::Borrowed(""), instructions: Cow::Borrowed(""), prompts: Cow::Owned(vec![(Cow::Borrowed(prompt), false)]) }
}

impl Server {
    fn check(&self, right: bool) -> Auth {
        if right { return Auth::Accept; }
        self.log.refused.fetch_add(1, Ordering::SeqCst);
        let again = [MethodKind::Password, MethodKind::KeyboardInteractive];
        Auth::Reject { proceed_with_methods: Some(MethodSet::from(&again[..])), partial_success: false }
    }
}

impl russh::server::Handler for Server {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> { Ok(self.check(password == self.password)) }

    async fn auth_keyboard_interactive<'a>(&'a mut self, _user: &str, _methods: &str, response: Option<Response<'a>>) -> Result<Auth, Self::Error> {
        let Some(mut response) = response else { self.answers = 0; return Ok(ask("Password: ")) };
        let answer = response.next().map(|answer| String::from_utf8_lossy(&answer).into_owned()).unwrap_or_default();
        self.answers += 1;
        Ok(match self.second {
            Some(second) if self.answers == 1 && answer == self.password => ask(second),
            Some(_) => self.check(self.answers == 2 && answer == "code"),
            None => self.check(answer == self.password),
        })
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        self.log.opened.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(self.log.pause.load(Ordering::SeqCst))).await;
        reply.accept().await;
        // Only the client closes it.
        std::mem::forget(channel);
        Ok(())
    }

    /// SFTP "starts", but the program behind it never says a word.
    async fn subsystem_request(&mut self, id: ChannelId, name: &str, session: &mut Session) -> Result<(), Self::Error> {
        match name { "refused" => session.channel_failure(id), "unanswered" => Ok(()), _ => session.channel_success(id) }
    }

    async fn channel_close(&mut self, _: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
        self.log.closed.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn channel_open_direct_tcpip(&mut self, channel: Channel<Msg>, host: &str, port: u32, _: &str, _: u32, reply: ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        let Ok(mut there) = tokio::net::TcpStream::connect((host, port as u16)).await else { return Ok(()) };
        reply.accept().await;
        tokio::spawn(async move { let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut there).await; });
        Ok(())
    }
}

async fn server(password: &'static str, second: Option<&'static str>) -> (u16, Arc<Log>) {
    let method = if second.is_some() { MethodKind::KeyboardInteractive } else { MethodKind::Password };
    let mut config = russh::server::Config::default();
    config.methods = MethodSet::from(&[method][..]);
    config.keys = vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("host key")];
    config.auth_rejection_time = Duration::from_millis(1);
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let log = Arc::new(Log::default());
    let server = Server { log: log.clone(), password, second, answers: 0 };
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (config, server) = (config.clone(), server.clone());
            tokio::spawn(async move { if let Ok(session) = russh::server::run_stream(config, stream, server).await { let _ = session.await; } });
        }
    });
    (port, log)
}

fn known() -> Arc<Mutex<KnownHosts>> { Arc::new(Mutex::new(KnownHosts::in_memory())) }

fn options(port: u16, person: &Arc<Challenges>) -> ConnectOptions {
    let mut options = ConnectOptions::new("127.0.0.1", port, "tester");
    options.timeout = Duration::from_secs(5);
    options.ssh_config = None;
    options.auth_prompt = Some(PromptContext::new(person.clone(), person.new_attempt(), "test"));
    options
}

async fn answer(person: &Arc<Challenges>, text: &str) {
    for _ in 0..500 {
        if let Some(asked) = person.pending().into_iter().next() {
            let ChallengeKind::Auth(question) = asked.kind else { panic!("another question") };
            let text = Zeroizing::new(text.to_owned());
            let given = if matches!(question, AuthQuestion::Password { .. }) { AuthAnswer::Password(text) } else { AuthAnswer::Responses(vec![text]) };
            return person.answer(asked.id, Answer::Auth(given), None).expect("answer");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nobody asked for {text}");
}

/// Nobody can type a new code for each connection, and a wrong one may lock the account.
#[tokio::test(flavor = "multi_thread")]
async fn a_one_time_code_is_not_a_password() {
    for second in ["One-time password (OATH) for `tester': ", "Verification code: ", "Password from your telephone: "] {
        let (port, _) = server("right", Some(second)).await;
        let person = Challenges::new();
        let options = options(port, &person);
        let connect = tokio::spawn(async move { SshSession::connect(options, &Credentials::Interactive { keyboard_interactive: true }, known()).await });
        answer(&person, "right").await;
        answer(&person, "code").await;
        let session = connect.await.expect("task").expect("connected");
        assert!(session.came_in_by_hand(), "{second}");
    }
    // The password alone can be given again.
    let (port, _) = server("right", None).await;
    let session = SshSession::connect(options(port, &Challenges::new()), &Credentials::password("right"), known()).await.expect("connected");
    assert!(!session.came_in_by_hand());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_jump_host_accepted_is_used_there_again() {
    let (target, _) = server("target", None).await;
    let (jump, log) = server("jump", None).await;
    let person = Challenges::new();
    let mut first = options(target, &person);
    // One password is stored for both, but the jump host has another one.
    first.jump_host = Some(Box::new(JumpHost { options: Box::new(options(jump, &person)), credentials: Credentials::password("target") }));
    let connect = tokio::spawn(async move { SshSession::connect(first, &Credentials::password("target"), known()).await });
    answer(&person, "jump").await;
    let session = connect.await.expect("task").expect("connected");
    assert!(!session.came_in_by_hand());
    let refused = log.refused.load(Ordering::SeqCst);
    SshSession::connect(session.options_for_files(), &session.login_again().expect("credentials"), known()).await.expect("one more connection");
    assert_eq!(log.refused.load(Ordering::SeqCst), refused, "no wrong password goes there");
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_gives_up_while_sftp_starts_leaves_no_channel_open() {
    for (subsystem, pause, starts) in [("sftp", 0, 2), ("refused", 0, 2), ("unanswered", 0, 2), ("sftp", 300, 1)] {
        let (port, log) = server("right", None).await;
        log.pause.store(pause, Ordering::SeqCst);
        let mut options = options(port, &Challenges::new());
        options.timeout = Duration::from_millis(600);
        options.sftp_subsystem = subsystem.into();
        let session = SshSession::connect(options, &Credentials::password("right"), known()).await.expect("connected");
        let gave_up = tokio::time::timeout(Duration::from_millis(100), session.sftp()).await;
        assert!(!matches!(gave_up, Ok(Ok(_))), "{subsystem}");
        if starts == 2 {
            let error = session.sftp().await.expect_err("there is no SFTP").to_string();
            assert_eq!(error.contains("refused to start SFTP"), subsystem == "refused", "{subsystem}: {error}");
        }
        let count = |of: &AtomicUsize| of.load(Ordering::SeqCst);
        let end = tokio::time::Instant::now() + Duration::from_secs(10);
        while count(&log.closed) < starts {
            assert!(tokio::time::Instant::now() < end, "{subsystem}: {} of {} closed", count(&log.closed), count(&log.opened));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(count(&log.opened), starts);
    }
}
