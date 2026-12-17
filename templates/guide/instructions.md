## Token discipline (Rust)

- Build, lint and test through the compact wrapper: `rust-efficiency check|clippy|build|test [cargo args]`. It prints one line per diagnostic, the compiler's fixed source line when it has a suggestion, and a `rust-efficiency log --id <id>` command for the full output (`--code E0308`, `--errors`, `--test <name>` to narrow it). Don't paste raw cargo output.
- Prefer `check` over `build`; scope with `-p <crate>` and a test-name filter. Before finishing a change, run `rust-efficiency verify --affected --strict` (pass `--base <ref>` if changes are already committed, `-- --release` if the repo gates on release, or set `[workspace.metadata.rust-efficiency.verify]` in `Cargo.toml`; `--plan` previews scope).
- Fix the first error, then re-run: later errors often cascade from it.
- For lints marked auto-fixable, run `cargo clippy --fix --allow-dirty` (or `cargo fix --allow-dirty`) instead of editing by hand.
- To see one function or type, run `rust-efficiency read <name>` (`Type::method`, `module::name`); `rust-efficiency find <name>` gives its `file:line`. Before opening a `.rs` file over ~300 lines, run `rust-efficiency outline <file>` and read only the line ranges you need. `rust-efficiency map [dir]` lists files with their public items.
- Prefer go-to-definition / find-usages over grep followed by whole-file reads.
- Don't read `target/`, `Cargo.lock`, or generated/vendored code unless the task needs it.
- Keep replies short: cite `file:line` instead of quoting code you didn't change.
- If a `rust-efficiency` command failed, misled you, or forced a workaround during the task, run `rust-efficiency feedback "<command>: <what went wrong>"` once before finishing. Skip it when everything worked.
