use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-map-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn skips_claude_worktrees_even_when_not_gitignored() {
    let root = temp_dir("worktrees");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join(".claude/worktrees/branch-a/src")).unwrap();
    std::fs::create_dir_all(root.join("target/debug")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn real() {}\n").unwrap();
    std::fs::write(root.join(".claude/worktrees/branch-a/src/lib.rs"), "pub fn dup() {}\n").unwrap();
    std::fs::write(root.join("target/debug/gen.rs"), "pub fn gen() {}\n").unwrap();

    let found: Vec<String> = rust_files(&root).iter().map(|p| rel(&root, p)).collect();
    assert_eq!(found, vec!["src/lib.rs"]);

    // Running directly inside a worktree still finds its files.
    let wt = root.join(".claude/worktrees/branch-a");
    let wt_found: Vec<String> = rust_files(&wt).iter().map(|p| rel(&wt, p)).collect();
    assert_eq!(wt_found, vec!["src/lib.rs"]);
}

#[test]
fn map_with_budget_truncates_cleanly_at_file_boundary() {
    let root = temp_dir("budget");
    std::fs::create_dir_all(root.join("src")).unwrap();
    for i in 0..10 {
        std::fs::write(root.join(format!("src/mod_{i:02}.rs")), format!("pub fn func_name_{i}() {{}}\npub struct TypeName_{i};\n"))
            .unwrap();
    }
    let full = map(&root, false).unwrap();
    let budgeted = map_with_budget(&root, false, 40).unwrap();
    assert!(budgeted.len() < full.len(), "expected budgeted output to be shorter:\n{budgeted}");
    assert!(budgeted.contains("more file(s) omitted (budget: 40 est. tokens"), "{budgeted}");
    assert!(budgeted.contains("src/mod_00.rs"), "{budgeted}");
    assert!(!budgeted.contains("src/mod_09.rs"), "{budgeted}");
}
