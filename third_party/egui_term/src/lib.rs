mod backend;
mod bindings;
mod boxes;
mod font;
mod theme;
mod types;
mod view;

pub use backend::settings::BackendSettings;
pub use backend::{
    openable, paste_bytes, BackendCommand, MarkPos, PtyEvent, RemoteFeed,
    RemoteIo, SearchLine, TerminalBackend, TerminalMode,
};

pub use bindings::{
    Binding, BindingAction, BindingsLayout, InputKind, KeyboardBinding,
};
pub use font::{FontSettings, TerminalFont};
pub use theme::{ColorPalette, TerminalTheme};
pub use view::{
    LineColors,
    cursor_shape, cursor_visible, echoed_input, TerminalView,
    CURSOR_BLINK_PERIOD, SCROLL_BAR_WIDTH, TEXT_MARGIN,
};

pub use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle};
