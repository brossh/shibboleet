//! The work journal: what agents did, kept on this computer for reports.
//!
//! Off unless the person turns it on. One file per day, one JSON object per line.
//! A step is written when it starts and again when it ends; readers keep the last
//! line of each step, so work cut short by a crash is still there.

use super::activity::{Activity, ActivityKind, ActivityState};
use super::{command_risk, redact};
use chrono::{DateTime, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

const NOTE: &str = "Note";
/// Longest command kept for one step.
const ACTION_LIMIT: usize = 8 * 1024;
/// The end of the output of a command that failed.
const ERROR_LINES: usize = 12;
/// More than this is not read into the window at once.
const READ_LIMIT: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Entry {
    pub id: String,
    pub time: String,
    pub agent: String,
    /// user@host, or empty.
    pub server: String,
    pub kind: String,
    pub action: String,
    pub reason: String,
    pub result: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// What went wrong, or the answer of the person.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub took_ms: u64,
    /// The person was asked and let it run.
    pub allowed: bool,
    pub undone: bool,
}

impl Entry {
    pub fn when(&self) -> Option<DateTime<Local>> {
        DateTime::parse_from_rfc3339(&self.time).ok().map(|t| t.with_timezone(&Local))
    }

    pub fn is_note(&self) -> bool {
        self.kind == NOTE
    }

    pub fn failed(&self) -> bool {
        self.result == ActivityState::Failed.label() || self.exit.is_some_and(|code| code != 0)
    }

    /// Started, but nobody recorded how it ended.
    pub fn unfinished(&self) -> bool {
        [ActivityState::Running, ActivityState::Waiting].iter().any(|s| s.label() == self.result)
    }

    /// The result in a few words.
    pub fn outcome(&self) -> String {
        if self.is_note() { return String::new(); }
        let mut out = match self.exit {
            Some(code) if code != 0 => format!("Failed, exit status {code}"),
            _ if self.unfinished() => format!("{}, no result yet", self.result),
            _ => self.result.clone(),
        };
        if self.undone { out.push_str(", undone"); }
        out
    }

    pub fn matches(&self, words: &str) -> bool {
        let all = format!("{} {} {} {} {} {}", self.server, self.agent, self.kind, self.action, self.reason, self.note).to_lowercase();
        words.to_lowercase().split_whitespace().all(|word| all.contains(word))
    }
}

/// The part of a step that may be written to disk: no output of commands that
/// worked, no file contents, no typed text, no secrets.
fn entry(run: &str, step: &Activity) -> Entry {
    let action = match step.kind {
        ActivityKind::Command => redact::command(&step.text),
        ActivityKind::Terminal => "Typed into the terminal (the text is not saved)".into(),
        _ => redact::text(&step.text),
    };
    let failed = step.state == ActivityState::Failed || step.exit.is_some_and(|code| code != 0);
    let note = match step.state {
        ActivityState::Rejected | ActivityState::Cancelled => redact::text(&step.detail),
        _ if !failed => String::new(),
        _ if step.kind == ActivityKind::Command && redact::shows_secrets(&step.text) => "The output is not saved: it may contain secrets.".into(),
        _ => {
            let all = redact::text(&step.detail);
            let lines: Vec<&str> = all.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("[exit status")).collect();
            lines[lines.len().saturating_sub(ERROR_LINES)..].iter().map(|l| l.chars().take(400).collect::<String>()).collect::<Vec<_>>().join("\n")
        }
    };
    let undone = action.ends_with(" (undone)");
    Entry {
        id: format!("{run}-{}", step.id),
        time: step.time.to_rfc3339(),
        agent: step.agent.strip_prefix("mcp:").unwrap_or(&step.agent).to_owned(),
        server: step.host.clone(),
        kind: step.kind.label().into(),
        action: action.trim_end_matches(" (undone)").chars().take(ACTION_LIMIT).collect(),
        reason: redact::text(&step.reason),
        result: step.state.label().into(),
        exit: step.exit,
        note: note.chars().take(ACTION_LIMIT).collect(),
        took_ms: if step.state.open() { 0 } else { step.elapsed().as_millis() as u64 },
        allowed: step.allowed,
        undone,
    }
}

#[derive(Debug)]
pub struct Journal {
    dir: PathBuf,
    run: String,
}

impl Journal {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, run: format!("{:x}-{:x}", Local::now().timestamp_millis(), std::process::id()) }
    }

    pub(super) fn record(&self, step: &Activity) -> Result<(), String> {
        self.write(&entry(&self.run, step))
    }

    pub fn note(&self, text: &str) -> Result<(), String> {
        let now = Local::now();
        self.write(&Entry {
            id: format!("{}-note-{}", self.run, now.timestamp_micros()), time: now.to_rfc3339(), agent: "Administrator".into(),
            kind: NOTE.into(), action: redact::text(text.trim()), ..Entry::default()
        })
    }

    fn write(&self, entry: &Entry) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("the work journal could not be written: {e}");
        std::fs::create_dir_all(&self.dir).map_err(failed)?;
        let path = self.dir.join(format!("{}.jsonl", Local::now().format("%Y-%m-%d")));
        // Owner-only regular file, never through a symbolic link.
        let mut file = platform::fs::open_private_nofollow(std::fs::OpenOptions::new().create(true).append(true), &path).map_err(failed)?;
        let mut line = serde_json::to_vec(entry).map_err(|e| e.to_string())?;
        line.push(b'\n');
        file.write_all(&line).map_err(failed)
    }
}

/// The days that have a journal, oldest first.
fn days(dir: &Path) -> Vec<(NaiveDate, PathBuf)> {
    let mut found: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|file| {
        let path = file.path();
        let day = path.file_name()?.to_str()?.strip_suffix(".jsonl")?.parse().ok()?;
        path.is_file().then_some((day, path))
    }).collect();
    found.sort();
    found
}

/// Entries of the days `from..=to`, oldest first. The flag says that older ones were left out.
pub fn read(dir: &Path, from: NaiveDate, to: NaiveDate) -> (Vec<Entry>, bool) {
    let mut entries: Vec<Entry> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut cut = false;
    for (_, path) in days(dir).into_iter().filter(|(day, _)| (from..=to).contains(day)).rev() {
        if entries.len() >= READ_LIMIT { cut = true; break; }
        let Ok(file) = std::fs::File::open(&path) else { continue };
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            // A line cut off by a crash is skipped.
            let Ok(entry) = serde_json::from_str::<Entry>(&line) else { continue };
            match at.get(&entry.id) {
                // Days are read backwards: what a later day says about a step stays.
                Some(&n) if entries[n].unfinished() || !entry.unfinished() && entries[n].time <= entry.time => entries[n] = entry,
                Some(_) => {}
                None => { at.insert(entry.id.clone(), entries.len()); entries.push(entry); }
            }
        }
    }
    entries.sort_by_key(Entry::when);
    (entries, cut)
}

/// Delete the whole journal.
pub fn delete(dir: &Path) -> Result<(), String> {
    for (_, path) in days(dir) {
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

pub fn duration(ms: u64) -> String {
    match Duration::from_millis(ms).as_secs() {
        0 if ms < 100 => String::new(),
        0..=9 => format!("{:.1} s", ms as f64 / 1000.0),
        s @ 10..=119 => format!("{s} s"),
        s => format!("{} min", s / 60),
    }
}

/// A code span that the text itself cannot end.
fn code(text: &str) -> String {
    let text = command_risk::display_safe(text);
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    if longest > 0 { format!("{fence} {text} {fence}") } else { format!("{fence}{text}{fence}") }
}

fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in command_risk::display_safe(text).chars() {
        if matches!(c, '*' | '_' | '`' | '<' | '>' | '[' | ']' | '#' | '|' | '\\') { out.push('\\'); }
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A report for people: a summary, what went wrong, then everything by day.
pub fn markdown(entries: &[Entry], period: &str) -> String {
    let mut out = String::from("# Work done by AI agents\n\n");
    let steps: Vec<&Entry> = entries.iter().filter(|e| !e.is_note()).collect();
    let list = |pick: fn(&Entry) -> &str| {
        let all: BTreeSet<&str> = steps.iter().map(|e| pick(e)).filter(|s| !s.is_empty()).collect();
        if all.is_empty() { "none".to_owned() } else { all.into_iter().map(plain).collect::<Vec<_>>().join(", ") }
    };
    let failed: Vec<&&Entry> = steps.iter().filter(|e| e.failed()).collect();
    let _ = writeln!(out, "- Period: {period}\n- Servers: {}\n- Agents: {}", list(|e| &e.server), list(|e| &e.agent));
    let _ = writeln!(out, "- Actions: {}, allowed by the administrator: {}, failed: {}, rejected: {}\n",
        steps.len(), steps.iter().filter(|e| e.allowed).count(), failed.len(), steps.iter().filter(|e| e.result == ActivityState::Rejected.label()).count());
    let item = |out: &mut String, e: &Entry, day: bool| {
        let time = e.when().map(|t| t.format(if day { "%Y-%m-%d %H:%M:%S" } else { "%H:%M:%S" }).to_string()).unwrap_or_default();
        if e.is_note() {
            let _ = writeln!(out, "- {time} **Note:** {}", plain(&e.action));
            return;
        }
        let mut lines = e.action.lines();
        let first = lines.next().unwrap_or_default();
        let _ = write!(out, "- {time} {}", if e.kind == ActivityKind::Command.label() { code(first) } else { plain(first) });
        if !e.server.is_empty() { let _ = write!(out, " on {}", plain(&e.server)); }
        let _ = write!(out, " — {}", e.outcome());
        let took = duration(e.took_ms);
        if !took.is_empty() { let _ = write!(out, ", {took}"); }
        if e.allowed { out.push_str(", allowed by the administrator"); }
        out.push('\n');
        for line in lines { let _ = writeln!(out, "  - {}", code(line)); }
        if !e.reason.trim().is_empty() { let _ = writeln!(out, "  - Reason: {}", plain(&e.reason)); }
        for line in e.note.lines().filter(|l| !l.trim().is_empty()) { let _ = writeln!(out, "  - {}", code(line)); }
    };
    if !failed.is_empty() {
        out.push_str("## What went wrong\n\n");
        for e in &failed { item(&mut out, e, true); }
        out.push('\n');
    }
    let mut by_day: BTreeMap<String, Vec<&Entry>> = BTreeMap::new();
    for e in entries { by_day.entry(e.when().map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default()).or_default().push(e); }
    for (day, entries) in by_day {
        let _ = writeln!(out, "## {day}\n");
        for e in entries { item(&mut out, e, false); }
        out.push('\n');
    }
    out
}

/// The same for a spreadsheet.
pub fn csv(entries: &[Entry]) -> Result<Vec<u8>, String> {
    // A cell must not be taken for a formula.
    let cell = |text: &str| {
        let text = command_risk::display_all(text);
        if text.trim_start().starts_with(['=', '+', '-', '@']) { format!("'{text}") } else { text }
    };
    let mut out = csv::Writer::from_writer(Vec::new());
    let mut row = |fields: [String; 10]| out.write_record(fields).map_err(|e| e.to_string());
    row(["Time", "Server", "Agent", "Kind", "Action", "Reason", "Result", "Allowed by the administrator", "Seconds", "Details"].map(str::to_owned))?;
    for e in entries {
        row([
            e.when().map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default(), cell(&e.server), cell(&e.agent), e.kind.clone(), cell(&e.action),
            cell(&e.reason), e.outcome(), if e.allowed { "yes" } else { "" }.into(), format!("{:.1}", e.took_ms as f64 / 1000.0), cell(&e.note),
        ])?;
    }
    out.into_inner().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::activity::{ActivityLog, Step};
    use super::*;

    fn all(dir: &Path) -> Vec<Entry> {
        read(dir, NaiveDate::MIN, NaiveDate::MAX).0
    }

    fn step(kind: ActivityKind, text: &str, state: ActivityState, id: &str) -> Step {
        Step {
            agent: "mcp:helper".into(), session: Some((1, "root@web".into())), kind, text: text.into(), reason: "to check".into(),
            detail: String::new(), state, action_id: Some(id.into()),
        }
    }

    #[test]
    fn a_step_is_there_from_its_start_and_ends_up_as_one_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = ActivityLog::default();
        log.add(step(ActivityKind::Command, "before", ActivityState::Done, "0"));
        assert!(all(dir.path()).is_empty(), "off unless it is turned on");
        log.journal = Some(Journal::new(dir.path().join("j")));
        let dir = dir.path().join("j");
        log.add(step(ActivityKind::Command, "mysql -pHunter2x shop", ActivityState::Waiting, "a"));
        assert!(all(&dir)[0].unfinished());
        log.set_action("a", ActivityState::Running, None);
        log.set_action("a", ActivityState::Done, Some("one\nERROR 1045 password=Hunter2x\n[exit status 1]".into()));
        let entries = all(&dir);
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!((e.action.as_str(), e.exit, e.allowed, e.failed()), ("mysql -p*** shop", Some(1), true, true));
        assert_eq!((e.server.as_str(), e.agent.as_str(), e.reason.as_str()), ("root@web", "helper", "to check"));
        assert_eq!(e.note, "one\nERROR 1045 password=***");
    }

    #[test]
    fn private_things_are_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = ActivityLog::default();
        log.journal = Some(Journal::new(dir.path().into()));
        log.add(step(ActivityKind::Terminal, "Type \"Hunter2x\\r\"", ActivityState::Done, "t"));
        for (id, command, output) in [("ok", "cat notes", "Hunter2x\n[exit status 0]"), ("env", "cat /srv/.env; false", "Hunter2x\n[exit status 1]")] {
            log.add(step(ActivityKind::Command, command, ActivityState::Running, id));
            log.set_action(id, ActivityState::Done, Some(output.into()));
        }
        let mut edit = step(ActivityKind::Files, "Edit /etc/app.conf (+1 -1 lines)", ActivityState::Running, "f");
        edit.detail = "@@ -1 +1 @@\n-key Hunter1\n+key Hunter2x".into();
        log.add(edit);
        log.set_action("f", ActivityState::Done, None);
        let raw: String = std::fs::read_dir(dir.path()).unwrap().map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap()).collect();
        assert!(!raw.contains("Hunter"), "{raw}");
        assert!(raw.contains("Edit /etc/app.conf") && raw.contains("cat notes"));
        assert!(platform::fs::is_private(&days(dir.path())[0].1).unwrap());
    }

    #[test]
    fn a_broken_line_and_other_files_do_not_matter_and_deleting_leaves_them() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Journal::new(dir.path().into());
        journal.note("Moved the site").unwrap();
        let (_, path) = days(dir.path()).remove(0);
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{\"id\":\"cut").unwrap();
        std::fs::write(dir.path().join("mine.txt"), "x").unwrap();
        assert_eq!(all(dir.path()).len(), 1);
        delete(dir.path()).unwrap();
        assert!(all(dir.path()).is_empty() && dir.path().join("mine.txt").exists());
    }

    #[test]
    fn reports_name_problems_first_and_cannot_be_broken_by_their_contents() {
        let base = Entry { time: "2026-12-23T10:00:00+00:00".into(), agent: "helper".into(), server: "root@web".into(), kind: "Command".into(), result: "Done".into(), exit: Some(0), ..Entry::default() };
        let entries = [
            Entry { id: "1".into(), action: "echo `date`".into(), took_ms: 1500, ..base.clone() },
            Entry { id: "2".into(), action: "=cmd()".into(), exit: Some(2), note: "no such file".into(), allowed: true, ..base.clone() },
            Entry { id: "3".into(), kind: NOTE.into(), action: "# shift over".into(), ..base },
        ];
        let report = markdown(&entries, "today");
        assert!(report.find("What went wrong").unwrap() < report.find("## 2026-12-23").unwrap(), "{report}");
        assert!(report.contains("`` echo `date` `` on root@web — Done, 1.5 s") && report.contains("Failed, exit status 2, allowed by the administrator"), "{report}");
        assert!(report.contains("Actions: 2, allowed by the administrator: 1, failed: 1") && report.contains("**Note:** \\# shift over"), "{report}");
        let table = String::from_utf8(csv(&entries).unwrap()).unwrap();
        assert!(table.contains(",'=cmd(),") && table.lines().count() == 4, "{table}");
        assert!(entries[1].matches("ROOT file") && !entries[1].matches("root other"));
    }
}
