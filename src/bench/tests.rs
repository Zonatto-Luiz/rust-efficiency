use super::*;

fn run(est_tokens: usize, exit: i32) -> Run {
    Run { est_tokens, lines: 1, exit, ms: 1500 }
}

#[test]
fn failed_or_empty_outline_is_unavailable_not_zero() {
    assert!(outline_tokens("pub fn a() {}\n").is_ok_and(|t| t > 0));
    assert!(outline_tokens("fn broken( {").unwrap_err().starts_with("parse error"));
    assert_eq!(outline_tokens("// only a comment\n").unwrap_err(), "no items (macro-generated or empty)");

    let root = std::env::temp_dir().join(format!("rust-efficiency-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/bad.rs"), "fn broken( {\n".repeat(50)).unwrap();
    std::fs::write(root.join("src/ok.rs"), "pub fn a() {}\n").unwrap();
    let b = bench(&root, &[], 5).unwrap();
    assert_eq!(b.largest_files[0].path, "src/bad.rs");
    assert!(b.largest_files[0].outline_est_tokens.is_err());
    assert!(render(&b).contains("unavailable: parse error"), "{}", render(&b));
}

#[test]
fn a_command_that_cannot_start_is_reported_not_fatal() {
    let row = measure_command("rust-efficiency-no-such-program --x", false).unwrap();
    assert!(row.raw.is_err());
    assert!(row.compact.is_none() && row.rtk.is_none());
    assert!(measure_command("   ", false).is_none());
}

#[test]
fn render_flags_mismatched_exits_and_unavailable_runs() {
    let b = Bench {
        commands: vec![CommandRow {
            command: "cargo check".into(),
            raw: Ok(run(1000, 101)),
            compact: Some(Ok(run(300, 101))),
            rtk: Some(Ok(run(900, 0))),
        }],
        instruction_est_tokens: vec![],
        largest_files: vec![],
    };
    assert_eq!(b.commands[0].exit_mismatches(), vec!["rtk"]);
    let out = render(&b);
    assert!(out.contains("1000 exit 101 1.5s"), "{out}");
    assert!(out.contains("300 (-70%) 1.5s"), "{out}");
    assert!(out.contains("cargo check: rtk exited differently from raw"), "{out}");

    let b = Bench {
        commands: vec![CommandRow { command: "cargo check".into(), raw: Err("boom".into()), compact: Some(Ok(run(5, 0))), rtk: None }],
        instruction_est_tokens: vec![],
        largest_files: vec![],
    };
    let out = render(&b);
    assert!(out.contains("raw unavailable: boom"), "{out}");
    assert!(!out.contains("(+") && !out.contains("(-"), "no percentage without a raw baseline: {out}");
}
