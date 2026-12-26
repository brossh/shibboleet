//! One text in the output of all open terminals. Only what Shibboleet has received
//! already is searched; nothing is asked from the servers.

use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;
use crate::buttons::Button;
use crate::scrollback_search::SearchQuery;
use crate::{dialogs, icons};

const PER_TERMINAL: usize = 300;

struct Place { terminal: String, row: i64, line: String }

struct Terminal { title: String, places: Vec<Place>, more: bool }

#[derive(Default)]
pub(super) struct FindAll {
    open: bool,
    focus: bool,
    query: SearchQuery,
    searched: Option<(String, usize)>,
    found: Vec<Terminal>,
    gone: bool,
}

impl BrosshApp {
    pub(super) fn open_find_all(&mut self, text: String) {
        self.find_all = FindAll { open: true, focus: true, query: SearchQuery { text, case_sensitive: false }, ..Default::default() };
        self.find_in_terminals();
    }

    fn find_in_terminals(&mut self) {
        let find = &mut self.find_all;
        find.found.clear();
        find.gone = false;
        find.searched = None;
        if find.query.text.trim().is_empty() { return; }
        let mut terminals = 0;
        for window in &mut self.windows {
            let title = window.tab_label();
            window.for_each_terminal(|tab| {
                terminals += 1;
                let terminal = tab.terminal_id().to_owned();
                let (lines, more) = tab.find_in_output(&find.query, PER_TERMINAL);
                if lines.is_empty() { return; }
                let places = lines.into_iter().map(|(row, line)| Place { terminal: terminal.clone(), row, line }).collect();
                find.found.push(Terminal { title: title.clone(), places, more });
            });
        }
        find.searched = Some((find.query.text.clone(), terminals));
    }

    pub(super) fn find_all_window(&mut self, ctx: &egui::Context) {
        if !self.find_all.open { return; }
        let t = Tokens::get(ctx);
        let find = &mut self.find_all;
        let (mut open, mut search, mut close, mut go) = (true, false, false, None);
        dialogs::Dialog::new(tr("Find in all terminals")).id(egui::Id::unique("find-all")).open(&mut open).default_width(560.0)
            // To the right: the lines of the terminal stay readable from their beginning.
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-24.0, -48.0)).show(ctx, |ui| {
            dialogs::description(ui, tr("Searches the output that is in the open terminals now, not the servers."));
            ui.horizontal(|ui| {
                let field = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut find.query.text).hint_text(tr("A request number, an address, a file…")).desired_width((ui.available_width() - 220.0).max(120.0))), "find_all.query");
                ui.ctx().accesskit_node_builder(field.id, |node| node.set_label(tr("Text to find")));
                if std::mem::take(&mut find.focus) { field.request_focus(); }
                search |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                search |= crate::automation::check(crate::classic::checkbox(ui, &mut find.query.case_sensitive, tr("Match case")), "app.find_all.find_all_window.case_sensitive").changed();
                search |= crate::automation::named(ui.add_enabled(!find.query.text.trim().is_empty(), Button::new(icons::MAGNIFYING_GLASS, tr("Find"))), "app.find_all.find_all_window.find").clicked();
            });
            if let Some((text, terminals)) = &find.searched {
                let lines: usize = find.found.iter().map(|f| f.places.len()).sum();
                ui.colored_label(t.text_dim, tr!("“{}”: {} in {} of {}", text, tr!("{n} line" | "{n} lines" % lines), find.found.len(), tr!("{n} terminal" | "{n} terminals" % *terminals)));
            }
            if find.gone { crate::automation::problem(&ui.colored_label(t.warning, tr("This line is not in the terminal any more. Search again."))); }
            let height = (ui.ctx().content_rect().height() - 280.0).clamp(100.0, 480.0);
            egui::ScrollArea::vertical().id_salt("find-all-lines").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().button_padding.y = 1.0;
                ui.spacing_mut().interact_size.y = 20.0;
                ui.spacing_mut().item_spacing.y = 1.0;
                for (index, terminal) in find.found.iter().enumerate() {
                    ui.push_id(index, |ui| {
                        let lines = tr!("{n} line" | "{n} lines" % terminal.places.len());
                        let title = if terminal.more { tr!("{} · the last {lines}", terminal.title, lines) } else { format!("{} · {lines}", terminal.title) };
                        let list = egui::CollapsingHeader::new(title).default_open(find.found.len() <= 6 || terminal.places.len() <= 20).show(ui, |ui| {
                            for place in &terminal.places {
                                let row = crate::automation::named(ui.add(egui::Button::selectable(false, egui::RichText::new(&place.line).monospace()).truncate()), &format!("find_all.match.{:x}", crate::automation::key((&place.terminal, place.row))));
                                if row.on_hover_text(&place.line).clicked() { go = Some((place.terminal.clone(), place.row, place.line.clone())); }
                            }
                        });
                        crate::automation::mark(&list.header_response, &format!("find_all.terminal.{:x}", crate::automation::key(&terminal.places.first().map(|place| &place.terminal))));
                    });
                }
            }).anchor(ui, "find_all.list");
            dialogs::footer(ui, |ui| close = crate::automation::named(ui.add(dialogs::secondary(tr("Close"))), "app.find_all.find_all_window.close").clicked());
        });
        if search { self.find_in_terminals(); }
        if let Some((terminal, row, line)) = go { self.go_to_line(ctx, &terminal, row, &line); }
        if !open || close { self.find_all = FindAll::default(); }
    }

    #[cfg(test)]
    pub(super) fn find_all_gone(&self) -> bool { self.find_all.gone }

    /// The window stays open, so that the next line is one click away.
    fn go_to_line(&mut self, ctx: &egui::Context, terminal: &str, row: i64, line: &str) {
        let query = self.find_all.query.clone();
        let place = self.windows.iter_mut().position(|w| w.has_terminal(terminal));
        let Some(window) = place.map(|at| &mut self.windows[at]) else { self.find_all.gone = true; return; };
        let shown = window.focus_terminal(terminal).is_some_and(|tab| tab.show_found(ctx, query, row, line));
        self.find_all.gone = !shown;
        let (id, detached) = (window.viewport, window.detached);
        if detached { ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus); } else { self.activate_workspace(ctx, Some(id)); }
        ctx.request_repaint();
    }
}
