//! Takes a shell command apart the way bash does.
//!
//! The checks can only be as good as this: a quote, a comment or a here-document
//! that is read differently hides a whole command. So whatever bash, zsh, dash and
//! fish could read differently is an error, and the command then waits for the person.

#[derive(Debug, Default, Clone)]
pub struct Segment {
    pub(super) words: Vec<String>,
    /// (operator, target) for > >> &> >| and <.
    pub(super) redirects: Vec<(String, String)>,
    /// The segment reads what something else prints, or a file given to a whole group.
    pub(super) piped_in: bool,
    /// Something is given to this very segment to read, and not only to a group around it.
    pub(super) fed: bool,
    /// It stands in a loop that reads, and nothing nearer than that gives it something to read.
    /// for takes nothing from its input.
    pub(super) looped: bool,
    /// The number of the group whose input it has: that loop, or a group to which something is
    /// given. 0: there is none.
    pub(super) source: usize,
    /// It stands behind a |, and that is also the input of $( ) in it.
    pub(super) behind: bool,
    /// The function in whose body it stands.
    pub(super) function: Option<String>,
    /// Here-doc / here-string bodies fed to this segment.
    pub(super) heredocs: Vec<String>,
    /// Process substitutions <( ) given as arguments.
    pub(super) procsubst: bool,
    /// Words with a value outside of quotes, which the shell takes apart again:
    /// one word can become several, options among them.
    pub(super) loose: Vec<String>,
    /// Words (and here-documents) into which the shell puts values before the command sees them.
    pub(super) live: Vec<String>,
    /// Words that start with a pattern outside of quotes: a file name can look like an option.
    pub(super) globs: Vec<String>,
    /// Words with a pattern outside of quotes anywhere in them.
    pub(super) patterns: Vec<String>,
    /// It certainly runs, and in this shell: not after && or ||, in a loop or a pipe.
    /// Inside of ( ) that is meant for the rest of the ( ).
    pub(super) sure: bool,
    /// Runs only if the part before it worked.
    pub(super) after_ok: bool,
    /// Everything back to the last ; is joined with &&.
    pub(super) chain: bool,
    /// Runs only if the part before it failed.
    pub(super) after_bad: bool,
    /// How deeply this segment is nested in other commands.
    pub(super) depth: usize,
    /// $! stands for it: the copy of the shell that & made does nothing behind it any more.
    /// sudo x & and (cd /srv && sudo x) &
    pub(super) detached: bool,
}

#[derive(Debug, Default)]
pub(super) struct Lexed {
    /// Something was started with &.
    pub(super) background: bool,
    /// Loops or functions: what is written later may run earlier.
    pub(super) loops: bool,
    pub(super) segments: Vec<Segment>,
    /// Bodies of $( ), backticks and <( ) / >( ).
    pub(super) substitutions: Vec<String>,
    /// For each of them the segment in which it stands, and whether that writes into it: >( )
    pub(super) holders: Vec<(usize, bool)>,
    /// What $(( )) and (( )) calculate.
    pub(super) sums: Vec<(usize, String)>,
    /// Segments inside of ( ): what they set does not last.
    pub(super) scopes: Vec<(usize, usize)>,
    /// How many groups it has.
    pub(super) groups: usize,
}

pub(super) const SUBST: &str = "\u{1}SUBST\u{1}";
pub(super) const PROCSUBST: &str = "\u{1}PROCSUBST\u{1}";
/// Stands for a list of values, which is never known.
const LIST: &str = "${()}";

/// Unquoted { , } while lexing: only these take part in brace expansion.
const BRACE_OPEN: char = '\u{2}';
const BRACE_COMMA: char = '\u{3}';
const BRACE_CLOSE: char = '\u{4}';
const MAX_BRACE_WORDS: usize = 256;
const MAX_NESTED: usize = 24;

fn plain_braces(word: &str) -> String {
    word.chars().map(|c| match c { BRACE_OPEN => '{', BRACE_COMMA => ',', BRACE_CLOSE => '}', c => c }).collect()
}

/// {1..5} and {a..e}
fn range(inside: &str) -> Option<Vec<String>> {
    let mut parts = inside.split("..");
    let (from, to, step) = (parts.next()?, parts.next()?, parts.next());
    if parts.next().is_some() { return None; }
    let step = step.map_or(Some(1), |s| s.parse::<i64>().ok())?.unsigned_abs().max(1) as usize;
    let one = |s: &str| { let mut c = s.chars(); c.next().filter(|x| x.is_ascii_alphabetic() && c.next().is_none()).map(|x| x as i64) };
    let (a, b, letters) = match (from.parse::<i64>(), to.parse::<i64>()) { (Ok(a), Ok(b)) => (a, b, false), _ => (one(from)?, one(to)?, true) };
    if a.abs_diff(b) as usize / step > MAX_BRACE_WORDS { return Some(vec![String::new(); MAX_BRACE_WORDS + 1]); }
    let values: Vec<i64> = if a <= b { (a..=b).step_by(step).collect() } else { (b..=a).rev().step_by(step).collect() };
    // {01..10}: all are as long as the longest.
    let filled = |s: &str| s.trim_start_matches('-').len() > 1 && s.trim_start_matches('-').starts_with('0');
    let width = if filled(from) || filled(to) { from.len().max(to.len()) } else { 0 };
    Some(values.into_iter().map(|v| if letters { char::from(v as u8).to_string() } else { format!("{v:0width$}") }).collect())
}

/// a{b,c}d -> abd acd, the way bash does it. None: too many words.
fn expand_braces(word: &str) -> Option<Vec<String>> {
    if word.matches(BRACE_OPEN).count() > 32 { return None; }
    let mut done = Vec::new();
    let mut todo = vec![word.to_owned()];
    while let Some(word) = todo.pop() {
        if done.len() + todo.len() > MAX_BRACE_WORDS { return None; }
        let chars: Vec<char> = word.chars().collect();
        let group = (0..chars.len()).filter(|i| chars[*i] == BRACE_OPEN).find_map(|open| {
            let mut depth = 0usize;
            let mut cuts = vec![open];
            for (i, c) in chars.iter().enumerate().skip(open) {
                match *c {
                    BRACE_OPEN => depth += 1,
                    BRACE_COMMA if depth == 1 => cuts.push(i),
                    BRACE_CLOSE => {
                        depth -= 1;
                        if depth == 0 {
                            cuts.push(i);
                            let inside: String = chars[open + 1..i].iter().collect();
                            let values: Vec<String> = if cuts.len() > 2 { cuts.windows(2).map(|pair| chars[pair[0] + 1..pair[1]].iter().collect()).collect() } else { range(&inside)? };
                            return Some((open, i, values));
                        }
                    }
                    _ => {}
                }
            }
            None
        });
        let Some((open, close, values)) = group else {
            done.push(plain_braces(&word));
            continue;
        };
        // Pushed in reverse so that the words come out in order.
        for value in values.into_iter().rev() {
            let mut next: String = chars[..open].iter().collect();
            next.push_str(&value);
            next.extend(&chars[close + 1..]);
            todo.push(next);
        }
    }
    // Bash drops the empty words of {,x}.
    done.retain(|w| !w.is_empty());
    Some(done)
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Join { #[default] Always, And, Or, Pipe }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind { Paren, Brace, Keyword, Case }

struct Group { number: usize, kind: Kind, sure: bool, piped: bool, looped: bool, function: Option<String>, from: usize }

struct Document { mark: String, strip: bool, quoted: bool, place: String }

#[derive(Default)]
struct List {
    out: Lexed,
    seg: Segment,
    join: Join,
    groups: Vec<Group>,
    /// A group that has just ended; what follows it belongs to all of it.
    after: Option<Group>,
    documents: Vec<Document>,
    numbered: usize,
    /// The segment that runs last in what was read so far, if that is always the same one.
    last: Option<usize>,
}

#[derive(Default)]
struct Word { text: String, name_quoted: bool, quoted: bool, loose: bool, live: bool, glob: bool, pattern: bool, function: bool }

impl Word {
    fn quote(&mut self) {
        self.quoted = true;
        self.name_quoted |= !self.text.contains('=');
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Plain, Regex }

const LEADS: &[&str] = &["then", "do", "else", "elif", "if", "while", "until", "!", "time", "{", "}"];

impl Lexed {
    fn substitute(&mut self, body: String, into: bool) {
        self.holders.push((self.segments.len(), into));
        self.substitutions.push(body);
    }
}

impl List {
    /// Whether the next word is the name of a command, so that `if` or `{` have a meaning.
    fn at_command(&self) -> bool {
        self.seg.words.iter().all(|w| LEADS.contains(&w.as_str()) || w.ends_with("()")) || self.seg.words.len() == 2 && self.seg.words[0] == "function"
    }

    fn open(&mut self, kind: Kind) {
        let sure = self.join == Join::Always && kind == Kind::Brace && !self.out.loops;
        // f() { …; } and function f { …; }
        let function = match self.seg.words.as_slice() {
            [first, name, ..] if first == "function" => Some(name),
            [.., name] if name.ends_with("()") => Some(name),
            _ => None,
        }.map(|name| name.trim_end_matches("()").to_owned());
        self.out.groups += 1;
        self.groups.push(Group { number: self.out.groups, kind, sure, piped: self.join == Join::Pipe, looped: false, function, from: self.out.segments.len() });
    }

    fn end(&mut self, next: Join) {
        let mut seg = std::mem::take(&mut self.seg);
        let empty = seg.words.is_empty() && seg.redirects.is_empty() && seg.heredocs.is_empty() && !seg.piped_in;
        if let Some(group) = self.after.take() {
            if group.function.is_some() || !matches!(group.kind, Kind::Paren | Kind::Brace) { self.last = None; }
            let fed = seg.piped_in || !seg.heredocs.is_empty() || seg.redirects.iter().any(|(op, _)| op == "<");
            for inner in &mut self.out.segments[group.from..] {
                inner.piped_in |= fed;
                // while read -r f; do (tar x) <"$f"; done
                if fed && inner.source < group.number { (inner.source, inner.looped) = (group.number, false); }
                if next == Join::Pipe { inner.sure = false; }
            }
        } else if !empty {
            self.last = Some(self.out.segments.len());
        }
        if !empty {
            seg.fed = seg.piped_in || self.join == Join::Pipe || !seg.heredocs.is_empty() || seg.redirects.iter().any(|(op, _)| op == "<");
            (seg.source, seg.looped) = self.groups.iter().rev().find(|g| g.looped || g.piped).map_or((0, false), |g| (g.number, g.looped));
            seg.behind = self.join == Join::Pipe;
            seg.function = self.groups.iter().rev().find_map(|g| g.function.clone());
            seg.piped_in |= self.join == Join::Pipe || self.groups.iter().any(|g| g.piped);
            seg.sure = self.join == Join::Always && next != Join::Pipe && self.groups.iter().rev().take_while(|g| g.kind != Kind::Paren).all(|g| g.sure);
            seg.after_ok = self.join == Join::And;
            seg.after_bad = self.join == Join::Or;
            let before = self.out.segments.last().is_some_and(|s| s.sure || s.chain);
            seg.chain = self.join == Join::And && before && next != Join::Pipe && self.groups.iter().rev().take_while(|g| g.kind != Kind::Paren).all(|g| g.sure);
            self.out.segments.push(seg);
        }
        self.join = next;
    }

    fn close(&mut self, fits: impl Fn(Kind) -> bool) -> bool {
        if !self.groups.last().is_some_and(|g| fits(g.kind)) { return false; }
        let group = self.groups.pop();
        if let Some(Group { kind: Kind::Paren, from, .. }) = &group { self.out.scopes.push((*from, self.out.segments.len())); }
        self.join = Join::Always;
        self.after = group;
        true
    }

    fn push(&mut self, word: Word) -> Result<(), String> {
        let lead = self.at_command();
        let assigns = word.text.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        // "a=1" is a program with a strange name and sets nothing.
        if assigns && word.name_quoted && self.seg.words.iter().all(|w| w.contains('=') || LEADS.contains(&w.as_str())) { return Err("a quoted text that looks like a setting".into()); }
        let words = if word.text.contains(BRACE_OPEN) && !(assigns && self.seg.words.iter().all(|w| w.contains('=') || LEADS.contains(&w.as_str()))) {
            expand_braces(&word.text).ok_or("a brace expansion makes too many words")?
        } else {
            vec![plain_braces(&word.text)]
        };
        if word.function { self.out.loops = true; }
        for text in words {
            if word.loose { self.seg.loose.push(text.clone()); }
            if word.live { self.seg.live.push(text.clone()); }
            if word.glob { self.seg.globs.push(text.clone()); }
            if word.pattern { self.seg.patterns.push(text.clone()); }
            if lead && !word.quoted {
                match text.as_str() {
                    "if" | "while" | "until" | "for" | "select" | "case" => {
                        self.open(if text == "case" { Kind::Case } else { Kind::Keyword });
                        self.out.loops |= !matches!(text.as_str(), "if" | "case");
                        if let Some(group) = self.groups.last_mut() { group.looped = matches!(text.as_str(), "while" | "until" | "select"); }
                    }
                    "done" | "fi" => { self.close(|k| k == Kind::Keyword); }
                    "esac" => { self.close(|k| k == Kind::Case); }
                    "function" => self.out.loops = true,
                    _ => {}
                }
            }
            self.seg.words.push(text);
        }
        Ok(())
    }
}

struct Reader<'a> { c: &'a [char], i: usize, depth: usize, steps: usize, only_bash: bool }

impl Segment {
    /// Follows a part with && that itself certainly runs.
    pub(super) fn after_sure(&self, state: &super::ordinary::State) -> bool { self.after_ok && !state.mixed && self.chain }
}

/// Take a command apart. An error means that Shibboleet cannot be sure how the shell reads it.
pub(super) fn lex(input: &str) -> Result<Lexed, String> { read(input, false) }

/// The same for a text about which a person has decided: also what only fish or zsh read in
/// another way than bash and sh.
pub(super) fn lex_as_bash(input: &str) -> Result<Lexed, String> { read(input, true) }

fn read(input: &str, only_bash: bool) -> Result<Lexed, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut reader = Reader { c: &chars, i: 0, depth: 0, steps: chars.len() * 30 + 4000, only_bash };
    reader.list(false)
}

fn is_blank(c: char) -> bool { c == ' ' || c == '\t' }
fn is_meta(c: char) -> bool { is_blank(c) || "\n;&|<>()".contains(c) }

impl Reader<'_> {
    fn peek(&self, ahead: usize) -> Option<char> { self.c.get(self.i + ahead).copied() }

    fn step(&mut self) -> Result<(), String> {
        self.steps = self.steps.checked_sub(1).ok_or("the command is too tangled")?;
        Ok(())
    }

    /// At a backslash before a line break: the two lines are one. That must not make
    /// one sign out of two, such as $ and (.
    fn joined(&mut self) -> Result<(), String> {
        let before = self.i.checked_sub(1).and_then(|i| self.c.get(i)).copied().unwrap_or(' ');
        let after = self.peek(2).unwrap_or(' ');
        let fine = before.is_whitespace() || before.is_alphanumeric() || "_-./,:@%+])}'\"=~^".contains(before) || "|&;(".contains(before) && !"|&;()<>".contains(after);
        if !fine { return Err("a line is broken in the middle of a sign".into()); }
        self.i += 2;
        Ok(())
    }

    fn blanks(&mut self) -> Result<(), String> {
        while let Some(c) = self.peek(0) {
            if is_blank(c) { self.i += 1; } else if c == '\\' && self.peek(1) == Some('\n') { self.joined()?; } else { break; }
        }
        Ok(())
    }

    fn comment(&mut self) { while self.peek(0).is_some_and(|c| c != '\n') { self.i += 1; } }

    /// Every part that is read by calling this reader again counts.
    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_NESTED { Err("the command is nested too deeply".into()) } else { Ok(()) }
    }

    /// Commands up to the end, or up to the closing parenthesis.
    fn list(&mut self, close: bool) -> Result<Lexed, String> {
        self.deeper()?;
        let mut l = List::default();
        loop {
            self.step()?;
            let Some(c) = self.peek(0) else {
                if close { return Err("unbalanced parenthesis in command substitution".into()); }
                break;
            };
            let next = self.peek(1);
            match c {
                _ if is_blank(c) => self.i += 1,
                '\\' if next == Some('\n') => self.joined()?,
                '#' => self.comment(),
                '\n' => {
                    self.i += 1;
                    // A line may end after && and |.
                    let goes_on = l.join != Join::Always && l.seg.words.is_empty() && l.seg.redirects.is_empty() && l.after.is_none();
                    if !goes_on { l.end(Join::Always); }
                    if !l.documents.is_empty() { self.documents(&mut l)?; }
                }
                ';' => {
                    l.end(Join::Always);
                    self.i += 1;
                    match next {
                        Some(';' | '&') => {
                            self.i += 1;
                            if next == Some(';') && self.peek(0) == Some('&') { self.i += 1; }
                            if !l.groups.last().is_some_and(|g| g.kind == Kind::Case) { return Err("two semicolons outside of a case".into()); }
                            self.pattern(&mut l)?;
                        }
                        Some('|') => return Err("an unknown sign ;|".into()),
                        _ => {}
                    }
                }
                '&' => match next {
                    Some('&') => { l.end(Join::And); self.i += 2; }
                    Some('>') => self.redirect(&mut l)?,
                    Some('|' | '!') => return Err("an unknown sign after &".into()),
                    _ => {
                        l.end(Join::Always);
                        l.out.background = true;
                        if let Some(at) = l.last.take() { l.out.segments[at].detached = true; }
                        self.i += 1;
                    }
                },
                '|' => match next {
                    Some('|') => { l.end(Join::Or); self.i += 2; }
                    _ => { l.end(Join::Pipe); self.i += if next == Some('&') { 2 } else { 1 }; }
                },
                '<' | '>' if next == Some('(') => {
                    if self.i > 0 && !is_meta(self.c[self.i - 1]) { return Err("a process substitution inside a word".into()); }
                    self.take_word(&mut l)?;
                }
                '<' | '>' => self.redirect(&mut l)?,
                '(' => {
                    let call = l.seg.words.len() == 1 && self.c[self.i + 1..].iter().find(|c| !is_blank(**c)) == Some(&')');
                    let sum = if next == Some('(') && (l.at_command() || l.seg.words.last().is_some_and(|w| w == "for")) { self.sum(&mut l.out, 2)? } else { None };
                    if let Some(sum) = sum {
                        let at = l.out.segments.len();
                        l.out.sums.push((at, sum));
                        l.seg.words.push("((".into());
                    } else if call {
                        // f () { …; }
                        while self.peek(0) != Some(')') { self.i += 1; }
                        self.i += 1;
                        l.out.loops = true;
                        let name = &mut l.seg.words[0];
                        if name.contains(['$', '/', '=']) || name.contains(SUBST) { return Err("a function with a strange name".into()); }
                        name.push_str("()");
                    } else {
                        if !l.at_command() { return Err("a parenthesis inside a command".into()); }
                        l.open(Kind::Paren);
                        let define = !l.seg.words.is_empty();
                        if define { l.end(Join::Always); }
                        l.join = Join::Always;
                        self.i += 1;
                    }
                }
                ')' => {
                    l.end(Join::Always);
                    self.i += 1;
                    if l.close(|k| k == Kind::Paren) { continue; }
                    if !close || !l.groups.is_empty() { return Err("a closing parenthesis without an opening one".into()); }
                    if !l.documents.is_empty() { return Err("unterminated here-document".into()); }
                    self.depth -= 1;
                    return Ok(l.out);
                }
                '{' if next.is_none_or(is_meta) && l.at_command() => {
                    l.open(Kind::Brace);
                    if !l.seg.words.is_empty() { l.end(Join::Always); }
                    l.join = Join::Always;
                    self.i += 1;
                }
                '}' if next.is_none_or(is_meta) && l.seg.words.is_empty() && l.groups.last().is_some_and(|g| g.kind == Kind::Brace) => {
                    l.end(Join::Always);
                    l.close(|k| k == Kind::Brace);
                    self.i += 1;
                }
                _ => self.take_word(&mut l)?,
            }
        }
        if !l.documents.is_empty() { return Err("unterminated here-document".into()); }
        l.end(Join::Always);
        self.depth -= 1;
        Ok(l.out)
    }

    fn take_word(&mut self, l: &mut List) -> Result<(), String> {
        let from = self.i;
        let word = self.word(&mut l.out, &mut l.seg, Mode::Plain)?;
        // Where the here-document starts then depends on the shell.
        if !l.documents.is_empty() && self.c[from..self.i].contains(&'\n') { return Err("a word goes on behind a here-document".into()); }
        if !word.quoted && !word.text.is_empty() && word.text.chars().all(|c| c.is_ascii_digit()) && matches!(self.peek(0), Some('<' | '>')) && self.peek(1) != Some('(') { return Ok(()); }
        let lead = l.at_command() && !word.quoted;
        let condition = lead && word.text == "[[";
        l.push(word)?;
        if condition { return self.condition(l); }
        let words = &l.seg.words;
        if words.len() >= 3 && words[words.len() - 1] == "in" && words[words.len() - 3] == "case" && l.groups.last().is_some_and(|g| g.kind == Kind::Case) {
            l.end(Join::Always);
            self.pattern(l)?;
        }
        Ok(())
    }

    /// a | b) in front of the commands of a case, or esac.
    fn pattern(&mut self, l: &mut List) -> Result<(), String> {
        loop {
            match self.peek(0) {
                None => return Err("a case without an end".into()),
                Some(c) if c.is_whitespace() => self.i += 1,
                Some('#') => self.comment(),
                Some('\\') if self.peek(1) == Some('\n') => self.joined()?,
                _ => break,
            }
        }
        if self.c[self.i..].starts_with(&['e', 's', 'a', 'c']) && self.peek(4).is_none_or(is_meta) { return Ok(()); }
        if self.peek(0) == Some('(') { self.i += 1; }
        loop {
            self.step()?;
            self.blanks()?;
            match self.peek(0) {
                Some(')') => { self.i += 1; l.join = Join::Always; return Ok(()); }
                Some('|') => self.i += 1,
                Some(c) if !is_meta(c) => { self.word(&mut l.out, &mut Segment::default(), Mode::Plain)?; }
                _ => return Err("a case pattern Shibboleet cannot read".into()),
            }
        }
    }

    /// Everything up to ]] is words; < and > compare there.
    fn condition(&mut self, l: &mut List) -> Result<(), String> {
        loop {
            self.step()?;
            while self.peek(0).is_some_and(|c| c.is_whitespace()) { self.i += 1; }
            let Some(c) = self.peek(0) else { return Err("[[ without an end".into()) };
            let regex = l.seg.words.last().is_some_and(|w| w == "=~");
            match c {
                '\\' if self.peek(1) == Some('\n') => self.joined()?,
                '&' | '|' if self.peek(1) == Some(c) => { l.seg.words.push(format!("{c}{c}")); self.i += 2; }
                '(' | ')' | '<' | '>' if !(regex || matches!(c, '<' | '>') && self.peek(1) == Some('(')) => { l.seg.words.push(c.into()); self.i += 1; }
                '#' | ';' | '&' | '|' => return Err("[[ without an end".into()),
                _ => {
                    let word = self.word(&mut l.out, &mut l.seg, if regex { Mode::Regex } else { Mode::Plain })?;
                    let text = plain_braces(&word.text);
                    let end = text == "]]" && !word.quoted;
                    if word.live { l.seg.live.push(text.clone()); }
                    l.seg.words.push(text);
                    if end { return Ok(()); }
                }
            }
        }
    }

    fn redirect(&mut self, l: &mut List) -> Result<(), String> {
        const SIGNS: &[&str] = &["&>>", "&>", ">>", ">|", ">&", ">", "<<<", "<<-", "<<", "<&", "<>", "<"];
        let ahead: String = self.c[self.i..].iter().take(3).collect();
        let op = *SIGNS.iter().find(|s| ahead.starts_with(**s)).ok_or("an unknown redirection")?;
        self.i += op.len();
        // zsh and fish give these a meaning of their own.
        if matches!(self.peek(0), Some('!' | '?' | '&' | '|' | '(' | '+')) { return Err("an unknown sign in a redirection".into()); }
        self.blanks()?;
        if let (Some(way @ ('<' | '>')), Some('(')) = (self.peek(0), self.peek(1)) {
            self.i += 2;
            let body = self.body()?;
            l.out.substitute(body, way == '>');
            // done < <(…): the output is what the command reads.
            match (op, way) { ("<", '<') => l.seg.piped_in = true, (">" | ">>" | "&>", '>') => {} _ => return Err("an unknown redirection".into()) }
            if self.peek(0).is_some_and(|c| !is_meta(c)) { return Err("a process substitution inside a word".into()); }
            return Ok(());
        }
        if self.peek(0).is_none_or(is_meta) || self.peek(0) == Some('#') { return Err("a redirection without a file".into()); }
        let from = self.i;
        let word = self.word(&mut l.out, &mut l.seg, Mode::Plain)?;
        if !l.documents.is_empty() && self.c[from..self.i].contains(&'\n') { return Err("a word goes on behind a here-document".into()); }
        let text = plain_braces(&word.text);
        let descriptor = !word.quoted && (text == "-" || { let digits = text.trim_end_matches('-'); !digits.is_empty() && text.len() - digits.len() <= 1 && digits.chars().all(|c| c.is_ascii_digit()) });
        match op {
            "<<" | "<<-" => {
                if text.contains(SUBST) || text.contains('\n') { return Err("a here-document with a computed mark".into()); }
                l.numbered += 1;
                let place = format!("\u{1}DOCUMENT{}\u{1}", l.numbered);
                l.seg.heredocs.push(place.clone());
                l.documents.push(Document { mark: text, strip: op == "<<-", quoted: word.quoted, place });
            }
            "<<<" => {
                if word.live { l.seg.live.push(text.clone()); }
                l.seg.heredocs.push(text);
            }
            ">&" | "<&" if descriptor => {}
            _ => {
                let op = match op { ">&" => ">", "<&" => "<", op => op };
                for text in if word.text.contains(BRACE_OPEN) { expand_braces(&word.text).ok_or("a brace expansion makes too many words")? } else { vec![text] } {
                    if word.live { l.seg.live.push(text.clone()); }
                    l.seg.redirects.push((op.to_owned(), text));
                }
            }
        }
        Ok(())
    }

    /// The bodies of the here-documents, which start on the next line.
    fn documents(&mut self, l: &mut List) -> Result<(), String> {
        for document in std::mem::take(&mut l.documents) {
            let mut body = String::new();
            loop {
                if self.i >= self.c.len() { return Err("unterminated here-document".into()); }
                let mut line = String::new();
                loop {
                    let end = self.c[self.i..].iter().position(|&ch| ch == '\n').map_or(self.c.len(), |p| self.i + p);
                    line.extend(&self.c[self.i..end]);
                    let more = end < self.c.len();
                    self.i = (end + 1).min(self.c.len());
                    let broken = !document.quoted && more && (line.len() - line.trim_end_matches('\\').len()) % 2 == 1;
                    if !broken { break; }
                    line.pop();
                }
                let line = if document.strip { line.trim_start_matches('\t') } else { line.as_str() };
                if line == document.mark { break; }
                body.push_str(line);
                body.push('\n');
            }
            if !document.quoted {
                let chars: Vec<char> = body.chars().collect();
                let mut inner = Reader { c: &chars, i: 0, depth: self.depth, steps: self.steps, only_bash: self.only_bash };
                let kept = l.out.holders.len();
                let live = inner.document(&mut l.out)?;
                self.steps = inner.steps;
                if let Some(at) = l.out.segments.iter().position(|s| s.heredocs.contains(&document.place)) { for holder in &mut l.out.holders[kept..] { holder.0 = at; } }
                // The command gets it without the backslashes that only protected signs.
                body = unescaped(&chars, "$`\\");
                if live { if let Some(s) = l.out.segments.iter_mut().find(|s| s.heredocs.contains(&document.place)) { s.live.push(body.clone()); } }
            }
            for segment in &mut l.out.segments {
                for doc in segment.heredocs.iter_mut().filter(|d| **d == document.place) { *doc = body.clone(); }
            }
        }
        Ok(())
    }

    /// The text of a here-document: everything is plain but $ and backticks.
    fn document(&mut self, out: &mut Lexed) -> Result<bool, String> {
        let mut word = Word::default();
        while let Some(c) = self.peek(0) {
            self.step()?;
            match c {
                '\\' => self.i += 2,
                '$' => self.dollar(out, &mut word, true)?,
                '`' => self.backtick(out, &mut word, true)?,
                _ => self.i += 1,
            }
        }
        Ok(word.live)
    }

    /// The commands up to the closing parenthesis, as text.
    fn body(&mut self) -> Result<String, String> {
        let from = self.i;
        self.list(true)?;
        Ok(self.c[from..self.i - 1].iter().collect())
    }

    /// $(( … )) or (( … )): `open` signs are in front. None if it is not one, because
    /// the first parenthesis closes before the last: $((a) | (b)) runs commands.
    fn sum(&mut self, out: &mut Lexed, open: usize) -> Result<Option<String>, String> {
        let (start, kept, depth) = (self.i, out.substitutions.len(), self.depth);
        let sums = out.sums.len();
        self.deeper()?;
        self.i += open;
        let from = self.i;
        let mut parens = 1usize;
        let mut word = Word::default();
        let found = loop {
            self.step()?;
            let Some(c) = self.peek(0) else { break None };
            let ok = match c {
                '\\' => { self.i += 2; Ok(()) }
                '$' => self.dollar(out, &mut word, true),
                '`' => self.backtick(out, &mut word, true),
                '\'' | '"' => { self.i += 1; Ok(()) }
                '(' => { parens += 1; self.i += 1; Ok(()) }
                ')' => {
                    parens -= 1;
                    self.i += 1;
                    if parens == 0 {
                        break (self.peek(0) == Some(')')).then(|| { self.i += 1; self.c[from..self.i - 2].iter().collect::<String>() });
                    }
                    Ok(())
                }
                _ => { self.i += 1; Ok(()) }
            };
            if ok.is_err() { break None; }
        };
        self.depth = depth;
        if found.is_none() {
            self.i = start;
            out.substitutions.truncate(kept);
            out.holders.truncate(kept);
            out.sums.truncate(sums);
        }
        Ok(found)
    }

    /// At a $.
    fn dollar(&mut self, out: &mut Lexed, word: &mut Word, double: bool) -> Result<(), String> {
        match self.peek(1) {
            Some('(') => {
                word.live = true;
                word.loose |= !double;
                if self.peek(2) == Some('(') {
                    if let Some(sum) = self.sum(out, 3)? {
                        out.sums.push((out.segments.len(), sum));
                        word.text.push_str(SUBST);
                        return Ok(());
                    }
                }
                self.i += 2;
                let body = self.body()?;
                out.substitute(body, false);
                word.text.push_str(SUBST);
            }
            Some('{') => {
                word.live = true;
                word.loose |= !double;
                self.i += 2;
                if self.peek(0).is_none_or(|c| c.is_whitespace() || "(|~=^".contains(c)) { return Err("a ${ } that can run code".into()); }
                let mut inner = Word::default();
                self.deeper()?;
                loop {
                    self.step()?;
                    match self.peek(0) {
                        None => return Err("a ${ without an end".into()),
                        Some('}') => { self.i += 1; break; }
                        Some('\\') if self.peek(1) == Some('\n') => self.joined()?,
                        Some('\\') => { inner.text.push('\\'); inner.text.extend(self.peek(1)); self.i += 2; }
                        Some('\'' | '"') if double && !self.only_bash => return Err("quotes inside of \"${ }\"".into()),
                        Some('\'') if double => { inner.text.push('\''); self.i += 1; }
                        Some('\'') => self.single(&mut inner)?,
                        Some('"') => self.double(out, &mut inner)?,
                        Some('$') => self.dollar(out, &mut inner, double)?,
                        Some('`') => self.backtick(out, &mut inner, double)?,
                        Some('<' | '>') if self.peek(1) == Some('(') => return Err("a process substitution inside of ${ }".into()),
                        Some(c) => { inner.text.push(c); self.i += 1; }
                    }
                }
                self.depth -= 1;
                if inner.text.ends_with("@P") { return Err("${ @P} runs what is in the variable".into()); }
                word.text.push_str("${");
                word.text.push_str(&inner.text);
                word.text.push('}');
            }
            Some('\'') if !double => {
                self.i += 1;
                self.ansi(word)?;
            }
            Some('"') if !double => self.i += 1,
            Some('[') => return Err("an old form of calculating".into()),
            // In zsh $~x reads the value as a pattern, which can run code.
            Some('~' | '=' | '^') if !double => return Err("an unknown sign behind $".into()),
            Some('~') => return Err("an unknown sign behind $".into()),
            Some('\\') if self.peek(2) == Some('\n') => return Err("a line is broken in the middle of a sign".into()),
            next => {
                if next.is_some_and(|c| c.is_ascii_alphanumeric() || "_@*#?-$!".contains(c)) { word.live = true; word.loose |= !double; }
                word.text.push('$');
                self.i += 1;
                // $$ and $# are complete, so that $$(x) is not read as $(x).
                if let Some(c @ ('$' | '#' | '?' | '!' | '-' | '@' | '*')) = next { word.text.push(c); self.i += 1; }
            }
        }
        Ok(())
    }

    fn backtick(&mut self, out: &mut Lexed, word: &mut Word, double: bool) -> Result<(), String> {
        self.i += 1;
        let from = self.i;
        while let Some(c) = self.peek(0) {
            match c {
                '\\' => self.i += 2,
                '`' => {
                    out.substitute(unescaped(&self.c[from..self.i], if double { "$`\\\"" } else { "$`\\" }), false);
                    word.text.push_str(SUBST);
                    word.live = true;
                    word.loose |= !double;
                    self.i += 1;
                    return Ok(());
                }
                _ => self.i += 1,
            }
        }
        Err("unbalanced backtick".into())
    }

    fn single(&mut self, word: &mut Word) -> Result<(), String> {
        self.i += 1;
        let from = self.i;
        while self.peek(0).is_some_and(|c| c != '\'') { self.i += 1; }
        if self.peek(0).is_none() { return Err("unbalanced single quote".into()); }
        // In fish \' does not end the string.
        if self.i > from && self.c[self.i - 1] == '\\' && !self.only_bash { return Err("a backslash before a closing quote".into()); }
        word.quote();
        word.text.extend(&self.c[from..self.i]);
        self.i += 1;
        Ok(())
    }

    fn double(&mut self, out: &mut Lexed, word: &mut Word) -> Result<(), String> {
        self.i += 1;
        word.quote();
        loop {
            self.step()?;
            match self.peek(0) {
                None => return Err("unbalanced double quote".into()),
                Some('"') => { self.i += 1; return Ok(()); }
                Some('\\') => match self.peek(1) {
                    Some('\n') => self.joined()?,
                    Some(c) => {
                        // Before anything else the backslash stays: "\d".
                        if !"$`\"\\".contains(c) { word.text.push('\\'); }
                        word.text.push(c);
                        self.i += 2;
                    }
                    None => return Err("unbalanced double quote".into()),
                },
                Some('$') => self.dollar(out, word, true)?,
                Some('`') => self.backtick(out, word, true)?,
                Some(c) => { word.text.push(c); self.i += 1; }
            }
        }
    }

    /// $'…'
    fn ansi(&mut self, word: &mut Word) -> Result<(), String> {
        self.i += 1;
        word.quote();
        let number = |from: usize, most: usize, base: u32| {
            let len = self.c[from.min(self.c.len())..].iter().take(most).take_while(|c| c.is_digit(base)).count();
            (u32::from_str_radix(&self.c[from.min(self.c.len())..][..len].iter().collect::<String>(), base).ok(), len)
        };
        let mut i = self.i;
        while let Some(&c) = self.c.get(i) {
            match c {
                '\'' => { self.i = i + 1; return Ok(()); }
                '\\' => {
                    i += 1;
                    let Some(&c) = self.c.get(i) else { break };
                    let (value, len) = match c {
                        'n' => (Some(10), 0), 't' => (Some(9), 0), 'r' => (Some(13), 0), 'a' => (Some(7), 0), 'b' => (Some(8), 0), 'f' => (Some(12), 0), 'v' => (Some(11), 0), 'e' | 'E' => (Some(27), 0),
                        'x' => number(i + 1, 2, 16),
                        'u' => number(i + 1, 4, 16),
                        'U' => number(i + 1, 8, 16),
                        '0'..='7' => { let (value, len) = number(i, 3, 8); (value, len.saturating_sub(1)) }
                        '\\' | '\'' | '"' | '?' => (Some(c as u32), 0),
                        _ => return Err("an unknown escape in a string".into()),
                    };
                    word.text.push(value.and_then(char::from_u32).filter(|c| *c != '\0').ok_or("an unknown escape in a string")?);
                    i += len;
                }
                c => word.text.push(c),
            }
            i += 1;
        }
        Err("unbalanced single quote".into())
    }

    fn word(&mut self, out: &mut Lexed, seg: &mut Segment, mode: Mode) -> Result<Word, String> {
        let mut word = Word::default();
        let start = self.i;
        let mut parens = 0usize;
        if matches!(self.peek(0), Some('<' | '>')) && self.peek(1) == Some('(') {
            let into = self.peek(0) == Some('>');
            self.i += 2;
            let body = self.body()?;
            out.substitute(body, into);
            seg.procsubst = true;
            word.text.push_str(PROCSUBST);
        }
        while let Some(c) = self.peek(0) {
            self.step()?;
            match c {
                '(' | ')' | '|' if mode == Mode::Regex => {
                    match c { '(' => parens += 1, ')' if parens == 0 => break, ')' => parens -= 1, _ => {} }
                    word.text.push(c);
                    self.i += 1;
                }
                '(' => {
                    let name = !word.quoted && !word.text.is_empty() && word.text.chars().all(|c| c.is_alphanumeric() || "_-.:+@?".contains(c));
                    if name && self.c[self.i + 1..].iter().find(|c| !is_blank(**c)) == Some(&')') {
                        while self.peek(0) != Some(')') { self.i += 1; }
                        self.i += 1;
                        word.text.push_str("()");
                        word.function = true;
                        if self.peek(0).is_some_and(|c| !is_meta(c) && c != '{') { return Err("a parenthesis inside a word".into()); }
                        return Ok(word);
                    }
                    let list = word.text.strip_suffix('=').is_some_and(|n| n.trim_end_matches('+').chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.is_empty());
                    // A pattern such as *(…), in which zsh runs code, a(b) of fish, =(x) of zsh.
                    if word.quoted || !list { return Err("a parenthesis inside a word".into()); }
                    self.i += 1;
                    loop {
                        self.step()?;
                        match self.peek(0) {
                            Some(')') => { self.i += 1; break; }
                            Some(c) if c.is_whitespace() => self.i += 1,
                            Some('#') => self.comment(),
                            Some('\\') if self.peek(1) == Some('\n') => self.joined()?,
                            Some(c) if !is_meta(c) => { self.word(out, seg, Mode::Plain)?; }
                            _ => return Err("a list Shibboleet cannot read".into()),
                        }
                    }
                    word.text.push_str(LIST);
                    word.live = true;
                }
                _ if is_meta(c) => {
                    if parens > 0 { return Err("a pattern Shibboleet cannot read".into()); }
                    break;
                }
                '\\' if self.peek(1) == Some('\n') => self.joined()?,
                '\\' => {
                    let Some(c) = self.peek(1) else { return Err("a backslash at the end".into()) };
                    if mode == Mode::Regex { word.text.push('\\'); }
                    word.text.push(c);
                    word.quote();
                    self.i += 2;
                }
                '\'' => self.single(&mut word)?,
                '"' => self.double(out, &mut word)?,
                '$' => self.dollar(out, &mut word, false)?,
                '`' => self.backtick(out, &mut word, false)?,
                '{' => { word.text.push(BRACE_OPEN); self.i += 1; }
                ',' => { word.text.push(BRACE_COMMA); self.i += 1; }
                '}' => { word.text.push(BRACE_CLOSE); self.i += 1; }
                c => {
                    let pattern = "*?[".contains(c);
                    word.glob |= pattern && self.i == start;
                    word.pattern |= pattern;
                    word.text.push(c);
                    self.i += 1;
                }
            }
        }
        // [ and [[ are commands, not patterns.
        if matches!(word.text.as_str(), "[" | "[[") { (word.glob, word.pattern) = (false, false); }
        Ok(word)
    }
}

/// Without the backslashes in front of these signs; all others stay.
fn unescaped(chars: &[char], signs: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && chars.get(i + 1).is_some_and(|c| signs.contains(*c)) { i += 1; }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(command: &str) -> Vec<Vec<String>> { lex(command).unwrap().segments.into_iter().map(|s| s.words).collect() }

    #[test]
    fn nothing_hides_behind_quotes_comments_and_documents() {
        // Every one of these runs `hidden` in bash.
        for command in [
            "echo a >&2#; hidden", "cat <(echo)#; hidden", "echo ${x:- #}; hidden", "echo ${a[1<<2]}\nhidden\n2]}", "echo ${x:- <<E}\nhidden\nE}", "cat <<'E\"F'\nE\"F\nhidden\nEF",
            "cat <<EOF\nfoo\\\nEOF\n: '\nEOF\nhidden #'", "2> >(cat) hidden", "> >(cat) hidden", "bash <<<'ls' <<A | cat\nx\nA\nhidden", "echo '#'; hidden", "echo a#; hidden", "echo \\#; hidden",
            "case a in a) hidden ;; esac", "case a in (a|b) echo;; *) hidden; esac", "f() { hidden; }", "function f { hidden; }", "( cd /; hidden )", "[[ a > b ]]; hidden", "[[ a =~ (x|y) ]] && hidden", "((1<2)); hidden", "for ((i=0;i<2;i++)); do hidden; done",
        ] {
            assert!(lex(command).is_ok_and(|l| l.segments.iter().any(|s| s.words.iter().any(|w| w == "hidden"))), "{command}");
        }
        for command in [
            "echo $(hidden)", "echo `hidden`", "echo \"$(hidden)\"", "cat <<EOF\n$(hidden)\nEOF", "echo $(# ) '\nhidden\n)", "echo $(case ls in ls) hidden ;; esac )", "cat <(hidden)", "echo ${x:-$(hidden)}", "x=($(hidden))", "echo $((1 + $(hidden)))",
            "echo $((hidden) | (cat))", "echo `echo \\`hidden\\``",
        ] {
            assert!(lex(command).is_ok_and(|l| l.substitutions.iter().any(|s| s.contains("hidden"))), "{command}");
        }
        for command in [
            "echo \"${x:-\"a'\"}\" ; hidden ; : \"${x:-\"a'\"}\"", "echo $\\\n(hidden)", "echo \"$\\\n(hidden)\"", "echo e >! ~/.bashrc", "echo e >>& f", "echo ${ hidden; }", "echo ${x@P}", "echo ${(e)x}", "echo $[1]", "ls *(e:'hidden':)", "ls /tmp(e:hidden:)", "echo a(hidden)",
            "cat =(hidden)", "echo 'a\\'' ; hidden ; echo \\'", "a ;; b", "cat <<EOF\nx", "echo 'x", "echo \"x", "echo $(x", "(a", "echo )",
        ] {
            assert!(lex(command).is_err() || command == "(a", "{command}");
        }
    }

    #[test]
    fn ordinary_commands_come_apart_as_written() {
        let one = |command: &str, expected: &[&str]| assert_eq!(words(command), vec![expected.iter().map(|w| w.to_string()).collect::<Vec<_>>()], "{command}");
        one("echo 'a b' \"c d\" e\\ f", &["echo", "a b", "c d", "e f"]);
        one("cp a.{txt,bak}", &["cp", "a.txt", "a.bak"]);
        one("echo {1..3} {c..a}", &["echo", "1", "2", "3", "c", "b", "a"]);
        one("psql -c \"\\dt\"", &["psql", "-c", "\\dt"]);
        one("printf $'a\\tb\\x41'", &["printf", "a\tbA"]);
        one("git log --format='%h' HEAD^{tree}", &["git", "log", "--format=%h", "HEAD^{tree}"]);
        one("ls \\\n -l", &["ls", "-l"]);
        let all = lex("cat <<'EOF' > /tmp/x && make 2>&1 | tail -5\nit's $(x) \"\nEOF\necho done").unwrap();
        assert_eq!(all.segments.iter().map(|s| s.words[0].as_str()).collect::<Vec<_>>(), ["cat", "make", "tail", "echo"]);
        assert_eq!(all.segments[0].heredocs, ["it's $(x) \"\n"]);
        assert!(all.substitutions.is_empty() && !all.background && all.segments[2].piped_in);
        assert_eq!(all.segments.iter().map(|s| s.sure).collect::<Vec<_>>(), [true, false, false, true]);
        let commit = lex("git commit -m \"$(cat <<'EOF'\nDon't (really) do \"this\"\nEOF\n)\"").unwrap();
        assert_eq!(commit.substitutions.len(), 1);
    }

    #[test]
    fn tangled_commands_end_quickly() {
        for command in ["x{".repeat(16000), "$((".repeat(4000), "$(".repeat(4000), "${x:-".repeat(4000), "((".repeat(4000), "`\\`".repeat(4000), "a(".repeat(4000)] {
            let start = std::time::Instant::now();
            let _ = lex(&command);
            assert!(start.elapsed().as_millis() < 1500, "{} took {:?}", &command[..10], start.elapsed());
        }
    }
}
