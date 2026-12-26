use egui::{emath::GuiRounding as _, pos2, Color32, Rect, Ui};

/// Keep native menu keyboard handling and size calculation, including shortcuts.
pub(crate) struct MenuButtons;

impl egui::theme::StyleProvider<egui::widget_style::ButtonStyle> for MenuButtons {
    fn style(&mut self, args: &egui::widget_style::StyleArgs<'_>) -> egui::widget_style::ButtonStyle {
        use egui::class::HasClasses as _;
        use egui::widget_style::{ButtonStyle, WidgetState};
        let mut button: ButtonStyle = egui::theme::DefaultStyle.style(args);
        if args.stack.contained_in(egui::UiKind::Menu) {
            let hot = matches!(args.state, WidgetState::Hovered | WidgetState::Active)
                || args.classes.has_class(&egui::Button::CLASS_SELECTED);
            let layout = &mut button.atom_layout;
            layout.frame.fill = if hot {
                Color32::from_rgb(0, 0, 128)
            } else {
                Color32::TRANSPARENT
            };
            layout.frame.stroke.color = Color32::TRANSPARENT;
            layout.text_style.color = if hot { Color32::WHITE } else { Color32::BLACK };
            layout.min_size.y = 18.0;
        }
        button
    }
}

pub(crate) fn slider(ui: &Ui, response: &egui::Response, fraction: f32) {
    let t = crate::theme::Tokens::get(ui.ctx());
    if !ui.is_rect_visible(response.rect) {
        return;
    }
    let rect = response.rect;
    let painter = ui.painter_at(rect);
    let track = Rect::from_center_size(rect.center(), egui::vec2(rect.width(), 4.0));
    painter.rect_filled(rect, 0, t.chrome);
    edges(&painter, track, true);
    // Same handle travel as egui's rectangular slider.
    let radius = rect.height() / 2.5;
    let half = radius * 0.62;
    let center = pos2(
        egui::lerp(rect.x_range().shrink(half), fraction.clamp(0.0, 1.0)),
        rect.center().y,
    );
    let thumb = Rect::from_center_size(center, egui::vec2(half * 2.0, radius * 2.0));
    painter.rect_filled(thumb, 0, t.chrome);
    edges(&painter, thumb, response.is_pointer_button_down_on());
    if response.has_focus() {
        focus(ui, rect);
    }
}

/// Reserve a real atom beside the caption so the mark follows wrapping, RTL
/// and clipping. The caption and mark share one focus target and one ID.
fn choice<'a>(
    ui: &mut Ui,
    mut value: Option<&mut bool>,
    selected: bool,
    mixed: bool,
    label: impl egui::IntoAtoms<'a>,
) -> egui::Response {
    let t = crate::theme::Tokens::get(ui.ctx());
    let radio = value.is_none();
    let mut atoms = label.into_atoms();
    let caption = atoms.text().map(String::from).unwrap_or_default();
    let id = egui::IdSalt::new("choice-mark");
    let height = ui.spacing().interact_size.y.max(13.0);
    atoms.push_left(egui::Atom::custom(id, egui::vec2(13.0, height)));
    let mut widget = egui::WidgetAtom::new(atoms)
        .sense(egui::Sense::click())
        .gap(5.0)
        .min_size(egui::vec2(13.0, height))
        .allocate(ui);
    if widget.response.clicked() {
        if let Some(on) = value.as_deref_mut() {
            *on = !*on;
            widget.response.mark_changed();
        }
    }
    let checked = value.map_or(selected, |on| *on);
    let role = if radio {
        egui::Role::RadioButton
    } else {
        egui::Role::CheckBox
    };
    widget.response.widget_info(|| {
        if mixed {
            egui::WidgetInfo::labeled(role, ui.is_enabled(), &caption)
        } else {
            egui::WidgetInfo::selected(role, ui.is_enabled(), checked, &caption)
        }
    });
    widget.fallback_text_color = ui.visuals().text_color();
    let painted = widget.paint(ui);
    if let Some(slot) = painted.rect(id).filter(|r| ui.is_rect_visible(*r)) {
        let r =
            Rect::from_center_size(slot.center(), egui::Vec2::splat(13.0)).round_to_pixels(ui.pixels_per_point());
        let paper = if painted.response.is_pointer_button_down_on() || !ui.is_enabled() || mixed {
            t.chrome
        } else {
            t.field
        };
        let painter = ui.painter();
        if radio {
            // Stepped, concentric rims with the light source at upper left.
            for (y, inset) in [4, 2, 1, 1, 0, 0, 0, 0, 0, 1, 1, 2, 4].into_iter().enumerate() {
                let y = y as i32;
                let span = |x: i32, width: i32, color| {
                    painter.rect_filled(
                        Rect::from_min_size(r.min + egui::vec2(x as f32, y as f32), egui::vec2(width as f32, 1.0)),
                        0,
                        color,
                    );
                };
                let rim = if y < 4 { 128 } else { 255 };
                span(inset, 13 - inset * 2, Color32::from_gray(rim));
                if y > 0 && y < 12 {
                    let inner = [0, 4, 3, 2, 1, 1, 1, 1, 1, 2, 3, 4, 0][y as usize];
                    span(inner, 13 - inner * 2, Color32::from_gray(if y < 5 { 25 } else { 224 }));
                    if (2..=10).contains(&y) {
                        let x = [4, 3, 2, 2, 2, 2, 2, 3, 4][(y - 2) as usize];
                        span(x, 13 - x * 2, paper);
                        span(inset, 1, Color32::from_gray(128));
                        span(inner, 1, Color32::from_gray(25));
                        span(12 - inset, 1, Color32::WHITE);
                    }
                }
                if checked && (4..=8).contains(&y) {
                    let x = if y == 4 || y == 8 { 5 } else { 4 };
                    span(x, 13 - 2 * x, t.text);
                }
            }
        } else {
            painter.rect_filled(r, 0, paper);
            edges(painter, r, true);
            if checked || mixed {
                let ink = if mixed { t.text_dim } else { t.text };
                for (x, y) in [5, 6, 7, 6, 5, 4, 3].into_iter().enumerate() {
                    painter.rect_filled(
                        Rect::from_min_size(r.min + egui::vec2(3.0 + x as f32, y as f32), egui::vec2(1.0, 3.0)),
                        0,
                        ink,
                    );
                }
            }
        }
        if painted.response.has_focus() {
            focus(ui, painted.response.rect.with_min_x(slot.right() + 2.0));
        }
    }
    painted.response
}

pub(crate) fn checkbox<'a>(ui: &mut Ui, value: &mut bool, label: impl egui::IntoAtoms<'a>) -> egui::Response {
    choice(ui, Some(value), false, false, label)
}

pub(crate) fn check_widget<'a>(
    value: &'a mut bool,
    label: impl egui::IntoAtoms<'a> + 'a,
) -> impl egui::Widget + 'a {
    move |ui: &mut Ui| checkbox(ui, value, label)
}

pub(crate) fn mixed_checkbox<'a>(
    ui: &mut Ui,
    value: &mut bool,
    mixed: bool,
    label: impl egui::IntoAtoms<'a>,
) -> egui::Response {
    choice(ui, Some(value), false, mixed, label)
}

pub(crate) fn radio<'a>(ui: &mut Ui, selected: bool, label: impl egui::IntoAtoms<'a>) -> egui::Response {
    choice(ui, None, selected, false, label)
}

pub(crate) fn radio_widget<'a>(selected: bool, label: impl egui::IntoAtoms<'a> + 'a) -> impl egui::Widget + 'a {
    move |ui: &mut Ui| radio(ui, selected, label)
}

pub(crate) fn radio_value<'a, T: PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    option: T,
    label: impl egui::IntoAtoms<'a>,
) -> egui::Response {
    let mut response = radio(ui, *current == option, label);
    if response.clicked() && *current != option {
        *current = option;
        response.mark_changed();
    }
    response
}

/// Keep egui's original widget ID, popup, focus and keyboard navigation.
pub(crate) trait ComboExt {
    fn show_styled<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<Option<R>>;
}

/// A quick click presses and releases in one frame: the dialog comes to the front in the same
/// frame in which its list opens, and the list would stay behind it.
pub(crate) fn keep_above(button: &egui::Response) {
    let list = egui::LayerId::new(egui::Order::Foreground, button.id.with("popup"));
    if button.layer_id.order == list.order {
        button.ctx.memory_mut(|memory| memory.areas_mut().set_sublayer(button.layer_id, list));
    }
}

impl ComboExt for egui::ComboBox<'_> {
    fn show_styled<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<Option<R>> {
        let t = crate::theme::Tokens::get(ui.ctx());
        let saved = ui.style().clone();
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.open,
            &mut widgets.active,
        ] {
            state.weak_bg_fill = t.field;
        }
        let popup_style = egui::style::StyleModifier::new(move |style| {
            style.spacing.menu_margin = egui::Margin::same(1);
            style.visuals.window_fill = t.field;
            style.visuals.window_stroke = egui::Stroke::new(1.0, Color32::BLACK);
            style.visuals.popup_shadow = egui::epaint::Shadow::NONE;
        });
        let response = self
            .popup_style(popup_style)
            .icon(move |ui, rect, _, open| {
                let r = Rect::from_center_size(rect.center() + egui::vec2(2.0, 0.0), egui::vec2(16.0, 16.0));
                let p = ui.painter();
                p.rect_filled(r, 0.0, t.chrome);
                edges(p, r, open);
                let center = r.center() + egui::Vec2::splat(if open { 1.0 } else { 0.0 });
                for i in 0..4 {
                    p.rect_filled(
                        Rect::from_center_size(
                            center + egui::vec2(0.0, i as f32 - 1.0),
                            egui::vec2((7 - i * 2) as f32, 1.0),
                        ),
                        0.0,
                        t.text,
                    );
                }
            })
            .show_ui(ui, |popup| {
                popup.visuals_mut().widgets = saved.visuals.widgets.clone();
                list_selection(popup, &t);
                let visuals = popup.visuals_mut();
                visuals.panel_fill = t.field;
                visuals.override_text_color = None;
                for state in [
                    &mut visuals.widgets.inactive,
                    &mut visuals.widgets.hovered,
                    &mut visuals.widgets.active,
                ] {
                    state.bg_stroke = egui::Stroke::NONE;
                    state.weak_bg_fill = t.accent;
                    state.fg_stroke.color = t.accent_text;
                }
                visuals.widgets.inactive.weak_bg_fill = t.field;
                visuals.widgets.inactive.fg_stroke.color = t.text;
                popup.spacing_mut().item_spacing.y = 0.0;
                popup.spacing_mut().button_padding = egui::vec2(4.0, 1.0);
                popup.spacing_mut().interact_size.y = 17.0;
                contents(popup)
            });
        ui.set_style(saved);
        bevel(ui, response.response.rect, true);
        if response.inner.is_some() { keep_above(&response.response); }
        response
    }
}

/// A Windows group box uses two offset hairlines instead of a deep input well.
pub(crate) fn group(ui: &Ui, rect: Rect) {
    let px = 1.0 / ui.ctx().pixels_per_point();
    for (offset, ink) in [(px, Color32::WHITE), (0.0, Color32::from_gray(128))] {
        let r =
            Rect::from_min_max(rect.min, rect.max - egui::Vec2::splat(px)).translate(egui::Vec2::splat(offset));
        ui.painter()
            .rect_stroke(r, 0, egui::Stroke::new(px, ink), egui::StrokeKind::Inside);
    }
}

pub(crate) fn focus(ui: &Ui, rect: Rect) {
    let px = 1.0 / ui.ctx().pixels_per_point();
    let dot = |at| {
        ui.painter()
            .rect_filled(Rect::from_min_size(at, egui::Vec2::splat(px)), 0, Color32::BLACK);
    };
    for i in (0..(rect.width() / px) as usize).step_by(2) {
        let x = rect.left() + i as f32 * px;
        dot(pos2(x, rect.top()));
        dot(pos2(x, rect.bottom() - px));
    }
    for i in (0..(rect.height() / px) as usize).step_by(2) {
        let y = rect.top() + i as f32 * px;
        dot(pos2(rect.left(), y));
        dot(pos2(rect.right() - px, y));
    }
}

pub(crate) fn terminal(opacity: f32) -> egui_term::TerminalTheme {
    egui_term::TerminalTheme::new(Box::new(egui_term::ColorPalette {
        background: "#071819".into(),
        foreground: "#dae9e4".into(),
        green: "#a2ffbc".into(),
        cyan: "#75dbff".into(),
        blue: "#82aaff".into(),
        yellow: "#ffcb6b".into(),
        red: "#ff8880".into(),
        ..Default::default()
    }))
    .with_opacity(opacity)
}

/// Use egui's own scrollbar interaction rect. Do not cover a control next to
/// the scroll area when a bar is hidden, animated or clipped by a parent.
pub(crate) fn scrollbars<R>(ui: &Ui, area: &egui::scroll_area::ScrollAreaOutput<R>) {
    let style = &ui.spacing().scroll;
    if style.floating {
        return;
    }
    for axis in 0..2usize {
        let visible = area.inner_rect.size()[axis];
        let total = area.content_size[axis];
        if total <= visible || visible < 1.0 {
            continue;
        }
        let Some(response) = ui.ctx().read_response(area.id.with(axis)) else {
            continue;
        };
        let mut track = response.rect;
        track.min[1 - axis] = track.min[1 - axis].max(area.inner_rect.max[1 - axis] + style.bar_inner_margin);
        if !track.is_positive() || !ui.is_rect_visible(track) {
            continue;
        }
        let length = track.size()[axis];
        let size = (length * visible / total).max(style.handle_min_length).min(length);
        let fraction = (area.state.clamped_offset()[axis] / (total - visible)).clamp(0.0, 1.0);
        let mut thumb = track;
        thumb.min[axis] += fraction * (length - size);
        thumb.max[axis] = thumb.min[axis] + size;
        terminal_scroll(ui, track, Some(thumb), response.is_pointer_button_down_on());
    }
}

pub(crate) fn terminal_scroll(ui: &Ui, track: Rect, thumb: Option<Rect>, held: bool) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let painter = ui.painter_at(track);
    let id = egui::Id::unique("classic-scroll-track");
    let texture = ui
        .ctx()
        .data(|d| d.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let tile = egui::ColorImage::new([2, 2], vec![t.chrome, Color32::WHITE, Color32::WHITE, t.chrome]);
            let handle = ui
                .ctx()
                .load_texture("classic-scroll", tile, egui::TextureOptions::NEAREST_REPEAT);
            ui.ctx().data_mut(|d| d.insert_temp(id, handle.clone()));
            handle
        });
    let uv = Rect::from_min_size(egui::Pos2::ZERO, track.size() * (ui.pixels_per_point() * 0.5));
    painter.image(texture.id(), track, uv, Color32::WHITE);
    edges(&painter, track, true);
    if let Some(thumb) = thumb {
        painter.rect_filled(thumb, 0, if held { t.pressed } else { t.chrome });
        edges(&painter, thumb, held);
        if thumb.height().max(thumb.width()) > 25.0 {
            let vertical = thumb.height() > thumb.width();
            let axis = if vertical { egui::Vec2::Y } else { egui::Vec2::X };
            for offset in [-3.0, 0.0, 3.0] {
                let at = thumb.center() + axis * offset;
                let line = Rect::from_center_size(at, egui::Vec2::splat(6.0) - axis * 5.0);
                painter.rect_filled(line, 0, t.card_border);
                painter.rect_filled(line.translate(axis), 0, Color32::WHITE);
            }
        }
    }
}

pub(crate) fn busy(ui: &mut Ui) {
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(ui.spacing().interact_size.y), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::new(egui::Role::ProgressIndicator));
    if ui.is_rect_visible(rect) {
        hourglass(ui, rect);
    }
}

pub(crate) fn hourglass(ui: &Ui, rect: Rect) {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    let phase = (ui.input(|i| i.time) * 4.0) as usize % 5;
    let p = ui.painter_at(rect);
    let origin = rect.center().round_to_pixels(ui.pixels_per_point()) - egui::vec2(5.0, 7.0);
    let sand = Color32::from_rgb(0, 0, 128);
    for y in 0..15usize {
        let half = y.abs_diff(7).min(4);
        let line = |x: usize, color| {
            p.rect_filled(
                Rect::from_min_size(
                    origin + egui::vec2((5 - x) as f32, y as f32),
                    egui::vec2((x * 2 + 1) as f32, 1.0),
                ),
                0,
                color,
            );
        };
        if y == 0 || y == 14 {
            line(5, Color32::BLACK);
            continue;
        }
        line(half, Color32::BLACK);
        if half > 0 {
            line(half - 1, Color32::WHITE);
            if (y < 7 && y >= 2 + phase) || y >= 14 - phase {
                line(half - 1, sand);
            }
            if y > 7 {
                line(0, sand);
            }
        }
    }
}

pub(crate) fn list_selection(ui: &mut Ui, t: &crate::theme::Tokens) {
    ui.visuals_mut().selection.bg_fill = t.accent;
    ui.visuals_mut().selection.stroke.color = t.accent_text;
}

/// Paint inside the original hit rectangle, preserving layout and clipping.
pub(crate) fn bevel(ui: &Ui, rect: Rect, down: bool) {
    if !ui.is_rect_visible(rect) || rect.width().min(rect.height()) < 5.0 {
        return;
    }
    edges(ui.painter(), rect, down);
}

pub(crate) fn edges(p: &egui::Painter, rect: Rect, down: bool) {
    let px = 1.0 / p.ctx().pixels_per_point();
    let layers = if down {
        [(128, 255), (25, 238)]
    } else {
        [(255, 17), (238, 128)]
    };
    for (i, (light, dark)) in layers.into_iter().enumerate() {
        let r = rect.shrink(i as f32 * px);
        for (start, end, color) in [
            (r.left_top(), pos2(r.right(), r.top() + px), light),
            (r.left_top(), pos2(r.left() + px, r.bottom()), light),
            (pos2(r.left(), r.bottom() - px), r.right_bottom(), dark),
            (pos2(r.right() - px, r.top()), r.right_bottom(), dark),
        ] {
            p.rect_filled(Rect::from_min_max(start, end), 0.0, Color32::from_gray(color));
        }
    }
}

pub(crate) fn header(ui: &Ui) {
    let mut rect = ui.max_rect().expand2(egui::vec2(14.0, 6.0));
    rect.max.y = rect.min.y + 14.0 + ui.spacing().interact_size.y.max(24.0);
    title_bar(ui, rect);
}

pub(crate) fn title_bar(ui: &Ui, rect: Rect) {
    let mut mesh = egui::Mesh::default();
    for p in [
        rect.left_top(),
        rect.right_top(),
        rect.left_bottom(),
        rect.right_bottom(),
    ] {
        mesh.colored_vertex(
            p,
            if p.x == rect.left() {
                Color32::from_rgb(0, 0, 128)
            } else {
                Color32::from_rgb(7, 126, 128)
            },
        );
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    ui.painter().add(mesh);
}

pub(crate) fn control(response: &egui::Response, kind: Control) {
    if !response.interact_rect.is_positive() {
        return;
    }
    let painter = response
        .ctx
        .layer_painter(response.layer_id)
        .with_clip_rect(response.interact_rect);
    let rect = response.rect;
    edges(
        &painter,
        rect,
        !matches!(kind, Control::Button) || response.is_pointer_button_down_on(),
    );
}

pub(crate) enum Control {
    Field,
    Button,
}

// Nine hand-drawn scanlines, most significant pixel on the left.
fn sprite(glyph: &str) -> Option<[[u8; 12]; 12]> {
    use crate::icons::*;
    let (ink, rows): (u8, [u16; 9]) = match glyph {
        MINUS => (b'N', [0x000, 0x000, 0x000, 0x1ff, 0x1ff, 0x000, 0x000, 0x000, 0x000]),
        XMARK => {
            return Some([
                *b"............",
                *b"............",
                *b".KK......KK.",
                *b"..KK....KK..",
                *b"...KK..KK...",
                *b"....KKKK....",
                *b".....KK.....",
                *b"....KKKK....",
                *b"...KK..KK...",
                *b"..KK....KK..",
                *b".KK......KK.",
                *b"............",
            ])
        }
        COPY | CLONE => (b'W', [0x1f0, 0x110, 0x17f, 0x141, 0x141, 0x1c1, 0x041, 0x041, 0x07f]),
        PASTE => (b'Y', [0x038, 0x1ff, 0x101, 0x17d, 0x101, 0x17d, 0x101, 0x101, 0x1ff]),
        MAGNIFYING_GLASS => (b'C', [0x078, 0x0cc, 0x186, 0x186, 0x0cc, 0x07c, 0x00e, 0x007, 0x003]),
        CHEVRON_DOWN => (b'N', [0x000, 0x000, 0x183, 0x1c7, 0x0ee, 0x07c, 0x038, 0x010, 0x000]),
        CHEVRON_UP => (b'N', [0x000, 0x010, 0x038, 0x07c, 0x0ee, 0x1c7, 0x183, 0x000, 0x000]),
        CHEVRON_LEFT => (b'N', [0x00c, 0x018, 0x030, 0x060, 0x0c0, 0x060, 0x030, 0x018, 0x00c]),
        CHEVRON_RIGHT => (b'N', [0x060, 0x030, 0x018, 0x00c, 0x006, 0x00c, 0x018, 0x030, 0x060]),
        FONT => (b'N', [0x038, 0x038, 0x06c, 0x06c, 0x0c6, 0x0fe, 0x0c6, 0x183, 0x183]),
        PLUG => (b'S', [0x044, 0x044, 0x044, 0x1ff, 0x0fe, 0x0fe, 0x07c, 0x038, 0x030]),
        PLUG_CIRCLE_CHECK => (b'T', [0x088, 0x088, 0x1fc, 0x1fc, 0x0f9, 0x062, 0x054, 0x008, 0x000]),
        HOURGLASS_HALF => (b'Y', [0x1ff, 0x082, 0x07c, 0x038, 0x010, 0x028, 0x044, 0x0fe, 0x1ff]),
        TRIANGLE_EXCLAMATION => (b'Y', [0x010, 0x038, 0x028, 0x06c, 0x06c, 0x0ee, 0x0fe, 0x1ef, 0x1ff]),
        CIRCLE_MINUS => (b'S', [0x07c, 0x0fe, 0x1ff, 0x1ff, 0x101, 0x1ff, 0x1ff, 0x0fe, 0x07c]),
        STAR => (b'Y', [0x010, 0x038, 0x038, 0x1ff, 0x0fe, 0x07c, 0x07c, 0x0ee, 0x082]),
        ROTATE => (b'B', [0x07d, 0x0c7, 0x107, 0x00f, 0x000, 0x1e0, 0x1c1, 0x1c6, 0x17c]),
        ROTATE_LEFT | UNDO => (b'B', [0x000, 0x040, 0x0fc, 0x1fe, 0x0c7, 0x043, 0x003, 0x006, 0x03c]),
        FOLDER_TREE => (b'Y', [0x1c0, 0x1c0, 0x100, 0x11e, 0x1fe, 0x100, 0x11e, 0x1fe, 0x000]),
        PEN_TO_SQUARE => (b'Y', [0x003, 0x007, 0x00e, 0x01c, 0x038, 0x070, 0x0e0, 0x0c0, 0x100]),
        FILE_ARROW_DOWN | IMPORT => (b'T', [0x1f0, 0x118, 0x10f, 0x109, 0x109, 0x12a, 0x11c, 0x108, 0x1e0]),
        FILE_ARROW_UP | EXPORT => (b'B', [0x1f0, 0x118, 0x10f, 0x109, 0x11c, 0x12a, 0x109, 0x109, 0x1e0]),
        DISPLAY => (b'C', [0x1ff, 0x101, 0x101, 0x101, 0x101, 0x1ff, 0x038, 0x038, 0x0fe]),
        LOCK_OPEN => (b'Y', [0x01c, 0x022, 0x022, 0x020, 0x1fc, 0x1fc, 0x1dc, 0x1dc, 0x1fc]),
        ARROW_UP => (b'B', [0x010, 0x038, 0x07c, 0x0fe, 0x1ff, 0x038, 0x038, 0x038, 0x038]),
        ARROW_DOWN => (b'B', [0x038, 0x038, 0x038, 0x038, 0x1ff, 0x0fe, 0x07c, 0x038, 0x010]),
        ARROW_RIGHT => (b'B', [0x010, 0x018, 0x01c, 0x1fe, 0x1ff, 0x1fe, 0x01c, 0x018, 0x010]),
        STOP => (b'R', [0x000, 0x0fe, 0x0fe, 0x0fe, 0x0fe, 0x0fe, 0x0fe, 0x0fe, 0x000]),
        HOUSE => (b'Y', [0x010, 0x038, 0x07c, 0x0fe, 0x1ff, 0x0ee, 0x0ee, 0x0ee, 0x0ee]),
        FOLDER_PLUS => (b'Y', [0x000, 0x0e0, 0x1ff, 0x101, 0x109, 0x13f, 0x109, 0x109, 0x1ff]),
        EYE => (b'C', [0x000, 0x07c, 0x0c6, 0x139, 0x139, 0x139, 0x0c6, 0x07c, 0x000]),
        EYE_SLASH => (b'S', [0x001, 0x07e, 0x0c6, 0x139, 0x139, 0x139, 0x0c6, 0x0fc, 0x100]),
        TABLE_COLUMNS => (b'C', [0x1ff, 0x1ff, 0x111, 0x111, 0x111, 0x111, 0x111, 0x111, 0x1ff]),
        SPLIT_DOWN => (b'C', [0x1ff, 0x1ff, 0x101, 0x101, 0x1ff, 0x101, 0x101, 0x101, 0x1ff]),
        SIGN_OUT => (b'R', [0x1f0, 0x110, 0x114, 0x106, 0x17f, 0x106, 0x114, 0x110, 0x1f0]),
        BELL => (b'Y', [0x010, 0x038, 0x07c, 0x07c, 0x07c, 0x0fe, 0x1ff, 0x000, 0x038]),
        SHIELD => (b'B', [0x010, 0x0fe, 0x1ff, 0x1ff, 0x1ff, 0x0fe, 0x07c, 0x038, 0x010]),
        PLAY => (b'T', [0x100, 0x1c0, 0x1f0, 0x1fc, 0x1ff, 0x1fc, 0x1f0, 0x1c0, 0x100]),
        HARD_DRIVE => (b'S', [0x000, 0x07c, 0x0fe, 0x0fe, 0x1ff, 0x101, 0x1f5, 0x101, 0x1ff]),
        FILE_PLUS => (b'T', [0x1f0, 0x118, 0x11e, 0x102, 0x112, 0x17e, 0x112, 0x102, 0x1fe]),
        MORE => (b'N', [0x000, 0x000, 0x000, 0x000, 0x1b6, 0x1b6, 0x000, 0x000, 0x000]),
        NETWORK => (b'C', [0x038, 0x038, 0x038, 0x010, 0x0fe, 0x082, 0x1c7, 0x1c7, 0x1c7]),
        CHECK => (b'T', [0x001, 0x003, 0x006, 0x00c, 0x118, 0x1b0, 0x0e0, 0x060, 0x000]),
        CLOCK => (b'W', [0x07c, 0x092, 0x111, 0x111, 0x11d, 0x101, 0x101, 0x082, 0x07c]),
        BOLT => (b'Y', [0x00e, 0x01c, 0x038, 0x070, 0x0fe, 0x01c, 0x038, 0x070, 0x060]),
        LINK => (b'B', [0x01e, 0x031, 0x021, 0x06e, 0x0d8, 0x0b0, 0x108, 0x118, 0x0f0]),
        CUT => (b'S', [0x101, 0x082, 0x044, 0x028, 0x010, 0x0ee, 0x111, 0x111, 0x0ee]),
        PALETTE => (b'Y', [0x07c, 0x0de, 0x1f7, 0x1ff, 0x17f, 0x1f0, 0x0d0, 0x070, 0x000]),
        DOWNLOAD => (b'T', [0x010, 0x010, 0x054, 0x038, 0x010, 0x000, 0x101, 0x101, 0x1ff]),
        UPLOAD => (b'B', [0x010, 0x038, 0x054, 0x010, 0x010, 0x000, 0x101, 0x101, 0x1ff]),
        EXTERNAL => (b'B', [0x01f, 0x007, 0x1cd, 0x119, 0x130, 0x160, 0x101, 0x101, 0x1ff]),
        SLIDERS => (b'C', [0x040, 0x1ff, 0x040, 0x004, 0x1ff, 0x004, 0x020, 0x1ff, 0x020]),
        FILE_SHIELD => (b'B', [0x1f0, 0x118, 0x11e, 0x100, 0x11f, 0x11f, 0x10e, 0x104, 0x1e0]),
        CODE => (b'N', [0x000, 0x044, 0x0c6, 0x183, 0x101, 0x183, 0x0c6, 0x044, 0x000]),
        SORT => (b'B', [0x010, 0x038, 0x07c, 0x0fe, 0x000, 0x0fe, 0x07c, 0x038, 0x010]),
        ARROWS => (b'N', [0x000, 0x000, 0x044, 0x0c6, 0x1ff, 0x0c6, 0x044, 0x000, 0x000]),
        _ => return None,
    };
    let mut tile = [[b'.'; 12]; 12];
    for (y, row) in rows.into_iter().enumerate() {
        for x in 0..9 {
            if row & (256 >> x) == 0 {
                continue;
            }
            tile[y + 1][x + 1] = ink;
            tile[y + 2][x + 1] = b'K';
            tile[y + 1][x + 2] = b'K';
            for (i, j) in [(y, x + 1), (y + 1, x)] {
                if tile[i][j] == b'.' {
                    tile[i][j] = if ink == b'N' { b'W' } else { b'K' };
                }
            }
        }
    }
    Some(tile)
}

fn artwork(glyph: &str) -> Option<[[u8; 12]; 12]> {
    use crate::icons::*;
    let rows = match glyph {
        FILE | FILE_LINES => {
            let line = if glyph == FILE_LINES {
                ".KWBBBBBWKS."
            } else {
                ".KWWWWWWWKS."
            };
            [
                ".KKKKKKK....",
                ".KWWWWWKK...",
                ".KWWWWWKWK..",
                ".KWWWWWKKKK.",
                ".KWWWWWWWKS.",
                line,
                ".KWWWWWWWKS.",
                line,
                ".KWWWWWWWKS.",
                ".KWWWWWWWKS.",
                ".KKKKKKKKKS.",
                "..SSSSSSSSS.",
            ]
        }
        KEY => [
            ".......KKKK.",
            "......KWWWYK",
            ".....KWYKKYK",
            ".....KWYKKYK",
            ".....KYYYYYK",
            "....KWYYKKK.",
            "...KWYYK....",
            "..KWYYKK....",
            ".KWYKKYK....",
            "KWYYK.KK....",
            "KYYKK.......",
            "KKKK........",
        ],
        PLUS => [
            "............",
            ".....GG.....",
            ".....GT.....",
            ".....GT.....",
            ".....GT.....",
            ".GGGGGTGGGG.",
            ".GTTTTTTTTG.",
            ".....GT.....",
            ".....GT.....",
            ".....GG.....",
            ".....GG.....",
            "............",
        ],
        SIGN_IN => [
            "......KKKKK.",
            "......KWWKS.",
            "......K..KS.",
            "....G.K..KS.",
            "....GG...KS.",
            "GGGGGGG..KS.",
            "GTTTTTTG.KS.",
            "GGGGGGG..KS.",
            "....GG...KS.",
            "....G.K..KS.",
            "......KKKKS.",
            "......SSSSS.",
        ],
        PAUSE => [
            "............",
            ".KKKK..KKKK.",
            ".KWBK..KWBK.",
            ".KCBK..KCBK.",
            ".KCBK..KCBK.",
            ".KCBK..KCBK.",
            ".KCBK..KCBK.",
            ".KCBK..KCBK.",
            ".KCBK..KCBK.",
            ".KBNK..KBNK.",
            ".KKKK..KKKK.",
            "............",
        ],
        TRASH => [
            "....KKKK....",
            "..KKWSSSKK..",
            ".KWWWWWWWSK.",
            ".KKKKKKKKKK.",
            "..KWWWWWSK..",
            "..KWSWSWSK..",
            "..KWSWSWSK..",
            "..KWSWSWSK..",
            "..KWSWSWSK..",
            "..KWSWSWSK..",
            "..KSSSSSSK..",
            "...KKKKKK...",
        ],
        BARS | LIST => [
            "............",
            ".NN.WWWWWWW.",
            ".BC.KKKKKKK.",
            "............",
            "............",
            ".NN.WWWWWWW.",
            ".BC.KKKKKKK.",
            "............",
            "............",
            ".NN.WWWWWWW.",
            ".BC.KKKKKKK.",
            "............",
        ],
        SAVE => [
            "KKKKKKKKKKK.",
            "KBNWWWWKNBK.",
            "KBNWWWWKNBK.",
            "KBNNNNNNNBKK",
            "KBBBBBBBBBBK",
            "KBBBBBBBBBBK",
            "KBNNNNNNNNBK",
            "KBNWWWWWWNBK",
            "KBNWSSSSWNBK",
            "KBNWWWWWWNBK",
            "KBNWSSSSWNBK",
            "KKKKKKKKKKKK",
        ],
        TERMINAL => [
            ".KKKKKKKKKK.",
            "KWWWWWWWWWWK",
            "KWKKKKKKKKSK",
            "KWKTGGGGGGSK",
            "KWKGTGGGGGSK",
            "KWKTGGTTGGSK",
            "KWKGGGGGGGSK",
            "KWSSSSSSSSSK",
            "KSSSSSSSSSSK",
            ".KKKKSSKKKK.",
            "...KWWSSK...",
            "..KKKKKKKK..",
        ],
        ROBOT => [
            ".....RR.....",
            ".....KK.....",
            ".KKKKKKKKKK.",
            ".KWWWWWWWSK.",
            "KKNNNNNNNNKK",
            "SKNTTNNTTNKS",
            "SKNTTNNTTNKS",
            "KKNNNNNNNNKK",
            ".KWWWWWWWSK.",
            ".KSSKKKKSSK.",
            ".KSSSSSSSSK.",
            ".KKKKKKKKKK.",
        ],
        FILTER => [
            "............",
            "KKKKKKKKKKKK",
            "KWWWWWWWWWWK",
            ".KCCCCCCCCK.",
            "..KCCCCCBK..",
            "...KCCCBK...",
            "....KCBK....",
            "....KCBK....",
            "....KCBK....",
            "....KCBK....",
            "....KBK.....",
            "....KK......",
        ],
        LAYER_GROUP => [
            ".....KK.....",
            "...KKYYKK...",
            ".KKYYYYYYKK.",
            "KYYYYYYYYYYK",
            ".KKYYYYYYKK.",
            "KCCKKYYKKCCK",
            ".KKCCKKCCKK.",
            "KBBKKCCKKBBK",
            ".KKBBKKBBKK.",
            "...KKBBKK...",
            ".....KK.....",
            "............",
        ],
        "status-info" => [
            "....NNNN....", "..NNBBBBNN..", ".NBBCWWBBBN.", ".NBBCWWBBBN.",
            "NBBBBBBBBBBN", "NBBBWWWBBBBN", "NBBBBWWBBBBN", "NBBBBWWBBBBN",
            ".NBBWWWWBBN.", ".NBBBBBBBBN.", "..NNBBBBNN..", "....NNNN....",
        ],
        "status-warning" => [
            ".....KK.....", "....KYYK....", "....KYYK....", "...KYKKYK...",
            "...KYKKYK...", "..KYYKKYYK..", "..KYYKKYYK..", ".KYYYYYYYYK.",
            ".KYYYKKYYYK.", "KYYYYYYYYYYK", "KKKKKKKKKKKK", ".SSSSSSSSSS.",
        ],
        "status-error" => [
            "...KKKKKK...", "..KRRRRRRK..", ".KRRRRRRRRK.", "KRRWWRRWWRRK",
            "KRRRWWWWRRRK", "KRRRRWWRRRRK", "KRRRWWWWRRRK", "KRRWWRRWWRRK",
            "KRRRRRRRRRRK", ".KRRRRRRRRK.", "..KRRRRRRK..", "...KKKKKK...",
        ],
        HELP => [
            "....NNNN....",
            "..NNBBBBNN..",
            ".NBBWWWWBBN.",
            ".NBWWBBWWBN.",
            "NBBBBBBWWBBN",
            "NBBBBBWWBBBN",
            "NBBBBWWBBBBN",
            "NBBBBBBBBBBN",
            ".NBBBWWBBBN.",
            ".NBBBWWBBBN.",
            "..NNBBBBNN..",
            "....NNNN....",
        ],
        GEAR => [
            "....KKKK....",
            ".KK.KWWK.KK.",
            ".KWKWWWWKWK.",
            "..KWWSSWWK..",
            "KKWWSKKSWWKK",
            "KWWSK..KSWWK",
            "KSSSK..KSSSK",
            "KKSSSKKSSSKK",
            "..KSSSSSSK..",
            ".KSKSSSSKSK.",
            ".KK.KSSK.KK.",
            "....KKKK....",
        ],
        FOLDER_OPEN => [
            "............",
            ".KKKK.......",
            "KYYYYKKKKKK.",
            "KWWWWWWWWWK.",
            "KYYYYYYYYYK.",
            "KYKKKKKKKKKK",
            "KYKWWWWWWWYK",
            "KKYYYYYYYYK.",
            "KKYYYYYYYYK.",
            "KYYYYYYYYK..",
            "KKKKKKKKKK..",
            "............",
        ],
        _ => return sprite(glyph),
    };
    Some(rows.map(|r| r.as_bytes().try_into().unwrap()))
}

#[test]
fn choice_captions_and_keyboard_share_the_same_target() {
    use egui::accesskit::{Role, Toggled};
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };
    let mut h = Harness::builder()
        .with_context_setup(crate::theme::apply)
        .build_ui_state(
            |ui, state: &mut (bool, u8)| {
                use crate::automation::mark;
                mark(&checkbox(ui, &mut state.0, "Record"), "test.record");
                mark(&radio_value(ui, &mut state.1, 0, "First"), "test.first");
                mark(&radio_value(ui, &mut state.1, 1, "Second"), "test.second");
                mark(&ui.add_enabled(false, radio_widget(false, "Unavailable")), "test.unavailable");
            },
            (false, 0),
        );
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Record").click();
    h.run();
    assert!(h.state().0);
    h.get_by_role_and_label(Role::RadioButton, "Second").focus();
    h.key_press(egui::Key::Space);
    h.run();
    assert_eq!(h.state().1, 1);
    let first = h.get_by_role_and_label(Role::RadioButton, "First");
    assert_eq!(first.accesskit_node().toggled(), Some(Toggled::False));
    assert!(h.get_by_label("Unavailable").accesskit_node().is_disabled());
}

#[test]
fn all_classic_icons_have_artwork() {
    for line in include_str!("icons.rs")
        .lines()
        .filter(|l| l.starts_with("pub const "))
    {
        let hex = line.split_once('{').unwrap().1.split_once('}').unwrap().0;
        let glyph = char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap();
        assert!(artwork(&glyph.to_string()).is_some(), "{line}");
    }
}

/// The picture of `glyph`, if there is one.
pub(crate) fn icon(ui: &Ui, glyph: &str) -> Option<egui::Image<'static>> {
    artwork(glyph).map(|_| picture(ui, glyph))
}

/// The same for a place that always has an icon; empty if none is drawn for it.
pub(crate) fn picture(ui: &Ui, glyph: &str) -> egui::Image<'static> {
    let id = egui::Id::unique(("classic-icon", glyph));
    let texture = if let Some(texture) = ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        texture
    } else {
        let pixels = artwork(glyph).unwrap_or([[b'.'; 12]; 12])
            .into_iter()
            .flatten()
            .map(|b| match b {
                b'K' => Color32::from_gray(25),
                b'W' => Color32::WHITE,
                b'S' => Color32::from_gray(159),
                b'N' => Color32::from_rgb(0, 0, 100),
                b'B' => Color32::from_rgb(43, 83, 194),
                b'C' => Color32::from_rgb(80, 198, 219),
                b'G' => Color32::from_rgb(0, 70, 69),
                b'T' => Color32::from_rgb(74, 255, 164),
                b'Y' => Color32::from_rgb(255, 208, 55),
                b'R' => Color32::from_rgb(205, 32, 12),
                _ => Color32::TRANSPARENT,
            })
            .collect();
        let image = egui::ColorImage::new([12, 12], pixels);
        let handle = ui
            .ctx()
            .load_texture("classic-icon", image, egui::TextureOptions::NEAREST);
        ui.ctx().data_mut(|d| d.insert_temp(id, handle.clone()));
        handle
    };
    egui::Image::new((texture.id(), egui::Vec2::splat(12.0)))
}
