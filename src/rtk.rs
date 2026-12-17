//! Detects whether rtk's hook is registered for an agent, not merely whether `rtk` is on PATH.
//! Mirrors where `rtk init` writes its hooks (rtk-ai/rtk `src/hooks/init/`): an `rtk hook <agent>` command
//! (or Claude's legacy `rtk-rewrite.sh`) in the agent's global or project hook configuration.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::hook::on_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Copilot,
    Codex,
}

impl Agent {
    pub const ALL: [Agent; 3] = [Agent::Claude, Agent::Copilot, Agent::Codex];

    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Copilot => "copilot",
            Agent::Codex => "codex",
        }
    }
}

/// Directories searched for hook configuration.
#[derive(Debug, Clone)]
pub struct Locations {
    pub project: PathBuf,
    pub claude_dir: Option<PathBuf>,
    pub copilot_dir: Option<PathBuf>,
    pub codex_dir: Option<PathBuf>,
}

impl Locations {
    /// Same resolution as rtk: `$CLAUDE_CONFIG_DIR`, `$COPILOT_HOME`, `$CODEX_HOME`, else `~/.claude` etc.
    pub fn from_env(project: &Path) -> Self {
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = env("HOME").or_else(|| env("USERPROFILE"));
        let dir = |var: &str, sub: &str| env(var).or_else(|| home.as_ref().map(|h| h.join(sub)));
        Locations {
            project: project.to_path_buf(),
            claude_dir: dir("CLAUDE_CONFIG_DIR", ".claude"),
            copilot_dir: dir("COPILOT_HOME", ".copilot"),
            codex_dir: dir("CODEX_HOME", ".codex"),
        }
    }

    /// Hook configuration files the agent reads, global first.
    pub fn hook_files(&self, agent: Agent) -> Vec<PathBuf> {
        let p = &self.project;
        match agent {
            Agent::Claude => self
                .claude_dir
                .iter()
                .map(|d| d.join("settings.json"))
                .chain([p.join(".claude/settings.json"), p.join(".claude/settings.local.json")])
                .collect(),
            Agent::Copilot => {
                self.copilot_dir.iter().map(|d| d.join("hooks")).chain([p.join(".github/hooks")]).flat_map(|d| json_files(&d)).collect()
            }
            Agent::Codex => self.codex_dir.iter().map(|d| d.join("hooks.json")).chain([p.join(".codex/hooks.json")]).collect(),
        }
    }
}

fn json_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> =
        rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "json")).collect();
    v.sort();
    v
}

/// True when a PreToolUse hook running rtk for `agent` is registered and its `rtk` can be run.
pub fn hook_installed(loc: &Locations, agent: Agent) -> bool {
    loc.hook_files(agent).iter().any(|f| {
        let Some(root) = read_json(f) else { return false };
        pre_tool_use_commands(&root).into_iter().any(|cmd| is_rtk_hook(cmd, agent))
    })
}

/// Parses a JSON file, tolerating a UTF-8 BOM; `None` when missing or invalid.
pub fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Splits a hook command into its (unquoted) program and the rest; `None` for an unterminated quote.
pub fn split_program(cmd: &str) -> Option<(&str, &str)> {
    let cmd = cmd.trim();
    match cmd.strip_prefix(['"', '\'']) {
        Some(quoted) => {
            let q = if cmd.starts_with('"') { '"' } else { '\'' };
            let end = quoted.find(q)?;
            Some((&quoted[..end], &quoted[end + 1..]))
        }
        None => Some(cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""))),
    }
}

/// File name of a program path without a trailing `.exe`.
pub fn program_stem(program: &str) -> &str {
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
    file.len().checked_sub(4).filter(|&i| file.get(i..).is_some_and(|ext| ext.eq_ignore_ascii_case(".exe"))).map_or(file, |i| &file[..i])
}

/// Agents with a working rtk hook.
pub fn hooked_agents(loc: &Locations) -> Vec<Agent> {
    Agent::ALL.into_iter().filter(|&a| hook_installed(loc, a)).collect()
}

/// Commands under `hooks.PreToolUse` (any case): Claude/Codex nest them in matcher groups, Copilot lists them
/// directly, and Copilot may use per-shell or per-OS keys instead of `command`.
pub fn pre_tool_use_commands(root: &Value) -> Vec<&str> {
    let Some(hooks) = root.get("hooks").and_then(Value::as_object) else { return Vec::new() };
    hooks
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("PreToolUse"))
        .filter_map(|(_, v)| v.as_array())
        .flatten()
        .flat_map(|entry| match entry.get("hooks").and_then(Value::as_array) {
            Some(nested) => nested.iter().collect::<Vec<_>>(),
            None => vec![entry],
        })
        .flat_map(|h| ["command", "bash", "powershell", "windows", "linux", "osx"].into_iter().filter_map(|k| h.get(k)?.as_str()))
        .collect()
}

/// Converts a Git Bash / MSYS drive path like `/c/Users/...` to `c:/Users/...` on Windows.
fn resolve_program_path(program: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let b = program.as_bytes();
        if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b'/' {
            return PathBuf::from(format!("{}:{}", b[1] as char, &program[2..]));
        }
    }
    PathBuf::from(program)
}

/// `rtk hook <agent>` with a bare, absolute or quoted `rtk` program that resolves; for Claude also the legacy script.
pub fn is_rtk_hook(cmd: &str, agent: Agent) -> bool {
    let cmd = cmd.trim();
    if agent == Agent::Claude && cmd.contains("rtk-rewrite.sh") {
        return on_path("rtk");
    }
    let Some((program, rest)) = split_program(cmd) else { return false };
    let mut args = rest.split_whitespace();
    if args.next() != Some("hook") || args.next() != Some(agent.name()) {
        return false;
    }
    if !program_stem(program).eq_ignore_ascii_case("rtk") {
        return false;
    }
    if program.contains(['/', '\\']) { resolve_program_path(program).is_file() } else { on_path(program) }
}

#[cfg(test)]
mod tests;
