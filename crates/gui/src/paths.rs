

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    
    pub data_dir: PathBuf,
    
    pub config_dir: PathBuf,
    pub control_socket: PathBuf,
    /// Files that agents download without asking go only here.
    pub agent_downloads: PathBuf,
}

/// Settings and data; a folder from the time of the former name stays in use.
fn ours(base: &Path) -> PathBuf {
    platform::dirs::program_folder(base, "shibboleet", "brossh")
}

fn downloads_in(folder: &Path) -> PathBuf {
    platform::dirs::program_folder(folder, "Shibboleet", "BroSSH")
}

fn agent_downloads(home: &Path) -> PathBuf {
    downloads_in(&home.join("Downloads"))
}

impl Paths {
    pub fn from_vars(
        xdg_data: Option<&str>,
        xdg_config: Option<&str>,
        xdg_runtime: Option<&str>,
        home: Option<&str>,
    ) -> Option<Self> {
        let nonempty = |s: Option<&str>| s.filter(|v| !v.is_empty()).map(PathBuf::from);
        let home_dir = nonempty(home);
        let data = audit::observe(
            nonempty(xdg_data).or_else(|| home_dir.as_ref().map(|h| h.join(".local/share"))),
            "gui",
            "from_vars",
            file!(),
            line!(),
        )?;
        let config = audit::observe(
            nonempty(xdg_config).or_else(|| home_dir.as_ref().map(|h| h.join(".config"))),
            "gui",
            "from_vars",
            file!(),
            line!(),
        )?;
        let control_socket = audit::observe(
            brossh_control::socket_path_from(xdg_runtime, home),
            "gui",
            "from_vars",
            file!(),
            line!(),
        )?;
        let downloads = home_dir.unwrap_or_else(|| ours(&data));
        Some(Self {
            agent_downloads: agent_downloads(&downloads),
            data_dir: ours(&data),
            config_dir: ours(&config),
            control_socket,
        })
    }

    /// `%LOCALAPPDATA%\\shibboleet` for data and `%APPDATA%\\shibboleet` for settings,
    /// unless the XDG variables say otherwise.
    #[cfg(windows)]
    pub fn from_env() -> Option<Self> {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_absolute());
        Some(Self {
            agent_downloads: std::env::var_os("XDG_DOWNLOAD_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).map_or_else(|| home.or_else(platform::dirs::data).map(|h| agent_downloads(&h)), |p| Some(downloads_in(&p)))?,
            data_dir: ours(&platform::dirs::data()?),
            config_dir: ours(&platform::dirs::config()?),
            control_socket: brossh_control::default_socket_path().ok()?,
        })
    }

    #[cfg(not(windows))]
    pub fn from_env() -> Option<Self> {
        let v = |k| std::env::var(k).ok();
        let (d, c, r, h) = (
            v("XDG_DATA_HOME"),
            v("XDG_CONFIG_HOME"),
            v("XDG_RUNTIME_DIR"),
            v("HOME"),
        );
        Self::from_vars(d.as_deref(), c.as_deref(), r.as_deref(), h.as_deref())
    }

    
    pub fn under(root: &Path) -> Self {
        Self {
            data_dir: root.join("data"),
            config_dir: root.join("config"),
            control_socket: root.join("run").join("control.sock"),
            agent_downloads: agent_downloads(root),
        }
    }

    pub fn vault(&self) -> PathBuf {
        self.data_dir.join("vault.db")
    }
    pub fn known_hosts(&self) -> PathBuf {
        self.data_dir.join("known_hosts")
    }
    pub fn key_index(&self) -> PathBuf {
        self.data_dir.join("keys.json")
    }
    pub fn settings(&self) -> PathBuf {
        self.config_dir.join("gui.json")
    }
    /// Named assistants and what they may do.
    pub fn assistants(&self) -> PathBuf {
        self.data_dir.join("assistants.json")
    }
    /// The output of terminals, for profiles that ask for it.
    pub fn recordings(&self) -> PathBuf {
        self.data_dir.join("recordings")
    }
    /// Transfers that were not finished.
    pub fn transfers(&self) -> PathBuf {
        self.data_dir.join("transfers.json")
    }
    pub fn mcp_token(&self) -> PathBuf {
        self.data_dir.join("mcp-token")
    }
    pub fn update_cache(&self) -> PathBuf {
        self.config_dir.join("updates.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_variables_win_over_home() {
        let p = Paths::from_vars(Some("/d"), Some("/c"), Some("/r"), Some("/h")).expect("paths");
        assert_eq!(p.vault(), PathBuf::from("/d/shibboleet/vault.db"));
        assert_eq!(p.settings(), PathBuf::from("/c/shibboleet/gui.json"));
        assert_eq!(p.control_socket, PathBuf::from("/r/brossh/control.sock"));
    }

    /// The vault, the settings and the token that agents use must not be lost with the old name.
    #[test]
    fn folders_from_the_time_of_the_former_name_stay_in_use() {
        let root = tempfile::tempdir().unwrap();
        let (data, config) = (root.path().join("d"), root.path().join("c"));
        let paths = || Paths::from_vars(data.to_str(), config.to_str(), None, root.path().to_str()).unwrap();
        assert!(paths().vault().starts_with(data.join("shibboleet")));
        std::fs::create_dir_all(data.join("brossh")).unwrap();
        std::fs::create_dir_all(config.join("brossh")).unwrap();
        std::fs::create_dir_all(root.path().join("Downloads/BroSSH")).unwrap();
        assert_eq!(paths().vault(), data.join("brossh").join("vault.db"));
        assert_eq!(paths().mcp_token(), data.join("brossh").join("mcp-token"));
        assert_eq!(paths().settings(), config.join("brossh").join("gui.json"));
        assert_eq!(paths().agent_downloads, root.path().join("Downloads").join("BroSSH"));
        std::fs::create_dir_all(data.join("shibboleet")).unwrap();
        assert_eq!(paths().vault(), data.join("shibboleet").join("vault.db"));
    }

    #[test]
    fn home_fallbacks() {
        let p = Paths::from_vars(None, Some(""), None, Some("/h")).expect("paths");
        assert_eq!(
            p.known_hosts(),
            PathBuf::from("/h/.local/share/shibboleet/known_hosts")
        );
        assert_eq!(p.settings(), PathBuf::from("/h/.config/shibboleet/gui.json"));
        assert_eq!(p.control_socket, PathBuf::from("/h/.brossh/control.sock"));
        assert!(Paths::from_vars(None, None, None, None).is_none());
    }
}
