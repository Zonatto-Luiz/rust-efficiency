## Fix a Rust build cheaply

1. Run `rust-efficiency check -p <crate>` (or `clippy`, `test`). Read only its output; only if a line is unclear, run the `rust-efficiency log` command it names, narrowed with `--code <E0xxx>`, `--errors` (compile errors and failing tests), or `--test <name>`.
2. Fix the first error only, then re-run. Later errors often cascade from it.
3. A line ending in `=> N: \`...\`` is the compiler's suggested fixed source line N; apply it when it matches the intent.
4. When the summary says `auto-fixable`, run the command it names (`cargo clippy --fix --allow-dirty -p <crate>` or `cargo fix --allow-dirty`) and re-check.
5. To see code around an error, read about 40 lines around the reported line, not the whole file. `rust-efficiency outline <file>` gives each item's line range.
6. Borrow errors (E0499, E0502, E0505, E0597): split the borrow, index, or shorten the borrow before adding lifetimes or `RefCell`. Clone only cheap or cold data, never inside loops or hot paths.
7. Mismatched long generic types: compare only the argument that differs.
8. Tests: `rust-efficiency test -p <crate> <test_name>` prints only failures and totals.
9. Before finishing, run `rust-efficiency verify --affected` to check and test every crate the change affects (add `-- --release` if the repo gates on release, or configure `[workspace.metadata.rust-efficiency.verify]` in `Cargo.toml`; use `--plan` to check scope first).

Stop when every summary line reads `ok`.
