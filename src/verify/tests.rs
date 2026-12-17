use super::*;

fn ws() -> Workspace {
    let root = PathBuf::from("/ws");
    let pkg = |name: &str, dir: &str, deps: &[&str]| Package {
        name: name.into(),
        dir: root.join(dir),
        path_deps: deps.iter().map(|d| root.join(d)).collect(),
    };
    let packages = vec![
        pkg("core", "crates/core", &[]),
        pkg("api", "crates/api", &["crates/core"]),
        pkg("cli", "crates/cli", &["crates/api", "/shared"]),
        pkg("tools", "crates/tools", &[]),
        pkg("core-macros", "crates/core/macros", &[]),
    ];
    Workspace { target: Some(root.join("target")), root, packages, config: Config::default() }
}

fn files(root: &Path, rel: &[&str]) -> Vec<PathBuf> {
    rel.iter().map(|f| root.join(f)).collect()
}

fn names(s: &BTreeSet<String>) -> Vec<&str> {
    s.iter().map(String::as_str).collect()
}

#[test]
fn change_selects_package_and_transitive_dependents() {
    let w = ws();
    let root = w.root.clone();
    let s = plan(&w, &files(&root, &["crates/core/src/lib.rs"]));
    assert!(!s.is_workspace(), "{s:?}");
    assert_eq!(names(&s.changed), ["core"]);
    assert_eq!(names(&s.dependents), ["api", "cli"]);
    assert_eq!(s.cargo_args(), ["-p", "core", "-p", "api", "-p", "cli"]);
}

#[test]
fn nested_member_wins_over_parent() {
    let w = ws();
    let root = w.root.clone();
    let s = plan(&w, &files(&root, &["crates/core/macros/src/lib.rs"]));
    assert_eq!(names(&s.changed), ["core-macros"]);
    assert!(s.dependents.is_empty());
}

#[test]
fn leaf_change_has_no_dependents() {
    let w = ws();
    let root = w.root.clone();
    let s = plan(&w, &files(&root, &["crates/tools/tests/it.rs", "crates/tools/Cargo.toml"]));
    assert_eq!(s.cargo_args(), ["-p", "tools"]);
}

#[test]
fn workspace_files_widen() {
    let w = ws();
    let root = w.root.clone();
    for f in ["Cargo.toml", "Cargo.lock", ".cargo/config.toml", "rust-toolchain.toml", "clippy.toml"] {
        let s = plan(&w, &files(&root, &[f, "crates/tools/src/lib.rs"]));
        assert_eq!(s.cargo_args(), ["--workspace"], "{f}");
        assert!(s.widened[0].contains(&*Path::new(f).display().to_string()), "{s:?}");
    }
}

#[test]
fn unknown_file_outside_packages_widens() {
    let w = ws();
    let root = w.root.clone();
    let s = plan(&w, &files(&root, &["build/gen.py"]));
    assert!(s.is_workspace());
    assert!(s.widened[0].contains("outside every package"), "{s:?}");
}

#[test]
fn docs_dot_dirs_and_outside_files_are_ignored() {
    let w = ws();
    let root = w.root.clone();
    let mut f = files(&root, &["README.md", "LICENSE-MIT", ".gitignore", ".github/workflows/ci.yml", "crates/api/.vscode/x.json"]);
    f.push(PathBuf::from("/elsewhere/notes.rs"));
    let s = plan(&w, &f);
    assert!(s.is_empty(), "{s:?}");
    assert_eq!(s.ignored, 6);
    let d = describe(&s, "HEAD");
    assert!(d.starts_with("verify: skipped (no tests executed; 6 changed file(s) since HEAD, 6 ignored)"), "{d}");
}

#[test]
fn path_dependency_outside_members_selects_its_users() {
    let w = ws();
    let s = plan(&w, &[PathBuf::from("/shared/src/lib.rs")]);
    assert_eq!(names(&s.changed), ["cli"]);
}

#[test]
fn all_members_affected_uses_workspace() {
    let w = ws();
    let root = w.root.clone();
    let s = plan(&w, &files(&root, &["crates/core/a.rs", "crates/tools/a.rs", "crates/core/macros/a.rs"]));
    assert_eq!(s.cargo_args(), ["--workspace"]);
}

#[test]
fn duplicate_member_names_widen() {
    let mut w = ws();
    let root = w.root.clone();
    w.packages[3].name = "core".into();
    let s = plan(&w, &files(&root, &["crates/tools/a.rs"]));
    assert!(s.is_workspace());
}

#[test]
fn single_crate_root_package_owns_its_files() {
    let root = PathBuf::from("/one");
    let w = Workspace {
        packages: vec![Package { name: "one".into(), dir: root.clone(), path_deps: vec![] }],
        target: Some(root.join("target")),
        root: root.clone(),
        config: Config::default(),
    };
    let s = plan(&w, &files(&root, &["src/main.rs", "ROADMAP.md"]));
    assert_eq!(s.cargo_args(), ["-p", "one"]);
    assert!(plan(&w, &files(&root, &["Cargo.toml"])).is_workspace());
}

#[test]
fn target_dir_is_ignored_even_when_not_gitignored() {
    let w = ws();
    let s = plan(&w, &files(&w.root, &["target/debug/x.d", "target/CACHEDIR.TAG"]));
    assert!(s.is_empty(), "{s:?}");
    assert_eq!(s.ignored, 2);
}

#[test]
fn describe_names_changed_and_dependents() {
    let w = ws();
    let root = w.root.clone();
    let s = plan(&w, &files(&root, &["crates/api/src/lib.rs"]));
    assert_eq!(describe(&s, "main"), "verify: -p api -p cli (changed: api; dependents: cli; 1 file(s) since main)");
}

#[test]
fn parses_metadata_members_and_path_deps() {
    let json = r#"{
        "workspace_root": "/nonexistent/ws",
        "target_directory": "/nonexistent/ws/target",
        "workspace_members": ["a-id", "b-id"],
        "packages": [
            {"id": "a-id", "name": "a", "manifest_path": "/nonexistent/ws/a/Cargo.toml",
             "dependencies": [{"name": "serde"}, {"name": "b", "path": "/nonexistent/ws/b"}]},
            {"id": "b-id", "name": "b", "manifest_path": "/nonexistent/ws/b/Cargo.toml", "dependencies": []},
            {"id": "other", "name": "other", "manifest_path": "/nonexistent/other/Cargo.toml", "dependencies": []}
        ]
    }"#;
    let w = parse_metadata(json).unwrap();
    assert_eq!(w.root, PathBuf::from("/nonexistent/ws"));
    assert_eq!(w.target, Some(PathBuf::from("/nonexistent/ws/target")));
    assert_eq!(w.packages.len(), 2);
    assert_eq!(w.packages[0].dir, PathBuf::from("/nonexistent/ws/a"));
    assert_eq!(w.packages[0].path_deps, [PathBuf::from("/nonexistent/ws/b")]);
    let s = plan(&w, &[w.root.join("a/src/lib.rs")]);
    assert_eq!(s.cargo_args(), ["-p", "a"]);
}

#[test]
fn steps_are_validated() {
    assert_eq!(parse_steps("check, test").unwrap(), ["check", "test"]);
    assert!(parse_steps("check,run").is_err());
    assert!(parse_steps("").is_err());
}

#[test]
fn plan_only_lists_commands_without_running() {
    let w = ws();
    let root = w.root.clone();
    let s = plan(&w, &files(&root, &["crates/tools/a.rs"]));
    let extra = ["--features".to_string(), "x".to_string()];
    let (text, code) = run(&s, "HEAD", &["check".into(), "test".into()], &extra, true, false, &diag::Options::default()).unwrap();
    assert_eq!(code, 0);
    assert!(text.contains("[cargo args: --features x]\n"), "{text}");
    assert!(text.contains("would run: rust-efficiency check -p tools --features x\n"), "{text}");
    assert!(text.contains("would run: rust-efficiency test -p tools --features x\n"), "{text}");
}

#[test]
fn metadata_verify_config_controls_ignore_map_args_and_steps() {
    let json = r#"{
        "workspace_root": "/nonexistent/ws",
        "target_directory": "/nonexistent/ws/target",
        "workspace_members": ["game-id", "app-id", "other-id"],
        "metadata": {
            "rust-efficiency": {
                "verify": {
                    "args": ["--release"],
                    "steps": ["check", "clippy", "test"],
                    "ignore": ["tools/**", "**/provenance.json"],
                    "map": {
                        "content/text/**": ["game"]
                    }
                }
            }
        },
        "packages": [
            {"id": "game-id", "name": "game", "manifest_path": "/nonexistent/ws/crates/game/Cargo.toml", "dependencies": []},
            {"id": "app-id", "name": "app", "manifest_path": "/nonexistent/ws/crates/app/Cargo.toml",
             "dependencies": [{"name": "game", "path": "/nonexistent/ws/crates/game"}]},
            {"id": "other-id", "name": "other", "manifest_path": "/nonexistent/ws/crates/other/Cargo.toml", "dependencies": []}
        ]
    }"#;
    let w = parse_metadata(json).unwrap();
    assert_eq!(w.config.args, ["--release"]);
    assert_eq!(w.config.steps, ["check", "clippy", "test"]);

    // Ignored files outside crates do not widen.
    let s = plan(&w, &files(&w.root, &["tools/arch_baseline.json", "content/text/tavern/provenance.json"]));
    assert!(s.is_empty(), "{s:?}");
    assert_eq!(s.ignored, 2);

    // Mapped .txt beats is_doc() and selects `game` + its dependent `app`, not `other`.
    let s = plan(&w, &files(&w.root, &["content/text/tavern/room_offer_expired.txt", "tools/arch_baseline.json"]));
    assert!(!s.is_workspace(), "{s:?}");
    assert_eq!(names(&s.changed), ["game"]);
    assert_eq!(names(&s.dependents), ["app"]);
    assert_eq!(s.cargo_args(), ["-p", "game", "-p", "app"]);
}

#[test]
fn unknown_mapped_package_widens_safely() {
    let mut w = ws();
    w.config.map.push((Glob::new("assets/**").unwrap(), vec!["missing".into()]));
    let s = plan(&w, &files(&w.root, &["assets/foo.bin"]));
    assert!(s.is_workspace(), "{s:?}");
    assert!(s.widened[0].contains("unknown package missing"), "{s:?}");
}

#[test]
fn single_crate_reads_package_metadata_verify_config() {
    let json = r#"{
        "workspace_root": "/nonexistent/one",
        "target_directory": "/nonexistent/one/target",
        "workspace_members": ["one-id"],
        "metadata": null,
        "packages": [
            {"id": "one-id", "name": "one", "manifest_path": "/nonexistent/one/Cargo.toml", "dependencies": [],
             "metadata": {"rust-efficiency": {"verify": {"args": ["--release"], "ignore": ["scripts/"]}}}}
        ]
    }"#;
    let w = parse_metadata(json).unwrap();
    assert_eq!(w.config.args, ["--release"]);
    let s = plan(&w, &files(&w.root, &["scripts/bench.py"]));
    assert!(s.is_empty(), "{s:?}");
}

#[test]
fn merge_args_deduplicates_bool_flags_and_preserves_double_dash() {
    let cfg = vec!["--release".into()];
    let cli = vec!["--release".into(), "--features".into(), "x".into(), "--".into(), "--nocapture".into()];
    assert_eq!(merge_args(&cfg, &cli), ["--release", "--features", "x", "--", "--nocapture"]);
}

#[test]
fn clean_tree_against_head_hints_at_base_flag() {
    let empty = Scope::default();
    let d_head = describe(&empty, "HEAD");
    assert_eq!(
        d_head,
        "verify: skipped (no tests executed; 0 changed file(s) since HEAD)\nhint: working tree is clean; pass --base <ref> to verify committed branch changes"
    );

    // Explicit --base <ref> does not repeat the hint.
    let d_main = describe(&empty, "main");
    assert_eq!(d_main, "verify: skipped (no tests executed; 0 changed file(s) since main)");

    // Ignored dirty files against HEAD are not a clean tree.
    let ignored_only = Scope { files: 2, ignored: 2, ..Scope::default() };
    let d_ign = describe(&ignored_only, "HEAD");
    assert!(!d_ign.contains("hint:"), "{d_ign}");
}

#[test]
fn strict_mode_rejects_empty_scope() {
    let empty = Scope::default();
    let (text, code) = run(&empty, "HEAD", &["check".into(), "test".into()], &[], false, false, &diag::Options::default()).unwrap();
    assert_eq!(code, 0);
    assert!(text.contains("skipped (no tests executed"), "{text}");

    let (text, code) = run(&empty, "HEAD", &["check".into(), "test".into()], &[], false, true, &diag::Options::default()).unwrap();
    assert_eq!(code, 1);
    assert!(text.contains("no tests executed"), "{text}");
    assert!(text.contains("--strict"), "{text}");
}

#[test]
fn explicit_map_applies_alongside_package_ownership_and_overrides_dot_dirs() {
    let mut w = ws();
    w.config.map.push((Glob::new("crates/tools/assets/**").unwrap(), vec!["core".into()]));
    w.config.map.push((Glob::new(".github/schema.json").unwrap(), vec!["tools".into()]));

    // File inside `tools` mapped to `core`: selects `tools`, `core`, and `core`'s dependents (`api`, `cli`).
    let s = plan(&w, &files(&w.root, &["crates/tools/assets/sprite.bin"]));
    assert!(!s.is_workspace(), "{s:?}");
    assert_eq!(names(&s.changed), ["core", "tools"]);
    assert_eq!(names(&s.dependents), ["api", "cli"]);

    // Explicitly mapped file inside a known non-build dot-dir is NOT ignored.
    let s = plan(&w, &files(&w.root, &[".github/schema.json"]));
    assert_eq!(names(&s.changed), ["tools"]);
    assert!(s.dependents.is_empty());
}

#[test]
fn unknown_dot_dirs_external_txt_and_unknown_dotfiles_are_not_ignored() {
    let w = ws();
    let root = w.root.clone();

    // `.sqlx` inside a crate selects that crate instead of being ignored.
    let s = plan(&w, &files(&root, &["crates/api/.sqlx/query-1.json"]));
    assert_eq!(names(&s.changed), ["api"]);
    assert_eq!(names(&s.dependents), ["cli"]);

    // `.sqlx`, `.txt` assets, non-`docs/` markdown, and `.env` outside packages widen instead of being silently ignored.
    for f in [".sqlx/query-1.json", "assets/dialogue.txt", "content/lore.md", ".env"] {
        let s = plan(&w, &files(&root, &[f]));
        assert!(s.is_workspace(), "expected {f} to widen, got {s:?}");
    }

    // `docs/*.md` outside packages is still treated as documentation.
    let s = plan(&w, &files(&root, &["docs/playbook.md"]));
    assert!(s.is_empty(), "{s:?}");
    assert_eq!(s.ignored, 1);
}

#[test]
fn metadata_strict_flag_is_parsed() {
    let json = r#"{
        "workspace_root": "/nonexistent/one",
        "target_directory": "/nonexistent/one/target",
        "workspace_members": ["one-id"],
        "metadata": { "rust-efficiency": { "verify": { "strict": true } } },
        "packages": [
            {"id": "one-id", "name": "one", "manifest_path": "/nonexistent/one/Cargo.toml", "dependencies": []}
        ]
    }"#;
    let w = parse_metadata(json).unwrap();
    assert!(w.config.strict);
}

#[test]
fn parse_config_rejects_each_malformed_field() {
    let err = |v: serde_json::Value| parse_config(&v).unwrap_err().to_string();
    assert!(err(serde_json::json!("x")).contains("verify must be a table"));
    assert!(err(serde_json::json!({"strict": "yes"})).contains("strict must be a boolean"));
    assert!(err(serde_json::json!({"steps": "check"})).contains("steps must be an array"));
    assert!(err(serde_json::json!({"steps": ["check", 1]})).contains("steps entries must be strings"));
    assert!(err(serde_json::json!({"steps": ["run"]})).contains("unknown step"));
    assert!(err(serde_json::json!({"steps": []})).contains("empty"));
    assert!(err(serde_json::json!({"args": [true]})).contains("args entries must be strings"));
    assert!(err(serde_json::json!({"ignore": {}})).contains("ignore must be an array"));
    assert!(err(serde_json::json!({"ignore": ["  "]})).contains("empty glob"));
    assert!(err(serde_json::json!({"map": []})).contains("map must be a table"));
    assert!(err(serde_json::json!({"map": {"a/**": 3}})).contains("must be a string or array"));
    assert!(err(serde_json::json!({"map": {"a/**": ["p", 2]}})).contains("package names must be strings"));
    assert!(err(serde_json::json!({"map": {"": "p"}})).contains("empty glob"));
    assert!(parse_config(&serde_json::Value::Null).is_ok());
}

/// A throwaway git repository with one commit on `main` holding `kept.rs` and `edited.rs`.
fn git_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-verify-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for args in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.com"], &["config", "user.name", "t"]] {
        git(&dir, args).unwrap();
    }
    std::fs::write(dir.join("kept.rs"), "1").unwrap();
    std::fs::write(dir.join("edited.rs"), "1").unwrap();
    git(&dir, &["add", "."]).unwrap();
    git(&dir, &["commit", "-q", "-m", "base"]).unwrap();
    dir
}

fn rel_names(dir: &Path, files: Vec<PathBuf>) -> Vec<String> {
    let top = canon(dir);
    files.iter().map(|f| f.strip_prefix(&top).unwrap().to_string_lossy().replace('\\', "/")).collect()
}

#[test]
fn changed_files_lists_staged_unstaged_and_untracked_files() {
    let dir = git_repo("worktree");
    assert!(changed_files(&dir, "HEAD").unwrap().is_empty());
    std::fs::write(dir.join("edited.rs"), "2").unwrap();
    std::fs::write(dir.join("staged.rs"), "1").unwrap();
    git(&dir, &["add", "staged.rs"]).unwrap();
    std::fs::write(dir.join("untracked.rs"), "1").unwrap();
    std::fs::write(dir.join(".gitignore"), "ignored.rs\n").unwrap();
    std::fs::write(dir.join("ignored.rs"), "1").unwrap();
    let got = rel_names(&dir, changed_files(&dir, "HEAD").unwrap());
    assert_eq!(got, [".gitignore", "edited.rs", "staged.rs", "untracked.rs"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn changed_files_with_base_includes_commits_since_the_merge_base() {
    let dir = git_repo("base");
    git(&dir, &["checkout", "-q", "-b", "feature"]).unwrap();
    std::fs::write(dir.join("committed.rs"), "1").unwrap();
    git(&dir, &["add", "."]).unwrap();
    git(&dir, &["commit", "-q", "-m", "feature"]).unwrap();
    // A later commit on main is not part of this branch's change.
    git(&dir, &["checkout", "-q", "main"]).unwrap();
    std::fs::write(dir.join("main_only.rs"), "1").unwrap();
    git(&dir, &["add", "."]).unwrap();
    git(&dir, &["commit", "-q", "-m", "main"]).unwrap();
    git(&dir, &["checkout", "-q", "feature"]).unwrap();
    std::fs::write(dir.join("kept.rs"), "2").unwrap();

    assert_eq!(rel_names(&dir, changed_files(&dir, "main").unwrap()), ["committed.rs", "kept.rs"]);
    assert_eq!(rel_names(&dir, changed_files(&dir, "HEAD").unwrap()), ["kept.rs"]);
    assert!(changed_files(&dir, "no-such-ref").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
