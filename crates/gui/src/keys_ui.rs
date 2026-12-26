









use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::{mark, tr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use egui::{FontId, Rect, RichText, Sense, Stroke, Vec2};

use crate::core::{lock, Core};
use crate::key_index::KeyEntry;
use crate::theme::Tokens;


pub const ALGORITHMS: [(&str, &[(u32, keyring::KeyType)]); 4] = [
    (
        "RSA",
        &[
            (3072, keyring::KeyType::Rsa3072),
            (2048, keyring::KeyType::Rsa2048),
            (4096, keyring::KeyType::Rsa4096),
        ],
    ),
    ("ECDSA", &[(256, keyring::KeyType::EcdsaP256)]),
    ("Ed25519", &[(256, keyring::KeyType::Ed25519)]),
    // One fixed size.
    ("ML-DSA-44 + Ed25519", &[(0, keyring::KeyType::MlDsa44Ed25519)]),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportKind {
    Ssh2,
    OpenSsh,
    PrivateOpenSsh,
    PrivatePutty,
}

#[derive(Clone)]
enum Dialog {
    Generate {
        slot: String,
        algorithm: usize,
        size: usize,
        comment: String,
        passphrase: String,
        confirm: String,
        error: Option<String>,
    },
    Modify {
        id: String,
        name: String,
        error: Option<String>,
    },
    Remove {
        id: String,
    },
    Import {
        path: String,
        name: String,
        passphrase: String,
        error: Option<String>,
    },
    Export {
        id: String,
        kind: ExportKind,
    },
    SaveExport {
        id: String,
        kind: ExportKind,
        path: String,
        passphrase: String,
        confirm: String,
        error: Option<String>,
    },
    Unlock {
        id: String,
        passphrase: String,
        error: Option<String>,
    },
    ChangePassphrase {
        id: String,
        current: String,
        new: String,
        confirm: String,
        error: Option<String>,
    },
}

type Pending = Arc<Mutex<Option<Result<KeyEntry, String>>>>;

#[derive(Default)]
pub struct ClientKeyManager {
    selected: Option<String>,
    dialog: Option<Dialog>,
    message: Option<(String, bool)>,
    generating: Pending,
    busy: bool,
}

impl ClientKeyManager {
    pub fn show(&mut self, ctx: &egui::Context, core: &Arc<Core>, open: &mut bool) {
        if !*open {
            if let Some(mut dialog) = self.dialog.take() {
                clear_dialog_secrets(&mut dialog);
            }
            return;
        }
        let t = Tokens::get(ctx);
        if let Some(done) = lock(&self.generating).take() {
            self.busy = false;
            match audit::observe(done, "keys", "show", file!(), line!()) {
                Ok(entry) => {
                    self.message = Some((tr!("Generated {}.", entry.name), false));
                    self.selected = Some(entry.id);
                    if let Some(mut dialog) = self.dialog.take() {
                        clear_dialog_secrets(&mut dialog);
                    }
                    self.dialog = None;
                }
                Err(e) => {
                    if let Some(Dialog::Generate { error, .. }) = &mut self.dialog {
                        *error = Some(e);
                    } else {
                        self.message = Some((e, true));
                    }
                }
            }
        }
        let keys = core.keys();
        if self
            .selected
            .as_ref()
            .is_some_and(|id| !keys.iter().any(|k| &k.id == id))
        {
            self.selected = None;
        }
        let selected = self
            .selected
            .as_ref()
            .and_then(|id| keys.iter().find(|k| &k.id == id))
            .cloned();
        crate::dialogs::Dialog::new(tr("Client key manager"))
            .id(egui::Id::NULL.with("client-key-manager"))
            .default_size([908.0, 580.0])
            .min_width(600.0)
            
            .open(open)
            .show(ctx, |ui| {
                crate::dialogs::description(ui, tr("Manage the SSH keys used to authenticate to your servers."));
                ui.add_space(4.0);
                self.buttons(ui, core, selected.as_ref(), &keys);
                ui.add_space(12.0);
                self.table(ui, &t, core, &keys);
                if !core.is_unlocked() {
                    ui.colored_label(
                        t.warning,
                        tr("Unlock the vault to generate, import or export keys."),
                    );
                }
                if let Some((m, err)) = &self.message {
                    crate::automation::text(&ui.colored_label(if *err { t.danger } else { t.text_dim }, crate::i18n::shown(m)), "keys_ui.message");
                }
                ui.add_space(6.0);
                let facts = selected.as_ref().and_then(Core::key_facts);
                let value = |s: Option<&str>| s.unwrap_or("").to_string();
                let rows = [
                    (
                        tr("Comment:"),
                        value(selected.as_ref().map(|k| k.comment.as_str())),
                    ),
                    (
                        tr("SHA-256 fingerprint:"),
                        value(facts.as_ref().map(|f| f.sha256.as_str())),
                    ),
                    (
                        tr("MD5 fingerprint:"),
                        value(facts.as_ref().map(|f| f.md5.as_str())),
                    ),
                    (
                        tr("Bubble-babble:"),
                        value(facts.as_ref().map(|f| f.bubblebabble.as_str())),
                    ),
                ];
                crate::widgets::group_box(ui, tr("Selected key"), t.card, |ui| {
                    if selected.is_none() {
                        crate::dialogs::description(ui, tr("Select a key to inspect its fingerprints and comment."));
                        return;
                    }
                    egui::Grid::new("client-key-details").num_columns(2).spacing([12.0, 6.0]).min_row_height(20.0)
                        .max_col_width((ui.available_width() - 170.0).max(80.0)).show(ui, |ui| {
                            const FACTS: [&str; 4] = ["comment", "sha256", "md5", "bubble_babble"];
                        for (index, (label, value)) in rows.into_iter().enumerate() {
                                ui.label(label);
                                let shown = ui.add(egui::Label::new(RichText::new(&value)
                                    .font(crate::theme::mono(11.5))).truncate().sense(Sense::click()));
                                crate::automation::mark(&shown, &format!("keys_ui.fact.{}", FACTS[index]));
                    if !value.is_empty() && shown.clicked() { ui.ctx().copy_text(value.clone()); }
                                ui.end_row();
                            }
                        });
                });
                crate::dialogs::footer(ui, |ui| { if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Close"))), "keys_ui.close").clicked() { ui.close_kind(egui::UiKind::Window); } });
            });
        if !*open {
            self.dialog = None;
            return;
        }
        self.dialog_ui(ctx, core, &t, &keys);
    }

    fn buttons(
        &mut self,
        ui: &mut egui::Ui,
        core: &Arc<Core>,
        selected: Option<&KeyEntry>,
        keys: &[KeyEntry],
    ) {
        const LOCKED: &str = mark("Unlock the vault first.");
        let unlocked = core.is_unlocked();
        let has = selected.is_some();
        ui.horizontal_wrapped(|ui| {
                if crate::automation::named(ui
                    .add_enabled(
                        unlocked && !self.busy,
                        crate::dialogs::primary(ui, crate::icons::KEY, tr("Generate key")).min_size(Vec2::new(150.0, 0.0)),
                    ), "keys_ui.buttons.generate_key")
                    .on_disabled_hover_text(if unlocked {
                        tr("A key is already being generated.")
                    } else {
                        tr(LOCKED)
                    })
                    .clicked()
                {
                    self.dialog = Some(Dialog::Generate {
                        slot: next_slot(keys).to_string(),
                        algorithm: 0,
                        size: 0,
                        comment: default_comment(),
                        passphrase: String::new(),
                        confirm: String::new(),
                        error: None,
                    });
                }

                if crate::automation::named(ui
                    .add_enabled(unlocked, crate::buttons::Button::new(crate::icons::IMPORT, tr("Import"))), "keys_ui.buttons.import")
                    .on_disabled_hover_text(tr(LOCKED))
                    .clicked()
                {
                    self.dialog = Some(Dialog::Import {
                        path: String::new(),
                        name: format!("Global {}", next_slot(keys)),
                        passphrase: String::new(),
                        error: None,
                    });
                }
                if crate::automation::named(ui
                    .add_enabled(has, crate::buttons::Button::new(crate::icons::EXPORT, tr("Export"))), "keys_ui.buttons.export")
                    .on_disabled_hover_text(tr("Select a key to export."))
                    .clicked()
                {
                    self.dialog = selected.map(|k| Dialog::Export {
                        id: k.id.clone(),
                        kind: ExportKind::Ssh2,
                    });
                }
                if crate::automation::named(ui
                    .add_enabled(
                        has,
                        crate::buttons::Button::new(crate::icons::PEN_TO_SQUARE, tr("Modify")).min_size(Vec2::new(120.0, 0.0)),
                    ), "keys_ui.buttons.modify")
                    .on_hover_text(tr("Rename the selected key (or double-click it)."))
                    .on_disabled_hover_text(tr("Select a key to modify."))
                    .clicked()
                {
                    self.dialog = selected.map(modify_dialog);
                }
                if ui
                    .add_enabled(unlocked && has, crate::buttons::Button::new(crate::icons::KEY, tr("Change passphrase")).anchor("keys_ui.change_passphrase"))
                    .on_disabled_hover_text(if unlocked { tr("Select a key first.") } else { tr(LOCKED) })
                    .clicked()
                {
                    self.dialog = selected.map(|k| Dialog::ChangePassphrase {
                        id: k.id.clone(),
                        current: String::new(),
                        new: String::new(),
                        confirm: String::new(),
                        error: None,
                    });
                }
                if has {
                    let id = selected.map(|k| k.id.as_str()).unwrap_or_default();
                    let encrypted = core.key_is_encrypted(id).unwrap_or(false);
                    if encrypted
                        && !core.key_is_unlocked(id)
                        && crate::automation::named(ui
                            .add_enabled(unlocked, crate::buttons::Button::new(crate::icons::KEY, tr("Unlock key"))), "keys_ui.buttons.unlock_key")
                            .on_disabled_hover_text(tr(LOCKED))
                            .clicked()
                    {
                        self.dialog = selected.map(|k| Dialog::Unlock {
                            id: k.id.clone(),
                            passphrase: String::new(),
                            error: None,
                        });
                    }
                }
                if crate::automation::named(ui
                    .add_enabled(has, crate::dialogs::danger(ui, crate::icons::TRASH, tr("Remove"))), "keys_ui.buttons.remove")
                    .on_hover_text(tr("Remove the selected key."))
                    .on_disabled_hover_text(tr("Select a key to remove."))
                    .clicked()
                {
                    self.dialog = selected.map(|k| Dialog::Remove { id: k.id.clone() });
                }
        });
    }

    fn table(&mut self, ui: &mut egui::Ui, t: &Tokens, core: &Core, keys: &[KeyEntry]) {
        let widths = [90.0, 116.0, 46.0, 76.0, 210.0, 140.0, 140.0, 200.0];
        let width = widths.iter().sum();
        let headers: [&str; 8] = [
            tr("Location"),
            tr("Algorithm"),
            tr("Size"),
            tr("Passphrase"),
            tr("SHA-256 Fingerprint"),
            tr("MD5 Fingerprint"),
            tr("Bubble Babble"),
            tr("Comment"),
        ];
        let list = egui::Frame::new()
            .fill(t.field)
            .stroke(Stroke::new(1.0, t.card_border))
            .inner_margin(1.0)
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("client-key-table")
                    .max_height((ui.available_height() - 240.0).clamp(70.0, 220.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let top = ui.cursor().top();
                        for row in 0usize..=keys.len().max(10) {
                            let (rect, response) = ui.allocate_exact_size(
                                Vec2::new(width, 18.0),
                                if row == 0 {
                                    Sense::hover()
                                } else {
                                    Sense::click()
                                },
                            );
                            let entry = row.checked_sub(1).and_then(|i| keys.get(i));
                            let selected =
                                entry.is_some_and(|k| self.selected.as_ref() == Some(&k.id));
                            if row == 0 || selected || (entry.is_some() && response.hovered()) {
                                
                                let picked = t.accent;
                                let fill = if selected {
                                    picked
                                } else if row == 0 {
                                    t.chrome
                                } else {
                                    t.hover
                                };
                                ui.painter().rect_filled(rect, 0.0, fill);
                            }
                            let cells: Vec<String> = if row == 0 {
                                headers.iter().map(|s| s.to_string()).collect()
                            } else if let Some(k) = entry {
                                let f = Core::key_facts(k);
                                vec![
                                    k.name.clone(),
                                    f.as_ref()
                                        .map(|f| f.algorithm.clone())
                                        .unwrap_or_else(|| k.algorithm.clone()),
                                    f.as_ref()
                                        .and_then(|f| f.bits)
                                        .map(|b| b.to_string())
                                        .unwrap_or_default(),
                                    if !core.is_unlocked() {
                                        tr("locked").into()
                                    } else if core.key_is_encrypted(&k.id).unwrap_or(false) {
                                        tr("yes").into()
                                    } else {
                                        tr("no").into()
                                    },
                                    f.as_ref().map(|f| f.sha256.clone()).unwrap_or_default(),
                                    f.as_ref().map(|f| f.md5.clone()).unwrap_or_default(),
                                    f.as_ref()
                                        .map(|f| f.bubblebabble.clone())
                                        .unwrap_or_default(),
                                    k.comment.clone(),
                                ]
                            } else {
                                vec![String::new(); headers.len()]
                            };
                            let mut x = rect.left();
                            for (cell, w) in cells.iter().zip(widths) {
                                let cell_rect = Rect::from_min_size(
                                    egui::pos2(x, rect.top()),
                                    Vec2::new(w, rect.height()),
                                );
                                
                                
                                if row == 0 { crate::classic::bevel(ui, cell_rect, false); }
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    cell.clone(),
                                    FontId::proportional(12.0),
                                    if selected { t.accent_text } else if row == 0 { t.text_dim } else { t.text },
                                );
                                job.wrap = egui::text::TextWrapping::truncate_at_width(w - 9.0);
                                let galley = ui.painter().layout_job(job);
                                let pos =
                                    egui::pos2(x + 5.0, rect.center().y - galley.size().y / 2.0);
                                ui.painter()
                                    .with_clip_rect(cell_rect)
                                    .galley(pos, galley, t.text);
                                x += w;
                                ui.painter().vline(
                                    x,
                                    rect.y_range(),
                                    Stroke::new(1.0, t.separator),
                                );
                            }
                            ui.painter().hline(
                                rect.x_range(),
                                rect.bottom(),
                                Stroke::new(1.0, t.separator),
                            );
                            if let Some(k) = entry {
                                crate::automation::mark(&response, &format!("keys.item.{:x}", crate::automation::key(&k.id)));
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::ListItem,
                                        ui.is_enabled(),
                                        selected,
                                        format!("{} {}", k.name, k.fingerprint),
                                    )
                                });
                                crate::automation::value(&response, &k.name);
                                if response.clicked() || response.double_clicked() {
                                    self.selected = Some(k.id.clone());
                                }
                                if response.double_clicked() {
                                    self.dialog = Some(modify_dialog(k));
                                }
                                response.on_hover_text(
                                    headers
                                        .iter()
                                        .zip(&cells)
                                        .map(|(h, v)| format!("{h}: {v}"))
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                );
                            } else if response.clicked() {
                                self.selected = None;
                            }
                        }
                        if keys.is_empty() {
                            let at = egui::pos2(ui.clip_rect().center().x, top + 70.0);
                            crate::widgets::table_hint(ui, at, tr("No keys yet. Generate a new one or import an existing file."), t.text_dim);
                        }
                    }).anchor(ui, "keys.list");
            });
        crate::classic::bevel(ui, list.response.rect, true);
    }

    fn dialog_ui(&mut self, ctx: &egui::Context, core: &Arc<Core>, t: &Tokens, keys: &[KeyEntry]) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut close = false;
        let mut next = None;
        let title = match &dialog {
            Dialog::Generate { .. } => tr("Generate keypair"),
            Dialog::Modify { .. } => tr("Modify key"),
            Dialog::Remove { .. } => tr("Remove client key"),
            Dialog::Import { .. } => tr("Import private key"),
            Dialog::Export { .. } => tr("Export key"),
            Dialog::SaveExport { kind, .. } => if matches!(kind, ExportKind::PrivateOpenSsh | ExportKind::PrivatePutty) { tr("Save private key") } else { tr("Save public key") },
            Dialog::Unlock { .. } => tr("Unlock client key"),
            Dialog::ChangePassphrase { .. } => tr("Change client key passphrase"),
        };
        let modal = crate::dialogs::Dialog::new(title).id(egui::Id::NULL.with("client-key-manager-action")).modal().show(ctx, |ui| {
            match &mut dialog {
                Dialog::Generate { slot, algorithm, size, comment, passphrase, confirm, error } => {
                    crate::dialogs::form_width(ui);

                    egui::Grid::new("gen-keypair").num_columns(3).spacing([10.0, 4.0]).show(ui, |ui| {
                        let loc_label = ui.label(tr("Location"));
                        let alg_label = ui.label(tr("Algorithm"));
                        let size_label = ui.label(tr("Size"));
                        ui.end_row();
                        ui.horizontal(|ui| {
                            crate::automation::field(ui.add_enabled(false, egui::TextEdit::singleline(&mut "Global".to_string()).desired_width(64.0)), "keys.scope").labelled_by(loc_label.id)
                                .on_disabled_hover_text(tr("Keys live in the vault and are available to every profile; there are no per-profile key locations."));
                            crate::automation::field(ui.add(egui::TextEdit::singleline(slot).desired_width(40.0)), "keys.slot").labelled_by(loc_label.id);
                        });
                        let before = *algorithm;
                        crate::automation::combo(egui::ComboBox::from_id_salt("gen-alg").selected_text(ALGORITHMS[*algorithm].0).width(170.0).show_styled(ui, |ui| {
                            for (i, (name, _)) in ALGORITHMS.iter().enumerate() {
                                crate::automation::named(ui.selectable_value(algorithm, i, *name), &format!("keys.algorithm.{i}"));
                            }
                        }), "keys.algorithm").response.labelled_by(alg_label.id);
                        if before != *algorithm {
                            *size = 0;
                        }
                        let sizes = ALGORITHMS[*algorithm].1;
                        let shown = |bits: u32| if bits == 0 { "—".to_owned() } else { bits.to_string() };
                        crate::automation::combo(egui::ComboBox::from_id_salt("gen-size").selected_text(shown(sizes[*size].0)).width(60.0).show_styled(ui, |ui| {
                            for (i, (bits, _)) in sizes.iter().enumerate() {
                                crate::automation::named(ui.selectable_value(size, i, shown(*bits)), &format!("keys.bits.{bits}"));
                            }
                        }), "keys.size").response.labelled_by(size_label.id);
                        ui.end_row();
                    });
                    if ALGORITHMS[*algorithm].1[*size].1 == keyring::KeyType::MlDsa44Ed25519 {
                        ui.label(RichText::new(tr("Safe against quantum computers. The server needs OpenSSH 10.6 or later; keep another key for older ones.")).color(t.text_dim));
                    }
                    ui.add_space(4.0);
                    crate::dialogs::field(ui, tr("Passphrase (optional)"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(passphrase).password(true).desired_width(f32::INFINITY)), "keys.generate.password").labelled_by(label));
                    crate::dialogs::field(ui, tr("Confirm passphrase"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(confirm).password(true).desired_width(f32::INFINITY)), "keys.generate.confirm").labelled_by(label));
                    ui.label(RichText::new(tr("The client key will not be passphrase protected if an empty passphrase is supplied.")).color(t.text_dim));
                    let l = ui.label(tr("Comment"));
                    crate::automation::field(ui.add(egui::TextEdit::multiline(comment).desired_rows(2).desired_width(f32::INFINITY)), "keys.generate.comment").labelled_by(l.id);
                    if let Some(e) = error {
                        crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e.as_str())));
                    }
                    ui.add_space(6.0);
                    crate::dialogs::footer(ui, |ui| {
                        let name = format!("Global {}", slot.trim());
                        let go = crate::automation::named(ui.add_enabled(!self.busy && !slot.trim().is_empty(), crate::dialogs::primary(ui, crate::icons::KEY, tr("Generate"))), "keys_ui.dialog_ui.generate");
                        if go.clicked() {
                            self.busy = true;
                            *error = None;
                            if passphrase != confirm {
                                self.busy = false;
                                *error = Some(tr("the passphrases differ").into());
                                return;
                            }
                            let kind = ALGORITHMS[*algorithm].1[*size].1;
                            let comment = comment.trim().to_string();
                            let passphrase = (!passphrase.is_empty()).then(|| passphrase.clone());
                            let (c, slot_out, ctx) = (core.clone(), self.generating.clone(), ui.ctx().clone());
                            core.runtime().spawn_blocking(move || {
                                *lock(&slot_out) = Some(c.generate_key_with_passphrase(kind, &name, &comment, passphrase.as_deref()));
                                ctx.request_repaint();
                            });
                        }
                        if self.busy {
                            crate::classic::busy(ui);
                        }
                        if crate::automation::named(ui.add_enabled(!self.busy, crate::dialogs::secondary(tr("Cancel"))), "keys.generate.cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Modify { id, name, error } => {
                    crate::dialogs::form_width(ui);

                    crate::dialogs::field(ui, tr("Location"), |ui, label| crate::automation::field(ui.text_edit_singleline(name), "keys.rename.name").labelled_by(label));
                    if let Some(e) = error {
                        crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e.as_str())));
                    }
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    crate::dialogs::footer(ui, |ui| {
                        if crate::automation::named(ui.add_enabled(!name.trim().is_empty(), crate::dialogs::primary(ui, crate::icons::SAVE, tr("Save"))), "keys.rename.save").on_disabled_hover_text(tr("Enter a location name.")).clicked()
                            || (enter && !name.trim().is_empty())
                        {
                            match audit::observe(core.rename_key(id, name.trim()), "keys", "dialog_ui", file!(), line!()) {
                                Ok(_) => {
                                    self.message = Some((tr("Key renamed.").into(), false));
                                    close = true;
                                }
                                Err(e) => *error = Some(e),
                            }
                        }
                        if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "keys.rename.cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Remove { id } => {
                    crate::dialogs::form_width(ui);

                    let name = keys.iter().find(|k| &k.id == id).map(|k| k.name.clone()).unwrap_or_default();
                    ui.label(tr!("Remove {name} from the vault? This cannot be undone.", name));
                    crate::dialogs::footer(ui, |ui| {
                        if crate::automation::named(ui.add(crate::dialogs::danger(ui, crate::icons::TRASH, tr("Remove"))), "keys_ui.dialog_ui.remove").clicked() {
                            self.message = Some(match audit::observe(core.delete_key(id), "keys", "dialog_ui", file!(), line!()) {
                                Ok(()) => {
                                    self.selected = None;
                                    (tr("Key removed.").into(), false)
                                }
                                Err(e) => (e, true),
                            });
                            close = true;
                        }
                        if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "keys.remove.cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Import { path, name, passphrase, error } => {
                    crate::dialogs::form_width(ui);

                    crate::dialogs::field(ui, tr("Key file (OpenSSH or PuTTY .ppk)"), |ui, label| crate::automation::field(ui.text_edit_singleline(path), "keys.import.path").labelled_by(label));
                    crate::dialogs::field(ui, tr("Location"), |ui, label| crate::automation::field(ui.text_edit_singleline(name), "keys.import.name").labelled_by(label));
                    crate::dialogs::field(ui, tr("Passphrase of the file (if encrypted)"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(passphrase).password(true)), "keys.import.password").labelled_by(label));
                    if let Some(e) = error {
                        crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e.as_str())));
                    }
                    crate::dialogs::footer(ui, |ui| {
                        if crate::automation::named(ui.add_enabled(!path.trim().is_empty(), crate::dialogs::primary(ui, crate::icons::IMPORT, tr("Import file"))), "keys_ui.dialog_ui.import_file").clicked() {
                            match audit::observe(import_file(core, path.trim(), name.trim(), passphrase), "keys", "dialog_ui", file!(), line!()) {
                                Ok(entry) => {
                                    self.message = Some((tr!("Imported {}.", entry.name), false));
                                    self.selected = Some(entry.id);
                                    close = true;
                                }
                                Err(e) => *error = Some(e),
                            }
                        }
                        if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "keys.import.cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Export { id, kind } => {
                    crate::dialogs::form_width(ui);

                    let public = !matches!(*kind, ExportKind::PrivateOpenSsh | ExportKind::PrivatePutty);
                    if crate::automation::named(crate::classic::radio(ui, public, tr("Export public key")), "keys.export.public").clicked() && !public {
                        *kind = ExportKind::Ssh2;
                    }
                    ui.label(tr("Export the public key for import on an SSH server."));
                    ui.indent("pub-formats", |ui| {
                        ui.add_enabled_ui(public, |ui| {
                            crate::automation::named(crate::classic::radio_value(ui, kind, ExportKind::Ssh2, tr("Standard SSH2 format")), "keys.export.ssh2");
                            crate::automation::named(crate::classic::radio_value(ui, kind, ExportKind::OpenSsh, tr("OpenSSH format")), "keys.export.openssh");
                        });
                    });
                    if crate::automation::named(crate::classic::radio(ui, !public, tr("Export private key")), "keys.export.private").clicked() {
                        *kind = ExportKind::PrivateOpenSsh;
                    }
                    ui.label(tr("Export the private key for backup or for use on another machine or a different SSH client."));
                    ui.indent("priv-formats", |ui| {
                        crate::automation::named(ui.add_enabled(false, crate::classic::radio_widget(false, tr("Legacy binary key format"))), "keys_ui.dialog_ui.legacy_binary_key_format").on_disabled_hover_text(tr("These legacy key formats have no public specification."));
                        crate::automation::named(ui.add_enabled(false, crate::classic::radio_widget(false, tr("Legacy text key format"))), "keys_ui.dialog_ui.legacy_text_key_format").on_disabled_hover_text(tr("These legacy key formats have no public specification."));
                        ui.add_enabled_ui(!public, |ui| {
                            crate::automation::named(crate::classic::radio_value(ui, kind, ExportKind::PrivateOpenSsh, tr("OpenSSH format")), "keys.export.private_openssh");
                            crate::automation::named(crate::classic::radio_value(ui, kind, ExportKind::PrivatePutty, tr("PuTTY format")), "keys.export.putty");
                        });
                    });
                    ui.add_space(6.0);
                    crate::dialogs::footer(ui, |ui| {
                        ui.add_space((ui.available_width() - 150.0).max(0.0) / 2.0);
                        if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::EXPORT, tr("Export"))), "keys_ui.dialog_ui.export").clicked() {
                            next = Some(Dialog::SaveExport {
                                id: id.clone(),
                                kind: *kind,
                                path: String::new(),
                                passphrase: String::new(),
                                confirm: String::new(),
                                error: None,
                            });
                        }
                        if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "keys.export.cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::SaveExport { id, kind, path, passphrase, confirm, error } => {
                    crate::dialogs::form_width(ui);
                    let private = matches!(*kind, ExportKind::PrivateOpenSsh | ExportKind::PrivatePutty);

                    crate::dialogs::field(ui, tr("New file on this machine (existing files are never overwritten)"), |ui, label| crate::automation::field(ui.text_edit_singleline(path), "keys.save.path").labelled_by(label));
                    if private {
                        ui.label(tr("The exported key is encrypted with this passphrase."));
                        crate::dialogs::field(ui, tr("Passphrase"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(passphrase).password(true)), "keys.save.password").labelled_by(label));
                        crate::dialogs::field(ui, tr("Confirm passphrase"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(confirm).password(true)), "keys.save.confirm").labelled_by(label));
                    }
                    if let Some(e) = error {
                        crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e.as_str())));
                    }
                    crate::dialogs::footer(ui, |ui| {
                        let ready = !path.trim().is_empty() && (!private || !passphrase.is_empty());
                        if crate::automation::named(ui.add_enabled(ready, crate::dialogs::primary(ui, crate::icons::SAVE, tr("Save"))), "keys.save.submit").clicked() {
                            let target = PathBuf::from(path.trim());
                            let result = match kind {
                                ExportKind::PrivateOpenSsh | ExportKind::PrivatePutty if passphrase != confirm => audit::observe(Err(tr("the passphrases differ").to_string()), "keys", "dialog_ui", file!(), line!()),
                                ExportKind::PrivateOpenSsh => core.export_private(id, &target, brossh_control::PrivateKeyFormat::OpenSsh, passphrase),
                                ExportKind::PrivatePutty => core.export_private(id, &target, brossh_control::PrivateKeyFormat::Putty, passphrase),
                                ExportKind::Ssh2 | ExportKind::OpenSsh => {
                                    let format = if *kind == ExportKind::Ssh2 { keyring::PublicFormat::Rfc4716 } else { keyring::PublicFormat::OpenSsh };
                                    core.export_public(id, format).and_then(|text| write_new(&target, &text))
                                }
                            };
                            match audit::observe(result, "keys", "dialog_ui", file!(), line!()) {
                                Ok(()) => {
                                    self.message = Some((tr!("Exported to {}.", target.display()), false));
                                    close = true;
                                }
                                Err(e) => *error = Some(e),
                            }
                        }
                        if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "keys.save.cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Unlock { id, passphrase, error } => {
                    crate::dialogs::form_width(ui);

                    crate::dialogs::field(ui, tr("Passphrase"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(passphrase).password(true)), "keys.unlock.password").labelled_by(label));
                    if let Some(message) = error { crate::automation::problem(&ui.colored_label(t.danger, message.as_str())); }
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    crate::dialogs::footer(ui, |ui| {
                        if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::KEY, tr("Unlock"))), "keys_ui.dialog_ui.unlock").clicked() || enter {
                            match audit::observe(core.unlock_key(id, passphrase), "keys", "dialog_ui", file!(), line!()) {
                                Ok(()) => { self.message = Some((tr("Client key unlocked for this session.").into(), false)); close = true; }
                                Err(e) => *error = Some(e),
                            }
                        }
                        if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "keys.unlock.cancel").clicked() { close = true; }
                    });
                }
                Dialog::ChangePassphrase { id, current, new, confirm, error } => {
                    crate::dialogs::form_width(ui);

                    crate::dialogs::field(ui, tr("Current passphrase"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(current).password(true)), "keys.password.current").labelled_by(label));
                    crate::dialogs::field(ui, tr("New passphrase (empty removes it)"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(new).password(true)), "keys.password.new").labelled_by(label));
                    crate::dialogs::field(ui, tr("Confirm new passphrase"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(confirm).password(true)), "keys.password.confirm").labelled_by(label));
                    if let Some(message) = error { crate::automation::problem(&ui.colored_label(t.danger, message.as_str())); }
                    crate::dialogs::footer(ui, |ui| {
                        if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::SAVE, tr("Save"))), "keys.password.save").clicked() {
                            if new != confirm { *error = Some(tr("the new passphrases differ").into()); }
                            else {
                                match audit::observe(core.change_key_passphrase(id, Some(current), Some(new)), "keys", "dialog_ui", file!(), line!()) {
                                    Ok(()) => { self.message = Some((tr("Client key passphrase updated.").into(), false)); close = true; }
                                    Err(e) => *error = Some(e),
                                }
                            }
                        }
                        if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "keys.password.cancel").clicked() { close = true; }
                    });
                }
            }
        });
        let dismissed = modal.should_close();
        if let Some(n) = next {
            self.dialog = Some(n);
        } else if !close && !dismissed {
            self.dialog = Some(dialog);
        } else {
            clear_dialog_secrets(&mut dialog);
            ctx.request_repaint();
        }
    }
}


fn modify_dialog(key: &KeyEntry) -> Dialog {
    Dialog::Modify {
        id: key.id.clone(),
        name: key.name.clone(),
        error: None,
    }
}

fn next_slot(keys: &[KeyEntry]) -> u32 {
    (1..)
        .find(|n| !keys.iter().any(|k| k.name == format!("Global {n}")))
        .unwrap_or(1)
}

fn clear_dialog_secrets(dialog: &mut Dialog) {
    match dialog {
        Dialog::Generate {
            passphrase,
            confirm,
            ..
        } => {
            zeroize::Zeroize::zeroize(passphrase);
            zeroize::Zeroize::zeroize(confirm);
        }
        Dialog::Import { passphrase, .. } => zeroize::Zeroize::zeroize(passphrase),
        Dialog::SaveExport {
            passphrase,
            confirm,
            ..
        } => {
            zeroize::Zeroize::zeroize(passphrase);
            zeroize::Zeroize::zeroize(confirm);
        }
        Dialog::Unlock { passphrase, .. } => zeroize::Zeroize::zeroize(passphrase),
        Dialog::ChangePassphrase {
            current,
            new,
            confirm,
            ..
        } => {
            zeroize::Zeroize::zeroize(current);
            zeroize::Zeroize::zeroize(new);
            zeroize::Zeroize::zeroize(confirm);
        }
        _ => {}
    }
}


fn default_comment() -> String {
    let user = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_else(|_| "user".into());
    let host = platform::hostname().unwrap_or_else(|| "localhost".into());
    format!("Generated by {user}@{host}.")
}

fn import_file(core: &Core, path: &str, name: &str, passphrase: &str) -> Result<KeyEntry, String> {
    use std::io::Read;
    let mut text = zeroize::Zeroizing::new(String::new());
    audit::observe(
        audit::observe(
            std::fs::File::open(path)
                .and_then(|f| f.take(1024 * 1024).read_to_string(&mut text))
                .map_err(|e| format!("{path}: {e}")),
            "keys",
            "import_file",
            file!(),
            line!(),
        ),
        "keys",
        "import_file",
        file!(),
        line!(),
    )?;
    let format = if text.starts_with("PuTTY-User-Key-File-") {
        brossh_control::PrivateKeyFormat::Putty
    } else {
        brossh_control::PrivateKeyFormat::OpenSsh
    };
    audit::observe(
        core.import_key(name, format, &text, Some(passphrase)),
        "keys",
        "import_file",
        file!(),
        line!(),
    )
}

fn write_new(path: &std::path::Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    audit::observe(
        audit::observe(
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .and_then(|mut f| f.write_all(text.as_bytes()))
                .map_err(|e| format!("{}: {e}", path.display())),
            "keys",
            "write_new",
            file!(),
            line!(),
        ),
        "keys",
        "write_new",
        file!(),
        line!(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        paths::Paths,
        theme,
    };
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn manager_generates_imports_exports_renames_and_removes_through_core() {
        let dir = tempfile::tempdir().expect("temp");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = std::sync::mpsc::channel();
        let core = Core::new(Paths::under(dir.path()), rt.handle().clone(), tx).expect("core");
        core.unlock(b"correct horse").expect("unlock");
        let app_core = core.clone();
        let mut harness = Harness::builder()
            .with_size([1100.0, 700.0])
            .build_ui_state(
                move |ui, state: &mut (ClientKeyManager, bool)| {
                    theme::install_fonts(ui.ctx());
                    theme::apply(ui.ctx());
                    state.0.show(ui.ctx(), &app_core, &mut state.1);
                },
                (ClientKeyManager::default(), true),
            );
        harness.run();
        assert!(harness
            .get_by_label("Remove")
            .accesskit_node()
            .is_disabled());
        assert!(harness
            .get_by_label("Export")
            .accesskit_node()
            .is_disabled());
        assert!(harness
            .get_by_label("Change passphrase")
            .accesskit_node()
            .is_disabled());

        
        harness.get_by_label("Generate key").click();
        harness.run();
        harness.state_mut().0.dialog = match harness.state().0.dialog.clone() {
            Some(Dialog::Generate {
                slot,
                comment,
                error,
                ..
            }) => {
                assert!(comment.starts_with("Generated by "));
                Some(Dialog::Generate {
                    slot,
                    algorithm: 2,
                    size: 0,
                    comment,
                    passphrase: "ui-passphrase".into(),
                    confirm: "ui-passphrase".into(),
                    error,
                })
            }
            _ => panic!("generate dialog"),
        };
        harness.run();
        harness.get_by_label("Generate").click();
        
        for _ in 0..1500 {
            // Never settles while the spinner turns.
            harness.run_steps(4);
            if !harness.state().0.busy && harness.state().0.dialog.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let keys = core.keys();
        assert_eq!(keys.len(), 1, "{:?}", harness.state().0.message);
        assert_eq!(keys[0].name, "Global 1");
        assert!(keys[0].public_openssh.starts_with("ssh-ed25519 "));
        assert!(core.key_is_encrypted(&keys[0].id).expect("encrypted row"));
        assert!(core.key_is_unlocked(&keys[0].id));
        assert_eq!(
            harness.state().0.selected.as_deref(),
            Some(keys[0].id.as_str())
        );

        
        harness.get_by_label("Export").click();
        harness.run();
        assert!(matches!(
            harness.state().0.dialog,
            Some(Dialog::Export {
                kind: ExportKind::Ssh2,
                ..
            })
        ));
        harness
            .get_all_by_label("Export")
            .last()
            .expect("dialog Export")
            .click();
        harness.run();
        let out = dir.path().join("global1.pub");
        let field = "New file on this machine (existing files are never overwritten)";
        harness.get_by_label(field).focus();
        harness.run();
        harness
            .get_by_label(field)
            .type_text(out.to_str().expect("path"));
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        assert!(std::fs::read_to_string(&out)
            .expect("export")
            .starts_with("---- BEGIN SSH2 PUBLIC KEY ----"));

        
        harness.get_by_label("Export").click();
        harness.run();
        harness.get_by_label("Export private key").click();
        harness.run();
        assert!(!harness
            .get_by_label("PuTTY format")
            .accesskit_node()
            .is_disabled());
        harness.get_by_label("PuTTY format").click();
        harness.run();
        let ppk_out = dir.path().join("global1.ppk");
        harness.state_mut().0.dialog = Some(Dialog::SaveExport {
            id: keys[0].id.clone(),
            kind: ExportKind::PrivatePutty,
            path: ppk_out.display().to_string(),
            passphrase: "export-pass".into(),
            confirm: "export-pass".into(),
            error: None,
        });
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        let ppk = std::fs::read_to_string(&ppk_out).expect("PuTTY export");
        assert!(ppk.starts_with("PuTTY-User-Key-File-3:"));
        assert!(keyring::Key::import_ppk(&ppk, Some("export-pass")).is_ok());

        
        harness.get_by_label("Modify").click();
        harness.run();
        harness.state_mut().0.dialog = Some(Dialog::Modify {
            id: keys[0].id.clone(),
            name: "laptop".into(),
            error: None,
        });
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        assert_eq!(core.keys()[0].name, "laptop");

        
        let source = keyring::Key::generate(keyring::KeyType::Ed25519, "imported").expect("key");
        let file = dir.path().join("id_import");
        source.save_file(&file, b"pw").expect("save");
        harness.get_by_label("Import").click();
        harness.run();
        harness.state_mut().0.dialog = match harness.state().0.dialog.clone() {
            Some(Dialog::Import { name, .. }) => {
                assert_eq!(name, "Global 1");
                Some(Dialog::Import {
                    path: file.display().to_string(),
                    name,
                    passphrase: "pw".into(),
                    error: None,
                })
            }
            _ => panic!("import dialog"),
        };
        harness.run();
        harness.get_by_label("Import file").click();
        harness.run();
        assert_eq!(
            core.keys().len(),
            2,
            "{:?}",
            harness.state().0.dialog.is_some()
        );
        assert_eq!(core.keys()[1].comment, "imported");

        
        harness.get_by_label("Remove").click();
        harness.run();
        harness
            .get_all_by_label("Remove")
            .last()
            .expect("confirm")
            .click();
        harness.run();
        assert_eq!(core.keys().len(), 1);
        assert!(harness
            .get_by_label("Remove")
            .accesskit_node()
            .is_disabled());
    }
}
