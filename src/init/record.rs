//! Record of the settings values `init` added, kept next to the settings file, so `uninstall` removes only
//! those and never a user's own identical values (an env var, a deny rule, an editor exclude).
//!
//! A leaf is a path of object keys ending in either an object key holding a scalar or a string array item:
//! `["env", "CARGO_TERM_COLOR"]`, `["permissions", "deny", "Read(./target/**)"]`.

use serde_json::{Value, json};

pub type Leaf = Vec<String>;

const ABOUT: &str = "Written by `rust-efficiency init`: the settings values it added, so `rust-efficiency uninstall` removes only these. Commit it with the settings file.";

/// Leaves of `add` that `base` lacks: the values merging `add` into `base` introduces.
pub fn added_leaves(base: &Value, add: &Value) -> Vec<Leaf> {
    let mut out = Vec::new();
    walk(Some(base), add, &mut Vec::new(), &mut out);
    out
}

/// Every leaf of `add`.
pub fn all_leaves(add: &Value) -> Vec<Leaf> {
    let mut out = Vec::new();
    walk(None, add, &mut Vec::new(), &mut out);
    out
}

fn walk(base: Option<&Value>, add: &Value, path: &mut Vec<String>, out: &mut Vec<Leaf>) {
    match add {
        Value::Object(a) => {
            for (k, v) in a {
                path.push(k.clone());
                walk(base.and_then(|b| b.get(k)), v, path, out);
                path.pop();
            }
        }
        Value::Array(a) => {
            for item in a.iter().filter_map(Value::as_str) {
                let present = base.and_then(Value::as_array).is_some_and(|b| b.iter().any(|x| x.as_str() == Some(item)));
                if !present {
                    out.push([path.as_slice(), &[item.to_string()]].concat());
                }
            }
        }
        _ => {
            if base.is_none() {
                out.push(path.clone());
            }
        }
    }
}

/// Leaves of `add` that `base` holds with the same value.
pub fn present_leaves(base: &Value, add: &Value) -> Vec<Leaf> {
    all_leaves(add).into_iter().filter(|leaf| remove_leaf(&mut base.clone(), leaf, add)).collect()
}

/// Removes `leaf` from `v` if it still holds the value `add` gives it, pruning objects and arrays left empty.
pub fn remove_leaf(v: &mut Value, leaf: &[String], add: &Value) -> bool {
    match leaf {
        [] => false,
        [last] => match (v, add) {
            (Value::Array(items), Value::Array(want)) if want.iter().any(|w| w.as_str() == Some(last)) => {
                let before = items.len();
                items.retain(|x| x.as_str() != Some(last.as_str()));
                items.len() != before
            }
            (Value::Object(m), Value::Object(want)) if want.get(last).is_some_and(|w| m.get(last) == Some(w)) => {
                m.remove(last);
                true
            }
            _ => false,
        },
        [head, rest @ ..] => {
            let (Some(child), Some(want)) = (v.get_mut(head), add.get(head)) else { return false };
            let removed = remove_leaf(child, rest, want);
            let emptied = removed && (child.as_object().is_some_and(|m| m.is_empty()) || child.as_array().is_some_and(Vec::is_empty));
            if emptied && let Some(m) = v.as_object_mut() {
                m.remove(head);
            }
            removed
        }
    }
}

/// `env > CARGO_TERM_COLOR`, for messages.
pub fn describe(leaf: &[String]) -> String {
    leaf.join(" > ")
}

/// The leaves listed in a record file, or `None` if it isn't one.
pub fn parse(text: &str) -> Option<Vec<Leaf>> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    v.get("added")?
        .as_array()?
        .iter()
        .map(|l| l.as_array()?.iter().map(|s| s.as_str().map(str::to_string)).collect::<Option<Leaf>>())
        .collect()
}

pub fn render(leaves: &[Leaf]) -> String {
    let mut out = serde_json::to_string_pretty(&json!({ "about": ABOUT, "added": leaves })).unwrap_or_default();
    out.push('\n');
    out
}
