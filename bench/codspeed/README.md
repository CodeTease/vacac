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
| `compile-O0/mixed` | Full `-O0` build of `bench/cases/mixed.vca`: a small program, so mostly fixed costs (std library, runtime, object emission, linking). |
| `compile-O0/medium` | Full `-O0` build of a generated 3,400-line program. |
| `compile-O3/small` | Full `-O3` build of a generated 700-line program. |
| `run/<case>` | Running each `bench/cases` workload, built at `-O3` with the default collector: generated code plus the GC runtime. |

The generated programs come from `gen_large.py`, which repeats one block of
structs, enums, trait impls, generics, closures, matches, loops, vectors, and
strings. The sizes are set in `prepare.sh` (200, 50, and 10 blocks). `-O3`
build time grows much faster than linearly with this input, so the `-O3`
benchmark uses the smallest one.

`bench/run.py` stays the tool for detailed GC metrics (pauses, live heap, RSS)
and for local baseline comparisons; the CodSpeed benchmarks track wall time.
