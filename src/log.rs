//! Per-run cargo logs under `<target>/rust-efficiency/logs`, and bounded retrieval for agents denied `target/`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use regex::Regex;

const DEFAULT_KEEP: usize = 50;
const HEADER_END: &str = "# ---\n";
const STDOUT_MARK: &str = "\n--- stdout (non-JSON) ---\n";
const STDERR_MARK: &str = "\n--- stderr ---\n";
const SECTION_TAIL: usize = 60;

/// Workspace root: the nearest `[workspace]` manifest, else the outermost `Cargo.toml`, else `start`.
pub fn workspace_root(start: &Path) -> PathBuf {
    let mut root = None;
    for dir in start.ancestors() {
        let manifest = dir.join("Cargo.toml");
        if manifest.is_file() {
            let is_workspace = std::fs::read_to_string(&manifest).map(|s| s.contains("[workspace]")).unwrap_or(false);
            root = Some(dir.to_path_buf());
            if is_workspace {
                break;
            }
        }
    }
    root.unwrap_or_else(|| start.to_path_buf())
}

/// `<target>/rust-efficiency/logs`, honoring `CARGO_TARGET_DIR`.
pub fn log_dir(start: &Path) -> PathBuf {
    log_dir_with(start, cargo_target_dir())
}

/// `CARGO_TARGET_DIR` when set to a non-empty value; Cargo ignores an empty one, and so do we.
pub fn cargo_target_dir() -> Option<std::ffi::OsString> {
    std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty())
}

fn log_dir_with(start: &Path, target_env: Option<std::ffi::OsString>) -> PathBuf {
    let target =
        target_env.filter(|v| !v.is_empty()).map(|v| start.join(PathBuf::from(v))).unwrap_or_else(|| workspace_root(start).join("target"));
    target.join("rust-efficiency").join("logs")
}

/// Resolves `--dir` (accepting either a logs directory directly or a `CARGO_TARGET_DIR`), else [`log_dir`].
pub fn resolve_log_dir(dir: Option<&Path>, cwd: &Path) -> PathBuf {
    match dir {
        Some(d) => {
            let p = cwd.join(d);
            let nested = p.join("rust-efficiency").join("logs");
            if nested.is_dir() { nested } else { p }
        }
        None => log_dir(cwd),
    }
}

/// Shell command pointing back to one saved log; includes `--dir` when `CARGO_TARGET_DIR` is set.
pub fn command_hint(dir: &Path, id: &str, explicit_dir: bool) -> String {
    if !explicit_dir {
        return format!("rust-efficiency log --id {id}");
    }
    let s = dir.display().to_string().replace('\\', "/");
    let shown = if s.chars().any(char::is_whitespace) { format!("\"{s}\"") } else { s };
    format!("rust-efficiency log --dir {shown} --id {id}")
}

fn keep() -> usize {
    std::env::var("RUST_EFFICIENCY_KEEP_LOGS").ok().and_then(|v| v.parse().ok()).filter(|&n| n > 0).unwrap_or(DEFAULT_KEEP)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub command: String,
    pub exit: Option<i32>,
    pub root: String,
}

fn header(m: &Meta) -> String {
    let exit = m.exit.map(|c| c.to_string()).unwrap_or_else(|| "?".into());
    format!("# command: {}\n# exit: {exit}\n# root: {}\n{HEADER_END}", m.command, m.root)
}

/// Splits a log into its header and body; logs without a header get empty metadata.
pub fn parse(text: &str) -> (Meta, &str) {
    let mut meta = Meta { command: String::new(), exit: None, root: String::new() };
    // Only a log that starts with a header has one; `# ---` later in a headerless log is output.
    let Some(end) = text.starts_with("# command: ").then(|| text.find(HEADER_END)).flatten() else { return (meta, text) };
    for line in text[..end].lines() {
        if let Some(v) = line.strip_prefix("# command: ") {
            meta.command = v.to_string();
        } else if let Some(v) = line.strip_prefix("# exit: ") {
            meta.exit = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("# root: ") {
            meta.root = v.to_string();
        }
    }
    (meta, &text[end + HEADER_END.len()..])
}

/// Writes one run's log atomically and prunes old ones; returns its id.
pub fn save(dir: &Path, sub: &str, meta: &Meta, body: &str) -> Result<String> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let pid = std::process::id();
    let sub: String = sub.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let mut id = format!("{ms:013}-{pid}-{sub}");
    let mut n = 1;
    while dir.join(format!("{id}.log")).exists() {
        n += 1;
        id = format!("{ms:013}-{pid}-{sub}{n}");
    }
    let tmp = dir.join(format!(".{id}.tmp"));
    std::fs::write(&tmp, format!("{}{body}", header(meta)))?;
    std::fs::rename(&tmp, dir.join(format!("{id}.log")))?;
    prune(dir, keep());
    Ok(id)
}

/// Keeps the newest `keep` logs and drops temp files left by crashed runs.
pub fn prune(dir: &Path, keep: usize) {
    let mut logs = ids(dir);
    if logs.len() > keep {
        logs.truncate(logs.len() - keep);
        for id in logs {
            let _ = std::fs::remove_file(dir.join(format!("{id}.log")));
        }
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let stale =
            e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(3600));
        if e.file_name().to_string_lossy().ends_with(".tmp") && stale {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Log ids, oldest first (ids start with a zero-padded millisecond timestamp).
pub fn ids(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".log")).map(str::to_string))
        .collect();
    v.sort();
    v
}

/// Finds a log by exact id or unique prefix, or the newest one matching `root` (`None` = any root).
pub fn find(dir: &Path, id: Option<&str>, root: Option<&str>) -> Result<(String, String)> {
    let all = ids(dir);
    let read = |id: &str| std::fs::read_to_string(dir.join(format!("{id}.log"))).with_context(|| format!("reading log {id}"));
    if let Some(want) = id {
        if all.iter().any(|i| i == want) {
            return Ok((want.to_string(), read(want)?));
        }
        let matches: Vec<&String> = all.iter().filter(|i| i.starts_with(want)).collect();
        return match matches.as_slice() {
            [one] => Ok((one.to_string(), read(one)?)),
            [] => bail!("no log `{want}` in {} (see `rust-efficiency log --list`)", dir.display()),
            _ => bail!("log id `{want}` is ambiguous: {} matches", matches.len()),
        };
    }
    let mut other_roots = 0usize;
    for id in all.iter().rev() {
        // Another worktree sharing the target dir may prune a log mid-scan; skip it, as `list` does.
        let text = match std::fs::read_to_string(dir.join(format!("{id}.log"))) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("reading log {id}")),
        };
        let meta = parse(&text).0;
        if root.is_none_or(|r| meta.root.is_empty() || meta.root == r) {
            return Ok((id.clone(), text));
        }
        other_roots += 1;
    }
    if let (Some(r), true) = (root, other_roots > 0) {
        bail!("no logs for {r} in {} ({other_roots} log(s) for other roots; pass --all or --id <id>)", dir.display());
    }
    bail!("no logs yet in {}; run `rust-efficiency check` first", dir.display())
}

/// One line per log, newest first. `root = None` includes every workspace/worktree root in `dir`.
pub fn list(dir: &Path, root: Option<&str>, limit: usize) -> String {
    let mut out = String::new();
    let all = ids(dir);
    let mut shown = 0;
    let mut other_roots = 0usize;
    for id in all.iter().rev() {
        let Ok(text) = std::fs::read_to_string(dir.join(format!("{id}.log"))) else { continue };
        let meta = parse(&text).0;
        if let Some(r) = root
            && !meta.root.is_empty()
            && meta.root != r
        {
            other_roots += 1;
            continue;
        }
        if shown == limit {
            let _ = writeln!(out, "... more logs omitted (--limit)");
            break;
        }
        let exit = meta.exit.map(|c| c.to_string()).unwrap_or_else(|| "?".into());
        let _ = writeln!(out, "{id}  exit {exit}  {}", meta.command);
        shown += 1;
    }
    if out.is_empty() {
        if let (Some(r), true) = (root, other_roots > 0) {
            let _ = writeln!(out, "no logs for {r} ({other_roots} log(s) for other roots in {}; pass --all to list them)", dir.display());
        } else {
            let _ = writeln!(out, "no logs in {}", dir.display());
        }
    }
    out
}

static DIAG_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(error|warning)(?:\[([A-Za-z0-9_:]+)\])?:").unwrap());

#[derive(Debug, PartialEq)]
pub struct Block<'a> {
    pub level: &'a str,
    pub code: Option<&'a str>,
    pub text: String,
}

/// Splits rustc's rendered output into one block per top-level diagnostic.
pub fn blocks(diags: &str) -> Vec<Block<'_>> {
    let mut out: Vec<Block> = Vec::new();
    for line in diags.lines() {
        if let Some(c) = DIAG_HEAD.captures(line) {
            out.push(Block { level: c.get(1).unwrap().as_str(), code: c.get(2).map(|m| m.as_str()), text: String::new() });
        }
        if let Some(b) = out.last_mut() {
            b.text.push_str(line);
            b.text.push('\n');
        }
    }
    out
}

#[derive(Debug, Default)]
pub struct Query {
    pub errors: bool,
    pub code: Option<String>,
    pub test: Option<String>,
    pub limit: usize,
}

fn tail(name: &str, section: &str, out: &mut String) {
    let lines: Vec<&str> = section.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return;
    }
    let skip = lines.len().saturating_sub(SECTION_TAIL);
    let note = if skip > 0 { format!(" (first {skip} omitted; --raw for all)") } else { String::new() };
    let _ = writeln!(out, "--- {name}: {} line(s){note} ---", lines.len());
    for l in &lines[skip..] {
        let _ = writeln!(out, "{l}");
    }
}

/// Bounded view of one log: matching diagnostics, failing test blocks, then tails of cargo's other output.
pub fn show(id: &str, text: &str, q: &Query) -> String {
    let (meta, body) = parse(text);
    let (diags, rest) = body.split_once(STDOUT_MARK).unwrap_or((body, ""));
    let (stdout, stderr) = rest.split_once(STDERR_MARK).unwrap_or((rest, ""));
    let all = blocks(diags);
    let errors = all.iter().filter(|b| b.level == "error").count();
    // Borrowed lines: the failed-test count in the header needs the parse even for `--code` queries,
    // but nothing is copied until a block is formatted.
    let stdout_lines: Vec<&str> = stdout.lines().collect();
    let test_fails = crate::diag::test_failures(&stdout_lines);

    let show_diags = q.test.is_none() || q.errors || q.code.is_some();
    let picked: Vec<&Block> = if show_diags {
        all.iter()
            .filter(|b| !q.errors || b.level == "error")
            .filter(|b| q.code.as_deref().is_none_or(|c| b.code.is_some_and(|bc| bc.eq_ignore_ascii_case(c))))
            .collect()
    } else {
        Vec::new()
    };

    let show_tests = q.test.is_some() || (q.code.is_none() && !test_fails.is_empty());
    let picked_tests: Vec<&crate::diag::TestFailure> = if show_tests {
        let pat = q.test.as_deref().map(str::to_ascii_lowercase);
        test_fails.iter().filter(|f| pat.as_deref().is_none_or(|p| f.name.to_ascii_lowercase().contains(p))).collect()
    } else {
        Vec::new()
    };

    let mut out = String::new();
    let exit = meta.exit.map(|c| format!(" (exit {c})")).unwrap_or_default();
    let cmd = if meta.command.is_empty() { String::new() } else { format!(": {}", meta.command) };
    let tests_note = if test_fails.is_empty() { String::new() } else { format!("; {} failed test(s)", test_fails.len()) };
    let _ = writeln!(out, "log {id}{cmd}{exit}; {errors} error(s), {} warning(s){tests_note}", all.len() - errors);

    for b in picked.iter().take(q.limit) {
        out.push_str(&b.text);
    }
    if picked.len() > q.limit {
        let _ = writeln!(out, "... {} more matching diagnostic(s) omitted (--limit {} or --raw)", picked.len() - q.limit, picked.len());
    }

    if show_tests {
        let (head, tail_n, max_line) = if q.test.is_some() { (60, 60, 400) } else { (20, 20, 300) };
        for f in picked_tests.iter().take(q.limit) {
            for l in crate::diag::format_test_failure(f, head, tail_n, max_line, "--raw for all") {
                let _ = writeln!(out, "{l}");
            }
        }
        if picked_tests.len() > q.limit {
            let rest_names: Vec<&str> = picked_tests[q.limit..].iter().take(20).map(|f| f.name.as_str()).collect();
            let _ = writeln!(
                out,
                "... {} more failed test(s) omitted (--limit {} or --raw): {}",
                picked_tests.len() - q.limit,
                picked_tests.len(),
                rest_names.join(", ")
            );
        }
    }

    let filtered = q.errors || q.code.is_some() || q.test.is_some();
    if q.test.is_some() && picked_tests.is_empty() {
        let _ = writeln!(out, "no matching failed tests");
    } else if (q.errors || q.code.is_some()) && picked.is_empty() && picked_tests.is_empty() {
        let _ = writeln!(out, "no matching diagnostics");
    }
    if !filtered {
        if test_fails.is_empty() {
            tail("stdout", stdout, &mut out);
        }
        tail("stderr", stderr, &mut out);
    }
    out
}

/// Body layout shared by the writer and [`show`].
pub fn body(rendered: &str, stdout: &str, stderr: &str) -> String {
    format!("{rendered}{STDOUT_MARK}{stdout}{STDERR_MARK}{stderr}")
}

#[cfg(test)]
mod tests;
