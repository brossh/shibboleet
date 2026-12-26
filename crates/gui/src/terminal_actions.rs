




use crate::i18n::tr;
use crate::icons;
use crate::settings::FONT_SIZE_RANGE;


macro_rules! actions {
    ($($name:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum TerminalAction { $($name),+ }
        impl TerminalAction {
            pub const ALL: &'static [Self] = &[$(Self::$name),+];
        }
    };
}
actions!(
    Copy,
    FontSmaller,
    FontLarger,
    CloseChannel,
    Search,
    Palette,
    Settings,
    TerminalSettings,
    NetworkScanner,
    PreviousPrompt,
    NextPrompt,
    CopyLastOutput,
    HintOpen,
    HintCopy,
    Paste,
    SelectAll,
    ClearScrollback,
    PrepareCommands,
    PrepareArguments,
    FilesHere,
    FindEverywhere,
    QuietOutput,
    WayBack
);

impl TerminalAction {
    
    pub const TOOLBAR: [Self; 5] = [
        Self::Search,
        Self::Copy,
        Self::FontSmaller,
        Self::FontLarger,
        Self::CloseChannel,
    ];

    pub fn catalogue() -> impl Iterator<Item = Self> {
        Self::TOOLBAR.into_iter().chain(
            Self::ALL
                .iter()
                .copied()
                .filter(|a| !Self::TOOLBAR.contains(a)),
        )
    }

    pub fn keys(self) -> &'static str {
        match self {
            Self::Copy => "Ctrl+Shift+C",
            Self::Paste => "Ctrl+Shift+V",
            _ => "",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Copy => icons::COPY,
            Self::FontSmaller => icons::MINUS,
            Self::FontLarger => icons::PLUS,
            Self::CloseChannel => icons::XMARK,
            Self::Search => icons::MAGNIFYING_GLASS,
            Self::PrepareCommands => icons::LIST,
            Self::PrepareArguments => icons::LIST,
            Self::FilesHere => icons::FOLDER_OPEN,
            Self::FindEverywhere => icons::MAGNIFYING_GLASS,
            Self::QuietOutput => icons::FILTER,
            Self::WayBack => icons::UNDO,
            Self::Palette => icons::TERMINAL,
            Self::Settings => icons::GEAR,
            Self::TerminalSettings => icons::GEAR,
            Self::NetworkScanner => icons::NETWORK,
            Self::PreviousPrompt => icons::ARROW_UP,
            Self::NextPrompt => icons::ARROW_DOWN,
            Self::CopyLastOutput | Self::HintCopy => icons::COPY,
            Self::HintOpen => icons::EXTERNAL,
            Self::ClearScrollback => icons::TRASH,
            Self::Paste => icons::PASTE,
            Self::SelectAll => icons::LIST,
        }
    }

    
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => tr("Copy"),
            Self::FontSmaller => tr("Smaller font"),
            Self::FontLarger => tr("Larger font"),
            Self::CloseChannel => tr("Close this shell"),
            Self::Search => tr("Search"),
            Self::Palette => tr("Command palette"),
            Self::Settings => tr("Settings"),
            Self::TerminalSettings => tr(crate::terminal_settings::PANEL_TITLE),
            Self::NetworkScanner => tr("Network scanner"),
            Self::PreviousPrompt => tr("Previous prompt"),
            Self::NextPrompt => tr("Next prompt"),
            Self::CopyLastOutput => tr("Copy output of last command"),
            Self::HintOpen => tr("Pick a link to open"),
            Self::HintCopy => tr("Pick a link to copy"),
            Self::Paste => tr("Paste"),
            Self::SelectAll => tr("Select all"),
            Self::ClearScrollback => tr("Clear scrollback"),
            Self::PrepareCommands => tr("Prepare commands"),
            Self::PrepareArguments => tr("Use selected lines as arguments"),
            Self::FilesHere => tr("Show this folder in the file window"),
            Self::FindEverywhere => tr("Find in all terminals"),
            Self::QuietOutput => tr("Show output without repeats"),
            Self::WayBack => tr("Open a way back"),
        }
    }

    
    
    pub fn menu_label(self) -> &'static str {
        match self {
            Self::Copy => tr("Copy selection"),
            other => other.label(),
        }
    }

    pub fn hover(self) -> &'static str {
        match self {
            Self::Copy => tr("Copy the selected text to the clipboard"),
            Self::FontSmaller => tr("Make this window's font half a point smaller (not saved)"),
            Self::FontLarger => tr("Make this window's font half a point larger (not saved)"),
            Self::CloseChannel => {
                tr("Close this shell channel; the connection and other windows stay open")
            }
            Self::Search => tr("Search this window's output and scrollback"),
            Self::Palette => tr("Open command palette"),
            Self::Settings => tr("Open application settings"),
            Self::NetworkScanner => tr("Discover hosts on a network"),
            Self::TerminalSettings => {
                tr("Cursor, history depth and font for this profile; changes are saved at once")
            }
            Self::PreviousPrompt => tr("Scroll to the previous shell prompt (needs shell integration)"),
            Self::NextPrompt => tr("Scroll to the next shell prompt (needs shell integration)"),
            Self::CopyLastOutput => {
                tr("Copy the output of the last finished command (needs shell integration)")
            }
            Self::HintOpen => {
                tr("Label the links on screen; type a label to open that link")
            }
            Self::HintCopy => {
                tr("Label the links on screen; type a label to copy that link")
            }
            Self::Paste => tr("Type the clipboard into the shell (also middle-click and Shift+Insert)"),
            Self::SelectAll => tr("Select the whole output and scrollback"),
            Self::FindEverywhere => tr("Look for the selected text in the output of every open terminal"),
            Self::QuietOutput => tr("Open a copy of the output, fold equal lines and hide what you do not need"),
            Self::WayBack => tr("Before you change the firewall, the network or SSH: the server puts the old settings back by itself if you do not confirm"),
            Self::FilesHere => tr("Open the folder the shell is in; the shell has to tell it"),
            Self::PrepareArguments => tr("Quote every selected line for bash and put them into a prepared command; write the command in front. Nothing is run"),
            Self::PrepareCommands => tr("Write the next commands while this one still runs, then start them one by one"),
            Self::ClearScrollback => {
                tr("Forget this window's scrollback; the visible screen and the shell are untouched")
            }
        }
    }
}


const FONT_STEP: f32 = 0.5;



pub fn zoom(size: f32, larger: bool) -> f32 {
    let step = if larger { FONT_STEP } else { -FONT_STEP };
    let snapped = (size / FONT_STEP).round() * FONT_STEP;
    (snapped + step).clamp(*FONT_SIZE_RANGE.start(), *FONT_SIZE_RANGE.end())
}

#[cfg(test)]
mod tests {
    use super::zoom;

    #[test]
    fn zoom_steps_half_points_and_stays_within_the_settings_range() {
        assert_eq!(zoom(13.0, true), 13.5);
        assert_eq!(zoom(13.0, false), 12.5);
        assert_eq!(
            zoom(13.2, true),
            13.5,
            "off-grid sizes snap to the half-point grid"
        );
        assert_eq!(zoom(32.0, true), 32.0);
        assert_eq!(zoom(8.0, false), 8.0);
        assert_eq!(zoom(31.75, true), 32.0);
    }
}
