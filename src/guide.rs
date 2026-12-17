//! The agent instructions, served by the binary instead of copied into every repository.
//!
//! `init` writes only stable pointers (a short `AGENTS.md` block, skills that name a topic). The full text lives
//! here, so installing a newer binary updates every repository at once. Claude Code gets the main text through a
//! `SessionStart` hook (`rust-efficiency session-start`); other agents run `rust-efficiency guide [topic]`.

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::init::{self, Action};

const INSTRUCTIONS: &str = include_str!("../templates/guide/instructions.md");
const RULES: &str = include_str!("../templates/guide/rules.md");
const FIX_BUILD: &str = include_str!("../templates/guide/fix-build.md");
const NAVIGATE: &str = include_str!("../templates/guide/navigate.md");

/// Topic names `guide` accepts, with what each prints.
pub const TOPICS: [(&str, &str); 4] = [
    ("fix-build", "fixing compile errors, lints and failing tests"),
    ("navigate", "finding and reading code"),
    ("rules", "Rust habits that save compile-fix rounds"),
    ("all", "every topic"),
];

/// The text for `topic`, or the main instructions plus the rules when `topic` is `None`.
pub fn text(topic: Option<&str>) -> Result<String, String> {
    let head = format!("# rust-efficiency {}: instructions\n\n", env!("CARGO_PKG_VERSION"));
    let body = match topic {
        None => format!("{}\n{}\n{}", lf(INSTRUCTIONS), lf(RULES), topics_line()),
        Some("fix-build") => lf(FIX_BUILD),
        Some("navigate") => lf(NAVIGATE),
        Some("rules") => lf(RULES),
        Some("all") => [INSTRUCTIONS, RULES, FIX_BUILD, NAVIGATE].map(lf).join("\n"),
        Some(other) => {
            let names: Vec<&str> = TOPICS.iter().map(|(n, _)| *n).collect();
            return Err(format!("unknown topic `{other}`; topics: {}", names.join(", ")));
        }
    };
    Ok(format!("{head}{body}"))
}

fn topics_line() -> String {
    let list: Vec<String> = TOPICS.iter().filter(|(n, _)| *n != "all").map(|(n, what)| format!("`{n}` ({what})")).collect();
    format!("More: `rust-efficiency guide <topic>`, topics: {}.\n", list.join(", "))
}

fn lf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// `SessionStart` hook: prints the main instructions as Claude Code's `additionalContext`, plus a one-line notice
/// when this repository's init-managed files are out of date. Never fails: a broken hook must not block a session.
pub fn session_start() -> String {
    let payload = read_payload();
    let root = payload
        .as_ref()
        .and_then(|v| v.get("cwd")?.as_str().map(PathBuf::from))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let mut context = text(None).unwrap_or_default();
    if let Some(notice) = drift_notice(&root) {
        context.push('\n');
        context.push_str(&notice);
        context.push('\n');
    }
    json!({ "hookSpecificOutput": { "hookEventName": "SessionStart", "additionalContext": context } }).to_string()
}

/// The hook's JSON payload from stdin; `None` when run by hand from a terminal or when stdin isn't JSON.
fn read_payload() -> Option<Value> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return None;
    }
    let mut buf = String::new();
    stdin.lock().read_to_string(&mut buf).ok()?;
    serde_json::from_str(&buf).ok()
}

/// One line naming the files `init` would change, when the repository was initialized and has drifted.
pub fn drift_notice(root: &Path) -> Option<String> {
    let agents = crate::doctor::detect_agents(root);
    if !(agents.claude || agents.copilot || agents.codex) {
        return None;
    }
    let changes = init::init(root, agents, true, false).ok()?;
    let pending: Vec<String> = changes
        .iter()
        .filter(|c| matches!(c.action, Action::Create | Action::Update | Action::Remove))
        .map(|c| c.path.display().to_string().replace('\\', "/"))
        .collect();
    (!pending.is_empty()).then(|| {
        format!(
            "Note: this repository's rust-efficiency files are out of date ({}). Tell the user to run `rust-efficiency init` on the main branch; don't run it unasked.",
            pending.join(", ")
        )
    })
}

#[cfg(test)]
mod tests;
