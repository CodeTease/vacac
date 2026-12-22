# CodSpeed benchmarks

[CodSpeed](https://codspeed.io) runs the benchmarks in
[`codspeed.yml`](../../codspeed.yml) on every pull request and on every push to
`main`, and reports any regression on the pull request. The
`.github/workflows/codspeed.yml` job runs them with the walltime instrument on a
CodSpeed macro runner, a dedicated bare-metal machine, so timings are stable
enough to compare between commits.

## Running

```sh
bench/codspeed/prepare.sh
codspeed run -m walltime
```

`prepare.sh` builds the release compiler with symbols kept, generates the
compile inputs, and compiles the `bench/cases` workloads at `-O3` into
`target/codspeed/`, checking each workload's checksum against
`bench/expected.json`. It needs the same tools as a normal build (LLVM 23, `cc`,
Python 3). Running the benchmarks needs the
[CodSpeed CLI](https://codspeed.io/docs/cli); walltime results from a shared or
busy machine are noisy.

## Benchmarks

| Benchmark | What it measures |
| --- | --- |
| `check/large` | `vacac --check` on a generated 13,600-line program: front end, LLVM IR generation, and module verification. |
| `check-frontend/large` | `vacac --check-frontend` on the same program: lexing, parsing, modules, generics, traits, and sema only, separating front-end time from LLVM IR generation and verification. |
| `compile-O0/mixed` | Full `-O0` build of `bench/cases/mixed.vca`: a small program, so mostly fixed costs (std library, runtime, object emission, linking). |
| `compile-O0/medium` | Full `-O0` build of a generated 3,400-line program. |
| `compile-O3/small` | Full `-O3` build of a generated 700-line program. |
| `compile-O3/medium` | Full `-O3` build of a generated 3,400-line program. |
| `run/<case>` | Running each `bench/cases` workload, built at `-O3` with the default collector: generated code plus the GC runtime. |

The generated programs come from `gen_large.py`, which repeats one block of
structs, enums, trait impls, generics, closures, matches, loops, vectors, and
strings. The sizes are set in `prepare.sh` (200, 50, and 10 blocks). After
per-pass LLVM verification was removed, `-O3` build time scales roughly linearly
with this input (about 0.8 s for 700 lines and 3.7 s for 3,400 lines locally), so
both `compile-O3/small` and `compile-O3/medium` are tracked.

The `compile-O0` benchmarks pass `-O0` explicitly. CodSpeed history before that
flag was added measured the historical default mode (no IR pipeline with LLVM's
default machine-code optimization level), so a step at that point reflects the
benchmark configuration change rather than a compiler regression.

`bench/run.py` stays the tool for detailed GC metrics (pauses, live heap, RSS)
and for local baseline comparisons; the CodSpeed benchmarks track wall time.
