//! Machine and repository health: the binary the hook calls, cargo, rtk's hook, init drift, hook conflicts.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::hook::{on_path, which};
use crate::init::{self, Action, Agents};
use crate::rtk::{self, Agent, Locations};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Doctor {
    pub checks: Vec<Check>,
}

impl Doctor {
    pub fn failed(&self) -> bool {
        self.checks.iter().any(|c| c.status == Status::Fail)
    }
}

/// The `rust-efficiency` that hooks resolve on PATH.
#[derive(Debug, Clone)]
pub struct Binary {
    pub path: PathBuf,
    pub version: Option<String>,
    /// It rewrote `cargo check` for a Claude and a Copilot payload.
    pub hook_works: bool,
}

/// What is installed on this machine; `detect` probes it, tests build it by hand.
#[derive(Debug, Clone)]
pub struct Tools {
    pub binary: Option<Binary>,
    /// `cargo --version`, or `None` when cargo is missing or fails.
    pub cargo: Option<String>,
    pub rtk: bool,
    /// The rust-efficiency checkout to compare the binary's commit with; `None` skips that check.
    pub checkout: Option<Checkout>,
}

/// A rust-efficiency source checkout and its HEAD (`None` when `git rev-parse HEAD` failed).
#[derive(Debug, Clone)]
pub struct Checkout {
    pub path: PathBuf,
    pub head: Option<String>,
}

impl Checkout {
    /// `source` when given, else the git work tree `root` is in when its `Cargo.toml` is rust-efficiency's own.
    /// Runs only local `git rev-parse`: no network.
    pub fn detect(root: &Path, source: Option<&Path>) -> Option<Self> {
        let path = match source {
            Some(s) => s.to_path_buf(),
            None => {
                let top = PathBuf::from(output(Command::new("git").args(["rev-parse", "--show-toplevel"]).current_dir(root))?.trim());
                is_own_manifest(&std::fs::read_to_string(top.join("Cargo.toml")).ok()?).then_some(top)?
            }
        };
        let head = output(Command::new("git").args(["rev-parse", "HEAD"]).current_dir(&path)).map(|h| h.trim().to_string());
        Some(Checkout { path, head })
    }
}

/// Whether a `Cargo.toml`'s `[package]` is named `rust-efficiency`.
pub fn is_own_manifest(toml: &str) -> bool {
    toml.lines()
        .map(str::trim)
        .skip_while(|l| *l != "[package]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .any(|(k, v)| k.trim() == "name" && v.trim().trim_matches('"') == "rust-efficiency")
}

impl Tools {
    pub fn detect(root: &Path, source: Option<&Path>) -> Self {
        let binary = which("rust-efficiency").map(|path| Binary {
            version: output(Command::new(&path).arg("--version"))
                .map(|v| v.trim().trim_start_matches("rust-efficiency").trim().to_string()),
            hook_works: hook_works(&path, root),
            path,
        });
        let cargo = output(Command::new("cargo").arg("--version").current_dir(root)).map(|v| v.trim().to_string());
        Tools { binary, cargo, rtk: on_path("rtk"), checkout: Checkout::detect(root, source) }
    }
}

fn output(cmd: &mut Command) -> Option<String> {
    let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn hook_works(exe: &Path, root: &Path) -> bool {
    let cwd = root.display().to_string();
    let payloads = [
        serde_json::json!({ "tool_input": { "command": "cargo check" }, "tool_use_id": "doctor", "cwd": cwd }),
        serde_json::json!({ "toolName": "bash", "toolArgs": "{\"command\":\"cargo check\"}", "cwd": cwd }),
    ];
    payloads.iter().all(|p| {
        let Ok(mut child) = Command::new(exe).arg("hook").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(p.to_string().as_bytes());
        }
        child.wait_with_output().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("rust-efficiency check"))
    })
}

/// Runs every check. `agents` overrides the agents detected from the files init wrote.
pub fn doctor(root: &Path, loc: &Locations, tools: &Tools, agents: Option<Agents>) -> Doctor {
    let hooks: Vec<(Agent, Vec<(PathBuf, usize)>)> = Agent::ALL.into_iter().map(|a| (a, own_hook_files(loc, a))).collect();
    let registered = hooks.iter().any(|(_, files)| !files.is_empty());
    let mut checks = vec![
        check_binary(tools.binary.as_ref(), registered),
        check_cargo(tools.cargo.as_deref()),
        check_rtk(loc, tools.rtk),
        check_init(root, agents),
        check_hooks(loc, &hooks),
    ];
    if let (Some(b), Some(c)) = (&tools.binary, &tools.checkout) {
        checks.insert(1, check_source(b, c));
    }
    Doctor { checks }
}

fn ok(name: &'static str, message: String) -> Check {
    Check { name, status: Status::Ok, message, fix: None }
}

fn problem(name: &'static str, status: Status, message: String, fix: impl Into<String>) -> Check {
    Check { name, status, message, fix: Some(fix.into()) }
}

const INSTALL: &str =
    "`cargo install --git https://github.com/Zonatto-Luiz/rust-efficiency rust-efficiency` (or `cargo install --path .` from a clone)";

fn check_binary(binary: Option<&Binary>, hook_registered: bool) -> Check {
    let Some(b) = binary else {
        return if hook_registered {
            problem(
                "binary",
                Status::Fail,
                "`rust-efficiency` is not on PATH but a hook calls it; Copilot denies every tool call whose PreToolUse hook fails".into(),
                INSTALL,
            )
        } else {
            problem("binary", Status::Warn, "`rust-efficiency` is not on PATH".into(), INSTALL)
        };
    };
    let at = b.path.display();
    let this = crate::VERSION;
    if !b.hook_works {
        return problem("binary", Status::Fail, format!("{at}: `hook` did not rewrite `cargo check`"), format!("reinstall: {INSTALL}"));
    }
    match b.version.as_deref() {
        Some(v) if v == this => ok("binary", format!("rust-efficiency {v} at {at}; hook rewrites cargo check")),
        v => problem(
            "binary",
            Status::Warn,
            format!("{at} is version {}, this doctor is {this}; hooks run the one on PATH", v.unwrap_or("unknown")),
            format!("reinstall: {INSTALL}"),
        ),
    }
}

/// Whether the installed binary was built from the checkout's HEAD: a binary from an older commit of the same
/// package version prints the same `0.x.y`, so only the embedded commit tells it is stale.
fn check_source(b: &Binary, c: &Checkout) -> Check {
    let at = c.path.display();
    let fix = format!("reinstall from the checkout: `cargo install --path {at} --locked --force`");
    let Some(head) = c.head.as_deref() else {
        return problem("source", Status::Warn, format!("{at}: `git rev-parse HEAD` failed"), "pass `--source <rust-efficiency checkout>`");
    };
    let short = &head[..head.len().min(7)];
    match b.version.as_deref().and_then(crate::build_info::commit_of) {
        Some(commit) if crate::build_info::same_commit(head, commit) => ok("source", format!("binary built from {at} HEAD {short}")),
        Some(commit) => problem(
            "source",
            Status::Warn,
            format!("binary is commit {commit}, {at} HEAD is {short}: stale, or built from another branch"),
            fix,
        ),
        None => problem(
            "source",
            Status::Warn,
            format!("binary names no commit (built without git, or before 0.2.1); cannot compare with {at} HEAD {short}"),
            fix,
        ),
    }
}

fn check_cargo(version: Option<&str>) -> Check {
    match version {
        Some(v) => ok("cargo", v.to_string()),
        None => problem("cargo", Status::Fail, "`cargo --version` failed in this repository".into(), "install Rust with rustup"),
    }
}

fn check_rtk(loc: &Locations, installed: bool) -> Check {
    if !installed {
        return problem(
            "rtk",
            Status::Warn,
            "rtk is not installed: test, git, grep and ls output reach agents uncompressed".into(),
            "install the Apache-2.0 edition (`RTK_EDITION=oss` install script or `brew install rtk-ai/tap/rtk-oss`), then `rtk init -g`",
        );
    }
    let hooked = rtk::hooked_agents(loc);
    if hooked.is_empty() {
        return problem(
            "rtk",
            Status::Warn,
            "rtk is installed but its hook is not registered for Claude Code, Copilot or Codex".into(),
            "`rtk init -g` (add `--copilot` / `--codex`), then restart the agent",
        );
    }
    let names: Vec<&str> = hooked.iter().map(|a| a.name()).collect();
    ok("rtk", format!("hook registered for {}; `cargo test` is left to rtk there", names.join(", ")))
}

/// Agents whose init-managed files exist; all false when the repository was never initialized.
pub fn detect_agents(root: &Path) -> Agents {
    let exists = |rel: &str| root.join(rel).exists();
    let has = |rel: &str, needle: &str| std::fs::read_to_string(root.join(rel)).is_ok_and(|t| t.contains(needle));
    Agents {
        claude: has(".claude/settings.json", init::HOOK_COMMAND)
            || exists(".claude/rules/rust.md")
            || exists(".claude/skills/rust-fix-build/SKILL.md"),
        copilot: exists(".github/instructions/rust.instructions.md")
            || exists(".github/hooks/rust-efficiency.json")
            || exists(".github/skills/rust-fix-build/SKILL.md")
            || has("AGENTS.md", "rust-efficiency:begin"),
        codex: exists(".agents/skills/rust-fix-build/SKILL.md"),
    }
}

fn agent_list(a: Agents) -> String {
    [(a.claude, "claude"), (a.copilot, "copilot"), (a.codex, "codex")]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| *n)
        .collect::<Vec<_>>()
        .join(",")
}

fn check_init(root: &Path, agents: Option<Agents>) -> Check {
    let detected = agents.is_none();
    let agents = agents.unwrap_or_else(|| detect_agents(root));
    let list = agent_list(agents);
    if detected && list.is_empty() && !std::fs::read_to_string(root.join("AGENTS.md")).is_ok_and(|t| t.contains("rust-efficiency:begin")) {
        return problem("init", Status::Warn, "repository is not initialized".into(), "`rust-efficiency init`");
    }
    let rerun = if list.is_empty() {
        "`rust-efficiency init --agents <agent>`".to_string()
    } else {
        format!("`rust-efficiency init --agents {list}`")
    };
    let changes = match init::init(root, agents, true, false) {
        Ok(c) => c,
        Err(e) => return problem("init", Status::Fail, format!("could not plan init: {e:#}"), rerun),
    };
    let path = |c: &init::Change| c.path.display().to_string().replace('\\', "/");
    let pending: Vec<String> =
        changes.iter().filter(|c| matches!(c.action, Action::Create | Action::Update | Action::Remove)).map(path).collect();
    let skipped: Vec<String> = changes.iter().filter(|c| matches!(c.action, Action::Skipped(_))).map(path).collect();
    let scope = if list.is_empty() { "AGENTS.md only".to_string() } else { list };
    if !pending.is_empty() {
        return problem("init", Status::Warn, format!("out of date ({scope}): {}", pending.join(", ")), rerun);
    }
    if !skipped.is_empty() {
        return problem(
            "init",
            Status::Warn,
            format!("not managed by rust-efficiency ({scope}): {}", skipped.join(", ")),
            format!("merge by hand; {rerun} --dry-run shows why"),
        );
    }
    let grants = init::exec_grants(root);
    let note = if grants.is_empty() { String::new() } else { format!("; {} allow rules pre-approve running code", grants.len()) };
    ok("init", format!("up to date ({scope}){note}"))
}

/// Hook files `agent` reads that register `rust-efficiency hook`, with how many times each does.
fn own_hook_files(loc: &Locations, agent: Agent) -> Vec<(PathBuf, usize)> {
    let mut files = loc.hook_files(agent);
    // Copilot also reads the project's Claude settings.
    if agent == Agent::Copilot {
        files.push(loc.project.join(".claude/settings.json"));
    }
    files
        .into_iter()
        .filter_map(|f| {
            let n = rtk::read_json(&f).map_or(0, |v| rtk::pre_tool_use_commands(&v).into_iter().filter(|c| is_own_hook(c)).count());
            (n > 0).then_some((f, n))
        })
        .collect()
}

/// `rust-efficiency hook` with a bare, absolute or quoted program.
pub fn is_own_hook(cmd: &str) -> bool {
    own_subcommand(cmd) == Some("hook")
}

/// `hook` or `session-start` when `cmd` runs that `rust-efficiency` hook command (bare, absolute or quoted program).
pub fn own_subcommand(cmd: &str) -> Option<&'static str> {
    let (program, rest) = rtk::split_program(cmd)?;
    if !rtk::program_stem(program).eq_ignore_ascii_case("rust-efficiency") {
        return None;
    }
    match rest.split_whitespace().next()? {
        "hook" => Some("hook"),
        "session-start" => Some("session-start"),
        _ => None,
    }
}

fn check_hooks(loc: &Locations, hooks: &[(Agent, Vec<(PathBuf, usize)>)]) -> Check {
    let rel = |p: &Path| p.strip_prefix(&loc.project).unwrap_or(p).display().to_string().replace('\\', "/");
    let mut twice = Vec::new();
    let mut active = Vec::new();
    for (agent, files) in hooks {
        let total: usize = files.iter().map(|(_, n)| n).sum();
        if total > 1 {
            let at: Vec<String> = files.iter().map(|(f, n)| if *n > 1 { format!("{} (x{n})", rel(f)) } else { rel(f) }).collect();
            twice.push(format!("{} runs it {total} times: {}", agent.name(), at.join(", ")));
        }
        if total > 0 {
            active.push(agent.name());
        }
    }
    if !twice.is_empty() {
        return problem(
            "hooks",
            Status::Warn,
            format!("`rust-efficiency hook` registered more than once; {}", twice.join("; ")),
            "keep one registration per agent (Copilot already reads .claude/settings.json)",
        );
    }
    if active.is_empty() {
        return problem("hooks", Status::Warn, "`rust-efficiency hook` is not registered for any agent".into(), "`rust-efficiency init`");
    }
    ok("hooks", format!("`rust-efficiency hook` registered once for {}", active.join(", ")))
}

pub fn render(d: &Doctor) -> String {
    let mut out = String::new();
    for c in &d.checks {
        let status = match c.status {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        };
        let _ = writeln!(out, "{status:<5} {:<7} {}", c.name, c.message);
        if let Some(fix) = &c.fix {
            let _ = writeln!(out, "{:13} fix: {fix}", "");
        }
    }
    let count = |s| d.checks.iter().filter(|c| c.status == s).count();
    let _ = writeln!(out, "{} ok, {} warn, {} fail", count(Status::Ok), count(Status::Warn), count(Status::Fail));
    out
}

#[cfg(test)]
mod tests;
