//! Prepared commands above the terminal: written while the last one still runs, or
//! pasted as a whole and then run one after another. Only a click sends a line.

use crate::automation::Area as _;
use crate::i18n::tr;
use crate::buttons::Button;
use crate::theme::Tokens;
use crate::{dialogs, icons};
use egui::{RichText, Ui};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    /// The shell waits for a command.
    Ready,
    /// A command is running.
    Busy,
    /// A full-screen program has the terminal.
    Program,
    /// Without shell integration nobody knows.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State { Skipped, Sent, Running(i64), Ended(Option<i32>) }

#[derive(Default)]
pub struct CommandSteps {
    pub open: bool,
    past: Vec<(String, State)>,
    waiting: VecDeque<String>,
    text: String,
    focus: bool,
    /// Put the cursor in front of the text, where the command name belongs.
    at_start: bool,
}

#[derive(Default)]
pub struct Output { pub run: Option<String>, pub close: bool }

impl CommandSteps {
    /// Start with this text; empty for writing something new.
    pub fn start(&mut self, text: &str) {
        *self = Self { open: true, focus: true, waiting: split(text).into(), ..Self::default() };
        self.text = self.waiting.pop_front().unwrap_or_default();
    }

    /// These lines as arguments, waiting for the command in front of them.
    pub fn start_arguments(&mut self, lines: &str) {
        *self = Self { open: true, focus: true, at_start: true, text: format!(" {}", arguments(lines)), ..Self::default() };
    }

    /// The command sent last belongs to the prompt in this row.
    pub fn sent(&mut self, prompt: Option<i64>) {
        if let (Some((_, state)), Some(row)) = (self.past.last_mut(), prompt) { *state = State::Running(row); }
    }

    pub fn follow(&mut self, zones: &[crate::shell_integration::Zone]) {
        let Some((_, state)) = self.past.last_mut() else { return; };
        let State::Running(row) = *state else { return; };
        match zones.iter().find(|zone| zone.prompt_row == row) {
            Some(zone) if zone.output_end.is_some() => *state = State::Ended(zone.exit),
            Some(_) => {}
            None => *state = State::Sent,
        }
    }

    fn next(&mut self, state: State) -> String {
        // Several commands written into the field become steps of their own.
        let mut steps: VecDeque<String> = split(&self.text).into();
        let now = steps.pop_front().unwrap_or_default();
        while let Some(step) = steps.pop_back() { self.waiting.push_front(step); }
        self.past.push((now.clone(), state));
        self.text = self.waiting.pop_front().unwrap_or_default();
        self.focus = true;
        now
    }

    pub fn bar(&mut self, ui: &mut Ui, shell: Shell) -> Output {
        let t = Tokens::get(ui.ctx());
        let mut out = Output::default();
        let now = split(&self.text).len();
        let total = self.past.len() + now + self.waiting.len();
        ui.horizontal(|ui| {
            if total > 1 && now > 0 { ui.strong(tr!("Command {} of {total}", self.past.len() + 1, total)); }
            else { ui.strong(if now == 0 && !self.past.is_empty() { tr("All commands are done") } else { tr("Next command") }); }
            if let Some((text, state)) = self.past.last() {
                let (mark, color) = match state {
                    State::Skipped => (tr("the last one was skipped").to_owned(), t.text_dim),
                    State::Sent => (tr("the last one was sent").to_owned(), t.text_dim),
                    State::Running(_) => (tr("the last one is running…").to_owned(), t.accent),
                    State::Ended(Some(0)) => (tr("the last one succeeded").to_owned(), t.accent),
                    State::Ended(Some(code)) => (tr!("the last one failed with exit status {code}", code), t.danger),
                    State::Ended(None) => (tr("the last one ended").to_owned(), t.text_dim),
                };
                ui.label(RichText::new(mark).color(color)).on_hover_text(text);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                out.close = crate::automation::named(ui.add(Button::icon(icons::XMARK, tr("Close prepared commands"))), "command_steps.bar.close_prepared_commands").clicked();
                if crate::automation::named(ui.add_enabled(now > 0 && total > 1, Button::new(icons::ARROW_RIGHT, tr("Skip"))), "command_steps.bar.skip").clicked() { self.next(State::Skipped); }
                let ready = now > 0 && matches!(shell, Shell::Ready | Shell::Unknown);
                let why = match shell {
                    _ if now == 0 => tr("Write a command first."),
                    Shell::Busy => tr("The last command is still running."),
                    _ => tr("A program has the whole terminal. Leave it first."),
                };
                if crate::automation::named(ui.add_enabled(ready, dialogs::primary(ui, icons::PLAY, tr("Run"))), "command_steps.bar.run").on_disabled_hover_text(why).clicked() {
                    out.run = Some(self.next(State::Sent));
                }
            });
        });
        let rows = self.text.lines().count().clamp(1, 6);
        let field = ui.add(egui::TextEdit::multiline(&mut self.text).font(egui::TextStyle::Monospace).desired_rows(rows)
            .desired_width(f32::INFINITY).hint_text(tr("Write the next command here. Nothing is sent until you click Run.")));
        ui.ctx().accesskit_node_builder(field.id, |node| node.set_label(tr("Prepared command")));
        crate::automation::mark(&field, "command_steps.text");
        if std::mem::take(&mut self.focus) { field.request_focus(); }
        if std::mem::take(&mut self.at_start) {
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), field.id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(0))));
            state.store(ui.ctx(), field.id);
        }
        if !self.waiting.is_empty() {
            egui::ScrollArea::vertical().id_salt("prepared-commands").max_height(54.0).show(ui, |ui| {
                for step in &self.waiting {
                    ui.add(egui::Label::new(RichText::new(step.lines().next().unwrap_or_default()).monospace().color(t.text_dim)).truncate())
                        .on_hover_text(step);
                }
            }).anchor(ui, "command_steps.list");
        }
        ui.separator();
        out
    }
}

/// Every line as one argument for bash, so that spaces, `$` and quotes in it mean nothing.
fn arguments(lines: &str) -> String {
    lines.lines().map(str::trim).filter(|line| !line.is_empty()).map(|line| format!("'{}'", line.replace('\'', r"'\''"))).collect::<Vec<_>>().join(" ")
}

/// Cut a script into commands that can be run on their own. A loop, a function, a
/// here-document or a line continued with `\` stays in one piece.
pub fn split(text: &str) -> Vec<String> {
    let mut steps = Vec::new();
    let mut step: Vec<&str> = Vec::new();
    let mut state = Parse::default();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let plain = line.trim();
        if step.is_empty() && (plain.is_empty() || plain.starts_with('#')) { continue; }
        step.push(line);
        if state.line(line) {
            steps.push(step.join("\n").trim().to_owned());
            step.clear();
            state = Parse::default();
        }
    }
    if !step.is_empty() { steps.push(step.join("\n").trim().to_owned()); }
    steps
}

#[derive(Default)]
struct Parse {
    quote: Option<char>,
    /// Open `if`, `for`, `{`, `(` and the like.
    depth: usize,
    parens: usize,
    documents: VecDeque<(String, bool)>,
}

impl Parse {
    /// Take in one more line; true when the command is complete with it.
    fn line(&mut self, line: &str) -> bool {
        if let Some((end, tabs)) = self.documents.front() {
            if (if *tabs { line.trim_start_matches('\t') } else { line }) == end { self.documents.pop_front(); }
            return self.documents.is_empty() && self.quote.is_none() && self.depth + self.parens == 0;
        }
        let chars: Vec<char> = line.chars().collect();
        let (mut i, mut word, mut first, mut goes_on) = (0, String::new(), true, false);
        // The words that open and close blocks count only where a command can start.
        let end_word = |word: &mut String, first: &mut bool, depth: &mut usize| {
            if word.is_empty() { return; }
            if *first {
                match word.as_str() {
                    "if" | "for" | "while" | "until" | "case" | "select" | "{" => *depth += 1,
                    "fi" | "done" | "esac" | "}" => *depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            *first = *first && matches!(word.as_str(), "if" | "while" | "until" | "then" | "do" | "else" | "elif" | "{" | "!");
            word.clear();
        };
        while i < chars.len() {
            let c = chars[i];
            if let Some(quote) = self.quote {
                if c == '\\' && quote != '\'' { i += 1; } else if c == quote { self.quote = None; }
                i += 1;
                continue;
            }
            if c == '#' && word.is_empty() { break; }
            if !c.is_whitespace() { goes_on = false; }
            match c {
                '\\' if i + 1 == chars.len() => { goes_on = true; }
                '\\' => { word.push('x'); i += 1; }
                '\'' | '"' | '`' => { self.quote = Some(c); word.push('x'); }
                '$' if chars.get(i + 1) == Some(&'{') => {
                    word.push('x');
                    while i < chars.len() && chars[i] != '}' { i += 1; }
                }
                '<' if chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') => { end_word(&mut word, &mut first, &mut self.depth); i += 2; }
                '<' if chars.get(i + 1) == Some(&'<') && self.parens == 0 => {
                    end_word(&mut word, &mut first, &mut self.depth);
                    i += 2;
                    let tabs = chars.get(i) == Some(&'-');
                    if tabs { i += 1; }
                    while chars.get(i) == Some(&' ') { i += 1; }
                    let end: String = chars[i.min(chars.len())..].iter().take_while(|c| !c.is_whitespace() && !matches!(c, ';' | '|' | '&' | '>' | ')')).collect();
                    i += end.chars().count();
                    let end = end.replace(['\'', '"', '\\'], "");
                    if !end.is_empty() { self.documents.push_back((end, tabs)); }
                    continue;
                }
                '(' => { end_word(&mut word, &mut first, &mut self.depth); self.parens += 1; first = true; }
                // In `case` a pattern ends with a bracket that nothing opened.
                ')' => { end_word(&mut word, &mut first, &mut self.depth); self.parens = self.parens.saturating_sub(1); first = true; }
                ';' | '&' | '|' => {
                    end_word(&mut word, &mut first, &mut self.depth);
                    first = true;
                    goes_on = c == '|' || c == '&' && i > 0 && chars[i - 1] == '&';
                }
c if c.is_whitespace() => end_word(&mut word, &mut first, &mut self.depth),
                c => word.push(c),
            }
            i += 1;
        }
        end_word(&mut word, &mut first, &mut self.depth);
        !goes_on && self.quote.is_none() && self.documents.is_empty() && self.depth + self.parens == 0
    }
}

/// The names in `{{name}}`, once each, in the order they appear.
pub fn parameters(command: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut rest = command;
    while let Some((_, after)) = rest.split_once("{{") {
        let Some((name, tail)) = after.split_once("}}") else { break; };
        let name = name.trim();
        // `{{ .Names }}` is a Go template, as in `docker ps --format`.
        let own = !name.is_empty() && name.chars().count() <= 40 && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '));
        if own && !names.iter().any(|n| n == name) { names.push(name.to_owned()); }
        rest = if own { tail } else { after };
    }
    names
}

pub fn fill(command: &str, values: &[(String, String)]) -> String {
    let (mut out, mut rest) = (String::new(), command);
    while let Some((before, after)) = rest.split_once("{{") {
        out.push_str(before);
        match after.split_once("}}").and_then(|(name, tail)| Some((values.iter().find(|(n, _)| n == name.trim())?, tail))) {
            Some(((_, value), tail)) => { out.push_str(value); rest = tail; }
            None => { out.push_str("{{"); rest = after; }
        }
    }
    out + rest
}

/// Asks for what a snippet leaves open.
pub struct Question { command: String, run: bool, values: Vec<(String, String)>, focus: bool }

impl Question {
    pub fn about(command: &str, run: bool) -> Option<Self> {
        let values: Vec<_> = parameters(command).into_iter().map(|name| (name, String::new())).collect();
        (!values.is_empty()).then(|| Self { command: command.to_owned(), run, values, focus: true })
    }

    /// Some(None): given up; Some(Some(..)): the finished command and whether to run it.
    pub fn ui(&mut self, ctx: &egui::Context, id: egui::Id) -> Option<Option<(String, bool)>> {
        let (mut open, mut go, mut cancel) = (true, false, false);
        dialogs::Dialog::new(tr("Fill in the snippet")).id(id).open(&mut open).default_width(480.0).show(ctx, |ui| {
            let ready = self.values.iter().all(|(_, value)| !value.trim().is_empty());
            for (index, (name, value)) in self.values.iter_mut().enumerate() {
                let field = dialogs::field(ui, name.as_str(), |ui, label| crate::automation::field(ui.text_edit_singleline(value), &format!("snippet.value.{}", index + 1)).labelled_by(label));
                if index == 0 && std::mem::take(&mut self.focus) { field.request_focus(); }
                go |= ready && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            ui.add(egui::Label::new(RichText::new(fill(&self.command, &self.values)).monospace()).wrap());
            let text = if self.run { tr("Run") } else { tr("Insert") };
            let (yes, no) = dialogs::confirm(ui, dialogs::primary(ui, if self.run { icons::PLAY } else { icons::CODE }, text), ready);
            go |= yes.clicked();
            cancel = no.clicked();
        });
        if go { return Some(Some((fill(&self.command, &self.values), self.run))); }
        (cancel || !open).then_some(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_lines_become_arguments_behind_the_cursor() {
        assert_eq!(arguments("a b.txt\r\n\n  it's $HOME; rm -rf /  \n-n"), r"'a b.txt' 'it'\''s $HOME; rm -rf /' '-n'");
        let mut h = egui_kittest::Harness::builder().with_size([700.0, 300.0]).build_ui_state(|ui, steps: &mut CommandSteps| {
            crate::theme::install_fonts(ui.ctx());
            steps.bar(ui, Shell::Ready);
        }, CommandSteps::default());
        h.state_mut().start_arguments("one\ntwo words");
        h.run_steps(3);
        h.event(egui::Event::Text("ls -l".into()));
        h.run_steps(2);
        assert_eq!(h.state().text, "ls -l 'one' 'two words'");
        assert_eq!(split(&h.state().text).len(), 1, "it is one command");
    }

    #[test]
    fn a_script_is_cut_only_between_whole_commands() {
        let script = "# note\napt update\n\nfor f in *.log; do\n  gzip \"$f\"\ndone\ncat > a <<'EOF'\nif x\nEOF\n\
            echo one \\\n  two\nps aux |\n  grep x && # why\n  true\nmsg='a\nb'\ncase $x in\n a) y ;;\nesac\nf() {\n  echo ${a#b}\n}\necho done if\n(cd /tmp\nls)\nlast";
        assert_eq!(split(script), [
            "apt update", "for f in *.log; do\n  gzip \"$f\"\ndone", "cat > a <<'EOF'\nif x\nEOF", "echo one \\\n  two",
            "ps aux |\n  grep x && # why\n  true", "msg='a\nb'", "case $x in\n a) y ;;\nesac", "f() {\n  echo ${a#b}\n}",
            "echo done if", "(cd /tmp\nls)", "last",
        ]);
        assert_eq!(split("echo 'open\nrest"), ["echo 'open\nrest"], "an unfinished command stays whole");
        assert!(split(" \n# only a note\n").is_empty());
    }

    #[test]
    fn several_lines_in_the_field_become_steps_and_results_are_followed() {
        let mut steps = CommandSteps::default();
        steps.start("one\ntwo\nthree");
        assert_eq!(steps.text, "one");
        steps.text = "one\nand a half".into();
        assert_eq!(steps.next(State::Sent), "one");
        assert_eq!((steps.text.as_str(), steps.waiting.len()), ("and a half", 2));
        steps.sent(Some(7));
        let zone = |end, exit| crate::shell_integration::Zone { prompt_row: 7, command_row: Some(7), output_start: Some(8), output_end: end, exit };
        steps.follow(&[zone(None, None)]);
        assert_eq!(steps.past[0].1, State::Running(7));
        steps.follow(&[zone(Some(9), Some(2))]);
        assert_eq!(steps.past[0].1, State::Ended(Some(2)));
    }

    #[test]
    fn only_named_places_of_a_snippet_are_asked_for() {
        let command = "systemctl restart {{service}} && journalctl -u {{ service }} -n {{lines}}; docker ps --format '{{.Names}} {{json .}}'";
        assert_eq!(parameters(command), ["service", "lines"]);
        let values = [("service".to_owned(), "nginx".to_owned()), ("lines".to_owned(), "{{service}}".to_owned())];
        assert_eq!(fill(command, &values), "systemctl restart nginx && journalctl -u nginx -n {{service}}; docker ps --format '{{.Names}} {{json .}}'");
        assert!(Question::about("uptime", true).is_none());
    }
}
