//! `verify`: run check/test on the smallest cargo scope that covers the uncommitted (or since-`--base`) changes.
//!
//! Changed files come from git; packages and their path dependencies from `cargo metadata --no-deps`.
//! A changed file selects the workspace member that contains it, plus every member that depends on it,
//! transitively. Anything the mapping can't vouch for widens the scope to `--workspace`.

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde_json::Value;

use crate::diag;

/// Glob matcher for workspace-relative paths (`*`, `**`, `?`, trailing `/` for directories).
#[derive(Debug, Clone)]
pub struct Glob {
    pub pattern: String,
    re: Regex,
}

impl Glob {
    pub fn new(pattern: &str) -> Result<Self> {
        let mut norm = pattern.trim().replace('\\', "/");
        while let Some(rest) = norm.strip_prefix("./").or_else(|| norm.strip_prefix('/')) {
            norm = rest.to_string();
        }
        if norm.is_empty() {
            bail!("empty glob pattern in verify metadata");
        }
        if norm.ends_with('/') {
            norm.push_str("**");
        }
        let chars: Vec<char> = norm.chars().collect();
        let mut rx = String::from("^");
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '*' && chars.get(i + 1) == Some(&'*') {
                if chars.get(i + 2) == Some(&'/') {
                    rx.push_str("(?:.*/)?");
                    i += 3;
                } else {
                    rx.push_str(".*");
                    i += 2;
                }
            } else if chars[i] == '*' {
                rx.push_str("[^/]*");
                i += 1;
            } else if chars[i] == '?' {
                rx.push_str("[^/]");
                i += 1;
            } else {
                rx.push_str(&regex::escape(&chars[i].to_string()));
                i += 1;
            }
        }
        rx.push('$');
        let re = Regex::new(&rx).with_context(|| format!("compiling glob {pattern:?}"))?;
        Ok(Self { pattern: pattern.to_string(), re })
    }

    pub fn is_match(&self, rel: &Path) -> bool {
        let s = rel.to_string_lossy().replace('\\', "/");
        self.re.is_match(&s)
    }
}

/// Optional `[workspace.metadata.rust-efficiency.verify]` (or `[package.metadata.rust-efficiency.verify]`) settings.
#[derive(Debug, Default, Clone)]
pub struct Config {
    /// Default cargo args prepended to every step (e.g. `["--release"]`).
    pub args: Vec<String>,
    /// Default steps when `--steps` is not passed on the CLI.
    pub steps: Vec<String>,
    /// Workspace-relative globs ignored by `--affected` (never widen).
    pub ignore: Vec<Glob>,
    /// Workspace-relative globs mapped to workspace member names.
    pub map: Vec<(Glob, Vec<String>)>,
    /// Reject empty verification scopes (exit non-zero when no checks or tests execute).
    pub strict: bool,
}

impl Config {
    fn is_ignored(&self, rel: &Path) -> bool {
        self.ignore.iter().any(|g| g.is_match(rel))
    }

    fn mapped_packages(&self, rel: &Path) -> Vec<&str> {
        let mut out = Vec::new();
        for (glob, pkgs) in &self.map {
            if glob.is_match(rel) {
                out.extend(pkgs.iter().map(String::as_str));
            }
        }
        out
    }
}

/// A workspace member: its directory and the directories of its path dependencies (any kind).
#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub dir: PathBuf,
    pub path_deps: Vec<PathBuf>,
}

/// What `cargo metadata --no-deps` says about the workspace.
#[derive(Debug, Clone)]
pub struct Workspace {
    pub root: PathBuf,
    /// Build output; changes under it are never sources.
    pub target: Option<PathBuf>,
    pub packages: Vec<Package>,
    pub config: Config,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Scope {
    /// Why the scope is the whole workspace; empty when it is narrowed to `packages`.
    pub widened: Vec<String>,
    /// Members containing (or path-depending on) a changed file.
    pub changed: BTreeSet<String>,
    /// Members that only depend on a changed member.
    pub dependents: BTreeSet<String>,
    /// Changed files that can't affect a build (outside the workspace, dot-directories, docs outside packages).
    pub ignored: usize,
    pub files: usize,
}

impl Scope {
    pub fn is_workspace(&self) -> bool {
        !self.widened.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        !self.is_workspace() && self.changed.is_empty()
    }

    /// Cargo package selection: `--workspace` or `-p <name>` per affected member.
    pub fn cargo_args(&self) -> Vec<String> {
        if self.is_workspace() {
            return vec!["--workspace".into()];
        }
        self.changed.iter().chain(&self.dependents).flat_map(|p| ["-p".to_string(), p.clone()]).collect()
    }
}

/// Files at the workspace root whose change can affect every member.
fn is_workspace_wide(rel: &Path) -> bool {
    let mut comps = rel.components();
    let first = comps.next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
    let top_level_file = comps.next().is_none();
    first == ".cargo"
        || (top_level_file
            && (matches!(first.as_str(), "Cargo.toml" | "Cargo.lock" | "clippy.toml" | ".clippy.toml")
                || first.starts_with("rust-toolchain")))
}

/// Well-known non-build dot-directories (VCS, CI, editor, agent config).
/// Unknown dot-directories (e.g. `.sqlx`, `.assets`) are NOT ignored so build scripts and asset pipelines aren't missed.
const NON_BUILD_DOT_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".jj",
    ".github",
    ".gitlab",
    ".circleci",
    ".buildkite",
    ".azure-pipelines",
    ".forgejo",
    ".gitea",
    ".vscode",
    ".idea",
    ".fleet",
    ".zed",
    ".devcontainer",
    ".claude",
    ".agents",
    ".copilot",
    ".codex",
    ".cursor",
    ".windsurf",
    ".aider",
    ".gemini",
];

/// Returns true only when `rel` lives under a known non-build dot-directory.
fn is_non_build_dot_dir(rel: &Path) -> bool {
    let comps: Vec<_> = rel.components().collect();
    comps.len() > 1
        && comps[..comps.len() - 1].iter().any(|c| {
            matches!(c, std::path::Component::Normal(n) if NON_BUILD_DOT_DIRS.iter().any(|d| n.to_string_lossy().eq_ignore_ascii_case(d)))
        })
}

/// Well-known non-build root dotfiles; unknown dotfiles (e.g. `.env`, `.sqlx-data.json`) widen instead of being ignored.
const NON_BUILD_ROOT_DOTFILES: &[&str] =
    &[".gitignore", ".gitattributes", ".gitmodules", ".editorconfig", ".dockerignore", ".npmignore", ".ds_store"];

/// Docs and licenses at the workspace level (outside every package) that don't feed a build.
/// Plain `.txt` files and markdown under non-`docs/` directories (e.g. `content/`, `assets/`) are NOT auto-ignored
/// because build scripts and asset generators can depend on them.
fn is_doc(rel: &Path) -> bool {
    let name = rel.file_name().map(|n| n.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    let ext = rel.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if rel.components().count() == 1 {
        return matches!(ext.as_str(), "md" | "adoc" | "rst")
            || [
                "LICENSE",
                "LICENCE",
                "COPYING",
                "README",
                "CHANGELOG",
                "NOTICE",
                "AUTHORS",
                "CONTRIBUTING",
                "SECURITY",
                "CODE_OF_CONDUCT",
            ]
            .iter()
            .any(|p| name.starts_with(p))
            || NON_BUILD_ROOT_DOTFILES.contains(&lower.as_str());
    }
    let under_docs =
        matches!(rel.components().next(), Some(std::path::Component::Normal(n)) if n.to_string_lossy().eq_ignore_ascii_case("docs"));
    under_docs && matches!(ext.as_str(), "md" | "adoc" | "rst")
}

/// Picks the members a set of changed files (absolute paths) affects.
pub fn plan(ws: &Workspace, files: &[PathBuf]) -> Scope {
    let (root, packages) = (&ws.root, &ws.packages);
    let mut scope = Scope { files: files.len(), ..Scope::default() };
    let mut names = HashSet::new();
    for p in packages {
        if !names.insert(p.name.as_str()) {
            scope.widened.push(format!("two members are named {}", p.name));
        }
    }
    let mut direct: BTreeSet<usize> = BTreeSet::new();
    for file in files {
        if ws.target.as_ref().is_some_and(|t| file.starts_with(t)) {
            scope.ignored += 1;
            continue;
        }
        let rel = file.strip_prefix(root).ok();
        if let Some(rel) = rel {
            if is_workspace_wide(rel) {
                scope.widened.push(format!("{} changed", rel.display()));
                continue;
            }
            if ws.config.is_ignored(rel) {
                scope.ignored += 1;
                continue;
            }
        }

        // Explicit `verify.map` takes precedence over automatic ignores and is combined
        // additively with package ownership / path dependencies so cross-crate asset
        // pipelines can trigger additional affected crates.
        let mut matched = false;
        if let Some(rel) = rel {
            let mapped = ws.config.mapped_packages(rel);
            if !mapped.is_empty() {
                matched = true;
                for pkg_name in mapped {
                    if let Some(i) = packages.iter().position(|p| p.name == pkg_name) {
                        direct.insert(i);
                    } else {
                        scope.widened.push(format!("verify.map for {} names unknown package {pkg_name}", rel.display()));
                    }
                }
            }
        }
        if !matched && rel.is_some_and(is_non_build_dot_dir) {
            scope.ignored += 1;
            continue;
        }

        let owner = packages.iter().enumerate().filter(|(_, p)| file.starts_with(&p.dir)).max_by_key(|(_, p)| p.dir.components().count());
        if let Some((i, _)) = owner {
            direct.insert(i);
            matched = true;
        } else {
            let users: Vec<usize> =
                packages.iter().enumerate().filter(|(_, p)| p.path_deps.iter().any(|d| file.starts_with(d))).map(|(i, _)| i).collect();
            if !users.is_empty() {
                direct.extend(users);
                matched = true;
            }
        }
        if matched {
            continue;
        }

        if rel.is_none_or(is_doc) {
            scope.ignored += 1;
        } else {
            scope.widened.push(format!("{} is outside every package", rel.unwrap_or(file).display()));
        }
    }

    let mut affected = direct.clone();
    let mut queue: Vec<usize> = direct.iter().copied().collect();
    while let Some(i) = queue.pop() {
        for (j, p) in packages.iter().enumerate() {
            if !affected.contains(&j) && p.path_deps.iter().any(|d| d == &packages[i].dir) {
                affected.insert(j);
                queue.push(j);
            }
        }
    }
    if packages.len() > 1 && affected.len() == packages.len() && scope.widened.is_empty() {
        scope.widened.push("every member is affected".into());
    }
    for i in affected {
        let set = if direct.contains(&i) { &mut scope.changed } else { &mut scope.dependents };
        set.insert(packages[i].name.clone());
    }
    scope
}

fn parse_string_list(v: &Value, field: &str) -> Result<Vec<String>> {
    let arr = v.as_array().with_context(|| format!("metadata.rust-efficiency.verify.{field} must be an array of strings"))?;
    arr.iter()
        .map(|item| {
            item.as_str().map(str::to_string).with_context(|| format!("metadata.rust-efficiency.verify.{field} entries must be strings"))
        })
        .collect()
}

fn parse_config(v: &Value) -> Result<Config> {
    if v.is_null() {
        return Ok(Config::default());
    }
    let obj = v.as_object().context("metadata.rust-efficiency.verify must be a table")?;
    let mut cfg = Config::default();
    if let Some(args) = obj.get("args") {
        cfg.args = parse_string_list(args, "args")?;
    }
    if let Some(steps) = obj.get("steps") {
        let raw = parse_string_list(steps, "steps")?;
        validate_steps(&raw)?;
        cfg.steps = raw;
    }
    if let Some(ignore) = obj.get("ignore") {
        for pat in parse_string_list(ignore, "ignore")? {
            cfg.ignore.push(Glob::new(&pat)?);
        }
    }
    if let Some(map) = obj.get("map") {
        let table = map.as_object().context("metadata.rust-efficiency.verify.map must be a table")?;
        for (pat, target) in table {
            let pkgs = match target {
                Value::String(s) => vec![s.clone()],
                Value::Array(arr) => arr
                    .iter()
                    .map(|x| x.as_str().map(str::to_string).context("metadata.rust-efficiency.verify.map package names must be strings"))
                    .collect::<Result<Vec<_>>>()?,
                _ => bail!("metadata.rust-efficiency.verify.map.{pat:?} must be a string or array of strings"),
            };
            cfg.map.push((Glob::new(pat)?, pkgs));
        }
    }
    if let Some(strict) = obj.get("strict") {
        cfg.strict = strict.as_bool().context("metadata.rust-efficiency.verify.strict must be a boolean")?;
    }
    Ok(cfg)
}

/// Workspace root, target directory, members and optional verify config from `cargo metadata --no-deps` output.
pub fn parse_metadata(json: &str) -> Result<Workspace> {
    let v: Value = serde_json::from_str(json).context("parsing cargo metadata")?;
    let root = canon(Path::new(v["workspace_root"].as_str().context("cargo metadata: no workspace_root")?));
    let members: BTreeSet<&str> = v["workspace_members"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let mut packages = Vec::new();
    let mut pkg_verify_meta: Option<&Value> = None;
    for p in v["packages"].as_array().into_iter().flatten() {
        if !members.contains(p["id"].as_str().unwrap_or("")) {
            continue;
        }
        let manifest = Path::new(p["manifest_path"].as_str().context("cargo metadata: no manifest_path")?);
        let dir = canon(manifest.parent().unwrap_or(manifest));
        if dir == root {
            let m = &p["metadata"]["rust-efficiency"]["verify"];
            if !m.is_null() {
                pkg_verify_meta = Some(m);
            }
        }
        packages.push(Package {
            name: p["name"].as_str().unwrap_or("").to_string(),
            dir,
            path_deps: p["dependencies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d["path"].as_str())
                .map(|d| canon(Path::new(d)))
                .collect(),
        });
    }
    let ws_meta = &v["metadata"]["rust-efficiency"]["verify"];
    let config = if !ws_meta.is_null() {
        parse_config(ws_meta)?
    } else if let Some(m) = pkg_verify_meta {
        parse_config(m)?
    } else {
        Config::default()
    };
    let target = v["target_directory"].as_str().map(|t| canon(Path::new(t)));
    Ok(Workspace { root, target, packages, config })
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().context("running git")?;
    if !out.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Files changed in the working tree (staged, unstaged, untracked) relative to `base`'s merge-base with HEAD.
pub fn changed_files(dir: &Path, base: &str) -> Result<Vec<PathBuf>> {
    let top = canon(Path::new(git(dir, &["rev-parse", "--show-toplevel"])?.trim()));
    let rev = if base == "HEAD" { "HEAD".to_string() } else { git(&top, &["merge-base", base, "HEAD"])?.trim().to_string() };
    let diff = git(&top, &["diff", "--name-only", "--no-renames", "-z", &rev])?;
    let untracked = git(&top, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let set: BTreeSet<&str> = diff.split('\0').chain(untracked.split('\0')).filter(|s| !s.is_empty()).collect();
    Ok(set.into_iter().map(|f| top.join(f)).collect())
}

fn metadata() -> Result<Workspace> {
    let out = Command::new("cargo").args(["metadata", "--format-version", "1", "--no-deps"]).output().context("running cargo metadata")?;
    if !out.status.success() {
        bail!("cargo metadata: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    parse_metadata(&String::from_utf8_lossy(&out.stdout))
}

/// Loads scope and optional repo verify config from `cargo metadata --no-deps`.
pub fn load(affected: bool, base: &str) -> Result<(Scope, Config)> {
    if !affected {
        let ws = metadata()?;
        return Ok((Scope { widened: vec!["no --affected".into()], ..Scope::default() }, ws.config));
    }
    let ws = metadata()?;
    let scope = match changed_files(&ws.root, base) {
        Ok(files) => plan(&ws, &files),
        Err(e) => Scope { widened: vec![format!("{e:#}")], ..Scope::default() },
    };
    Ok((scope, ws.config))
}

/// The scope for this run: narrowed from git changes with `affected`, else the whole workspace.
pub fn scope(affected: bool, base: &str) -> Result<Scope> {
    Ok(load(affected, base)?.0)
}

/// Merges repo default `verify.args` with CLI args, preserving `--` and avoiding duplicate cargo boolean flags.
pub fn merge_args(config_args: &[String], cli_args: &[String]) -> Vec<String> {
    const BOOL_FLAGS: &[&str] = &[
        "--release",
        "--all-targets",
        "--all-features",
        "--no-default-features",
        "--locked",
        "--offline",
        "--frozen",
        "--lib",
        "--bins",
        "--tests",
        "--benches",
        "--examples",
        "--doc",
    ];
    fn split(v: &[String]) -> (&[String], &[String]) {
        match v.iter().position(|a| a == "--") {
            Some(i) => (&v[..i], &v[i + 1..]),
            None => (v, &[]),
        }
    }
    let (cfg_cargo, cfg_tool) = split(config_args);
    let (cli_cargo, cli_tool) = split(cli_args);
    let mut out: Vec<String> = cfg_cargo.to_vec();
    for a in cli_cargo {
        if BOOL_FLAGS.contains(&a.as_str()) && out.iter().any(|x| x == a) {
            continue;
        }
        out.push(a.clone());
    }
    if !cfg_tool.is_empty() || !cli_tool.is_empty() {
        out.push("--".into());
        out.extend_from_slice(cfg_tool);
        out.extend_from_slice(cli_tool);
    }
    out
}

/// Short description of the scope (plus a `--base` hint on a clean working tree against `HEAD`).
pub fn describe(scope: &Scope, base: &str) -> String {
    let mut s = String::from("verify: ");
    if scope.is_empty() {
        let _ = write!(s, "skipped (no tests executed; {} changed file(s) since {base}", scope.files);
        if scope.ignored > 0 {
            let _ = write!(s, ", {} ignored", scope.ignored);
        }
        s.push(')');
        if scope.files == 0 && base == "HEAD" {
            s.push_str("\nhint: working tree is clean; pass --base <ref> to verify committed branch changes");
        }
        return s;
    }
    s.push_str(&scope.cargo_args().join(" "));
    let mut why = Vec::new();
    if scope.is_workspace() {
        let mut w = scope.widened.clone();
        let more = w.len().saturating_sub(3);
        w.truncate(3);
        why.push(format!("widened: {}{}", w.join("; "), if more > 0 { format!("; {more} more") } else { String::new() }));
    } else {
        why.push(format!("changed: {}", scope.changed.iter().cloned().collect::<Vec<_>>().join(", ")));
        if !scope.dependents.is_empty() {
            why.push(format!("dependents: {}", scope.dependents.iter().cloned().collect::<Vec<_>>().join(", ")));
        }
    }
    if scope.files > 0 {
        why.push(format!("{} file(s) since {base}", scope.files));
    }
    let _ = write!(s, " ({})", why.join("; "));
    s
}

fn validate_steps(steps: &[String]) -> Result<()> {
    if let Some(bad) = steps.iter().find(|x| !["check", "build", "clippy", "test"].contains(&x.as_str())) {
        bail!("unknown step {bad:?}; expected check, build, clippy or test");
    }
    if steps.is_empty() {
        bail!("--steps is empty");
    }
    Ok(())
}

/// Parses `--steps`: a comma list of check, build, clippy, test.
pub fn parse_steps(s: &str) -> Result<Vec<String>> {
    let steps: Vec<String> = s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
    validate_steps(&steps)?;
    Ok(steps)
}

/// Runs each step on the scope, stopping at the first failure. Returns the text and that step's exit code.
/// When `strict` is true and `scope.is_empty()`, exits with code 1 instead of reporting success without running tests.
pub fn run(
    scope: &Scope,
    base: &str,
    steps: &[String],
    extra: &[String],
    plan_only: bool,
    strict: bool,
    opts: &diag::Options,
) -> Result<(String, i32)> {
    let mut out = describe(scope, base);
    if !extra.is_empty() && !scope.is_empty() {
        let _ = write!(out, " [cargo args: {}]", extra.join(" "));
    }
    out.push('\n');
    if scope.is_empty() {
        if strict {
            out.push_str("error: no tests executed (--strict rejects an empty verification scope)\n");
            return Ok((out, 1));
        }
        return Ok((out, 0));
    }
    for step in steps {
        let mut args = scope.cargo_args();
        args.extend_from_slice(extra);
        if plan_only {
            let _ = writeln!(out, "would run: rust-efficiency {step} {}", args.join(" "));
            continue;
        }
        let (text, code) = diag::run_compact(step, &args, opts)?;
        out.push_str(&text);
        if code != 0 {
            return Ok((out, code));
        }
    }
    Ok((out, 0))
}

#[cfg(test)]
mod tests;
