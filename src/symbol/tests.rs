use super::*;

const SRC: &str = r#"//! Shapes.
use std::fmt;

/// A builder.
pub struct Builder<T> {
    items: Vec<T>,
}

impl<T: Clone> Builder<T> {
    /// Makes one.
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    fn build(&self) -> Vec<T> {
        self.items.clone()
    }
}

pub trait Shape {
    fn area(&self) -> f64;
}

pub struct Square(f64);

impl Shape for Square {
    fn area(&self) -> f64 {
        self.0 * self.0
    }
}

impl fmt::Display for Square {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "square")
    }
}

pub fn r#type() {}

mod inner {
    pub fn build() {}
}

#[cfg(test)]
mod tests {
    fn build() {}
}
"#;

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-symbol-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/shapes.rs"), SRC).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub mod shapes;\npub fn new() -> u8 { 0 }\n").unwrap();
    dir
}

fn defs() -> Vec<Def> {
    defs_in(SRC, "src/shapes.rs", Path::new("src/shapes.rs")).unwrap()
}

fn hits(query: &str) -> Vec<String> {
    let segs = segments(query);
    defs().iter().filter(|d| d.matches(&segs)).map(Def::line).collect()
}

#[test]
fn finds_items_methods_and_doc_ranges() {
    assert_eq!(hits("Builder"), ["src/shapes.rs:L4-7 pub struct Builder<T>", "src/shapes.rs:L9-18 impl<T: Clone> Builder<T>"]);
    assert_eq!(hits("Builder::new"), ["src/shapes.rs:L10-13 impl<T: Clone> Builder<T>: pub fn new() -> Self"]);
}

#[test]
fn qualifies_by_type_trait_and_module() {
    assert_eq!(hits("build").len(), 3);
    assert_eq!(hits("Builder::build"), ["src/shapes.rs:L15-17 impl<T: Clone> Builder<T>: fn build(&self) -> Vec<T>"]);
    assert_eq!(hits("inner::build"), ["src/shapes.rs:L41 pub fn build()"]);
    assert_eq!(hits("shapes::tests::build"), ["src/shapes.rs:L46 fn build() [test]"]);
    assert_eq!(hits("crate::shapes::Square::area").len(), 1);
    assert_eq!(hits("Shape::area").len(), 2, "trait declaration and impl");
    assert_eq!(hits("Display::fmt").len(), 1);
    assert!(hits("Missing::area").is_empty());
}

#[test]
fn raw_identifiers_match_without_prefix() {
    assert_eq!(hits("type"), ["src/shapes.rs:L38 pub fn r#type()"]);
    assert_eq!(hits("r#type"), ["src/shapes.rs:L38 pub fn r#type()"]);
}

#[test]
fn file_scope_follows_module_layout() {
    assert_eq!(file_scope("src/lib.rs"), Vec::<String>::new());
    assert_eq!(file_scope("src/diag/tests.rs"), ["diag", "tests"]);
    assert_eq!(file_scope("crates/x/src/a/mod.rs"), ["a"]);
    assert_eq!(file_scope("build.rs"), ["build"]);
    // Search root `src/`: paths arrive without the `src` segment.
    assert_eq!(file_scope("diag/tests.rs"), ["diag", "tests"]);
    assert_eq!(file_scope("diag/mod.rs"), ["diag"]);
}

#[test]
fn find_lists_matches_and_suggests_on_miss() {
    let dir = temp_repo("find");
    let (text, code) = find_cmd(&dir, "new", 30);
    assert_eq!(code, 0);
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.contains("src/lib.rs:L2 pub fn new() -> u8"), "{text}");

    let (text, code) = find_cmd(&dir, "buil", 30);
    assert_eq!(code, 1);
    assert!(text.starts_with("no item named `buil`; similar: Builder, Builder::build, build"), "{text}");

    let (text, _) = find_cmd(&dir, "build", 1);
    assert!(text.contains("... 2 more"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_prints_the_definition_with_docs() {
    let dir = temp_repo("read");
    let (text, code) = read_cmd(&dir, "Builder::new", 200).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        text,
        "// src/shapes.rs:L10-13 in impl<T: Clone> Builder<T>\n    /// Makes one.\n    pub fn new() -> Self {\n        Self { items: Vec::new() }\n    }\n"
    );
    let (text, _) = read_cmd(&dir, "Builder", 200).unwrap();
    assert!(text.starts_with("// src/shapes.rs:L4-7\n/// A builder.\npub struct Builder<T> {"), "struct, not its impl:\n{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_skips_tests_and_lists_when_too_long() {
    let dir = temp_repo("ambiguous");
    let (text, code) = read_cmd(&dir, "build", 200).unwrap();
    assert_eq!(code, 0);
    assert_eq!(text.matches("// src/shapes.rs").count(), 2, "both non-test definitions fit:\n{text}");
    assert!(!text.contains("L46"), "{text}");

    let (text, code) = read_cmd(&dir, "build", 3).unwrap();
    assert_eq!(code, 1);
    assert!(text.starts_with("2 definitions of `build` (4 lines)"), "{text}");

    let (text, code) = read_cmd(&dir.join("src/shapes.rs"), "Square::fmt", 2).unwrap();
    assert_eq!(code, 0);
    assert!(text.contains("// ... 1 more line(s), to L35"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_many_reads_multiple_symbols_and_reports_partial_misses() {
    let dir = temp_repo("batch");
    let (text, code) = read_many(&dir, &["Builder::new", "Square::area"], &ReadOptions::default()).unwrap();
    assert_eq!(code, 0);
    assert!(text.contains("pub fn new() -> Self"), "{text}");
    assert!(text.contains("fn area(&self) -> f64"), "{text}");
    assert!(text.find("Builder::new").or_else(|| text.find("pub fn new")).unwrap() < text.find("fn area").unwrap(), "{text}");

    let (text, code) = read_many(&dir, &["Builder::new", "missing_fn"], &ReadOptions::default()).unwrap();
    assert_eq!(code, 1);
    assert!(text.contains("pub fn new() -> Self"), "{text}");
    assert!(text.contains("no item named `missing_fn`"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_doc_only_prints_docs_attrs_and_signature_without_body() {
    let dir = temp_repo("doc-only");
    let extra = r#"/// Verifies multi-line signatures.
#[test]
#[ignore = "slow"]
fn complex<T>(
    a: T,
    b: usize,
) -> bool
where
    T: Clone,
{
    let _ = (a, b);
    true
}

/// One-liner.
fn one_line() { assert!(true); }

/// Huge constant.
const BIG: &str = "line1\nline2\nline3";
"#;
    std::fs::write(dir.join("src/extra.rs"), extra).unwrap();

    let opts = ReadOptions { max_lines: 200, doc_only: true, max_tokens: 0 };
    let (text, code) = read_many(&dir.join("src/extra.rs"), &["complex", "one_line", "BIG"], &opts).unwrap();
    assert_eq!(code, 0);
    assert!(text.contains("/// Verifies multi-line signatures.\n#[test]\n#[ignore = \"slow\"]\nfn complex<T>(\n    a: T,\n    b: usize,\n) -> bool\nwhere\n    T: Clone,\n"), "{text}");
    assert!(!text.contains("let _ = (a, b);"), "{text}");
    assert!(text.contains("/// One-liner.\nfn one_line()\n"), "{text}");
    assert!(!text.contains("assert!(true)"), "{text}");
    assert!(text.contains("/// Huge constant.\nconst BIG: &str\n"), "{text}");
    assert!(!text.contains("line1"), "{text}");

    // Standalone #[test] outside inline #[cfg(test)] mod is also tagged [test] by find.
    let (found, code) = find_cmd(&dir.join("src/extra.rs"), "complex", 30);
    assert_eq!(code, 0);
    assert!(found.contains("[test]"), "{found}");

    // Bodyless trait method and tuple struct keep their full single-line definitions.
    let (text, code) = read_many(&dir.join("src/shapes.rs"), &["Shape::area", "Square", "Builder"], &opts).unwrap();
    assert_eq!(code, 0);
    assert!(text.contains("fn area(&self) -> f64;"), "{text}");
    assert!(text.contains("pub struct Square(f64);"), "{text}");
    assert!(text.contains("/// A builder.\npub struct Builder<T>\n"), "{text}");
    assert!(!text.contains("items: Vec<T>"), "{text}");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn split_read_args_preserves_trailing_path_and_supports_multiple_symbols() {
    let dir = temp_repo("split");
    let dir_s = dir.display().to_string();

    let (syms, p) = split_read_args(vec!["foo".into()], None);
    assert_eq!(syms, ["foo"]);
    assert_eq!(p, PathBuf::from("."));

    let (syms, p) = split_read_args(vec!["foo".into(), dir_s.clone()], None);
    assert_eq!(syms, ["foo"]);
    assert_eq!(p, dir);

    let (syms, p) = split_read_args(vec!["fn1".into(), "fn2".into(), "fn3".into()], None);
    assert_eq!(syms, ["fn1", "fn2", "fn3"]);
    assert_eq!(p, PathBuf::from("."));

    let (syms, p) = split_read_args(vec!["fn1".into(), "fn2".into(), "src/shapes.rs".into()], None);
    assert_eq!(syms, ["fn1", "fn2"]);
    assert_eq!(p, PathBuf::from("src/shapes.rs"));

    // Tests run from the crate root, where Cargo.toml is a file, not a source path.
    let (syms, p) = split_read_args(vec!["fn1".into(), "Cargo.toml".into()], None);
    assert_eq!(syms, ["fn1", "Cargo.toml"]);
    assert_eq!(p, PathBuf::from("."));

    let (syms, p) = split_read_args(vec!["fn1".into(), dir_s], Some(PathBuf::from(".")));
    assert_eq!(syms.len(), 2);
    assert_eq!(p, PathBuf::from("."));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_many_enforces_global_token_budget_across_symbols() {
    let dir = temp_repo("batch-budget");
    let mut src = String::new();
    let mut names = Vec::new();
    for i in 0..10 {
        let name = format!("sym_{i}");
        src.push_str(&format!("pub fn {name}(x: usize) -> usize {{\n    let a = x + {i};\n    let b = a * 2;\n    b + 1\n}}\n\n"));
        names.push(name);
    }
    std::fs::write(dir.join("src/batch.rs"), src).unwrap();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();

    let (unbounded, code) = read_many(&dir, &refs, &ReadOptions::default()).unwrap();
    assert_eq!(code, 0);
    let (budgeted, code) = read_many(&dir, &refs, &ReadOptions { max_lines: 200, doc_only: false, max_tokens: 60 }).unwrap();
    assert_eq!(code, 0);
    assert!(budgeted.len() < unbounded.len(), "expected budget truncation:\n{budgeted}");
    assert!(budgeted.contains("budget: 60 est. tokens"), "{budgeted}");
    assert!(!budgeted.contains("pub fn sym_9"), "{budgeted}");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_many_reports_missing_and_ambiguous_queries_skipped_by_the_budget() {
    let dir = temp_repo("budget-status");
    std::fs::write(
        dir.join("src/bud.rs"),
        "pub fn alpha_first() -> usize {\n    1 + 2 + 3 + 4 + 5 + 6 + 7 + 8\n}\npub mod a {\n    pub fn dup_item() -> u8 {\n        1\n    }\n}\npub mod b {\n    pub fn dup_item() -> u8 {\n        2\n    }\n}\n",
    )
    .unwrap();
    let opts = ReadOptions { max_lines: 2, doc_only: false, max_tokens: 1 };
    assert_eq!(read_many(&dir, &["alpha_first", "no_such_symbol_xyz"], &opts).unwrap().1, 1);
    assert_eq!(read_many(&dir, &["alpha_first", "dup_item"], &opts).unwrap().1, 1);
    assert_eq!(read_many(&dir, &["alpha_first"], &opts).unwrap().1, 0);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_many_bounds_an_oversized_first_line() {
    let dir = temp_repo("budget-huge-line");
    std::fs::write(dir.join("src/huge.rs"), format!("pub const HUGE: &str = \"{}\";\n", "x".repeat(20_000))).unwrap();
    let (text, _) = read_many(&dir, &["HUGE"], &ReadOptions { max_lines: 0, doc_only: false, max_tokens: 50 }).unwrap();
    assert!(text.len() < 400, "{} bytes:\n{text}", text.len());
    assert!(text.contains("pub const HUGE"), "{text}");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cfg_test_module_itself_is_marked_test() {
    let found = hits("shapes::tests");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].ends_with("[test]"), "{found:?}");
    assert!(!hits("shapes::inner")[0].ends_with("[test]"));
}

#[test]
fn doc_truncation_note_reports_the_doc_range_end() {
    let dir = temp_repo("doc-trunc");
    let extra = "/// Doc.\n#[inline]\nfn complex(\n    a: u8,\n) -> u8 {\n    a\n}\n";
    std::fs::write(dir.join("src/extra.rs"), extra).unwrap();
    let opts = ReadOptions { max_lines: 2, doc_only: true, max_tokens: 0 };
    let (text, _) = read_many(&dir.join("src/extra.rs"), &["complex"], &opts).unwrap();
    // Doc + signature span L1-L5; the item runs to L7.
    assert!(text.contains("3 more line(s), to L5;"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn module_qualified_query_works_with_src_as_root() {
    let dir = temp_repo("src-root");
    std::fs::create_dir_all(dir.join("src/geo")).unwrap();
    std::fs::write(dir.join("src/geo/area.rs"), "pub fn calc() {}\n").unwrap();
    let (found, _) = find(&dir.join("src"), "geo::area::calc");
    assert_eq!(found.len(), 1, "{:?}", found.iter().map(Def::line).collect::<Vec<_>>());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn items_in_impls_on_unnamed_types_are_indexed_under_the_trait() {
    let src = "pub trait Sum { fn sum(&self) -> u8; }\nimpl Sum for (u8, u8) {\n    fn sum(&self) -> u8 { self.0 + self.1 }\n}\nimpl Sum for [u8] {\n    fn sum(&self) -> u8 { 0 }\n}\nimpl [u8] {}\n";
    let defs = defs_in(src, "src/lib.rs", Path::new("src/lib.rs")).unwrap();
    let sums: Vec<String> = defs.iter().filter(|d| d.matches(&["Sum", "sum"])).map(Def::line).collect();
    assert_eq!(sums.len(), 3, "trait declaration plus two impls: {sums:?}");
    assert!(sums.iter().any(|l| l.contains("(u8, u8)")), "{sums:?}");
    assert!(!defs.iter().any(|d| d.kind == "impl"), "unnamed self types get no impl entry");
}

#[test]
fn read_starts_at_the_item_column_when_a_neighbour_shares_its_line() {
    let dir = temp_repo("same-line");
    std::fs::write(dir.join("src/compact.rs"), "fn first_one() { other(); } #[inline] fn second_one() -> u8 { 1 }\n").unwrap();
    let file = dir.join("src/compact.rs");
    let doc = ReadOptions { max_lines: 200, doc_only: true, max_tokens: 0 };
    let (text, code) = read_many(&file, &["second_one"], &doc).unwrap();
    assert_eq!(code, 0);
    assert!(text.ends_with("\n#[inline] fn second_one() -> u8\n"), "{text}");
    let (text, _) = read_many(&file, &["second_one"], &ReadOptions::default()).unwrap();
    assert!(!text.contains("first_one"), "{text}");
    // Plain indentation before an item is kept.
    let (text, _) = read_cmd(&dir, "Builder::new", 200).unwrap();
    assert!(text.contains("\n    /// Makes one.\n"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_many_suggests_for_each_missing_query() {
    let dir = temp_repo("multi-miss");
    let (text, code) = read_many(&dir, &["buil", "Builder::new", "squar"], &ReadOptions::default()).unwrap();
    assert_eq!(code, 1);
    assert!(text.contains("no item named `buil`; similar: Builder, Builder::build, build"), "{text}");
    assert!(text.contains("no item named `squar`; similar: Square"), "{text}");
    assert!(text.contains("pub fn new() -> Self"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_many_suggests_again_for_a_repeated_missing_query() {
    let dir = temp_repo("repeat-miss");
    let (text, _) = read_many(&dir, &["squar", "squar"], &ReadOptions::default()).unwrap();
    assert_eq!(text.matches("no item named `squar`; similar: Square").count(), 2, "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn ambiguity_counts_lines_from_ranges_and_doc_bodies() {
    let dir = temp_repo("ambig-ranges");
    let (text, code) = read_many(&dir, &["build"], &ReadOptions { max_lines: 3, doc_only: false, max_tokens: 0 }).unwrap();
    assert_eq!(code, 1);
    assert!(text.starts_with("2 definitions of `build` (4 lines)"), "{text}");
    let (text, code) = read_many(&dir, &["build"], &ReadOptions { max_lines: 3, doc_only: true, max_tokens: 0 }).unwrap();
    assert_eq!(code, 0, "two one-line signatures fit:\n{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}
