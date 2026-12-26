//! Choosing the host whose settings this one takes over.

use crate::classic::ComboExt as _;
use crate::i18n::tr;
use std::sync::Arc;

use egui::Ui;
use vault_core::{FollowPreferences, ProfilePreferences, SettingsGroup};

use crate::app::ProfileForm;
use crate::core::Core;
use crate::theme::Tokens;

pub struct Candidate { pub id: String, pub name: String, pub preferences: ProfilePreferences }

fn label(group: SettingsGroup) -> (&'static str, &'static str) {
    match group {
        SettingsGroup::Terminal => (tr("Terminal"), tr("Colours, font, scrollback, cursor, recording and the rest of the Terminal tab")),
        SettingsGroup::Connection => (tr("Connection and login"), tr("Reconnecting, what opens after login, the local command and the rest of this tab")),
        SettingsGroup::Proxy => (tr("Proxy and jump host"), tr("The way to the server; passwords are not taken over")),
        SettingsGroup::Encryption => (tr("Encryption"), tr("Algorithms of the SSH tab")),
        SettingsGroup::Files => (tr("Files"), tr("The SFTP tab, without drives and column widths")),
        SettingsGroup::Safety => (tr("Safety"), tr("Whether the server is protected and what AI agents may do")),
    }
}

/// The hosts, read again every second while the tab is shown.
fn candidates(ui: &Ui, core: &Core) -> Arc<Vec<Candidate>> {
    let id = egui::Id::unique("follow-candidates");
    let now = ui.input(|i| i.time);
    if let Some((at, list)) = ui.data(|d| d.get_temp::<(f64, Arc<Vec<Candidate>>)>(id)) {
        if (0.0..1.0).contains(&(now - at)) { return list; }
    }
    let list = Arc::new(core.settings_of_profiles());
    ui.data_mut(|d| d.insert_temp(id, (now, list.clone())));
    list
}

/// Where the form differs from the template, its owner wants something of their own.
fn keep_own(form: &mut ProfilePreferences, template: &ProfilePreferences) {
    let own: Vec<_> = form.follow.groups.iter().copied().filter(|g| !g.same(template, form)).collect();
    form.follow.groups.retain(|g| !own.contains(g));
}

pub fn ui(ui: &mut Ui, t: &Tokens, core: &Core, form: &mut ProfileForm) {
    let all = candidates(ui, core);
    let own_id = all.iter().find(|c| Some(&c.name) == form.original.as_ref()).map(|c| c.id.clone());
    let followers: Vec<_> = all.iter().filter(|c| own_id.is_some() && c.preferences.follow.template == own_id).map(|c| c.name.as_str()).collect();
    crate::widgets::group_box(ui, tr("Same settings as another host"), t.card, |ui| {
        ui.set_width(ui.available_width());
        if !followers.is_empty() {
            crate::dialogs::description(ui, tr!("Changes here also change: {}.", followers.join(", ")));
            return;
        }
        let preferences = &mut form.preferences;
        let current = preferences.follow.template.as_ref().and_then(|id| all.iter().find(|c| &c.id == id));
        let mut chosen = None;
        let template = egui::ComboBox::from_id_salt("follow-template").width(ui.available_width()).truncate()
            .selected_text(current.map_or(tr("No, its own settings"), |c| c.name.as_str()))
            .show_styled(ui, |ui| {
                if crate::automation::named(ui.selectable_label(current.is_none(), tr("No, its own settings")), "template.none").clicked() { chosen = Some(None); }
                for c in all.iter().filter(|c| Some(&c.id) != own_id.as_ref() && c.preferences.follow.template.is_none()) {
                    if crate::automation::named(ui.selectable_label(current.is_some_and(|now| now.id == c.id), &c.name), &format!("template.item.{:x}", crate::automation::key(&c.id))).clicked() { chosen = Some(Some(c)); }
                }
            })
            .response;
        template.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, tr("Same settings as")));
        crate::automation::mark(&template, "options.follow");
        match chosen {
            Some(None) => preferences.follow = FollowPreferences::default(),
            Some(Some(c)) => {
                // The usual wish; what is often different stays as it is.
                let groups = vec![SettingsGroup::Terminal, SettingsGroup::Connection, SettingsGroup::Proxy, SettingsGroup::Encryption];
                for group in &groups { group.copy(&c.preferences, preferences); }
                preferences.follow = FollowPreferences { template: Some(c.id.clone()), groups };
            }
            None => {}
        }
        let current = preferences.follow.template.as_ref().and_then(|id| all.iter().find(|c| &c.id == id));
        let Some(template) = current else {
            crate::dialogs::description(ui, tr("Set up one host, choose it in the others, and change them all in one place."));
            return;
        };
        keep_own(preferences, &template.preferences);
        for group in SettingsGroup::ALL {
            let (name, hint) = label(group);
            let mut on = preferences.follow.groups.contains(&group);
            if crate::automation::check(crate::classic::checkbox(ui, &mut on, name), &format!("follow.{group:?}").to_ascii_lowercase()).on_hover_text(hint).changed() {
                if on { group.copy(&template.preferences, preferences); preferences.follow.groups.push(group); }
                else { preferences.follow.groups.retain(|g| *g != group); }
            }
        }
        crate::dialogs::description(ui, tr!("What is ticked follows {}. Changing such a setting here takes the tick off.", template.name));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_ones_own_ends_following_only_that_group() {
        let mut template = ProfilePreferences::default();
        template.options.ipv6 = true;
        let mut form = ProfilePreferences::default();
        form.follow.groups = vec![SettingsGroup::Connection, SettingsGroup::Safety];
        SettingsGroup::Connection.copy(&template, &mut form);
        keep_own(&mut form, &template);
        assert_eq!(form.follow.groups.len(), 2);
        form.options.ipv6 = false;
        keep_own(&mut form, &template);
        assert_eq!(form.follow.groups, [SettingsGroup::Safety]);
    }
}
