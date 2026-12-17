use super::*;

#[test]
fn rewrites_plain_cargo_commands() {
    assert_eq!(rewrite_command("cargo check", || false).as_deref(), Some("rust-efficiency check"));
    assert_eq!(
        rewrite_command("  cargo clippy --workspace --release", || false).as_deref(),
        Some("rust-efficiency clippy --workspace --release")
    );
    assert_eq!(rewrite_command("cargo test -p game water", || false).as_deref(), Some("rust-efficiency test -p game water"));
}

#[test]
fn leaves_other_commands_alone() {
    for cmd in [
        "cargo run -p game",
        "cargo check | tail",
        "cargo build && ./run",
        "cargo check --message-format=short",
        "cargo checkout",
        "rtk cargo check",
        "git status",
    ] {
        assert_eq!(rewrite_command(cmd, || false), None, "{cmd}");
    }
}

#[test]
fn defers_tests_to_rtk() {
    assert_eq!(rewrite_command("cargo test", || true), None);
    assert!(rewrite_command("cargo check", || panic!("only asked for test")).is_some());
}

#[test]
fn claude_payload_gets_updated_input() {
    let input = json!({
        "session_id": "s", "transcript_path": "/t", "tool_use_id": "x", "hook_event_name": "PreToolUse",
        "tool_name": "Bash", "tool_input": { "command": "cargo check -p a", "description": "check" }
    });
    let out = respond(&input, |_| false).unwrap();
    assert_eq!(out["hookSpecificOutput"]["updatedInput"]["command"], "rust-efficiency check -p a");
    assert_eq!(out["hookSpecificOutput"]["updatedInput"]["description"], "check");
}

#[test]
fn copilot_payloads_get_modified_args() {
    let compat = json!({ "hook_event_name": "PreToolUse", "session_id": "s", "timestamp": "t", "tool_name": "Bash", "tool_input": { "command": "cargo build" } });
    assert_eq!(respond(&compat, |_| false).unwrap()["modifiedArgs"]["command"], "rust-efficiency build");

    let camel = json!({ "sessionId": "s", "toolName": "bash", "toolArgs": "{\"command\":\"cargo clippy\"}" });
    assert_eq!(respond(&camel, |_| false).unwrap()["modifiedArgs"]["command"], "rust-efficiency clippy");
}

#[test]
fn no_decision_for_unrelated_tools() {
    let input = json!({ "tool_use_id": "x", "tool_name": "Read", "tool_input": { "file_path": "a.rs" } });
    assert!(respond(&input, |_| false).is_none());
}

#[test]
fn defers_tests_only_to_the_sending_agents_rtk_hook() {
    let claude = json!({ "tool_use_id": "x", "tool_name": "Bash", "tool_input": { "command": "cargo test" } });
    let compat = json!({ "tool_name": "Bash", "tool_input": { "command": "cargo test" } });
    let camel = json!({ "toolName": "bash", "toolArgs": { "command": "cargo test" } });
    let only_claude = |a| a == Agent::Claude;
    assert!(respond(&claude, only_claude).is_none());
    assert_eq!(respond(&compat, only_claude).unwrap()["modifiedArgs"]["command"], "rust-efficiency test");
    assert_eq!(respond(&camel, only_claude).unwrap()["modifiedArgs"]["command"], "rust-efficiency test");
    let only_copilot = |a| a == Agent::Copilot;
    assert!(respond(&compat, only_copilot).is_none());
    assert!(respond(&camel, only_copilot).is_none());
    assert!(respond(&claude, only_copilot).is_some());
}

#[test]
fn rewritten_command_reads_claude_and_copilot_outputs() {
    let claude = json!({"tool_input": {"command": "cargo check -p a"}, "tool_use_id": "t"});
    let out = respond(&claude, |_| false).unwrap();
    assert_eq!(rewritten_command(&out), Some("rust-efficiency check -p a"));
    let copilot = json!({"toolArgs": "{\"command\":\"cargo clippy\"}"});
    let out = respond(&copilot, |_| false).unwrap();
    assert_eq!(rewritten_command(&out), Some("rust-efficiency clippy"));
    assert_eq!(rewritten_command(&json!({})), None);
}
