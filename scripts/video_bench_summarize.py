"""Summarizer and matrix aggregator for OxiBrowser Windows video benchmarks.

Adapted from Phase 48's local summarize.py/report.py into a reusable CLI & library.
Computes per-run segment metrics (normal, fullscreen, pip, hidden, switch),
cold vs warm first frame, resource stats (CPU, GPU decode/3D, RAM), multi-run
median / IQR (linear interpolation, Type 7 quartiles), paired candidate-minus-baseline
deltas, and Faz 52 acceptance/target checks.
"""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
import re
import statistics
from typing import Any


MIB = 1024 * 1024
UNEXPECTED_EVENT_NAMES = ("pause", "waiting", "stalled", "error", "ended")
PERCENTILE_METHOD = "linear_interpolation_type7"
GPU_DECODE_RE = re.compile(r"_engtype_(?:VideoDecode|VideoCodec)(?:_\d+)?$", re.IGNORECASE)
GPU_3D_RE = re.compile(r"_engtype_3D(?:_\d+)?$", re.IGNORECASE)
REQUIRED_VISIBLE_MODES = ("normal", "fullscreen", "pip")
REQUIRED_TRANSITIONS = ("fullscreen_enter", "fullscreen_exit", "pip_enter", "pip_exit")


def load_jsonl(path: Path) -> list[dict[str, Any]]:
    if not path.exists():
        return []
    return [
        json.loads(line)
        for line in path.read_text(encoding="utf-8-sig").splitlines()
        if line.strip()
    ]


def rounded(number: float | int | None, digits: int = 2) -> float | None:
    if number is None:
        return None
    return round(float(number), digits)


def mean(samples: list[float]) -> float | None:
    return statistics.mean(samples) if samples else None


def percentile(sorted_values: list[float], fraction: float) -> float | None:
    """Type 7 linear interpolation percentile (matches R/NumPy default)."""
    if not sorted_values:
        return None
    if len(sorted_values) == 1:
        return float(sorted_values[0])
    pos = (len(sorted_values) - 1) * fraction
    lower = math.floor(pos)
    upper = math.ceil(pos)
    if lower == upper:
        return float(sorted_values[lower])
    weight = pos - lower
    return float(sorted_values[lower] * (1.0 - weight) + sorted_values[upper] * weight)


def distribution_stats(values: list[float | int | None], digits: int = 2) -> dict[str, Any]:
    clean = sorted(float(v) for v in values if v is not None)
    if not clean:
        return {
            "n": 0,
            "values": [],
            "median": None,
            "q1": None,
            "q3": None,
            "iqr": None,
            "min": None,
            "max": None,
        }
    q1 = percentile(clean, 0.25)
    med = percentile(clean, 0.50)
    q3 = percentile(clean, 0.75)
    return {
        "n": len(clean),
        "values": [rounded(v, digits) for v in values if v is not None],
        "median": rounded(med, digits),
        "q1": rounded(q1, digits),
        "q3": rounded(q3, digits),
        "iqr": rounded(q3 - q1, digits) if q1 is not None and q3 is not None else None,
        "min": rounded(clean[0], digits),
        "max": rounded(clean[-1], digits),
    }


def resource_stats(samples: list[dict[str, Any]], start: float | None, end: float | None) -> dict[str, Any]:
    if start is None or end is None:
        window: list[dict[str, Any]] = []
    else:
        window = [sample for sample in samples if start <= sample["t"] <= end]

    cpu_time = 0.0
    capacity = 0.0
    cpu_reset_count = 0
    exited_between_samples_count = 0
    spawned_counted_count = 0
    has_creation_time = False
    for before, after in zip(window, window[1:]):
        before_cpu: dict[tuple[int, int | None], int] = {}
        for p in before["processes"]:
            ct = p.get("creation_time")
            if ct is not None:
                has_creation_time = True
            before_cpu[(int(p["pid"]), ct)] = int(p["cpu_100ns"])
        after_keys: set[tuple[int, int | None]] = set()
        before_ft = before.get("filetime_utc")
        for p in after["processes"]:
            ct = p.get("creation_time")
            if ct is not None:
                has_creation_time = True
            key = (int(p["pid"]), ct)
            after_keys.add(key)
            if key in before_cpu:
                delta = int(p["cpu_100ns"]) - before_cpu[key]
                if delta >= 0:
                    cpu_time += delta / 1e7
                else:
                    cpu_reset_count += 1
            elif ct is not None and before_ft is not None and int(ct) >= int(before_ft):
                cpu_time += int(p["cpu_100ns"]) / 1e7
                spawned_counted_count += 1
        exited_between_samples_count += len(set(before_cpu) - after_keys)
        capacity += (after["t"] - before["t"]) * after["cpu_logical"]

    decode: list[float] = []
    three_d: list[float] = []
    dominant: list[float] = []
    gpu_error_count = 0
    gpu_missing_count = 0
    for sample in window:
        if sample.get("gpu_error"):
            gpu_error_count += 1
            continue
        gpu_entries = sample.get("gpu")
        if gpu_entries is None:
            gpu_missing_count += 1
            continue
        engines: dict[str, float] = {}
        for entry in gpu_entries:
            parts = entry["engine"].split("_", 2)
            name = parts[2] if len(parts) == 3 else entry["engine"]
            engines[name] = engines.get(name, 0.0) + float(entry["percent"])
        decode.append(max((u for name, u in engines.items() if GPU_DECODE_RE.search(name)), default=0.0))
        three_d.append(max((u for name, u in engines.items() if GPU_3D_RE.search(name)), default=0.0))
        dominant.append(max(engines.values(), default=0.0))

    if not window:
        gpu_status = "missing"
    elif dominant and (gpu_error_count or gpu_missing_count):
        gpu_status = "partial"
    elif dominant:
        gpu_status = "measured"
    elif gpu_error_count:
        gpu_status = "error"
    else:
        gpu_status = "missing"

    cpu_status = "measured" if capacity > 0 else "insufficient_samples"
    private = [sum(p["private_bytes"] for p in s["processes"]) / MIB for s in window]
    working = [sum(p["working_bytes"] for p in s["processes"]) / MIB for s in window]
    return {
        "resource_samples": len(window),
        "cpu_status": cpu_status,
        "cpu_accounting": "creation_time_aware" if has_creation_time else "legacy_pid_only",
        "cpu_percent": rounded(100.0 * cpu_time / capacity, 3) if capacity > 0 else None,
        "cpu_reset_count": cpu_reset_count,
        "spawned_counted_count": spawned_counted_count,
        "exited_between_samples_count": exited_between_samples_count,
        "working_mib_mean": rounded(mean(working), 1),
        "working_mib_peak": rounded(max(working), 1) if working else None,
        "private_mib_mean": rounded(mean(private), 1),
        "private_mib_peak": rounded(max(private), 1) if private else None,
        "gpu_status": gpu_status,
        "gpu_samples": len(dominant),
        "gpu_error_count": gpu_error_count,
        "gpu_missing_count": gpu_missing_count,
        "gpu_dominant_percent": rounded(mean(dominant)),
        "gpu_decode_percent": rounded(mean(decode)),
        "gpu_3d_percent": rounded(mean(three_d)),
    }


def frame_delta(before: dict[str, Any], after: dict[str, Any]) -> dict[str, Any]:
    total = int(after["total"] - before["total"])
    dropped = int(after["dropped"] - before["dropped"])
    decoded = int(after["decoded"] - before["decoded"])
    presented = int(after["presented"] - before["presented"])
    return {
        "media_s": rounded(after["media"] - before["media"], 3),
        "total": total,
        "decoded": decoded,
        "presented": presented,
        "dropped": dropped,
        "dropped_percent": rounded(100.0 * dropped / total) if total > 0 else None,
    }


def frame_totals(modes: list[dict[str, Any]]) -> dict[str, Any]:
    totals = {
        field: sum(int(mode[field]) for mode in modes)
        for field in ("total", "dropped", "decoded", "presented")
    }
    total = totals["total"]
    totals["dropped_percent"] = rounded(100.0 * totals["dropped"] / total) if total > 0 else None
    totals["duration_s"] = rounded(sum(float(mode["duration_s"]) for mode in modes), 3)
    totals["media_s"] = rounded(sum(float(mode["media_s"]) for mode in modes), 3)
    return totals


def _add_slice(acc: dict[str, float], before: dict[str, Any], after: dict[str, Any]) -> None:
    acc["duration_s"] += max(0.0, float(after["t"] - before["t"]) / 1000.0)
    acc["media_s"] += max(0.0, float(after["media"] - before["media"]))
    acc["total"] += max(0, int(after["total"] - before["total"]))
    acc["decoded"] += max(0, int(after["decoded"] - before["decoded"]))
    acc["presented"] += max(0, int(after["presented"] - before["presented"]))
    acc["dropped"] += max(0, int(after["dropped"] - before["dropped"]))


def _finalize_slice(acc: dict[str, float]) -> dict[str, Any]:
    total = int(acc["total"])
    dropped = int(acc["dropped"])
    return {
        "duration_s": rounded(acc["duration_s"], 3),
        "media_s": rounded(acc["media_s"], 3),
        "total": total,
        "decoded": int(acc["decoded"]),
        "presented": int(acc["presented"]),
        "dropped": dropped,
        "dropped_percent": rounded(100.0 * dropped / total) if total > 0 else None,
    }


def _compute_switch_slices(
    switch_start: dict[str, Any] | None,
    switch_end: dict[str, Any] | None,
    switches: list[dict[str, Any]],
) -> dict[str, Any]:
    if not switch_start or not switch_end or not switches:
        return {}
    if not all("pre_snapshot" in s and "snapshot" in s for s in switches):
        return {}
    hidden_acc = {"duration_s": 0.0, "media_s": 0.0, "total": 0.0, "decoded": 0.0, "presented": 0.0, "dropped": 0.0}
    visible_acc = {"duration_s": 0.0, "media_s": 0.0, "total": 0.0, "decoded": 0.0, "presented": 0.0, "dropped": 0.0}
    transition_acc = {"duration_s": 0.0, "media_s": 0.0, "total": 0.0, "decoded": 0.0, "presented": 0.0, "dropped": 0.0}
    prev_snap = switch_start["snapshot"]
    prev_hidden = bool(prev_snap.get("hidden", False))
    for sw in switches:
        pre = sw["pre_snapshot"]
        post = sw["snapshot"]
        _add_slice(hidden_acc if prev_hidden else visible_acc, prev_snap, pre)
        _add_slice(transition_acc, pre, post)
        prev_snap = post
        prev_hidden = bool(post.get("hidden", False))
    _add_slice(hidden_acc if prev_hidden else visible_acc, prev_snap, switch_end["snapshot"])
    return {
        "switch_visible": _finalize_slice(visible_acc),
        "switch_hidden": _finalize_slice(hidden_acc),
        "switch_transition": _finalize_slice(transition_acc),
    }


def summarize_run(run_dir: Path) -> dict[str, Any]:
    events = load_jsonl(run_dir / "samples.jsonl")
    source = load_jsonl(run_dir / "resources.jsonl")
    groups: dict[str, dict[str, Any]] = {}
    switch_events_raw: list[dict[str, Any]] = []
    switch_start: dict[str, Any] | None = None
    switch_end: dict[str, Any] | None = None
    idle_start: float | None = None
    playback_start_js: float | None = None
    playback_end_js: float | None = None
    playback_end_elapsed: float | None = None

    results: dict[str, Any] = {
        "directory": run_dir.name,
        "path": str(run_dir),
        "modes": {},
        "transitions": {},
        "switches": [],
    }
    for event in events:
        kind = event.get("kind")
        if kind == "metadata":
            results["metadata"] = event
            if "audio_verification" in event:
                results["audio_verification"] = event["audio_verification"]
        elif kind == "segment_start":
            groups[event["mode"]] = event
            if event["mode"] == "switch":
                switch_start = event
        elif kind == "segment_end":
            beginning = groups[event["mode"]]
            if event["mode"] == "switch":
                switch_end = event
            before, after = beginning["snapshot"], event["snapshot"]
            results["modes"][event["mode"]] = {
                "duration_s": rounded(event["elapsed"] - beginning["elapsed"], 3),
                **frame_delta(before, after),
                **resource_stats(source, beginning["elapsed"], event["elapsed"]),
            }
        elif kind == "transition":
            results["transitions"][event["name"]] = {
                key: event[key]
                for key in event
                if key in ("success", "elapsed_ms", "result", "error")
            }
        elif kind == "switch":
            switch_events_raw.append(event)
            results["switches"].append(
                {
                    "n": event["n"],
                    "direction": event.get("direction"),
                    "ms": rounded(event["elapsed_ms"]),
                    "success": event["success"],
                    "desynced": bool(event.get("desynced", False)),
                    "paused": event["snapshot"]["paused"],
                    "hidden_after": event["snapshot"].get("hidden"),
                    "media": event["snapshot"]["media"],
                    "unexpected_players": event["background"]["players"],
                    "video_players": event.get("video_players"),
                }
            )
        elif kind == "idle_start":
            idle_start = event["elapsed"]
        elif kind == "idle_end":
            results["idle"] = resource_stats(source, idle_start, event["elapsed"])
        elif kind == "startup":
            results["startup_ms"] = rounded(event["elapsed_ms"])
        elif kind == "playback_start":
            results["playing_ms"] = rounded(event["playing_ms"])
            cold_ff = event.get("cold_first_frame_ms", event.get("first_frame_ms"))
            results["first_frame_ms"] = rounded(cold_ff)
            results["cold_first_frame_ms"] = rounded(cold_ff)
            results["playback_elapsed"] = event["elapsed"]
            playback_start_js = event.get("playback_start_js")
        elif kind == "playback_end":
            playback_end_elapsed = event["elapsed"]
            playback_end_js = event.get("playback_end_js")
            results["playback_end_elapsed"] = playback_end_elapsed
        elif kind == "warm_first_frame":
            results["warm_first_frame"] = event
            if event.get("error"):
                results["warm_first_frame_ms"] = None
                results["warm_probe_error"] = str(event["error"])
            else:
                warm_ms = event.get("warm_first_frame_ms", event.get("warmFirstFrameMs"))
                results["warm_first_frame_ms"] = rounded(warm_ms) if (warm_ms is not None and warm_ms >= 0) else None
                if warm_ms is not None and warm_ms < 0:
                    results["warm_probe_error"] = f"negative_warm_first_frame_ms:{warm_ms}"
        elif kind in ("summary", "blocked", "unsupported"):
            results[kind] = event

    results.setdefault(
        "audio_verification",
        {
            "status": "not_measured",
            "reason": "System audio output / dual-audio loopback capture is not implemented in this runner.",
        },
    )

    if "summary" in results:
        modes = list(results["modes"].values())
        results["playback_totals"] = frame_totals(modes)
        visible_modes = [
            mode
            for name, mode in results["modes"].items()
            if name in REQUIRED_VISIBLE_MODES
        ]
        results["visible_totals"] = frame_totals(visible_modes)
        results["visible_totals_complete"] = all(name in results["modes"] for name in REQUIRED_VISIBLE_MODES)
        results["transitions_ok"] = all(
            results["transitions"].get(name, {}).get("success") is True for name in REQUIRED_TRANSITIONS
        )
        results["hidden_totals"] = results["modes"].get("hidden")
        results["switch_slices"] = _compute_switch_slices(switch_start, switch_end, switch_events_raw)

        end_elapsed = playback_end_elapsed if playback_end_elapsed is not None else results["summary"]["elapsed"]
        raw_events = results["summary"].get("events", [])
        if playback_start_js is not None and playback_end_js is not None:
            checked_events = [
                ev for ev in raw_events if playback_start_js <= ev.get("t", -1) <= playback_end_js
            ]
        else:
            checked_events = raw_events
        results["unexpected_media_events"] = [
            ev for ev in checked_events if ev.get("name") in UNEXPECTED_EVENT_NAMES
        ]
        results["playback_resources"] = resource_stats(source, results.get("playback_elapsed"), end_elapsed)
        switch_times = sorted(sw["ms"] for sw in results["switches"] if sw["success"] and sw["ms"] is not None)
        results["switch_p95_ms"] = (
            switch_times[math.ceil(0.95 * len(switch_times)) - 1] if switch_times else None
        )
        results["switch_unexpected_players"] = sum(
            int(sw["unexpected_players"]) for sw in results["switches"]
        )
        results["switch_video_player_anomalies"] = sum(
            1 for sw in results["switches"] if sw.get("video_players") is not None and int(sw["video_players"]) != 1
        )
        results["switch_desynced_count"] = sum(1 for sw in results["switches"] if sw.get("desynced"))
        results["switch_paused_count"] = sum(1 for sw in results["switches"] if sw["paused"])
        results["extra_targets"] = int(results["summary"].get("extra_targets", 0))

    return results


def _fixture_key(run: dict[str, Any]) -> str:
    meta = run.get("metadata", {})
    if meta.get("fixture_name"):
        return str(meta["fixture_name"])
    fixture = meta.get("fixture")
    if fixture:
        return Path(fixture).stem
    return "unknown"


def _parse_fps(avg_frame_rate: Any) -> float | None:
    if not avg_frame_rate or not isinstance(avg_frame_rate, str):
        return None
    if "/" in avg_frame_rate:
        num_s, den_s = avg_frame_rate.split("/", 1)
        try:
            den = float(den_s)
            return float(num_s) / den if den > 0 else None
        except ValueError:
            return None
    try:
        return float(avg_frame_rate)
    except ValueError:
        return None


def _is_60fps(probe: dict[str, Any]) -> bool:
    fps = _parse_fps(probe.get("avg_frame_rate"))
    if fps is None:
        return True
    return 59.0 <= fps <= 61.0


def _is_1080p60(fixture_key: str, meta: dict[str, Any]) -> bool:
    probe = meta.get("fixture_probe") or {}
    if probe.get("width") == 1920 and probe.get("height") == 1080:
        return _is_60fps(probe)
    return "1080" in fixture_key


def _is_4k60(fixture_key: str, meta: dict[str, Any]) -> bool:
    probe = meta.get("fixture_probe") or {}
    if probe.get("width") == 3840 and probe.get("height") == 2160:
        return _is_60fps(probe)
    return "2160" in fixture_key or "4k" in fixture_key.lower()


def _extract_metric(run: dict[str, Any], path: tuple[str, ...]) -> float | None:
    cur: Any = run
    for key in path:
        if not isinstance(cur, dict) or key not in cur:
            return None
        cur = cur[key]
    if isinstance(cur, (int, float)):
        return float(cur)
    return None


METRIC_SPECS: list[tuple[str, tuple[str, ...], int]] = [
    ("visible_dropped_percent", ("visible_totals", "dropped_percent"), 2),
    ("normal_dropped_percent", ("modes", "normal", "dropped_percent"), 2),
    ("fullscreen_dropped_percent", ("modes", "fullscreen", "dropped_percent"), 2),
    ("pip_dropped_percent", ("modes", "pip", "dropped_percent"), 2),
    ("hidden_dropped_percent", ("modes", "hidden", "dropped_percent"), 2),
    ("switch_dropped_percent", ("modes", "switch", "dropped_percent"), 2),
    ("switch_hidden_dropped_percent", ("switch_slices", "switch_hidden", "dropped_percent"), 2),
    ("switch_visible_dropped_percent", ("switch_slices", "switch_visible", "dropped_percent"), 2),
    ("playback_cpu_percent", ("playback_resources", "cpu_percent"), 3),
    ("idle_cpu_percent", ("idle", "cpu_percent"), 3),
    ("gpu_decode_percent", ("playback_resources", "gpu_decode_percent"), 2),
    ("gpu_3d_percent", ("playback_resources", "gpu_3d_percent"), 2),
    ("gpu_dominant_percent", ("playback_resources", "gpu_dominant_percent"), 2),
    ("working_mib_mean", ("playback_resources", "working_mib_mean"), 1),
    ("working_mib_peak", ("playback_resources", "working_mib_peak"), 1),
    ("private_mib_mean", ("playback_resources", "private_mib_mean"), 1),
    ("private_mib_peak", ("playback_resources", "private_mib_peak"), 1),
    ("startup_ms", ("startup_ms",), 2),
    ("cold_first_frame_ms", ("cold_first_frame_ms",), 2),
    ("warm_first_frame_ms", ("warm_first_frame_ms",), 2),
    ("fullscreen_enter_ms", ("transitions", "fullscreen_enter", "elapsed_ms"), 2),
    ("pip_enter_ms", ("transitions", "pip_enter", "elapsed_ms"), 2),
    ("switch_p95_ms", ("switch_p95_ms",), 2),
]


def _hw_signature(meta: dict[str, Any]) -> str | None:
    env = meta.get("environment")
    if not env or env.get("probe_error"):
        return None
    cpu = env.get("cpu")
    cpu_logical = env.get("cpu_logical")
    gpus = env.get("gpus")
    wv2 = env.get("webview2_version")
    if not cpu or not cpu_logical or not gpus or not wv2:
        return None
    relevant = {
        "cpu": cpu,
        "cpu_logical": cpu_logical,
        "gpus": gpus,
        "webview2_version": wv2,
    }
    return json.dumps(relevant, sort_keys=True)


def _pair_key_sort(value: Any) -> tuple[int, str]:
    if isinstance(value, int):
        return (0, f"{value:09d}")
    return (1, str(value))


def _evaluate_absolute_targets(
    target_checks: list[dict[str, Any]],
    condition: str,
    fixture_key: str,
    sample_meta: dict[str, Any],
    metrics: dict[str, dict[str, Any]],
    role_runs: list[dict[str, Any]],
) -> None:
    vis_complete = all(r.get("visible_totals_complete", False) for r in role_runs)
    warm_errors = [r.get("warm_probe_error") for r in role_runs if r.get("warm_probe_error")]
    is_1080 = _is_1080p60(fixture_key, sample_meta)
    if is_1080:
        vis_med = metrics["visible_dropped_percent"]["median"]
        warm_med = metrics["warm_first_frame_ms"]["median"]
        target_checks.append(
            {
                "condition": condition,
                "check": "visible_dropped_1080p60_median_le_7.5",
                "value": vis_med,
                "limit": 7.5,
                "status": (
                    "fail"
                    if not vis_complete
                    else ("pass" if vis_med is not None and vis_med <= 7.5 else ("fail" if vis_med is not None else "not_measured"))
                ),
            }
        )
        target_checks.append(
            {
                "condition": condition,
                "check": "visible_dropped_1080p60_research_le_2.0",
                "value": vis_med,
                "limit": 2.0,
                "informational": True,
                "status": (
                    "not_met"
                    if not vis_complete
                    else ("pass" if vis_med is not None and vis_med <= 2.0 else ("not_met" if vis_med is not None else "not_measured"))
                ),
            }
        )
        target_checks.append(
            {
                "condition": condition,
                "check": "warm_first_frame_1080p60_median_le_25ms",
                "value": warm_med,
                "limit": 25.0,
                "errors": warm_errors or None,
                "status": (
                    "fail"
                    if warm_errors
                    else ("pass" if warm_med is not None and warm_med <= 25.0 else ("fail" if warm_med is not None else "not_measured"))
                ),
            }
        )
    idle_med = metrics["idle_cpu_percent"]["median"]
    target_checks.append(
        {
            "condition": condition,
            "check": "idle_cpu_median_le_0.20",
            "value": idle_med,
            "limit": 0.20,
            "status": "pass" if idle_med is not None and idle_med <= 0.20 else ("fail" if idle_med is not None else "not_measured"),
        }
    )


def aggregate_matrix(
    runs: list[dict[str, Any]],
    manifest: dict[str, Any] | None = None,
) -> dict[str, Any]:
    completed = [
        r for r in runs if "summary" in r and r["summary"].get("process_exit") is None
    ]
    non_completed = [
        {
            "directory": r.get("directory"),
            "status": "blocked" if "blocked" in r else ("unsupported" if "unsupported" in r else "incomplete"),
            "reason": (r.get("blocked") or r.get("unsupported") or {}).get("reason"),
            "exit_code": (r.get("summary") or r.get("blocked") or {}).get("process_exit"),
            "background_tabs": r.get("metadata", {}).get("background_tabs"),
        }
        for r in runs
        if r not in completed
    ]
    unsupported_conditions = {
        (_fixture_key(r), int(r.get("metadata", {}).get("background_tabs", 0)))
        for r in runs
        if "unsupported" in r
    }
    failed_or_incomplete = [item for item in non_completed if item["status"] != "unsupported"]

    grouped: dict[tuple[str, int], dict[str, list[dict[str, Any]]]] = {}
    for run in completed:
        meta = run.get("metadata", {})
        key = (_fixture_key(run), int(meta.get("background_tabs", 0)))
        role = str(meta.get("role") or meta.get("label") or "unknown")
        grouped.setdefault(key, {}).setdefault(role, []).append(run)

    hw_sig_list = [_hw_signature(r.get("metadata", {})) for r in completed]
    hw_sigs = {sig for sig in hw_sig_list if sig is not None}
    hw_missing = any(sig is None for sig in hw_sig_list)
    if not completed or (not hw_sigs and hw_missing):
        hardware_consistent: bool | None = None
    elif len(hw_sigs) > 1:
        hardware_consistent = False
    elif hw_missing:
        hardware_consistent = None
    else:
        hardware_consistent = True

    conditions: list[dict[str, Any]] = []
    target_checks: list[dict[str, Any]] = []
    has_1080_bg: set[int] = set()

    for (fixture_key, bg), by_role in sorted(grouped.items()):
        sample_meta = next(iter(by_role.values()))[0].get("metadata", {})
        if _is_1080p60(fixture_key, sample_meta):
            has_1080_bg.add(bg)
        role_stats: dict[str, dict[str, Any]] = {}
        for role, role_runs in sorted(by_role.items()):
            role_runs.sort(
                key=lambda r: (_pair_key_sort(r.get("metadata", {}).get("pair_index")), r.get("directory", ""))
            )
            metrics = {
                name: distribution_stats([_extract_metric(r, path) for r in role_runs], digits)
                for name, path, digits in METRIC_SPECS
            }
            role_stats[role] = {
                "count": len(role_runs),
                "order": [
                    {
                        "directory": r["directory"],
                        "pair_index": r.get("metadata", {}).get("pair_index"),
                        "order_index": r.get("metadata", {}).get("order_index"),
                        "duration": r.get("metadata", {}).get("duration"),
                        "binary_sha256": r.get("metadata", {}).get("binary_sha256"),
                    }
                    for r in role_runs
                ],
                "metrics": metrics,
            }

        paired: dict[str, Any] | None = None
        alternating_ok: bool | None = None
        pairing_errors: list[str] = []
        if "baseline" in by_role and "candidate" in by_role:
            base_by_pair: dict[int, dict[str, Any]] = {}
            cand_by_pair: dict[int, dict[str, Any]] = {}
            for r in by_role["baseline"]:
                pi = r.get("metadata", {}).get("pair_index")
                if not isinstance(pi, int):
                    pairing_errors.append(f"invalid_baseline_pair_index:{r['directory']}:{pi}")
                elif pi in base_by_pair:
                    pairing_errors.append(f"duplicate_baseline_pair_index:{pi}")
                else:
                    base_by_pair[pi] = r
            for r in by_role["candidate"]:
                pi = r.get("metadata", {}).get("pair_index")
                if not isinstance(pi, int):
                    pairing_errors.append(f"invalid_candidate_pair_index:{r['directory']}:{pi}")
                elif pi in cand_by_pair:
                    pairing_errors.append(f"duplicate_candidate_pair_index:{pi}")
                else:
                    cand_by_pair[pi] = r

            common_pairs = sorted(set(base_by_pair) & set(cand_by_pair))
            pair_orders: list[str] = []
            for p_idx in common_pairs:
                b_ord = base_by_pair[p_idx]["metadata"].get("order_index")
                c_ord = cand_by_pair[p_idx]["metadata"].get("order_index")
                if b_ord is not None and c_ord is not None:
                    if b_ord == c_ord:
                        pairing_errors.append(f"equal_order_index_pair:{p_idx}")
                    else:
                        pair_orders.append("BC" if b_ord < c_ord else "CB")
            if len(pair_orders) >= 2 and not pairing_errors:
                alternating_ok = all(pair_orders[i] != pair_orders[i - 1] for i in range(1, len(pair_orders)))
            paired_metrics: dict[str, Any] = {}
            for name, path, digits in METRIC_SPECS:
                deltas: list[float | None] = []
                for p_idx in common_pairs:
                    b_val = _extract_metric(base_by_pair[p_idx], path)
                    c_val = _extract_metric(cand_by_pair[p_idx], path)
                    deltas.append((c_val - b_val) if (b_val is not None and c_val is not None) else None)
                b_med = role_stats["baseline"]["metrics"][name]["median"]
                c_med = role_stats["candidate"]["metrics"][name]["median"]
                paired_metrics[name] = {
                    **distribution_stats(deltas, digits),
                    "unpaired_median_delta": (
                        rounded(c_med - b_med, digits) if (b_med is not None and c_med is not None) else None
                    ),
                }
            paired = {
                "pairs": len(common_pairs),
                "pair_orders": pair_orders,
                "alternating": alternating_ok,
                "pairing_errors": pairing_errors,
                "metrics": paired_metrics,
            }

            condition_id = f"{fixture_key}/bg{bg}"
            _evaluate_absolute_targets(
                target_checks, condition_id, fixture_key, sample_meta, role_stats["candidate"]["metrics"], by_role["candidate"]
            )
            is_1080 = _is_1080p60(fixture_key, sample_meta)
            is_4k = _is_4k60(fixture_key, sample_meta)
            vis_complete_all = all(
                r.get("visible_totals_complete", False) for r in (by_role["baseline"] + by_role["candidate"])
            )
            if is_1080:
                vis_delta = paired_metrics["visible_dropped_percent"]["median"]
                target_checks.append(
                    {
                        "condition": condition_id,
                        "check": "visible_dropped_1080p60_paired_delta_le_1.5pp",
                        "value": vis_delta,
                        "limit": 1.5,
                        "status": (
                            "fail"
                            if not vis_complete_all
                            else ("pass" if vis_delta is not None and vis_delta <= 1.5 else ("fail" if vis_delta is not None else "not_measured"))
                        ),
                    }
                )
            if is_4k and bg == 50:
                vis_delta = paired_metrics["visible_dropped_percent"]["median"]
                target_checks.append(
                    {
                        "condition": condition_id,
                        "check": "visible_dropped_4k60_bg50_paired_delta_le_1.0pp",
                        "value": vis_delta,
                        "limit": 1.0,
                        "status": (
                            "fail"
                            if not vis_complete_all
                            else ("pass" if vis_delta is not None and vis_delta <= 1.0 else ("fail" if vis_delta is not None else "not_measured"))
                        ),
                    }
                )
        else:
            for role, role_runs in sorted(by_role.items()):
                _evaluate_absolute_targets(
                    target_checks,
                    f"{fixture_key}/bg{bg}/{role}",
                    fixture_key,
                    sample_meta,
                    role_stats[role]["metrics"],
                    role_runs,
                )

        conditions.append(
            {
                "fixture": fixture_key,
                "background_tabs": bg,
                "roles": role_stats,
                "paired": paired,
            }
        )

    if completed:
        transitions_failed = [
            r["directory"] for r in completed if not (r.get("transitions_ok") and r.get("visible_totals_complete"))
        ]
        target_checks.append(
            {
                "condition": "all_completed",
                "check": "fullscreen_pip_transitions_ok",
                "value": {"runs": len(completed), "failed_runs": transitions_failed},
                "status": "pass" if not transitions_failed else "fail",
            }
        )

    all_bg_runs = [
        r for r in runs if int(r.get("metadata", {}).get("background_tabs", 0)) > 0 and "unsupported" not in r
    ]
    if all_bg_runs:
        bg_completed = [r for r in all_bg_runs if "summary" in r and r["summary"].get("process_exit") is None]
        bg_failed = [r["directory"] for r in all_bg_runs if r not in bg_completed]
        switches_ok = not bg_failed and all(
            r["summary"].get("switches") == 20
            and r["summary"].get("successful_switches") == 20
            and r.get("switch_paused_count", 0) == 0
            and r.get("switch_unexpected_players", 0) == 0
            and r.get("switch_video_player_anomalies", 0) == 0
            and r.get("switch_desynced_count", 0) == 0
            and r.get("extra_targets", 0) == 0
            and r["summary"].get("process_exit") is None
            for r in bg_completed
        )
        target_checks.append(
            {
                "condition": "all_bg_gt_0",
                "check": "switches_20_clean",
                "value": {
                    "runs": len(all_bg_runs),
                    "completed": len(bg_completed),
                    "blocked_or_crashed": bg_failed,
                    "min_switches": min((r["summary"].get("switches", 0) for r in bg_completed), default=0),
                    "min_successful": min((r["summary"].get("successful_switches", 0) for r in bg_completed), default=0),
                    "paused_total": sum(r.get("switch_paused_count", 0) for r in bg_completed),
                    "unexpected_players_total": sum(r.get("switch_unexpected_players", 0) for r in bg_completed),
                    "video_player_anomalies_total": sum(r.get("switch_video_player_anomalies", 0) for r in bg_completed),
                    "desynced_total": sum(r.get("switch_desynced_count", 0) for r in bg_completed),
                    "extra_targets_total": sum(r.get("extra_targets", 0) for r in bg_completed),
                },
                "status": "pass" if switches_ok else "fail",
            }
        )

    non_unsupported_runs = [r for r in runs if "unsupported" not in r]
    unexpected_total = sum(len(r.get("unexpected_media_events", [])) for r in completed)
    blocked_total = len(non_unsupported_runs) - len(completed)
    target_checks.append(
        {
            "condition": "all_non_unsupported",
            "check": "unexpected_media_events_zero",
            "value": {"unexpected_events": unexpected_total, "blocked_or_crashed_runs": blocked_total},
            "status": "pass" if (unexpected_total == 0 and blocked_total == 0 and len(completed) > 0) else "fail",
        }
    )

    matrix_compliant = bool(
        manifest
        and manifest.get("mode") == "matrix"
        and manifest.get("repeats", 0) >= 3
        and manifest.get("duration", 0) >= 60
        and len(conditions) > 0
        and hardware_consistent is True
        and {0, 50, 100}.issubset(has_1080_bg)
        and len(failed_or_incomplete) == 0
        and all(
            (
                c["paired"] is not None
                and c["paired"]["pairs"] >= 3
                and c["paired"]["alternating"] is True
                and not c["paired"]["pairing_errors"]
            )
            for c in conditions
            if (c["fixture"], c["background_tabs"]) not in unsupported_conditions
        )
    )

    audio_statuses = sorted(
        {r.get("audio_verification", {}).get("status", "not_measured") for r in completed}
    ) or ["not_measured"]

    return {
        "schema_version": 2,
        "percentile_method": PERCENTILE_METHOD,
        "manifest": manifest,
        "hardware_consistent": hardware_consistent,
        "hardware_signature_count": len(hw_sigs),
        "matrix_compliant": matrix_compliant,
        "unsupported_conditions": [f"{fx}/bg{bg}" for fx, bg in sorted(unsupported_conditions)],
        "audio_verification": {
            "status": audio_statuses[0] if len(audio_statuses) == 1 else "mixed",
            "observed_statuses": audio_statuses,
            "note": "Dual-audio output verification must be measured separately or recorded as not_measured.",
        },
        "completed_runs": len(completed),
        "non_completed_runs": non_completed,
        "conditions": conditions,
        "target_checks": target_checks,
        "raw_runs": runs,
    }


def _fmt_dist(stat: dict[str, Any] | None, suffix: str = "") -> str:
    if not stat or stat.get("median") is None:
        return "—"
    med = str(stat["median"])
    iqr = str(stat["iqr"]) if stat.get("iqr") is not None else "—"
    return f"{med}{suffix} (IQR {iqr}, n={stat['n']})"


def render_markdown(report: dict[str, Any]) -> str:
    lines = [
        "# OxiBrowser Faz 52 Video Benchmark Özeti",
        "",
        f"- Tamamlanan koşu: {report['completed_runs']}",
        f"- Tamamlanmayan / desteklenmeyen: {len(report['non_completed_runs'])}",
        f"- Matrix uyumlu (>=3 tekrar, >=60s, dönüşümlü sıra): {report['matrix_compliant']}",
        f"- Donanım tutarlılığı: {report['hardware_consistent']}",
        f"- Çift ses / sistem sesi doğrulaması: {report['audio_verification']['status']}",
        f"- Çeyrekler yöntemi: `{report['percentile_method']}`",
        "",
    ]

    for cond in report["conditions"]:
        lines.append(f"## {cond['fixture']} / bg={cond['background_tabs']}")
        lines.append("")
        lines.append("| Metrik | " + " | ".join(cond["roles"].keys()) + (" | Eşleşmiş Δ (cand-base)" if cond["paired"] else "") + " |")
        lines.append("|---|" + "|".join(["---:"] * (len(cond["roles"]) + (1 if cond["paired"] else 0))) + "|")
        for name, _, _ in METRIC_SPECS:
            row = [name]
            for role in cond["roles"]:
                row.append(_fmt_dist(cond["roles"][role]["metrics"].get(name)))
            if cond["paired"]:
                row.append(_fmt_dist(cond["paired"]["metrics"].get(name)))
            lines.append("| " + " | ".join(row) + " |")
        if cond["paired"]:
            lines.append("")
            lines.append(f"Sıra: {', '.join(cond['paired']['pair_orders'])} (alternating={cond['paired']['alternating']})")
        lines.append("")

    if report["target_checks"]:
        lines.append("## Hedef kontrolleri")
        lines.append("")
        lines.append("| Koşul | Kontrol | Değer | Sınır | Durum |")
        lines.append("|---|---|---:|---:|---|")
        for chk in report["target_checks"]:
            lines.append(
                f"| {chk['condition']} | {chk['check']} | {chk.get('value')} | {chk.get('limit', '—')} | {chk['status']} |"
            )
        lines.append("")

    if report["non_completed_runs"]:
        lines.append("## Tamamlanmayan / desteklenmeyen koşular")
        lines.append("")
        for item in report["non_completed_runs"]:
            lines.append(f"- `{item['directory']}`: {item['status']} ({item.get('reason')})")
        lines.append("")

    return "\n".join(lines)


def summarize_directory(root_dir: Path, labels: list[str] | None = None) -> dict[str, Any]:
    manifest_path = root_dir / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8-sig")) if manifest_path.exists() else None
    run_dirs: list[Path] = []
    if manifest and manifest.get("run_dirs"):
        for rel in manifest["run_dirs"]:
            candidate = Path(rel)
            if not candidate.is_absolute():
                candidate = root_dir / candidate
            if candidate.is_dir():
                run_dirs.append(candidate)
    else:
        for path in sorted(root_dir.iterdir()):
            if not path.is_dir():
                continue
            if not (path / "samples.jsonl").exists():
                continue
            if labels and not any(path.name.startswith(label + "-") for label in labels):
                continue
            run_dirs.append(path)
    runs = [summarize_run(path) for path in run_dirs]
    return aggregate_matrix(runs, manifest=manifest)


def main() -> None:
    parser = argparse.ArgumentParser(description="Summarize OxiBrowser Windows video benchmark runs.")
    parser.add_argument("target_dir", type=Path, help="Matrix/run root directory containing run subdirs.")
    parser.add_argument("--labels", nargs="*", help="Optional run-directory prefix filter when no manifest.json exists.")
    parser.add_argument("--json-out", type=Path, help="Write JSON summary to this path instead of stdout only.")
    parser.add_argument("--md-out", type=Path, help="Optional Markdown summary output path.")
    args = parser.parse_args()

    report = summarize_directory(args.target_dir.resolve(), labels=args.labels)
    payload = json.dumps(report, indent=2, ensure_ascii=False)
    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(payload + "\n", encoding="utf-8")
    else:
        print(payload)
    if args.md_out:
        args.md_out.parent.mkdir(parents=True, exist_ok=True)
        args.md_out.write_text(render_markdown(report), encoding="utf-8")


if __name__ == "__main__":
    main()
