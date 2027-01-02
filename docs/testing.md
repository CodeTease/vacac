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

The script checks and runs every top-level `examples/*.vca` (including the standard-library tour [`stdlib.vca`](../examples/stdlib.vca)) and nested `main.vca` entry point (module implementation files are not independent programs), using `--check` and `--run`. It supplies `42` to `read_number.vca` and accepts `VACAC=/path/to/vacac`. In the legacy `VACAC_GC=off` matrix, `weak_reference.vca` is excluded because weak references require precise GC; the default precise matrix still checks and runs it. The full CLI tools under `examples/demos/` are excluded from this generic runner.

## Building and testing tool demos

[`examples/demos/`](../examples/demos/) contains complete tools that link native C shims and have their own command-line test suites. Build and test them with:

```sh
cargo build --release
scripts/test-demos.sh
```

The script checks each `main.vca`, builds the native shims with `${CC:-cc}` and links each tool in a temporary directory, then runs the JSON self-test and the `cut` and `wc` test runners. It accepts `VACAC=/path/to/vacac` and supports `VACAC_GC=precise` (the default) or `VACAC_GC=off`.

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

## Vaca threads

The `threads::` integration tests cover named and capturing closures, managed
and unit results, repeated/concurrent joins, dropped-handle shutdown, real
parallel entry through a native barrier, shared vector and mutex invariants,
independent async executors, future-owner rejection, and non-allocating loop
safepoints. `tests/compiler/gc/multi_mutator_probe.c` exercises two native
mutators directly, and `tests/compiler/gc/threads.vca` adds multi-worker managed
allocation churn at `-O0` and `-O3`. The precise stress matrix and the
Valgrind/ASan fixture runner include that threaded workload. The ordinary test
helpers use process-group timeouts so a scheduler or stop-the-world deadlock
fails rather than hanging CI.

## Precise GC test matrix

The precise tracing collector is covered by its dedicated integration tests, and the rest of the suite can run against it as well. The test helpers recognize these environment variables:

| Variable | Scope | Effect |
| --- | --- | --- |
| `VACAC_TEST_GC=precise\|off` | `cargo test`, `tests/fuzz/run.py` | Add the matching GC flag to compiler invocations that do not already select a GC mode. The flag is inserted before a `--` program-argument separator. The default is precise; set `off` to run the legacy allocation matrix. |
| `VACAC_GC=precise\|off` | `scripts/test-examples.sh`, `scripts/test-demos.sh` | Add the matching GC flag to every `--check` and `--run` invocation. The default is precise; set `off` to run the examples or demos in legacy mode. |
| `VACA_GC_STRESS=1` | Compiled programs | Collect a complete major before every allocation and growth. CI sets it for the whole test process, so spawned programs inherit it. |
| `VACA_GC_STRESS_MINOR=1` | Compiled programs | Run a minor before every allocation while the nursery is enabled. |
| `VACA_GC_STRESS_SLICE=1` | Compiled programs | Run one bounded incremental slice before every allocation while a major is active. |
| `VACA_GC_GENERATIONAL=0/1` | Compiled programs | Select the nursery (default on) or the legacy single-generation allocation path. |
| `VACA_GC_INCREMENTAL=0/1` | Compiled programs | Select sliced major cycles (default on) or stop-the-world majors. Use a small `VACA_GC_NURSERY`, `VACA_GC_THRESHOLD`, and `VACA_GC_SLICE_OBJECTS` for stress runs. |
| `VACA_GC_VERIFY=1` | Compiled programs | Verify that no old object points at an unmarked young object before a minor sweep. |

The CI `precise-gc` job runs the full suite, examples, and adversarial corpus with the precise collector. A separate sanitizer matrix compiles every `tests/compiler/gc/*.vca` fixture at `-O0` and `-O3`, runs it under Valgrind memcheck, then relinks the same object with `cc -fsanitize=address,undefined` plus the bundled runtime and runs it again. Native helpers are built in both plain and sanitizer-instrumented forms. The suite includes the mixed workload, which covers strings, vectors, closures, enums, aggregates, cycles, and C FFI, and the long-input helper fixture, which reads a 20,000-byte line and a 50,000-byte file so that `read_line`, `read_to_string`, `slice`, and `to_string` all grow managed buffers.

Run the matrix locally with:

```sh
cargo build --release
scripts/test-gc-sanitizers.sh
```

The script needs Valgrind, Python 3, and the C compiler. Fixtures that exercise the generational, incremental, or native write-barrier paths run with their targeted stress settings rather than the generic `VACA_GC_STRESS=1` mode. The equivalent full-suite commands remain:

```sh
VACAC_TEST_GC=precise VACA_GC_STRESS=1 cargo test --locked
VACAC_GC=precise VACA_GC_STRESS=1 scripts/test-examples.sh
VACA_GC_STRESS=1 VACAC_TEST_GC=precise python3 tests/fuzz/run.py target/release/vacac
```

The dedicated GC tests also run the generational fixtures with
`VACA_GC_VERIFY=1` and `VACA_GC_STRESS_MINOR=1`, and the incremental fixtures
with `VACA_GC_STRESS_SLICE=1`, at `-O0` and `-O3`.

Both variables default to `precise`, which is also the compiler default; `off` selects the legacy allocation mode. A case that already passes `--gc` keeps its own selection. If a corpus case is incompatible with precise-GC compilation, fix or report it rather than dropping precise-GC coverage for that case.

## GC benchmark harness

[`bench/run.py`](../bench/run.py) measures the precise collector at `-O0` and `-O3`, checks every workload's checksum and heap accounting, and records wall time, allocation throughput, managed live/peak heap, peak RSS, and pause percentiles. It needs only Python 3 and GNU `time`, not Hyperfine or Valgrind:

```sh
cargo build --release
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench
python3 bench/run.py target/release/vacac /tmp/vaca-gc-bench --quick --opt O0 --opt O3
```

By default the harness uses `--collector default`, leaving `VACA_GC_*` unset so it measures the compiler's product collector settings; `--collector legacy`, `generational`, and `incremental` select explicit modes. A run can be saved with `--save-baseline` and compared later with `--baseline`; see [`bench/README.md`](../bench/README.md) for the workloads, metric definitions, and regression tolerances. The precise-GC CI job runs the quick matrix as a smoke test.

## CodSpeed benchmarks

[CodSpeed](https://codspeed.io) tracks compile time and the run time of the GC workloads on every pull request, on a dedicated bare-metal runner. The benchmarks are defined in [`codspeed.yml`](../codspeed.yml); see [`bench/codspeed/README.md`](../bench/codspeed/README.md). To run them locally with the CodSpeed CLI:

```sh
bench/codspeed/prepare.sh
codspeed run -m walltime
```

Parser recovery reports multiple diagnostics when possible; their order reflects recovery and is not guaranteed to match source order. See [Diagnostics](diagnostics.md#parser-recovery).
