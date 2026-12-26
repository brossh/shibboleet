//! Shared action buttons. Native egui handles input; icons are presentation only.
use egui::{Color32, InnerResponse, Response, Ui, Vec2, Widget, WidgetInfo, WidgetText};

pub const HEIGHT: f32 = 24.0;
pub const ICON_WIDTH: f32 = 26.0;

pub struct Button {
    anchor: Option<String>,
    icon: String,
    label: String,
    text: WidgetText,
    icon_only: bool,
    inline: bool,
    row: bool,
    selected: Option<bool>,
    hidden_icon: bool,
    hint: Option<String>,
    fill: Option<Color32>,
    min_size: Vec2,
    shortcut: Option<String>,
    stays_open: bool,
}

impl Button {
    pub fn new(icon: &str, label: impl Into<WidgetText>) -> Self {
        let text = label.into();
        let label = text.text().to_owned();
        Self {
            anchor: None,
            icon: icon.into(),
            label,
            text,
            icon_only: false,
            inline: false,
            row: false,
            selected: None,
            hidden_icon: false,
            hint: None,
            fill: None,
            min_size: egui::vec2(0.0, HEIGHT),
            shortcut: None,
            stays_open: false,
        }
    }

    pub fn icon(icon: &str, label: impl Into<WidgetText>) -> Self {
        let mut button = Self::new(icon, label);
        button.min_size = egui::vec2(ICON_WIDTH, HEIGHT);
        button.icon_only = true;
        button
    }

    /// Small borderless action embedded in a data row, without changing row density.
    pub fn cell(icon: &str, label: impl Into<WidgetText>) -> Self {
        let mut button = Self::icon(icon, label);
        button.inline = true;
        button.min_size = egui::vec2(16.0, 16.0);
        button
    }

    /// A frameless selectable line of a list, with its icon in the same column.
    pub fn row(selected: bool, icon: &str, label: impl Into<WidgetText>) -> Self {
        let mut button = Self::selectable(selected, icon, label);
        button.row = true;
        button
    }

    fn spacing(&self, ui: &mut Ui) {
        ui.spacing_mut().button_padding = egui::vec2(
            if self.inline {
                1.0
            } else if self.icon_only {
                4.0
            } else {
                6.0
            },
            if self.inline { 1.0 } else { 2.0 },
        );
        if self.inline {
            ui.spacing_mut().interact_size = egui::vec2(16.0, 16.0);
        }
    }

    pub fn selectable(selected: bool, icon: &str, label: impl Into<WidgetText>) -> Self {
        Self::new(icon, label).selected(selected)
    }

    pub fn fill(mut self, color: Color32) -> Self {
        self.fill = Some(color);
        self
    }
    pub fn min_size(mut self, size: Vec2) -> Self {
        self.min_size = size.max(egui::vec2(0.0, HEIGHT));
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }
    pub fn shortcut_text(mut self, text: impl Into<String>) -> Self {
        self.shortcut = Some(text.into());
        self
    }
    /// Keep the menu open after a click inside it; entries close it themselves.
    pub(crate) fn anchor(mut self, path: impl Into<String>) -> Self {
        self.anchor = Some(path.into());
        self
    }

    pub fn stays_open(mut self) -> Self {
        self.stays_open = true;
        self
    }
    /// Keep the place of the icon, without the icon.
    pub fn hidden_icon(mut self, hidden: bool) -> Self {
        self.hidden_icon = hidden;
        self
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    fn native(&self, ui: &Ui) -> egui::Button<'static> {
        let mut atoms = egui::Atoms::default();
        // A main action that is not available yet must not outshine the ones that are.
        let muted = self.fill.is_some() && !ui.is_enabled();
        if let Some(image) = crate::classic::icon(ui, &self.icon) {
            atoms.push_right(if self.hidden_icon { image.tint(Color32::TRANSPARENT) } else { image });
        }
        // Keep the icon and caption together; left_text inserts an expanding gap.
        if !self.icon_only {
            atoms.push_right(if muted { self.label.clone().into() } else { self.text.clone() });
        }
        let mut inner = egui::Button::new(atoms)
            .min_size(if self.min_size.y == HEIGHT {
                egui::vec2(if self.icon_only { 21.0 } else { self.min_size.x }, 20.0)
            } else { self.min_size })
            .gap(if self.icon_only { 0.0 } else { 6.0 });
        if self.inline {
            inner = inner.frame(false);
        }
        if self.row {
            inner = inner.frame_when_inactive(self.selected == Some(true));
        }
        if let Some(fill) = self.fill.filter(|_| !muted) {
            inner = inner.fill(fill);
        }
        if let Some(selected) = self.selected {
            inner = inner.selected(selected);
        }
        if let Some(shortcut) = &self.shortcut {
            inner = inner.shortcut_text(shortcut.clone());
        }
        inner
    }

    fn describe(&self, ui: &Ui, response: Response) -> Response {
        if !self.inline && !self.row && !egui::containers::menu::is_in_menu(ui) {
            crate::classic::bevel(ui, response.rect, response.is_pointer_button_down_on() || self.selected == Some(true));
            if response.has_focus() && response.enabled() {
                crate::classic::focus(ui, response.rect.shrink(3.0));
            }
        }
        response.widget_info(|| match self.selected {
            Some(selected) => {
                WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &self.label)
            }
            None => WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &self.label),
        });
        if let Some(path) = &self.anchor { crate::automation::mark(&response, path); }
        if let Some(hint) = self.hint.as_ref().or(self.icon_only.then_some(&self.label)) {
            response.on_hover_text(hint).on_disabled_hover_text(hint)
        } else {
            response
        }
    }

    pub fn menu<R>(
        self,
        ui: &mut Ui,
        content: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<Option<R>> {
        let padding = ui.spacing().button_padding;
        let interact = ui.spacing().interact_size;
        self.spacing(ui);
        let button = self.native(ui);
        let (response, inner) = if egui::containers::menu::is_in_menu(ui) {
            let mut menu = egui::containers::menu::SubMenuButton::from_button(
                button.right_text(egui::containers::menu::SubMenuButton::arrow_atom(None)),
            );
            if self.stays_open {
                menu = menu.config(
                    egui::containers::menu::MenuConfig::new()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                );
            }
            menu.ui(ui, content)
        } else {
            let mut menu = egui::containers::menu::MenuButton::from_button(button);
            if self.stays_open {
                menu = menu.config(
                    egui::containers::menu::MenuConfig::new()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                );
            }
            let shown = menu.ui(ui, content);
            if shown.1.is_some() { crate::classic::keep_above(&shown.0); }
            shown
        };
        ui.spacing_mut().button_padding = padding;
        ui.spacing_mut().interact_size = interact;
        InnerResponse::new(inner.map(|r| r.inner), self.describe(ui, response))
    }
}

impl Widget for Button {
    fn ui(self, ui: &mut Ui) -> Response {
        // Keep the native allocation in the parent layout so wrapped toolbars
        // measure the whole button before deciding where to place it.
        let padding = ui.spacing().button_padding;
        let interact = ui.spacing().interact_size;
        self.spacing(ui);
        let response = ui.add(self.native(ui));
        ui.spacing_mut().button_padding = padding;
        ui.spacing_mut().interact_size = interact;
        self.describe(ui, response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn icon_button_keeps_its_label_keyboard_activation_and_compact_size() {
        let mut h = Harness::builder()
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(
                |ui, count: &mut usize| {
                    if ui
                        .add(Button::icon(crate::icons::ROTATE, "Refresh").anchor("test.refresh"))
                        .clicked()
                    {
                        *count += 1;
                    }
                },
                0,
            );
        h.run_steps(2);
        let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "Refresh");
        assert!(button.rect().width() <= 30.0 && button.rect().height() >= 20.0);
        button.focus();
        h.key_press(egui::Key::Space);
        h.run();
        assert_eq!(*h.state(), 1);
    }

    #[test]
    fn disabled_selected_actions_keep_their_semantics() {
        let mut h = Harness::new_ui(|ui| {
            ui.add_enabled(
                false,
                Button::new(crate::icons::GEAR, "Settings").selected(true).anchor("test.settings"),
            );
        });
        h.run();
        let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "Settings");
        assert!(button.accesskit_node().is_disabled());
        assert_eq!(
            button.accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True)
        );
    }
}
