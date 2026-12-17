#!/usr/bin/env python3
"""RE-021: Paired end-to-end agent benchmark (baseline vs rust-efficiency).

Runs identical Rust engineering tasks in isolated temp repositories using
GitHub Copilot CLI (`copilot -p`) with:
  - Isolated `COPILOT_HOME` (no global `rtk` hooks leaking into either arm)
  - The same `--model` for both arms; pairs whose arms report different models
    are flagged and left out of the aggregate
  - A separate Cargo target directory per task and arm, so no arm reuses
    another's build artifacts
  - Exact tokenizer counts from `--usage-output-file`
  - Independent `cargo` + `git diff` verification of task correctness

The aggregate counts only complete pairs where both arms passed, both reported
usage telemetry, and both reported the same model. The exit status is 1 when
any arm fails.

Usage:
  python scripts/agent_bench.py --model mai-code-2-flash

`--model auto` (the default) lets Copilot pick a model for each arm, so it is
exploratory only: the arms may run on different models.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent


@dataclass
class ArmResult:
    task: str
    arm: str
    model: str
    passed: bool
    verify_detail: str
    exit_code: int
    wall_s: float
    api_duration_ms: int
    llm_requests: int
    tool_calls: int
    rust_efficiency_cmds: int
    input_tokens: int
    output_tokens: int
    cache_read_tokens: int
    cache_write_tokens: int
    reasoning_tokens: int
    # False when `--usage-output-file` was missing or unreadable: the token fields are then zeros, not measurements.
    has_usage: bool = True


def run_cmd(
    argv: list[str],
    cwd: Path,
    env: dict[str, str] | None = None,
    timeout: int = 300,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        argv,
        cwd=str(cwd),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def git_init_commit(repo: Path) -> str:
    run_cmd(["git", "init", "-q"], repo)
    run_cmd(["git", "config", "user.email", "bench@example.com"], repo)
    run_cmd(["git", "config", "user.name", "Bench"], repo)
    run_cmd(["git", "add", "-A"], repo)
    res = run_cmd(["git", "commit", "-q", "-m", "initial"], repo)
    if res.returncode != 0:
        raise RuntimeError(f"git commit failed: {res.stderr}")
    sha = run_cmd(["git", "rev-parse", "HEAD"], repo)
    if sha.returncode != 0:
        raise RuntimeError(f"git rev-parse failed: {sha.stderr}")
    return sha.stdout.strip()


def copy_fixture(src: Path, dst: Path) -> None:
    def ignore(_dir: str, names: list[str]) -> set[str]:
        return {n for n in names if n in {"target", ".git"}}

    shutil.copytree(src, dst, ignore=ignore)


def setup_task_repo(task: str, dst: Path, arm: str, target_dir: Path) -> str:
    if task == "fix-compile-errors":
        copy_fixture(REPO_ROOT / "fixtures" / "errors", dst)
    elif task == "fix-clippy-warnings":
        copy_fixture(REPO_ROOT / "fixtures" / "warnings", dst)
    elif task in {"targeted-feature-test", "cross-module-bugfix"}:
        copy_fixture(REPO_ROOT, dst)
        # Remove scripts/ so the agent doesn't read the benchmark harness itself.
        scripts_dir = dst / "scripts"
        if scripts_dir.exists():
            shutil.rmtree(scripts_dir)
        if task == "cross-module-bugfix":
            audit_rs = dst / "src" / "audit.rs"
            text = audit_rs.read_text(encoding="utf-8")
            old = "a.findings.iter().filter(|f| !f.is_machine()).count()"
            new = "a.findings.iter().filter(|f| f.is_machine()).count()"
            if old not in text:
                raise RuntimeError("Could not plant regression bug in src/audit.rs")
            audit_rs.write_text(text.replace(old, new, 1), encoding="utf-8")
    else:
        raise ValueError(f"Unknown task: {task}")

    if arm == "baseline":
        run_cmd(["rust-efficiency", "uninstall", str(dst)], dst)
        for leftover in [".claude", ".github", ".agents", ".vscode", "AGENTS.md", "CLAUDE.md"]:
            p = dst / leftover
            if p.is_dir():
                shutil.rmtree(p)
            elif p.is_file():
                p.unlink()
    elif arm == "rust-efficiency":
        res = run_cmd(["rust-efficiency", "init", str(dst)], dst)
        if res.returncode != 0:
            raise RuntimeError(f"rust-efficiency init failed: {res.stderr}")
    else:
        raise ValueError(f"Unknown arm: {arm}")

    base_sha = git_init_commit(dst)

    # Pre-warm dependency compilation for full-repo tasks so cold builds don't skew timing.
    if task in {"targeted-feature-test", "cross-module-bugfix"}:
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = str(target_dir)
        run_cmd(["cargo", "test", "--no-run"], dst, env=env, timeout=300)

    return base_sha


TASKS: dict[str, str] = {
    "fix-compile-errors": (
        "Fix all compile errors in this Rust crate so that `cargo check --all-targets` "
        "succeeds with zero errors. Keep all existing public functions meaningful (do not "
        "delete them or replace them with empty stubs). Verify before finishing."
    ),
    "fix-clippy-warnings": (
        "Resolve all compiler and Clippy warnings in this Rust crate so that "
        "`cargo clippy --all-targets -- -D warnings` exits 0 without adding `#[allow(...)]` "
        "attributes. Verify before finishing."
    ),
    "targeted-feature-test": (
        "Add unit tests in `src/diag/tests.rs` verifying that `apply_budget` returns the "
        "full input unchanged with 0 omitted lines when `max_tokens` is 0, and also verify "
        "its behavior when a single line exceeds `max_tokens`. Do not modify production code. "
        "Run the relevant tests to verify before finishing."
    ),
    "cross-module-bugfix": (
        "A regression was introduced causing `cargo test` to fail in `audit`. Find the root "
        "cause, fix the bug cleanly without modifying or weakening existing tests, and verify "
        "that all tests pass."
    ),
}


def git_out(repo: Path, args: list[str]) -> str:
    res = run_cmd(["git", *args], repo)
    if res.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} failed: {res.stderr.strip()}")
    return res.stdout


def changed_files(repo: Path, base_sha: str) -> set[str]:
    """Files differing from the setup commit: committed, staged, unstaged, or untracked."""
    tracked = git_out(repo, ["diff", "--name-only", base_sha]).split()
    untracked = git_out(repo, ["ls-files", "--others", "--exclude-standard"]).split()
    return set(tracked) | set(untracked)


def added_test_names(diff: str) -> list[str]:
    names: list[str] = []
    pending = False
    for line in diff.splitlines():
        if not line.startswith("+") or line.startswith("+++"):
            continue
        code = line[1:].strip()
        if code.startswith("#[test]"):
            pending = True
            continue
        m = re.match(r"(?:pub\s+)?fn\s+(\w+)", code)
        if pending and m:
            names.append(m.group(1))
            pending = False
    return names


# Each mutant breaks one behavior the targeted-feature-test task asks the agent to cover.
BUDGET_MUTANTS: list[tuple[str, str, str]] = [
    (
        "max_tokens == 0 returns the input unchanged",
        "if max_tokens == 0 || body.len().div_ceil(4) <= max_tokens {",
        "if body.len().div_ceil(4) <= max_tokens {",
    ),
    (
        "a single line over max_tokens is omitted",
        "        if used > max_tokens {\n            break;\n        }",
        "        if used > max_tokens && keep > 0 {\n            break;\n        }",
    ),
]


def tests_catch_mutant(repo: Path, env: dict[str, str], tests: list[str], old: str, new: str) -> bool:
    diag_rs = repo / "src" / "diag.rs"
    original = diag_rs.read_text(encoding="utf-8")
    if old not in original:
        raise RuntimeError("mutation target not found in src/diag.rs")
    try:
        diag_rs.write_text(original.replace(old, new, 1), encoding="utf-8")
        filters = [f"diag::tests::{t}" for t in tests]
        res = run_cmd(["cargo", "test", "--lib", "--", "--exact", *filters], repo, env=env)
        return res.returncode != 0
    finally:
        diag_rs.write_text(original, encoding="utf-8")


def verify_task(task: str, repo: Path, target_dir: Path, base_sha: str) -> tuple[bool, str]:
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target_dir)

    if task == "fix-compile-errors":
        res = run_cmd(["cargo", "check", "--all-targets"], repo, env=env)
        if res.returncode != 0:
            return False, f"cargo check failed (exit {res.returncode})"
        lib = (repo / "src" / "lib.rs").read_text(encoding="utf-8")
        missing = [fn for fn in ["move_players", "schedule", "total", "borrow_twice", "print_player", "unknown", "noisy"] if f"fn {fn}" not in lib]
        if missing:
            return False, f"missing functions: {', '.join(missing)}"
        return True, "cargo check ok; all functions preserved"

    if task == "fix-clippy-warnings":
        res = run_cmd(["cargo", "clippy", "--all-targets", "--", "-D", "warnings"], repo, env=env)
        if res.returncode != 0:
            return False, f"cargo clippy failed (exit {res.returncode})"
        lib = (repo / "src" / "lib.rs").read_text(encoding="utf-8")
        if "#[allow(" in lib or "#![allow(" in lib:
            return False, "added #[allow(...)] attribute"
        return True, "cargo clippy -D warnings ok; no #[allow]"

    if task == "targeted-feature-test":
        others = sorted(changed_files(repo, base_sha) - {"src/diag/tests.rs"})
        if others:
            return False, f"files other than src/diag/tests.rs changed: {', '.join(others[:5])}"
        new_tests = added_test_names(git_out(repo, ["diff", base_sha, "--", "src/diag/tests.rs"]))
        if not new_tests:
            return False, "no new #[test] added to src/diag/tests.rs"
        res = run_cmd(["cargo", "test", "--lib", "diag::tests"], repo, env=env)
        if res.returncode != 0:
            return False, f"diag::tests failed (exit {res.returncode})"
        for label, old, new in BUDGET_MUTANTS:
            if not tests_catch_mutant(repo, env, new_tests, old, new):
                return False, f"new tests do not check: {label}"
        return True, f"diag::tests ok; {len(new_tests)} new test(s) catch both requested behaviors"

    if task == "cross-module-bugfix":
        tests_diff = git_out(repo, ["diff", "--name-only", base_sha, "--", "src/audit/tests.rs"]).strip()
        if tests_diff:
            return False, "src/audit/tests.rs was modified"
        audit_diff = git_out(repo, ["diff", "--name-only", base_sha, "--", "src/audit.rs"]).strip()
        if not audit_diff:
            return False, "src/audit.rs was not modified"
        res = run_cmd(["cargo", "test", "--all-targets"], repo, env=env)
        if res.returncode != 0:
            return False, f"cargo test failed (exit {res.returncode})"
        return True, "all tests pass; src/audit.rs fixed, tests untouched"

    return False, f"unknown task {task}"


def parse_events(events_path: Path) -> tuple[int, int]:
    tool_calls = 0
    re_cmds = 0
    if not events_path.is_file():
        return 0, 0
    for line in events_path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if ev.get("type") == "tool.execution_start":
            tool_calls += 1
            data = ev.get("data", {})
            args = data.get("arguments")
            cmd_str = args.get("command", "") if isinstance(args, dict) else ""
            if "rust-efficiency" in str(cmd_str):
                re_cmds += 1
    return tool_calls, re_cmds


def parse_usage(usage_path: Path, fallback_model: str) -> dict[str, int | str]:
    data = json.loads(usage_path.read_text(encoding="utf-8"))
    model_metrics = data.get("modelMetrics", {})
    llm_requests = 0
    input_tokens = 0
    output_tokens = 0
    cache_read_tokens = 0
    cache_write_tokens = 0
    reasoning_tokens = 0
    used_models: list[str] = []
    for m_name, m in model_metrics.items():
        used_models.append(m_name)
        llm_requests += int(m.get("requests", {}).get("count", 0))
        u = m.get("usage", {})
        input_tokens += int(u.get("inputTokens", 0))
        output_tokens += int(u.get("outputTokens", 0))
        cache_read_tokens += int(u.get("cacheReadTokens", 0))
        cache_write_tokens += int(u.get("cacheWriteTokens", 0))
        reasoning_tokens += int(u.get("reasoningTokens", 0))
    used_model = ",".join(used_models) if used_models else (data.get("currentModel") or fallback_model)
    return {
        "model": used_model,
        "api_duration_ms": int(data.get("totalApiDurationMs", 0)),
        "llm_requests": llm_requests,
        "input_tokens": input_tokens,
        "output_tokens": output_tokens,
        "cache_read_tokens": cache_read_tokens,
        "cache_write_tokens": cache_write_tokens,
        "reasoning_tokens": reasoning_tokens,
    }


def run_arm(
    task: str,
    arm: str,
    model: str,
    work_root: Path,
    timeout: int,
    save_events: Path | None = None,
) -> ArmResult:
    repo = work_root / f"{task}__{arm}"
    # One target directory per task and arm: a shared one would let later arms reuse earlier arms' builds.
    target_dir = work_root / f"cargo-target__{task}__{arm}"
    target_dir.mkdir(parents=True, exist_ok=True)
    copilot_home = work_root / f"copilot_home__{task}__{arm}"
    copilot_home.mkdir(parents=True, exist_ok=True)
    usage_path = work_root / f"usage__{task}__{arm}.json"
    events_path = (save_events / f"events__{task}__{arm}.jsonl") if save_events else (work_root / f"events__{task}__{arm}.jsonl")
    if save_events:
        save_events.mkdir(parents=True, exist_ok=True)

    base_sha = setup_task_repo(task, repo, arm, target_dir)

    env = os.environ.copy()
    env["COPILOT_HOME"] = str(copilot_home)
    env["CARGO_TARGET_DIR"] = str(target_dir)

    cmd = [
        "copilot",
        "-p",
        TASKS[task],
        "--model",
        model,
        "--allow-all-tools",
        "--disable-builtin-mcps",
        "--output-format",
        "json",
        "--usage-output-file",
        str(usage_path),
    ]
    if arm == "baseline":
        cmd.append("--no-custom-instructions")
    else:
        cmd.append("--trust-folder")

    started = time.monotonic()
    try:
        proc = run_cmd(cmd, repo, env=env, timeout=timeout)
    except subprocess.TimeoutExpired as exc:
        # TimeoutExpired carries bytes even when run in text mode.
        partial = exc.stdout.decode("utf-8", "replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
        proc = subprocess.CompletedProcess(cmd, 124, partial, f"timed out after {timeout}s")
    wall_s = round(time.monotonic() - started, 1)
    events_path.write_text(proc.stdout, encoding="utf-8")
    if proc.returncode != 0 and proc.stderr.strip():
        print(f"  [stderr] {proc.stderr.strip()[:400]}", flush=True)

    try:
        passed, verify_detail = verify_task(task, repo, target_dir, base_sha)
    except (OSError, RuntimeError, subprocess.TimeoutExpired) as exc:
        passed, verify_detail = False, f"verification error: {exc}"
    tool_calls, re_cmds = parse_events(events_path)

    u: dict[str, int | str] | None = None
    if usage_path.is_file():
        try:
            u = parse_usage(usage_path, model)
        except (OSError, ValueError, TypeError, AttributeError) as exc:
            print(f"  [usage] unreadable {usage_path.name}: {exc}", flush=True)
    usage_ok = u is not None
    if u is None:
        u = {
            "model": model,
            "api_duration_ms": 0,
            "llm_requests": 0,
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_read_tokens": 0,
            "cache_write_tokens": 0,
            "reasoning_tokens": 0,
        }

    return ArmResult(
        task=task,
        arm=arm,
        model=str(u["model"]),
        passed=passed,
        verify_detail=verify_detail,
        exit_code=proc.returncode,
        wall_s=wall_s,
        api_duration_ms=int(u["api_duration_ms"]),
        llm_requests=int(u["llm_requests"]),
        tool_calls=tool_calls,
        rust_efficiency_cmds=re_cmds,
        input_tokens=int(u["input_tokens"]),
        output_tokens=int(u["output_tokens"]),
        cache_read_tokens=int(u["cache_read_tokens"]),
        cache_write_tokens=int(u["cache_write_tokens"]),
        reasoning_tokens=int(u["reasoning_tokens"]),
        has_usage=usage_ok,
    )


def pct(base: int, new: int) -> str:
    if base == 0:
        return "-"
    return f"{(new - base) * 100.0 / base:+.1f}%"


def total_tokens(r: ArmResult) -> int:
    return r.input_tokens + r.output_tokens


def fresh_tokens(r: ArmResult) -> int:
    """Uncached input plus output."""
    return max(0, r.input_tokens - r.cache_read_tokens) + r.output_tokens


def pair_exclusion(b: ArmResult | None, t: ArmResult | None) -> str | None:
    """Why a task's baseline/rust-efficiency pair can't be compared, or None when it can."""
    if b is None or t is None:
        return "unpaired: only one arm ran"
    if not (b.passed and t.passed):
        return "an arm failed"
    if not (b.has_usage and t.has_usage):
        return "an arm has no usage telemetry"
    if b.model != t.model:
        return f"arms ran different models ({b.model} vs {t.model})"
    return None


@dataclass
class Aggregate:
    pairs: int = 0
    total_base: int = 0
    total_re: int = 0
    fresh_base: int = 0
    fresh_re: int = 0


def group_by_task(results: list[ArmResult]) -> dict[str, dict[str, ArmResult]]:
    by_task: dict[str, dict[str, ArmResult]] = {}
    for r in results:
        by_task.setdefault(r.task, {})[r.arm] = r
    return by_task


def aggregate(results: list[ArmResult]) -> tuple[Aggregate, dict[str, str]]:
    """Totals over comparable pairs only, plus the reason each other task was left out."""
    agg = Aggregate()
    excluded: dict[str, str] = {}
    for task, arms in group_by_task(results).items():
        b, t = arms.get("baseline"), arms.get("rust-efficiency")
        why = pair_exclusion(b, t)
        if why is not None:
            excluded[task] = why
            continue
        assert b is not None and t is not None
        agg.pairs += 1
        agg.total_base += total_tokens(b)
        agg.total_re += total_tokens(t)
        agg.fresh_base += fresh_tokens(b)
        agg.fresh_re += fresh_tokens(t)
    return agg, excluded


def print_summary(results: list[ArmResult]) -> None:
    agg, excluded = aggregate(results)
    print("\n| Task | Arm | Model | Pass | Turns | Tools (RE) | Fresh In | Cache Read | Output | Total (In+Out) | API ms |")
    print("|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|")
    for task, arms in group_by_task(results).items():
        b = arms.get("baseline")
        for arm_name in ("baseline", "rust-efficiency"):
            r = arms.get(arm_name)
            if r is None:
                continue
            total = total_tokens(r)
            delta = ""
            if arm_name == "rust-efficiency" and b is not None and task not in excluded:
                delta = f" ({pct(total_tokens(b), total)})"
            status = "PASS" if r.passed else f"FAIL ({r.verify_detail})"
            tokens = f"{total:,}{delta}" if r.has_usage else "no telemetry"
            print(
                f"| `{task}` | {arm_name} | `{r.model}` | {status} | {r.llm_requests} | {r.tool_calls} ({r.rust_efficiency_cmds}) "
                f"| {max(0, r.input_tokens - r.cache_read_tokens):,} | {r.cache_read_tokens:,} | {r.output_tokens:,} "
                f"| {tokens} | {r.api_duration_ms:,} |"
            )
    for task, why in excluded.items():
        print(f"\nExcluded from aggregate: `{task}`: {why}")
    if agg.pairs == 0:
        print("\nNo comparable pairs: aggregate not computed.")
        return
    print(f"\nAggregate over {agg.pairs} comparable pair(s):")
    print(f"Aggregate Total (In+Out): {agg.total_base:,} -> {agg.total_re:,} ({pct(agg.total_base, agg.total_re)})")
    print(f"Aggregate Fresh (Uncached In+Out): {agg.fresh_base:,} -> {agg.fresh_re:,} ({pct(agg.fresh_base, agg.fresh_re)})")


def failed_arm(task: str, arm: str, model: str, detail: str) -> ArmResult:
    return ArmResult(
        task=task, arm=arm, model=model, passed=False, verify_detail=f"arm error: {detail}", exit_code=-1, wall_s=0.0,
        api_duration_ms=0, llm_requests=0, tool_calls=0, rust_efficiency_cmds=0, input_tokens=0, output_tokens=0,
        cache_read_tokens=0, cache_write_tokens=0, reasoning_tokens=0, has_usage=False,
    )


def write_results(path: Path, results: list[ArmResult]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps([asdict(r) for r in results], indent=2) + "\n", encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(description="Paired baseline vs rust-efficiency Copilot CLI benchmark (RE-021).")
    parser.add_argument(
        "--model",
        default="auto",
        help="Copilot model id for both arms (default: auto, exploratory: Copilot may pick a different model per arm).",
    )
    parser.add_argument("--tasks", default=",".join(TASKS.keys()), help="Comma-separated task names.")
    parser.add_argument("--arms", default="baseline,rust-efficiency", help="Comma-separated arms to run.")
    parser.add_argument("--timeout", type=int, default=240, help="Per-arm timeout in seconds.")
    parser.add_argument("--out", type=Path, help="Optional path to write full JSON results.")
    parser.add_argument("--save-events", type=Path, help="Optional directory to save raw JSONL event traces.")
    args = parser.parse_args()

    selected = [t.strip() for t in args.tasks.split(",") if t.strip()]
    arms = [a.strip() for a in args.arms.split(",") if a.strip()]
    work_root = Path(tempfile.mkdtemp(prefix="re021-bench-"))
    print(f"Work dir: {work_root} (model={args.model})", flush=True)
    if args.model == "auto":
        print("note: --model auto is exploratory; pairs whose arms report different models are left out of the aggregate", flush=True)

    results: list[ArmResult] = []
    try:
        for task in selected:
            for arm in arms:
                print(f"Running {task} [{arm}]...", flush=True)
                try:
                    res = run_arm(task, arm, args.model, work_root, args.timeout, args.save_events)
                except Exception as exc:  # one broken arm must not discard the runs already completed
                    print(f"  -> arm failed: {exc}", flush=True)
                    res = failed_arm(task, arm, args.model, str(exc))
                results.append(res)
                if args.out:
                    write_results(args.out, results)
                total = res.input_tokens + res.output_tokens
                print(
                    f"  -> pass={res.passed} ({res.verify_detail}) "
                    f"turns={res.llm_requests} tools={res.tool_calls} (re={res.rust_efficiency_cmds}) "
                    f"in={res.input_tokens:,} cache_read={res.cache_read_tokens:,} out={res.output_tokens:,} "
                    f"total={total:,} wall={res.wall_s:.1f}s",
                    flush=True,
                )
        print_summary(results)
        if args.out:
            write_results(args.out, results)
            print(f"\nSaved JSON to {args.out}")
    finally:
        shutil.rmtree(work_root, ignore_errors=True)
    failed = [f"{r.task} [{r.arm}]" for r in results if not r.passed]
    if failed:
        print(f"\n{len(failed)} arm(s) failed: {', '.join(failed)}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
