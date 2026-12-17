//! Compiles, but with many warnings and clippy lints (several machine-fixable).

use std::collections::HashMap;
use std::fmt::Write;

pub fn unused_locals() {
    let a = 1;
    let b = 2;
    let c = 3;
    let d = 4;
    let e = 5;
    let f = 6;
}

pub fn needless_return(x: u32) -> u32 {
    return x + 1;
}

pub fn len_zero(v: &Vec<u32>) -> bool {
    v.len() == 0
}

pub fn redundant_clone(s: &String) -> String {
    let t = s.clone();
    t.clone()
}

fn dead_helper() {}

pub fn manual_range(v: &[u32]) -> u32 {
    let mut total = 0;
    for i in 0..v.len() {
        total += v[i];
    }
    total
}
