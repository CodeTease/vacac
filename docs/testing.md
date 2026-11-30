# Testing

Run the Rust unit and integration tests with:

```sh
cargo test
```

## Checking and running examples

To check and run every example program, first build the release compiler and then run:

```sh
cargo build --release
scripts/test-examples.sh
```

The script checks and runs every top-level `examples/*.vca` (including the standard-library tour [`stdlib.vca`](../examples/stdlib.vca)) and nested `main.vca` entry point (module implementation files are not independent programs), using `--check` and `--run`. It supplies `42` to `read_number.vca` and accepts `VACAC=/path/to/vacac`.

## Adversarial corpus

The deterministic adversarial corpus in [`tests/fuzz/`](../tests/fuzz/) targets reference/lifetime diagnostics, generic specialization limits, generic trait inference and proof-depth limits, malformed-source recovery and JSON diagnostics, deep module loading, module import resolution, checked integer overflow, IEEE floating-point values, returned and stateful closure captures, scalar/string/pointer C FFI, and LLVM emission. Run it against the release compiler with:

```sh
python3 tests/fuzz/run.py target/release/vacac
```

Pass an optimization level as an optional argument to run emitting cases at that level; checking and diagnostic cases remain unoptimized. CI runs the corpus both with the default settings and with `-O3`:

```sh
python3 tests/fuzz/run.py target/release/vacac -O3
```

Expected compile errors and runtime traps are part of the corpus; its runner checks their diagnostics and exit statuses and fails on unexpected results. See [`tests/fuzz/README.md`](../tests/fuzz/README.md) for coverage details and language limitations.

## Precise GC test matrix

The precise tracing collector is covered by its dedicated integration tests, and the rest of the suite can run against it as well. The test helpers recognize these environment variables:

| Variable | Scope | Effect |
| --- | --- | --- |
| `VACAC_TEST_GC=precise` | `cargo test`, `tests/fuzz/run.py` | Add `--gc=precise` to compiler invocations that do not already select a GC mode. The flag is inserted before a `--` program-argument separator. |
| `VACAC_GC=precise` | `scripts/test-examples.sh` | Add `--gc=precise` to every `--check` and `--run` invocation. |
| `VACA_GC_STRESS=1` | Compiled programs | Collect a complete major before every allocation and growth. CI sets it for the whole test process, so spawned programs inherit it. |
| `VACA_GC_STRESS_MINOR=1` | Compiled programs | Run a minor before every allocation while the nursery is enabled. |
| `VACA_GC_STRESS_SLICE=1` | Compiled programs | Run one bounded incremental slice before every allocation while a major is active. |
| `VACA_GC_GENERATIONAL=0/1` | Compiled programs | Select the nursery (default on) or the legacy single-generation allocation path. |
| `VACA_GC_INCREMENTAL=0/1` | Compiled programs | Select sliced major cycles (default on) or stop-the-world majors. Use a small `VACA_GC_NURSERY`, `VACA_GC_THRESHOLD`, and `VACA_GC_SLICE_OBJECTS` for stress runs. |
| `VACA_GC_VERIFY=1` | Compiled programs | Verify that no old object points at an unmarked young object before a minor sweep. |

The CI `precise-gc` job runs the full suite, examples, and adversarial corpus with the precise collector. It also runs the vector-growth and long-input runtime-helper fixtures under Valgrind with `VACA_GC_STRESS=1`, and repeats the GC integration fixtures with the generational and incremental stress modes. The helper fixture reads a 20,000-byte line and a 50,000-byte file so that `read_line`, `read_to_string`, `slice`, and `to_string` all grow managed buffers, then verifies that the grown buffers are reclaimed under both full-major and tiny-slice incremental cycles. The equivalent local commands are:

```sh
VACAC_TEST_GC=precise VACA_GC_STRESS=1 cargo test --locked
VACAC_GC=precise VACA_GC_STRESS=1 scripts/test-examples.sh
VACA_GC_STRESS=1 VACAC_TEST_GC=precise python3 tests/fuzz/run.py target/release/vacac
target/release/vacac tests/compiler/gc/growth.vca --gc=precise -O1 -o /tmp/vacac-gc-growth
VACA_GC_STRESS=1 valgrind --quiet --error-exitcode=99 --leak-check=full /tmp/vacac-gc-growth
python3 -c "from pathlib import Path; Path('/tmp/vacac-gc-helpers.txt').write_bytes(b'x' * 50000); Path('/tmp/vacac-gc-helpers.stdin').write_bytes(b'line:' + b'a' * 19990 + b'end!!\r\n')"
target/release/vacac tests/compiler/gc/helpers.vca --gc=precise -O1 -o /tmp/vacac-gc-helpers
VACA_GC_STRESS=1 valgrind --quiet --error-exitcode=99 --leak-check=full /tmp/vacac-gc-helpers /tmp/vacac-gc-helpers.txt < /tmp/vacac-gc-helpers.stdin
VACA_GC_GENERATIONAL=1 VACA_GC_INCREMENTAL=1 VACA_GC_NURSERY=256 VACA_GC_THRESHOLD=256 VACA_GC_GROWTH=0 VACA_GC_SLICE_OBJECTS=1 valgrind --quiet --error-exitcode=99 --leak-check=full /tmp/vacac-gc-helpers /tmp/vacac-gc-helpers.txt < /tmp/vacac-gc-helpers.stdin
```

The dedicated GC tests also run the generational fixtures with
`VACA_GC_VERIFY=1` and `VACA_GC_STRESS_MINOR=1`, and the incremental fixtures
with `VACA_GC_STRESS_SLICE=1`, at `-O0` and `-O3`.

`VACAC_GC` also accepts `off` (the default), and a case that already passes `--gc` keeps its own selection. If a corpus case is incompatible with precise-GC compilation, fix or report it rather than dropping precise-GC coverage for that case.

## GC benchmark harness

[`bench/run.py`](../bench/run.py) measures the precise collector at `-O0` and `-O3`, checks every workload's checksum and heap accounting, and records wall time, allocation throughput, managed live/peak heap, peak RSS, and pause percentiles. It needs only Python 3 and GNU `time`, not Hyperfine or Valgrind:

```sh
cargo build --release
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench --quick --opt O0 --opt O3
```

A run can be saved with `--save-baseline` and compared later with `--baseline`; see [`bench/README.md`](../bench/README.md) for the workloads, metric definitions, and regression tolerances. The precise-GC CI job runs the quick matrix as a smoke test.

Parser recovery reports multiple diagnostics when possible; their order reflects recovery and is not guaranteed to match source order. See [Diagnostics](diagnostics.md#parser-recovery).
