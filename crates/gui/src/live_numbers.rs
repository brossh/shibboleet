//! Addresses, ports and process numbers in terminal output, explained under the pointer:
//! which of the person's servers an address is, what listens on a port, what a process is.
//! Nothing is asked of the server before the pointer rests on a number.

use crate::i18n::tr;
use std::collections::HashMap;
use std::net::IpAddr;
use std::ops::Range;
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

use egui::{Rect, RichText};
use oxideterm_parts::shell::encoded_posix_shell_command;
use regex::Regex;

use crate::core::{Core, UiEvent};
use crate::theme::Tokens;

/// The pointer rests this long before the server is asked.
const REST: Duration = Duration::from_millis(350);
/// An answer is about "now" for so long.
const FRESH: Duration = Duration::from_secs(15);
const PATIENCE: Duration = Duration::from_secs(8);
const LINE_LIMIT: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Thing {
    Address(IpAddr, Option<u16>),
    Port(u16),
    Process(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub line: usize,
    /// In characters.
    pub range: Range<usize>,
    pub thing: Thing,
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).unwrap_or_else(|e| unreachable!("a constant pattern must compile: {e}")))
}

fn port(text: &str) -> Option<u16> { text.parse().ok().filter(|p| *p > 0) }

fn in_line(line: &str) -> Vec<(Range<usize>, Thing)> {
    static V4: OnceLock<Regex> = OnceLock::new();
    static V6: OnceLock<Regex> = OnceLock::new();
    static ANY: OnceLock<Regex> = OnceLock::new();
    static PORT: OnceLock<Regex> = OnceLock::new();
    static PROCESS: OnceLock<Regex> = OnceLock::new();
    static LOG: OnceLock<Regex> = OnceLock::new();
    static NETSTAT: OnceLock<Regex> = OnceLock::new();
    let mut found: Vec<(Range<usize>, Thing)> = Vec::new();
    let mut add = |range: Range<usize>, thing: Option<Thing>| {
        let Some(thing) = thing else { return };
        if !found.iter().any(|(r, _)| r.start < range.end && range.start < r.end) { found.push((range, thing)); }
    };
    let before = |at: usize| line[..at].chars().next_back();
    let after = |at: usize| { let mut rest = line[at..].chars(); (rest.next(), rest.next()) };
    for c in regex(&V4, r"(\d{1,3}(?:\.\d{1,3}){3})(?::(\d{1,5}))?").captures_iter(line) {
        let (Some(whole), Some(ip)) = (c.get(0), c.get(1)) else { continue };
        // Parts of longer numbers and versions are not addresses.
        if before(whole.start()).is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')) || line[..whole.start()].to_ascii_lowercase().trim_end().ends_with("version") { continue; }
        if matches!(after(whole.end()), (Some(c), _) if c.is_alphanumeric() || c == '_') || matches!(after(whole.end()), (Some('.' | '-'), Some(c)) if c.is_ascii_digit()) && c.get(2).is_none() { continue; }
        let Ok(address) = ip.as_str().parse::<std::net::Ipv4Addr>() else { continue };
        let number = c.get(2).and_then(|p| port(p.as_str()));
        let here = address.is_loopback() || address.is_unspecified();
        if address.octets()[0] == 255 || address.is_broadcast() { continue; }
        let thing = match (here, number) { (true, Some(p)) => Some(Thing::Port(p)), (true, None) => None, (false, p) => Some(Thing::Address(address.into(), p)) };
        add(whole.range(), thing);
    }
    for c in regex(&ANY, r"(?:^|\s)((?:\*|::|\[::1?\]|localhost):(\d{1,5}))\b").captures_iter(line) {
        if let (Some(whole), Some(p)) = (c.get(1), c.get(2)) { add(whole.range(), port(p.as_str()).map(Thing::Port)); }
    }
    for c in regex(&V6, r"\[([0-9A-Fa-f:.]{3,45})\](?::(\d{1,5}))?|\b([0-9A-Fa-f]{1,4}:[0-9A-Fa-f:]{2,41}[0-9A-Fa-f])\b").captures_iter(line) {
        let (Some(whole), Some(ip)) = (c.get(0), c.get(1).or_else(|| c.get(3))) else { continue };
        let Ok(address) = ip.as_str().parse::<std::net::Ipv6Addr>() else { continue };
        if address.is_loopback() || address.is_unspecified() || address.is_multicast() { continue; }
        add(whole.range(), Some(Thing::Address(address.into(), c.get(2).and_then(|p| port(p.as_str())))));
    }
    let lower = line.to_ascii_lowercase();
    // `from 1.2.3.4 port 51514` in a log is the other side's port, picked by chance.
    let from_outside = lower.contains(" from ") && lower.contains(" port ") && lower.contains("ssh");
    for c in regex(&PORT, r"(?i)\bport(?:\s+is\s+|\s*[:=]\s*|\s+)(\d{1,5})\b|(\b\d{1,5})/(?:tcp|udp)\b").captures_iter(line) {
        let Some(number) = c.get(1).filter(|_| !from_outside).or_else(|| c.get(2)) else { continue };
        // The right side of `8080->80/tcp` is inside a container.
        if line[..number.start()].ends_with('>') { continue; }
        add(number.range(), port(number.as_str()).map(Thing::Port));
    }
    let process = |text: &str| text.parse::<u32>().ok().filter(|p| *p > 0).map(Thing::Process);
    for c in regex(&PROCESS, r"(?i)\b(?:pid|process)(?:\s*[:=]\s*|\s+)(\d{1,7})\b").captures_iter(line) {
        if let Some(number) = c.get(1) { add(number.range(), process(number.as_str())); }
    }
    for c in regex(&LOG, r"\w\[(\d{1,7})\]:").captures_iter(line) {
        if let Some(number) = c.get(1) { add(number.range(), process(number.as_str())); }
    }
    if lower.starts_with("tcp") || lower.starts_with("udp") {
        if let Some(number) = regex(&NETSTAT, r"\s(\d{1,7})/\S").captures(line).and_then(|c| c.get(1)) { add(number.range(), process(number.as_str())); }
    }
    found
}

/// The numbers under a heading `PID`, as `ps`, `top` and `lsof` print them.
fn columns(lines: &[String]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut end: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        let words = line.split_whitespace().count();
        let heading = (words >= 3).then(|| (0..chars.len().saturating_sub(2)).find(|&i| {
            chars[i..i + 3] == ['P', 'I', 'D'] && (i == 0 || chars[i - 1] == ' ') && chars.get(i + 3).is_none_or(|c| *c == ' ')
        })).flatten();
        if let Some(at) = heading { end = Some(at + 3); continue; }
        let Some(stop) = end else { continue };
        let digits = stop <= chars.len() && chars.get(stop).is_none_or(|c| *c == ' ');
        let start = if digits { (0..stop).rev().take_while(|&i| chars[i].is_ascii_digit()).last() } else { None };
        match start.filter(|&s| s == 0 || chars[s - 1] == ' ').and_then(|s| Some((s, chars[s..stop].iter().collect::<String>().parse::<u32>().ok()?))) {
            Some((start, number)) if number > 0 => found.push(Found { line: index, range: start..stop, thing: Thing::Process(number) }),
            _ => end = None,
        }
    }
    found
}

/// What can be explained in these lines.
pub fn find(lines: &[String]) -> Vec<Found> {
    let mut all = columns(lines);
    for (index, line) in lines.iter().enumerate() {
        if line.len() > LINE_LIMIT || !line.bytes().any(|b| b.is_ascii_digit()) { continue; }
        let chars = |byte: usize| line[..byte].chars().count();
        for (range, thing) in in_line(line) {
            let range = chars(range.start)..chars(range.end);
            if !all.iter().any(|f| f.line == index && f.range.start < range.end && range.start < f.range.end) { all.push(Found { line: index, range, thing }); }
        }
    }
    all
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub title: String,
    pub lines: Vec<String>,
    /// Saved servers with this address.
    pub servers: Vec<String>,
}

fn plain(text: &str, limit: usize) -> String {
    let mut out: String = text.trim().chars().filter(|c| !c.is_control()).take(limit).collect();
    if text.trim().chars().count() > limit { out.push('…'); }
    out
}

fn duration(seconds: u64) -> String {
    match seconds {
        ..60 => tr!("{seconds} s", seconds),
        60..3600 => tr!("{} min", seconds / 60),
        3600..86400 => tr!("{} h", seconds / 3600),
        _ => tr!("{n} day" | "{n} days" % (seconds / 86400) as usize),
    }
}

async fn run(core: &Core, session_id: u64, command: &str) -> Result<String, String> {
    let live = core.session(session_id).ok_or(tr("The connection is closed."))?;
    match tokio::time::timeout(PATIENCE, live.session.exec(command)).await {
        Ok(Ok(output)) => Ok(output.stdout_lossy()),
        Ok(Err(e)) => Err(tr!("The server did not answer: {e}", e)),
        Err(_) => Err(tr("The server did not answer in time.").into()),
    }
}

fn say_port(listing: &str, number: u16, place: &str) -> Vec<String> {
    let services = match crate::system_ports::parse(listing) { Ok(services) => services, Err(e) => return vec![e] };
    let mut lines: Vec<String> = Vec::new();
    for service in services.iter().filter(|s| s.port == number) {
        let who = if service.program.is_empty() { tr("a program of another user") } else { &service.program };
        let address = service.address.trim_matches(['[', ']']);
        let reach = if address.starts_with("127.") || address == "::1" { tr("only from this server itself").to_owned() }
            else if matches!(address, "*" | "0.0.0.0" | "::") { tr("on every address").to_owned() } else { format!("on {address}") };
        lines.push(plain(&tr!("Port {number}{place}: {who} listens, {reach}.", number, place, who, reach), 200));
    }
    if lines.is_empty() { lines.push(tr!("Port {number}{place}: nothing listens there now.", number, place)); }
    lines
}

fn say_process(output: &str, number: u32) -> Answer {
    let mut answer = Answer { title: tr!("Process {number}", number), ..Answer::default() };
    let line = |name: &str| output.lines().find_map(|l| l.strip_prefix(name)).map(str::trim).filter(|l| !l.is_empty());
    let Some(facts) = line("ps:") else {
        answer.lines.push(tr("There is no such process now.").into());
        return answer;
    };
    let mut words = facts.split_whitespace();
    let (user, age, cpu, memory) = (words.next().unwrap_or("?"), words.next(), words.next().unwrap_or("?"), words.next());
    if let Some(command) = line("args:") { answer.lines.push(plain(command, 160)); }
    let age = age.and_then(|a| a.parse().ok()).map(|a| tr!(", runs for {}", duration(a))).unwrap_or_default();
    let memory = memory.and_then(|m| m.parse::<u64>().ok()).map(|m| tr!(", {} MB of memory", m / 1024)).unwrap_or_default();
    answer.lines.push(plain(&tr!("User {user}{age}, {cpu} % CPU{memory}.", user, age, cpu, memory), 200));
    if let Some(unit) = line("unit:") { answer.lines.push(tr!("Service {}.", plain(unit.trim_end_matches(".service"), 80))); }
    let mut ports: Vec<u16> = output.lines().filter_map(|l| l.strip_prefix("port:")?.trim().rsplit(':').next()?.parse().ok()).collect();
    ports.sort_unstable();
    ports.dedup();
    if !ports.is_empty() { answer.lines.push(tr!("Listens on {}.", ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", "))); }
    answer
}

fn say_address(output: &str, address: IpAddr, answer: &mut Answer) -> bool {
    let own = output.lines().filter_map(|l| l.strip_prefix("own:")).any(|l| l.trim().parse() == Ok(address));
    if own { answer.lines.push(tr("This is an address of the server you are on.").into()); }
    if let Some(name) = output.lines().find_map(|l| l.strip_prefix("name:")).map(str::trim).filter(|n| !n.is_empty()) { answer.lines.push(tr!("Its name is {}.", plain(name, 100))); }
    // Without `ss` nobody has counted.
    if !own && output.lines().any(|l| l.trim_end() == "counted:") {
        let mut ports: Vec<u16> = Vec::new();
        let mut count = 0;
        for line in output.lines().filter_map(|l| l.strip_prefix("open:")) {
            let mut sides = line.split_whitespace();
            let (Some(here), Some(there)) = (sides.next(), sides.next()) else { continue };
            let Some((host, _)) = there.rsplit_once(':') else { continue };
            let host = host.trim_matches(['[', ']']).trim_start_matches("::ffff:");
            if host.parse() != Ok(address) { continue; }
            count += 1;
            if let Some(port) = here.rsplit(':').next().and_then(|p| p.parse().ok()).filter(|p| *p < 32768 && !ports.contains(p)) { ports.push(port); }
        }
        ports.sort_unstable();
        let where_ = if ports.is_empty() { String::new() } else { tr!(", to port {} here", ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")) };
        answer.lines.push(match count { 0 => tr("No open connection with this server now.").into(), 1 => tr!("1 open connection with this server now{where_}.", where_), n => tr!("{n} open connections with this server now{where_}.", n, where_) });
    }
    own
}

/// The saved servers at this address. Names are looked up here, except for servers that
/// are reached through a proxy or another server.
async fn servers_at(core: &Core, address: IpAddr) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut lookups = Vec::new();
    for profile in core.profiles().unwrap_or_default() {
        if profile.host.trim_matches(['[', ']']).parse::<IpAddr>() == Ok(address) { names.push(profile.name); continue; }
        if profile.host.parse::<IpAddr>().is_ok() || lookups.len() >= 100 { continue; }
        let direct = core.get_profile_preferences(&profile.name).is_ok_and(|(_, p)| match p.proxy {
            Some(own) => !own.enabled && own.jump_host.trim().is_empty(),
            None => { let all = core.proxy_settings(); !all.use_proxy && all.jump_host.trim().is_empty() }
        });
        if direct { lookups.push((profile.name, format!("{}:{}", profile.host, profile.port))); }
    }
    for live in core.sessions() {
        if live.session.options().proxy.is_none() && live.session.options().jump_host.is_none() && live.session.socket_peer().ip().to_canonical() == address && !names.contains(&live.profile.name) { names.push(live.profile.name.clone()); }
    }
    let found = futures::future::join_all(lookups.into_iter().map(|(name, host)| async move {
        let addresses = tokio::time::timeout(Duration::from_secs(2), tokio::net::lookup_host(host)).await.ok()?.ok()?;
        addresses.into_iter().any(|a| a.ip().to_canonical() == address).then_some(name)
    })).await;
    for name in found.into_iter().flatten() { if !names.contains(&name) { names.push(name); } }
    names.sort();
    names
}

async fn explain(core: &Core, session_id: u64, thing: Thing) -> Answer {
    let failed = |title: String, why: String| Answer { title, lines: vec![why], servers: vec![] };
    match thing {
        Thing::Port(number) => {
            let title = tr!("Port {number}", number);
            match run(core, session_id, &crate::system_ports::command()).await {
                Ok(listing) => Answer { title, lines: say_port(&listing, number, " here"), servers: vec![] },
                Err(e) => failed(title, e),
            }
        }
        Thing::Process(number) => {
            let script = format!(r#"export LC_ALL=C
# The ps of busybox knows neither -p nor these columns.
if ps -p {number} >/dev/null 2>&1; then facts=$(ps -o user= -o etimes= -o pcpu= -o rss= -p {number} 2>/dev/null); args=$(ps -o args= -p {number} 2>/dev/null)
elif [ -r /proc/{number}/stat ] && ps 2>&1 </dev/null | grep -q '^ *1 '; then
  facts="$(stat -c %U /proc/{number}) $(awk 'NR == FNR {{up = $1; next}} {{sub(/.*\) /, ""); a = up - $20 / 100; printf "%d %.1f", a, (a > 0 ? ($12 + $13) / a : 0)}}' /proc/uptime /proc/{number}/stat) $(awk '/^VmRSS/ {{print $2; r = 1}} END {{if (!r) print 0}}' /proc/{number}/status)"
  args=$(tr '\0' ' ' </proc/{number}/cmdline 2>/dev/null)
fi
echo "ps: $facts"; echo "args: $args"
grep -ls '^pidfile=' /run/openrc/daemons/*/* 2>/dev/null | while read -r f; do p=$(sed -n 's/^pidfile=//p' "$f"); [ "$(cat "$p" 2>/dev/null)" = {number} ] && echo "unit: $(echo "$f" | cut -d/ -f5)"; done
echo "unit: $(sed -n 's#.*/\([^/]*\.service\).*#\1#p' /proc/{number}/cgroup 2>/dev/null | tail -n 1)"
command -v ss >/dev/null 2>&1 || netstat -tlnp 2>/dev/null | awk -v p="{number}/" 'index($7, p) == 1 {{print "port:" $4}}'
ss -ltnp 2>/dev/null | grep 'pid={number},' | awk '{{print "port:" $4}}'
exit 0"#);
            match run(core, session_id, &encoded_posix_shell_command(&script)).await {
                Ok(output) => say_process(&output, number),
                Err(e) => failed(tr!("Process {number}", number), e),
            }
        }
        Thing::Address(address, port) => {
            let mut answer = Answer { title: address.to_string(), ..Answer::default() };
            let script = format!(r#"export LC_ALL=C
ip -o addr show 2>/dev/null | awk '{{sub(/\/.*/, "", $4); print "own:" $4}}'
if command -v ss >/dev/null 2>&1; then echo counted:; fi
ss -tnH state established 2>/dev/null | awk '{{print "open:" $3, $4}}'
if command -v timeout >/dev/null 2>&1; then echo "name:$(timeout 2 getent hosts '{address}' 2>/dev/null | awk '{{print $2; exit}}')"; fi
exit 0"#);
            let command = encoded_posix_shell_command(&script);
            let (servers, output) = tokio::join!(servers_at(core, address), run(core, session_id, &command));
            answer.servers = servers;
            for name in &answer.servers { answer.lines.push(tr!("This is your server {}.", plain(name, 80))); }
            let own = match output { Ok(output) => say_address(&output, address, &mut answer), Err(e) => { answer.lines.push(e); false } };
            if answer.servers.is_empty() && !own { answer.lines.push(if core.is_unlocked() { tr("It is not one of your saved servers.") } else { tr("Unlock the vault to see whether it is one of your servers.") }.into()); }
            if let Some(number) = port {
                // Another server is asked only over a connection that is open anyway.
                let there = if own { Some(session_id) } else { core.sessions().iter().find(|live| answer.servers.contains(&live.profile.name) && !live.session.is_closed()).map(|live| live.id) };
                if let Some(id) = there {
                    if let Ok(listing) = run(core, id, &crate::system_ports::command()).await { answer.lines.extend(say_port(&listing, number, if own { " here" } else { " there" })); }
                }
            }
            answer
        }
    }
}

enum Knowledge { Asked(mpsc::Receiver<Answer>), Known(Answer, Instant) }

/// The explanation that is open in one terminal.
#[derive(Default)]
pub struct Explainer {
    known: HashMap<Thing, Knowledge>,
    /// The word under the pointer, since when, and where the box is.
    at: Option<(Thing, Rect, Instant)>,
    boxed: Option<Rect>,
    /// Every word with dots, for tests.
    #[cfg(test)]
    pub words: Vec<(Thing, Rect)>,
}

impl Explainer {
    /// `under` is the word under the pointer, if any, and where it stands.
    pub fn ui(&mut self, ctx: &egui::Context, id: egui::Id, core: &Arc<Core>, session_id: u64, under: Option<(Thing, Rect)>) {
        let now = Instant::now();
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let pressed = ctx.input(|i| i.pointer.any_down());
        // The way from the word to the box must not close it.
        let on_box = pointer.is_some_and(|p| self.boxed.zip(self.at).is_some_and(|(boxed, (_, word, _))| boxed.expand(6.0).union(word).contains(p) && (boxed.expand(6.0).contains(p) || word.expand(8.0).contains(p))));
        match under {
            Some((thing, rect)) if !on_box => match &mut self.at {
                Some((same, place, _)) if *same == thing && place.intersects(rect) => *place = rect,
                _ => { self.at = Some((thing, rect, now)); self.boxed = None; }
            },
            _ if !on_box => { self.at = None; self.boxed = None; }
            _ => {}
        }
        if ctx.input(|i| i.pointer.any_pressed()) && !pointer.zip(self.boxed).is_some_and(|(p, boxed)| boxed.contains(p)) { self.at = None; self.boxed = None; }
        let Some((thing, word, since)) = self.at else { return };
        if self.boxed.is_none() {
            // Selecting text is not a question.
            if pressed { self.at = Some((thing, word, now)); return; }
            if let Some(left) = REST.checked_sub(now - since).filter(|left| !left.is_zero()) { ctx.request_repaint_after(left); return; }
        }
        if let Some(Knowledge::Asked(answer)) = self.known.get(&thing) {
            match answer.try_recv() {
                Ok(answer) => { self.known.insert(thing, Knowledge::Known(answer, now)); }
                Err(mpsc::TryRecvError::Disconnected) => { self.known.remove(&thing); }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let old = matches!(self.known.get(&thing), Some(Knowledge::Known(_, at)) if at.elapsed() > FRESH) && self.boxed.is_none();
        if old || !self.known.contains_key(&thing) {
            if self.known.len() > 200 { self.known.clear(); }
            let (send, receive) = mpsc::channel();
            let (core, ctx) = (core.clone(), ctx.clone());
            core.runtime().clone().spawn(async move { let _ = send.send(explain(&core, session_id, thing).await); ctx.request_repaint(); });
            self.known.insert(thing, Knowledge::Asked(receive));
        }
        let t = Tokens::get(ctx);
        let shown = egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(word.left_bottom() + egui::vec2(0.0, 3.0)).constrain(true).show(ctx, |ui| {
            let frame = crate::dialogs::frame(ctx);
            let frame = frame.fill(egui::Color32::from_rgb(255, 255, 225)).stroke(egui::Stroke::new(1.0, t.text));
            frame.show(ui, |ui| {
                ui.set_max_width(420.0);
                match self.known.get(&thing) {
                    Some(Knowledge::Known(answer, _)) => {
                        ui.strong(&answer.title);
                        for line in &answer.lines { ui.add(egui::Label::new(RichText::new(line).color(t.text)).wrap()); }
                        for server in answer.servers.iter().filter(|name| core.session(session_id).is_none_or(|live| live.profile.name != **name)).take(3) {
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::TERMINAL, tr!("Open {server}", server))), &format!("explain.open.{:x}", crate::automation::key(server))).clicked() {
                                core.notify(UiEvent::OpenConnection { profile: server.clone(), files: false });
                            }
                        }
                    }
                    _ => { ui.horizontal(|ui| { crate::classic::busy(ui); ui.label(tr("Asking the server…")); }); }
                }
            });
        });
        self.boxed = Some(shown.response.rect);
    }

}

/// Dots under a word, quieter than the line of a link.
pub fn underline(painter: &egui::Painter, x: std::ops::RangeInclusive<f32>, y: f32, color: egui::Color32) {
    let mut at = *x.start() + 1.0;
    while at < *x.end() {
        painter.rect_filled(Rect::from_min_size(egui::pos2(at, y - 1.0), egui::vec2(1.0, 1.0)), 0.0, color);
        at += 3.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(text: &str) -> Vec<(String, Thing)> {
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let mut all: Vec<_> = find(&lines).into_iter().map(|f| (f.line, f.range.start, lines[f.line].chars().skip(f.range.start).take(f.range.len()).collect::<String>(), f.thing)).collect();
        all.sort_by_key(|(line, start, ..)| (*line, *start));
        all.into_iter().map(|(_, _, text, thing)| (text, thing)).collect()
    }
    fn address(text: &str, port: Option<u16>) -> Thing { Thing::Address(text.parse().unwrap(), port) }

    #[test]
    fn addresses_ports_and_processes_are_recognised() {
        assert_eq!(seen("ошибка: connect to 10.0.0.12:5432 failed"), [("10.0.0.12:5432".into(), address("10.0.0.12", Some(5432)))]);
        assert_eq!(seen("inet 10.0.2.15/24 brd 10.0.2.255 at 2001:db8::1 end."), [("10.0.2.15".into(), address("10.0.2.15", None)), ("10.0.2.255".into(), address("10.0.2.255", None)), ("2001:db8::1".into(), address("2001:db8::1", None))]);
        assert_eq!(seen("listening on 0.0.0.0:8080 and [::]:443, http://localhost:3000 or port 5432, 22/tcp").iter().map(|(_, t)| *t).collect::<Vec<_>>(), [Thing::Port(8080), Thing::Port(443), Thing::Port(5432), Thing::Port(22)]);
        assert_eq!(seen("Dec 24 10:00:01 web sshd[812]: Accepted publickey for root from 1.2.3.4 port 51514 ssh2"), [("812".into(), Thing::Process(812)), ("1.2.3.4".into(), address("1.2.3.4", None))]);
        assert_eq!(seen("LISTEN 0 128 *:9000 *:* users:((\"python3\",pid=4711,fd=3))"), [("*:9000".into(), Thing::Port(9000)), ("4711".into(), Thing::Process(4711))]);
        assert_eq!(seen("0.0.0.0:8080->80/tcp"), [("0.0.0.0:8080".into(), Thing::Port(8080))]);
    }

    #[test]
    fn ordinary_numbers_are_left_alone() {
        for line in ["Python 3.12.1 at 12:34:56 on 2026-12-24", "Chrome/120.0.6099.109", "version 1.2.3.4", "1.2.3.4.5", "total 4096", "52:54:00:12:34:56", "255.255.255.0", "300.1.1.1", "127.0.0.1 localhost", "report 80", "support: 443", "rapid 77", "3 processes", "array[12]: x", "1/2 done"] {
            let found = seen(line);
            assert!(found.is_empty() || line.starts_with("array"), "{line}: {found:?}");
        }
    }

    #[test]
    fn the_pid_column_of_ps_is_read() {
        let text = "$ ps aux | head -3\nUSER         PID %CPU COMMAND\nroot           1  0.0 /sbin/init\nwww-data   28412  3.1 nginx: worker\n$ echo 12345678901\nUSER 99";
        assert_eq!(seen(text), [("1".into(), Thing::Process(1)), ("28412".into(), Thing::Process(28412))]);
    }

    #[test]
    fn answers_are_sentences() {
        let answer = say_process("ps: www 7300 2.1 122880\nargs: python3 app.py\nunit: gunicorn.service\nport:0.0.0.0:8000\nport:[::]:8000\n", 42);
        assert_eq!(answer.lines, ["python3 app.py", "User www, runs for 2 h, 2.1 % CPU, 120 MB of memory.", "Service gunicorn.", "Listens on 8000."]);
        assert_eq!(say_process("ps: \nargs: \nunit: \n", 42).lines, ["There is no such process now."]);
        let mut answer = Answer::default();
        assert!(!say_address("own:10.0.0.5\ncounted:\nopen:10.0.0.5:443 10.0.0.12:51000\nopen:[::ffff:10.0.0.5]:443 [::ffff:10.0.0.12]:51001\nname:db.lan\n", "10.0.0.12".parse().unwrap(), &mut answer));
        assert_eq!(answer.lines, ["Its name is db.lan.", "2 open connections with this server now, to port 443 here."]);
        assert!(say_address("own:10.0.0.5\n", "10.0.0.5".parse().unwrap(), &mut answer));
    }
}
