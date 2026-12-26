use crate::i18n::tr;
use crate::app::ProfileForm;
use crate::theme::Tokens;
use crate::widgets::group_box;
use egui::Ui;

const GAP: f32 = 4.0;

pub fn ui(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm) -> bool {
    group_box(ui, tr("Remote Unlock (Dropbear in initramfs)"), t.card, |ui| {
        crate::automation::check(crate::classic::checkbox(ui, 
            &mut form.preferences.remote_unlock.enabled,
            tr("Enable remote unlock"),
        ), "unlock.remote")
        .on_hover_text(
            tr("Unlock an encrypted root (LUKS) over SSH to Dropbear running in the initramfs."),
        );
        let enabled = form.preferences.remote_unlock.enabled;
        ui.add_enabled_ui(enabled, |ui| {
            crate::automation::check(crate::classic::checkbox(ui, 
                &mut form.preferences.remote_unlock.unlock_before_connect,
                tr("Unlock automatically before connecting"),
            ), "unlock_tab.unlock_before_connect")
            .on_hover_text(
                tr("Before any connect (SSH/VNC/RDP/Mosh) on this profile, if the main port is \
                 down, unlock via Dropbear and wait for the booted system to come up."),
            );
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("SSH port"));
                crate::automation::field(ui.add(
                    egui::DragValue::new(&mut form.preferences.remote_unlock.port)
                        .range(1..=65535),
                ), "unlock_tab.port")
                .labelled_by(id);
                ui.add(egui::Label::new(tr("Port of the Dropbear server that runs before the system boots")).truncate());
            });
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("User"));
                crate::automation::field(ui.add(
                    egui::TextEdit::singleline(&mut form.preferences.remote_unlock.user)
                        .hint_text("root")
                        .desired_width(ui.available_width()),
                ), "unlock_tab.user")
                .labelled_by(id);
            });
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("Identity file"));
                crate::automation::field(ui.add(
                    egui::TextEdit::singleline(&mut form.preferences.remote_unlock.identity_file)
                        .hint_text("~/.ssh/remote-luks")
                        .desired_width(ui.available_width()),
                ), "unlock_tab.identity_file")
                .labelled_by(id);
            });
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("Unlock command"));
                crate::automation::field(ui.add(
                    egui::TextEdit::singleline(&mut form.preferences.remote_unlock.unlock_command)
                        .hint_text("cryptroot-unlock")
                        .desired_width(ui.available_width()),
                ), "unlock_tab.unlock_command")
                .labelled_by(id);
            })
            .response
            .on_hover_text(
                tr("cryptroot-unlock (Debian/Ubuntu), unlock (dracut), console_auth, \
                 or systemd-tty-ask-password-agent."),
            );
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("LUKS passphrase"));
                crate::automation::field(ui.add(
                    egui::TextEdit::singleline(
                        &mut form.preferences.remote_unlock.luks_passphrase,
                    )
                    .password(true)
                    .hint_text(tr("encrypted-root passphrase"))
                    .desired_width(ui.available_width()),
                ), "unlock.luks")
                .labelled_by(id);
            })
            .response
            .on_hover_text(tr("Stored encrypted with the vault; sent over the SSH channel to the unlock command."));
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("Wait for boot"));
                crate::automation::field(ui.add(
                    egui::DragValue::new(
                        &mut form.preferences.remote_unlock.wait_for_boot_seconds,
                    )
                    .range(0..=600)
                    .suffix(tr(" s")),
                ), "unlock_tab.wait_for_boot_seconds")
                .labelled_by(id);
                ui.add(egui::Label::new(tr("How long to wait for the system after unlocking")).truncate());
            });
        });
        ui.add_space(GAP);
    });
    ui.add_space(6.0);
    group_box(ui, tr("Wake-on-LAN"), t.card, |ui| {
        crate::automation::check(crate::classic::checkbox(ui, &mut form.preferences.wake_on_lan.enabled, tr("Send a magic packet")), "unlock.wake")
            .on_hover_text(
                tr("Power on a switched-off host by its NIC's MAC address before connecting."),
            );
        let enabled = form.preferences.wake_on_lan.enabled;
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("MAC address"));
                crate::automation::field(ui.add(
                    egui::TextEdit::singleline(&mut form.preferences.wake_on_lan.mac)
                        .hint_text("aa:bb:cc:dd:ee:ff")
                        .desired_width(ui.available_width()),
                ), "unlock_tab.mac")
                .labelled_by(id);
            });
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("Broadcast"));
                crate::automation::field(ui.add(
                    egui::TextEdit::singleline(&mut form.preferences.wake_on_lan.broadcast)
                        .hint_text("255.255.255.255")
                        .desired_width(ui.available_width()),
                ), "unlock_tab.broadcast")
                .labelled_by(id);
            });
            ui.horizontal(|ui| {
                let id = crate::widgets::form_label(ui, tr("Wait"));
                crate::automation::field(ui.add(
                    egui::DragValue::new(&mut form.preferences.wake_on_lan.wait_seconds)
                        .range(0..=600)
                        .suffix(tr(" s")),
                ), "unlock_tab.wait_seconds")
                .labelled_by(id);
                ui.add(egui::Label::new(tr("Pause after the packet, before connecting")).truncate());
            });
        });
        ui.add_space(GAP);
    });
    ui.add_space(6.0);
    crate::automation::named(ui.add_enabled(form.preferences.remote_unlock.enabled, crate::buttons::Button::new(crate::icons::KEY, tr("Unlock now"))), "unlock_tab.unlock_now")
        .clicked()
}
