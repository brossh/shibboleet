//! Which calls of sudo a command contains, and what one of them may do while the command runs.
//!
//! On a server with a saved sudo password a command of an agent runs the way it was written, with
//! everything in it. None of its programs gets the password or a permission. Each call of sudo
//! comes here instead, with what the kernel says about the caller, and only what the allowed text
//! says runs as root.
//!
//! Any program of the account can call sudo with any words. So a call counts for itself only if
//! its words stand in the text as they are. Where the shell puts in a value, or something is fed
//! to the call, it has to be a call of the shell itself. The shell signs its own calls, see
//! sudo_own.sh. For a script, or a program such as xargs, there is only what the kernel says about
//! the way from the shell to the call, and [`Allowed::warning`] is for the person who decides.

use super::command_risk::{analyze_again, basename, classify_for_agent, is_assignment, is_system_path, normalized, starter, Risk, CALL, PROCSUBST, SHELLS, SUBST, SUDO};
use super::forms::{self, Spec};
use super::programs::only_looks;
use super::read_only::root_only_reads;
use super::shell_words::{lex_as_bash as lex, Lexed, Segment};
use oxideterm_parts::shell::shell_quote;
use std::collections::{HashMap, HashSet};

const MAX_DEPTH: usize = 8;
/// More words than that come from a pattern or a list nobody has seen.
const MAX_WORDS: usize = 20_000;
/// They stand in front of a command and change nothing about it.
const LEADS: &[&str] = &["if", "then", "else", "elif", "fi", "do", "done", "while", "until", "!", "{", "}", "noglob", "coproc"];
/// Parts of the shell, and programs that change files or print. They start nothing.
const QUIET: &[&str] = &[
    "for", "case", "esac", "select", "function", "[[", "[", "((", "test", "echo", "printf", "true", "false", ":", "sleep", "exit", "return", "break", "continue", "shift", "wait", "read", "mapfile", "readarray", "local", "export", "readonly", "declare", "typeset", "set", "unset", "getopts", "umask", "trap", "let", "type", "hash", "cd", "pushd", "popd",
    "alias", "unalias", "shopt", "ulimit", "jobs", "fg", "bg", "disown", "kill", "pkill", "killall", "tee", "mkdir", "touch", "cp", "mv", "rm", "rmdir", "ln", "chmod", "chown", "chgrp", "mktemp", "mkfifo", "truncate", "dd", "sync", "gzip", "gunzip", "unzip", "logger", "curl", "date",
];
/// The end of every answer that is no.
pub(super) const NOT_RUN: &str = "This call of sudo was not run; the parts of the command before it were";

/// A script that was looked into before its command was allowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Script {
    /// As it is written in the command.
    pub word: String,
    /// Where it was read, and where that is without links.
    pub path: String,
    pub real: String,
    pub mark: String,
    pub text: String,
    /// The person allowed exactly this script for the session.
    pub allowed: bool,
}

/// A script that a command names, with the place where it lies, if that is clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Named {
    pub word: String,
    pub path: String,
    /// root itself runs it. Otherwise it may call sudo.
    pub by_root: bool,
    /// The command itself writes it, before it starts it: cat >x.sh <<'EOF'
    pub text: Option<String>,
}

/// A program between the shell of the command and a call of sudo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Program { pub file: String, pub words: Vec<String> }

/// One call of sudo, as the kernel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Call {
    pub pid: u64,
    pub since: u64,
    /// The programs through which the shell of the command made this call. `None`: it did not.
    pub way: Option<Vec<Program>>,
    /// Whether the shell signed it. `None`: this shell cannot do that.
    pub signed: Option<bool>,
    /// Something is connected to its input.
    pub fed: bool,
    pub folder: String,
    pub words: Vec<String>,
    pub values: Vec<(String, String)>,
}

/// The file at `path` has to be what was looked into as `script`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Check { pub path: String, pub script: usize }

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    Run {
        /// NAME=value
        settings: Vec<String>,
        /// The words have options that only sudo itself knows.
        by_sudo: bool,
        words: Vec<String>,
        input: bool,
        scripts: Vec<Check>,
        /// Variables that the call wants to keep, and does not.
        without: Vec<String>,
        /// It gets no input, and is one of those that like to ask something.
        asks: bool,
        /// The shell that waits for this call does nothing else: sudo x &
        detached: bool,
    },
    /// The usual sudo with one more option.
    Usual(&'static str),
    Say(u8, String),
}

/// A word as it was written: fixed text, and between two pieces a value the shell puts in. What
/// stands there for it is one of the `holes`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Word { pieces: Vec<String>, holes: Vec<String>, several: bool }

impl Word {
    /// `hole` stands for a value that xargs or find puts in.
    fn read(text: &str, segment: &Segment, hole: Option<&str>) -> Self {
        let live = segment.live.iter().any(|w| w == text);
        let pattern = segment.patterns.iter().any(|w| w == text);
        let (mut pieces, mut holes) = (vec![String::new()], Vec::new());
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let before = &text[..text.len() - rest.len()];
            let next = [Some(SUBST), Some(PROCSUBST), hole].into_iter().flatten().find_map(|mark| rest.strip_prefix(mark)).or_else(|| match c {
                // ~/x and ~bob/x, and for bash also PREFIX=~/x
                '~' if before.is_empty() || before.ends_with(['=', ':']) => Some(rest[1..].trim_start_matches(|c: char| c.is_ascii_alphanumeric() || "_-.".contains(c))),
                '$' if live => behind_value(&rest[1..]),
                '*' | '?' if pattern => Some(&rest[1..]),
                '[' if pattern => behind_signs(rest),
                _ => None,
            });
            match next {
                Some(behind) => { pieces.push(String::new()); holes.push(rest[..rest.len() - behind.len()].to_owned()); rest = behind; }
                None => { if let Some(piece) = pieces.last_mut() { piece.push(c); } rest = &rest[c.len_utf8()..]; }
            }
        }
        Self { pieces, holes, several: pattern || live && is_list(text) || segment.loose.iter().any(|w| w == text) }
    }

    fn any(several: bool) -> Self { Self { pieces: vec![String::new(); 2], holes: vec![String::new()], several } }

    /// What the shell makes of it with these values.
    fn with(&self, values: &HashMap<&str, &str>) -> Vec<String> {
        let mut text = self.pieces[0].clone();
        for (hole, piece) in self.holes.iter().zip(&self.pieces[1..]) {
            text.push_str(variable(hole).and_then(|name| values.get(name)).copied().unwrap_or_default());
            text.push_str(piece);
        }
        if self.several { text.split_whitespace().map(str::to_owned).collect() } else { vec![text] }
    }

    fn fits(&self, value: &str) -> bool {
        let [first, middle @ .., last] = self.pieces.as_slice() else { return self.pieces.first().is_some_and(|p| p == value) };
        let Some(rest) = value.strip_prefix(first.as_str()).and_then(|v| v.strip_suffix(last.as_str())) else { return false };
        let follow = |mut rest: &str, pieces: &[String]| pieces.iter().all(|piece| rest.find(piece.as_str()).map(|at| rest = &rest[at + piece.len()..]).is_some());
        if !follow(rest, middle) { return false; }
        // A value does not lead out of the folder that is written in front of it.
        let ups = |text: &str| text.split('/').filter(|part| *part == "..").count();
        let stays = |text: &str, from: usize| ups(text) <= self.pieces[from..].iter().map(|p| ups(p)).sum::<usize>();
        if !first.is_empty() && !first.ends_with('=') { return !self.pieces.iter().any(|p| p.contains('/')) || stays(value, 0); }
        // "$SRC/app" has none in front, and in "$SRC"/app/* only the last value has one.
        let Some(at) = middle.iter().position(|p| p.contains('/')) else { return true };
        rest.match_indices(middle[at].as_str()).any(|(from, piece)| follow(&rest[from + piece.len()..], &middle[at + 1..]) && stays(&value[first.len() + from..], at + 1))
    }
}

/// "$@" and "${names[@]}" are as many words as there are values, also in quotes.
fn is_list(text: &str) -> bool { ["$@", "${@", "[@]"].iter().any(|mark| text.contains(mark)) }

/// NAME for $NAME and ${NAME}, and ~ for the home folder.
fn variable(hole: &str) -> Option<&str> {
    if hole == "~" { return Some(hole); }
    let name = hole.strip_prefix('$')?;
    Some(name.strip_prefix('{').and_then(|n| n.strip_suffix('}')).unwrap_or(name)).filter(|name| is_name(name))
}

fn is_name(text: &str) -> bool { !text.is_empty() && !text.starts_with(|c: char| c.is_ascii_digit()) && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') }

/// What stands behind the set of signs of a pattern: [0-9], [!a], [[:digit:]]
fn behind_signs(rest: &str) -> Option<&str> {
    let mut at = 1 + usize::from(rest[1..].starts_with(['!', '^']));
    at += usize::from(rest[at..].starts_with(']'));
    loop {
        let sign = rest[at..].chars().next()?;
        if sign == ']' { return Some(&rest[at + 1..]); }
        at += rest[at..].strip_prefix("[:").and_then(|class| class.find(":]")).map_or(sign.len_utf8(), |end| end + 4);
    }
}

/// What stands behind the value that starts with a $, if one does.
fn behind_value(rest: &str) -> Option<&str> {
    let pair = |open: char, close: char| {
        let mut depth = 0usize;
        rest.char_indices().find_map(|(at, c)| {
            if c == open { depth += 1; } else if c == close { depth -= 1; }
            (depth == 0).then(|| &rest[at + c.len_utf8()..])
        }).or(Some(""))
    };
    match rest.chars().next()? {
        '{' => pair('{', '}'),
        '(' => pair('(', ')'),
        c if c.is_ascii_alphabetic() || c == '_' => Some(rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_')),
        c if c.is_ascii_digit() || "@*#?!$-".contains(c) => Some(&rest[1..]),
        _ => None,
    }
}

/// Whether these words can have come from what was written.
fn fit(written: &[Word], words: &[String]) -> bool {
    // can[n]: the first n words fit what was read so far.
    let mut can = vec![false; words.len() + 1];
    can[0] = true;
    for word in written {
        let mut next = vec![false; words.len() + 1];
        for from in (0..=words.len()).filter(|n| can[*n]) {
            if !word.several {
                if words.get(from).is_some_and(|w| word.fits(w)) { next[from + 1] = true; }
                continue;
            }
            next[from] |= word.pieces.iter().all(String::is_empty);
            // File names that fit the pattern, or one value that the shell took apart.
            let (first, last) = (&word.pieces[0], &word.pieces[word.pieces.len() - 1]);
            let mut names = true;
            for (to, value) in words.iter().enumerate().skip(from) {
                names &= word.fits(value);
                next[to + 1] |= names || to > from && !first.contains('/') && words[from].starts_with(first.as_str()) && value.ends_with(last.as_str());
            }
        }
        can = next;
    }
    can[words.len()]
}

/// What the variables of a text can be. `None`: also something that only the shell knows.
type Values = HashMap<String, Option<Vec<String>>>;

/// Everything that words can become, if the texts alone decide about that.
fn fill(words: &[Word], values: &Values) -> Option<Vec<Vec<String>>> {
    const MOST: usize = 256;
    let mut names: Vec<(&str, &Vec<String>)> = Vec::new();
    for hole in words.iter().flat_map(|word| &word.holes) {
        let name = variable(hole)?;
        if !names.iter().any(|(known, _)| *known == name) { names.push((name, values.get(name)?.as_ref()?)); }
    }
    let count = names.iter().try_fold(1usize, |all, (_, list)| all.checked_mul(list.len())).filter(|n| *n <= MOST)?;
    Some((0..count).map(|mut at| {
        let chosen: HashMap<&str, &str> = names.iter().map(|(name, list)| { let value = list[at % list.len()].as_str(); at /= list.len(); (*name, value) }).collect();
        words.iter().flat_map(|word| word.with(&chosen)).collect()
    }).collect())
}

/// The variables that a text sets: APP=/srv/app, for n in 1 2. `around` is what it may have from outside.
fn learn(lexed: &Lexed, around: &Values) -> Values {
    const SET: &[&str] = &["export", "local", "readonly", "declare", "typeset"];
    const GET: &[&str] = &["read", "mapfile", "readarray", "getopts", "unset", "printf", "let", "wait"];
    const MOST: usize = 64;
    let (mut values, mut own) = (around.clone(), HashSet::new());
    for segment in &lexed.segments {
        let words: Vec<&str> = segment.words.iter().map(String::as_str).skip_while(|w| LEADS.contains(w)).collect();
        let sets = |word: &&str| is_assignment(word) || word.split_once("+=").is_some_and(|(name, _)| is_name(name));
        // while IFS= read -r line
        let lead = words.iter().take_while(|w| sets(w)).count();
        let mut found: Vec<(&str, Option<Vec<String>>)> = Vec::new();
        match &words[lead..] {
            ["for" | "select", name, list @ ..] => {
                let list: Vec<Word> = list.iter().skip(1).map(|w| Word::read(w, segment, None)).collect();
                found.push((name, fill(&list, &values).filter(|_| !list.is_empty()).map(|all| all.concat())));
            }
            [first, names @ ..] if GET.contains(first) => found.extend(names.iter().filter(|w| is_name(w)).map(|name| (*name, None))),
            // In front of a program they are only for that program.
            [first, ..] if !SET.contains(first) => {}
            set => {
                for word in if set.is_empty() { &words } else { set } {
                    let Some((name, _)) = word.split_once('=') else { continue };
                    // The shell does not take this value apart.
                    let value = fill(&[Word { several: false, ..Word::read(word, segment, None) }], &values).filter(|_| !name.ends_with('+'));
                    found.push((name.trim_end_matches('+'), value.map(|all| all.concat().iter().filter_map(|w| w.split_once('=')).map(|(_, value)| value.to_owned()).collect())));
                }
            }
        }
        for (name, new) in found {
            let known = if own.insert(name.to_owned()) { Some(Vec::new()) } else { values.get(name).cloned().flatten() };
            let both = known.zip(new).map(|(mut known, new)| { known.extend(new); known.sort(); known.dedup(); known }).filter(|all| all.len() <= MOST);
            values.insert(name.to_owned(), both);
        }
    }
    values
}

/// One call of sudo in a text that was allowed.
#[derive(Debug)]
struct Site {
    /// The words as they are written; none if a value may be sudo: $SUDO apt-get update
    text: Option<Vec<String>>,
    words: Vec<Word>,
    /// The words with the values that the text itself gives: APP=/srv/app; sudo mkdir "$APP"
    filled: Vec<Vec<String>>,
    /// The call as a person reads it, if it certainly is one of sudo.
    shown: Option<String>,
    reads: Reads,
    /// Something is given to this call itself, and not only to what it stands in.
    fed: bool,
    /// What it would read is the list of a loop, or the rest of the script it stands in.
    looped: bool,
    /// The function or the script that has the same input as this call.
    inside: Option<String>,
    /// The number of what gives it its input, see [`Around::source`].
    source: usize,
    /// The shell of the command makes this call itself, without a script or a program in between.
    direct: bool,
    /// Where the command is then.
    folders: Vec<String>,
    /// How often others than the shell of the command may still make this call.
    left: usize,
    /// The person decided about it. Otherwise the check alone let the command through.
    granted: bool,
    /// The script it stands in.
    script: Option<usize>,
    /// It is known to be dangerous as it is written, whatever the values are.
    risky: bool,
    /// $! stands for it.
    detached: bool,
}

impl Site {
    /// Whether these are its words, with nothing in them that only the shell knows.
    fn says(&self, words: &[String]) -> bool { self.text.as_deref() == Some(words) || self.filled.iter().any(|filled| filled == words) }

    /// Whether the shell can have made these words of it. The first ones, up to `options`, are options of sudo.
    fn fits(&self, words: &[String], options: usize) -> bool {
        // SUDO="sudo -E"; $SUDO make install
        fit(&self.words, words) || self.text.is_none() && (1..=options).any(|from| fit(&self.words, &words[from..]))
    }
}

/// A place where a function or a script is called, with the words behind it.
#[derive(Debug)]
struct Use {
    name: String,
    words: Vec<Word>,
    fed: bool,
    looped: bool,
    inside: Option<String>,
}

/// What a person can read in a text: its words, and the folders it names.
#[derive(Debug, Default)]
struct Seen {
    words: HashSet<String>,
    folders: HashSet<String>,
    /// Variables that get a value there which nobody can read.
    open: HashSet<String>,
}

impl Seen {
    fn part(c: char) -> bool { c.is_alphanumeric() || "_-./@%+".contains(c) }

    /// Whether everything in a value stands there: http://proxy:3128
    fn says(&self, value: &str) -> bool { value.split(|c| !Self::part(c)).filter(|part| !part.is_empty()).all(|part| self.has(part)) }

    fn read(&mut self, text: &str) {
        let mut at = 0;
        while let Some(start) = text[at..].find(Self::part).map(|n| at + n) {
            let end = text[start..].find(|c| !Self::part(c)).map_or(text.len(), |n| start + n);
            at = end;
            let word = &text[start..end];
            if !word.starts_with('/') { self.words.insert(word.to_owned()); continue; }
            // Behind a value this is no path from the root: "$DIR"/etc
            let before = text[..start].trim_end_matches(['"', '\'']).chars().next_back();
            if !before.is_none_or(|c| c.is_whitespace() || "=(,:<>|;&{!".contains(c)) { continue; }
            // In front of a value or a pattern it is a folder only up to the last slash.
            let open = text[end..].starts_with(['$', '*', '?', '[', '{', '`']);
            let folder = if open { word.rsplit_once('/').map_or("", |(folder, _)| folder) } else { self.words.insert(word.to_owned()); word };
            if !folder.is_empty() { self.folders.insert(normalized(folder)); }
        }
    }

    /// Whether this word stands there, or for a file the folder in which it is, or its name up to
    /// an ending: "$f.bak"
    fn has(&self, word: &str) -> bool {
        if word != "/" && self.words.contains(word) { return true; }
        if !word.starts_with('/') { return false; }
        let path = normalized(word);
        let name = path.rfind('/').map_or(0, |at| at + 1);
        if name > 1 && path[name..].char_indices().skip(1).any(|(at, _)| self.words.contains(&path[..name + at])) { return true; }
        let folders = path.match_indices('/').filter(|(at, _)| *at > 0).map(|(at, _)| &path[..at]);
        folders.rev().enumerate().any(|(up, folder)| (up == 0 || folder.matches('/').count() > 1) && self.folders.contains(folder))
    }
}

/// What a text puts into a variable, if a call of sudo stands in it: CMD="sudo docker run $x"
#[derive(Debug, Default, Clone)]
struct Line {
    texts: Vec<String>,
    /// More comes behind it later: CMD+=" nginx"
    grows: bool,
    /// It can also be something that only the shell knows: CMD=$1
    open: bool,
}

impl Line {
    /// What the shell can put into a text in place of $CMD.
    fn values(&self, hole: &str) -> Vec<String> {
        let texts = self.texts.iter().map(|text| if self.grows { format!("{text} $@") } else { text.clone() });
        texts.chain((self.open || self.texts.is_empty()).then(|| hole.to_owned())).collect()
    }
}

/// What was allowed.
#[derive(Debug, Default)]
pub(super) struct Allowed {
    sites: Vec<Site>,
    seen: Seen,
    /// Programs that only start the rest of their words, as they were written: timeout 5 sudo …
    starters: Vec<Vec<Word>>,
    /// Where the shell can be at the place in the text that is being read.
    folders: Vec<String>,
    home: Option<String>,
    scripts: Vec<Script>,
    /// The word sudo stands somewhere, so that a value could be it.
    hidden: bool,
    /// The shell can sign: nothing in the command shows its functions, and the key with them.
    pub signs: bool,
    /// Functions of the texts, and scripts that were looked into.
    known: Vec<String>,
    /// What the shell of the command reads itself: . ./deploy.sh
    sourced: Vec<String>,
    /// A program that is none of these and can start others.
    stranger: Option<String>,
    /// Such a program, and behind it a script that root runs.
    renewed: Option<(String, String)>,
    named: Vec<Named>,
    /// Files that the command writes, and what is in them then.
    written: Vec<(String, String)>,
    /// A text that Shibboleet cannot take apart although it has the word sudo: which script, and why.
    unread: Option<(Option<usize>, String)>,
    values: Values,
    /// The shell went to a folder that only it knows.
    lost: bool,
    /// Where a script is started: its name, the folders, and whether that can be more than once.
    runs: Vec<(String, Vec<String>, bool)>,
    uses: Vec<Use>,
    /// Variables that hold the word sudo.
    sudo_names: HashSet<String>,
    lines: HashMap<String, Line>,
    /// How much there was to read in the values of variables.
    effort: usize,
    /// How many numbers there are for what gives an input to something.
    sources: usize,
}

/// The scripts that a command names.
pub(super) fn named(command: &str, folders: Vec<String>, home: Option<String>) -> Vec<Named> {
    Allowed::new(command, Vec::new(), true, folders, home).named
}

/// Whether a script calls sudo.
pub(super) fn calls_sudo(text: &str) -> bool { text.contains("sudo") && Allowed::new(text, Vec::new(), true, Vec::new(), None).calls_sudo() }

impl Allowed {
    /// `asked`: the person decided. `folders`: where the shell is.
    pub fn new(command: &str, scripts: Vec<Script>, asked: bool, folders: Vec<String>, home: Option<String>) -> Self {
        let mut all = Self { folders: folders.iter().map(|f| normalized(f)).collect(), home, signs: !shows_functions(command, 0), ..Self::default() };
        let mut texts = std::iter::once(command).chain(scripts.iter().map(|s| s.text.as_str()));
        all.known = scripts.iter().map(|s| s.word.clone()).chain(texts.clone().flat_map(functions)).collect();
        all.sudo_names = texts.clone().flat_map(sudo_names).collect();
        if let Some(home) = &all.home { all.values.extend(["~", "HOME"].map(|name| (name.to_owned(), Some(vec![home.clone()])))); }
        let start = all.folders.clone();
        let around = Around { granted: asked, looped: false, rest: false, fed: false, inside: None, source: 0, many: false, unsure: false, hole: None, more: false, direct: true, apart: false, quoted: false, open: false, script: None, depth: 0, detached: false };
        all.read(command, around);
        for (at, script) in scripts.iter().enumerate() {
            let runs: Vec<_> = all.runs.iter().filter(|(word, ..)| *word == script.word).cloned().collect();
            let many = runs.len() > 1 || runs.iter().any(|(.., many)| *many);
            // The last is for cd "$(dirname "$0")".
            all.folders = start.iter().cloned().chain(runs.into_iter().flat_map(|(_, folders, _)| folders)).chain([parent(&script.real)]).collect();
            let direct = all.sourced.contains(&script.word);
            all.read(&script.text, Around { granted: asked || script.allowed, direct, script: Some(at), inside: Some(&script.word), many, unsure: direct && many, ..around });
        }
        for text in texts.clone() { all.seen.read(text); }
        all.hidden = texts.any(|text| text.contains("sudo"));
        all.scripts = scripts;
        all
    }

    /// Without a way to root for them, calls that Shibboleet cannot find would wait for a password.
    pub fn calls_sudo(&self) -> bool { self.unread.is_some() || self.sites.iter().any(|s| s.text.is_some()) || self.hidden && !self.sites.is_empty() }

    pub fn script(&self, at: usize) -> Option<&Script> { self.scripts.get(at) }

    /// What the person should know before they decide: what the scripts of the command call as
    /// root, which the command itself does not show, and [`Self::doubtful`].
    pub fn warning(&self) -> Option<String> {
        // More is no help, and a question has an end.
        [6, 3, 1].into_iter().map(|most| self.told(most)).find(|text| text.as_ref().is_none_or(|text| text.len() < 1300)).unwrap_or_else(|| self.told(1))
    }

    fn told(&self, most: usize) -> Option<String> {
        let mut calls: Vec<(usize, String)> = Vec::new();
        for call in self.sites.iter().filter_map(|s| Some((s.script?, s.shown.clone()?))) { if !calls.contains(&call) { calls.push(call); } }
        let mut parts: Vec<String> = Vec::new();
        for (at, script) in self.scripts.iter().enumerate() {
            let own: Vec<&str> = calls.iter().filter(|(of, _)| *of == at).map(|(_, call)| call.as_str()).collect();
            if own.is_empty() { continue; }
            let more = own.len().saturating_sub(most);
            let end = if more > 0 { format!(" and {more} more") } else { String::new() };
            parts.push(format!("{} calls {}{end}", printable(&script.word, 60), own[..own.len() - more].join(", ")));
        }
        parts.extend(self.unread.as_ref().map(|(script, why)| format!("Shibboleet cannot take {} apart ({why}), so it refuses the calls of sudo that it does not find", self.name_of(*script))));
        parts.extend(self.doubtful());
        parts.extend(self.renewed.as_ref().map(|(program, script)| format!("{} runs before {} and could change it, and then it runs as the administrator", printable(&readable(program), 60), printable(script, 60))));
        (!parts.is_empty()).then(|| parts.join(". "))
    }

    fn name_of(&self, script: Option<usize>) -> String { script.and_then(|at| self.scripts.get(at)).map_or_else(|| "the command".into(), |script| printable(&script.word, 60)) }

    /// A call with a value in it, or with input, that does not come from the shell itself, and a
    /// program that could make that call instead.
    fn doubtful(&self) -> Option<String> {
        let stranger = self.stranger.as_ref()?;
        let open = |site: &&Site| (site.fed || site.words.iter().any(|w| w.pieces.len() > 1 || w.several)) && !(site.direct && self.signs);
        let (site, call) = self.sites.iter().filter(open).find_map(|site| Some((site, site.shown.as_ref()?)))?;
        let what = if site.fed { "decide what goes into" } else { "choose the values in" };
        Some(format!("{} runs in the same command and could {what} {call}", printable(&readable(stranger), 60)))
    }

    fn read(&mut self, text: &str, around: Around) {
        if around.depth > MAX_DEPTH { return; }
        let mut lexed = match lex(text) {
            Ok(lexed) => lexed,
            Err(why) => { if text.contains("sudo") { self.unread.get_or_insert((around.script, why)); } return; }
        };
        // Its values were there before the shell looked at the quotes in it: sh -c "sudo rm '$f'"
        for segment in lexed.segments.iter_mut().filter(|_| around.open) { segment.live.extend(segment.words.iter().filter(|word| word.contains('$')).cloned()); }
        let around = Around { open: false, ..around };
        let values = learn(&lexed, &self.values);
        self.seen.open.extend(values.iter().filter(|(_, value)| value.is_none()).map(|(name, _)| name.clone()));
        let outer = std::mem::replace(&mut self.values, values);
        for (name, value) in lexed.segments.iter().flat_map(|s| &s.words).filter_map(|word| word.split_once('=')) { self.keep_line(name, value); }
        let base = self.sources;
        self.sources += lexed.groups;
        let mut before = Vec::new();
        for (at, segment) in lexed.segments.iter().enumerate() {
            // What ( ) does with the folder ends with it.
            for _ in lexed.scopes.iter().filter(|(_, to)| *to == at) { if let Some(folders) = before.pop() { self.folders = folders; } }
            for _ in lexed.scopes.iter().filter(|(from, _)| *from == at) { before.push(self.folders.clone()); }
            let here = Around { many: around.many || lexed.loops, more: false, ..around.at(segment, base) };
            // (function deploy { …; } is no use of it.)
            for (at, word) in segment.words.iter().enumerate().filter(|(at, word)| self.known.contains(word) && (*at == 0 || segment.words[at - 1] != "function")) {
                let words = segment.words[at + 1..].iter().map(|w| Word::read(w, segment, around.hole)).collect();
                self.uses.push(Use { name: word.clone(), words, fed: here.fed, looped: here.looped, inside: here.inside.map(str::to_owned) });
            }
            let start = segment.words.iter().position(|w| !LEADS.contains(&w.as_str()) && !is_assignment(w) && !w.ends_with(CALL));
            // What xargs and find put in for {} they also put into the text of sh -c '… {}'.
            if let Some(start) = start { self.visit(segment, &segment.words[start..], here); }
            if let Some((file, text)) = document(segment) {
                if let Some(path) = self.place(file, segment, around) { self.written.push((path, text.to_owned())); }
            }
        }
        if let Some(folders) = before.into_iter().next() { self.folders = folders; }
        for (body, (at, into)) in lexed.substitutions.iter().zip(&lexed.holders) {
            let folders = self.folders.clone();
            // What is written to >( ) is the input of what stands in it. The shell starts $( ) and
            // <( ) before it opens a file or a here-document for their command, so of its inputs
            // they have only the pipe.
            let held = lexed.segments.get(*at);
            let here = self.shared(Around { fed: *into || held.is_some_and(|s| s.behind), ..held.map_or(around, |s| around.at(s, base)) });
            self.read(body, Around { many: around.many || lexed.loops, depth: around.depth + 1, ..here });
            self.folders = folders;
        }
        self.values = outer;
    }

    /// Remember what a text puts into a variable.
    fn keep_line(&mut self, word: &str, value: &str) {
        let name = word.trim_end_matches('+');
        if !is_name(name) { return; }
        let grows = name != word || [format!("${name}"), format!("${{{name}}}")].iter().any(|old| value.contains(old));
        let line = self.lines.entry(name.to_owned()).or_default();
        line.grows |= grows;
        if !value.contains("sudo ") { line.open |= !grows && (value.contains('$') || value.contains(SUBST)); }
        else if !line.texts.iter().any(|text| text == value) { line.texts.push(value.to_owned()); }
    }

    /// Several calls can stand in a text, and only one of them gets what is given to all of it.
    fn shared<'a>(&mut self, around: Around<'a>) -> Around<'a> {
        if !around.fed { return around; }
        self.sources += 1;
        Around { fed: false, looped: false, rest: false, inside: None, source: self.sources, ..around }
    }

    /// Look for sudo at the start of the words, or behind programs that start another one.
    fn visit(&mut self, segment: &Segment, words: &[String], around: Around) {
        if around.depth > MAX_DEPTH { return; }
        let Some((first, args)) = words.split_first() else { return };
        let written = |words: &[String]| -> Vec<Word> {
            words.iter().map(|w| Word::read(w, segment, around.hole)).chain(around.more.then(|| Word::any(true))).collect()
        };
        let value = Word::read(first, segment, None);
        if first == "sudo" { self.by_root(args, segment, around); }
        // ~/x is always a file.
        if first == "sudo" || value.pieces.len() > 1 + usize::from(first.starts_with('~')) {
            // SUDO=sudo; $SUDO mkdir x, and COMPOSE="docker compose"; $COMPOSE up
            if let Some(known) = Some(&value).filter(|_| first != "sudo").and_then(|value| fill(std::slice::from_ref(value), &self.values)) {
                for lead in known {
                    if !self.goes_on(around.script, 1) { return; }
                    self.visit(segment, &[lead.as_slice(), args].concat(), Around { depth: around.depth + 1, ..around });
                }
                return;
            }
            // CMD="sudo docker run $x"; $CMD: only the value in it is not known. The shell takes such
            // a text apart at its blanks, whatever else is in it.
            let line = variable(first).filter(|_| segment.loose.contains(first)).and_then(|name| self.lines.get(name)).filter(|line| !line.texts.is_empty()).cloned();
            for text in line.iter().flat_map(|line| line.values(first)).filter(|text| text != first) {
                let mut words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
                let has = |signs: &[&str]| -> Vec<String> { words.iter().filter(|word| signs.iter().any(|sign| word.contains(sign))).cloned().collect() };
                let mut both = segment.clone();
                both.live.extend(has(&["$"]));
                both.loose.extend(has(&["$", SUBST]));
                both.patterns.extend(has(&["*", "?", "["]));
                words.extend_from_slice(args);
                self.visit(&both, &words, Around { depth: around.depth + 1, ..around });
            }
            if line.as_ref().is_some_and(|line| !line.open) { return; }
            let mut words = written(args);
            let text = (first == "sudo").then(|| args.to_vec());
            let certain = text.is_some() || line.is_none() && self.could_be_sudo(first);
            // cmd=(sudo systemctl restart app); "${cmd[@]}", and $1 or $* as the code of eval
            let whole = text.is_none() && (is_list(first) || !certain && segment.loose.contains(first));
            if whole { words.insert(0, Word::any(true)); }
            // "$@" does not even say which program that is.
            let risky = classify_for_agent(&line_open(&words)).is_dangerous() && !whole;
            let shown = certain.then(|| line_shown(first, args.iter().zip(&words).map(|(text, word)| (text, word.pieces.len() > 1))));
            // The shell signs no call of $SUDO if that is a path.
            let filled = if certain && (text.is_none() || words.iter().any(|w| !w.holes.is_empty())) { fill(&words, &self.values).unwrap_or_default() } else { Vec::new() };
            if !certain { self.meet(first, &[], segment); }
            let reads = behind(args).map_or(Reads::Unknown, reads_input);
            self.sites.push(Site { risky, text, words, filled, shown, reads, fed: around.fed && !around.apart, looped: around.looped || around.rest, inside: around.inside.map(str::to_owned), source: around.source, direct: around.direct, folders: self.folders.clone(), left: if around.quoted { 0 } else if around.many { usize::MAX } else { 1 }, granted: around.granted, script: around.script, detached: around.detached });
            return;
        }
        let list: Vec<&str> = args.iter().map(String::as_str).collect();
        // What is started from here on makes its calls itself.
        let inner = Around { direct: false, depth: around.depth + 1, ..around };
        let text = self.shared(inner);
        match basename(first) {
            name @ ("cd" | "pushd" | "popd") => {
                let sure = (segment.sure || segment.chain) && !around.unsure;
                let to: Vec<&String> = args.iter().filter(|a| *a == "-" || !a.starts_with(['-', '+'])).collect();
                match to.as_slice() {
                    [to] if name != "popd" && *to != "-" => self.enter(&Word::read(to, segment, around.hole), sure),
                    [] if name == "cd" => self.enter(&Word::read("~", segment, None), sure),
                    _ => self.lost = true,
                }
            }
            "eval" => {
                let unsure = around.unsure || !(segment.sure || segment.chain);
                self.code(&list, segment, around, Around { unsure, direct: around.direct, ..text });
            }
            "trap" => if let [code, _, ..] = &list[usize::from(list.first() == Some(&"--"))..] {
                if !code.starts_with('-') {
                    // It runs later, and does not move the folder for what stands behind it.
                    let (folders, lost) = (self.folders.clone(), self.lost);
                    self.code(&[code], segment, around, Around { many: true, direct: around.direct, ..text });
                    (self.folders, self.lost) = (folders, lost);
                }
            },
            "." | "source" => if let [file, ..] = args {
                if around.direct { self.sourced.push(file.clone()); }
                self.name(file, false, segment, around);
                self.meet(file, &[], segment);
            },
            "find" => {
                for at in (0..list.len()).filter(|i| matches!(list[*i], "-exec" | "-execdir" | "-ok" | "-okdir")) {
                    let rest = &args[at + 1..];
                    let end = rest.iter().position(|w| w == ";" || w == "+").unwrap_or(rest.len());
                    let more = rest.get(end).is_some_and(|w| w == "+");
                    self.starters.push(written(words));
                    self.visit(segment, &rest[..end], Around { many: true, hole: Some("{}"), more, ..inner });
                }
            }
            name if SHELLS.contains(&name) => {
                let shell = Shell::read(&list);
                let folders = self.folders.clone();
                match shell {
                    Some(Shell { code: Some(code), plain, .. }) => {
                        // At the start of a login a shell runs files that can be written.
                        if plain { self.starters.push(written(words)); }
                        self.code(&[code], segment, around, text);
                    }
                    Some(Shell { file: Some(file), .. }) => { self.name(file, false, segment, around); self.meet(file, &[], segment); }
                    // bash <<'EOF'
                    _ => {
                        for body in segment.heredocs.iter().filter(|body| !segment.live.contains(body)) { self.read(body, Around { rest: true, ..text }); }
                        self.meet(name, &[], segment);
                    }
                }
                self.folders = folders;
            }
            "sudo" | "doas" | "run0" | "pkexec" | "chroot" => {}
            name => {
                let Some((options, own)) = starter(name) else {
                    if self.known.contains(first) {
                        let direct = around.direct && !first.contains('/');
                        // run() { echo "+ $*"; "$@"; }; run sudo systemctl restart app
                        if let Some(at) = args.iter().position(|w| w == "sudo") { self.visit(segment, &args[at..], Around { direct, depth: around.depth + 1, detached: false, ..around }); }
                        // run() { eval "$1"; }; run "echo $h | sudo tee -a /etc/hosts": what the call
                        // reads stands only there. But it can also be a message.
                        for word in &list { self.code(&[word], segment, around, Around { direct, unsure: true, quoted: true, ..text }); }
                    }
                    if first.contains('/') { self.name(first, false, segment, around); }
                    return self.meet(first, &list, segment);
                };
                let Ok((parsed, at)) = Spec::new(options).parse(&list, true) else { return };
                let start = (at + own..args.len()).find(|i| !is_assignment(&args[*i])).unwrap_or(args.len());
                self.starters.push(written(words));
                if name == "watch" {
                    self.read(&list[start..].join(" "), Around { looped: true, unsure: true, ..text });
                    return;
                }
                // flock /run/x.lock -c 'code' starts the usual shell of the account with it.
                if let ("flock", ["-c" | "--command", code, ..]) = (name, &list[start..]) {
                    let option = Word { pieces: vec!["-c".into()], holes: Vec::new(), several: false };
                    self.starters.push(vec![Word::any(false), option, Word::read(code, segment, around.hole)]);
                    self.code(&[code], segment, around, text);
                    return;
                }
                if name == "xargs" {
                    let hole = parsed.options.iter().find(|(name, _)| matches!(name.as_str(), "I" | "i" | "--replace")).map(|(_, value)| value.filter(|v| !v.is_empty()).unwrap_or("{}"));
                    self.visit(segment, &args[start..], Around { many: true, more: hole.is_none(), hole, apart: true, ..inner });
                    return;
                }
                self.visit(segment, &args[start..], inner);
            }
        }
    }

    /// Whether to go on with one more value. One can contain itself, and then there would be no end.
    fn goes_on(&mut self, script: Option<usize>, effort: usize) -> bool {
        const MOST: usize = 20_000;
        self.effort += effort;
        if self.effort > MOST { self.unread.get_or_insert((script, "it repeats itself too often".into())); }
        self.effort <= MOST
    }

    /// Read what these words are for another shell, or for eval. `inner` is what is true about that text.
    fn code(&mut self, words: &[&str], segment: &Segment, around: Around, inner: Around) {
        let (codes, open) = self.codes(words, segment, around);
        let unsure = inner.unsure || codes.len() > 1;
        for code in codes {
            if inner.quoted && !(code.contains("sudo ") && code.contains(['|', '<']) && lex(&code).is_ok()) { continue; }
            if !self.goes_on(around.script, 10) { return; }
            self.read(&code, Around { open, unsure, ..inner });
        }
    }

    /// The code that these words are for a shell, and whether that has values in it which only the
    /// shell knows. A text can have the code in a variable: eval "$CMD"
    fn codes(&self, words: &[&str], segment: &Segment, around: Around) -> (Vec<String>, bool) {
        const MOST: usize = 64;
        let written: Vec<Word> = words.iter().map(|w| Word { several: false, ..Word::read(w, segment, around.hole) }).collect();
        if !written.iter().any(|w| w.holes.iter().any(|hole| hole.starts_with('$'))) { return (vec![words.join(" ")], false); }
        if let Some(known) = fill(&written, &self.values).filter(|all| (1..=MOST).contains(&all.len())) { return (known.iter().map(|words| words.join(" ")).collect(), false); }
        // CMD="sudo docker run $x"; eval "$CMD 2>&1": all but $x is known.
        let mut codes = vec![String::new()];
        for (at, word) in written.iter().enumerate() {
            for code in codes.iter_mut().filter(|_| at > 0) { code.push(' '); }
            for (piece, hole) in word.pieces.iter().zip(std::iter::once(None).chain(word.holes.iter().map(Some))) {
                if let Some(hole) = hole {
                    let values = variable(hole).and_then(|name| self.lines.get(name)).map_or_else(|| vec![hole.clone()], |line| line.values(hole));
                    codes = codes.iter().flat_map(|code| values.iter().map(move |value| format!("{code}{value}"))).take(MOST).collect();
                }
                for code in &mut codes { code.push_str(piece); }
            }
        }
        (codes, true)
    }

    /// The file that this word means, if that is clear.
    fn place(&self, word: &str, segment: &Segment, around: Around) -> Option<String> {
        let ways = fill(&[Word { several: false, ..Word::read(word, segment, around.hole) }], &self.values)?.concat();
        let [way] = ways.as_slice() else { return None };
        match self.folders.as_slice() {
            _ if way.starts_with('/') => Some(normalized(way)),
            [folder] if !self.lost && !way.is_empty() => Some(normalized(&format!("{folder}/{way}"))),
            _ => None,
        }
    }

    /// Remember a script, if it is clear which file that is.
    fn name(&mut self, word: &str, by_root: bool, segment: &Segment, around: Around) {
        const SYSTEM: &[&str] = &["/bin/", "/sbin/", "/usr/", "/dev/", "/proc/"];
        self.runs.push((word.to_owned(), self.folders.clone(), around.many));
        let Some(path) = self.place(word, segment, around) else { return };
        if SYSTEM.iter().any(|s| path.starts_with(s)) && !path.starts_with("/usr/local/") { return; }
        let text = self.written.iter().rev().find(|(file, _)| *file == path).map(|(_, text)| text.clone());
        let named = Named { word: word.to_owned(), path, by_root, text };
        if !self.named.contains(&named) { self.named.push(named); }
    }

    /// The same for what stands behind sudo.
    fn by_root(&mut self, args: &[String], segment: &Segment, around: Around) {
        const SYSTEM: &[&str] = &["/bin/", "/sbin/", "/usr/", "/etc/", "/lib"];
        let list: Vec<&str> = args.iter().map(String::as_str).collect();
        let (mut options, mut own, mut from) = (SUDO, 0, 0);
        let file = loop {
            let Ok((_, at)) = Spec::new(options).parse(&list[from..], true) else { return };
            let Some(start) = (from + at + own..list.len()).find(|i| !is_assignment(list[*i])) else { return };
            let name = basename(list[start]);
            if SHELLS.contains(&name) { break Shell::read(&list[start + 1..]).filter(|s| s.code.is_none()).and_then(|s| s.file); }
            // sudo timeout 60 ./install.sh
            let Some(next) = starter(name) else { break Some(list[start]).filter(|word| word.contains('/')) };
            (options, own, from) = (next.0, next.1, start + 1);
        };
        let Some(file) = file else { return };
        self.name(file, true, segment, around);
        if self.renewed.is_none() && !SYSTEM.iter().any(|s| file.starts_with(s)) { self.renewed = self.stranger.clone().map(|program| (program, file.to_owned())); }
    }

    /// Whether one of the texts says SUDO=sudo for the program $SUDO.
    fn could_be_sudo(&self, value: &str) -> bool {
        let name = value.trim_start_matches(['$', '{']).split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or_default();
        !name.is_empty() && self.sudo_names.contains(name)
    }

    /// Remember a program that could start others.
    fn meet(&mut self, name: &str, args: &[&str], segment: &Segment) {
        const EDITS: &[&str] = &["awk", "gawk", "mawk", "sed", "sort"];
        let edits = || EDITS.contains(&name) && forms::options(name, args).is_ok() && analyze_again(name, args.iter().map(|a| (*a).to_owned()).collect(), segment).is_none();
        if self.stranger.is_some() || self.known.iter().any(|k| k == name) || QUIET.contains(&name) || only_looks(name, args) || edits() { return; }
        self.stranger = Some(name.to_owned());
    }

    /// The shell goes to another folder, certainly or perhaps.
    fn enter(&mut self, word: &Word, sure: bool) {
        let Some(ways) = fill(&[Word { several: false, ..word.clone() }], &self.values).map(|all| all.concat()) else { self.lost = true; return };
        if sure && ways.iter().all(|to| to.starts_with('/')) { self.lost = false; }
        let from: Vec<String> = self.folders.iter().take(8).cloned().collect();
        let targets = ways.iter().flat_map(|to| if to.starts_with('/') { vec![normalized(to)] } else { from.iter().map(|from| normalized(&format!("{from}/{to}"))).collect() });
        if sure { self.folders = targets.collect(); } else { self.folders.extend(targets); }
        self.folders.dedup();
        self.folders.truncate(40);
    }

    /// Whether this program does nothing but what was allowed: start the words behind it, or run a
    /// script that was looked into, which then has to be the same still.
    fn knows(&self, program: &Program, checks: &mut Vec<Check>) -> bool {
        const SYSTEM: &[&str] = &["/bin/", "/usr/bin/", "/sbin/", "/usr/sbin/", "/usr/lib/", "/nix/store/", "/run/current-system/"];
        if !SYSTEM.iter().any(|s| program.file.starts_with(s)) { return false; }
        if self.starters.iter().any(|written| fit(written, &program.words)) { return true; }
        let Some((name, args)) = program.words.split_first() else { return false };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        if !SHELLS.contains(&basename(name)) { return false; }
        let Some(Shell { code: None, plain: true, file: Some(file) }) = Shell::read(&args) else { return false };
        // Two folders can have a script of this name. Then both have to be what they were.
        let same = |s: &Script| s.word == file || normalized(&s.path) == normalized(file) || s.real == file;
        let before = checks.len();
        checks.extend(self.scripts.iter().enumerate().filter(|(_, s)| same(s)).map(|(script, s)| Check { path: s.path.clone(), script }));
        checks.len() > before
    }

    /// Scripts among the first words of a command that was called in `folder`.
    fn named(&self, words: &[String], folder: &str) -> Vec<Check> {
        words.iter().take(6).filter_map(|word| {
            let path = normalized(&if word.starts_with('/') { word.clone() } else { format!("{folder}/{word}") });
            let script = self.scripts.iter().position(|s| normalized(&s.path) == path || s.real == path).or_else(|| self.scripts.iter().position(|s| &s.word == word))?;
            Some(Check { path, script })
        }).collect()
    }

    /// Why the words with their values are worse than what was allowed. A value that stands in the
    /// text was part of the decision; one that only turns up on the server was not.
    fn worse(&self, site: &Site, words: &[String]) -> Option<String> {
        const RUINOUS: &[&str] = &["rm", "mv", "chown", "chmod", "chgrp", "shred", "find", "setfacl", "chattr", "truncate", "rsync", "dd", "wipefs", "blkdiscard"];
        // of=/dev/sdb
        fn bare(word: &str) -> &str { word.split_once('=').map(|(_, value)| value).filter(|value| value.starts_with('/')).unwrap_or(word) }
        let told = |word: &String| site.text.as_ref().is_some_and(|text| text.contains(word)) || self.seen.has(word) || self.seen.has(bare(word));
        let new: Vec<&str> = words.iter().filter(|word| !told(word)).map(|word| bare(word)).collect();
        if new.is_empty() || looks(words) { return None; }
        let ruinous = words.iter().take(6).map(|w| basename(w)).any(|name| RUINOUS.contains(&name) || name.starts_with("mkfs"));
        let reaches = |is: &dyn Fn(&str) -> bool| new.iter().find(|w| w.starts_with('/') && is(w)).map(|path| printable(path, 60));
        // An empty value makes the root of all of "$DIR/".
        if let Some(path) = reaches(&|w| normalized(w).matches('/').count() < if ruinous { 2 } else { 1 } || normalized(w) == "/") { return Some(format!("it reaches all of {path}")); }
        // What is dangerous with any value says nothing about where this one leads.
        if site.risky { return reaches(&|w| ruinous && (is_system_path(w) && !of_one_program(w) || w.starts_with("/dev/") && w != "/dev/null")).map(|path| format!("it reaches {path}")); }
        let line: Vec<String> = words.iter().map(|w| if new.contains(&bare(w)) && of_one_program(bare(w)) { w.replace(bare(w), "/srv/x") } else { w.clone() }).collect();
        match classify_for_agent(&line_of(&line)) { Risk::Dangerous(why) => Some(why), _ => None }
    }

    /// Whether a function or a script that made this call can have an input of its own, and
    /// whether it can have the one of a loop.
    fn given(&self, name: &str, words: &[String], seen: &mut Vec<String>) -> (bool, bool) {
        if seen.iter().any(|known| known == name) { return (false, false); }
        seen.push(name.to_owned());
        let mut uses: Vec<&Use> = self.uses.iter().filter(|u| u.name == name).collect();
        // as_root() { sudo "$@"; }: the words say which of its calls this is.
        if !self.scripts.iter().any(|script| script.word == name) {
            let told: Vec<&Use> = uses.iter().copied().filter(|u| !u.words.is_empty() && (0..=words.len()).any(|from| fit(&u.words, &words[from..]))).collect();
            if !told.is_empty() { uses = told; }
        }
        uses.iter().fold((false, false), |(fed, looped), u| {
            let (more_fed, more_looped) = match &u.inside { _ if u.fed || u.looped => (u.fed, !u.fed), Some(place) => self.given(place, words, seen), None => (false, false) };
            (fed || more_fed, looped || more_looped)
        })
    }

    /// What to do with a call.
    pub fn answer(&mut self, call: &Call) -> Answer {
        let no = |why: &str| Answer::Say(1, format!("{why}. {NOT_RUN}"));
        if call.words.len() > MAX_WORDS { return no("this call of sudo has too many words"); }
        let order = match order(call, &self.seen) { Ok(order) => order, Err(answer) => return answer };
        let shown = shown(&call.words);
        let detached = self.sites.iter().any(|s| s.detached && s.fits(&call.words, order.options));
        let mut checks = Vec::new();
        // The call belongs to the shell of the command, with the values it put in and the input it
        // gave. Any program can take the place of a child of the shell, but it cannot sign.
        // In (sudo x &) the kernel shows no way any more, because the shell in between has ended.
        let signed = call.signed == Some(true);
        let known = signed || call.way.as_ref().is_some_and(|way| way.iter().all(|program| self.knows(program, &mut checks)));
        let own = |site: &Site| known && (signed || call.signed.is_none() || !site.direct);
        let reads = reads_input(&order.command);
        let same = |site: &Site| site.granted && site.says(&call.words);
        let near = |site: &Site| own(site) || site.left > 0 && site.folders.contains(&normalized(&call.folder));
        // Two calls can have the same words, and only one an input of its own.
        let find = |is: &dyn Fn(&Site) -> bool| self.sites.iter().position(|s| s.fed == call.fed && is(s)).or_else(|| self.sites.iter().position(is));
        let fits = |site: &Site| own(site) && site.granted && site.fits(&call.words, order.options);
        // "$@" in a function fits every call, so it is the last that counts. But where the function
        // gets an input for just these words, it is this call: cat x | as_root ./import -
        let says_something = |words: &[Word]| words.iter().any(|word| word.pieces.iter().any(|piece| !piece.is_empty()));
        let passed = |site: &Site| call.fed && !site.looped && fits(site) && site.inside.as_ref().is_some_and(|name| self.uses.iter()
            .any(|u| u.fed && u.name == *name && says_something(&u.words) && (0..=call.words.len()).any(|from| fit(&u.words, &call.words[from..]))));
        let site = find(&|s| same(s) && near(s)).or_else(|| find(&passed)).or_else(|| find(&|s| says_something(&s.words) && fits(s))).or_else(|| find(&fits));
        let Some(at) = site else {
            // A look at the state of the server needs no decision.
            if looks(&call.words) { return order.run(call.fed && reads == Reads::Yes, Vec::new(), detached); }
            if self.sites.iter().any(|s| same(s) && s.left == 0) { return no(&format!("{shown} was already called as often as the command says. Send it as a command of its own")); }
            if self.sites.iter().any(same) { return no(&format!("{shown} was called in the folder {}, which the command does not use for it. Send it as a command of its own", printable(&call.folder, 200))); }
            if self.sites.iter().any(|s| s.fits(&call.words, order.options)) {
                return no(&format!("{shown} was called by another program, so Shibboleet cannot tell where the values in it come from. Write the values out, or call sudo from the command itself"));
            }
            if let Some((script, why)) = &self.unread {
                return no(&format!("Shibboleet cannot take {} apart ({why}), so it does not know whether {shown} is in it. Send that as a command of its own", self.name_of(*script)));
            }
            let more = if signed { ", with all its words written out" } else { "" };
            return no(&format!("the command that was allowed has no {shown}. Send that as a command of its own{more}"));
        };
        let site = &self.sites[at];
        let own = own(site);
        if !own { checks.clear(); }
        if site.text.as_ref() != Some(&call.words) {
            if let Some(why) = self.worse(site, &call.words) {
                return no(&format!("with the values filled in this is {shown}, and that is more than was allowed: {why}. Send this call again with the values written out"));
            }
        }
        // If it can be both, the call gets the input, as with the usual sudo.
        let looped = !site.fed && (site.looped || site.inside.as_ref().is_some_and(|name| self.given(name, &call.words, &mut Vec::new()) == (false, true)));
        let input = match (call.fed, reads) {
            (false, _) => false,
            // It was written for this call, whatever the program wants with it: yes | sudo ufw enable
            (true, _) if own && site.fed => true,
            (true, Reads::No) => false,
            // The input belongs to the loop or the script: a program that reads it would take the rest away.
            (true, Reads::Yes) if looped => return no(&format!("{shown} would read the input of the loop or of the script around it. Give it an input of its own, for example </dev/null")),
            (true, _) if looped => false,
            // What a group gets is for the one that reads: pg_dump a | (sudo ./stop && sudo tee b)
            (true, Reads::Answers | Reads::Unknown) if !site.fed && self.sites.iter().any(|s| s.script == site.script && s.inside == site.inside && s.source == site.source && !s.fed && s.reads == Reads::Yes) => false,
            (true, Reads::Answers) if !own => false,
            (true, _) if !own => return no(&format!("something is fed to {shown}, and Shibboleet cannot tell where that comes from, because another program made the call. Call sudo from the command itself")),
            (true, _) => true,
        };
        checks.extend(self.named(&order.command, &call.folder));
        if !own && self.sites[at].left != usize::MAX { self.sites[at].left -= 1; }
        order.run(input, checks, detached)
    }
}

#[derive(Clone, Copy)]
struct Around<'a> {
    granted: bool,
    looped: bool,
    /// The shell reads this text from its input.
    rest: bool,
    /// Something is given to this part itself.
    fed: bool,
    /// The function or the script that has the same input as this part.
    inside: Option<&'a str>,
    /// The number of the loop, the group or the text whose input it has. 0: the one of all of it.
    source: usize,
    /// It may run more than once.
    many: bool,
    /// Nobody knows whether it runs, or how often.
    unsure: bool,
    hole: Option<&'a str>,
    /// xargs and find add words at the end.
    more: bool,
    direct: bool,
    /// xargs keeps its input for itself.
    apart: bool,
    /// It stands in a text that a function gets, and perhaps only prints.
    quoted: bool,
    /// The shell puts values into this text before another one, or eval, reads it.
    open: bool,
    script: Option<usize>,
    depth: usize,
    /// $! stands for this part.
    detached: bool,
}

impl<'a> Around<'a> {
    /// What is true about the input of this part of a text. `base` is what the text adds to the
    /// numbers of its groups.
    fn at(self, segment: &'a Segment, base: usize) -> Self {
        // A group with an input of its own does not read what the loop around all of this reads.
        let own = segment.source != 0;
        Self {
            fed: segment.fed,
            looped: segment.looped || self.looped && !own,
            rest: self.rest && !own,
            inside: segment.function.as_deref().or(self.inside).filter(|_| !own),
            source: if own { base + segment.source } else { self.source },
            detached: segment.detached,
            ..self
        }
    }
}

/// The file that a here-document of the command goes into, and what it contains then.
fn document(segment: &Segment) -> Option<(&str, &str)> {
    let [text] = segment.heredocs.as_slice() else { return None };
    // The text of <<<, which gets its end of the line from the shell, is no script.
    if segment.live.contains(text) || !text.ends_with('\n') { return None; }
    let into: Vec<&(String, String)> = segment.redirects.iter().filter(|(op, to)| op != "<" && to != "/dev/null").collect();
    match segment.words.iter().map(String::as_str).skip_while(|w| LEADS.contains(w) || *w == "sudo").collect::<Vec<_>>().as_slice() {
        ["cat"] | ["cat", "-"] => match into.as_slice() { [(op, file)] if op == ">" || op == ">|" => Some((file, text)), _ => None },
        ["tee", file] if !file.starts_with('-') => Some((file, text)),
        _ => None,
    }
}

/// The command behind the options and the settings for sudo.
fn behind(args: &[String]) -> Option<&[String]> {
    let list: Vec<&str> = args.iter().map(String::as_str).collect();
    let (_, at) = Spec::new(SUDO).parse(&list, true).ok()?;
    Some(&args[at + args[at..].iter().take_while(|w| is_assignment(w)).count()..])
}

/// The names of the functions in a text.
fn functions(text: &str) -> Vec<String> {
    let Ok(lexed) = lex(text) else { return Vec::new() };
    lexed.segments.iter().filter_map(|s| match s.words.as_slice() {
        [first, name, ..] if first == "function" => Some(name.trim_end_matches(CALL).to_owned()),
        [first, ..] => first.strip_suffix(CALL).map(str::to_owned),
        [] => None,
    }).collect()
}

/// The variables that a text sets to sudo: SUDO=sudo, SUDO="$(command -v sudo)", ${SUDO:-sudo}
fn sudo_names(text: &str) -> Vec<String> {
    text.match_indices("sudo").filter_map(|(at, _)| {
        let open: &[char] = &['"', '\'', '`', '(', '$'];
        let before = text[..at].trim_end_matches("/usr/bin/").trim_end_matches("command -v ").trim_end_matches("which ").trim_end_matches(open);
        let before = before.strip_suffix('=').or_else(|| before.strip_suffix(":-"))?;
        let name = before.trim_end_matches(':').rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_').next()?;
        (!name.is_empty()).then(|| name.to_owned())
    }).collect()
}

/// Whether a command prints functions of its shell, or gives them to programs.
fn shows_functions(command: &str, depth: usize) -> bool {
    let Ok(lexed) = lex(command) else { return true };
    depth > MAX_DEPTH || lexed.substitutions.iter().any(|body| shows_functions(body, depth + 1)) || lexed.segments.iter().any(|segment| {
        let start = segment.words.iter().position(|w| !LEADS.contains(&w.as_str()) && !is_assignment(w)).unwrap_or(segment.words.len());
        let words: Vec<&str> = segment.words[start..].iter().map(String::as_str).skip_while(|w| matches!(*w, "command" | "builtin")).collect();
        match words.as_slice() {
            ["declare" | "typeset" | "functions" | "type" | "compgen" | "-V", ..] | ["set"] | ["export", "-f" | "-p", ..] => true,
            ["eval", rest @ ..] => shows_functions(&rest.join(" "), depth + 1),
            _ => false,
        }
    })
}

/// How a shell is started.
struct Shell<'a> {
    code: Option<&'a str>,
    file: Option<&'a str>,
    /// It reads no files of the account before.
    plain: bool,
}

impl<'a> Shell<'a> {
    fn read(args: &[&'a str]) -> Option<Self> {
        let (mut plain, mut code, mut input) = (true, false, false);
        let mut i = 0;
        while let Some(option) = args.get(i).filter(|a| a.len() > 1 && a.starts_with(['-', '+'])) {
            i += 1;
            match *option {
                "--" => break,
                "--norc" | "--noprofile" | "--posix" | "--restricted" | "--verbose" => continue,
                long if long.starts_with("--") => { plain = false; if matches!(long, "--rcfile" | "--init-file") { i += 1; } continue; }
                _ => {}
            }
            let letters = &option[1..];
            code |= letters.contains('c') && option.starts_with('-');
            input |= letters.contains('s') && option.starts_with('-');
            plain &= !letters.contains(['l', 'i', 's']);
            i += letters.matches(['o', 'O']).count();
        }
        let next = args.get(i).copied();
        Some(if code { Self { code: Some(next?), file: None, plain } } else { Self { code: None, file: next.filter(|_| !input), plain } })
    }
}

/// How the words of a call have to be run.
struct Order { settings: Vec<String>, by_sudo: bool, words: Vec<String>, command: Vec<String>, options: usize, without: Vec<String> }

impl Order {
    fn run(self, input: bool, scripts: Vec<Check>, detached: bool) -> Answer {
        const ASK: &[&str] = &["passwd", "mysql_secure_installation", "dpkg", "dpkg-reconfigure"];
        let asks = !input && (reads_input(&self.command) == Reads::Answers || self.command.first().is_some_and(|name| ASK.contains(&basename(name))));
        Answer::Run { settings: self.settings, by_sudo: self.by_sudo, words: self.words, input, scripts, without: self.without, asks, detached }
    }
}

fn order(call: &Call, seen: &Seen) -> Result<Order, Answer> {
    let args: Vec<&str> = call.words.iter().map(String::as_str).collect();
    // sudo itself explains an option it does not have.
    let Ok((parsed, at)) = Spec::new(SUDO).parse(&args, true) else { return Err(Answer::Usual("-n")) };
    let settings = args[at..].iter().take_while(|w| is_assignment(w)).count();
    let command: Vec<String> = call.words[at + settings..].to_vec();
    // It reads the password from its input and asks nobody. -k: no permission stays behind.
    if parsed.has(&["S", "--stdin"]) { return Err(Answer::Usual("-k")); }
    // sudo would want a password for that, which says nothing about what works here.
    if parsed.has(&["l", "--list"]) { return Err(Answer::Say(0, "the saved password is used for every call of sudo in a command. Just write sudo in front of what needs it".into())); }
    if parsed.has(&["A", "--askpass", "U", "--other-user"]) { return Err(Answer::Usual("-n")); }
    let shell = parsed.has(&["i", "--login", "s", "--shell"]);
    if command.is_empty() {
        // There is no permission to renew or to forget.
        if parsed.has(&["v", "--validate", "k", "--reset-timestamp", "K", "--remove-timestamp"]) { return Err(Answer::Say(0, String::new())); }
        if !shell { return Err(Answer::Usual("-n")); }
        if !call.fed { return Err(Answer::Say(1, "a shell of the administrator would wait for input here. Put sudo in front of each command instead".into())); }
    }
    const PLAIN: &[&str] = &["n", "--non-interactive", "k", "--reset-timestamp", "H", "--set-home", "E", "--preserve-env", "P"];
    let plain = parsed.options.iter().all(|(name, _)| PLAIN.contains(&name.as_str()));
    let names: Vec<&str> = parsed.options.iter().filter(|(n, _)| n == "--preserve-env").filter_map(|(_, v)| *v).flat_map(|v| v.split(',')).collect();
    let everything = parsed.options.iter().any(|(n, v)| n == "E" || n == "--preserve-env" && v.is_none());
    // The way to the network is the one that the shell has, or that a person can read in the text.
    // The same is true for what some tools use, but then the call has to name it.
    const NETWORK: &[&str] = &["HTTP_PROXY", "HTTPS_PROXY", "FTP_PROXY", "ALL_PROXY", "NO_PROXY", "SSL_CERT_FILE", "SSL_CERT_DIR", "CURL_CA_BUNDLE", "REQUESTS_CA_BUNDLE", "NODE_EXTRA_CA_CERTS"];
    const TOOLS: &[&str] = &["KUBECONFIG", "DOCKER_HOST", "COMPOSE_FILE", "COMPOSE_PROFILES", "COMPOSE_PROJECT_NAME", "SSH_AUTH_SOCK", "AWS_PROFILE", "AWS_REGION", "AWS_DEFAULT_REGION", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "GOOGLE_APPLICATION_CREDENTIALS"];
    /// sudo sets them itself, or nobody misses them.
    const ITS_OWN: &[&str] = &["_", "SHLVL", "USER", "LOGNAME", "MAIL", "PWD", "OLDPWD"];
    let network = |name: &str| NETWORK.contains(&name.to_ascii_uppercase().as_str());
    let by_shell = call.signed == Some(true) || call.signed.is_none() && call.way.as_ref().is_some_and(Vec::is_empty);
    let meant = |name: &str, value: &str| !value.contains(char::is_control) && (
        by_shell && !seen.open.contains(name) && (network(name) || TOOLS.contains(&name) && names.contains(&name))
        || (network(name) || TOOLS.contains(&name)) && seen.has(name) && seen.says(value));
    let (kept, left): (Vec<_>, Vec<_>) = call.values.iter().filter(|(name, value)| everything || names.contains(&name.as_str()) || speaks(name, value))
        .partition(|(name, value)| meant(name, value) || speaks(name, value) || !network(name) && !steers(name, value));
    let mut kept: Vec<String> = kept.into_iter().map(|(name, value)| format!("{name}={value}")).collect();
    let mut without: Vec<String> = left.into_iter().map(|(name, _)| name).filter(|name| is_name(name) && !name.starts_with("SUDO_") && !ITS_OWN.contains(&name.as_str()))
        .filter(|name| names.contains(&name.as_str()) || seen.has(name)).take(8).cloned().collect();
    without.sort();
    if plain {
        kept.extend(call.words[at..at + settings].iter().cloned());
        return Ok(Order { settings: kept, by_sudo: false, words: command.clone(), command, options: at, without });
    }
    let command = if command.is_empty() { vec!["sh".to_owned()] } else { command };
    Ok(Order { settings: kept, by_sudo: true, words: call.words.clone(), command, options: at, without })
}

/// What sudo lets through by itself, as long as it is harmless: LC_ALL=C sudo fdisk -l
fn speaks(name: &str, value: &str) -> bool {
    let language = matches!(name, "LANG" | "LANGUAGE") || name.strip_prefix("LC_").is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_uppercase()));
    let place = value.trim_start_matches(':');
    value.len() < 200 && value.bytes().all(|c| c.is_ascii_graphic()) && (language && !value.contains(['/', '%'])
        || name == "TZ" && (!place.starts_with('/') || place.starts_with("/usr/share/zoneinfo/")) && !place.split('/').any(|part| part == ".."))
}

/// Variables that make a program load or start something, or that belong to the caller alone.
fn steers(name: &str, value: &str) -> bool {
    let plain = !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    !plain || matches!(name, "PATH" | "_" | "SHLVL" | "USER" | "LOGNAME" | "MAIL") || name.starts_with("SUDO_") || super::ordinary::steers_programs(name, value)
}

/// What a program does with the input that it is started with, as far as that is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    Yes,
    No,
    /// It only wants the answers to its questions from there.
    Answers,
    Unknown,
}

fn reads_input(command: &[String]) -> Reads {
    const ALWAYS: &[&str] = &["tee", "cpio", "patch", "xargs", "sponge", "chpasswd", "newusers", "tr", "wall", "at", "batch", "ed", "bc"];
    const NEVER: &[&str] = &["systemctl", "service", "journalctl", "mkdir", "rm", "rmdir", "mv", "ln", "chown", "chmod", "chgrp", "touch", "test", "[", "ls", "stat", "kill", "pkill", "killall", "nginx", "apachectl", "apache2ctl", "a2ensite", "a2dissite", "a2enmod", "sysctl", "mount", "umount", "useradd", "usermod", "userdel", "groupadd", "groupdel", "cp", "install", "id", "whoami", "true", "false", "sleep", "echo", "printf", "hostnamectl", "timedatectl", "loginctl", "supervisorctl", "pm2", "find", "du", "df", "ss", "ps", "ip", "curl", "wget", "crontab", "setfacl", "chattr", "truncate", "logrotate", "ldconfig", "update-alternatives", "iptables", "ip6tables", "createdb", "dropdb", "createuser", "dropuser", "pg_dump", "pg_dumpall", "mysqldump", "rsync", "a2dismod", "a2enconf", "a2disconf", "apt-mark", "firewall-cmd", "modprobe", "swapon", "swapoff", "fallocate", "restorecon", "udevadm"];
    const ANSWERS: &[&str] = &["apt-get", "apt", "dnf", "yum", "zypper", "pacman", "apk", "snap", "certbot", "ufw", "unzip", "adduser", "deluser", "add-apt-repository"];
    /// They read the files that they get, and their input only without one. First come so many
    /// other words, if none of these options stands for them.
    const FILES: &[(&str, usize, &[&str])] = &[
        ("cat", 0, &[]), ("head", 0, &[]), ("tail", 0, &[]), ("wc", 0, &[]), ("sort", 0, &[]), ("uniq", 0, &[]), ("cut", 0, &[]), ("less", 0, &[]), ("base64", 0, &[]), ("gzip", 0, &[]), ("gunzip", 0, &[]), ("zcat", 0, &[]), ("xz", 0, &[]), ("zstd", 0, &[]), ("gpg", 0, &[]),
        ("debconf-set-selections", 0, &[]), ("iptables-restore", 0, &[]), ("ip6tables-restore", 0, &[]), ("redis-cli", 0, &[]), ("sqlite3", 1, &[]),
        ("sed", 1, &["e", "f", "--expression", "--file"]), ("grep", 1, &["e", "f", "--regexp", "--file"]), ("egrep", 1, &["e", "f"]), ("awk", 1, &["f", "--file"]), ("gawk", 1, &["f", "--file"]), ("jq", 1, &["f", "--from-file"]), ("yq", 1, &["--from-file"]),
    ];
    let Some((name, args)) = command.split_first() else { return Reads::Unknown };
    let name = basename(name);
    let list: Vec<&str> = args.iter().map(String::as_str).collect();
    let has = |names: &[&str]| forms::options(name, &list).map_or_else(|_| list.iter().any(|arg| names.iter().any(|option| match option.strip_prefix("--") {
        Some(_) => arg.strip_prefix(option).is_some_and(|rest| rest.is_empty() || rest.starts_with('=')),
        None => arg.starts_with('-') && !arg.starts_with("--") && arg.contains(option),
    })), |parsed| parsed.has(names));
    let unless = |quiet: bool| if quiet { Reads::No } else { Reads::Yes };
    match name {
        // Here - stands for a new login, and for what comes out.
        "su" | "runuser" => return Reads::Unknown,
        // The names of the files: find … -print0 | sudo tar --null -czf a.tgz -T -
        "tar" if list.windows(2).any(|pair| matches!(pair, ["-T" | "--files-from", "-"])) || list.iter().any(|a| matches!(*a, "-T-" | "--files-from=-")) => return Reads::Yes,
        "tar" if list.first().is_some_and(|modes| !modes.starts_with("--") && modes.contains('c')) || has(&["c", "--create"]) => return Reads::No,
        _ if list.iter().any(|a| matches!(*a, "-" | "/dev/stdin" | "/dev/fd/0" | "/proc/self/fd/0") || a.ends_with("=-") || a.ends_with("@-")) => return Reads::Yes,
        "tar" => return unless(list.first().is_some_and(|modes| !modes.starts_with("--") && modes.contains('f')) || has(&["f", "--file"])),
        "dd" => return unless(list.iter().any(|a| a.starts_with("if="))),
        "psql" => return unless(has(&["c", "f", "l", "--command", "--file", "--list"])),
        "mysql" | "mariadb" => return unless(has(&["e", "--execute"])),
        "mongosh" => return unless(has(&["--eval", "f", "--file"])),
        "ssh" => return unless(has(&["n", "f"])),
        "kubectl" => return if has(&["i", "--stdin"]) { Reads::Unknown } else { Reads::No },
        "openssl" if list.contains(&"-in") => return Reads::No,
        // Then they ask nothing.
        name if ANSWERS.contains(&name) && has(&["y", "--yes", "--assume-yes", "--assumeyes", "--noconfirm", "--non-interactive", "--force"]) => return Reads::No,
        "python" | "python3" | "perl" | "ruby" | "node" | "php" => return if list.is_empty() { Reads::Yes } else { Reads::Unknown },
        "docker" | "podman" | "nerdctl" | "docker-compose" => {
            let open = list.iter().any(|a| *a == "--interactive" || a.starts_with('-') && !a.starts_with("--") && a.len() < 5 && a.contains('i'));
            let compose = name == "docker-compose" || list.contains(&"compose");
            let verb = list.iter().find(|a| matches!(**a, "exec" | "run" | "attach" | "login" | "load" | "import"));
            return match verb {
                Some(&"login" | &"load" | &"import") => Reads::Yes,
                Some(verb) if open || compose || *verb == "attach" => Reads::Unknown,
                _ => Reads::No,
            };
        }
        name if SHELLS.contains(&name) => return match Shell::read(&list) { Some(Shell { code: None, file: None, .. }) => Reads::Yes, _ => Reads::Unknown },
        _ => {}
    }
    if let Some((_, first, instead)) = FILES.iter().find(|(known, ..)| *known == name) {
        let first = if !instead.is_empty() && has(instead) { 0 } else { *first };
        // One of these words can belong to an option that nobody knows here: gpg --dearmor -o x.gpg
        return forms::operands(name, &list).map_or_else(|| if list.iter().filter(|a| !a.starts_with('-')).count() > first { Reads::Unknown } else { Reads::Yes }, |count| unless(count > first));
    }
    if ALWAYS.contains(&name) { Reads::Yes } else if NEVER.contains(&name) { Reads::No } else if ANSWERS.contains(&name) { Reads::Answers } else { Reads::Unknown }
}

/// The call as it is written, with $x for every value.
fn line_open(words: &[Word]) -> String {
    words.iter().fold("sudo".to_owned(), |line, word| line + " " + &word.pieces.iter().map(|piece| shell_quote(piece)).collect::<Vec<_>>().join("\"$x\""))
}

fn line_of(words: &[String]) -> String { words.iter().fold("sudo".to_owned(), |line, word| line + " " + &shell_quote(word)) }

/// Whether the call is known to change nothing and to show no secrets.
fn looks(words: &[String]) -> bool {
    let line = line_of(words);
    line.len() < 16 * 1024 && root_only_reads(&line) && classify_for_agent(&line) == Risk::Safe
}

/// Whether this belongs to one program, and not to the system as a whole: /opt/app, /var/lib/app
fn of_one_program(path: &str) -> bool {
    const SYSTEM: &[&str] = &["dpkg", "apt", "rpm", "dnf", "pacman", "apk", "systemd", "pam", "docker", "containerd", "containers", "kubelet", "libvirt", "audit", "journal"];
    const SHARED: &[&str] = &["bin", "sbin", "lib", "lib64", "libexec", "share", "etc", "include", "man", "src", "games"];
    let path = normalized(path);
    match path.split('/').skip(1).collect::<Vec<_>>().as_slice() {
        ["opt", _, ..] => true,
        ["var", "lib" | "log", name, ..] => !SYSTEM.contains(name),
        ["usr", "local", name, rest @ ..] => !rest.is_empty() || !SHARED.contains(name),
        _ => false,
    }
}

fn parent(path: &str) -> String { match path.rsplit_once('/') { Some(("", _)) | None => "/".into(), Some((folder, _)) => folder.into() } }

fn printable(text: &str, most: usize) -> String {
    let mut out: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(most).collect();
    if text.chars().count() > most { out.push('…'); }
    out
}

/// Without the marks that stand for what is inside of $( ) and <( ).
fn readable(word: &str) -> String { word.replace(SUBST, "$(…)").replace(PROCSUBST, "<(…)") }

fn shown(words: &[String]) -> String { line_shown("sudo", words.iter().map(|w| (w, false))) }

/// `open`: the shell puts a value into this word.
fn line_shown<'a>(first: &str, words: impl Iterator<Item = (&'a String, bool)>) -> String {
    let line = words.fold(readable(first), |line, (word, open)| {
        let word = readable(word);
        let plain = !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || "-_./:=@%+,".contains(c));
        line + " " + &if plain || open && !word.contains(char::is_whitespace) { word } else if open { format!("\"{word}\"") } else { shell_quote(&word) }
    });
    format!("\"{}\"", printable(&line, 200))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> { lex(line).unwrap().segments.first().map(|s| s.words.clone()).unwrap_or_default() }

    fn allowed(command: &str) -> Allowed { Allowed::new(command, Vec::new(), true, vec!["/home/ann".into()], Some("/home/ann".into())) }

    fn script(word: &str, path: &str, text: &str, allowed: bool) -> Script {
        Script { word: word.into(), path: path.into(), real: path.into(), mark: "m".into(), text: text.into(), allowed }
    }

    /// A call that the shell of the command made itself.
    fn own(line: &str) -> Call {
        Call { pid: 7, since: 8, way: Some(Vec::new()), signed: Some(true), fed: false, folder: "/home/ann".into(), words: words(line), values: Vec::new() }
    }

    /// The same words from a program that nobody knows.
    fn other(line: &str) -> Call { Call { way: None, signed: Some(false), ..own(line) } }

    /// A call through other programs, the last one first: "/usr/bin/timeout: timeout 5 sudo id"
    fn through(line: &str, programs: &[&str]) -> Call {
        let way = programs.iter().map(|p| p.split_once(": ").unwrap()).map(|(file, line)| Program { file: file.into(), words: words(line) }).collect();
        Call { way: Some(way), signed: Some(false), ..own(line) }
    }

    fn fed(call: Call) -> Call { Call { fed: true, ..call } }

    /// What would run as root, with "< " in front if it gets the input of the caller.
    fn said(all: &mut Allowed, call: &Call) -> Result<String, String> {
        match all.answer(call) {
            Answer::Run { settings, by_sudo, words, input, .. } => Ok(format!("{}{}{}", if input { "< " } else { "" }, if by_sudo { "sudo " } else { "" }, settings.into_iter().chain(words).collect::<Vec<_>>().join(" "))),
            Answer::Usual(option) => Ok(format!("usual {option}")),
            Answer::Say(0, _) => Ok("nothing".into()),
            Answer::Say(_, why) => Err(why),
        }
    }

    fn runs(command: &str, call: Call, wanted: &str) {
        assert_eq!(said(&mut allowed(command), &call).as_deref(), Ok(wanted), "{command}");
    }

    fn refuses(command: &str, call: Call, wanted: &str) {
        let why = said(&mut allowed(command), &call).expect_err(command);
        assert!(why.contains(wanted) && why.ends_with(NOT_RUN), "{command}: {why}");
    }

    #[test]
    fn a_command_keeps_every_sudo_that_is_written_in_it() {
        for (command, call, wanted) in [
            ("npm run build && sudo systemctl restart app", "systemctl restart app", "systemctl restart app"),
            ("cd /srv && git pull; sudo systemctl restart app; curl -s localhost", "systemctl restart app", "systemctl restart app"),
            ("if ! sudo nginx -t; then exit 1; fi", "nginx -t", "nginx -t"),
            ("sudo apt-get update && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y 'my app'", "DEBIAN_FRONTEND=noninteractive apt-get install -y 'my app'", "DEBIAN_FRONTEND=noninteractive apt-get install -y my app"),
            ("x=$(sudo cat /var/lib/app/id)", "cat /var/lib/app/id", "cat /var/lib/app/id"),
            ("(cd /srv && sudo make install) 2>&1 | tail -3", "make install", "make install"),
            ("FOO=1 sudo ./install.sh", "./install.sh", "./install.sh"),
            ("sudo -u postgres psql -c 'select 1'", "-u postgres psql -c 'select 1'", "sudo -u postgres psql -c select 1"),
            ("sudo -n -H id", "-n -H id", "id"),
        ] {
            runs(command, own(call), wanted);
        }
        // Other programs than the shell can say the words once, as they are written.
        let mut all = allowed("npm run build && sudo systemctl restart app");
        assert!(said(&mut all, &other("systemctl restart app")).is_ok());
        assert!(said(&mut all, &other("systemctl restart app")).unwrap_err().contains("as often as the command says"));
        assert!(said(&mut all, &own("systemctl restart app")).is_ok(), "the shell itself is not counted");
        refuses("npm run build && sudo systemctl restart app", own("systemctl stop app"), "has no \"sudo systemctl stop app\"");
        refuses("npm run build && sudo systemctl restart app", other("cp evil /etc/x"), "a command of its own");
    }

    #[test]
    fn words_that_only_look_like_sudo_allow_nothing() {
        for command in ["echo sudo systemctl restart app", "grep -r 'sudo reboot' .", "npm run build", "/usr/bin/sudo id", "cat <<EOF\nsudo reboot\nEOF"] {
            assert!(!allowed(command).calls_sudo(), "{command}");
        }
        for command in ["$SUDO reboot; which sudo", "for i in 1 2; do sudo id; done", "timeout 5 sudo id", "echo $(sudo id)", "bash -c 'sudo id'", "ls | xargs sudo rm", "find . -name x -exec sudo rm {} \\;", "eval \"sudo id\""] {
            assert!(allowed(command).calls_sudo(), "{command}");
        }
    }

    #[test]
    fn values_of_the_shell_count_only_if_the_shell_called() {
        for (command, call, wanted) in [
            ("for s in $(cat list); do sudo systemctl restart $s; done", "systemctl restart b", "systemctl restart b"),
            ("sudo systemctl restart \"app@$n.service\"", "systemctl restart app@3.service", "systemctl restart app@3.service"),
            ("sudo chown -R \"$USER\" /srv/app/*", "chown -R ann /srv/app/a /srv/app/b", "chown -R ann /srv/app/a /srv/app/b"),
            ("sudo cp app.conf ~bob/x /etc/nginx/conf.d/", "cp app.conf /home/bob/x /etc/nginx/conf.d/", "cp app.conf /home/bob/x /etc/nginx/conf.d/"),
            ("sudo kill $(pgrep app)", "kill 12 13", "kill 12 13"),
            ("$SUDO systemctl restart app; which sudo", "systemctl restart app", "systemctl restart app"),
        ] {
            runs(command, own(call), wanted);
            if words(call) != words(&command.replace("sudo ", "")) { refuses(command, other(call), ""); }
        }
        refuses("sudo systemctl restart \"app@$n.service\"", own("systemctl restart ssh.service"), "has no");
        refuses("sudo systemctl restart \"$s\"", own("systemctl restart a b"), "has no");
        refuses("sudo systemctl restart $s", other("systemctl restart ssh"), "called by another program");
    }

    #[test]
    fn a_program_in_the_place_of_the_shell_cannot_sign() {
        let posing = |line: &str| Call { signed: Some(false), ..own(line) };
        refuses("npm run build && sudo systemctl restart $s", posing("systemctl restart ssh"), "called by another program");
        refuses("npm run build; echo a | sudo tee /etc/app.conf", fed(posing("tee /etc/app.conf")), "Shibboleet cannot tell where that comes from");
        let mut all = allowed("npm run build; sudo systemctl restart app");
        assert!(said(&mut all, &posing("systemctl restart app")).is_ok(), "the words as they are written");
        assert!(said(&mut all, &posing("systemctl restart app")).unwrap_err().contains("as often as the command says"));
        // Here the shell does not call sudo itself, so it has nothing to sign.
        for command in ["command sudo systemctl restart $s", "nohup sudo systemctl restart $s &", "sh -c 'sudo systemctl restart $s'"] { runs(command, posing("systemctl restart a"), "systemctl restart a"); }
        let env = || script("./env.sh", "/home/ann/env.sh", "s=$(cat name)\nsudo systemctl restart $s\n", true);
        for (command, fine) in [("bash ./env.sh", true), (". ./env.sh", false)] {
            let mut all = Allowed::new(command, vec![env()], true, vec!["/home/ann".into()], None);
            assert_eq!(said(&mut all, &posing("systemctl restart a")).is_ok(), fine, "{command}");
            assert!(said(&mut all, &own("systemctl restart a")).is_ok(), "{command}");
        }
        // Some shells cannot sign, and then there is only what the kernel says.
        runs("sudo systemctl restart $s", Call { signed: None, ..own("systemctl restart a") }, "systemctl restart a");
        for command in ["set", "declare -f; id", "type sudo && sudo id", "export -f sudo", "command -V sudo", "eval 'typeset -f'", "echo $(declare -f)"] { assert!(!allowed(command).signs, "{command} shows the key"); }
        for command in ["set -e; sudo id", "export A=1", "command -v sudo", "grep -n type x", "make"] { assert!(allowed(command).signs, "{command}"); }
    }

    #[test]
    fn the_person_hears_which_program_could_choose_a_value() {
        let all = |command: &str, text: &str| {
            let scripts = if text.is_empty() { Vec::new() } else { vec![script("./deploy.sh", "/srv/deploy.sh", text, false)] };
            Allowed::new(command, scripts, true, Vec::new(), None)
        };
        let warning = |command: &str, text: &str| all(command, text).doubtful();
        for command in ["npm run build && sudo systemctl restart $s", "ls *.conf | xargs sudo chown root", "npm ci; timeout 5 sudo systemctl restart app", "npm ci", "for f in a b; do echo $f | sudo tee -a /etc/x; done; make"] {
            assert_eq!(warning(command, ""), None, "{command}");
        }
        assert_eq!(warning("npm ci; ls | xargs sudo rm", "").as_deref(), Some("npm runs in the same command and could choose the values in \"sudo rm\""));
        assert_eq!(warning("$PYTHON build.py; ls | xargs sudo rm", "").as_deref(), Some("$PYTHON runs in the same command and could choose the values in \"sudo rm\""));
        assert_eq!(warning("$(cat x) a; ls | xargs sudo rm", "").as_deref(), Some("$(…) runs in the same command and could choose the values in \"sudo rm\""));
        for set in ["SUDO=sudo", "SUDO='sudo -E'", "SUDO=\"$(command -v sudo)\"", "SUDO=/usr/bin/sudo", ": \"${SUDO:-sudo}\""] { assert_eq!(warning("./deploy.sh", &format!("{set}\n$SUDO apt-get update\nsudo systemctl restart $s\n")), None, "{set}"); }
        // $SUDO is as good as sudo if the text says so.
        assert_eq!(all("./deploy.sh app", "if [ \"$(id -u)\" != 0 ]; then SUDO=sudo; fi\n$SUDO mkdir -p /srv/app\nnpm ci\nsudo systemctl restart \"$1\"\n").warning().as_deref(),
            Some("./deploy.sh calls \"sudo mkdir -p /srv/app\", \"sudo systemctl restart $1\". npm runs in the same command and could choose the values in \"sudo systemctl restart $1\""));
        // What runs as root can be new by then.
        for command in ["git pull && sudo ./install.sh", "git pull && sudo -E timeout 60 ./install.sh -y", "git pull; sudo env A=1 bash ./install.sh"] {
            assert_eq!(all(command, "").warning().as_deref(), Some("git runs before ./install.sh and could change it, and then it runs as the administrator"), "{command}");
        }
        for command in ["sudo ./install.sh; git pull", "cp a install.sh; sudo ./install.sh", "git pull; sudo /usr/bin/id"] { assert_eq!(all(command, "").warning(), None, "{command}"); }
        // Only what can start something is named.
        for (command, wanted) in [("n=0; ((n++)); kill -HUP $(cat a.pid); ls | xargs sudo rm", None), ("((n++)); npm ci; ls | xargs sudo rm", Some("npm runs in the same command and could choose the values in \"sudo rm\""))] { assert_eq!(warning(command, "").as_deref(), wanted, "{command}"); }
        assert_eq!(warning("type sudo; ./x; echo a | sudo tee /etc/x", "").as_deref(), Some("./x runs in the same command and could decide what goes into \"sudo tee /etc/x\""));
        let quiet = "#!/bin/bash\nset -euo pipefail\nlog() { echo \"$(date) $1\"; }\nfunction fail { log \"$1\"; exit 1; }\ncd /srv/app || fail cd\nif [[ -f x ]]; then\n  log found\nfi\ncase \"$1\" in\n  a) log a;;\n  *) fail b;;\nesac\nfor s in $LIST; do\n  sudo systemctl restart \"$s\"\ndone\nsed 's/a/b/' x | sort | head -3\n";
        assert_eq!(warning("./deploy.sh", quiet), None);
        assert_eq!(warning("./deploy.sh", &format!("{quiet}npm ci\n")).as_deref(), Some("npm runs in the same command and could choose the values in \"sudo systemctl restart $s\""));
        assert_eq!(warning("./deploy.sh", "npm ci\nsudo systemctl restart app\n"), None, "what is written out cannot be chosen");
        assert_eq!(warning("./deploy.sh", "npm ci\nsudo ln -sfn /srv/$(date +%F) /srv/now\n").as_deref(), Some("npm runs in the same command and could choose the values in \"sudo ln -sfn /srv/$(…) /srv/now\""));
    }

    #[test]
    fn a_value_that_the_person_could_read_was_part_of_the_decision() {
        for (command, call) in [
            ("for a in stop start; do sudo systemctl $a app; done", "systemctl stop app"), ("for f in /etc/nginx/conf.d/*.conf; do sudo sed -i s/a/b/ \"$f\"; done", "sed -i s/a/b/ /etc/nginx/conf.d/x.conf"),
            ("for f in /etc/*.conf; do sudo sed -i s/a/b/ $f; done", "sed -i s/a/b/ /etc/sysctl.conf"), ("D=/etc/app; sudo cp a.conf $D/app.conf", "cp a.conf /etc/app/app.conf"),
            ("F=$(grep -rl old /etc/nginx); sudo sed -i s/old/new/ $F", "sed -i s/old/new/ /etc/nginx/a/b.conf"), ("for d in /srv /opt; do sudo chown -R app \"$d\"; done", "chown -R app /opt"),
            ("N=core; sudo find /etc -name \"$N*\" -delete", "find /etc -name core* -delete"), ("for f in /etc/a.conf; do sudo cp $f $f.$(date +%s); done", "cp /etc/a.conf /etc/a.conf.17"), ("rmdir /etc/old; for f in /etc/old2/*; do sudo rm \"$f\"; done", "rm /etc/old2/x"),
        ] {
            runs(command, own(call), call);
        }
        for (command, call, why) in [
            ("F=$(cat list); sudo rm \"$F\"", "rm /etc/hosts", "deletes /etc/hosts"), ("F=$(cat list); sudo sed -i s/a/b/ \"$F\"; ls /etc /etc/nginx*", "sed -i s/a/b/ /etc/nginx/x", "edits the system file"),
            ("sudo rm \"$R\"/etc/app/x \"${R}/etc/y/z\"", "rm /etc/app/x /etc/y/z", "deletes /etc/app/x"), ("D=; sudo rm \"$D\"/*", "rm /bin /etc", "reaches all of /bin"), ("A=/; sudo chown app \"$A\"", "chown app /", "reaches all of /"),
            ("F=$(cat list); ls /etc/app.conf; sudo rm $F", "rm /etc/app", "deletes /etc/app"),
        ] {
            refuses(command, own(call), why);
        }
    }

    #[test]
    fn lists_and_traps_are_read_too() {
        runs("a=(web db); sudo systemctl restart \"${a[@]}\"", own("systemctl restart web db"), "systemctl restart web db");
        runs("as_root() { sudo \"$@\"; }; as_root systemctl restart app", own("systemctl restart app"), "systemctl restart app");
        runs("set -- a b; sudo touch \"$@\" \"${@:2}\" \"$1-$2\"", own("touch a b b a-b"), "touch a b b a-b");
        runs("sudo touch \"x-$@\" y", own("touch x-a b y"), "touch x-a b y");
        refuses("sudo touch \"$*\"", own("touch a b"), "has no");
        runs("trap 'sudo rm -f /run/app.lock' EXIT; make", own("rm -f /run/app.lock"), "rm -f /run/app.lock");
        refuses("trap - EXIT; trap 'rm x' EXIT", own("rm x"), "has no");
    }

    #[test]
    fn patterns_and_home_folders_can_stand_anywhere_in_a_word() {
        for (command, call) in [
            ("sudo rm /var/log/app.log.[0-9]", "rm /var/log/app.log.1 /var/log/app.log.2"), ("sudo rm a[!0-9]b x[[:digit:]]", "rm axb x1"), ("sudo rm /var/log/app.log.[0-9]", "rm '/var/log/app.log.[0-9]'"),
            ("sudo make install PREFIX=~/.local", "make install PREFIX=/home/ann/.local"), ("sudo dd if=~/a.img of=/srv/b.img", "dd if=/home/ann/a.img of=/srv/b.img"),
            ("SRC=../build; sudo cp \"$SRC/app\" /srv/bin/", "cp ../build/app /srv/bin/"), ("D=../../x; sudo cp \"$D\"/* /srv/", "cp ../../x/a ../../x/b /srv/"), ("sudo ./x --dir=$D/y", "./x --dir=../../a/y"),
        ] {
            runs(command, own(call), &words(call).join(" "));
        }
        for (command, call) in [("sudo rm app.log.[0-9]", "rm app.txt"), ("sudo cp ~/x/$n /srv/", "cp /home/ann/x/../../bob/y /srv/"), ("sudo cp \"$D\"/x/$n /srv/", "cp /srv/x/../y /srv/"), ("sudo ./x .[]", "./x .a"), ("F=$(cat list); sudo cp /srv/app/$F /srv/new/", "cp /srv/app/a /srv/other/b /srv/new/")] { refuses(command, own(call), "has no"); }
    }

    #[test]
    fn what_a_value_does_is_compared_with_its_own_call() {
        // That another call is dangerous too says nothing about this one.
        refuses("sudo systemctl stop app; sudo mv \"$DIR\"/* /srv/old/", own("mv /usr/bin /srv/old/"), "moves the system path /usr/bin");
        for (command, call) in [
            ("X=$(cat list); sudo rm -rf \"$X\"", "rm -rf /srv/build"), ("sudo systemctl restart $(cat list)", "systemctl restart ssh"), ("D=/dev/sdb; sudo dd if=x of=$D", "dd if=x of=/dev/sdb"),
            ("P=/usr/local; sudo make install PREFIX=$P", "make install PREFIX=/usr/local"), ("ls -1dt /opt/app/releases/* | tail -n +6 | while read -r d; do sudo rm -rf \"$d\"; done", "rm -rf /opt/app/releases/1"),
        ] {
            runs(command, own(call), call);
        }
        // A folder of one program is no part of the system.
        for (command, call) in [("H=$(getent passwd app | cut -d: -f6); sudo chown -R app: \"$H\"", "chown -R app: /var/lib/app"), ("T=$(cat list); sudo cp a.conf \"$T\"", "cp a.conf /opt/app/a.conf"), ("T=$(cat list); sudo rm -rf \"$T\"", "rm -rf /usr/local/go")] { runs(command, own(call), call); }
        for (command, call, why) in [
            ("rm -rf build; sudo tar xzf app.tgz -C \"$DST/\"", "tar xzf app.tgz -C /", "it reaches all of /"), ("sudo systemctl stop app; sudo cp -r build/. \"$DST/\"", "cp -r build/. /", "it reaches all of /"),
            ("sudo rsync -a --delete build/ \"$DST/\"", "rsync -a --delete build/ /", "it reaches all of /"), ("T=$(cat list); sudo rm -rf \"$T\"", "rm -rf /var/lib/dpkg", "it reaches /var/lib/dpkg"), ("T=$(cat list); sudo rm -rf \"$T\"", "rm -rf /usr/local/bin", "it reaches /usr/local/bin"),
        ] {
            refuses(command, own(call), why);
        }
        for (command, call, why) in [("X=$(cat list); sudo rm -rf \"$X\"", "rm -rf /etc/ssh", "it reaches /etc/ssh"), ("D=$(cat list); sudo dd if=x of=$D", "dd if=x of=/dev/sda", "it reaches /dev/sda"), ("D=$(cat list); sudo chown -R app $D", "chown -R app /usr/lib/x", "it reaches /usr/lib/x")] {
            refuses(command, own(call), why);
        }
    }

    #[test]
    fn values_that_stand_in_the_text_are_no_secret_of_the_shell() {
        // So a call with them counts for itself, whoever makes it.
        for (command, call) in [
            ("bash <<'EOF'\nset -e\nAPP=/srv/app\nsudo mkdir -p \"$APP/logs\"\nEOF", "mkdir -p /srv/app/logs"), ("bash <<'EOF'\nfor d in a b; do sudo mkdir \"/srv/$d\"; done\nEOF", "mkdir /srv/b"),
            ("bash <<'EOF'\nexport V=1.2 D=/srv\nT=$D/app-${V}\nsudo cp app $T ~/x\nEOF", "cp app /srv/app-1.2 /home/ann/x"), ("P='nginx git'; sh ./x; sudo apt-get install -y $P", "apt-get install -y nginx git"),
            ("if a; then M=700; else M=755; fi; sudo chmod \"$M\" x", "chmod 755 x"),
        ] {
            runs(command, other(call), call);
        }
        // All the rest does.
        for (command, call) in [
            ("bash <<'EOF'\nAPP=/srv/app\nsudo mkdir -p \"$APP\"\nEOF", "mkdir -p /srv/other"), ("D=a; read D; sudo mkdir \"$D\"", "mkdir a"), ("D=$1; sudo mkdir \"$D\"", "mkdir ''"), ("D=a sh ./x; sudo mkdir \"$D\"", "mkdir a"),
            ("for d in *; do sudo mkdir \"$d\"; done", "mkdir a"), ("a=1; a+=2; sudo mkdir \"$a\"", "mkdir 1"), ("for d in a b; do sudo ln -s \"$d\" \"/srv/$d\"; done", "ln -s a /srv/b"),
        ] {
            refuses(command, other(call), "was called by another program");
        }
        // The same words, but then as often as they are written.
        let mut all = allowed("D=a; sudo mkdir \"$D\"");
        assert!(said(&mut all, &other("mkdir a")).is_ok() && said(&mut all, &other("mkdir a")).unwrap_err().contains("already called") && said(&mut all, &own("mkdir a")).is_ok());
    }

    #[test]
    fn a_function_or_a_list_can_be_all_of_a_command() {
        let call = "systemctl restart app";
        for command in ["run() { echo \"+ $*\"; \"$@\"; }; run sudo systemctl restart app", "try() { until \"$@\"; do sleep 1; done; }; try sudo systemctl restart app", "cmd=(sudo systemctl restart app); \"${cmd[@]}\""] { runs(command, own(call), call); }
        // Written out it counts for itself; from a list only the shell can call it.
        runs("run() { \"$@\"; }; make; run sudo systemctl restart app", other(call), call);
        refuses("cmd=(sudo systemctl restart app); make; \"${cmd[@]}\"", other(call), "was called by another program");
        refuses("run() { \"$@\"; }; run sudo systemctl restart app", own("systemctl stop app"), "more than was allowed");
    }

    #[test]
    fn a_variable_can_be_sudo_with_its_options_but_nothing_more() {
        for (command, call) in [
            ("SUDO=$(command -v sudo); $SUDO mkdir /srv/x{01..02}", "mkdir /srv/x01 /srv/x02"), ("SUDO=$(command -v sudo); $SUDO mkdir /srv/x", "mkdir /srv/x"), ("SUDO=$(command -v sudo); $SUDO mkdir /srv/x", "-E mkdir /srv/x"), ("$S -u app ./x", "-n -u app ./x"),
            ("SUDO=; [ \"$(id -u)\" = 0 ] || SUDO='sudo -n'; $SUDO mkdir /srv/x", "-n mkdir /srv/x"), ("RUN='sudo nice'; $RUN make install", "nice make install"), ("RUN='nice timeout 9'; $RUN sudo ./x", "./x"),
        ] {
            assert!(said(&mut allowed(command), &own(call)).is_ok(), "{command}: {call}");
        }
        for (command, call) in [("SUDO=$(command -v sudo); $SUDO mkdir /srv/x", "sh -c id mkdir /srv/x"), ("SUDO=$(command -v sudo); $SUDO mkdir /srv/x", "-u bob sh mkdir /srv/x"), ("SUDO=sudo; $SUDO mkdir /srv/x", "-E mkdir /srv/x")] {
            refuses(command, own(call), "has no");
        }
        // It stands in the text what the word is, so the call counts for itself.
        runs("SUDO=sudo; make; $SUDO mkdir /srv/x", other("mkdir /srv/x"), "mkdir /srv/x");
        runs("SUDO=$(which sudo); $SUDO mkdir /srv/x", Call { signed: Some(false), ..own("mkdir /srv/x") }, "mkdir /srv/x");
        refuses("make; $SUDO mkdir /srv/x; which sudo", other("mkdir /srv/x"), "was called by another program");
    }

    #[test]
    fn a_script_that_the_command_writes_itself_is_known() {
        let text = "#!/bin/bash\nset -e\nsudo apt-get install -y nginx\n";
        for (command, word, path) in [
            (format!("cat > /tmp/setup.sh <<'EOF'\n{text}EOF\nbash /tmp/setup.sh"), "/tmp/setup.sh", "/tmp/setup.sh"), (format!("cd app && cat <<EOF >setup.sh 2>/dev/null\n{text}EOF\nchmod +x setup.sh; ./setup.sh"), "./setup.sh", "/home/ann/app/setup.sh"),
            (format!("F=$HOME/x.sh; sudo tee \"$F\" >/dev/null <<'EOF'\n{text}EOF\nsudo chmod 755 $F && \"$F\" a"), "/home/ann/x.sh", "/home/ann/x.sh"),
        ] {
            let found: Vec<Named> = named(&command, vec!["/home/ann".into()], Some("/home/ann".into())).into_iter().filter(|n| !n.by_root).collect();
            assert_eq!(found, [Named { word: word.into(), path: path.into(), by_root: false, text: Some(text.into()) }], "{command}");
        }
        for command in ["cat >>x.sh <<'EOF'\nsudo id\nEOF\nsh x.sh", "cat >x.sh <<EOF\nsudo id $A\nEOF\nsh x.sh", "sh x.sh; cat >x.sh <<'EOF'\nsudo id\nEOF", "cat >x.sh <<<'sudo id'; sh x.sh", "cat >y.sh <<'EOF'\nsudo id\nEOF\nsh x.sh"] {
            assert_eq!(named(command, vec!["/home/ann".into()], None)[0].text, None, "{command}");
        }
    }

    #[test]
    fn a_folder_or_a_script_can_be_in_a_variable() {
        let of = |command: &str| named(command, vec!["/home/ann".into()], Some("/home/ann".into())).into_iter().map(|n| n.path).collect::<Vec<_>>();
        for (command, path) in [
            ("cd \"$HOME/app\" && npm ci && ./deploy.sh", "/home/ann/app/deploy.sh"), ("$HOME/deploy.sh", "/home/ann/deploy.sh"), ("APP=/srv/app; cd $APP; sh ./deploy.sh", "/srv/app/deploy.sh"),
            ("cd ~/app; ~/bin/x", "/home/ann/bin/x"), ("/usr/local/bin/deploy.sh", "/usr/local/bin/deploy.sh"), ("cd; ./x", "/home/ann/x"),
        ] {
            assert_eq!(of(command), [path], "{command}");
        }
        assert_eq!(of("trap 'cd /; rm -rf x' EXIT; cd app; ./x"), ["/home/ann/app/x"]);
        for command in ["cd $1; ./x", "cd -; ./x", "$X/deploy.sh", "for d in a b; do cd $d; ./x; done", "/usr/bin/x"] { assert!(of(command).is_empty(), "{command}"); }
        let mut all = allowed("make; APP=/srv/app; cd \"$APP\" && sudo ./install.sh");
        assert!(said(&mut all, &Call { folder: "/srv/app".into(), ..other("./install.sh") }).is_ok());
        assert!(said(&mut all, &Call { folder: "/srv/b".into(), ..other("./install.sh") }).is_err());
    }

    #[test]
    fn a_text_that_cannot_be_read_is_named() {
        // Only fish and zsh read these in another way.
        for command in ["echo \"port ${PORT:-\"8080\"} ${A:-'b'}\"; sudo systemctl restart app", "tr '\\' '/' <x; cut -d'\\' -f2 x; sudo systemctl restart app"] { runs(command, own("systemctl restart app"), "systemctl restart app"); }
        for (command, scripts, wanted) in [("echo $[1+1]; sudo reboot", Vec::new(), "the command"), ("./x.sh", vec![script("./x.sh", "/home/ann/x.sh", "echo $[1+1]\nsudo reboot\n", false)], "./x.sh")] {
            let mut all = Allowed::new(command, scripts, true, vec!["/home/ann".into()], None);
            assert!(all.calls_sudo() && all.warning().unwrap().contains(&format!("Shibboleet cannot take {wanted} apart (an old form of calculating)")), "{command}");
            assert!(said(&mut all, &own("reboot")).unwrap_err().contains(&format!("cannot take {wanted} apart")), "{command}");
        }
        assert!(!allowed("echo $[1+1]").calls_sudo());
    }

    #[test]
    fn the_language_of_the_caller_goes_along() {
        let with = |name: &str, value: &str| said(&mut allowed("sudo fdisk -l"), &Call { values: vec![(name.into(), value.into())], ..own("fdisk -l") }).unwrap();
        for (name, value) in [("LC_ALL", "C"), ("LANG", "de_DE.UTF-8"), ("LANGUAGE", "de:en"), ("TZ", "Europe/Berlin"), ("TZ", ":/usr/share/zoneinfo/UTC")] { assert_eq!(with(name, value), format!("{name}={value} fdisk -l")); }
        for (name, value) in [("LC_ALL", "../x"), ("LANG", "%n"), ("LC_", "C"), ("LC_all", "C"), ("TZ", "/home/ann/x"), ("TZ", "a/../b"), ("TZ", "a b"), ("HOME", "/home/ann"), ("PATH", "/x")] { assert_eq!(with(name, value), "fdisk -l", "{name}"); }
    }

    #[test]
    fn who_likes_to_ask_is_told_that_nobody_answers() {
        for (command, wanted) in [("apt-get install nginx", true), ("apt-get install -y nginx", false), ("passwd ann", true), ("systemctl restart app", false), ("-u postgres dpkg -i x.deb", true)] {
            let Answer::Run { asks, .. } = allowed(&format!("sudo {command}")).answer(&own(command)) else { panic!("{command}") };
            assert_eq!(asks, wanted, "{command}");
        }
        assert!(matches!(allowed("echo y | sudo ufw enable").answer(&fed(own("ufw enable"))), Answer::Run { asks: false, input: true, .. }));
    }

    #[test]
    fn a_call_from_a_shell_that_has_ended_is_still_one_of_the_shell() {
        runs("(sudo nohup ./server --port \"$PORT\" >log 2>&1 &)", Call { way: None, ..own("nohup ./server --port 80") }, "nohup ./server --port 80");
        refuses("make; (sudo ./server --port \"$PORT\" &)", Call { way: None, ..other("./server --port 80") }, "was called by another program");
    }

    #[test]
    fn a_long_list_of_calls_gets_shorter() {
        let text = |calls: usize| (0..calls).map(|n| format!("sudo rsync -a --delete /srv/releases/{n}/{} /srv/www/\n", "x".repeat(60))).collect::<String>();
        let told = |calls| Allowed::new("./a; npm ci; ./b \"$X\"", vec![script("./a", "/a", &text(calls), false), script("./b", "/b", &(text(calls) + "sudo rm $1\n"), false)], true, Vec::new(), None).warning().unwrap();
        for calls in [1, 4, 40] {
            let told = told(calls);
            assert!(told.len() < 1300 && told.contains("./a calls") && told.contains("./b calls") && told.ends_with("npm runs in the same command and could choose the values in \"sudo rm $1\""), "{told}");
        }
        assert!(told(40).contains(" and 37 more"));
    }

    #[test]
    fn what_a_group_gets_is_for_the_one_that_reads() {
        for (call, wanted) in [("-u postgres ./prepare app", "sudo -u postgres ./prepare app"), ("-u postgres psql app", "< sudo -u postgres psql app"), ("apt-get install x", "apt-get install x")] {
            runs("gunzip -c dump.sql.gz | (sudo -u postgres ./prepare app && sudo apt-get install x; sudo -u postgres psql app)", fed(own(call)), wanted);
        }
        runs("gunzip -c dump.gz | (sudo systemctl stop app && sudo ./load app)", fed(own("./load app")), "< ./load app");
        // The nearest input counts: that of the group, or the list of the loop.
        for command in ["for f in *.gz; do gunzip -c $f | (cd /srv && sudo ./load); done", "while read -r f; do (sudo ./load) <$f; done <list", "load() { cat a | { sudo ./load; }; }; while read -r f; do load; done <list"] { runs(command, fed(own("./load")), "< ./load"); }
        for command in ["while read -r f; do (sudo ./load); done <list", "(while read -r f; do sudo ./load; done) <list", "cat list | while read -r f; do sudo ./load; done", "load() { sudo ./load; }; while read -r f; do load; done <list"] { runs(command, fed(own("./load")), "./load"); }
        refuses("bash <<'EOF'\necho a | (cd /srv; sudo ./load)\nEOF", Call { folder: "/srv".into(), ..fed(through("./load", &["/usr/bin/bash: bash"])) }, "something is fed to");
    }

    #[test]
    fn the_rest_of_a_script_is_no_input_for_the_calls_in_it() {
        let command = |line: &str| format!("bash <<'EOF'\nset -e\n{line}\nsudo systemctl restart app\nEOF");
        for line in ["sed -i s/a/b/ /srv/app.conf", "docker exec web nginx -t", "./migrate", "sh -c 'cat a >b'", "apt-get install -y nginx", "cat /srv/app.conf"] {
            runs(&command(&format!("sudo {line}")), fed(through(line, &["/usr/bin/bash: bash"])), &words(line).join(" "));
        }
        refuses(&command("sudo tee x"), fed(through("tee x", &["/usr/bin/bash: bash"])), "the script around it");
        refuses(&command("echo a | sudo tee x"), fed(through("tee x", &["/usr/bin/bash: bash"])), "something is fed to");
    }

    #[test]
    fn a_script_is_called_where_and_as_often_as_the_command_says() {
        let restart = |command: &str, calls: usize| {
            let mut all = Allowed::new(command, vec![script("x/deploy.sh", "/srv/app/x/deploy.sh", "sudo systemctl restart app\n", false)], true, vec!["/home/ann".into()], None);
            let call = Call { folder: "/srv/app".into(), ..through("systemctl restart app", &["/usr/bin/bash: bash -l x/deploy.sh"]) };
            (0..calls).all(|_| said(&mut all, &call).is_ok())
        };
        assert!(restart("cd /srv/app && bash -l x/deploy.sh", 1) && !restart("cd /srv/app && bash -l x/deploy.sh", 2) && !restart("bash -l x/deploy.sh", 1));
        assert!(restart("cd /srv/app; for i in 1 2; do bash -l x/deploy.sh; done", 5) && restart("cd /srv/app; bash -l x/deploy.sh; bash -l x/deploy.sh a", 2));
    }

    #[test]
    fn a_background_number_stands_for_the_call_or_for_more() {
        let detached = |command: &str, call: &Call| match allowed(command).answer(call) { Answer::Run { detached, .. } => detached, other => panic!("{command}: {other:?}") };
        let call = "tcpdump -w x";
        for command in [
            "sudo tcpdump -w x & sleep 5; sudo kill -INT $!; wait", "cd /srv && sudo tcpdump -w x >log 2>&1 &", "(cd /srv && sudo tcpdump -w x) >log 2>&1 &", "{ cd /srv; sudo tcpdump -w x; } &",
            "for f in x; do sudo tcpdump -w $f & done; wait", "run() { sudo tcpdump -w x & }; run", "S=sudo; $S tcpdump -w x &", "(sudo tcpdump -w x & sleep 5) | cat", "eval \"sudo tcpdump -w x &\"",
            // Once more in the front: there is no number for that one.
            "sudo tcpdump -w x & wait; sudo tcpdump -w x",
        ] { assert!(detached(command, &own(call)), "{command}"); }
        // Something comes behind it, or nobody knows what.
        for command in [
            "sudo tcpdump -w x", "sudo tcpdump -w x; sleep 5 &", "(sudo tcpdump -w x; ls) &", "sudo tcpdump -w x && ls &", "while :; do sudo tcpdump -w x; done &", "if ls; then sudo tcpdump -w x; fi &",
            "run() { \"$@\"; ls; }; run sudo tcpdump -w x &", "(sudo tcpdump -w x | cat) &", "{ sudo tcpdump -w x; for i in 1 2; do ls; done; } &", "run() { sudo tcpdump -w x; } & ls",
        ] { assert!(!detached(command, &own(call)), "{command}"); }
        // Also for what needs no decision.
        let mut all = Allowed::new("sudo journalctl -f >log & sudo kill 1", Vec::new(), false, vec!["/home/ann".into()], None);
        assert!(matches!(all.answer(&own("journalctl -f")), Answer::Run { detached: true, .. }));
    }

    #[test]
    fn a_shell_that_gets_its_text_from_the_command_can_call_sudo() {
        for (command, by, fine) in [
            ("bash <<'EOF'\nset -e\nsudo mkdir -p /srv/app\nEOF", "bash", true), ("npm ci; sh -s a <<'EOF'\nsudo mkdir -p /srv/app\nEOF", "sh -s a", true),
            ("bash <<'EOF'\nsudo mkdir -p /srv/$x\nEOF", "bash", false), ("cat <<'EOF'\nsudo mkdir -p /srv/app\nEOF", "bash", false),
        ] {
            let call = fed(through("mkdir -p /srv/app", &[&format!("/usr/bin/bash: {by}")]));
            assert_eq!(said(&mut allowed(command), &call).is_ok(), fine, "{command}");
        }
    }

    #[test]
    fn two_scripts_of_one_name_have_to_be_what_they_were() {
        let scripts = vec![script("./x", "/a/x", "sudo touch $f\n", false), script("./x", "/b/x", "sudo touch b\n", false)];
        let mut all = Allowed::new("cd /a && ./x; cd /b && ./x", scripts, true, vec!["/".into()], None);
        let call = through("touch 1", &["/usr/bin/dash: /bin/sh ./x"]);
        let Answer::Run { scripts, .. } = all.answer(&call) else { panic!("{:?}", all.answer(&call)) };
        assert_eq!(scripts, [Check { path: "/a/x".into(), script: 0 }, Check { path: "/b/x".into(), script: 1 }]);
        assert_eq!(all.named(&["./x".into()], "/b"), [Check { path: "/b/x".into(), script: 1 }]);
    }

    #[test]
    fn every_script_that_a_command_names_is_found() {
        let found = |command: &str| named(command, vec!["/home/ann".into()], Some("/home/ann".into())).into_iter().map(|n| format!("{}{}", if n.by_root { "root " } else { "" }, n.path)).collect::<Vec<_>>();
        for (command, wanted) in [
            ("npm run build && ./deploy.sh now", "/home/ann/deploy.sh"), ("cd /srv/app && bash -x scripts/x.sh a", "/srv/app/scripts/x.sh"), ("make; timeout 5 ~/x.sh", "/home/ann/x.sh"),
            (". ./env.sh; FOO=1 nohup /opt/app/run &", "/home/ann/env.sh /opt/app/run"), ("sudo systemctl stop app; ./x; sudo systemctl start app", "/home/ann/x"),
            ("sudo ./install.sh", "root /home/ann/install.sh"), ("sudo -u app A=1 bash /srv/x.sh", "root /srv/x.sh"), ("cd a; ./x; (cd b && ./y); ./x", "/home/ann/a/x /home/ann/a/b/y"),
            ("cd \"$X\"; cd -P /srv; ./x; cd; ./y", "/srv/x /home/ann/y"), ("bash -x <<'EOF'\ncd /srv\n./x a\nEOF\n./y", "/srv/x /home/ann/y"),
        ] {
            assert_eq!(found(command).join(" "), wanted, "{command}");
        }
        for command in ["/usr/bin/make install", "npm ci", "./$x", "cat ./a", "cd \"$X\" && ./x.sh", "bash -c 'id'", "sudo /usr/sbin/nginx -t", "echo ./x.sh", "cd /a || cd /b; ./x", "~/$x/a", "~bob/x", "pushd /srv; popd; ./x", "cd -; ./x", "bash -s a <<<b"] { assert_eq!(found(command), Vec::<String>::new(), "{command}"); }
        assert!(calls_sudo("set -e\nif x; then sudo systemctl restart app; fi\n") && !calls_sudo("# needs sudo\necho sudo\n"));
    }

    #[test]
    fn the_person_sees_what_a_script_calls() {
        let calls = |text: &str| Allowed::new("make && ./deploy.sh", vec![script("./deploy.sh", "/srv/deploy.sh", text, false)], true, Vec::new(), None).warning().unwrap_or_default();
        assert_eq!(calls("sudo systemctl restart app\nsudo cp 'a b' /etc/\n"), "./deploy.sh calls \"sudo systemctl restart app\", \"sudo cp 'a b' /etc/\"");
        let many: String = (0..10).map(|n| format!("sudo mkdir {n}\n")).collect();
        assert!(calls(&many.repeat(2)).ends_with("\"sudo mkdir 5\" and 4 more"), "{}", calls(&many));
        assert_eq!(calls("sudo cp \"$x\" \"/srv/$y z\"\n"), "./deploy.sh calls \"sudo cp $x \"/srv/$y z\"\". make runs in the same command and could choose the values in \"sudo cp $x \"/srv/$y z\"\"");
        assert_eq!(calls("echo sudo\n"), "");
    }

    #[test]
    fn a_value_does_not_make_a_command_worse() {
        refuses("sudo cp a \"/etc/app/$n\"", own("cp a /etc/app/../passwd"), "has no");
        refuses("sudo cp a /etc/$n/x", own("cp a /etc/app/../../x"), "has no");
        runs("sudo cp a \"/srv/../etc/$n\"", own("cp a /srv/../etc/b"), "cp a /srv/../etc/b");
        refuses("sudo chown -R app \"$DIR\"", own("chown -R app /"), "reaches all of /");
        refuses("sudo chown -R app \"$DIR\"", own("chown -R app /etc"), "reaches all of /etc");
        refuses("sudo mv \"$DIR\"/* /srv/old/", own("mv /usr/bin /srv/old/"), "moves the system path /usr/bin");
        runs("sudo chown -R app \"$DIR\"", own("chown -R app /srv/app"), "chown -R app /srv/app");
        // What is written out was seen by the person.
        runs("sudo chown -R app /srv", own("chown -R app /srv"), "chown -R app /srv");
    }

    #[test]
    fn programs_that_only_start_sudo_keep_the_call_known() {
        for (command, call, programs) in [
            ("timeout 5 sudo systemctl restart $s", "systemctl restart a", vec!["/usr/bin/timeout: timeout 5 sudo systemctl restart a"]),
            ("ls *.conf | xargs sudo chown root", "chown root a.conf b.conf", vec!["/usr/bin/xargs: xargs sudo chown root"]),
            ("ls | xargs -I% sudo chown root /srv/%", "chown root /srv/a", vec!["/usr/bin/xargs: xargs -I% sudo chown root /srv/%"]),
            ("find /srv -name '*.sh' -exec sudo chown root {} +", "chown root /srv/a.sh /srv/b.sh", vec!["/usr/bin/find: find /srv -name '*.sh' -exec sudo chown root {} +"]),
            ("sh -c 'cd /srv; sudo chown root \"$1\"' x \"$f\"", "chown root a", vec!["/bin/dash: sh -c 'cd /srv; sudo chown root \"$1\"' x a"]),
            ("timeout 9 sh -c 'sudo chown root $f'", "chown root a", vec!["/bin/dash: sh -c 'sudo chown root $f'", "/usr/bin/timeout: timeout 9 sh -c 'sudo chown root $f'"]),
            ("ls | xargs -I{} sh -c 'sudo cp {} /srv/{}.bak'", "cp a /srv/a.bak", vec!["/bin/dash: sh -c 'sudo cp a /srv/a.bak'", "/usr/bin/xargs: xargs '-I{}' sh -c 'sudo cp {} /srv/{}.bak'"]),
            ("flock -n /run/x.lock -c 'sudo chown root $f'", "chown root a", vec!["/usr/bin/bash: /bin/bash -c 'sudo chown root $f'", "/usr/bin/flock: flock -n /run/x.lock -c 'sudo chown root $f'"]),
        ] {
            let wanted = words(call).join(" ");
            runs(command, through(call, &programs), &wanted);
            refuses(command, through(call, &["/usr/bin/python3.11: python3 x.py"]), "");
        }
        // The file counts, and not the name a program gives itself.
        refuses("timeout 5 sudo systemctl restart $s", through("systemctl restart a", &["/home/ann/timeout: timeout 5 sudo systemctl restart a"]), "called by another program");
        refuses("timeout 5 sudo systemctl restart $s", through("systemctl restart a", &["/usr/bin/timeout: timeout 5 sh other.sh"]), "called by another program");
        refuses("sh -c 'sudo chown root $f'", through("chown root a", &["/bin/dash: sh -c 'f=a; sudo chown root $f'"]), "called by another program");
    }

    #[test]
    fn a_script_counts_with_what_was_read_in_it() {
        let deploy = |allowed| script("./deploy.sh", "/home/ann/deploy.sh", "set -e\nfor s in $SERVICES; do sudo systemctl restart $s; done\nsudo ./after.sh\n", allowed);
        let run = "/bin/bash: /bin/bash ./deploy.sh";
        let mut all = Allowed::new("./deploy.sh", vec![deploy(false)], true, vec!["/home/ann".into()], None);
        let Answer::Run { scripts, .. } = all.answer(&through("systemctl restart a", &[run])) else { panic!() };
        assert_eq!(scripts, [Check { path: "/home/ann/deploy.sh".into(), script: 0 }], "it must be the same still");
        assert!(said(&mut all, &through("systemctl restart a", &["/bin/bash: /bin/bash ./other.sh"])).is_err());
        assert!(said(&mut all, &through("systemctl restart a", &["/bin/bash: /bin/bash -i ./deploy.sh"])).is_err(), "it reads other files first");
        // Allowed for the session, or not decided by anybody.
        let start = |asked, by_name| Allowed::new("./deploy.sh", vec![deploy(by_name)], asked, vec!["/home/ann".into()], None);
        assert!(said(&mut start(false, true), &through("systemctl restart a", &[run])).is_ok());
        assert!(said(&mut start(false, false), &through("systemctl restart a", &[run])).is_err());
        assert!(said(&mut start(false, false), &through("systemctl status a --no-pager", &[run])).is_ok(), "only a look");
        // A script that root runs has to be the one that was read.
        let mut all = Allowed::new("sudo ./deploy.sh", vec![deploy(false)], true, vec!["/home/ann".into()], None);
        let Answer::Run { scripts, words, .. } = all.answer(&own("./deploy.sh")) else { panic!() };
        assert_eq!((words, scripts), (vec!["./deploy.sh".to_owned()], vec![Check { path: "/home/ann/deploy.sh".into(), script: 0 }]));
    }

    #[test]
    fn input_goes_only_where_the_command_sends_it() {
        for (command, call, wanted) in [
            ("echo a | sudo tee /etc/app.conf", "tee /etc/app.conf", "< tee /etc/app.conf"),
            ("sudo tee /etc/app.conf <<EOF\na\nEOF", "tee /etc/app.conf", "< tee /etc/app.conf"),
            ("pg_dump x | sudo ./load", "./load", "< ./load"),
            ("while read s; do sudo systemctl restart $s; done < list", "systemctl restart a", "systemctl restart a"),
            ("while read s; do sudo ./reload $s; done < list", "./reload a", "./reload a"),
            ("while read s; do echo $s | sudo tee -a /etc/x; done < list", "tee -a /etc/x", "< tee -a /etc/x"),
            // The answers to the questions of a program.
            ("yes | sudo apt-get install nginx", "apt-get install nginx", "< apt-get install nginx"),
            ("echo y | sudo ufw enable", "ufw enable", "< ufw enable"),
            // It has files to read, so it leaves the input alone.
            ("while read -r f; do sudo sed -i s/a/b/ \"$f\"; done < list", "sed -i s/a/b/ a.conf", "sed -i s/a/b/ a.conf"),
            ("ls | while read -r f; do sudo cat \"$f\"; done", "cat a b", "cat a b"),
            ("while read -r f; do sudo sh -c \"echo 1 > $f\"; done < list", "sh -c 'echo 1 > a'", "sh -c echo 1 > a"),
            // A loop around the call of a function is one around the calls in it, but not if the function has an input of its own.
            ("add() { sudo ./reload $1; }; while read -r h; do add $h; done < list", "./reload a", "./reload a"),
            ("function in_there { add $1; }; function add { sudo ./reload $1; }; while read -r h; do in_there $h; done < list", "./reload a", "./reload a"),
            ("load() { sudo ./load; }; pg_dump x | load", "./load", "< ./load"),
            ("load() { sudo ./load; }; for d in a b; do pg_dump $d | load; done", "./load", "< ./load"),
            // The same words twice, and only one has an input.
            ("for i in a b; do sudo ./load; echo $i | sudo ./load; done", "./load", "< ./load"),
            // A function is no loop.
            ("log() { date; }; pg_dump x | echo $(sudo ./load)", "./load", "< ./load"),
        ] {
            runs(command, fed(own(call)), wanted);
        }
        for (command, wanted) in [("while read -r h; do ./add.sh $h; done < list", "./reload a"), ("pg_dump x | ./add.sh a", "< ./reload a")] {
            let mut all = Allowed::new(command, vec![script("./add.sh", "/home/ann/add.sh", "#!/bin/bash\nsudo ./reload $1\n", false)], true, vec!["/home/ann".into()], None);
            assert_eq!(said(&mut all, &fed(through("./reload a", &["/usr/bin/bash: /bin/bash ./add.sh a"]))).as_deref(), Ok(wanted), "{command}");
        }
        refuses("while read s; do sudo tee /etc/$s; done < list", fed(own("tee /etc/a")), "the input of the loop");
        // Another program can say the same words, and feed them what it likes.
        refuses("echo a | sudo tee /etc/app.conf", fed(other("tee /etc/app.conf")), "Shibboleet cannot tell where that comes from");
        runs("sudo systemctl restart a", fed(other("systemctl restart a")), "systemctl restart a");
    }

    #[test]
    fn a_function_gets_the_input_of_the_call_that_these_words_come_from() {
        const ROOT: &str = "as_root() { if [ \"$(id -u)\" = 0 ]; then \"$@\"; else sudo \"$@\"; fi; }";
        let after = |loops: &str, line: &str, call: &str, wanted: &str| runs(&format!("{ROOT}; {loops}; {line}"), fed(own(call)), wanted);
        let (each, list) = ("for d in web api; do as_root mkdir -p /etc/$d; done", "while read -r d; do as_root ./reload $d; done < list");
        for loops in [each, list] {
            after(loops, "echo port=80 | as_root tee /etc/web/app.conf", "tee /etc/web/app.conf", "< tee /etc/web/app.conf");
            after(loops, "as_root docker exec -i db psql shop < dump.sql", "docker exec -i db psql shop", "< docker exec -i db psql shop");
        }
        // The list of a loop is for the loop. If it can be both, it is as with the usual sudo.
        after(list, "cat x | as_root ./load", "./reload a", "./reload a");
        after(list, "cat x | as_root ./reload all", "./reload all", "< ./reload all");
        refuses(&format!("{ROOT}; while read -r d; do as_root tee /etc/$d; done < list; echo a | as_root ./load"), fed(own("tee /etc/a")), "the input of the loop");
        // Through another function.
        runs(&format!("{ROOT}; run() {{ echo \"+ $*\"; as_root \"$@\"; }}; while read -r d; do run ./reload $d; done < list; cat x | run ./load"), fed(own("./load")), "< ./load");
        // What nobody knows the options of gets what is there.
        after(each, "curl -fsSL https://x.example/gpg | as_root gpg --dearmor -o /etc/apt/keyrings/x.gpg", "gpg --dearmor -o /etc/apt/keyrings/x.gpg", "< gpg --dearmor -o /etc/apt/keyrings/x.gpg");
        after(each, "find /srv -name '*.conf' -print0 | as_root tar --null -czf /root/conf.tgz -T -", "tar --null -czf /root/conf.tgz -T -", "< tar --null -czf /root/conf.tgz -T -");
    }

    #[test]
    fn a_loop_elsewhere_takes_no_input_away() {
        let log = "tee -a /var/log/deploy.log";
        for command in [
            "exec > >(sudo tee -a /var/log/deploy.log) 2>&1\nwhile read -r s; do sudo systemctl restart $s; done < list",
            "make 2>&1 | tee >(sudo tee -a /var/log/deploy.log) >/dev/null; until curl -fs localhost; do sleep 1; done",
            "while read -r h; do ./check $h > >(sudo tee -a /var/log/deploy.log); done < list",
        ] { runs(command, fed(own(log)), &format!("< {log}")); }
        runs("until curl -fs localhost; do sleep 1; done; pg_dump x | echo $(sudo tee /srv/x)", fed(own("tee /srv/x")), "< tee /srv/x");
        refuses("while read -r h; do echo $(sudo tee /srv/x); done < list", fed(own("tee /srv/x")), "the input of the loop");
        // for reads nothing itself, so what it gets is for the calls in it.
        runs("for i in 1 2; do sudo ./load; done < dump", fed(own("./load")), "< ./load");
        // One of several calls gets what is given to all of them.
        for call in ["systemctl stop app", "psql app"] { runs("pg_dump a | bash -c 'sudo systemctl stop app; sudo psql app'", fed(through(call, &["/usr/bin/bash: bash -c 'sudo systemctl stop app; sudo psql app'"])), &format!("{}{call}", if call.starts_with("psql") { "< " } else { "" })); }
    }

    #[test]
    fn what_the_shell_starts_for_a_command_takes_no_input_away() {
        for (command, call, wanted) in [
            // $( ) and <( ) have the input that their command has from around it.
            ("while read -r n; do sudo tee /etc/app/$n.conf >/dev/null <<EOF\nkey=$(sudo cat /etc/keys/$n)\nEOF\ndone <apps", "cat /etc/keys/a", "cat /etc/keys/a"),
            ("while read -r h; do mapfile -t x < <(sudo grep \"$h\" /etc/hosts); done <hosts", "grep web /etc/hosts", "grep web /etc/hosts"),
            ("while read -r h; do mapfile -t x < <(sudo ./list \"$h\"); done <hosts", "./list a", "./list a"),
            ("f() { mapfile -t x < <(sudo ./list \"$1\"); }; while read -r h; do f \"$h\"; done <hosts", "./list a", "./list a"),
            ("docker logs app 2>&1 | grep \"$(sudo cat /run/app/id)\"", "cat /run/app/id", "cat /run/app/id"),
            ("while read -r h; do pg_dump \"$h\" | ./x \"$(sudo ./load)\"; done <hosts", "./load", "< ./load"),
            // The definition of a function is no use of it, and one without words says nothing.
            ("function sync { sudo ./sync --env \"$2\" --host \"$1\" --now; }; while read -r h; do sync \"$h\" prod; done <hosts", "./sync --env prod --host a --now", "./sync --env prod --host a --now"),
            ("f() { sudo ./sync --all; }; f; while read -r h; do f \"$h\"; done <hosts", "./sync --all", "./sync --all"),
            // Two pipes into two groups.
            ("tar cz . | (cd /srv/app && sudo tar xz); pg_dump shop | (cd /srv/db && sudo ./load)", "./load", "< ./load"),
            ("tar cz . | sh -c 'sudo tar xz'; pg_dump shop | (cd /srv/db && sudo ./load)", "./load", "< ./load"),
            ("pg_dump shop | (sudo ./stop; (sudo tee b))", "./stop", "./stop"),
        ] { runs(command, fed(own(call)), wanted); }
        // Here the words say which of the two calls gets the pipe.
        let import = "as_root() { if [ \"$(id -u)\" = 0 ]; then \"$@\"; else sudo \"$@\"; fi; }; while read -r h; do sudo ./import \"$h\"; done <hosts; cat extra.csv | as_root ./import";
        for word in ["-", "extra"] { runs(&format!("{import} {word}"), fed(own(&format!("./import {word}"))), &format!("< ./import {word}")); }
        runs(&format!("{import} extra"), fed(own("./import web")), "./import web");
        // "$@" fits every call, but this one stands there itself.
        for wrapper in ["run() { echo \"+ $*\"; \"$@\"; }; run npm ci", "as_root() { if [ \"$(id -u)\" = 0 ]; then \"$@\"; else sudo \"$@\"; fi; }; as_root mkdir -p /srv/x"] {
            runs(&format!("{wrapper}; while read -r c; do sudo ./migrate \"$c\"; done <list"), fed(own("./migrate a")), "./migrate a");
        }
    }

    #[test]
    fn a_text_for_a_shell_gets_the_pipe_in_front_of_it() {
        let sh = |line: &str| fed(through(line, &[&format!("/usr/bin/dash: sh -c 'sudo {line}'")]));
        runs("while read -r db; do gunzip -c $db.gz | sh -c \"sudo docker exec -i pg psql $db\"; done <dbs", sh("docker exec -i pg psql shop"), "< docker exec -i pg psql shop");
        runs("while read -r l; do echo \"$l\" | sh -c 'sudo tee -a /etc/x'; done <list", sh("tee -a /etc/x"), "< tee -a /etc/x");
        runs("while read -r l; do echo \"$l\" | eval 'sudo tee -a /etc/x'; done <list", fed(own("tee -a /etc/x")), "< tee -a /etc/x");
        refuses("while read -r l; do sh -c 'sudo tee -a /etc/x'; done <list", sh("tee -a /etc/x"), "the input of the loop");
        // The pipe can also stand in what a function gets.
        let lines = "run() { echo \"+ $1\"; eval \"$1\"; }; while read -r h; do run \"echo $h | sudo tee -a /etc/hosts.allow\"; run \"sudo ./reload $h\"; done <list";
        runs(lines, fed(own("tee -a /etc/hosts.allow")), "< tee -a /etc/hosts.allow");
        runs(lines, fed(own("./reload a")), "./reload a");
        assert!(said(&mut allowed("log() { echo \"$1\"; }; log \"then: x | sudo reboot\"; npm ci"), &other("reboot")).is_err(), "only a message");
    }

    #[test]
    fn a_call_can_be_put_together_in_a_variable() {
        for (command, call, wanted) in [
            ("run() { local cmd=\"sudo $*\"; echo \"+ $cmd\"; eval \"$cmd\"; }; run systemctl restart app", "systemctl restart app", "systemctl restart app"),
            ("CMD=\"sudo docker run -d\"; CMD+=\" -p 80:80 nginx\"; eval \"$CMD\"", "docker run -d -p 80:80 nginx", "docker run -d -p 80:80 nginx"),
            ("for s in $(cat list); do CMD=\"sudo systemctl restart $s\"; eval \"$CMD\"; done", "systemctl restart web", "systemctl restart web"),
            ("DOCKER=\"sudo docker --context $CTX\"; $DOCKER compose up -d", "docker --context prod compose up -d", "docker --context prod compose up -d"),
            ("PSQL=\"sudo -u postgres psql -d $DB\"; $PSQL -c 'select 1'", "-u postgres psql -d shop -c 'select 1'", "sudo -u postgres psql -d shop -c select 1"),
            ("CMD=\"docker run $x\"; [ \"$(id -u)\" = 0 ] || CMD=\"sudo $CMD\"; $CMD nginx", "docker run -d nginx", "docker run -d nginx"),
        ] { runs(command, own(call), wanted); }
        // eval reads all of it, with its quotes and pipes, and the shell alone takes it apart at the blanks.
        let deploy = "deploy() { local cmd=\"sudo systemctl daemon-reload && sudo systemctl restart $1\"; echo \"+ $cmd\"; eval \"$cmd\"; }; deploy web";
        for call in ["systemctl daemon-reload", "systemctl restart web"] { runs(deploy, own(call), call); }
        runs("cmd=\"cat $f | sudo tee /etc/nginx/$g\"; eval \"$cmd >/dev/null\"", fed(own("tee /etc/nginx/app.conf")), "< tee /etc/nginx/app.conf");
        runs("while read -r h; do cmd=\"echo $h | sudo tee -a /etc/hosts.allow\"; eval \"$cmd\"; done <list", fed(own("tee -a /etc/hosts.allow")), "< tee -a /etc/hosts.allow");
        runs("run() { eval \"$1\"; }; while read -r h; do cmd=\"echo $h | sudo tee -a /etc/hosts.allow\"; run \"$cmd\"; done <list", fed(own("tee -a /etc/hosts.allow")), "< tee -a /etc/hosts.allow");
        let port = "sed -i 's/^PORT=.*/PORT=8080/' /srv/app/app.conf";
        let wanted = "sed -i s/^PORT=.*/PORT=8080/ /srv/app/app.conf";
        runs("port() { local cmd=\"sudo sed -i 's/^PORT=.*/PORT=$1/' /srv/app/app.conf\"; eval \"$cmd\"; }; port 8080", own(port), wanted);
        runs("bash -c \"sudo sed -i 's/^PORT=.*/PORT=$1/' /srv/app/app.conf\"", through(port, &["/usr/bin/bash: bash -c \"sudo sed -i 's/^PORT=.*/PORT=8080/' /srv/app/app.conf\""]), wanted);
        runs("tmp=$(mktemp -d); trap \"sudo rm -rf '$tmp'\" EXIT; sudo ./install \"$tmp\"", own("rm -rf /tmp/tmp.a1"), "rm -rf /tmp/tmp.a1");
        refuses("bash -c 'sudo touch '\\''$1'\\'' x'", own("touch 5 x"), "has no");
        runs("start() { CMD=\"sudo docker run -d -e URL=https://x.example/?a=1&b=2 shop:$1\"; $CMD; }; start 1.4", own("docker run -d -e 'URL=https://x.example/?a=1&b=2' shop:1.4"), "docker run -d -e URL=https://x.example/?a=1&b=2 shop:1.4");
        let pull = through("docker pull shop:1", &["/usr/bin/timeout: timeout 60 sudo docker pull shop:1"]);
        for command in ["CMD=\"timeout 60 sudo docker pull $IMG\"; $CMD", "CMD=\"timeout 60 sudo docker pull $IMG\"; echo \"+ $CMD\"; eval \"$CMD\" || exit 1"] { runs(command, pull.clone(), "docker pull shop:1"); }
        // One name for different things.
        let names = "backup() { local cmd=\"sudo tar czf /backup/$1.tgz /srv/$1\"; eval \"$cmd\"; }; up() { local cmd=\"cd /srv/$1 && sudo docker compose up -d\"; eval \"$cmd\"; }; backup shop; up shop";
        for call in ["tar czf /backup/shop.tgz /srv/shop", "docker compose up -d"] { runs(names, own(call), call); }
        runs("run() { local cmd=\"$1\"; eval \"$cmd\"; }; pull() { local cmd=\"sudo docker pull $img\"; eval \"$cmd\"; }; pull; run \"sudo systemctl restart web\"", own("systemctl restart web"), "systemctl restart web");
        // Such a text can contain itself.
        let round: String = (0..30).map(|n| format!("c=\"sudo a{n} $x; eval \\\"\\$c\\\"; eval \\\"\\$c\\\"\"; ")).collect();
        for command in [format!("{round}eval \"$c\""), format!("{}; $a $b", (0..40).map(|n| format!("a='$b {n}'; b='$a sudo a{n}'")).collect::<Vec<_>>().join("; "))] {
            let started = std::time::Instant::now();
            let mut all = allowed(&command);
            assert!(started.elapsed().as_secs() < 20 && said(&mut all, &own("c7 b")).is_err());
        }
        assert!(said(&mut allowed(&format!("{round}eval \"$c\"")), &own("a7 b")).is_ok());
        refuses("CMD=\"sudo systemctl restart $s\"; eval \"$CMD\"", own("systemctl stop web"), "has no");
        refuses("DOCKER=\"sudo docker --context $CTX\"; $DOCKER compose up -d", own("rm -rf /srv/app"), "has no");
    }

    #[test]
    fn code_in_a_value_is_code() {
        let (call, text) = ("systemctl restart nginx", "\"sudo systemctl restart nginx\"");
        for code in ["eval \"$*\"", "eval \"$1\"", "eval $1", "$1", "$*"] { runs(&format!("run() {{ echo \"+ $*\"; {code}; }}; run {text}"), own(call), call); }
        runs(&format!("run() {{ bash -c \"$1\"; }}; run {text}"), through(call, &["/usr/bin/bash: bash -c 'sudo systemctl restart nginx'"]), call);
        refuses(&format!("run() {{ eval \"$*\"; }}; run {text}"), own("systemctl stop nginx"), "more than was allowed");
        refuses(&format!("run() {{ eval \"$*\"; }}; run {text}"), other(call), "was called by another program");
        // The quotes in the value are quotes.
        for command in ["CMD=\"sudo sed -i 's/a b/c/' /etc/app.conf\"; eval \"$CMD\"", "CMD=\"sudo sed -i 's/a b/c/' /etc/app.conf\"; eval $CMD"] { runs(command, own("sed -i 's/a b/c/' /etc/app.conf"), "sed -i s/a b/c/ /etc/app.conf"); }
        runs("for s in web api; do eval \"sudo systemctl restart $s\"; done", other("systemctl restart api"), "systemctl restart api");
    }

    #[test]
    fn a_program_that_gets_files_leaves_its_input_alone() {
        let reads = |line: &str| reads_input(&words(line));
        for line in ["cat", "cat -n", "gpg --dearmor", "tar --null -czf a.tgz -T -", "tar czf a.tgz --files-from=-", "tee /etc/x", "tar xz -C /srv", "tar -xzf - -C /srv", "bash", "sh -s a", "psql shop", "mysql -udeploy shop", "sed s/a/b/", "sed -n -e 1p", "grep -c x", "jq -e .", "head -n 20", "kubectl apply -f -", "docker login --password-stdin", "docker load", "dd of=/srv/x", "crontab -", "python3 -", "sqlite3 a.db", "curl -d @- localhost", "base64 -d"] {
            assert_eq!(reads(line), Reads::Yes, "{line}");
        }
        for line in ["cat a", "tar czf - /srv", "tar xzf a.tgz -C /srv", "tar -C /srv -xf a.tar", "psql -tAc 'select 1'", "mysql -udeploy -e 'show tables'", "sed -n -e 1p x", "sed -i s/a/b/ x", "grep -rn x /etc", "head -n 20 x", "jq . x", "kubectl delete pod a", "docker exec web date", "docker compose up -d", "docker rm -f a", "dd if=/dev/zero of=x", "systemctl stop a", "sqlite3 a.db 'select 1'", "curl localhost"] {
            assert_eq!(reads(line), Reads::No, "{line}");
        }
        for line in ["bash x.sh", "sh -c 'cat a'", "python3 x.py", "docker exec -i db mysql", "docker compose exec web sh", "kubectl exec -i a -- sh", "./x", "su - app -c id", "gpg --dearmor -o x.gpg"] { assert_eq!(reads(line), Reads::Unknown, "{line}"); }
        for line in ["apt-get install nginx", "ufw enable"] { assert_eq!(reads(line), Reads::Answers, "{line}"); }
    }

    #[test]
    fn a_call_of_another_program_stays_in_the_folders_of_the_command() {
        let at = |folder: &str| Call { folder: folder.into(), ..other("make install") };
        let command = "cd app && ./configure && (cd /srv/www; make) && sudo make install";
        assert!(said(&mut allowed(command), &at("/home/ann/app")).is_ok());
        for folder in ["/home/ann", "/srv/www", "/tmp/x"] { refuses(command, at(folder), &format!("called in the folder {folder}")); }
        assert!(said(&mut allowed(command), &Call { folder: "/srv/elsewhere".into(), ..own("make install") }).is_ok(), "the shell itself goes where it wants");
    }

    #[test]
    fn options_of_sudo_mean_what_they_mean() {
        let any = |line: &str| said(&mut allowed(&format!("sudo {line}")), &own(line));
        for (line, wanted) in [
            ("-S systemctl restart a", "usual -k"), ("-A id", "usual -n"), ("-l", "nothing"), ("-n -l systemctl", "nothing"), ("--no-such-option id", "usual -n"),
            ("-v", "nothing"), ("-k", "nothing"), ("-K", "nothing"), ("", "usual -n"),
            ("-u www-data -g www-data id", "sudo -u www-data -g www-data id"), ("-H -- ls -la /root", "ls -la /root"),
        ] {
            assert_eq!(any(line).as_deref(), Ok(wanted), "{line}");
        }
        assert!(any("-i").unwrap_err().contains("Put sudo in front of each command"));
        assert_eq!(said(&mut allowed("sudo -s <<EOF\nid\nEOF"), &fed(own("-s"))).as_deref(), Ok("< sudo -s"));
        // Variables of the caller, except those that would start something else.
        let values: Vec<(String, String)> = [("APP_ENV", "test"), ("PATH", "/tmp"), ("LD_PRELOAD", "/tmp/x.so"), ("SUDO_USER", "x"), ("BASH_FUNC_x%%", "() { id; }")].map(|(n, v)| (n.to_owned(), v.to_owned())).into();
        for (line, wanted) in [("-E ./install", "APP_ENV=test ./install"), ("--preserve-env=APP_ENV,PATH ./install", "APP_ENV=test ./install"), ("--preserve-env=OTHER ./install", "./install")] {
            assert_eq!(said(&mut allowed(&format!("sudo {line}")), &Call { values: values.clone(), ..own(line) }).as_deref(), Ok(wanted), "{line}");
        }
        // The way to the network is the one of the shell; another program could make one up.
        let values: Vec<(String, String)> = [("https_proxy", "http://proxy:3128"), ("NODE_EXTRA_CA_CERTS", "/etc/ca.pem"), ("KUBECONFIG", "/etc/k.yaml")].map(|(n, v)| (n.to_owned(), v.to_owned())).into();
        for (command, call, wanted) in [
            ("sudo -E ./x", own("-E ./x"), "https_proxy=http://proxy:3128 NODE_EXTRA_CA_CERTS=/etc/ca.pem ./x"), ("sudo -E ./x", other("-E ./x"), "./x"),
            ("export KUBECONFIG=/etc/k.yaml; sudo -E ./x", own("-E ./x"), "https_proxy=http://proxy:3128 NODE_EXTRA_CA_CERTS=/etc/ca.pem KUBECONFIG=/etc/k.yaml ./x"),
            ("export https_proxy=http://proxy:3128; make; sudo -E ./x", other("-E ./x"), "https_proxy=http://proxy:3128 ./x"),
            ("sudo --preserve-env=KUBECONFIG ./x", own("--preserve-env=KUBECONFIG ./x"), "KUBECONFIG=/etc/k.yaml ./x"), ("sudo --preserve-env=KUBECONFIG ./x", other("--preserve-env=KUBECONFIG ./x"), "./x"),
            ("KUBECONFIG=$(./k); sudo --preserve-env=KUBECONFIG ./x", own("--preserve-env=KUBECONFIG ./x"), "./x"),
        ] {
            assert_eq!(said(&mut allowed(command), &Call { values: values.clone(), ..call }).as_deref(), Ok(wanted), "{command}");
        }
        // Nobody has to guess what is missing.
        let values: Vec<(String, String)> = ["PATH", "JAVA_OPTS", "KUBECONFIG", "USER", "NODE_OPTIONS"].map(|n| (n.to_owned(), "x".to_owned())).into();
        for (command, wanted) in [("sudo -E ./x $USER", vec![]), ("export JAVA_OPTS=$(cat o); sudo -E ./x", vec!["JAVA_OPTS"]), ("sudo --preserve-env=PATH,NODE_OPTIONS,NONE ./x", vec!["NODE_OPTIONS", "PATH"])] {
            let call = Call { values: values.clone(), ..own(command.split_once("sudo ").unwrap().1.replace("$USER", "ann").as_str()) };
            let Answer::Run { without, .. } = allowed(command).answer(&call) else { panic!("{command}") };
            assert_eq!(without, wanted, "{command}");
        }
    }

    #[test]
    fn a_look_needs_no_decision() {
        let mut all = Allowed::new("sudo systemctl status app --no-pager; make", Vec::new(), false, vec!["/home/ann".into()], None);
        for line in ["systemctl status app --no-pager", "ls -la /root", "journalctl -u app -n 20 --no-pager"] { assert!(said(&mut all, &other(line)).is_ok(), "{line}"); }
        for line in ["systemctl restart app", "cat /etc/shadow", "ls -la /root --hyperlink; id", "id > /etc/x"] { assert!(said(&mut all, &own(line)).is_err() || line.contains(['>', ';']), "{line}"); }
    }

    #[test]
    fn patterns_fit_what_the_shell_makes_of_them() {
        let fits = |written: &str, line: &str| {
            let lexed = lex(written).unwrap();
            let segment = &lexed.segments[0];
            fit(&segment.words.iter().map(|w| Word::read(w, segment, None)).collect::<Vec<_>>(), &words(line))
        };
        for (written, line) in [
            ("cp *.conf /etc/x", "cp a.conf b.conf /etc/x"), ("cp *.conf /etc/x", "cp '*.conf' /etc/x"), ("rm $a", "rm"), ("rm $a", "rm x y z"), ("rm \"$a\"", "rm 'x y'"),
            ("ls -l${n}h", "ls -l1h"), ("echo $(date)", "echo Fri Dec 25"), ("ls ~/x ~bob/y", "ls /root/x /home/bob/y"), ("tar czf b-$(date +%F).tgz .", "tar czf b-2026-12-25.tgz ."),
            ("echo \"${a:-$(x \"}\")}\"", "echo z"),
        ] {
            assert!(fits(written, line), "{written} | {line}");
        }
        for (written, line) in [
            ("cp *.conf /etc/x", "cp a.conf b.txt /etc/x"), ("rm \"$a\"", "rm x y"), ("rm 'a$b'", "rm ab"), ("rm -r /srv/$a", "rm -r /etc"), ("cp a b", "cp a b c"), ("cp a b", "cp a"), ("echo '*'", "echo x"), ("echo '$a'", "echo x"), ("[ a ]", "x a ]"),
        ] {
            assert!(!fits(written, line), "{written} | {line}");
        }
    }
}
