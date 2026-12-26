//! Which options a program is allowed to have.
//!
//! A list of bad options always misses some: --compress-prog, -ne'1e x', -C/srv. So
//! options are taken apart the way getopt does it, and an option that is not in
//! the list makes the command wait for the person.

use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Default, Clone)]
pub(super) struct Parsed<'a> {
    /// Short options as "n", long ones as "--name", the rest as "-name".
    pub options: Vec<(String, Option<&'a str>)>,
    pub words: Vec<&'a str>,
    /// Options in front of the first word.
    pub before: usize,
}

impl<'a> Parsed<'a> {
    pub fn has(&self, names: &[&str]) -> bool { self.options.iter().any(|(n, _)| names.contains(&n.as_str())) }
    pub fn all(&self, names: &[&str]) -> Vec<&'a str> { self.options.iter().filter(|(n, _)| names.contains(&n.as_str())).filter_map(|(_, v)| *v).collect() }
    /// The same command with every option on its own, for checks that read words.
    pub fn plain(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, value) in &self.options {
            let long = name.starts_with(['-', '+']);
            match value {
                Some(value) if name.starts_with("--") => out.push(format!("{name}={value}")),
                value => {
                    out.push(if long { name.clone() } else { format!("-{name}") });
                    out.extend(value.map(str::to_owned));
                }
            }
        }
        if self.words.first().is_some_and(|w| w.starts_with('-') && w.len() > 1) { out.push("--".into()); }
        out.extend(self.words.iter().map(|w| (*w).to_owned()));
        out
    }
}

/// How many values an option takes; `Glued` only takes one that is attached to it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes { None, One, Two, Glued, Last }

#[derive(Default)]
pub(super) struct Spec { short: HashMap<char, Takes>, long: HashMap<String, Takes>, number: bool, plus: bool }

impl Spec {
    /// "abc" are letters without a value, in "abn:" the last one takes one, "n?" may have one glued on,
    /// "--name", "--name:", "--name::" (two) and "--name?" the same, "N" allows -20, and
    /// "n!" takes a value and ends the options.
    pub fn new(text: &str) -> Self {
        let mut spec = Self::default();
        for token in text.split_whitespace() {
            let (name, takes) = if let Some(name) = token.strip_suffix("::") { (name, Takes::Two) } else if let Some(name) = token.strip_suffix(':') { (name, Takes::One) } else if let Some(name) = token.strip_suffix('?') { (name, Takes::Glued) } else if let Some(name) = token.strip_suffix('!') { (name, Takes::Last) } else { (token, Takes::None) };
            if name == "N" { spec.number = true; }
            else if name.starts_with(['-', '+']) { spec.plus |= name.starts_with('+'); spec.long.insert(name.to_owned(), takes); }
            else {
                // "abn:" are a and b without a value and n with one.
                let last = name.chars().count();
                for (at, c) in name.chars().enumerate() { spec.short.insert(c, if at + 1 == last { takes } else { Takes::None }); }
            }
        }
        spec
    }

    /// `first`: everything behind the first word belongs to another command.
    pub fn parse<'a>(&self, args: &[&'a str], first: bool) -> Result<(Parsed<'a>, usize), String> {
        let mut out = Parsed::default();
        let mut i = 0;
        let mut only_words = false;
        let unknown = |a: &str| Err(a.chars().take(60).collect::<String>());
        while i < args.len() {
            let a = args[i];
            let option = !only_words && a.len() > 1 && (a.starts_with('-') || self.plus && a.starts_with('+'));
            if !option {
                if first { break; }
                if out.words.is_empty() { out.before = out.options.len(); }
                out.words.push(a);
                i += 1;
                continue;
            }
            i += 1;
            if a == "--" { only_words = true; if first { break; } continue; }
            let (name, glued) = a.split_once('=').map_or((a, None), |(n, v)| (n, Some(v)));
            let takes = if glued.is_some() { self.long.get(name) } else { self.long.get(a) };
            if let Some(takes) = takes {
                match (takes, glued) {
                    (Takes::None, Some(_)) => return unknown(a),
                    (Takes::None | Takes::Glued, None) => out.options.push((a.to_owned(), None)),
                    (_, Some(value)) => out.options.push((name.to_owned(), Some(value))),
                    (Takes::One | Takes::Last, None) => {
                        let Some(value) = args.get(i) else { return unknown(a) };
                        out.options.push((a.to_owned(), Some(value)));
                        i += 1;
                    }
                    (Takes::Two, None) => {
                        if args.len() < i + 2 { return unknown(a); }
                        for value in &args[i..i + 2] { out.options.push((a.to_owned(), Some(value))); }
                        i += 2;
                    }
                }
                continue;
            }
            if a.starts_with("--") || a.starts_with('+') { return unknown(a); }
            if self.number && a[1..].chars().all(|c| c.is_ascii_digit()) { out.options.push(("N".into(), Some(&a[1..]))); continue; }
            let letters: Vec<(usize, char)> = a.char_indices().skip(1).collect();
            for (at, c) in letters {
                let rest = &a[at + c.len_utf8()..];
                match self.short.get(&c) {
                    None | Some(Takes::Two) => return unknown(a),
                    Some(Takes::None) => out.options.push((c.into(), None)),
                    Some(Takes::Glued) => { out.options.push((c.into(), (!rest.is_empty()).then_some(rest))); break; }
                    Some(Takes::Last) => {
                        let Some(value) = (if rest.is_empty() { args.get(i).copied() } else { Some(rest) }) else { return unknown(a) };
                        out.options.push((c.into(), Some(value)));
                        return Ok((out, i + usize::from(rest.is_empty())));
                    }
                    Some(Takes::One) if !rest.is_empty() => { out.options.push((c.into(), Some(rest))); break; }
                    Some(Takes::One) => {
                        let Some(value) = args.get(i) else { return unknown(a) };
                        out.options.push((c.into(), Some(value)));
                        i += 1;
                    }
                }
            }
        }
        if out.words.is_empty() { out.before = out.options.len(); }
        Ok((out, i))
    }
}

/// `raw`: the rule reads the arguments itself.
pub(super) struct Form { spec: Spec, words: String, before: Spec, raw: bool }

type Table = HashMap<&'static str, Form>;

fn table(text: &'static str) -> Table {
    let mut out = HashMap::new();
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let mut parts = line.split(" | ").map(str::trim);
        let (names, options, words, before) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or("nothing"), parts.next().unwrap_or_default());
        for name in names.split_whitespace() {
            let form = Form { spec: Spec::new(options), words: words.to_owned(), before: Spec::new(before), raw: options == words };
            assert!(out.insert(name, form).is_none(), "{name} is listed twice");
        }
    }
    out
}

static LOOKS: LazyLock<Table> = LazyLock::new(|| table(include_str!("forms.txt")));
static WORKS: LazyLock<Table> = LazyLock::new(|| table(include_str!("forms_work.txt")));

/// Take the options of a program apart that can also change something. The error is the unknown option.
pub(super) fn options<'a>(name: &str, args: &[&'a str]) -> Result<Parsed<'a>, String> {
    WORKS.get(name).map_or_else(|| Err(String::new()), |form| form.spec.parse(args, form.words == "first").map(|(mut parsed, at)| {
        if form.words == "first" { parsed.words = args[at..].to_vec(); }
        parsed
    }))
}

/// How many words the program got that are no options, if Shibboleet knows its options.
pub(super) fn operands(name: &str, args: &[&str]) -> Option<usize> {
    [&WORKS, &LOOKS].into_iter().filter_map(|table| table.get(name)).find_map(|form| form.spec.parse(args, false).ok()).map(|(parsed, _)| parsed.words.len())
}

pub(super) fn known(name: &str) -> bool { LOOKS.contains_key(name) || WORKS.contains_key(name) }

/// Whether this use of the program is known to only look.
pub(super) fn looks(name: &str, args: &[&str]) -> bool {
    let Some(form) = LOOKS.get(name) else { return false };
    if matches!(args, ["--version" | "--help"]) { return true; }
    let parsed = if form.raw { Ok((Parsed { words: args.to_vec(), ..Parsed::default() }, 0)) } else { form.spec.parse(args, false) };
    let Ok((parsed, _)) = parsed else { return false };
    let w = parsed.words.as_slice();
    if let Some(rule) = form.words.strip_prefix('=') {
        // An option in front of the subcommand could take it for its value.
        let head = args.iter().position(|a| Some(a) == w.first()).unwrap_or(args.len());
        if !w.is_empty() && !form.before.parse(&args[..head], false).is_ok_and(|(p, _)| p.words.is_empty()) { return false; }
        // #( ) in a format of tmux and :sftp,ssh= of rclone start programs.
        let starts = name == "tmux" && args.iter().any(|x| x.contains("#(")) || name == "rclone" && w.iter().any(|x| x.starts_with(':') || x.contains(','));
        return !starts && subcommand(rule, w);
    }
    match form.words.as_str() {
        // @file holds more options.
        "*" if matches!(name, "nm" | "objdump" | "readelf" | "size") => !w.iter().any(|x| x.starts_with('@')),
        "*" => true,
        "nothing" => false,
        "0" => w.is_empty(),
        "<2" => w.len() < 2,
        "+" => w.iter().all(|x| x.starts_with('+')),
        special => fits(special, name, args, &parsed),
    }
}

fn subcommand(rule: &str, w: &[&str]) -> bool {
    let (empty, rule) = rule.strip_prefix('|').map_or((false, rule), |rule| (true, rule));
    if w.is_empty() { return empty; }
    // name/2: a third word would set something.
    let most = rule.split(',').find_map(|e| e.split_once('/').filter(|(name, _)| *name == w[0]).and_then(|(_, n)| n.parse::<usize>().ok()));
    if most.is_some_and(|n| w.len() > n) { return false; }
    let rule = rule.replace("/1", "").replace("/2", "");
    // nft, tmux and virsh read these as the start of the next command.
    if w.iter().any(|x| x.contains([';', '\n', '\r'])) { return false; }
    let all: Vec<Vec<&str>> = rule.split(',').map(|e| e.split_whitespace().collect()).collect();
    all.iter().filter(|e| e.len() > 1).any(|e| w.starts_with(e))
        || all.iter().any(|e| e.len() == 1 && e[0] == w[0]) && (w.len() == 1 || !all.iter().any(|e| e.len() > 1 && e[0] == w[0]))
}

fn fits(rule: &str, name: &str, args: &[&str], p: &Parsed) -> bool {
    let w = p.words.as_slice();
    match rule {
        // It starts the program, or the loader that the program names.
        "ldd" => w.iter().all(|x| ["/usr/bin/", "/usr/sbin/", "/usr/lib", "/bin/", "/sbin/", "/lib"].iter().any(|f| x.starts_with(f)) && !x.contains("..")),
        "sysctl" => w.iter().all(|x| !x.contains('=')),
        // ps e shows the settings of every program, passwords among them.
        "ps" => !w.first().is_some_and(|x| x.chars().all(|c| c.is_ascii_alphabetic()) && x.contains('e')),
        "tables" => p.has(&["L", "S", "--list", "--list-rules"]) && w.len() < 3,
        "top" => p.has(&["b"]) && p.has(&["n"]) || p.has(&["v", "h"]),
        "cgtop" => p.has(&["b", "--batch", "n", "--iterations"]),
        "command" => p.has(&["v", "V"]),
        "service" => p.has(&["--status-all", "--list", "l"]) && w.is_empty() || w.len() == 2 && w[1] == "status",
        "rpm" => {
            let Some(first) = args.first() else { return false };
            let group = |a: &str, letters: &str| a.len() > 1 && a[1..].chars().all(|c| letters.contains(c));
            let query = *first == "--query" || first.starts_with("-q") && group(first, "qailRcdspfv") || *first == "-V" || *first == "-Va";
            query && args[1..].iter().all(|a| !a.starts_with('-') || !a.starts_with("--") && group(a, "ailRcdspfv") || matches!(*a, "--qf" | "--queryformat" | "--changelog" | "--requires" | "--provides" | "--whatprovides" | "--whatrequires" | "--conflicts" | "--obsoletes" | "--scripts" | "--triggers" | "--list" | "--info" | "--all" | "--last" | "--state" | "--dump" | "--nodigest" | "--nosignature" | "--configfiles" | "--docfiles" | "--file" | "--package" | "--group" | "--filesbypkg" | "--recommends" | "--suggests" | "--nodeps" | "--nofiles") || a.starts_with("--qf=") || a.starts_with("--queryformat="))
        }
        "dpkg" => {
            let one = p.options.iter().filter(|(n, _)| !matches!(n.as_str(), "--version" | "--help")).count();
            args.first().is_some_and(|a| a.starts_with('-')) && one <= 1 && !p.options.is_empty()
        }
        "pacman" => args.first().is_some_and(|a| {
            let letters: Vec<char> = a.chars().skip(1).collect();
            a.starts_with('-') && match letters.first() {
                Some('Q') => letters[1..].iter().all(|c| "ilsouemndktqpcg".contains(*c)),
                Some('S') => letters.len() > 1 && letters[1..].iter().all(|c| "silgq".contains(*c)),
                Some('F') => letters[1..].iter().all(|c| "lqx".contains(*c)),
                Some('V') => letters.len() == 1,
                _ => false,
            }
        }) && args[1..].iter().all(|a| !a.starts_with('-') || matches!(*a, "-q" | "-i" | "-l" | "-s" | "-o" | "-e" | "-m" | "-n" | "-d" | "-t" | "-u" | "--color=never")),
        "nc" => p.has(&["z"]),
        "nginx" => args.len() == 1 || matches!(args, ["-t" | "-T", "-c", file] | ["-c", file, "-t" | "-T"] if file.starts_with("/etc/nginx/") && !file.contains("..")),
        "apache" => w.is_empty() && !p.options.is_empty() || w == ["configtest"] || w == ["status"] || w == ["fullstatus"],
        "haproxy" => p.has(&["c", "v"]) && w.is_empty(),
        "firewall" => w.is_empty() && p.options.iter().any(|(n, _)| !matches!(n.as_str(), "--zone" | "--policy" | "--permanent" | "--quiet" | "--verbose")),
        "nmcli" => {
            const OBJECTS: &[&str] = &["general", "g", "gen", "networking", "n", "net", "radio", "r", "connection", "c", "con", "conn", "device", "d", "dev"];
            match w {
                [] => true,
                [o] => OBJECTS.contains(o),
                [o, verb, rest @ ..] => OBJECTS.contains(o) && match *verb {
                    "show" | "status" => true,
                    "permissions" | "connectivity" | "logging" => rest.is_empty(),
                    "wifi" => rest.is_empty() || rest[0] == "list",
                    _ => false,
                },
            }
        }
        "ip" => {
            // ip takes shortened words (ip r d default), so the verb has to be written out.
            w.first().is_some_and(|o| ["addr", "address", "a", "route", "r", "link", "l", "neigh", "n", "maddr", "mroute", "rule", "netns", "tunnel", "tuntap", "netconf", "maddress", "neighbor", "neighbour", "xfrm", "vrf", "nexthop"].contains(o))
                && w.get(1).is_none_or(|verb| ["show", "list", "ls", "get", "help"].contains(verb)) || w.is_empty() && p.has(&["V", "-V", "-Version"])
        }
        "tc" => w.get(1).is_some_and(|v| ["show", "list", "ls"].contains(v)) || w.len() == 1 && !w[0].is_empty(),
        "ethtool" => match args { [one] => !one.starts_with('-'), [flag, _] => matches!(*flag, "-i" | "-S" | "-k" | "-g" | "-a" | "-c" | "-l" | "-T" | "-m" | "-n" | "-P" | "--driver" | "--statistics" | "--show-features" | "--show-ring" | "--show-pause" | "--show-coalesce" | "--show-channels"), _ => false },
        "conntrack" => p.has(&["L", "C", "S", "E", "--dump", "--count", "--stats"]) && w.len() < 2,
        "fdisk" => p.has(&["l", "--list", "--dump", "--show-size", "--json", "--list-types", "--verify", "--list-free", "d"]),
        "sgdisk" => !p.options.is_empty(),
        "parted" => p.has(&["l", "--list"]) && w.is_empty() || w.len() == 2 && w[1] == "print" || w.len() == 3 && w[1] == "print" && ["free", "all", "devices"].contains(&w[2]),
        "mdadm" => p.has(&["D", "E", "Q", "--detail", "--examine", "--query"]),
        "hwclock" => p.has(&["r", "--show"]) || p.options.is_empty() && w.is_empty(),
        "keygen" => p.has(&["l", "F", "B"]) && !p.has(&["D"]),
        "gpg" => p.has(&["k", "K", "--list-keys", "--list-public-keys", "--list-secret-keys", "--list-sigs", "--check-sigs", "--fingerprint", "--verify", "--show-keys", "--list-packets"]),
        "semanage" => p.has(&["l", "--list"]),
        "nvsmi" => w.is_empty(),
        "killlist" => args.first().is_some_and(|a| a.starts_with("-l") || matches!(*a, "-L" | "--list" | "--table")) || p.words.is_empty() && p.options.is_empty(),
        "stty" => w.is_empty() || w == ["size"] || w == ["speed"],
        "ulimit" => w.is_empty() || name == "umask" && w.len() == 1,
        "names" => true,
        "set" => args.is_empty() || args.first() == Some(&"--") || w.iter().all(|x| x.starts_with('+') && x[1..].chars().all(|c| "eufxvo".contains(c)) || matches!(*x, "pipefail" | "errexit" | "nounset" | "xtrace" | "noglob" | "errtrace")),
        // !cmd and +!cmd start programs, and so does a file name in bc.
        "bc" => w.is_empty(),
        "mysqladmin" => w.len() == 1 && ["status", "ping", "version", "extended-status", "processlist", "variables"].contains(&w[0]),
        "aws" => {
            let looks = |x: &str| x.starts_with("describe-") || x.starts_with("list-") || x.starts_with("get-") || matches!(x, "ls" | "tail" | "help" | "wait");
            let secret = |x: &str| ["secret", "token", "password", "login", "parameter", "authorization", "credential", "user-data", "get-object", "certificate"].iter().any(|s| x.contains(s));
            w.len() >= 2 && looks(w[1]) && !w.iter().any(|x| secret(x)) && w[0].chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || w == ["version"] || w == ["configure", "list"]
        }
        "cloud" => {
            let Some(at) = w.iter().position(|x| ["list", "describe", "show", "ls", "status", "get", "view", "version", "info"].contains(x)) else { return false };
            const CHANGES: &[&str] = &["undelete", "purge", "delete", "create", "update", "set", "add", "remove", "start", "stop", "reset", "ssh", "run", "edit", "move", "apply", "import", "export", "attach", "detach", "enable", "disable", "suspend", "resume", "invoke", "reboot", "poweroff", "poweron", "shutdown", "rebuild", "resize", "deploy", "restart", "scp", "submit", "cancel", "access"];
            at <= 5 && w.len() <= at + 3 && !w[..at].iter().any(|x| CHANGES.contains(x)) && !w.iter().any(|x| ["secret", "token", "credential", "password", "key", "print-", "kubeconfig"].iter().any(|s| x.contains(s)))
                && w[..=at].iter().all(|x| x.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        }
        "git" => p.words.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_taken_apart_like_the_programs_do_it() {
        let spec = Spec::new("nr e: i? N --in-place? --expression: --quiet -name:");
        let parse = |line: &str| spec.parse(&line.split(' ').collect::<Vec<_>>(), false).map(|(p, _)| p.plain().join(" "));
        assert_eq!(parse("-ne1p x"), Ok("-n -e 1p x".into()));
        assert_eq!(parse("-rn --expression 5 -i.bak -20 a -- -b"), Ok("-r -n --expression=5 -i .bak -N 20 a -b".into()));
        assert_eq!(parse("-name x"), Ok("-name x".into()));
        for bad in ["--expr=1", "-nx", "--quiet=1", "-e", "-na"] { assert!(parse(bad).is_err(), "{bad}"); }
    }

    #[test]
    fn the_lists_can_be_read() {
        assert!(LOOKS.len() > 200 && WORKS.len() > 20);
        assert!(looks("docker", &["container", "ls", "-a"]) && !looks("docker", &["container", "rm", "x"]) && !looks("docker", &["-l", "ps", "rm", "x"]));
        assert!(looks("systemctl", &["--no-pager", "status", "x"]) && !looks("systemctl", &["stop", "x"]) && looks("dnf", &["history"]) && !looks("dnf", &["history", "undo", "5"]));
    }
}
