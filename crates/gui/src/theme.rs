pub use crate::settings::UiFontSize;
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Visuals,
};

mod fonts {
    pub const INTER_REGULAR: &[u8] =
        include_bytes!("../../../third_party/photocraft/fonts/Inter-Regular.ttf");
    pub const INTER_MEDIUM: &[u8] =
        include_bytes!("../../../third_party/photocraft/fonts/Inter-Medium.ttf");
    pub const INTER_SEMIBOLD: &[u8] =
        include_bytes!("../../../third_party/photocraft/fonts/Inter-SemiBold.ttf");
    pub const JETBRAINS_MONO_REGULAR: &[u8] =
        include_bytes!("../../../third_party/photocraft/fonts/JetBrainsMono-Regular.ttf");

    pub const NERD_FONT_REGULAR: &[u8] =
        include_bytes!("../../../third_party/nerd-font/JetBrainsMonoNerdFont-Regular.ttf");
    pub const NERD_FONT_BOLD: &[u8] =
        include_bytes!("../../../third_party/nerd-font/JetBrainsMonoNerdFont-Bold.ttf");
}
use std::sync::Arc;

/// The colours of the program: the look of Windows 2000.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub chrome: Color32,
    pub canvas: Color32,
    pub dock: Color32,
    pub card: Color32,
    pub card_border: Color32,
    pub field: Color32,
    pub field_border: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub icon: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub accent_text: Color32,
    pub separator: Color32,
    pub primary_bg: Color32,
    pub primary_text: Color32,
    pub danger: Color32,
    pub warning: Color32,
    /// Every corner is square.
    pub radius_sm: f32,
}

impl Tokens {
    pub const CLASSIC: Self = Self {
        chrome: Color32::from_rgb(212, 208, 200),
        canvas: Color32::from_rgb(128, 128, 128),
        dock: Color32::from_rgb(212, 208, 200),
        card: Color32::from_rgb(212, 208, 200),
        card_border: Color32::from_rgb(128, 128, 128),
        field: Color32::WHITE,
        field_border: Color32::from_rgb(128, 128, 128),
        hover: Color32::from_rgb(226, 222, 214),
        pressed: Color32::from_rgb(190, 186, 178),
        text: Color32::BLACK,
        text_dim: Color32::from_rgb(64, 64, 64),
        text_faint: Color32::from_rgb(128, 128, 128),
        icon: Color32::BLACK,
        accent: Color32::from_rgb(10, 36, 106),
        accent_soft: Color32::from_rgb(10, 36, 106),
        accent_text: Color32::WHITE,
        separator: Color32::from_rgb(128, 128, 128),
        primary_bg: Color32::from_rgb(212, 208, 200),
        primary_text: Color32::BLACK,
        danger: Color32::from_rgb(160, 0, 0),
        warning: Color32::from_rgb(128, 96, 0),
        radius_sm: 0.0,
    };

    pub fn get(_ctx: &egui::Context) -> Self {
        #[cfg(test)]
        crate::automation::audit::install(_ctx);
        Self::CLASSIC
    }

    /// Accent-coloured text on `picked_row`.
    pub fn selected_text(&self) -> Color32 {
        self.accent
    }

    /// Fill of everything that is selected.
    pub fn picked_row(&self) -> Color32 {
        self.pressed
    }
}

/// The font without the pictures it makes of several signs, such as an arrow of `-<`: commands
/// and differences have to be read sign by sign. egui cannot switch them off, so the features
/// `calt` and `liga` get names that nobody asks for.
pub fn sign_by_sign(mut font: Vec<u8>) -> Vec<u8> {
    fn features(font: &[u8]) -> Option<Vec<usize>> {
        let two = |at: usize| font.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
        let tables = two(4)?;
        let gsub = (0..tables).map(|n| 12 + n * 16).find(|at| font.get(*at..*at + 4) == Some(b"GSUB"))?;
        let gsub = font.get(gsub + 8..gsub + 12).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)?;
        let list = gsub.checked_add(two(gsub.checked_add(6)?)?)?;
        Some((0..two(list)?).map(|n| list + 2 + n * 6).filter(|at| matches!(font.get(*at..*at + 4), Some(b"calt" | b"liga"))).collect())
    }
    // The last letter only: the list stays in order.
    for at in features(&font).unwrap_or_default() { font[at + 3] = b'_'; }
    font
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| -> Option<String> {
        if bytes.is_empty() {
            log::error!("bundled font {name} is unavailable; using the default UI font");
            return None;
        }
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(if name.starts_with("JetBrainsMono") { FontData::from_owned(sign_by_sign(bytes.to_vec())) } else { FontData::from_static(bytes) }));
        Some(name.to_owned())
    };
    let inter = add(&mut fonts, "Inter", fonts::INTER_REGULAR);
    let medium = add(&mut fonts, "Inter-Medium", fonts::INTER_MEDIUM);
    let semibold = add(&mut fonts, "Inter-SemiBold", fonts::INTER_SEMIBOLD);
    let mono = add(&mut fonts, "JetBrainsMono", fonts::JETBRAINS_MONO_REGULAR);
    if let Some(inter) = inter {
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, inter);
    }
    if let Some(mono) = mono {
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, mono);
    }

    let nerd = add(&mut fonts, "JetBrainsMono-Nerd", fonts::NERD_FONT_REGULAR);
    let _nerd_bold = add(&mut fonts, "JetBrainsMono-Nerd-Bold", fonts::NERD_FONT_BOLD);
    if let Some(nerd) = nerd {
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(1, nerd);
    }

    let fallback: Vec<String> = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    for (fam, primary) in [("medium", medium), ("semibold", semibold)] {
        let mut stack: Vec<String> = primary.into_iter().collect();
        stack.extend(fallback.iter().cloned());
        fonts.families.insert(FontFamily::Name(fam.into()), stack);
    }

    // Tahoma as in Windows itself; Inter where there is none.
    if let Some(root) = std::env::var_os("WINDIR") {
        let dir = std::path::PathBuf::from(root).join("Fonts");
        for (file, family) in [
            ("tahoma.ttf", FontFamily::Proportional),
            ("tahoma.ttf", FontFamily::Name("medium".into())),
            ("tahomabd.ttf", FontFamily::Name("semibold".into())),
        ] {
            if let Ok(bytes) = std::fs::read(dir.join(file)) {
                fonts.font_data.insert(file.into(), Arc::new(FontData::from_owned(bytes)));
                fonts.families.entry(family).or_default().insert(0, file.into());
            }
        }
    }
    let size = ui_font_size(ctx);
    for (name, data) in &mut fonts.font_data {
        size_ui_font(ctx, name, Arc::make_mut(data));
    }
    ctx.set_fonts(fonts);

    if ctx
        .with_plugin::<UiFontSizePlugin, _>(|plugin| {
            plugin.applied = size;
            plugin.defer_after_install = true;
        })
        .is_none()
    {
        ctx.add_plugin(UiFontSizePlugin {
            applied: size,
            defer_after_install: true,
        });
    }
}

pub fn icon_button(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    hover: &str,
    enabled: bool,
) -> egui::Response {
    ui.add_enabled(enabled, crate::buttons::Button::icon(icon, label).hint(hover))

}

fn ui_fonts_active(ctx: &egui::Context) -> bool {
    ctx.fonts(|f| {
        f.definitions()
            .families
            .contains_key(&FontFamily::Name("medium".into()))
    })
}

fn ui_fonts_id() -> egui::Id {
    egui::Id::new("photocraft-ui-fonts")
}

fn ui_font_size(ctx: &egui::Context) -> UiFontSize {
    ctx.data(|d| d.get_temp::<UiFontSize>(ui_fonts_id()))
        .unwrap_or_default()
}

fn font_scale(size: UiFontSize) -> f32 {
    match size {
        UiFontSize::Tiny => 10.0 / 12.0,
        UiFontSize::Small => 1.0,
        UiFontSize::Medium => 14.0 / 12.0,
        UiFontSize::Large => 16.0 / 12.0,
    }
}

pub(crate) fn size_ui_font(ctx: &egui::Context, name: &str, data: &mut FontData) {
    ctx.data_mut(|d| d.insert_temp(ui_fonts_id().with(name), data.tweak.scale));
    data.tweak.scale *= font_scale(ui_font_size(ctx));
}

pub(crate) fn set_ui_font_size(ctx: &egui::Context, size: UiFontSize) {
    if ui_font_size(ctx) == size {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(ui_fonts_id(), size));
    ctx.request_repaint();
}

struct UiFontSizePlugin {
    applied: UiFontSize,

    defer_after_install: bool,
}

impl egui::Plugin for UiFontSizePlugin {
    fn debug_name(&self) -> &'static str {
        "photocraft-ui-font-size"
    }

    fn output_hook(&mut self, ctx: &egui::Context, _output: &mut egui::FullOutput) {
        let size = ui_font_size(ctx);
        let deferred = std::mem::take(&mut self.defer_after_install);
        if size == self.applied {
            return;
        }
        if deferred || !ui_fonts_active(ctx) {

            ctx.request_repaint();
            return;
        }
        
        let mut fonts = ctx.fonts(|f| f.definitions().clone());
        for (name, data) in &mut fonts.font_data {
            let id = ui_fonts_id().with(name);
            let original = ctx
                .data(|d| d.get_temp::<f32>(id))
                .unwrap_or(data.tweak.scale / font_scale(self.applied));
            ctx.data_mut(|d| d.insert_temp(id, original));
            Arc::make_mut(data).tweak.scale = original * font_scale(size);
        }
        ctx.set_fonts(fonts);
        self.applied = size;
        ctx.request_repaint();
    }
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::System);
    let t = Tokens::get(ctx);
    let mut v = Visuals::light();
    v.panel_fill = t.chrome;
    v.window_fill = t.card;
    v.window_stroke = Stroke::new(1.0, t.card_border);
    v.extreme_bg_color = t.field;
    v.faint_bg_color = t.card;
    v.code_bg_color = t.field;
    v.override_text_color = None;
    v.hyperlink_color = t.accent;
    v.warn_fg_color = t.warning;
    v.error_fg_color = t.danger;
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    // Selected buttons, tabs and rows keep dark text of their own, so the fill
    // has to leave it readable.
    v.selection.bg_fill = t.picked_row();
    v.selection.stroke = Stroke::new(1.0, t.selected_text());
    v.slider_trailing_fill = false;
    v.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.62 };
    v.striped = false;
    v.indent_has_left_vline = false;
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = t.card;
    w.noninteractive.weak_bg_fill = t.card;
    w.noninteractive.bg_stroke = Stroke::new(1.0, t.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0, t.text);
    w.noninteractive.corner_radius = CornerRadius::ZERO;
    for (wv, bg) in [
        (&mut w.inactive, t.chrome),
        (&mut w.hovered, t.hover),
        (&mut w.active, t.pressed),
        (&mut w.open, t.hover),
    ] {
        wv.bg_fill = bg;
        wv.weak_bg_fill = bg;
        wv.bg_stroke = Stroke::new(1.0, Color32::from_gray(64));
        wv.fg_stroke = Stroke::new(1.0, t.text);
        wv.corner_radius = CornerRadius::ZERO;
        wv.expansion = 0.0;
    }
    ctx.replace_widget_theme::<egui::widget_style::ButtonStyle>(crate::classic::MenuButtons);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(10.5)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Heading, semibold(15.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(4.0, 3.0);
        s.spacing.button_padding = egui::vec2(6.0, 2.0);
        s.spacing.interact_size = egui::vec2(20.0, 20.0);
        s.spacing.icon_width = 13.0;
        s.spacing.icon_spacing = 4.0;
        s.spacing.slider_width = 150.0;
        s.spacing.combo_width = 120.0;
        s.spacing.menu_margin = egui::Margin::same(3);
        s.spacing.window_margin = egui::Margin::same(7);
        s.spacing.tooltip_width = 280.0;
        s.interaction.tooltip_delay = TOOLTIP_DELAY;
        // Always visible and beside the content, as in the terminal.
        s.spacing.scroll = egui::style::ScrollStyle {
            bar_width: 13.0,
            bar_inner_margin: 2.0,
            handle_min_length: 22.0,
            ..egui::style::ScrollStyle::solid()
        };
    });
    // The setting of Windows for dark programs changes nothing here.
    let style = ctx.global_style();
    ctx.set_style_of(egui::Theme::Light, Arc::clone(&style));
    ctx.set_style_of(egui::Theme::Dark, style);
}

pub const TOOLTIP_DELAY: f32 = 0.35;

pub const ROW_GAP: f32 = 4.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_of_code_stay_apart() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        ctx.run_ui(Default::default(), |ui| {
            let signs = |text: &str| {
                let shown = ui.painter().layout_no_wrap(text.to_owned(), FontId::monospace(14.0), Color32::WHITE);
                shown.rows[0].glyphs.iter().map(|g| (g.uv_rect.min, g.uv_rect.max)).collect::<Vec<_>>()
            };
            for text in ["-<", "->", "!=", "</", "=>", "||", "www", "--"] {
                // Each sign alone at its place: the picture depends on the part of a pixel it starts at.
                let alone: Vec<_> = (0..text.len()).map(|n| signs(&text.char_indices().map(|(at, c)| if at == n { c } else { ' ' }).collect::<String>())[n]).collect();
                assert_eq!(signs(text), alone, "{text}");
            }
        }).textures_delta.clear();
        assert_eq!(sign_by_sign(b"not a font".to_vec()), b"not a font");
        assert_eq!(sign_by_sign(Vec::new()), b"");
    }

    fn text_sizes(ctx: &egui::Context) -> Vec<egui::Vec2> {
        let mut sizes = Vec::new();
        
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        ctx.run_ui(Default::default(), |ui| {
            
            for font in [
                FontId::proportional(11.5),
                medium(12.0),
                semibold(15.0),
                mono(12.0),
                TextStyle::Body.resolve(ui.style()),
            ] {
                sizes.push(
                    ui.painter()
                        .layout_no_wrap("Interface 123".into(), font, Color32::WHITE)
                        .size(),
                );
            }
            sizes.push(
                ui.label(egui::RichText::new("Interface 123").size(13.0))
                    .rect
                    .size(),
            );
        })
        .textures_delta
        .clear();
        sizes
    }

    #[test]
    fn ui_font_sizes_scale_shaping_and_row_height_without_accumulating() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        apply(&ctx);
        let original = text_sizes(&ctx);
        let definitions = ctx.fonts(|f| f.definitions().clone());
        for size in [
            UiFontSize::Tiny,
            UiFontSize::Small,
            UiFontSize::Medium,
            UiFontSize::Large,
            UiFontSize::Tiny,
            UiFontSize::Small,
        ] {
            set_ui_font_size(&ctx, size);
            let measured = text_sizes(&ctx);
            for (before, after) in original.iter().zip(&measured) {
                let expected = *before * font_scale(size);
                assert!(
                    (after.x - expected.x).abs() < 1.0,
                    "{size:?}: width {after:?} vs {expected:?}"
                );
                
                assert!(
                    (after.y - expected.y).abs() < 1.1,
                    "{size:?}: height {after:?} vs {expected:?}"
                );
            }
            set_ui_font_size(&ctx, size);
            assert_eq!(
                text_sizes(&ctx),
                measured,
                "setting the same size twice is stable"
            );
        }
        assert_eq!(
            ctx.fonts(|f| f.definitions().clone()),
            definitions,
            "Small restores original font tweaks exactly"
        );
        assert_eq!(ctx.zoom_factor(), 1.0);
    }

    #[test]
    fn nerd_font_fallback_registers_and_covers_private_use_icons() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);

        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        let definitions = ctx.fonts(|f| f.definitions().clone());
        assert!(
            definitions.font_data.contains_key("JetBrainsMono-Nerd"),
            "patched face must be registered"
        );
        let stack = definitions
            .families
            .get(&FontFamily::Monospace)
            .expect("monospace stack exists");
        assert_eq!(stack.first().map(String::as_str), Some("JetBrainsMono"));
        assert_eq!(stack.get(1).map(String::as_str), Some("JetBrainsMono-Nerd"));

        let mut fonts =
            egui::epaint::text::Fonts::new(egui::epaint::text::TextOptions::default(), definitions);
        assert!(
            fonts.has_glyph(&FontId::monospace(14.0), '\u{e0b0}'),
            "powerline glyph missing"
        );
    }

    #[test]
    fn saved_ui_font_size_survives_first_frame_install() {
        let ctx = egui::Context::default();
        let medium_bound = |ctx: &egui::Context| {
            ctx.fonts(|f| f.families().contains(&FontFamily::Name("medium".into())))
        };
        ctx.run_ui(Default::default(), |ui| {
            assert!(
                !medium_bound(ui.ctx()),
                "egui's defaults are active in the first frame"
            );
            install_fonts(ui.ctx());
            apply(ui.ctx());
            set_ui_font_size(ui.ctx(), UiFontSize::Medium);
        })
        .textures_delta
        .clear();
        let mut width = 0.0;
        ctx.run_ui(Default::default(), |ui| {
            assert!(
                medium_bound(ui.ctx()),
                "the installed stack reaches the second pass"
            );
            width = ui
                .painter()
                .layout_no_wrap("PhotoCraft".into(), medium(13.0), Color32::WHITE)
                .size()
                .x;
        })
        .textures_delta
        .clear();
        assert!(width > 0.0);
        
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        let mut scaled = 0.0;
        ctx.run_ui(Default::default(), |ui| {
            assert!(medium_bound(ui.ctx()));
            scaled = ui
                .painter()
                .layout_no_wrap("PhotoCraft".into(), medium(13.0), Color32::WHITE)
                .size()
                .x;
        })
        .textures_delta
        .clear();
        assert!(
            (scaled - width * font_scale(UiFontSize::Medium)).abs() < 1.0,
            "{scaled} vs {width} × 14/12"
        );
        
        ctx.run_ui(Default::default(), |ui| install_fonts(ui.ctx()))
            .textures_delta
            .clear();
        for _ in 0..2 {
            ctx.run_ui(Default::default(), |ui| {
                assert!(medium_bound(ui.ctx()));
                let w = ui
                    .painter()
                    .layout_no_wrap("PhotoCraft".into(), medium(13.0), Color32::WHITE)
                    .size()
                    .x;
                assert!((w - scaled).abs() < 1.0, "{w} vs {scaled}");
            })
            .textures_delta
            .clear();
        }
    }

    #[test]
    fn the_look_stays_when_windows_turns_dark() {
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Dark);
        apply(&ctx);
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::System);
        let expected = ctx.global_style();
        for appearance in [Some(egui::Theme::Light), Some(egui::Theme::Dark), None] {
            let input = egui::RawInput { system_theme: appearance, ..Default::default() };
            ctx.run_ui(input, |_| {}).textures_delta.clear();
            assert_eq!(ctx.global_style(), expected, "changed with {appearance:?}");
        }
    }

    #[test]
    fn texts_are_readable_on_every_surface() {
        let t = Tokens::CLASSIC;
        for surface in [t.chrome, t.dock, t.card, t.field, t.hover, t.picked_row()] {
            assert!(contrast(t.text, surface) >= 7.0, "text on {surface:?}");
            assert!(contrast(t.text_dim, surface) >= 4.5, "dim text on {surface:?}");
        }
        assert!(contrast(t.selected_text(), t.picked_row()) >= 4.5, "selected label");
        assert!(contrast(t.accent_text, t.accent) >= 7.0, "selected row");
        assert!(contrast(t.danger, t.card) >= 4.5, "danger");
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let lin = |v: u8| {
            let c = f32::from(v) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let lum = |c: Color32| 0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b());
        let (hi, lo) = if lum(a) > lum(b) {
            (lum(a), lum(b))
        } else {
            (lum(b), lum(a))
        };
        (hi + 0.05) / (lo + 0.05)
    }

}
