//! The version string that names a build: `0.2.1 (97a6435)` from a git checkout, `0.2.1` otherwise.
//!
//! `build.rs` includes this file with `#[path]`, so it must not depend on anything outside `std`.

/// `pkg`, followed by ` (<commit>)` when the build knows its commit.
pub fn version_string(pkg: &str, commit: Option<&str>) -> String {
    match commit.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => format!("{pkg} ({c})"),
        None => pkg.to_string(),
    }
}

/// The commit in a version string from [`version_string`] (or `rust-efficiency --version` output), if it has one.
pub fn commit_of(version: &str) -> Option<&str> {
    let inner = version.trim().strip_suffix(')')?;
    let commit = &inner[inner.rfind('(')? + 1..];
    (commit.len() >= 4 && commit.chars().all(|c| c.is_ascii_hexdigit())).then_some(commit)
}

/// Whether the checkout's HEAD (a full or short hash) is the build's `commit`.
pub fn same_commit(head: &str, commit: &str) -> bool {
    let (head, commit) = (head.trim().to_ascii_lowercase(), commit.trim().to_ascii_lowercase());
    !head.is_empty() && !commit.is_empty() && (head.starts_with(&commit) || commit.starts_with(&head))
}

// An explicit path, because `build.rs` also includes this file: rustfmt then resolves a bare `mod tests;`
// relative to `build.rs` (to `src/tests.rs`) and fails.
#[cfg(test)]
#[path = "build_info/tests.rs"]
mod tests;
