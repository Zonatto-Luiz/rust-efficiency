# Token playbook for Rust repositories

Where agent tokens go on Rust projects and what to do about each. ✔ = `rust-efficiency init`/commands handle it, rtk = handled by rtk, manual = a change in your repo or habits.

## A. Command output (usually the largest cost)

| Technique | How | Covered |
|---|---|---|
| Compact rustc diagnostics | `rust-efficiency check/build/clippy`: one line per error, grouped repeats, the compiler's fix applied to the source line, full log per run via `rust-efficiency log`. rtk's own benchmark shows little gain on builds (-1.7%) versus -87% on test output, so this is the gap ([dev.to](https://dev.to/autotoollab/rtk-rust-token-killer-on-m4-mac-mini-873-pytest-output-only-17-on-builds-5a0b)). | ✔ |
| Compress test, git, grep, ls output | rtk hook ([rtk-ai/rtk](https://github.com/rtk-ai/rtk)); Apache-2.0 edition is `rtk-oss` | rtk |
| No colors, no progress bars, no backtraces | `CARGO_TERM_COLOR=never`, `CARGO_TERM_PROGRESS_WHEN=never`, `RUST_BACKTRACE=0` ([cargo config](https://doc.rust-lang.org/cargo/reference/config.html#term)) | ✔ |
| `check` instead of `build`, scoped | `-p <crate>`, test-name filters | ✔ (instructions) |
| Let tools apply machine fixes | `cargo clippy --fix --allow-dirty`, `cargo fix`; the compactor reports the auto-fixable count | ✔ |
| Fix the first error, then re-run | Later errors often cascade; the compactor shows at most 10 groups | ✔ |
| Rewrite raw cargo calls automatically | PreToolUse hook (Claude `updatedInput`, Copilot `modifiedArgs`) ([Claude hooks](https://code.claude.com/docs/en/hooks), [Copilot hooks](https://docs.github.com/en/copilot/reference/hooks-reference)) | ✔ |

## B. File reads

| Technique | How | Covered |
|---|---|---|
| Outline before reading | `rust-efficiency outline <file>`, then line-range reads | ✔ |
| Repo map | `rust-efficiency map [dir]` | ✔ |
| Read one item, not the file | `rust-efficiency find <symbol>` for its location, `rust-efficiency read <symbol>` for its source (`Type::method`, `module::name`) | ✔ |
| Split large files | Audit A01; aim for under ~500-800 lines | manual |
| Split long functions | Audit A12: over 200 lines (more than one `read` shows); `#[cfg(test)]` code is skipped | manual |
| Move inline test modules out | Audit A02: `#[cfg(test)] mod tests;` in a sibling `tests.rs` | manual |
| Split huge integration tests | Audit A03: one file per area | manual |
| Symbol navigation instead of grep | rust-analyzer: Claude code-intelligence plugin ([costs guide](https://code.claude.com/docs/en/costs#install-code-intelligence-plugins-for-typed-languages)), Copilot's usages tool, or [Serena](https://github.com/oraios/serena) MCP | manual (A11) |
| Keep agents out of build output | `Read(./target/**)` deny, VS Code `search.exclude` | ✔ |
| Gitignored clones and worktrees | Audit A10; keep worktrees outside the repo (don't deny reads if agents edit inside worktrees) | manual |

## C. Context loaded on every turn

| Technique | How | Covered |
|---|---|---|
| One short always-loaded file | `AGENTS.md`; Claude imports it with `@AGENTS.md`. Claude's guide suggests keeping CLAUDE.md under ~200 lines ([costs](https://code.claude.com/docs/en/costs#move-instructions-from-claudemd-to-skills)) | ✔ |
| Path-scoped rules | `.github/instructions/*.instructions.md` with `applyTo`, `.claude/rules/*.md` with `paths:` | ✔ |
| Workflows as skills | Loaded only when relevant | ✔ |
| No baselines or counts in instructions | Audit A04 flags lines full of numbers (outside code blocks) | manual |
| No duplicated paragraphs across instruction files | Audit A04 | manual |
| Fewer MCP servers | Disable unused ones; prefer CLIs | manual |
| Stable instruction text | Prompt caching reuses an unchanged prefix; don't put dates or volatile data in it | manual |

## D. Fewer compile-fix rounds (Rust-specific)

Owned types and `.clone()` outside hot paths, no new lifetimes in public APIs, `anyhow`/`thiserror`, borrow errors fixed by restructuring (split borrows, index, shorter scope) rather than `clone()` in hot paths or `RefCell`/`unsafe`, editor diagnostics before cargo. Installed as the `*.rs`-scoped rule file. ✔

## E. Session habits

`/clear` between unrelated tasks; send verbose work to subagents on a cheaper model; lower effort for simple tasks; plan mode for big changes; specific prompts naming files ([Claude costs guide](https://code.claude.com/docs/en/costs#reduce-token-usage)). Manual.

## F. Measure

`rust-efficiency bench` (raw vs compact vs rtk, outline vs whole read, always-loaded size), `rtk gain`, Claude `/usage` and `/context`. Compare one fixed task before and after.

## Agent support

| | Copilot (VS Code) | Claude Code | Codex |
|---|---|---|---|
| Always-loaded rules | `AGENTS.md` | `CLAUDE.md` → `@AGENTS.md` | `AGENTS.md` |
| Rust-only rules | `.claude/rules/rust.md` or `.github/instructions/rust.instructions.md` | `.claude/rules/rust.md` | (in `AGENTS.md`) |
| Skills | `.claude/skills` or `.github/skills` | `.claude/skills` | `.agents/skills` |
| Hook | reads `.claude/settings.json` hooks; `.github/hooks/*.json` | `.claude/settings.json` | rtk (`rtk init -g --codex`) |
