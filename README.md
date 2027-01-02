# Vaca compiler 🐄

**PUBLIC DEVELOPMENT**

[![CodSpeed](https://img.shields.io/endpoint?url=https://codspeed.io/badge.json)](https://app.codspeed.io/CodeTease/vacac?utm_source=badge)

`vacac` is a handwritten, statically compiled compiler for Vaca 🐮. It parses and checks source in Rust, generates native LLVM object code with Inkwell, then invokes `cc` to link an ELF executable.

> This compiler currently supports Linux only. For Windows/macOS, please use Docker or WSL2.

A **CodeTease** project.

## Requirements

- Rust and Cargo
- LLVM 23
- A C compiler/linker available as `cc`; the compiler build uses it to
  precompile the bundled runtime objects, and generated programs are linked
  through it

## Quick start

Build with:

```sh
cargo build --release
```

Compile a Vaca source file (the object file is retained next to the executable):

```sh
target/release/vacac examples/factorial.vca -o factorial
./factorial
```

For a quick compile-and-run without leaving build artifacts:

```sh
target/release/vacac examples/factorial.vca --run
```

Run the lexer, parser, and semantic checker without producing build artifacts:

```sh
target/release/vacac examples/factorial.vca --check
```

Write the verified LLVM IR module to a text file without linking an executable:

```sh
target/release/vacac examples/factorial.vca --emit-llvm factorial.ll
```

Select emitted-code optimization with `-O0`, `-O1`, `-O2`, or `-O3`:

```sh
target/release/vacac examples/factorial.vca -O2 -o factorial
```

`--run` defaults to `-O1` when no level is given; pass `-O0 --run` when compile-and-run startup time matters more.

The precise non-moving mark/sweep garbage collector is enabled by default. Use `--gc=off` for the legacy leak-until-exit allocation mode:

```sh
target/release/vacac examples/factorial.vca -O3 -o factorial
target/release/vacac examples/factorial.vca --gc=off -O3 -o factorial-legacy
```

The precise collector uses a non-moving generational nursery and sliced major cycles while preserving pins and raw-pointer addresses; `VACA_GC_GENERATIONAL=0` and `VACA_GC_INCREMENTAL=0` select the legacy full-major fallback. See [Precise garbage collection](docs/usage.md#precise-garbage-collection) for thresholds, generation and slice controls, stress testing, `std::gc` statistics, and native pinning.

`std::thread` runs Vaca closures on registered OS threads with managed join results, guarded shared-value operations, and stop-the-world multi-mutator collection. `std::sync::with_lock` protects compound updates, and each Vaca thread has an independent cooperative async executor. See [Vaca threads and synchronization](docs/language/threads.md).

## Documentation

Start at the [documentation index](docs/README.md).

- [Using the compiler](docs/usage.md) — build, CLI modes, linker inputs, and output-path safety.
- [Diagnostics](docs/diagnostics.md) — parser recovery and human-readable/JSON error formats.
- [Examples](docs/examples.md) — complete programs to check, compile, and run.
- [Testing](docs/testing.md) — Rust tests, the example runner, and the adversarial corpus.
- [Standard library](docs/stdlib.md) — prelude `Option`/`Result`, `std::*` modules, strings, vectors, math, I/O, files, environment, time, random, debug helpers, traits, maps, sets, and deques.
- [C FFI](docs/c-ffi.md) — scalar, string, and raw-pointer `extern "C"` declarations and native linking.
- [Language reference](docs/language/syntax.md) — Vaca types, values, and statements, with links to the rest of the language guide.
- [Vaca threads and synchronization](docs/language/threads.md) — OS threads, managed joins, shared-state rules, mutexes, and per-thread async executors.

## Examples

The [`examples/`](examples/) directory contains complete programs that can be checked or compiled with `vacac`:

```sh
target/release/vacac examples/enum_match.vca --check
target/release/vacac examples/enum_match.vca -o enum_match
./enum_match
```

See [Examples](docs/examples.md) for the full list, including traits, modules, arrays, structs, closures, C FFI, and the full tool demos under `examples/demos/`.

## Testing

Run the Rust unit and integration tests with:

```sh
cargo test
```

See [Testing](docs/testing.md) for the example runner, the deterministic adversarial corpus, and the precise-GC [benchmark harness](bench/README.md).
