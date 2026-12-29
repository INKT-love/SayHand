"""Synthetic fixtures only: no real run logs, models, credentials, or network."""

from __future__ import annotations

import csv
import importlib.util
import io
import json
import math
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


SPEC = importlib.util.spec_from_file_location("portable_timing", Path(__file__).with_name("timing.py"))
assert SPEC and SPEC.loader
timing = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(timing)


def transport(identity=1, attempt=1, outcome="completed", **fields):
    return {"ev": "transport", "id": identity, "attempt": attempt, "outcome": outcome,
            "server_outcome_unknown": False, "request_bytes": 100, "attempted_bytes": 100,
            "history_items": 2, "history_bytes": 60, "input_items": 1, "input_bytes": 30,
            "prepare_ms": 5, "headers_ms": 20, "first_event_ms": 30, "total_ms": 40, **fields}


class TimingTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="sayhand-timing-synthetic-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def fixture(self, name, events):
        path = self.root / name
        path.write_text("".join(json.dumps(event, ensure_ascii=False) + "\n" for event in events), encoding="utf-8")
        return path

    def test_each_file_owns_its_ids_and_pooling_never_merges_them(self):
        first = self.fixture("first.jsonl", [
            {"ev": "start", "variant": "A"}, {"ev": "ask", "id": 1},
            transport(outcome="http_rejected", http_status=400, total_ms=25),
            transport(attempt=2, request_bytes=90, attempted_bytes=190, total_ms=70),
            {"ev": "answered", "id": 1, "ms": 110, "usage": {"encoded_ms": 35}},
        ])
        second = self.fixture("second.jsonl", [
            {"ev": "start", "variant": "A"}, {"ev": "ask", "id": 1},
            transport(request_bytes=50, attempted_bytes=50, total_ms=20),
        ])
        one, two = timing.summarize(first), timing.summarize(second)
        self.assertEqual((one.counts["transport_requests"], two.counts["transport_requests"]), (1, 1))
        self.assertEqual((one.counts["http_attempts"], one.counts["http_retry_attempts"]), (2, 1))
        self.assertEqual(one.counts["transport_completed"], 1)
        self.assertEqual(one.counts["transport_http_rejected"], 0, "the first rejection is an intermediate attempt")
        self.assertEqual(one.metrics["transport_total_ms"], [70])
        self.assertEqual(one.metrics["transport_request_bytes"], [90])
        self.assertEqual(one.metrics["transport_attempted_bytes"], [190])
        pooled = timing.pooled([one, two], "A")
        self.assertEqual(pooled.counts["transport_requests"], 2)
        self.assertEqual(pooled.counts["http_attempts"], 3)
        self.assertEqual(pooled.metrics["transport_total_ms"], [70, 20])

    def test_last_rejection_without_an_agent_failure_is_ambiguous(self):
        path = self.fixture("rejects.jsonl", [
            transport(1, outcome="http_rejected", http_status=422),
            transport(2, outcome="http_rejected", http_status=400), {"ev": "ask_failed", "id": 2, "error": "secret"},
            transport(3, outcome="cancelled", server_outcome_unknown=True),
            transport(4, outcome="transport_error", server_outcome_unknown=True),
            transport(0, attempt=8), transport(None),
        ])
        result = timing.summarize(path)
        self.assertEqual(result.counts["transport_rejected_or_unfinished"], 1)
        self.assertEqual(result.counts["transport_http_rejected"], 1)
        self.assertEqual(result.counts["transport_unknown_results"], 2)
        self.assertEqual(result.counts["transport_unattributed_records"], 2)
        self.assertEqual(result.counts["http_attempts"], 4)
        self.assertEqual(len(result.metrics["transport_total_ms"]), 3, "an intermediate or unfinished rejection is not end-to-end latency")

    def test_duplicate_transport_reports_are_not_extra_attempts_or_samples(self):
        event = transport(attempt=2, attempted_bytes=195)
        path = self.fixture("duplicates.jsonl", [event, {**event, "t": 9999}])
        result = timing.summarize(path)
        self.assertEqual(result.counts["transport_duplicate_records"], 1)
        self.assertEqual(result.counts["http_attempts"], 2)
        self.assertEqual(result.metrics["transport_total_ms"], [40])

    def test_negative_first_action_values_are_kept_and_nonpresses_are_separate(self):
        path = self.fixture("firsts.jsonl", [
            {"ev": "first_act", "what": "step", "total_ms": -50, "asked_ms": -100, "hand_ms": 5},
            {"ev": "first_act", "what": "step", "total_ms": 150},
            {"ev": "first_act", "what": "mark", "total_ms": -100},
            {"ev": "first_act", "what": "nothing was pressed", "total_ms": -20},
        ])
        result = timing.summarize(path)
        self.assertEqual(result.metrics["first_act_step_total_ms"], [-50, 150])
        self.assertEqual(result.metrics["first_act_no_press_total_ms"], [-20])
        self.assertEqual(result.metrics["first_act_asked_ms"], [-100])
        self.assertEqual(result.counts["first_act_early_events"], 3)
        output = io.StringIO()
        timing.write_report(output, [result])
        rows = list(csv.DictReader(io.StringIO(output.getvalue())))
        step = next(row for row in rows if row["metric"] == "first_act_step_total_ms")
        self.assertEqual((step["min"], step["p50"], step["p95"], step["max"]), ("-50", "50", "140", "150"))

    def test_speech_abandonment_local_match_pause_and_resume_are_counted(self):
        path = self.fixture("events.jsonl", [
            {"ev": "prepared", "id": 8, "ms": 12},
            {"ev": "speech_ready", "from_begin_ms": 420, "from_end_ms": 90},
            {"ev": "speech_ready", "from_begin_ms": True, "from_end_ms": "private"},
            {"ev": "given_up", "id": 8}, {"ev": "called_off", "id": 8},
            {"ev": "given_up_over", "id": 8, "ms": 550},
            {"ev": "local_app", "matched": True}, {"ev": "local_app", "matched": False},
            {"ev": "takeover"}, {"ev": "resume"}, {"ev": "task_suspended"}, {"ev": "task_resumed"},
        ])
        result = timing.summarize(path)
        self.assertEqual(result.counts["abandoned_requests"], 1, "given_up plus called_off describes one request")
        self.assertEqual(result.metrics["abandoned_answer_ms"], [550])
        self.assertEqual(result.metrics["agent_prepared_ms"], [12])
        self.assertEqual(result.metrics["speech_from_begin_ms"], [420])
        self.assertEqual(result.metrics["speech_from_end_ms"], [90])
        for counter in ("local_app_matches", "takeover_pauses", "resumes", "task_suspensions", "task_resumptions"):
            self.assertEqual(result.counts[counter], 1)

    def test_restarts_inside_one_file_open_a_new_id_namespace(self):
        path = self.fixture("joined.jsonl", [
            {"ev": "start", "variant": "A"}, transport(total_ms=10),
            {"ev": "start", "variant": "B"}, transport(total_ms=20),
        ])
        result = timing.summarize(path)
        self.assertEqual(result.variant, "mixed")
        self.assertEqual(result.counts["transport_requests"], 2)
        self.assertEqual(result.metrics["transport_total_ms"], [10, 20])
        labeled = timing.summarize(path, "A")
        self.assertEqual(labeled.counts["variant_label_conflicts"], 1)

    def test_output_contains_only_whitelisted_labels_and_numbers(self):
        secret = "SENSITIVE_PRIVATE_SENTINEL"
        path = self.fixture(secret + ".jsonl", [
            {"ev": "start", "variant": secret, "model": secret, "url": "https://" + secret},
            {"ev": "ask", "id": 1, "text": secret, "Authorization": secret},
            transport(outcome=secret, headers_ms=secret, total_ms=True),
            {"ev": "first_act", "what": secret, "total_ms": 50, "text": secret},
            {"ev": secret, "password": secret},
        ])
        output, errors = io.StringIO(), io.StringIO()
        self.assertEqual(timing.main(["--a", str(path), "--pooled"], output=output, errors=errors), 0)
        self.assertNotIn(secret, output.getvalue() + errors.getvalue())
        self.assertNotIn(str(self.root), output.getvalue() + errors.getvalue())
        rows = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual({row["scope"] for row in rows}, {"run", "variant"})
        for row in rows:
            self.assertIn(row["variant"], ("A", "B", "mixed", "unknown"))
            self.assertIn(row["category"], ("count", "latency_ms", "bytes", "items"))
            self.assertIn(row["metric"], timing.COUNTS + tuple(timing.METRICS))
            for field in ("run", "count", "min", "p50", "p95", "max", "mean", "sum"):
                self.assertTrue(row[field] == "" or math.isfinite(float(row[field])))

    def test_only_explicit_files_are_opened_read_only(self):
        path = self.fixture("selected.jsonl", [transport()])
        original_open = Path.open
        calls = []

        def opened(target, mode="r", *args, **kwargs):
            calls.append((target, mode))
            self.assertEqual(target, path)
            self.assertEqual(mode, "rb")
            return original_open(target, mode, *args, **kwargs)

        with patch.object(Path, "open", opened), patch.object(Path, "glob", side_effect=AssertionError("no discovery")), patch.object(Path, "rglob", side_effect=AssertionError("no discovery")):
            result = timing.summarize(path)
        self.assertEqual(calls, [(path, "rb")])
        self.assertEqual(result.counts["transport_requests"], 1)

    def test_network_paths_and_nonfinite_or_out_of_range_metrics_are_rejected(self):
        with patch.object(Path, "open", side_effect=AssertionError("network paths must not be opened")):
            for raw in (r"\\server\share\private.jsonl", "//server/share/private.jsonl"):
                self.assertEqual(timing.summarize(Path(raw)).counts["read_errors"], 1)
        path = self.fixture("range.jsonl", [transport(total_ms=1e300, headers_ms=float("inf"))])
        self.assertEqual(timing.summarize(path).counts["invalid_lines"], 1)
        path = self.fixture("range.jsonl", [transport(total_ms=1e300, headers_ms=5)])
        result = timing.summarize(path)
        self.assertEqual(result.metrics["transport_total_ms"], [])
        self.assertEqual(result.metrics["transport_headers_ms"], [5])

    def test_malformed_unicode_oversized_lines_and_private_errors_do_not_leak(self):
        path = self.root / "synthetic.jsonl"
        path.write_bytes(b'\xef\xbb\xbf{"ev":"takeover"}\n{broken\n\xff\n[1,2]\n')
        result = timing.summarize(path)
        self.assertEqual((result.counts["lines"], result.counts["invalid_lines"], result.counts["takeover_pauses"]), (4, 3, 1))
        path.write_bytes(b'{"private":"' + b'x' * 140 + b'"}\n{"ev":"resume"}\n')
        with patch.object(timing, "MAX_LINE_BYTES", 64):
            result = timing.summarize(path)
        self.assertEqual((result.counts["lines"], result.counts["overlong_lines"], result.counts["resumes"]), (2, 1, 1))
        output, errors = io.StringIO(), io.StringIO()
        missing = str(self.root / "SENSITIVE_MISSING_FILE")
        self.assertEqual(timing.main([missing], output=output, errors=errors), 1)
        self.assertNotIn("SENSITIVE", output.getvalue() + errors.getvalue())
        output, errors = io.StringIO(), io.StringIO()
        self.assertEqual(timing.main(["--SENSITIVE_OPTION"], output=output, errors=errors), 2)
        self.assertEqual(errors.getvalue(), "timing_error,usage\n")


if __name__ == "__main__":
    unittest.main()
