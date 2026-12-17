//! Installs the shared agent configuration into a repository, idempotently.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde_json::{Map, Value, json};

use crate::doctor::own_subcommand;

const AGENTS_BLOCK: &str = include_str!("../templates/AGENTS.block.md");
const SKILL_FIX: &str = include_str!("../templates/skills/rust-fix-build/SKILL.md");
const SKILL_NAV: &str = include_str!("../templates/skills/rust-navigate/SKILL.md");

const BEGIN: &str = "<!-- rust-efficiency:begin";
const END: &str = "<!-- rust-efficiency:end -->";
const OWNED_MARKER: &str = "<!-- managed by rust-efficiency init -->";
pub const HOOK_COMMAND: &str = "rust-efficiency hook";
/// Claude Code `SessionStart` hook: injects the binary's current instructions (see [`crate::guide`]).
pub const SESSION_START_COMMAND: &str = "rust-efficiency session-start";
/// Rule files init wrote before the instructions moved into the binary; removed on init and uninstall when init owns them.
const LEGACY_RULE_FILES: [&str; 2] = [".claude/rules/rust.md", ".github/instructions/rust.instructions.md"];
/// Deny rule written by init before 2026-12; current versions remove it on init and uninstall.
const LEGACY_WORKTREES_DENY: &str = "Read(./.claude/worktrees/**)";
/// Records of the settings values init added (see [`record`]), next to the settings files they describe.
const CLAUDE_RECORD: &str = ".claude/rust-efficiency.json";
const VSCODE_RECORD: &str = ".vscode/rust-efficiency.json";
/// Subcommands that only read source (or, for `feedback`, append to a local file outside the repo); safe to pre-approve.
const READ_ONLY: [&str; 8] = ["outline", "map", "find", "read", "audit", "log", "feedback", "guide"];
/// Subcommands that compile and run code (build scripts, proc macros, tests); pre-approved only with `--allow-exec`.
const EXECUTES: [&str; 5] = ["check", "build", "clippy", "test", "verify"];

#[derive(Debug, Clone, Copy)]
pub struct Agents {
    pub copilot: bool,
    pub claude: bool,
    pub codex: bool,
}

impl Agents {
    pub fn parse(s: &str) -> Result<Self> {
        let mut a = Agents { copilot: false, claude: false, codex: false };
        for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            match part {
                "copilot" => a.copilot = true,
                "claude" => a.claude = true,
                "codex" => a.codex = true,
                "all" => a = Agents { copilot: true, claude: true, codex: true },
                other => bail!("unknown agent `{other}` (expected copilot, claude, codex, all)"),
            }
        }
        Ok(a)
    }
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Create,
    Update,
    Remove,
    Unchanged,
    Skipped(String),
    /// Left in place on purpose (not something init owns); informational, not a failure.
    Kept(String),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InitOptions {
    pub dry_run: bool,
    pub allow_exec: bool,
    pub revoke_exec: bool,
}

#[derive(Debug)]
pub struct Change {
    pub path: PathBuf,
    pub action: Action,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = self.path.display().to_string().replace('\\', "/");
        match &self.action {
            Action::Create => write!(f, "create    {p}"),
            Action::Update => write!(f, "update    {p}"),
            Action::Remove => write!(f, "remove    {p}"),
            Action::Unchanged => write!(f, "unchanged {p}"),
            Action::Skipped(why) => write!(f, "skipped   {p}: {why}"),
            Action::Kept(why) => write!(f, "kept      {p}: {why}"),
        }
    }
}

enum Planned {
    Write(String),
    Remove,
    Skip(String),
    Keep(String),
}

/// Plans every file change; writes them unless `dry_run`. `allow_exec` pre-approves the cargo wrappers.
pub fn init(root: &Path, agents: Agents, dry_run: bool, allow_exec: bool) -> Result<Vec<Change>> {
    init_with_options(root, agents, InitOptions { dry_run, allow_exec, revoke_exec: false })
}

/// Like `init`, with full options including `--revoke-exec` and migration cleanup of superseded files.
pub fn init_with_options(root: &Path, agents: Agents, opts: InitOptions) -> Result<Vec<Change>> {
    let mut plan: Vec<(PathBuf, Planned)> = Vec::new();
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
    let from_res = |r: Result<String, String>| match r {
        Ok(s) => Planned::Write(s),
        Err(why) => Planned::Skip(why),
    };

    plan.push(("AGENTS.md".into(), Planned::Write(upsert_block(read("AGENTS.md").as_deref(), &lf(AGENTS_BLOCK)))));

    if agents.claude {
        let current = read("CLAUDE.md");
        if !current.as_deref().is_some_and(|c| c.lines().any(|l| l.trim() == "@AGENTS.md")) {
            let block = format!("{BEGIN} -->\n@AGENTS.md\n{END}\n");
            plan.push(("CLAUDE.md".into(), Planned::Write(upsert_block(current.as_deref(), &block))));
        }
        let merged = merge_json(read(".claude/settings.json"), &claude_settings(opts.allow_exec))
            .and_then(|text| strip_legacy_deny_json(&text))
            .and_then(|text| if opts.revoke_exec { strip_exec_grants_json(&text) } else { Ok(text) });
        let merged_ok = merged.is_ok();
        plan.push((".claude/settings.json".into(), from_res(merged)));
        if merged_ok
            && let Some(planned) = plan_record(
                read(".claude/settings.json").as_deref(),
                read(CLAUDE_RECORD).as_deref(),
                &tracked_claude(),
                claude_was_initialized(read(".claude/settings.json").as_deref()),
            )
        {
            plan.push((CLAUDE_RECORD.into(), planned));
        }
    } else if opts.revoke_exec
        && let Some(text) = read(".claude/settings.json")
        && let Some(planned) = plan_revoke_file(&text)
    {
        plan.push((".claude/settings.json".into(), planned));
    }

    if opts.revoke_exec
        && let Some(text) = read(".claude/settings.local.json")
        && let Some(planned) = plan_revoke_file(&text)
    {
        plan.push((".claude/settings.local.json".into(), planned));
    }

    if agents.copilot {
        // Copilot also reads .claude/settings.json hooks; writing both causes duplicate hook runs.
        if !agents.claude {
            plan.push((
                ".github/hooks/rust-efficiency.json".into(),
                from_res(merge_json(read(".github/hooks/rust-efficiency.json"), &copilot_hooks())),
            ));
        }
        let merged = merge_json(read(".vscode/settings.json"), &vscode_settings());
        let merged_ok = merged.is_ok();
        plan.push((".vscode/settings.json".into(), from_res(merged)));
        if merged_ok
            && let Some(planned) = plan_record(
                read(".vscode/settings.json").as_deref(),
                read(VSCODE_RECORD).as_deref(),
                &vscode_settings(),
                vscode_was_initialized(read("AGENTS.md").as_deref()),
            )
        {
            plan.push((VSCODE_RECORD.into(), planned));
        }
    }

    let mut skill_dirs = Vec::new();
    if agents.claude {
        skill_dirs.push(".claude/skills");
    } else if agents.copilot {
        skill_dirs.push(".github/skills");
    }
    if agents.codex {
        skill_dirs.push(".agents/skills");
    }
    for dir in skill_dirs {
        for (name, body) in [("rust-fix-build", SKILL_FIX), ("rust-navigate", SKILL_NAV)] {
            let rel = format!("{dir}/{name}/SKILL.md");
            plan.push((rel.clone().into(), from_res(owned(read(&rel), &skill_content(body, name, dir == ".claude/skills")))));
        }
    }

    // Migrate away from Copilot-only hook/rules/skills when Claude is enabled, so Copilot doesn't load duplicates.
    // Removals go last, and only for planned writes: apply_plan stops at the first failed write.
    if agents.claude {
        let will_write = |plan: &[(PathBuf, Planned)], rel: &str| {
            plan.iter().any(|(p, planned)| p == Path::new(rel) && matches!(planned, Planned::Write(_)))
        };
        if will_write(&plan, ".claude/settings.json")
            && let Some(text) = read(".github/hooks/rust-efficiency.json")
            && let Some(planned) = plan_strip_copilot_hook(&text)
        {
            plan.push((".github/hooks/rust-efficiency.json".into(), planned));
        }
        for name in ["rust-fix-build", "rust-navigate"] {
            let rel = format!(".github/skills/{name}/SKILL.md");
            if will_write(&plan, &format!(".claude/skills/{name}/SKILL.md"))
                && let Some(text) = read(&rel)
                && text.contains(OWNED_MARKER)
            {
                plan.push((rel.into(), Planned::Remove));
            }
        }
    }

    // The rules now come from `rust-efficiency guide`; drop the copies earlier versions wrote.
    for rel in LEGACY_RULE_FILES {
        if read(rel).is_some_and(|text| text.contains(OWNED_MARKER)) {
            plan.push((rel.into(), Planned::Remove));
        }
    }

    apply_plan(root, plan, opts.dry_run)
}

/// A skill file: its frontmatter (what agents match on) and a pointer to `rust-efficiency guide <topic>`, so the steps
/// follow the installed binary. Claude Code expands `` !`cmd` `` when it loads the skill; other agents run the command.
fn skill_content(template: &str, name: &str, claude: bool) -> String {
    let topic = name.trim_start_matches("rust-");
    let steps = if claude {
        format!("!`rust-efficiency guide {topic}`\n\nIf no steps appear above, run `rust-efficiency guide {topic}` and follow them.")
    } else {
        format!(
            "Run `rust-efficiency guide {topic}` and follow the steps it prints. They come from the installed binary, so they stay current without editing this file."
        )
    };
    lf(template).replacen("---\n\n", &format!("---\n{OWNED_MARKER}\n\n"), 1).replace("{{steps}}", &steps)
}

/// Revokes execution allow rules (`check|build|clippy|test|verify` and `*`) from Claude settings files.
pub fn revoke_exec(root: &Path, dry_run: bool) -> Result<Vec<Change>> {
    let mut plan = Vec::new();
    for rel in [".claude/settings.json", ".claude/settings.local.json"] {
        if let Ok(text) = std::fs::read_to_string(root.join(rel))
            && let Some(planned) = plan_revoke_file(&text)
        {
            plan.push((PathBuf::from(rel), planned));
        }
    }
    apply_plan(root, plan, dry_run)
}

/// Removes managed blocks, hooks, permissions, and init-owned files while preserving user content.
pub fn uninstall(root: &Path, dry_run: bool) -> Result<Vec<Change>> {
    let mut plan: Vec<(PathBuf, Planned)> = Vec::new();
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();

    for rel in ["AGENTS.md", "CLAUDE.md"] {
        if let Some(text) = read(rel)
            && let Some(cleaned) = remove_block(&text)
        {
            let planned = if cleaned.trim().is_empty() { Planned::Remove } else { Planned::Write(cleaned) };
            plan.push((rel.into(), planned));
        }
    }

    // Legacy rule files are init's only if marked; current init never writes them, so a hand-written one is not ours to report.
    for rel in LEGACY_RULE_FILES {
        if read(rel).is_some_and(|text| text.contains(OWNED_MARKER)) {
            plan.push((rel.into(), Planned::Remove));
        }
    }

    for rel in [
        ".claude/skills/rust-fix-build/SKILL.md",
        ".claude/skills/rust-navigate/SKILL.md",
        ".github/skills/rust-fix-build/SKILL.md",
        ".github/skills/rust-navigate/SKILL.md",
        ".agents/skills/rust-fix-build/SKILL.md",
        ".agents/skills/rust-navigate/SKILL.md",
    ] {
        if let Some(text) = read(rel) {
            if text.contains(OWNED_MARKER) {
                plan.push((rel.into(), Planned::Remove));
            } else {
                plan.push((rel.into(), Planned::Skip("not managed by rust-efficiency; remove by hand".into())));
            }
        }
    }

    if let Some(text) = read(".github/hooks/rust-efficiency.json")
        && let Some(planned) = plan_strip_copilot_hook(&text)
    {
        plan.push((".github/hooks/rust-efficiency.json".into(), planned));
    }

    if let Some(text) = read(".claude/settings.local.json")
        && let (Some(planned), _) = plan_clean_settings(&text, None)
    {
        plan.push((".claude/settings.local.json".into(), planned));
    }

    let agents_md = read("AGENTS.md");
    for (rel, record_rel, tracked) in
        [(".claude/settings.json", CLAUDE_RECORD, tracked_claude()), (".vscode/settings.json", VSCODE_RECORD, vscode_settings())]
    {
        let record_text = read(record_rel);
        let settings_text = read(rel);
        let legacy = record_text.is_none()
            && if record_rel == CLAUDE_RECORD {
                claude_was_initialized(settings_text.as_deref())
            } else {
                vscode_was_initialized(agents_md.as_deref())
            };
        let owned = match record_text.as_deref() {
            Some(t) => record::parse(t).unwrap_or_default(),
            None if legacy => settings_text.as_deref().map(|t| legacy_owned(t, &tracked)).unwrap_or_default(),
            None => Vec::new(),
        };
        let mut settings_skipped = false;
        if let Some(text) = settings_text {
            let (planned, kept) = plan_clean_settings(&text, Some((&tracked, &owned)));
            if let Some(planned) = planned {
                settings_skipped = matches!(planned, Planned::Skip(_));
                plan.push((rel.into(), planned));
            }
            if !kept.is_empty() {
                let why = format!("{} not recorded as added by init; remove by hand if unwanted", kept.join(", "));
                plan.push((rel.into(), Planned::Keep(why)));
            }
        }
        if record_text.is_some() && !settings_skipped {
            plan.push((record_rel.into(), Planned::Remove));
        }
    }

    apply_plan(root, plan, dry_run)
}

fn apply_plan(root: &Path, plan: Vec<(PathBuf, Planned)>, dry_run: bool) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    for (rel, planned) in plan {
        let path = root.join(&rel);
        let action = match &planned {
            Planned::Skip(why) => Action::Skipped(why.clone()),
            Planned::Keep(why) => Action::Kept(why.clone()),
            Planned::Remove => {
                if path.exists() {
                    Action::Remove
                } else {
                    Action::Unchanged
                }
            }
            Planned::Write(content) => match std::fs::read_to_string(&path) {
                Ok(old) if normalize(&old) == normalize(content) => Action::Unchanged,
                Ok(_) => Action::Update,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Action::Create,
                Err(e) => Action::Skipped(format!("could not read existing file: {e}")),
            },
        };
        if !dry_run {
            match (&action, &planned) {
                (Action::Create | Action::Update, Planned::Write(content)) => {
                    if let Some(dir) = path.parent() {
                        std::fs::create_dir_all(dir)?;
                    }
                    std::fs::write(&path, content)?;
                }
                (Action::Remove, Planned::Remove) => {
                    std::fs::remove_file(&path)?;
                    prune_empty_parents(root, path.parent());
                }
                _ => {}
            }
        }
        changes.push(Change { path: rel, action });
    }
    Ok(changes)
}

fn prune_empty_parents(root: &Path, mut dir: Option<&Path>) {
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) {
            break;
        }
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n").trim_end().to_string()
}

/// Templates may be checked out with CRLF on Windows.
fn lf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// Replaces the managed block, or appends it, leaving the rest of the file untouched.
pub fn upsert_block(current: Option<&str>, block: &str) -> String {
    let block = block.trim_end();
    let Some(cur) = current else { return format!("{block}\n") };
    let cur = cur.replace("\r\n", "\n");
    if let Some((start, end)) = block_span(&cur) {
        return format!("{}{}{}", &cur[..start], block, &cur[end + END.len()..]);
    }
    let sep = if cur.ends_with("\n\n") {
        ""
    } else if cur.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{cur}{sep}{block}\n")
}

/// Byte offsets of the managed block's BEGIN and END markers; END is searched after BEGIN, so an END quoted earlier in the file is ignored.
fn block_span(cur: &str) -> Option<(usize, usize)> {
    let start = cur.find(BEGIN)?;
    let end = start + cur[start..].find(END)?;
    Some((start, end))
}

/// Removes the managed block from `current`, returning `None` if no managed block is present.
pub fn remove_block(current: &str) -> Option<String> {
    let cur = current.replace("\r\n", "\n");
    let (start, end) = block_span(&cur)?;
    let before = cur[..start].trim_end();
    let after = cur[end + END.len()..].trim_start_matches('\n');
    let joined = match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (true, false) => format!("{}\n", after.trim_end()),
        (false, true) => format!("{before}\n"),
        (false, false) => format!("{before}\n\n{}\n", after.trim_end()),
    };
    Some(joined)
}

/// Files fully owned by init: refuse to overwrite a hand-written file of the same name.
fn owned(current: Option<String>, content: &str) -> Result<String, String> {
    match current {
        Some(c) if !c.contains(OWNED_MARKER) => Err("exists and is not managed by rust-efficiency; merge by hand".into()),
        _ => Ok(content.to_string()),
    }
}

fn claude_settings(allow_exec: bool) -> Value {
    let deny = vec![json!("Read(./target/**)")];
    let subs = READ_ONLY.iter().chain(if allow_exec { &EXECUTES[..] } else { &[] });
    let allow: Vec<Value> =
        subs.flat_map(|s| [json!(format!("Bash(rust-efficiency {s} *)")), json!(format!("PowerShell(rust-efficiency {s} *)"))]).collect();
    json!({
        "env": { "CARGO_TERM_COLOR": "never", "CARGO_TERM_PROGRESS_WHEN": "never" },
        "permissions": { "allow": allow, "deny": deny },
        "hooks": {
            "PreToolUse": [ {
                "matcher": "Bash|PowerShell",
                "hooks": [ { "type": "command", "command": HOOK_COMMAND, "timeout": 10 } ]
            } ],
            "SessionStart": [ {
                "hooks": [ { "type": "command", "command": SESSION_START_COMMAND, "timeout": 10 } ]
            } ]
        }
    })
}

fn copilot_hooks() -> Value {
    json!({ "version": 1, "hooks": { "preToolUse": [ { "type": "command", "command": HOOK_COMMAND, "timeoutSec": 10 } ] } })
}

/// True when a Claude allow rule pre-approves running code through `rust-efficiency`.
pub fn is_exec_grant(rule: &str) -> bool {
    let inner = rule.strip_prefix("Bash(").or_else(|| rule.strip_prefix("PowerShell(")).and_then(|r| r.strip_suffix(')'));
    let Some(rest) = inner.and_then(|r| r.strip_prefix("rust-efficiency")) else { return false };
    let rest = rest.trim_start_matches([' ', ':']);
    let sub_raw = rest.split_whitespace().next().unwrap_or("").split(':').next().unwrap_or("");
    let sub = sub_raw.trim_end_matches('*');
    sub_raw == "*" || sub == "*" || EXECUTES.contains(&sub)
}

fn is_any_own_allow_rule(rule: &str) -> bool {
    let inner = rule.strip_prefix("Bash(").or_else(|| rule.strip_prefix("PowerShell(")).and_then(|r| r.strip_suffix(')'));
    let Some(rest) = inner.and_then(|r| r.strip_prefix("rust-efficiency")) else { return false };
    rest.is_empty() || rest.starts_with([' ', ':'])
}

/// Allow rules in Claude settings that pre-approve code execution through the wrapper.
/// Init keeps them by default (they may be deliberate); pass `--revoke-exec` to remove them.
pub fn exec_grants(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for rel in [".claude/settings.json", ".claude/settings.local.json"] {
        let Some(v) = std::fs::read_to_string(root.join(rel)).ok().and_then(|t| parse_json(&t).ok()) else {
            continue;
        };
        for rule in v["permissions"]["allow"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if is_exec_grant(rule) {
                out.push(format!("{rel}: {rule}"));
            }
        }
    }
    out
}

/// Parses settings JSON, ignoring a leading byte-order mark (Windows editors and PowerShell 5.1 write one).
fn parse_json(text: &str) -> serde_json::Result<Value> {
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
}

/// Removes `rules` from `permissions.deny`, dropping the array and `permissions` when they end up empty.
fn drop_deny_rules(v: &mut Value, rules: &[&str]) -> bool {
    let Some(perms) = v.get_mut("permissions").and_then(Value::as_object_mut) else { return false };
    let mut changed = false;
    if let Some(deny) = perms.get_mut("deny").and_then(Value::as_array_mut) {
        let before = deny.len();
        deny.retain(|item| item.as_str().is_none_or(|s| !rules.contains(&s)));
        changed = deny.len() != before;
    }
    if perms.get("deny").and_then(Value::as_array).is_some_and(Vec::is_empty) {
        perms.remove("deny");
    }
    if perms.is_empty()
        && let Some(root) = v.as_object_mut()
    {
        root.remove("permissions");
    }
    changed
}

/// Drops deny rules that only earlier versions of init wrote, so upgrading by re-running init removes them.
fn strip_legacy_deny_json(text: &str) -> Result<String, String> {
    let mut v = parse_json(text).map_err(|e| e.to_string())?;
    if !drop_deny_rules(&mut v, &[LEGACY_WORKTREES_DENY]) {
        return Ok(text.to_string());
    }
    format_json(&v)
}

fn format_json(v: &Value) -> Result<String, String> {
    let mut out = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok(out)
}

fn strip_exec_grants_json(text: &str) -> Result<String, String> {
    let mut v = parse_json(text).map_err(|_| "not plain JSON (comments?); edit by hand".to_string())?;
    strip_allow_rules(&mut v, is_exec_grant);
    format_json(&v)
}

fn plan_revoke_file(text: &str) -> Option<Planned> {
    let Ok(mut v) = parse_json(text) else {
        return Some(Planned::Skip("not plain JSON (comments?); remove exec allow rules by hand".into()));
    };
    if !strip_allow_rules(&mut v, is_exec_grant) {
        return None;
    }
    if v.as_object().is_some_and(Map::is_empty) {
        Some(Planned::Remove)
    } else {
        Some(match format_json(&v) {
            Ok(s) => Planned::Write(s),
            Err(e) => Planned::Skip(e),
        })
    }
}

fn strip_allow_rules(v: &mut Value, pred: impl Fn(&str) -> bool) -> bool {
    let Some(perms) = v.get_mut("permissions").and_then(Value::as_object_mut) else { return false };
    let changed = if let Some(arr) = perms.get_mut("allow").and_then(Value::as_array_mut) {
        let before = arr.len();
        arr.retain(|item| item.as_str().is_none_or(|s| !pred(s)));
        arr.len() != before
    } else {
        false
    };
    if perms.get("allow").and_then(Value::as_array).is_some_and(Vec::is_empty) {
        perms.remove("allow");
    }
    if perms.is_empty()
        && let Some(root) = v.as_object_mut()
    {
        root.remove("permissions");
    }
    changed
}

/// Which of our hook commands (`hook`, `session-start`) a hook object runs, under any of its command keys.
fn own_hook_kind(entry: &Value) -> Option<&'static str> {
    ["command", "bash", "powershell", "windows", "linux", "osx"].into_iter().filter_map(|k| entry.get(k)?.as_str()).find_map(own_subcommand)
}

fn hook_object_is_ours(entry: &Value) -> bool {
    own_hook_kind(entry).is_some()
}

fn strip_hook_entries(v: &mut Value) -> bool {
    let Some(hooks) = v.get_mut("hooks").and_then(Value::as_object_mut) else { return false };
    let mut changed = false;
    let keys: Vec<String> =
        hooks.keys().filter(|k| k.eq_ignore_ascii_case("PreToolUse") || k.eq_ignore_ascii_case("SessionStart")).cloned().collect();
    for key in keys {
        if let Some(arr) = hooks.get_mut(&key).and_then(Value::as_array_mut) {
            let mut next = Vec::with_capacity(arr.len());
            for mut entry in arr.drain(..) {
                if let Some(nested) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
                    let before = nested.len();
                    nested.retain(|h| !hook_object_is_ours(h));
                    if nested.len() != before {
                        changed = true;
                    }
                    if !nested.is_empty() {
                        next.push(entry);
                    }
                } else if hook_object_is_ours(&entry) {
                    changed = true;
                } else {
                    next.push(entry);
                }
            }
            *arr = next;
        }
        if hooks.get(&key).and_then(Value::as_array).is_some_and(Vec::is_empty) {
            hooks.remove(&key);
        }
    }
    if hooks.is_empty()
        && let Some(root) = v.as_object_mut()
    {
        root.remove("hooks");
    }
    changed
}

fn plan_strip_copilot_hook(text: &str) -> Option<Planned> {
    let Ok(mut v) = parse_json(text) else {
        return Some(Planned::Skip("not plain JSON (comments?); remove duplicate hook by hand".into()));
    };
    if !strip_hook_entries(&mut v) {
        return None;
    }
    let only_version_left = v.as_object().is_some_and(|m| m.keys().all(|k| k == "version"));
    if only_version_left {
        Some(Planned::Remove)
    } else {
        Some(match format_json(&v) {
            Ok(s) => Planned::Write(s),
            Err(e) => Planned::Skip(e),
        })
    }
}

/// Uninstall plan for one settings file, plus the init values it keeps because the record doesn't list them as ours.
/// Hooks and allow rules are ours by content; the generic values in `tracked` (env vars, deny rules, excludes)
/// are removed only when `owned` (from the record file) lists them, so a user's identical values survive.
fn plan_clean_settings(text: &str, tracked: Option<(&Value, &[Leaf])>) -> (Option<Planned>, Vec<String>) {
    let Ok(mut v) = parse_json(text) else {
        return (Some(Planned::Skip("not plain JSON (comments?); clean by hand".into())), Vec::new());
    };
    let mut changed = strip_hook_entries(&mut v);
    changed |= strip_allow_rules(&mut v, is_any_own_allow_rule);
    changed |= drop_deny_rules(&mut v, &[LEGACY_WORKTREES_DENY]);
    let mut kept = Vec::new();
    if let Some((tracked, owned)) = tracked {
        for leaf in record::all_leaves(tracked) {
            if owned.contains(&leaf) {
                changed |= record::remove_leaf(&mut v, &leaf, tracked);
            } else if record::remove_leaf(&mut v.clone(), &leaf, tracked) {
                kept.push(record::describe(&leaf));
            }
        }
    }
    if !changed {
        return (None, kept);
    }
    let planned = if v.as_object().is_some_and(Map::is_empty) {
        Planned::Remove
    } else {
        match format_json(&v) {
            Ok(s) => Planned::Write(s),
            Err(e) => Planned::Skip(e),
        }
    };
    (Some(planned), kept)
}

/// The generic values init adds to `.claude/settings.json`, which only the record can show are ours.
fn tracked_claude() -> Value {
    let s = claude_settings(false);
    json!({ "env": s["env"], "permissions": { "deny": s["permissions"]["deny"] } })
}

/// Record update for a settings file about to be merged: prior entries plus the values this merge adds.
/// Written even when empty, so a missing record always means "no init since records began" (see [`legacy_owned`]).
/// `legacy` says an init from before records ran here; the tracked values it left are then adopted as init's.
fn plan_record(current_settings: Option<&str>, current_record: Option<&str>, tracked: &Value, legacy: bool) -> Option<Planned> {
    let base = match current_settings {
        Some(t) => parse_json(t).ok()?,
        None => Value::Object(Map::new()),
    };
    let mut leaves = match current_record {
        Some(t) => match record::parse(t) {
            Some(l) => l,
            None => return Some(Planned::Skip("not a rust-efficiency record; fix or delete it".into())),
        },
        None if legacy => record::present_leaves(&base, tracked),
        None => Vec::new(),
    };
    for leaf in record::added_leaves(&base, tracked) {
        if !leaves.contains(&leaf) {
            leaves.push(leaf);
        }
    }
    Some(Planned::Write(record::render(&leaves)))
}

/// `.claude/settings.json` registers one of our hooks, which only init writes: an earlier init ran here.
fn claude_was_initialized(settings: Option<&str>) -> bool {
    settings.and_then(|t| parse_json(t).ok()).is_some_and(|mut v| strip_hook_entries(&mut v))
}

/// `AGENTS.md` has the managed block, which every init version writes: an earlier init ran here.
fn vscode_was_initialized(agents_md: Option<&str>) -> bool {
    agents_md.is_some_and(|t| block_span(&t.replace("\r\n", "\n")).is_some())
}

/// For a repository initialized before records existed: the tracked values its settings still hold, taken as init's.
/// Init then always wrote all of them, so a match is almost certainly ours; without this, uninstall would keep them.
fn legacy_owned(settings: &str, tracked: &Value) -> Vec<Leaf> {
    parse_json(settings).map(|v| record::present_leaves(&v, tracked)).unwrap_or_default()
}

fn vscode_settings() -> Value {
    json!({
        "search.exclude": { "**/target": true },
        "files.watcherExclude": { "**/target/**": true }
    })
}

/// Deep-merges `add` into existing JSON: objects merge, arrays gain missing items, scalars are kept.
pub fn merge_json(current: Option<String>, add: &Value) -> Result<String, String> {
    let mut base = match current {
        None => Value::Object(Map::new()),
        Some(text) => parse_json(&text)
            .map_err(|_| format!("not plain JSON (comments?); add by hand: {}", serde_json::to_string(add).unwrap_or_default()))?,
    };
    merge_value(&mut base, add);
    let mut out = serde_json::to_string_pretty(&base).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok(out)
}

fn merge_value(base: &mut Value, add: &Value) {
    match (base, add) {
        (Value::Object(b), Value::Object(a)) => {
            for (k, v) in a {
                match b.get_mut(k) {
                    Some(existing) => merge_value(existing, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (Value::Array(b), Value::Array(a)) => {
            for item in a {
                if !b.iter().any(|x| same_entry(x, item)) {
                    b.push(item.clone());
                }
            }
        }
        _ => {}
    }
}

/// Hook groups count as the same when they run the same one of our hooks, so re-running init never duplicates them.
/// Recognises the hook under any program path (`C:/bin/rust-efficiency.exe hook`), alone or nested in a group's `hooks`.
fn same_entry(a: &Value, b: &Value) -> bool {
    let kind = |v: &Value| own_hook_kind(v).or_else(|| v.get("hooks")?.as_array()?.iter().find_map(own_hook_kind));
    a == b || kind(a).is_some_and(|k| kind(b) == Some(k))
}

mod record;
use record::Leaf;

#[cfg(test)]
mod tests;
