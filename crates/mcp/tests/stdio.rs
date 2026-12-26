use rmcp::{transport::TokioChildProcess, ServiceExt};
type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;
#[tokio::test]
async fn subprocess_stdio_lists_all_three_primitives_without_a_core() -> TestResult {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_shibboleet-mcp"));
    command
        .args(["--stdio", "--profile", "legacy-profile"])
        .env_remove("RUST_MIN_STACK")
        .env("RUST_LOG", "trace");
    let process = TokioChildProcess::new(command)?;
    let client = ().serve(process).await?;
    
    let listed = client.list_tools(None).await?.tools;
    let tools: Vec<String> = listed
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    for expected in ["get_overview", "connect", "run_command", "run_on_hosts", "sftp_edit", "sftp_sync", "open_tunnel", "report_progress"] {
        assert!(
            tools.contains(&expected.to_string()),
            "missing tool {expected}"
        );
    }
    for forbidden in ["unlock_vault", "accept_changed_host_key", "update_app_settings"] {
        assert!(!tools.iter().any(|name| name == forbidden), "unsafe tool {forbidden} is exposed");
    }
    let read = listed.iter().find(|tool| tool.name == "get_overview").unwrap();
    assert_eq!(read.annotations.as_ref().and_then(|a| a.read_only_hint), Some(true));
    let command = listed.iter().find(|tool| tool.name == "run_command").unwrap();
    assert_eq!(command.annotations.as_ref().and_then(|a| a.destructive_hint), Some(true));
    let resources: Vec<String> = client
        .list_resources(None)
        .await?
        .resources
        .iter()
        .map(|r| r.uri.to_string())
        .collect();
    for name in ["overview", "profiles", "tunnels", "transfers", "help"] {
        assert!(
            resources.contains(&format!("brossh://{name}")),
            "missing resource {name}"
        );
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

#[tokio::test]
async fn subprocess_stdio_tool_reaches_the_unix_control_socket() -> TestResult {
    use brossh_control::{Command, Request, Response, Status};

    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("core.sock");
    let listener = brossh_control::bind(&socket).await?;
    #[cfg(unix)]
    assert!(platform::fs::is_private(&socket)?);

    let core = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await?;
        let frame = brossh_control::read_frame(&mut stream)
            .await?
            .expect("one command frame");
        let request: Request = serde_json::from_slice(&frame)?;
        assert_eq!(request.command, Command::Agent { request: brossh_control::agent::AgentRequest::Profiles });
        let response = Response {
            id: Some(request.id),
            status: Status::Ok,
            detail: None,
            data: Some(serde_json::json!([{
                "name": "fixture-profile",
                "address": "vsshtest@fixture.example:22",
                "auth_method": "password",
                "access": "work"
            }])),
        };
        let body = serde_json::to_vec(&response)?;
        brossh_control::write_frame(&mut stream, &body).await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    });

    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_shibboleet-mcp"));
    command
        .arg("--stdio")
        .arg("--socket")
        .arg(&socket)
        .env_remove("RUST_MIN_STACK")
        .env("RUST_LOG", "trace");
    let child = TokioChildProcess::new(command)?;
    let client = ().serve(child).await?;
    let response = client
        .call_tool(rmcp::model::CallToolRequestParams::new("list_profiles"))
        .await?;
    assert_eq!(
        response.structured_content,
        Some(serde_json::json!({
            "profiles": [{"name": "fixture-profile", "address": "vsshtest@fixture.example:22", "auth_method": "password", "access": "work"}]
        }))
    );
    client.cancel().await?;
    core.await??;
    Ok(())
}
