## Rust: fewer compile-fix rounds

- Prefer owned types (`String`, `Vec<T>`, `Arc<T>`) and `.clone()` outside hot paths over adding lifetime parameters.
- Don't add lifetimes or generic parameters to public APIs unless needed; `impl Trait` in argument position is simpler.
- Errors: `anyhow::Result` in binaries and tests, `thiserror` enums in libraries; `?` instead of `unwrap()` outside tests.
- Borrow errors: restructure first — split borrows, index, shorten the borrow's scope, or take `&`/`&mut` instead of ownership. `.clone()` is fine for cheap or cold data, but not in loops or hot paths (clone an `Arc`, or `std::mem::take`, instead). Don't reach for `unsafe` or `RefCell` to silence them.
- Keep files under ~500 lines. Put unit tests in a sibling `tests.rs` (`#[cfg(test)] mod tests;`) instead of a large inline module.
- Check with editor diagnostics first; run `rust-efficiency check -p <crate>` before finishing.
