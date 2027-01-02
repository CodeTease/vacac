# TODO

## Language features

* [x] Define and test signed `i64` overflow semantics: addition, subtraction, multiplication, and negation trap at runtime; the minimum literal remains valid.
* [x] Scalar `f32` / `f64` support, including suffixed literals, arithmetic, comparisons, functions, and printing.
* [x] Floating-point values in arrays, vectors, structs, enums, and match patterns.
* [x] User-defined generics / parametric polymorphism for functions, structs, and enums (monomorphized functions, structs, and enums; inferred arguments, full explicit turbofish arguments, and inline trait bounds).
* [x] Non-capturing lambdas and first-class function values (locals, parameters, returns, indirect calls, and function types).
* [x] Capturing closures with immutable by-value environments that precise GC reclaims when unreachable and `--gc=off` retains until process exit.
* [x] Function values and captured closures in fixed arrays and vectors.
* [x] Global and module-level constants or variables (compile-time initializers, static storage, qualified module access).
* [x] Module imports and aliases with `use path::name [as alias];`, including collision, privacy, and parser-recovery checks across functions, globals, types, traits, and variants.
* [x] Destructuring patterns for structs, arrays, and tuples; tuple types and values.
* [x] Make `unit` a zero-sized value with a `()` literal, locals, generic arguments, and enum payloads, enabling `Result<unit, E>` and `?` for fallible side-effect-only operations.
* [x] Typed raw pointers (`*const T` / `*mut T`) with explicit raw address-taking and dereference; restricted lexical `&mut T` borrows.
* [x] Bounded named lifetimes and safe-reference borrowing (shared references can be returned from matching shared-reference parameters and propagated through direct named-function calls, local aliases, reborrows, function values, lambdas, aggregates, vectors, and `if`/`match` joins; local loans use non-lexical last-use tracking; function-value capture effects keep parameter captures loaned and reject block-local escapes).
* [x] Scalar external C FFI declarations and calls (`i64`, `f32`, `f64`, and `unit` returns), with native linker inputs for executables and `--run`.
* [x] Interfaces / traits / protocols.
* [x] Default function bodies in traits, including inherited body specialization, visibility, and static-dispatch tests.
* [x] Generic traits and generic trait functions, including inference, coherence, visibility, and specialization-limit coverage.
* [x] Persistent mutable owned closure captures, with closure aliases sharing environment state and separately created closures remaining independent.
* [x] Unit-producing statement matches that skip result PHI construction.
* [x] Generalized aggregate and nested matching with multiple dispatch arms, nested variant and scalar patterns, and exhaustive/unreachable-arm analysis.
* [x] Mutable-reference reborrowing and named-lifetime returns, preserving overlap and local-escape checks.
* [x] Non-lexical lifetimes that end shared and mutable loans at last use across branches and loops.
* [ ] ~~Object-oriented features such as methods, classes, inheritance, and polymorphism.~~
* [ ] Macros and compile-time metaprogramming.

## Runtime and libraries

* [x] Practical raw-pointer and C-string interoperability: `str` and typed raw pointers in extern signatures, typed null pointers and pointer equality, and raw address-taking for aggregate and vector subplaces, with documented ABI and string-lifetime rules.
* [x] Automatic memory management (reference counting or garbage collection): the precise `--gc=precise` non-moving mark/sweep collector is the default and reclaims unreachable vectors, strings, closures, and managed aggregates, including cycles; `--gc=off` remains an explicit leak-until-exit legacy mode.
* [x] Standard library beyond the current built-ins: a shadowable `Option`/`Result` prelude and embedded `std` modules for strings, vectors, math, I/O, files, arguments, process exit, traits, and a hash map, with demand-driven loading.
* [x] Recoverable error handling with the built-in generic `Result<T, E>` prelude enum and postfix `?` propagation; runtime faults still terminate the process.
* [x] Cooperative async/await: cold generic `Future<T>` values, nonblocking `await`, FIFO spawning, timers, structured `task::block_on`, memoized results, and precise-GC scanning of suspended coroutine stacks. Native `async_native` jobs run C callbacks in parallel over copied scalar transport.
* [x] General Vaca threads / multithreading with safe managed-value sharing and a multi-mutator collector. `std::thread` provides registered POSIX Vaca threads with memoized managed join results, dropped-handle draining, and borrow/result boundary checks; guarded vector/closure/global operations preserve managed invariants, while `std::sync::with_lock` protects compound updates. Every Vaca thread has an independent async executor and future ownership is enforced. Native worker callbacks remain separate and cannot enter Vaca or access managed storage.

# Automatic memory management (Precise GC)

## Correctness and root coverage

* [x] Fix the stale interior-address index. A lazily built sorted index could miss allocations made after it was built, so `vaca_gc_pin`/`vaca_gc_unpin` on an interior pointer into newer storage could silently fail. The index is now updated on allocation and sweep, with a native interior-pin regression test that runs both with and without `VACA_GC_STRESS=1`.
* [x] Audit generated runtime helpers that keep managed buffers only in native stack slots across possible allocation (`vaca_std_read_line`, `vaca_std_fs_read`, `vaca_std_str_slice`, `vaca_std_i64_to_str`). The allocator contract now documents that growth passes and protects the previous allocation, and long lines/files are covered under stress at `-O0`/`-O3` and under Valgrind.
* [x] Lambda callees now root their environment parameter, so capture storage stays reachable independently of the caller's temporary roots and self-referential closures are safe.
* [x] Add root-liveness tests for statement, branch, match-arm, loop back-edge, and `break`/`continue` boundaries; assert dead objects are reclaimed while the program is still running, not only during the final drain.
* [x] Add a cycle test (for example a `Vec<fn() -> str>` whose closure captures that vector) and assert the cycle is reclaimed.
* [x] Cover mixed aggregate roots and inactive enum payloads: strings, vectors, closures, and raw pointers inside structs, tuples, arrays, and enums; verify dead payloads do not retain objects.
* [x] Add a same-thread native callback test that re-enters Vaca and allocates while native code holds a pinned pointer. `gc/ffi_pin_callback.vca` pins a managed string, drives a Vaca allocation function by symbol, forces collections from the reentered code and from native `vaca_gc_collect`, and asserts the pin survives at `-O0`/`-O3` with and without `VACA_GC_STRESS=1`; the heap is empty before exit.
* [x] Record `object_count` before the final drain so `objects_at_exit` reports the actual live set.

## Runtime API and diagnostics

* [x] Add a small `std::gc` module with `collect()`, `stats()`, and `is_precise()`, backed by compiler intrinsics. Explicit collection makes leak and cycle regressions testable without pressure loops.
* [x] Add more heap pacing controls alongside `VACA_GC_THRESHOLD`: `VACA_GC_GROWTH` sets allocation headroom as a percentage of the live heap, and `VACA_GC_MAX_HEAP` is a hard managed-byte cap. Invalid numeric GC settings now fail at startup with a diagnostic instead of being silently ignored, with pacing, hard-limit, and validation tests.
* [x] Improve OOM and metadata-failure diagnostics with requested size, live bytes, object count, and failure site; keep the exit clean-up path. Allocator, metadata-table, address-index, and native-root failures now report `site`, `requested_bytes`, `live_bytes`, and `objects`; deterministic C probes cover each path and assert the exit summary still drains the heap.
* [x] Publish `vaca_gc_collect()` for explicit native collections.
* [x] Add a native root-registration API (scanner callback or root handle) so C code can hold aggregates of managed pointers without pinning every field. `vaca_gc_root_register` returns a handle whose scanner marks fields with `vaca_gc_mark_address`; a C-held struct of strings and a vector is covered at `-O0`/`-O3` under `VACA_GC_STRESS=1`, and roots cannot be changed or allocated through while a collection is running.
* [x] Add an optional per-collection stats trace (live bytes/objects, reclaimed objects, reason, pause time) while keeping the one-line exit summary. `VACA_GC_TRACE` now writes a line per collection with `stress`, `budget`, `limit`, or `explicit` as the reason and live/reclaimed counts before and after; `VACA_GC_STATS` remains the single-line exit summary, and tests cover each reason plus line/summary consistency.

## Performance and scalability

* [x] Add a GC benchmark/regression harness for allocation throughput, live heap, peak RSS, and pause distribution at `-O0` and `-O3`; current coverage is correctness-only. `bench/run.py` validates five churn, aggregate, graph, vector-growth, and mixed workloads, records every metric, supports saved-baseline comparisons with tolerances, and runs a quick matrix in CI.
* [x] Shrink per-object overhead and add size-class/free-list allocation. The `Object` header plus the base table and interior-address treap are expensive for short strings. The object header is now 48 bytes, the intrusive mark-list link is replaced by a reusable mark stack, and small objects are rounded to aligned size classes, carved from 32 KiB slabs, and recycled through per-class free lists; a native probe covers class bounds and slot reuse. The base-address table and lazy interior-address treap are unchanged and remain a separate optimization. `bench/run.py` quick `-O3` runs improved churn, aggregate, and graph throughput by roughly a third to a half.
* [x] Avoid rebuilding the sorted interior-address index with `qsort` whenever it is needed; maintain it incrementally or use a structure with cheaper updates. Interior lookups now use a lazily built treap keyed by allocation base: allocation inserts, sweep erases, and nodes are recycled through a free list, so a collection never sorts or rebuilds the index. `gc/ffi_pin_churn.vca` covers interior pins across insertions, collections, and sweeps at `-O0`/`-O3` with and without `VACA_GC_STRESS=1`; the C failure probe covers index-node allocation failure.
* [x] Improve pacing. Adaptive growth (`VACA_GC_ADAPTIVE`, default on) scales the configured headroom up to four times its base after collections that reclaim at least a third of the heap, and decays it when almost nothing is reclaimed, so churn-heavy workloads no longer collect once per live-heap byte. `VACA_GC_SOFT_HEAP` adds an early `soft` collection trigger ahead of the existing hard `VACA_GC_MAX_HEAP` cap; the trace now reports the next budget and effective growth percentage, with deterministic pacing and soft-limit tests.
* [x] Evaluate a generational or incremental collector for short-lived strings and vectors, with the non-moving heap retained for pinned/raw-pointer allocations. Bound worst-case pause as a function of live-heap size. The precise heap now enables a logical nursery by default (`VACA_GC_GENERATIONAL=1`) with in-place promotion and slot-level remembered edges, plus an incremental major cycle (`VACA_GC_INCREMENTAL=1`) with bounded mark/sweep slices and resumable vector-buffer scans. Setting both `VACA_GC_GENERATIONAL=0` and `VACA_GC_INCREMENTAL=0` selects the legacy full-major path; `--gc=off` is unchanged.
* [x] Reduce root-frame bookkeeping: every GC-capable temporary creates a permanent entry alloca and root descriptor for the whole function. Released temporary slots now return to a per-type/per-scanner spare pool at statement and loop boundaries, and the store that reuses a slot happens before any later allocation can collect. `gc/root_reuse.vca` covers 32 sequential temporaries and a loop while asserting the live set, and the IR test pins the resulting frame shape at two temporary slots.
* [x] Avoid redundant root slots: `emit_expression` followed by `emit_indirect_call` roots the same callee twice; deduplicate roots where it is safe. `emit_indirect_call` now requires the caller to root the callee; the local-call shortcut roots its directly loaded closure, while call-value expressions rely on the existing `emit_expression` root. `gc/call_value.vca` and its IR test cover the callee-as-call-result case.

## Semantics and integration

* [x] Make precise GC the default; keep `--gc=off` as an explicit legacy mode and update README/docs/examples. The compiler, example runner, Rust test helpers, and fuzz runner all default to precise mode, while `--gc=off` remains the explicit leak-until-exit path. No `--gc=auto` mode was added, and `--gc=auto` is rejected as unsupported. This followed the expanded Valgrind/ASan mixed-workload matrix at `-O0` and `-O3`.
* [x] Define resource/finalizer semantics or state explicitly that none exist. Vaca has no finalizers, destructors, or automatic close hooks; the collector traces only compiler-managed allocations. `std::fs` opens and closes files within each call, and native resources obtained through C FFI must be released by explicit `close`/`destroy` calls. Cleanup at process exit is left to the operating system and is documented as termination behavior, not a language finalizer guarantee.
* [x] **Safe references in managed aggregates and weak references.** Shared references (`&T`) can be stored in structs, enums, tuples, fixed arrays, vectors, closure captures, and `'static` globals. Their scanners call `vaca_gc_mark_address`, and aggregate borrows are tracked through NLL. `Weak<T>` handles for `Vec<T>` and `str` are non-owning, are traced through managed weak slots, and are cleared when the target is reclaimed. Function values and lambdas can return references, and closure capture origins are propagated through calls, returns, aggregates, and vectors. Mutable-reference fields are supported in structs, enums, tuples, and fixed arrays with affine move semantics (in-place reborrow, partial moves, restore by assignment, and loop-edge checks), but remain unavailable in vectors, closure captures, and globals; `'static` function-value reference returns remain unsupported.
* [x] **General Vaca threads and multi-mutator concurrency.** Each registered mutator owns its generated frames, native root scopes, allocator-protection slots, and cooperative executor; suspended coroutine chains remain visible process-wide. Object lists, slabs, indexes, pins, native roots, barriers, weak slots, and statistics are synchronized, and minors, complete majors, and incremental slices stop all mutators. Function-entry/loop safepoints and blocked join/mutex/scheduler waits prevent uncooperative stalls, with native multi-mutator probes and threaded GC fixtures at `-O0`/`-O3` under stress. Native worker and independent native-thread cases remain restricted and are documented in `docs/usage.md` and `docs/c-ffi.md`.
* [x] Document the object model in `docs/usage.md` and `docs/c-ffi.md`: exactly which types are traced, that native memory and arbitrary pointers are not, how interior pointers and pins interact, and why `--gc=off` retains until exit.
* [x] Expand the precise-GC CI matrix with Valgrind/ASan for every fixture and a mixed workload (strings, vectors, closures, enums, aggregates, FFI) at `-O0` and `-O3`. `scripts/test-gc-sanitizers.sh` builds every `tests/compiler/gc/*.vca` fixture at both levels, runs it under Valgrind memcheck, relinks the same object with AddressSanitizer/UndefinedBehaviorSanitizer and the bundled runtime, and runs it again. Native helpers are built in plain and instrumented forms; `gc/mixed_workload.vca` adds a combined strings/vectors/closures/enums/aggregates/cycles/FFI workload.

# Standard Library

* [x] Numeric conversion and float formatting intrinsics: `to_f64`/`to_f32` from `i64`, truncating `to_i64`, `to_i64_lossy`, and `str` formatting for `f64`, `f32`, `bool`, and an `i64` radix. There is currently no way to convert between integer and floating types or print a computed float, because `as` casts do not exist.
* [x] `Option`/`Result` helpers: `option_is_some`, `option_unwrap_or`, `option_map`, `option_ok_or`, `result_is_ok`, `result_unwrap_or`. Every call site currently hand-writes a `match`.
* [x] `std::str` text helpers: `trim`, `trim_start`, `trim_end`, `strip_prefix`, `strip_suffix`, `split`, `split_whitespace`, `join`, `replace`, `rfind`, `find_all`, `repeat`, `to_ascii_upper`, `to_ascii_lower`, `reverse`, `char_count`, `parse_bool`, `is_empty`, `to_string_bool`.
* [x] `std::vec` helpers: `vec_contains<T: Eq>`, `vec_index_of<T: Eq>`, `vec_reverse`, `vec_extend`, `vec_clone`, `vec_first`, `vec_last`, `vec_is_empty`, `vec_fill`, `vec_binary_search<T: Ord>`, and a public `vec_swap` (currently a private helper).
* [x] `std::math` integer helpers and constants: `gcd`, `lcm`, `clamp`, `sign`, `is_even`, `div_euclid`, `rem_euclid`, `pow_i64`, plus `I64_MIN`, `I64_MAX`, `PI`, and `E`.
* [x] `std::math` float intrinsics: `exp`, `ln`, `log2`, `log10`, `sin`, `cos`, `tan`, `atan2`, `hypot`, `copysign`. Each is a four-place intrinsic table addition (`ast.rs`, `sema/declarations.rs`, `codegen/declarations.rs`, `codegen/runtime/stdlib.rs`); confirm `libm` symbols link through the current `cc` invocation.
* [x] `HashMap` traversal and maintenance: `hash_map_keys`, `hash_map_values`, `hash_map_entries`, `hash_map_clear`, `hash_map_is_empty`. The map is currently write-only for users because `slots` is private and nothing exposes iteration.
* [x] `HashSet` and a stack/queue type. `HashSet` must not alias `HashMap<K, unit>`, since `unit` is illegal as an enum payload and vector element; back it with `HashMap<K, bool>` or a dedicated bucket type.
* [x] `std::fs` beyond read/write: `exists`, `remove_file`, `rename`, `append_string`, `read_dir`, `create_dir`, `remove_dir`, all needing new intrinsics.
* [x] `std::env` and `std::io` gaps: `env::var(name) -> Option<str>`, `env::current_dir`, `io::write_err`, `io::flush`, `io::read_to_string`.
* [x] `std::time` and `std::random`: monotonic millisecond clock, `sleep_millis`, `next_i64`, `range`.
* [x] Test and debugging helpers: `assert`, `assert_eq`, `panic(message)` implemented as print plus `process::exit(1)` until stderr is available.
* [x] Trait coverage consistency: add `Ord for bool` and `Hash` impls for `Option<T>` and `Vec<T>` so composite keys work; document or implement float ordering separately, since `Eq`/`Ord` for `f64`/`f32` conflict with NaN and `vec_sort_by` remains the supported path.
* [x] Remaining consistency warts: `Bucket` is `pub` in `collections.vca` but is an internal detail; `IoError::Closed` is never produced by any API; `ArgsError` has a single variant; `hash_map_new` still requires turbofish; `math::min`/`max` look generic but are `i64`-only, so a `cmp::min_of<T: Ord>` would fill that role.
* [x] Document every addition in `docs/stdlib.md` and cover it in `tests/compiler/stdlib.rs`; pruning keeps unused additions free at runtime, so breadth costs only parse time and embedded source size.

# Compiler

* [ ] Cross-platform support (macOS, Windows).
* [x] User-selectable emitted-code optimization levels, with an LLVM module-pass pipeline and matching target-machine settings for executable, `--run`, and `--emit-llvm` modes.

## Diagnostic Engine

* [x] Carry structured diagnostics through code generation and the CLI instead of embedding source locations in error strings and parsing them back.
* [x] Preserve source-file and module identity through codegen so backend errors point to the file containing the relevant declaration.
* [x] Add source spans to entry-point signature validation and other user-facing errors that have a useful location.
* [x] Make human-readable, `Display`, and JSON diagnostic output consistent; define and test the JSON output contract and escaping.
* [x] Align source underlines for tabs and Unicode scalar-value columns, with a four-column tab stop and regression tests.
* [x] Expand diagnostic tests across lexer, parser, semantic analysis, modules, and codegen to cover locations, excerpts, underlines, and JSON output.
* [x] Recover from malformed top-level declarations and report multiple parser diagnostics across declarations and loaded modules; malformed declarations are skipped and prevent later compiler phases.
* [x] Recover within function bodies and match arms to report multiple syntax errors while preserving later statements, arms, and declarations where possible.
* [x] Rich Diagnostic with hints/suggestions.

## Future

* [ ] Consider a package manager and reusable library distribution once the standard library and module system mature.
* [ ] Consider a self-hosting compiler written in Vaca, although this is not strictly necessary.
* [ ] Consider a linter and a formatter.
