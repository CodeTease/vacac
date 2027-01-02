# Using the compiler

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
