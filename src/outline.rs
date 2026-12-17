//! Signature-only outlines of Rust files, so agents read line ranges instead of whole files.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use quote::ToTokens;
use syn::spanned::Spanned;
use syn::{Attribute, Fields, ImplItem, Item, TraitItem, Visibility};

#[derive(Debug, Clone, Default)]
pub struct OutlineOptions {
    /// Only `pub` items (and impl blocks).
    pub pub_only: bool,
    /// Include the first line of each doc comment.
    pub docs: bool,
    /// Expand `#[cfg(test)]` modules instead of collapsing them to one line.
    pub tests: bool,
    /// Include each item's byte size (full lines from leading docs/attributes through closing brace).
    pub bytes: bool,
    /// Estimated-token budget (bytes / 4; `0` = unlimited).
    pub max_tokens: usize,
}

pub fn outline_file(path: &Path, opts: &OutlineOptions) -> Result<String> {
    let src = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    outline_source(&src, opts).with_context(|| format!("parsing {}", path.display()))
}

pub fn outline_source(src: &str, opts: &OutlineOptions) -> Result<String> {
    let file = syn::parse_file(src)?;
    let offsets = opts.bytes.then(|| line_offsets(src));
    let mut out = String::new();
    for item in &file.items {
        item_line(&mut out, item, 0, offsets.as_deref(), opts);
    }
    if opts.max_tokens > 0 {
        let (mut kept, omitted) = cut_lines(&out, opts.max_tokens);
        if omitted > 0 {
            let _ = writeln!(
                kept,
                "// ... {omitted} outline line(s) omitted (budget: {} est. tokens; pass --pub-only or --max-tokens 0)",
                opts.max_tokens
            );
            return Ok(kept);
        }
    }
    Ok(out)
}

/// Keeps the longest prefix of whole lines that fits `max_tokens` (bytes / 4).
/// Unlike `diag::apply_budget`, it never backs up to the last unindented line: in an outline that
/// line is an `impl`/`trait`/`mod` header, and backing up would drop the header and every member
/// that fit. Returns the kept text and the number of lines omitted.
fn cut_lines(body: &str, max_tokens: usize) -> (String, usize) {
    if body.len().div_ceil(4) <= max_tokens {
        return (body.to_string(), 0);
    }
    let mut out = String::new();
    let mut used = 0;
    let mut total = 0;
    let mut keep = 0;
    for l in body.lines() {
        total += 1;
        used += (l.len() + 1).div_ceil(4);
        if used <= max_tokens && keep + 1 == total {
            out.push_str(l);
            out.push('\n');
            keep += 1;
        }
    }
    (out, total - keep)
}

/// Lines of `#[cfg(test)]` modules, used by `audit`.
pub fn inline_test_modules(src: &str) -> Vec<(String, usize, usize)> {
    let Ok(file) = syn::parse_file(src) else { return Vec::new() };
    file.items
        .iter()
        .filter_map(|item| match item {
            Item::Mod(m) if m.content.is_some() && is_cfg_test(&m.attrs) => {
                let s = m.span();
                Some((m.ident.to_string(), s.start().line, s.end().line))
            }
            _ => None,
        })
        .collect()
}

/// Public item names of a file, for the repo map.
pub fn pub_item_names(src: &str) -> Vec<String> {
    let Ok(file) = syn::parse_file(src) else { return Vec::new() };
    file.items
        .iter()
        .filter_map(|item| {
            let (vis, kind, name) = match item {
                Item::Fn(f) => (&f.vis, "fn", f.sig.ident.to_string()),
                Item::Struct(s) => (&s.vis, "struct", s.ident.to_string()),
                Item::Enum(e) => (&e.vis, "enum", e.ident.to_string()),
                Item::Union(u) => (&u.vis, "union", u.ident.to_string()),
                Item::Trait(t) => (&t.vis, "trait", t.ident.to_string()),
                Item::Type(t) => (&t.vis, "type", t.ident.to_string()),
                Item::Const(c) => (&c.vis, "const", c.ident.to_string()),
                Item::Static(s) => (&s.vis, "static", s.ident.to_string()),
                Item::Mod(m) if !is_cfg_test(&m.attrs) => (&m.vis, "mod", m.ident.to_string()),
                Item::Use(u) => (&u.vis, "use", use_tree(&u.tree)),
                _ => return None,
            };
            matches!(vis, Visibility::Public(_)).then(|| format!("{kind} {name}"))
        })
        .collect()
}

pub(crate) fn is_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| a.path().is_ident("cfg") && a.meta.to_token_stream().to_string().replace(' ', "") == "cfg(test)")
}

/// True for `#[test]` and async/framework test attributes like `#[tokio::test]` or `#[core::prelude::v1::test]`.
pub(crate) fn is_test_attr(attr: &Attribute) -> bool {
    attr.path().segments.last().is_some_and(|s| s.ident == "test")
}

/// Inclusive 1-indexed `(start, end)` line range of an item, always including leading outer attributes/doc comments.
pub(crate) fn item_range(s: &impl Spanned, attrs: &[Attribute]) -> (usize, usize) {
    let span = s.span();
    let mut start = span.start().line;
    let mut end = span.end().line;
    for a in attrs {
        let sp = a.span();
        start = start.min(sp.start().line);
        end = end.max(sp.end().line);
    }
    (start, end)
}

/// Starting byte offset of each 1-indexed line, plus `src.len()` as a sentinel at the end.
fn line_offsets(src: &str) -> Vec<usize> {
    let mut offsets = vec![0];
    for (i, b) in src.bytes().enumerate() {
        if b == b'\n' {
            offsets.push(i + 1);
        }
    }
    if *offsets.last().unwrap_or(&0) != src.len() {
        offsets.push(src.len());
    }
    offsets
}

/// Exact byte length of 1-indexed inclusive lines `start..=end`.
fn line_range_bytes(offsets: &[usize], start: usize, end: usize) -> usize {
    let lo = offsets.get(start.saturating_sub(1)).copied().unwrap_or(0);
    let hi = offsets.get(end).copied().or_else(|| offsets.last().copied()).unwrap_or(lo);
    hi.saturating_sub(lo)
}

fn format_range(start: usize, end: usize, offsets: Option<&[usize]>) -> String {
    let r = if start == end { format!("L{start}") } else { format!("L{start}-{end}") };
    match offsets {
        Some(off) => format!("{r} ({}B)", line_range_bytes(off, start, end)),
        None => r,
    }
}

fn doc(attrs: &[Attribute]) -> Option<String> {
    attrs.iter().find_map(|a| {
        if !a.path().is_ident("doc") {
            return None;
        }
        let syn::Meta::NameValue(nv) = &a.meta else { return None };
        let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) = &nv.value else { return None };
        let text = s.value().trim().to_string();
        (!text.is_empty()).then(|| text.chars().take(100).collect())
    })
}

fn is_pub(vis: &Visibility) -> bool {
    !matches!(vis, Visibility::Inherited)
}

/// `[test]`, `[ignore]`, and `[cfg(...)]` labels for an item's attributes.
fn attr_labels(attrs: &[Attribute]) -> String {
    let mut out = String::new();
    for a in attrs {
        if a.path().is_ident("cfg") {
            let _ = write!(out, " [{}]", tidy(&tokens(&a.meta)));
        } else if is_test_attr(a) {
            out.push_str(" [test]");
        } else if a.path().is_ident("ignore") {
            out.push_str(" [ignore]");
        }
    }
    out
}

/// A `use` tree in normal spelling: `a::{B, C}` rather than `a::{ B, C }`.
fn use_tree(tree: &syn::UseTree) -> String {
    tidy(&tokens(tree)).replace("{ ", "{").replace(" }", "}")
}

fn is_macro_export(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| a.path().is_ident("macro_export"))
}

/// A macro invocation in item position: the items it generates are not visible to `syn`.
fn macro_call(mac: &syn::Macro) -> String {
    format!("{}! {{ .. }} [macro items]", tidy(&tokens(&mac.path)))
}

fn push(
    out: &mut String,
    depth: usize,
    s: &impl Spanned,
    text: &str,
    attrs: &[Attribute],
    offsets: Option<&[usize]>,
    opts: &OutlineOptions,
) {
    let (start, end) = item_range(s, attrs);
    let range = format_range(start, end, offsets);
    let indent = "  ".repeat(depth);
    let _ = write!(out, "{indent}{range} {}{}", tidy(text), attr_labels(attrs));
    if opts.docs
        && let Some(d) = doc(attrs)
    {
        let _ = write!(out, "  // {d}");
    }
    out.push('\n');
}

fn item_line(out: &mut String, item: &Item, depth: usize, offsets: Option<&[usize]>, opts: &OutlineOptions) {
    let skip = |vis: &Visibility| opts.pub_only && !is_pub(vis);
    match item {
        Item::Fn(f) if !skip(&f.vis) => {
            push(out, depth, f, &format!("{} {}", vis_str(&f.vis), tokens(&f.sig)), &f.attrs, offsets, opts);
        }
        Item::Struct(s) if !skip(&s.vis) => {
            let head = format!("{} struct {}{}", vis_str(&s.vis), s.ident, tokens(&s.generics));
            push(out, depth, s, &format!("{head}{}", fields(&s.fields)), &s.attrs, offsets, opts);
        }
        Item::Union(u) if !skip(&u.vis) => {
            let head = format!("{} union {}{}", vis_str(&u.vis), u.ident, tokens(&u.generics));
            push(out, depth, u, &format!("{head}{}", fields(&Fields::Named(u.fields.clone()))), &u.attrs, offsets, opts);
        }
        Item::Enum(e) if !skip(&e.vis) => {
            let names: Vec<String> = e.variants.iter().map(|v| v.ident.to_string()).collect();
            let shown = list(&names, 12);
            let text = format!("{} enum {}{} {{ {shown} }}", vis_str(&e.vis), e.ident, tokens(&e.generics));
            push(out, depth, e, &text, &e.attrs, offsets, opts);
        }
        Item::Trait(t) if !skip(&t.vis) => {
            let text = format!("{} trait {}{}", vis_str(&t.vis), t.ident, tokens(&t.generics));
            push(out, depth, t, &text, &t.attrs, offsets, opts);
            for ti in &t.items {
                match ti {
                    TraitItem::Fn(f) => push(out, depth + 1, f, &tokens(&f.sig), &f.attrs, offsets, opts),
                    TraitItem::Type(ty) => push(out, depth + 1, ty, &format!("type {}", ty.ident), &ty.attrs, offsets, opts),
                    TraitItem::Const(c) => {
                        push(out, depth + 1, c, &format!("const {}: {}", c.ident, tokens(&c.ty)), &c.attrs, offsets, opts)
                    }
                    TraitItem::Macro(m) => push(out, depth + 1, m, &macro_call(&m.mac), &m.attrs, offsets, opts),
                    _ => {}
                }
            }
        }
        Item::Impl(i) => {
            let trait_part = i
                .trait_
                .as_ref()
                .map(|(bang, p, _)| format!("{}{} for ", if bang.is_some() { "!" } else { "" }, tokens(p)))
                .unwrap_or_default();
            let text = format!("impl{} {trait_part}{}", tokens(&i.generics), tokens(&i.self_ty));
            push(out, depth, i, &text, &i.attrs, offsets, opts);
            for ii in &i.items {
                match ii {
                    ImplItem::Fn(f) if !skip(&f.vis) || i.trait_.is_some() => {
                        push(out, depth + 1, f, &format!("{} {}", vis_str(&f.vis), tokens(&f.sig)), &f.attrs, offsets, opts)
                    }
                    ImplItem::Const(c) if !skip(&c.vis) || i.trait_.is_some() => {
                        push(out, depth + 1, c, &format!("const {}: {}", c.ident, tokens(&c.ty)), &c.attrs, offsets, opts)
                    }
                    ImplItem::Type(t) => push(out, depth + 1, t, &format!("type {} = {}", t.ident, tokens(&t.ty)), &t.attrs, offsets, opts),
                    ImplItem::Macro(m) => push(out, depth + 1, m, &macro_call(&m.mac), &m.attrs, offsets, opts),
                    _ => {}
                }
            }
        }
        Item::Mod(m) if !skip(&m.vis) => {
            let test = is_cfg_test(&m.attrs);
            push(out, depth, m, &format!("{} mod {}", vis_str(&m.vis), m.ident), &m.attrs, offsets, opts);
            if let (Some((_, items)), false) = (&m.content, test && !opts.tests) {
                for it in items {
                    item_line(out, it, depth + 1, offsets, opts);
                }
            }
        }
        Item::Const(c) if !skip(&c.vis) => {
            push(out, depth, c, &format!("{} const {}: {}", vis_str(&c.vis), c.ident, tokens(&c.ty)), &c.attrs, offsets, opts)
        }
        Item::Static(s) if !skip(&s.vis) => {
            push(out, depth, s, &format!("{} static {}: {}", vis_str(&s.vis), s.ident, tokens(&s.ty)), &s.attrs, offsets, opts)
        }
        Item::Type(t) if !skip(&t.vis) => push(
            out,
            depth,
            t,
            &format!("{} type {}{} = {}", vis_str(&t.vis), t.ident, tokens(&t.generics), tokens(&t.ty)),
            &t.attrs,
            offsets,
            opts,
        ),
        Item::Use(u) if is_pub(&u.vis) => {
            push(out, depth, u, &format!("{} use {}", vis_str(&u.vis), use_tree(&u.tree)), &u.attrs, offsets, opts)
        }
        Item::Macro(m) => match &m.ident {
            Some(ident) if !opts.pub_only || is_macro_export(&m.attrs) => {
                push(out, depth, m, &format!("macro_rules! {ident}"), &m.attrs, offsets, opts)
            }
            Some(_) => {}
            None => push(out, depth, m, &macro_call(&m.mac), &m.attrs, offsets, opts),
        },
        _ => {}
    }
}

fn fields(f: &Fields) -> String {
    match f {
        Fields::Named(n) => {
            let parts: Vec<String> = n
                .named
                .iter()
                .map(|f| format!("{}: {}", f.ident.as_ref().map(|i| i.to_string()).unwrap_or_default(), tokens(&f.ty)))
                .collect();
            format!(" {{ {} }}", list(&parts, 8))
        }
        Fields::Unnamed(u) => {
            let parts: Vec<String> = u.unnamed.iter().map(|f| tokens(&f.ty)).collect();
            format!("({})", list(&parts, 8))
        }
        Fields::Unit => String::new(),
    }
}

fn list(items: &[String], max: usize) -> String {
    if items.len() <= max { items.join(", ") } else { format!("{}, ... +{}", items[..max].join(", "), items.len() - max) }
}

fn vis_str(v: &Visibility) -> String {
    tokens(v)
}

pub(crate) fn tokens(t: &impl ToTokens) -> String {
    t.to_token_stream().to_string()
}

/// Turns `proc_macro2` token spacing (`Vec < u8 >`) back into normal Rust spelling.
pub fn tidy(s: &str) -> String {
    let mut t = s.trim().to_string();
    for (from, to) in [
        (" :: ", "::"),
        (":: ", "::"),
        (" ::", "::"),
        (" ,", ","),
        (" ;", ";"),
        ("( ", "("),
        (" )", ")"),
        ("[ ", "["),
        (" ]", "]"),
        (" < ", "<"),
        ("< ", "<"),
        (" >", ">"),
        (" (", "("),
        ("& '", "&'"),
        ("& ", "&"),
        (" :", ":"),
        (" !", "!"),
        ("# [", "#["),
        (" ?", "?"),
    ] {
        t = t.replace(from, to);
    }
    t = t
        .replace("->(", "-> (")
        .replace(",(", ", (")
        .replace("=(", "= (")
        .replace(":(", ": (")
        .replace("&mut(", "&mut (")
        .replace(",)", ")")
        .replace(",>", ">");
    t.replace("  ", " ").trim_start().to_string()
}

#[cfg(test)]
mod tests;
