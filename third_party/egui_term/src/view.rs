use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point as TerminalGridPoint;
use alacritty_terminal::term::cell;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{
    Color, CursorShape, CursorStyle, NamedColor,
};
use egui::epaint::{RectShape, StrokeKind};
use egui::Modifiers;
use egui::MouseWheelUnit;
use egui::Shape;
use egui::Widget;
use egui::{Align2, Color32, Painter, Pos2, Rect, Response, Stroke, Vec2};
use egui::{CornerRadius, Key};
use egui::{Id, PointerButton};

use crate::backend::BackendCommand;
use crate::backend::TerminalBackend;
use crate::backend::{LinkAction, MouseButton, SelectionType};
use crate::bindings::Binding;
use crate::bindings::{BindingAction, BindingsLayout, InputKind};
use crate::font::TerminalFont;
use crate::theme::TerminalTheme;
use crate::types::Size;

const EGUI_TERM_WIDGET_ID_PREFIX: &str = "egui_term::instance::";


pub const CURSOR_BLINK_PERIOD: f64 = 1.0;



pub fn cursor_visible(style: CursorStyle, time: f64) -> bool {
    !style.blinking
        || time.rem_euclid(CURSOR_BLINK_PERIOD) < CURSOR_BLINK_PERIOD / 2.0
}





pub fn cursor_shape(
    style: CursorStyle,
    cell: Rect,
    color: Color32,
) -> Option<Shape> {
    let thickness = |extent: f32| (extent * 0.12).max(1.0);
    let rect = match style.shape {
        CursorShape::Block => cell,
        CursorShape::Beam => Rect::from_min_size(
            cell.min,
            Vec2::new(thickness(cell.width()), cell.height()),
        ),
        CursorShape::Underline => {
            let h = thickness(cell.height());
            Rect::from_min_max(Pos2::new(cell.min.x, cell.max.y - h), cell.max)
        },
        CursorShape::HollowBlock => {
            return Some(Shape::Rect(RectShape::stroke(
                cell.shrink(0.5),
                CornerRadius::ZERO,
                Stroke::new(1.0, color),
                StrokeKind::Inside,
            )))
        },
        CursorShape::Hidden => return None,
    };
    Some(Shape::Rect(RectShape::filled(
        rect,
        CornerRadius::default(),
        color,
    )))
}

#[derive(Debug, Clone)]
enum InputAction {
    BackendCall(BackendCommand),
    WriteToClipboard(String),
    Ignore,
}

/// Wide enough to be taken with the mouse without aiming.
pub const SCROLL_BAR_WIDTH: f32 = 16.0;
/// The empty space around the text.
pub const TEXT_MARGIN: Vec2 = Vec2::new(8.0, 4.0);
const SMALLEST_HANDLE: f32 = 40.0;
/// Lines for one step of the mouse wheel.
const WHEEL_LINES: f32 = 3.0;
const READABLE: f32 = 4.5;
/// For dim text, and on a coloured field, where the colours of the program matter.
const READABLE_LOW: f32 = 3.0;

#[derive(Clone, Default)]
pub struct TerminalViewState {
    is_dragged: bool,
    /// Where the pointer is while text is selected.
    drag_position: Pos2,
    /// Parts of a line the wheel turned, for programs that get whole ones.
    wheel_rest: f32,
    current_mouse_position_on_grid: TerminalGridPoint,
    scroll: Scroll,
}

/// Where the terminal is in its history, in lines above the end.
#[derive(Clone, Default)]
struct Scroll {
    position: f32,
    target: f32,
    /// The whole lines last given to the terminal, and its count of lines then.
    offset: usize,
    lines: u64,
    /// The count of lines when the end was last seen.
    end_seen: u64,
    last_input: f64,
    /// Where the handle of the bar is held, from its top.
    held: Option<f32>,
}

impl Scroll {
    fn by(&mut self, lines: f32, time: f64) {
        self.target += lines;
        self.last_input = time;
    }

    /// The terminal may have moved by itself: new output pushes the lines
    /// up, a key goes to the end, the search to its hit.
    fn follow(&mut self, offset: usize, history: usize, lines: u64) {
        let added = lines.saturating_sub(self.lines) as usize;
        if self.offset > 0 && offset == (self.offset + added).min(history) {
            let moved = offset as f32 - self.offset as f32;
            self.position += moved;
            self.target += moved;
        } else if offset != self.offset {
            self.position = offset as f32;
            self.target = self.position;
        }
        self.lines = lines;
        self.target = self.target.clamp(0.0, history as f32);
        self.position = self.position.clamp(0.0, history as f32);
    }

    /// Moves on for one frame. `true` while there is still a way to go.
    fn glide(&mut self, time: f64, dt: f32, animate: bool) -> bool {
        let resting = self.held.is_none() && time - self.last_input > 0.12;
        if resting {
            self.target = self.target.round();
        }
        if self.held.is_some() || !animate {
            self.position = self.target;
        } else {
            let part = 1.0 - (-dt.min(0.1) * 24.0).exp();
            self.position += (self.target - self.position) * part;
            if (self.target - self.position).abs() < 0.03 {
                self.position = self.target;
            }
        }
        self.position != self.target
            || (!resting && self.target.fract() != 0.0)
    }
}

/// The track and the handle of the bar.
fn scroll_handle(bar: Rect, rows: usize, history: usize, position: f32) -> Rect {
    let part = rows as f32 / (rows + history) as f32;
    let height =
        (bar.height() * part).max(SMALLEST_HANDLE).min(bar.height());
    let way = bar.height() - height;
    let top = bar.top() + way * (1.0 - position / history.max(1) as f32);
    Rect::from_min_size(
        Pos2::new(bar.left(), top),
        Vec2::new(bar.width(), height),
    )
}

pub struct TerminalView<'a> {
    widget_id: Id,
    has_focus: bool,




    remote_input: bool,
    ghost_text: Option<(u64, String)>,
    command_colors: Option<(u64, String, Vec<Color32>)>,
    line_colors: Option<&'a LineColors<'a>>,
    ghost_allowed: Option<&'a dyn Fn() -> bool>,
    size: Vec2,
    backend: &'a mut TerminalBackend,
    font: TerminalFont,
    theme: TerminalTheme,
    scroll_painter: Option<fn(&egui::Ui, Rect, Option<Rect>, bool)>,
    bindings_layout: BindingsLayout,
}

impl Widget for TerminalView<'_> {
    fn ui(self, ui: &mut egui::Ui) -> Response {
        let (_, whole) = ui.allocate_space(self.size);
        let pixels = ui.pixels_per_point();
        let whole_pixels = |p: Pos2| {
            Pos2::new(
                (p.x * pixels).round() / pixels,
                (p.y * pixels).round() / pixels,
            )
        };
        let bar = Rect::from_min_max(
            Pos2::new(
                (whole.max.x - SCROLL_BAR_WIDTH).max(whole.min.x),
                whole.min.y,
            ),
            whole.max,
        );
        let text = Rect::from_min_max(
            whole_pixels(whole.min + TEXT_MARGIN),
            Pos2::new(bar.min.x, whole.max.y - TEXT_MARGIN.y),
        );
        let text = Rect::from_min_max(text.min, text.max.max(text.min));
        let painter = ui.painter_at(whole);
        painter.rect_filled(whole, CornerRadius::ZERO, self.theme.background());

        // The space left of the text takes part: that is where one starts to
        // select a line.
        let mut layout = ui.interact(
            Rect::from_min_max(whole.min, Pos2::new(bar.min.x, whole.max.y)),
            self.widget_id.with("text"),
            egui::Sense::click(),
        );
        layout.rect = text;

        let widget_id = self.widget_id;
        let mut state = ui.memory(|m| {
            m.data
                .get_temp::<TerminalViewState>(widget_id)
                .unwrap_or_default()
        });

        self.focus(&layout)
            .resize(&layout)
            .process_input(&layout, &mut state)
            .scroll(ui, &layout, &mut state, bar)
            .show(&mut state, &layout, &painter);

        ui.memory_mut(|m| m.data.insert_temp(widget_id, state));
        layout
    }
}

impl<'a> TerminalView<'a> {
    pub fn new(ui: &mut egui::Ui, backend: &'a mut TerminalBackend) -> Self {
        let widget_id = ui.make_persistent_id(format!(
            "{}{}",
            EGUI_TERM_WIDGET_ID_PREFIX,
            backend.id()
        ));

        Self {
            widget_id,
            has_focus: false,
            remote_input: true,
            ghost_text: None,
            command_colors: None,
            line_colors: None,
            ghost_allowed: None,
            size: ui.available_size(),
            backend,
            font: TerminalFont::default(),
            theme: TerminalTheme::default(),
            scroll_painter: None,
            bindings_layout: BindingsLayout::new(),
        }
    }

    #[inline]
    /// Only changes the paint. Hit testing, drag and scroll physics stay here.
    pub fn set_scroll_painter(mut self, painter: Option<fn(&egui::Ui, Rect, Option<Rect>, bool)>) -> Self {
        self.scroll_painter = painter;
        self
    }

    pub fn set_theme(mut self, theme: TerminalTheme) -> Self {
        self.theme = theme;
        self
    }

    #[inline]
    pub fn set_font(mut self, font: TerminalFont) -> Self {
        self.font = font;
        self
    }

    #[inline]
    pub fn set_focus(mut self, has_focus: bool) -> Self {
        self.has_focus = has_focus;
        self
    }





    #[inline]
    pub fn set_remote_input(mut self, remote_input: bool) -> Self {
        self.remote_input = remote_input;
        self
    }


    pub fn set_ghost_permission(
        mut self,
        allowed: &'a dyn Fn() -> bool,
    ) -> Self {
        self.ghost_allowed = Some(allowed);
        self
    }


    pub fn set_ghost_text(mut self, ghost: Option<(u64, String)>) -> Self {
        self.ghost_text = ghost;
        self
    }


    pub fn set_command_colors(
        mut self,
        colors: Option<(u64, String, Vec<Color32>)>,
    ) -> Self {
        self.command_colors = colors;
        self
    }

    /// Colours for parts of the visible lines, by byte range of the line.
    /// Cells with a colour of their own keep it.
    pub fn set_line_colors(mut self, find: Option<&'a LineColors<'a>>) -> Self {
        self.line_colors = find;
        self
    }

    #[inline]
    pub fn set_size(mut self, size: Vec2) -> Self {
        self.size = size;
        self
    }

    #[inline]
    pub fn add_bindings(
        mut self,
        bindings: Vec<(Binding<InputKind>, BindingAction)>,
    ) -> Self {
        self.bindings_layout.add_bindings(bindings);
        self
    }

    fn focus(self, layout: &Response) -> Self {
        if self.has_focus && self.remote_input {
            layout.request_focus();
            // Terminal applications own navigation keys while this view is focused.
            layout.ctx.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    layout.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
        } else {
            layout.surrender_focus();
        }

        self
    }

    fn resize(self, layout: &Response) -> Self {
        self.backend.process_command(BackendCommand::Resize(
            Size::from(layout.rect.size()),
            self.font.font_measure(&layout.ctx),
        ));

        self
    }

    fn process_input(
        self,
        layout: &Response,
        state: &mut TerminalViewState,
    ) -> Self {
        let pointer_here = layout.contains_pointer();
        let remote_input = self.remote_input;
        let (time, dt) = layout.ctx.input(|i| (i.time, i.stable_dt));
        let mode = self.backend.last_content().terminal_mode;
        let own_history = !mode.contains(TermMode::ALT_SCREEN);
        let rows = self.backend.last_content().grid.screen_lines() as f32;
        if self.remote_input && !layout.has_focus() {
            // A terminal beside the active one can be scrolled too.
            if pointer_here && own_history {
                let lines: f32 = layout.ctx.input(|i| {
                    i.events
                        .iter()
                        .map(|e| self.wheel_lines(e, rows))
                        .sum()
                });
                if lines != 0.0 {
                    state.scroll.by(lines, time);
                }
            }
            state.is_dragged = false;
            return self;
        }
        // The lines are drawn a little lower while they glide.
        let shift = Vec2::new(0.0, self.backend.last_content().shift);

        let modifiers = layout.ctx.input(|i| i.modifiers);
        let events = layout.ctx.input(|i| i.events.clone());
        for event in events {
            let mut input_actions = vec![];

            match event {
                egui::Event::Key {
                    key: key @ (Key::PageUp | Key::PageDown),
                    pressed,
                    modifiers: Modifiers::SHIFT,
                    ..
                } if own_history => {
                    if pressed {
                        let page = (rows - 1.0).max(1.0);
                        let up = key == Key::PageUp;
                        state.scroll.by(if up { page } else { -page }, time);
                    }
                },
                egui::Event::Text(_)
                | egui::Event::Key { .. }
                | egui::Event::Copy
                | egui::Event::Cut
                | egui::Event::Paste(_)
                    if remote_input =>
                {
                    input_actions.push(process_keyboard_event(
                        event,
                        self.backend,
                        &self.bindings_layout,
                        modifiers,
                    ))
                },
                egui::Event::MouseWheel { .. } if pointer_here => {
                    let lines = self.wheel_lines(&event, rows);
                    let reported = remote_input
                        && mode.intersects(TermMode::MOUSE_MODE)
                        && !modifiers.shift;
                    if own_history && !reported {
                        state.scroll.by(lines, time);
                    } else if remote_input {
                        state.wheel_rest += lines;
                        let whole = state.wheel_rest.trunc();
                        state.wheel_rest -= whole;
                        if reported {
                            let button = if whole > 0.0 {
                                MouseButton::ScrollUp
                            } else {
                                MouseButton::ScrollDown
                            };
                            // Programs move several lines for one report.
                            let reports = (whole.abs() / WHEEL_LINES).ceil();
                            for _ in 0..reports as usize {
                                input_actions.push(InputAction::BackendCall(
                                    BackendCommand::MouseReport(
                                        button.clone(),
                                        modifiers,
                                        state.current_mouse_position_on_grid,
                                        true,
                                    ),
                                ));
                            }
                        } else if whole != 0.0 {
                            input_actions.push(InputAction::BackendCall(
                                BackendCommand::Scroll(whole as i32),
                            ));
                        }
                    }
                },
                egui::Event::PointerButton {
                    button,
                    pressed,
                    modifiers,
                    pos,
                    ..
                } if pointer_here || (state.is_dragged && !pressed) => input_actions.push(process_button_click(
                    state,
                    layout,
                    self.backend,
                    &self.bindings_layout,
                    button,
                    pos - shift,
                    &modifiers,
                    pressed,
                    remote_input,
                )),
                egui::Event::PointerMoved(pos)
                    if pointer_here || state.is_dragged =>
                {
                    state.drag_position = pos;
                    input_actions = process_mouse_move(
                        state,
                        layout,
                        self.backend,
                        pos - shift,
                        &modifiers,
                        remote_input,
                    )
                },
                _ => {},
            };

            for action in input_actions {
                match action {
                    InputAction::BackendCall(cmd) => {
                        self.backend.process_command(cmd);
                    },
                    InputAction::WriteToClipboard(data) => {
                        layout.ctx.copy_text(data);
                    },
                    InputAction::Ignore => {},
                }
            }
        }

        // Selecting goes on above and below the window, faster the further the
        // pointer is away.
        if state.is_dragged && own_history {
            let y = state.drag_position.y;
            let beyond = (layout.rect.top() - y).max(0.0)
                - (y - layout.rect.bottom()).max(0.0);
            if beyond != 0.0 {
                let speed = beyond.signum() * (6.0 + beyond.abs() * 0.6);
                state.scroll.by(speed * dt.min(0.05), time);
                let at = state.drag_position - shift - layout.rect.min;
                self.backend
                    .process_command(BackendCommand::SelectUpdate(at.x, at.y));
                layout.ctx.request_repaint();
            }
        }

        self
    }

    fn wheel_lines(&self, event: &egui::Event, rows: f32) -> f32 {
        let egui::Event::MouseWheel { unit, delta, .. } = event else {
            return 0.0;
        };
        let cell = self.backend.last_content().terminal_size.cell_height;
        match unit {
            MouseWheelUnit::Line => delta.y * WHEEL_LINES,
            MouseWheelUnit::Point => delta.y / cell,
            MouseWheelUnit::Page => delta.y * rows,
        }
    }

    /// Takes the newest output, glides to where the user wants to be, and
    /// shows the bar.
    fn scroll(
        self,
        ui: &mut egui::Ui,
        layout: &Response,
        state: &mut TerminalViewState,
        bar: Rect,
    ) -> Self {
        let content = self.backend.sync();
        let own_history = !content.terminal_mode.contains(TermMode::ALT_SCREEN);
        let history = if own_history {
            content.grid.history_size()
        } else {
            0
        };
        let rows = content.grid.screen_lines();
        let cell = content.terminal_size.cell_height;
        let lines = content.scrolled;
        let scroll = &mut state.scroll;
        scroll.follow(content.grid.display_offset(), history, lines);

        let track = bar.shrink2(Vec2::new(2.0, 2.0));
        let response = ui.interact(
            bar,
            layout.id.with("scroll bar"),
            egui::Sense::drag(),
        );
        let (time, dt) = ui.input(|i| (i.time, i.stable_dt));
        let pointer = response
            .is_pointer_button_down_on()
            .then(|| response.interact_pointer_pos())
            .flatten()
            .filter(|_| history > 0);
        if let Some(pointer) = pointer {
            let handle = scroll_handle(track, rows, history, scroll.position);
            // A click beside the handle brings it there.
            let held = *scroll.held.get_or_insert_with(|| {
                if handle.y_range().contains(pointer.y) {
                    pointer.y - handle.top()
                } else {
                    handle.height() / 2.0
                }
            });
            let way = track.height() - handle.height();
            if way > 0.0 {
                let from_top = (pointer.y - held - track.top()) / way;
                scroll.target =
                    (1.0 - from_top.clamp(0.0, 1.0)) * history as f32;
            }
            scroll.last_input = time;
        } else {
            scroll.held = None;
        }

        if scroll.glide(time, dt, ui.style().animation_time > 0.0) {
            ui.ctx().request_repaint();
        }
        scroll.offset = scroll.position.floor() as usize;
        let pixels = ui.pixels_per_point();
        let shift =
            (scroll.position.fract() * cell * pixels).round() / pixels;
        self.backend.glide_to(scroll.offset, shift);

        let background =
            self.theme.get_color(Color::Named(NamedColor::Background));
        let text = self.theme.get_color(Color::Named(NamedColor::Foreground));
        let shade = |part| TerminalTheme::mix(background, text, part);
        let painter = ui.painter_at(bar);
        if let Some(paint) = self.scroll_painter {
            let handle = (history > 0).then(|| scroll_handle(track, rows, history, scroll.position));
            paint(ui, bar, handle, scroll.held.is_some());
        } else {
            painter.rect_filled(bar, CornerRadius::ZERO, shade(0.05));
        }
        if history > 0 && self.scroll_painter.is_none() {
            let handle = scroll_handle(track, rows, history, scroll.position);
            let part = if scroll.held.is_some() {
                0.55
            } else if response.hovered() {
                0.42
            } else {
                0.28
            };
            painter.rect_filled(handle, CornerRadius::same(4), shade(part));
        }

        if scroll.target < 0.5 || history == 0 {
            scroll.end_seen = lines;
        } else {
            let new = lines.saturating_sub(scroll.end_seen);
            let label = match new {
                0 => "↓ To the end".to_owned(),
                1 => "↓ 1 new line".to_owned(),
                _ => format!("↓ {new} new lines"),
            };
            let size = Vec2::new(150.0, 26.0);
            let corner = Pos2::new(bar.left() - 10.0, bar.bottom() - 10.0);
            let area = Rect::from_min_max(corner - size, corner);
            if layout.rect.contains_rect(area) {
                let button = egui::Button::new(
                    egui::RichText::new(label).color(text),
                )
                .fill(shade(0.18))
                .stroke(Stroke::new(1.0, shade(0.35)))
                .min_size(size);
                let mut place =
                    ui.new_child(egui::UiBuilder::new().max_rect(area));
                let button = place.add(button);
                // The program gives the button its name.
                let pass = ui.ctx().cumulative_pass_nr();
                ui.data_mut(|data| {
                    data.insert_temp(
                        layout.id.with("to the end"),
                        (pass, button.id),
                    )
                });
                if button.clicked() {
                    scroll.target = 0.0;
                }
            }
        }

        self
    }

    fn show(
        self,
        state: &mut TerminalViewState,
        layout: &Response,
        painter: &Painter,
    ) {
        let generation = self.backend.snapshot_generation();
        let content = self.backend.last_content();
        let shift = content.shift;
        let command_colors: std::collections::HashMap<_, _> = self
            .command_colors
            .as_ref()
            .filter(|(expected, _, _)| {
                self.remote_input
                    && layout.has_focus()
                    && !content.terminal_mode.contains(TermMode::ALT_SCREEN)
                    && content.selectable_range.is_none()
                    && *expected == generation
                    && self.ghost_allowed.is_none_or(|allowed| allowed())
            })
            .and_then(|(_, text, colors)| {
                echoed_input(&content.grid, text).map(|points| {
                    points
                        .into_iter()
                        .map(|p| (p.line.0, p.column.0))
                        .zip(colors.iter().copied())
                        .collect()
                })
            })
            .unwrap_or_default();
        let line_colors = self
            .line_colors
            .filter(|_| !content.terminal_mode.contains(TermMode::ALT_SCREEN))
            .map(|find| colored_cells(&content.grid, find, shift > 0.0))
            .unwrap_or_default();
        // Letters may reach over the side of the text, not over its end.
        let mut clip = painter.clip_rect().intersect(layout.interact_rect);
        clip.min.y = clip.min.y.max(layout.rect.min.y);
        let painter = &painter.with_clip_rect(clip);
        let pixels_per_point = layout.ctx.pixels_per_point();
        let layout_min = layout.rect.min + Vec2::new(0.0, shift);
        let layout_max = layout.rect.max;
        let cell_height = content.terminal_size.cell_height;
        let cell_width = content.terminal_size.cell_width;
        let space_above = self.font.space_above(&layout.ctx, cell_height);



        let default_bg =
            self.theme.get_color(Color::Named(NamedColor::Background));
        let global_bg = self.theme.background();


        let cursor_style = content.cursor_style;
        let time = layout.ctx.input(|i| i.time);
        let cursor_on = cursor_visible(cursor_style, time);
        if cursor_style.blinking {
            let half = CURSOR_BLINK_PERIOD / 2.0;
            let wait = half - time.rem_euclid(half);
            layout.ctx.request_repaint_after(
                std::time::Duration::from_secs_f64(wait),
            );
        }

        let mut shapes = Vec::new();
        let selection = self.theme.selection();
        // Neighbours mostly have the same colours.
        let mut last_readable = None;
        let mut readable = |fg: Color32, bg: Color32, contrast: f32| {
            let key = (fg, bg, contrast);
            match last_readable {
                Some((known, color)) if known == key => color,
                _ => {
                    let color = TerminalTheme::readable(fg, bg, contrast);
                    last_readable = Some((key, color));
                    color
                },
            }
        };

        for indexed in shown_cells(&content.grid, shift > 0.0) {
            let flags = indexed.cell.flags;
            let is_wide_char_spacer =
                flags.contains(cell::Flags::WIDE_CHAR_SPACER);
            if is_wide_char_spacer {
                continue;
            }

            let is_wide_char = flags.contains(cell::Flags::WIDE_CHAR);
            let is_inverse = flags.contains(cell::Flags::INVERSE);
            let is_dim =
                flags.intersects(cell::Flags::DIM | cell::Flags::DIM_BOLD);
            let is_selected = content
                .selectable_range
                .is_some_and(|r| r.contains(indexed.point));



            let is_search_current = content
                .search_current
                .is_some_and(|hit| is_search_hit(hit, indexed.point));
            let is_hovered_hyperling =
                content.hovered_hyperlink.as_ref().is_some_and(|r| {
                    r.contains(&indexed.point)
                        && r.contains(&state.current_mouse_position_on_grid)
                });

            let x = layout_min.x + (cell_width * indexed.point.column.0 as f32);
            let line_num =
                indexed.point.line.0 + content.grid.display_offset() as i32;
            let y = layout_min.y + (cell_height * line_num as f32);

            let own_color = command_colors
                .get(&(indexed.point.line.0, indexed.point.column.0))
                .copied()
                .or_else(|| {
                    (indexed.fg == Color::Named(NamedColor::Foreground))
                        .then(|| {
                            line_colors
                                .get(&(
                                    indexed.point.line.0,
                                    indexed.point.column.0,
                                ))
                                .copied()
                        })
                        .flatten()
                });
            let mut fg = own_color
                .unwrap_or_else(|| self.theme.get_color(indexed.fg));
            let is_block = crate::boxes::is_block(indexed.c);
            let mut bg = if is_inverse || is_block {
                self.theme.get_color(indexed.bg)
            } else {
                self.theme.field(indexed.bg)
            };
            let colored_field = bg != default_bg;
            if bg == default_bg {


                bg = global_bg;
            }
            let cell_width = if is_wide_char {
                cell_width * 2.0
            } else {
                cell_width
            };

            let solid = |bg: Color32| if bg == global_bg { default_bg } else { bg };
            if is_dim {
                fg = TerminalTheme::mix(fg, solid(bg), 0.35);
            }

            if is_inverse || is_search_current {
                std::mem::swap(&mut fg, &mut bg);
                fg = solid(fg);
            }
            if is_selected && !is_search_current {
                bg = selection;
            }
            // Pictures made of blocks keep their colours.
            if !is_block
                && (own_color.is_none() || is_selected)
            {
                let contrast = if is_dim || colored_field {
                    READABLE_LOW
                } else {
                    READABLE
                };
                fg = readable(fg, solid(bg), contrast);
            }

            if global_bg != bg {
                shapes.push(Shape::Rect(RectShape::filled(
                    Rect::from_min_size(
                        Pos2::new(x, y),
                        Vec2::new(cell_width, cell_height),
                    ),
                    CornerRadius::ZERO,
                    bg,
                )));
            }


            let thin = (cell_height * 0.06 * pixels_per_point).round().max(1.0)
                / pixels_per_point;
            let mut line = |at: f32| {
                shapes.push(Shape::rect_filled(
                    Rect::from_min_size(
                        Pos2::new(x, y + at),
                        Vec2::new(cell_width, thin),
                    ),
                    CornerRadius::ZERO,
                    fg,
                ))
            };
            if flags.intersects(cell::Flags::ALL_UNDERLINES) {
                line(cell_height - space_above - thin * 2.0);
            }
            if flags.contains(cell::Flags::STRIKEOUT) {
                line(cell_height / 2.0);
            }

            if is_hovered_hyperling {
                let underline_height = y + cell_height;
                shapes.push(Shape::LineSegment {
                    points: [
                        Pos2::new(x, underline_height),
                        Pos2::new(x + cell_width, underline_height),
                    ],
                    stroke: Stroke::new(cell_height * 0.15, fg),
                });
            }


            let is_cursor_cell =
                cursor_on && content.grid.cursor.point == indexed.point;
            if is_cursor_cell {
                let cursor_color = self.theme.get_color(content.cursor.fg);
                shapes.extend(cursor_shape(
                    cursor_style,
                    Rect::from_min_size(
                        Pos2::new(x, y),
                        Vec2::new(cell_width, cell_height),
                    ),
                    cursor_color,
                ));
            }


            if indexed.c != ' ' && indexed.c != '\t' {
                if is_cursor_cell
                    && cursor_style.shape == CursorShape::Block
                {
                    fg = readable(
                        default_bg,
                        self.theme.get_color(content.cursor.fg),
                        READABLE,
                    );
                }
                let area = Rect::from_min_size(
                    Pos2::new(x, y),
                    Vec2::new(cell_width, cell_height),
                );
                if crate::boxes::draw(
                    indexed.c,
                    area,
                    fg,
                    pixels_per_point,
                    &mut shapes,
                ) {
                    continue;
                }

                shapes.push(painter.fonts_mut(|c| {
                    Shape::text(
                        c,
                        Pos2 {
                            x: x + (cell_width / 2.0),
                            y: y + space_above,
                        },
                        Align2::CENTER_TOP,
                        indexed.c,
                        self.font.font_type(),
                        fg,
                    )
                }));
            }
        }



        let top = -(content.grid.display_offset() as i32);
        let bottom = top + content.grid.screen_lines() as i32 - 1;
        let last_column = content.grid.columns().saturating_sub(1);
        let outline = Stroke::new(2.0, self.theme.search_outline());
        for &(start, end) in content
            .search_highlights
            .iter()
            .chain(content.search_current.iter())
            .filter(|_| content.grid.columns() > 0)
        {
            if end.line.0 < top || start.line.0 > bottom {
                continue;
            }
            for line in start.line.0.max(top)..=end.line.0.min(bottom) {
                let first = if line == start.line.0 {
                    start.column.0
                } else {
                    0
                };
                let last = if line == end.line.0 {
                    end.column.0.min(last_column)
                } else {
                    last_column
                };
                let y = layout_min.y + cell_height * (line - top) as f32;
                let rect = Rect::from_min_max(
                    Pos2::new(layout_min.x + cell_width * first as f32, y),
                    Pos2::new(
                        layout_min.x + cell_width * (last + 1) as f32,
                        y + cell_height,
                    ),
                );
                shapes.push(Shape::Rect(RectShape::stroke(
                    rect,
                    CornerRadius::ZERO,
                    outline,
                    StrokeKind::Inside,
                )));
            }
        }

        painter.extend(shapes);
        if self.remote_input
            && layout.has_focus()
            && content.grid.display_offset() == 0
            && !content.terminal_mode.contains(TermMode::ALT_SCREEN)
        {
            if let Some((expected, text)) = &self.ghost_text {
                if *expected == generation
                    && self.ghost_allowed.is_none_or(|allowed| allowed())
                {
                    let point = content.grid.cursor.point;
                    let at = Pos2::new(
                        layout_min.x + point.column.0 as f32 * cell_width,
                        layout_min.y + point.line.0 as f32 * cell_height,
                    );
                    let clip = Rect::from_min_max(
                        at,
                        Pos2::new(
                            layout_max.x,
                            (at.y + cell_height).min(layout_max.y),
                        ),
                    );
                    painter.with_clip_rect(clip).text(
                        at + Vec2::new(0.0, space_above),
                        Align2::LEFT_TOP,
                        text,
                        self.font.font_type(),
                        Color32::from_gray(130),
                    );
                }
            }
        }
    }
}




/// Finds what to colour in a line.
pub type LineColors<'a> =
    dyn Fn(&str) -> Vec<(std::ops::Range<usize>, Color32)> + 'a;

/// The cells on the screen, and those of the line above it when it is partly seen.
fn shown_cells(
    grid: &alacritty_terminal::Grid<cell::Cell>,
    line_above: bool,
) -> impl Iterator<Item = alacritty_terminal::grid::Indexed<&cell::Cell>> {
    use alacritty_terminal::index::{Column, Line};
    let top = -(grid.display_offset() as i32);
    let above = line_above && top > grid.topmost_line().0;
    (top - i32::from(above)..top + grid.screen_lines() as i32).flat_map(
        move |line| {
            (0..grid.columns()).map(move |column| {
                let point = TerminalGridPoint::new(Line(line), Column(column));
                alacritty_terminal::grid::Indexed { point, cell: &grid[point] }
            })
        },
    )
}

fn colored_cells(
    grid: &alacritty_terminal::Grid<cell::Cell>,
    find: &LineColors,
    line_above: bool,
) -> std::collections::HashMap<(i32, usize), Color32> {
    let mut out = std::collections::HashMap::new();
    let mut line = String::new();
    // Where each cell starts in `line`.
    let mut cells: Vec<(usize, usize)> = Vec::new();
    let mut row = None;
    let mut finish =
        |row: Option<i32>, line: &mut String, cells: &mut Vec<(usize, usize)>| {
            if let Some(row) = row {
                for (range, color) in find(line.trim_end()) {
                    for (at, column) in cells.iter() {
                        if range.contains(at) {
                            out.insert((row, *column), color);
                        }
                    }
                }
            }
            line.clear();
            cells.clear();
        };
    for indexed in shown_cells(grid, line_above) {
        if row != Some(indexed.point.line.0) {
            finish(row, &mut line, &mut cells);
            row = Some(indexed.point.line.0);
        }
        if indexed.cell.flags.contains(cell::Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        cells.push((line.len(), indexed.point.column.0));
        line.push(indexed.c);
    }
    finish(row, &mut line, &mut cells);
    drop(finish);
    out
}

pub fn echoed_input(
    grid: &alacritty_terminal::grid::Grid<cell::Cell>,
    text: &str,
) -> Option<Vec<TerminalGridPoint>> {
    use alacritty_terminal::index::{Column, Line};
    if text.is_empty() || text.len() > 4096 || grid.display_offset() != 0 {
        return None;
    }
    let mut point = grid.cursor.point;
    if grid.cursor.input_needs_wrap {
        point.column.0 += 1;
    }
    let mut points = Vec::new();
    for c in text.chars().rev() {
        loop {
            if point.column.0 == 0 {
                if point.line.0 <= grid.topmost_line().0 {
                    return None;
                }
                point.line = Line(point.line.0 - 1);
                point.column = Column(grid.columns());
                if !grid[point.line][Column(grid.columns() - 1)]
                    .flags
                    .contains(cell::Flags::WRAPLINE)
                {
                    return None;
                }
            }
            point.column.0 -= 1;
            let cell = &grid[point];
            if cell.flags.intersects(
                cell::Flags::WIDE_CHAR_SPACER
                    | cell::Flags::LEADING_WIDE_CHAR_SPACER,
            ) {
                continue;
            }
            if cell.c != c || cell.zerowidth().is_some_and(|z| !z.is_empty()) {
                return None;
            }
            break;
        }
        points.push(point);
    }
    points.reverse();
    Some(points)
}




fn is_search_hit(
    (start, end): (TerminalGridPoint, TerminalGridPoint),
    point: TerminalGridPoint,
) -> bool {
    start <= point && point <= end
}

fn process_keyboard_event(
    event: egui::Event,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    modifiers: Modifiers,
) -> InputAction {
    match event {
        egui::Event::Text(text) => {
            process_text_event(&text, modifiers, backend, bindings_layout)
        },
        egui::Event::Paste(text) => InputAction::BackendCall(
            #[cfg(not(any(target_os = "ios", target_os = "macos")))]
            // Ctrl+Shift+V or Shift+Insert; a plain Ctrl+V belongs to the shell.
            if modifiers.shift {
                BackendCommand::Write(backend.paste_bytes(&text))
            } else {

                BackendCommand::Write([0x16].to_vec())
            },
            #[cfg(any(target_os = "ios", target_os = "macos"))]
            {
                BackendCommand::Write(backend.paste_bytes(&text))
            },
        ),
        egui::Event::Copy => {
            #[cfg(not(any(target_os = "ios", target_os = "macos")))]
            if modifiers.contains(Modifiers::COMMAND | Modifiers::SHIFT) {
                let content = backend.selectable_content();
                InputAction::WriteToClipboard(content)
            } else {

                InputAction::BackendCall(BackendCommand::Write([0x3].to_vec()))
            }
            #[cfg(any(target_os = "ios", target_os = "macos"))]
            {
                let content = backend.selectable_content();
                InputAction::WriteToClipboard(content)
            }
        },
        // The windowing layer reports Ctrl+X as `Cut`; a terminal has nothing to cut.
        egui::Event::Cut => {
            InputAction::BackendCall(BackendCommand::Write([0x18].to_vec()))
        },
        egui::Event::Key {
            key,
            pressed,
            modifiers,
            ..
        } => process_keyboard_key(
            backend,
            bindings_layout,
            key,
            modifiers,
            pressed,
        ),
        _ => InputAction::Ignore,
    }
}

fn process_text_event(
    text: &str,
    modifiers: Modifiers,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
) -> InputAction {
    if let Some(key) = Key::from_name(text) {
        if bindings_layout.get_action(
            InputKind::KeyCode(key),
            modifiers,
            backend.last_content().terminal_mode,
        ) == BindingAction::Ignore
        {
            InputAction::BackendCall(BackendCommand::Write(
                text.as_bytes().to_vec(),
            ))
        } else {
            InputAction::Ignore
        }
    } else {
        InputAction::BackendCall(BackendCommand::Write(
            text.as_bytes().to_vec(),
        ))
    }
}

fn process_keyboard_key(
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    key: Key,
    modifiers: Modifiers,
    pressed: bool,
) -> InputAction {
    if !pressed {
        return InputAction::Ignore;
    }

    let terminal_mode = backend.last_content().terminal_mode;
    let binding_action = bindings_layout.get_action(
        InputKind::KeyCode(key),
        modifiers,
        terminal_mode,
    );

    match binding_action {
        BindingAction::Char(c) => {
            let mut buf = [0, 0, 0, 0];
            let str = c.encode_utf8(&mut buf);
            InputAction::BackendCall(BackendCommand::Write(
                str.as_bytes().to_vec(),
            ))
        },
        BindingAction::Esc(seq) => InputAction::BackendCall(
            BackendCommand::Write(seq.as_bytes().to_vec()),
        ),
        // On Windows Ctrl+Shift+C arrives as a key press, not as `Event::Copy`.
        BindingAction::Copy => {
            let content = backend.selectable_content();
            if content.is_empty() {
                InputAction::Ignore
            } else {
                InputAction::WriteToClipboard(content)
            }
        },
        _ => InputAction::Ignore,
    }
}

fn process_button_click(
    state: &mut TerminalViewState,
    layout: &Response,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    button: PointerButton,
    position: Pos2,
    modifiers: &Modifiers,
    pressed: bool,
    remote_input: bool,
) -> InputAction {
    match button {
        PointerButton::Primary => process_left_button(
            state,
            layout,
            backend,
            bindings_layout,
            position,
            modifiers,
            pressed,
            remote_input,
        ),
        _ => InputAction::Ignore,
    }
}

fn process_left_button(
    state: &mut TerminalViewState,
    layout: &Response,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    position: Pos2,
    modifiers: &Modifiers,
    pressed: bool,
    remote_input: bool,
) -> InputAction {
    let terminal_mode = backend.last_content().terminal_mode;

    if remote_input && terminal_mode.intersects(TermMode::MOUSE_MODE) {
        InputAction::BackendCall(BackendCommand::MouseReport(
            MouseButton::LeftButton,
            *modifiers,
            state.current_mouse_position_on_grid,
            pressed,
        ))
    } else if pressed {
        process_left_button_pressed(state, layout, position)
    } else {
        process_left_button_released(
            state,
            layout,
            backend,
            bindings_layout,
            position,
            modifiers,
        )
    }
}

fn process_left_button_pressed(
    state: &mut TerminalViewState,
    layout: &Response,
    position: Pos2,
) -> InputAction {
    state.is_dragged = true;
    state.drag_position = position;
    InputAction::BackendCall(build_start_select_command(layout, position))
}

fn process_left_button_released(
    state: &mut TerminalViewState,
    layout: &Response,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    position: Pos2,
    modifiers: &Modifiers,
) -> InputAction {
    state.is_dragged = false;
    if layout.double_clicked() || layout.triple_clicked() {
        InputAction::BackendCall(build_start_select_command(layout, position))
    } else {
        let terminal_content = backend.last_content();
        let binding_action = bindings_layout.get_action(
            InputKind::Mouse(PointerButton::Primary),
            *modifiers,
            terminal_content.terminal_mode,
        );

        if binding_action == BindingAction::LinkOpen {
            InputAction::BackendCall(BackendCommand::ProcessLink(
                LinkAction::Open,
                state.current_mouse_position_on_grid,
            ))
        } else {
            InputAction::Ignore
        }
    }
}

fn build_start_select_command(
    layout: &Response,
    cursor_position: Pos2,
) -> BackendCommand {
    let selection_type = if layout.double_clicked() {
        SelectionType::Semantic
    } else if layout.triple_clicked() {
        SelectionType::Lines
    } else {
        SelectionType::Simple
    };

    BackendCommand::SelectStart(
        selection_type,
        cursor_position.x - layout.rect.min.x,
        cursor_position.y - layout.rect.min.y,
    )
}

fn process_mouse_move(
    state: &mut TerminalViewState,
    layout: &Response,
    backend: &TerminalBackend,
    position: Pos2,
    modifiers: &Modifiers,
    remote_input: bool,
) -> Vec<InputAction> {
    let terminal_content = backend.last_content();
    let cursor_x = position.x - layout.rect.min.x;
    let cursor_y = position.y - layout.rect.min.y;
    state.current_mouse_position_on_grid = TerminalBackend::selection_point(
        cursor_x,
        cursor_y,
        &terminal_content.terminal_size,
        terminal_content.grid.display_offset(),
    );

    let mut actions = vec![];

    if state.is_dragged {
        let terminal_mode = terminal_content.terminal_mode;
        let cmd = if remote_input
            && terminal_mode.contains(TermMode::MOUSE_MOTION)
            && modifiers.is_none()
        {
            InputAction::BackendCall(BackendCommand::MouseReport(
                MouseButton::LeftMove,
                *modifiers,
                state.current_mouse_position_on_grid,
                true,
            ))
        } else {
            InputAction::BackendCall(BackendCommand::SelectUpdate(
                cursor_x, cursor_y,
            ))
        };

        actions.push(cmd);
    }


    if modifiers.command_only() {
        actions.push(InputAction::BackendCall(BackendCommand::ProcessLink(
            LinkAction::Hover,
            state.current_mouse_position_on_grid,
        )));
    }

    actions
}

#[cfg(test)]
mod tests {
    use super::TerminalView;
    use crate::backend::{BackendCommand, RemoteIo, TerminalBackend};
    use crate::theme::TerminalTheme;
    use alacritty_terminal::index::{Column, Line, Point};
    use alacritty_terminal::vte::ansi::{Color, NamedColor};
    use egui::epaint::{RectShape, Shape};
    use egui::{Color32, Pos2, Rect};
    use std::sync::Arc;

    struct Sink;
    impl RemoteIo for Sink {
        fn write(&self, _: Vec<u8>) {}
        fn resize(&self, _: u16, _: u16) {}
    }

    fn rects(shapes: &[egui::epaint::ClippedShape]) -> Vec<RectShape> {
        shapes
            .iter()
            .filter_map(|c| match &c.shape {
                Shape::Rect(r) => Some(r.clone()),
                _ => None,
            })
            .collect()
    }




    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::empty();
        fonts.font_data.insert(
            "mono".into(),
            Arc::new(egui::FontData::from_static(include_bytes!(
                "../../photocraft/fonts/JetBrainsMono-Regular.ttf"
            ))),
        );
        for family in
            [egui::FontFamily::Monospace, egui::FontFamily::Proportional]
        {
            fonts.families.insert(family, vec!["mono".into()]);
        }
        ctx.set_fonts(fonts);
        ctx
    }

    #[test]
    fn terminal_navigation_keys_keep_focus_and_reach_remote() {
        #[derive(Default)]
        struct RecordingIo(std::sync::Mutex<Vec<u8>>);
        impl RemoteIo for RecordingIo {
            fn write(&self, bytes: Vec<u8>) {
                self.0.lock().unwrap().extend(bytes);
            }
            fn resize(&self, _: u16, _: u16) {}
        }

        for app_cursor in [false, true] {
            let ctx = context();
            let io = Arc::new(RecordingIo::default());
            let (tx, _rx) = std::sync::mpsc::channel();
            let (mut backend, feed) =
                TerminalBackend::new_remote(42, ctx.clone(), tx, io.clone())
                    .unwrap();
            if app_cursor {
                feed.feed(b"\x1b[?1h");
            }
            let mut terminal_id = None;
            let mut render = |events: Vec<egui::Event>| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO, egui::vec2(640.0, 480.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    let _ = ui.button("GUI above terminal");
                    let focused = ctx.memory(|m| m.focused());
                    let owns_focus = focused.is_none() || focused == terminal_id;
                    let view = TerminalView::new(ui, &mut backend)
                        .set_focus(owns_focus)
                        .set_size(egui::vec2(600.0, 240.0));
                    let response = ui.add(view);
                    terminal_id = Some(response.id);
                    let _ = ui.button("GUI below terminal");
                });
                output.textures_delta.clear();
                assert_eq!(ctx.memory(|m| m.focused()), terminal_id);
            };
            render(vec![]);
            render(vec![]);

            for (key, normal, application) in [
                (egui::Key::ArrowDown, "\x1b[B", "\x1bOB"),
                (egui::Key::ArrowUp, "\x1b[A", "\x1bOA"),
                (egui::Key::ArrowLeft, "\x1b[D", "\x1bOD"),
                (egui::Key::ArrowRight, "\x1b[C", "\x1bOC"),
                (egui::Key::Tab, "\t", "\t"),
                (egui::Key::Escape, "\x1b", "\x1b"),
            ] {
                for repeat in [false, true, true] {
                    render(vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat,
                        modifiers: egui::Modifiers::NONE,
                    }]);
                    render(vec![]);
                    let expected = if app_cursor { application } else { normal };
                    assert_eq!(*io.0.lock().unwrap(), expected.as_bytes(), "{key:?}");
                    io.0.lock().unwrap().clear();
                }
            }
        }
    }


    fn frame(
        ctx: &egui::Context,
        backend: &mut TerminalBackend,
    ) -> Vec<egui::epaint::ClippedShape> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(640.0, 240.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let view = TerminalView::new(ui, backend).set_focus(false);
            ui.add(view);
        });

        output.textures_delta.clear();
        output.shapes
    }

    #[test]
    fn the_wheel_glides_and_the_wide_bar_goes_anywhere_in_the_history() {
        use alacritty_terminal::grid::Dimensions;
        use egui::{pos2, Event, PointerButton};
        let ctx = context();
        let (tx, _rx) = std::sync::mpsc::channel();
        let (mut backend, feed) =
            TerminalBackend::new_remote(9, ctx.clone(), tx, Arc::new(Sink))
                .unwrap();
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(640.0, 480.0));
        let mut time = 0.0;
        // Where the terminal is, in lines above the end.
        let mut step = |backend: &mut TerminalBackend, events: Vec<Event>| {
            time += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let size = ui.available_size();
                let view = TerminalView::new(ui, backend)
                    .set_focus(true)
                    .set_size(size);
                ui.add(view);
            });
            output.textures_delta.clear();
            let c = backend.last_content();
            c.grid.display_offset() as f32
                + c.shift / c.terminal_size.cell_height
        };
        step(&mut backend, vec![]);
        for i in 0..500 {
            feed.feed(format!("line {i}\r\n").as_bytes());
        }
        let text = pos2(200.0, 200.0);
        step(&mut backend, vec![Event::PointerMoved(text)]);
        step(&mut backend, vec![]);
        let wheel = |y: f32| Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        let first = step(&mut backend, vec![wheel(1.0)]);
        assert!(first > 0.0 && first < 3.0, "it starts to glide: {first}");
        let mut last = first;
        for _ in 0..40 {
            let now = step(&mut backend, vec![]);
            assert!(now >= last, "{last} -> {now}");
            last = now;
        }
        assert_eq!(last, 3.0);

        // A finger on a touchpad stops anywhere, the text on a whole line.
        step(&mut backend, vec![wheel(0.15)]);
        for _ in 0..40 {
            last = step(&mut backend, vec![]);
        }
        assert_eq!(last, 3.0);

        // New output leaves the text where it is.
        feed.feed(b"more\r\nand more\r\n");
        assert_eq!(step(&mut backend, vec![]), 5.0);

        let page = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        };
        let rows = backend.last_content().grid.screen_lines() as f32;
        step(&mut backend, vec![page(egui::Key::PageUp)]);
        for _ in 0..40 {
            last = step(&mut backend, vec![]);
        }
        assert_eq!(last, 5.0 + rows - 1.0);

        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let history = backend.last_content().grid.history_size() as f32;
        let bar = |y| pos2(screen.right() - super::SCROLL_BAR_WIDTH + 1.0, y);
        step(&mut backend, vec![Event::PointerMoved(bar(240.0))]);
        step(&mut backend, vec![button(bar(240.0), true)]);
        let middle = step(&mut backend, vec![]);
        assert!((middle / history - 0.5).abs() < 0.05, "{middle} of {history}");
        step(&mut backend, vec![Event::PointerMoved(pos2(300.0, -50.0))]);
        assert_eq!(step(&mut backend, vec![]), history);
        step(&mut backend, vec![Event::PointerMoved(bar(479.0))]);
        assert_eq!(step(&mut backend, vec![]), 0.0);
        step(&mut backend, vec![button(bar(479.0), false)]);
        assert!(backend.last_content().selectable_range.is_none());

        // Selecting goes on above the window.
        step(&mut backend, vec![Event::PointerMoved(text)]);
        step(&mut backend, vec![button(text, true)]);
        for _ in 0..60 {
            last = step(&mut backend, vec![Event::PointerMoved(pos2(200.0, -30.0))]);
        }
        step(&mut backend, vec![button(pos2(200.0, -30.0), false)]);
        assert!(last > 5.0, "{last}");
        let lines = backend.selectable_content().lines().count();
        assert!(lines > 10 + last as usize, "{lines} lines, {last}");
    }

    #[test]
    fn pale_colours_become_readable_and_good_ones_stay() {
        let theme = TerminalTheme::default();
        let get = |c| theme.get_color(Color::Named(c));
        let bg = get(NamedColor::Background);
        let ratio = TerminalTheme::contrast_ratio;
        for c in [NamedColor::Red, NamedColor::BrightBlack, NamedColor::Blue] {
            let shown = TerminalTheme::readable(get(c), bg, 4.5);
            assert!(ratio(shown, bg) >= 4.5, "{c:?}");
        }
        let fg = get(NamedColor::Foreground);
        assert_eq!(TerminalTheme::readable(fg, bg, 4.5), fg);
        assert_eq!(TerminalTheme::readable(bg, bg, 4.5), bg, "hidden text");
        assert!(ratio(fg, theme.selection()) >= 4.5);
        let panel = theme.field(Color::Named(NamedColor::Blue));
        for c in [NamedColor::White, NamedColor::BrightYellow, NamedColor::Black] {
            let shown = TerminalTheme::readable(get(c), panel, 3.0);
            assert_eq!(shown, get(c), "{c:?} keeps its colour in a panel");
        }
    }

    #[test]
    fn search_hits_are_drawn_current_inverted_others_outlined_and_selection_kept(
    ) {
        let ctx = context();
        let (tx, _rx) = std::sync::mpsc::channel();
        let (mut backend, feed) =
            TerminalBackend::new_remote(7, ctx.clone(), tx, Arc::new(Sink))
                .unwrap();
        frame(&ctx, &mut backend);
        feed.feed(b"abc def ghi");
        frame(&ctx, &mut backend);
        let p = |c| Point::new(Line(0), Column(c));

        let (cw, ch) = {
            let s = backend.last_content().terminal_size;
            (s.cell_width, s.cell_height)
        };
        backend.process_command(BackendCommand::SelectStart(
            crate::backend::SelectionType::Simple,
            8.0 * cw + 1.0,
            ch / 2.0,
        ));
        backend.process_command(BackendCommand::SelectUpdate(
            10.0 * cw + cw - 1.0,
            ch / 2.0,
        ));
        backend.process_command(BackendCommand::SetSearchHighlights {
            hits: vec![(p(4), p(6))],
            current: Some((p(0), p(2))),
        });
        let shapes = frame(&ctx, &mut backend);
        let content = backend.last_content();
        assert!(
            content.selectable_range.is_some(),
            "the selection survived the search"
        );
        assert_eq!(content.search_current, Some((p(0), p(2))));

        let theme = TerminalTheme::default();
        let fg = theme.get_color(Color::Named(NamedColor::Foreground));
        let bg = theme.get_color(Color::Named(NamedColor::Background));
        let all = rects(&shapes);
        let origin = all
            .iter()
            .find(|r| r.fill == bg)
            .expect("the view's background")
            .rect
            .min
            + super::TEXT_MARGIN;
        let cell = |col: usize| {
            Rect::from_min_size(
                origin + egui::vec2(cw * col as f32, 0.0),
                egui::vec2(cw, ch),
            )
        };
        let filled_at = |col: usize| -> Vec<Color32> {
            all.iter()
                .filter(|r| {
                    r.fill != Color32::TRANSPARENT
                        && r.rect.min == cell(col).min
                })
                .map(|r| r.fill)
                .collect()
        };
        let outlined = |col: usize| {
            all.iter().any(|r| {
                r.stroke.width == 2.0
                    && r.stroke.color == theme.search_outline()
                    && r.rect.contains_rect(cell(col).shrink(0.5))
            })
        };

        assert_eq!(filled_at(1), [fg], "current hit cell inverted");
        assert!(outlined(1));

        assert!(
            filled_at(5).is_empty(),
            "other hits keep their colours: {:?}",
            filled_at(5)
        );
        assert!(outlined(5));

        assert_eq!(filled_at(9), [theme.selection()], "selected cell");
        assert!(!outlined(9));

        assert!(filled_at(3).is_empty());
        assert!(!outlined(3));
        assert!(!outlined(12));
    }

    #[test]
    fn search_hits_are_not_drawn_on_a_grid_that_changed_since_they_were_found()
    {
        let ctx = context();
        let (tx, _rx) = std::sync::mpsc::channel();
        let (mut backend, feed) =
            TerminalBackend::new_remote(8, ctx.clone(), tx, Arc::new(Sink))
                .unwrap();
        feed.feed(b"needle");
        frame(&ctx, &mut backend);
        let hit = (
            Point::new(Line(0), Column(0)),
            Point::new(Line(0), Column(5)),
        );
        backend.process_command(BackendCommand::SetSearchHighlights {
            hits: vec![hit],
            current: Some(hit),
        });
        let found_in = backend.snapshot_generation();
        frame(&ctx, &mut backend);
        assert_eq!(
            backend.last_content().search_highlights,
            [hit],
            "same grid: kept"
        );
        assert_eq!(backend.snapshot_generation(), found_in);

        backend.process_command(BackendCommand::Scroll(1));
        frame(&ctx, &mut backend);
        assert_eq!(backend.last_content().search_current, Some(hit));

        feed.feed(b"\r\nmore\r\n");
        frame(&ctx, &mut backend);
        assert_ne!(backend.snapshot_generation(), found_in);
        assert!(backend.last_content().search_highlights.is_empty());
        assert_eq!(backend.last_content().search_current, None);
    }

    #[test]
    fn search_outline_contrast_arithmetic_on_the_default_palette() {
        let theme = TerminalTheme::default();
        let bg = theme.get_color(Color::Named(NamedColor::Background));
        let ratio = TerminalTheme::contrast_ratio(theme.search_outline(), bg);
        assert!(ratio >= 3.0, "{ratio}");
        let white_on_black =
            TerminalTheme::contrast_ratio(Color32::BLACK, Color32::WHITE);
        assert!((white_on_black - 21.0).abs() < 1e-3, "{white_on_black}");
        assert_eq!(TerminalTheme::contrast_ratio(bg, bg), 1.0);
    }
}
