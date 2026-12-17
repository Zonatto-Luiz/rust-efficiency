//! Reproducible token-efficiency tests against the bundled fixtures and this crate's own sources.

use std::path::Path;

use rust_efficiency::audit::tokens;
use rust_efficiency::diag::{Options, compact, parse};
use rust_efficiency::map::{map, rust_files};
use rust_efficiency::outline::{OutlineOptions, outline_file};
use rust_efficiency::symbol::read_cmd;

fn reduction_pct(raw: usize, compact: usize) -> f64 {
    assert!(raw > 0);
    (raw as f64 - compact as f64) * 100.0 / raw as f64
}

#[test]
fn compacts_error_diagnostics_by_over_60_percent() {
    let raw = include_str!("data/errors.check.raw.txt");
    let jsonl = include_str!("data/errors.check.jsonl");
    let (diags, _) = parse(jsonl);
    let report = compact(&diags, &Options::default());

    let pct = reduction_pct(tokens(raw), tokens(&report.text));
    assert!(pct >= 60.0, "expected >= 60% reduction, got {pct:.1}% ({} -> {} tokens)", tokens(raw), tokens(&report.text));
    for code in ["E0425", "E0308", "E0277", "E0499"] {
        assert!(report.text.contains(code), "compacted output dropped error code {code}:\n{}", report.text);
    }
}

#[test]
fn compacts_clippy_warnings_by_over_60_percent() {
    let raw = include_str!("data/warnings.clippy.raw.txt");
    let jsonl = include_str!("data/warnings.clippy.jsonl");
    let (diags, _) = parse(jsonl);
    let report = compact(&diags, &Options::default());

    let pct = reduction_pct(tokens(raw), tokens(&report.text));
    assert!(pct >= 60.0, "expected >= 60% reduction, got {pct:.1}% ({} -> {} tokens)", tokens(raw), tokens(&report.text));
    for lint in ["clippy::needless_return", "clippy::ptr_arg", "clippy::len_zero", "clippy::needless_range_loop"] {
        assert!(report.text.contains(lint), "compacted output dropped lint {lint}:\n{}", report.text);
    }
    assert!(report.fixable > 0, "expected auto-fixable clippy warnings to be counted");
}

#[test]
fn outline_cuts_large_source_files_by_over_80_percent() {
    for rel in ["src/diag.rs", "src/audit.rs"] {
        let path = Path::new(rel);
        let full = std::fs::read_to_string(path).unwrap();
        let outlined = outline_file(path, &OutlineOptions::default()).unwrap();
        let pct = reduction_pct(tokens(&full), tokens(&outlined));
        assert!(pct >= 80.0, "{rel}: expected >= 80% outline reduction, got {pct:.1}% ({} -> {} tokens)", tokens(&full), tokens(&outlined));
    }
}

#[test]
fn map_cuts_repo_overview_by_over_95_percent() {
    let src = Path::new("src");
    let full_tokens: usize = rust_files(src).into_iter().filter_map(|p| std::fs::read_to_string(p).ok()).map(|s| tokens(&s)).sum();
    let mapped = map(src, false).unwrap();
    let pct = reduction_pct(full_tokens, tokens(&mapped));
    assert!(pct >= 95.0, "expected >= 95% map reduction, got {pct:.1}% ({full_tokens} -> {} tokens)", tokens(&mapped));
}

#[test]
fn symbol_read_cuts_single_item_lookup_by_over_80_percent() {
    let full = std::fs::read_to_string("src/diag.rs").unwrap();
    let (item, code) = read_cmd(Path::new("src"), "run_compact", 200).unwrap();
    assert_eq!(code, 0);
    assert!(item.contains("pub fn run_compact"));
    let pct = reduction_pct(tokens(&full), tokens(&item));
    assert!(pct >= 80.0, "expected >= 80% read reduction, got {pct:.1}% ({} -> {} tokens)", tokens(&full), tokens(&item));
}
