//! Each tool sends the right request to the core and passes the answer on.

use brossh_control::{agent::*, api, Command, ControlTarget, Reply};
use brossh_mcp::{backend::TargetBackend, server::BroSshMcp};
use rmcp::{
    model::{CallToolRequestParams, CallToolResult, GetPromptRequestParams, ReadResourceRequestParams, ResourceContents},
    service::RunningService,
    RoleClient, ServiceExt,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Answers every request with a plausible value and remembers it.
#[derive(Default)]
struct Core(Mutex<Vec<Value>>);

fn done(status: ActionState) -> ActionResult {
    ActionResult {
        status, summary: "did it".into(), message: String::new(), action_id: Some("a1".into()),
        output: Some("out".into()), exit_code: Some(0), output_truncated: false, rejection_reason: None,
    }
}

/// Plain JSON, so that a wrong answer can be given too.
fn raw(data: Value) -> Result<Reply, String> {
    Ok(Reply { detail: None, data: Some(data) })
}

impl ControlTarget for Core {
    async fn execute(&self, command: Command) -> Result<Reply, String> {
        self.0.lock().unwrap().push(serde_json::to_value(&command).unwrap());
        match command {
            Command::Agent { request } => match request {
                AgentRequest::Profiles => raw(json!([{"name": "prod", "address": "op@h.example:22", "auth_method": "password", "access": "work"}])),
                AgentRequest::Tunnels | AgentRequest::Transfers => raw(json!([])),
                AgentRequest::Run { session_id: 9, .. } => Err(format!("{EXPLAINED}there is no session 9")),
                AgentRequest::Run { command, .. } if command.contains("rm") => Reply::data(&done(ActionState::PendingApproval)),
                AgentRequest::ReadTerminal { .. } => {
                    raw(json!({"terminal_id": "t", "view": "screen", "text": "root@h:~#", "cursor": 5, "shell_ready": true, "truncated": false}))
                }
                AgentRequest::Files { file: FileOp::Hash { .. }, .. } => {
                    raw(json!({"hash": {"path": "/f", "algorithm": "sha256", "hex": "ab", "size": 1}}))
                }
                AgentRequest::Files { file: FileOp::Read { .. }, .. } => raw(json!({})),
                AgentRequest::Files { .. } => Reply::data(&FileReply { action: Some(done(ActionState::Completed)), ..Default::default() }),
                AgentRequest::Overview => Err("vault: secret detail in C:\\Users\\x".into()),
                _ => Reply::data(&done(ActionState::Completed)),
            },
            other => Err(format!("unexpected {}", other.kind())),
        }
    }
}

impl Core {
    fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

struct Rig {
    core: Arc<Core>,
    client: RunningService<RoleClient, ()>,
}

impl Rig {
    async fn new() -> Self {
        let core = Arc::new(Core::default());
        let server = BroSshMcp::new(Arc::new(TargetBackend::from_target(core.clone())));
        let (a, b) = tokio::io::duplex(1024 * 1024);
        tokio::spawn(async move { server.serve(a).await.unwrap().waiting().await });
        Self { core, client: ().serve(b).await.unwrap() }
    }
    async fn call(&self, name: &'static str, args: Value) -> CallToolResult {
        self.client.call_tool(CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone())).await.unwrap()
    }
}

fn text(result: &CallToolResult) -> String {
    serde_json::to_string(&result.content).unwrap()
}

#[tokio::test]
async fn tools_map_to_agent_requests() -> TestResult {
    let rig = Rig::new().await;
    let files = |file: Value, reason: Value| json!({"op": "files", "session_id": 1, "file": file, "reason": reason});
    let cases = [
        ("run_command", json!({"session_id":1,"command":"id","reason":"look"}),
            json!({"op":"run","session_id":1,"command":"id","timeout_seconds":null,"wait_seconds":null,"reason":"look","ask_first":false})),
        ("get_action", json!({"action_id":"a1","wait_seconds":5}), json!({"op":"get_action","action_id":"a1","wait_seconds":5})),
        ("cancel_action", json!({"action_id":"a1"}), json!({"op":"cancel_action","action_id":"a1"})),
        ("sftp_edit", json!({"session_id":1,"path":"/f","edits":[{"old_text":"a","new_text":"b"}],"reason":"r"}),
            files(json!({"kind":"edit","path":"/f","edits":[{"old_text":"a","new_text":"b","replace_all":false}]}), json!("r"))),
        ("sftp_delete", json!({"session_id":1,"path":"/f","reason":"r"}),
            files(json!({"kind":"delete","path":"/f","recursive":false}), json!("r"))),
        ("sftp_hash", json!({"session_id":1,"path":"/f","algorithm":"sha256"}),
            files(json!({"kind":"hash","path":"/f","algorithm":"sha256"}), json!(null))),
        ("open_tunnel", json!({"session_id":1,"direction":"local","bind_port":8080,"target":"db:5432","reason":"r"}),
            json!({"op":"tunnel","session_id":1,"reason":"r","tunnel":{"kind":"open","direction":"local","bind_address":"127.0.0.1","bind_port":8080,"target":"db:5432"}})),
        ("report_progress", json!({"message":"starting"}), json!({"op":"progress","session_id":null,"message":"starting"})),
    ];
    for (tool, arguments, expected) in cases {
        let result = rig.call(tool, arguments).await;
        assert_ne!(result.is_error, Some(true), "{tool}: {}", text(&result));
        assert!(result.structured_content.is_some(), "{tool}");
        let mut seen = rig.core.take();
        assert_eq!(seen.len(), 1, "{tool}");
        let mut request = seen.remove(0)["request"].take();
        // Absent and null mean the same.
        for (key, value) in expected.as_object().unwrap() {
            let got = request.as_object_mut().unwrap().remove(key).unwrap_or_default();
            assert_eq!(&got, value, "{tool}: {key}");
        }
        assert!(request.as_object().unwrap().values().all(Value::is_null), "{tool} sent more: {request}");
    }
    Ok(())
}

#[tokio::test]
async fn a_waiting_action_is_a_normal_answer_and_nobody_can_approve_it() -> TestResult {
    let rig = Rig::new().await;
    let result = rig.call("run_command", json!({"session_id":1,"command":"rm -rf /srv/x"})).await;
    assert_ne!(result.is_error, Some(true));
    assert_eq!(result.structured_content.unwrap()["status"], "pending_approval");
    let names: Vec<_> = rig.client.list_tools(None).await?.tools.iter().map(|t| t.name.to_string()).collect();
    for word in ["approve", "allow", "accept", "unlock", "vault", "settings", "key", "resume", "undo"] {
        assert!(!names.iter().any(|n| n.contains(word)), "a tool named *{word}* is offered: {names:?}");
    }
    let unknown = CallToolRequestParams::new("approve_action");
    assert!(rig.client.call_tool(unknown).await.is_err());
    Ok(())
}

#[tokio::test]
async fn errors_for_the_agent_pass_and_internal_ones_do_not() -> TestResult {
    let rig = Rig::new().await;
    let explained = rig.call("run_command", json!({"session_id":9,"command":"id"})).await;
    assert_eq!(explained.is_error, Some(true));
    assert!(text(&explained).contains("there is no session 9") && !text(&explained).contains(EXPLAINED), "{}", text(&explained));
    let internal = rig.call("get_overview", json!({})).await;
    assert_eq!(internal.is_error, Some(true));
    assert!(!text(&internal).contains("secret detail"), "{}", text(&internal));
    // A core that answers with the wrong thing.
    let wrong = rig.call("sftp_read", json!({"session_id":1,"path":"/f"})).await;
    assert_eq!(wrong.is_error, Some(true));
    // Wrong arguments never reach the core.
    rig.core.take();
    let extra = CallToolRequestParams::new("run_command")
        .with_arguments(json!({"session_id":1,"command":"id","approved":true}).as_object().unwrap().clone());
    let rejected = rig.client.call_tool(extra).await;
    assert!(rejected.is_err() || rejected.unwrap().is_error == Some(true));
    assert!(rig.core.take().is_empty());
    Ok(())
}

#[tokio::test]
async fn several_hosts_answer_separately() -> TestResult {
    let rig = Rig::new().await;
    let result = rig.call("run_on_hosts", json!({"session_ids":[2,1,9,1],"command":"uptime"})).await;
    let results = result.structured_content.unwrap()["results"].clone();
    let ids: Vec<_> = results.as_array().unwrap().iter().map(|r| r["session_id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [1, 2, 9], "each session once");
    assert_eq!(results[0]["result"]["output"], "out");
    assert_eq!(results[2]["error"], "there is no session 9");
    let many: Vec<u64> = (0..21).collect();
    for ids in [json!([]), json!(many)] {
        rig.core.take();
        assert_eq!(rig.call("run_on_hosts", json!({"session_ids":ids,"command":"id"})).await.is_error, Some(true));
        assert!(rig.core.take().is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn typing_sends_keys_and_returns_the_screen() -> TestResult {
    let rig = Rig::new().await;
    let result = rig.call("write_terminal", json!({"session_id":1,"text":":q!","keys":["enter","ctrl+c"]})).await;
    let content = result.structured_content.unwrap();
    assert_eq!(content["screen"], "root@h:~#");
    let seen = rig.core.take();
    assert_eq!(seen[0]["request"]["text"], ":q!\r\u{3}");
    assert_eq!(seen[1]["request"]["op"], "read_terminal");
    assert_eq!(rig.call("write_terminal", json!({"session_id":1,"keys":["f99"]})).await.is_error, Some(true));
    assert!(rig.core.take().is_empty());
    Ok(())
}

#[tokio::test]
async fn resources_and_prompts_can_be_read() -> TestResult {
    let rig = Rig::new().await;
    let read = async |uri: &str| match rig.client.read_resource(ReadResourceRequestParams::new(uri)).await {
        Ok(mut result) => match result.contents.remove(0) {
            ResourceContents::TextResourceContents { text, .. } => Ok(text),
            _ => Err("not a text".to_owned()),
        },
        Err(error) => Err(error.to_string()),
    };
    assert!(read("brossh://help").await?.contains("### sftp_edit"));
    let profiles: Value = serde_json::from_str(&read("brossh://profiles").await?)?;
    assert_eq!(profiles["profiles"][0], json!({"name":"prod","address":"op@h.example:22","auth_method":"password","access":"work"}));
    assert_eq!(read("brossh://tunnels").await?, r#"{"tunnels":[]}"#);
    assert_eq!(read("brossh://sessions/1/log").await?, "root@h:~#");
    assert!(!read("brossh://overview").await.unwrap_err().contains("secret detail"));
    assert!(read("brossh://vault").await.is_err());
    let mut arguments = serde_json::Map::new();
    arguments.insert("profile".into(), json!("prod"));
    let prompt = rig.client.get_prompt(GetPromptRequestParams::new("fix_login").with_arguments(arguments)).await?;
    assert!(serde_json::to_string(&prompt)?.contains("diagnose_login"));
    assert!(rig.client.get_prompt(GetPromptRequestParams::new("fix_login")).await.is_err());
    Ok(())
}

/// No tool may ask for a password or hand one out.
#[tokio::test]
async fn schemas_have_no_place_for_credentials() -> TestResult {
    fn fields(value: &Value, out: &mut Vec<String>) {
        if let Some(object) = value.as_object() {
            if let Some(properties) = object.get("properties").and_then(Value::as_object) {
                out.extend(properties.keys().cloned());
            }
            object.values().for_each(|v| fields(v, out));
        } else if let Some(list) = value.as_array() {
            list.iter().for_each(|v| fields(v, out));
        }
    }
    let rig = Rig::new().await;
    for tool in rig.client.list_tools(None).await?.tools {
        let mut names = vec![];
        fields(&serde_json::to_value(&tool)?, &mut names);
        for name in names {
            assert!(!api::FORBIDDEN_FIELD_WORDS.iter().any(|word| name.contains(word)), "{} has a field {name}", tool.name);
        }
    }
    Ok(())
}
