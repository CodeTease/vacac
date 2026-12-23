# Precise GC benchmarks

`run.py` measures the precise collector's runtime behavior and checks it against
the same checksums as the correctness fixtures. It is a self-contained Python 3
harness: no Hyperfine or Valgrind installation is required. GNU `time` supplies
peak RSS and is available in the Linux CI image (install the `time` package on
minimal systems).

## Running

Build the release compiler first, then choose a new output directory:

```sh
cargo build --release
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench
```

The default matrix measures every case at `-O0` and `-O3` with
`--gc=precise --collector default`, which leaves `VACA_GC_*` unset so the
workload runs with the compiler's product collector defaults (currently the
generational nursery and incremental major cycles). Use `--opt` or `--case` to
narrow it, and `--quick` for a single warmup plus three measured runs:

```sh
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench --quick --opt O0 --opt O3
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench --case churn --case mixed
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench-legacy --collector legacy
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench-gen --collector generational
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench-inc --collector incremental
```

`--collector default` follows the compiler defaults; `legacy` explicitly selects
the historical full-major collector; `generational` enables the nursery with
stop-the-world majors; and `incremental` enables both the nursery and sliced
major cycles. Results record the collector in their `mode` key (`precise` for
`legacy`, `precise-default` for the default, and `precise-<collector>` for the
explicit generational and incremental modes), so save and compare baselines from
the same mode.

Each case is compiled and run once with `VACA_GC_STATS=1` and
`VACA_GC_TRACE=1` to validate bookkeeping and to read the pause distribution.
Timed runs do not enable tracing, so the measurements do not include the cost
of writing one line per collection. `results.json` records the raw measurements
and environment metadata; per-case executables and object files remain in the
output directory.

## Workloads

| Case | Allocation pattern |
| --- | --- |
| `churn` | Two million iterations each allocate a small vector and append twice. |
| `aggregates` | One million rounds build, copy, and combine structs containing fixed arrays and vectors. |
| `graph` | Four hundred linked lists of 4,096 nodes, half with a back edge, plus a retained survivor. |
| `compute` | A one-million-element vector grows to 8 MiB and is scanned 128 times. |
| `mixed` | 120,000 rounds allocate strings, arrays, closures, and enum payloads, then retain a slice in a global. |
| `vectors` | 50,000 rounds build 24- and 32-byte element vectors plus managed cell vectors. |

The first four cases and their expected checksums match the earlier
`research/mm-bench` workloads. `mixed` exercises strings, closures, enum
payloads, and a mutable global. `vectors` keeps inline-growth and managed-push
behavior visible in the runtime benchmarks.

## Metrics

- **Wall time**: mean, median, standard deviation, minimum, and maximum of the
  measured runs, in milliseconds.
- **Allocation throughput**: `allocations / mean wall seconds`, using the
  process-lifetime allocation counter.
- **Live heap**: `managed_peak_bytes`, the largest post-collection
  `live_bytes_after`, and the live object count immediately before the final
  drain.
- **Peak RSS**: maximum resident set size across the measured runs, in KiB.
- **Pause distribution**: total collector work plus p50, p90, p95, p99, and
  maximum uninterrupted slice pause from every traced collection, plus the
  collection-reason and kind histograms. For the incremental collector the
  distribution uses each collection's `max_slice_ms`, not its total work.
- **Generation and slice counters**: minor and major collection counts, promoted
  objects, remembered-slot table size, young/old live bytes, incremental slice
  count, and the maximum traced slice pause.

Every run must produce the expected stdout and exit status. The harness also
requires the exit summary to satisfy
`reclaimed == allocations`,
`pre_exit_reclaimed + objects_at_exit == allocations`, and
`collections == traced collections`; it rejects a managed peak below any traced
live size.

## Baseline comparisons

Save the flattened metrics from a run:

```sh
python3 bench/run.py target/release/vacac /tmp/gc-baseline-run --save-baseline /tmp/gc-baseline.json
```

Compare a later run on the same machine and compiler:

```sh
python3 bench/run.py target/release/vacac /tmp/gc-current-run --baseline /tmp/gc-baseline.json
```

Wall time, peak RSS, allocation throughput, total pause, and p95/p99 pause may
grow or shrink by `--tolerance` (25% by default); the single-run maximum pause
is still reported but is not a gate. Managed peak/live heap may move by half
that, and allocation, collection, and live-object counts must match exactly. A
regression prints the old and new values and exits with status 1. Baselines
depend on the compiler revision, CPU, kernel, allocator, and build flags, so
generate one per measurement environment rather than checking a shared absolute
baseline into the repository.

## CI

The precise-GC CI job runs a `--quick` matrix at `-O0` and `-O3` to keep the
harness and fixtures working. It intentionally does not enforce a committed
performance baseline, because shared runners are not stable enough for
cross-machine timing gates.
