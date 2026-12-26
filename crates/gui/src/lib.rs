



#[macro_use]
extern crate tr;

pub use brossh_control as control;
pub mod about_tab;
mod automation;
mod classic;
pub mod app;
pub mod workplace;
pub mod assistants_ui;
pub mod bell;
pub mod clipboard_history;
pub mod command_completion;
pub mod command_highlight;
pub mod command_palette;
pub mod command_steps;
pub mod core;
pub mod desktop_tray;
pub mod buttons;
pub mod dialogs;
mod ffi;
pub mod file_pick;
pub mod fn_keys;
mod core_texts;
#[cfg(windows)]
pub mod shield;
pub mod i18n;
pub mod folder_sync;
pub mod follow_ui;
pub mod forward_tabs;
pub mod hints;
pub mod help;
pub mod history_suggest;
pub mod host_keys_ui;
pub mod icons;
mod junctions;
pub mod key_index;
pub mod keys_ui;
pub mod line_endings;
pub mod local_suggestions;
pub mod login_tab;
pub mod mcp;
pub mod mcp_ui;
pub mod mirror;
pub mod mounts;
mod netscan_export;
pub mod netscan_tab;
pub mod notes_tab;
pub mod options_tab;
pub mod output_highlight;
pub mod quiet_output;
mod live_numbers;
mod visit_ui;
mod way_back_ui;
pub mod palette;
mod pane_layout;
pub mod paths;
pub mod portal;
#[cfg_attr(windows, path = "profile_association_windows.rs")]
pub mod profile_association;
pub mod profile_ui;
pub mod protect;
pub mod proxy_ui;
pub mod rdp_tab;
pub mod rdp_view;
pub mod vnc_tab;
pub mod vnc_view;
#[cfg(all(feature = "smb", target_os = "linux"))]
pub mod samba_modules;
#[cfg(feature = "smb")]
mod smb_transfer;
#[cfg(feature = "smb")]
mod smb_folder;
#[cfg(feature = "smb")]
mod smb_atomic;
#[cfg(all(feature = "smb", target_os = "linux"))]
mod smb_fuse;
pub mod winrm_view;
pub mod link;
pub mod unlock_tab;
pub mod record;
pub mod remote_edit;
pub mod remote_dialog;
pub mod remote_fs;
pub mod scrollback_search;
pub mod server_import;
pub mod server_park;
pub mod services_ui;
pub mod session_windows;
pub mod settings;
pub mod settings_dialogs;
pub mod sftp_tab;
pub mod sftp_ui;
pub mod system_ports;
pub mod system_view;
pub mod shell_cwd;
pub mod shell_integration;
pub mod ssh_tab;
pub mod terminal;
pub mod terminal_agent;
mod pty_command;
pub mod terminal_actions;
pub mod terminal_settings;
pub mod terminal_tab;
pub mod totp;
pub mod transfers;
pub mod tunnels_ui;
pub mod updates;
pub mod widgets;



#[allow(deprecated, dead_code)]
pub mod theme;
