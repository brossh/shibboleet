use brossh_control::{agent::*, api::AgentAction, Command};

#[test]
fn command_text_is_redacted_in_logs_but_not_on_the_wire() {
    let command = Command::Agent {
        request: AgentRequest::Run {
            session_id: 7, command: "echo hidden-password".into(), timeout_seconds: None, wait_seconds: None, reason: None, ask_first: false,
        },
    };
    assert!(!format!("{command:?}").contains("hidden-password"));
    assert_eq!(serde_json::to_value(&command).unwrap()["request"]["command"], "echo hidden-password");
}

#[test]
fn file_contents_are_redacted_in_logs() {
    let edit = TextEdit { old_text: "hidden-password".into(), new_text: "hidden-password".into(), replace_all: false };
    for file in [
        FileOp::Write { path: "/f".into(), content: "hidden-password".into(), overwrite: true, expected_sha256: None },
        FileOp::Edit { path: "/f".into(), edits: vec![edit] },
    ] {
        assert!(!format!("{:?}", AgentAction::Files { file: file.clone() }).contains("hidden-password"));
        let command = Command::Agent { request: AgentRequest::Files { session_id: 1, file, reason: None } };
        assert!(!format!("{command:?}").contains("hidden-password"));
    }
}
