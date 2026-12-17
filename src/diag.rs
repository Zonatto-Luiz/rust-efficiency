//! Compact rendering of cargo/rustc diagnostics for LLM agents.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use serde::Deserialize;

use crate::log;

#[derive(Debug, Clone)]
pub struct Options {
    pub max_errors: usize,
    pub max_warnings: usize,
    /// List warnings even when errors exist (normally only counted).
    pub warnings_with_errors: bool,
    /// Estimated-token budget for everything above the summary line; 0 = unlimited.
    pub max_tokens: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self { max_errors: 10, max_warnings: 15, warnings_with_errors: false, max_tokens: 2000 }
    }
}

/// Cuts `body` to `max_tokens` (bytes / 4), at the start of a diagnostic when possible.
/// Returns the kept text and the number of lines omitted.
pub fn apply_budget(body: &str, max_tokens: usize) -> (String, usize) {
    if max_tokens == 0 || body.len().div_ceil(4) <= max_tokens {
        return (body.to_string(), 0);
    }
    let lines: Vec<&str> = body.lines().collect();
    let mut used = 0;
    let mut keep = 0;
    for l in &lines {
        used += (l.len() + 1).div_ceil(4);
        if used > max_tokens {
            break;
        }
        keep += 1;
    }
    // Don't leave a diagnostic's indented detail lines without the rest of them.
    if keep < lines.len() && lines[keep].starts_with(' ') {
        let entry_start = (0..keep).rev().find(|&i| !lines[i].starts_with(' ')).unwrap_or(0);
        if entry_start > 0 {
            keep = entry_start;
        }
    }
    let mut out = String::new();
    for l in &lines[..keep] {
        out.push_str(l);
        out.push('\n');
    }
    (out, lines.len() - keep)
}

#[derive(Debug, Deserialize)]
struct CargoLine {
    reason: String,
    message: Option<Diagnostic>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Diagnostic {
    pub message: String,
    pub code: Option<Code>,
    pub level: String,
    #[serde(default)]
    pub spans: Vec<Span>,
    #[serde(default)]
    pub children: Vec<Diagnostic>,
    pub rendered: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Code {
    pub code: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Span {
    pub file_name: String,
    pub line_start: usize,
    pub column_start: usize,
    pub column_end: usize,
    pub line_end: usize,
    pub is_primary: bool,
    pub label: Option<String>,
    pub suggested_replacement: Option<String>,
    pub suggestion_applicability: Option<String>,
    #[serde(default)]
    pub text: Vec<SpanText>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct SpanText {
    pub text: String,
}

/// Result of compacting one cargo run.
#[derive(Debug, Default)]
pub struct Report {
    pub text: String,
    pub errors: usize,
    pub warnings: usize,
    pub duplicates: usize,
    pub fixable: usize,
    /// Full rustc rendering of every diagnostic, for the log file.
    pub rendered: String,
}

/// Parses cargo `--message-format=json` lines; non-JSON lines are returned separately.
pub fn parse(stdout: &str) -> (Vec<Diagnostic>, Vec<String>) {
    let mut diags = Vec::new();
    let mut other = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('{')
            && let Ok(parsed) = serde_json::from_str::<CargoLine>(trimmed)
        {
            if parsed.reason == "compiler-message"
                && let Some(msg) = parsed.message
            {
                diags.push(msg);
            }
            continue;
        }
        other.push(line.to_string());
    }
    (diags, other)
}

fn is_noise(d: &Diagnostic) -> bool {
    if d.level == "failure-note" {
        return true;
    }
    if !d.spans.is_empty() {
        return false;
    }
    let m = d.message.as_str();
    m.starts_with("aborting due to")
        || m.starts_with("Some errors have detailed explanations")
        || m.starts_with("For more information about")
        || m.ends_with("warnings emitted")
        || m.ends_with("warning emitted")
}

pub fn compact(diags: &[Diagnostic], opts: &Options) -> Report {
    let mut report = Report::default();
    let mut seen = HashSet::new();
    let mut errors: Vec<&Diagnostic> = Vec::new();
    let mut warnings: Vec<&Diagnostic> = Vec::new();

    for d in diags.iter().filter(|d| !is_noise(d)) {
        let span = primary_span(d);
        let key =
            (d.level.clone(), code_of(d).to_string(), span.map(|s| (s.file_name.clone(), s.line_start, s.column_start)), d.message.clone());
        if !seen.insert(key) {
            report.duplicates += 1;
            continue;
        }
        if let Some(r) = &d.rendered {
            report.rendered.push_str(&tag_code(r, &d.level, code_of(d)));
        }
        if is_fixable(d) {
            report.fixable += 1;
        }
        match d.level.as_str() {
            "error" | "error: internal compiler error" => errors.push(d),
            "warning" => warnings.push(d),
            _ => {}
        }
    }
    report.errors = errors.len();
    report.warnings = warnings.len();

    let out = &mut report.text;
    let groups = group_errors(&errors);
    for g in groups.iter().take(opts.max_errors) {
        if g.len() == 1 { render(out, g[0]) } else { render_group(out, g) }
    }
    if groups.len() > opts.max_errors {
        let rest: usize = groups[opts.max_errors..].iter().map(Vec::len).sum();
        let _ = writeln!(out, "... +{rest} more errors (fix the first ones and re-run; later errors often cascade)");
    }
    if errors.is_empty() || opts.warnings_with_errors {
        render_warnings(out, &warnings, opts.max_warnings);
    }
    report
}

/// Groups warnings by lint so repeated lints cost one line each.
fn render_warnings(out: &mut String, warnings: &[&Diagnostic], max: usize) {
    let mut groups: BTreeMap<String, Vec<&Diagnostic>> = BTreeMap::new();
    let mut order = Vec::new();
    for w in warnings {
        let key = if code_of(w).is_empty() { w.message.clone() } else { code_of(w).to_string() };
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push(w);
    }
    for (shown, key) in order.iter().enumerate() {
        if shown >= max {
            let _ = writeln!(out, "... +{} more warning groups", order.len() - shown);
            break;
        }
        let group = &groups[key];
        if group.len() < 3 {
            for w in group {
                render(out, w);
            }
        } else {
            let first = group[0];
            let mut by_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for s in group.iter().filter_map(|w| primary_span(w)) {
                by_file.entry(clean_path(&s.file_name)).or_default().push(s.line_start.to_string());
            }
            let locs: Vec<String> = by_file.into_iter().map(|(f, lines)| format!("{f}:{}", lines.join(","))).collect();
            let _ = writeln!(
                out,
                "warning[{}] x{}: {} (+similar) at {}",
                code_of(first),
                group.len(),
                shorten(&first.message),
                locs.join("; ")
            );
        }
    }
}

/// Labels that restate the message or the obvious; dropping them saves a line per error.
const LOW_VALUE_LABELS: &[&str] = &[
    "expected due to this",
    "not found in this scope",
    "required by this formatting parameter",
    "required by a bound introduced by this call",
];

fn useful_label(l: &&str) -> bool {
    !l.is_empty() && !LOW_VALUE_LABELS.contains(l)
}

/// Groups errors sharing code, message and label (e.g. the same type mismatch at several call sites).
fn group_errors<'a>(errors: &[&'a Diagnostic]) -> Vec<Vec<&'a Diagnostic>> {
    let mut groups: Vec<Vec<&'a Diagnostic>> = Vec::new();
    let key = |d: &Diagnostic| (code_of(d).to_string(), d.message.clone(), primary_span(d).and_then(|s| s.label.clone()));
    for d in errors {
        match groups.iter_mut().find(|g| key(g[0]) == key(d)) {
            Some(g) => g.push(d),
            None => groups.push(vec![d]),
        }
    }
    groups
}

fn render_group(out: &mut String, g: &[&Diagnostic]) {
    let first = g[0];
    let mut line = format!("{}[{}] x{} {}", first.level, code_of(first), g.len(), shorten(&first.message));
    if let Some(label) = primary_span(first).and_then(|s| s.label.as_deref()).filter(useful_label) {
        let _ = write!(line, ": {}", shorten(label));
    }
    let _ = writeln!(out, "{}", truncate(&line, 400));
    let mut hint = None;
    for d in g {
        let loc = primary_span(d).map(|s| format!("{}:{}:{}", clean_path(&s.file_name), s.line_start, s.column_start)).unwrap_or_default();
        let fix = d.children.iter().find_map(|c| apply_suggestion(c).map(|f| (c, f)));
        match fix {
            Some((c, f)) => {
                hint.get_or_insert_with(|| format!("{}: {}", c.level, shorten(c.message.trim())));
                let fixed = f.split_once(": ").map_or(f.as_str(), |(_, rest)| rest);
                let _ = writeln!(out, "  {loc} => {fixed}");
            }
            None => {
                let _ = writeln!(out, "  {loc}");
            }
        }
    }
    if let Some(h) = hint {
        let _ = writeln!(out, "  {}", truncate(&h, 300));
    }
}

fn render(out: &mut String, d: &Diagnostic) {
    let code = code_of(d);
    let head = if code.is_empty() { d.level.clone() } else { format!("{}[{}]", d.level, code) };
    let span = primary_span(d);
    let loc = span.map(|s| format!(" {}:{}:{}", clean_path(&s.file_name), s.line_start, s.column_start)).unwrap_or_default();
    let mut line = format!("{head}{loc} {}", shorten(&d.message));
    if let Some(label) = span.and_then(|s| s.label.as_deref()).filter(useful_label) {
        let _ = write!(line, ": {}", shorten(label));
    }
    let _ = writeln!(out, "{}", truncate(&line, 400));

    let primary_file = span.map(|s| s.file_name.as_str()).unwrap_or("");
    for s in d.spans.iter().filter(|s| !s.is_primary && s.label.as_deref().is_some_and(|l| useful_label(&l))).take(2) {
        let at = if s.file_name == primary_file {
            format!("{}", s.line_start)
        } else {
            format!("{}:{}", clean_path(&s.file_name), s.line_start)
        };
        let _ = writeln!(out, "  {at}: {}", shorten(s.label.as_deref().unwrap_or("")));
    }

    let mut shown = 0;
    for child in &d.children {
        if shown >= 2 {
            break;
        }
        if let Some(text) = render_child(child) {
            let _ = writeln!(out, "  {}", truncate(&text, 300));
            shown += 1;
        }
    }
}

fn render_child(c: &Diagnostic) -> Option<String> {
    let msg = c.message.trim();
    if msg.contains("on by default")
        || msg.contains("implied by `-D warnings`")
        || msg.starts_with("to override `-D warnings`")
        || msg.starts_with("for further information visit")
        || msg.contains("this error originates in the macro")
    {
        return None;
    }
    let msg = shorten(&msg.split('\n').map(str::trim).collect::<Vec<_>>().join(" | "));
    if let Some(fixed) = apply_suggestion(c) {
        return Some(format!("{}: {msg} => {fixed}", c.level));
    }
    let at = c.spans.iter().find(|s| s.is_primary).map(|s| format!(" ({}:{})", clean_path(&s.file_name), s.line_start)).unwrap_or_default();
    Some(format!("{}: {msg}{at}", c.level))
}

/// Applies a single-line suggestion to its source line, giving the agent the fixed line.
fn apply_suggestion(c: &Diagnostic) -> Option<String> {
    let parts: Vec<&Span> = c.spans.iter().filter(|s| s.suggested_replacement.is_some()).collect();
    let first = parts.first()?;
    if parts.iter().any(|s| s.line_start != first.line_start || s.line_end != first.line_start || s.file_name != first.file_name) {
        return None;
    }
    let source = &first.text.first()?.text;
    let mut chars: Vec<char> = source.chars().collect();
    let mut sorted = parts.clone();
    sorted.sort_by_key(|s| std::cmp::Reverse(s.column_start));
    let mut grown = 0isize;
    for s in sorted {
        let (start, end) = (s.column_start.saturating_sub(1), s.column_end.saturating_sub(1));
        if start > end || end > chars.len() {
            return None;
        }
        let replacement: Vec<char> = s.suggested_replacement.as_deref().unwrap_or("").chars().collect();
        grown += replacement.len() as isize - (end - start) as isize;
        chars.splice(start..end, replacement);
    }
    // Long lines: show only the edited region with some context.
    const CONTEXT: usize = 30;
    let lo = parts.iter().map(|s| s.column_start.saturating_sub(1)).min()?;
    let hi = (parts.iter().map(|s| s.column_end.saturating_sub(1)).max()? as isize + grown).max(lo as isize) as usize;
    let fixed: String = if chars.len() > 120 {
        let (a, b) = (lo.saturating_sub(CONTEXT), (hi + CONTEXT).min(chars.len()));
        format!("{}{}{}", if a > 0 { "..." } else { "" }, chars[a..b].iter().collect::<String>(), if b < chars.len() { "..." } else { "" })
    } else {
        chars.into_iter().collect()
    };
    Some(format!("{}: `{}`", first.line_start, fixed.trim()))
}

fn primary_span(d: &Diagnostic) -> Option<&Span> {
    d.spans.iter().find(|s| s.is_primary).or_else(|| d.spans.first())
}

fn code_of(d: &Diagnostic) -> &str {
    d.code.as_ref().map(|c| c.code.as_str()).unwrap_or("")
}

/// rustc renders lint names only in a note; put them in the header (`warning[clippy::x]:`) so `log --code` can find them.
fn tag_code(rendered: &str, level: &str, code: &str) -> String {
    let plain = format!("{level}: ");
    match rendered.strip_prefix(&plain) {
        Some(rest) if !code.is_empty() => format!("{level}[{code}]: {rest}"),
        _ => rendered.to_string(),
    }
}

fn is_fixable(d: &Diagnostic) -> bool {
    let has = |d: &Diagnostic| d.spans.iter().any(|s| s.suggestion_applicability.as_deref() == Some("MachineApplicable"));
    has(d) || d.children.iter().any(has)
}

fn clean_path(p: &str) -> String {
    p.replace('\\', "/")
}

static MODULE_PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:[a-z_][a-z0-9_]*::)+([A-Z])").unwrap());

/// Drops module prefixes (`std::fmt::Display` -> `Display`) and elides deep generics in long types.
pub fn shorten(s: &str) -> String {
    let s = MODULE_PREFIX.replace_all(s, "$1");
    s.split('`')
        .enumerate()
        .map(|(i, part)| if i % 2 == 1 && part.len() > 120 { elide_generics(part, 2) } else { part.to_string() })
        .collect::<Vec<_>>()
        .join("`")
}

/// Replaces generic arguments nested deeper than `max_depth` with `..`.
pub fn elide_generics(s: &str, max_depth: usize) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    let mut prev = '\0';
    for ch in s.chars() {
        match ch {
            '<' => {
                depth += 1;
                if depth <= max_depth {
                    out.push(ch);
                } else if depth == max_depth + 1 {
                    out.push_str("<..");
                }
            }
            '>' if prev != '-' && depth > 0 => {
                if depth <= max_depth {
                    out.push(ch);
                } else if depth == max_depth + 1 {
                    out.push('>');
                }
                depth -= 1;
            }
            _ if depth <= max_depth => out.push(ch),
            _ => {}
        }
        prev = ch;
    }
    out
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push_str("...");
    t
}

const PROGRESS_PREFIXES: &[&str] = &[
    "Compiling",
    "Checking",
    "Finished",
    "Downloading",
    "Downloaded",
    "Updating",
    "Locking",
    "Adding",
    "Blocking",
    "Running",
    "Fresh",
    "Building",
    "Documenting",
    "Waiting",
    "Packaging",
    "Fixed",
    "Removing",
    "Unpacking",
    "Doc-tests",
];

/// Drops cargo progress lines and the summary lines that the compact report already covers.
pub fn filter_stderr(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .map(|l| l.trim_end())
        .filter(|l| {
            let t = l.trim_start();
            !t.is_empty()
                && !PROGRESS_PREFIXES.iter().any(|p| t.starts_with(p))
                && !(t.starts_with("warning: `") && t.contains("generated"))
                && !t.starts_with("error: could not compile")
                && !t.starts_with("warning: build failed, waiting")
        })
        .map(str::to_string)
        .collect()
}

static TEST_RESULT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; (\d+) filtered out").unwrap()
});

const TEST_HEAD_LINES: usize = 10;
const TEST_TAIL_LINES: usize = 10;
const TEST_MAX_LINE: usize = 240;

/// One failing test's block, borrowing its lines from the captured output (only head and tail get copied).
#[derive(Debug, Default, PartialEq)]
pub struct TestFailure<'a> {
    pub name: String,
    pub header: &'a str,
    pub lines: Vec<&'a str>,
}

#[derive(Debug, Default, PartialEq)]
pub struct TestSummary {
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
    pub filtered: usize,
    pub failed_names: Vec<String>,
    /// How many of `failed_names` have no `---- name stdout ----` block in `output` (e.g. with `--nocapture`).
    pub names_without_output: usize,
    pub output: Vec<String>,
}

/// `failed tests (N): a, b, ...` capped at 20 names, when some names would otherwise not be visible.
pub fn failed_names_line(t: &TestSummary, output_omitted: bool) -> Option<String> {
    const CAP: usize = 20;
    if t.failed_names.is_empty() || !(output_omitted || t.names_without_output > 0) {
        return None;
    }
    let shown = t.failed_names.iter().take(CAP).cloned().collect::<Vec<_>>().join(", ");
    let more = t.failed_names.len().saturating_sub(CAP);
    let tail = if more > 0 { format!(", ... +{more} more") } else { String::new() };
    Some(format!("failed tests ({}): {shown}{tail}", t.failed_names.len()))
}

fn test_failure_name(header: &str) -> Option<String> {
    let inner = header.strip_prefix("---- ")?.strip_suffix(" ----")?;
    let name = inner.strip_suffix(" stdout").or_else(|| inner.strip_suffix(" stderr")).unwrap_or(inner).trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Extracts each libtest failure block (`---- <name> stdout ----`) from non-JSON stdout lines.
pub fn test_failures<S: AsRef<str>>(lines: &[S]) -> Vec<TestFailure<'_>> {
    let mut out: Vec<TestFailure> = Vec::new();
    let mut current: Option<TestFailure> = None;
    // `--show-output` prints passing tests' blocks under `successes:`; those are not failures.
    let mut in_successes = false;
    for line in lines {
        let line = line.as_ref();
        let marker = line.trim();
        if TEST_RESULT.is_match(line) || marker == "failures:" || marker == "successes:" {
            in_successes = marker == "successes:";
            if let Some(f) = current.take() {
                out.push(f);
            }
            continue;
        }
        if let Some(name) = test_failure_name(line) {
            if let Some(f) = current.take() {
                out.push(f);
            }
            if !in_successes {
                current = Some(TestFailure { name, header: line, lines: Vec::new() });
            }
            continue;
        }
        if let Some(f) = current.as_mut() {
            if line.trim().is_empty() || line.starts_with("note: run with `RUST_BACKTRACE") {
                continue;
            }
            f.lines.push(line);
        }
    }
    if let Some(f) = current.take() {
        out.push(f);
    }
    out
}

/// Formats one failing test block, keeping head + tail lines (so assertion `left:`/`right:` survive)
/// and truncating oversized individual lines.
pub fn format_test_failure(f: &TestFailure, head: usize, tail: usize, max_line: usize, hint: &str) -> Vec<String> {
    let mut out = Vec::new();
    out.push(f.header.to_string());
    if f.lines.len() <= head + tail {
        for l in &f.lines {
            out.push(truncate(l, max_line));
        }
    } else {
        for l in &f.lines[..head] {
            out.push(truncate(l, max_line));
        }
        let omitted = f.lines.len() - head - tail;
        out.push(format!("  ... ({omitted} line(s) omitted; {hint})"));
        for l in &f.lines[f.lines.len() - tail..] {
            out.push(truncate(l, max_line));
        }
    }
    out
}

/// Keeps only failing-test output from libtest's text, plus totals.
pub fn filter_tests(lines: &[String]) -> TestSummary {
    let mut sum = TestSummary::default();
    let mut in_failures_list = false;
    let mut seen = HashSet::new();
    for line in lines {
        if let Some(c) = TEST_RESULT.captures(line) {
            sum.passed += c[2].parse::<usize>().unwrap_or(0);
            sum.failed += c[3].parse::<usize>().unwrap_or(0);
            sum.ignored += c[4].parse::<usize>().unwrap_or(0);
            sum.filtered += c[5].parse::<usize>().unwrap_or(0);
            in_failures_list = false;
            continue;
        }
        if line.trim() == "failures:" {
            in_failures_list = true;
            continue;
        }
        if in_failures_list {
            if test_failure_name(line).is_some() {
                in_failures_list = false;
                continue;
            }
            if let Some(name) = line.strip_prefix("    ").map(str::trim).filter(|s| !s.is_empty())
                && seen.insert(name.to_string())
            {
                sum.failed_names.push(name.to_string());
            }
        }
    }
    let failures = test_failures(lines);
    sum.names_without_output = sum.failed_names.iter().filter(|n| !failures.iter().any(|f| &f.name == *n)).count();
    for f in failures {
        if seen.insert(f.name.clone()) {
            sum.failed_names.push(f.name.clone());
        }
        sum.output.extend(format_test_failure(&f, TEST_HEAD_LINES, TEST_TAIL_LINES, TEST_MAX_LINE, "full output: rust-efficiency log"));
    }
    sum
}

/// Captured output of a cargo invocation.
pub struct Captured {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn cargo_env(cmd: &mut Command) {
    cmd.env("CARGO_TERM_COLOR", "never").env("CARGO_TERM_PROGRESS_WHEN", "never");
    if std::env::var_os("RUST_BACKTRACE").is_none() {
        cmd.env("RUST_BACKTRACE", "0");
    }
}

pub fn run_capture(mut cmd: Command) -> Result<Captured> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().context("failed to start cargo")?;
    let mut stderr_pipe = child.stderr.take().expect("piped");
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });
    let mut out_buf = Vec::new();
    let read = child.stdout.take().expect("piped").read_to_end(&mut out_buf);
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait();
    let stderr = err_thread.join().unwrap_or_default();
    read.context("reading cargo stdout")?;
    let status = status?;
    Ok(Captured { code: status.code().unwrap_or(1), stdout: String::from_utf8_lossy(&out_buf).into_owned(), stderr })
}

/// Puts back the `--` that clap drops when it comes first: `clippy -- -D warnings` parses as `["-D", "warnings"]`,
/// which cargo would read as its own flags. `raw` is the argv after the subcommand, `parsed` what clap returned.
pub fn restore_separator(raw: &[String], parsed: Vec<String>) -> Vec<String> {
    match raw.split_first() {
        Some((first, rest)) if first == "--" && rest == parsed.as_slice() => raw.to_vec(),
        _ => parsed,
    }
}

/// Inserts `--message-format=json` before any `--`, which belongs to the tool cargo runs.
pub fn cargo_args(args: &[String]) -> Vec<String> {
    let split = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let mut v = args[..split].to_vec();
    v.push("--message-format=json".into());
    v.extend_from_slice(&args[split..]);
    v
}

/// Runs `cargo <sub> <args>` and returns the compact text plus cargo's exit code.
pub fn run_compact(sub: &str, args: &[String], opts: &Options) -> Result<(String, i32)> {
    let mut cmd = Command::new("cargo");
    cmd.arg(sub).args(cargo_args(args));
    cargo_env(&mut cmd);
    let cap = run_capture(cmd)?;

    let (diags, other_stdout) = parse(&cap.stdout);
    let report = compact(&diags, opts);
    let stderr_lines = filter_stderr(&cap.stderr);
    let mut out = report.text.clone();

    let tests = (sub == "test").then(|| filter_tests(&other_stdout));
    if let Some(t) = &tests {
        for l in &t.output {
            let _ = writeln!(out, "{l}");
        }
    } else if sub == "run" {
        for l in &other_stdout {
            let _ = writeln!(out, "{l}");
        }
    }
    // Errors cargo reports outside rustc diagnostics (manifest, linker, test-binary failures).
    if cap.code != 0 && report.errors == 0 {
        for l in stderr_lines.iter().take(40) {
            let _ = writeln!(out, "{}", truncate(l, 300));
        }
    }

    let cwd = std::env::current_dir()?;
    let log_dir = log::log_dir(&cwd);
    let explicit_dir = log::cargo_target_dir().is_some();
    let meta = log::Meta {
        command: std::iter::once(format!("cargo {sub}")).chain(args.iter().cloned()).collect::<Vec<_>>().join(" "),
        exit: Some(cap.code),
        root: log::workspace_root(&cwd).display().to_string(),
    };
    let saved = log::save(&log_dir, sub, &meta, &log::body(&report.rendered, &other_stdout.join("\n"), &cap.stderr)).ok();
    let log_hint = saved.as_deref().map(|id| log::command_hint(&log_dir, id, explicit_dir));

    let (mut out, omitted) = apply_budget(&out, opts.max_tokens);
    if omitted > 0 {
        let see = log_hint.as_deref().unwrap_or("rust-efficiency log");
        let _ = writeln!(out, "... {omitted} line(s) omitted (RUST_EFFICIENCY_MAX_TOKENS={}); see {see}", opts.max_tokens);
    }
    if let Some(line) = tests.as_ref().and_then(|t| failed_names_line(t, omitted > 0)) {
        let _ = writeln!(out, "{line}");
    }

    let mut summary = format!("cargo {sub}: ");
    if report.errors == 0 && cap.code == 0 {
        summary.push_str("ok");
    } else if report.errors > 0 {
        let _ = write!(summary, "{} error(s)", report.errors);
    } else {
        summary.push_str("failed");
    }
    if report.warnings > 0 {
        let hidden = report.errors > 0 && !opts.warnings_with_errors;
        let _ = write!(summary, ", {} warning(s){}", report.warnings, if hidden { " hidden" } else { "" });
    }
    if let Some(t) = &tests {
        let _ = write!(summary, "; tests: {} passed, {} failed, {} ignored", t.passed, t.failed, t.ignored);
    }
    if report.duplicates > 0 {
        let _ = write!(summary, "; {} duplicate(s) dropped", report.duplicates);
    }
    // `cargo fix` refuses to run while errors remain.
    if report.fixable > 0 && report.errors == 0 {
        let fix = if sub == "clippy" { "cargo clippy --fix --allow-dirty" } else { "cargo fix --allow-dirty" };
        let _ = write!(summary, "; {} auto-fixable ({fix})", report.fixable);
    }
    if let Some(hint) = log_hint
        && (report.errors + report.warnings > 0 || cap.code != 0 || omitted > 0)
    {
        let _ = write!(summary, "; full log: {hint}");
    }
    out.push_str(&summary);
    out.push('\n');
    Ok((out, cap.code))
}

#[cfg(test)]
mod tests;
