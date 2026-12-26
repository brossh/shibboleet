use rmcp::{transport::TokioChildProcess, ServiceExt};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test]
async fn suite_mcp_stdio_discovers_all_primitives() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_shibboleet-cli"));
    command.args(["mcp", "--stdio", "--socket"]);
    command.arg(dir.path().join("absent.sock"));
    let client = ().serve(TokioChildProcess::new(command)?).await?;
    let mut tools: Vec<String> = client.list_tools(None).await?.tools.iter().map(|t| t.name.to_string()).collect();
    tools.sort();
    // The whole list: approving, keys, the vault and settings must not turn up here.
    let mut expected = vec![
        "get_overview",
        "list_profiles",
        "connect",
        "diagnose_login",
        "run_command",
        "run_on_hosts",
        "get_action",
        "cancel_action",
        "read_terminal",
        "write_terminal",
        "sftp_list",
        "sftp_stat",
        "sftp_read",
        "sftp_hash",
        "sftp_write",
        "sftp_edit",
        "sftp_mkdir",
        "sftp_move",
        "sftp_copy",
        "sftp_delete",
        "sftp_chmod",
        "sftp_download",
        "sftp_upload",
        "sftp_sync",
        "list_transfers",
        "list_tunnels",
        "open_tunnel",
        "close_tunnel",
        "report_progress",
    ];
    expected.sort();
    assert_eq!(tools, expected);
    let resources: Vec<String> = client
        .list_resources(None)
        .await?
        .resources
        .iter()
        .map(|r| r.uri.to_string())
        .collect();
    for name in ["overview", "profiles", "tunnels", "transfers", "help"] {
        let uri = format!("brossh://{name}");
        assert!(resources.contains(&uri), "missing resource {uri}");
    }
    let prompts: Vec<String> = client
        .list_prompts(None)
        .await?
        .prompts
        .iter()
        .map(|p| p.name.to_string())
        .collect();
    for name in ["check_server", "change_config", "deploy_folder", "compare_servers", "fix_login"] {
        assert!(prompts.contains(&name.to_string()), "missing prompt {name}");
    }
    client.cancel().await?;
    Ok(())
}

#[test]
fn suite_mcp_help_and_conflicting_transports() -> TestResult {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_shibboleet-cli"))
        .args(["mcp", "--help"])
        .output()?;
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout)?;
    for option in ["--stdio", "--http", "--socket", "--token-file"] {
        assert!(help.contains(option), "missing {option}");
    }
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_shibboleet-cli"))
        .args(["mcp", "--stdio", "--http"])
        .output()?;
    assert_eq!(output.status.code(), Some(2));
    Ok(())
}
