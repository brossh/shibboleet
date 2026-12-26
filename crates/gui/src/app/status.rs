use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;

impl BrosshApp {
    pub(super) fn log_preview(&mut self, ui: &mut Ui, t: &Tokens, height: f32) {
        let frame = Frame::new()
            .fill(if height < 58.0 { t.chrome } else { t.field })
            .stroke(Stroke::new(1.0, t.card_border))
            .corner_radius(CornerRadius::same(t.radius_sm as u8))
            .inner_margin(Margin::symmetric(4, 3))
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(ui.available_width(), height - 8.0));
                ui.set_max_height(height - 8.0);
                let collapsed = height < 58.0;
                ui.horizontal(|ui| {
                    let (icon, hint) = if collapsed { (crate::icons::CHEVRON_RIGHT, tr("Show the log")) } else { (crate::icons::CHEVRON_DOWN, tr("Collapse the log")) };
                    if crate::automation::named(ui.add(crate::buttons::Button::new(icon, tr("Log")).hint(hint)), "app.status.log_preview.log").clicked() {
                        self.log_height = if collapsed { LOG_HEIGHT } else { LOG_CLOSED };
                    }
                    if collapsed {
                        if let Some(last) = self.log.last() {
                            let color = match last.level { LogLevel::Info => t.text_dim, LogLevel::Warning => t.warning, LogLevel::Error => t.danger };
                            crate::automation::text(&ui.add(egui::Label::new(RichText::new(&last.text).color(color)).truncate()), "log.last");
                        }
                        return;
                    }
                    crate::automation::field(ui.add(
                        egui::TextEdit::singleline(&mut self.log_filter_text)
                            .hint_text(tr("Filter log text"))
                            .desired_width((ui.available_width() - 290.0).clamp(60.0, 180.0)),
                    ), "app.status.log_preview.log_filter_text");
                    for (label, index) in [(tr("Info"), 0), (tr("Warnings"), 1), (tr("Errors"), 2)] {
                        let check = crate::classic::checkbox(ui, &mut self.log_levels[index], label);
                        crate::automation::check(check, ["log.info", "log.warnings", "log.errors"][index]);
                    }
                    let shown = self
                        .log
                        .iter()
                        .filter(|entry| self.log_entry_visible(entry))
                        .count();
                    let hidden = self.log.len().saturating_sub(shown);
                    if hidden > 0 { ui.weak(tr!("{hidden} hidden", hidden)); }
                });
                if collapsed { return; }
                let area = egui::ScrollArea::vertical()
                    .id_salt("log-preview")
                    .auto_shrink([false, false])
                    .stick_to_bottom(true);
                area.show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mono = theme::mono(11.5);
                    for (index, entry) in self.log.iter().enumerate() {
                        if !self.log_entry_visible(entry) {
                            continue;
                        }
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            severity_icon(ui, t, entry.level);
                            ui.label(
                                RichText::new(&entry.time)
                                    .font(mono.clone())
                                    .color(t.text_dim),
                            );
                            let color = match entry.level {
                                LogLevel::Info => t.text,
                                LogLevel::Warning => t.warning,
                                LogLevel::Error => t.danger,
                            };
                            let line = ui.add(
                                egui::Label::new(RichText::new(&entry.text).color(color)).wrap(),
                            );
                            let level = match entry.level { LogLevel::Info => "info", LogLevel::Warning => "warning", LogLevel::Error => "error" };
                            crate::automation::text(&line, &format!("log.entry.{}.{level}", index + 1));
                        });
                    }
                    if self.log.len() != self.log_seen {
                        self.log_follow = 3;
                    }
                    if self.log_follow > 0 {
                        ui.scroll_to_cursor(Some(Align::BOTTOM));
                        self.log_follow -= 1;
                        ui.ctx().request_repaint();
                    }
                }).anchor(ui, "log.list");
            });
        crate::classic::bevel(ui, frame.response.rect, true);
        self.log_seen = self.log.len();
    }

    pub(super) fn log_entry_visible(&self, entry: &LogEntry) -> bool {
        let severity = match entry.level {
            LogLevel::Info => self.log_levels[0],
            LogLevel::Warning => self.log_levels[1],
            LogLevel::Error => self.log_levels[2],
        };
        severity
            && (self.log_filter_text.is_empty()
                || entry
                    .text
                    .to_lowercase()
                    .contains(&self.log_filter_text.to_lowercase()))
    }

    

    
    
}
