use super::*;

const SRC: &str = r#"
//! Module docs.
use std::collections::HashMap;

/// Builds things.
pub struct Builder<'a, T: Clone> {
    pub name: &'a str,
    items: Vec<T>,
}

pub enum Mode { Fast, Slow, Custom(u32) }

pub trait Shape {
    fn area(&self) -> f64;
    const SIDES: u32;
}

impl<'a, T: Clone> Builder<'a, T> {
    pub fn new(name: &'a str) -> Self {
        Self { name, items: Vec::new() }
    }

    fn helper(&mut self, x: Option<&T>) -> Result<(), String> {
        Ok(())
    }
}

impl Shape for Mode {
    fn area(&self) -> f64 { 1.0 }
    const SIDES: u32 = 0;
}

pub(crate) fn internal(map: &HashMap<String, Vec<u8>>) -> impl Iterator<Item = u8> + '_ {
    map.values().flatten().copied()
}

macro_rules! noop { () => {}; }

#[cfg(test)]
mod tests {
    #[test]
    fn works() {}
}
"#;

#[test]
fn outlines_signatures_with_line_ranges() {
    let out = outline_source(SRC, &OutlineOptions::default()).unwrap();
    let expected = "\
L5-9 pub struct Builder<'a, T: Clone> { name: &'a str, items: Vec<T> }
L11 pub enum Mode { Fast, Slow, Custom }
L13-16 pub trait Shape
  L14 fn area(&self) -> f64
  L15 const SIDES: u32
L18-26 impl<'a, T: Clone> Builder<'a, T>
  L19-21 pub fn new(name: &'a str) -> Self
  L23-25 fn helper(&mut self, x: Option<&T>) -> Result<(), String>
L28-31 impl Shape for Mode
  L29 fn area(&self) -> f64
  L30 const SIDES: u32
L33-35 pub(crate) fn internal(map: &HashMap<String, Vec<u8>>) -> impl Iterator<Item = u8> + '_
L37 macro_rules! noop
L39-43 mod tests [cfg(test)]
";
    assert_eq!(out, expected);
}

#[test]
fn pub_only_and_docs() {
    let out = outline_source(SRC, &OutlineOptions { pub_only: true, docs: true, ..Default::default() }).unwrap();
    assert!(out.contains("L5-9 pub struct Builder<'a, T: Clone> { name: &'a str, items: Vec<T> }  // Builds things."));
    assert!(!out.contains("helper"));
    assert!(!out.contains("macro_rules"));
    assert!(!out.contains("mod tests"));
}

#[test]
fn expands_test_modules_on_request() {
    let out = outline_source(SRC, &OutlineOptions { tests: true, ..Default::default() }).unwrap();
    assert!(out.ends_with("L39-43 mod tests [cfg(test)]\n  L41-42 fn works() [test]\n"), "{out}");
}

#[test]
fn tidies_token_spacing() {
    let sig: syn::Signature = syn::parse_str("fn f<'a,>(x: &'a mut Vec<(u8, u16)>, y: (u8, u8),) -> (A, B)").unwrap();
    assert_eq!(tidy(&tokens(&sig)), "fn f<'a>(x: &'a mut Vec<(u8, u16)>, y: (u8, u8)) -> (A, B)");
}

#[test]
fn finds_inline_test_modules() {
    assert_eq!(inline_test_modules(SRC), vec![("tests".to_string(), 39, 43)]);
}

#[test]
fn lists_pub_items() {
    assert_eq!(pub_item_names(SRC), vec!["struct Builder", "enum Mode", "trait Shape"]);
}

const EXTRA: &str = r#"
pub use crate::a::{B, C as D};
pub(crate) use self::inner::*;
use std::fmt;

#[cfg(feature = "fast")]
pub fn fast() {}

#[cfg(not(unix))]
#[cfg(debug_assertions)]
struct Win;

thread_local! {
    static X: u8 = 0;
}

#[macro_export]
macro_rules! exported { () => {}; }

impl Win {
    my_methods!();
}
"#;

#[test]
fn shows_reexports_cfg_and_macro_items() {
    let out = outline_source(EXTRA, &OutlineOptions::default()).unwrap();
    let expected = "\
L2 pub use crate::a::{B, C as D}
L3 pub(crate) use self::inner::*
L6-7 pub fn fast() [cfg(feature = \"fast\")]
L9-11 struct Win [cfg(not(unix))] [cfg(debug_assertions)]
L13-15 thread_local! { .. } [macro items]
L17-18 macro_rules! exported
L20-22 impl Win
  L21 my_methods! { .. } [macro items]
";
    assert_eq!(out, expected);
}

#[test]
fn pub_only_keeps_reexports_exported_macros_and_macro_items() {
    let out = outline_source(EXTRA, &OutlineOptions { pub_only: true, ..Default::default() }).unwrap();
    assert!(out.contains("L2 pub use crate::a::{B, C as D}"), "{out}");
    assert!(out.contains("L17-18 macro_rules! exported"), "{out}");
    assert!(out.contains("L13-15 thread_local!"), "{out}");
    assert!(!out.contains("struct Win"), "{out}");
    assert!(!out.contains("std::fmt"), "{out}");
}

#[test]
fn lists_pub_reexports() {
    assert_eq!(pub_item_names(EXTRA), vec!["use crate::a::{B, C as D}", "fn fast"]);
}

#[test]
fn tags_test_ignore_cfg_and_starts_at_leading_docs_and_attrs() {
    let src = "\
/// Helper doc.
fn helper() {}

/// Test doc.
#[test]
fn unit_test() {}

#[tokio::test]
#[ignore = \"slow\"]
#[cfg(unix)]
async fn slow_async_test() {}
";
    let out = outline_source(src, &OutlineOptions { docs: true, ..Default::default() }).unwrap();
    let expected = "\
L1-2 fn helper()  // Helper doc.
L4-6 fn unit_test() [test]  // Test doc.
L8-11 async fn slow_async_test() [test] [ignore] [cfg(unix)]
";
    assert_eq!(out, expected);
}

#[test]
fn bytes_flag_reports_exact_item_byte_sizes() {
    let src = "/// Doc.\n#[test]\nfn a() {\n    let x = 1;\n}\n\nfn b() {}\n";
    let a_bytes = "/// Doc.\n#[test]\nfn a() {\n    let x = 1;\n}\n".len();
    let b_bytes = "fn b() {}\n".len();
    let out = outline_source(src, &OutlineOptions { bytes: true, ..Default::default() }).unwrap();
    assert_eq!(out, format!("L1-5 ({a_bytes}B) fn a() [test]\nL7 ({b_bytes}B) fn b()\n"));

    // Also verify CRLF line endings.
    let crlf = src.replace('\n', "\r\n");
    let a_crlf = "/// Doc.\r\n#[test]\r\nfn a() {\r\n    let x = 1;\r\n}\r\n".len();
    let b_crlf = "fn b() {}\r\n".len();
    let out_crlf = outline_source(&crlf, &OutlineOptions { bytes: true, ..Default::default() }).unwrap();
    assert_eq!(out_crlf, format!("L1-5 ({a_crlf}B) fn a() [test]\nL7 ({b_crlf}B) fn b()\n"));
}

#[test]
fn outline_respects_token_budget() {
    let mut src = String::new();
    for i in 0..20 {
        src.push_str(&format!("pub fn function_with_long_name_{i}(arg: usize) -> usize {{ arg + {i} }}\n"));
    }
    let full = outline_source(&src, &OutlineOptions::default()).unwrap();
    let budgeted = outline_source(&src, &OutlineOptions { max_tokens: 40, ..Default::default() }).unwrap();
    assert!(budgeted.len() < full.len(), "expected truncation:\n{budgeted}");
    assert!(budgeted.contains("outline line(s) omitted (budget: 40 est. tokens"), "{budgeted}");
}

#[test]
fn budget_keeps_impl_header_and_members_that_fit() {
    let mut src = String::from("fn small() {}\nstruct S;\nimpl S {\n");
    for i in 0..40 {
        src.push_str(&format!("    pub fn method_with_a_long_name_{i}(&self, arg: usize) -> usize {{ arg }}\n"));
    }
    src.push_str("}\n");
    let out = outline_source(&src, &OutlineOptions { max_tokens: 120, ..Default::default() }).unwrap();
    assert!(out.contains("impl S"), "impl header dropped:\n{out}");
    assert!(out.contains("method_with_a_long_name_0("), "members that fit dropped:\n{out}");
    assert!(!out.contains("method_with_a_long_name_39("), "expected truncation:\n{out}");
    assert!(out.contains("outline line(s) omitted"), "{out}");
}

#[test]
fn pub_only_keeps_trait_impl_consts_and_unions() {
    let src = "pub union Bits { a: u32, b: f32 }\nunion Hidden { a: u8 }\npub trait T { const N: u8; }\npub struct S;\nimpl T for S {\n    const N: u8 = 1;\n}\n";
    let out = outline_source(src, &OutlineOptions { pub_only: true, ..Default::default() }).unwrap();
    assert!(out.contains("pub union Bits { a: u32, b: f32 }"), "{out}");
    assert!(!out.contains("Hidden"), "{out}");
    assert_eq!(out.matches("const N: u8").count(), 2, "trait declaration and impl: {out}");
    assert_eq!(pub_item_names(src), ["union Bits", "trait T", "struct S"]);
}
