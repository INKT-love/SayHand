"""Offline, numeric-only summaries of explicitly supplied SayHand JSONL files."""

from __future__ import annotations

import argparse
from collections import Counter
import csv
import json
import math
from pathlib import Path
import sys
from typing import TextIO


MAX_LINE_BYTES = 16 << 20
COUNTS = (
    "files", "read_errors", "lines", "invalid_lines", "overlong_lines", "ignored_records", "starts",
    "variant_label_conflicts", "agent_requests", "agent_unattributed_requests", "answered_requests",
    "failed_requests", "abandoned_requests", "called_off_requests", "abandoned_end_requests",
    "local_app_matches", "takeover_pauses", "resumes", "task_suspensions", "task_resumptions",
    "speech_ready_events", "first_act_step_events", "first_act_mark_events", "first_act_no_press_events",
    "first_act_other_events", "first_act_early_events", "transport_records", "transport_duplicate_records",
    "transport_unattributed_records", "transport_requests", "http_attempts", "http_retry_attempts",
    "transport_unmeasured_attempts", "transport_rejection_reports", "transport_unknown_results",
    "transport_completed", "transport_incomplete", "transport_failed", "transport_http_rejected",
    "transport_rejected_or_unfinished", "transport_cancelled", "transport_not_sent",
    "transport_history_rebuild", "transport_transport_error", "transport_stream_error",
    "transport_closed_early", "transport_unclassified",
)
TRANSPORT_FIELDS = (
    "attempt", "request_bytes", "attempted_bytes", "history_items", "history_bytes", "input_items",
    "input_bytes", "removed_images", "removed_image_bytes", "prepare_ms", "headers_ms",
    "first_event_ms", "total_ms", "http_status",
)
OUTCOMES = frozenset((
    "completed", "incomplete", "failed", "http_rejected", "cancelled", "not_sent", "history_rebuild",
    "transport_error", "stream_error", "closed_early",
))
METRICS = {
    "agent_prepared_ms": "latency_ms", "answer_total_ms": "latency_ms",
    "answer_encoded_ms": "latency_ms", "answer_headers_ms": "latency_ms",
    "answer_first_internal_event_ms": "latency_ms", "abandoned_answer_ms": "latency_ms",
    "speech_from_begin_ms": "latency_ms", "speech_from_end_ms": "latency_ms",
    **{f"first_act_{kind}_total_ms": "latency_ms" for kind in ("step", "mark", "no_press", "other")},
    **{f"first_act_{field}": "latency_ms" for field in (
        "spoke_ms", "words_came_ms", "first_asked_ms", "asked_ms", "decided_ms", "hand_ms", "pressing_ms"
    )},
    "first_act_questions": "items", "first_act_given_up": "items",
    **{f"transport_{field}": "latency_ms" for field in ("prepare_ms", "headers_ms", "first_event_ms", "total_ms")},
    **{f"transport_{field}": "bytes" for field in (
        "request_bytes", "attempted_bytes", "history_bytes", "input_bytes", "removed_image_bytes"
    )},
    **{f"transport_{field}": "items" for field in ("history_items", "input_items", "removed_images")},
}
FIRST_KINDS = {"step": "step", "mark": "mark", "nothing was pressed": "no_press"}


def number(value, *, signed=False):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    try:
        if not math.isfinite(value) or abs(value) > (1 << 64) - 1 or not signed and value < 0:
            return None
    except OverflowError:
        return None
    return value


def request_id(value):
    return value if isinstance(value, int) and not isinstance(value, bool) and value > 0 else None


class Summary:
    def __init__(self):
        self.counts = Counter({key: 0 for key in COUNTS})
        self.metrics = {key: [] for key in METRICS}
        self.variants = set()
        self.variant = "unknown"
        self.segment = 0
        self.requests = {}

    def sample(self, metric, value, *, signed=False):
        value = number(value, signed=signed)
        if value is not None:
            self.metrics[metric].append(value)

    def consume(self, event):
        if not isinstance(event, dict):
            self.counts["invalid_lines"] += 1
            return
        kind = event.get("ev")
        if kind == "start":
            self.segment += 1
            self.counts["starts"] += 1
            if event.get("variant") in ("A", "B"):
                self.variants.add(event["variant"])
            return
        counters = {"takeover": "takeover_pauses", "resume": "resumes", "task_suspended": "task_suspensions", "task_resumed": "task_resumptions"}
        if kind in counters:
            self.counts[counters[kind]] += 1
            return
        if kind == "local_app":
            self.counts["local_app_matches"] += event.get("matched") is True
            return
        if kind == "speech_ready":
            self.counts["speech_ready_events"] += 1
            self.sample("speech_from_begin_ms", event.get("from_begin_ms"))
            self.sample("speech_from_end_ms", event.get("from_end_ms"))
            return
        if kind == "first_act":
            category = FIRST_KINDS.get(event.get("what"), "other") if isinstance(event.get("what"), str) else "other"
            self.counts[f"first_act_{category}_events"] += 1
            total = number(event.get("total_ms"), signed=True)
            if total is not None:
                self.sample(f"first_act_{category}_total_ms", total, signed=True)
                self.counts["first_act_early_events"] += total < 0
            for field in ("spoke_ms", "words_came_ms", "first_asked_ms", "asked_ms", "decided_ms", "hand_ms", "pressing_ms", "questions", "given_up"):
                self.sample(f"first_act_{field}", event.get(field), signed=field.endswith("_ms"))
            return
        if kind not in ("ask", "prepared", "answered", "ask_failed", "given_up", "given_up_over", "called_off", "transport"):
            self.counts["ignored_records"] += 1
            return
        identity = request_id(event.get("id"))
        if identity is None:
            if kind == "transport":
                self.counts["transport_unattributed_records"] += 1
            elif kind == "ask":
                self.counts["agent_unattributed_requests"] += 1
            return
        state = self.requests.setdefault((self.segment, identity), {"reports": [], "seen": set(), "samples": {}})
        if kind == "transport":
            report = {key: number(event.get(key)) for key in TRANSPORT_FIELDS}
            report["outcome"] = event.get("outcome") if event.get("outcome") in OUTCOMES else "unclassified"
            report["unknown"] = event.get("server_outcome_unknown") is True
            fingerprint = tuple(report.values())
            if fingerprint in state["seen"]:
                self.counts["transport_duplicate_records"] += 1
            else:
                state["seen"].add(fingerprint)
                state["reports"].append(report)
                self.counts["transport_records"] += 1
            return
        state[kind] = True
        if kind == "prepared":
            state["samples"]["agent_prepared_ms"] = event.get("ms")
        if kind == "answered":
            state["samples"]["answer_total_ms"] = event.get("ms")
            usage = event.get("usage") if isinstance(event.get("usage"), dict) else {}
            for field in ("encoded_ms", "headers_ms", "first_internal_event_ms"):
                state["samples"][f"answer_{field}"] = usage.get(field)
        if kind == "given_up_over":
            state["samples"]["abandoned_answer_ms"] = event.get("ms")
            if event.get("error") is not None:
                state["ask_failed"] = True

    def finish(self, label=None):
        self.variant = label or (next(iter(self.variants)) if len(self.variants) == 1 else "mixed" if self.variants else "unknown")
        if label and self.variants - {label}:
            self.counts["variant_label_conflicts"] = 1
        for state in self.requests.values():
            for event, counter in (("ask", "agent_requests"), ("answered", "answered_requests"), ("ask_failed", "failed_requests"), ("called_off", "called_off_requests"), ("given_up_over", "abandoned_end_requests")):
                self.counts[counter] += bool(state.get(event))
            self.counts["abandoned_requests"] += bool(state.get("given_up") or state.get("called_off"))
            for metric, value in state["samples"].items():
                self.sample(metric, value)
            reports = state["reports"]
            if not reports:
                continue
            self.counts["transport_requests"] += 1
            latest = max(enumerate(reports), key=lambda item: (item[1]["attempt"] or 0, item[0]))[1]
            attempts = latest["attempt"]
            if isinstance(attempts, int):
                self.counts["http_attempts"] += attempts
                self.counts["http_retry_attempts"] += max(0, attempts - 1)
            else:
                self.counts["transport_unmeasured_attempts"] += 1
            self.counts["transport_rejection_reports"] += sum(report["outcome"] == "http_rejected" for report in reports)
            self.counts["transport_unknown_results"] += any(report["unknown"] for report in reports)
            outcome = latest["outcome"]
            ambiguous = outcome == "http_rejected" and latest["http_status"] in (400, 422) and not state.get("ask_failed")
            self.counts["transport_rejected_or_unfinished" if ambiguous else f"transport_{outcome}"] += 1
            for field in TRANSPORT_FIELDS:
                metric = f"transport_{field}"
                if metric in METRICS and not (ambiguous and METRICS[metric] == "latency_ms"):
                    self.sample(metric, latest[field])
        self.requests.clear()
        return self


def reject_constant(_):
    raise ValueError("nonfinite")


def summarize(path: Path, label=None):
    """Open exactly this file. No glob, directory walk, configuration lookup, or related-file access."""
    result = Summary()
    result.counts["files"] = 1
    if str(path).startswith(("\\\\", "//")):
        result.counts["read_errors"] = 1
        return result.finish(label)
    try:
        with path.open("rb") as source:
            while line := source.readline(MAX_LINE_BYTES + 1):
                result.counts["lines"] += 1
                if len(line) > MAX_LINE_BYTES:
                    result.counts["overlong_lines"] += 1
                    while not line.endswith(b"\n") and (line := source.readline(MAX_LINE_BYTES + 1)):
                        pass
                    continue
                try:
                    text = line.decode("utf-8-sig")
                    if not text.strip():
                        continue
                    result.consume(json.loads(text, parse_constant=reject_constant))
                except (ValueError, UnicodeError, RecursionError, TypeError):
                    result.counts["invalid_lines"] += 1
    except OSError:
        result.counts["read_errors"] += 1
    return result.finish(label)


def pooled(summaries, variant):
    result = Summary()
    result.variant = variant
    for summary in summaries:
        if summary.variant == variant:
            result.counts.update(summary.counts)
            for metric in METRICS:
                result.metrics[metric].extend(summary.metrics[metric])
    return result


def quantile(values, fraction):
    position = (len(values) - 1) * fraction
    lower = math.floor(position)
    upper = math.ceil(position)
    return values[lower] + (values[upper] - values[lower]) * (position - lower)


def formatted(value):
    if isinstance(value, int):
        return str(value)
    return f"{value:.3f}".rstrip("0").rstrip(".") if value else "0"


def write_report(output: TextIO, summaries, include_pooled=False):
    writer = csv.writer(output, lineterminator="\n")
    writer.writerow(("scope", "run", "variant", "category", "metric", "count", "min", "p50", "p95", "max", "mean", "sum"))
    groups = [("run", index, summary) for index, summary in enumerate(summaries, 1)]
    if include_pooled:
        groups.extend(("variant", 0, pooled(summaries, variant)) for variant in ("A", "B") if any(summary.variant == variant for summary in summaries))
    for scope, index, summary in groups:
        for metric in COUNTS:
            writer.writerow((scope, index, summary.variant, "count", metric, summary.counts[metric], "", "", "", "", "", ""))
        for metric, category in METRICS.items():
            values = sorted(summary.metrics[metric])
            stats = (values[0], quantile(values, 0.5), quantile(values, 0.95), values[-1], sum(values) / len(values), sum(values)) if values else ("",) * 6
            writer.writerow((scope, index, summary.variant, category, metric, len(values), *(formatted(value) if value != "" else "" for value in stats)))


class UsageError(Exception):
    pass


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise UsageError


def main(argv=None, *, output=None, errors=None):
    output, errors = output or sys.stdout, errors or sys.stderr
    try:
        parser = Parser(prog="timing.py", description="Numeric-only, offline SayHand timing summaries.")
        parser.add_argument("--a", action="append", default=[], metavar="FILE", help="label this explicitly supplied file A; repeatable")
        parser.add_argument("--b", action="append", default=[], metavar="FILE", help="label this explicitly supplied file B; repeatable")
        parser.add_argument("--pooled", action="store_true", help="also pool completed per-file A/B summaries")
        parser.add_argument("files", nargs="*", metavar="FILE", help="infer only the fixed A/B label from start events")
        args = parser.parse_args(argv)
        files = [(path, "A") for path in args.a] + [(path, "B") for path in args.b] + [(path, None) for path in args.files]
        if not files:
            raise UsageError
        summaries = [summarize(Path(path), label) for path, label in files]
        write_report(output, summaries, args.pooled)
        return int(any(summary.counts["read_errors"] for summary in summaries))
    except UsageError:
        errors.write("timing_error,usage\n")
        return 2
    except KeyboardInterrupt:
        errors.write("timing_error,interrupted\n")
        return 130
    except Exception:
        errors.write("timing_error,internal\n")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
