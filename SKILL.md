---
name: vaca
description: Write, edit, review, or debug Vaca (.vca) programs for the vacac compiler. Use for Vaca syntax, types, traits, generics, closures, references, modules, the standard library, C FFI, and compiler CLI usage.
---

# Skill: vaca

Vaca is a statically typed, compiled language with Rust-like syntax but its own
rules. This skill consolidates the language reference, standard library, and
compiler usage from the vacac repository docs.

**GitBook**: <https://codetease.gitbook.io/vaca> (canonical online docs)

**Repo docs**: `docs/` in the vacac workspace (source of truth for this skill)

---

## Quick workflow

Use `vacac` on PATH, or build from the vacac repo with `cargo build --release`.

```sh
vacac program.vca --check      # parse, typecheck, verify LLVM IR
vacac program.vca --run        # compile to temp dir and run
vacac program.vca -o program   # build executable
vacac program.vca -O2 -o program
```

Default GC is precise mark/sweep; `--gc=off` selects leak-until-exit.

Before finishing, verify with `--check` and, when behavior matters, `--run`.

---

## Compiler usage


`vacac` compiles a Vaca source file to a native ELF executable. Options may appear before or after the source path, and `--` ends option parsing.

## Requirements

- Rust and Cargo
- LLVM 23
- A C linker available as `cc`

## Building

Build with:

```sh
cargo build --release
```

The release compiler is written to `target/release/vacac`.

## Compiling a program

Compile a Vaca source file:

```sh
target/release/vacac examples/factorial.vca -o factorial
./factorial
```

The object file is retained next to the executable. If `-o` is omitted, the executable is `a.out`; the object file is derived from the executable path unless `--emit-obj` is given (`-o bar` writes `bar.o`). Use `--emit-obj path.o` to choose the object-file path explicitly.

## Compiling and running

For a quick compile-and-run without leaving build artifacts:

```sh
target/release/vacac examples/factorial.vca --run
```

`--run` builds in a temporary directory and runs the result. Linker inputs are supported in this mode. Program arguments follow a `--` separator and are forwarded unchanged:

```sh
target/release/vacac app.vca --run -- alpha "two words"
```

`std::env::args()` returns the running program's argument vector: its own program name (`argv[0]`) followed by the forwarded arguments after `--`. Compiler flags and the source path are not included. It returns `Err(ArgsError { index })` if any argument is not valid UTF-8, where `index` identifies the first such argument. Program arguments are rejected outside `--run`.

## Checking a program

Run the lexer, parser, and semantic checker without producing build artifacts:

```sh
target/release/vacac examples/factorial.vca --check
```

Check mode also builds and verifies the LLVM module, but writes no object or executable.

## Precise garbage collection

The non-moving mark/sweep collector is enabled by default. Use `--gc=off` to
select the legacy leak-until-exit allocation mode. The mode works with
executable builds, `--run`, `--check`, and `--emit-llvm`; `--gc=precise` remains
available as an explicit selection. There is no `--gc=auto` mode.

Precise builds skip the final heap drain by default and let the operating
system reclaim managed memory at process exit. Add `--gc-finalize` to an
executable build, a `--run` invocation, or `--emit-llvm` to request full cleanup
instead. The flag is rejected with `--gc=off` and `--check`. GC diagnostics
force the same complete cleanup regardless of this setting.

The precise collector also contains a generational nursery and an incremental
major cycle. It allocates small, cheap-to-scan objects young and promotes
survivors in place on a minor collection. Major marking and sweeping are split
across bounded allocation safepoints. Both are enabled by default in precise
mode; set both `VACA_GC_GENERATIONAL=0` and `VACA_GC_INCREMENTAL=0` to use the
legacy full-major path as a fallback. Setting only one to `0` disables that
optimization while the other remains active. The same non-moving heap, pin,
raw-pointer, and C FFI contracts apply in every combination.

```sh
target/release/vacac app.vca -O3 -o app
VACA_GC_STATS=1 ./app
target/release/vacac app.vca --gc=off -O3 -o app-legacy
```

The collector traces reachable vectors and their initialized elements, owned
strings, closure environments, and managed values inside structs, tuples, fixed
arrays, and the active payload of an enum. It reclaims unreachable cycles.
Allocations and buffer growth can trigger collection. By default, managed heap
memory is left for the operating system to reclaim when the program exits,
including returns from `main`, `std::process::exit`, compiler-generated traps,
and allocator failures. Pass `--gc-finalize` when building the program to drain
the heap on exit instead. GC diagnostics also force a complete drain so their
exit summaries and verification inspect the emptied heap; when a drain runs it
happens before libc runs C `atexit` handlers. The exit summary's
`objects_at_exit` counts the live set immediately before that drain. A pin
prevents collection only while Vaca is running, not final teardown.
Standard-library byte buffers, such as those used by `read_line`,
`read_to_string`, and `slice`, keep their old allocation rooted while growing,
so long lines and files remain valid across forced collections.

Small managed objects are rounded up to 16-byte-aligned size classes and carved
from 32 KiB slabs; released slots return to per-class free lists and are reused
before a new slab is requested. Larger allocations use `malloc`/`free`
directly. Free slots stay reserved until process exit, so peak RSS can exceed
the live managed-byte counters after a workload peaks. The `live_bytes` counters
and the hard heap limit count size-class-rounded object footprints, including
the object header, not free slots waiting in a slab.

Only compiler-managed allocations are traced. Stack storage, string literals,
native `malloc` memory, and arbitrary raw pointers are not scanned. A typed
string or raw pointer into a managed allocation keeps the containing allocation
alive; that lookup covers both base and interior addresses. Pin an address with
`vaca_gc_pin` before native code retains it past the call, and unpin it when the
native reference is no longer needed. Small vectors whose elements are at most
32 bytes store their first elements inline in the vector header. Growth or
truncation under an active inline pin retains and traces the detached inline
generation until the last such pin is released, but a saved element pointer
still does not follow the vector into its new heap buffer and must be
reacquired after growth.

### Current scanner limits

Managed aggregates and closure environments have typed scanners. A struct,
tuple, fixed array, active enum payload, vector element, or closure capture is
scanned according to its declared type, so a managed string, vector, closure,
aggregate, or raw pointer stored there remains reachable.

Shared and mutable references stored in aggregates are scanned with
`vaca_gc_mark_address`. That marks the containing managed allocation for a base
or interior pointer, and ignores stack addresses, literals, and static global
storage. A reference-bearing aggregate can therefore keep a managed target
alive without a separate root. Mutable-reference aggregates remain affine and
are rejected as vector elements, closure captures, and globals.

Weak references (`Weak<T>` for `Vec<T>` and `str`) are non-owning managed
handles. The collector traces the weak slot but not its target. When a target is
reclaimed, every weak slot that referred to it is cleared, so `weak_get` returns
its fallback and `weak_is_alive` becomes false. Weak references require precise
GC.

References in globals are limited to immutable static storage and are traced by
the same reference scanner; static addresses are ignored by the collector.

### Threading and root frames

Every Vaca OS thread is a registered mutator with its own generated root-frame
chain, native temporary-root stack, cooperative executor, and suspended
coroutine chains. Executors switch coroutine root chains at every context switch
and register suspended chains with the collector. Collections scan every
registered mutator's active and suspended roots, allocation-protection slots,
pins, native roots, globals, and weak slots.

The object lists, size-class free lists, indexes, pin and registered-root state,
write-barrier metadata, and collection statistics are process-global and
synchronized. Minor collections, complete majors, and every incremental
mark/sweep slice stop all Vaca mutators; threads resume between incremental
slices. Allocation paths, function entry, and source-loop back-edges provide
cooperative safepoints in thread-using programs. Runtime-managed join, mutex,
and scheduler waits mark their threads blocked so another mutator can collect.
Arbitrary extern-C calls remain running and may delay a collection until they
return, which preserves synchronous same-thread re-entry.

A C callback may reenter Vaca only synchronously on the same registered Vaca
thread that called it. Native worker threads used for `async_native` jobs execute
only native callbacks over copied data and cannot enter Vaca, allocate managed
objects, pin, register roots, or call collector APIs. Starting an independent
native thread to perform any of those actions is unsupported. Finish native
callbacks and release pins and roots before process shutdown.

Normal process shutdown drains every Vaca executor and running thread before
final collector cleanup. A fatal fault on a worker skips the shared final drain
when other mutators remain, because it cannot safely wait for main while main
may be joining that worker; the OS reclaims the heap after process exit.
See [Vaca threads and synchronization](language/threads.md) for the public API,
managed-data guarantees, and compound-invariant rules.

With `--gc=off`, allocations are retained until process exit. The
`std::gc::is_precise` query distinguishes the two modes, and `std::gc::collect`
is a no-op when precise collection is disabled.

Vaca code can inspect and drive the collector with `std::gc`:

```vaca
use std::gc;

fn main() -> i64 {
    let text = "temporary:" + "value";
    text = "";
    if gc::is_precise() {
        gc::collect();
        print_i64(gc::stats().object_count);
    }
    0
}
```

The program reads these settings at startup:

| Environment variable | Effect |
| --- | --- |
| `VACA_GC_THRESHOLD` | Positive decimal minimum allocation headroom in bytes. Defaults to 262,144. After each collection the next budget is at least this large, unless the hard heap limit is smaller. |
| `VACA_GC_GROWTH` | Non-negative decimal base percentage of the surviving managed heap added as allocation headroom. Defaults to 100. `0` removes growth-derived headroom; `VACA_GC_THRESHOLD` still provides a floor. |
| `VACA_GC_ADAPTIVE` | `0` or `1`, default `1`. When enabled, the effective growth percentage is multiplied by a factor that rises after collections reclaim at least a third of the heap and decays toward the configured value when they reclaim at most an eighth, up to four times the base percentage. This avoids collecting once per live-heap byte on churn-heavy workloads. Stress and hard-limit collections do not change the factor. Set `0` for fixed growth. |
| `VACA_GC_SOFT_HEAP` | Positive decimal early collection trigger in managed bytes. Defaults to off. When the next allocation would cross it, the collector runs with reason `soft`; the limit re-arms after a collection only if the surviving heap is below it. The hard limit still wins, and a soft limit larger than the hard cap is clamped to the cap. |
| `VACA_GC_MAX_HEAP` | Positive decimal hard cap on live managed bytes, including object headers, size-class rounding, and vector buffers. Defaults to unlimited. An allocation that still cannot fit after a collection terminates the process with a diagnostic. Free slots retained by size-class slabs and other allocator slack are not live bytes. |
| `VACA_GC_GENERATIONAL` | `0` or `1`, default `1`. Enables the non-moving nursery. Normal objects allocate young; scan-expensive objects at or above `VACA_GC_LARGE` allocate directly old. A minor traces the nursery and recorded old-to-young slots, then promotes every survivor in place. Set `0` for the legacy single-generation allocation path. |
| `VACA_GC_NURSERY` | Positive decimal nursery byte budget. Defaults to 1,048,576. A value of `1` collects a minor before every young allocation. Small-object churn also triggers a minor when the young, remembered, and dirty work reaches the bounded-work limit while the total minor work still fits that bound, so raising the byte budget does not turn it into repeated major collections. |
| `VACA_GC_LARGE` | Positive decimal threshold for allocating scan-expensive objects directly into the old generation. Defaults to 32,768. Raw byte buffers with no scanner may stay young because scanning them is constant time. |
| `VACA_GC_INCREMENTAL` | `0` or `1`, default `1`. Splits automatic major collections into bounded mark and sweep slices. Explicit `std::gc::collect()` still completes synchronously, and `VACA_GC_STRESS` still performs a complete major before each allocation. Set `0` to keep automatic majors stop-the-world. |
| `VACA_GC_SLICE_OBJECTS` | Positive decimal object/work budget for incremental mark or sweep object processing within one slice. Defaults to 256. The budget does not cover root scanning, and a whole pause can exceed one slice's budget. Vector buffers resume at an element boundary, so a large buffer does not force one huge slice. |
| `VACA_GC_SLICE_US` | Positive decimal wall-clock soft deadline for incremental mark or sweep object processing within one slice. Defaults to 250. The deadline does not bound root scanning or the entire pause, and the object budget remains the deterministic primary limit. |
| `VACA_GC_STATS` | When present, write collection, allocation, generation, and pause-time counters to stderr at exit. |
| `VACA_GC_TRACE` | When present, write one line per completed collection to stderr with its reason, kind, live bytes and objects before and after, reclaimed objects, next budget, effective growth percentage, generation counters, slices, and pause time. This is independent of the one-line `VACA_GC_STATS` exit summary. |
| `VACA_GC_TRACE_SLICES` | When present, write one `vaca_gc slice=` line per incremental slice. These lines use a separate prefix so collection-line accounting is unchanged. |
| `VACA_GC_STRESS` | When present, collect a complete major before every allocation and growth. Useful for exercising roots in small programs. |
| `VACA_GC_STRESS_MINOR` | When present, run a minor before every allocation while the generational nursery is enabled and no major cycle is active. |
| `VACA_GC_STRESS_SLICE` | When present, run one bounded incremental slice before every allocation while a major cycle is active. |
| `VACA_GC_VERIFY` | Debug-only. Before a minor sweep, scan every old object with a verification callback and fail if it points at an unmarked young object, reporting a likely missed write barrier. |

The numeric settings are parsed strictly at startup. Empty values, signs,
non-decimal characters, overflow, and zero where a positive byte count is
required are rejected with a diagnostic rather than ignored. The hard limit
wins when it is smaller than the threshold, soft limit, or growth-derived
budget. Enabling `VACA_GC_STATS`, `VACA_GC_TRACE`, `VACA_GC_TRACE_SLICES`,
`VACA_GC_VERIFY`, or any stress setting forces the complete exit drain even
when the program was built without `--gc-finalize`.

Allocator and metadata failures identify the failing operation with `site`,
the allocation size with `requested_bytes`, and the heap state at failure with
`live_bytes` and `objects`. A hard-limit failure adds `VACA_GC_MAX_HEAP`.
These diagnostics still take the normal exit path, so `--gc-finalize` or a GC
diagnostic setting drains the heap and the optional `VACA_GC_STATS` summary is
printed before the process exits with status 1.

The stats output reports `pause_ms`, the wall-clock time spent inside the
collector, and `max_pause_ms`, the longest uninterrupted collector slice. These
are wall-clock durations, not CPU time or mutator time. The summary and
`std::gc::stats` also expose `minor_collections`, `major_collections`,
`promoted_objects`, `remembered_slots`, `young_bytes`, `old_bytes`, and
`incremental_slices`; `std::gc::stats` additionally exposes
`address_index_builds` and `base_index_builds`. The generation fields stay at
their legacy values when the generational and incremental modes are disabled.
When a final drain runs, `vaca_gc_finish` clears `remembered_slots`,
`young_bytes`, and `old_bytes` before printing the exit summary, so those
summary fields may be zero even when objects existed before the drain. Call
`std::gc::stats()` before exit to read their current values.

With `VACA_GC_TRACE=1`, each completed collection writes a line such as:

```
vaca_gc collection=3 reason=budget live_bytes_before=52464 live_bytes_after=1280 objects_before=64 objects_after=2 reclaimed=62 budget_bytes=5120 growth_percent=400 pause_ms=0.041 kind=minor young_before=41024 old_before=11440 young_after=0 old_after=1280 promoted=60 remembered_slots=12 slices=0 max_slice_ms=0.041
```

The reason is `stress` when `VACA_GC_STRESS` forced the collection, `limit`
when the next allocation would exceed `VACA_GC_MAX_HEAP`, `soft` when it would
cross `VACA_GC_SOFT_HEAP`, `budget` when normal allocation headroom ran out,
and `explicit` for `std::gc::collect` or a native `vaca_gc_collect` call. The
`kind` field distinguishes `minor` from `major` cycles, and `slices` counts the
bounded incremental slices that completed the major. Only the final
`VACA_GC_STATS` summary is written at exit; enabling tracing alone leaves the
process quiet after the last collection.

The shipped [`runtime/vaca_gc.h`](../runtime/vaca_gc.h) header declares the
native `vaca_gc_pin`, `vaca_gc_unpin`, `vaca_gc_collect`, and `vaca_gc_stat`
entry points for C code that retains managed addresses after a call, plus
`vaca_gc_root_register` / `vaca_gc_root_unregister` and
`vaca_gc_mark_address` for a native scanner that roots a C-owned aggregate; see
[C FFI](c-ffi.md#precise-gc) for the rules.

`vacac` embeds object files built from the bundled C runtimes when the compiler
itself is built and links them into executables and `--run` builds. Builds that
use native standard-library helpers link the object built from
[`runtime/stdlib.c`](../runtime/stdlib.c) for directory, clock, random, path,
environment, and stderr/flush operations. Precise builds also link the object
built from [`runtime/gc.c`](../runtime/gc.c). Every executable also links the
cooperative-task runtime from `runtime/concurrency.c` and the Vaca
thread/synchronization runtime from `runtime/threads.c`. The C sources remain
available for manual relinking; include the runtime sources the retained object needs, for
example:

```sh
cc -std=c11 -O2 app.o runtime/gc.c runtime/stdlib.c runtime/concurrency.c runtime/threads.c -lm -pthread -o app
cc -std=c11 -O2 app.o runtime/gc.c runtime/concurrency.c runtime/threads.c -lm -pthread -o app          # no native stdlib helpers
cc -std=c11 -O2 app.o runtime/stdlib.c runtime/concurrency.c runtime/threads.c -lm -pthread -o app     # --gc=off
cc -std=c11 -O2 app.o runtime/concurrency.c runtime/threads.c -lm -pthread -o app                      # --gc=off, no helpers
```

Emitted LLVM IR declares the same runtime ABI and needs the same support when
linked. See [C FFI](c-ffi.md#precise-gc) for rules about managed addresses held
by native code.

CI runs the default precise mode through the full test suite, examples, and
adversarial corpus with `VACA_GC_STRESS=1`, and also runs the explicit
`--gc=off` legacy matrix.

## Resource lifetime and finalizers

Vaca has no finalizers, destructors, or automatic close hooks. The collector
tracks only compiler-managed allocations; native resources are not registered
with it and are not released when their last managed reference becomes
unreachable or when a collection runs.

The standard library does not expose long-lived file handles.
`std::fs::read_to_string`, `std::fs::write_string`, `std::fs::append_string`,
and `std::fs::read_dir` open and close their files or directories inside the
call, and report an open, read, write, or path failure through `IoError`. Any native resource obtained through C FFI must be released by an
explicit native call, such as a `close` or `destroy` function, before the
program exits. If a program exits without releasing such a resource, cleanup is
left to the operating system during process termination; that is process
termination behavior, not a language-level finalizer guarantee.

Prefer deterministic explicit cleanup so close failures remain observable and
resources are not held for the lifetime of a long-running process. See
[C FFI](c-ffi.md#precise-gc) for the corresponding native-memory rules.

## Emitting LLVM IR

Write the verified LLVM IR module to a text file without linking an executable:

```sh
target/release/vacac examples/factorial.vca --emit-llvm factorial.ll
```

## Optimization levels

Select an emitted-code optimization level with `-O0`, `-O1`, `-O2`, or `-O3`:

```sh
target/release/vacac examples/factorial.vca -O2 -o factorial
target/release/vacac examples/factorial.vca --run -O3
```

The level applies to executables, `--run`, and `--emit-llvm`. LLVM IR emission runs the selected module pass pipeline first, then writes the optimized module with the same target settings used for executable generation.

| Flag | LLVM IR pipeline | Target-machine optimization |
|---|---|---|
| Omitted | None | LLVM default |
| `-O0` | None | None |
| `-O1` | `default<O1>` | Less |
| `-O2` | `default<O2>` | Default |
| `-O3` | `default<O3>` | Aggressive |

With `--run`, omitting the flag selects `-O1`, because the program is about to be executed. An explicit `-O0` disables that optimization when compile-and-run startup time matters more than program speed. Other modes preserve the historical behavior when the flag is omitted: no IR optimization passes are run, while LLVM uses its default machine-code optimization level. `-O0` explicitly requests unoptimized machine code as well. The level may be specified only once and cannot be used with `--check`, which never initializes a target machine.

## Output modes and common options

`--check` and `--emit-llvm` are exclusive output modes and cannot be combined with `-o` or `--emit-obj`. `--run` is also exclusive with other output modes and output paths.

Use `--quiet` (or `-q`) to suppress success messages, and `--json` to emit errors as JSON for tools. JSON diagnostics may include related notes and suggested edits; see [Diagnostics](diagnostics.md) for the schema. `--help` lists all options and `--version` prints the compiler version.

## Linking native code

Vaca can call C functions using declarations such as `extern "C" fn labs(value: i64) -> i64;`. Scalar values, `str`, and typed raw pointers are supported. See [C FFI](c-ffi.md) for supported types and limitations.

For native object files or libraries, pass repeatable linker inputs while building or running:

```sh
vacac app.vca --link-object support.o --link-search ./lib --link-lib support -o app
vacac app.vca --run --link-lib m
```

`--link-object <path>`, `--link-search <directory>`, and `--link-lib <name>` are available for executable and `--run` modes only; they are not used by `--check` or `--emit-llvm`.

User-defined Vaca functions and the entry point stay externally visible by symbol so native code can re-enter them. Standard-library functions, generic and trait specializations of them, and compiler-generated helpers use internal linkage and are not part of the native ABI.

## Output path safety

Every output path is compared against the compilation inputs before anything is written. A run is refused when the executable, the object file, or the `--emit-llvm` path would overwrite the root source, any module source, or a `--link-object` input, and when the executable and object paths resolve to the same file. This keeps `vacac main.vca -o main.vca` and `vacac main.vca --link-object helper.o -o helper` from destroying the inputs (`helper.o` is the derived object path there).

---

## Language reference

### Vaca syntax

In addition to the by-value types described below, the compiler supports `&T`, `&mut T`, `*const T`, and `*mut T` as documented in [References and raw pointers](references-and-pointers.md).

## Program structure

A program is a collection of top-level declarations. Non-`unit` functions return via `return expr;` or a final expression, and all paths must produce a value.

```vaca
fn factorial(n: i64) -> i64 {
    if n <= 1 {
        return 1;
    } else {
        return n * factorial(n - 1);
    }
}

fn report(value: i64) -> unit {
    print("result = ");
    print_i64(value);
}

fn main() -> i64 {
    let result: i64 = factorial(10);
    report(result);
    0
}
```

## Value types

Value types are `i64`, `f32`, `f64`, `bool`, `str`, named enums, named structs, recursively nested fixed-size arrays `[element_type; length]`, and heap-backed vectors `Vec<element_type>`; functions may also return `unit`. Traits are top-level declarations and are not value types; generic parameters may use inline trait bounds.

Bindings, function parameters and results, unary negation, `+`, `-`, `*`, `/`, `%`, comparisons, and aggregate elements/payloads are supported for both floating-point types. Floating-point values use IEEE 754 behavior, including infinities, NaN, and unordered comparisons. Integers, `f32`, and `f64` are never converted implicitly.

## Floating-point literals

Floating-point literals use decimal notation with at least one digit before the decimal point; a fractional part and/or exponent are optional (for example, `3.125`, `2e-3`, `1.0e+4`). Unsuffixed floating-point literals have type `f64`; append `f32` to a numeric literal (for example, `3.125f32`, `2e-3f32`) to create a rounded `f32` literal.

Float `match` patterns use IEEE equality, treat signed zeros as equal for duplicate detection, and require a wildcard arm. Non-finite or out-of-range literal spellings are rejected; infinities and NaN can still result from arithmetic.

`print_f32(value)` prints a scalar `f32` followed by a newline using 9 significant digits; `print_f64(value)` writes the value followed by a newline using 17 significant digits.

## Integer literals and overflow

Integer literals must fit in `i64`; the magnitude `9223372036854775808` is accepted only as the operand of unary minus, allowing `-9223372036854775808` to spell `i64::MIN`. Signed `i64` addition, subtraction, multiplication, and negation trap on overflow and terminate with status 1; the direct minimum-literal spelling remains valid.

## Prelude types

`Option<T>` and `Result<T, E>` are available in every file with their `Some`,
`None`, `Ok`, and `Err` constructors. They are ordinary generic enums, support
matching and equality like user enums, and can be shadowed. Postfix `?` supports
both as described in [Recoverable errors](recoverable-errors.md).

## Unit

`unit` is a zero-sized value spelled `()` or `unit` as a type (`()` also works as a type). Unit-returning functions can finish without a value or use `return;`, and their results may be used as expression statements, bound to locals, or returned. Unit values are valid generic arguments and enum payloads, so `Result<unit, E>` with postfix `?` supports fallible side-effect-only operations. Unit parameters, unit struct fields, unit tuple or array elements, unit vector elements, and unit globals are not supported.

## Bindings and assignment

A `let` type annotation is optional and inferred from its initializer. `let` bindings are mutable; `const` creates an immutable binding. Assignment uses `name = expression;`, array and vector elements may be assigned with `array[index] = expression;`, and fields of mutable local structs may be updated with `name.field = expression;`. Immutable bindings cannot be reassigned or mutated through an array element or struct field.

## Control flow

`if`/`else`, `while`, and `for` loops are statements. An `if` with an `else` can also produce a value, and `loop { ... }` can produce a value carried by `break expression;`. See [Conditionals, matching, and loops](control-flow.md).

## Strings

Strings are immutable and compare by content. Their operations and printing are documented in [Strings](strings.md).

## Entry point

The required Vaca entry point, process exit status, and input behavior are documented in [Runtime and entry point](runtime.md).

### Runtime and entry point

## Entry point

The required Vaca entry point is `fn main() -> i64`. The entry point must be defined in the root source file; modules cannot define `main`.

## Process exit status

The compiler emits a small C-ABI `main` wrapper that returns the low 8 bits of the Vaca result as the process exit status, following the host OS convention.

## Arguments and line input

`std::env::args()` returns the process arguments, including `argv[0]`, and
`std::io::read_line()` reads from the same stdin stream as `read_i64()`. With
`--run`, pass program arguments after a separator:
`vacac app.vca --run -- alpha "two words"`. See the
[standard library](../stdlib.md#stdio-stdfs-and-stdprocess).

## Tasks and threading

Vaca async functions run cooperatively on each Vaca thread's independent
executor. `task::block_on` drives cold futures from synchronous code; `await`,
yields, and timers suspend without blocking other coroutines on that executor.
The collector switches generated root-frame chains at every suspension and scans
all suspended coroutine stacks on every mutator. See
[Async functions and tasks](async-and-tasks.md).

`std::thread::spawn` runs a closure on a new registered Vaca OS thread with a
shared non-moving managed heap and a stop-the-world multi-mutator collector.
`std::sync::with_lock` protects compound application-level updates. Native async
jobs remain separate: their C callbacks run in parallel over copied native data
and cannot enter Vaca or access managed storage. See
[Vaca threads and synchronization](threads.md) and
[Threading and root frames](../usage.md#threading-and-root-frames).

## Standard input

`read_i64()` accepts optional leading ASCII whitespace and an optional `+` or `-`, followed by at least one decimal digit and then whitespace or EOF. The first whitespace after a number is consumed as its delimiter; any following token remains available to the next call.

## Fatal runtime errors

A malformed input token, end-of-file before a number, a value outside the `i64` range, division or remainder by zero, signed division or remainder overflow, invalid shift count, or signed arithmetic overflow terminates the program with status 1.

### Strings

Strings are immutable; they can be bound, assigned, passed, returned, and compared by content with `==` and `!=`.

## Concatenation

The `+` operator concatenates two strings. Concatenation copies both inputs into a newly allocated NUL-terminated string; with `--gc=off` these allocations remain alive until the process exits, while precise GC may reclaim one once it is unreachable. Concatenation uses UTF-8 bytes without changing their encoding.

Other arithmetic and ordering comparisons are not supported for `str`. `\0` is rejected because strings are NUL-terminated at runtime, and raw `0x00` bytes inside a string literal are rejected for the same reason, so an embedded NUL can never make compile-time constant comparison disagree with runtime comparison.

## C strings

A `str` passed to or returned from `extern "C"` is a non-null, NUL-terminated `const char *`. Vaca does not copy the bytes or transfer ownership. String literals live until process exit. A concatenation result lives until process exit with `--gc=off`; with precise GC it stays alive only while Vaca keeps it reachable, so native code that retains the pointer must pin the containing allocation. A C-returned buffer must stay readable and unchanged while Vaca uses it. A `NULL` C string result traps with status 1 instead of becoming a `str`. See [C FFI](../c-ffi.md).

## Standard string operations

`std::str` adds byte length, comparison, concatenation, checked UTF-8-boundary
slicing, substring search, prefix/suffix tests, strict `parse_i64`, integer
formatting, and UTF-8 validation. See the
[standard library](../stdlib.md#stdstr) for signatures and range rules.

## Printing

`print(str)` writes a string to stdout as-is, and `println(str)` writes it followed by a newline. `print("x = "); print_i64(x);` prints a labelled integer, while `print_f32(x);` and `print_f64(y);` print floating-point values.

### Conditionals, matching, and loops

Enum matching and the general exhaustive-pattern rules are covered in [Enums and exhaustive matching](enums.md).

## Expression conditionals

In addition to statement-style `if`/`else`, an `if` with an `else` can produce a value:

```vaca
let larger = if left > right { left } else { right };
```

Both branches must end with a value expression of the same non-`unit` type. Branches may contain local bindings or expression statements before their final value.

## Scalar matching

`match` also accepts `bool` and `i64` values. Boolean matches must cover both `true` and `false`, or include a wildcard; integer matches require a wildcard because the integer domain is open-ended. Duplicate and unreachable patterns are rejected. Integer patterns are signed decimal literals, including `-9223372036854775808`. Scalar patterns can also appear inside tuple, array, struct, and enum payload patterns; see [Tuples and destructuring](tuples-and-destructuring.md#match-patterns).

```vaca
let label = match code {
    0 => { "success" },
    -1 => { "failure" },
    _ => { "unknown" },
};
```

## Value-producing loops

An unconditional `loop` expression produces the value carried by its `break expression;` statement. All reachable value breaks must have the same non-`unit` type. `continue;` restarts the innermost loop.

A break value is checked like an `if` branch result: a reference to any binding declared inside the loop body cannot escape through it, even when the `break` sits in a nested block or an inner loop. A closure or aggregate that carries a reference to an outliving binding is accepted and keeps that binding loaned until the loop result's last use; a top-level reference still cannot be broken out directly.

Ordinary `while` and `for` loops still use bare `break;` and do not produce values:

```vaca
let first_even = loop {
    candidate = candidate + 1;
    if candidate % 2 == 0 {
        break candidate;
    } else {
        continue;
    }
};
```

Fixed-size arrays and vectors can also be traversed directly with `for value in collection { ... }`; see [Fixed-size arrays](arrays.md#iteration) and [Runtime-sized vectors](vectors.md#iteration).

### Fixed-size arrays

## Array types and literals

Fixed-size arrays contain `i64`, `f32`, `f64`, `bool`, `str`, values of a named struct or enum type, vectors, or other fixed-size arrays. Array literals infer their element type and length from their contents; annotations use `[element_type; length]`:

```vaca
fn first(values: [i64; 3]) -> i64 {
    values[0]
}

fn main() -> i64 {
    let values = [10, 20, 30];
    values[1] = 42;
    for i in 0..len(values) {
        print_i64(values[i]);
    }
    first(values) - 10
}
```

Arrays are copied as values when bound, passed, or returned. Arrays of structs, enums, and vectors can be indexed, assigned, and iterated like primitive arrays; enum elements can be inspected with `match`, and struct elements support field access and assignment. Nested arrays are supported to any syntactic depth, including within struct fields, parameters, and return values.

Zero-length arrays such as `[i64; 0]`, `[User; 0]`, or `[[i64; 2]; 0]` are supported; their empty literal must have an explicit array type annotation because no element type can be inferred.

## Indexing and length

Indexes are signed `i64`; negative indexes and indexes greater than or equal to the array length terminate the program with status 1, so indexing a zero-length array always exits with status 1. `len(array)` returns the outer fixed length as an `i64`.

## Equality

Equality and inequality compare arrays element by element, recursively comparing nested aggregates and string contents; vector values inside arrays compare by handle identity.

## Iteration

Arrays may also be traversed directly with a read-only element binding:

```vaca
for value in values {
    print_i64(value);
}
```

The array expression is evaluated once and copied before iteration. The binding is immutable and scoped to the loop body; `break` and `continue` work as they do in range loops. Iteration over a zero-length array executes the body zero times.

### Runtime-sized vectors

`Vec<T>` is a heap-backed, runtime-sized sequence with `i64`, `f32`, `f64`, `bool`, `str`, named enum/struct, fixed-array, and nested-vector element types (but not `unit`). Create an empty vector with a type annotation and append values with `vec_push`:

```vaca
fn main() -> i64 {
    let values: Vec<i64> = vec_new();
    vec_push(values, 10);
    vec_push(values, 20);
    values[1] = 42;
    print_i64(len(values));
    print_i64(values[1]);
    0
}
```

## Creation and mutation

`vec_new()` requires an expected `Vec<T>` type (usually a binding annotation), while `vec_push(vector, value)` appends one type-checked element and returns `unit`. `std::vec` adds checked `vec_get`/`vec_set`, `vec_pop`, `vec_clear`, capacity-reserving `vec_reserve`, `vec_insert`, `vec_remove`, comparator-based `vec_sort_by`, and `vec_sort<T: Ord>`; see the [standard library](../stdlib.md#stdvec).

Vector handles are copied shallowly: assigning, passing, or returning a vector aliases the same contents, and vector equality/inequality compares handle identity. `const` makes only the handle binding immutable; appending and indexed element mutation through that handle are permitted, but rebinding it is not.

## Indexing

Indexing uses signed `i64` indexes and invalid indexes exit with status 1.

## Iteration

Vector iteration evaluates the handle once and captures its starting length. Each iteration visits the next position only while that position is below both the captured starting length and the vector's live length, so appending alone cannot extend the positional bound. An appended element can still be visited when it occupies a position below both limits, such as after an earlier removal. Structural removals are observed, and clearing the vector ends the loop early; clearing and repopulating follows the same positional rule. Element bindings remain immutable. Vector allocations stay alive while a handle or managed reference reaches them; `--gc=off` retains them until process exit.

Raw addresses can target vector elements, including nested subplaces such as `&raw mut rows[i].cells[j]`. The resulting pointer refers to the vector's current backing storage; a later `vec_push` through any alias may relocate that storage, so reacquire the address afterward. See [References and raw pointers](references-and-pointers.md).

### Named records

Named records (structs) have top-level declarations and named fields of primitive (including `f32` and `f64`), fixed-array, vector, enum, or struct type:

```vaca
struct User {
    id: i64,
    active: bool,
    name: str,
}

fn lookup(id: i64) -> User {
    User { id: id, active: true, name: "Ada" }
}
```

Struct values can be bound, passed to functions, and returned. A literal must initialize every field exactly once; its fields may appear in any order. Fields can be read with `user.name` and updated on mutable local bindings with `user.name = "Grace";`. Nested fields and array elements in fields may also be read or updated, for example `account.owner.name` or `account.scores[0]`.

Struct fields may use `i64`, `f32`, `f64`, `bool`, `str`, tuples, recursively nested fixed-size arrays and vectors of non-`unit` values, an enum, or another struct. `unit` is not a valid struct-field type, and recursive by-value struct layouts are rejected.

Enum-valued fields can be constructed, passed and returned as part of the struct, and inspected with `match`. Struct equality and inequality compare every field recursively, using IEEE equality for floats, string contents for `str` fields, and handle identity for vector fields.

Generic structs are documented in [Generics](generics.md).

### Enums and exhaustive matching

Enums are top-level declarations with uniquely named variants. A variant has no payload or an ordered tuple of one or more value payloads (primitives including `f32` and `f64`, `unit`, named structs and enums, fixed-size arrays, or vectors):

```vaca
enum MaybeInt {
    None,
    Some(i64),
}

enum Event {
    Record(i64, bool, str),
}

fn value_or_default(value: MaybeInt) -> i64 {
    match value {
        MaybeInt::None => { 0 },
        MaybeInt::Some(number) => { number },
    }
}

fn main() -> i64 {
    value_or_default(MaybeInt::Some(7))
}
```

## Construction and matching

Construct variants with `EnumName::Variant` or `EnumName::Variant(expression, ...)`. Match patterns use `EnumName::Variant`; payload variants bind or ignore every field, for example `Event::Record(id, _, label)`. Payload patterns can themselves be variants, tuples, arrays, or structs, so a test on a nested value appears anywhere a value of that type appears. The payload count and types must match the declaration at every level.

Arms are tried in order and only the first matching arm runs. A pattern may overlap earlier arms as long as some value still reaches it; an arm whose values are all covered by earlier arms is rejected as unreachable, and repeating an earlier pattern is reported as a duplicate.

Exhaustiveness is computed from the complete pattern, not from variant tags alone: `Reading::Sample(true, _)` and `Reading::Sample(false, _)` together cover every sample, while either arm alone does not. Boolean and enum positions are exhaustive once every constructor is covered. Tuple, array, and struct positions are exhaustive once every combination of their elements is covered. Integer and floating-point positions always need a catch-all because their domains are open-ended. A whole-match `_` or identifier binding is a catch-all, so it must stay unique and last. A wildcard or binding nested inside a larger pattern covers only its position, subject to the rest of the pattern, so it may appear in an earlier arm such as `Reading::Sample(false, _)` in the example below.

Scalar patterns may be booleans, signed integers, or floating-point literals (use the `f32` suffix for an `f32` pattern), including inside aggregate patterns. Float pattern equality follows IEEE `==`: `+0.0` and `-0.0` are equal and duplicate, while NaN matches no float literal.

```vaca
enum Reading { Sample(bool, i64), Missing }

fn classify(value: Reading) -> i64 {
    match value {
        Reading::Sample(true, 0) => { 0 },
        Reading::Sample(true, number) => { number },
        Reading::Sample(false, _) => { -1 },
        Reading::Missing => { -2 },
    }
}
```

Each arm uses `=> { ... }` and its block must end in a value expression. All arm values must have the same type. When every arm produces `unit`, the match is usable as an expression statement (`match ... { ... };`) and is lowered without a result PHI; a `unit` match result can also be bound.

## Values and equality

Enum values may be bound, assigned, passed to and returned from functions, stored in fixed-size arrays, inspected with `match`, and compared for equality or inequality. Two enums are equal when they have the same variant and equal payloads; payload strings compare by contents and aggregate payloads compare recursively.

Payloads may be any value type, including `unit`, tuples, arrays, structs, and other enums. Recursive by-value aggregate layouts are rejected.

For tuple, array, and struct destructuring patterns in `match` arms, see [Tuples and destructuring](tuples-and-destructuring.md). Scalar `bool` and `i64` matching is covered in [Conditionals, matching, and loops](control-flow.md#scalar-matching).

### Tuples and destructuring

## Tuple types and values

Tuple types and values use comma-separated parentheses: `(i64, bool)` and `(42, true)`. A trailing comma distinguishes a one-element tuple `(value,)` from a grouped expression `(value)`. Tuples can be nested, passed to and returned from functions, stored in structs, arrays and vectors, and compared recursively for equality.

## Destructuring bindings

`let` and `const` bindings can destructure tuples, fixed arrays, and structs with recursive patterns. Use `_` to ignore a tuple item or an individual fixed-array position. Array patterns list every position. Struct patterns name fields; add `..` to ignore omitted fields:

```vaca
struct User { id: i64, active: bool, name: str }

fn describe(user: User, values: [(i64, bool); 2]) -> i64 {
    let User { id, active, .. } = user;
    let [(first, _), (second, enabled)] = values;
    if active && enabled { id + first + second } else { 0 }
}
```

## Match patterns

Match arms accept the same tuple, array, and struct patterns, and enum payload bindings may themselves be destructured. An aggregate value can be matched with several arms, and any position may hold a nested enum variant or scalar pattern:

```vaca
enum Reading { Sample(bool, i64), Missing }
struct Packet { reading: Reading, flags: [bool; 2] }

fn classify(packet: Packet) -> i64 {
    match packet {
        Packet { reading: Reading::Sample(true, 0), flags: [true, _] } => { 1 },
        Packet { reading: Reading::Sample(true, number), .. } => { number },
        Packet { reading: Reading::Sample(false, _), .. } => { 2 },
        Packet { reading: Reading::Missing, .. } => { 3 },
    }
}
```

The first matching arm runs, so later arms only need to cover values that earlier arms left open. A bare identifier pattern binds the whole value as a catch-all arm. Coverage under a `..` or `_` still counts, so the enum match above is exhaustive without a final wildcard. See [Enums and exhaustive matching](enums.md#construction-and-matching) for the reachability rules.

Generic structs and functions are documented in [Generics](generics.md).

### Generics

Vaca generics are monomorphized: the compiler specializes concrete instances, deduplicates repeated instances, and rejects programs requiring more than 512 concrete generic instances. Partial type-argument lists are not supported. Generic functions, structs, and enums can be public module declarations and retain normal module visibility checks.

## Generic structs

Generic structs are monomorphized into concrete layouts at each use. Supply type arguments in a type annotation or struct literal; nested applications are supported:

```vaca
struct Box<T> { value: T }
struct Pair<L, R> { left: L, right: R }

fn main() -> i64 {
    let pair: Pair<i64, Box<str>> = Pair<i64, Box<str>> {
        left: 42,
        right: Box<str> { value: "generic" },
    };
    println(pair.right.value);
    pair.left - 42
}
```

## Generic functions

Generic functions use the same declaration syntax. Type parameters are inferred from argument types when possible; use turbofish syntax `function::<Type, ...>(...)` when a parameter cannot be inferred. Explicit generic arguments must list every parameter.

```vaca
fn identity<T>(value: T) -> T { value }
fn make<T>() -> i64 { 42 }

fn main() -> i64 {
    let value = identity(42);       // inferred as i64
    let explicit = identity::<str>("vaca");
    println(explicit);
    value - make::<bool>()
}
```

Generic parameters may carry trait bounds as documented in [Traits and static dispatch](traits.md). Built-in `Vec<T>` remains supported as a generic function parameter and return type, with its existing built-in runtime behavior.

## Generic traits

Traits and their functions can declare type parameters. Trait arguments select a distinct implementation head, while function type parameters are inferred or supplied per call:

```vaca
struct Box<T> { value: T }

trait Convert<T> {
    fn convert(value: Self) -> T;
    fn duplicate<U>(value: Self, input: U) -> U { input }
}

impl<T> Convert<T> for Box<T> {
    fn convert(value: Box<T>) -> T { value.value }
}
```

Use `<Type as Trait<A, B>>::function(...)` when `Self` or the trait arguments cannot be inferred. Function arguments can be supplied with `::<...>` after the function name. See [Traits and static dispatch](traits.md#generic-traits-and-generic-trait-functions) for inference, coherence, defaults, and the current limitations.

### Traits and static dispatch

Traits are nominal interfaces with required functions, optional default bodies, and explicit implementations. A trait function writes `Self` where the implementing type belongs; call trait functions through the trait name:

```vaca
trait Show {
    fn show(value: Self) -> str;
    fn describe(value: Self) -> str { "value=" + <Self as Show>::show(value) }
}

trait Zero {
    fn zero() -> Self;
}

struct Box<T> {
    value: T,
}

impl Show for i64 {
    fn show(value: Self) -> str { "integer" }
}

impl<T: Show> Show for Box<T> {
    fn show(value: Self) -> str { Show::show(value.value) }
}

impl Zero for i64 {
    fn zero() -> Self { 0 }
}

fn describe<T: Show>(value: T) -> str {
    Show::show(value)
}

fn main() -> i64 {
    println(describe(Box<i64> { value: 42 }));
    println(Show::describe(42));
    <i64 as Zero>::zero()
}
```

## Generic traits and generic trait functions

Traits and their functions may declare type parameters. Trait parameters describe the interface, while function parameters are chosen at each call:

```vaca
trait Choose<T> {
    fn pick(value: Self, input: T) -> T;
    fn relay<U>(value: Self, input: T, fallback: U) -> U {
        let selected = <Self as Choose<T>>::pick(value, input);
        if true { fallback } else { fallback }
    }
}

impl<A> Choose<A> for i64 {
    fn pick(value: i64, input: A) -> A { input }
}

fn main() -> i64 {
    <i64 as Choose<bool>>::pick(0, true);
    Choose::relay::<i64>(0, true, 42) - 42
}
```

An impl is identified by its trait, the implementing type, and its ordered trait arguments. Two impls that differ only in `Self` or in a trait argument are distinct; `Choose<i64>` and `Choose<bool>` can both be implemented for `i64`. Function type parameters do not participate in impl selection.

Trait arguments are inferred from value arguments, not from the implementation table or the expected return type. `Self` is inferred from values that mention it. Function type parameters are inferred the same way, and explicit function arguments can be supplied with `::<...>` after the function name. If a parameter appears only in a return type, provide it explicitly:

```vaca
<i64 as Zero>::zero()
<i64 as Choose<i64>>::pick(0, 42)
```

The qualified form supplies `Self` and every trait argument explicitly: `<Type as Trait<A, B>>::function(...)`. The unqualified `Trait::<A>::function(...)` shorthand is rejected because a turbofish after the trait selects function arguments, not trait arguments.

Generic trait declarations, impl headers, and bounds may nest type applications. All generic parameters in a list are in scope in its bounds, including forward references such as `fn f<T: Convert<U>, U>(...)`. A trait function parameter may not shadow a trait parameter, and an impl function parameter may not shadow an impl parameter.

## Calling trait functions

`Show::show(value)` infers the implementing type from the arguments. `Choose::relay(value, input, fallback)` additionally infers the trait and function arguments. Contextual argument types are propagated once the relevant arguments are known. For example, `vec_new()` can be passed where an inferred `Vec<T>` is expected and a generic enum constructor such as `Maybe::<i64>::None` is resolved before the call.

When inference cannot determine a parameter, the diagnostic names it and describes the explicit form to use. Partial type-argument lists are not supported.

Generic type parameters may carry inline bounds such as `T: Show + Other`, and the same bounds may be written on generic structs, enums, impls, traits, and trait functions. Bounds on a trait declaration constrain the trait's type arguments; bounds on a function constrain its own type parameters. A bound may be parameterized, such as `S: Choose<T>`. Bounds cannot expose a private trait from a public declaration.

## Default implementations

A trait function that ends in a body instead of a semicolon is a default implementation. An impl may omit that function and inherit the body; omitting a function without a default is still an error.

Inherited bodies are cloned per impl and specialized exactly like explicit methods: `Self` is replaced by the impl target, trait parameters are replaced by the impl's trait arguments, and function parameters are carried over with fresh names when they collide with impl parameters. The body is checked once per implementation. Because the body is lexically part of the trait module, it may use that module's private items but not private items from the impl's module. Other trait functions are called with the qualified `<Self as Trait<...>>::function(...)` form, which resolves to the same impl. An explicit implementation of a default function overrides the body and must match the trait signature, including the number and bounds of its function type parameters. A default body in a trait with no implementations is resolved syntactically but not type-checked.

## Coherence and visibility

Trait implementations are nominal and global. Implementing the same trait twice for the same full head is rejected. Coherence compares `Self`, all trait arguments, and the impl type parameters together: `impl<T> Tag<T> for i64` conflicts with `impl Tag<bool> for i64`, while `impl Tag<bool> for i64` and `impl Tag<i64> for i64` do not conflict. Generic impl parameters must all be constrained by `Self` or by a trait argument. Traits, their functions, and the types used in public bounds obey normal module visibility, while impls have no separate visibility. There is currently no orphan rule.

Trait argument arity and declaration shape are checked eagerly. Whether concrete arguments satisfy the trait's parameter bounds, and whether a type implements a trait used as a bound, is checked at each concrete use, consistent with Vaca's generic checking.

## Static dispatch

Trait dispatch is fully static. The compiler selects the unique implementation while specializing concrete generic instances and rewrites each trait call to an ordinary direct call to the specialized impl function. No vtable, dictionary, or runtime metadata is emitted. Distinct trait arguments produce distinct direct callees, while repeated equivalent calls reuse one specialized function.

Trait calls and bounds are checked per concrete instantiation, consistent with the rest of Vaca's generic checking; an unused generic function body is not rejected merely because no implementation exists for a type it is never instantiated with. Expanding trait-bound proofs stop at a fixed proof-depth limit instead of recursing indefinitely.

## Standard traits

The standard library provides `std::cmp::Eq`, `std::cmp::Ord`, and
`std::hash::Hash` with primitive implementations. `HashMap` uses `Eq` and
`Hash` through normal static dispatch; user-defined key types implement both.
See the [standard library](../stdlib.md#traits-and-stdcollections).

## Current limitations

Traits are not value types. Vaca does not currently support `dyn Trait`, trait objects, dot-method syntax, supertraits, associated types or constants, `where` clauses, lifetime-generic traits or trait functions, operator overloading, or trait functions used as function values. `Self` is permitted in trait and impl function signatures, in trait function bounds, and inside trait default bodies, but not in local type annotations inside ordinary function bodies, including explicit impl functions. Marker traits with no functions are allowed, and functions with default bodies never have to be implemented. Trait arguments cannot contain references or named lifetimes yet.

### Function values and closures

## Function types and lambdas

Functions can be used as values and called indirectly. Function types use `fn(parameter_types...) -> result_type`; lambdas use the same fully annotated signature before their body:

```vaca
fn apply(function: fn(i64) -> i64, value: i64) -> i64 {
    function(value)
}

fn increment(value: i64) -> i64 { value + 1 }

fn main() -> i64 {
    let named: fn(i64) -> i64 = increment;
    let doubled: fn(i64) -> i64 = fn(value: i64) -> i64 { value * 2 };
    apply(named, doubled(21)) - 43
}
```

Function values may be passed to and returned from functions, stored in local bindings, used as struct or tuple fields, and stored directly in fixed arrays and vectors.

Function types and lambdas may also return references, such as `fn(&T) -> &T` or `fn(&mut T) -> &mut T`. The returned reference must originate from one of the function's or lambda's reference parameters; a lambda cannot return a reference to a captured binding, a lambda-local, or static storage. Function-type lifetime names are erased at indirect call sites, so a function-value call conservatively treats every reference argument of the result's kind as a possible origin and keeps those arguments loaned until the result's last use.

Function values also carry the origins of references they capture. A closure that captures a reference **parameter** can be returned, and the caller keeps the captured place loaned until the returned function value's last use. These origins travel through aggregates, vectors, bindings, and indirect calls. A returned function value may itself return another closure that captures the same environment, and the origin reaches that inner closure too. A closure that captures a block-local binding cannot escape that block, including through the break value of a value-producing `loop`. The compiler summarizes each function's capture effect, so a factory that ignores a reference argument does not keep that argument borrowed merely because it returns a function value.

Capture-effect summaries are conservative when the callee body is unavailable: a function-valued parameter, a recursive function, a function value returned from another call, or a value whose provenance was lost treats every call argument as a possible capture source. A function-bearing parameter stored through caller-owned mutable storage is rejected conservatively. A direct `'static` reference return is still unsupported.

## Closures and captures

Lambdas may capture local bindings. Each captured value is copied when the lambda is evaluated into a heap-backed environment. With `--gc=off` that environment is retained until process exit; precise GC reclaims it once the closure and all of its copies are unreachable. The copy is shallow: an aliased `Vec` handle still refers to the same contents, while each closure evaluation owns its own environment slots.

Mutable bindings can be assigned through the closure. Every call through the same closure or one of its copies reads and writes the same environment, so state persists after the creating function returns:

```vaca
fn make_counter(seed: i64) -> fn() -> i64 {
    let count = seed;
    fn() -> i64 {
        count = count + 1;
        count
    }
}

fn main() -> i64 {
    const first = make_counter(0);
    const alias = first;
    const second = make_counter(0);

    print_i64(first()); // 1
    print_i64(alias()); // 2
    print_i64(second()); // 1
    print_i64(first()); // 3
    0
}
```

Writes to the enclosing local after the lambda is evaluated do not change the snapshot, and writes through the closure do not write back to the enclosing local. A `const` binding or loop variable remains immutable in a capture, but mutating an element through a captured `const` vector handle is allowed. A closure handle can itself be `const`; that only prevents rebinding the handle, not updates through its mutable capture slots.

Nested lambdas take a fresh snapshot of the values visible when the inner lambda is evaluated, including the current state of the parent closure's captures. Separate lambdas, even ones created from the same source location with the same starting values, have independent environments. Global names are accessed directly rather than captured.

A closure may capture a shared reference (`&T`), and its environment scanner traces
the reference target. The captured value still cannot outlive the source scope:
a closure that captures a non-static reference cannot be returned from the
enclosing function. Mutable references (`&mut T`) cannot be captured yet, and a
closure cannot take a shared borrow, mutable borrow, or raw address of a binding
it captured because another alias could mutate that slot through a callback.
Capturing a value requires reading the whole source binding at creation time, so
a mutable loan that overlaps any part of that binding prevents the capture; a
shared loan does not.

## Equality, storage, and limitations

Function values compare equal when both their code and environment pointers match; separately created closures therefore need not compare equal even when they capture identical values, and mutations do not change closure identity. Module functions used as values obey the same `pub` visibility rules as direct calls. Fixed arrays and vectors store the complete closure value, so captured environments remain available when values are indexed, copied, or iterated. Global function-value initializers are not supported.

### References and raw pointers

## Shared and mutable references

Shared references use `&T`; `&value` borrows an eligible local, including a mutable `let` binding, and `*reference` reads through it. Mutable references use `&mut T` and `&mut value`:

```vaca
fn read(value: &i64) -> i64 { *value }
fn increment(value: &mut i64) -> unit { *value = *value + 1; }

fn main() -> i64 {
    const answer = 42;
    let count = 41;
    if true {
        const count_ref: &mut i64 = &mut count;
        increment(count_ref);
        0
    } else {
        0
    };
    read(&answer) + count - 84
}
```

## Borrow rules

A fresh mutable reference borrows a place rooted at a named mutable local binding (`let`, never `const` or loop variables), including a struct field or fixed-array element. It must initialize a `const` local or an aggregate component (a struct field, enum payload, tuple element, or fixed-array element) before it can be passed to a function or written through with `*reference`; a bare fresh borrow cannot be passed directly to a call. Mutable references cannot be copied into another local binding, and one call cannot receive overlapping mutable-reference origins in multiple parameters.

An existing reference can be reborrowed through a direct dereference. `&mut *reference` creates an exclusive child and `&*reference` creates a shared view; both accept field and constant-index projections such as `&mut (*reference).left` and `&(*reference).items[0]`. A reborrow may be bound directly or passed to a call, while a fresh `&mut place` must initialize a `const` local or an aggregate component and cannot be passed directly to a call.

A loan is **non-lexical**: it begins at the borrow expression and ends at the last use of any reference value derived from it. A reference binding that is never used therefore holds no loan after its own statement, a write that follows the last use is allowed, and a reference passed to a call is live for that call. Uses inside a single statement, including every call argument, count as uses at that point.

Uses are tracked per program point, so a loan used in one `if` or `match` arm does not block the sibling arms, and a loan consumed only inside one arm is released when that arm ends. A use inside a loop keeps the loan live across the back edge, so a write earlier in the same body still conflicts even when the use follows it. A loan never outlives its lexical scope.

While a child reborrow is live, it blocks overlapping access through its parent. An exclusive child blocks parent reads, writes, and borrows; a shared child blocks parent writes and exclusive borrows but permits overlapping reads and other shared views. Access through the child itself is always allowed. Known-disjoint fields and constant array indices remain usable, while an unknown index conservatively overlaps. After the child's last use the parent is usable again.

Shared references can borrow either `let` or `const` locals, including struct fields and fixed-array elements. Overlapping shared loans are allowed, but prevent overlapping writes and exclusive borrows while any of them is still live. Constant field names and constant array indices are tracked precisely; unknown indices conservatively overlap. Vector elements remain ineligible.

## Named lifetimes

Named lifetimes can be declared on function signatures (`fn identity<'a>(value: &'a i64) -> &'a i64`) to return a reference tied to an input lifetime. A shared return may originate from more than one shared-reference parameter when every possible origin has the declared lifetime. A mutable return (`-> &'a mut T`) is also supported when the declared lifetime appears on at least one `&'a mut` parameter; it may return that parameter directly, a reborrow such as `&mut *value`, a forwarding call result, or an `if`/`match` selection over eligible mutable parameters. A result may point at a subplace of a parameter, so the input and output pointee types need not match.

Generic type parameters can appear behind named references (for example, `fn identity<'a, T>(value: &'a mut T) -> &'a mut T`); specialization infers the referenced type while the named lifetime remains a checked signature contract. Shared returns still accept only shared-reference origins. A matching lifetime on an `&mut T` parameter does not authorize returning a shared reference, and a shared `&T` parameter does not authorize returning `&mut T`.

Calls that return references conservatively propagate every argument corresponding to an eligible parameter with the return lifetime. A local alias created from the result therefore keeps every possible caller place loaned until the alias's last use. An origin the checker cannot establish is rejected rather than treated as a local-safe value. Returning a local borrow, a reborrow of a local binding that does not originate from a parameter, or a reference with an origin from another or undeclared lifetime is rejected.

Reading a shared reference field out of a reference parameter yields the reference that field's own type names, not one tied to the enclosing borrow. With `struct Holder<'b> { r: &'b i64 }`, `(*h).r` for `h: &'a Holder<'b>` is a `&'b i64`, so `fn get_r<'a, 'b>(h: &'a Holder<'b>, other: &'b i64) -> &'b i64 { (*h).r }` type-checks while returning it under `'a` is rejected. The projections are followed through nested aggregates, fixed-array elements, and references stored in other fields. Only a shared reference carries its own lifetime out this way; a mutable reference stored behind a borrow can only be reborrowed within the enclosing borrow, so it keeps the enclosing parameter's lifetime.

`if` and `match` results can be returned when every branch has only parameter origins with the function's declared lifetime; a branch that can refer to a local cannot escape. A branch-local reference binding may yield a reborrow of an outliving place, which is promoted to the enclosing scope. Function lifetime parameters are scoped to their declaration, and every reference type in a lifetime-generic signature must name one of those parameters.

Function values and lambdas may also return references. A function type `fn(&'a T) -> &'a T` names a return lifetime tied to a parameter; when the return lifetime is elided (`fn(&T) -> &T`), the type is accepted when at least one parameter carries a reference of the same kind. A `'static` reference result is not supported. Named functions with named-lifetime reference returns can be used as function values. A lambda may return a reference obtained from one of its own parameters; returning a reference to a captured binding, a local, or static storage is rejected. Function types erase lifetime names, so an indirect call conservatively treats every reference argument of the result's kind as a possible origin. This keeps those arguments loaned until the result's last use and can be more restrictive than a direct call to the same signature; give the relevant parameters one lifetime when returning an indirect call result from a lifetime-generic function.

Capture origins travel with function values too. A closure that captures a reference parameter can be returned from its source function, and the returned function value keeps the original place loaned through calls, copies, fields, and aggregates, including when it returns another closure that captures the same environment. A closure that captures a block-local binding cannot escape that block. The compiler summarizes each function's capture effect, so a factory that ignores a reference argument does not keep it borrowed just because the function returns a function value. Effects are conservative when the body is unavailable: a function-valued parameter, a recursive function, a function value returned from another call, or a value whose provenance was lost treats every call argument as a possible capture source. A function-bearing parameter stored through caller-owned mutable storage is rejected conservatively. A direct `'static` reference return remains unsupported.

```vaca
fn apply<'a>(function: fn(&'a i64) -> &'a i64, value: &'a i64) -> &'a i64 {
    function(value)
}

fn main() -> i64 {
    let answer = 42;
    let identity = fn(value: &i64) -> &i64 { value };
    *apply(identity, &answer) - 42
}
```

## Reference limitations

Shared references (`&T`) may now be stored in structs, enums, tuples, fixed
arrays, vectors, and closure captures. They may also initialize
`'static` globals that point at other immutable global storage. A value
containing references keeps its source loans live until the value's last use,
and returning such a value is allowed only when every reference originates from
a parameter (or static storage); a reference to a local binding cannot escape
through a returned aggregate. A closure that captures a reference parameter may
be returned as a function value, with the capture origin tracked through copies
and calls. A closure that captures a block-local binding cannot escape that
block, including through the break value of a value-producing `loop`. Capture-effect summaries are conservative for function-valued
parameters, recursive bodies, and values whose provenance was lost; such a call
treats every argument as a possible capture source. Storing a function-bearing
parameter through caller-owned mutable storage is rejected conservatively.

Mutable references (`&mut T`) may be stored in structs, enums, tuples, and
fixed arrays. A value containing a mutable reference is **affine**: it cannot be
copied, and evaluating it as a value moves it. Reading a mutable-reference field
as a value moves that field; use `&mut *value.field` to reborrow it and keep the
aggregate usable. A moved field may be restored by assigning a fresh reference,
and assigning the whole aggregate restores all of its fields. Moving only part
of an aggregate makes the whole value unavailable until the moved parts are
restored, while unrelated fields remain readable and assignable. Moving a value
that is itself borrowed, moving out of borrowed content, and moving through a
non-constant index are rejected. References assembled into one aggregate may not
overlap mutably, and a value containing mutable references may not be moved
while a derived reborrow is live.

Mutable references cannot be stored in vectors, closure captures, or globals.
References to vector elements and references to values containing vectors also
remain unsupported. These restrictions also apply to aggregate types reached
through generic instantiation.

References are still not allowed in extern declarations or direct trait-function
returns. Named-lifetime traits and trait functions are not supported. Closure
capture slots are not borrowable: a closure cannot take a shared reference,
mutable reference, or raw address of a binding it captured. Provenance
propagation covers direct named-function calls, function-value calls, local
reference aliases, reborrows, aggregate construction/destructuring,
function-value capture effects, and `if`/`match` joins; other expression forms
do not propagate reference origins. Liveness granularity is per statement and
per branch arm: every use inside one statement keeps a loan live for that whole
statement, so a write inside a value-producing expression is checked against
uses later in the same statement.

Reference-bearing managed storage is traced by the precise collector; see
[Current scanner limits](../usage.md#current-scanner-limits). Weak references
are described below.

## Raw pointers

Raw pointers use `*const T` and `*mut T`. Form them explicitly with `&raw const place` or `&raw mut place`, then dereference with `*pointer`. Raw pointers retain their target and mutability in Vaca's type checker, are not implicitly convertible to references or between const and mutable forms, and may be stored in aggregates or passed/returned by functions. A `*const T` cannot be assigned through; `*mut T` can.

Address-taking accepts a named local or global variable and projections through struct fields, fixed-array elements, and vector elements, such as `&raw mut rows[0].cells[1]`. Each index is checked and evaluated once; a later index may grow a vector earlier on the path, and the address is computed from the vector's current storage. Mutable address-taking follows ordinary place assignment: vector elements stay mutable through a `const` handle, while fields and array elements of an immutable binding cannot be addressed mutably. An overlapping mutable loan blocks either form, and an overlapping shared loan blocks `&raw mut`. Safe-reference storage is not a valid raw-pointer pointee.

Raw pointers of the same type can be compared with `==` and `!=`; comparison checks the addresses, not the pointees. Typed null uses `null::<*const T>()` or `null::<*mut T>()`. Null cannot be used for non-pointer types or global initializers.

Dereferencing raw pointers has **no runtime validity or lifetime check**: the programmer must ensure the pointer is valid, aligned, and points to live storage. A pointer into a vector refers to that vector's current backing storage and may be invalidated by a later growth. Pointer arithmetic, casts, ordering, null patterns, and raw-pointer global initializers remain unsupported. Raw pointers and safe references are distinct and do not implicitly coerce between one another. See [C FFI](../c-ffi.md) for pointer and string interoperability with native code.

## Weak references

`Weak<T>` is a non-owning managed handle for `Vec<T>` and `str` targets. Create
it with `weak_new(value)`, inspect it with `weak_is_alive(weak)`, and recover a
strong handle with `weak_get(weak, fallback)`. `weak_get` returns a fresh strong
vector/string handle while the target is alive and returns the evaluated
fallback after the target has been reclaimed. A weak handle never keeps its
target alive. Weak handles may be stored in structs, enums, tuples, arrays,
vectors, and closure environments; the collector traces the weak slot itself but
not its target. Weak references require precise GC.

### Recoverable errors

The compiler provides the generic `Result<T, E>` and `Option<T>` enums in the
prelude. `Result` has `Ok(T)` and `Err(E)` variants; `Option` has `Some(T)` and
`None`. Use `Result` as a function's return type to represent success or a
recoverable error. Postfix `?` unwraps an `Ok` value; on `Err`, it immediately
returns that error from the current function. The enclosing function must also
return a `Result` with the same error type.

`Option<T>?` similarly unwraps `Some(T)` and returns `None` from a function
returning `Option<U>`. The two kinds of propagation do not implicitly convert.
Prelude enum names are shadowable; `std::prelude::Option` and
`std::prelude::Result` name the compiler-provided types explicitly. See the
[standard library](../stdlib.md#prelude).

`Result<unit, E>` and `()` make `?` usable for operations that only produce side effects:

```vaca
enum LookupError { Missing }

fn lookup(id: i64) -> Result<i64, LookupError> {
    if id == 42 {
        Result::Ok(42)
    } else {
        Result::Err(LookupError::Missing)
    }
}

fn read_answer() -> Result<i64, LookupError> {
    let answer = lookup(42)?;
    Result::Ok(answer + 1)
}
```

`Result` constructors infer their type arguments from an expected type, such as the function's return type or a binding annotation. Match on the returned value at a boundary where you want to handle errors rather than propagate them. See [`result_propagation.vca`](../../examples/result_propagation.vca) for a complete, runnable example.

### Global constants and variables

Declare module-level values with `const` (immutable) or `let` (mutable). Types may be written explicitly or inferred from the initializer:

```vaca
const LIMIT: i64 = 40 + 2;
const NEXT = LIMIT + 1;
pub let total: i64 = NEXT;

fn main() -> i64 {
    total = total + 1;
    total - 44
}
```

## Initializers

Global initializers must be compile-time constant expressions. They may use scalar and aggregate literals, constant arithmetic, and static references (`&'static T`) to other immutable globals (including public globals in other modules); function calls, local variables, mutable-global dependencies, and initializer cycles are rejected. A global reference currently points at another named global; it may not point at a vector or mutable global.

Globals use static LLVM storage—there is no startup initializer execution.

## Mutability and visibility

Mutable globals can be assigned, while constants cannot be rebound or mutated through fields or array elements. As with other declarations, a global in a different module must be marked `pub` to be accessed through its qualified name.

### Modules and imports

## Hierarchical modules

Declare a child module with `mod name;`. The compiler loads its source relative to the declaring file, recursively checks all module files as one program, and resolves names such as `geometry::distance_squared()` or `geometry::point::Point`. Module files can use either `name.vca` or `name/mod.vca`; nested declarations are resolved relative to their containing module directory. For example, `mod geometry;` in `main.vca` can load `geometry.vca`, and a `mod point;` declared in `geometry.vca` can load `geometry/point.vca`.

Declarations in another module are accessible only when marked `pub`; private functions, structs, and enums remain local to their declaring module. The root source file must define the required `fn main() -> i64` entry point. Modules can import the names they use; see [Module imports and aliases](#module-imports-and-aliases).

The [`modules/`](../../examples/modules/) example demonstrates nested modules, imports, qualified type and function names, and enum matching. From the repository root, check, compile, or run it with:

```sh
target/release/vacac examples/modules/main.vca --check
target/release/vacac examples/modules/main.vca -o modules-example
./modules-example
### Or compile and run without leaving artifacts:
target/release/vacac examples/modules/main.vca --run
```

## Module imports and aliases

Qualified names work across modules, but a module can also import the names it uses with `use`. The path is resolved like any other name: relative to the declaring module first, then from the root. Without `as`, the last path segment is the local name; with `as`, the alias is:

```vaca
mod geometry;

use geometry as geo;
use geometry::point::Point;
use geometry::point::Direction as Heading;
use geometry::distance_squared;

fn distance() -> i64 {
    let origin = Point { x: 0, y: 0 };
    let heading = Heading::North;
    match heading {
        Heading::North => { distance_squared() + origin.x },
        Heading::South => { geo::distance_squared() },
    }
}
```

An import may name a module, function, extern function, global, struct, enum, or trait. A single enum variant can also be imported and then used directly as a value, a call target, or a match pattern, including payload patterns:

```vaca
use shapes::Shape;
use shapes::Shape::Circle;

fn radius(shape: Shape) -> i64 {
    match shape {
        Circle(radius) => { radius },
        Shape::Square => { 0 },
    }
}
```

Grouped imports select several names from one path, with optional aliases and a
trailing comma:

```vaca
use std::math::{sqrt, pow as power};
use std::str::{str_len,};
```

Imports are private to the module that declares them, so another module needs its own `use` declaration. Re-exports (`pub use`) and glob imports (`use a::*;`) are not supported. Each local name may be imported once, may not collide with a declaration or submodule of the same name in the module, and cannot be a built-in. The `std` namespace is reserved: `mod std;` and imports that bind `std` are rejected. Prelude enum names such as `Option` and `Result` may be shadowed explicitly. Importing a private declaration from another module is rejected, and imported names stay unusable outside the importing module. In a `match` arm an imported unit variant is a variant pattern rather than a new binding.

The compiler embeds the standard library under `std`; see the
[standard library guide](../stdlib.md).

Internal names are still fully qualified, so imports are resolved before trait validation and generic specialization and add no runtime cost. See [Traits and static dispatch](traits.md) and [Generics](generics.md).

---

## Standard library


The compiler embeds a standard library and makes it available without a source
file on disk. The prelude is imported implicitly; everything else lives under
`std::...` and is available either through qualified paths or `use`:

```vaca
use std::math::{max, sqrt};
use std::str::to_string;

fn main() -> i64 {
    println(to_string(max(3, 4)));
    print_f64(sqrt(81.0));
    0
}
```

Grouped imports accept aliases and a trailing comma. Imports remain private to
the declaring module. `std` is a reserved top-level namespace: `mod std;` and
imports that bind the name `std` are rejected.

## Prelude

`Option<T>`, `Result<T, E>`, and their variants `Some`, `None`, `Ok`, and `Err`
are available in every source file. The existing built-ins (`print`,
`println`, `print_i64`, `print_f32`, `print_f64`, `read_i64`, `len`, `vec_new`,
and `vec_push`) remain in the prelude.

Prelude names are ordinary shadowable names. A user enum named `Option` or
`Result`, or a local function named `Some`, takes precedence. The compiler's
prelude declarations can still be named explicitly as
`std::prelude::Option` and `std::prelude::Result`, which is useful when std
APIs return an `Option` while an application type shadows the short name.

`Option<T>` supports postfix `?` in functions returning `Option<U>`:

```vaca
fn first(value: str) -> Option<str> {
    let index = std::str::find(value, "?", 0)?;
    std::str::slice(value, index, std::str::str_len(value))
}
```

`Result<T, E>?` keeps its existing same-error-type propagation rule. `Option?`
and `Result?` do not implicitly convert to each other.

## `std::option` and `std::result`

| Function | Behavior |
|---|---|
| `option_is_some(value) -> bool` | Whether the value is `Some`. |
| `option_unwrap_or(value, fallback) -> T` | Returns the payload or the fallback. |
| `option_map(value, map) -> Option<U>` | Applies a function to a `Some` payload. |
| `option_ok_or(value, error) -> Result<T, E>` | Converts `Some` to `Ok`, and `None` to `Err(error)`. |
| `result_is_ok(value) -> bool` | Whether the value is `Ok`. |
| `result_unwrap_or(value, fallback) -> T` | Returns the success payload or the fallback. |

All helpers are ordinary Vaca functions and dispatch statically.

## `std::str`

| Function | Behavior |
|---|---|
| `str_len(value) -> i64` | UTF-8 byte length. |
| `byte_at(value, index) -> i64` | Raw byte at a valid index; intended for low-level code. |
| `byte_at_len(value, index, length) -> i64` | Length-aware raw byte access for loops that already hold `str_len(value)`; `length` is checked against the real byte length. |
| `compare(left, right) -> i64` | Byte-wise lexicographic result (`-1`, `0`, `1`). |
| `concat(left, right) -> str` | Allocates a new concatenated string. |
| `slice(value, start, end) -> Option<str>` | Half-open byte range; rejects invalid, reversed, or non-UTF-8-boundary ranges. |
| `find(value, needle, start) -> Option<i64>` | First byte offset at or after `start`. |
| `contains(value, needle) -> bool` | Substring test. |
| `starts_with`, `ends_with` | Prefix and suffix tests. |
| `trim`, `trim_start`, `trim_end` | Removes ASCII whitespace from the selected ends. |
| `strip_prefix`, `strip_suffix` | Return the remaining string, or `None`. |
| `split(value, separator) -> Vec<str>` | Splits on a separator. An empty separator yields Unicode scalar pieces. |
| `split_whitespace(value) -> Vec<str>` | Splits on runs of ASCII whitespace. |
| `join(parts, separator) -> str` | Concatenates with separators between parts. |
| `replace(value, from, to) -> str` | Replaces non-overlapping occurrences. An empty `from` leaves the value unchanged. |
| `rfind(value, needle) -> Option<i64>` | Last occurrence; an empty needle returns `None`. |
| `find_all(value, needle) -> Vec<i64>` | Non-overlapping occurrence offsets; an empty needle returns an empty vector. |
| `repeat(value, count) -> Option<str>` | Repetition; `None` for a negative count. |
| `to_ascii_upper`, `to_ascii_lower` | ASCII-only case conversion; other bytes are unchanged. |
| `reverse(value) -> str` | Reverses Unicode scalar values, preserving UTF-8 boundaries. |
| `char_count(value) -> i64` | Counts Unicode scalar values. |
| `parse_i64(value) -> Option<i64>` | Strict full-string signed decimal parse, including `i64::MIN`. |
| `parse_bool(value) -> Option<bool>` | Accepts exactly `"true"` or `"false"`. |
| `is_empty(value) -> bool` | Whether the byte length is zero. |
| `to_string(value: i64) -> str` | Locale-independent decimal formatting. |
| `to_string_radix(value, radix) -> Option<str>` | Radix 2–36 with lowercase digits; `None` for an invalid radix. Supports `i64::MIN`. |
| `to_string_f64`, `to_string_f32` | Floating-point formatting using the same precision as `print_f64` and `print_f32`. |
| `to_string_bool(value) -> str` | `"true"` or `"false"`. |
| `is_valid_utf8(value) -> bool` | UTF-8 validation. |

String APIs use byte offsets, not character counts. Slicing copies the selected
range into a new NUL-terminated allocation; existing strings remain immutable.
`\0` cannot appear in any Vaca string.

## `std::vec`

`Vec<T>` keeps its shared-handle semantics: copies and `const` bindings alias
the same contents. The library adds:

| Function | Behavior |
|---|---|
| `vec_get(values, index) -> Option<T>` | Bounds-checked copy. |
| `vec_set(values, index, value) -> bool` | Replaces an existing element. |
| `vec_pop(values) -> Option<T>` | Removes and returns the last element. |
| `vec_clear(values) -> unit` | Retains capacity and sets the length to zero. |
| `vec_reserve(values, additional) -> unit` | Ensures room for `additional` more elements without changing the length. Negative and overflowing requests exit with status 1. Growth may move existing elements. |
| `vec_insert(values, index, value) -> bool` | Inserts at `0..=len`. |
| `vec_remove(values, index) -> Option<T>` | Removes and shifts the suffix. |
| `vec_contains`, `vec_index_of` | Search using `std::cmp::Eq`. |
| `vec_reverse(values) -> unit` | Reverses in place. |
| `vec_extend(values, other) -> unit` | Appends copies of the other vector's elements. |
| `vec_clone(values) -> Vec<T>` | Creates a new vector with the same element handles. |
| `vec_first`, `vec_last` | Return `Option<T>` for the selected end. |
| `vec_is_empty(values) -> bool` | Whether the length is zero. |
| `vec_fill(values, value) -> unit` | Replaces every existing element; empty vectors are unchanged. |
| `vec_binary_search<T: Ord>(values, value) -> Option<i64>` | Searches an ascending vector and returns any matching index. |
| `vec_swap(values, left, right) -> unit` | Swaps two existing elements; invalid indexes trap. |
| `vec_sort_by(values, compare) -> unit` | In-place unstable heapsort with `fn(T, T) -> i64`. |
| `vec_sort<T: Ord>(values) -> unit` | In-place sort through `std::cmp::Ord`. |

`vec_sort_by` is not stable; equal elements may reorder. The comparator must be
consistent and must not mutate the vector being sorted. Structural changes
through an alias can invalidate raw element pointers. `vec_binary_search`
assumes the vector was sorted with the same `Ord` ordering and does not report
an insertion point.

`for value in vector` still starts with the length at loop entry, so appends do
not extend the iteration. Clear, pop, and remove are observed between
iterations: shrinking can end the loop early.

## `std::math`

Integer helpers are `abs`, `min`, `max`, `gcd`, `lcm`, `clamp`, `sign`,
`is_even`, `div_euclid`, `rem_euclid`, and `pow_i64`.

- `abs(i64::MIN)`, `gcd(i64::MIN, 0)`, `lcm` overflow, and `pow_i64` overflow
  follow the normal signed-overflow trap.
- `div_euclid` and `rem_euclid` use a non-negative remainder.
- `pow_i64` requires a non-negative exponent; `0^0` is 1.
- `clamp` requires `low <= high` and exits 1 for invalid bounds.

The module also exposes `I64_MIN`, `I64_MAX`, `PI`, and `E` as constants.

Numeric conversions are:

| Function | Behavior |
|---|---|
| `to_f64(value: i64) -> f64` | Signed integer conversion; values beyond 2^53 may round. |
| `to_f32(value: i64) -> f32` | Signed integer conversion; values may round. |
| `to_i64(value: f64) -> i64` | Truncates toward zero; NaN, infinities, and out-of-range values exit 1. |
| `to_i64_lossy(value: f64) -> i64` | Truncates toward zero; NaN becomes 0 and out-of-range values saturate. |

Floating-point helpers come in `f64` and `_f32` forms:

- `sqrt`, `pow`, `floor`, `ceil`, `round`, `trunc`
- `exp`, `ln`, `log2`, `log10`
- `sin`, `cos`, `tan`, `atan2`
- `hypot`, `copysign`
- `abs_f64`, `abs_f32`
- `min_f64`, `min_f32`, `max_f64`, `max_f32`

`atan2(y, x)` and `hypot(x, y)` follow the usual argument order. The scalar
functions use LLVM floating-point intrinsics; `hypot` uses a scaled `sqrt` form
to avoid intermediate overflow. `min`/`max` variants return the right operand
when the comparison is false, so NaN behavior follows ordinary Vaca
comparisons. `std::math::min` and `max` remain `i64`-only; use
`std::cmp::min_of`/`max_of` for other `Ord` types.

Floats deliberately have no `Eq` or `Ord` implementation because NaN breaks
their laws. Use `vec_sort_by` with a float-aware comparator when ordering floats.

## `std::cmp`

`std::cmp::Eq`, `std::cmp::Ord`, and `std::hash::Hash` are ordinary Vaca traits.
Implementations exist for `i64`, `bool`, and `str`; `Ord` also covers `bool`.
`Eq` and `Hash` cover `Option<T>` and `Vec<T>` when their element types implement
the corresponding trait, so composite map and set keys work. `min_of` and
`max_of` are generic over `Ord`.

## `std::io`, `std::fs`, and `std::process`

`std::io::IoError` has `Open`, `Read`, `Write`, `InvalidText`, and `Path`
variants.

| Function | Behavior |
|---|---|
| `io::read_line() -> Result<Option<str>, IoError>` | Reads one line, strips LF and CRLF, returns `Ok(None)` at clean EOF. Blank lines are `Ok(Some(""))`. Embedded NUL and invalid UTF-8 report `InvalidText`. |
| `io::read_to_string() -> Result<str, IoError>` | Reads all of stdin. Embedded NUL and invalid UTF-8 report `InvalidText`. |
| `io::write_err(value) -> Result<unit, IoError>` | Writes a string to stderr without adding a newline. |
| `io::flush() -> Result<unit, IoError>` | Flushes stdout. |
| `fs::read_to_string(path) -> Result<str, IoError>` | Reads a complete regular file and rejects NUL or invalid UTF-8. |
| `fs::write_string(path, contents) -> Result<unit, IoError>` | Replaces the destination. A write or close failure can leave partial output. |
| `fs::append_string(path, contents) -> Result<unit, IoError>` | Appends, creating the file if needed. A write or close failure can leave partial output without reporting how many bytes were written, so a blind retry may duplicate data. |
| `fs::exists(path) -> bool` | Whether the path is accessible for existence checking. |
| `fs::remove_file(path) -> Result<unit, IoError>` | Removes a file or symbolic link; use `remove_dir` for directories. |
| `fs::rename(from, to) -> Result<unit, IoError>` | Renames or moves a path. |
| `fs::create_dir(path) -> Result<unit, IoError>` | Creates one directory, non-recursively. |
| `fs::remove_dir(path) -> Result<unit, IoError>` | Removes an empty directory. |
| `fs::read_dir(path) -> Result<Vec<str>, IoError>` | Returns direct child names, excluding `.` and `..`, in unspecified order. Non-UTF-8 names report `InvalidText`. |
| `process::exit(code) -> unit` | Exits with the low eight bits of `code`, matching a return from `main`. |

The line reader uses the same C stdin stream as `read_i64()`, so the two can be
mixed. `read_to_string` consumes stdin through EOF. The file helpers do not
retain handles after they return; each call opens, uses, and closes the file
before reporting success or failure. Vaca has no finalizers or destructors, so
native resources obtained through C FFI must be released by explicit calls. See
[Resource lifetime and finalizers](usage.md#resource-lifetime-and-finalizers).

## `std::env`

`std::env::args() -> Result<Vec<str>, ArgsError>` returns the complete process
argument vector, including `argv[0]`. `ArgsError` has an `index` field that
identifies the first argument that is not valid UTF-8. `var(name)` reads an
environment variable and returns `None` when it is missing or not valid UTF-8.
`current_dir()` returns the process working directory.

Runtime arguments can be passed through `--run`:

```sh
vacac app.vca --run -- alpha "two words"
```

Arguments after the separator are forwarded unchanged as operating-system
strings. Without `--run`, program arguments are rejected.

## `std::time` and `std::random`

| Function | Behavior |
|---|---|
| `time::monotonic_millis() -> i64` | Monotonic millisecond clock. |
| `time::sleep_millis(milliseconds) -> unit` | Sleeps for at least the requested duration; non-positive values return immediately. |
| `random::next_i64() -> i64` | Non-cryptographic pseudo-random value. |
| `random::range(low, high) -> i64` | Half-open `[low, high)`; exits 1 when the range is empty or overflows. |

The random module is suitable for simulations, sampling, and tests, not for
cryptographic keys or security-sensitive tokens.

## `std::debug`

| Function | Behavior |
|---|---|
| `debug::assert(condition) -> unit` | Exits 1 with a message when the condition is false. |
| `debug::assert_eq(left, right) -> unit` | Exits 1 when `Eq::eq` reports false. |
| `debug::panic(message) -> unit` | Writes `panic: <message>` to stderr and exits 1. |

Assertions report to stderr and are ordinary library calls, not compiler or
runtime guarantees.

## Traits and `std::collections`

`std::cmp::Eq`, `std::cmp::Ord`, and `std::hash::Hash` are ordinary Vaca traits
with implementations for primitive types. `Eq::eq` and `Ord::compare` return a
boolean or a negative/zero/positive ordering; `Hash::hash` returns `i64`.
Hash equality is required for equal keys: values that compare equal must hash
the same, and both operations must remain stable while a key is stored.

`std::collections::HashMap<K: Eq + Hash, V>` is an open-addressed map backed by
a shared vector handle. Its fields are private to the standard library. Lookups,
replacement, and removal return `Option<V>` where applicable:

```vaca
use std::collections::{HashMap, hash_map_get, hash_map_insert, hash_map_new};

fn main() -> i64 {
    let map: HashMap<str, i64> = hash_map_new();
    hash_map_insert(map, "answer", 41);
    hash_map_insert(map, "answer", 42);
    match hash_map_get(map, "answer") {
        Some(value) => { value - 42 },
        None => { 1 },
    }
}
```

Available functions are `hash_map_new`, `hash_map_len`, `hash_map_get`,
`hash_map_contains_key`, `hash_map_insert`, `hash_map_remove`, `hash_map_keys`,
`hash_map_values`, `hash_map_entries`, `hash_map_clear`, and
`hash_map_is_empty`. Capacity starts at eight slots and grows by doubling before
occupied entries reach a three-quarter load factor. Removal uses a tombstone so
later keys in the same probe chain remain reachable. Tombstones share that probe
budget: before a new key would exceed it, tombstones are compacted at the same
capacity unless growth is already required. Clear retains capacity. Traversal
order is unspecified.

`HashSet<K: Eq + Hash>` is backed by a `HashMap<K, bool>` rather than using
`unit` as a value. Functions are `hash_set_new`, `hash_set_insert`,
`hash_set_contains`, `hash_set_remove`, `hash_set_len`, `hash_set_is_empty`,
`hash_set_clear`, and `hash_set_values`. Insert and remove return whether the
set changed.

`Deque<T>` supports both stack and queue use. It stores elements in a growable
ring buffer with shared head and length metadata. Functions are `deque_new`,
`deque_len`, `deque_is_empty`, `deque_push_back`, `deque_push_front`,
`deque_pop_back`, `deque_pop_front`, `deque_get`, and `deque_clear`. Use back
push/pop for a stack and back push/front pop for a queue. End operations do not
shift the stored elements; clear releases the elements but retains ring
capacity.

## `std::task`

`std::task` drives cooperative futures on the current Vaca executor thread.

| Function | Behavior |
|---|---|
| `task::spawn<T>(future: Future<T>) -> Future<T>` | Schedule a cold future and return an alias to it. |
| `task::block_on<T>(future: Future<T>) -> T` | Run the future and all spawned work to completion; intended for synchronous `main`. |
| `task::yield_now() -> Future<unit>` | Await to requeue the current coroutine behind other ready tasks. |
| `task::sleep_millis(milliseconds: i64) -> Future<unit>` | Await a monotonic timer without blocking other coroutines. |

Each future body executes at most once and repeated awaits return its cached
result. `block_on` uses structured shutdown, so spawned tasks finish before it
returns and before collector finalization. See
[Async functions and tasks](language/async-and-tasks.md).

## `std::gc`

`std::gc` exposes the precise collector to Vaca code. These functions are safe
to call in both GC modes; with `--gc=off` the queries report the legacy
leak-until-exit mode.

| Function | Behavior |
|---|---|
| `gc::is_precise() -> bool` | Whether the program uses the precise tracing collector. |
| `gc::collect() -> unit` | Runs a collection immediately. A no-op with `--gc=off`. |
| `gc::stats() -> GcStats` | Snapshots the collector counters. |

`GcStats` fields are `live_bytes`, `object_count`, `allocations`, `growths`,
`collections`, `reclaimed`, `peak_bytes`, `pause_nanoseconds`,
`max_pause_nanoseconds`, `minor_collections`, `major_collections`,
`promoted_objects`, `remembered_slots`, `young_bytes`, `old_bytes`,
`incremental_slices`, `address_index_builds`, and `base_index_builds`.
`live_bytes` and `object_count` describe the current managed heap.
`young_bytes` and `old_bytes` split it by generation, and `remembered_slots`
is the current old-to-young barrier table size. The other counters are
process-lifetime totals; the time fields are wall-clock nanoseconds spent
inside collections, not mutator time. `address_index_builds` and
`base_index_builds` count lazily built lookup indexes and are intended for
performance diagnostics.

```vaca
use std::gc;

fn main() -> i64 {
    if !gc::is_precise() { return 0; }
    let before = gc::stats();
    let text = "temporary:" + "value";
    text = "";
    gc::collect();
    print_i64(gc::stats().object_count - before.object_count);
    0
}
```

## `std::thread` and `std::sync`

`thread::spawn(function)` runs a zero-parameter function on a new registered
Vaca OS thread and returns `Thread<T>`. `thread::join(handle)` waits and returns
the memoized result; copied handles and repeated/concurrent joins are valid.
`thread::yield_now()` yields the current OS time slice. Dropping handles does not
cancel work, and normal process shutdown drains running threads before GC
finalization. See [Vaca threads and synchronization](language/threads.md) for
result-type restrictions, managed sharing, shutdown, and executor-local futures.

`sync::mutex_new()` creates a copyable native mutex handle.
`sync::with_lock(mutex, callback)` runs a callback while holding the lock and
returns its result. Use it for compound application-level invariants; individual
managed vector, closure-environment, and mutable-global operations are guarded
separately in thread-using programs. Fatal runtime traps terminate the process,
so mutexes are not poisoned.

## Loading and emitted code

The standard-library sources are compiled into the `vacac` binary. Loading them
only makes their names available: after name resolution, functions, impls, and
constants that cannot be reached from user declarations are removed before
semantic analysis and specialization. Native helper functions are emitted only
for library modules that survive that pass. A program that does not use the
library therefore has the same generic-instance budget and IR surface as before
the standard library existed.

`vacac` links an embedded object built from the small native support file
`runtime/stdlib.c` into executable and `--run` builds that use directory, clock,
sleeping, random, or simple path/environment helpers, in both GC modes. Precise
builds also link the embedded object built from `runtime/gc.c`. Every executable
links `runtime/concurrency.c` for task initialization/shutdown and pthread
support, plus `runtime/threads.c` for Vaca thread and managed-synchronization
support; async programs additionally use cooperative executors and the native
worker pool. The sources are precompiled by `build.rs` when `vacac` itself is
built. When relinking an emitted object yourself, include the corresponding
runtime sources; see
[Linking](usage.md#linking-native-code).

---

## C FFI


Vaca can call native C functions through declarations such as:

```vaca
extern "C" fn labs(value: i64) -> i64;
extern "C" fn native_label() -> str;
extern "C" fn native_fill(label: str, out: *mut i64) -> i64;
```

The C symbol is the declared function name. The following types cross the boundary:

| Vaca type | C representation |
|---|---|
| `i64` | `int64_t` |
| `f32` | `float` |
| `f64` | `double` |
| `str` | `const char *` to non-null, NUL-terminated UTF-8 bytes |
| `*const T`, `*mut T` | Native object pointer; Vaca still checks the pointee type and mutability |
| `unit` | `void`, return only |

Raw pointers may target nested pointers and other legal raw-pointer pointees. Safe references, booleans, tuples, fixed arrays, vectors, structs, enums, function values, and variadic functions are not extern types.

## Strings

A `str` argument is passed as a pointer to its existing bytes. Vaca does not copy the string or transfer ownership; C must not modify or free it. String literals live until process exit. With precise GC, a concatenation result remains alive while Vaca keeps it reachable; in legacy `--gc=off` mode, concatenation results also live until process exit. Native code that retains the bytes after the call must pin the containing allocation, as described below.

A `str` result is treated as a borrowed, NUL-terminated C string. The returned buffer must remain readable and unchanged for as long as Vaca uses the string; static immutable storage is the simplest choice. Vaca copies no bytes and cannot validate a foreign pointer beyond a `NULL` check. A `NULL` direct `str` result is a fatal runtime error (process status 1) so a null pointer is never observed as a Vaca `str`. Raw-pointer results may be null and should be compared with typed null.

`*mut str` is a pointer to a writable **string slot** (`const char **`), not a pointer to writable string bytes. C may replace the slot with a valid borrowed string pointer. For nullable C-string APIs, prefer a C shim that returns a status and writes a valid string into a `*mut str` out slot only on success.

## Raw pointers

Raw pointers can be passed and returned directly. Type and mutability must match exactly; there is no implicit const/mut conversion, and a C pointer cannot become a safe reference. Use typed null in Vaca:

```vaca
const missing = native_lookup();
if missing == null::<*const Item>() {
    return 1;
}
```

Form pointers to local or global storage with `&raw const place` or `&raw mut place`, including struct fields, fixed-array elements, and vector elements. Vector element pointers point into the vector's current backing storage. A later `vec_push` through any alias may relocate that storage, so reacquire the pointer afterward and never let C retain it beyond the storage's lifetime.

Dereferencing a raw pointer, including one returned by C, has **no runtime validity, lifetime, or alignment check**. Vaca's struct, enum, vector, and closure layouts are not a promised C ABI. Pass scalar subplaces when C needs typed access, and use pointers to other Vaca values only as opaque handles.

## Native async jobs

Declare a worker callback with the explicit `async_native` modifier:

```vaca
use std::task;

async_native extern "C" fn parallel_double(value: i64) -> i64;

async fn run() -> i64 {
    const first = parallel_double(20);
    const second = parallel_double(21);
    await first + await second - 82
}

fn main() -> i64 { task::block_on(run()) }
```

Calling an `async_native` declaration returns `NativeTask<T>` rather than invoking
C synchronously. Awaiting it is valid only in an async function; the executor
parks the task until the callback completes and wakes it through the native
completion signal. Repeated awaits return a memoized result. A nonzero callback
status, missing result, or wrong result size terminates the process with status
1. Worker threads are created lazily on the first native job submission.

Parameters may be `i64`, `f32`, `f64`, or `bool`; results may also be `unit`.
There are at most eight parameters. Managed strings, vectors, aggregates,
references, raw pointers, closures, futures, and weak handles cannot cross this
boundary. The Vaca side packs arguments in declaration order into a packed C
struct and the runtime copies those bytes before submission returns. The C
symbol must have this worker-callback signature, **not** the ordinary scalar FFI
signature:

```c
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct __attribute__((packed)) {
    int64_t value;
} DoubleInput;

void *parallel_double(const void *input, size_t input_size,
                      size_t *output_size, int *status) {
    if (input_size != sizeof(DoubleInput)) {
        *status = 2;
        return NULL;
    }
    DoubleInput *output = malloc(sizeof(*output));
    if (output == NULL) {
        *status = 3;
        return NULL;
    }
    output->value = ((const DoubleInput *)input)->value * 2;
    *output_size = sizeof(*output);
    *status = 0;
    return output;
}
```

Multiple parameters form one `__attribute__((packed))` struct in declaration
order. A non-unit result is a `malloc`-allocated buffer containing exactly the
result scalar in its native representation (`int64_t`, `float`, `double`, or
`bool`/`_Bool`), with the corresponding byte size. A unit result returns `NULL`.
The runtime owns returned output after the callback returns and frees it unless
Vaca first takes ownership while materializing the result. Set `*status` to zero
on success and nonzero on failure.

The callback executes on a native worker thread. It must eventually return and
must not enter Vaca, call Vaca/GC/task APIs, access Vaca managed storage or
globals, or retain its input pointer. Additional native shared state needs its
own synchronization. `NativeTask<T>` handles are executor-local and are not a
general `Send` type. Link callback objects normally with `--link-object`; the
compiler supplies the worker runtime and pthread link flags.

## Precise GC

With the default precise collector (also selectable with `--gc=precise`),
managed allocations stay at fixed addresses. The compiler
keeps typed string and pointer arguments live for a synchronous C call, even if
the call synchronously reenters Vaca on the same thread. A typed string or raw
pointer into the managed heap keeps its containing allocation alive. The collector
does not scan native storage or follow arbitrary raw pointers into it. Foreign
string results outside the heap are still borrowed from C; C owns their lifetime.

Rebuilding an existing native integration with the default precise mode changes
its retention contract: any managed address kept after a call must be pinned or
covered by a registered root, even if an older leak-until-exit build allowed the
native code to retain it without those hooks. The native source can keep
compiling unchanged, so this is a silent migration risk. Non-moving allocation
keeps an address numerically stable but does not keep the allocation alive; once
the collector reclaims it, later native reads or writes through the old address
are invalid and its storage can be reused.

Native code that retains a managed address after the call can pin it before
returning and unpin it when done. The public C-side declarations ship in
[`runtime/vaca_gc.h`](../runtime/vaca_gc.h), which is C11- and C++-compatible:

```c
#include "vaca_gc.h"

#include <stddef.h>

static const char *held;

void retain(const char *text) {
    held = text;
    vaca_gc_pin(held);
}

void release(void) {
    vaca_gc_unpin(held);
    held = NULL;
}
```

Compile native code against the header from the same `vacac` release that
builds the executable, for example:

```sh
cc -std=c11 -I /path/to/vacac/runtime -c support.c -o support.o
```

A C-owned struct or array that holds several managed pointers can register a
root scanner instead of pinning each field:

```c
#include "vaca_gc.h"

#include <stddef.h>

typedef struct {
    const char *name;
    const void *vector;
} Holder;

static Holder holder;
static vaca_gc_root *holder_root;

static void scan_holder(const void *address) {
    const Holder *value = (const Holder *)address;
    vaca_gc_mark_address(value->name);
    vaca_gc_mark_address(value->vector);
}

void hold(const char *name, const void *vector) {
    holder.name = name;
    holder.vector = vector;
    /* A null handle is a no-op, so the first call is safe and repeated calls
       replace the earlier registration instead of stacking a second root. */
    vaca_gc_root_unregister(holder_root);
    holder_root = vaca_gc_root_register(&holder, scan_holder);
}

void release(void) {
    vaca_gc_root_unregister(holder_root);
    holder_root = NULL;
}
```

The scanner runs during every collection with the address passed to
`vaca_gc_root_register`, on whichever registered Vaca thread performs that
collection. It must mark each managed field with `vaca_gc_mark_address`, which
accepts either a base or an interior managed address, and it must not allocate,
trigger a collection, enter Vaca, or register or unregister roots. Keep the
registered address and callback valid until
`vaca_gc_root_unregister` is called, and unregister before freeing the C
storage. Passing a null handle is a no-op, so a release path may run before the
first registration and re-registration may drop the previous handle. A
registered root keeps its marked allocations reachable while it
remains registered; it does not pin them permanently. The ordinary single-field
pin/unpin hooks remain appropriate for short-lived native references.

Native code that writes a managed pointer into a managed object's payload must
notify the generational barrier with `vaca_gc_write_barrier(address)`, where
`address` is any address inside the containing object. Writes into C-owned
storage covered by a registered root scanner do not need this call because the
registered scanner sees the new fields directly. A native helper that keeps a
managed buffer only in its own stack storage while it may allocate should push
the slot with `vaca_gc_push_root(&buffer)` and pop it with
`vaca_gc_pop_root()` before returning. This keeps the buffer reachable across
an incremental major cycle, not just across the allocation that grows it.

The header declares `void vaca_gc_pin(const void *address);`,
`void vaca_gc_unpin(const void *address);`, `void vaca_gc_collect(void);`,
`int64_t vaca_gc_stat(int64_t field);`,
`vaca_gc_root *vaca_gc_root_register(const void *address, vaca_gc_scan_fn scan);`,
`void vaca_gc_root_unregister(vaca_gc_root *root);`,
`void vaca_gc_mark_address(const void *address);`,
`void vaca_gc_push_root(const void **slot);`, `void vaca_gc_pop_root(void);`, and
`void vaca_gc_write_barrier(const void *address);`. These symbols exist only in
precise-GC executables; a `--gc=off` build does not link them. Changing only
the Vaca compiler flag to `--gc=off` is not a complete rollback: the legacy
link omits the runtime that supplies these symbols. Rebuild the native
integration in a legacy-compatible form, or use a previously built legacy
executable, before switching back. Pin, unpin, and root registration calls must
be balanced and must run on registered Vaca mutator threads, never on an
`async_native` worker or an independently created native thread.
`vaca_gc_collect` may run while native code holds a pinned address or registered
root and uses the same restriction. Native root push/pop scopes must also remain
balanced on their owning Vaca thread. Do not mix headers, object files, or a
runtime from different compiler versions.

Pins, registered roots, temporary `vaca_gc_push_root` slots, and raw pointers
remain valid across generational and incremental cycles because the heap never
moves. A minor collection ignores unreachable old objects and promotes young
survivors in place; an incremental major marks and sweeps in bounded slices
between allocations.

Pinning keeps the containing managed allocation and its traced contents alive.
For a vector element it pins the current backing storage. Small vectors whose
elements are at most 32 bytes keep their first elements inline in the vector
header; wider elements use the base header. If growth moves such a vector to a
heap buffer or truncation drops slots while an inline element is pinned, the
old inline generation remains identical and traced until the last inline pin is
released. A saved pointer never follows the vector into its new buffer, so
reacquire element addresses after growth.
The collector recognizes both base and interior managed addresses. It traces
strings, vectors, closure environments, and managed values nested in structs,
tuples, fixed arrays, and active enum payloads. It does not scan native storage
or follow arbitrary raw pointers into it. Pinning has no effect on stack
addresses, literals, or native allocations. Raw pointers to Vaca locals are valid
only while their lexical storage is live. Native code must release its own
resources, must not free or directly resize Vaca-managed storage, and must finish
using pinned addresses before Vaca exits. A pin prevents collection while Vaca
runs; it does not extend the allocation into process teardown. By default Vaca
leaves the managed heap for the OS to reclaim instead of draining it at process
exit. A build with `--gc-finalize`, or a run with GC diagnostics enabled,
drains before libc `atexit` handlers run. Native cleanup must not rely on
managed addresses surviving or being freed in an `atexit` handler; finish it
before Vaca shuts down. Unwinding across Vaca frames (e.g. with `longjmp`) and
reentry from an independent native thread are unsupported. Reentry from C on
another registered Vaca thread is supported only when that thread entered C
synchronously itself; the collector stops or blocks all other mutators during
root scanning. See [Threading and root frames](usage.md#threading-and-root-frames).

`VACA_GC_STAT_LIVE_BYTES` reports live object footprints after size-class
rounding, including object headers; it does not include free slots retained by
the allocator's slabs. The field constants are declared in `vaca_gc.h`:
`VACA_GC_STAT_LIVE_BYTES`, `VACA_GC_STAT_OBJECT_COUNT`,
`VACA_GC_STAT_ALLOCATIONS`, `VACA_GC_STAT_GROWTHS`,
`VACA_GC_STAT_COLLECTIONS`, `VACA_GC_STAT_RECLAIMED`,
`VACA_GC_STAT_PEAK_BYTES`, `VACA_GC_STAT_PAUSE_NANOSECONDS`, and
`VACA_GC_STAT_MAX_PAUSE_NANOSECONDS`. Unknown fields return zero. The same
counters are available to Vaca through `std::gc::stats()`.

## Linking native code

For native object files or libraries, pass repeatable linker inputs while building or running:

```sh
vacac app.vca --link-object support.o --link-search ./lib --link-lib support -o app
vacac app.vca --run --link-lib m
```

`--link-object <path>`, `--link-search <directory>`, and `--link-lib <name>` are available for executable and `--run` modes only; they are not used by `--check` or `--emit-llvm`. See [Using the compiler](usage.md#linking-native-code) for the full CLI description.

[`examples/c_ffi.vca`](../examples/c_ffi.vca) calls the C standard library's `labs()` and `atol()` functions.

---

## Diagnostics


## Parser recovery

When parsing fails, the compiler attempts to recover at top-level declaration boundaries and within function bodies and match arms, reporting further syntax errors from later declarations, statements, and arms where possible. Recovery is best-effort: malformed declarations or nested constructs may be skipped, and any parser or module-loading diagnostics stop compilation before semantic checking and code generation.

Recovery reports multiple diagnostics where possible in recovery order, not necessarily source order.

## Source locations

Diagnostics use one-based source line and column numbers. Columns count Unicode scalar values (a tab is one source column); human-readable excerpts expand tabs to four-column stops and align carets using the same scalar-value convention. Messages name a whole character rather than a single UTF-8 byte, so an unexpected `λ` or `€` is reported verbatim and control characters are escaped as `\u{7}`.

## Hints, notes, and fix-its

A diagnostic may carry related notes and suggestions. Notes explain the primary error or point at a related declaration, which may live in another file. Suggestions are either plain help or a concrete edit.

```text
vacac: main.vca:3:5: expected `;`, found `return`
 3 |     return value;
   |     ^^^^^^
help: insert `;` after this binding
  --> main.vca:2:18
 2 |     let value = 1
   |                  ^
```

Fix-its are never applied automatically. The compiler prints an edit only when the target is a project file read from disk, its path survives UTF-8, and the expected source text still matches the snapshot the diagnostic was produced from. Otherwise the suggestion degrades to a plain help message. Edits use one-based Unicode scalar columns like every other span; an insertion has `column == end_column`.

Current fix-its cover a missing semicolon after a complete binding, global initializer, or import; changing a `let` reference binding to `const`; and a unique close misspelling of a struct literal field.

## JSON diagnostics

JSON diagnostics always contain `severity`, `file`, `line`, `column`, `end_column`, and `message`; unavailable file or location values are `null`. `notes` and `suggestions` arrays are present only when nonempty. Pass `--json` to render errors as JSON.

A note has a `message` and, when it has a location, a `location` object with `file`, `line`, `column`, and `end_column`. A help suggestion has only a `message`. A fix-it adds `applicability` and an `edit` object:

```json
{
  "severity": "error",
  "file": "main.vca",
  "line": 3,
  "column": 5,
  "end_column": 11,
  "message": "expected `;`, found `return`",
  "suggestions": [
    {
      "message": "insert `;` after this binding",
      "applicability": "machine_applicable",
      "edit": {
        "file": "main.vca",
        "line": 2,
        "column": 18,
        "end_column": 18,
        "expected": "",
        "replacement": ";"
      }
    }
  ]
}
```

A cross-file note adds a location naming the other source, for example `{"message":"declared here without `pub`","location":{"file":"math.vca","line":1,"column":1,"end_column":3}}`.

`applicability` is `machine_applicable` for an unambiguous local correction and `maybe_incorrect` when the edit is plausible but the user may have intended something else. The edit range is half-open and zero-width when `column == end_column`. Tools must apply an edit only to the exact source version that produced the diagnostic: `expected` detects a stale replacement but an empty `expected` cannot detect a stale insertion point on its own.

---

## Verification checklist for agents

1. Match required signatures: `fn main() -> i64`, explicit parameter/result
   types, `-> unit` where no value is returned.
2. Prefer simple, readable Vaca; avoid Rust-only features (`mut`, `&str`, `impl`
   methods, `dyn`, `?` on mismatched error types, `..=`, compound assignment).
3. Import standard-library items with `use std::module::{...};`.
4. Check with `vacac file.vca --check`; fix all diagnostics.
5. Run with `vacac file.vca --run` (test both GC modes for FFI code).
6. For module projects, pass the root `main.vca` path.

## Common mistakes

- Naming a local twice in the same scope; missing `;` after a statement.
- Mixing `i64`/`f32`/`f64` without explicit conversion.
- Using `+=`, `++`, `mut`, `dyn`, method syntax, or `..=` ranges.
- `if` without `else` or with mismatched branch types.
- `match` missing wildcard for integer/float, or missing enum/bool variants.
- Missing type annotation on `vec_new()` or empty array literal.
- Borrowing `&mut` into `let` instead of `const`, or storing/capturing refs.
- Using unit as parameter/field/element.
- Partial turbofish or >512 generic instances.
- Assuming `Vec` copies deeply or compares element-wise (vectors alias).

---

*Generated from vacac docs on 2027-01-02. Regenerate with `scripts/generate-skill.sh`.*
