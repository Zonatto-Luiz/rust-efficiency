//! Local feedback log: problems agents report (`rust-efficiency feedback "..."`) and events the tool
//! records on its own (hook rewrites, budget cuts, symbols not found, errors). One JSON line per entry,
//! in a file outside every repository so nothing is committed or sent anywhere.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Overrides the feedback file path; `0`, `off` or `false` disables recording.
pub const ENV: &str = "RUST_EFFICIENCY_FEEDBACK";
/// Longest `detail` kept per entry, in bytes.
const MAX_DETAIL: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix seconds.
    pub ts: u64,
    /// `agent` for reports, `auto` for events the tool recorded itself.
    pub source: String,
    /// `report`, `hook-rewrite`, `budget-cut`, `not-found`, `verify-skipped`, `error`.
    pub event: String,
    /// Directory name of the workspace root.
    pub project: String,
    pub version: String,
    pub detail: String,
}

impl Entry {
    pub fn new(source: &str, event: &str, project: &str, detail: &str) -> Self {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        Self {
            ts,
            source: source.into(),
            event: event.into(),
            project: project.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            detail: clip(detail.trim(), MAX_DETAIL),
        }
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

/// The feedback file: `$RUST_EFFICIENCY_FEEDBACK`, else `~/.rust-efficiency/feedback.jsonl`; `None` when disabled.
pub fn path() -> Option<PathBuf> {
    match std::env::var_os(ENV) {
        Some(v) if matches!(v.to_str().map(str::to_ascii_lowercase).as_deref(), Some("0" | "off" | "false" | "")) => None,
        Some(v) => Some(PathBuf::from(v)),
        None => {
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
            Some(PathBuf::from(home).join(".rust-efficiency").join("feedback.jsonl"))
        }
    }
}

/// Directory name of the workspace containing `start`.
pub fn project_name(start: &Path) -> String {
    let root = crate::log::workspace_root(start);
    root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Appends one entry to `file`, creating its directory.
pub fn append(file: &Path, entry: &Entry) -> Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(file).with_context(|| format!("opening {}", file.display()))?;
    writeln!(f, "{}", serde_json::to_string(entry)?)?;
    Ok(())
}

/// Records an automatic event for the current directory's project. Never fails: feedback must not break a command.
pub fn record(event: &str, detail: &str) {
    let Some(file) = path() else { return };
    let project = std::env::current_dir().map(|d| project_name(&d)).unwrap_or_default();
    let _ = append(&file, &Entry::new("auto", event, &project, detail));
}

/// Whether a command's output says it was cut to fit the token budget.
pub fn budget_cut(text: &str) -> bool {
    text.contains("(budget: ") || text.contains("omitted (RUST_EFFICIENCY_MAX_TOKENS=")
}

/// Reads every parseable entry; a missing file is empty.
pub fn load(file: &Path) -> Vec<Entry> {
    std::fs::read_to_string(file).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// `YYYY-MM-DD` for unix seconds (UTC).
pub fn date(ts: u64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = (ts / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Counts per event (with projects and the newest detail), then the newest agent reports.
pub fn summary(entries: &[Entry], project: Option<&str>, limit: usize) -> String {
    let entries: Vec<&Entry> = entries.iter().filter(|e| project.is_none_or(|p| e.project == p)).collect();
    if entries.is_empty() {
        return "feedback: no entries\n".into();
    }
    let mut out = String::new();
    let first = entries.iter().map(|e| e.ts).min().unwrap_or(0);
    let _ = writeln!(out, "feedback: {} entries since {}", entries.len(), date(first));

    struct Group<'a> {
        count: usize,
        projects: BTreeMap<&'a str, usize>,
        newest: &'a Entry,
    }
    let mut groups: BTreeMap<&str, Group> = BTreeMap::new();
    for &e in entries.iter().filter(|e| e.source != "agent") {
        let g = groups.entry(e.event.as_str()).or_insert_with(|| Group { count: 0, projects: BTreeMap::new(), newest: e });
        g.count += 1;
        *g.projects.entry(e.project.as_str()).or_default() += 1;
        if e.ts >= g.newest.ts {
            g.newest = e;
        }
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, g)| std::cmp::Reverse(g.count));
    for (event, g) in groups {
        let mut projects: Vec<_> = g.projects.into_iter().collect();
        projects.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let projects: Vec<String> = projects.iter().map(|(p, n)| format!("{p} {n}")).collect();
        let _ = writeln!(out, "{:>5}  {event:<15} ({})  newest: {}", g.count, projects.join(", "), g.newest.detail);
    }

    let mut reports: Vec<&Entry> = entries.iter().copied().filter(|e| e.source == "agent").collect();
    reports.sort_by_key(|e| std::cmp::Reverse(e.ts));
    if !reports.is_empty() {
        let _ = writeln!(out, "agent reports ({}, newest first):", reports.len());
        for e in reports.iter().take(limit) {
            let _ = writeln!(out, "  {} {} v{}: {}", date(e.ts), e.project, e.version, e.detail);
        }
        if reports.len() > limit {
            let _ = writeln!(out, "  ... {} more (--limit N)", reports.len() - limit);
        }
    }
    out
}

#[cfg(test)]
mod tests;
