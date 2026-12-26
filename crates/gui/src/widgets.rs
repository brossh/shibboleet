

use crate::i18n::tr;
use egui::{CornerRadius, Frame, Margin, RichText, Stroke, Ui};

use crate::theme::{self, Tokens};


/// Read-only command and output wells inside dialogs.
pub(crate) fn command_well(ui: &mut Ui, t: &Tokens, content: impl FnOnce(&mut Ui)) {
    let panel = Frame::new()
        .fill(t.field)
        .corner_radius(0.0)
        .inner_margin(6.0)
        .show(ui, content);
    crate::classic::bevel(ui, panel.response.rect, true);
}

pub fn card(t: &Tokens) -> Frame {
    Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.card_border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(8))
}


pub fn strip(fill: egui::Color32) -> Frame {
    Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(6, 4))
}


pub fn caption(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(
        RichText::new(text.to_uppercase())
            .font(theme::semibold(10.5))
            .color(t.text_faint),
    );
}


/// The mark of a server where mistakes are costly.
pub fn protected_badge(ui: &mut Ui, t: &Tokens) {
    let text = RichText::new("PROTECTED").font(theme::semibold(10.5)).color(egui::Color32::WHITE);
    Frame::new().fill(t.danger).corner_radius(CornerRadius::same(0)).inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| ui.add(egui::Label::new(text).selectable(false)))
        .inner.on_hover_text(tr("Protected server: Shibboleet asks before dangerous commands. Change it in the profile, Options."));
}

/// Text of a command or a file; lines of a difference are coloured.
pub fn difference(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    let diff = text.contains("@@ ");
    ui.spacing_mut().item_spacing.y = 0.0;
    for line in crate::core::command_risk::display_all(text).lines() {
        let color = match line.as_bytes().first() {
            Some(b'+') if diff => egui::Color32::from_rgb(0x3f, 0xb9, 0x50),
            Some(b'-') if diff => t.danger,
            Some(b'@') if diff => t.text_dim,
            _ => t.text,
        };
        ui.add(egui::Label::new(RichText::new(line).monospace().color(color)).wrap());
    }
}

/// Says in a question about a protected server which one it is.
pub fn protected_line(ui: &mut Ui, server: &str) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal_wrapped(|ui| { protected_badge(ui, &t); ui.label(RichText::new(server).strong().color(t.danger)); });
}

pub fn status_dot(ui: &mut Ui, color: egui::Color32, text: impl Into<String>) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 0, color);
        crate::classic::bevel(ui, r, true);
        ui.label(text.into());
    });
}


pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}


pub fn format_time(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}


pub fn mode_string(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}




/// A checkbox inside a menu. egui drops every outline there, which leaves an
/// unticked box almost invisible.
pub fn menu_checkbox(ui: &mut Ui, checked: &mut bool, label: &str) -> egui::Response {
    let border = egui::Stroke::new(1.0, Tokens::get(ui.ctx()).field_border);
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.bg_stroke = border;
        widgets.hovered.bg_stroke = border;
        crate::classic::checkbox(ui, checked, label)
    })
    .inner
}

/// Hint in the middle of an empty table; the grid lines stop around it.
pub fn table_hint(ui: &Ui, at: egui::Pos2, text: &str, color: egui::Color32) {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::proportional(12.0), color);
    let rect = egui::Align2::CENTER_CENTER.anchor_size(at, galley.size());
    ui.painter().rect_filled(rect.expand2(egui::vec2(8.0, 2.0)), 0.0, Tokens::get(ui.ctx()).field);
    ui.painter().galley(rect.min, galley, color);
}

/// Caption of a form row, as wide as the others so that the fields line up.
pub fn form_label(ui: &mut Ui, text: &str) -> egui::Id {
    const WIDTH: f32 = 104.0;
    ui.allocate_ui_with_layout(
        egui::vec2(WIDTH, ui.spacing().interact_size.y),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(WIDTH);
            ui.label(text).id
        },
    )
    .inner
}

pub fn group_box<R>(
    ui: &mut Ui,
    title: &str,
    _behind: egui::Color32,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let t = Tokens::get(ui.ctx());
    let group = card(&t).fill(t.card).inner_margin(Margin::same(6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !title.is_empty() {
            ui.label(RichText::new(title).font(crate::dialogs::section_font(ui.ctx())).color(t.accent));
            ui.add_space(1.0);
        }
        add(ui)
    });
    crate::classic::group(ui, group.response.rect);
    group.inner
}



pub fn group_box_check<R>(
    ui: &mut Ui,
    path: &str,
    title: &str,
    checked: &mut bool,
    enabled: bool,
    why: &str,
    _behind: egui::Color32,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let t = Tokens::get(ui.ctx());
    let group = card(&t).fill(t.card).inner_margin(Margin::same(6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        crate::automation::check(ui.add_enabled(enabled, crate::classic::check_widget(checked,
            RichText::new(title).font(crate::dialogs::section_font(ui.ctx())))), path)
            .on_disabled_hover_text(why);
        ui.add_space(1.0);
        add(ui)
    });
    crate::classic::group(ui, group.response.rect);
    group.inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MiB");
    }

    #[test]
    fn times() {
        assert_eq!(format_time(0), "1970-01-01 00:00");
        assert_eq!(format_time(951_782_400), "2000-02-29 00:00");
        assert_eq!(format_time(1_791_590_400 + 3_660), "2026-10-10 01:01");
    }

    #[test]
    fn modes() {
        assert_eq!(mode_string(0o755), "rwxr-xr-x");
        assert_eq!(mode_string(0o640), "rw-r-----");
    }
}
