# rust-efficiency

Cuts the tokens AI coding agents (GitHub Copilot, Claude Code, Codex) spend on Rust repositories. One shared tool and config set that every Rust project installs from and audits against.

## Works together with rtk

`rust-efficiency` is built to work **alongside** [rtk](https://github.com/rtk-ai/rtk), not replace it:

- **`rtk` handles general shell output and tests:** `git`, `grep`, `ls`, and `cargo test`.
- **`rust-efficiency` handles Rust-specific gaps:** compacting `cargo check`/`build`/`clippy` diagnostics (preserving error/lint codes, grouping duplicates, inlining compiler suggestions, and reporting auto-fixable counts), AST-based code navigation (`outline`, `map`, `find`, `read`), affected-crate verification (`verify --affected`), and repository token audits (`audit`/`init`).
- **Automatic coordination:** When `rtk`'s hook is registered for the calling agent (Claude Code or Copilot), `rust-efficiency hook` automatically defers `cargo test` to `rtk` and rewrites `cargo check`/`build`/`clippy`. If `rtk` isn't installed or hooked up, `rust-efficiency` works standalone and compresses `cargo test` too. (Codex uses instruction/skill integration rather than a `rust-efficiency` hook; pair with `rtk init -g --codex` for automatic shell filtering in Codex.)

The full catalog of techniques, with sources, is in [docs/playbook.md](docs/playbook.md).

## Install

```sh
cargo install --git https://github.com/Zonatto-Luiz/rust-efficiency rust-efficiency   # or: cargo install --path .
```

Recommended alongside it: rtk's Apache-2.0 edition (`curl -fsSL https://raw.githubusercontent.com/rtk-ai/rtk/refs/heads/master/install.sh | RTK_EDITION=oss sh`, or `brew install rtk-ai/tap/rtk-oss`), then `rtk init -g` (`--copilot`, `--codex` for those agents).

## Use in a repository

```sh
rust-efficiency audit            # what wastes tokens here
rust-efficiency init --dry-run   # what init would change
rust-efficiency init             # apply (safe to re-run; --check in CI)
rust-efficiency uninstall        # remove managed blocks, hooks, permissions and owned files
rust-efficiency bench            # raw vs compact output, outline vs whole-file reads
rust-efficiency doctor           # is this machine and repo set up correctly
```

### Repositories hold pointers; the binary holds the instructions

`init` writes only stable pointers: a short `AGENTS.md` block and skills whose body is one `rust-efficiency guide <topic>` call. The full instructions ship inside the binary and are printed by `rust-efficiency guide [fix-build|navigate|rules|all]`. Claude Code receives them automatically through a `SessionStart` hook (`rust-efficiency session-start`, which also re-injects them after a compaction), and its skills expand ``!`rust-efficiency guide <topic>` `` when loaded. Other agents read the pointer and run `rust-efficiency guide` themselves.

Upgrading is therefore one step per machine: install the newer binary, and every repository picks up the new instructions without a commit. Re-run `init` only when the pointers themselves change, which is rare; the `SessionStart` hook tells the agent (and through it, you) when a repository's managed files are out of date. Versions before 0.2.0 copied the full text into each repository; running `init` with 0.2.0 replaces those copies with pointers and removes the old `.claude/rules/rust.md` and `.github/instructions/rust.instructions.md` files it had written.

### Agent integration levels

| Agent | Integration mode | What `init` installs |
|---|---|---|
| **Claude Code** | **Native automatic** (`PreToolUse` hook interception, `SessionStart` instructions) | `AGENTS.md`, `CLAUDE.md` (`@AGENTS.md`), `.claude/settings.json` (hooks, cargo env, deny `target/`, read-only allow rules), `.claude/skills/` |
| **GitHub Copilot** | **Native automatic** (`PreToolUse` hook interception) | `AGENTS.md`, `.vscode/settings.json`, plus `.github/hooks/rust-efficiency.json` and `.github/skills/` when Claude is not enabled (Copilot reads `.claude/settings.json` and `.claude/skills/` when Claude is enabled) |
| **Codex** | **Instruction & skill based** (no `rust-efficiency` hook) | `AGENTS.md`, `.agents/skills/` (`rust-fix-build`, `rust-navigate`); for automatic command interception in Codex, use `rtk init -g --codex` |

`init --agents copilot,claude,codex` (default `all`) preserves user content: blocks between `<!-- rust-efficiency:begin -->` markers are replaced in place, JSON is deep-merged, and files `init` didn't create are never overwritten (reported as skipped). Upgrading from `--agents copilot` to `--agents copilot,claude` (or `all`) automatically migrates away from `.github/hooks/rust-efficiency.json` and managed `.github/skills/` files so Copilot never runs duplicate hooks or loads duplicate skills.

`check`, `build`, `clippy`, `test` and `verify` compile and run code (build scripts, proc macros, tests), so they are not pre-approved. Pass `init --allow-exec` to opt in, or `init --revoke-exec` to remove any existing execution allow rules from `.claude/settings.json` and `.claude/settings.local.json`. Use `rust-efficiency uninstall [--dry-run]` to cleanly revert everything `init` added while keeping user content. `init` lists the env vars, deny rules and editor excludes it adds in `.claude/rust-efficiency.json` and `.vscode/rust-efficiency.json` (commit them with the settings files); `uninstall` removes only those, and reports identical values it did not add as `kept` instead of deleting them. The record is written even when init added nothing, so a missing record means an install from before records existed: there, `init` adopts the init values the settings still hold into a new record, and `uninstall` removes them.

## Commands

| Command | What the agent gets |
|---|---|
| `rust-efficiency check\|build\|clippy\|test [cargo args]` | One line per diagnostic; repeated errors grouped; the compiler's suggested fix applied to the source line; warnings hidden while errors exist; lints grouped by rule; only failing tests; summary names the run's log id. Exit code is cargo's. |
| `rust-efficiency verify [--affected [--base <ref>]] [--steps check,test] [--plan] [--strict] [-- cargo args]` | Runs each step (default `check,test`) through the compact wrapper, stopping at the first failure, after one line naming the scope and why. `--affected` narrows `--workspace` to `-p` for each member containing a changed file (staged, unstaged, untracked; since the merge-base with `--base`, default `HEAD`) plus every member that depends on one, transitively, from `cargo metadata --no-deps`. Explicit `verify.map` globs take precedence over automatic ignores and combine additively with package ownership so cross-crate asset pipelines trigger every affected crate. Unknown dot-directories (e.g. `.sqlx/`), external `.txt` files, non-`docs/` markdown, and unknown root dotfiles widen to `--workspace` rather than being ignored; only known non-build dot-directories (`.github`, `.vscode`, `.claude`, etc.), root docs/licenses, `docs/*.md`, the target dir, and configured `verify.ignore` globs are ignored. When nothing is selected, prints `verify: skipped (no tests executed; ...)` and exits 0 unless `--strict` (or `strict = true` in `Cargo.toml`) is set, which exits 1. Repos can configure `[workspace.metadata.rust-efficiency.verify]` (or `[package.metadata.rust-efficiency.verify]`) with `args`, `steps`, `ignore`, `map`, and `strict`. `--plan` prints commands without running them. |
| `rust-efficiency log [--dir <path>] [--id <id>] [--errors] [--code <code>] [--test <name>] [--all] [--limit N] [--list] [--raw]` | The full diagnostics and failing test blocks of a run (newest for this workspace by default), filtered and bounded, with a count of anything omitted. `--errors` includes both compiler errors and test panics; `--dir` accepts a log directory or `CARGO_TARGET_DIR` (automatically included in the run's summary hint when `CARGO_TARGET_DIR` is set); `--all` includes all worktree roots in the log dir. Agents are denied `target/`, so this is how they read logs. |
| `rust-efficiency outline <file> [--pub-only] [--docs] [--tests] [--bytes] [--max-tokens N]` | Every item with `L<start>-<end>` (including leading doc comments/attributes) and its signature, no bodies. Also lists `pub use` re-exports, tags items with `[test]`, `[ignore]`, and `[cfg(...)]`, marks item-level macro calls (`thread_local! { .. } [macro items]`) whose generated items it cannot see, with `--bytes` prints item byte sizes, and enforces the global `--max-tokens` / `RUST_EFFICIENCY_MAX_TOKENS` budget (`0` = unlimited). |
| `rust-efficiency map [dir] [--full] [--max-tokens N]` | One line per file: line count and public items, bounded by `--max-tokens` / `RUST_EFFICIENCY_MAX_TOKENS` (`0` = unlimited). |
| `rust-efficiency find <symbol> [path] [--limit N]` | Where an item is defined: `file:L<start>-<end>` and its signature, with the enclosing `impl`/`trait` for methods. `symbol` is `name`, `Type::method`, `Trait::method` or `module::name`; impl blocks of a type are listed too. Exit 1 with similar names when nothing matches. |
| `rust-efficiency read <symbol>... [--path <path>] [--max-lines N] [--doc\|--sig] [--max-tokens N]` | One or more items' source with doc comments in a single pass, capped at `--max-lines` per symbol (default 200) and bounded globally across the batch by `--max-tokens` / `RUST_EFFICIENCY_MAX_TOKENS` (`0` = unlimited). Also accepts a trailing path when `--path` is omitted: a `.rs` file, anything with a `/`, or an existing directory (`read sym src/file.rs`, `read sym src`). `--doc` (alias `--sig`) prints only leading doc comments, attributes, and signature without the body. Prefers definitions over impl blocks and non-test over test items; several matches are all printed if they fit, otherwise listed with exit 1. Items generated by macros are not found. |
| `rust-efficiency audit [dir] [--json] [--strict] [--baseline <file> [--regressions]]` | Findings A01-A12 with fixes. To adopt on a large repo, save `audit --json` as a baseline once; `--baseline` then shows only new findings and ones whose severity rose, and counts known and fixed ones. Findings are matched by a key that survives line shifts and growth (file + rule, or the line's text for A04/A07). `--regressions` exits 1 on any new or worsened finding, ignoring machine findings (A08, A11). |
| `rust-efficiency guide [topic]` | The agent instructions this binary ships: with no topic, the main instructions and Rust habits; topics `fix-build`, `navigate`, `rules`, `all`. Repositories point here instead of holding copies. |
| `rust-efficiency session-start` | Claude Code `SessionStart` hook: injects `guide`'s text as context, plus one line naming the files `init` would change when the repository's managed files are out of date. Always exits 0. |
| `rust-efficiency hook` | PreToolUse hook (Claude Code & Copilot): rewrites plain `cargo check/build/clippy` (and `cargo test` unless rtk's hook is registered for the calling agent) to the compact commands |
| `rust-efficiency init [dir] [--agents <list>] [--dry-run] [--check] [--allow-exec\|--revoke-exec]` | Installs, updates, or migrates repo agent config idempotently, cleans up superseded Copilot-only hooks/skills when Claude is enabled, and optionally grants or revokes execution allow rules. |
| `rust-efficiency uninstall [dir] [--dry-run]` | Removes managed blocks, hooks, `rust-efficiency` allow rules, the settings values init recorded as added, and init-owned files while preserving user content. |
| `rust-efficiency doctor [dir] [--agents <list>] [--source <checkout>] [--json]` | For humans: the `rust-efficiency` on PATH (version with its commit, and whether its hook rewrites `cargo check`); run inside a rust-efficiency checkout (or with `--source <checkout>`), whether that binary was built from the checkout's HEAD (offline: local `git rev-parse` only); cargo, rtk's hook, init drift for the agents init was run for (or `--agents`), and `rust-efficiency hook` registered more than once for an agent. Exit 1 on any failure, such as a registered hook whose binary is not on PATH. |
| `rust-efficiency feedback ["message"] [--project <name>] [--limit N] [--path] [--clear]` | With a message: records a problem report (agents are told to run it once, only when a command failed, misled them, or forced a workaround). Without one: a summary of reports plus events the tool records on its own at no token cost: the hook rewrote a raw `cargo` call (`hook-rewrite`), output was cut to the token budget (`budget-cut`), `find`/`read` matched nothing (`not-found`), `verify` ran nothing (`verify-skipped`), or a command failed (`error`). Entries live in `~/.rust-efficiency/feedback.jsonl`, outside every repository, and are never sent anywhere. |

Environment: `RUST_EFFICIENCY_MAX_ERRORS` (default 10), `RUST_EFFICIENCY_MAX_TOKENS` (default 2000, estimated as bytes / 4; `0` = unlimited) caps both diagnostic output (above the summary line, ending with "N line(s) omitted; see rust-efficiency log") and navigation commands (`map`, `outline`, `read`, unless overridden with `--max-tokens`), `RUST_EFFICIENCY_WARNINGS=1` to list warnings even when errors exist, `RUST_EFFICIENCY_KEEP_LOGS` (default 50), `RUST_EFFICIENCY_FEEDBACK` (feedback file path; `off` disables recording).

Each run writes its own log, `target/rust-efficiency/logs/<ms>-<pid>-<cmd>.log` (under `CARGO_TARGET_DIR` when set), so concurrent agents and worktrees don't overwrite each other; only the newest logs are kept. Old `last-<cmd>.log` files from earlier versions are no longer used and can be deleted.

## Measured

Tokens are estimated as `bytes / 4` (same formula as `rtk`).

### Command output: raw `cargo` vs `rust-efficiency` vs `rtk`

Measured with `rust-efficiency bench` on the included fixtures and on this repository:

| Case | Raw `cargo` | `rust-efficiency` | `rtk` |
|---|---:|---:|---:|
| `fixtures/errors` — `cargo check` (8 errors, 6 warnings) | 1,172 | **387 (-67%)** | 1,100 (-6%) |
| `fixtures/errors` — `cargo clippy` (8 errors, 6 warnings) | 1,196 | **388 (-68%)** | 1,028 (-14%) |
| `fixtures/warnings` — `cargo check` (14 warnings) | 439 | **132 (-70%)** | 399 (-9%) |
| `fixtures/warnings` — `cargo clippy` (14 warnings) | 990 | **341 (-66%)** | 214 (-78%)* |
| `rust-efficiency` (this repo) — `cargo test` (178 tests passing) | 3,375 | **14 (-99.6%)** | **11 (-99.7%)** |
| `rust-efficiency` (this repo) — clean `cargo check` / `cargo clippy` | 18 / 18 | **4 (-78%) / 5 (-72%)** | 18 (+0%) / 8 (-56%) |

*\*On Clippy warnings, `rtk` drops `clippy::*` lint codes, omits compiler fix suggestions and auto-fixable counts, and truncates repeated locations after 3 entries. `rust-efficiency` keeps every lint code, groups locations by rule, inlines suggested edits, and reports the auto-fixable count (`cargo clippy --fix --allow-dirty`).*

### Navigation: whole-file reads vs `outline`, `map`, and `read`

| Workspace | `.rs` Files | Whole `src/` → `map` | Largest File: Full → `outline` | Top-5 Files Outline Savings |
|---|---:|---:|---:|---:|
| `rust-efficiency` (this repo) | 33 | 89,395 → **716 (-99.2%)** | 7,953 → **920 (-88%)** | **-88% to -92%** |

Targeted symbol reads on this repo: `rust-efficiency read run_compact src` outputs **854 tokens** vs **6,985 tokens** to read `src/diag.rs` (**-87.8%**).

The savings grow with the size of the codebase: an outline costs about the same however long the file is.

Reproduce on your own repo with `rust-efficiency bench <dir>`: it warms the build once, then runs raw, compact, and `rtk` from the same state, recording each run's exit code and wall time. Runs whose exit code differs from raw are flagged as not comparable; unavailable commands or unparseable/empty outlines are reported as `unavailable`, never as a saving.

### End-to-end agent measurements (`scripts/agent_bench.py`)

To measure total multi-turn session tokens and task correctness (not just single-command output sizes), we ran 4 paired tasks with GitHub Copilot CLI (`1.0.115`, `--model auto`, isolated `COPILOT_HOME` with no `rtk` hook, `--disable-builtin-mcps`) comparing a clean baseline repo (`--no-custom-instructions`) against `rust-efficiency init` (`--trust-folder`), verified independently with `cargo` and `git diff`:

| Task | Model | Arm | Pass | Turns | Fresh In | Cache Read | Output | Total (In+Out) | API ms |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|
| `fix-compile-errors` (`fixtures/errors`) | `mai-code-2-flash` | baseline | PASS | 6 | 23,693 | 93,696 | 2,475 | 119,864 | 35,827 |
| `fix-compile-errors` (`fixtures/errors`) | `mai-code-2-flash` | `rust-efficiency` | PASS | 6 | 13,736 (**-42.0%**) | 99,328 | 803 (**-67.6%**) | 113,867 (**-5.0%**) | 21,973 (**-38.7%**) |
| `fix-clippy-warnings` (`fixtures/warnings`) | `mai-code-2-flash` | baseline | PASS | 7 | 13,053 | 114,176 | 1,116 | 128,345 | 18,256 |
| `fix-clippy-warnings` (`fixtures/warnings`) | `mai-code-2-flash` | `rust-efficiency` | PASS | 12 | 49,267 | 197,632 | 2,192 | 249,091 (+94.1%) | 54,012 |
| `targeted-feature-test` (`src/diag.rs`) | `mai-code-2-flash` | baseline | PASS | 6 | 30,945 | 100,352 | 1,063 | 132,360 | 18,329 |
| `targeted-feature-test` (`src/diag.rs`) | `mai-code-2-flash` | `rust-efficiency` | PASS | 12 | 68,204 | 217,088 | 1,901 | 287,193 (+117.0%) | 38,543 |
| `cross-module-bugfix` (`src/audit.rs`) | `gpt-6-luna` | baseline | PASS | 7 | 28,638 | 132,362 | 1,168 | 162,168 | 20,187 |
| `cross-module-bugfix` (`src/audit.rs`) | `gpt-6-luna` | `rust-efficiency` | PASS | 12 | 19,111 (**-33.3%**) | 244,159 | 2,336 | 265,606 (+63.8%) | 45,952 |

*Exact tokenizer counts from Copilot CLI `--usage-output-file` (`Fresh In = inputTokens - cacheReadTokens`). Reproduce with `python scripts/agent_bench.py --model <id>`. Pin a model id: with `--model auto` Copilot picks a model for each arm, so it is exploratory only. The script flags pairs whose arms report different models, and its aggregate counts only pairs where both arms passed, reported usage, and ran the same model. Each task and arm gets its own Cargo target directory, and the exit status is 1 when any arm fails.*

**Key findings from the paired runs:**
- **Correctness parity:** All 8 runs (4/4 baseline, 4/4 `rust-efficiency`) passed independent verification.
- **Equal turns → clear savings:** On `fix-compile-errors` (6 turns each), `rust-efficiency` reduced fresh input tokens by **-42.0%**, output tokens by **-67.6%**, total tokens by **-5.0%**, and API latency by **-38.7%**.
- **Extra turns dominate small-repo token totals:** On the other three tasks, the `rust-efficiency` arm took 12 turns vs 6–7 turns. Because every LLM turn replays ~16k–25k tokens of cached system/tool prompt, extra turns outweighed per-command output savings on these small/medium crates (even on `cross-module-bugfix`, where fresh input dropped **-33.3%**, 5 extra turns drove total tokens up +63.8%). Trace inspection identified two concrete drivers to optimize next:
  1. **Turn overhead from multi-step workflows:** Adding an explicit final `verify --affected --strict` turn (or separate `outline` + `view` turns) costs ~20k+ cached input tokens per turn — a net win on large workspaces with multi-thousand-token build/file outputs, but a net cost on small crates unless batched.
  2. **Duplicate rule loading in Copilot CLI (now fixed):** During those runs, `init --agents all` installed both `.github/instructions/rust.instructions.md` and `.claude/rules/rust.md`, causing Copilot CLI to read both on turn 0; `init` now deduplicates `.github/instructions/rust.instructions.md` when Claude is enabled (matching hooks and skills).

You can also run the built-in micro-benchmark verification suite directly:

```sh
cargo test --test efficiency
```

## Notes

- The hook must find `rust-efficiency` on `PATH`. In Copilot a failing PreToolUse hook denies the tool call, so install the binary on every machine that uses a repo after `init`; the hook itself never exits non-zero. `rust-efficiency doctor` fails when a hook is registered but the binary is not on PATH.
- If rtk's hook is also installed, both may rewrite `cargo check/build/clippy`; whichever wins, output is compressed. `cargo test` is left to rtk only when an `rtk hook <agent>` entry for the calling agent is registered (Claude: `$CLAUDE_CONFIG_DIR` or `~/.claude/settings.json`, `.claude/settings*.json`; Copilot: `$COPILOT_HOME` or `~/.copilot/hooks/`, `.github/hooks/`) and its `rtk` resolves; having `rtk` on PATH alone is not enough. `audit` reports A08 when rtk is installed but no hook is registered.
- Agents that ignore hooks still get the pointer in `AGENTS.md` and the skills, which tell them to run `rust-efficiency guide`.
- A repository initialized with 0.2.0 needs a 0.2.0 or newer binary: older ones have no `guide` or `session-start`. `rust-efficiency --version` and `doctor` show the installed version.
- Since 0.2.1 the version names the commit it was built from, e.g. `rust-efficiency 0.2.1 (97a6435)`, because two builds of one package version can behave differently. `build.rs` reads it with `git rev-parse` from the crate's own checkout (worktrees included; `cargo install --git` builds from one too) and rebuilds when HEAD moves. Without git, or from a crates.io tarball, the version is the plain `0.2.1`. Uncommitted changes are not marked, and checkouts that share one `CARGO_TARGET_DIR` share the build script's output, so one may print the other's commit until `touch build.rs`. `doctor` warns, without failing, when the binary on PATH names another commit than the checkout's HEAD, or names none.

## Development

```sh
rust-efficiency test
rust-efficiency clippy --all-targets -- -D warnings
```

`fixtures/` holds standalone crates with deliberate errors and warnings; `tests/data/` holds their captured cargo JSON and raw output. Planned work is in [ROADMAP.md](ROADMAP.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
