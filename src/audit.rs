//! Repository checks for patterns that make agents spend tokens.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::hook::on_path;
use crate::map::{rel, rust_files, walk};
use crate::outline::inline_test_modules;
use crate::rtk::{self, Locations};
use crate::symbol::defs_in;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    High,
    Medium,
    Low,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub rule: &'static str,
    pub severity: Severity,
    pub path: String,
    pub message: String,
    pub fix: String,
    /// Identity that survives line shifts and size changes; used to match a baseline.
    pub key: String,
}

#[derive(Debug, Serialize)]
pub struct Audit {
    pub findings: Vec<Finding>,
    /// Estimated tokens of instruction files loaded on every turn.
    pub always_loaded_tokens: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baseline: Option<BaselineSummary>,
}

/// Result of `apply_baseline`: `findings` keeps only new or worsened ones.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BaselineSummary {
    /// Findings also in the baseline at the same or lower severity, hidden.
    pub known: usize,
    /// Baseline findings no longer reported.
    pub fixed: usize,
}

/// Machine findings (A08, A11) describe the host, not the repository.
pub const MACHINE_PATH: &str = "(machine)";

impl Finding {
    pub fn is_machine(&self) -> bool {
        self.path == MACHINE_PATH
    }
}

/// Stable across Rust releases, unlike `DefaultHasher`, so baseline keys don't churn.
fn text_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for word in s.split_whitespace() {
        for b in word.bytes().chain(*b" ") {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{:08x}", h >> 32)
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub source_lines: usize,
    pub test_module_lines: usize,
    pub test_file_lines: usize,
    pub instruction_lines: usize,
    /// Matches `read`'s default `--max-lines`: a longer function doesn't fit in one `read`.
    pub function_lines: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { source_lines: 800, test_module_lines: 200, test_file_lines: 2000, instruction_lines: 150, function_lines: 200 }
    }
}

pub const INSTRUCTION_FILES: &[&str] = &["AGENTS.md", "CLAUDE.md", ".github/copilot-instructions.md", "GEMINI.md", ".cursorrules"];

pub fn tokens(s: &str) -> usize {
    s.len().div_ceil(4)
}

pub fn audit(root: &Path, limits: &Limits) -> Audit {
    let mut f = Vec::new();
    check_sources(root, limits, &mut f);
    let always_loaded_tokens = check_instructions(root, limits, &mut f);
    check_agent_config(root, &mut f);
    check_docs_commands(root, &mut f);
    check_data_files(root, &mut f);
    check_ignored_dirs(root, &mut f);
    check_tools(root, &mut f);
    f.sort_by(|a, b| a.severity.cmp(&b.severity).then(a.rule.cmp(b.rule)).then(a.path.cmp(&b.path)));
    Audit { findings: f, always_loaded_tokens, baseline: None }
}

#[derive(Deserialize)]
struct BaselineFile {
    findings: Vec<BaselineEntry>,
}

#[derive(Deserialize)]
struct BaselineEntry {
    key: Option<String>,
    severity: Severity,
}

/// Keeps only findings that are not in `baseline_json` (a previous `audit --json`) or have a higher severity now than in the baseline.
pub fn apply_baseline(a: &mut Audit, baseline_json: &str) -> Result<()> {
    let file: BaselineFile = serde_json::from_str(baseline_json).context("baseline is not `rust-efficiency audit --json` output")?;
    let mut remaining: Vec<(String, Severity)> = Vec::with_capacity(file.findings.len());
    for e in file.findings {
        let key = e.key.context("baseline findings have no `key`: regenerate it with `rust-efficiency audit --json`")?;
        remaining.push((key, e.severity));
    }
    let mut known = 0;
    a.findings.retain_mut(|f| {
        let Some(i) = remaining.iter().position(|(k, _)| *k == f.key) else { return true };
        let (_, was) = remaining.swap_remove(i);
        if f.severity < was {
            f.message = format!("{} (was {})", f.message, format!("{was:?}").to_lowercase());
            return true;
        }
        known += 1;
        false
    });
    a.baseline = Some(BaselineSummary { known, fixed: remaining.len() });
    Ok(())
}

/// Findings that should fail `--regressions`: new or worsened, about the repository.
pub fn regressions(a: &Audit) -> usize {
    if a.baseline.is_none() {
        return 0;
    }
    a.findings.iter().filter(|f| !f.is_machine()).count()
}

fn is_test_path(p: &str) -> bool {
    p.contains("/tests/") || p.starts_with("tests/") || p.ends_with("_tests.rs") || p.ends_with("/tests.rs")
}

fn check_sources(root: &Path, limits: &Limits, f: &mut Vec<Finding>) {
    for file in rust_files(root) {
        let Ok(src) = std::fs::read_to_string(&file) else { continue };
        let n = src.lines().count();
        let path = rel(root, &file);
        if is_test_path(&path) {
            if n > limits.test_file_lines {
                f.push(Finding {
                    rule: "A03",
                    severity: if n > limits.test_file_lines * 3 { Severity::High } else { Severity::Medium },
                    key: format!("A03 {path}"),
                    path,
                    message: format!("test file has {n} lines"),
                    fix: "split by feature (tests/<area>.rs or a tests/<suite>/ module tree) so agents open only the suite they change"
                        .into(),
                });
            }
            continue;
        }
        if n > limits.source_lines {
            f.push(Finding {
                rule: "A01",
                severity: if n > limits.source_lines * 3 { Severity::High } else { Severity::Medium },
                key: format!("A01 {path}"),
                path: path.clone(),
                message: format!("{n} lines, ~{}k tokens per whole-file read", tokens(&src) / 1000),
                fix: "split into submodules; until then use `rust-efficiency outline` and line-range reads".into(),
            });
        }
        for (name, start, end) in inline_test_modules(&src) {
            let len = end - start + 1;
            if len > limits.test_module_lines {
                f.push(Finding {
                    rule: "A02",
                    severity: Severity::Medium,
                    key: format!("A02 {path} mod {name}"),
                    path: format!("{path}:{start}"),
                    message: format!("inline `mod {name}` is {len} lines"),
                    fix: "inline test modules are read with the code they test: move each to a sibling file declared `#[cfg(test)] mod <name>;`".into(),
                });
            }
        }
        check_functions(&src, &path, limits, f);
    }
}

fn check_functions(src: &str, path: &str, limits: &Limits, f: &mut Vec<Finding>) {
    let Ok(defs) = defs_in(src, path, Path::new(path)) else { return };
    let lines: Vec<&str> = src.lines().collect();
    for d in defs.iter().filter(|d| d.kind == "fn" && !d.test) {
        let len = d.end - d.start + 1;
        if len <= limits.function_lines {
            continue;
        }
        let name = d.scopes.first().into_iter().flatten().chain([&d.name]).cloned().collect::<Vec<_>>().join("::");
        // Two trait impls on one type can define the same method name.
        let owner = d.owner.as_deref().filter(|o| o.contains(" for ")).map(|o| format!(" ({o})")).unwrap_or_default();
        let body = lines.get(d.start.saturating_sub(1)..d.end.min(lines.len())).unwrap_or_default().join("\n");
        f.push(Finding {
            rule: "A12",
            severity: if len > limits.function_lines * 3 { Severity::High } else { Severity::Medium },
            key: format!("A12 {path} {name}{owner}"),
            path: format!("{path}:{}", d.start),
            message: format!(
                "fn `{name}`{owner} is {len} lines (~{} tokens), more than one `rust-efficiency read` shows ({})",
                tokens(&body),
                limits.function_lines
            ),
            fix: "extract helpers (one per phase or match arm) so agents read and edit only the part they change".into(),
        });
    }
}

static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").unwrap());

fn paragraphs(text: &str) -> Vec<String> {
    text.split("\n\n").map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|p| p.len() >= 80).collect()
}

/// Returns the estimated tokens loaded every turn.
fn check_instructions(root: &Path, limits: &Limits, f: &mut Vec<Finding>) -> usize {
    let mut total = 0;
    let mut seen: Vec<(String, String)> = Vec::new();
    for name in INSTRUCTION_FILES {
        let Ok(text) = std::fs::read_to_string(root.join(name)) else { continue };
        let text = text.replace("\r\n", "\n");
        let t = tokens(&text);
        total += t;
        let n = text.lines().count();
        if n > limits.instruction_lines || t > 2500 {
            f.push(Finding {
                rule: "A04",
                severity: Severity::Medium,
                key: format!("A04 {name} size"),
                path: name.to_string(),
                message: format!("{n} lines (~{t} tokens) loaded on every turn"),
                fix: "keep the always-loaded file to essentials; move workflows, flag lists and reference detail into skills or docs read on demand".into(),
            });
        }
        let mut in_fence = false;
        for (i, line) in text.lines().enumerate() {
            // Code examples are full of coordinates and sizes, not baselines.
            if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
            let count = NUMBER.find_iter(line).count();
            if count >= 10 {
                f.push(Finding {
                    rule: "A04",
                    severity: Severity::Low,
                    key: format!("A04 {name} numbers {}", text_hash(line)),
                    path: format!("{name}:{}", i + 1),
                    message: format!("{count} numbers on one line (a baseline or count list), paid for every turn"),
                    fix: "move it to the skill or doc that runs the check".into(),
                });
            }
        }
        for p in paragraphs(&text) {
            if let Some((other, _)) = seen.iter().find(|(_, q)| *q == p) {
                f.push(Finding {
                    rule: "A04",
                    severity: Severity::Low,
                    key: format!("A04 {name} duplicate {}", text_hash(&p)),
                    path: name.to_string(),
                    message: format!("paragraph duplicated from {other}: \"{}...\"", p.chars().take(60).collect::<String>()),
                    fix: "keep one copy (AGENTS.md) and import or link it".into(),
                });
            } else {
                seen.push((name.to_string(), p));
            }
        }
    }
    total
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap_or_default()
}

fn check_agent_config(root: &Path, f: &mut Vec<Finding>) {
    let claude = read(root, ".claude/settings.json") + &read(root, ".claude/settings.local.json");
    let mut copilot_hooks = String::new();
    if let Ok(entries) = std::fs::read_dir(root.join(".github/hooks")) {
        for e in entries.flatten() {
            copilot_hooks.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    if !claude.contains(crate::init::HOOK_COMMAND) && !copilot_hooks.contains(crate::init::HOOK_COMMAND) {
        f.push(Finding {
            rule: "A06",
            severity: Severity::Medium,
            key: "A06".into(),
            path: ".claude/settings.json".into(),
            message: "no hook routes cargo check/build/clippy through the compactor: agents read raw rustc output".into(),
            fix: "run `rust-efficiency init`".into(),
        });
    }
    if root.join("Cargo.toml").is_file() && !claude.contains("target/") {
        f.push(Finding {
            rule: "A05",
            severity: Severity::Medium,
            key: "A05 .claude/settings.json".into(),
            path: ".claude/settings.json".into(),
            message: "no read-deny rule for target/ (build output, generated code)".into(),
            fix: "add `Read(./target/**)` to permissions.deny (`rust-efficiency init` does this)".into(),
        });
    }
    let vscode = read(root, ".vscode/settings.json");
    if root.join("Cargo.toml").is_file() && !vscode.contains("target") {
        f.push(Finding {
            rule: "A05",
            severity: Severity::Low,
            key: "A05 .vscode/settings.json".into(),
            path: ".vscode/settings.json".into(),
            message: "target/ is not in search.exclude".into(),
            fix: "add `\"search.exclude\": { \"**/target\": true }`".into(),
        });
    }
}

static RAW_CARGO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bcargo\s+(build|check|clippy|test)\b").unwrap());

fn check_docs_commands(root: &Path, f: &mut Vec<Finding>) {
    for name in INSTRUCTION_FILES.iter().chain(&["README.md"]) {
        let text = read(root, name);
        // One finding per line, so a newly documented raw command is new against a baseline.
        for (i, l) in text.lines().enumerate() {
            let raw = RAW_CARGO.is_match(l)
                && !(l.contains(" -q")
                    || l.contains("--quiet")
                    || l.contains("rust-efficiency")
                    || l.contains("--message-format")
                    || l.contains("--fix"));
            if !raw {
                continue;
            }
            f.push(Finding {
                rule: "A07",
                severity: Severity::Low,
                path: format!("{name}:{}", i + 1),
                message: "documents raw cargo build/check/clippy/test; agents copy these and read every Compiling line".into(),
                fix: "document `rust-efficiency check|clippy|test ...` (or at least `-q`) for agent use".into(),
                key: format!("A07 {name} {}", text_hash(l)),
            });
        }
    }
}

const DATA_EXT: &[&str] = &["json", "jsonl", "txt", "csv", "log", "ron", "yaml", "yml", "snap", "svg", "xml", "html"];

fn check_data_files(root: &Path, f: &mut Vec<Finding>) {
    for e in walk(root).flatten() {
        let p = e.path();
        let Some(ext) = p.extension().and_then(|x| x.to_str()) else { continue };
        if !DATA_EXT.contains(&ext) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        if meta.len() > 256 * 1024 {
            f.push(Finding {
                rule: "A09",
                severity: Severity::Low,
                key: format!("A09 {}", rel(root, p)),
                path: rel(root, p),
                message: format!("{} KB text data file in the tree", meta.len() / 1024),
                fix: "tell agents not to read it whole (name it in AGENTS.md), or move it out of the repo".into(),
            });
        }
    }
}

fn check_ignored_dirs(root: &Path, f: &mut Vec<Finding>) {
    let gitignore = read(root, ".gitignore");
    let claude = read(root, ".claude/settings.json");
    for line in gitignore.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.contains('*') || line.starts_with('!') {
            continue;
        }
        let name = line.trim_matches('/');
        if name == "target" || name.is_empty() || !root.join(name).is_dir() {
            continue;
        }
        let worktrees = name.ends_with("worktrees");
        if claude.contains(&format!("{name}/")) {
            continue;
        }
        f.push(Finding {
            rule: "A10",
            severity: if worktrees { Severity::Medium } else { Severity::Low },
            key: format!("A10 {name}/"),
            path: format!("{name}/"),
            message: if worktrees {
                "agent worktrees (full checkouts) inside the repo: Glob/Read can wander into duplicate sources".into()
            } else {
                "gitignored directory inside the repo; search skips it but file tools can still open it".into()
            },
            fix: if worktrees {
                format!(
                    "keep worktrees outside the repo (e.g. ../<repo>-worktrees/); avoid denying `Read(./{name}/**)` when agents edit inside worktrees"
                )
            } else {
                format!("if agents never need it, add `Read(./{name}/**)` to Claude's permissions.deny")
            },
        });
    }
}

fn check_tools(root: &Path, f: &mut Vec<Finding>) {
    if !on_path("rtk") {
        f.push(Finding {
            rule: "A08",
            severity: Severity::Medium,
            path: MACHINE_PATH.into(),
            key: "A08".into(),
            message: "rtk is not installed: test, git, grep and ls output reach agents uncompressed".into(),
            fix: "install the Apache-2.0 edition (`RTK_EDITION=oss` install script or `brew install rtk-ai/tap/rtk-oss`), then `rtk init -g` (add `--copilot` / `--codex`)".into(),
        });
    } else if rtk::hooked_agents(&Locations::from_env(root)).is_empty() {
        f.push(Finding {
            rule: "A08",
            severity: Severity::Medium,
            path: MACHINE_PATH.into(),
            key: "A08".into(),
            message: "rtk is installed but its hook is not registered for Claude Code, Copilot or Codex: test, git, grep and ls output reach agents uncompressed".into(),
            fix: "`rtk init -g` (add `--copilot` / `--codex`), then restart the agent".into(),
        });
    }
    if !on_path("rust-analyzer") {
        f.push(Finding {
            rule: "A11",
            severity: Severity::Low,
            path: MACHINE_PATH.into(),
            key: "A11".into(),
            message: "rust-analyzer not on PATH: agents fall back to grep and whole-file reads".into(),
            fix: "`rustup component add rust-analyzer`; in Claude Code also install a Rust code-intelligence plugin (/plugin)".into(),
        });
    }
}

pub fn render(a: &Audit) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < a.findings.len() {
        let x = &a.findings[i];
        let sev = match x.severity {
            Severity::High => "HIGH",
            Severity::Medium => "MED ",
            Severity::Low => "LOW ",
        };
        let same = a.findings[i..].iter().take_while(|y| y.severity == x.severity && y.rule == x.rule && y.fix == x.fix).count();
        if same == 1 {
            let _ = writeln!(out, "{sev} {} {}: {}\n     fix: {}", x.rule, x.path, x.message, x.fix);
        } else {
            let _ = writeln!(out, "{sev} {} x{same}, fix: {}", x.rule, x.fix);
            for y in &a.findings[i..i + same] {
                let _ = writeln!(out, "     {}: {}", y.path, y.message);
            }
        }
        i += same;
    }
    let count = |s| a.findings.iter().filter(|x| x.severity == s).count();
    let scope = if a.baseline.is_some() { " new or worsened" } else { "" };
    let _ = write!(out, "audit: {} high, {} medium, {} low{scope}", count(Severity::High), count(Severity::Medium), count(Severity::Low));
    if let Some(b) = &a.baseline {
        let _ = write!(out, "; {} known (hidden), {} fixed since baseline", b.known, b.fixed);
    }
    let _ = writeln!(out, "; always-loaded instructions ~{} tokens/turn", a.always_loaded_tokens);
    out
}

#[cfg(test)]
mod tests;
