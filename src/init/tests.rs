use super::*;

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-init-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const ALL: Agents = Agents { copilot: true, claude: true, codex: true };

#[test]
fn second_run_changes_nothing() {
    let root = temp_repo("idempotent");
    std::fs::write(root.join("AGENTS.md"), "# Project\n\nOwn rules.\n").unwrap();
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(root.join(".claude/settings.json"), r#"{"enabledPlugins":{"x":false},"permissions":{"deny":["Read(./secrets/**)"]}}"#)
        .unwrap();

    let first = init(&root, ALL, false, false).unwrap();
    assert!(first.iter().any(|c| c.action == Action::Create));
    let second = init(&root, ALL, false, false).unwrap();
    assert!(second.iter().all(|c| c.action == Action::Unchanged), "{second:#?}");

    let agents = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(agents.starts_with("# Project\n\nOwn rules.\n\n<!-- rust-efficiency:begin"));
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["enabledPlugins"]["x"], false);
    assert_eq!(settings["permissions"]["deny"], json!(["Read(./secrets/**)", "Read(./target/**)"]));
    assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert!(root.join(".agents/skills/rust-fix-build/SKILL.md").is_file());
    assert!(!root.join(".github/hooks/rust-efficiency.json").exists());
}

#[test]
fn dry_run_writes_nothing() {
    let root = temp_repo("dry");
    let changes = init(&root, ALL, true, false).unwrap();
    assert!(changes.iter().all(|c| c.action == Action::Create));
    assert!(!root.join("AGENTS.md").exists());
}

#[test]
fn never_overwrites_hand_written_files() {
    let root = temp_repo("owned");
    std::fs::create_dir_all(root.join(".github/skills/rust-fix-build")).unwrap();
    std::fs::write(root.join(".github/skills/rust-fix-build/SKILL.md"), "mine").unwrap();
    std::fs::create_dir_all(root.join(".vscode")).unwrap();
    std::fs::write(root.join(".vscode/settings.json"), "{ // comment\n}").unwrap();
    let changes = init(&root, Agents { copilot: true, claude: false, codex: false }, false, false).unwrap();
    let skipped: Vec<_> = changes.iter().filter(|c| matches!(c.action, Action::Skipped(_))).map(|c| c.path.clone()).collect();
    assert_eq!(skipped, vec![PathBuf::from(".vscode/settings.json"), PathBuf::from(".github/skills/rust-fix-build/SKILL.md")]);
    assert_eq!(std::fs::read_to_string(root.join(".github/skills/rust-fix-build/SKILL.md")).unwrap(), "mine");
    assert!(root.join(".github/hooks/rust-efficiency.json").is_file());
    assert!(root.join(".github/skills/rust-navigate/SKILL.md").is_file());
}

#[test]
fn only_read_only_commands_are_pre_approved_by_default() {
    let allowed = |allow_exec: bool| {
        let root = temp_repo(if allow_exec { "exec" } else { "noexec" });
        init(&root, ALL, false, allow_exec).unwrap();
        let s: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
        (
            s["permissions"]["allow"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect::<Vec<_>>(),
            exec_grants(&root),
        )
    };
    let (allow, grants) = allowed(false);
    assert!(allow.contains(&"Bash(rust-efficiency log *)".to_string()), "{allow:?}");
    assert!(
        !allow.iter().any(|r| ["check", "build", "clippy", "test", "verify"].iter().any(|s| r.contains(&format!("rust-efficiency {s} ")))),
        "{allow:?}"
    );
    assert!(grants.is_empty(), "{grants:?}");

    let (allow, grants) = allowed(true);
    assert!(allow.contains(&"PowerShell(rust-efficiency test *)".to_string()), "{allow:?}");
    assert!(allow.contains(&"PowerShell(rust-efficiency verify *)".to_string()), "{allow:?}");
    assert_eq!(grants.len(), 10, "{grants:?}");
}

#[test]
fn existing_exec_grants_are_kept_and_reported() {
    let root = temp_repo("grants");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    let rules = r#"{"permissions":{"allow":["Bash(rust-efficiency build *)","Bash(rust-efficiency:*)","Bash(rust-efficiency map *)","Bash(cargo test *)"]}}"#;
    std::fs::write(root.join(".claude/settings.local.json"), rules).unwrap();
    std::fs::write(root.join(".claude/settings.json"), rules).unwrap();
    init(&root, ALL, false, false).unwrap();
    let grants = exec_grants(&root);
    assert_eq!(grants.len(), 4, "{grants:?}");
    assert!(grants.contains(&".claude/settings.local.json: Bash(rust-efficiency:*)".to_string()));
    assert!(std::fs::read_to_string(root.join(".claude/settings.json")).unwrap().contains("rust-efficiency build *"));
}

#[test]
fn block_is_replaced_in_place() {
    let old = "a\n<!-- rust-efficiency:begin -->\nold\n<!-- rust-efficiency:end -->\nb\n";
    let new = upsert_block(Some(old), "<!-- rust-efficiency:begin -->\nnew\n<!-- rust-efficiency:end -->\n");
    assert_eq!(new, "a\n<!-- rust-efficiency:begin -->\nnew\n<!-- rust-efficiency:end -->\nb\n");
}

#[test]
fn init_does_not_deny_claude_worktrees() {
    let root = temp_repo("worktrees-allowed");
    std::fs::create_dir_all(root.join(".claude/worktrees/feature-a")).unwrap();
    init(&root, ALL, false, false).unwrap();
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["permissions"]["deny"], json!(["Read(./target/**)"]));
}

#[test]
fn migration_keeps_copilot_files_whose_claude_replacement_is_skipped() {
    let root = temp_repo("migrate-skipped");
    init(&root, Agents { copilot: true, claude: false, codex: false }, false, false).unwrap();
    std::fs::create_dir_all(root.join(".claude/skills/rust-fix-build")).unwrap();
    std::fs::write(root.join(".claude/skills/rust-fix-build/SKILL.md"), "hand-written").unwrap();
    std::fs::write(root.join(".claude/settings.json"), "{ // jsonc\n}").unwrap();

    init(&root, Agents { copilot: true, claude: true, codex: false }, false, false).unwrap();
    assert!(root.join(".github/skills/rust-fix-build/SKILL.md").is_file());
    assert!(root.join(".github/hooks/rust-efficiency.json").is_file());
    assert!(!root.join(".github/skills/rust-navigate/SKILL.md").exists());
    assert!(!root.join(".github/instructions/rust.instructions.md").exists());
}

#[test]
fn upgrading_from_copilot_to_copilot_and_claude_removes_duplicate_hook_and_skills() {
    let root = temp_repo("migrate-copilot-claude");
    let copilot_only = Agents { copilot: true, claude: false, codex: false };
    init(&root, copilot_only, false, false).unwrap();
    assert!(root.join(".github/hooks/rust-efficiency.json").is_file());
    assert!(root.join(".github/skills/rust-fix-build/SKILL.md").is_file());
    assert!(root.join(".github/skills/rust-navigate/SKILL.md").is_file());

    // Now install for both Copilot and Claude: obsolete Copilot hook and managed skills are removed.
    let both = Agents { copilot: true, claude: true, codex: false };
    let changes = init(&root, both, false, false).unwrap();
    assert!(
        changes.iter().any(|c| c.path == Path::new(".github/hooks/rust-efficiency.json") && c.action == Action::Remove),
        "{changes:#?}"
    );
    assert!(
        changes.iter().any(|c| c.path == Path::new(".github/skills/rust-fix-build/SKILL.md") && c.action == Action::Remove),
        "{changes:#?}"
    );
    assert!(!root.join(".github/hooks/rust-efficiency.json").exists());
    assert!(!root.join(".github/skills/rust-fix-build/SKILL.md").exists());
    assert!(!root.join(".github/skills/rust-navigate/SKILL.md").exists());
    assert!(root.join(".claude/settings.json").is_file());
    assert!(root.join(".claude/skills/rust-fix-build/SKILL.md").is_file());

    // Re-running is idempotent.
    let again = init(&root, both, false, false).unwrap();
    assert!(again.iter().all(|c| c.action == Action::Unchanged), "{again:#?}");
}

#[test]
fn exec_grants_recognize_colon_wildcards() {
    assert!(is_exec_grant("Bash(rust-efficiency check:*)"));
    assert!(is_exec_grant("PowerShell(rust-efficiency test:*)"));
    assert!(is_exec_grant("Bash(rust-efficiency test*)"));
}

#[test]
fn revoke_exec_removes_exec_grants_while_keeping_read_only_and_user_rules() {
    let root = temp_repo("revoke-exec");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    let local = r#"{"permissions":{"allow":["Bash(rust-efficiency:*)","Bash(cargo test *)"]}}"#;
    std::fs::write(root.join(".claude/settings.local.json"), local).unwrap();

    init(&root, ALL, false, true).unwrap();
    assert!(!exec_grants(&root).is_empty());

    let changes = init_with_options(&root, ALL, InitOptions { dry_run: false, allow_exec: false, revoke_exec: true }).unwrap();
    assert!(changes.iter().any(|c| c.path == Path::new(".claude/settings.json") && c.action == Action::Update));
    assert!(changes.iter().any(|c| c.path == Path::new(".claude/settings.local.json") && c.action == Action::Update));
    assert!(exec_grants(&root).is_empty(), "{:?}", exec_grants(&root));

    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    let allow: Vec<&str> = settings["permissions"]["allow"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(allow.contains(&"Bash(rust-efficiency map *)"));
    let local_val: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.local.json")).unwrap()).unwrap();
    assert_eq!(local_val["permissions"]["allow"], json!(["Bash(cargo test *)"]));
}

#[test]
fn uninstall_removes_managed_artifacts_and_preserves_user_content() {
    let root = temp_repo("uninstall");
    std::fs::write(root.join("AGENTS.md"), "# Team Rules\n\nKeep me.\n").unwrap();
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(
        root.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"x":true},"permissions":{"allow":["Bash(git status)"],"deny":["Read(./secrets/**)"]}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".vscode")).unwrap();
    std::fs::write(root.join(".vscode/settings.json"), r#"{"editor.formatOnSave":true}"#).unwrap();

    init(&root, ALL, false, true).unwrap();
    let changes = uninstall(&root, false).unwrap();
    assert!(changes.iter().any(|c| c.action == Action::Remove), "{changes:#?}");

    // User content in AGENTS.md, .claude/settings.json, and .vscode/settings.json is preserved.
    assert_eq!(std::fs::read_to_string(root.join("AGENTS.md")).unwrap(), "# Team Rules\n\nKeep me.\n");
    assert!(!root.join("CLAUDE.md").exists());
    assert!(!root.join(".claude/rules/rust.md").exists());
    assert!(!root.join(".github/instructions/rust.instructions.md").exists());
    assert!(!root.join(".claude/skills/rust-fix-build/SKILL.md").exists());
    assert!(!root.join(".agents/skills/rust-fix-build/SKILL.md").exists());

    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["enabledPlugins"]["x"], true);
    assert_eq!(settings["permissions"]["allow"], json!(["Bash(git status)"]));
    assert_eq!(settings["permissions"]["deny"], json!(["Read(./secrets/**)"]));
    assert!(settings.get("hooks").is_none());
    assert!(settings.get("env").is_none());

    let vscode: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".vscode/settings.json")).unwrap()).unwrap();
    assert_eq!(vscode, json!({"editor.formatOnSave": true}));
    assert!(!root.join(".claude/rust-efficiency.json").exists());
    assert!(!root.join(".vscode/rust-efficiency.json").exists());
}

#[test]
fn init_and_uninstall_drop_the_legacy_worktrees_deny_rule() {
    let root = temp_repo("legacy-deny");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    let old = r#"{"permissions":{"deny":["Read(./target/**)","Read(./.claude/worktrees/**)","Read(./secrets/**)"]}}"#;
    std::fs::write(root.join(".claude/settings.json"), old).unwrap();
    init(&root, ALL, false, false).unwrap();
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["permissions"]["deny"], json!(["Read(./target/**)", "Read(./secrets/**)"]));

    std::fs::write(root.join(".claude/settings.json"), old).unwrap();
    uninstall(&root, false).unwrap();
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    // No record says init added the target rule here, so only the legacy rule (which only init wrote) goes.
    assert_eq!(settings["permissions"]["deny"], json!(["Read(./target/**)", "Read(./secrets/**)"]));
}

#[test]
fn reinit_does_not_duplicate_a_hook_with_an_absolute_exe_path() {
    let root = temp_repo("abs-hook");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    let existing = json!({ "hooks": { "PreToolUse": [ {
        "matcher": "Bash|PowerShell",
        "hooks": [ { "type": "command", "command": "\"C:/bin/rust-efficiency.exe\" hook", "timeout": 10 } ]
    } ] } });
    std::fs::write(root.join(".claude/settings.json"), existing.to_string()).unwrap();
    init(&root, ALL, false, false).unwrap();
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 1, "{settings:#}");
}

#[test]
fn bom_prefixed_settings_are_merged_and_cleaned() {
    let root = temp_repo("bom");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(root.join(".claude/settings.json"), "\u{feff}{\"permissions\":{\"allow\":[\"Bash(rust-efficiency test *)\"]}}").unwrap();
    assert_eq!(exec_grants(&root), vec![".claude/settings.json: Bash(rust-efficiency test *)".to_string()]);
    let changes = init(&root, ALL, false, false).unwrap();
    assert!(!changes.iter().any(|c| matches!(c.action, Action::Skipped(_))), "{changes:#?}");
    let cleaned = uninstall(&root, false).unwrap();
    assert!(!cleaned.iter().any(|c| matches!(c.action, Action::Skipped(_))), "{cleaned:#?}");
}

#[test]
fn end_marker_quoted_before_the_block_is_ignored() {
    let doc = format!("Docs mention {END} here.\n\n{BEGIN} -->\nold\n{END}\n");
    let updated = upsert_block(Some(&doc), &format!("{BEGIN} -->\nnew\n{END}\n"));
    assert_eq!(updated.matches(BEGIN).count(), 1, "{updated}");
    assert!(updated.contains("new") && !updated.contains("old"), "{updated}");
    let removed = remove_block(&doc).expect("block found");
    assert_eq!(removed, format!("Docs mention {END} here.\n"));
}

fn read_json(path: PathBuf) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn uninstall_keeps_values_the_user_had_before_init() {
    let root = temp_repo("own-values");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(
        root.join(".claude/settings.json"),
        r#"{"env":{"CARGO_TERM_COLOR":"never"},"permissions":{"deny":["Read(./target/**)"]}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".vscode")).unwrap();
    std::fs::write(root.join(".vscode/settings.json"), r#"{"search.exclude":{"**/target":true}}"#).unwrap();

    init(&root, ALL, false, false).unwrap();
    let record = std::fs::read_to_string(root.join(".claude/rust-efficiency.json")).unwrap();
    assert_eq!(record::parse(&record).unwrap(), vec![vec!["env".to_string(), "CARGO_TERM_PROGRESS_WHEN".to_string()]]);
    assert_eq!(init(&root, ALL, false, false).unwrap().iter().filter(|c| c.action != Action::Unchanged).count(), 0);

    let changes = uninstall(&root, false).unwrap();
    assert!(!changes.iter().any(|c| matches!(c.action, Action::Skipped(_))), "{changes:#?}");
    let kept: Vec<String> =
        changes.iter().filter_map(|c| if let Action::Kept(why) = &c.action { Some(why.clone()) } else { None }).collect();
    assert_eq!(kept.len(), 2, "{kept:#?}");
    assert!(kept[0].contains("env > CARGO_TERM_COLOR") && kept[0].contains("permissions > deny > Read(./target/**)"), "{kept:#?}");
    assert!(kept[1].contains("search.exclude > **/target"), "{kept:#?}");

    assert_eq!(
        read_json(root.join(".claude/settings.json")),
        json!({"env":{"CARGO_TERM_COLOR":"never"},"permissions":{"deny":["Read(./target/**)"]}})
    );
    assert_eq!(read_json(root.join(".vscode/settings.json")), json!({"search.exclude":{"**/target":true}}));
    assert!(!root.join(".claude/rust-efficiency.json").exists());
    assert!(!root.join(".vscode/rust-efficiency.json").exists());
}

#[test]
fn uninstall_without_init_deletes_nothing_the_user_wrote() {
    let root = temp_repo("no-init");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    let mine = r#"{"env":{"CARGO_TERM_COLOR":"never","CARGO_TERM_PROGRESS_WHEN":"never"},"permissions":{"deny":["Read(./target/**)"]}}"#;
    std::fs::write(root.join(".claude/settings.json"), mine).unwrap();
    let changes = uninstall(&root, false).unwrap();
    assert!(changes.iter().any(|c| matches!(c.action, Action::Kept(_))), "{changes:#?}");
    assert!(!changes.iter().any(|c| matches!(c.action, Action::Skipped(_) | Action::Remove | Action::Update)), "{changes:#?}");
    assert_eq!(std::fs::read_to_string(root.join(".claude/settings.json")).unwrap(), mine);
}

#[test]
fn uninstall_keeps_a_recorded_value_the_user_changed() {
    let root = temp_repo("changed-value");
    init(&root, ALL, false, false).unwrap();
    let path = root.join(".claude/settings.json");
    let mut settings = read_json(path.clone());
    settings["env"]["CARGO_TERM_COLOR"] = json!("always");
    std::fs::write(&path, settings.to_string()).unwrap();
    uninstall(&root, false).unwrap();
    assert_eq!(read_json(path), json!({"env":{"CARGO_TERM_COLOR":"always"}}));
}

#[test]
fn dry_run_uninstall_changes_nothing_on_disk() {
    let root = temp_repo("dry-uninstall");
    init(&root, ALL, false, false).unwrap();
    let before = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap();
    let changes = uninstall(&root, true).unwrap();
    assert!(changes.iter().any(|c| c.action == Action::Remove), "{changes:#?}");
    assert_eq!(std::fs::read_to_string(root.join(".claude/settings.json")).unwrap(), before);
    assert!(root.join(".claude/rust-efficiency.json").is_file());
}

#[test]
fn dry_run_revoke_exec_changes_nothing_on_disk() {
    let root = temp_repo("dry-revoke");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    let local = r#"{"permissions":{"allow":["Bash(rust-efficiency:*)","Bash(cargo test *)"]}}"#;
    std::fs::write(root.join(".claude/settings.local.json"), local).unwrap();
    init(&root, ALL, false, true).unwrap();
    let settings_before = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap();

    let changes = revoke_exec(&root, true).unwrap();
    assert!(changes.iter().any(|c| c.path == Path::new(".claude/settings.json") && c.action == Action::Update), "{changes:#?}");
    assert!(changes.iter().any(|c| c.path == Path::new(".claude/settings.local.json") && c.action == Action::Update), "{changes:#?}");
    assert_eq!(std::fs::read_to_string(root.join(".claude/settings.json")).unwrap(), settings_before);
    assert_eq!(std::fs::read_to_string(root.join(".claude/settings.local.json")).unwrap(), local);
    assert!(!exec_grants(&root).is_empty());
}

#[test]
fn uninstall_skips_a_hand_written_file_without_the_owned_marker() {
    let root = temp_repo("uninstall-hand-written");
    init(&root, ALL, false, false).unwrap();
    let mine = "# My own skill\n";
    std::fs::write(root.join(".claude/skills/rust-navigate/SKILL.md"), mine).unwrap();
    let changes = uninstall(&root, false).unwrap();
    let skill = changes.iter().find(|c| c.path == Path::new(".claude/skills/rust-navigate/SKILL.md")).expect("skill reported");
    assert!(matches!(&skill.action, Action::Skipped(why) if why.contains("not managed")), "{skill:?}");
    assert_eq!(std::fs::read_to_string(root.join(".claude/skills/rust-navigate/SKILL.md")).unwrap(), mine);
}

#[test]
fn skills_point_at_the_guide_and_claude_expands_it_inline() {
    let root = temp_repo("thin-skills");
    init(&root, ALL, false, false).unwrap();
    let claude = std::fs::read_to_string(root.join(".claude/skills/rust-fix-build/SKILL.md")).unwrap();
    assert!(claude.contains("description: Fix Rust compile errors"), "{claude}");
    assert!(claude.contains("!`rust-efficiency guide fix-build`"), "{claude}");
    let codex = std::fs::read_to_string(root.join(".agents/skills/rust-navigate/SKILL.md")).unwrap();
    assert!(codex.contains("Run `rust-efficiency guide navigate`") && !codex.contains("!`"), "{codex}");
    assert!(!claude.contains("{{steps}}") && !codex.contains("{{steps}}"));
    let agents = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(agents.contains("rust-efficiency guide") && agents.lines().count() < 10, "{agents}");
}

#[test]
fn init_registers_session_start_once_and_uninstall_removes_it() {
    let root = temp_repo("session-start");
    init(&root, ALL, false, false).unwrap();
    init(&root, ALL, false, false).unwrap();
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    let starts = settings["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(starts.len(), 1, "{settings:#}");
    assert_eq!(starts[0]["hooks"][0]["command"], json!("rust-efficiency session-start"));
    assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert!(settings["permissions"]["allow"].as_array().unwrap().contains(&json!("Bash(rust-efficiency guide *)")));

    uninstall(&root, false).unwrap();
    let left = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap_or_default();
    assert!(!left.contains("session-start") && !left.contains("rust-efficiency hook"), "{left}");
}

#[test]
fn rerunning_init_removes_rule_files_earlier_versions_wrote_but_keeps_hand_written_ones() {
    let root = temp_repo("legacy-rules");
    std::fs::create_dir_all(root.join(".claude/rules")).unwrap();
    std::fs::write(root.join(".claude/rules/rust.md"), "---\npaths: x\n---\n<!-- managed by rust-efficiency init -->\n\nold rules\n")
        .unwrap();
    std::fs::create_dir_all(root.join(".github/instructions")).unwrap();
    std::fs::write(root.join(".github/instructions/rust.instructions.md"), "mine").unwrap();

    let changes = init(&root, ALL, false, false).unwrap();
    assert!(changes.iter().any(|c| c.path == Path::new(".claude/rules/rust.md") && c.action == Action::Remove), "{changes:#?}");
    assert!(!root.join(".claude/rules/rust.md").exists());
    assert_eq!(std::fs::read_to_string(root.join(".github/instructions/rust.instructions.md")).unwrap(), "mine");
    assert!(!changes.iter().any(|c| c.path == Path::new(".github/instructions/rust.instructions.md")), "{changes:#?}");
}

/// What `init` wrote before records existed: managed AGENTS.md block, hook, and the tracked values, but no record.
fn legacy_install(name: &str) -> PathBuf {
    let root = temp_repo(name);
    std::fs::write(root.join("AGENTS.md"), "<!-- rust-efficiency:begin -->\nold\n<!-- rust-efficiency:end -->\n").unwrap();
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(
        root.join(".claude/settings.json"),
        r#"{"env":{"CARGO_TERM_COLOR":"never","CARGO_TERM_PROGRESS_WHEN":"never","MINE":"1"},
            "permissions":{"deny":["Read(./target/**)"]},
            "hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"rust-efficiency hook"}]}]}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".vscode")).unwrap();
    std::fs::write(
        root.join(".vscode/settings.json"),
        r#"{"search.exclude":{"**/target":true},"files.watcherExclude":{"**/target/**":true}}"#,
    )
    .unwrap();
    root
}

#[test]
fn uninstall_removes_values_a_pre_record_init_left() {
    let root = legacy_install("legacy-uninstall");
    let changes = uninstall(&root, false).unwrap();
    assert!(!changes.iter().any(|c| matches!(c.action, Action::Kept(_))), "{changes:#?}");
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(settings, json!({ "env": { "MINE": "1" } }), "only the user's value is left");
    assert!(!root.join(".vscode/settings.json").exists(), "only init's excludes were in it");
}

#[test]
fn rerunning_init_on_a_pre_record_install_adopts_its_values_into_the_record() {
    let root = legacy_install("legacy-init");
    init(&root, ALL, false, false).unwrap();
    let claude = record::parse(&std::fs::read_to_string(root.join(".claude/rust-efficiency.json")).unwrap()).unwrap();
    assert_eq!(claude.len(), 3, "{claude:?}");
    let vscode = record::parse(&std::fs::read_to_string(root.join(".vscode/rust-efficiency.json")).unwrap()).unwrap();
    assert_eq!(vscode.len(), 2, "{vscode:?}");
    assert_eq!(init(&root, ALL, false, false).unwrap().iter().filter(|c| c.action != Action::Unchanged).count(), 0);
}

#[test]
fn init_writes_an_empty_record_when_the_user_already_had_every_value() {
    let root = temp_repo("empty-record");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(
        root.join(".claude/settings.json"),
        r#"{"env":{"CARGO_TERM_COLOR":"never","CARGO_TERM_PROGRESS_WHEN":"never"},"permissions":{"deny":["Read(./target/**)"]}}"#,
    )
    .unwrap();
    init(&root, Agents { copilot: false, claude: true, codex: false }, false, false).unwrap();
    let record = record::parse(&std::fs::read_to_string(root.join(".claude/rust-efficiency.json")).unwrap()).unwrap();
    assert!(record.is_empty(), "{record:?}");

    // The empty record, not the hook, decides: the user's identical values survive uninstall.
    uninstall(&root, false).unwrap();
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["env"]["CARGO_TERM_COLOR"], json!("never"));
    assert_eq!(settings["permissions"]["deny"], json!(["Read(./target/**)"]));
}
