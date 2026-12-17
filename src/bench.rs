//! Measures what agents would read: raw cargo output vs the compactor vs rtk, plus fixed per-turn costs.
//! Token counts are estimates (bytes / 4, as rtk does); a measurement that could not be taken is `None`, never 0.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use anyhow::Result;
use serde::Serialize;

use crate::audit::{INSTRUCTION_FILES, tokens};
use crate::diag::{self, Options};
use crate::hook::{on_path, rewrite_command};
use crate::map::{rel, rust_files};
use crate::outline::{OutlineOptions, outline_source};

/// One execution: what it printed and how it ended.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Run {
    pub est_tokens: usize,
    pub lines: usize,
    pub exit: i32,
    pub ms: u128,
}

impl Run {
    fn of(output: &str, exit: i32, started: Instant) -> Self {
        Run { est_tokens: tokens(output), lines: output.lines().count(), exit, ms: started.elapsed().as_millis() }
    }
}

/// `Err` holds why the measurement is unavailable.
pub type Measured = std::result::Result<Run, String>;

#[derive(Debug, Serialize)]
pub struct CommandRow {
    pub command: String,
    pub raw: Measured,
    /// `None` when the compactor doesn't handle this command.
    pub compact: Option<Measured>,
    /// `None` when rtk isn't installed.
    pub rtk: Option<Measured>,
}

impl CommandRow {
    /// Variants whose exit code differs from the raw run: their outputs aren't comparable.
    pub fn exit_mismatches(&self) -> Vec<&'static str> {
        let Ok(raw) = &self.raw else { return Vec::new() };
        [("rust-efficiency", &self.compact), ("rtk", &self.rtk)]
            .into_iter()
            .filter(|(_, m)| matches!(m, Some(Ok(r)) if r.exit != raw.exit))
            .map(|(name, _)| name)
            .collect()
    }
}

#[derive(Debug, Serialize)]
pub struct FileRow {
    pub path: String,
    pub full_est_tokens: usize,
    /// `Err` when the file doesn't parse or yields no items: an outline wouldn't help there.
    pub outline_est_tokens: std::result::Result<usize, String>,
}

#[derive(Debug, Serialize)]
pub struct Bench {
    pub commands: Vec<CommandRow>,
    pub instruction_est_tokens: Vec<(String, usize)>,
    pub largest_files: Vec<FileRow>,
}

fn shell_out(argv: &[&str]) -> Measured {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]);
    let started = Instant::now();
    let cap = diag::run_capture(cmd).map_err(|e| format!("{}: {e:#}", argv[0]))?;
    Ok(Run::of(&format!("{}{}", cap.stdout, cap.stderr), cap.code, started))
}

fn measure_command(c: &str, rtk: bool) -> Option<CommandRow> {
    let argv: Vec<&str> = c.split_whitespace().collect();
    if argv.is_empty() {
        return None;
    }
    // Warm-up so dependency compilation doesn't inflate whichever variant runs first;
    // every variant below then starts from the same build state.
    let warm = shell_out(&argv);
    let raw = warm.and_then(|_| shell_out(&argv));
    let compact = (rewrite_command(c, || false).is_some() && argv.len() >= 2 && argv[0] == "cargo").then(|| {
        let args: Vec<String> = argv[2..].iter().map(|s| s.to_string()).collect();
        let started = Instant::now();
        diag::run_compact(argv[1], &args, &Options::default())
            .map(|(text, code)| Run::of(&text, code, started))
            .map_err(|e| format!("{e:#}"))
    });
    let rtk = rtk.then(|| {
        let mut v = vec!["rtk"];
        v.extend(&argv);
        shell_out(&v)
    });
    Some(CommandRow { command: c.to_string(), raw, compact, rtk })
}

fn outline_tokens(src: &str) -> std::result::Result<usize, String> {
    match outline_source(src, &OutlineOptions::default()) {
        Ok(o) if o.trim().is_empty() => Err("no items (macro-generated or empty)".into()),
        Ok(o) => Ok(tokens(&o)),
        Err(e) => Err(format!("parse error: {e}")),
    }
}

pub fn bench(root: &Path, commands: &[String], files: usize) -> Result<Bench> {
    let rtk = on_path("rtk");
    let commands = commands.iter().filter_map(|c| measure_command(c, rtk)).collect();

    let instruction_est_tokens =
        INSTRUCTION_FILES.iter().filter_map(|n| std::fs::read_to_string(root.join(n)).ok().map(|t| (n.to_string(), tokens(&t)))).collect();

    let mut sized: Vec<(usize, std::path::PathBuf, String)> =
        rust_files(root).into_iter().filter_map(|p| std::fs::read_to_string(&p).ok().map(|s| (s.len(), p, s))).collect();
    sized.sort_by_key(|a| std::cmp::Reverse(a.0));
    let largest_files = sized
        .into_iter()
        .take(files)
        .map(|(_, p, src)| FileRow { path: rel(root, &p), full_est_tokens: tokens(&src), outline_est_tokens: outline_tokens(&src) })
        .collect();

    Ok(Bench { commands, instruction_est_tokens, largest_files })
}

fn pct(base: usize, new: usize) -> String {
    if base == 0 {
        return "-".into();
    }
    format!("{:+.0}%", (new as f64 - base as f64) * 100.0 / base as f64)
}

fn secs(ms: u128) -> String {
    format!("{:.1}s", ms as f64 / 1000.0)
}

fn cell(m: &Option<Measured>, raw: Option<&Run>) -> String {
    match m {
        None => "-".into(),
        Some(Err(_)) => "unavailable".into(),
        Some(Ok(r)) => match raw {
            Some(base) => format!("{} ({}) {}", r.est_tokens, pct(base.est_tokens, r.est_tokens), secs(r.ms)),
            None => format!("{} {}", r.est_tokens, secs(r.ms)),
        },
    }
}

pub fn render(b: &Bench) -> String {
    let mut out = String::new();
    if !b.commands.is_empty() {
        let _ = writeln!(out, "command output: est. tokens (bytes/4), change vs raw, wall time");
        let _ = writeln!(out, "{:<32} {:>16} {:>22} {:>22}", "command", "raw", "rust-efficiency", "rtk");
        let mut notes = Vec::new();
        for r in &b.commands {
            let raw = r.raw.as_ref().ok();
            let raw_cell = match raw {
                Some(run) => format!("{} exit {} {}", run.est_tokens, run.exit, secs(run.ms)),
                None => "unavailable".into(),
            };
            let _ = writeln!(out, "{:<32} {:>16} {:>22} {:>22}", r.command, raw_cell, cell(&r.compact, raw), cell(&r.rtk, raw));
            for (name, m) in [("raw", Some(&r.raw)), ("rust-efficiency", r.compact.as_ref()), ("rtk", r.rtk.as_ref())] {
                if let Some(Err(e)) = m {
                    notes.push(format!("  {}: {name} unavailable: {e}", r.command));
                }
            }
            for name in r.exit_mismatches() {
                notes.push(format!("  {}: {name} exited differently from raw; outputs not comparable", r.command));
            }
        }
        for n in notes {
            let _ = writeln!(out, "{n}");
        }
        out.push('\n');
    }
    let total: usize = b.instruction_est_tokens.iter().map(|(_, t)| t).sum();
    let _ = writeln!(out, "always-loaded instructions: ~{total} est. tokens per turn");
    for (n, t) in &b.instruction_est_tokens {
        let _ = writeln!(out, "  {n}: {t}");
    }
    if !b.largest_files.is_empty() {
        let _ = writeln!(out, "\nlargest files: whole read vs outline (est. tokens; excludes the ranges read afterwards)");
        for f in &b.largest_files {
            let outline = match &f.outline_est_tokens {
                Ok(t) => format!("{t:>6} ({})", pct(f.full_est_tokens, *t)),
                Err(why) => format!("unavailable: {why}"),
            };
            let _ = writeln!(out, "  {:<50} {:>7} -> {outline}", f.path, f.full_est_tokens);
        }
    }
    out
}

#[cfg(test)]
mod tests;
