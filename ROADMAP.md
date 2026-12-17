# Roadmap

Principle: never spend agent tokens on work deterministic local software can do. Build a tool, not a framework.
Keep this file short: status and order only. Details belong in commit messages and the README.

## Now: Phase 1 — stabilize

| ID | Task | Status |
|---|---|---|
| RE-005 | Permission safety: auto-allow only read-only subcommands (`outline`, `map`, `audit`, `log`); `init --allow-exec` opts in to `check/build/clippy/test`; init warns about existing exec grants | done |
| RE-001 | `rust-efficiency log`: bounded, filterable access to full diagnostics (agents are denied `target/`) | done |
| RE-002 | One log per run (`<ms>-<pid>-<cmd>`), atomic write, keep newest 50 (`RUST_EFFICIENCY_KEEP_LOGS`) | done |
| RE-007 | Bench: failed/empty outline is "unavailable", not 0 tokens; per-run exit codes and durations; exit mismatches flagged; a failing command no longer aborts the bench. Not done: tokenizer counts, measuring reads after an outline (belongs to RE-021) | done |
| RE-004 | Hook: detect whether rtk's hook is registered for the calling agent (and its `rtk` resolves), not just whether `rtk` is on PATH; audit A08 flags "installed, no hook" | done |
| RE-006 | `doctor`: binary on PATH (version, hook smoke test), cargo, rtk hook, init drift for the detected agents, duplicate hook registrations; exit 1 on failures | done |
| RE-003 | One output budget (`RUST_EFFICIENCY_MAX_TOKENS`, default 2000) for check/build/clippy/test, cut at a diagnostic boundary, with "N omitted, see `log`" | done |
| RE-019 | Rust rules: don't steer borrow errors to `clone()` in hot paths | done |

## Later (only after Phase 1)

| ID | Task | Depends on |
|---|---|---|
| RE-008/009 | `find <symbol>` and `read <symbol>` using the existing `syn` outline | done |
| RE-015 | `verify --affected`: smallest cargo scope from git changes + `cargo metadata` reverse deps; widen when unsure | done |
| RE-018 | `audit --baseline` / `--regressions` so large repos adopt without fixing history | done |
| RE-012 | Outline: re-exports, `cfg`, unresolved macro items | done |
| RE-017 | Audit A12 (oversized functions); other rules only with evidence | done |

## Next (pre-publication)

| ID | Task | Status |
|---|---|---|
| RE-021 | End-to-end agent benchmarks (`scripts/agent_bench.py`): 4 paired Copilot CLI tasks measured; Copilot duplicate rule loading fixed; next: reduce extra turns on small crates and add large-workspace tasks | in progress |
| RE-024 | Local feedback loop: `rust-efficiency feedback` for agent problem reports, plus automatic events (hook rewrites, budget cuts, symbols not found, skipped verify, errors) in `~/.rust-efficiency/feedback.jsonl`; review with `feedback` and turn into fixes | done |

## Deferred (needs measured evidence first)

Symbol index (RE-011), `refs`/`deps` (rust-analyzer and `cargo tree` cover them), semantic diff (RE-013/014), `gain` telemetry (rtk has `rtk gain`), context packages and session handoff (RE-022/023).
