use super::*;

fn entry(ts: u64, source: &str, event: &str, project: &str, detail: &str) -> Entry {
    Entry { ts, source: source.into(), event: event.into(), project: project.into(), version: "0.1.0".into(), detail: detail.into() }
}

#[test]
fn append_then_load_round_trips_and_skips_bad_lines() {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-feedback-{}", std::process::id()));
    let file = dir.join("nested").join("feedback.jsonl");
    let _ = std::fs::remove_dir_all(&dir);
    let a = entry(1, "agent", "report", "p", "read: macro item not found");
    append(&file, &a).unwrap();
    std::fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"not json\n").unwrap();
    let b = entry(2, "auto", "budget-cut", "p", "check");
    append(&file, &b).unwrap();
    assert_eq!(load(&file), vec![a, b]);
    assert!(load(&dir.join("missing.jsonl")).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detail_is_trimmed_and_clipped_on_a_char_boundary() {
    let e = Entry::new("agent", "report", "p", &format!("  {}  ", "é".repeat(400)));
    assert!(e.detail.ends_with("..."));
    assert!(e.detail.len() <= MAX_DETAIL + 3);
    assert!(!e.detail.starts_with(' '));
}

#[test]
fn budget_cut_matches_compactor_and_navigation_messages() {
    assert!(budget_cut("... 12 line(s) omitted (RUST_EFFICIENCY_MAX_TOKENS=2000); see rust-efficiency log"));
    assert!(budget_cut("// ... 3 outline line(s) omitted (budget: 2000 est. tokens; pass --pub-only)"));
    assert!(!budget_cut("cargo check: ok"));
}

#[test]
fn date_formats_unix_seconds() {
    assert_eq!(date(0), "1970-01-01");
    assert_eq!(date(951_782_400), "2000-02-29");
    assert_eq!(date(1_796_860_800), "2026-12-10");
}

#[test]
fn summary_groups_events_and_lists_newest_reports() {
    let entries = vec![
        entry(100, "auto", "hook-rewrite", "a", "cargo test"),
        entry(300, "auto", "hook-rewrite", "b", "cargo check -p x"),
        entry(200, "auto", "hook-rewrite", "a", "cargo build"),
        entry(150, "auto", "not-found", "a", "find Foo"),
        entry(400, "agent", "report", "a", "old report"),
        entry(500, "agent", "report", "b", "new report"),
    ];
    let s = summary(&entries, None, 1);
    assert!(s.starts_with("feedback: 6 entries since 1970-01-01\n"), "{s}");
    let lines: Vec<&str> = s.lines().collect();
    assert!(
        lines[1].contains("3  hook-rewrite") && lines[1].contains("(a 2, b 1)") && lines[1].ends_with("newest: cargo check -p x"),
        "{s}"
    );
    assert!(lines[2].contains("1  not-found"), "{s}");
    assert!(s.contains("agent reports (2, newest first):\n  1970-01-01 b v0.1.0: new report\n  ... 1 more"), "{s}");

    let only_a = summary(&entries, Some("a"), 10);
    assert!(only_a.contains("feedback: 4 entries") && only_a.contains("(a 2)") && !only_a.contains("new report"), "{only_a}");
    assert_eq!(summary(&entries, Some("zzz"), 10), "feedback: no entries\n");
}
