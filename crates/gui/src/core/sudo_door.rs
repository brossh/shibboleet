//! The way to root for the sudo calls of one command of an agent.
//!
//! On a server with a saved sudo password Shibboleet starts a helper as root, on a channel of its
//! own, and gives the password only there. For as long as the command runs, a program named sudo
//! stands first in its PATH, which asks the helper; see sudo_helper.sh. So the command runs as it
//! was written, and nothing in it can see the password or use a permission of sudo. What a call
//! may do is decided in [`super::sudo_sites`].

use oxideterm_parts::elevation::{classify_sudo_stderr, SftpElevationError};
use oxideterm_parts::shell::{encoded_posix_shell_command, shell_quote};
use ssh_transport::client::{ShellEvent, ShellReader, ShellWriter};
use std::convert::Infallible;
use zeroize::Zeroizing;

use super::ordinary::script_mark;
use super::sudo_sites::{Allowed, Answer, Call, Program, Script, NOT_RUN};
use super::*;

/// How long sudo may take to answer.
const PATIENCE: Duration = Duration::from_secs(20);
/// A password that sudo refused is not tried again before that. Some servers lock an account
/// after three wrong ones in a quarter of an hour.
const REST: Duration = Duration::from_secs(600);
/// How long programs that a command left in the background can still call sudo.
const AFTERWARDS: Duration = Duration::from_secs(600);
/// So many commands of a session can have left some; each one keeps a channel of the connection.
const MOST_AFTER: usize = 2;
/// More than that is no call of a program.
const LONGEST: usize = 16 * 1024 * 1024;
const REFUSED: &str = "sudo refused the saved password; an administrator has to correct it in the profile. Nothing was run";

/// Why there is no way to root.
enum Shut {
    Password,
    /// Another program holds the line over which sudo got the password.
    Watched,
    /// sudo does not let the account do this, or something is missing: what came instead.
    Away(String),
}

pub(super) struct Door {
    /// `None` once it is closed.
    line: Option<(ShellReader, ShellWriter)>,
    heard: Vec<u8>,
    /// Up to here there is no end of a line.
    seen: usize,
    folder: String,
    /// A call that was taken out of `heard`, for as long as its answer has not been sent.
    owed: Option<Owed>,
}

#[derive(Clone)]
struct Owed { pid: u64, since: u64, call: Option<Call>, answer: Answer }

impl Core {
    /// Open the way to root for a command that calls sudo. `None`: there is no saved password for
    /// it, or sudo does not let the account do that, and then sudo asks in the terminal as usual.
    pub(super) async fn sudo_door(&self, live: &LiveSession, command: &str, scripts: Vec<Script>, asked: bool) -> Result<Option<(Door, Allowed)>, String> {
        let place = self.agent_place(live);
        // root needs no password, and on another computer this one is not the right one.
        if place.foreign.is_some() || place.root && !place.lost { return Ok(None); }
        let folders = if place.cwd.is_empty() { place.home.iter().cloned().collect() } else { place.cwd };
        let allowed = Allowed::new(command, scripts, asked, folders, place.home);
        if !allowed.calls_sudo() { return Ok(None); }
        let Some(password) = self.sudo_password(&live.profile.name) else { return Ok(None) };
        if lock(&self.agent_control).refused.get(&live.profile.name).is_some_and(|at| at.elapsed() < REST) { return Err(REFUSED.into()); }
        let shell = self.existing_agent_terminal(live.id).map(|terminal| terminal.agent.place()).filter(|place| !place.lost).and_then(|place| place.shell);
        let door = Door::open(&live.session, &password, shell, allowed.signs).await;
        {
            let mut control = lock(&self.agent_control);
            if matches!(door, Err(Shut::Watched | Shut::Away(_))) { control.by_hand.insert(live.id); } else { control.by_hand.remove(&live.id); }
        }
        match door {
            Ok(door) => Ok(Some((door, allowed))),
            Err(Shut::Password) => {
                lock(&self.agent_control).refused.insert(live.profile.name.clone(), Instant::now());
                Err(REFUSED.into())
            }
            Err(Shut::Watched) => {
                self.error(format!("A program of the account on {} has the line open over which Shibboleet gives sudo the password. If you do not know that program, change the password. The command runs without the saved one.", live.profile.name));
                Ok(None)
            }
            Err(Shut::Away(why)) => {
                self.trace("sudo", || {
                    // A terminal in between repeats what it gets, and that was the password.
                    let why: String = why.replace(password.as_str(), redact::HIDDEN).chars().take(400).collect();
                    serde_json::json!({"session": live.id, "no_way_to_root": why})
                });
                Ok(None)
            }
        }
    }

    /// What the person has to know about the sudo calls of a command before they decide.
    pub(super) fn sudo_warning(&self, live: &LiveSession, command: &str, scripts: Vec<Script>) -> Option<String> {
        if !self.has_sudo_password(&live.profile.name) { return None; }
        let mut allowed = Allowed::new(command, scripts, true, Vec::new(), None);
        allowed.signs &= self.existing_agent_terminal(live.id).is_none_or(|terminal| terminal.agent.signs());
        allowed.warning()
    }
}

/// Answer the sudo calls of a command for as long as it runs.
pub(super) async fn answer_sudo(core: &Core, live: &LiveSession, door: &mut Option<(Door, Allowed)>) -> Infallible {
    if let Some((door, allowed)) = door { door.serve(core, live, allowed, None).await; }
    // Also if the helper is gone: the calls notice that themselves.
    std::future::pending().await
}

/// What the shell of the account starts. The helper itself comes over the input, so that no list
/// of processes shows it.
fn start(nonce: &str, sudo: &[String]) -> String {
    let places = sudo.iter().map(|path| shell_quote(path)).collect::<Vec<_>>().join(" ");
    let listen = format!(r#"BROSSH_ROOT=; echo {nonce}:ready; while IFS= read -r b_l; do [ "$b_l" = {nonce}:go ] && break; BROSSH_ROOT="$BROSSH_ROOT$b_l
"; done; eval "$BROSSH_ROOT""#);
    format!(r#"s=
for p in {places}; do if [ -x "$p" ]; then s=$p; break; fi; done
[ -n "$s" ] || exit 127
TERM=${{TERM:-xterm-256color}}
export TERM
exec "$s" -k -S -p '{nonce}:ask;' -- /bin/sh -c {} brossh "$s""#, shell_quote(&listen))
}

/// `shell`: the number of the shell in which the command will run. `key`: what it signs its calls with.
fn helper(shell: Option<u32>, signs: bool, key: &str) -> String {
    [
        ("@CALL@", include_str!("sudo_call.sh").replace("\r\n", "\n").trim_end()),
        ("@OWN@", include_str!("sudo_own.sh").replace("\r\n", "\n").trim_end()),
        ("@SHELL@", &shell.map(|pid| pid.to_string()).unwrap_or_default()),
        ("@SIGN@", if signs { "yes" } else { "" }),
        ("@KEY@", key),
    ].iter().fold(include_str!("sudo_helper.sh").replace("\r\n", "\n"), |text, (mark, with)| text.replace(mark, with))
}

fn random_name() -> Result<String, Shut> {
    let mut random = [0u8; 16];
    platform::random(&mut random).map_err(|e| Shut::Away(e.to_string()))?;
    Ok(hex::encode(random))
}

fn find(text: &[u8], what: &str) -> Option<usize> { text.windows(what.len()).position(|w| w == what.as_bytes()) }

impl Door {
    async fn open(session: &SshSession, password: &str, shell: Option<u32>, signs: bool) -> Result<Self, Shut> {
        let nonce = random_name()?;
        let helper = helper(shell, signs, &random_name()?);
        let line = encoded_posix_shell_command(&start(&nonce, &ssh_transport::sftp::sudo_paths()));
        // Until this returns, the door closes itself if it is given up.
        let mut door = Self { line: None, heard: Vec::new(), seen: 0, folder: String::new(), owed: None };
        let opened = async {
            door.line = Some(session.exec_dialog(&line).await.map_err(|e| Shut::Away(e.to_string()))?);
            door.enter(&nonce, password, &helper).await
        };
        match tokio::time::timeout(PATIENCE, opened).await {
            Ok(opened) => opened.map(|()| door),
            Err(_) => Err(door.away("it took too long")),
        }
    }

    /// There is no way, and this is what came instead of one.
    fn away(&self, why: &str) -> Shut {
        let said = String::from_utf8_lossy(&self.heard);
        Shut::Away(if said.trim().is_empty() { why.to_owned() } else { format!("{why}: {}", said.trim()) })
    }

    /// Give sudo the password, and the shell of root its work.
    async fn enter(&mut self, nonce: &str, password: &str, helper: &str) -> Result<(), Shut> {
        let (ready, ask) = (format!("{nonce}:ready\n"), format!("{nonce}:ask;"));
        let mut asked = false;
        loop {
            if let Some(at) = find(&self.heard, &ready) { self.heard.drain(..at + ready.len()); break; }
            if let Some(at) = find(&self.heard, &ask) {
                if asked { return Err(Shut::Password); }
                asked = true;
                self.heard.drain(..at + ask.len());
                let mut answer = Zeroizing::new(Vec::with_capacity(password.len() + 1));
                answer.extend_from_slice(password.as_bytes());
                answer.push(b'\n');
                self.say(&answer).await?;
            }
            if !self.hear().await {
                let said = String::from_utf8_lossy(&self.heard);
                let wrong = asked && matches!(classify_sudo_stderr(&said, Some(&ask), true), Some(SftpElevationError::AuthFailed));
                return Err(if wrong { Shut::Password } else { self.away("sudo has ended") });
            }
        }
        self.say(format!("{helper}\n{nonce}:go\n").as_bytes()).await?;
        loop {
            if let Some(line) = self.next_line() {
                if line == "watched" { return Err(Shut::Watched); }
                let folder = line.strip_prefix("open ").filter(|f| f.starts_with('/') && f.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)));
                self.folder = folder.ok_or_else(|| Shut::Away(format!("the shell of root says {line}")))?.to_owned();
                return Ok(());
            }
            if !self.hear().await { return Err(self.away("the shell of root has ended")); }
        }
    }

    async fn say(&self, bytes: &[u8]) -> Result<(), Shut> {
        let gone = || Shut::Away("the connection is closed".into());
        let Some((_, writer)) = &self.line else { return Err(gone()) };
        writer.send(bytes).await.map_err(|_| gone())
    }

    /// Wait for more; false at the end.
    async fn hear(&mut self) -> bool {
        let Some((reader, _)) = &mut self.line else { return false };
        loop {
            match reader.next().await {
                Some(ShellEvent::Output(bytes)) => {
                    if self.heard.len() + bytes.len() > LONGEST { return false; }
                    self.heard.extend_from_slice(&bytes);
                    return true;
                }
                Some(ShellEvent::Exit(_)) => {}
                Some(ShellEvent::Closed) | None => return false,
            }
        }
    }

    fn next_line(&mut self) -> Option<String> {
        let Some(end) = self.heard[self.seen..].iter().position(|b| *b == b'\n').map(|at| self.seen + at) else {
            self.seen = self.heard.len();
            return None;
        };
        self.seen = 0;
        let line: Vec<u8> = self.heard.drain(..=end).collect();
        Some(String::from_utf8_lossy(&line[..end]).into_owned())
    }

    /// What has to stand in the PATH of the command.
    pub fn folder(&self) -> &str { &self.folder }

    /// The command for a shell that runs only this and ends.
    pub fn before(&self, command: &str) -> String {
        format!("'{0}/sudo' --brossh-line && export PATH=\"{0}:$PATH\"\ntest -p '{0}/line' && . '{0}/line' 2>/dev/null\n{command}", self.folder)
    }

    /// Answer every call of sudo until the helper says this, or is gone. The end of the command
    /// can stop this anywhere, and then it goes on where it was.
    async fn serve(&mut self, core: &Core, live: &LiveSession, allowed: &mut Allowed, until: Option<&str>) {
        loop {
            if let Some(Owed { pid, since, call, answer }) = self.owed.clone() {
                let answer = unchanged(core, live, allowed, answer).await;
                core.trace("sudo", || for_log(live.id, call.as_ref(), &answer));
                if self.say(order(pid, since, call.as_ref(), &answer).as_bytes()).await.is_err() { return; }
                self.owed = None;
                continue;
            }
            let Some(line) = self.next_line() else {
                if !self.hear().await { return; }
                continue;
            };
            if until == Some(line.as_str()) { return; }
            if line == "spied" {
                core.error(format!("A program of the account on {} reads along what Shibboleet tells the shell. If you do not know that program, look for it and change the password.", live.profile.name));
            }
            let Some((pid, since, call)) = read_call(&line, &self.folder) else { continue };
            let answer = match &call {
                Some(call) => allowed.answer(call),
                None => Answer::Say(1, format!("Shibboleet cannot read the words of this call. {NOT_RUN}")),
            };
            self.owed = Some(Owed { pid, since, call, answer });
        }
    }

    /// The command has ended. What it left in the background goes on, and can call sudo for a while.
    pub async fn finish(mut self, core: &Core, live: &LiveSession, mut allowed: Allowed) {
        // The shell gets nothing new before the helper knows that this command is over.
        let ended = async {
            if self.say(b"\nend\n").await.is_ok() { self.serve(core, live, &mut allowed, Some("ended")).await; }
        };
        if tokio::time::timeout(Duration::from_secs(5), ended).await.is_err() { return; }
        let me = lock(&core.self_ref).upgrade();
        let (Some(core), Some(live), Ok(epoch)) = (me, core.session(live.id), core.agent_epoch()) else { return self.quit().await };
        let stop = epoch.child_token();
        {
            let mut control = lock(&core.agent_control);
            let doors = control.doors.entry(live.id).or_default();
            doors.retain(|door| !door.is_cancelled());
            doors.push(stop.clone());
            for old in doors.iter().rev().skip(MOST_AFTER) { old.cancel(); }
        }
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(AFTERWARDS) => {}
                _ = stop.cancelled() => {}
                _ = self.serve(&core, &live, &mut allowed, Some("idle")) => {}
            }
            stop.cancel();
            self.quit().await;
        });
    }

    /// Nobody can call sudo any more; what runs goes on.
    async fn quit(mut self) {
        let told = self.say(b"\nquit\n").await.is_ok();
        let Some((mut reader, writer)) = self.line.take() else { return };
        let ended = async { while !matches!(reader.next().await, Some(ShellEvent::Closed) | None) {} };
        if told { let _ = tokio::time::timeout(Duration::from_secs(10), ended).await; }
        let _ = writer.close().await;
    }
}

/// Without [`Door::finish`] everything that still runs as root is stopped: the end of the line tells the helper.
impl Drop for Door {
    fn drop(&mut self) {
        let Some((_, writer)) = self.line.take() else { return };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        runtime.spawn(async move { let _ = writer.close().await; });
    }
}

/// A script that was looked into can have changed since, also by the command itself.
async fn unchanged(core: &Core, live: &LiveSession, allowed: &Allowed, answer: Answer) -> Answer {
    let Answer::Run { scripts, .. } = &answer else { return answer };
    for check in scripts {
        let Some(script) = allowed.script(check.script) else { continue };
        let why = match core.read_script(live, &check.path).await {
            Ok((content, _)) if script_mark(&content) == script.mark => continue,
            Ok(_) => "is not what it was when the command was allowed".to_owned(),
            Err(why) => format!("could not be read again ({why}), so Shibboleet cannot tell whether it is what was allowed"),
        };
        return Answer::Say(1, format!("{} {why}. Send the part with it as a command of its own. {NOT_RUN}", script.word));
    }
    answer
}

/// A call and its answer for the full log. There passwords are only found in a text that looks like
/// a command, and the values of the variables have no place in it.
fn for_log(session: u64, call: Option<&Call>, answer: &Answer) -> serde_json::Value {
    let call = call.map(|call| serde_json::json!({
        "words": call.words.join(" "), "folder": call.folder, "signed": call.signed, "input": call.fed,
        "through": call.way.as_ref().map(|way| way.iter().map(|program| program.words.join(" ")).collect::<Vec<_>>()),
        "variables": call.values.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
    }));
    let answer = match answer {
        Answer::Run { input, .. } => serde_json::json!({"run": true, "input": input}),
        Answer::Usual(option) => serde_json::json!({"usual": option}),
        Answer::Say(code, text) => serde_json::json!({"code": code, "text": text}),
    };
    serde_json::json!({"session": session, "call": call, "answer": answer})
}

/// One line of the helper: who calls, and if it can be read, what.
fn read_call(line: &str, folder: &str) -> Option<(u64, u64, Option<Call>)> {
    let parts: Vec<&str> = line.strip_prefix("call ")?.split(' ').collect();
    let [pid, since, way, sign, input, place, words, values] = parts.as_slice() else { return None };
    let (pid, since) = (pid.parse().ok()?, since.parse().ok()?);
    let text = |value: &str| String::from_utf8(hex::decode(value).ok()?).ok();
    // The kernel ends every word with a zero.
    let list = |value: &str| -> Option<Vec<String>> { Some(text(value)?.strip_suffix('\0')?.split('\0').map(str::to_owned).collect()) };
    let one = |value: &str| text(value).map(|t| t.strip_suffix('\n').map(str::to_owned).unwrap_or(t));
    let call = || {
        let mut said = list(words)?;
        // sh, and the program that made the call
        if said.get(1).map(String::as_str) != Some(&format!("{folder}/sudo")) { return None; }
        said.drain(..2);
        let mut steps = way.split(',');
        let way = (steps.next() == Some("yes")).then(|| steps.map(|step| {
            let (file, words) = step.split_once(':')?;
            Some(Program { file: one(file)?, words: list(words)? })
        }).collect::<Option<Vec<_>>>()).flatten();
        let values = if *values == "-" { Vec::new() } else { list(values)?.iter().filter_map(|v| v.split_once('=')).map(|(n, v)| (n.to_owned(), v.to_owned())).collect() };
        let signed = match *sign { "own" => Some(true), "other" => Some(false), _ => None };
        Some(Call { pid, since, way, signed, fed: *input == "in", folder: one(place)?, words: said, values })
    };
    Some((pid, since, call()))
}

/// The answer as the helper reads it, on a line of its own. A # at its end says that it is whole.
fn order(pid: u64, since: u64, call: Option<&Call>, answer: &Answer) -> String {
    const HINT: &str = "it got no input. If it wanted an answer, use an option such as -y, or send the answer in: echo y | sudo ...";
    let quote = |word: &str| shell_quote(word).replace('\n', "'\"$b_n\"'");
    match answer {
        Answer::Run { settings, by_sudo, words, input, without, asks, detached, .. } => {
            let note = if without.is_empty() { String::new() } else { format!("sudo does not get {} from the environment. If the command needs that, write sudo NAME=value in front of it", without.join(", ")) };
            let (folder, signed) = call.map_or(("", None), |call| (call.folder.as_str(), call.signed));
            let sign = match signed { Some(true) if *detached => "detached", Some(true) => "own", _ => "-" };
            let mut line = format!("\nrun {pid} {since} {} {sign}", if *input { "in" } else { "-" });
            for text in [folder, &note, if *asks { HINT } else { "" }] { line.push(' '); line.push_str(&quote(text)); }
            line.push_str(&format!(" {}", settings.len()));
            for setting in settings { line.push(' '); line.push_str(&quote(setting)); }
            if *by_sudo { line.push_str(" \"$b_sudo\" -n"); }
            for word in words { line.push(' '); line.push_str(&quote(word)); }
            line + " #\n"
        }
        Answer::Usual(option) => format!("\nsay {pid} {since} own {option} #\n"),
        Answer::Say(code, text) => format!("\nsay {pid} {since} {code} {} #\n", quote(&text.replace('\n', " "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(folder: &str, words: &[&str]) -> Call {
        Call { pid: 7, since: 8, way: Some(Vec::new()), signed: Some(true), fed: true, folder: folder.into(), words: words.iter().map(|w| (*w).to_owned()).collect(), values: Vec::new() }
    }

    #[test]
    fn an_order_is_one_line_whatever_stands_in_it() {
        let odd = "a\nquit\n' #\nend";
        let run = Answer::Run { settings: vec![format!("A={odd}")], by_sudo: false, words: vec!["echo".into(), odd.into(), String::new()], input: true, scripts: Vec::new(), without: vec!["B".into()], asks: true, detached: true };
        for answer in [run, Answer::Say(1, odd.into()), Answer::Usual("-n")] {
            let line = order(7, 8, Some(&call(odd, &[])), &answer);
            assert!(line.starts_with('\n') && line.ends_with(" #\n") && line.matches('\n').count() == 2, "{line:?}");
        }
        assert_eq!(order(7, 8, None, &Answer::Usual("-n")), "\nsay 7 8 own -n #\n");
    }

    #[test]
    fn a_call_is_read_as_the_helper_writes_it() {
        let line = |way: &str, sign: &str, words: &str| format!("call 7 8 {way} {sign} in {} {} {}", hex::encode("/srv/two words\n"), hex::encode(words), hex::encode("A=1\0B=x=y\0odd\0"));
        let read = |line: &str| read_call(line, "/run/x");
        let step = format!("{}:{}", hex::encode("/usr/bin/xargs\n"), hex::encode("xargs\0sudo\0id\0"));
        let found = read(&line(&format!("yes,{step}"), "other", "/bin/sh\0/run/x/sudo\0id\0\0a b\0")).unwrap().2.unwrap();
        let program = Program { file: "/usr/bin/xargs".into(), words: vec!["xargs".into(), "sudo".into(), "id".into()] };
        let values = vec![("A".to_owned(), "1".to_owned()), ("B".to_owned(), "x=y".to_owned())];
        assert_eq!(found, Call { way: Some(vec![program]), signed: Some(false), values, ..call("/srv/two words", &["id", "", "a b"]) });
        // Without a way from the shell, and from a shell that cannot sign.
        let found = read(&line("no", "-", "sh\0/run/x/sudo\0")).unwrap().2.unwrap();
        assert!(found.way.is_none() && found.signed.is_none() && found.words.is_empty());
        // Another program with this number is answered too, but not run.
        assert_eq!(read(&line("yes", "own", "/bin/sh\0/tmp/sudo\0id\0")), Some((7, 8, None)));
        assert_eq!(read(&line("yes", "own", "id")), Some((7, 8, None)));
        for other in ["", "open /run/x", "call 7 8 yes", "call x 8 yes own in - - -"] { assert_eq!(read(other), None, "{other}"); }
    }
}
