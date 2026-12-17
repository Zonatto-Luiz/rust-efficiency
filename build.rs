//! Embeds the git commit in the version string, so `rust-efficiency --version` and `doctor` can tell builds of one
//! package version apart. Without git, or outside this crate's own checkout (a crates.io tarball, a vendored copy),
//! the version is the plain package version.

use std::path::{Path, PathBuf};
use std::process::Command;

#[allow(dead_code)]
#[path = "src/build_info.rs"]
mod build_info;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).current_dir(dir).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// A path from `git rev-parse --git-path`, which may be relative to `dir`.
fn git_path(dir: &Path, name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(git(dir, &["rev-parse", "--git-path", name])?);
    Some(if p.is_absolute() { p } else { dir.join(p) })
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    // Only this crate's own checkout: `--show-prefix` is empty at the top of the work tree. A tarball unpacked
    // inside some other repository would otherwise report that repository's HEAD.
    let own_checkout = git(&dir, &["rev-parse", "--show-prefix"]).is_none() && git(&dir, &["rev-parse", "--git-dir"]).is_some();
    let commit = own_checkout.then(|| git(&dir, &["rev-parse", "--short=7", "HEAD"])).flatten();
    if commit.is_some() {
        // `--git-path` resolves a worktree's `.git` file: HEAD lives in the worktree's git dir, refs in the common one.
        let mut watch = vec![git_path(&dir, "HEAD")];
        if let Some(reference) = git(&dir, &["symbolic-ref", "-q", "HEAD"]) {
            let file = git_path(&dir, &reference);
            // A packed ref has no file until the next commit writes one: watch its folder instead.
            watch.push(file.filter(|f| f.exists()).or_else(|| git_path(&dir, &reference)?.parent().map(Path::to_path_buf)));
            watch.push(git_path(&dir, "packed-refs"));
        }
        for path in watch.into_iter().flatten().filter(|p| p.exists()) {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    let pkg = std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    println!("cargo:rustc-env=RUST_EFFICIENCY_COMMIT={}", commit.as_deref().unwrap_or(""));
    println!("cargo:rustc-env=RUST_EFFICIENCY_VERSION={}", build_info::version_string(&pkg, commit.as_deref()));
}
