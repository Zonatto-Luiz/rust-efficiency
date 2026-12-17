use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-rtk-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A fake rtk binary, so detection doesn't depend on this machine's PATH.
fn fake_rtk(dir: &Path) -> String {
    let exe = dir.join("bin").join("rtk.exe");
    write(&exe, "");
    exe.display().to_string()
}

fn locations(dir: &Path) -> Locations {
    Locations {
        project: dir.join("project"),
        claude_dir: Some(dir.join("home/.claude")),
        copilot_dir: Some(dir.join("home/.copilot")),
        codex_dir: Some(dir.join("home/.codex")),
    }
}

fn json(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap()
}

fn claude_settings(cmd: &str) -> String {
    json(&serde_json::json!({ "hooks": { "PreToolUse": [ { "matcher": "Bash", "hooks": [ { "type": "command", "command": cmd } ] } ] } }))
}

#[test]
fn recognizes_rtk_hook_commands() {
    let dir = temp_dir("cmds");
    let rtk = fake_rtk(&dir);
    assert!(is_rtk_hook(&format!("{rtk} hook claude"), Agent::Claude));
    assert!(is_rtk_hook(&format!("\"{rtk}\" hook copilot"), Agent::Copilot));
    assert!(is_rtk_hook(&format!("'{rtk}' hook codex\n"), Agent::Codex));
    assert!(!is_rtk_hook(&format!("{rtk} hook claude"), Agent::Copilot), "wrong agent");
    assert!(!is_rtk_hook(&format!("{rtk} rewrite"), Agent::Claude));
    assert!(!is_rtk_hook("rust-efficiency hook", Agent::Claude));
    assert!(!is_rtk_hook("\"unterminated hook claude", Agent::Claude));
    let missing = dir.join("gone").join("rtk.exe").display().to_string();
    assert!(!is_rtk_hook(&format!("\"{missing}\" hook claude"), Agent::Claude), "rtk binary must exist");
    assert_eq!(is_rtk_hook("rtk hook claude", Agent::Claude), on_path("rtk"));
    assert_eq!(is_rtk_hook("~/.claude/hooks/rtk-rewrite.sh", Agent::Claude), on_path("rtk"));
    assert!(!is_rtk_hook("~/.claude/hooks/rtk-rewrite.sh", Agent::Copilot));
    #[cfg(windows)]
    if let Some((drive, rest)) = rtk.split_once(':') {
        let msys = format!("/{}{}", drive.to_ascii_lowercase(), rest.replace('\\', "/"));
        assert!(is_rtk_hook(&format!("{msys} hook claude"), Agent::Claude), "MSYS path {msys}");
    }
}

#[test]
fn finds_claude_hook_globally_or_in_project() {
    let dir = temp_dir("claude");
    let rtk = fake_rtk(&dir);
    let loc = locations(&dir);
    assert!(hooked_agents(&loc).is_empty());

    write(&dir.join("home/.claude/settings.json"), &claude_settings(&format!("{rtk} hook claude")));
    assert_eq!(hooked_agents(&loc), vec![Agent::Claude]);

    std::fs::remove_file(dir.join("home/.claude/settings.json")).unwrap();
    write(&dir.join("project/.claude/settings.local.json"), &format!("\u{feff}{}", claude_settings(&format!("{rtk} hook claude"))));
    assert!(hook_installed(&loc, Agent::Claude), "project settings, with BOM");
}

#[test]
fn ignores_rtk_hooks_outside_pre_tool_use() {
    let dir = temp_dir("events");
    let rtk = fake_rtk(&dir);
    let v = serde_json::json!({ "hooks": { "PostToolUse": [ { "hooks": [ { "type": "command", "command": format!("{rtk} hook claude") } ] } ] } });
    write(&dir.join("home/.claude/settings.json"), &json(&v));
    write(&dir.join("project/.claude/settings.json"), "{ not json");
    assert!(!hook_installed(&locations(&dir), Agent::Claude));
}

#[test]
fn finds_copilot_hook_in_any_hooks_file() {
    let dir = temp_dir("copilot");
    let rtk = fake_rtk(&dir);
    let loc = locations(&dir);
    write(
        &dir.join("project/.github/hooks/rust-efficiency.json"),
        r#"{"version":1,"hooks":{"preToolUse":[{"type":"command","command":"rust-efficiency hook"}]}}"#,
    );
    assert!(!hook_installed(&loc, Agent::Copilot));

    let v = serde_json::json!({ "version": 1, "hooks": { "PreToolUse": [ { "type": "command", "command": format!("{rtk} hook copilot"), "timeout": 5 } ] } });
    write(&dir.join("project/.github/hooks/rtk-rewrite.json"), &json(&v));
    assert_eq!(hooked_agents(&loc), vec![Agent::Copilot]);

    std::fs::remove_file(dir.join("project/.github/hooks/rtk-rewrite.json")).unwrap();
    let v =
        serde_json::json!({ "version": 1, "hooks": { "preToolUse": [ { "type": "command", "bash": format!("{rtk} hook copilot") } ] } });
    write(&dir.join("home/.copilot/hooks/rtk.json"), &json(&v));
    assert!(hook_installed(&loc, Agent::Copilot), "global, per-shell key");
}

#[test]
fn finds_codex_hook() {
    let dir = temp_dir("codex");
    let rtk = fake_rtk(&dir);
    write(&dir.join("project/.codex/hooks.json"), &claude_settings(&format!("{rtk} hook codex")));
    assert_eq!(hooked_agents(&locations(&dir)), vec![Agent::Codex]);
}
