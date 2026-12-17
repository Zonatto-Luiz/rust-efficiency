use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-doctor-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("project")).unwrap();
    dir
}

fn locations(dir: &Path) -> Locations {
    Locations {
        project: dir.join("project"),
        claude_dir: Some(dir.join("home/.claude")),
        copilot_dir: Some(dir.join("home/.copilot")),
        codex_dir: Some(dir.join("home/.codex")),
    }
}

fn tools() -> Tools {
    Tools {
        binary: Some(Binary { path: "/bin/rust-efficiency".into(), version: Some(crate::VERSION.into()), hook_works: true }),
        cargo: Some("cargo 1.0.0".into()),
        rtk: false,
        checkout: None,
    }
}

fn run(dir: &Path, tools: &Tools) -> Doctor {
    doctor(&dir.join("project"), &locations(dir), tools, None)
}

fn get<'a>(d: &'a Doctor, name: &str) -> &'a Check {
    d.checks.iter().find(|c| c.name == name).unwrap()
}

const COPILOT: Agents = Agents { copilot: true, claude: false, codex: false };

#[test]
fn missing_binary_fails_only_when_a_hook_calls_it() {
    let dir = temp_dir("binary");
    let no_binary = Tools { binary: None, ..tools() };
    assert_eq!(get(&run(&dir, &no_binary), "binary").status, Status::Warn);

    init::init(&dir.join("project"), COPILOT, false, false).unwrap();
    let d = run(&dir, &no_binary);
    assert_eq!(get(&d, "binary").status, Status::Fail);
    assert!(d.failed());
    assert_eq!(get(&run(&dir, &tools()), "binary").status, Status::Ok);
}

#[test]
fn stale_or_broken_binary_is_reported() {
    let dir = temp_dir("stale");
    let with = |version: Option<&str>, hook_works| Tools {
        binary: Some(Binary { path: "/bin/rust-efficiency".into(), version: version.map(Into::into), hook_works }),
        ..tools()
    };
    assert_eq!(get(&run(&dir, &with(Some("0.0.1"), true)), "binary").status, Status::Warn);
    assert_eq!(get(&run(&dir, &with(None, true)), "binary").status, Status::Warn);
    assert_eq!(get(&run(&dir, &with(Some(crate::VERSION), false)), "binary").status, Status::Fail);
    assert_eq!(get(&run(&dir, &Tools { cargo: None, ..tools() }), "cargo").status, Status::Fail);
}

#[test]
fn init_drift_uses_the_agents_the_repo_was_initialized_for() {
    let dir = temp_dir("drift");
    let project = dir.join("project");
    let d = run(&dir, &tools());
    assert_eq!(get(&d, "init").status, Status::Warn);
    assert!(get(&d, "init").message.contains("not initialized"));

    init::init(&project, COPILOT, false, false).unwrap();
    let detected = detect_agents(&project);
    assert!(detected.copilot && !detected.claude && !detected.codex);
    let d = run(&dir, &tools());
    assert_eq!(get(&d, "init").status, Status::Ok, "{d:#?}");
    assert_eq!(get(&d, "hooks").status, Status::Ok, "{d:#?}");

    std::fs::write(project.join("AGENTS.md"), "# x\n<!-- rust-efficiency:begin -->\nold\n<!-- rust-efficiency:end -->\n").unwrap();
    let msg = get(&run(&dir, &tools()), "init").message.clone();
    assert!(msg.contains("out of date (copilot): AGENTS.md"), "{msg}");

    let explicit = doctor(&project, &locations(&dir), &tools(), Some(Agents { copilot: true, claude: true, codex: false }));
    assert!(get(&explicit, "init").message.contains(".claude/settings.json"), "{explicit:#?}");
}

#[test]
fn ordinary_target_exclusion_does_not_initialize_copilot() {
    let dir = temp_dir("ordinary-target-exclusion");
    let project = dir.join("project");
    let vscode = project.join(".vscode");
    std::fs::create_dir_all(&vscode).unwrap();
    std::fs::write(vscode.join("settings.json"), r#"{"search.exclude":{"**/target":true}}"#).unwrap();
    let detected = detect_agents(&project);
    assert!(!detected.copilot);
}

#[test]
fn hand_written_files_are_reported_as_skipped() {
    let dir = temp_dir("skipped");
    let project = dir.join("project");
    init::init(&project, COPILOT, false, false).unwrap();
    std::fs::write(project.join(".github/skills/rust-navigate/SKILL.md"), "mine").unwrap();
    let d = run(&dir, &tools());
    assert_eq!(get(&d, "init").status, Status::Warn);
    assert!(get(&d, "init").message.contains("not managed"), "{d:#?}");
}

#[test]
fn hook_registered_twice_for_copilot_is_a_conflict() {
    let dir = temp_dir("twice");
    let project = dir.join("project");
    init::init(&project, Agents { copilot: true, claude: true, codex: false }, false, false).unwrap();
    assert_eq!(get(&run(&dir, &tools()), "hooks").status, Status::Ok);

    std::fs::create_dir_all(project.join(".github/hooks")).unwrap();
    std::fs::write(
        project.join(".github/hooks/rust-efficiency.json"),
        r#"{"version":1,"hooks":{"preToolUse":[{"type":"command","command":"\"C:/bin/rust-efficiency.exe\" hook"}]}}"#,
    )
    .unwrap();
    let d = run(&dir, &tools());
    let hooks = get(&d, "hooks");
    assert_eq!(hooks.status, Status::Warn);
    assert!(hooks.message.contains("copilot runs it 2 times"), "{}", hooks.message);
    assert!(!hooks.message.contains("claude runs"), "{}", hooks.message);
    assert!(!d.failed());
}

#[test]
fn recognizes_own_hook_commands() {
    assert!(is_own_hook("rust-efficiency hook"));
    assert!(is_own_hook("'/usr/local/bin/rust-efficiency' hook"));
    assert!(is_own_hook("C:\\bin\\RUST-EFFICIENCY.EXE hook"));
    assert!(!is_own_hook("rust-efficiency check"));
    assert!(!is_own_hook("rtk hook claude"));
}

#[test]
fn render_lists_fixes_and_totals() {
    let dir = temp_dir("render");
    let out = render(&run(&dir, &Tools { binary: None, ..tools() }));
    assert!(out.contains("warn  binary  `rust-efficiency` is not on PATH"), "{out}");
    assert!(out.contains("fix: `rust-efficiency init`"), "{out}");
    assert!(out.ends_with("1 ok, 4 warn, 0 fail\n"), "{out}");
}

#[test]
fn binary_from_another_commit_than_the_checkout_warns() {
    let dir = temp_dir("source");
    let checkout = |head: Option<&str>| Some(Checkout { path: "/src/rust-efficiency".into(), head: head.map(Into::into) });
    let with = |version: &str, head: Option<&str>| Tools {
        binary: Some(Binary { path: "/bin/rust-efficiency".into(), version: Some(version.into()), hook_works: true }),
        checkout: checkout(head),
        ..tools()
    };
    // No checkout: no source check at all.
    assert!(run(&dir, &tools()).checks.iter().all(|c| c.name != "source"));

    let head = "97a6435f00d1e2b3c4d5e6f708192a3b4c5d6e7f";
    assert_eq!(get(&run(&dir, &with("0.2.1 (97a6435)", Some(head))), "source").status, Status::Ok);

    let stale = run(&dir, &with("0.2.1 (64925e2)", Some(head)));
    let c = get(&stale, "source");
    assert_eq!(c.status, Status::Warn);
    assert!(c.message.contains("64925e2") && c.message.contains("97a6435"), "{}", c.message);
    assert!(c.fix.as_deref().unwrap().contains("cargo install --path"));

    // A binary without an embedded commit (pre-0.2.1, or built without git) cannot be compared.
    let unknown = run(&dir, &with("0.2.0", Some(head)));
    assert_eq!(get(&unknown, "source").status, Status::Warn);
    assert!(get(&unknown, "source").message.contains("no commit"));

    assert_eq!(get(&run(&dir, &with("0.2.1 (97a6435)", None)), "source").status, Status::Warn);
    // Doctor never fails on it: a feature branch build is a warning, not an error.
    assert!(!stale.failed());
}

#[test]
fn own_manifest_is_recognized_by_package_name() {
    assert!(is_own_manifest("[package]\nname = \"rust-efficiency\"\nversion = \"0.2.1\"\n"));
    assert!(!is_own_manifest("[package]\nname = \"my-game\"\n[dependencies]\nrust-efficiency = \"0.2\"\n"));
    assert!(!is_own_manifest("[dependencies]\nname = \"rust-efficiency\"\n"));
    assert!(is_own_manifest(include_str!("../../Cargo.toml")));
}
