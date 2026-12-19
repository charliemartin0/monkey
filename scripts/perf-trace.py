#!/usr/bin/env python3
"""Reads the window's `MONKEY_TRACE` JSONL and reports frame-pacing statistics.

Commander: `summary TRACE [--from-wall MS] [--to-wall MS] [--page NAME]
[--entries-min N] [--input-only] [--gap-ms N]`.
`--gap-ms` splits drawn frames into bursts wherever the gap exceeds N ms, and
`--by-entries` splits them whenever the rendered entry count changes, so a
quiet-poll streaming case reports the frames each update actually drew instead
of counting the idle second between updates as a dropped frame.

Frame time is the interval between consecutive drawn frames (`at_ms`, Rune's
encode-finished monotonic clock) within a burst; work time is Rune's own
`update_ms + encode_ms` for each drawn frame. Percentiles are nearest-rank.
"""

import argparse
import json
import math
import os
import sys


def percentile(values, fraction):
    if not values:
        return None
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, math.ceil(fraction * len(ordered)) - 1))
    return ordered[index]


def stats(values):
    if not values:
        return {"n": 0, "p50": None, "p95": None, "max": None, "mean": None}
    return {
        "n": len(values),
        "p50": round(percentile(values, 0.50), 3),
        "p95": round(percentile(values, 0.95), 3),
        "max": round(max(values), 3),
        "mean": round(sum(values) / len(values), 3),
    }


def load_trace(path):
    start = None
    marks = {}
    metrics = {}
    notes = {}
    frames = []
    with open(path, "r", encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if not line:
                continue
            try:
                row = json.loads(line)
            except json.JSONDecodeError:
                continue
            kind = row.get("k")
            if kind == "start":
                start = row
            elif kind == "marks":
                marks.update(row.get("marks", {}))
                metrics.update(row.get("metrics", {}))
                notes.update(row.get("notes", {}))
            elif kind == "frame":
                frames.append(row)
    return {"start": start, "marks": marks, "metrics": metrics, "notes": notes, "frames": frames}


def summary(path, from_wall=None, to_wall=None, page=None, entries_min=None, input_only=False, gap_ms=None, by_entries=False):
    trace = load_trace(path)
    frames = trace["frames"]
    outcomes = {}
    for frame in frames:
        outcome = frame.get("outcome", "other")
        outcomes[outcome] = outcomes.get(outcome, 0) + 1
    drawn = [f for f in frames if f.get("outcome") == "drawn"]
    selected = []
    for frame in drawn:
        if from_wall is not None and frame.get("wall_ms", 0) < from_wall:
            continue
        if to_wall is not None and frame.get("wall_ms", 0) > to_wall:
            continue
        if page is not None and frame.get("page") != page:
            continue
        if entries_min is not None and frame.get("entries", 0) < entries_min:
            continue
        if input_only and frame.get("input_to_frame_ms") is None:
            continue
        selected.append(frame)

    bursts = []
    if selected:
        current = [selected[0]]
        for previous, frame in zip(selected, selected[1:]):
            gap = frame["at_ms"] - previous["at_ms"]
            changed_entries = by_entries and frame.get("entries") != previous.get("entries")
            long_gap = gap_ms is not None and gap > gap_ms
            if changed_entries or long_gap:
                bursts.append(current)
                current = [frame]
            else:
                current.append(frame)
        bursts.append(current)

    intervals = []
    burst_intervals = []
    burst_spans = []
    for burst in bursts:
        for previous, frame in zip(burst, burst[1:]):
            interval = frame["at_ms"] - previous["at_ms"]
            intervals.append(interval)
            burst_intervals.append(interval)
        if len(burst) > 1:
            burst_spans.append(burst[-1]["at_ms"] - burst[0]["at_ms"])
    work = []
    updates = []
    encodes = []
    for frame in selected:
        update = frame.get("update_ms")
        encode = frame.get("encode_ms")
        if update is not None:
            updates.append(update)
        if encode is not None:
            encodes.append(encode)
        if update is not None and encode is not None:
            work.append(update + encode)
    input_latency = [f["input_to_frame_ms"] for f in selected if f.get("input_to_frame_ms") is not None]
    bursts_report = []
    for burst in bursts:
        spans = [b["at_ms"] - a["at_ms"] for a, b in zip(burst, burst[1:])]
        burst_work = [(f.get("update_ms") or 0.0) + (f.get("encode_ms") or 0.0) for f in burst]
        bursts_report.append({
            "entries": burst[0].get("entries") if by_entries else None,
            "first_at_ms": round(burst[0]["at_ms"], 3),
            "first_wall_ms": burst[0].get("wall_ms"),
            "frames": len(burst),
            "span_ms": round(burst[-1]["at_ms"] - burst[0]["at_ms"], 3) if len(burst) > 1 else 0.0,
            "interval_ms": stats(spans),
            "max_interval_ms": round(max(spans), 3) if spans else None,
            "work_ms": stats(burst_work),
            "max_work_ms": round(max(burst_work), 3),
        })

    span_ms = (selected[-1]["at_ms"] - selected[0]["at_ms"]) if len(selected) > 1 else 0.0
    burst_span_ms = sum(burst_spans)
    frames_in_bursts = sum(len(b) for b in bursts)
    return {
        "trace": path,
        "start": trace["start"],
        "marks": trace["marks"],
        "metrics": trace["metrics"],
        "notes": trace["notes"],
        "outcomes": outcomes,
        "frames_selected": len(selected),
        "first_at_ms": selected[0]["at_ms"] if selected else None,
        "last_at_ms": selected[-1]["at_ms"] if selected else None,
        "span_ms": round(span_ms, 3),
        "frame_interval_ms": stats(intervals),
        "burst_span_ms": round(burst_span_ms, 3),
        "fps_span": round((len(selected) - 1) / (span_ms / 1000.0), 2) if span_ms > 0 and len(selected) > 1 else None,
        "fps_bursts": round(frames_in_bursts / (burst_span_ms / 1000.0), 2) if burst_span_ms > 0 else None,
        "dropped_over_16_7": sum(1 for value in intervals if value > 16.7),
        "dropped_over_33_4": sum(1 for value in intervals if value > 33.4),
        "missed_vsyncs_16_7": sum(max(0, math.ceil(value / 16.7) - 1) for value in intervals),
        "work_ms": stats(work),
        "update_ms": stats(updates),
        "encode_ms": stats(encodes),
        "input_to_frame_ms": stats(input_latency),
        "bursts": bursts_report,
    }


def cold(path):
    with open(path, "r", encoding="utf-8") as handle:
        runs = json.load(handle)
    fields = {
        "external_map_ms": [r["external_map_ms"] for r in runs if r.get("external_map_ms") is not None],
        "loop_built_ms": [r.get("marks", {}).get("loop.built") for r in runs if r.get("marks", {}).get("loop.built") is not None],
        "window_create_ms": [r.get("marks", {}).get("window.create") for r in runs if r.get("marks", {}).get("window.create") is not None],
        "first_frame_layout_ms": [r.get("marks", {}).get("frame.first.layout") for r in runs if r.get("marks", {}).get("frame.first.layout") is not None],
        "first_frame_painted_ms": [r.get("marks", {}).get("frame.first.painted") for r in runs if r.get("marks", {}).get("frame.first.painted") is not None],
        "first_frame_presented_ms": [r.get("marks", {}).get("frame.first.presented") for r in runs if r.get("marks", {}).get("frame.first.presented") is not None],
        "gpu_adapter_ms": [r.get("marks", {}).get("gpu.adapter") for r in runs if r.get("marks", {}).get("gpu.adapter") is not None],
        "state_first_ms": [r.get("marks", {}).get("monkey.state.first") for r in runs if r.get("marks", {}).get("monkey.state.first") is not None],
        "home_ready_ms": [r.get("marks", {}).get("monkey.home.ready") for r in runs if r.get("marks", {}).get("monkey.home.ready") is not None],
    }
    report = {}
    for name, values in fields.items():
        rounded = [round(v, 3) for v in values]
        report[name] = {
            "runs": rounded,
            "median": round(percentile(rounded, 0.5), 3) if rounded else None,
            "min": round(min(rounded), 3) if rounded else None,
            "max": round(max(rounded), 3) if rounded else None,
        }
    report["runs"] = len(runs)
    report["notes"] = sorted({k: v for r in runs for k, v in r.get("notes", {}).items()}.items())
    return report


def collect_cold(runs_json, trace_path, external_map_ms):
    trace = load_trace(trace_path)
    if os.path.exists(runs_json):
        with open(runs_json, "r", encoding="utf-8") as handle:
            runs = json.load(handle)
    else:
        runs = []
    runs.append({
        "trace": trace_path,
        "external_map_ms": external_map_ms,
        "marks": trace["marks"],
        "notes": trace["notes"],
    })
    with open(runs_json, "w", encoding="utf-8") as handle:
        json.dump(runs, handle, indent=2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    s = sub.add_parser("summary")
    s.add_argument("trace")
    s.add_argument("--from-wall", type=int)
    s.add_argument("--to-wall", type=int)
    s.add_argument("--page")
    s.add_argument("--entries-min", type=int)
    s.add_argument("--input-only", action="store_true")
    s.add_argument("--gap-ms", type=float)
    s.add_argument("--by-entries", action="store_true")
    c = sub.add_parser("cold")
    c.add_argument("runs_json")
    cc = sub.add_parser("collect-cold")
    cc.add_argument("runs_json")
    cc.add_argument("trace")
    cc.add_argument("external_map_ms", type=float)
    args = parser.parse_args()
    if args.command == "summary":
        print(json.dumps(summary(args.trace, args.from_wall, args.to_wall, args.page, args.entries_min, args.input_only, args.gap_ms, args.by_entries), indent=2))
    elif args.command == "cold":
        print(json.dumps(cold(args.runs_json), indent=2))
    else:
        collect_cold(args.runs_json, args.trace, args.external_map_ms)


if __name__ == "__main__":
    main()
