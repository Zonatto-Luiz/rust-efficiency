use super::*;

fn temp_repo(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-audit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    dir
}

fn rules(a: &Audit) -> Vec<(&str, &str)> {
    a.findings.iter().map(|f| (f.rule, f.path.as_str())).collect()
}

#[test]
fn flags_size_tests_instructions_and_config() {
    let root = temp_repo("all");
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    std::fs::write(root.join("src/big.rs"), "fn f() {}\n".repeat(30)).unwrap();
    let inline = format!("pub fn a() {{}}\n#[cfg(test)]\nmod tests {{\n{}}}\n", "    #[test] fn t() {}\n".repeat(12));
    std::fs::write(root.join("src/lib.rs"), inline).unwrap();
    std::fs::write(root.join("tests/suite.rs"), "#[test] fn t() {}\n".repeat(40)).unwrap();
    let para = "Always read the plan before starting any work on this repository and follow its rules.";
    std::fs::write(root.join("AGENTS.md"), format!("# A\n\n{para}\n\nRun `cargo build --release`.\n")).unwrap();
    std::fs::write(root.join("CLAUDE.md"), format!("# C\n\n{para}\n\nBaseline: 1 2 3 4 5 6 7 8 9 10 11.\n")).unwrap();
    std::fs::create_dir_all(root.join("reference")).unwrap();
    std::fs::write(root.join(".gitignore"), "/target\n/reference/\n").unwrap();

    let limits = Limits { source_lines: 20, test_module_lines: 5, test_file_lines: 30, instruction_lines: 150, function_lines: 200 };
    let a = audit(&root, &limits);
    let r = rules(&a);
    for expected in [
        ("A01", "src/big.rs"),
        ("A02", "src/lib.rs:2"),
        ("A03", "tests/suite.rs"),
        ("A04", "CLAUDE.md:5"),
        ("A04", "CLAUDE.md"),
        ("A05", ".claude/settings.json"),
        ("A06", ".claude/settings.json"),
        ("A07", "AGENTS.md:5"),
        ("A10", "reference/"),
    ] {
        assert!(r.contains(&expected), "missing {expected:?} in {r:#?}");
    }
    assert!(a.always_loaded_tokens > 0);
}

#[test]
fn numbers_in_code_fences_are_not_baselines() {
    let root = temp_repo("fence");
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    std::fs::write(root.join("AGENTS.md"), "# A\n\n```text\nat=[(1,2,3), (4,5,6), (7,8,9), (10,11,12)]\n```\n").unwrap();
    let a = audit(&root, &Limits::default());
    assert!(!a.findings.iter().any(|f| f.rule == "A04"), "{:#?}", a.findings);
}

#[test]
fn init_clears_config_findings() {
    let root = temp_repo("after-init");
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    crate::init::init(&root, crate::init::Agents { copilot: true, claude: true, codex: false }, false, false).unwrap();
    let a = audit(&root, &Limits::default());
    assert!(!a.findings.iter().any(|f| matches!(f.rule, "A05" | "A06" | "A07")), "{:#?}", a.findings);
}

fn baseline_repo(name: &str) -> std::path::PathBuf {
    let root = temp_repo(name);
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    std::fs::write(root.join("src/big.rs"), "fn f() {}\n".repeat(30)).unwrap();
    std::fs::write(root.join("AGENTS.md"), "# A\n\nRun `cargo build`.\n").unwrap();
    root
}

const SMALL: Limits = Limits { source_lines: 20, test_module_lines: 5, test_file_lines: 30, instruction_lines: 150, function_lines: 200 };

fn snapshot(root: &std::path::Path) -> String {
    serde_json::to_string(&audit(root, &SMALL)).unwrap()
}

#[test]
fn baseline_hides_known_findings_across_line_shifts_and_growth() {
    let root = baseline_repo("known");
    let base = snapshot(&root);
    // Same problems, shifted and grown, but still under the high-severity threshold.
    std::fs::write(root.join("src/big.rs"), "fn f() {}\n".repeat(40)).unwrap();
    std::fs::write(root.join("AGENTS.md"), "# A\n\nIntro.\n\nRun `cargo build`.\n").unwrap();
    let mut a = audit(&root, &SMALL);
    apply_baseline(&mut a, &base).unwrap();
    let repo: Vec<_> = a.findings.iter().filter(|f| !f.is_machine()).collect();
    assert!(repo.is_empty(), "{repo:#?}");
    assert_eq!(regressions(&a), 0);
    assert_eq!(a.baseline.as_ref().unwrap().fixed, 0);
}

#[test]
fn baseline_reports_new_worsened_and_fixed() {
    let root = baseline_repo("new");
    let base = snapshot(&root);
    std::fs::write(root.join("src/big.rs"), "fn f() {}\n".repeat(70)).unwrap();
    std::fs::write(root.join("AGENTS.md"), "# A\n\nRun `cargo build`.\nRun `cargo test`.\n").unwrap();
    std::fs::write(root.join("src/other.rs"), "fn g() {}\n".repeat(25)).unwrap();
    let mut a = audit(&root, &SMALL);
    apply_baseline(&mut a, &base).unwrap();
    let r = rules(&a);
    assert!(r.contains(&("A01", "src/other.rs")), "{r:#?}");
    assert!(r.contains(&("A07", "AGENTS.md:4")), "{r:#?}");
    assert!(!r.contains(&("A07", "AGENTS.md:3")), "{r:#?}");
    let worse = a.findings.iter().find(|f| f.path == "src/big.rs").expect("worsened A01");
    assert_eq!(worse.severity, Severity::High);
    assert!(worse.message.ends_with("(was medium)"), "{}", worse.message);
    assert_eq!(regressions(&a), 3);
    assert!(render(&a).contains("new or worsened"));

    std::fs::remove_file(root.join("src/big.rs")).unwrap();
    std::fs::remove_file(root.join("src/other.rs")).unwrap();
    let mut a = audit(&root, &SMALL);
    apply_baseline(&mut a, &base).unwrap();
    assert_eq!(a.baseline.as_ref().unwrap().fixed, 1);
}

#[test]
fn baseline_without_keys_is_rejected() {
    let mut a = audit(&temp_repo("nokey"), &Limits::default());
    let err = apply_baseline(&mut a, r#"{"findings":[{"rule":"A01","severity":"high","path":"x"}]}"#).unwrap_err();
    assert!(err.to_string().contains("no `key`"), "{err}");
    assert!(apply_baseline(&mut a, "not json").is_err());
}

fn long_fn(name: &str, body_lines: usize) -> String {
    format!("fn {name}() {{\n{}}}\n", "    let _ = 1;\n".repeat(body_lines))
}

#[test]
fn flags_long_functions_but_not_tests() {
    let root = temp_repo("a12");
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    let src = format!(
        "{}\nstruct S;\nimpl S {{\n{}}}\nimpl From<u8> for S {{ fn from(_: u8) -> S {{\n{}S }} }}\nimpl From<u16> for S {{ fn from(_: u16) -> S {{ S }} }}\n#[cfg(test)]\nmod tests {{\n{}}}\n",
        long_fn("short", 3),
        long_fn("big", 12),
        "    let _ = 1;\n".repeat(12),
        long_fn("long_test", 12),
    );
    std::fs::write(root.join("src/lib.rs"), src).unwrap();
    let limits = Limits { function_lines: 10, test_module_lines: 100, ..SMALL };
    let a = audit(&root, &limits);
    let a12: Vec<_> = a.findings.iter().filter(|f| f.rule == "A12").collect();
    assert_eq!(a12.len(), 2, "{a12:#?}");
    assert!(a12.iter().any(|f| f.key == "A12 src/lib.rs S::big" && f.path == "src/lib.rs:9"), "{a12:#?}");
    assert!(a12.iter().any(|f| f.key == "A12 src/lib.rs S::from (impl From<u8> for S)"), "{a12:#?}");
    assert!(a12.iter().all(|f| f.severity == Severity::Medium));
    let a = audit(&root, &Limits { function_lines: 4, ..limits });
    assert!(a.findings.iter().any(|f| f.rule == "A12" && f.severity == Severity::High));
}

#[test]
fn skips_claude_worktrees_in_source_and_data_checks() {
    let root = temp_repo("worktrees");
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    let wt = root.join(".claude/worktrees/branch-a");
    std::fs::create_dir_all(wt.join("src")).unwrap();
    std::fs::write(wt.join("src/big.rs"), "fn f() {}\n".repeat(30)).unwrap();
    std::fs::write(wt.join("dump.jsonl"), "x".repeat(300 * 1024)).unwrap();

    let a = audit(&root, &SMALL);
    assert!(!a.findings.iter().any(|f| f.path.contains(".claude/worktrees")), "{:#?}", a.findings);
}
