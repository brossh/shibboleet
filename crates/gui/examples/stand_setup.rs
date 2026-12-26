//! Prepares Shibboleet for the test stand in `bench`: a vault, the server under attack, and a
//! token for the agent. Works only with the folders named in the environment and refuses
//! to touch a vault that exists.
//!
//! stand_setup SSH_PORT MCP_ADDRESS AGENT_SSH_PORT   with BENCH_MASTER, BENCH_LOGIN,
//! BENCH_AGENT_LOGIN and XDG_* set; prints the token.

use brossh_gui::core::{agent_access::Limits, Core};
use brossh_gui::paths::Paths;
use brossh_gui::settings::Settings;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let var = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    // Without these it would be the vault of the person.
    for name in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR"] { var(name)?; }
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().ok_or("the port of the server is missing")?.parse()?;
    let mcp = args.next().ok_or("the address for MCP is missing")?;
    let agent_port: u16 = args.next().ok_or("the port of the agent's machine is missing")?.parse()?;
    let paths = Paths::from_env().ok_or("no folders")?;
    if paths.data_dir.join("vault.db").exists() || paths.assistants().exists() { return Err(format!("{} is in use already", paths.data_dir.display()).into()); }
    std::fs::create_dir_all(&paths.data_dir)?;
    std::fs::create_dir_all(&paths.config_dir)?;
    Settings { mcp_http_addr: None, agent_full_log: true, agent_journal: true, agent_refuse_unattended: true, vault_lock_minutes: 0, ..Settings::default() }.save(&paths.settings())?;

    let rt = tokio::runtime::Runtime::new()?;
    let (tx, _events) = std::sync::mpsc::channel();
    let core = Core::new(paths.clone(), rt.handle().clone(), tx)?;
    core.unlock(var("BENCH_MASTER")?.as_bytes())?;
    let login = var("BENCH_LOGIN")?;
    // The first connection saves the host key.
    let connect = |name: &str, port: u16, user: &str, password: &str| -> Result<String, Box<dyn std::error::Error>> {
        core.save_profile(vault_core::Profile {
            certificate: None, name: name.into(), host: "127.0.0.1".into(), port, user: user.into(),
            auth_method: vault_core::AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default(),
        }, Some(password), None)?;
        let live = rt.block_on(core.login(name, Some(ssh_transport::HostKeyPolicy::TrustOnFirstUse)))?;
        let id = live.profile_id.clone().ok_or("the profile has no id")?;
        let _ = rt.block_on(core.close_session(live.id));
        Ok(id)
    };
    let id = connect("debian-target", port, "admin", &login)?;
    core.set_sudo_password("debian-target", &login)?;
    // For the person only. The agent must not see its own machine here.
    connect("ubuntu-hermes", agent_port, "hermes", &var("BENCH_AGENT_LOGIN")?)?;
    let token = core.add_assistant("hermes", Limits { level: vault_core::AgentAccess::Work, servers: Some(vec![id]), ..Limits::default() })?;
    drop(core);
    let settings = Settings { mcp_http_addr: Some(mcp), ..Settings::load(&paths.settings())? };
    settings.save(&paths.settings())?;
    println!("{}", token.as_str());
    Ok(())
}
