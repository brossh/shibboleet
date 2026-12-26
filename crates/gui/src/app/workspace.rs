use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;

impl BrosshApp {
    pub(super) fn detach_workspace(&mut self, ctx: &egui::Context, id: egui::ViewportId) {
        let previous = self.workspace_tabs();
        let Some(window) = self.windows.iter_mut().find(|window| window.viewport == id && !window.detached) else { return; };
        window.detached = true;
        self.reconcile_workspace(ctx, &previous);
        ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    pub(super) fn attach_workspace(&mut self, ctx: &egui::Context, id: egui::ViewportId) {
        let Some(window) = self.windows.iter_mut().find(|window| window.viewport == id && window.detached) else { return; };
        window.detached = false;
        self.activate_workspace(ctx, Some(id));
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    pub(super) fn activate_workspace(&mut self, ctx: &egui::Context, target: Option<egui::ViewportId>) {
        if target != self.workspace_active {
            self.workspace_active = target;
            if target.is_none() { self.workspace_focus = false; }
            ctx.memory_mut(|memory| {
                if let Some(focused) = memory.focused() {
                    memory.surrender_focus(focused);
                }
            });
        }
    }

    pub(super) fn workspace_tabs(&self) -> Vec<egui::ViewportId> {
        self.windows.iter().filter(|window| !window.detached).map(|window| window.viewport).collect()
    }

    pub(super) fn reconcile_workspace(&mut self, ctx: &egui::Context, previous: &[egui::ViewportId]) {
        let Some(active) = self.workspace_active else { return; };
        let remaining = self.workspace_tabs();
        if remaining.contains(&active) { return; }
        let target = previous.iter().position(|id| *id == active).and_then(|index| {
            previous[index + 1..].iter().chain(previous[..index].iter().rev())
                .find(|id| remaining.contains(id)).copied()
        });
        self.activate_workspace(ctx, target);
    }

    pub(super) fn workspace(&mut self, ui: &mut Ui, t: &Tokens) {
        let tabs = self.workspace_tabs();
        if self.workspace_active.is_some_and(|id| !tabs.contains(&id)) {
            self.activate_workspace(ui.ctx(), None);
        }
        let mut select = None;
        let mut close = None;
        let mut detach = None;
        let mut disconnect = None;
        if tabs.is_empty() {
            self.editor(ui, t);
            return;
        }
        let last = ui.id().with("last-workspace");
        let changed = ui.data_mut(|d| {
            let old = d.get_temp::<Option<egui::ViewportId>>(last);
            d.insert_temp(last, self.workspace_active);
            old != Some(self.workspace_active)
        });
        // As tall as the tabs, so the buttons before them sit on the same middle line.
        let strip = egui::vec2(ui.available_width(), ui.spacing().interact_size.y + 8.0);
        ui.allocate_ui_with_layout(strip, Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let list = crate::buttons::Button::icon(crate::icons::LIST, tr("All tabs")).menu(ui, |ui| {
                ui.set_min_width(210.0);
                if crate::automation::named(ui.selectable_label(self.workspace_active.is_none(), tr("Profile editor")), "workspace.menu.editor").clicked() {
                    select = Some(None);
                    ui.close();
                }
                ui.separator();
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    for window in self.windows.iter().filter(|w| !w.detached) {
                        if crate::automation::named(ui.selectable_label(self.workspace_active == Some(window.viewport), window.tab_label()), &format!("workspace.menu.tab.{}", window.automation_key))
                            .on_hover_text(window.title()).clicked() {
                            select = Some(Some(window.viewport));
                            ui.close();
                        }
                    }
                }).anchor(ui, "workspace.menu.list");
            }).response.on_hover_text(tr("Switch between open tabs"));
            crate::automation::mark(&list, "workspace.tabs");
            if self.workspace_active.is_some() {
                let label = if self.workspace_focus { tr("Show profiles") } else { tr("Hide profiles") };
                if crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::TABLE_COLUMNS, label)
                    .selected(self.workspace_focus)), "workspace.focus").on_hover_text(label).clicked() {
                    self.workspace_focus = !self.workspace_focus;
                }
            }
            egui::ScrollArea::horizontal()
                .id_salt("workspace-tab-strip")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    // The strip is a row already; a second one would sit lower than the buttons.
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let (response, _) = workspace_tab(ui, t, crate::icons::PEN_TO_SQUARE, tr("Profile editor"), tr("Edit the selected profile"), self.workspace_active.is_none(), None, false);
                        if changed && self.workspace_active.is_none() { response.scroll_to_me(Some(Align::Min)); }
                        if response.clicked() {
                            select = Some(None);
                        }
                        for window in self.windows.iter().filter(|w| !w.detached) {
                            let active = self.workspace_active == Some(window.viewport);
                            let (response, closed) = ui
                                .push_id(window.viewport, |ui| workspace_tab(ui, t, window.icon(), &window.tab_label(), &window.title(), active, Some(window.automation_key), window.is_protected()))
                                .inner;
                            if changed && active { response.scroll_to_me(Some(Align::Center)); }
                            response.context_menu(|ui| {
                                ui.strong(window.tab_label());
                                ui.separator();
                                if crate::automation::named(ui.button(tr("Close tab")), "workspace.context.close").clicked() {
                                    close = Some(window.viewport);
                                    ui.close();
                                }
                                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::EXTERNAL, tr("Open in separate window"))), "workspace.context.detach").clicked() {
                                    detach = Some(window.viewport);
                                    ui.close();
                                }
                                if let Some(live) = self.core.sessions().into_iter().find(|s| s.id == window.session_id() && !s.session.is_closed()) {
                                    ui.separator();
                                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SIGN_OUT, tr("Disconnect from the server…"))), "workspace.context.disconnect")
                                        .on_hover_text(tr("Ends the connection with everything that uses it. Closing a tab ends only the tab.")).clicked() {
                                        disconnect = Some(live);
                                        ui.close();
                                    }
                                }
                            });
                            if closed || response.middle_clicked() {
                                close = Some(window.viewport);
                            } else if response.clicked() {
                                select = Some(Some(window.viewport));
                            }
                        }
                    });
                }).anchor(ui, "workspace.tabs_bar");
        });
        ui.add_space(2.0);
        if let Some(live) = disconnect { self.log_out(&live); }
        if let Some(id) = detach {
            self.detach_workspace(ui.ctx(), id);
        }
        if let Some(id) = close.filter(|id| !self.asks_about_way_back(Leaving::Tab(*id))) {
            self.tab_actions.push((id, WindowAction::Close));
            if self.workspace_active == Some(id) {
                let index = tabs.iter().position(|tab| *tab == id).unwrap_or(0);
                select = Some(tabs.get(index + 1).or_else(|| index.checked_sub(1).and_then(|i| tabs.get(i))).copied());
            }
        }
        if let Some(target) = select {
            self.activate_workspace(ui.ctx(), target);
        }
        let Some(id) = self.workspace_active else {
            self.editor(ui, t);
            return;
        };
        let font = egui::FontId::monospace(self.settings.font_size);
        let Some(window) = self.windows.iter_mut().find(|w| w.viewport == id) else {
            return;
        };
        if window.agent_mark.is_some() && crate::session_windows::human_touched(ui.ctx()) {
            window.agent_mark = None;
        }
        let action = Frame::new()
            .fill(t.chrome)
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                crate::classic::bevel(ui, ui.max_rect().expand(3.0), true);
                ui.push_id(id, |ui| window.body(ui, &font)).inner
            })
            .inner;
        if action != WindowAction::None {
            self.tab_actions.push((id, action));
        }
    }
}

fn workspace_tab(ui: &mut Ui, t: &Tokens, icon: &str, label: &str, hover: &str, active: bool, key: Option<u64>, protected: bool) -> (egui::Response, bool) {
    let r = t.radius_sm as u8;
    let mut closed = false;
    let frame = Frame::new()
        .fill(if active { t.card } else { t.chrome })
        .stroke(Stroke::new(1.0, t.card_border))
        .corner_radius(CornerRadius { nw: r, ne: r, sw: 0, se: 0 })
        .inner_margin(Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let glyph = ui.add(crate::classic::picture(ui, icon).sense(Sense::click()));
                let text = RichText::new(label);
                let text = if active { text.font(theme::semibold(13.0)).color(t.accent) } else { text };
                let name = ui.scope_builder(egui::UiBuilder::new().max_rect(
                    egui::Rect::from_min_size(ui.cursor().min, egui::vec2(188.0, ui.spacing().interact_size.y))
                ).layout(Layout::left_to_right(Align::Center)), |ui| {
                    ui.add(egui::Label::new(text).truncate().selectable(false).sense(Sense::click()))
                }).inner;
                let path = key.map_or_else(|| "workspace.editor".to_owned(), |id| format!("session.{id}.tab"));
                crate::automation::mark(&name, &path);
                crate::automation::mark(&glyph, &format!("{path}_icon"));
                if let Some(id) = key {
                    let close = ui.add(crate::buttons::Button::icon(crate::icons::XMARK, tr("Close tab")));
                    crate::automation::mark(&close, &format!("session.{id}.close"));
                    closed = close.on_hover_text(tr("Close tab")).clicked();
                }
                glyph.union(name)
            })
            .inner
        });
    crate::classic::bevel(ui, frame.response.rect, false);
    if active {
        let r = frame.response.rect.shrink(2.0);
        ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(r.width(), 2.0)), 0, Color32::from_rgb(0,128,128));
    }
    let hover = if protected { tr!("{hover}\nProtected server", hover) } else { hover.to_owned() };
    (frame.inner.on_hover_text(hover), closed)
}
