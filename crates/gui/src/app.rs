mod agents;
mod import;
mod sync;
mod find_all;
mod journal;
mod run_many;
mod dialogs;
mod menus;
mod status;
mod tabs;
mod workspace;
mod workplaces;
use crate::automation::Area as _;
use crate::i18n::tr;
use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, Ui,
    Vec2,
};
use ssh_transport::{
    Answer, AnswerError, AuthAnswer, AuthQuestion, ChallengeKind, HostKeyAnswer, HostKeyFacts,
    HostKeyPolicy, HostKeyQuestion,
};
use vault_core::{AuthMethod, Profile, ServiceKind, TerminalPreferences};

use crate::about_tab;
use crate::core::{Core, LiveSession, UiEvent, WindowKind};
use crate::forward_tabs;
use crate::host_keys_ui::HostKeyManager;
use crate::keys_ui::ClientKeyManager;
use crate::login_tab::{self, LoginLink};
use crate::notes_tab;
use crate::options_tab;
use crate::session_windows::{SessionView, SessionWindow};
use crate::rdp_view::RdpTab;
use crate::vnc_view::VncTab;
use crate::settings::{ChildWindowPlacement, Settings, UiFontSize};
use crate::settings_dialogs::{self, DialogResult};
use crate::sftp_ui::SftpTab;
use crate::sftp_ui::WindowAction;
use crate::way_back_ui::{Leaving, Left};
use crate::terminal::TerminalTab;
use crate::terminal_tab;
use crate::theme::{self, Tokens};

#[cfg(not(windows))]
pub const APP_ID: &str = "io.github.brossh.BroSSH";
#[cfg(windows)]
pub const APP_ID: &str = "io.github.brossh.Shibboleet";



const NATIVE_SESSION_BASE: u64 = 1 << 48;



/// The mug, for windows and the taskbar. Without it a window has the icon of the egui library.
pub fn window_icon() -> Arc<egui::IconData> {
    static ICON: std::sync::LazyLock<Arc<egui::IconData>> = std::sync::LazyLock::new(|| {
        Arc::new(eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/brossh-256.png")).expect("icon"))
    });
    ICON.clone()
}

pub fn product_title() -> String {
    format!("Shibboleet {}", env!("CARGO_PKG_VERSION"))
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTab {
    Login,
    Options,
    Terminal,
    Unlock,
    Sftp,
    C2s,
    S2c,
    Ssh,
    Notes,
    About,
}

impl EditorTab {
    pub const ALL: [EditorTab; 10] = [
        EditorTab::Login,
        EditorTab::Options,
        EditorTab::Terminal,
        EditorTab::Unlock,
        EditorTab::Sftp,
        EditorTab::C2s,
        EditorTab::S2c,
        EditorTab::Ssh,
        EditorTab::Notes,
        EditorTab::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EditorTab::Login => tr("Login"),
            EditorTab::Options => tr("Options"),
            EditorTab::Terminal => tr("Terminal"),
            EditorTab::Unlock => tr("Unlock"),
            EditorTab::Sftp => "SFTP",
            EditorTab::C2s => "C2S",
            EditorTab::S2c => "S2C",
            EditorTab::Ssh => "SSH",
            EditorTab::Notes => tr("Notes"),
            EditorTab::About => tr("About"),
        }
    }
}


#[derive(Clone)]
pub struct ProfileForm {
    pub(crate) automation_key: u64,
    pub original: Option<String>,
    pub name: String,
    pub host: String,
    pub port: String,
    pub user: String,
    pub auth: AuthMethod,
    pub password: String,
    pub show_password: bool,
    pub show_totp_secret: bool,
    pub key_id: Option<String>,
    pub certificate: String,
    pub term: String,
    pub cols: u16,
    pub rows: u16,
    pub forwarding: Vec<vault_core::ForwardRule>,
    pub error: Option<String>,

    pub password_stored: bool,



    pub store_password: bool,


    pub rdp_password: String,

    pub rdp_password_stored: bool,
    pub show_rdp_password: bool,
    pub vnc_password: String,
    pub vnc_password_stored: bool,
    pub show_vnc_password: bool,
    pub smb_password: String,
    pub smb_password_stored: bool,
    pub show_smb_password: bool,
    pub ftps_password: String,
    pub ftps_password_stored: bool,
    pub webdav_password: String,
    pub webdav_password_stored: bool,
    pub winrm_password: String,
    pub winrm_password_stored: bool,
    /// The service whose fields are shown on the Login page.
    pub open_service: Option<vault_core::ServiceKind>,
    /// Scroll to those fields on the next frame.
    pub scroll_to_service: bool,
    /// The settings of the SSH line are shown.
    pub open_ssh: bool,
    pub scroll_to_ssh: bool,
    /// The other logins of this server, each with one connection.
    pub logins: Vec<ProfileForm>,
    /// This is one of those.
    pub is_login: bool,
    /// Delete this login with the next save.
    pub removed: bool,
    /// Put the cursor into the login of this line; `Some(None)` is SSH.
    pub focus_line: Option<Option<ServiceKind>>,
    /// The cursor is in a field of a service: pasted text belongs there.
    pub in_service_field: bool,
    pub sudo_password: String,
    pub sudo_password_stored: bool,
    /// Delete the saved sudo password with the next save.
    pub forget_sudo_password: bool,
    pub preferences: vault_core::ProfilePreferences,
    pub preferences_revision: u64,
    pub paste_fill: Option<login_tab::PasteFill>,
    pub paste_switch: Option<(login_tab::PasteTarget, zeroize::Zeroizing<String>)>,
    /// Put the cursor into the Host field on the next frame.
    pub focus_host: bool,
}

impl ProfileForm {
    pub fn new(settings: &Settings) -> Self {
        Self {
            original: None,
            name: String::new(),
            host: String::new(),

            port: String::new(),
            user: String::new(),
            auth: AuthMethod::Password,
            password: String::new(),
            show_password: false,
            show_totp_secret: false,
            key_id: None,
            certificate: String::new(),
            term: "xterm".into(),
            cols: settings.default_cols,
            rows: settings.default_rows,
            forwarding: Vec::new(),
            error: None,
            password_stored: false,
            store_password: true,
            rdp_password: String::new(),
            rdp_password_stored: false,
            show_rdp_password: false,
            vnc_password: String::new(),
            vnc_password_stored: false,
            show_vnc_password: false,
            smb_password: String::new(),
            smb_password_stored: false,
            show_smb_password: false,
            ftps_password: String::new(),
            ftps_password_stored: false,
            webdav_password: String::new(),
            webdav_password_stored: false,
            winrm_password: String::new(),
            winrm_password_stored: false,
            open_service: None,
            scroll_to_service: false,
            open_ssh: false,
            scroll_to_ssh: false,
            logins: Vec::new(),
            automation_key: crate::automation::instance(),
            is_login: false,
            removed: false,
            focus_line: None,
            in_service_field: false,
            sudo_password: String::new(),
            sudo_password_stored: false,
            forget_sudo_password: false,
            preferences: Default::default(),
            preferences_revision: 0,
            paste_fill: None,
            paste_switch: None,
            focus_host: false,
        }
    }

    pub fn edit(p: &Profile) -> Self {
        Self {
            original: Some(p.name.clone()),
            name: p.name.clone(),
            host: p.host.clone(),
            port: p.port.to_string(),
            user: p.user.clone(),
            auth: p.auth_method.clone(),
            password: String::new(),
            show_password: false,
            show_totp_secret: false,
            key_id: match p.auth_method {
                AuthMethod::PublicKey => p.secret_id.clone(),
                _ => None,
            },
            certificate: p.certificate.clone().unwrap_or_default(),
            term: p.terminal.terminal_type.clone(),
            cols: p.terminal.columns,
            rows: p.terminal.rows,
            forwarding: p.forwarding.clone(),
            error: None,
            password_stored: false,
            store_password: true,
            rdp_password: String::new(),
            rdp_password_stored: false,
            show_rdp_password: false,
            vnc_password: String::new(),
            vnc_password_stored: false,
            show_vnc_password: false,
            smb_password: String::new(),
            smb_password_stored: false,
            show_smb_password: false,
            ftps_password: String::new(),
            ftps_password_stored: false,
            webdav_password: String::new(),
            webdav_password_stored: false,
            winrm_password: String::new(),
            winrm_password_stored: false,
            open_service: None,
            scroll_to_service: false,
            open_ssh: false,
            scroll_to_ssh: false,
            logins: Vec::new(),
            automation_key: crate::automation::instance(),
            is_login: false,
            removed: false,
            focus_line: None,
            in_service_field: false,
            sudo_password: String::new(),
            sudo_password_stored: false,
            forget_sudo_password: false,
            preferences: Default::default(),
            preferences_revision: 0,
            paste_fill: None,
            paste_switch: None,
            focus_host: false,
        }
    }



    pub fn to_profile(&self) -> Result<(Profile, Option<String>), String> {
        audit::observe(
            crate::core::validate_profile_preferences(&self.preferences),
            "gui",
            "to_profile",
            file!(),
            line!(),
        )?;
        let port: u16 = match self.port.trim() {
            "" => 22,
            p => audit::observe(
                audit::observe(
                    p.parse()
                        .map_err(|_| tr!("port '{}' is not a number 1-65535", self.port)),
                    "gui",
                    "to_profile",
                    file!(),
                    line!(),
                ),
                "gui",
                "to_profile",
                file!(),
                line!(),
            )?,
        };

        let needs_pw = matches!(
            self.auth,
            AuthMethod::Password | AuthMethod::KeyboardInteractive
        );
        let profile = Profile {
            name: self.name.trim().to_string(),
            host: self.host.trim().to_string(),
            port,
            user: self.user.trim().to_string(),
            auth_method: self.auth.clone(),
            secret_id: match self.auth {
                AuthMethod::PublicKey => self.key_id.clone(),
                _ => None,
            },
            certificate: (!self.certificate.trim().is_empty()).then(|| self.certificate.trim().to_string()),
            forwarding: self.forwarding.clone(),
            terminal: TerminalPreferences {
                terminal_type: self.term.trim().to_string(),
                columns: self.cols,
                rows: self.rows,
            },
        };
        if self.preferences.login.without_ssh && self.preferences.services().is_empty() { return Err(tr("choose at least one service of this server").into()); }
        audit::observe(
            // Without a user name for SSH there must be something else to connect to.
            if self.preferences.services().is_empty() { crate::core::validate_profile(&profile) } else { crate::core::validate_server(&profile) },
            "gui",
            "to_profile",
            file!(),
            line!(),
        )?;
        let pw = (needs_pw && self.store_password && !self.password.is_empty())
            .then(|| self.password.clone());
        audit::observe(Ok((profile, pw)), "gui", "to_profile", file!(), line!())
    }



    pub fn differs_from(&self, other: &ProfileForm) -> bool {
        self.differs_itself(other) || self.removed || self.logins.len() != other.logins.len()
            || self.logins.iter().zip(&other.logins).any(|(one, saved)| one.original != saved.original || one.differs_from(saved))
    }

    fn take_winrm(&mut self, revision: u64, saved: &vault_core::WinrmPreferences) {
        self.preferences_revision = revision;
        let winrm = &mut self.preferences.winrm;
        (winrm.https, winrm.certificate, winrm.computer) = (saved.https, saved.certificate.clone(), saved.computer.clone());
    }

    /// The same without the other logins of the server.
    fn differs_itself(&self, other: &ProfileForm) -> bool {
        !self.password.is_empty()
            || !self.rdp_password.is_empty()
            || !self.vnc_password.is_empty()
            || !self.smb_password.is_empty()
            || !self.ftps_password.is_empty()
            || !self.webdav_password.is_empty()
            || !self.winrm_password.is_empty()
            || !self.sudo_password.is_empty()
            || self.forget_sudo_password
            || self.name != other.name
            || self.host != other.host
            || self.port != other.port
            || self.user != other.user
            || self.auth != other.auth
            || self.store_password != other.store_password
            || self.key_id != other.key_id
            || self.term != other.term
            || (self.cols, self.rows) != (other.cols, other.rows)
            || self.forwarding != other.forwarding
            || self.preferences != other.preferences
    }
}

fn zeroize_passwords(form: &mut ProfileForm) {
    for password in [&mut form.password, &mut form.rdp_password, &mut form.vnc_password, &mut form.smb_password, &mut form.ftps_password, &mut form.webdav_password, &mut form.winrm_password, &mut form.sudo_password] {
        zeroize::Zeroize::zeroize(password);
    }
}

/// The command line that opens a terminal on this host.
fn shortcut_line(profile: &str) -> Option<String> {
    let program = std::env::current_exe().ok()?;
    // Such a name would end the quotes early.
    (!profile.contains('"') && !profile.ends_with('\\')).then(|| format!("\"{}\" --connect \"{profile}\"", program.display()))
}

struct HostKeyPrompt {
    profile: String,
    host: String,
    expected: String,
    presented: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

pub struct LogEntry {
    pub level: LogLevel,

    pub time: String,
    pub text: String,
}


pub struct Popup {
    pub level: LogLevel,
    pub text: String,
    pub shown: Instant,
}






enum ProfileDialog {
    Load(crate::profile_ui::LoadDraft),
    SaveAs(crate::profile_ui::SaveAsDraft),
    Bundles {
        import: crate::file_pick::FileRow,
        export: crate::file_pick::FileRow,
        export_names: Option<Vec<String>>,
    },
}

#[derive(Clone)]
enum ParkListEntry {
    Group {
        key: crate::server_park::GroupKey,
        label: String,
        count: usize,
        state: crate::server_park::ParkState,
    },
    Host(String),
    Heading(&'static str),
    /// A saved server without SSH.
    Server(crate::core::saved_servers::ServerLine),
}

const BUNDLE_FILTER: (&str, &[&str]) = ("Shibboleet profiles (*.json)", &["json"]);

struct SerialDialog {
    path: String,
    config: String,
}

struct TelnetDialog {
    host: String,
    port: String,
}

const SERIAL_DEFAULT_CONFIG: &str = "9600";

fn split_serial_paste(text: &str) -> Option<(String, String)> {
    if let Some((device, config)) = text.trim().split_once(',') {
        let (device, config) = (device.trim(), config.trim());
        if !device.is_empty() && !config.is_empty() && !device.contains(char::is_whitespace) {
            return Some((device.into(), config.into()));
        }
    }
    serial_command(text)
}

fn is_serial_device(token: &str) -> bool {
    let com = token.strip_prefix(r"\\.\").unwrap_or(token);
    token.starts_with("/dev/")
        || com.len() > 3
            && com[..3].eq_ignore_ascii_case("com")
            && com[3..].bytes().all(|b| b.is_ascii_digit())
}

fn serial_frame(token: &str) -> Option<[&str; 3]> {
    let [data @ b'5'..=b'8', parity, stop @ (b'1' | b'2')] = token.as_bytes() else {
        return None;
    };
    let parity = match parity.to_ascii_uppercase() {
        b'N' => "N",
        b'O' => "O",
        b'E' => "E",
        _ => return None,
    };
    let data = ["5", "6", "7", "8"][usize::from(data - b'5')];
    Some([data, parity, if *stop == b'1' { "1" } else { "2" }])
}

fn serial_baud(token: &str) -> Option<&str> {
    let baud = token.split(',').next()?;
    baud.parse::<u32>().is_ok_and(|b| b > 0).then_some(baud)
}

fn putty_sercfg(cfg: &str) -> String {
    let parts: Vec<_> = cfg.split(',').map(str::trim).collect();
    let flow = match parts.get(4).map(|f| f.to_ascii_uppercase()) {
        Some(f) if f == "X" => "software",
        Some(f) if f == "R" || f == "D" => "hardware",
        _ => "none",
    };
    let mut fields: Vec<String> = parts.iter().take(4).map(|p| p.to_ascii_uppercase()).collect();
    if parts.len() > 4 {
        fields.push(flow.into());
    }
    fields.join(",")
}

fn serial_command(text: &str) -> Option<(String, String)> {
    let mut tokens = text.split_whitespace();
    let (mut device, mut baud, mut frame, mut flow, mut sercfg) = (None, None, None, None, None);
    while let Some(token) = tokens.next() {
        match token {
            "-b" | "-s" | "--baud" | "--baudrate" | "-baud" => baud = tokens.next().and_then(serial_baud),
            "-D" | "-l" | "--device" | "--line" | "-serial" => device = tokens.next(),
            "-sercfg" => sercfg = tokens.next().map(putty_sercfg),
            "-f" | "--flow" => {
                flow = match tokens.next() {
                    Some("h" | "hard" | "hardware") => Some("hardware"),
                    Some("s" | "soft" | "software") => Some("software"),
                    _ => Some("none"),
                }
            }
            "crtscts" | "-h" | "--rtscts" => flow = Some("hardware"),
            "--xonxoff" => flow = Some("software"),
            token if is_serial_device(token) => device = Some(token),
            token if device.is_some() && serial_baud(token).is_some() => baud = serial_baud(token),
            token if serial_frame(token).is_some() => frame = serial_frame(token),
            _ => {}
        }
    }
    let device = device.filter(|d| is_serial_device(d))?;
    let config = match (sercfg, baud) {
        (Some(cfg), _) => cfg,
        (None, Some(baud)) => {
            let mut fields = vec![baud];
            if frame.is_some() || flow.is_some() {
                fields.extend(frame.unwrap_or(["8", "N", "1"]));
            }
            fields.extend(flow);
            fields.join(",")
        }
        (None, None) => return None,
    };
    Some((device.into(), config))
}

fn complete_serial_config(config: &str) -> String {
    let defaults = ["9600", "8", "N", "1", "none"];
    let mut fields: Vec<String> = if config.contains(',') {
        config.split(',').map(|f| f.trim().to_owned()).collect()
    } else {
        let mut fields = Vec::new();
        for token in config.split_whitespace() {
            match serial_frame(token) {
                Some(frame) if fields.len() == 1 => fields.extend(frame.map(String::from)),
                _ => fields.push(token.to_owned()),
            }
        }
        fields
    };
    if fields.first().is_none_or(|f| f.is_empty()) {
        return config.to_owned();
    }
    for default in defaults.iter().skip(fields.len()) {
        fields.push((*default).into());
    }
    fields.join(",")
}

pub struct BrosshApp {
    core: Arc<Core>,
    tray: crate::desktop_tray::TrayController,
    events: Receiver<UiEvent>,
    settings: Settings,
    settings_error: Option<String>,
    applied: Option<UiFontSize>,
    language: String,
    fonts_installed: bool,
    terminal_font: Option<String>,
    master: String,
    master_confirm: String,
    unlock_error: Option<String>,
    profiles: Vec<Profile>,
    #[cfg(test)]
    profile_reloads: usize,
    profile_attempts: HashMap<String, Result<Option<vault_core::ProfileAttemptRecord>, String>>,
    /// Names of the profiles marked as protected.
    highlighter: Arc<crate::output_highlight::Highlighter>,
    protected: std::collections::HashSet<String>,
    park_rows: Vec<crate::server_park::ParkRow>,
    /// The other logins, each with the name of its server.
    logins: BTreeMap<String, String>,
    park_index: crate::server_park::ParkSearchIndex,
    park_filter: crate::server_park::ParkFilter,
    park_selection: crate::server_park::ParkSelection,
    park_collapsed: std::collections::BTreeSet<crate::server_park::GroupKey>,
    rename_request: Option<(String, String)>,
    delete_request: Vec<String>,
    park_tag_drafts: HashMap<String, String>,
    profiles_error: Option<String>,

    form: ProfileForm,
    baseline: ProfileForm,
    tab: EditorTab,
    /// The server that was shown before a new one was started.
    before_new: Option<String>,
    update_ui: Arc<std::sync::Mutex<about_tab::UpdateUiState>>,
    log: Vec<LogEntry>,
    log_height: f32,
    agents: agents::AgentPanel,
    journal: journal::JournalWindow,
    run_many: run_many::RunMany,
    server_import: import::ImportWindow,
    sync: sync::SyncWindow,
    find_all: find_all::FindAll,
    quiet: Option<crate::quiet_output::QuietOutput>,
    log_filter_text: String,
    log_levels: [bool; 3],


    log_seen: usize,
    log_follow: u8,
    windows: Vec<SessionWindow>,
    /// Sessions connected again: (new, lost), until their file manager is replaced too.
    replaced_sessions: Vec<(u64, u64)>,
    /// Lost sessions whose file manager asked for the reconnect.
    sftp_reconnects: Vec<u64>,
    workspace_active: Option<egui::ViewportId>,
    workspace_focus: bool,
    tab_actions: Vec<(egui::ViewportId, WindowAction)>,
    broadcast_input: Arc<crate::terminal::BroadcastInput>,
    window_serial: u64,
    profile_dialog: Option<ProfileDialog>,
    serial_dialog: Option<SerialDialog>,
    telnet_dialog: Option<TelnetDialog>,
    webdav_dialog: Option<crate::remote_dialog::RemoteDialog>,
    /// Saved servers without SSH, in the list below the profiles.
    saved_servers: Vec<crate::core::saved_servers::ServerLine>,
    /// Asks whether this one is to be deleted.
    saved_server_delete: Option<crate::core::saved_servers::ServerLine>,



    profile_picker: crate::file_pick::Picker,

    profile_pick_kind: Option<crate::file_pick::PickKind>,

    pending_profile_import: Option<(std::path::PathBuf, zeroize::Zeroizing<String>)>,
    pending_document: Option<std::path::PathBuf>,
    key_login: Option<(String, zeroize::Zeroizing<String>, Option<String>)>,

    app_settings_draft: Option<settings_dialogs::Preferences>,
    logout_confirmation: Option<u64>,
    keys: ClientKeyManager,
    keys_open: bool,


    popups: Vec<Popup>,
    host_keys: HostKeyManager,
    host_keys_open: bool,
    clipboard: crate::clipboard_history::ClipboardHistory,
    clipboard_open: bool,

    proxy: Option<crate::proxy_ui::ProxyDialog>,
    host_key: Option<HostKeyPrompt>,

    banner: Option<(String, String)>,
    allow_close: bool,
    dirty_close_confirmation: bool,
    /// What the person wants to leave while a way back is open, and the servers where the
    /// changes are to stay.
    leaving: Option<(Leaving, Vec<String>)>,
    pending_connects: Vec<String>,

    connect_tasks: Vec<(String, tokio::task::JoinHandle<()>)>,

    autoconnect_done: bool,
    /// Hosts from the command line; they wait until the vault is open.
    asked_connections: Vec<(String, bool)>,
    auth_input: Option<(u64, Vec<String>)>,
    waiting_tabs: Vec<workplaces::WaitingTab>,
    workplace_noted: Instant,
    workplaces: workplaces::WorkplaceWindow,
    title: String,
}



const LOG_HEIGHT: f32 = 106.0;
/// One line with the last message.
const LOG_CLOSED: f32 = 32.0;
const ACTION_BUTTON: Vec2 = Vec2::new(132.0, 28.0);

fn cd_command(directory: &str) -> String {
    format!("cd '{}'", directory.replace('\'', "'\\''"))
}

pub(crate) fn count(n: usize, one: &str, many: &str) -> String { format!("{n} {}", if n == 1 { one } else { many }) }

impl BrosshApp {
    pub fn new(core: Arc<Core>, events: Receiver<UiEvent>) -> Self {
        let tray = crate::desktop_tray::TrayController::start(core.clone());


        let (settings, settings_error) = (core.app_settings(), core.settings_error());
        let update_state = about_tab::UpdateUiState {
            info: crate::updates::cached(&core.paths.update_cache()),
            ..Default::default()
        };
        let form = ProfileForm::new(&settings);
        let mut app = Self {
            core: core.clone(),
            tray,
            events,
            baseline: form.clone(),
            form,
            settings,
            settings_error,
            applied: None,
            language: crate::i18n::ENGLISH.into(),
            fonts_installed: false,
            terminal_font: None,
            master: String::new(),
            master_confirm: String::new(),
            unlock_error: None,
            profiles: Vec::new(),
            #[cfg(test)]
            profile_reloads: 0,
            profile_attempts: HashMap::new(),
            highlighter: Default::default(),
            protected: Default::default(),
            park_rows: Vec::new(),
            logins: BTreeMap::new(),
            park_index: Default::default(),
            park_filter: Default::default(),
            park_selection: Default::default(),
            park_collapsed: Default::default(),
            rename_request: None,
            delete_request: Vec::new(),
            park_tag_drafts: HashMap::new(),
            profiles_error: None,
            tab: EditorTab::Login,
            before_new: None,
            update_ui: Arc::new(std::sync::Mutex::new(update_state)),
            log: Vec::new(),
            log_height: LOG_CLOSED,
            agents: Default::default(),
            journal: Default::default(),
            run_many: Default::default(),
            server_import: Default::default(),
            sync: Default::default(),
            find_all: Default::default(),
            quiet: None,
            log_filter_text: String::new(),
            log_levels: [true; 3],
            log_seen: 0,
            log_follow: 0,
            windows: Vec::new(),
            replaced_sessions: Vec::new(),
            sftp_reconnects: Vec::new(),
            workspace_active: None,
            workspace_focus: false,
            tab_actions: Vec::new(),
            broadcast_input: Arc::new(crate::terminal::BroadcastInput::new(&core)),
            window_serial: 0,
            profile_dialog: None,
            serial_dialog: None,
            telnet_dialog: None,
            webdav_dialog: None,
            saved_servers: Vec::new(),
            saved_server_delete: None,
            profile_picker: Default::default(),
            profile_pick_kind: None,
            pending_profile_import: None,
            pending_document: None,
            key_login: None,
            app_settings_draft: None,
            logout_confirmation: None,
            keys: ClientKeyManager::default(),
            keys_open: false,
            popups: Vec::new(),
            host_keys: HostKeyManager::default(),
            host_keys_open: false,
            clipboard: Default::default(),
            clipboard_open: false,
            proxy: None,
            host_key: None,
            banner: None,
            allow_close: false,
            dirty_close_confirmation: false,
            leaving: None,
            pending_connects: Vec::new(),
            connect_tasks: Vec::new(),
            autoconnect_done: false,
            asked_connections: Vec::new(),
            auth_input: None,
            waiting_tabs: Vec::new(),
            workplace_noted: Instant::now(),
            workplaces: Default::default(),
            title: String::new(),
        };
        app.log(LogLevel::Info, product_title());
        if let Some(e) = app.settings_error.clone() {
            app.log(
                LogLevel::Warning,
                format!("Settings could not be read ({e}); using defaults."),
            );
        }
        app.reload_profiles();


        app.core.set_interactive(true);
        app
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    fn reload_profiles(&mut self) {
        #[cfg(test)]
        { self.profile_reloads += 1; }
        self.saved_servers.clear();
        if !self.core.is_unlocked() {
            self.profiles.clear();
            self.profile_attempts.clear();
            self.park_rows.clear();
            self.park_index.rebuild(&self.park_rows);
            return;
        }
        match audit::observe(
            self.core.profiles(),
            "gui",
            "reload_profiles",
            file!(),
            line!(),
        ) {
            Ok(p) => {
                self.saved_servers = self.core.saved_servers().unwrap_or_default();
                self.profile_attempts = p
                    .iter()
                    .map(|profile| {
                        (
                            profile.name.clone(),
                            self.core.profile_attempt(&profile.name),
                        )
                    })
                    .collect();
                self.profiles = p;
                if let Ok(infos) = self.core.profile_infos() {
                    let live: std::collections::BTreeSet<String> = self
                        .core
                        .sessions()
                        .into_iter()
                        .filter(|session| !session.session.is_closed())
                        .map(|session| session.profile.name.clone())
                        .collect();
                    let previous = self.settings.server_park.clone();
                    let ids: std::collections::BTreeSet<String> =
                        infos.iter().map(|info| info.id.clone()).collect();
                    self.settings.server_park.retain_profiles(&ids);
                    self.protected.clear();
                    self.logins = self.core.logins();
                    let logins = self.logins.clone();
                    let mut services_of: BTreeMap<String, Vec<ServiceKind>> = BTreeMap::new();
                    for (login, server) in &logins {
                        let Ok((_, preferences)) = self.core.get_profile_preferences(login) else { continue };
                        if preferences.park.protected { self.protected.insert(login.clone()); }
                        services_of.entry(server.clone()).or_default().extend(preferences.services());
                    }
                    self.park_rows = infos.iter().filter(|info| !logins.contains_key(&info.name)).map(|info| {
                        let local = *self.settings.server_park.ensure_row(info.id.clone());
                        let preferences = self.core.get_profile_preferences(&info.name).map(|(_, prefs)| prefs).unwrap_or_default();
                        let mut services = preferences.services();
                        services.extend(services_of.remove(&info.name).unwrap_or_default());
                        services.sort();
                        services.dedup();
                        let others: Vec<String> = logins.iter().filter(|(_, server)| **server == info.name).map(|(login, _)| login.clone()).collect();
                        let any = |names: &dyn Fn(&String) -> bool| names(&info.name) || others.iter().any(names);
                        let without_ssh = preferences.login.without_ssh;
                        let park = preferences.park;
                        if park.protected { self.protected.insert(info.name.clone()); }
                        let tag = park.tag;
                        let state = if any(&|name| live.contains(name)) {
                            crate::server_park::ParkState::Connected
                        } else if any(&|name| self.pending_connects.contains(name)) {
                            crate::server_park::ParkState::Connecting
                        } else if self.profile_attempts.get(&info.name).is_some_and(|result| {
                            matches!(result, Ok(Some(attempt)) if attempt.outcome != vault_core::ProfileAttemptOutcome::Connected)
                        }) {
                            crate::server_park::ParkState::Failed
                        } else {
                            crate::server_park::ParkState::Idle
                        };
                        let outcome = self.profile_attempts.get(&info.name)
                            .and_then(|result| result.as_ref().ok())
                            .and_then(Option::as_ref)
                            .map(|attempt| attempt.outcome);
                        let mut row = crate::server_park::ParkRow { services, logins: others, ..crate::server_park::ParkRow::from_profile(info, tag, local, state, outcome) };
                        // Its login is for the services, not for an address like user@host:22.
                        if without_ssh { row.user.clear(); }
                        row
                    }).collect();
                    self.park_index.rebuild(&self.park_rows);
                    if previous != self.settings.server_park {
                        self.save_settings();
                    }
                    let visible = self
                        .park_index
                        .matching_ids(&self.park_rows, &self.park_filter);
                    self.park_selection.retain_visible(&visible);
                }
                self.profiles_error = None;
            }
            Err(e) => self.profiles_error = Some(e),
        }
    }

    fn log(&mut self, level: LogLevel, text: impl Into<String>) {
        let text = text.into();
        if level != LogLevel::Info {
            log::warn!("{text}");
        }
        // The file keeps the English text, the person reads the translation.
        let text = crate::i18n::shown(text);
        let time = chrono::Local::now().format("%H:%M:%S%.3f").to_string();
        let p = &self.settings.popups;
        let popup = match level {
            LogLevel::Info => p.on_information,
            LogLevel::Warning => p.on_warning,
            LogLevel::Error => p.on_error,
        };
        if popup {
            // A repeated message refreshes its card instead of stacking a copy.
            self.popups.retain(|popup| popup.text != text);
            self.popups.push(Popup {
                level,
                text: text.clone(),
                shown: Instant::now(),
            });

            if self.popups.len() > 3 {
                self.popups.remove(0);
            }
        }
        if level == LogLevel::Error && self.log_height < 58.0 { self.log_height = LOG_HEIGHT; }
        self.log.push(LogEntry { level, time, text });
        if self.log.len() > 1000 {
            self.log.remove(0);
            self.log_seen = self.log_seen.saturating_sub(1);
        }
    }

    fn save_settings(&mut self) {
        match audit::observe(
            self.core.update_app_settings(self.settings.clone()),
            "gui",
            "save_settings",
            file!(),
            line!(),
        ) {
            Ok(saved) => self.settings = saved,
            Err(e) => self.log(LogLevel::Error, format!("Could not save settings: {e}")),
        }
    }

    fn remember_profile_file(&mut self, path: &str) {
        if self.settings.server_park.remember_profile_file(path) {
            self.save_settings();
        }
    }

    fn link_profile_file(&mut self, profile: &str, path: &str) {
        let before = self.settings.server_park.profile_files.clone();
        self.settings.server_park.link_profile_file(profile, path);
        if self.settings.server_park.profile_files != before
            || self.settings.server_park.recent_profile_files.first().map(String::as_str)
                != Some(path.trim())
        {
            self.save_settings();
        }
    }

    fn forget_profile_file(&mut self, path: &str) {
        if self.settings.server_park.forget_profile_file(path) {
            self.save_settings();
        }
    }

    fn toggle_favourite(&mut self, row_id: &str) {
        let row = self.settings.server_park.ensure_row(row_id);
        row.favourite = !row.favourite;
        self.save_settings();
        self.reload_profiles();
    }

    fn move_profile(&mut self, row_id: &str, up: bool) {
        let mut ordered: Vec<&crate::server_park::ParkRow> = self.park_rows.iter().collect();
        ordered.sort_by(|a, b| {
            a.order
                .cmp(&b.order)
                .then_with(|| a.profile_name.cmp(&b.profile_name))
        });
        let Some(pos) = ordered.iter().position(|r| r.id == row_id) else {
            return;
        };
        let target = if up {
            pos.checked_sub(1)
        } else {
            (pos + 1 < ordered.len()).then_some(pos + 1)
        };
        let Some(target) = target else {
            return;
        };
        let a = ordered[pos].id.clone();
        let b = ordered[target].id.clone();
        let a_order = self.settings.server_park.ensure_row(&a).order;
        let b_order = self.settings.server_park.ensure_row(&b).order;
        self.settings.server_park.ensure_row(&a).order = b_order;
        self.settings.server_park.ensure_row(&b).order = a_order;
        self.save_settings();
        self.reload_profiles();
    }

    fn reveal_profile_file(&mut self, profile_name: &str) {
        let Some(path) = self
            .settings
            .server_park
            .profile_files
            .get(profile_name)
            .map(std::path::PathBuf::from)
        else {
            self.log(
                LogLevel::Info,
                "This profile has no linked file yet — save it as a profile file first.",
            );
            return;
        };
        let folder = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or(path);
        if let Err(e) = audit::observe(
            self.core.open_local_path(&folder.to_string_lossy()),
            "gui",
            "reveal_profile_file",
            file!(),
            line!(),
        ) {
            self.log(LogLevel::Error, format!("Could not reveal profile file: {e}"));
        }
    }


    fn live_session_of(&self, at: Option<usize>) -> Option<Arc<LiveSession>> {
        self.live_session_for(at.map_or(&self.form, |at| &self.form.logins[at]).original.as_deref()?)
    }

    fn live_session(&self) -> Option<Arc<LiveSession>> {
        let name = audit::observe(
            self.form.original.as_deref(),
            "gui",
            "live_session",
            file!(),
            line!(),
        )?;
        self.core
            .sessions()
            .into_iter()
            .find(|s| s.profile.name == name && !s.session.is_closed())
    }


    fn form_endpoint(&self) -> String {
        let port = if self.form.port.trim().is_empty() {
            "22"
        } else {
            self.form.port.trim()
        };
        format!(
            "{}@{}:{}",
            self.form.user.trim(),
            self.form.host.trim(),
            port
        )
    }

    fn connecting(&self) -> bool {
        self.form
            .original
            .as_ref()
            .is_some_and(|n| self.pending_connects.contains(n))
    }



    /// Mount an already connected FTP client with an explicit local folder.
    pub fn open_ftp_client(&mut self, ctx: &egui::Context, title: String, client: ftp_client::FtpClient, local: std::path::PathBuf) {
        let tab = SftpTab::open_ftp_client(self.core.clone(), ctx.clone(), title.clone(), client, local, self.channel_log("FTP"));
        self.open_window(ctx, title, SessionView::Sftp(Box::new(tab)));
    }

    fn open_window(&mut self, ctx: &egui::Context, endpoint: String, view: SessionView) {
        self.window_serial += 1;
        let mut window = SessionWindow::new(self.window_serial, endpoint, view);
        window.hold = self.core.hold_session(window.session_id());


        if self.settings.child_windows == ChildWindowPlacement::CenterToParent {
            if let Some(parent) = ctx.input(|i| i.viewport().outer_rect) {
                let pos = parent.center() - window.size() / 2.0;
                window.position = Some(egui::pos2(pos.x.max(0.0), pos.y.max(0.0)));
            }
        }
        if !window.detached {
            self.activate_workspace(ctx, Some(window.viewport));
        }
        self.windows.push(window);
    }

    fn open_network_scanner(&mut self, ctx: &egui::Context) {
        if let Some(window) = self.windows.iter().find(|window| matches!(&window.view, SessionView::Discovery(tab) if !tab.is_smb_discovery())) {
            if window.detached {
                ctx.send_viewport_cmd_to(window.viewport, egui::ViewportCommand::Focus);
            } else {
                let viewport = window.viewport;
                self.activate_workspace(ctx, Some(viewport));
            }
            return;
        }
        let tab = crate::netscan_tab::NetscanTab::new(self.core.clone());
        self.open_window(ctx, "Network Scanner".into(), SessionView::Discovery(Box::new(tab)));
    }

    fn open_terminal(&mut self, ctx: &egui::Context, session_id: u64) {
        self.open_terminal_with_command(ctx, session_id, None);
    }

    fn open_terminal_with_command(
        &mut self,
        ctx: &egui::Context,
        session_id: u64,
        initial_command: Option<String>,
    ) {
        if let Some((label, tab)) = self.make_terminal(ctx, session_id, initial_command) {
            self.open_window(ctx, label, SessionView::Terminal(Box::new(tab)));
        }
    }

    fn make_terminal(&mut self, ctx: &egui::Context, session_id: u64, initial_command: Option<String>) -> Option<(String, TerminalTab)> {
        let Some(live) = self.core.session(session_id) else {
            self.log(LogLevel::Error, "That session is gone.");
            return None;
        };
        let term = &live.profile.terminal;
        let terminal_preferences = self
            .core
            .get_profile_preferences(&live.profile.name)
            .map(|(_, preferences)| preferences.terminal)
            .unwrap_or_default();
        let (cols, rows) = if term.columns > 0 && term.rows > 0 {
            (term.columns, term.rows)
        } else {
            (self.settings.default_cols, self.settings.default_rows)
        };
        let mut tab = match TerminalTab::open(
            self.core.runtime(),
            ctx.clone(),
            live.session.clone(),
            session_id,
            live.profile.name.clone(),
            &term.terminal_type,
            cols,
            rows,
            terminal_preferences,
            Some(live.transcript.clone()),
            self.channel_log("Terminal"),
            self.broadcast_input.clone(),
            self.settings.snippets.clone(),
            initial_command,
        ) {
            Ok(tab) => tab,
            Err(error) => {
                self.log(LogLevel::Error, error);
                return None;
            }
        };
        tab.register(&self.core);
        tab.set_protected(self.protected.contains(&live.profile.name));
        Some((live.label(), tab))
    }





    fn pass_on_terminal_settings(&mut self) {
        let mut saved: Vec<(String, u64, vault_core::TerminalTabPreferences)> = Vec::new();
        for window in &mut self.windows {
            window.for_each_terminal(|t| {
                if let Some((rev, prefs)) = t.saved.take() { saved.push((t.profile().to_owned(), rev, prefs)); }
            });
        }
        for (profile, revision, prefs) in saved {
            for w in &mut self.windows {
                w.for_each_terminal(|t| {
                    if t.profile() == profile { t.apply_preferences(&prefs); }
                });
            }
            let shown = self.form.original.as_deref() == Some(profile.as_str());
            if shown {
                for form in [&mut self.form, &mut self.baseline] {
                    crate::terminal_settings::copy_panel_fields(
                        &prefs,
                        &mut form.preferences.terminal,
                    );
                    form.preferences_revision = revision;
                }
            }
        }
    }

    fn open_system(&mut self, ctx: &egui::Context, session_id: u64) {
        let Some(live) = self.core.session(session_id) else {
            self.log(LogLevel::Error, "That session is gone.");
            return;
        };
        let label = live.label();
        let tab = crate::system_view::SystemTab::new(session_id, label.clone(), live.session.clone(), self.core.clone(), live.profile.name.clone());
        self.open_window(ctx, label, SessionView::System(Box::new(tab)));
    }

    fn open_sftp(&mut self, ctx: &egui::Context, session_id: u64) {
        self.open_sftp_in(ctx, session_id, None);
    }

    /// The number of the session, or [`crate::core::sudo::root_id`] of it for the files as root.
    /// `folders`: local and remote folder to start in instead of the ones of the profile.
    fn open_sftp_in(&mut self, ctx: &egui::Context, session_id: u64, folders: Option<(String, String)>) {
        let Some(live) = self.core.session(session_id) else {
            self.log(LogLevel::Error, "That session is gone.");
            return;
        };
        let (start_directory, local_directory, file_column_widths) = self
            .core
            .get_profile_preferences(&live.profile.name)
            .map(|(_, preferences)| {
                (
                    preferences.services.sftp_start_directory,
                    preferences.sftp.local_directory,
                    preferences.sftp.file_column_widths,
                )
            })
            .unwrap_or_default();
        let (local_directory, start_directory) = folders.unwrap_or((local_directory, start_directory));
        let (session_id, session) = if crate::core::sudo::is_root_id(session_id) {
            match self.core.open_as_root(session_id) {
                Ok(opened) => opened,
                Err(error) => { self.log(LogLevel::Error, error); return; }
            }
        } else { (session_id, live.session.clone()) };
        let tab = SftpTab::open_for_profile(
            self.core.clone(),
            self.core.runtime(),
            ctx.clone(),
            session,
            session_id,
            live.profile.name.clone(),
            live.label(),
            start_directory,
            local_directory,
            file_column_widths,
            self.core.transfers().clone(),
            self.channel_log("SFTP"),
        );
        self.open_window(ctx, live.label(), SessionView::Sftp(Box::new(tab)));
    }

    /// The folder in the file window that is open already, or in a new one.
    fn show_folder(&mut self, ctx: &egui::Context, session_id: u64, directory: String) {
        let found = self.windows.iter_mut().find_map(|w| match &mut w.view {
            SessionView::Sftp(tab) if tab.session_id == session_id => { tab.show_folder(directory.clone()); Some((w.viewport, w.detached)) }
            _ => None,
        });
        match found {
            Some((viewport, true)) => ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus),
            Some((viewport, false)) => self.activate_workspace(ctx, Some(viewport)),
            None => {
                let local = self.core.session(session_id).and_then(|live| self.core.get_profile_preferences(&live.profile.name).ok()).map(|(_, p)| p.sftp.local_directory).unwrap_or_default();
                self.open_sftp_in(ctx, session_id, Some((local, directory)));
            }
        }
    }

    fn open_rdp(&mut self, ctx: &egui::Context, session_id: u64) {
        let Some(live) = self.core.session(session_id) else {
            self.log(LogLevel::Error, "That session is gone.");
            return;
        };
        let (local_port, params, endpoint) = {
            let mut desktops = crate::core::lock(&live.desktop);
            let Some(d) = desktops.iter_mut().find(|d| d.native.is_some()) else {
                self.log(
                    LogLevel::Error,
                    "No native RDP target available for this session.",
                );
                return;
            };
            let endpoint = if d.owner == live.profile.name { live.label() } else { d.owner.clone() };
            (d.local_port, d.native.take().unwrap(), endpoint)
        };
        let tab = match RdpTab::connect(
            ctx,
            session_id,
            "127.0.0.1",
            local_port,
            &params.username,
            &params.password,
            params.width,
            params.height,
        ) {
            Ok(tab) => tab,
            Err(e) => {
                self.log(LogLevel::Error, format!("Native RDP connect failed: {e}"));
                return;
            }
        };
        self.open_window(ctx, endpoint, SessionView::Rdp(Box::new(tab)));
    }

    fn open_vnc_addr(&mut self, ctx: &egui::Context, host: &str, port: u16, password: &str) {
        let session_id = NATIVE_SESSION_BASE + self.window_serial + 1;
        let tab = match VncTab::connect(ctx, session_id, host, port, password, 1280, 800) {
            Ok(tab) => tab,
            Err(e) => {
                self.log(LogLevel::Error, format!("VNC connect failed: {e}"));
                return;
            }
        };
        self.open_window(
            ctx,
            format!("{host}:{port}"),
            SessionView::Vnc(Box::new(tab)),
        );
    }

    fn open_rdp_addr(
        &mut self,
        ctx: &egui::Context,
        host: &str,
        port: u16,
        username: &str,
        password: &str,
        (width, height): (u16, u16),
    ) {
        let session_id = NATIVE_SESSION_BASE + self.window_serial + 1;
        let tab = match RdpTab::connect(ctx, session_id, host, port, username, password, width, height)
        {
            Ok(tab) => tab,
            Err(e) => {
                self.log(LogLevel::Error, format!("RDP connect failed: {e}"));
                return;
            }
        };
        self.open_window(ctx, if username.is_empty() { format!("{host}:{port}") } else { format!("{username}@{host}:{port}") }, SessionView::Rdp(Box::new(tab)));
    }

    fn open_vnc_tunnel(&mut self, ctx: &egui::Context, session_id: u64) {
        let Some(live) = self.core.session(session_id) else {
            self.log(LogLevel::Error, "That session is gone.");
            return;
        };
        let (local_port, params) = {
            let mut desktops = crate::core::lock(&live.desktop);
            let Some(d) = desktops.iter_mut().find(|d| d.vnc.is_some()) else {
                self.log(LogLevel::Error, "No native VNC target available for this session.");
                return;
            };
            (d.local_port, d.vnc.take().unwrap())
        };
        let endpoint = live.label();
        let tab = match VncTab::connect(
            ctx,
            session_id,
            "127.0.0.1",
            local_port,
            &params.password,
            params.width,
            params.height,
        ) {
            Ok(tab) => tab,
            Err(e) => {
                self.log(LogLevel::Error, format!("Native VNC connect failed: {e}"));
                return;
            }
        };
        self.open_window(ctx, endpoint, SessionView::Vnc(Box::new(tab)));
    }

    fn live_session_for(&self, name: &str) -> Option<Arc<LiveSession>> {
        self.core
            .sessions()
            .into_iter()
            .find(|session| session.profile.name == name && !session.session.is_closed())
    }

    fn open_profile_window(&mut self, ctx: &egui::Context, name: &str, kind: WindowKind) {
        let needs_ssh = matches!(kind, WindowKind::Terminal | WindowKind::Sftp | WindowKind::RootSftp | WindowKind::System);
        if needs_ssh {
            if let Some(live) = self.live_session_for(name) {
                match kind {
                    WindowKind::Terminal => self.open_terminal(ctx, live.id),
                    WindowKind::Sftp => self.open_sftp(ctx, live.id),
                    WindowKind::RootSftp => self.open_sftp(ctx, crate::core::sudo::root_id(live.id)),
                    _ => self.open_system(ctx, live.id),
                }
                return;
            }
            if self.pending_connects.iter().any(|p| p == name) {
                self.log(LogLevel::Info, format!("{name}: still connecting, try again once it is connected."));
                return;
            }
            self.pending_connects.push(name.to_string());
            self.reload_profiles();
        }
        let core = self.core.clone();
        let name = name.to_string();
        self.core.runtime().spawn(async move {
            let result = core.open_profile_window(&name, kind).await;
            if let Err(e) = &result {
                core.error(format!("{name}: {e}"));
            }
            if needs_ssh {
                core.notify(UiEvent::ConnectFinished {
                    profile: name,
                    success: result.is_ok(),
                });
            }
        });
    }

    fn open_remote_unlock_from_profile(&mut self) {
        let Some(name) = self.form.original.clone() else {
            self.log(LogLevel::Error, "Open a profile first, then use Remote unlock.");
            return;
        };
        let core = self.core.clone();
        self.core.runtime().spawn(async move {
            match audit::observe(
                core.remote_unlock(&name).await,
                "gui",
                "remote_unlock",
                file!(),
                line!(),
            ) {
                Ok(text) => core.notify(UiEvent::Notice {
                    text: format!("{name}: LUKS unlocked via Dropbear.{text}"),
                    error: false,
                }),
                Err(e) => core.error(format!("Remote unlock failed for {name}: {e}")),
            }
        });
    }

    fn open_mosh(&mut self, ctx: &egui::Context, session_id: u64) {
        let Some(session) = self
            .core
            .mosh_sessions()
            .into_iter()
            .find(|s| s.id == session_id)
        else {
            self.log(LogLevel::Error, "Mosh session is gone.");
            return;
        };
        let endpoint = session.profile.clone();
        let source = crate::link::Mosh::new(&self.core, session);
        self.open_link(ctx, endpoint.clone(), endpoint, Box::new(source));
    }

    fn open_serial(&mut self, ctx: &egui::Context, profile: &str, path: &str, config: &str) {
        let config = match config.parse::<brossh_serial::Config>() {
            Ok(c) => c,
            Err(e) => {
                self.log(LogLevel::Error, format!("Invalid serial config: {e}"));
                return;
            }
        };
        let label = if profile.is_empty() { path } else { profile };
        self.open_link(ctx, label.to_owned(), profile.to_owned(), Box::new(crate::link::Serial::new(path, config)));
    }

    /// The Login page may show this profile. It must not save older settings over these.
    fn take_winrm(&mut self, name: &str) {
        let Ok((revision, saved)) = self.core.get_profile_preferences(name) else { return };
        for page in [&mut self.form, &mut self.baseline] {
            if page.original.as_deref() == Some(name) { page.take_winrm(revision, &saved.winrm); }
            for login in &mut page.logins {
                if login.original.as_deref() == Some(name) { login.take_winrm(revision, &saved.winrm); }
            }
        }
    }

    fn open_winrm(&mut self, ctx: &egui::Context, target: crate::winrm_view::WinrmTarget) {
        let profile = target.profile.clone();
        self.open_link(ctx, profile.clone(), profile, Box::new(crate::winrm_view::Winrm::new(&self.core, target)));
    }

    fn open_telnet(&mut self, ctx: &egui::Context, profile: &str, host: &str, port: u16) {
        let label = if profile.is_empty() { format!("{host}:{port}") } else { profile.to_owned() };
        self.open_link(ctx, label, profile.to_owned(), Box::new(crate::link::Telnet::new(host, port)));
    }

    fn open_link(&mut self, ctx: &egui::Context, label: String, profile: String, source: Box<dyn crate::link::LinkSource>) {
        let (tab, error) = self.make_link(ctx, profile, source, None);
        if let Some(tab) = tab { self.open_window(ctx, label, SessionView::Terminal(Box::new(tab))); }
        if let Some(error) = error { self.log(LogLevel::Error, error); }
    }

    /// A terminal like that of SSH on another connection. `previous` is the one it takes the place of.
    fn make_link(&self, ctx: &egui::Context, profile: String, source: Box<dyn crate::link::LinkSource>, previous: Option<&TerminalTab>) -> (Option<TerminalTab>, Option<String>) {
        let saved = Some(&profile).filter(|name| !name.is_empty());
        let preferences = saved.and_then(|name| self.core.get_profile_preferences(name).ok()).map(|(_, preferences)| preferences.terminal)
            .or_else(|| previous.map(|tab| tab.preferences().clone())).unwrap_or_default();
        let term_size = saved.and_then(|name| self.core.profile(name).ok()).map(|p| (p.terminal.columns, p.terminal.rows)).filter(|size| size.0 > 0 && size.1 > 0)
            .unwrap_or((self.settings.default_cols, self.settings.default_rows));
        let protected = self.protected.contains(&profile);
        // The tab itself says why it could not connect.
        let (core, kind) = (self.core.clone(), source.label());
        let on_open: Box<dyn FnOnce(Result<(), String>) + Send> = Box::new(move |opened| core.info(match opened {
            Ok(()) => format!("{kind} connected."),
            Err(error) => format!("{kind} is not connected: {error}"),
        }));
        let settings = crate::terminal::LinkSettings { profile, term_size, preferences, snippets: self.settings.snippets.clone() };
        match TerminalTab::open_link(self.core.runtime(), ctx.clone(), source, settings, on_open, self.broadcast_input.clone(), previous) {
            Ok(mut tab) => { tab.register(&self.core); tab.set_protected(protected); (Some(tab), None) }
            Err(error) => (None, Some(error)),
        }
    }

    /// Connect a pane that is not over SSH again, in its place.
    fn reconnect_link(&mut self, ctx: &egui::Context, viewport: egui::ViewportId, pane: u64) {
        let Some(at) = self.windows.iter().position(|w| w.viewport == viewport) else { return; };
        let mut windows = std::mem::take(&mut self.windows);
        let window = &mut windows[at];
        let made = window.pane_mut(pane).and_then(|old| {
            let source = old.take_link()?;
            Some((source.address(), self.make_link(ctx, old.profile().to_owned(), source, Some(old))))
        });
        if let Some((address, (tab, error))) = made {
            if let Some(tab) = tab {
                // Another address may have been entered.
                if pane == 0 && tab.profile().is_empty() { window.endpoint = address; }
                window.continue_pane(pane, tab);
            }
            if let Some(error) = error { self.log(LogLevel::Error, error); }
        }
        self.windows = windows;
    }

    fn channel_log(&self, kind: &'static str) -> Box<dyn FnOnce(Result<(), String>) + Send> {
        let core = self.core.clone();
        Box::new(
            move |r| match audit::observe(r, "gui", "channel_log", file!(), line!()) {
                Ok(()) => core.info(format!("{kind} channel opened.")),
                Err(e) => core.error(format!("{kind} channel failed to open: {e}")),
            },
        )
    }

    fn open_remote_desktop(&mut self, profile: &str, other: Option<vault_core::RdpComputer>) {
        let core = self.core.clone();
        let profile = profile.to_string();
        self.core.runtime().spawn(async move {
            match audit::observe(
                core.remote_desktop_native(&profile, other.as_ref()).await,
                "gui",
                "open_remote_desktop",
                file!(),
                line!(),
            ) {
                Ok(text) => core.info(text),
                Err(e) => core.error(e),
            }
        });
    }






    fn reconnect_session(&self, session_id: u64) {
        let core = self.core.clone();
        self.core.runtime().spawn(async move {
            match audit::observe(
                core.reconnect(session_id).await,
                "gui",
                "reconnect_session",
                file!(),
                line!(),
            ) {
                Ok(live) => core.info(format!(
                    "Reconnected {} at {}.",
                    live.label(),
                    live.socket_peer_address
                )),
                Err(error) => {
                    let name = core.session(session_id).map(|s| s.profile.name.clone()).unwrap_or_default();
                    core.error(format!("{name}: reconnect failed: {error}"));
                    core.notify(UiEvent::ReconnectFailed { previous: session_id });
                }
            }
        });
    }

    /// Continue the terminals of `previous` on the new session, in the same tabs and panes.
    fn session_reconnected(&mut self, ctx: &egui::Context, previous: u64, session_id: u64, open_terminal: bool) {
        let Some(live) = self.core.session(session_id) else {
            self.reconnect_failed(previous);
            return;
        };
        if previous != session_id {
            if let Some(old) = self.core.session(previous) {
                let old = old.transcript.lock().unwrap_or_else(|p| p.into_inner());
                live.transcript.lock().unwrap_or_else(|p| p.into_inner()).continue_from(&old);
            }
        }
        let mut in_left_panel = false;
        for window in &mut self.windows {
            if let SessionView::Sftp(tab) = &mut window.view { in_left_panel |= tab.left_reconnected(previous, session_id); }
        }
        let agent_terminal = self.core.agent_terminal_id(previous);
        let panes: Vec<_> = self.windows.iter_mut()
            .flat_map(|w| { let id = w.viewport; w.panes_to_reconnect(previous, session_id).into_iter().map(move |pane| (id, pane)) })
            .collect();
        for &(viewport, pane) in &panes {
            let Some((label, tab)) = self.make_terminal(ctx, session_id, None) else {
                self.reconnect_failed(previous);
                return;
            };
            let hold = self.core.hold_session(session_id);
            let Some(window) = self.windows.iter_mut().find(|w| w.viewport == viewport) else { continue; };
            let terminal = tab.terminal_id().to_owned();
            if let Some(old) = window.continue_pane(pane, tab) {
                if agent_terminal.as_deref() == Some(old.as_str()) {
                    self.core.bind_agent_terminal(session_id, &terminal);
                }
            }
            if window.session_id() == session_id {
                window.endpoint = label;
                window.hold = hold;
            }
        }
        let from_sftp = self.sftp_reconnects.contains(&previous);
        self.sftp_reconnects.retain(|id| *id != previous);
        if panes.is_empty() && open_terminal && !from_sftp && !in_left_panel {
            self.open_terminal(ctx, session_id);
        }
        if previous != session_id {
            self.replaced_sessions.retain(|(_, old)| *old != previous);
            self.replaced_sessions.push((session_id, previous));
            // With "Open SFTP" after login the file manager comes back through that event.
            let after_login = self.core.get_profile_preferences(&live.profile.name)
                .is_ok_and(|(_, preferences)| preferences.options.open_sftp_on_login);
            // The news is over once the connection is back.
            let lost = format!("{}: connection lost", live.profile.name);
            self.popups.retain(|popup| !popup.text.starts_with(&lost));
            if from_sftp && !after_login { self.open_sftp_after_login(ctx, session_id); }
            self.forget_replaced_session(previous);
        }
        self.reload_profiles();
    }

    fn reconnect_failed(&mut self, previous: u64) {
        self.sftp_reconnects.retain(|id| *id != previous);
        for window in &mut self.windows {
            window.for_each_terminal(|t| if t.session_id == previous { t.reconnecting = false; });
            if let SessionView::Sftp(tab) = &mut window.view {
                if crate::core::sudo::connection_of(tab.session_id) == previous { tab.reconnect_failed(); }
            }
        }
    }

    fn forget_replaced_session(&mut self, previous: u64) {
        let mut used = false;
        for window in &mut self.windows {
            used |= window.session_id() == previous;
            if let SessionView::Sftp(tab) = &window.view { used |= tab.left_session() == Some(previous); }
            window.for_each_terminal(|t| used |= t.session_id == previous);
        }
        if !used { self.core.forget_lost_session(previous); }
    }

    /// A file manager opened on login takes the place of the one that lost its connection.
    fn open_sftp_after_login(&mut self, ctx: &egui::Context, session_id: u64) {
        let previous = self.replaced_sessions.iter().position(|(new, _)| *new == session_id)
            .map(|at| self.replaced_sessions.swap_remove(at).1);
        let lost = previous.and_then(|old| self.windows.iter().position(|w| matches!(w.view, SessionView::Sftp(_)) && w.session_id() == old));
        // It is back in the left panel already; a window of its own was not there before.
        if previous.is_some() && lost.is_none() && self.windows.iter().any(|w| matches!(&w.view, SessionView::Sftp(tab) if tab.left_session() == Some(session_id))) { return; }
        let folders = lost.and_then(|at| match &self.windows[at].view { SessionView::Sftp(tab) => Some((tab.folders(), tab.is_root())), _ => None });
        let root = folders.as_ref().is_some_and(|(_, root)| *root);
        self.open_sftp_in(ctx, if root { crate::core::sudo::root_id(session_id) } else { session_id }, folders.map(|(folders, _)| folders));
        let (Some(at), Some(previous)) = (lost, previous) else { return; };
        if self.windows.last().is_none_or(|w| w.session_id() != session_id) { return; }
        let mut opened = self.windows.pop().expect("just opened");
        let window = &mut self.windows[at];
        if let (SessionView::Sftp(tab), SessionView::Sftp(before)) = (&mut opened.view, &mut window.view) { tab.take_left_from(before); }
        (window.view, window.endpoint, window.hold) = (opened.view, opened.endpoint, opened.hold);
        let target = (!window.detached).then_some(window.viewport);
        if target.is_some() { self.activate_workspace(ctx, target); }
        self.forget_replaced_session(previous);
    }


    /// Open a service of a saved profile.
    fn open_service(&mut self, ctx: &egui::Context, name: &str, kind: ServiceKind) {
        if matches!(kind, ServiceKind::Ftps | ServiceKind::Webdav | ServiceKind::Smb) {
            match self.core.service_place(name, kind) {
                Ok(Some(place)) => return self.open_place(ctx, place),
                // The person chooses a share first.
                Ok(None) => {}
                Err(error) => return self.log(LogLevel::Error, format!("{name}: {error}")),
            }
        }
        let (core, name) = (self.core.clone(), name.to_owned());
        self.core.runtime().spawn(async move {
            if let Err(error) = core.open_service(&name, kind).await { core.error(format!("{name}: {} could not be opened: {error}", kind.label())); }
        });
    }

    /// A button of the services on the Login page.
    fn service_action(&mut self, ctx: &egui::Context, at: Option<usize>, action: crate::services_ui::Action) {
        use crate::services_ui::Action;
        match action {
            Action::Link(link) => return self.login_link(ctx, link),
            Action::FindShares => return self.find_smb_shares_on_network(at),
            Action::LogIn if at.is_none() => return self.log_in(),
            Action::LogOut | Action::Abort => {
                let Some(name) = at.map_or(&self.form, |at| &self.form.logins[at]).original.clone() else { return };
                if action == Action::Abort { self.abort_login(&name); }
                else if let Some(live) = self.live_session_for(&name) { self.log_out(&live); }
                return;
            }
            Action::Terminal | Action::Files | Action::LogIn if self.live_session_of(at).is_none() && !self.key_is_ready(at) => return,
            _ => {}
        }
        if self.form.host.trim().is_empty() {
            self.form.focus_host = true;
            self.log(LogLevel::Error, "Enter a host name or address first.");
            return;
        }
        let (opened, ssh) = (self.form.open_service, self.form.open_ssh);
        match self.commit_logins() {
            Ok((name, logins)) => {
                let name = at.map_or(name, |at| logins[at].clone());
                (self.form.open_service, self.form.open_ssh) = (opened, ssh);
                match action {
                    Action::Open(kind) => self.open_service(ctx, &name, kind),
                    Action::Files => self.open_profile_window(ctx, &name, WindowKind::Sftp),
                    Action::LogIn => self.connect(&name, None),
                    _ => self.open_profile_window(ctx, &name, WindowKind::Terminal),
                }
            }
            Err(error) => self.log(LogLevel::Error, format!("Could not save the profile: {error}")),
        }
    }

    fn connect(&mut self, name: &str, policy: Option<HostKeyPolicy>) {
        // A server without SSH: its first service is what there is to connect to.
        if !self.core.uses_ssh(name) {
            if let Some(service) = self.core.get_profile_preferences(name).ok().and_then(|(_, p)| p.services().first().copied()) {
                self.core.notify(UiEvent::OpenService { profile: name.to_owned(), service });
                return;
            }
            if let Some(login) = self.core.logins_of(name).first() { return self.connect(login, policy); }
        }
        if self.pending_connects.iter().any(|p| p == name) {
            return;
        }
        self.pending_connects.push(name.to_string());
        self.reload_profiles();
        let core = self.core.clone();
        let name = name.to_string();
        let task_name = name.clone();
        self.connect_tasks.retain(|(_, h)| !h.is_finished());
        let handle = self.core.runtime().spawn(async move {
            let success = match audit::observe(
                core.login(&name, policy).await,
                "gui",
                "connect",
                file!(),
                line!(),
            ) {
                Ok(live) => {
                    core.info(format!(
                        "Connected {} at {}.",
                        live.label(),
                        live.socket_peer_address
                    ));
                    true
                }
                Err(e) => {
                    core.error(format!("{name}: {e}"));
                    false
                }
            };
            core.notify(UiEvent::ConnectFinished {
                profile: name,
                success,
            });
        });
        self.connect_tasks.push((task_name, handle));
    }





    fn abort_login(&mut self, name: &str) {
        if let Some(attempt) = self.core.attempt_for(name) {
            self.core.cancel_attempt(attempt);
            return;
        }
        for (_, h) in self.connect_tasks.iter().filter(|(n, _)| n == name) {
            h.abort();
        }
        self.connect_tasks.retain(|(n, _)| n != name);
        self.pending_connects.retain(|p| p != name);
        self.log(LogLevel::Info, "Login aborted.");
    }

    fn log_out(&mut self, live: &LiveSession) {
        if self.asks_about_way_back(Leaving::Session(live.id)) { return; }
        if self.settings.logout_behavior == crate::settings::LogoutBehavior::PromptIfConnected {
            self.logout_confirmation = Some(live.id);
        } else {
            self.log_out_session(live.id, &live.profile.name);
        }
    }

    fn log_out_session(&self, id: u64, profile: &str) {
        let core = self.core.clone();
        let profile = profile.to_owned();
        self.core.runtime().spawn(async move {
            if let Err(e) = audit::observe(
                core.close_session(id).await,
                "gui",
                "log_out_session",
                file!(),
                line!(),
            ) {
                core.error(format!("Could not disconnect '{profile}': {e}"));
            }
        });
    }

    /// What a disconnection ends, in words, and how many transfers wait for the next connection.
    fn stops_with(&self, id: u64) -> (Vec<String>, usize) {
        let (mut terminals, mut busy, mut files, mut other) = (0, 0, 0, 0);
        for window in self.windows.iter().filter(|w| w.session_id() == id) {
            match &window.view {
                SessionView::Terminal(_) => {
                    terminals += usize::from(window.pane_count());
                    busy += window.busy_terminals();
                }
                SessionView::Sftp(_) => files += 1,
                _ => other += 1,
            }
        }
        let mut lines = Vec::new();
        if terminals > 0 {
            let running = match busy { 0 => String::new(), 1 => tr(", a command is still running in one of them").into(), n => tr!(", commands are still running in {n} of them", n) };
            let running = if terminals == 1 && busy == 1 { tr(", a command is still running in it").into() } else { running };
            lines.push(format!("{}{running}", tr!("{n} terminal" | "{n} terminals" % terminals)));
        }
        files += self.windows.iter().filter(|w| w.session_id() != id && matches!(&w.view, SessionView::Sftp(tab) if tab.left_session() == Some(id))).count();
        if files > 0 { lines.push(tr!("{n} file window" | "{n} file windows" % files)); }
        if other > 0 { lines.push(tr!("{n} other window" | "{n} other windows" % other)); }
        if let Some(live) = self.core.sessions().into_iter().find(|s| s.id == id) {
            for forward in crate::core::lock(&live.forwards).iter() {
                let crate::core::ForwardState::Running(handle) = &forward.state else { continue; };
                let used = match handle.active_connections() { 0 => String::new(), n => tr!(", in use by {}", tr!("{n} connection" | "{n} connections" % n as usize)) };
                lines.push(tr!("Tunnel {}{used}", handle.description(), used));
            }
            let mounts = crate::core::lock(&live.mounts).len();
            if mounts > 0 { lines.push(tr!("{n} network drive" | "{n} network drives" % mounts)); }
            for drive in self.core.drives().iter().filter(|d| d.session_id == id) { lines.push(tr!("Drive {}: of Windows", drive.letter)); }
            let copies = crate::core::lock(&live.working_copies).iter().filter(|copy| copy.edit).count();
            if copies > 0 { lines.push(tr!("Uploading what you save in {}", tr!("{n} file opened for editing" | "{n} files opened for editing" % copies))); }
        }
        let root = crate::core::sudo::root_id(id);
        let waiting = self.core.transfers().jobs().iter().filter(|job| (job.uses(id) || job.uses(root)) && !job.state.finished()).count();
        (lines, waiting)
    }

    fn logout_confirmation_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.logout_confirmation else {
            return;
        };
        let Some(profile_name) = self
            .core
            .sessions()
            .into_iter()
            .find(|s| s.id == id)
            .map(|s| s.profile.name.clone())
        else {
            self.logout_confirmation = None;
            return;
        };
        let (stops, goes_on) = self.stops_with(id);
        let dialog = crate::dialogs::Dialog::new(tr("Confirm logout")).id(egui::Id::unique(("logout-confirmation", id))).modal().show(ctx, |ui| {

            ui.label(tr!("Disconnect the active connection to '{profile_name}'?", profile_name));
            if !stops.is_empty() {
                ui.add_space(4.0);
                ui.strong(tr("This stops too:"));
                for line in &stops { ui.label(format!("•  {line}")); }
            }
            if goes_on > 0 { ui.weak(tr!("{n} transfer is not finished. They go on when you connect again." | "{n} transfers are not finished. They go on when you connect again." % goes_on)); }
            ui.add_space(8.0);
            crate::dialogs::footer(ui, |ui| {
                if crate::automation::named(ui.add(crate::dialogs::danger(ui, crate::icons::SIGN_OUT, tr("Disconnect"))), "logout.submit").clicked() {
                    self.logout_confirmation = None;
                    self.log_out_session(id, &profile_name);
                }
                if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "logout.cancel").clicked() {
                    self.logout_confirmation = None;
                }
            });
        });
        if dialog.should_close() { self.logout_confirmation = None; }
    }

    fn exit(&mut self, ctx: &egui::Context) {
        if !self.asks_about_way_back(Leaving::App) { self.close_app(ctx); }
    }

    /// The servers that undo changes soon, when nothing here would show it any more.
    fn way_backs_left(&self, leaving: Leaving) -> Vec<(String, crate::core::way_back::View)> {
        let mut open = self.core.open_way_backs();
        if open.is_empty() { return open; }
        let terminals = || self.windows.iter().filter_map(|w| match &w.view { SessionView::Terminal(tab) if tab.link().is_none() => Some((w.viewport, tab)), _ => None });
        match leaving {
            Leaving::App => {}
            Leaving::Tab(id) => {
                // A shell that has ended closes its tab without a question.
                let name = terminals().find(|(viewport, tab)| *viewport == id && !tab.wants_close()).map(|(_, tab)| tab.profile());
                let other = terminals().any(|(viewport, tab)| viewport != id && Some(tab.profile()) == name);
                open.retain(|(server, _)| Some(server.as_str()) == name && !other);
            }
            Leaving::Session(id) => {
                let sessions = self.core.sessions();
                let name = sessions.iter().find(|live| live.id == id).map(|live| live.profile.name.as_str());
                let other = sessions.iter().any(|live| live.id != id && !live.session.is_closed() && Some(live.profile.name.as_str()) == name);
                open.retain(|(server, _)| Some(server.as_str()) == name && !other);
            }
        }
        open
    }

    /// Whether the person has to decide about a way back first.
    fn asks_about_way_back(&mut self, leaving: Leaving) -> bool {
        if self.way_backs_left(leaving).is_empty() { return false; }
        if self.leaving.as_ref().is_none_or(|(now, _)| *now != leaving) {
            self.leaving = Some((leaving, Vec::new()));
            // The window can be hidden, or behind the one with the tab.
            self.core.notify(UiEvent::ShowWindow);
        }
        true
    }

    fn way_back_question(&mut self, ctx: &egui::Context) {
        let Some((leaving, mut kept)) = self.leaving.take() else { return };
        let open = self.way_backs_left(leaving);
        match crate::way_back_ui::ask_before_leaving(ctx, &self.core, leaving, &open, &mut kept) {
            Left::Waiting => self.leaving = Some((leaving, kept)),
            Left::Stay => {}
            Left::Leave => match leaving {
                Leaving::App => self.close_app(ctx),
                Leaving::Tab(id) => {
                    let previous_tabs = self.workspace_tabs();
                    self.windows.retain(|w| w.viewport != id);
                    self.reconcile_workspace(ctx, &previous_tabs);
                }
                Leaving::Session(id) => {
                    if self.settings.logout_behavior == crate::settings::LogoutBehavior::PromptIfConnected { self.logout_confirmation = Some(id); }
                    else if let Some(live) = self.core.session(id) { self.log_out_session(id, &live.profile.name); }
                }
            },
        }
    }

    fn close_app(&mut self, ctx: &egui::Context) {
        if self.form.differs_from(&self.baseline) {
            self.dirty_close_confirmation = true;
            return;
        }
        self.allow_close = true;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
    }

    fn dirty_close_window(&mut self, ctx: &egui::Context) {
        if !self.dirty_close_confirmation {
            return;
        }
        let dialog = crate::dialogs::Dialog::new(tr("Unsaved profile changes")).id(egui::Id::unique("unsaved-profile-close")).modal().show(ctx, |ui| {

            ui.label(tr("This profile has edits that are not saved. Save them before closing?"));
            ui.add_space(8.0);
            crate::dialogs::footer(ui, |ui| {
                if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::SAVE, tr("Save and close"))), "app.dirty_close_window.save_and_close").clicked() {
                    match audit::observe(
                        self.commit_form(),
                        "gui",
                        "dirty_close_window",
                        file!(),
                        line!(),
                    ) {
                        Ok(_) => {
                            self.dirty_close_confirmation = false;
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(error) => {
                            self.log(LogLevel::Error, format!("Profile was not saved: {error}"))
                        }
                    }
                }
                if crate::automation::named(ui.add(crate::dialogs::danger(ui, crate::icons::TRASH, tr("Discard changes"))), "app.dirty_close_window.discard_changes").clicked() {
                    self.dirty_close_confirmation = false;
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Keep editing"))), "app.dirty_close_window.keep_editing").clicked() {
                    self.dirty_close_confirmation = false;
                }
            });
        });
        if dialog.should_close() { self.dirty_close_confirmation = false; }
    }

    fn load_profile(&mut self, name: &str) {
        if self.edit_stored(name) {
            self.log(LogLevel::Info, format!("Loaded profile '{name}'."));
        }
    }


    fn edit_stored(&mut self, name: &str) -> bool {
        // One of its logins stands for the server.
        let name = self.core.logins().remove(name).unwrap_or_else(|| name.to_owned());
        let Some(mut form) = self.stored_form(&name) else {
            self.log(
                LogLevel::Error,
                format!("Profile '{name}' no longer exists."),
            );
            return false;
        };
        for login in self.core.logins_of(&name) {
            form.logins.extend(self.stored_form(&login).map(|login| ProfileForm { is_login: true, ..login }));
        }
        self.form = form;
        self.baseline = self.form.clone();
        true
    }


    fn stored_form(&self, name: &str) -> Option<ProfileForm> {
        let mut form = ProfileForm::edit(self.profiles.iter().find(|p| p.name == name)?);
        if let Ok((revision, preferences)) = self.core.get_profile_preferences(name) {
            form.preferences_revision = revision;
            form.preferences = preferences;
        }
        form.password_stored = self.core.has_stored_password(name);
        form.store_password = form.password_stored;
        form.rdp_password_stored = self.core.has_rdp_password(name);
        form.vnc_password_stored = self.core.has_vnc_password(name);
        form.smb_password_stored = self.core.has_smb_password(name);
        let saved = self.core.service_passwords(name);
        form.ftps_password_stored = saved.contains(&ServiceKind::Ftps);
        form.webdav_password_stored = saved.contains(&ServiceKind::Webdav);
        form.winrm_password_stored = saved.contains(&ServiceKind::Winrm);
        form.sudo_password_stored = self.core.has_sudo_password(name);
        Some(form)
    }

    fn stored_name(&self) -> String {
        match (self.form.name.trim(), self.form.host.trim()) {
            ("", "") => tr("Default profile"),
            ("", host) => host,
            (name, _) => name,
        }
        .to_string()
    }

    fn resolved_form(&self) -> Result<ProfileForm, String> {
        let mut form = self.form.clone();
        form.name = self.stored_name();
        let (candidate, _) =
            audit::observe(form.to_profile(), "gui", "resolved_form", file!(), line!())?;
        if form.original.is_some() {
            return Ok(form);
        }
        let matches: Vec<_> = self
            .profiles
            .iter()
            .filter(|p| p.identity_key() == candidate.identity_key()
                // Without a user the address alone says which server it is.
                || candidate.user.is_empty() && p.user.is_empty() && self.form.name.trim().is_empty() && !self.logins.contains_key(&p.name)
                    && p.port == candidate.port && vault_core::canonical_host(&p.host) == vault_core::canonical_host(&candidate.host))
            .collect();
        if self
            .profiles
            .iter()
            .any(|p| p.name == form.name && p.identity_key() != candidate.identity_key())
        {
            return audit::observe(Err(tr!("Profile '{}' already belongs to a different host identity. Choose another name.", form.name)), "gui", "resolved_form", file!(), line!());
        }
        let Some(matched) = matches.first() else {
            return Ok(form);
        };
        if let Some(server) = self.logins.get(&matched.name) { return Err(tr!("{} on this server is already saved, as a login of '{server}'", candidate.user, server)); }
        if self.form.name.trim().is_empty() {
            form.name = matched.name.clone();
        }
        form.original = Some(matched.name.clone());
        let (revision, preferences) = audit::observe(
            self.core.get_profile_preferences(&matched.name),
            "gui",
            "resolved_form",
            file!(),
            line!(),
        )?;
        form.preferences_revision = revision;
        // It is the same server: what it has already stays, what was entered now comes on top.
        let services = form.preferences.services();
        let without_ssh = std::mem::take(&mut form.preferences.login.without_ssh) && preferences.login.without_ssh;
        let mut entered = form.preferences.clone();
        for kind in &services { entered.remove_service(*kind); }
        if entered == ProfileForm::new(&self.settings).preferences {
            let entered = std::mem::replace(&mut form.preferences, preferences);
            for kind in services { form.preferences.take_service(kind, &entered); }
        } else {
            for kind in preferences.services().into_iter().filter(|kind| !services.contains(kind)) { form.preferences.take_service(kind, &preferences); }
        }
        form.preferences.login.without_ssh = without_ssh;
        audit::observe(Ok(form), "gui", "resolved_form", file!(), line!())
    }



    fn login_blocker(&self) -> Option<String> {
        let e = audit::observe(
            self.resolved_form().err(),
            "gui",
            "login_blocker",
            file!(),
            line!(),
        )?;
        let mut chars = e.chars();
        let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
        Some(format!("{}{}.", first.unwrap_or_default(), chars.as_str()))
    }





    fn commit_form(&mut self) -> Result<String, String> { self.commit_logins().map(|(name, _)| name) }

    /// Save the server and its other logins. The names of these come in the order of the form,
    /// empty for one that was deleted.
    fn commit_logins(&mut self) -> Result<(String, Vec<String>), String> {
        let resolved = audit::observe(
            self.resolved_form().inspect_err(|error| {
                self.form.error = Some(error.clone());
            }),
            "profile",
            "commit_form",
            file!(),
            line!(),
        )?;
        let name = resolved.name.clone();
        if self.form.original.is_some() && !self.form.differs_from(&self.baseline) {
            let logins = self.form.logins.iter().map(|login| login.original.clone().unwrap_or_default()).collect();
            return Ok((name, logins));
        }
        self.check_logins(&resolved).inspect_err(|error| self.form.error = Some(error.clone()))?;
        let mut form = resolved;
        let logins = std::mem::take(&mut form.logins);
        for login in &mut self.form.logins { zeroize_passwords(login); }
        let original = form.original.clone();
        let renamed = original.clone().filter(|old| *old != name);
        if original.is_none() {
            form.preferences_revision = 0;
        }
        if self.form.original.is_none() || self.form.differs_itself(&self.baseline) { self.write_form(&mut form)?; }
        if let Some(old) = renamed { self.profile_renamed(&old, &name); }
        let (mut names, mut left, mut failed) = (Vec::new(), Vec::new(), None);
        for mut login in logins {
            if failed.is_some() { left.push(login); continue; }
            match self.write_login(&form, &mut login) {
                Ok(written) => names.push(written),
                Err(error) => { failed = Some(error); left.push(login); }
            }
        }
        self.reload_profiles();
        self.edit_stored(&name);
        // What could not be saved stays on the page.
        for login in left {
            match self.form.logins.iter_mut().find(|saved| login.original.is_some() && saved.original == login.original) {
                Some(place) => *place = login,
                None => self.form.logins.push(login),
            }
        }
        match failed {
            Some(error) => Err(error),
            None => Ok((name, names)),
        }
    }

    /// What would keep the other logins from being saved, before anything is written.
    fn check_logins(&self, server: &ProfileForm) -> Result<(), String> {
        let mut seen = Vec::new();
        if server.preferences.uses_ssh(&server.user) { seen.push(server.to_profile()?.0.identity_key()); }
        let own: Vec<_> = server.logins.iter().chain([server]).filter_map(|form| form.original.as_deref()).collect();
        for login in server.logins.iter().filter(|login| !login.removed) {
            let mut login = login.clone();
            (login.host, login.name) = (server.host.clone(), "login".into());
            let (profile, _) = login.to_profile()?;
            zeroize_passwords(&mut login);
            if login.preferences.login.without_ssh { continue; }
            if profile.user.is_empty() { return Err(tr("Enter a user for every SSH login").into()); }
            let identity = profile.identity_key();
            if seen.contains(&identity) { return Err(tr!("SSH for {} is on this page twice", profile.user)); }
            if let Some(other) = self.profiles.iter().find(|p| !own.contains(&p.name.as_str()) && p.identity_key() == identity) {
                return Err(tr!("SSH for {} on this server is already saved as '{}'. Delete that one first", profile.user, other.name));
            }
            seen.push(identity);
        }
        Ok(())
    }

    /// Save or delete one of the other logins. Its name, empty if it is gone.
    fn write_login(&mut self, server: &ProfileForm, login: &mut ProfileForm) -> Result<String, String> {
        let original = login.original.clone();
        if login.removed {
            if let Some(name) = &original { self.core.delete_profile(name)?; }
            return Ok(String::new());
        }
        let taken: Vec<_> = self.core.profiles()?.into_iter().map(|p| p.name).collect();
        let name = crate::services_ui::login_name(&server.name, login, |name| taken.iter().any(|n| n == name));
        let saved = self.baseline.logins.iter().find(|saved| original.is_some() && saved.original == original);
        if saved.is_some_and(|saved| !login.differs_itself(saved)) && login.host == server.host && original.as_ref() == Some(&name) { return Ok(name); }
        login.host = server.host.clone();
        login.name = name.clone();
        login.preferences.login.server = Some(server.name.clone());
        // Saving the server may have written the settings of its logins.
        login.preferences_revision = match &original { Some(name) => self.core.get_profile_preferences(name)?.0, None => 0 };
        let mut copy = login.clone();
        if let Err(error) = self.write_form(&mut copy) {
            // Half of a new one would be in the way of the next attempt.
            if original.is_none() { let _ = self.core.delete_profile(&name); }
            return Err(error);
        }
        zeroize_passwords(login);
        if let Some(old) = original.filter(|old| *old != name) { self.profile_renamed(&old, &name); }
        Ok(name)
    }

    /// The other logins are named after their server.
    fn rename_logins(&mut self, server: &str) {
        for old in self.core.logins_of(server) {
            let Some(form) = self.stored_form(&old) else { continue };
            let name = crate::services_ui::login_name(server, &form, |name| self.profiles.iter().any(|p| p.name == name));
            if name == old { continue; }
            let renamed = self.core.profile(&old).and_then(|profile| self.core.save_profile(Profile { name: name.clone(), ..profile }, None, Some(&old)));
            match renamed {
                Ok(()) => self.profile_renamed(&old, &name),
                Err(error) => self.log(LogLevel::Error, format!("Could not rename '{old}': {error}")),
            }
        }
    }

    /// Write one profile with its settings and passwords.
    fn write_form(&self, form: &mut ProfileForm) -> Result<(), String> {
        let (name, original) = (form.name.clone(), form.original.clone());
        let result = form.to_profile().and_then(|(p, pw)| {
            let uses_password = matches!(
                p.auth_method,
                AuthMethod::Password | AuthMethod::KeyboardInteractive
            );
            audit::observe(
                self.core
                    .save_profile(p, pw.as_deref(), original.as_deref()),
                "profile",
                "commit_form",
                file!(),
                line!(),
            )?;
            if uses_password && !form.store_password {
                audit::observe(
                    self.core.forget_password(&name),
                    "profile",
                    "commit_form",
                    file!(),
                    line!(),
                )?;
            }
            audit::observe(
                self.core.save_profile_preferences(
                    &name,
                    form.preferences_revision,
                    &form.preferences,
                ),
                "profile",
                "commit_form",
                file!(),
                line!(),
            )?;


            if !form.preferences.rdp.remember_login {
                audit::observe(
                    self.core.set_rdp_password(&name, ""),
                    "profile",
                    "commit_form",
                    file!(),
                    line!(),
                )?;
            } else if !form.rdp_password.is_empty() {
                audit::observe(
                    self.core.set_rdp_password(&name, &form.rdp_password),
                    "profile",
                    "commit_form",
                    file!(),
                    line!(),
                )?;
            }
            if !form.preferences.vnc.remember_login {
                audit::observe(
                    self.core.set_vnc_password(&name, ""),
                    "profile",
                    "commit_form",
                    file!(),
                    line!(),
                )?;
            } else if !form.vnc_password.is_empty() {
                audit::observe(
                    self.core.set_vnc_password(&name, &form.vnc_password),
                    "profile",
                    "commit_form",
                    file!(),
                    line!(),
                )?;
            }
            if !form.preferences.smb.remember_login {
                audit::observe(
                    self.core.set_smb_password(&name, ""),
                    "profile",
                    "commit_form",
                    file!(),
                    line!(),
                )?;
            } else if !form.smb_password.is_empty() {
                audit::observe(
                    self.core.set_smb_password(&name, &form.smb_password),
                    "profile",
                    "commit_form",
                    file!(),
                    line!(),
                )?;
            }
            for (kind, remember, password) in [
                (ServiceKind::Ftps, form.preferences.ftps.remember_login, &form.ftps_password),
                (ServiceKind::Webdav, form.preferences.webdav.remember_login, &form.webdav_password),
                (ServiceKind::Winrm, form.preferences.winrm.remember_login, &form.winrm_password),
            ] {
                if !remember { self.core.set_service_password(&name, kind, "")?; }
                else if !password.is_empty() { self.core.set_service_password(&name, kind, password)?; }
            }
            if form.forget_sudo_password || !form.sudo_password.is_empty() {
                self.core.set_sudo_password(&name, &form.sudo_password)?;
                form.sudo_password_stored = !form.sudo_password.is_empty();
                form.forget_sudo_password = false;
            }
            Ok(())
        });
        zeroize_passwords(form);
        audit::observe(result, "profile", "commit_form", file!(), line!())
    }

    /// Whether the key for the login is there and open; if not, the person is asked.
    fn key_is_ready(&mut self, at: Option<usize>) -> bool {
        let form = at.map_or(&self.form, |at| &self.form.logins[at]);
        if form.auth == AuthMethod::PublicKey {
            let key_id = form.key_id.clone();
            if !key_id
                .as_deref()
                .is_some_and(|id| self.core.keys().iter().any(|k| k.id == id))
            {
                self.keys_open = true;
                self.log(
                    LogLevel::Warning,
                    "The client key is missing. Import or choose a key before login.",
                );
                return false;
            }
            if let Some(id) = key_id.as_deref() {
                if self.core.key_is_encrypted(id).unwrap_or(false) && !self.core.key_is_unlocked(id)
                {
                    self.key_login =
                        Some((id.to_string(), zeroize::Zeroizing::new(String::new()), None));
                    return false;
                }
            }
        }
        true
    }

    fn log_in(&mut self) {
        if self.form.preferences.uses_ssh(&self.form.user) && !self.key_is_ready(None) { return; }
        if self.form.host.trim().is_empty() {
            self.tab = EditorTab::Login;
            self.form.focus_host = true;
            self.log(LogLevel::Error, "Enter a host name or address first.");
            return;
        }
        if let Some(why) = self.login_blocker() {
            self.log(LogLevel::Error, format!("Cannot log in: {why}"));
            return;
        }
        match audit::observe(self.commit_form(), "gui", "log_in", file!(), line!()) {
            Ok(name) => self.connect(&name, None),
            Err(e) => self.log(LogLevel::Error, format!("Cannot log in: {e}")),
        }
    }

    fn new_profile(&mut self) -> bool {
        if self.form.original.is_none() && !self.form.host.trim().is_empty() {
            self.log(
                LogLevel::Warning,
                "Save or reset the unsaved host before starting another.",
            );
            return false;
        }
        self.form = ProfileForm::new(&self.settings);
        self.baseline = self.form.clone();
        true
    }

    /// A new host with what this one has, apart from address, name, secrets and tunnels.
    fn new_host_like(&mut self, ctx: &egui::Context, name: &str) {
        let Some(from) = self.profiles.iter().find(|p| p.name == name).cloned() else { return };
        let Ok((_, mut preferences)) = self.core.get_profile_preferences(name) else { return };
        self.activate_workspace(ctx, None);
        if self.form.original.is_some() && self.form.differs_from(&self.baseline) {
            self.log(LogLevel::Warning, "Save or reset the current changes before starting another host.");
            return;
        }
        if !self.new_profile() { return; }
        preferences.notes.clear();
        preferences.login.totp_secret.clear();
        preferences.park.connect_on_startup = false;
        // The drive letter is taken already.
        preferences.sftp.drive = "Auto".into();
        let mut form = ProfileForm::edit(&from);
        form.original = None;
        form.name.clear();
        form.host.clear();
        form.forwarding.clear();
        form.preferences = preferences;
        form.focus_host = true;
        self.form = form;
        self.tab = EditorTab::Login;
        self.log(LogLevel::Info, format!("Started a new host with the settings of '{name}'. Passwords and tunnels are not copied."));
    }

    fn start_new_profile(&mut self) {
        if self.form.original.is_some() && self.form.differs_from(&self.baseline) {
            self.log(LogLevel::Warning, "Save or reset the current changes before starting another host.");
            return;
        }
        let before = self.form.original.clone();
        if self.new_profile() {
            self.before_new = before;
            self.park_selection.selected.clear();
            self.form.focus_host = true;
            self.tab = EditorTab::Login;
            self.log(
                LogLevel::Info,
                "Started a new profile — fill in the host to connect.",
            );
        }
    }

    fn reset_profile(&mut self) {
        for form in std::iter::once(&mut self.form).flat_map(|form| { zeroize_passwords(form); form.logins.iter_mut() }) { zeroize_passwords(form); }
        self.form = self.baseline.clone();
    }

    fn profile_action_dialogs(&mut self, ctx: &egui::Context) {
        if let Some((old, mut draft)) = self.rename_request.take() {
            let mut save = false;
            let mut cancel = false;
            let dialog = crate::dialogs::Dialog::new(tr("Rename profile"))
                .id(egui::Id::unique("profile-rename")).modal().show(ctx, |ui| {
                    ui.set_width(340.0);
                    let field = crate::dialogs::field(ui, tr("New name"), |ui, label| {
                        crate::automation::field(ui.text_edit_singleline(&mut draft), "profile_action.name").labelled_by(label)
                    });
                    // The old name is ready to be typed over as soon as the dialog opens.
                    let opened = egui::Id::unique(("profile-rename-focus", &old));
                    let pass = ui.ctx().cumulative_pass_nr();
                    let last = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<u64>(opened), pass));
                    if last + 2 < pass {
                        field.request_focus();
                        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), field.id).unwrap_or_default();
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0), egui::text::CCursor::new(draft.chars().count()))));
                        state.store(ui.ctx(), field.id);
                    }
                    let name = draft.trim();
                    let duplicate = self.profiles.iter().any(|p| p.name == name && name != old);
                    if duplicate { ui.colored_label(ui.visuals().error_fg_color, tr("This name is already in use.")); }
                    let valid = !duplicate && !name.is_empty() && name != old;
                    save = valid && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    crate::dialogs::footer(ui, |ui| {
                        save |= crate::automation::named(ui.add_enabled(valid, crate::dialogs::primary(ui, crate::icons::SAVE, tr("Rename"))), "app.profile_action_dialogs.rename").clicked();
                        cancel = crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "profile_action.cancel").clicked();
                    });
                });
            if cancel || dialog.should_close() { return; }
            if !save {
                self.rename_request = Some((old, draft));
                return;
            }
            let name = draft.trim();
            let result = self.core.profile(&old).and_then(|mut profile| {
                profile.name = name.to_owned();
                self.core.save_profile(profile, None, Some(&old))
            });
            match result {
                Ok(_) => {
                    let files = &mut self.settings.server_park.profile_files;
                    if let Some(path) = files.remove(&old) {
                        files.insert(name.into(), path);
                        self.save_settings();
                    }
                    self.profile_renamed(&old, name);
                    self.rename_logins(name);
                    if self.form.original.as_deref() == Some(&old) {
                        for form in [&mut self.form, &mut self.baseline] {
                            form.original = Some(name.into());
                            if form.name == old { form.name = name.into(); }
                        }
                    }
                    self.reload_profiles();
                    self.log(LogLevel::Info, format!("Renamed '{old}' to '{name}'."));
                }
                Err(error) => self.log(LogLevel::Error, format!("Could not rename '{old}': {error}")),
            }
        }
        if self.delete_request.is_empty() { return; }
        let mut confirm = false;
        let mut cancel = false;
        let single = self.delete_request.len() == 1;
        let dialog = crate::dialogs::Dialog::new(if single { tr("Delete this profile?") } else { tr("Delete these profiles?") })
            .id(egui::Id::unique("profile-delete")).modal().show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(if single { tr("It is removed from the vault together with its saved password. This cannot be undone.") } else { tr("They are removed from the vault together with their saved passwords. This cannot be undone.") });
                egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    for name in &self.delete_request { ui.strong(name); }
                }).anchor(ui, "logout.list");
                crate::dialogs::footer(ui, |ui| {
                    confirm = crate::automation::named(ui.add(crate::dialogs::danger(ui, crate::icons::TRASH, tr("Delete"))), "app.profile_action_dialogs.delete").clicked();
                    cancel = crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "profiles.delete.cancel").clicked();
                });
            });
        if cancel || dialog.should_close() { self.delete_request.clear(); return; }
        if confirm {
            let mut failures = Vec::new();
            for name in std::mem::take(&mut self.delete_request) {
                match audit::observe(self.core.delete_profile(&name), "gui", "park_list", file!(), line!()) {
                    Err(error) => failures.push(format!("{name}: {error}")),
                    Ok(()) if self.form.original.as_deref() == Some(&name) => {
                        self.form = ProfileForm::new(&self.settings);
                        self.baseline = self.form.clone();
                    }
                    Ok(()) => {}
                }
            }
            self.reload_profiles();
            if failures.is_empty() {
                self.log(LogLevel::Info, "Deleted selected profiles.");
            } else {
                self.log(LogLevel::Error, format!("Some selected profiles could not be deleted: {}", failures.join("; ")));
            }
        }
    }

    fn sync_park_draft(&mut self) {
        let previous = self.park_rows.iter().find(|row| row.unsaved).cloned();
        self.park_rows.retain(|row| !row.unsaved);
        let draft = if self.form.original.is_none() && !self.form.host.trim().is_empty() {
            let order = self
                .park_rows
                .iter()
                .map(|row| row.order)
                .max()
                .map_or(0, |n| n.saturating_add(1));
            Some(crate::server_park::ParkRow {
                id: "__brossh_unsaved_host__".into(),
                profile_name: "Unsaved host".into(),
                host: self.form.host.trim().into(),
                user: self.form.user.trim().into(),
                port: self.form.port.parse().unwrap_or(22),
                tag: self.form.preferences.park.tag.clone(),
                favourite: false,
                order,
                state: crate::server_park::ParkState::Idle,
                outcome: None,
                services: self.form.preferences.services(),
                logins: Vec::new(),
                unsaved: true,
            })
        } else {
            None
        };
        let changed = previous != draft;
        if let Some(draft) = draft {
            self.park_rows.push(draft);
        }
        if changed {
            self.park_index.rebuild(&self.park_rows);
        }
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        // Reading the profiles takes a while, and events come in bursts: once is enough for all.
        let mut reload = false;
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                UiEvent::OpenTerminal { session_id } | UiEvent::OpenSftp { session_id } if self.tabs_wait_for(session_id) => {}
                UiEvent::OpenTerminal { session_id } => self.open_terminal(ctx, session_id),
                UiEvent::OpenTerminalAt { session_id, directory } => {
                    self.open_terminal_with_command(ctx, session_id, Some(cd_command(&directory)));
                }
                UiEvent::FindInTerminals { text } => {
                    self.open_find_all(text);
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
                }
                UiEvent::QuietOutput { title, lines } => {
                    self.quiet = Some(crate::quiet_output::QuietOutput::new(title, lines));
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
                }
                UiEvent::OpenSftpAt { session_id, directory } => self.show_folder(ctx, session_id, directory),
                UiEvent::OpenSftp { session_id } => self.open_sftp_after_login(ctx, session_id),
                UiEvent::SessionReconnected { previous, session_id, open_terminal } => {
                    self.session_reconnected(ctx, previous, session_id, open_terminal);
                }
                UiEvent::ReconnectFailed { previous } => self.reconnect_failed(previous),
                UiEvent::OpenSystem { session_id } => self.open_system(ctx, session_id),
                UiEvent::OpenRemoteDesktop { session_id } => self.open_rdp(ctx, session_id),
                UiEvent::OpenVnc {
                    host,
                    port,
                    password,
                } => self.open_vnc_addr(ctx, &host, port, &password),
                UiEvent::OpenRdp {
                    host,
                    port,
                    username,
                    password,
                    width,
                    height,
                } => self.open_rdp_addr(ctx, &host, port, &username, &password, (width, height)),
                UiEvent::OpenVncTunnel { session_id } => self.open_vnc_tunnel(ctx, session_id),
                UiEvent::OpenMosh { session_id } => self.open_mosh(ctx, session_id),
                UiEvent::WinrmSaved { profile } => self.take_winrm(&profile),
                UiEvent::OpenWinrm(target) => self.open_winrm(ctx, target),
                UiEvent::OpenTelnet { profile, host, port } => self.open_telnet(ctx, &profile, &host, port),
                UiEvent::OpenSerial { profile, path, config } => {
                    let config = if config.trim().is_empty() { SERIAL_DEFAULT_CONFIG.to_owned() } else { config };
                    if path.is_empty() {
                        self.serial_dialog = Some(SerialDialog { path, config });
                    } else {
                        self.open_serial(ctx, &profile, &path, &complete_serial_config(&config));
                    }
                }

                UiEvent::OpenTunnels { profile } => {
                    if std::mem::take(&mut reload) { self.reload_profiles(); }
                    if self.form.original.as_deref() != Some(&profile)
                        && self.profiles.iter().any(|p| p.name == profile)
                    {
                        self.load_profile(&profile);
                    }
                    self.tab = EditorTab::C2s;
                }
                UiEvent::OpenService { profile, service } => self.open_service(ctx, &profile, service),
                UiEvent::EditService { profile, service } => {
                    if std::mem::take(&mut reload) { self.reload_profiles(); }
                    self.activate_workspace(ctx, None);
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
                    if self.form.original.as_deref() != Some(&profile) {
                        if self.form.differs_from(&self.baseline) {
                            self.log(LogLevel::Warning, "Save or reset the current changes before switching profiles.");
                            continue;
                        }
                        self.load_profile(&profile);
                    }
                    self.tab = EditorTab::Login;
                    self.form.open_service = Some(service);
                    self.form.scroll_to_service = true;
                }
                UiEvent::ShowWindow => {}
                UiEvent::OpenConnection { profile, files } => self.asked_connections.push((profile, files)),
                UiEvent::OpenProfileFile { path } => self.queue_profile_document(path.into()),
                UiEvent::OpenLocalPath { path } => {
                    if let Err(error) =
                        audit::observe(open::that(&path), "gui", "handle_events", file!(), line!())
                    {
                        self.log(
                            LogLevel::Error,
                            format!("Could not open local path {}: {error}", path),
                        );
                    }
                }
                UiEvent::Quit => self.exit(ctx),
                UiEvent::Notice { text, error } => {
                    self.log(
                        if error {
                            LogLevel::Error
                        } else {
                            LogLevel::Info
                        },
                        text,
                    );
                }
                UiEvent::DesktopNotification {
                    title,
                    body,
                    level,
                    reconnecting,
                } => {
                    let enabled = if reconnecting {
                        self.settings.popups.when_reconnecting
                    } else {
                        match level {
                            crate::core::NotificationLevel::Information => {
                                self.settings.popups.on_information
                            }
                            crate::core::NotificationLevel::Warning => {
                                self.settings.popups.on_warning
                            }
                            crate::core::NotificationLevel::Error => self.settings.popups.on_error,
                        }
                    };
                    if enabled {
                        send_desktop_notification(crate::i18n::shown(title), crate::i18n::shown(body), self.settings.popups.duration);
                    }
                }
                UiEvent::ConnectFinished { profile, success } => {
                    self.pending_connects.retain(|p| *p != profile);
                    if success {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        self.settings.server_park.touch_connected(&profile, now);
                        self.save_settings();
                        if let Some(live) = self.core.sessions().into_iter().find(|s| s.profile.name == profile && !s.session.is_closed()) {
                            self.open_waiting_tabs(ctx, live.id);
                        }
                    } else {
                        self.server_was_missed(&profile);
                    }
                    reload = true;
                }
                UiEvent::HostKeyChanged {
                    profile,
                    host,
                    expected,
                    presented,
                } => {
                    self.host_key = Some(HostKeyPrompt {
                        profile,
                        host,
                        expected,
                        presented,
                    });
                }
                UiEvent::AuthBanner { profile, text } => self.banner = Some((profile, text)),
                UiEvent::OpenMcpPanel => self.open_preferences(settings_dialogs::Page::Assistant),
                UiEvent::OpenScannerSettings => {
                    self.open_preferences(settings_dialogs::Page::Scanner);
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
                }
                UiEvent::OpenNetworkScanner => self.open_network_scanner(ctx),
                UiEvent::NetworkScannerSettingsChanged(settings) => {
                    self.settings.network_scanner = settings;
                    self.save_settings();
                }
                UiEvent::OpenNetworkConnection { host, username, sftp } => {
                    let core = self.core.clone();
                    let runtime = core.runtime().clone();
                    runtime.spawn(async move {
                        match core.login_ephemeral(&host, 22, &username).await {
                            Ok(live) => core.notify(if sftp { UiEvent::OpenSftp { session_id: live.id } } else { UiEvent::OpenTerminal { session_id: live.id } }),
                            Err(error) => core.notify(UiEvent::Notice { text: format!("Connection to {host} failed: {error}"), error: true }),
                        }
                    });
                }
                UiEvent::OpenSmbShare { host, share, username, password, workgroup } => {
                    if !cfg!(feature = "smb") {
                        self.log(LogLevel::Error, "SMB is unavailable in this build; enable the smb feature.");
                        continue;
                    }
                    let title = format!("smb://{host}/{share}");
                    let discovery = UiEvent::OpenSmbDiscovery {
                        address: String::new(),
                        username: username.clone(),
                        password: password.clone(),
                        workgroup: workgroup.clone(),
                    };
                    let backend = crate::remote_fs::Backend::Smb {
                        server: format!("smb://{host}"), share: format!("/{share}"),
                        username, password: password.to_string(), workgroup,
                    };
                    let rt = self.core.runtime().clone();
                    let place = crate::remote_fs::Place { title: title.clone(), backend, saved: None };
                    let mut tab = SftpTab::open_network(self.core.clone(), &rt, ctx.clone(), place, self.channel_log("Remote filesystem"));
                    tab.set_smb_discovery(discovery);
                    self.open_window(ctx, title, SessionView::Sftp(Box::new(tab)));
                }
                UiEvent::OpenSmbDiscovery { address, username, password, workgroup } => {
                    #[cfg(feature = "smb")]
                    {
                        let title = if address.is_empty() { tr("SMB discovery").to_owned() } else { tr!("SMB shares on {address}", address) };
                        let tab = crate::netscan_tab::NetscanTab::for_smb(self.core.clone(), address, username, password, workgroup);
                        self.open_window(ctx, title, SessionView::Discovery(Box::new(tab)));
                    }
                    #[cfg(not(feature = "smb"))]
                    {
                        let _ = (address, username, password, workgroup);
                        self.log(LogLevel::Error, "SMB is unavailable in this build; enable the smb feature.");
                    }
                }
                UiEvent::Changed => reload = true,
                UiEvent::SettingsChanged => self.settings = self.core.app_settings(),

                UiEvent::ChallengesChanged => {}
                UiEvent::SessionLoggedOut { session_id } => {
                    let previous_tabs = self.workspace_tabs();
                    self.windows.retain(|w| w.session_id() != session_id);
                    self.reconcile_workspace(ctx, &previous_tabs);
                    reload = true;
                }
                UiEvent::EnsureAgentTerminal { session_id } => {
                    if !self.core.terminal_infos().iter().any(|t| t.session_id == session_id && !t.closed) {
                        // Whatever the person is typing must not end up in another server's shell.
                        let before = self.workspace_active;
                        let busy = before.is_some() || ctx.memory(|m| m.focused().is_some());
                        self.open_terminal(ctx, session_id);
                        if busy { self.activate_workspace(ctx, before); }
                    }
                }
                UiEvent::AgentFiles { session_id, folder, item, changed } => {
                    self.agent_files_changed(ctx, session_id, &folder, item.as_deref(), changed);
                }
                UiEvent::AgentActivity { session_id, origin } => {
                    self.agent_was_active();
                    for window in self
                        .windows
                        .iter_mut()
                        .filter(|w| w.session_id() == session_id)
                    {
                        window.agent_mark = Some(origin.clone());
                    }
                }
            }
        }
        if reload { self.reload_profiles(); }
    }



    fn apply_theme(&mut self, ctx: &egui::Context) {
        if !self.fonts_installed {
            theme::install_fonts(ctx);
            self.fonts_installed = true;
        }
        if self.language != self.settings.language {
            self.language = self.settings.language.clone();
            crate::i18n::set_language(&self.language);
        }
        let want = self.settings.ui_font_size;
        if self.applied != Some(want) {
            theme::apply(ctx);
            theme::set_ui_font_size(ctx, want);
            // egui zooms the whole window on Ctrl+Plus/Minus/0 unless told not to.
            ctx.options_mut(|options| options.zoom_with_keyboard = false);
            self.applied = Some(want);
        }
        if self.terminal_font != self.settings.terminal_font_file {
            self.terminal_font = self.settings.terminal_font_file.clone();
            if let Some(path) = &self.terminal_font {
                match audit::observe(std::fs::read(path), "gui", "apply_theme", file!(), line!()) {
                    Ok(bytes) => ctx.add_font(egui::epaint::text::FontInsert::new(
                        "terminal-custom",
                        egui::FontData::from_owned(theme::sign_by_sign(bytes)),
                        vec![egui::epaint::text::InsertFontFamily {
                            family: egui::FontFamily::Monospace,
                            priority: egui::epaint::text::FontPriority::Highest,
                        }],
                    )),
                    Err(e) => self.log(LogLevel::Error, format!("Terminal font {path}: {e}")),
                }
            }
        }
    }




    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.core.attach(ctx.clone());
        self.apply_theme(&ctx);
        self.handle_events(&ctx);
        self.sync_park_draft();
        if !self.autoconnect_done && self.core.is_unlocked() {
            self.autoconnect_done = true;
            self.look_into_sync_folder();
            let autostart: Vec<String> = self
                .profiles
                .iter()
                .filter(|profile| {
                    (self.settings.restore_sessions
                        && self.settings.last_sessions.contains(&profile.name))
                        || self.core
                            .get_profile_preferences(&profile.name)
                            .map(|(_, prefs)| prefs.park.connect_on_startup)
                            .unwrap_or(false)
                })
                .map(|profile| profile.name.clone())
                .collect();
            if self.settings.restore_sessions {
                let place = self.settings.last_workplace.clone();
                self.open_workplace(&ctx, place);
            }
            for name in autostart {
                self.connect(&name, None);
            }
        }
        if self.core.is_unlocked() {
            for (name, files) in std::mem::take(&mut self.asked_connections) {
                if self.profiles.iter().any(|p| p.name == name) {
                    self.open_profile_window(&ctx, &name, if files { WindowKind::Sftp } else { WindowKind::Terminal });
                } else {
                    self.log(LogLevel::Error, format!("There is no host named '{name}'."));
                }
            }
        }
        let connected = self
            .core
            .sessions()
            .iter()
            .filter(|session| !session.session.is_closed())
            .count();
        self.tray.refresh(
            connected,
            self.core
                .connecting_count()
                .max(self.pending_connects.len()),
        );
        let t = Tokens::get(&ctx);
        let unlocked = self.core.is_unlocked();
        let active = self.workspace_active.and_then(|id| self.windows.iter().find(|w| w.viewport == id));
        let live = if let Some(window) = active {
            self.core.sessions().into_iter().find(|session| session.id == window.session_id() && !session.session.is_closed())
        } else {
            self.live_session()
        };

        let title = if let Some(window) = active { window.title() } else { match &live {
            Some(l) => format!("{} - {}", l.label(), product_title()),

            None if self.connecting() => {
                format!("{} - {}", self.form_endpoint(), product_title())
            }
            None => product_title(),
        }};
        if title != self.title {
            ctx.send_viewport_cmd_to(
                egui::ViewportId::ROOT,
                egui::ViewportCommand::Title(title.clone()),
            );
            self.title = title;
        }

        ui.add_enabled_ui(unlocked, |ui| {
            egui::Panel::top("header")
                .frame(Frame::new().fill(t.chrome).inner_margin(Margin {
                    left: 14,
                    right: 14,
                    top: 6,
                    bottom: 8,
                }))
                .show_separator_line(false)
                .show(ui, |ui| self.header(ui));
            egui::Panel::bottom("actions")
                .frame(Frame::new().fill(t.chrome).inner_margin(Margin {
                    left: 14,
                    right: 14,
                    top: 8,
                    bottom: 12,
                }))
                .show_separator_line(false)
                .show(ui, |ui| self.actions(ui, live.as_deref()));
            self.agent_panel(ui, &t);
            if !self.workspace_focus || self.workspace_active.is_none() {
            let park_panel = egui::Panel::left("profile-column")
                .default_size(f32::from(self.settings.server_park.width) + 14.0)
                .min_size(154.0)
                .max_size((ui.available_width() - 596.0).clamp(154.0, 534.0))
                .resizable(true)
                .show_separator_line(false)
                .frame(Frame::new().fill(t.chrome).inner_margin(Margin {
                    left: 14,
                    right: 0,
                    top: 0,
                    bottom: 0,
                }))
                .show(ui, |ui| self.profile_column(ui, &t));
            crate::automation::resize(ui, "profile-column", "profiles.resize");
            if park_panel.response.drag_stopped() {
                self.settings.server_park.width =
                    (park_panel.response.rect.width() - 14.0).clamp(140.0, 520.0) as u16;
                self.save_settings();
            }
            }
            egui::CentralPanel::default()
                .frame(Frame::new().fill(t.chrome).inner_margin(Margin {
                    left: 10,
                    right: 14,
                    top: 0,
                    bottom: 0,
                }))
                .show(ui, |ui| self.workspace(ui, &t));
        });

        if !unlocked {
            self.unlock_modal(&ctx, &t);
        }
        if unlocked {
            if let Some(path) = self.pending_document.take() {
                self.open_profile_document(&path);
            }
        }
        self.collect_profile_picker();
        self.profile_dialog(&ctx, &t);
        self.serial_dialog_ui(&ctx);
        self.telnet_dialog_ui(&ctx);
        self.webdav_dialog_ui(&ctx);
        self.saved_server_delete_ui(&ctx);
        self.app_settings_window(&ctx, &t);
        self.logout_confirmation_window(&ctx);
        if unlocked {
            self.profile_action_dialogs(&ctx);
            self.agent_approval_window(&ctx);
            self.journal_window(&ctx);
            self.run_many_window(&ctx);
            self.server_import_window(&ctx);
            self.sync_window(&ctx);
            self.find_all_window(&ctx);
            if self.quiet.as_mut().is_some_and(|quiet| !quiet.show(&ctx)) { self.quiet = None; }
            self.workplaces_window(&ctx);
        }
        self.client_keys_window(&ctx);
        self.key_login_window(&ctx);
        self.popups_ui(&ctx, &t);
        self.host_keys_window(&ctx);
        self.clipboard_window(&ctx);
        self.proxy_window(&ctx);
        self.host_key_verification(&ctx, &t);
        self.user_authentication(&ctx, &t);
        self.host_key_dialog(&ctx, &t);
        self.banner_dialog(&ctx);
        self.dirty_close_window(&ctx);
        self.way_back_question(&ctx);

        let font = egui::FontId::monospace(self.settings.font_size);
        let mut requests = Vec::new();
        let mut palette_sessions: Vec<_> = self
            .windows
            .iter()
            .map(|w| (w.title(), w.viewport))
            .collect();
        palette_sessions.extend(
            self.core
                .sessions()
                .iter()
                .map(|s| (s.profile.name.clone(), egui::ViewportId::ROOT)),
        );
        let mut open_network_scanner = false;
        let mut requested_tab = None;
        let tokens = Tokens::get(&ctx);
        if let Some(new) = self.highlighter.renewed(self.settings.highlight_messages, &self.settings.highlight_words, tokens.warning, tokens.danger) {
            self.highlighter = Arc::new(new);
        }
        for w in &mut self.windows {
            w.for_each_terminal(|t| { t.highlighter = self.highlighter.clone(); t.offer_way_back = self.settings.offer_way_back; t.live_numbers = self.settings.live_numbers; });
            if let Some(live) = self.core.session(w.session_id()) {
                w.set_protected(self.protected.contains(&live.profile.name));
            } else if let Some(on) = w.link_profile().map(|name| self.protected.contains(name)) {
                w.set_protected(on);
            }
            w.for_each_terminal(|t| {
                open_network_scanner |= std::mem::take(&mut t.palette.network_scanner_requested);
                requested_tab = t.palette.session_requested.take().or(requested_tab);
                t.palette.sessions = palette_sessions.clone();
                if std::mem::take(&mut t.palette.settings_requested) {
                    self.app_settings_draft.get_or_insert_with(|| settings_dialogs::Preferences::new(&self.settings));
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
                }
            });
        }
        // Broadcast input can stop at a question in a tab that is not on the screen.
        let mut waiting = self.windows.iter_mut().filter(|w| !w.detached).filter_map(|w| {
            let mut asks = false;
            w.for_each_terminal(|t| asks |= t.waits_for_decision());
            asks.then_some(w.viewport)
        }).collect::<Vec<_>>();
        if !waiting.iter().any(|id| Some(*id) == self.workspace_active) {
            requested_tab = requested_tab.or(waiting.pop());
        }
        if let Some(id) = requested_tab.filter(|id| self.windows.iter().any(|w| !w.detached && w.viewport == *id)) {
            self.activate_workspace(&ctx, Some(id));
        }
        if open_network_scanner { self.open_network_scanner(&ctx); }
        self.pass_on_terminal_settings();
        let mut tab_actions = std::mem::take(&mut self.tab_actions);
        let previous_tabs = self.workspace_tabs();
        let ids: Vec<_> = if self.core.open_way_backs().is_empty() { Vec::new() } else { self.windows.iter().map(|w| w.viewport).collect() };
        let guarded: Vec<_> = ids.into_iter().filter(|id| !self.way_backs_left(Leaving::Tab(*id)).is_empty()).collect();
        let mut leaving = None;
        self.windows.retain_mut(|w| match if w.detached {
            w.show_detached(&ctx, &font, &mut self.clipboard, Some(&self.core))
        } else {
            w.background(&ctx);
            tab_actions.iter().position(|(id, _)| *id == w.viewport).map(|i| tab_actions.swap_remove(i).1).unwrap_or(WindowAction::None)
        } {
            WindowAction::Close if guarded.contains(&w.viewport) => { leaving = Some(Leaving::Tab(w.viewport)); true }
            WindowAction::Close => false,
            WindowAction::None => true,
            other => {
                requests.push((w.session_id(), other));
                true
            }
        });
        if let Some(leaving) = leaving { self.asks_about_way_back(leaving); }
        let returned: Vec<_> = self.windows.iter_mut().filter_map(|window| {
            std::mem::take(&mut window.return_to_workspace).then_some(window.viewport)
        }).collect();
        for id in returned {
            self.attach_workspace(&ctx, id);
        }
        self.reconcile_workspace(&ctx, &previous_tabs);
        let reconnects: Vec<_> = self.windows.iter_mut().filter_map(|w| w.reconnect_request.take()).collect();
        for session_id in reconnects { self.reconnect_session(session_id); }
        let links: Vec<_> = self.windows.iter_mut().flat_map(|w| { let id = w.viewport; std::mem::take(&mut w.link_requests).into_iter().map(move |pane| (id, pane)) }).collect();
        for (viewport, pane) in links { self.reconnect_link(&ctx, viewport, pane); }
        let splits: Vec<_> = self.windows.iter_mut().filter_map(|w| w.split_request.take().map(|(id, axis)| (w.viewport, w.session_id(), id, axis))).collect();
        for (viewport, session_id, pane, axis) in splits {
            let link = self.windows.iter_mut().find(|w| w.viewport == viewport).and_then(|w| w.pane_mut(pane)).and_then(|tab| Some((tab.profile().to_owned(), tab.link()?.another())));
            let tab = match link {
                Some((profile, source)) => self.make_link(&ctx, profile, source, None).0,
                None => self.make_terminal(&ctx, session_id, None).map(|(_, tab)| tab),
            };
            if let Some(tab) = tab {
                if let Some(window) = self.windows.iter_mut().find(|w| w.viewport == viewport) { window.split(pane, axis, tab); }
            }
        }

        for (session_id, request) in requests {
            match request {
                WindowAction::NewSftp => self.open_sftp(&ctx, session_id),
                WindowAction::NewRootSftp => self.open_sftp(&ctx, crate::core::sudo::root_id(session_id)),
                WindowAction::NewTerminal => self.open_terminal(&ctx, session_id),
                WindowAction::NewRemoteDesktop => {
                    if let Some(live) = self.core.session(session_id) {
                        let name = live.profile.name.clone();
                        self.open_remote_desktop(&name, None);
                    }
                }
                WindowAction::Reconnect => {
                    self.sftp_reconnects.push(session_id);
                    self.reconnect_session(session_id);
                }
                WindowAction::None | WindowAction::Close => {}
            }
        }
        self.record_copies(&ctx);
        self.note_workplace(false);
    }


    fn header(&mut self, ui: &mut Ui) {
        crate::classic::header(ui);
        ui.horizontal(|ui| {
            let active = self.workspace_active.and_then(|id| self.windows.iter().find(|w| w.viewport == id));
            let name = active.map(|window| window.tab_label()).unwrap_or_else(|| {
                self.form.original.clone().unwrap_or_else(|| tr("New server").into())
            });
            let width = (ui.available_width() - 350.0).max(90.0);
            ui.allocate_ui_with_layout(egui::vec2(width.min(440.0), 24.0), Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(
                RichText::new(&name).font(theme::semibold(17.0)).color(egui::Color32::WHITE)
                ).truncate()).on_hover_text(&name);
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let settings = ui.add(crate::buttons::Button::new(crate::icons::GEAR, tr("Settings")));
                crate::automation::mark(&settings, "header.settings");
                if settings.clicked() {
                    self.open_preferences(settings_dialogs::Page::General);
                }
                self.profile_view_menus(ui);
            });
        });
    }


    /// Whether there is anything to save; otherwise the bar takes no room.
    fn has_actions(&self) -> bool {
        self.tab != EditorTab::About && (self.form.original.is_none() || self.form.differs_from(&self.baseline))
    }

    fn save_form(&mut self) {
        match self.commit_form() {
            Ok(name) => self.log(LogLevel::Info, format!("Saved profile '{name}'.")),
            Err(error) => self.log(LogLevel::Error, format!("Could not save profile: {error}")),
        }
    }

    fn profile_actions(&mut self, ui: &mut Ui, t: &Tokens) {
        let new = self.form.original.is_none();
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if new {
                    let mut connect = ui.add_sized(ACTION_BUTTON, crate::buttons::Button::new(crate::icons::SIGN_IN, tr("Save and connect")).selected(true));
                    crate::automation::mark(&connect, "login.connect");
                    if let Some(why) = self.login_blocker() { connect = connect.on_hover_text(why); }
                    if connect.clicked() { self.log_in(); }
                    let save = ui.add(crate::buttons::Button::new(crate::icons::SAVE, tr("Save")));
                    crate::automation::mark(&save, "login.save");
                    if save.on_hover_text(tr("Save in the vault without connecting")).clicked() { self.save_form(); }
                    let before = self.before_new.clone().filter(|name| self.profiles.iter().any(|p| &p.name == name));
                    if (before.is_some() || self.form.differs_from(&self.baseline)) && crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::XMARK, tr("Cancel"))), "login.cancel").clicked() {
                        self.reset_profile();
                        if let Some(name) = before { self.edit_stored(&name); }
                    }
                } else {
                    let save = ui.add(crate::buttons::Button::new(crate::icons::SAVE, tr("Save")).selected(true));
                    crate::automation::mark(&save, "login.save");
                    if save.clicked() { self.save_form(); }
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::UNDO, tr("Discard"))), "login.discard").on_hover_text(tr("Go back to what is saved")).clicked() { self.reset_profile(); }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let text = if new { RichText::new(tr("Passwords go to the encrypted vault")).color(t.text_dim) } else { RichText::new(tr("Unsaved changes")).color(t.warning) };
                    crate::automation::text(&ui.add(egui::Label::new(text).truncate()), "login.state");
                });
            });
        });
    }

    fn actions(&mut self, ui: &mut Ui, live: Option<&LiveSession>) {
        ui.horizontal(|ui| {
            let connected = self.core.sessions().iter().filter(|session| !session.session.is_closed()).count();
            crate::automation::text(&ui.label(if connected == 0 { tr("Not connected").to_owned() } else { tr!("{connected} connected", connected) }), "status.connection");
            if self.workspace_active.is_some() {
                if let Some(session) = live {
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SIGN_OUT, tr("Log out"))), "status.log_out")
                        .on_hover_text(tr!("Disconnect {}", session.label())).clicked() {
                        self.log_out(session);
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let paused = self.core.agents_paused();
                crate::session_windows::agents_pause(ui, &self.core);
                self.agent_status(ui);
                let status = self.core.mcp_status();
                let state = if status.busy { "MCP …" } else if status.address.is_some() {
                    tr("MCP online")
                } else if status.error.is_some() { tr("MCP error") } else { tr("MCP off") };
                let mcp = ui.button(state);
                crate::classic::bevel(ui, mcp.rect, mcp.is_pointer_button_down_on());
                crate::automation::mark(&mcp, "status.mcp");
                if mcp.on_hover_text(tr("Connection for AI agents; click for its settings")).clicked() { self.open_preferences(settings_dialogs::Page::Assistant); }
                if paused { ui.colored_label(ui.visuals().warn_fg_color, tr("Paused")); }
            });
        });
    }

    fn profile_column(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let full = ui.available_height();
        Frame::new()
            .fill(t.dock)
            .corner_radius(CornerRadius::same(t.radius_sm as u8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(full);
                ui.set_width(ui.available_width());
                ui.add_space(6.0);
                self.park_header(ui);
                self.park_list(ui, t, &ctx);
            });
    }

    fn unlock_modal(&mut self, ctx: &egui::Context, t: &Tokens) {
        let exists = self.core.vault_exists();


        let title = if exists {
            tr("Unlock vault")
        } else {
            tr("Create vault")
        };
        let dialog = crate::dialogs::Dialog::new(title).id(egui::Id::unique("unlock-vault")).modal().dismissible(false).default_width(380.0)
            .show(ctx, |ui| {
                ui.set_width(380.0);

                {
                        ui.label(
                            RichText::new(if exists {
                                tr("Profiles and keys are kept in an encrypted vault.")
                            } else {
                                tr("Create an encrypted vault for your profiles and keys.")
                            })
                            .color(t.text_dim),
                        );
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(self.core.paths.vault().display().to_string())
                                    .font(theme::mono(11.0))
                                    .color(t.text_faint),
                            )
                            .wrap(),
                        );
                        ui.add_space(8.0);
                        let r = crate::dialogs::field(ui, tr("Master password"), |ui, label| {
                            crate::automation::field(ui.add(egui::TextEdit::singleline(&mut self.master).password(true)), "vault.password").labelled_by(label)
                        });

                        let mut repeat_enter = false;
                        if !exists {
                            ui.add_space(4.0);
                            let rr = crate::dialogs::field(ui, tr("Repeat master password"), |ui, label| {
                                crate::automation::field(ui.add(egui::TextEdit::singleline(&mut self.master_confirm).password(true)), "vault.confirm").labelled_by(label)
                            });
                            repeat_enter =
                                rr.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        }
                        if self.master.is_empty()
                            && !r.has_focus()
                            && ui.memory(|m| m.focused().is_none())
                        {
                            r.request_focus();
                        }
                        let enter = (r.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && exists)
                            || repeat_enter
                            || (r.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                && !exists
                                && !self.master_confirm.is_empty());
                        if let Some(e) = &self.unlock_error {
                            crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e)));
                        }
                        ui.add_space(4.0);
                        let mut submit = enter;
                        crate::dialogs::footer(ui, |ui| {
                            if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::KEY, if exists { tr("Unlock") } else { tr("Create vault") })), "vault.unlock").clicked() {
                                submit = true;
                            }
                            if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Exit"))), "vault.exit").clicked() && !self.asks_about_way_back(Leaving::App) {
                                self.allow_close = true;
                                ui.ctx().send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                            }
                        });
                        if submit {
                            if !exists && self.master != self.master_confirm {
                                self.unlock_error = Some(tr("The two passwords differ.").into());
                            } else {
                                match audit::observe(
                                    self.core.unlock(self.master.as_bytes()),
                                    "gui",
                                    "unlock_modal",
                                    file!(),
                                    line!(),
                                ) {
                                    Ok(()) => {
                                        self.unlock_error = None;
                                        self.reload_profiles();
                                    }
                                    Err(e) => self.unlock_error = Some(e),
                                }
                            }
                            zeroize::Zeroize::zeroize(&mut self.master);
                            zeroize::Zeroize::zeroize(&mut self.master_confirm);
                        }
                }
            });
        if dialog.should_close() && !self.asks_about_way_back(Leaving::App) {
            self.allow_close = true;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }







    fn open_profile_picker(&mut self, ctx: &egui::Context, kind: crate::file_pick::PickKind) {
        self.profile_pick_kind = Some(kind);
        match kind {
            crate::file_pick::PickKind::Open => {
                self.profile_picker.start(
                    ctx,
                    kind,
                    tr("Load profile"),
                    crate::profile_ui::PROFILE_FILE_FILTER,
                    "",
                );
            }
            crate::file_pick::PickKind::Folder => {
                self.profile_picker.start(
                    ctx,
                    kind,
                    tr("Scan folder for profiles"),
                    crate::profile_ui::PROFILE_FILE_FILTER,
                    "",
                );
            }
            _ => {
                let suggested = vault_core::ProfileFile::suggested_file_name(
                    self.form.name.trim(),
                    self.form.host.trim(),
                );
                self.profile_picker.start(
                    ctx,
                    kind,
                    tr("Save profile as"),
                    crate::profile_ui::PROFILE_FILE_FILTER,
                    &suggested,
                );
            }
        }
    }


    pub fn queue_profile_document(&mut self, path: std::path::PathBuf) {
        if self.pending_document.is_some() || self.profile_dialog.is_some() {
            self.log(
                LogLevel::Warning,
                "Only one profile file can be opened at a time; the additional file was ignored.",
            );
            return;
        }
        self.pending_document = Some(path);
    }

    fn open_profile_document(&mut self, path: &std::path::Path) {
        self.remember_profile_file(&path.display().to_string());
        self.new_profile();
        self.tab = EditorTab::Login;
        let draft = crate::profile_ui::LoadDraft::for_path(path);
        if let Some(error) = &draft.error {
            self.log(
                LogLevel::Error,
                format!("Cannot open profile: {error}. The default profile remains open."),
            );
        }
        self.profile_dialog = Some(ProfileDialog::Load(draft));
    }


    fn collect_profile_picker(&mut self) {
        let Some(outcome) = self.profile_picker.take() else {
            return;
        };
        let kind = self.profile_pick_kind.take();
        match (kind, outcome) {
            (Some(crate::file_pick::PickKind::Save), Some(path)) => {
                let draft = crate::profile_ui::SaveAsDraft {
                    path: path.display().to_string(),
                    ..Default::default()
                };
                self.profile_dialog = Some(ProfileDialog::SaveAs(draft));
            }
            (Some(crate::file_pick::PickKind::Folder), Some(folder)) => {
                self.scan_profile_folder(&folder);
            }
            (Some(_), Some(path)) => {
                self.open_profile_document(&path);
            }
            _ => {}
        }
    }

    fn scan_profile_folder(&mut self, folder: &std::path::Path) {
        let mut found = 0usize;
        if let Ok(entries) = std::fs::read_dir(folder) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("vssh") {
                    self.remember_profile_file(&path.display().to_string());
                    found += 1;
                }
            }
        }
        self.log(
            LogLevel::Info,
            format!("Found {found} profile file(s) in {}.", folder.display()),
        );
    }

    fn on_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.allow_close {
            return;
        }
        let open = self.core.sessions().iter().any(|s| !s.session.is_closed());
        // A hidden window goes on: nothing is lost.
        let hides = open && self.settings.keep_running_on_close && !self.form.differs_from(&self.baseline);
        if self.leaving.is_some() || !hides && self.asks_about_way_back(Leaving::App) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            return;
        }
        if self.form.differs_from(&self.baseline) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dirty_close_confirmation = true;
            return;
        }
        if open && self.settings.keep_running_on_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.log(
                LogLevel::Info,
                "Window hidden; sessions keep running (shibboleet ctrl openControlPanel shows it).",
            );
        }
    }
}



fn profile_attempt_outcome_text(outcome: vault_core::ProfileAttemptOutcome) -> &'static str {
    match outcome {
        vault_core::ProfileAttemptOutcome::Connected => "connected",
        vault_core::ProfileAttemptOutcome::AuthenticationRejected => tr("authentication rejected"),
        vault_core::ProfileAttemptOutcome::TransportFailed => tr("connection failed"),
        vault_core::ProfileAttemptOutcome::HostKeyRejected => tr("host key rejected"),
        vault_core::ProfileAttemptOutcome::Cancelled => "cancelled",
    }
}

fn profile_attempt_result_label(outcome: vault_core::ProfileAttemptOutcome) -> String {
    tr!("Result: {}", profile_attempt_outcome_text(outcome))
}


fn key_size_text(f: &HostKeyFacts) -> String {
    match f.bits {
        Some(bits) => tr!("{}, size: {bits} bits", f.algorithm, bits),
        None => f.algorithm.clone(),
    }
}




fn desktop_notification(
    title: &str,
    body: &str,
    duration: crate::settings::PopupDuration,
) -> notify_rust::Notification {
    let mut notification = notify_rust::Notification::new();
    notification
        .summary(title)
        .body(body)
        .timeout(notify_rust::Timeout::Milliseconds(
            (duration.seconds() * 1000.0) as u32,
        ));
    notification
}

fn send_desktop_notification(
    title: String,
    body: String,
    duration: crate::settings::PopupDuration,
) {
    let result = std::thread::Builder::new()
        .name("brossh-notification".into())
        .spawn(move || {
            if let Err(error) = audit::observe(
                desktop_notification(&title, &body, duration).show(),
                "gui",
                "send_desktop_notification",
                file!(),
                line!(),
            ) {
                log::warn!("desktop notification unavailable: {error}");
            }
        });
    if let Err(error) = audit::observe(result, "gui", "send_desktop_notification", file!(), line!())
    {
        log::warn!("could not start desktop notification request: {error}");
    }
}

fn severity_icon(ui: &mut Ui, t: &Tokens, level: LogLevel) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 16.0), Sense::hover());
    let glyph = match level {
        LogLevel::Info => "status-info",
        LogLevel::Warning => "status-warning",
        LogLevel::Error => "status-error",
    };
    if let Some(icon) = crate::classic::icon(ui, glyph) {
        icon.paint_at(ui, rect.shrink(2.0));
        return;
    }
    let c = rect.center();
    let p = ui.painter();
    match level {
        LogLevel::Info => {
            p.circle_stroke(c, 6.5, Stroke::new(1.3, t.accent));
            p.circle_filled(c + Vec2::new(0.0, -3.0), 1.1, t.accent);
            p.line_segment(
                [c + Vec2::new(0.0, -0.8), c + Vec2::new(0.0, 3.8)],
                Stroke::new(1.6, t.accent),
            );
        }
        LogLevel::Warning => {
            let tri = vec![
                c + Vec2::new(0.0, -6.5),
                c + Vec2::new(7.0, 5.5),
                c + Vec2::new(-7.0, 5.5),
            ];
            p.add(egui::Shape::convex_polygon(
                tri,
                Color32::TRANSPARENT,
                Stroke::new(1.3, t.warning),
            ));
            p.line_segment(
                [c + Vec2::new(0.0, -2.5), c + Vec2::new(0.0, 1.5)],
                Stroke::new(1.6, t.warning),
            );
            p.circle_filled(c + Vec2::new(0.0, 3.6), 1.0, t.warning);
        }
        LogLevel::Error => {
            p.circle_stroke(c, 6.5, Stroke::new(1.3, t.danger));
            p.line_segment(
                [c + Vec2::new(-3.0, -3.0), c + Vec2::new(3.0, 3.0)],
                Stroke::new(1.6, t.danger),
            );
            p.line_segment(
                [c + Vec2::new(3.0, -3.0), c + Vec2::new(-3.0, 3.0)],
                Stroke::new(1.6, t.danger),
            );
        }
    }
}

impl eframe::App for BrosshApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {


        self.handle_events(ctx);
        self.on_close_request(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        crate::automation::native::begin(ui.ctx());
        self.draw(ui);
        crate::help::render(ui.ctx());
        crate::file_pick::render(ui.ctx());
        #[cfg(windows)]
        crate::automation::native::publish(ui.ctx(), _frame);

        if !self.core.sessions().is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        while let Ok(event) = self.events.try_recv() {
            if let UiEvent::NetworkScannerSettingsChanged(settings) = event {
                self.settings.network_scanner = settings;
            }
        }
        if let Some(settings) = self.windows.iter().find_map(|window| match &window.view {
            SessionView::Discovery(tab) if !tab.is_smb_discovery() => Some(tab.settings_snapshot()),
            _ => None,
        }) {
            self.settings.network_scanner = settings;
        }
        self.note_workplace(true);
        self.save_settings();
        let core = self.core.clone();
        let rt = core.runtime().clone();
        let _ = std::thread::spawn(move || rt.block_on(core.disconnect_all())).join();
    }
}

#[cfg(test)]
mod tests;
