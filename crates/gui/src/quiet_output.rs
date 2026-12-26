//! A copy of the output of a terminal without what repeats. The terminal itself
//! stays as it is, and what was hidden is always counted.

use crate::automation::Area as _;
use crate::i18n::tr;
use crate::buttons::Button;
use crate::theme::Tokens;
use crate::{dialogs, icons};
use regex::Regex;
use std::sync::LazyLock;

static TIME_IN_FRONT: LazyLock<Regex> = LazyLock::new(|| Regex::new(concat!(
    r"^\s*[\[(]?(?:",
    r"\d{4}[-/]\d\d[-/]\d\d(?:[T ,]+\d\d:\d\d(?::\d\d)?(?:[.,]\d+)?)?(?:\s?(?:Z|UTC|[+-]\d\d:?\d\d))?",
    r"|(?:(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun),?\s+)?(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+\d{1,2}(?:\s+\d{4})?\s+\d\d:\d\d(?::\d\d)?(?:[.,]\d+)?",
    r"|\d\d:\d\d:\d\d(?:[.,]\d+)?",
    r"|\s*\d+\.\d{6}",
    r")[\])]?\s+")).unwrap());

/// What differs between lines that say the same. Short numbers stay: 200 and 500
/// are not the same answer of a web server.
static CHANGES: LazyLock<Regex> = LazyLock::new(|| Regex::new(concat!(
    r"\d{4}-\d\d-\d\d(?:[T ]\d\d:\d\d(?::\d\d)?(?:[.,]\d+)?)?(?:Z|[+-]\d\d:?\d\d)?",
    r"|\b\d\d:\d\d:\d\d(?:[.,]\d+)?\b",
    r"|\b[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\b",
    r"|\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b",
    r"|\b0x[0-9a-fA-F]+\b",
    r"|\b\d+(?:\.\d+)?\s?(?:ns|us|µs|ms|s|sec|seconds|B|kB|KB|MB|GB|KiB|MiB|GiB)\b",
    r"|\[\d+\]",
    r"|\b(?:[0-9]+[a-f]|[a-f]+[0-9])[0-9a-f]{6,}\b",
    r"|\b\d{4,}\b")).unwrap());

/// The line without the time it begins with.
fn without_time(line: &str) -> &str { TIME_IN_FRONT.find(line).map_or(line, |m| &line[m.end()..]).trim_end() }

/// What all lines "like this" have in common.
fn pattern(line: &str) -> String { CHANGES.replace_all(without_time(line), "…").into_owned() }

struct Hidden { pattern: String, example: String, lines: usize }

/// A line that is shown, and how many of the same follow it at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shown { first: usize, last: usize, times: usize }

pub struct QuietOutput {
    title: String,
    lines: Vec<String>,
    patterns: Vec<String>,
    hidden: Vec<Hidden>,
    shown: Vec<Shown>,
    selected: Option<usize>,
}

impl QuietOutput {
    pub fn new(title: String, lines: Vec<String>) -> Self {
        let patterns = lines.iter().map(|line| pattern(line)).collect();
        let mut out = Self { title, lines, patterns, hidden: Vec::new(), shown: Vec::new(), selected: None };
        out.sort_out();
        out
    }

    fn sort_out(&mut self) {
        for hidden in &mut self.hidden { hidden.lines = 0; }
        self.shown.clear();
        self.selected = None;
        for (at, line) in self.lines.iter().enumerate() {
            if let Some(hidden) = self.hidden.iter_mut().find(|h| h.pattern == self.patterns[at]) {
                hidden.lines += 1;
                continue;
            }
            match self.shown.last_mut() {
                // Only lines that stand next to each other: a hidden one in between counts too.
                Some(last) if last.last + 1 == at && without_time(&self.lines[last.first]) == without_time(line) => { last.last = at; last.times += 1; }
                _ => self.shown.push(Shown { first: at, last: at, times: 1 }),
            }
        }
    }

    fn hide(&mut self, line: usize) {
        self.hidden.push(Hidden { pattern: self.patterns[line].clone(), example: without_time(&self.lines[line]).trim().to_owned(), lines: 0 });
        self.sort_out();
    }

    fn text(&self) -> String {
        self.shown.iter().map(|s| match s.times { 1 => format!("{}\n", self.lines[s.first]), n => format!("{}  × {n}\n", self.lines[s.first]) }).collect()
    }

    /// Returns false when the window was closed.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        let t = Tokens::get(ctx);
        let (mut open, mut hide, mut back, mut close) = (true, None, None, false);
        dialogs::Dialog::new(tr("Output without repeats")).id(egui::Id::unique("quiet-output")).open(&mut open).default_width(820.0).show(ctx, |ui| {
            dialogs::description(ui, tr("A copy of what the terminal shows now; the terminal itself does not change. Equal lines in a row are shown once, whatever time they begin with."));
            let hidden: usize = self.hidden.iter().map(|h| h.lines).sum();
            ui.horizontal_wrapped(|ui| {
                ui.strong(&self.title);
                ui.colored_label(t.text_dim, tr!("{} of {} shown, {hidden} hidden", tr!("{n} line" | "{n} lines" % self.lines.len() - hidden), self.lines.len(), hidden));
            });
            ui.horizontal(|ui| {
                if crate::automation::named(ui.add_enabled(self.selected.is_some(), Button::new(icons::XMARK, tr("Hide lines like this"))), "quiet.hide")
                    .on_hover_text(tr("The same words with other times, addresses, long numbers and durations. Short numbers such as 200 and 500 have to agree."))
                    .on_disabled_hover_text(tr("Click a line first.")).clicked() { hide = self.selected; }
                if crate::automation::named(ui.add(Button::new(icons::COPY, tr("Copy what is left"))), "quiet_output.copy_what_is_left").clicked() { ui.ctx().copy_text(self.text()); }
            });
            if !self.hidden.is_empty() {
                egui::ScrollArea::vertical().id_salt("quiet-hidden").max_height(76.0).show(ui, |ui| {
                    for (index, h) in self.hidden.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if crate::automation::named(ui.add(Button::new(icons::ROTATE, tr("Show again"))), &format!("quiet.show_again.{}", index + 1)).clicked() { back = Some(index); }
                            ui.add(egui::Label::new(egui::RichText::new(format!("{} × {}", h.lines, h.example)).color(t.text_dim)).truncate()).on_hover_text(&h.pattern);
                        });
                    }
                }).anchor(ui, "quiet.hidden");
            }
            let height = (ui.ctx().content_rect().height() - 380.0).clamp(120.0, 460.0);
            egui::Frame::new().fill(t.field).inner_margin(6).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("quiet-lines").max_height(height).auto_shrink([false, false]).show_rows(ui, 18.0, self.shown.len(), |ui, rows| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.spacing_mut().button_padding = egui::vec2(4.0, 0.0);
                    ui.spacing_mut().interact_size.y = 18.0;
                    for shown in &self.shown[rows] {
                        ui.horizontal(|ui| {
                            ui.set_height(18.0);
                            if shown.times > 1 {
                                ui.colored_label(t.accent, format!("× {}", shown.times)).on_hover_text(tr!("The last one: {}", self.lines[shown.last]));
                            }
                            let line = &self.lines[shown.first];
                            let row = crate::automation::named(ui.add(egui::Button::selectable(self.selected == Some(shown.first), egui::RichText::new(line).monospace()).truncate()), &format!("quiet.line.{}", shown.first));
                            if row.clicked() || row.secondary_clicked() { self.selected = Some(shown.first); }
                            row.context_menu(|ui| {
                                if crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Hide lines like this"))), "quiet.hide_similar").clicked() { hide = Some(shown.first); ui.close(); }
                                if crate::automation::named(ui.add(Button::new(icons::COPY, tr("Copy this line"))), "quiet_output.copy_this_line").clicked() { ui.ctx().copy_text(line.clone()); ui.close(); }
                            });
                        });
                    }
                }).anchor(ui, "quiet.list");
            });
            dialogs::footer(ui, |ui| close = crate::automation::named(ui.add(dialogs::secondary(tr("Close"))), "quiet_output.close").clicked());
        });
        if let Some(line) = hide { self.hide(line); }
        if let Some(index) = back { self.hidden.remove(index); self.sort_out(); }
        open && !close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(lines: &[&str]) -> QuietOutput { QuietOutput::new("web".into(), lines.iter().map(|l| l.to_string()).collect()) }
    fn seen(q: &QuietOutput) -> Vec<(&str, usize)> { q.shown.iter().map(|s| (q.lines[s.first].as_str(), s.times)).collect() }

    #[test]
    fn equal_lines_in_a_row_fold_and_others_stay() {
        let q = output(&["2026-12-23 10:00:01 waiting for db", "2026-12-23 10:00:02 waiting for db", "[10:00:03] waiting for db", "2026-12-23 10:00:04 connected", "Dec 23 10:00:05 waiting for db", "retry 1", "retry 2"]);
        assert_eq!(seen(&q), [("2026-12-23 10:00:01 waiting for db", 3), ("2026-12-23 10:00:04 connected", 1), ("Dec 23 10:00:05 waiting for db", 1), ("retry 1", 1), ("retry 2", 1)]);
        assert!(q.text().starts_with("2026-12-23 10:00:01 waiting for db  × 3\n"));
    }

    #[test]
    fn like_this_never_covers_another_answer() {
        let mut q = output(&[
            "10:00:01 10.0.0.5:41234 GET /health 200 12ms", "10:00:02 10.0.0.9:50001 GET /health 200 7ms",
            "10:00:03 10.0.0.9:50002 GET /health 500 7ms", "10:00:04 10.0.0.9:50003 GET /login 200 7ms", "10:00:05 10.0.0.7:1 GET /health 200 1ms"]);
        q.hide(0);
        assert_eq!(seen(&q).iter().map(|s| &s.0[..8]).collect::<Vec<_>>(), ["10:00:03", "10:00:04"]);
        assert_eq!(q.hidden[0].lines, 3);
        q.hidden.clear();
        q.sort_out();
        assert_eq!(q.shown.len(), 5);
        for (a, b) in [("job 48213 done", "job 48214 done"), ("sshd[12]: closed", "sshd[7]: closed"), ("commit 3fa9c1d27b", "commit a91b22c0de")] { assert_eq!(pattern(a), pattern(b)); }
        for (a, b) in [("exit status 0", "exit status 1"), ("deleted", "defaced")] { assert_ne!(pattern(a), pattern(b)); }
    }

    #[test]
    fn a_line_is_hidden_and_shown_again_in_the_window() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder().with_size([1000.0, 800.0]).build_ui_state(|ui, q: &mut QuietOutput| {
            crate::theme::install_fonts(ui.ctx());
            q.show(&ui.ctx().clone());
        }, output(&["10:00:01 tick", "10:00:02 disk full", "10:00:03 tick"]));
        h.run_steps(3);
        h.get_by_label("10:00:01 tick").click();
        h.run_steps(3);
        h.get_by_label("Hide lines like this").click();
        h.run_steps(3);
        assert!(h.query_by_label("10:00:03 tick").is_none());
        h.get_by_label("10:00:02 disk full");
        h.get_by_label("1 line of 3 shown, 2 hidden");
        h.get_by_label("Show again").click();
        h.run_steps(3);
        h.get_by_label("10:00:03 tick");
    }
}
