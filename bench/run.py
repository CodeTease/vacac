#!/usr/bin/env python3
"""Benchmark and regression harness for the precise garbage collector.

The harness compiles every workload in ``bench/cases`` at ``-O0`` and ``-O3``
with ``--gc=precise``, validates its checksum and heap accounting, measures
wall time and peak RSS, and derives allocation throughput plus pause
percentiles from ``VACA_GC_STATS``/``VACA_GC_TRACE``. A run can be saved as a
baseline and a later run can fail when a measured metric regresses beyond a
tolerance.
"""

import argparse
import json
import math
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

BENCH = Path(__file__).resolve().parent
EXPECTED = json.loads((BENCH / "expected.json").read_text())
DEFAULT_INPUT = BENCH / "input.txt"
MIXED_INPUT = BENCH / "mixed-input.txt"
TIME_BINARY = shutil.which("time")
TRACE_PREFIX = "vaca_gc collection="
SUMMARY_PREFIX = "vaca_gc allocations="
FIELD_RE = re.compile(r"([A-Za-z_]\w*)=([0-9.]+)")
REASON_RE = re.compile(r" reason=(\w+) ")
KIND_RE = re.compile(r" kind=(\w+) ")
BASE_ENV = {
    **{name: value for name, value in os.environ.items() if not name.startswith("VACA_GC_")},
    "LC_ALL": "C",
}

# name, human label, direction (+1 higher is worse, -1 lower is worse, 0 exact)
COMPARISONS = [
    ("wall_mean_ms", "wall time", 1, "noise"),
    ("peak_rss_kib", "peak RSS", 1, "noise"),
    ("allocations_per_second", "allocation throughput", -1, "noise"),
    ("pause_total_ms", "total pause", 1, "noise"),
    ("pause_p95_ms", "p95 pause", 1, "noise"),
    ("pause_p99_ms", "p99 pause", 1, "noise"),
    ("managed_peak_bytes", "managed peak heap", 1, "heap"),
    ("max_live_after_bytes", "max live heap", 1, "heap"),
    ("allocations", "allocation count", 0, "exact"),
    ("collections", "collection count", 0, "exact"),
    ("objects_at_exit", "objects at exit", 0, "exact"),
]


class HarnessError(Exception):
    pass


def same_file(left, right):
    try:
        return os.path.samefile(left, right)
    except OSError:
        return left.resolve() == right.resolve()


def display(command):
    return " ".join(str(part) for part in command)


def run_capture(command, *, stdin_data=b"", settings=None, collect_rss=False):
    """Run a child and return its output, elapsed wall time, and peak RSS.

    Peak RSS is measured by GNU time. ``wait4`` cannot be used directly from
    Python because a forked child inherits the interpreter's resident set in
    ``ru_maxrss`` before ``exec``, which overstates small benchmark programs.
    """
    environment = dict(BASE_ENV)
    environment.update(settings or {})
    rss_path = None
    child_command = [str(part) for part in command]
    if collect_rss:
        if not TIME_BINARY:
            raise HarnessError("peak RSS requires GNU time (the 'time' command)")
        with tempfile.NamedTemporaryFile(prefix="vacac-gc-rss-", delete=False) as rss_file:
            rss_path = Path(rss_file.name)
        child_command = [TIME_BINARY, "-f", "%M", "-o", str(rss_path), *child_command]
    try:
        with (
            tempfile.TemporaryFile() as input_file,
            tempfile.TemporaryFile() as output_file,
            tempfile.TemporaryFile() as error_file,
        ):
            input_file.write(stdin_data)
            input_file.seek(0)
            started = time.perf_counter()
            process = subprocess.Popen(
                child_command,
                stdin=input_file,
                stdout=output_file,
                stderr=error_file,
                env=environment,
            )
            process.wait()
            elapsed = time.perf_counter() - started
            output_file.seek(0)
            error_file.seek(0)
            peak_rss_kib = None
            if rss_path:
                try:
                    peak_rss_kib = int(rss_path.read_text().strip())
                except (OSError, ValueError):
                    peak_rss_kib = None
            return {
                "status": process.returncode,
                "stdout": output_file.read(),
                "stderr": error_file.read(),
                "seconds": elapsed,
                "peak_rss_kib": peak_rss_kib,
            }
    finally:
        if rss_path:
            rss_path.unlink(missing_ok=True)


def run_checked(command, *, stdin_data, expected, settings=None, collect_rss=False):
    result = run_capture(
        command,
        stdin_data=stdin_data,
        settings=settings,
        collect_rss=collect_rss,
    )
    if result["status"] != 0 or result["stdout"] != expected:
        raise HarnessError(
            f"{display(command)} failed\n"
            f"  status: {result['status']}\n"
            f"  expected stdout: {expected!r}\n"
            f"  actual stdout:   {result['stdout']!r}\n"
            f"  stderr: {result['stderr'].decode(errors='replace')}"
        )
    return result


def compile_case(compiler, source, executable, optimization):
    command = [
        compiler,
        source,
        "-q",
        f"-{optimization}",
        "--gc=precise",
        "-o",
        executable,
    ]
    result = run_capture(command)
    if result["status"] != 0:
        raise HarnessError(
            f"failed to compile {source}:\n{result['stderr'].decode(errors='replace')}"
        )


def parse_fields(line):
    fields = {}
    for name, text in FIELD_RE.findall(line):
        fields[name] = float(text) if "." in text else int(text)
    return fields


def parse_stats(stderr):
    text = stderr.decode(errors="replace")
    line = next((line for line in text.splitlines() if line.startswith(SUMMARY_PREFIX)), None)
    if line is None:
        raise HarnessError("VACA_GC_STATS did not produce an exit summary")
    return parse_fields(line)


def parse_trace(stderr):
    pauses = []
    work_ms = []
    live_after = []
    reasons = Counter()
    kinds = Counter()
    promoted = 0
    slices = 0
    max_slice_ms = 0.0
    for line in stderr.decode(errors="replace").splitlines():
        if not line.startswith(TRACE_PREFIX):
            continue
        fields = parse_fields(line)
        # `pause_ms` is the collector work for the whole cycle; `max_slice_ms`
        # is the longest uninterrupted slice and is the mutator-visible pause.
        pauses.append(float(fields.get("max_slice_ms", fields["pause_ms"])))
        work_ms.append(float(fields["pause_ms"]))
        live_after.append(int(fields["live_bytes_after"]))
        match = REASON_RE.search(line)
        reasons[match.group(1) if match else "unknown"] += 1
        match = KIND_RE.search(line)
        kinds[match.group(1) if match else "major"] += 1
        promoted += int(fields.get("promoted", 0))
        slices += int(fields.get("slices", 0))
        max_slice_ms = max(max_slice_ms, float(fields.get("max_slice_ms", 0.0)))
    return {
        "pauses": pauses,
        "work_ms": work_ms,
        "live_after": live_after,
        "reasons": reasons,
        "kinds": kinds,
        "promoted": promoted,
        "slices": slices,
        "max_slice_ms": max_slice_ms,
    }


def percentile(values, fraction):
    if not values:
        return 0.0
    ordered = sorted(values)
    position = (len(ordered) - 1) * fraction
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return ordered[lower]
    weight = position - lower
    return ordered[lower] + (ordered[upper] - ordered[lower]) * weight


def validate_bookkeeping(optimization, case, stats, trace):
    allocations = stats["allocations"]
    if stats["reclaimed"] != allocations:
        raise HarnessError(
            f"{optimization}/{case}: reclaimed {stats['reclaimed']} of {allocations} allocations"
        )
    if stats["pre_exit_reclaimed"] + stats["objects_at_exit"] != allocations:
        raise HarnessError(
            f"{optimization}/{case}: pre_exit_reclaimed + objects_at_exit does not match allocations"
        )
    if stats["collections"] != len(trace["pauses"]):
        raise HarnessError(
            f"{optimization}/{case}: trace has {len(trace['pauses'])} collections, "
            f"summary has {stats['collections']}"
        )
    if stats["growths"] > allocations:
        raise HarnessError(
            f"{optimization}/{case}: growths exceed allocations ({stats['growths']} > {allocations})"
        )
    maximum_live = max(trace["live_after"], default=0)
    if stats["managed_peak_bytes"] < maximum_live:
        raise HarnessError(
            f"{optimization}/{case}: managed peak is below a traced live heap size"
        )


def collector_flags(collector):
    if collector == "default":
        # BASE_ENV already removes inherited VACA_GC_* variables, so an empty
        # override leaves the compiled program on its product defaults.
        return {}
    if collector == "legacy":
        return {"VACA_GC_GENERATIONAL": "0", "VACA_GC_INCREMENTAL": "0"}
    return {
        "VACA_GC_GENERATIONAL": "1",
        "VACA_GC_INCREMENTAL": "1" if collector == "incremental" else "0",
    }


def collector_settings(collector):
    return {
        **collector_flags(collector),
        "VACA_GC_STATS": "1",
        "VACA_GC_TRACE": "1",
    }


def measure_case(compiler, output, optimization, case, warmup, runs, collector="default"):
    stdin_data = (MIXED_INPUT if case == "mixed" else DEFAULT_INPUT).read_bytes()
    expected = f"{EXPECTED[case]}\n".encode()
    executable = output / f"{optimization}-{case}-precise"
    compile_case(compiler, BENCH / "cases" / f"{case}.vca", executable, optimization)

    traced = run_checked(
        [executable],
        stdin_data=stdin_data,
        expected=expected,
        settings=collector_settings(collector),
    )
    stats = parse_stats(traced["stderr"])
    trace = parse_trace(traced["stderr"])
    validate_bookkeeping(optimization, case, stats, trace)

    timed_settings = collector_flags(collector)
    for _ in range(warmup):
        run_checked(
            [executable],
            stdin_data=stdin_data,
            expected=expected,
            settings=timed_settings,
        )
    samples = [
        run_checked(
            [executable],
            stdin_data=stdin_data,
            expected=expected,
            settings=timed_settings,
            collect_rss=True,
        )
        for _ in range(runs)
    ]
    wall_ms = [sample["seconds"] * 1000.0 for sample in samples]
    rss = [sample["peak_rss_kib"] for sample in samples if sample["peak_rss_kib"] is not None]
    pauses = trace["pauses"]
    mean_ms = statistics.fmean(wall_ms)
    return {
        "optimization": optimization,
        "case": case,
        "mode": "precise" if collector == "legacy" else f"precise-{collector}",
        "collector": collector,
        "wall_ms": {
            "mean": mean_ms,
            "median": statistics.median(wall_ms),
            "stddev": statistics.stdev(wall_ms) if len(wall_ms) > 1 else 0.0,
            "min": min(wall_ms),
            "max": max(wall_ms),
        },
        "peak_rss_kib": max(rss) if rss else None,
        "allocation": {
            "count": stats["allocations"],
            "per_second": stats["allocations"] / (mean_ms / 1000.0) if mean_ms else 0.0,
        },
        "live_heap": {
            "peak_bytes": stats["managed_peak_bytes"],
            "max_after_collection_bytes": max(trace["live_after"], default=0),
            "objects_at_exit": stats["objects_at_exit"],
        },
        "collections": stats["collections"],
        "growths": stats["growths"],
        "reclaimed": stats["reclaimed"],
        "pre_exit_reclaimed": stats["pre_exit_reclaimed"],
        "generations": {
            "minor_collections": stats.get("minor_collections", 0),
            "major_collections": stats.get("major_collections", 0),
            "promoted_objects": stats.get("promoted_objects", 0),
            "remembered_slots": stats.get("remembered_slots", 0),
            "young_bytes": stats.get("young_bytes", 0),
            "old_bytes": stats.get("old_bytes", 0),
            "incremental_slices": stats.get("incremental_slices", 0),
            "traced_minor": trace["kinds"].get("minor", 0),
            "traced_major": trace["kinds"].get("major", 0),
            "traced_promoted": trace["promoted"],
            "traced_slices": trace["slices"],
            "max_slice_ms": trace["max_slice_ms"],
        },
        "pause_ms": {
            "total": sum(trace["work_ms"]),
            "p50": percentile(pauses, 0.50),
            "p90": percentile(pauses, 0.90),
            "p95": percentile(pauses, 0.95),
            "p99": percentile(pauses, 0.99),
            "max": max(pauses, default=0.0),
            "count": len(pauses),
        },
        "reasons": dict(sorted(trace["reasons"].items())),
    }


def flat_metrics(row):
    return {
        "wall_mean_ms": row["wall_ms"]["mean"],
        "peak_rss_kib": row["peak_rss_kib"],
        "allocations": row["allocation"]["count"],
        "allocations_per_second": row["allocation"]["per_second"],
        "managed_peak_bytes": row["live_heap"]["peak_bytes"],
        "max_live_after_bytes": row["live_heap"]["max_after_collection_bytes"],
        "objects_at_exit": row["live_heap"]["objects_at_exit"],
        "collections": row["collections"],
        "pause_total_ms": row["pause_ms"]["total"],
        "pause_p95_ms": row["pause_ms"]["p95"],
        "pause_p99_ms": row["pause_ms"]["p99"],
    }


def metadata(compiler, options):
    version = run_capture([compiler, "--version"])
    return {
        "schema": 1,
        "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "compiler": str(compiler),
        "compiler_version": version["stdout"].decode(errors="replace").strip(),
        "platform": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "options": options,
    }


def print_table(rows):
    print(
        f"{'opt':<4} {'case':<11} {'wall ms':>16} {'alloc/s':>12} "
        f"{'peak heap':>12} {'peak RSS':>10} {'GCs':>7} {'mi/ma':>9} "
        f"{'slices':>7} {'p95 ms':>9} {'max ms':>9}"
    )
    for row in rows:
        wall = row["wall_ms"]
        rss = row["peak_rss_kib"]
        pause = row["pause_ms"]
        generations = row["generations"]
        print(
            f"{row['optimization']:<4} {row['case']:<11} "
            f"{wall['mean']:>10.1f}±{wall['stddev']:<5.1f} "
            f"{row['allocation']['per_second']:>12,.0f} "
            f"{row['live_heap']['peak_bytes']:>12,} "
            f"{(f'{rss:,}' if rss is not None else '-'):>10} "
            f"{row['collections']:>7,} "
            f"{generations['minor_collections']:>4,}/{generations['major_collections']:<4,} "
            f"{generations['incremental_slices']:>7,} "
            f"{pause['p95']:>9.3f} {pause['max']:>9.3f}"
        )


def compare_baseline(rows, baseline_path, tolerance):
    baseline = json.loads(baseline_path.read_text())
    if baseline.get("schema") != 1 or "results" not in baseline:
        raise HarnessError(f"{baseline_path} is not a benchmark baseline")
    previous = baseline["results"]
    current = {
        f"{row['optimization']}/{row['case']}/{row['mode']}": flat_metrics(row)
        for row in rows
    }
    missing = sorted(set(current) - set(previous))
    if missing:
        raise HarnessError(
            f"baseline is missing results for {', '.join(missing)}; regenerate it"
        )
    extra = sorted(set(previous) - set(current))
    if extra:
        print(f"warning: baseline has unused results: {', '.join(extra)}", file=sys.stderr)

    regressions = []
    print(
        f"baseline comparison against {baseline_path} "
        f"(noise tolerance {tolerance:.0%}, counts exact)"
    )
    for key, metrics in current.items():
        old_metrics = previous[key]
        failures = []
        for name, label, direction, kind in COMPARISONS:
            if name not in old_metrics or old_metrics[name] is None:
                continue
            old = old_metrics[name]
            new = metrics[name]
            if new is None:
                failures.append(f"{label}: current value is missing")
                continue
            if kind == "exact":
                if new != old:
                    failures.append(f"{label}: {old:,} -> {new:,}")
                continue
            if not old:
                if direction > 0 and new > 0:
                    failures.append(
                        f"{label}: {old:,.3f} -> {new:,.3f} (regressed from zero)"
                    )
                continue
            if direction > 0:
                change = (new - old) / old
            else:
                change = (old - new) / old
            limit = tolerance if kind == "noise" else tolerance / 2.0
            if change > limit:
                failures.append(
                    f"{label}: {old:,.3f} -> {new:,.3f} ({change:+.1%}, limit {limit:.1%})"
                )
        if failures:
            regressions.append((key, failures))
            print(f"  REGRESSION {key}")
            for failure in failures:
                print(f"    {failure}")
        else:
            print(f"  ok {key}")
    if regressions:
        raise HarnessError(f"{len(regressions)} baseline comparison(s) regressed")
    print("baseline comparison passed")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path, help="release vacac binary")
    parser.add_argument("output", type=Path, help="directory for binaries and results")
    parser.add_argument(
        "--opt",
        action="append",
        choices=("O0", "O1", "O2", "O3"),
        help="optimization level to measure; defaults to O0 and O3",
    )
    parser.add_argument(
        "--case",
        action="append",
        choices=tuple(EXPECTED),
        help="workload to run; defaults to all cases",
    )
    parser.add_argument(
        "--quick",
        action="store_true",
        help="use one warmup and three measured runs per case",
    )
    parser.add_argument(
        "--collector",
        choices=("default", "legacy", "generational", "incremental"),
        default="default",
        help="precise collector mode to measure (default: compiler product settings)",
    )
    parser.add_argument("--baseline", type=Path, help="fail when metrics regress past a saved baseline")
    parser.add_argument("--save-baseline", type=Path, help="write the flattened metrics to this path")
    parser.add_argument(
        "--tolerance",
        type=float,
        default=0.25,
        help="allowed regression fraction for time, RSS, throughput, and pause metrics (default 0.25)",
    )
    parser.add_argument("--json", type=Path, help="result file; defaults to OUTPUT/results.json")
    args = parser.parse_args(argv)
    if args.tolerance < 0:
        parser.error("--tolerance must be non-negative")
    output = args.output.resolve()
    result_path = args.json or output / "results.json"
    if args.baseline and same_file(result_path, args.baseline):
        parser.error("--baseline and the JSON result file must name different files")
    if args.save_baseline and same_file(result_path, args.save_baseline):
        parser.error("--save-baseline and the JSON result file must name different files")
    if args.baseline and args.save_baseline and same_file(args.baseline, args.save_baseline):
        parser.error("--baseline and --save-baseline must name different files")
    if not args.compiler.is_file():
        parser.error(f"compiler not found: {args.compiler}")
    if not TIME_BINARY:
        parser.error("GNU time is required for peak RSS; install the 'time' package")

    optimizations = args.opt or ["O0", "O3"]
    cases = args.case or list(EXPECTED)
    warmup, runs = (1, 3) if args.quick else (2, 7)
    output.mkdir(parents=True, exist_ok=True)
    compiler = args.compiler.resolve()

    try:
        rows = [
            measure_case(
                compiler,
                output,
                optimization,
                case,
                warmup,
                runs,
                collector=args.collector,
            )
            for optimization in optimizations
            for case in cases
        ]
        options = {
            "optimizations": optimizations,
            "cases": cases,
            "warmup": warmup,
            "measured_runs": runs,
            "collector": args.collector,
        }
        report = {
            **metadata(compiler, options),
            "results": rows,
        }
        result_path.write_text(json.dumps(report, indent=2) + "\n")
        print_table(rows)
        print(f"wrote {result_path}")

        if args.save_baseline:
            baseline = {
                **metadata(compiler, options),
                "results": {
                    f"{row['optimization']}/{row['case']}/{row['mode']}": flat_metrics(row)
                    for row in rows
                },
            }
            args.save_baseline.write_text(json.dumps(baseline, indent=2) + "\n")
            print(f"wrote baseline {args.save_baseline}")
        if args.baseline:
            compare_baseline(rows, args.baseline, args.tolerance)
    except HarnessError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
