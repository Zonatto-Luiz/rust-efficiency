//! End-to-end checks of exit codes that the library tests cannot see.

use std::path::PathBuf;
use std::process::Command;

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rust-efficiency")).args(args).output().unwrap()
}

#[test]
fn uninstall_exits_nonzero_when_it_skips_a_hand_written_file() {
    let root = temp_repo("uninstall-skip");
    let dir = root.to_str().unwrap();
    assert!(run(&["init", dir]).status.success());
    std::fs::write(root.join(".claude/skills/rust-navigate/SKILL.md"), "# My own skill\n").unwrap();

    let out = run(&["uninstall", dir]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("skipped") && stdout.contains("SKILL.md"), "{stdout}");
    assert_eq!(std::fs::read_to_string(root.join(".claude/skills/rust-navigate/SKILL.md")).unwrap(), "# My own skill\n");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn leading_double_dash_reaches_the_tool_not_cargo() {
    // No Cargo.toml here: with the `--` kept, cargo gets past argument parsing and fails on the manifest.
    let dir = temp_repo("dashdash");
    let out = Command::new(env!("CARGO_BIN_EXE_rust-efficiency"))
        .args(["clippy", "--", "-D", "warnings"])
        .current_dir(&dir)
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("unexpected argument"), "{text}");
    assert!(text.contains("Cargo.toml"), "{text}");
}
