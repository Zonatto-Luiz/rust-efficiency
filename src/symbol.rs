//! `find` and `read`: locate Rust items by name and print their definition, instead of grep plus whole-file reads.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{Attribute, Fields, Ident, ImplItem, Item, TraitItem, Type, Visibility};

use crate::map::{rel, rust_files};
use crate::outline::{is_cfg_test, is_test_attr, item_range, tidy, tokens};

#[derive(Debug, Clone, PartialEq)]
pub struct Def {
    pub file: String,
    pub path: PathBuf,
    pub start: usize,
    /// 0-indexed char column where the item (including outer attributes) starts on line `start`.
    pub start_col: usize,
    pub end: usize,
    /// 1-indexed line and 0-indexed char column where the item's body starts (`{` or `=`), if any.
    pub body_start: Option<(usize, usize)>,
    pub name: String,
    pub kind: &'static str,
    /// Qualifier paths a query may use, outermost first (`["diag", "Report"]`); trait impl items have a second one with the trait.
    pub scopes: Vec<Vec<String>>,
    /// The enclosing `impl ...` or `trait ...` header, for items inside one.
    pub owner: Option<String>,
    pub signature: String,
    /// Inside a `#[cfg(test)]` module or annotated with `#[test]` / `#[*::test]`.
    pub test: bool,
}

impl Def {
    fn range(&self) -> String {
        if self.start == self.end { format!("L{}", self.start) } else { format!("L{}-{}", self.start, self.end) }
    }

    pub fn line(&self) -> String {
        let owner = self.owner.as_deref().map(|o| format!("{o}: ")).unwrap_or_default();
        let test = if self.test { " [test]" } else { "" };
        format!("{}:{} {owner}{}{test}", self.file, self.range(), self.signature)
    }

    fn matches(&self, query: &[&str]) -> bool {
        let Some((name, quals)) = query.split_last() else { return false };
        *name == self.name
            && (quals.is_empty()
                || self.scopes.iter().any(|s| s.len() >= quals.len() && s[s.len() - quals.len()..].iter().zip(quals).all(|(a, b)| a == b)))
    }
}

/// `Type::method` / `module::item` / `name`, ignoring a leading `crate::`, `self::` or `super::` and any `r#` prefix.
fn segments(query: &str) -> Vec<&str> {
    let segs: Vec<&str> =
        query.trim().split("::").map(|s| s.trim()).map(|s| s.strip_prefix("r#").unwrap_or(s)).filter(|s| !s.is_empty()).collect();
    let skip = segs.iter().take_while(|s| matches!(**s, "crate" | "self" | "super")).count();
    segs[skip..].to_vec()
}

/// Module path implied by a file's location: `src/diag/tests.rs` is `diag::tests`, `src/lib.rs` is the crate root.
fn file_scope(rel_path: &str) -> Vec<String> {
    let parts: Vec<&str> = rel_path.trim_end_matches(".rs").split('/').collect();
    // Without a `src` segment (e.g. the search root is `src/` itself) keep every segment: queries match scope
    // suffixes, so an extra leading directory such as `tests/` is harmless, but a missing parent module is not.
    let after_src = parts.iter().rposition(|p| *p == "src").map_or(&parts[..], |i| &parts[i + 1..]);
    let mut scope: Vec<String> = after_src.iter().map(|s| s.to_string()).collect();
    if scope.last().is_some_and(|s| matches!(s.as_str(), "lib" | "main" | "mod")) {
        scope.pop();
    }
    scope
}

/// Every named item in one file's source.
pub fn defs_in(src: &str, file: &str, path: &Path) -> Result<Vec<Def>> {
    let parsed = syn::parse_file(src)?;
    let mut walk = Walk { file, path, out: Vec::new() };
    walk.items(&parsed.items, &mut file_scope(file), false);
    Ok(walk.out)
}

struct Walk<'a> {
    file: &'a str,
    path: &'a Path,
    out: Vec<Def>,
}

fn span_lc(span: proc_macro2::Span) -> (usize, usize) {
    let p = span.start();
    (p.line, p.column)
}

impl Walk<'_> {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        s: &impl Spanned,
        attrs: &[Attribute],
        body_start: Option<(usize, usize)>,
        name: &Ident,
        kind: &'static str,
        scopes: Vec<Vec<String>>,
        owner: Option<String>,
        signature: String,
        test: bool,
    ) {
        let (start, end) = item_range(s, attrs);
        let start_col = std::iter::once(s.span())
            .chain(attrs.iter().map(Spanned::span))
            .map(|sp| sp.start())
            .filter(|p| p.line == start)
            .map(|p| p.column)
            .min()
            .unwrap_or(0);
        self.out.push(Def {
            file: self.file.to_string(),
            path: self.path.to_path_buf(),
            start,
            start_col,
            end,
            body_start,
            name: name.unraw().to_string(),
            kind,
            scopes,
            owner,
            signature: tidy(&signature),
            test,
        });
    }

    fn items(&mut self, items: &[Item], scope: &mut Vec<String>, test: bool) {
        for item in items {
            let here = vec![scope.clone()];
            match item {
                Item::Fn(f) => {
                    let is_test = test || f.attrs.iter().any(is_test_attr);
                    let body = Some(span_lc(f.block.brace_token.span.open()));
                    self.push(f, &f.attrs, body, &f.sig.ident, "fn", here, None, format!("{} {}", vis(&f.vis), tokens(&f.sig)), is_test);
                }
                Item::Struct(s) => {
                    let sig = format!("{} struct {}{}", vis(&s.vis), s.ident, tokens(&s.generics));
                    let body = match &s.fields {
                        Fields::Named(n) => Some(span_lc(n.brace_token.span.open())),
                        Fields::Unnamed(_) | Fields::Unit => None,
                    };
                    self.push(s, &s.attrs, body, &s.ident, "struct", here, None, sig, test);
                }
                Item::Enum(e) => {
                    let sig = format!("{} enum {}{}", vis(&e.vis), e.ident, tokens(&e.generics));
                    let body = Some(span_lc(e.brace_token.span.open()));
                    self.push(e, &e.attrs, body, &e.ident, "enum", here, None, sig, test);
                }
                Item::Union(u) => {
                    let sig = format!("{} union {}{}", vis(&u.vis), u.ident, tokens(&u.generics));
                    let body = Some(span_lc(u.fields.brace_token.span.open()));
                    self.push(u, &u.attrs, body, &u.ident, "union", here, None, sig, test);
                }
                Item::Type(t) => {
                    let sig = format!("{} type {}{} = {}", vis(&t.vis), t.ident, tokens(&t.generics), tokens(&t.ty));
                    self.push(t, &t.attrs, None, &t.ident, "type", here, None, sig, test);
                }
                Item::Const(c) => {
                    let sig = format!("{} const {}: {}", vis(&c.vis), c.ident, tokens(&c.ty));
                    let body = Some(span_lc(c.eq_token.span()));
                    self.push(c, &c.attrs, body, &c.ident, "const", here, None, sig, test);
                }
                Item::Static(s) => {
                    let sig = format!("{} static {}: {}", vis(&s.vis), s.ident, tokens(&s.ty));
                    let body = Some(span_lc(s.eq_token.span()));
                    self.push(s, &s.attrs, body, &s.ident, "static", here, None, sig, test);
                }
                Item::Macro(m) => {
                    if let Some(ident) = &m.ident {
                        let body = Some(span_lc(m.mac.delimiter.span().open()));
                        self.push(m, &m.attrs, body, ident, "macro", here, None, format!("macro_rules! {ident}"), test);
                    }
                }
                Item::Trait(t) => {
                    let header = format!("{} trait {}{}", vis(&t.vis), t.ident, tokens(&t.generics));
                    let body = Some(span_lc(t.brace_token.span.open()));
                    self.push(t, &t.attrs, body, &t.ident, "trait", here, None, header, test);
                    let inner = vec![[scope.as_slice(), &[t.ident.unraw().to_string()]].concat()];
                    let owner = Some(tidy(&format!("trait {}", t.ident)));
                    for ti in &t.items {
                        match ti {
                            TraitItem::Fn(f) => {
                                let is_test = test || f.attrs.iter().any(is_test_attr);
                                let body = f.default.as_ref().map(|b| span_lc(b.brace_token.span.open()));
                                self.push(f, &f.attrs, body, &f.sig.ident, "fn", inner.clone(), owner.clone(), tokens(&f.sig), is_test);
                            }
                            TraitItem::Type(ty) => self.push(
                                ty,
                                &ty.attrs,
                                None,
                                &ty.ident,
                                "type",
                                inner.clone(),
                                owner.clone(),
                                format!("type {}", ty.ident),
                                test,
                            ),
                            TraitItem::Const(c) => {
                                let body = c.default.as_ref().map(|(eq, _)| span_lc(eq.span()));
                                self.push(
                                    c,
                                    &c.attrs,
                                    body,
                                    &c.ident,
                                    "const",
                                    inner.clone(),
                                    owner.clone(),
                                    format!("const {}: {}", c.ident, tokens(&c.ty)),
                                    test,
                                );
                            }
                            _ => {}
                        }
                    }
                }
                Item::Impl(i) => self.impl_block(i, scope, test),
                Item::Mod(m) => {
                    let sig = format!("{} mod {}", vis(&m.vis), m.ident);
                    let body = m.content.as_ref().map(|(brace, _)| span_lc(brace.span.open()));
                    let test = test || is_cfg_test(&m.attrs);
                    self.push(m, &m.attrs, body, &m.ident, "mod", here, None, sig, test);
                    if let Some((_, inner)) = &m.content {
                        scope.push(m.ident.unraw().to_string());
                        self.items(inner, scope, test);
                        scope.pop();
                    }
                }
                _ => {}
            }
        }
    }

    fn impl_block(&mut self, i: &syn::ItemImpl, scope: &[String], test: bool) {
        // Tuples, slices, arrays, pointers and `dyn Trait` have no name: the impl gets no entry of its own, but its
        // items are still indexed under the trait's name (`impl Display for (A, B)` -> `Display::fmt`).
        let self_name = type_ident(&i.self_ty);
        let trait_name = i.trait_.as_ref().and_then(|(_, p, _)| p.segments.last()).map(|s| s.ident.unraw());
        let trait_part = i
            .trait_
            .as_ref()
            .map(|(bang, p, _)| format!("{}{} for ", if bang.is_some() { "!" } else { "" }, tokens(p)))
            .unwrap_or_default();
        let header = tidy(&format!("impl{} {trait_part}{}", tokens(&i.generics), tokens(&i.self_ty)));
        let body = Some(span_lc(i.brace_token.span.open()));
        let mut inner = Vec::new();
        if let Some(self_name) = &self_name {
            self.push(i, &i.attrs, body, self_name, "impl", vec![scope.to_vec()], None, header.clone(), test);
            inner.push([scope, &[self_name.unraw().to_string()]].concat());
        }
        if let Some(t) = &trait_name {
            inner.push([scope, &[t.to_string()]].concat());
        }
        if inner.is_empty() {
            return;
        }
        let owner = Some(header);
        for ii in &i.items {
            match ii {
                ImplItem::Fn(f) => {
                    let is_test = test || f.attrs.iter().any(is_test_attr);
                    let body = Some(span_lc(f.block.brace_token.span.open()));
                    self.push(
                        f,
                        &f.attrs,
                        body,
                        &f.sig.ident,
                        "fn",
                        inner.clone(),
                        owner.clone(),
                        format!("{} {}", vis(&f.vis), tokens(&f.sig)),
                        is_test,
                    );
                }
                ImplItem::Const(c) => {
                    let sig = format!("{} const {}: {}", vis(&c.vis), c.ident, tokens(&c.ty));
                    let body = Some(span_lc(c.eq_token.span()));
                    self.push(c, &c.attrs, body, &c.ident, "const", inner.clone(), owner.clone(), sig, test);
                }
                ImplItem::Type(t) => {
                    let sig = format!("type {} = {}", t.ident, tokens(&t.ty));
                    self.push(t, &t.attrs, None, &t.ident, "type", inner.clone(), owner.clone(), sig, test);
                }
                _ => {}
            }
        }
    }
}

fn type_ident(ty: &Type) -> Option<Ident> {
    match ty {
        Type::Path(p) => p.path.segments.last().map(|s| s.ident.clone()),
        Type::Reference(r) => type_ident(&r.elem),
        Type::Paren(p) => type_ident(&p.elem),
        Type::Group(g) => type_ident(&g.elem),
        _ => None,
    }
}

fn vis(v: &Visibility) -> String {
    tokens(v)
}

/// Definitions matching `query` under `root` (a directory or one `.rs` file), plus how many files failed to parse.
pub fn find(root: &Path, query: &str) -> (Vec<Def>, usize) {
    let segs = segments(query);
    let Some(name) = segs.last().copied() else { return (Vec::new(), 0) };
    let raw = format!("r#{name}");
    scan(root, |src| src.contains(name) || src.contains(&raw), |d| d.matches(&segs))
}

/// Names of items whose name contains `query`'s last segment, case-insensitively, for "did you mean".
pub fn similar(root: &Path, query: &str, max: usize) -> Vec<String> {
    similar_many(root, &[query], max).pop().unwrap_or_default()
}

/// [`similar`] for several queries in one pass over the source files under `root`.
fn similar_many(root: &Path, queries: &[&str], max: usize) -> Vec<Vec<String>> {
    let needles: Vec<Option<String>> = queries.iter().map(|q| segments(q).last().map(|s| s.to_lowercase())).collect();
    let mut names: Vec<Vec<String>> = vec![Vec::new(); queries.len()];
    if needles.iter().all(Option::is_none) {
        return names;
    }
    let (defs, _) = scan(
        root,
        |src| {
            let lower = src.to_lowercase();
            needles.iter().flatten().any(|n| lower.contains(n.as_str()))
        },
        |d| d.kind != "impl",
    );
    for d in defs {
        let lower = d.name.to_lowercase();
        for (needle, found) in needles.iter().zip(&mut names) {
            if !needle.as_ref().is_some_and(|n| lower.contains(n.as_str())) {
                continue;
            }
            let qualified = match d.scopes[0].last() {
                Some(owner) if d.owner.is_some() => format!("{owner}::{}", d.name),
                _ => d.name.clone(),
            };
            if !found.contains(&qualified) {
                found.push(qualified);
            }
        }
    }
    for found in &mut names {
        found.truncate(max);
    }
    names
}

fn scan(root: &Path, prefilter: impl Fn(&str) -> bool, keep: impl Fn(&Def) -> bool) -> (Vec<Def>, usize) {
    let (files, base) = if root.is_file() { (vec![root.to_path_buf()], root.parent().unwrap_or(root)) } else { (rust_files(root), root) };
    let mut defs = Vec::new();
    let mut unparsed = 0;
    for file in &files {
        let Ok(src) = std::fs::read_to_string(file) else { continue };
        if !prefilter(&src) {
            continue;
        }
        let label = if root.is_file() { root.display().to_string().replace('\\', "/") } else { rel(base, file) };
        match defs_in(&src, &label, file) {
            Ok(found) => defs.extend(found.into_iter().filter(&keep)),
            Err(_) => unparsed += 1,
        }
    }
    defs.sort_by_key(|d| d.test);
    (defs, unparsed)
}

fn not_found(query: &str, near: &[String], unparsed: usize) -> String {
    let mut out = format!("no item named `{query}`");
    if !near.is_empty() {
        let _ = write!(out, "; similar: {}", near.join(", "));
    }
    if unparsed > 0 {
        let _ = write!(out, " ({unparsed} file(s) failed to parse)");
    }
    out.push('\n');
    out
}

/// `find`: one line per definition. Exit 1 when nothing matches.
pub fn find_cmd(root: &Path, query: &str, limit: usize) -> (String, u8) {
    let (defs, unparsed) = find(root, query);
    if defs.is_empty() {
        return (not_found(query, &similar(root, query, 10), unparsed), 1);
    }
    (list(&defs, limit), 0)
}

fn list(defs: &[Def], limit: usize) -> String {
    let mut out = String::new();
    for d in defs.iter().take(limit) {
        let _ = writeln!(out, "{}", d.line());
    }
    if defs.len() > limit {
        let _ = writeln!(out, "... {} more; qualify the name (`Type::name`, `module::name`) or pass a directory", defs.len() - limit);
    }
    out
}

/// The definitions `read` prints: impl blocks only when nothing else matches, and test items only when nothing else does.
fn pick(defs: Vec<Def>) -> Vec<Def> {
    let (impls, items): (Vec<Def>, Vec<Def>) = defs.into_iter().partition(|d| d.kind == "impl");
    let pool = if items.is_empty() { impls } else { items };
    if pool.iter().any(|d| !d.test) { pool.into_iter().filter(|d| !d.test).collect() } else { pool }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadOptions {
    /// Max source lines to print per symbol (0 = unlimited).
    pub max_lines: usize,
    /// Print only leading doc comments, attributes, and signature (no body).
    pub doc_only: bool,
    /// Global estimated-token budget across all symbols in one read call (bytes / 4; 0 = unlimited).
    pub max_tokens: usize,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self { max_lines: 200, doc_only: false, max_tokens: 0 }
    }
}

/// Resolves positional args of `read`: if `explicit_path` is `None` and at least two args are given,
/// a trailing arg that looks like a file or directory path is treated as the search path (preserving
/// `read <symbol> <path>` alongside `read <sym1> <sym2> ...`).
pub fn split_read_args(mut symbols: Vec<String>, explicit_path: Option<PathBuf>) -> (Vec<String>, PathBuf) {
    if let Some(p) = explicit_path {
        return (symbols, p);
    }
    if symbols.len() >= 2 && symbols.last().is_some_and(|s| looks_like_path(s)) {
        let path = PathBuf::from(symbols.pop().unwrap());
        return (symbols, path);
    }
    (symbols, PathBuf::from("."))
}

/// A bare word is a path only if it names an existing directory (`read sym src`); an existing non-`.rs` file
/// such as `LICENSE-MIT` stays a symbol. Use `--path` when a symbol shares its name with a directory.
fn looks_like_path(s: &str) -> bool {
    !s.contains("::") && (s == "." || s == ".." || s.contains('/') || s.contains('\\') || s.ends_with(".rs") || Path::new(s).is_dir())
}

/// Finds definitions for multiple queries in one pass over the source files under `root`.
pub fn find_many(root: &Path, queries: &[&str]) -> (Vec<Vec<Def>>, usize) {
    struct ParsedQuery<'a> {
        segs: Vec<&'a str>,
        needle: Option<(&'a str, String)>,
    }
    let parsed_queries: Vec<ParsedQuery<'_>> = queries
        .iter()
        .map(|q| {
            let segs = segments(q);
            let needle = segs.last().copied().map(|n| (n, format!("r#{n}")));
            ParsedQuery { segs, needle }
        })
        .collect();
    let (files, base) = if root.is_file() { (vec![root.to_path_buf()], root.parent().unwrap_or(root)) } else { (rust_files(root), root) };
    let mut results: Vec<Vec<Def>> = vec![Vec::new(); queries.len()];
    let mut unparsed = 0;
    for file in &files {
        let Ok(src) = std::fs::read_to_string(file) else { continue };
        let candidates: Vec<usize> = parsed_queries
            .iter()
            .enumerate()
            .filter_map(|(i, pq)| {
                let (name, raw) = pq.needle.as_ref()?;
                (src.contains(name) || src.contains(raw)).then_some(i)
            })
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let label = if root.is_file() { root.display().to_string().replace('\\', "/") } else { rel(base, file) };
        match defs_in(&src, &label, file) {
            Ok(found) => {
                for i in candidates {
                    let segs = &parsed_queries[i].segs;
                    results[i].extend(found.iter().filter(|d| d.matches(segs)).cloned());
                }
            }
            Err(_) => unparsed += 1,
        }
    }
    for defs in &mut results {
        defs.sort_by_key(|d| d.test);
    }
    (results, unparsed)
}

fn item_lines(src: &str, d: &Def, doc_only: bool) -> Vec<String> {
    let mut lines = item_lines_from_line_start(src, d, doc_only);
    // Drop a neighbouring item that shares the first line (`fn a() {} fn b() {}`); keep plain indentation.
    if let Some(first) = lines.first_mut() {
        let prefix_len = first.char_indices().nth(d.start_col).map_or(first.len(), |(i, _)| i);
        if !first[..prefix_len].trim().is_empty() {
            *first = first[prefix_len..].to_string();
        }
    }
    lines
}

fn item_lines_from_line_start(src: &str, d: &Def, doc_only: bool) -> Vec<String> {
    if !doc_only {
        return src.lines().skip(d.start - 1).take(d.end - d.start + 1).map(str::to_string).collect();
    }
    let mut lines: Vec<String> = match d.body_start {
        Some((bline, bcol)) if bline >= d.start => {
            let mut v: Vec<String> = src.lines().skip(d.start - 1).take(bline - d.start + 1).map(str::to_string).collect();
            if let Some(last) = v.last_mut() {
                let prefix: String = last.chars().take(bcol).collect();
                *last = prefix.trim_end().to_string();
            }
            while v.last().is_some_and(|l| l.trim().is_empty()) {
                v.pop();
            }
            v
        }
        _ => src.lines().skip(d.start - 1).take(d.end - d.start + 1).map(str::to_string).collect(),
    };
    if lines.is_empty() {
        lines = src.lines().skip(d.start - 1).take(1).map(str::to_string).collect();
    }
    lines
}

/// `read`: the source of the matching definition(s), at most `max_lines` lines in total.
/// Several matches are all printed when they fit; otherwise they are listed and the exit code is 1.
pub fn read_cmd(root: &Path, query: &str, max_lines: usize) -> Result<(String, u8)> {
    read_many(root, &[query], &ReadOptions { max_lines, doc_only: false, max_tokens: 0 })
}

/// Batch `read`: prints one or more symbols in a single pass, optionally limited to doc comments + signature,
/// and bounded globally by `opts.max_tokens` (when non-zero).
/// Returns exit code 1 if any symbol is missing or ambiguous beyond `opts.max_lines`.
pub fn read_many(root: &Path, queries: &[&str], opts: &ReadOptions) -> Result<(String, u8)> {
    let (all_defs, unparsed) = find_many(root, queries);
    let picked_all: Vec<Vec<Def>> = all_defs.into_iter().map(pick).collect();
    let mut sources: HashMap<PathBuf, String> = HashMap::new();
    let mut out = String::new();
    // Status covers every query, including those the budget leaves unrendered.
    let mut exit = u8::from(picked_all.iter().any(Vec::is_empty));
    let mut used_tokens = 0usize;
    let mut unrendered_from = queries.len();
    // One shared scan for every missing query's suggestions, not one scan each.
    let missing: Vec<&str> = queries.iter().zip(&picked_all).filter(|(_, p)| p.is_empty()).map(|(q, _)| *q).collect();
    let suggestions: HashMap<&str, Vec<String>> =
        if missing.is_empty() { HashMap::new() } else { missing.iter().copied().zip(similar_many(root, &missing, 10)).collect() };

    for (q_idx, (query, picked)) in queries.iter().zip(&picked_all).enumerate() {
        if opts.max_tokens > 0 && used_tokens >= opts.max_tokens {
            let omitted = queries.len().saturating_sub(q_idx);
            let _ = writeln!(
                out,
                "// ... {omitted} more symbol(s) omitted (budget: {} est. tokens; use --doc, narrower queries, or --max-tokens 0)",
                opts.max_tokens
            );
            unrendered_from = q_idx;
            break;
        }
        if picked.is_empty() {
            // `get`, not `remove`: the same missing name may be asked for twice.
            let near = suggestions.get(query).cloned().unwrap_or_default();
            push_bounded(&mut out, &not_found(query, &near, unparsed), opts.max_tokens, &mut used_tokens);
            continue;
        }
        let total = total_lines(&mut sources, picked, opts.doc_only)?;
        if is_ambiguous(picked.len(), total, opts) {
            let mut block =
                format!("{} definitions of `{query}` ({total} lines); read one by qualifying it or passing its file:\n", picked.len());
            block.push_str(&list(picked, 30));
            push_bounded(&mut out, &block, opts.max_tokens, &mut used_tokens);
            exit = 1;
            continue;
        }
        let mut budget_hit = false;
        // Bodies are loaded one at a time, only for definitions that get printed.
        for (d_idx, d) in picked.iter().enumerate() {
            let header = format!("// {}:{}{}\n", d.file, d.range(), d.owner.as_deref().map(|o| format!(" in {o}")).unwrap_or_default());
            let header_tokens = header.len().div_ceil(4);
            if opts.max_tokens > 0 && used_tokens > 0 && used_tokens + header_tokens >= opts.max_tokens {
                let remaining_defs = picked.len().saturating_sub(d_idx);
                let remaining_queries = queries.len().saturating_sub(q_idx + 1);
                let omitted = remaining_defs + remaining_queries;
                let _ = writeln!(
                    out,
                    "// ... {omitted} more symbol(s)/definition(s) omitted (budget: {} est. tokens; use --doc, narrower queries, or --max-tokens 0)",
                    opts.max_tokens
                );
                budget_hit = true;
                break;
            }
            out.push_str(&header);
            used_tokens += header_tokens;
            let body = item_lines(source(&mut sources, &d.path)?, d, opts.doc_only);

            let line_cap = if opts.max_lines == 0 { body.len() } else { body.len().min(opts.max_lines) };
            let mut shown = 0usize;
            for line in &body[..line_cap] {
                let lt = (line.len() + 1).div_ceil(4);
                if opts.max_tokens > 0 && used_tokens + lt > opts.max_tokens {
                    if shown == 0 {
                        let room = opts.max_tokens.saturating_sub(used_tokens).saturating_mul(4).saturating_sub(4);
                        let _ = writeln!(out, "{} …", clip(line, room));
                        used_tokens = opts.max_tokens;
                        shown = 1;
                    }
                    budget_hit = true;
                    break;
                }
                let _ = writeln!(out, "{line}");
                used_tokens += lt;
                shown += 1;
                if opts.max_tokens > 0 && used_tokens >= opts.max_tokens {
                    if shown < body.len() || d_idx + 1 < picked.len() || q_idx + 1 < queries.len() {
                        budget_hit = true;
                    }
                    break;
                }
            }
            if shown < body.len() {
                // In --doc mode the body is the doc comment and signature, not the whole item.
                let last_line = if opts.doc_only { d.start + body.len() - 1 } else { d.end };
                if budget_hit {
                    let _ = writeln!(
                        out,
                        "// ... {} more line(s), to L{} (budget: {} est. tokens; pass --doc or --max-tokens 0)",
                        body.len() - shown,
                        last_line,
                        opts.max_tokens
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "// ... {} more line(s), to L{}; run `rust-efficiency outline {}` and read the range you need",
                        body.len() - shown,
                        last_line,
                        d.file
                    );
                }
            }
            if budget_hit {
                let omitted = picked.len().saturating_sub(d_idx + 1) + queries.len().saturating_sub(q_idx + 1);
                if omitted > 0 {
                    let _ = writeln!(
                        out,
                        "// ... {omitted} more symbol(s)/definition(s) omitted (budget: {} est. tokens; use --doc, narrower queries, or --max-tokens 0)",
                        opts.max_tokens
                    );
                }
                break;
            }
        }
        if budget_hit {
            unrendered_from = q_idx + 1;
            break;
        }
    }
    for picked in picked_all.iter().skip(unrendered_from).filter(|p| p.len() > 1) {
        if is_ambiguous(picked.len(), total_lines(&mut sources, picked, opts.doc_only)?, opts) {
            exit = 1;
        }
    }
    Ok((out, exit))
}

fn is_ambiguous(matches: usize, total_lines: usize, opts: &ReadOptions) -> bool {
    matches > 1 && opts.max_lines > 0 && total_lines > opts.max_lines
}

/// Lines `read` would print for all of `picked`. Full reads use the line ranges and load nothing;
/// `--doc` reads render the (short) signatures, since the cut depends on the source text.
fn total_lines(sources: &mut HashMap<PathBuf, String>, picked: &[Def], doc_only: bool) -> Result<usize> {
    if !doc_only {
        return Ok(picked.iter().map(|d| d.end - d.start + 1).sum());
    }
    let mut total = 0;
    for d in picked {
        total += item_lines(source(sources, &d.path)?, d, true).len();
    }
    Ok(total)
}

/// The text of `path`, read once per `read_many` call.
fn source<'s>(sources: &'s mut HashMap<PathBuf, String>, path: &Path) -> Result<&'s str> {
    if !sources.contains_key(path) {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        sources.insert(path.to_path_buf(), text);
    }
    Ok(&sources[path])
}

/// Appends `text` whole when it fits the remaining budget, else as many whole lines as fit plus a marker.
fn push_bounded(out: &mut String, text: &str, max_tokens: usize, used_tokens: &mut usize) {
    let cost = text.len().div_ceil(4);
    if max_tokens == 0 || *used_tokens + cost <= max_tokens {
        out.push_str(text);
        *used_tokens += cost;
        return;
    }
    for line in text.lines() {
        let lt = (line.len() + 1).div_ceil(4);
        if *used_tokens + lt > max_tokens {
            break;
        }
        let _ = writeln!(out, "{line}");
        *used_tokens += lt;
    }
    let _ = writeln!(out, "// ... output truncated (budget: {max_tokens} est. tokens; pass --max-tokens 0)");
    *used_tokens = max_tokens;
}

fn clip(line: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

#[cfg(test)]
mod tests;
