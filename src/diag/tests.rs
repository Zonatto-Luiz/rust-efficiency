use super::*;

const ERRORS_JSON: &str = include_str!("../../tests/data/errors.check.jsonl");
const ERRORS_RAW: &str = include_str!("../../tests/data/errors.check.raw.txt");
const CLIPPY_JSON: &str = include_str!("../../tests/data/warnings.clippy.jsonl");
const CLIPPY_RAW: &str = include_str!("../../tests/data/warnings.clippy.raw.txt");

fn report(json: &str) -> Report {
    let (diags, _) = parse(json);
    compact(&diags, &Options::default())
}

#[test]
fn keeps_every_error_code_and_location() {
    let r = report(ERRORS_JSON);
    assert_eq!(r.errors, 8);
    for needle in ["E0425", "E0308", "E0499", "E0277", "src/lib.rs:64:18", "src/lib.rs:78:23", "src/lib.rs:84:19"] {
        assert!(r.text.contains(needle), "missing {needle} in:\n{}", r.text);
    }
}

#[test]
fn hides_warnings_when_errors_exist() {
    let r = report(ERRORS_JSON);
    assert_eq!(r.warnings, 6);
    assert!(!r.text.contains("unused variable"));
}

#[test]
fn applies_suggestions_to_the_source_line() {
    let r = report(ERRORS_JSON);
    assert!(r.text.contains("`let second: u32 = (b + 1).try_into().unwrap();`"), "{}", r.text);
}

#[test]
fn borrow_error_keeps_secondary_labels() {
    let r = report(ERRORS_JSON);
    assert!(r.text.contains("77: first mutable borrow occurs here"), "{}", r.text);
}

#[test]
fn errors_are_much_smaller_than_raw() {
    let r = report(ERRORS_JSON);
    assert!(r.text.len() * 2 < ERRORS_RAW.len(), "compact {} vs raw {}:\n{}", r.text.len(), ERRORS_RAW.len(), r.text);
}

#[test]
fn groups_repeated_warnings_and_counts_fixable() {
    let r = report(CLIPPY_JSON);
    assert_eq!(r.errors, 0);
    assert!(r.text.contains("warning[unused_variables] x6"), "{}", r.text);
    assert!(r.fixable > 0);
    assert!(r.text.len() * 2 < CLIPPY_RAW.len(), "compact {} vs raw {}", r.text.len(), CLIPPY_RAW.len());
}

#[test]
fn drops_exact_duplicates() {
    let doubled = format!("{ERRORS_JSON}\n{ERRORS_JSON}");
    let r = report(&doubled);
    assert_eq!(r.errors, 8);
    assert!(r.duplicates >= 14);
}

#[test]
fn budget_keeps_small_output_whole() {
    let r = report(ERRORS_JSON);
    assert_eq!(apply_budget(&r.text, 2000), (r.text.clone(), 0));
    assert_eq!(apply_budget(&r.text, 0), (r.text.clone(), 0));
}

#[test]
fn budget_cuts_at_a_diagnostic_boundary() {
    let body = "error a\n  help: x\nerror b\n  note: one\n  note: two\n  note: three\nerror c\n";
    let (kept, omitted) = apply_budget(body, 8);
    assert_eq!(kept, "error a\n  help: x\n");
    assert_eq!(omitted, 5);
}

#[test]
fn budget_cuts_mid_entry_when_the_first_entry_is_too_big() {
    let body = format!("error a\n{}", "  detail line\n".repeat(20));
    let (kept, omitted) = apply_budget(&body, 10);
    assert!(kept.starts_with("error a\n") && kept.len() <= 40, "{kept}");
    assert_eq!(kept.lines().count() + omitted, 21);
}

#[test]
fn shortens_module_paths() {
    assert_eq!(shorten("`std::fmt::Display` for `crate::a::B`"), "`Display` for `B`");
    assert_eq!(shorten("use `std::io::stdin()`"), "use `std::io::stdin()`");
}

#[test]
fn elides_deep_generics() {
    assert_eq!(elide_generics("Query<(A, Option<&B<C<D>>>), With<P>>", 2), "Query<(A, Option<&B<..>>), With<P>>");
    assert_eq!(elide_generics("fn() -> Vec<u8>", 1), "fn() -> Vec<u8>");
}

#[test]
fn message_format_goes_before_double_dash() {
    let args: Vec<String> = ["--all-targets", "--", "-D", "warnings"].map(String::from).to_vec();
    assert_eq!(cargo_args(&args), ["--all-targets", "--message-format=json", "--", "-D", "warnings"]);
    assert_eq!(cargo_args(&[]), ["--message-format=json"]);
}

#[test]
fn long_suggestion_lines_show_only_the_edit() {
    let span = |col: usize, end: usize, rep: &str| Span {
        file_name: "a.rs".into(),
        line_start: 3,
        line_end: 3,
        column_start: col,
        column_end: end,
        is_primary: true,
        label: None,
        suggested_replacement: Some(rep.into()),
        suggestion_applicability: None,
        text: vec![SpanText { text: format!("{}let x: u32 = v.len();{}", "a".repeat(80), "b".repeat(80)) }],
    };
    let child = Diagnostic {
        message: "convert".into(),
        code: None,
        level: "help".into(),
        spans: vec![span(94, 101, "v.len().try_into().unwrap()")],
        children: vec![],
        rendered: None,
    };
    let fixed = apply_suggestion(&child).unwrap();
    assert!(fixed.starts_with("3: `...") && fixed.ends_with("...`"), "{fixed}");
    assert!(fixed.contains("let x: u32 = v.len().try_into().unwrap();"), "{fixed}");
    assert!(fixed.len() < 120, "{fixed}");
}

#[test]
fn filters_progress_from_stderr() {
    let err =
        "   Compiling foo v0.1.0\n    Finished `dev` profile\nerror: linking with `cc` failed\nwarning: `foo` (lib) generated 2 warnings\n";
    assert_eq!(filter_stderr(err), vec!["error: linking with `cc` failed".to_string()]);
}

#[test]
fn passing_test_output_from_show_output_is_not_a_failure() {
    let out: Vec<String> = "running 2 tests
test a ... ok
test b ... FAILED

successes:

---- a stdout ----
hello from a

successes:
    a

failures:

---- b stdout ----
thread 'b' panicked at src/lib.rs:1:1:
boom

failures:
    b

test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
"
    .lines()
    .map(String::from)
    .collect();
    let s = filter_tests(&out);
    assert_eq!(s.failed_names, vec!["b"]);
    assert!(!s.output.iter().any(|l| l.contains("hello from a")), "{:?}", s.output);
    assert!(s.output.iter().any(|l| l.contains("boom")), "{:?}", s.output);
}

#[test]
fn keeps_only_failing_tests() {
    let out: Vec<String> = "running 3 tests
test a ... ok
test b ... FAILED
test c ... ok

failures:

---- b stdout ----

thread 'b' panicked at src/lib.rs:10:5:
assertion `left == right` failed
  left: 1
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    b

test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
"
    .lines()
    .map(String::from)
    .collect();
    let s = filter_tests(&out);
    assert_eq!((s.passed, s.failed, s.ignored), (2, 1, 0));
    assert_eq!(s.failed_names, vec!["b"]);
    assert_eq!(
        s.output,
        vec!["---- b stdout ----", "thread 'b' panicked at src/lib.rs:10:5:", "assertion `left == right` failed", "  left: 1", " right: 2"]
    );
}

#[test]
fn long_test_failures_keep_head_tail_and_truncate_long_lines() {
    let mut lines = vec![
        "failures:".to_string(),
        "---- ui::drawing_pin stdout ----".to_string(),
        "thread 'ui::drawing_pin' panicked at src/ui.rs:624:9:".to_string(),
        "assertion `left == right` failed:".to_string(),
    ];
    let wide = format!("Some(Node {{ {} }})", "x".repeat(600));
    for i in 0..40 {
        lines.push(format!("node {i}: {wide}"));
    }
    lines.push("  left: 5126575523888208632".into());
    lines.push(" right: 2997667681704394106".into());
    lines.push("---- other::overflow stdout ----".into());
    lines.push("thread 'other::overflow' panicked at src/shop.rs:656:9:".into());
    lines.push("attempt to multiply with overflow".into());
    lines.push("failures:".into());
    lines.push("    ui::drawing_pin".into());
    lines.push("    other::overflow".into());
    lines.push("test result: FAILED. 10 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out".into());

    let s = filter_tests(&lines);
    assert_eq!((s.passed, s.failed), (10, 2));
    assert_eq!(s.failed_names, vec!["ui::drawing_pin", "other::overflow"]);
    let joined = s.output.join("\n");
    assert!(joined.contains("panicked at src/ui.rs:624:9:"), "{joined}");
    assert!(joined.contains("left: 5126575523888208632"), "{joined}");
    assert!(joined.contains("right: 2997667681704394106"), "{joined}");
    assert!(joined.contains("line(s) omitted"), "{joined}");
    assert!(joined.contains("other::overflow"), "{joined}");
    assert!(s.output.iter().all(|l| l.chars().count() <= TEST_MAX_LINE + 3), "line too long: {:?}", s.output);
}

#[test]
fn failed_names_are_listed_when_nocapture_leaves_no_output_blocks() {
    let out: Vec<String> = "running 2 tests
boom from b
test b ... FAILED
test a ... ok

failures:

failures:
    b

test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
"
    .lines()
    .map(String::from)
    .collect();
    let s = filter_tests(&out);
    assert_eq!((s.failed_names.clone(), s.names_without_output), (vec!["b".to_string()], 1));
    assert_eq!(failed_names_line(&s, false).as_deref(), Some("failed tests (1): b"));
}

#[test]
fn failed_names_are_not_repeated_when_every_block_is_shown() {
    let out: Vec<String> = "failures:\n---- b stdout ----\nboom\nfailures:\n    b\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out"
        .lines()
        .map(String::from)
        .collect();
    let s = filter_tests(&out);
    assert_eq!(s.names_without_output, 0);
    assert_eq!(failed_names_line(&s, false), None);
    assert!(failed_names_line(&s, true).is_some());
}

#[test]
fn leading_separator_dropped_by_clap_is_restored() {
    let v = |s: &[&str]| s.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    // `clippy -- -D warnings`: clap returns the args without the `--`.
    assert_eq!(restore_separator(&v(&["--", "-D", "warnings"]), v(&["-D", "warnings"])), v(&["--", "-D", "warnings"]));
    assert_eq!(
        cargo_args(&restore_separator(&v(&["--", "-D", "warnings"]), v(&["-D", "warnings"]))),
        v(&["--message-format=json", "--", "-D", "warnings"])
    );
    // A `--` after other args already reaches us.
    let mid = v(&["--all-targets", "--", "-D", "warnings"]);
    assert_eq!(restore_separator(&mid, mid.clone()), mid);
    assert_eq!(restore_separator(&v(&["-p", "x"]), v(&["-p", "x"])), v(&["-p", "x"]));
    assert_eq!(restore_separator(&[], vec![]), Vec::<String>::new());
    // Only when the rest matches what clap parsed.
    assert_eq!(restore_separator(&v(&["--", "a"]), v(&["b"])), v(&["b"]));
}
