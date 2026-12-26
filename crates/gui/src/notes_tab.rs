




use crate::i18n::tr;
use egui::Ui;

use crate::{app::ProfileForm, theme::Tokens, widgets::group_box};

pub fn ui(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm) {
    group_box(ui, tr("Profile notes"), t.card, |ui| {
        crate::automation::field(ui.add_sized(
            [ui.available_width(), (ui.available_height() - crate::buttons::HEIGHT - 12.0).max(100.0)],
            egui::TextEdit::multiline(&mut form.preferences.notes)
                .hint_text(tr("Type profile notes here...")),
        ), "notes_tab.notes");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn reference_notes_editor_is_present_and_editable_with_profile_storage() {
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 360.0])
            .build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                let theme = Tokens::get(ui.ctx());
                let mut form = ProfileForm::new(&crate::settings::Settings::default());
                super::ui(ui, &theme, &mut form);
            });
        harness.run();
        assert!(!harness
            .get_by_role(egui::accesskit::Role::MultilineTextInput)
            .accesskit_node()
            .is_disabled());
    }
}
