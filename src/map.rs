//! One-line-per-file map of a repository's Rust sources.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::outline::{OutlineOptions, outline_source, pub_item_names};

/// Walks `root`, honoring `.gitignore` while skipping build output, `.git`, and `.claude/worktrees`.
pub(crate) fn walk(root: &Path) -> ignore::Walk {
    ignore::WalkBuilder::new(root).hidden(false).require_git(false).filter_entry(|e| !should_skip(e)).build()
}

fn should_skip(e: &ignore::DirEntry) -> bool {
    if e.depth() == 0 {
        return false;
    }
    let name = e.file_name().to_str();
    if matches!(name, Some("target" | ".git")) {
        return true;
    }
    name == Some("worktrees") && e.path().parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some(".claude")
}

/// Every `.rs` file under `root`, honoring `.gitignore`, sorted.
pub fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = walk(root)
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()) && e.path().extension().is_some_and(|x| x == "rs"))
        .map(|e| e.into_path())
        .collect();
    files.sort();
    files
}

pub fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).display().to_string().replace('\\', "/")
}

/// `full` prints each file's public outline instead of item names.
pub fn map(root: &Path, full: bool) -> Result<String> {
    map_with_budget(root, full, 0)
}

/// Like `map`, capping output to `max_tokens` est. tokens (bytes / 4; `0` = unlimited).
pub fn map_with_budget(root: &Path, full: bool, max_tokens: usize) -> Result<String> {
    let files = rust_files(root);
    let mut out = String::new();
    let mut used = 0usize;
    let total = files.len();

    for (idx, file) in files.iter().enumerate() {
        let Ok(src) = std::fs::read_to_string(file) else { continue };
        let n = src.lines().count();
        let path = rel(root, file);
        let mut entry = String::new();
        if full {
            let _ = writeln!(entry, "## {path} ({n} lines)");
            if let Ok(o) = outline_source(&src, &OutlineOptions { pub_only: true, ..Default::default() }) {
                entry.push_str(&o);
            }
        } else {
            let names = pub_item_names(&src);
            let shown = if names.len() > 12 { format!("{}, ... +{}", names[..12].join(", "), names.len() - 12) } else { names.join(", ") };
            let _ = writeln!(entry, "{path} ({n}): {shown}");
        }

        let entry_tokens = entry.len().div_ceil(4);
        if max_tokens > 0 && used + entry_tokens > max_tokens {
            if used == 0 {
                let (kept, omitted_lines) = crate::diag::apply_budget(&entry, max_tokens);
                out.push_str(&kept);
                let remaining_files = total.saturating_sub(idx + 1);
                let _ = writeln!(
                    out,
                    "... {omitted_lines} line(s) and {remaining_files} file(s) omitted (budget: {max_tokens} est. tokens; pass a subdirectory or --max-tokens 0)"
                );
            } else {
                let remaining_files = total.saturating_sub(idx);
                let _ = writeln!(
                    out,
                    "... {remaining_files} more file(s) omitted (budget: {max_tokens} est. tokens; pass a subdirectory or --max-tokens 0)"
                );
            }
            break;
        }
        out.push_str(&entry);
        used += entry_tokens;
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
