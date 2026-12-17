use super::*;
use crate::diag::{Options, compact, parse as parse_cargo};

const ERRORS_JSON: &str = include_str!("../../tests/data/errors.check.jsonl");
const CLIPPY_JSON: &str = include_str!("../../tests/data/warnings.clippy.jsonl");

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-log-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn meta(root: &str) -> Meta {
    Meta { command: "cargo check -p x".into(), exit: Some(101), root: root.into() }
}

fn errors_log() -> String {
    let r = compact(&parse_cargo(ERRORS_JSON).0, &Options::default());
    format!("{}{}", header(&meta("/r")), body(&r.rendered, "", "error: could not compile `errors`\n"))
}

#[test]
fn header_round_trips() {
    let text = format!("{}rest", header(&meta("/r")));
    assert_eq!(parse(&text), (meta("/r"), "rest"));
}

#[test]
fn every_diagnostic_becomes_a_block() {
    let text = errors_log();
    let b = blocks(parse(&text).1.split(STDOUT_MARK).next().unwrap());
    assert_eq!(b.iter().filter(|b| b.level == "error").count(), 8);
    assert_eq!(b.iter().filter(|b| b.level == "warning").count(), 6);
    assert!(b.iter().any(|b| b.code == Some("E0308")));
}

#[test]
fn lint_codes_are_tagged_in_headers() {
    let r = compact(&parse_cargo(CLIPPY_JSON).0, &Options::default());
    let b = blocks(&r.rendered);
    assert!(!b.is_empty());
    assert!(b.iter().any(|b| b.code.is_some_and(|c| c.starts_with("clippy::"))), "{}", r.rendered);
    let text = format!("{}{}", header(&meta("/r")), body(&r.rendered, "", ""));
    let code = b.iter().find_map(|b| b.code.filter(|c| c.starts_with("clippy::"))).unwrap();
    let out = show("id", &text, &Query { code: Some(code.into()), limit: 50, ..Default::default() });
    assert!(out.contains(&format!("warning[{code}]")), "{out}");
}

#[test]
fn show_filters_by_code_and_errors() {
    let text = errors_log();
    let out = show("id", &text, &Query { code: Some("e0308".into()), limit: 20, ..Default::default() });
    assert!(out.starts_with("log id: cargo check -p x (exit 101); 8 error(s), 6 warning(s)\n"), "{out}");
    assert!(out.contains("error[E0308]") && !out.contains("E0425"), "{out}");
    assert!(!out.contains("--- stderr"), "filtered views skip cargo's other output");

    let out = show("id", &text, &Query { errors: true, limit: 20, ..Default::default() });
    assert!(!out.contains("\nwarning"), "{out}");
    assert_eq!(out.matches("\nerror").count(), 8, "{out}");
}

#[test]
fn show_reports_what_it_omits() {
    let text = errors_log();
    let out = show("id", &text, &Query { limit: 3, ..Default::default() });
    assert!(out.contains("... 11 more matching diagnostic(s) omitted (--limit 14 or --raw)"), "{out}");
    assert!(out.contains("--- stderr: 1 line(s) ---\nerror: could not compile"), "{out}");
    let none = show("id", &text, &Query { code: Some("E9999".into()), limit: 3, ..Default::default() });
    assert!(none.contains("no matching diagnostics"), "{none}");
}

#[test]
fn concurrent_runs_get_separate_logs_and_old_ones_are_pruned() {
    let dir = temp_dir("save");
    let a = save(&dir, "check", &meta("/a"), "one").unwrap();
    let b = save(&dir, "check", &meta("/b"), "two").unwrap();
    assert_ne!(a, b);
    assert_eq!(find(&dir, Some(&a), Some("/x")).unwrap().1, format!("{}one", header(&meta("/a"))));
    // Newest log of this workspace, not another worktree sharing CARGO_TARGET_DIR.
    assert_eq!(find(&dir, None, Some("/a")).unwrap().0, a);
    assert_eq!(find(&dir, None, Some("/b")).unwrap().0, b);
    assert_eq!(find(&dir, None, None).unwrap().0, b);
    assert!(list(&dir, Some("/a"), 10).contains(&a) && !list(&dir, Some("/a"), 10).contains(&b));
    let all_list = list(&dir, None, 10);
    assert!(all_list.contains(&a) && all_list.contains(&b), "{all_list}");
    let wrong_cwd = list(&dir, Some("/other"), 10);
    assert!(wrong_cwd.contains("pass --all"), "{wrong_cwd}");

    for _ in 0..3 {
        save(&dir, "test", &meta("/a"), "x").unwrap();
    }
    prune(&dir, 2);
    let left = ids(&dir);
    assert_eq!(left.len(), 2);
    assert!(!left.contains(&a), "oldest pruned first: {left:?}");
    assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|e| e.file_name().to_string_lossy().ends_with(".log")));
}

#[test]
fn find_by_prefix_and_reports_missing() {
    let dir = temp_dir("find");
    let id = save(&dir, "clippy", &meta("/a"), "x").unwrap();
    assert_eq!(find(&dir, Some(&id), Some("/a")).unwrap().0, id);
    assert_eq!(find(&dir, Some(&id[..13]), Some("/a")).unwrap().0, id);
    assert!(find(&dir, Some("nope"), Some("/a")).is_err());
    assert!(find(&temp_dir("empty"), None, Some("/a")).is_err());
    let wrong_root = find(&dir, None, Some("/other")).unwrap_err().to_string();
    assert!(wrong_root.contains("--all"), "{wrong_root}");
}

#[test]
fn show_includes_test_failures_under_errors_and_test_filter() {
    let stdout = "\
running 2 tests
test court_ui::tests::drawing_pin ... FAILED
test shop::price_pins::prices_are_pinned ... FAILED

failures:

---- court_ui::tests::drawing_pin stdout ----
thread 'court_ui::tests::drawing_pin' panicked at crates/df_game/src/court_ui.rs:624:9:
assertion `left == right` failed
  left: 5126575523888208632
 right: 2997667681704394106

---- shop::price_pins::prices_are_pinned stdout ----
thread 'shop::price_pins::prices_are_pinned' panicked at crates/df_game/src/shop.rs:656:9:
attempt to multiply with overflow

failures:
    court_ui::tests::drawing_pin
    shop::price_pins::prices_are_pinned

test result: FAILED. 0 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out
";
    let m = Meta { command: "cargo test --workspace".into(), exit: Some(101), root: "/wt".into() };
    let text = format!("{}{}", header(&m), body("", stdout, "error: test failed\n"));

    let errs = show("id", &text, &Query { errors: true, limit: 20, ..Default::default() });
    assert!(errs.starts_with("log id: cargo test --workspace (exit 101); 0 error(s), 0 warning(s); 2 failed test(s)\n"), "{errs}");
    assert!(errs.contains("court_ui::tests::drawing_pin"), "{errs}");
    assert!(errs.contains("shop::price_pins::prices_are_pinned"), "{errs}");
    assert!(errs.contains("attempt to multiply with overflow"), "{errs}");
    assert!(!errs.contains("no matching diagnostics"), "{errs}");

    let filtered = show("id", &text, &Query { test: Some("drawing_pin".into()), limit: 20, ..Default::default() });
    assert!(filtered.contains("court_ui::tests::drawing_pin"), "{filtered}");
    assert!(!filtered.contains("shop::price_pins"), "{filtered}");

    let by_code = show("id", &text, &Query { code: Some("E0308".into()), limit: 20, ..Default::default() });
    assert!(by_code.contains("no matching diagnostics"), "{by_code}");

    let both = show("id", &text, &Query { code: Some("E0308".into()), test: Some("drawing_pin".into()), limit: 20, ..Default::default() });
    assert!(both.contains("court_ui::tests::drawing_pin"), "{both}");
    assert!(!both.contains("no matching failed tests"), "{both}");
}

#[test]
fn resolve_log_dir_accepts_target_dir_and_command_hint_includes_dir_when_explicit() {
    let target = temp_dir("target");
    let logs = target.join("rust-efficiency").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    assert_eq!(resolve_log_dir(Some(&target), Path::new("/cwd")), logs);
    assert_eq!(resolve_log_dir(Some(&logs), Path::new("/cwd")), logs);
    assert_eq!(command_hint(&logs, "123-1-test", false), "rust-efficiency log --id 123-1-test");
    assert_eq!(
        command_hint(Path::new("D:/build-cache/slot4/rust-efficiency/logs"), "123-1-test", true),
        "rust-efficiency log --dir D:/build-cache/slot4/rust-efficiency/logs --id 123-1-test"
    );
    assert_eq!(
        command_hint(Path::new("/tmp/my cache/logs"), "123-1-test", true),
        "rust-efficiency log --dir \"/tmp/my cache/logs\" --id 123-1-test"
    );
}

#[test]
fn empty_cargo_target_dir_is_ignored() {
    let start = temp_dir("empty-target");
    assert_eq!(log_dir_with(&start, Some("".into())), log_dir_with(&start, None));
    assert_eq!(log_dir_with(&start, Some("out".into())), start.join("out").join("rust-efficiency").join("logs"));
}

#[test]
fn headerless_log_keeps_a_later_separator_line_as_output() {
    let text = "warning: x\n# ---\nmore\n";
    let (meta, rest) = parse(text);
    assert_eq!(meta.command, "");
    assert_eq!(rest, text);
}
