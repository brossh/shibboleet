//! One line above the terminal: what changed on the server since the last visit.

use crate::automation::Area as _;
use crate::i18n::{mark, tr};
use std::sync::Arc;

use chrono::{Datelike, DateTime, Local, TimeZone};
use egui::{RichText, Ui};

use crate::buttons::Button;
use crate::core::visits::News;
use crate::theme::Tokens;
use crate::{dialogs, icons};

const DAYS: [&str; 7] = [mark("Monday"), mark("Tuesday"), mark("Wednesday"), mark("Thursday"), mark("Friday"), mark("Saturday"), mark("Sunday")];
/// As they stand after the day: `12 November`.
const MONTHS: [&str; 12] = [mark("January"), mark("February"), mark("March"), mark("April"), mark("May"), mark("June"), mark("July"), mark("August"), mark("September"), mark("October"), mark("November"), mark("December")];

/// `today 14:02`, `Friday`, `12 November`.
fn since(then: DateTime<Local>, now: DateTime<Local>) -> String {
    match (now.date_naive() - then.date_naive()).num_days() {
        ..=0 => then.format(tr("today %H:%M")).to_string(),
        1 => then.format(tr("yesterday %H:%M")).to_string(),
        2..=6 => tr(DAYS[then.weekday().num_days_from_monday() as usize]).to_owned(),
        _ if then.year() == now.year() => format!("{} {}", then.day(), tr(MONTHS[then.month0() as usize])),
        _ => format!("{} {} {}", then.day(), tr(MONTHS[then.month0() as usize]), then.year()),
    }
}

fn when(news: &News) -> String {
    let now = Local::now();
    since(Local.timestamp_opt(news.since, 0).single().unwrap_or(now), now)
}

/// Whether the person has read it.
pub fn bar(ui: &mut Ui, news: &Arc<News>, details: &mut bool) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut read = false;
    egui::Frame::new().fill(t.card).corner_radius(0.0).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // One line, whatever happened: the buttons first, the text gets the rest.
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ui.spacing().interact_size.y), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            read = crate::automation::named(ui.add(Button::icon(icons::XMARK, tr("I have seen this"))), "visit_ui.bar.i_have_seen_this").clicked();
            if crate::automation::named(ui.add(Button::new(icons::LIST, tr("Show"))), "visit_ui.bar.show").clicked() { *details = true; }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let font = egui::TextStyle::Body.resolve(ui.style());
                let mut line = egui::text::LayoutJob::default();
                let mut add = |text: String, color| line.append(&text, 0.0, egui::TextFormat::simple(font.clone(), color));
                add(tr!("Since {}:  ", when(news)), t.text_dim);
                for (index, item) in news.items.iter().enumerate() {
                    if index > 0 { add(", ".into(), t.text); }
                    add(crate::i18n::shown(&item.short), if item.warn { t.warning } else { t.text });
                }
                ui.add(egui::Label::new(line).truncate());
            });
        });
    });
    read
}

pub fn window(ctx: &egui::Context, id: egui::Id, server: &str, news: &Arc<News>, open: &mut bool) {
    let mut close = false;
    dialogs::Dialog::new(tr("Since your last visit")).id(id).open(open).default_width(520.0).show(ctx, |ui| {
        let t = Tokens::get(ui.ctx());
        ui.label(tr!("What changed on {server} since {}:", when(news), server));
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            for item in &news.items {
                for line in &item.details { ui.add(egui::Label::new(RichText::new(crate::i18n::shown(line)).color(if item.warn { t.warning } else { t.text })).selectable(true)); }
            }
        }).anchor(ui, "visit.list");
        close = dialogs::footer(ui, |ui| crate::automation::named(ui.add(dialogs::secondary(tr("Close"))), "visit_ui.window.close").clicked()).inner;
    });
    if close { *open = false; }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_of_the_last_visit_reads_like_speech() {
        let at = |text: &str| Local.from_local_datetime(&chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()).unwrap();
        let now = at("2026-12-24 15:00");
        assert_eq!(since(at("2026-12-24 14:02"), now), "today 14:02");
        assert_eq!(since(at("2026-12-23 23:59"), now), "yesterday 23:59");
        assert_eq!(since(at("2026-12-18 10:00"), now), "Friday");
        assert_eq!(since(at("2026-11-02 10:00"), now), "2 November");
        assert_eq!(since(at("2025-11-02 10:00"), now), "2 November 2025");
    }
}
