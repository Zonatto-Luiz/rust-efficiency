//! PreToolUse hook: routes agent `cargo check|build|clippy|test` calls through the compactor.
//! Handles Claude Code (`hookSpecificOutput.updatedInput`) and Copilot (`modifiedArgs`) payloads.

use std::io::Read;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::rtk::{self, Agent, Locations};

static CARGO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*cargo\s+(check|build|clippy|test)(\s.*)?$").unwrap());

/// Rewrites a plain cargo command; compound shell commands and explicit formats are left alone.
/// `cargo test` is left to rtk when `rtk_hooked()` says rtk's hook will rewrite it; only asked for `test`.
pub fn rewrite_command(cmd: &str, rtk_hooked: impl FnOnce() -> bool) -> Option<String> {
    if cmd.contains(['|', ';', '>', '<', '`', '\n']) || cmd.contains("&&") || cmd.contains("$(") || cmd.contains("--message-format") {
        return None;
    }
    let caps = CARGO.captures(cmd)?;
    let sub = &caps[1];
    if sub == "test" && rtk_hooked() {
        return None;
    }
    let rest = caps.get(2).map(|m| m.as_str().trim()).unwrap_or("");
    Some(if rest.is_empty() { format!("rust-efficiency {sub}") } else { format!("rust-efficiency {sub} {rest}") })
}

pub fn on_path(exe: &str) -> bool {
    which(exe).is_some()
}

/// First `exe` (or `exe.exe`) on PATH.
pub fn which(exe: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).flat_map(|dir| [dir.join(exe), dir.join(format!("{exe}.exe"))]).find(|p| p.is_file())
}

/// Builds the hook's stdout for one event; `None` means "no decision".
/// `rtk_hooked(agent)` reports whether rtk's hook is registered for the agent that sent the payload.
pub fn respond(input: &Value, rtk_hooked: impl Fn(Agent) -> bool) -> Option<Value> {
    // Claude Code / Copilot "VS Code compatible" payload.
    if let Some(tool_input) = input.get("tool_input") {
        let cmd = tool_input.get("command")?.as_str()?;
        // Claude sends these; Copilot's compatible payload does not.
        let is_claude =
            input.get("tool_use_id").is_some() || input.get("transcript_path").is_some() || input.get("permission_mode").is_some();
        let agent = if is_claude { Agent::Claude } else { Agent::Copilot };
        let new = rewrite_command(cmd, || rtk_hooked(agent))?;
        let mut updated = tool_input.clone();
        updated["command"] = Value::String(new);
        return Some(if is_claude {
            json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "updatedInput": updated } })
        } else {
            json!({ "modifiedArgs": updated })
        });
    }
    // Copilot camelCase payload.
    let args = input.get("toolArgs")?;
    let args = match args {
        Value::String(s) => serde_json::from_str::<Value>(s).ok()?,
        other => other.clone(),
    };
    let cmd = args.get("command")?.as_str()?;
    let new = rewrite_command(cmd, || rtk_hooked(Agent::Copilot))?;
    let mut updated = args.clone();
    updated["command"] = Value::String(new);
    Some(json!({ "modifiedArgs": updated }))
}

/// The rewritten command in a [`respond`] output (Claude or Copilot shape).
pub fn rewritten_command(out: &Value) -> Option<&str> {
    out.pointer("/hookSpecificOutput/updatedInput/command").or_else(|| out.pointer("/modifiedArgs/command"))?.as_str()
}

/// Never fails: a crashing PreToolUse hook makes Copilot deny the tool call.
pub fn run() -> i32 {
    let mut buf = String::new();
    if std::io::stdin().read_to_string(&mut buf).is_err() {
        return 0;
    }
    let Ok(input) = serde_json::from_str::<Value>(&buf) else { return 0 };
    let project = input.get("cwd").and_then(Value::as_str).map(PathBuf::from).or_else(|| std::env::current_dir().ok());
    let rtk_hooked = |agent| project.as_deref().is_some_and(|p| rtk::hook_installed(&Locations::from_env(p), agent));
    if let Some(out) = respond(&input, rtk_hooked) {
        println!("{out}");
        // The agent ran raw cargo despite the instructions: worth knowing, costs it no tokens.
        if let Some(cmd) = rewritten_command(&out) {
            crate::feedback::record("hook-rewrite", &cmd.replacen("rust-efficiency ", "cargo ", 1));
        }
    }
    0
}

#[cfg(test)]
mod tests;
