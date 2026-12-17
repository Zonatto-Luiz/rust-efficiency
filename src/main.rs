use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use rust_efficiency::{audit, bench, diag, doctor, feedback, guide, hook, init, log, map, outline, symbol, verify};

/// Cut the tokens AI coding agents spend on Rust repositories.
#[derive(Parser)]
#[command(version = rust_efficiency::VERSION, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// `cargo check` with compact diagnostics. Env: RUST_EFFICIENCY_MAX_ERRORS, RUST_EFFICIENCY_MAX_TOKENS, RUST_EFFICIENCY_WARNINGS=1.
    #[command(disable_help_flag = true)]
    Check {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// `cargo build` with compact diagnostics.
    #[command(disable_help_flag = true)]
    Build {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// `cargo clippy` with lints grouped by rule.
    #[command(disable_help_flag = true)]
    Clippy {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// `cargo test` showing only compile errors, failing tests and totals.
    #[command(disable_help_flag = true)]
    Test {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run check and test on the workspace, or with --affected only on packages touched by git changes and their dependents.
    Verify {
        /// Narrow to members containing changed files (staged, unstaged, untracked) plus their reverse dependencies; widens to the workspace when unsure.
        #[arg(long)]
        affected: bool,
        /// With --affected: compare against the merge-base with this ref instead of HEAD.
        #[arg(long, default_value = "HEAD", requires = "affected")]
        base: String,
        /// Comma list of check, build, clippy, test, run in order; defaults to Cargo.toml verify.steps or check,test.
        #[arg(long)]
        steps: Option<String>,
        /// Print the scope and commands without running them.
        #[arg(long)]
        plan: bool,
        /// Exit 1 if no checks or tests execute (e.g. clean working tree or only ignored files).
        #[arg(long)]
        strict: bool,
        /// Cargo args added to every step, after `--`.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Items of one file with line ranges, without bodies.
    Outline {
        file: PathBuf,
        #[arg(long)]
        pub_only: bool,
        /// Append the first doc-comment line of each item.
        #[arg(long)]
        docs: bool,
        /// Expand `#[cfg(test)]` modules.
        #[arg(long)]
        tests: bool,
        /// Include each item's byte size (for planning file splits).
        #[arg(long)]
        bytes: bool,
        /// Estimated-token budget (default: RUST_EFFICIENCY_MAX_TOKENS or 2000; 0 = unlimited).
        #[arg(long)]
        max_tokens: Option<usize>,
    },
    /// One line per Rust file: line count and public items.
    Map {
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Public signatures per file instead of names.
        #[arg(long)]
        full: bool,
        /// Estimated-token budget (default: RUST_EFFICIENCY_MAX_TOKENS or 2000; 0 = unlimited).
        #[arg(long)]
        max_tokens: Option<usize>,
    },
    /// Where an item is defined: `name`, `Type::method` or `module::name`. Exit 1 when nothing matches.
    Find {
        symbol: String,
        /// Directory or `.rs` file to search.
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Print item source(s) (with doc comments): `name`, `Type::method` or `module::name`.
    Read {
        /// One or more symbol names (a trailing file/dir path is also accepted when `--path` is omitted).
        #[arg(required = true)]
        symbols: Vec<String>,
        /// Directory or `.rs` file to search (default: `.`).
        #[arg(long, short = 'p')]
        path: Option<PathBuf>,
        /// Max source lines to print per symbol (0 = unlimited). Several matches are printed only if they fit, else listed (exit 1).
        #[arg(long, default_value_t = 200)]
        max_lines: usize,
        /// Print only leading doc comments, attributes, and signature (no body).
        #[arg(long, visible_alias = "sig")]
        doc: bool,
        /// Global estimated-token budget across all symbols (default: RUST_EFFICIENCY_MAX_TOKENS or 2000; 0 = unlimited).
        #[arg(long)]
        max_tokens: Option<usize>,
    },
    /// Report token-wasting patterns in a repository.
    Audit {
        #[arg(default_value = ".")]
        dir: PathBuf,
        #[arg(long)]
        json: bool,
        /// Exit 1 when any high-severity finding exists (with --baseline: a new or worsened one).
        #[arg(long)]
        strict: bool,
        /// A previous `audit --json` output: hide findings it already has, show only new or worsened ones.
        #[arg(long, value_name = "FILE")]
        baseline: Option<PathBuf>,
        /// With --baseline: exit 1 when any repository finding is new or worsened (machine findings A08/A11 don't count).
        #[arg(long, requires = "baseline")]
        regressions: bool,
    },
    /// Install or update the shared agent configuration in a repository.
    Init {
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Comma list: copilot, claude, codex, all.
        #[arg(long, default_value = "all")]
        agents: String,
        #[arg(long)]
        dry_run: bool,
        /// Like --dry-run, but exit 1 when anything would change (for CI).
        #[arg(long)]
        check: bool,
        /// Also pre-approve `rust-efficiency check|build|clippy|test|verify`, which run build scripts, proc macros and tests.
        #[arg(long)]
        allow_exec: bool,
        /// Remove any existing allow rules that pre-approve `rust-efficiency check|build|clippy|test|verify` or `*`.
        #[arg(long, conflicts_with = "allow_exec")]
        revoke_exec: bool,
    },
    /// Remove rust-efficiency managed blocks, hooks, permissions, and init-owned files while keeping user content.
    Uninstall {
        #[arg(default_value = ".")]
        dir: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
    /// Full diagnostics and test failures of a previous check/build/clippy/test run, bounded and filterable.
    Log {
        /// Log id (or unique prefix) from a run's summary line; default: the newest for this workspace.
        #[arg(long)]
        id: Option<String>,
        /// Override the log directory (accepts a logs directory or a `CARGO_TARGET_DIR`).
        #[arg(long, value_name = "PATH")]
        dir: Option<PathBuf>,
        /// Only errors and failing tests.
        #[arg(long)]
        errors: bool,
        /// Only diagnostics with this code, e.g. E0308 or clippy::needless_return.
        #[arg(long)]
        code: Option<String>,
        /// Only failing tests whose name contains this substring (case-insensitive).
        #[arg(long)]
        test: Option<String>,
        /// Include logs from all workspace/worktree roots in the log directory (for `--list` or default newest).
        #[arg(long)]
        all: bool,
        /// Max diagnostics / failing tests (or log entries with --list) to print.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// List recent runs instead of showing one.
        #[arg(long)]
        list: bool,
        /// Print the whole log unfiltered.
        #[arg(long)]
        raw: bool,
    },
    /// PreToolUse hook for Claude Code and Copilot (reads the event on stdin).
    Hook,
    /// Print the agent instructions this binary ships (repositories hold only pointers to them).
    /// Topics: fix-build, navigate, rules, all; none prints the main instructions and the rules.
    Guide { topic: Option<String> },
    /// Claude Code SessionStart hook: injects `guide`'s text, and a notice when this repo's init files are out of date.
    SessionStart,
    /// Check the installed binary, cargo, rtk's hook, init drift and hook conflicts. Exit 1 on any failure.
    Doctor {
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Comma list to check init against (copilot, claude, codex, all); default: the agents init was run for.
        #[arg(long)]
        agents: Option<String>,
        #[arg(long)]
        json: bool,
        /// A rust-efficiency checkout to compare the installed binary's commit with (offline, `git rev-parse HEAD`).
        /// Default: the checkout `dir` is in, when that is rust-efficiency's own.
        #[arg(long)]
        source: Option<PathBuf>,
    },
    /// Report a problem with rust-efficiency, or (no message) summarize reports and automatic events.
    /// Stored locally in ~/.rust-efficiency/feedback.jsonl (RUST_EFFICIENCY_FEEDBACK=<path> to move, =off to disable).
    Feedback {
        /// What went wrong, naming the command, e.g. "read Foo::bar: missed a macro-generated method".
        message: Vec<String>,
        /// Only entries from this project (workspace directory name).
        #[arg(long)]
        project: Option<String>,
        /// Max agent reports to list in the summary.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Print the feedback file's path.
        #[arg(long)]
        path: bool,
        /// Delete the feedback file.
        #[arg(long, conflicts_with_all = ["message", "path"])]
        clear: bool,
    },
    /// Compare raw cargo output with the compactor and rtk, and outline vs whole-file reads.
    Bench {
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Command to measure; repeatable.
        #[arg(long = "cmd", default_values_t = ["cargo check".to_string(), "cargo clippy".to_string()])]
        cmds: Vec<String>,
        /// How many of the largest files to outline.
        #[arg(long, default_value_t = 5)]
        files: usize,
        /// Skip running commands; only static measurements.
        #[arg(long)]
        no_run: bool,
        #[arg(long)]
        json: bool,
    },
}

fn diag_options() -> diag::Options {
    let mut o = diag::Options::default();
    if let Some(n) = std::env::var("RUST_EFFICIENCY_MAX_ERRORS").ok().and_then(|v| v.parse().ok()) {
        o.max_errors = n;
    }
    if std::env::var("RUST_EFFICIENCY_WARNINGS").is_ok_and(|v| v == "1") {
        o.warnings_with_errors = true;
    }
    if let Some(n) = std::env::var("RUST_EFFICIENCY_MAX_TOKENS").ok().and_then(|v| v.parse().ok()) {
        o.max_tokens = n;
    }
    o
}

fn nav_max_tokens(override_tokens: Option<usize>) -> usize {
    override_tokens
        .or_else(|| std::env::var("RUST_EFFICIENCY_MAX_TOKENS").ok().and_then(|v| v.parse().ok()))
        .unwrap_or_else(|| diag::Options::default().max_tokens)
}

fn run_cargo(sub: &str, args: &[String]) -> Result<u8> {
    let (text, code) = diag::run_compact(sub, args, &diag_options())?;
    print!("{text}");
    note_budget_cut(&text, &format!("{sub} {}", args.join(" ")));
    Ok(u8::try_from(code).unwrap_or(1))
}

/// Records a feedback event when output was cut to fit the token budget.
fn note_budget_cut(text: &str, what: &str) {
    if feedback::budget_cut(text) {
        feedback::record("budget-cut", what);
    }
}

/// The subcommand and its arguments, for feedback events.
fn invocation() -> String {
    std::env::args().skip(1).collect::<Vec<_>>().join(" ")
}

fn run_feedback(message: Vec<String>, project: Option<String>, limit: usize, show_path: bool, clear: bool) -> Result<u8> {
    let Some(file) = feedback::path() else {
        println!("feedback: disabled ({}=off)", feedback::ENV);
        return Ok(0);
    };
    if show_path {
        println!("{}", file.display());
        return Ok(0);
    }
    if clear {
        if file.is_file() {
            std::fs::remove_file(&file).with_context(|| format!("removing {}", file.display()))?;
        }
        println!("feedback: cleared {}", file.display());
        return Ok(0);
    }
    let message = message.join(" ");
    if message.trim().is_empty() {
        print!("{}", feedback::summary(&feedback::load(&file), project.as_deref(), limit));
        return Ok(0);
    }
    let project = project.unwrap_or_else(|| std::env::current_dir().map(|d| feedback::project_name(&d)).unwrap_or_default());
    feedback::append(&file, &feedback::Entry::new("agent", "report", &project, &message))?;
    println!("feedback: recorded, thanks");
    Ok(0)
}

/// The args clap parsed for a cargo wrapper, with a leading `--` it dropped put back (see `diag::restore_separator`).
fn passthrough(args: Vec<String>) -> Vec<String> {
    let raw: Vec<String> = std::env::args_os().skip(2).map(|a| a.to_string_lossy().into_owned()).collect();
    diag::restore_separator(&raw, args)
}

fn run() -> Result<u8> {
    match Cli::parse().cmd {
        Cmd::Check { args } => run_cargo("check", &passthrough(args)),
        Cmd::Build { args } => run_cargo("build", &passthrough(args)),
        Cmd::Clippy { args } => run_cargo("clippy", &passthrough(args)),
        Cmd::Test { args } => run_cargo("test", &passthrough(args)),
        Cmd::Verify { affected, base, steps, plan, strict, args } => {
            let (scope, config) = verify::load(affected, &base)?;
            let steps = match steps {
                Some(s) => verify::parse_steps(&s)?,
                None if !config.steps.is_empty() => config.steps,
                None => vec!["check".into(), "test".into()],
            };
            let extra = verify::merge_args(&config.args, &args);
            let strict = strict || config.strict;
            let (text, code) = verify::run(&scope, &base, &steps, &extra, plan, strict, &diag_options())?;
            print!("{text}");
            note_budget_cut(&text, &invocation());
            if text.contains("skipped (no tests executed") {
                feedback::record("verify-skipped", &invocation());
            }
            Ok(u8::try_from(code).unwrap_or(1))
        }
        Cmd::Outline { file, pub_only, docs, tests, bytes, max_tokens } => {
            let max_tokens = nav_max_tokens(max_tokens);
            let text = outline::outline_file(&file, &outline::OutlineOptions { pub_only, docs, tests, bytes, max_tokens })?;
            print!("{text}");
            note_budget_cut(&text, &invocation());
            Ok(0)
        }
        Cmd::Map { dir, full, max_tokens } => {
            let text = map::map_with_budget(&dir, full, nav_max_tokens(max_tokens))?;
            print!("{text}");
            note_budget_cut(&text, &invocation());
            Ok(0)
        }
        Cmd::Find { symbol, path, limit } => {
            let (text, code) = symbol::find_cmd(&path, &symbol, limit);
            print!("{text}");
            if code != 0 {
                feedback::record("not-found", &invocation());
            }
            Ok(code)
        }
        Cmd::Read { symbols, path, max_lines, doc, max_tokens } => {
            let (syms, root) = symbol::split_read_args(symbols, path);
            let refs: Vec<&str> = syms.iter().map(String::as_str).collect();
            let (text, code) =
                symbol::read_many(&root, &refs, &symbol::ReadOptions { max_lines, doc_only: doc, max_tokens: nav_max_tokens(max_tokens) })?;
            print!("{text}");
            if code != 0 {
                feedback::record("not-found", &invocation());
            } else {
                note_budget_cut(&text, &invocation());
            }
            Ok(code)
        }
        Cmd::Audit { dir, json, strict, baseline, regressions } => {
            let mut a = audit::audit(&dir, &audit::Limits::default());
            if let Some(path) = &baseline {
                let text = std::fs::read_to_string(path).with_context(|| format!("reading baseline {}", path.display()))?;
                audit::apply_baseline(&mut a, &text)?;
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&a)?);
            } else {
                print!("{}", audit::render(&a));
            }
            let high = a.findings.iter().any(|f| f.severity == audit::Severity::High);
            Ok(u8::from((strict && high) || (regressions && audit::regressions(&a) > 0)))
        }
        Cmd::Init { dir, agents, dry_run, check, allow_exec, revoke_exec } => {
            let changes = init::init_with_options(
                &dir,
                init::Agents::parse(&agents)?,
                init::InitOptions { dry_run: dry_run || check, allow_exec, revoke_exec },
            )?;
            for c in &changes {
                println!("{c}");
            }
            if !allow_exec && !revoke_exec {
                for g in init::exec_grants(&dir) {
                    eprintln!(
                        "note: {g} pre-approves running code (build scripts, tests); pass `--revoke-exec` to remove it unless intended"
                    );
                }
            }
            let pending = changes
                .iter()
                .any(|c| matches!(c.action, init::Action::Create | init::Action::Update | init::Action::Remove | init::Action::Skipped(_)));
            Ok(u8::from(check && pending))
        }
        Cmd::Uninstall { dir, dry_run } => {
            let changes = init::uninstall(&dir, dry_run)?;
            for c in &changes {
                println!("{c}");
            }
            let incomplete = changes.iter().any(|c| matches!(c.action, init::Action::Skipped(_)));
            Ok(u8::from(incomplete))
        }
        Cmd::Log { id, dir, errors, code, test, all, limit, list, raw } => {
            let cwd = std::env::current_dir()?;
            let log_dir = log::resolve_log_dir(dir.as_deref(), &cwd);
            let root = log::workspace_root(&cwd).display().to_string();
            let root_filter = (!all).then_some(root.as_str());
            if list {
                print!("{}", log::list(&log_dir, root_filter, limit));
                return Ok(0);
            }
            let (id, text) = log::find(&log_dir, id.as_deref(), root_filter)?;
            if raw {
                print!("{text}");
            } else {
                print!("{}", log::show(&id, &text, &log::Query { errors, code, test, limit }));
            }
            Ok(0)
        }
        Cmd::Hook => Ok(u8::try_from(hook::run()).unwrap_or(0)),
        Cmd::Guide { topic } => match guide::text(topic.as_deref()) {
            Ok(text) => {
                print!("{text}");
                Ok(0)
            }
            Err(e) => {
                eprintln!("{e}");
                Ok(2)
            }
        },
        Cmd::SessionStart => {
            println!("{}", guide::session_start());
            Ok(0)
        }
        Cmd::Doctor { dir, agents, json, source } => {
            let agents = agents.as_deref().map(init::Agents::parse).transpose()?;
            let tools = doctor::Tools::detect(&dir, source.as_deref());
            let d = doctor::doctor(&dir, &rust_efficiency::rtk::Locations::from_env(&dir), &tools, agents);
            if json {
                println!("{}", serde_json::to_string_pretty(&d)?);
            } else {
                print!("{}", doctor::render(&d));
            }
            Ok(u8::from(d.failed()))
        }
        Cmd::Feedback { message, project, limit, path, clear } => run_feedback(message, project, limit, path, clear),
        Cmd::Bench { dir, cmds, files, no_run, json } => {
            std::env::set_current_dir(&dir)?;
            let cmds = if no_run { Vec::new() } else { cmds };
            let b = bench::bench(std::path::Path::new("."), &cmds, files)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&b)?);
            } else {
                print!("{}", bench::render(&b));
            }
            Ok(0)
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("rust-efficiency: {e:#}");
            feedback::record("error", &format!("{}: {e:#}", invocation()));
            ExitCode::from(2)
        }
    }
}
