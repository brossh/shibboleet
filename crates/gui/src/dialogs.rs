//! Shared presentation for every application dialog. Decisions stay with callers.
use crate::automation::Area as _;
use crate::i18n::tr;
use egui::{Color32, Context, Frame, Id, InnerResponse, Margin, RichText, Stroke, Ui};

use crate::theme::{self, Tokens};

pub const CONTROL_HEIGHT: f32 = 24.0;
pub const FORM_WIDTH: f32 = 520.0;

pub fn secondary(label: impl Into<String>) -> crate::buttons::Button {
    crate::buttons::Button::new(crate::icons::XMARK, label.into()).min_size(egui::vec2(88.0, CONTROL_HEIGHT))
}

pub fn primary(ui: &Ui, icon: &str, label: impl Into<String>) -> crate::buttons::Button {
    let t = Tokens::get(ui.ctx());
    crate::buttons::Button::new(icon, RichText::new(label.into()).color(t.primary_text))
        .fill(t.primary_bg)
        .min_size(egui::vec2(88.0, CONTROL_HEIGHT))
}

pub fn danger(ui: &Ui, icon: &str, label: impl Into<String>) -> crate::buttons::Button {
    let t = Tokens::get(ui.ctx());
    crate::buttons::Button::new(icon, RichText::new(label.into()).color(t.danger))
        .min_size(egui::vec2(88.0, CONTROL_HEIGHT))
}

pub fn description(ui: &mut Ui, text: impl Into<String>) {
    ui.add(
        egui::Label::new(RichText::new(text.into()).color(Tokens::get(ui.ctx()).text_dim)).wrap(),
    );
    ui.add_space(4.0);
}

pub fn form_width(ui: &mut Ui) {
    ui.set_width(FORM_WIDTH.min((ui.ctx().content_rect().width() - 72.0).max(240.0)));
    ui.spacing_mut().text_edit_width = ui.available_width();
}

/// Keep short forms on aligned label/control rows, like the profile editor.
pub fn field<R>(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui, Id) -> R) -> R {
    ui.horizontal(|ui| {
        let width = (ui.available_width() * 0.32).min(168.0);
        let id = ui
            .allocate_ui_with_layout(
                egui::vec2(width, CONTROL_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(width);
                    ui.add(egui::Label::new(label).wrap()).id
                },
            )
            .inner;
        let old_width = ui.spacing().text_edit_width;
        ui.spacing_mut().text_edit_width = ui.available_width();
        let result = content(ui, id);
        ui.spacing_mut().text_edit_width = old_width;
        result
    })
    .inner
}

fn heading_font(ctx: &Context) -> egui::FontId {
    let installed = ctx.fonts(|fonts| {
        fonts
            .definitions()
            .families
            .contains_key(&egui::FontFamily::Name("semibold".into()))
    });
    if installed {
        theme::semibold(14.0)
    } else {
        egui::FontId::proportional(14.0)
    }
}

pub(crate) fn section_font(ctx: &Context) -> egui::FontId {
    let mut font = heading_font(ctx);
    font.size = 13.0;
    font
}

pub fn frame(ctx: &Context) -> Frame {
    let t = Tokens::get(ctx);
    Frame::popup(&ctx.global_style())
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.card_border))
        .inner_margin(Margin::same(6))
}

fn prepare(ui: &mut Ui) {
    let heading = heading_font(ui.ctx());
    ui.style_mut().text_styles.insert(egui::TextStyle::Heading, heading);
    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
}

pub fn actions<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), CONTROL_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.spacing_mut().interact_size.x = 88.0;
            content(ui)
        },
    )
}

/// Add the primary action first, then Cancel, so the primary action is rightmost.
pub fn footer<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    actions(ui, content)
}

pub fn confirm(
    ui: &mut Ui,
    action: crate::buttons::Button,
    enabled: bool,
) -> (egui::Response, egui::Response) {
    footer(ui, |ui| {
        let action = crate::automation::named(ui.add_enabled(enabled, action), "dialogs.confirm.action");
        let cancel = crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "dialogs.confirm.cancel");
        (action, cancel)
    })
    .inner
}

fn body<R>(ui: &mut Ui, height: f32, path: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    egui::ScrollArea::vertical()
        .id_salt("dialog-body")
        .max_height(height)
        .auto_shrink([true, true])
        .show(ui, |ui| {
            // Footer layouts must see a finite height inside a scrolling body. Not with
            // `set_max_height`: that ends the cursor there too, and egui lays what is
            // longer over each other.
            let place = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height));
            ui.scope_builder(egui::UiBuilder::new().max_rect(place), content).inner
        }).anchor(ui, path)
        .inner
}

/// One dialog shell for both floating tools and blocking decisions.
/// Closing is always a dismissal; callers decide how to cancel their draft.
pub struct Dialog<'a> {
    window: egui::Window<'a>,
    title: String,
    id: Id,
    modal: bool,
    dismissible: bool,
    resizable: bool,
    open: Option<&'a mut bool>,
    width: f32,
    max_height: f32,
    initial_align: egui::Align2,
    initial_offset: egui::Vec2,
}

pub struct DialogResponse {
    closed: bool,
}

impl DialogResponse {
    pub fn should_close(&self) -> bool {
        self.closed
    }
}

fn header(ui: &mut Ui, title: &str, native_title: bool, path: &str) -> (egui::Rangef, egui::Vec2) {
    let mut drag = egui::Vec2::ZERO;
    let row = ui.horizontal(|ui| {
        let width = (ui.available_width() - crate::buttons::ICON_WIDTH - ui.spacing().item_spacing.x).max(80.0);
        let color = egui::Color32::WHITE;
        let mut job =
            egui::text::LayoutJob::simple(title.to_owned(), heading_font(ui.ctx()), color, width);
        job.wrap.max_rows = 1;
        let title_galley = ui.painter().layout_job(job);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, CONTROL_HEIGHT), egui::Sense::drag());
        let mut background = rect.expand2(egui::vec2(4.0, 2.0));
        background.max.x = ui.max_rect().right() + 4.0;
        crate::classic::title_bar(ui, background);
        crate::automation::mark(&response, path);
        response.clone().on_hover_cursor(egui::CursorIcon::Grab);
        if response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            drag = response.drag_delta();
        }
        if !native_title {
            // Floating windows already expose the title through their native node.
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), title)
            });
        }
        ui.painter().galley(
            rect.left_center() - egui::vec2(0.0, title_galley.size().y / 2.0),
            title_galley,
            color,
        );
        // Room for the close button, which is drawn once the final width is known.
        ui.add_space(crate::buttons::ICON_WIDTH);
        rect.y_range()
    }).inner;
    ui.separator();
    (row, drag)
}

/// Dialogs are numbered in the order they were opened, so a script never closes
/// the wrong one: `dialog.close`, and beside it `dialog.2.close`.
fn dialog_path(ctx: &Context, id: Id) -> String {
    let store = Id::unique(("open-dialogs", ctx.viewport_id()));
    let pass = ctx.cumulative_pass_nr();
    let place = ctx.data_mut(|data| {
        let open = data.get_temp_mut_or_default::<Vec<(Id, u64)>>(store);
        open.retain(|(_, seen)| seen.saturating_add(1) >= pass);
        match open.iter().position(|(other, _)| *other == id) {
            Some(place) => { open[place].1 = pass; place }
            None => { open.push((id, pass)); open.len() - 1 }
        }
    });
    if place == 0 { "dialog".to_owned() } else { format!("dialog.{}", place + 1) }
}

/// Drawn after the contents: they may be wider than the form, and the button
/// belongs in the corner of the finished dialog.
fn close_button(ui: &mut Ui, row: egui::Rangef, path: &str) -> bool {
    let right = ui.max_rect().right();
    let rect = egui::Rect::from_x_y_ranges(right - crate::buttons::ICON_WIDTH..=right, row);
    let close = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt("close-dialog").layout(egui::Layout::right_to_left(egui::Align::Center)))
        .add_sized(rect.size(), crate::buttons::Button::icon(crate::icons::XMARK, tr("Close dialog")).hint(tr("Close")));
    crate::automation::named(close, path)
        .on_hover_text(tr("Close"))
        .clicked()
}

/// Escape closes the front floating dialog, but not when it belongs to an open
/// menu, a blocking dialog, or a terminal that still has the keyboard.
fn escape_dismisses(ctx: &Context, id: Id) -> bool {
    ctx.input(|input| input.key_pressed(egui::Key::Escape))
        && !egui::Popup::is_any_open(ctx)
        && ctx.memory(|memory| {
            memory.focused().is_none()
                && memory.top_modal_layer().is_none()
                // A dialog that was closed keeps its place in the order, so look at visible ones only.
                && memory.layer_ids()
                    .filter(|layer| layer.order == egui::Order::Middle && memory.areas().is_visible(layer))
                    .last()
                    .is_some_and(|layer| layer.id == id)
        })
}

impl<'a> Dialog<'a> {
    pub fn new(title: impl Into<String>) -> Self {
        let title = title.into();
        Self {
            window: egui::Window::new(title.clone())
                .id(Id::unique(&title))
                .default_width(FORM_WIDTH)
                .title_bar(false)
                .collapsible(false)
                .movable(false)
                .resizable(false),
            id: Id::unique(&title),
            title,
            modal: false,
            dismissible: true,
            resizable: false,
            open: None,
            width: FORM_WIDTH,
            max_height: f32::INFINITY,
            initial_align: egui::Align2::CENTER_CENTER,
            initial_offset: egui::Vec2::ZERO,
        }
    }
    pub fn id(mut self, id: Id) -> Self {
        self.window = self.window.id(id);
        self.id = id;
        self
    }
    pub fn modal(mut self) -> Self {
        self.modal = true;
        self
    }
    /// Keep mandatory prompts open on Escape/backdrop; the header close still works.
    pub fn dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }
    pub fn open(mut self, open: &'a mut bool) -> Self {
        self.open = Some(open);
        self
    }
    pub fn resizable(mut self, value: bool) -> Self {
        self.resizable = value;
        self.window = self.window.resizable(value);
        self
    }
    pub fn anchor(mut self, align: egui::Align2, offset: impl Into<egui::Vec2>) -> Self {
        // Placement is initial only: every dialog remains draggable by its header.
        self.initial_align = align;
        self.initial_offset = offset.into();
        self
    }
    pub fn default_width(mut self, value: f32) -> Self {
        self.width = value;
        self.window = self.window.default_width(value);
        self
    }
    pub fn default_height(mut self, value: f32) -> Self {
        self.window = self.window.default_height(value);
        self
    }
    pub fn default_size(mut self, value: impl Into<egui::Vec2>) -> Self {
        let value = value.into();
        self.width = value.x;
        self.window = self.window.default_size(value);
        self
    }
    pub fn fixed_size(mut self, value: impl Into<egui::Vec2>) -> Self {
        let value = value.into();
        self.width = value.x;
        self.max_height = value.y;
        self.window = self.window.fixed_size(value);
        self
    }
    pub fn min_width(mut self, value: f32) -> Self {
        self.window = self.window.min_width(value);
        self
    }
    pub fn max_height(mut self, value: f32) -> Self {
        self.max_height = value;
        self
    }

    pub fn show<R>(self, ctx: &Context, content: impl FnOnce(&mut Ui) -> R) -> DialogResponse {
        if self.open.as_deref() == Some(&false) {
            return DialogResponse { closed: false };
        }
        let max_height = self
            .max_height
            .min((ctx.content_rect().height() - 32.0).max(100.0));
        let mut closed = !self.modal && self.dismissible && escape_dismisses(ctx, self.id);
        let name = dialog_path(ctx, self.id);
        let mut drag = egui::Vec2::ZERO;
        let position_id = self.id.with("header-position");
        let position = ctx.data(|data| data.get_temp::<egui::Pos2>(position_id));
        let initial = self.initial_align.pos_in_rect(&ctx.content_rect()) + self.initial_offset;
        let previous_size = egui::AreaState::load(ctx, self.id).and_then(|state| state.size);
        let size;
        let rect;
        if self.modal {
            let mut area = egui::Area::new(self.id)
                .kind(egui::UiKind::Modal)
                .sense(egui::Sense::hover())
                .order(egui::Order::Foreground)
                .movable(false)
                .pivot(self.initial_align)
                .default_pos(initial);
            if let Some(position) = position {
                area = area.current_pos(position);
            }
            let modal = egui::Modal::new(self.id)
                .area(area)
                .frame(frame(ctx))
                .backdrop_color(Color32::TRANSPARENT)
                .show(ctx, |ui| {
                    prepare(ui);
                    ui.set_width(
                        self.width
                            .min((ctx.content_rect().width() - 48.0).max(200.0)),
                    );
                    let row;
                    (row, drag) = header(ui, &self.title, false, &format!("{name}.title"));
                    content(ui);
                    closed = close_button(ui, row, &format!("{name}.close"));
                });
            size = Some(modal.response.rect.size());
            crate::classic::edges(&ctx.layer_painter(modal.response.layer_id), modal.response.rect, false);
            rect = Some(modal.response.rect);
            closed |= self.dismissible && modal.should_close();
        } else {
            // A non-resizable window shrinks to its contents, but needs enough
            // initial layout height for footer hit-testing on the first frame.
            let window = if self.resizable {
                self.window
            } else {
                self.window.default_height(max_height)
            };
            let mut window = window.pivot(self.initial_align).default_pos(initial);
            if let Some(position) = position {
                window = window.current_pos(position);
            }
            let response = window
                .frame(frame(ctx))
                .max_width((ctx.content_rect().width() - 48.0).max(200.0))
                .max_height(max_height)
                .show(ctx, |ui| {
                    prepare(ui);
                    if !self.resizable {
                        ui.set_width(self.width.min((ctx.content_rect().width() - 48.0).max(200.0)));
                    }
                    let (row, moved) = header(ui, &self.title, true, &format!("{name}.title"));
                    drag = moved;
                    let height = (max_height - frame(ctx).total_margin().sum().y - ui.min_size().y)
                        .max(60.0);
                    body(ui, height, &format!("{name}.body"), content);
                    closed |= close_button(ui, row, &format!("{name}.close"));
                });
            size = response.as_ref().map(|r| r.response.rect.size());
            if let Some(window) = &response {
                crate::classic::edges(&ctx.layer_painter(window.response.layer_id), window.response.rect, false);
            }
            rect = response.as_ref().map(|r| r.response.rect);
            closed |= response.is_some_and(|r| r.response.should_close());
        }
        if drag != egui::Vec2::ZERO {
            if let Some(rect) = rect {
                let bounds = ctx.content_rect();
                let max = (bounds.max - rect.size()).max(bounds.min);
                let min = (rect.min + drag).clamp(bounds.min, max);
                let moved = egui::Rect::from_min_size(min, rect.size());
                let position = self.initial_align.pos_in_rect(&moved);
                ctx.data_mut(|data| data.insert_temp(position_id, position));
                ctx.request_repaint();
            }
        }
        // Centered areas lay out using last frame's size. Settle a changed
        // form before its next click, including returning from confirmation.
        if size
            .zip(previous_size)
            .is_some_and(|(new, old)| (new - old).length_sq() > 0.25)
        {
            ctx.request_repaint();
        }
        if closed {
            if let Some(open) = self.open {
                *open = false;
            }
            ctx.request_repaint();
        }
        DialogResponse { closed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn floating_and_modal_dialogs_can_be_dragged_by_the_same_header() {
        for modal in [false, true] {
            let mut h = Harness::builder().with_size([1100.0, 800.0]).build_ui(move |ui| {
                let dialog = Dialog::new("Movable dialog")
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO);
                let dialog = if modal { dialog.modal() } else { dialog };
                dialog.show(ui.ctx(), |ui| { ui.label("Content stays interactive"); });
            });
            h.run_steps(3);
            h.run();
            let before = h.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog").rect().center();
            let start = before - egui::vec2(150.0, 0.0);
            h.event(egui::Event::PointerMoved(start));
            h.event(egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
            let end = start + egui::vec2(70.0, 45.0);
            h.event(egui::Event::PointerMoved(end));
            h.run_steps(2);
            h.event(egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
            h.run_steps(2);
            let after = h.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog").rect().center();
            assert!((after-before-egui::vec2(70.0,45.0)).length() < 2.0, "modal={modal}: {before:?} -> {after:?}");
        }
    }

    #[test]
    fn close_button_stays_in_the_corner_of_a_dialog_wider_than_the_form() {
        let mut h = Harness::builder().with_size([1100.0, 700.0]).build_ui(|ui| {
            Dialog::new("Wide").id(Id::unique("wide")).show(ui.ctx(), |ui| {
                ui.allocate_space(egui::vec2(700.0, 40.0));
            });
        });
        h.run_steps(3);
        h.run();
        let close = h.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog").rect();
        let window = egui::AreaState::load(&h.ctx, Id::unique("wide")).unwrap().rect();
        assert!(window.width() > 700.0 && window.right() - close.right() < 20.0, "{close:?} in {window:?}");
    }

    #[test]
    fn shared_window_close_button_updates_the_callers_open_flag() {
        let mut h = Harness::builder().with_size([900.0, 700.0]).build_ui_state(
            |ui, open: &mut bool| {
                crate::theme::install_fonts(ui.ctx());
                crate::theme::apply(ui.ctx());
                Dialog::new("Settings").open(open).show(ui.ctx(), |ui| {
                    ui.label("Window content");
                });
            },
            true,
        );
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog")
            .click();
        h.run();
        assert!(!*h.state());
    }

    #[test]
    fn close_is_available_without_an_open_flag_for_both_dialog_modes() {
        for modal in [false, true] {
            let mut h = Harness::builder().with_size([760.0, 560.0]).build_ui_state(
                move |ui, open: &mut bool| {
                    if !*open {
                        return;
                    }
                    let dialog = Dialog::new("Decision");
                    let dialog = if modal { dialog.modal() } else { dialog };
                    if dialog
                        .show(ui.ctx(), |ui| {
                            ui.label("No action until confirmed");
                        })
                        .should_close()
                    {
                        *open = false;
                    }
                },
                true,
            );
            h.run_steps(2);
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog")
                .click();
            h.run();
            assert!(!*h.state(), "close must dismiss either kind of dialog");
        }
    }

    #[test]
    fn escape_closes_only_the_front_floating_dialog() {
        let mut h = Harness::builder().with_size([900.0, 700.0]).build_ui_state(
            |ui, open: &mut [bool; 2]| {
                for (open, name) in open.iter_mut().zip(["Back", "Front"]) {
                    Dialog::new(name).open(open).show(ui.ctx(), |ui| { ui.label(format!("{name} content")); });
                }
            },
            [true, false],
        );
        h.run_steps(3);
        h.state_mut()[1] = true;
        h.run_steps(3);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert_eq!(*h.state(), [true, false]);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert_eq!(*h.state(), [false, false]);
    }

    #[test]
    fn mandatory_dialog_ignores_escape_and_backdrop_but_keeps_its_close_button() {
        let mut h = Harness::builder().with_size([760.0, 560.0]).build_ui_state(
            |ui, open: &mut bool| {
                if *open
                    && Dialog::new("Unlock vault")
                        .modal()
                        .dismissible(false)
                        .show(ui.ctx(), |ui| {
                            ui.label("A password is required");
                        })
                        .should_close()
                {
                    *open = false;
                }
            },
            true,
        );
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(*h.state(), "Escape must not exit the application");
        let pos = egui::pos2(5.0, 5.0);
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(1);
        }
        h.run();
        assert!(*h.state(), "Clicking outside must not exit the application");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog")
            .click();
        h.run();
        assert!(!*h.state(), "Explicit close remains available");
    }

    #[test]
    fn a_list_opened_again_by_a_quick_click_stays_above_its_dialog() {
        use crate::classic::ComboExt as _;
        let mut h = Harness::builder().with_size([700.0, 500.0]).build_ui_state(
            |ui, at: &mut Option<(egui::LayerId, egui::Pos2, egui::Pos2)>| {
                crate::theme::install_fonts(ui.ctx());
                crate::theme::apply(ui.ctx());
                Dialog::new("Quick").id(Id::unique("quick")).modal().show(ui.ctx(), |ui| {
                    let mut entry = None;
                    let shown = egui::ComboBox::from_label("Quick list").selected_text("one").show_styled(ui, |ui| {
                        let row = crate::automation::named(ui.selectable_label(false, "two"), "quick.two");
                        entry = Some((row.layer_id, row.rect.center()));
                    });
                    crate::automation::mark(&shown.response, "quick.list");
                    let (layer, row) = entry.unwrap_or((shown.response.layer_id, egui::Pos2::ZERO));
                    *at = Some((layer, row, shown.response.rect.center()));
                });
            },
            None,
        );
        h.run_steps(3);
        for round in 0..5 {
            let combo = h.state().unwrap().2;
            h.event(egui::Event::PointerMoved(combo));
            h.run_steps(2);
            // Both in one frame: `event` would give each a frame of its own.
            for pressed in [true, false] {
                h.input_mut().events.push(egui::Event::PointerButton { pos: combo, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            }
            h.run_steps(30);
            let (layer, row, _) = h.state().unwrap();
            if round % 2 == 0 {
                assert_ne!(row, egui::Pos2::ZERO, "the list is open, round {round}");
                assert_eq!(h.ctx.layer_id_at(row), Some(layer), "the list is in front, round {round}");
            }
        }
    }

    #[test]
    fn nested_modal_closes_only_the_top_dialog() {
        let mut h = Harness::builder().with_size([900.0, 700.0]).build_ui_state(
            |ui, child: &mut bool| {
                crate::theme::install_fonts(ui.ctx());
                crate::theme::apply(ui.ctx());
                Dialog::new("Parent")
                    .id(Id::unique("parent"))
                    .modal()
                    .show(ui.ctx(), |ui| {
                        ui.label("Parent content");
                    });
                if *child {
                    let modal =
                        Dialog::new("Child")
                            .id(Id::unique("child"))
                            .modal()
                            .show(ui.ctx(), |ui| {
                                ui.label("Child content");
                            });
                    if modal.should_close() {
                        *child = false;
                    }
                }
            },
            true,
        );
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!*h.state());
        h.get_by_label("Parent");
        assert!(h.query_by_label("Child").is_none());
        assert!(h.ctx.memory(|m| m.top_modal_layer().is_some()));
    }
}
