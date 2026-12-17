"""Offline tests for agent_bench.py: no Copilot CLI, no cargo, only git.

Run with `python -m unittest discover -s scripts -p "test_*.py"`.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import agent_bench as ab  # noqa: E402


def arm(task: str, name: str, *, passed: bool = True, model: str = "m", inp: int = 100, cache: int = 40, out: int = 10,
        has_usage: bool = True) -> ab.ArmResult:
    return ab.ArmResult(
        task=task, arm=name, model=model, passed=passed, verify_detail="ok" if passed else "bad", exit_code=0, wall_s=1.0,
        api_duration_ms=0, llm_requests=1, tool_calls=0, rust_efficiency_cmds=0, input_tokens=inp, output_tokens=out,
        cache_read_tokens=cache, cache_write_tokens=0, reasoning_tokens=0, has_usage=has_usage,
    )


class AddedTestNames(unittest.TestCase):
    def test_finds_only_added_test_functions(self) -> None:
        diff = "\n".join([
            "+++ b/src/diag/tests.rs",
            "+#[test]",
            "+fn zero_budget_keeps_everything() {",
            "+}",
            " #[test]",
            " fn existing() {}",
            "+fn helper() {}",
            "+#[test]",
            "+pub fn long_line_is_omitted() {}",
            "-#[test]",
            "-fn removed() {}",
        ])
        self.assertEqual(ab.added_test_names(diff), ["zero_budget_keeps_everything", "long_line_is_omitted"])


class ChangedFiles(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = Path(tempfile.mkdtemp(prefix="agent-bench-test-"))
        (self.repo / "a.rs").write_text("1", encoding="utf-8")
        (self.repo / "b.rs").write_text("1", encoding="utf-8")
        self.base = ab.git_init_commit(self.repo)

    def tearDown(self) -> None:
        shutil.rmtree(self.repo, ignore_errors=True)

    def git(self, *args: str) -> None:
        subprocess.run(["git", *args], cwd=self.repo, check=True, capture_output=True)

    def test_sees_committed_staged_unstaged_and_untracked_changes(self) -> None:
        self.assertEqual(ab.changed_files(self.repo, self.base), set())
        (self.repo / "committed.rs").write_text("1", encoding="utf-8")
        self.git("add", "committed.rs")
        self.git("commit", "-q", "-m", "agent commit")
        (self.repo / "staged.rs").write_text("1", encoding="utf-8")
        self.git("add", "staged.rs")
        (self.repo / "a.rs").write_text("2", encoding="utf-8")
        (self.repo / "untracked.rs").write_text("1", encoding="utf-8")
        self.assertEqual(ab.changed_files(self.repo, self.base), {"committed.rs", "staged.rs", "a.rs", "untracked.rs"})


class ParseUsage(unittest.TestCase):
    def test_sums_every_model_and_names_them(self) -> None:
        data = {
            "totalApiDurationMs": 1500,
            "modelMetrics": {
                "m1": {"requests": {"count": 2}, "usage": {"inputTokens": 100, "outputTokens": 10, "cacheReadTokens": 50}},
                "m2": {"requests": {"count": 1}, "usage": {"inputTokens": 20, "outputTokens": 5, "reasoningTokens": 3}},
            },
        }
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "usage.json"
            path.write_text(json.dumps(data), encoding="utf-8")
            u = ab.parse_usage(path, "fallback")
        self.assertEqual(u["model"], "m1,m2")
        self.assertEqual((u["llm_requests"], u["input_tokens"], u["output_tokens"]), (3, 120, 15))
        self.assertEqual((u["cache_read_tokens"], u["reasoning_tokens"], u["api_duration_ms"]), (50, 3, 1500))

    def test_falls_back_to_current_then_requested_model(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "usage.json"
            path.write_text(json.dumps({"currentModel": "cur"}), encoding="utf-8")
            self.assertEqual(ab.parse_usage(path, "fallback")["model"], "cur")
            path.write_text("{}", encoding="utf-8")
            self.assertEqual(ab.parse_usage(path, "fallback")["model"], "fallback")


class Aggregate(unittest.TestCase):
    def test_counts_only_complete_passing_same_model_pairs_with_telemetry(self) -> None:
        results = [
            arm("ok", "baseline", inp=100, cache=40, out=10),
            arm("ok", "rust-efficiency", inp=80, cache=50, out=5),
            arm("failed", "baseline"),
            arm("failed", "rust-efficiency", passed=False),
            arm("unpaired", "baseline"),
            arm("no-usage", "baseline"),
            arm("no-usage", "rust-efficiency", has_usage=False, inp=0, cache=0, out=0),
            arm("models", "baseline", model="a"),
            arm("models", "rust-efficiency", model="b"),
        ]
        agg, excluded = ab.aggregate(results)
        self.assertEqual(agg.pairs, 1)
        self.assertEqual((agg.total_base, agg.total_re), (110, 85))
        self.assertEqual((agg.fresh_base, agg.fresh_re), (70, 35))
        self.assertEqual(set(excluded), {"failed", "unpaired", "no-usage", "models"})
        self.assertIn("different models", excluded["models"])
        self.assertIn("only one arm", excluded["unpaired"])

    def test_pct(self) -> None:
        self.assertEqual(ab.pct(200, 150), "-25.0%")
        self.assertEqual(ab.pct(0, 10), "-")

    def test_failed_arm_has_no_telemetry(self) -> None:
        r = ab.failed_arm("t", "baseline", "m", "boom")
        self.assertFalse(r.passed)
        self.assertFalse(r.has_usage)


if __name__ == "__main__":
    unittest.main()
