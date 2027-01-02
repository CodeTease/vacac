# Changelog

All notable changes to the Vaca compiler (`vacac`) are documented in this
file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- General Vaca threads with managed `Thread<T>` handles, idempotent joins,
  dropped-handle process draining, result/borrow boundary checks, and a
  stop-the-world multi-mutator precise collector. Vectors, closure environments,
  and mutable globals have guarded operations in thread-using programs, while
  `std::sync::with_lock` supports compound invariants. Each Vaca thread also has
  an independent cooperative executor with future ownership enforcement.
- Native multi-mutator probes, shared-state and parallel barrier tests, threaded
  GC fixtures, and non-allocating loop-safepoint coverage.

## [0.15.2] - 2026-12-29

This release fixes parser close tracking and raw-borrow parsing, `str` module
paths in types and patterns, lifetime-argument arity checks for aggregates,
explicit type arguments on value paths, stdlib shadowing through the synthetic
prefix, unknown lifetime-applied impl targets, reserved runtime symbols,
vector place capture in codegen, runtime object path escaping, and GC minor
scheduling and tombstone accounting.

### Fixed

- A stray extra `>` after an applied generic type, trait reference, expression
  type argument, or qualified trait call is rejected at its own location
  instead of being silently accepted, where it could consume the closing `>`
  of a later generic type. Open generic argument lists are tracked with a
  depth counter and closed through one helper, leftover close debt is rejected
  only when no enclosing list can still claim it, recovery synchronizers reset
  debt and depth so leftover state cannot leak across statements, the generic
  struct literal lookahead treats a `>>` with a single open list as one close
  so the stray is reported before `{`, and a balanced null pointer type inside
  enclosing arguments stops erroring.
- The bounded-work minor collection fires when total work reaches or jumps
  past `MINOR_WORK_LIMIT` instead of requiring it exactly, so operations that
  add more than one work unit at once (weak slot creation, vector growth
  remembering many slots) no longer skip over the limit and fall back to major
  collections under high-budget small-object churn. The collection runs before
  bulk jumps so the work never overshoots the bound while the minor stays
  bounded, the unlinked young replacement buffer is passed as the protected
  second root in vector-growth pre-jump minors, the trigger is gated on the
  bounded path so a large persistent weak-slot registry cannot turn it into
  repeated `request_major` cycles, and a jump that still overshoots after the
  minor does not run a redundant collection.
- Vector place handling captures the vector handle before the index expression
  evaluates and keeps the planned handle across the assignment's right-hand
  side: an index or right-hand side that rebinds the owning local no longer
  reads or stores into the newly bound vector instead of the vector the
  operand or target resolved to, while the index is still re-checked against
  the captured handle's live header so clears and reallocations are caught.
- Lifetime-argument arity is validated for applied aggregate types in type
  resolution, generic declarations, specialization, constructor turbofish,
  struct literals under an expected type, enum variant turbofish with and
  without an expected type, and lifetime-only aggregates inside generic
  declarations: extra or missing lifetime arguments are rejected instead of
  silently accepted or dropped.
- Explicit `::<...>` type arguments on value paths are carried to resolution
  instead of discarded. Cross-module, imported, prelude, and qualified enum
  variants resolve them so sema checks arity and types instead of silently
  discarding them, a mismatched bare prelude variant fails against the
  expected type, leftover arguments on paths that stay value paths (locals,
  bare function values, qualified function/global references) are unsupported
  at the path, variant names without parentheses and function values carrying
  arguments must fail to compile instead of silently ignoring them, and
  non-generic enum variants reject them with `is not generic; explicit type
  arguments are not supported`.
- A qualified path whose penultimate segment names a declared module is
  parsed as a value path even when the segment matches an enum name
  (including the always-present prelude `Option`/`Result`), mirroring the
  import-shadow check, so bare value paths such as `Option::VALUE` reach the
  value-path branch while explicit type arguments and qualified paths keep
  naming the enum variant.
- The synthetic `<stdlib>` prefix is never resolved against the filesystem:
  `module_file_path` returns the flat synthetic path for a synthetic parent
  without probing `is_file`, and `visit` rejects a synthetic path that is not
  an exact embedded key before canonicalizing it, so a working-directory file
  shadowing an embedded module (for example `<stdlib>/std/option/mod.vca`)
  can no longer be loaded from disk instead of the embedded source, even when
  no embedded module backs the path.
- Impl targets that apply lifetime-only arguments to an undeclared type —
  `Missing<'_>`, `MissingEnum<'_>`, `Vec<Missing<'_>>`, `std::vec::Missing<'_>`
  — are rejected with `unknown type` instead of passing trait validation
  while the same names are rejected bare.
- `base_place` reusing a tombstone slot decrements `base_tombstones`, so
  remove/place cycles no longer over-report dead slots and `base_insert` stops
  rehashing prematurely once the stale count passes capacity / 4 even though
  slots are actively reused.
- User functions and globals named `vaca_vec_reserve` or `vaca_vec_truncate`
  are rejected: the legacy `--gc=off` backend emits vector runtime helpers
  under both names, and a user definition replaced the helper at link time,
  breaking LLVM verification of the reserve call or making `vec_pop` and
  truncation no-ops. Both names are reserved link symbols so extern C
  declarations collide the same way, are rejected as import aliases alongside
  `vaca_vec_new`/`vaca_vec_push`, and are enforced for generic functions.
- User-defined `__fprintf_chk` and `__stack_chk_fail` are rejected as
  collisions with the toolchain-generated fortified libc symbols the embedded
  runtime objects reference: `__fprintf_chk` silenced the `VACA_GC_STATS`
  summary and `__stack_chk_fail` replaced the runtime stack-smashing abort
  path. `__stack_chk_fail` is rejected against the standard library exactly
  when `needs_native_stdlib` links its stack-protected object, keeping the
  reservation conditional like the other libc collisions.
- Empty parentheses after a single-segment pattern name — `let x() = 5;`,
  match arms such as `None()`, struct fields like `S { f: x() }` — are a
  syntax error instead of an ordinary binding, matching multi-segment variant
  patterns that already rejected empty payloads.
- A module named `str` resolves in type annotations and match patterns the
  same way it already did in expressions: `str` followed by `::` is a path
  segment in types and patterns, every path segment reads through
  `take_path_segment`, and match-arm recovery stops at a `str` pattern start
  so follow-up diagnostics name `str` at the arm start instead of an
  identifier inside the path.
- `&raw` followed by an ordinary operand borrows a variable named `raw`: the
  parser looks ahead for the `const` or `mut` that follows `&raw` in
  raw-borrow syntax, and without it `raw` is an ordinary operand, so `&raw`,
  `&mut raw`, and field projections of a variable named `raw` parse.
- Runtime object paths (`vaca_stdlib.o`, `vaca_gc.o`) are passed through
  `linker_argument` like every other linker input, so a relative `TMPDIR`
  beginning with `-` no longer makes the linker treat them as options.

## [0.15.1] - 2026-12-28

This release fixes standard-library pruning for trait and generic-bound
references, lifetime-name handling in generics, module-relative name
resolution, native-symbol collisions in codegen, and empty prelude variant
calls, and ships two new coreutils-compatible encoding demos.

### Added

- `examples/demos/base64` ships a GNU `base64`-compatible RFC 4648
  encoder/decoder with a native byte-I/O support layer for raw input and
  output bytes, along with tests, build scripts, and documentation, wired
  into `scripts/test-demos.sh` and the examples overview.
- `examples/demos/base32` ships a GNU `base32`-compatible RFC 4648
  encoder/decoder backed by a native C support layer, with a test suite
  hooked into the demo test runner and documentation.
- `--version` reports build metadata: the short git commit hash (suffixed
  `-dirty` when the working tree is modified), the target triple, and the
  LLVM version with static/dynamic linkage. `build.rs` generates these as
  compile-time constants and reruns when git state changes.
- `scripts/generate-skill.sh` generates the Vaca agent skill (`SKILL.md`)
  from `docs/`, exposed as the `p runner.skills` task.

### Fixed

- Post-monomorphization std pruning keeps standard-library impls that trait
  method signatures, impl method signatures, impl targets and trait
  arguments, or generic bounds' type arguments name std types. A program
  that only names a std type there keeps the `Eq`/`Hash` impls its
  instantiation proves instead of failing with `type i64 does not implement
  trait std::cmp::Eq`.
- User-defined `fmod`/`fmodf` are rejected when they interpose the float
  remainder lowering, for `f64`, `f32`, and extern declarations.
- Generic unification erases lifetime names: two references to the same type
  no longer conflict when their lifetime names differ, an impl written for a
  bare aggregate is selected at lifetime-applied use sites, and
  lifetime-parameterized aggregates are recognized in contextual expected
  types, so struct and enum constructor arms read them. Applied enum
  arguments are normalized before `instantiate_enum` so a raw
  `Type::Parameter` cannot build a self-referential substitution.
- Qualified names resolve relative to the current module first instead of
  the root scope, weak builtins are recognized in every module, reserved
  compiler and runtime names are rejected as import aliases,
  empty-payload bare prelude variant calls are rejected with `enum variant
  payload must contain at least one value`, and let annotation and pattern
  diagnostics are reported at the let statement.
- User-defined `__errno_location` is rejected when it interposes the native
  stdlib helpers used by the fs, env, and time support.

## [0.15.0] - 2026-12-28

This release makes compiled programs and the compiler faster: small vectors
store their elements inline, string builders allocate once, `std` is pruned
after monomorphization, and precise-GC builds skip root frames and the exit
drain. It also closes several reference and closure provenance gaps in the
type checker.

### Added

- `std::str::byte_at_len(value, index, length)` exposes length-aware raw byte
  access for loops that already hold `str_len(value)`. Internal string helpers
  use it to avoid rescanning the whole string for every byte.
- `std::gc::stats()` exposes `address_index_builds` and `base_index_builds`,
  process-lifetime counts of the collector's lazily built lookup indexes.
- `std::vec::vec_reserve(values, additional)` makes room for `additional` more
  elements without changing the length. Negative and overflowing requests exit
  with status 1, and growth may move existing elements. `vec_extend`, the
  `hash_map_keys`/`hash_map_values`/`hash_map_entries` results, and hash-map
  growth reserve their buffers up front.
- `--gc-finalize` requests the full managed-heap drain at process exit for
  executable, `--run`, and `--emit-llvm` builds. It is rejected with
  `--gc=off` and `--check`.
- `examples/demos/` ships complete command-line tools, each with a small C
  shim and its own test suite: `json`, a strict RFC 8259 parser, validator,
  and pretty-printer; `vacacut`, a GNU `cut`-compatible byte, character, and
  field selector; and `vacawc`, a GNU `wc`-compatible line, word, character,
  byte, and display-width counter. `scripts/test-demos.sh` builds and tests
  all three, accepts `VACAC=` and `VACAC_GC=`, and runs in CI for both GC
  modes; `scripts/test-examples.sh` leaves the demos to it.
- `docs/gitbook-docs.yaml` configures the GitBook site sync for the user
  documentation.

### Changed

- The GC benchmark harness now defaults to `--collector default`, which leaves
  `VACA_GC_*` unset so measurements use the compiler's product collector
  settings, and keeps `legacy`, `generational`, and `incremental` available as
  explicit modes. CodSpeed now also tracks a `compile-O3/medium` build, a
  `check-frontend/large` run using the internal `--check-frontend` mode, which
  stops after sema without building or verifying LLVM IR, and a `vectors`
  runtime workload covering 24- and 32-byte element vectors and managed pushes.
- Builtin and standard-library helper bodies, the non-precise allocator and
  vector runtime, and runtime exit declarations are now emitted on demand at
  the first call site instead of by module presence. Programs that do not use
  a helper no longer carry its IR or object code: a minimal `main` emits only
  `vaca_main` and the C entry wrapper, and programs using one `std::str`
  helper no longer pull in every string helper.
- The precise collector now uses a direct lookup table for small-object size
  classes and passes the computed layout into destruction, eliminating repeated
  size-class binary searches during allocation and sweep.
- `std::str::to_string` for `i64` now formats decimal digits directly into an
  exact-sized managed allocation instead of calling `snprintf` on a fixed
  32-byte buffer. This removes libc formatting overhead and lets short integer
  strings use a smaller GC size class; floating-point formatting still uses
  `snprintf`.
- Vectors store up to 32 bytes of elements inline in their header, avoiding
  the first separate element-buffer allocation. Wide-element vectors allocate
  only the base header, and the first heap growth keeps the historical
  four-element minimum. Inline vector headers pack pin metadata into the
  existing object header, and scalar vectors skip clearing abandoned inline
  slots. Both precise and `--gc=off` runtimes use the inline layout.
- `vec_push` now inlines the no-growth append fast path for scalar and managed
  elements. Scalar appends store directly; managed appends store directly and
  commit write barriers and buffer element counts through a runtime helper.
  Growth and overflow checks still go through the runtime.
- LLVM optimization pipelines no longer verify the module after every pass.
  The module is still verified once after the pipeline, and `-O1`/`-O2`/`-O3`
  compile time is now roughly linear in input size instead of superlinear.
- The `compile-O0` CodSpeed benchmarks now pass `-O0` and measure the mode they
  describe.
- `std::str::join`, `replace`, `repeat`, and `to_string_radix` compute the
  result length first and fill a single exact-size managed allocation through
  the new `__std_str_alloc` and `__std_str_copy` intrinsics, instead of
  concatenating in a loop. Joining 64 parts now allocates once rather than
  once per part, and `replace` no longer allocates a slice for every gap.
  `repeat` returns `None` when the result would exceed `i64::MAX - 1` bytes.
- `HashMap` tracks tombstones alongside the live count. Inserting an existing
  key no longer triggers a rehash, and when a new key would push the used
  slots past the three-quarter load factor the tombstones are compacted at
  the same capacity unless live entries already require growth, so
  remove/insert churn under collisions no longer degrades into long
  tombstone probe chains. `Deque<T>` is now a growable ring buffer:
  `deque_push_front` and `deque_pop_front` no longer shift or periodically
  compact the stored elements, and `deque_clear` releases the elements but
  keeps the ring capacity.
- Non-GC vector reserve growth doubles the current capacity, floored at
  the four-element minimum, until it covers the request instead of
  reallocating to exactly the requested size every call, so a vector
  reserved repeatedly as it grows reallocates O(log n) times instead of once
  per reserve.
- Precise-GC builds omit GC root frames from generated functions that cannot
  reach a collection, such as leaf helpers that only compare or copy values.
  Calls through function values, user FFI, and unknown declarations keep a
  function may-collect, and compiler-owned helpers classified as GC-inert
  never allocate managed memory, collect, or call back into generated code.
- Unreachable `std` functions and globals are pruned a second time after trait
  lowering and generic specialization, before semantic analysis, once calls
  have concrete targets. Unused impl specializations no longer reach sema or
  codegen. User functions stay roots so native code can still re-enter them
  by symbol, and bare same-module `std` references such as `math::gcd`'s
  `I64_MIN` are followed during the walk.
- Standard-library functions, their generic and trait specializations, and
  compiler-generated helpers are emitted with internal linkage so LLVM can
  inline and remove them without preserving an external ABI. User-defined
  functions and the entry points stay externally visible for native
  re-entry, and the internalized definitions are not a native ABI.
- The compiler uses a small deterministic FxHash-style hasher for its
  internal maps and sets, discards LLVM local value names outside
  `--emit-llvm`, and avoids candidate allocations while pruning, which trims
  front-end time and memory on large programs. Global names are unaffected.
- `--run` defaults to `-O1` when no optimization level is given, because the
  program is about to be executed. Pass `-O0 --run` when compile-and-run
  startup time matters more than program speed. Executable and `--emit-llvm`
  builds keep the historical no-IR-pipeline default.
- Precise builds no longer drain the managed heap on exit by default and
  leave it for the operating system to reclaim, whether the program returns
  from `main`, calls `std::process::exit`, traps, or hits an allocator
  failure. Pass `--gc-finalize` to keep the previous behavior. GC diagnostics
  (`VACA_GC_STATS`, `VACA_GC_TRACE`, `VACA_GC_TRACE_SLICES`, `VACA_GC_VERIFY`,
  or any stress setting) force the drain so their exit summaries inspect the
  emptied heap; when a drain runs it still happens before libc `atexit`
  handlers, and native cleanup must not rely on managed addresses surviving
  into an `atexit` handler.
- Local development: a `dev-release` Cargo profile (optimized, no LTO) and
  the `VACAC_TEST_BIN` override let the new `p build-fast`, `p check-fast`,
  `p test-fast`, `p examples-fast`, `p demos-fast`, `p fuzz-fast`, and
  `p gc-sanitizers-fast` tasks run every check against a quickly rebuilt
  compiler at `target/dev-release/vacac`. `scripts/test-gc-sanitizers.sh`
  accepts `--filter`, `--opt`, `--tool`, and `-j` to run a subset in
  parallel, the adversarial corpus runs its cases concurrently, and
  integration tests compile fixtures at `-O0` and use `--check` for
  compile-error assertions.

### Fixed

- `std::str::byte_at_len` no longer trusts a caller-supplied `length` for its
  bounds check. The public wrapper compares it with the real string length, so
  an inflated value cannot read past the end of the string; standard-library
  loops continue to use the length they measured once through the internal
  intrinsic.
- String validation, hashing, trimming, splitting, counting, and slicing no
  longer rescan the string through `strlen` for every byte. Reading a multi-
  megabyte file and hashing long string keys are now linear in the input size.
- The precise collector no longer builds and maintains the interior-address
  treap for string literals, argv, native pointers, or other addresses outside
  the managed heap.
- The exact base-address table is built on demand, so scalar-only programs no
  longer pay for a base-table insertion and removal on every allocation and
  sweep. The lazy table is sized from the live object count when it is
  built instead of a fixed 64 slots, and a base table that fills
  unexpectedly reports a diagnostic instead of looping forever: previously
  more than 64 live objects while building the lazy index could spin
  forever, and a full table made `base_place` hang.
- A vector truncated while pinned keeps its detached inline generation
  traced until the last unpin: scans cover the frozen slots beyond the
  live length, and unpin clears only the abandoned tail instead of the
  whole frozen range, so a pin held across truncation cannot read
  reclaimed memory.
- Small-object churn now triggers a minor collection when the bounded minor
  work limit is reached instead of switching to incremental major collections
  when `VACA_GC_THRESHOLD` or `VACA_GC_NURSERY` is raised above that limit.
  This avoids promoting and sweeping the dead nursery and avoids retaining
  allocations made during the major cycle until the next major collection.
- Stores through a raw pointer captured by a closure, such as
  `(*p).field = value`, emit the precise-GC write barrier against the
  allocation that owns the target slot instead of the closure environment.
  Previously a young value stored into an old-generation object through such
  a pointer could be reclaimed by a minor collection.
- Recursive by-value layouts that go through a lifetime-parameterized type,
  such as `struct Node<'a> { next: Node<'a> }` or
  `enum Loop<'a> { Next(Loop<'a>), Stop }`, are rejected as recursive like
  other cycles instead of passing the layout check.
- `for` loops over arrays keep each element's reference and capture origins.
  A closure or aggregate element that captures a local can no longer escape
  through `return` from the loop body, an element reference keeps its source
  loaned, and an element originating from a reference parameter can still be
  returned under that parameter's lifetime. A missing element capture effect
  widens conservatively instead of silently becoming "no captures", and
  loop-scoped origins are released once the loop ends.
- `?` keeps reference and capture origins. The unwrapped `Ok` value and the
  `Err` payload propagated to the caller are checked like any other value, so
  a closure or aggregate that captures a local can no longer escape through
  `result?` or through the error path, while payloads originating from
  reference parameters still return under the parameter's lifetime. Capture
  effects are merged across both `try` paths, a projected payload keeps only
  its own sources rather than its siblings', and references, weak handles,
  and raw pointers to function values widen a missing capture effect to all
  arguments.
- Reading through `*r` or `(*arr)[i]` records the borrowed place's own
  provenance, so a closure or reference reached through a dereference keeps
  its captures and loans. Reference-typed call arguments are widened with the
  provenance of the places they point at, following every reference layer and
  keeping unresolved sources, so a closure stored behind a reference and
  passed to a callee keeps the caller's binding loaned. Widening is bounded
  and deduplicated so dense provenance graphs check without stalling, and
  values that can never hold a function keep their precise capture summary.
- Field access through references preserves provenance. Reading a closure or
  reference field of a referenced aggregate keeps the borrow's origins and
  merges capture effects, including for joined references and nested
  aggregates, while a pure sibling field does not keep unrelated captures
  alive. Enum payload and tuple component projections are followed so nested
  references keep accurate provenance, and projection depth is capped.
- A shared reference field read through a reference parameter carries the
  lifetime its own type names rather than the enclosing borrow's. With
  `struct Holder<'b> { r: &'b i64 }`, `(*h).r` for `h: &'a Holder<'b>` is a
  `&'b i64`: it can be returned under `'b` but not under `'a`. A mutable
  reference stored behind a borrow still keeps the enclosing parameter's
  lifetime.
- A `break value;` in a value-producing `loop` is checked like an `if` branch
  result. Previously it only rejected a top-level reference, so a closure or
  aggregate hiding a reference to a loop-body local could escape through the
  loop result without loan or capture tracking. Break values now form the
  loop's result origin, including breaks in nested blocks and inner loops.
  Loans opened inside the loop body are stripped from the break value, so the
  outlying loans a captured reference still depends on remain enforced on the
  loop result; previously a `match` over the loop could lose them and allow
  mutating the still-borrowed outer binding.

## [0.14.0] - 2026-12-20

### Added

- Function values and lambdas can return references. A function type such as
  `fn(&'a T) -> &'a T` must name a matching-kind reference parameter, and named
  functions with lifetime-tied reference returns can be used as values.
  Indirect calls conservatively keep every same-kind reference argument loaned
  until the returned reference's last use. Function values can also be stored in
  aggregates and called through fields, indexes, and vectors.
- Closure capture origins travel with function values. A lambda that captures a
  reference parameter can be returned; the caller keeps the captured place
  loaned exactly as it would for a returned reference. Function-valued returns
  use a per-function capture-effect summary, so a factory that ignores a
  reference argument does not extend that argument's loan.
- Shared references (`&T`) can be stored in structs, enums, tuples, fixed
  arrays, vectors, closure captures, and `'static` globals. Aggregate loans are
  tracked through NLL, local reference escapes are rejected, and the precise
  collector traces reference fields with `vaca_gc_mark_address`.
- Mutable references (`&mut T`) can be stored in structs, enums, tuples, and
  fixed arrays. A value containing one is affine: it moves instead of copying,
  a field can be reborrowed in place with `&mut *value.field`, and moved fields
  or the whole aggregate can be restored by assignment. Partial moves are
  tracked per field and constant array index, and loop edges reject moves that a
  later iteration could observe.
- `Weak<T>` handles for managed vectors and strings use non-strong GC slots.
  `weak_new`, `weak_is_alive`, and `weak_get` let code observe a target without
  retaining it; weak slots are cleared when the target is reclaimed.

### Changed

- The repository ships a Pavidi `p.toml` task runner. Its tasks wrap the
  commands documented in `AGENTS.md` and run in CI, so `p fmt-check`,
  `p clippy`, `p test`, `p examples`, `p fuzz`, `p fuzz-o3`, and
  `p gc-sanitizers` reproduce the same checks locally, and `p ci`,
  `p ci-precise`, and `p ci-full` run both CI jobs without retyping multi-step
  sequences. `p` is optional; the underlying `cargo` and script commands still
  work on their own.
- Capture-effect summaries are now computed and consulted only for functions
  whose return type can contain a function value, so most functions no longer
  pay for a second type-checking pass. This makes the `check/large` benchmark
  roughly 12% faster, and a signature whose type cannot be queried keeps the
  conservative fallback.

### Fixed

- Function-value capture origins are no longer lost when a function-bearing
  value crosses a call, return, aggregate, or vector boundary, including a
  returned closure that itself returns another closure capturing the same
  environment. Closures that capture references can no longer escape through a
  block-local closure, a function call that returns a function-bearing
  aggregate, or a store through a caller-owned mutable reference.
- Closure capture-effect summaries are collected before provenance enforcement,
  so calling a function declared later does not make an earlier caller
  conservatively loan every argument.

### Limitations

- A `'static` reference result is still unsupported for named functions,
  function types, and lambdas, even though `&'static T` is accepted inside
  aggregate values.
- Function-type lifetime names are erased. An indirect call whose callee has an
  unknown capture effect (for example a function-valued parameter, a recursive
  function, a function value returned from another call, or a value read
  through an unsupported provenance path) treats every argument as a possible
  capture source. A function-bearing parameter stored through caller-owned
  mutable storage is rejected conservatively.
- Mutable references cannot be captured by closures or stored in vectors and
  globals. References to vector elements and references to values containing
  vectors remain unsupported.

## [0.13.0] - 2026-12-13

This release hardens name resolution, generic inference, and nested places,
and removes most of the C compilation cost from program builds.

### Changed

- `build.rs` precompiles `runtime/gc.c` and `runtime/stdlib.c` once when the
  compiler is built, and `vacac` embeds the resulting objects instead of
  recompiling the C sources for every executable or `--run` build. This removes
  roughly half a second of C compilation from a typical precise-GC program
  build. The C sources remain available for manual relinking and sanitizer
  builds.
- Root Vaca functions now conflict with native standard-library C library names
  only when the program links the module that uses them. Names such as `remove`,
  `mkdir`, `access`, `opendir`, `nanosleep`, and `getpid` are ordinary
  function names in programs that do not use the corresponding standard module.
- A local binding named `len` or `vec_push` shadows the compiler builtin, and
  inside a closure the call captures and uses the same local as the same call
  outside the closure. Previously semantic analysis and code generation chose
  different callees.
- Statements after a `break` or `continue` are treated as unreachable, matching
  code generation. Unreachable break values are no longer type-checked, and a
  bare unreachable `break` is no longer rejected in a value-producing loop.
- Syntax nested more than 256 expression, block, type, or pattern levels deep is
  rejected with `syntax is nested too deeply` instead of exhausting the
  compiler's native stack.

### Fixed

- `if` expression branches and `match` arm bodies use their own inferred type
  instead of the enclosing function's return type, so nested array and tuple
  values are no longer rejected when the function returns a different shape.
- Nested vector places reload the handle and re-check the index against the live
  length whenever a later selector or the assignment's right-hand side runs.
  This closes a safe-code use-after-free and stale-element read after a vector
  clear or reallocation.
- Equality of enums with `unit` payloads, including aggregates containing such
  enums, now compiles with unit values comparing equal, so `Result<unit, E>` and
  user enums such as `enum E { A(unit), B(i64) }` support `==` and `!=`.
- `std::str::byte_at` traps on negative or out-of-range indexes instead of
  reading outside the string allocation.
- User functions named `stdout` or `stderr` are rejected when the linked runtime
  references that libc stream global, and `stdin` and `ferror` are rejected
  before the emitted `std::io` helpers can reference them. Previously these
  programs segfaulted or produced invalid LLVM IR.
- `extern "C"` declarations now participate in native-runtime collision checks,
  so a declaration such as `fopen`, `strstr`, or `snprintf` is rejected with a
  diagnostic instead of panicking during code generation. An unused extern
  declaration no longer creates a link dependency, and its `str`-returning
  wrapper is created only when the declaration is called or used as a value.
- The parser stops at `EOF` instead of re-consuming the previous token, so
  truncated expressions produce a normal diagnostic. Generic close handling now
  accepts `Vec<T>=...`, rejects a stray extra `>` in a generic parameter list,
  and leaves a comma after `>>` to the enclosing argument list.
- Empty module files are accepted; only the root program must contain at least
  one declaration.
- A local module named `Option` or `Result` shadows the prelude enum for module
  paths and struct literals, so `Option::value()` and `Option::S { ... }` call
  the local module.
- Pruning resolves bare standard-library global references relative to the
  defining module, so `std::math::gcd` and `lcm` no longer require the caller to
  reference `I64_MIN`, and user type annotations mentioning `HashMap` or
  `HashSet` keep the `Eq` and `Hash` impls those types need.
- Generic specialization now applies explicit type arguments and expected return
  types before traversing call arguments, passes destination and target types
  into assignment right-hand sides, refreshes concrete aggregate declarations
  after normalization, and passes declared field and payload types into nested
  literals. This fixes `take::<i64>(None)`, `x = None`, nested `Box` literals,
  `Maybe::<i64>::Some(2)` inference, and `vec_push(v, None)` for
  `Vec<Option<i64>>`.
- Struct patterns imported from another module keep their own qualified type
  instead of being retargeted by leaf name, so matching `b::S` with `a::S { ... }`
  is rejected as a type mismatch.
- Code generation resolves globals before functions and module-qualified
  functions before root names, matching semantic analysis. A module global or
  module-local function is no longer shadowed by a same-named root function.
- Private struct fields can no longer be read or written from another module
  through a local value's field or element place.

## [0.12.0] - 2026-12-02

Standard-library completion finishes the corresponding roadmap item, covering
the remaining text, vector, math, I/O, filesystem, environment, time, random,
debugging, trait, and collection helpers.

### Added

- `std::option` and `std::result` helper modules: `option_is_some`,
  `option_unwrap_or`, `option_map`, `option_ok_or`, `result_is_ok`, and
  `result_unwrap_or`.
- `std::str` text helpers: `trim`, `trim_start`, `trim_end`, `strip_prefix`,
  `strip_suffix`, `split`, `split_whitespace`, `join`, `replace`, `rfind`,
  `find_all`, `repeat`, `to_ascii_upper`, `to_ascii_lower`, `reverse`,
  `char_count`, `parse_bool`, `is_empty`, and `to_string_bool`, plus
  `to_string_radix`, `to_string_f64`, and `to_string_f32` formatting.
  `split` with an empty separator yields Unicode scalar pieces, and `reverse`
  preserves UTF-8 boundaries.
- `std::vec` search and mutation helpers: `vec_contains`, `vec_index_of`,
  `vec_reverse`, `vec_extend`, `vec_clone`, `vec_first`, `vec_last`,
  `vec_is_empty`, `vec_fill`, `vec_binary_search`, and a public `vec_swap`.
- `std::math` integer helpers `gcd`, `lcm`, `clamp`, `sign`, `is_even`,
  `div_euclid`, `rem_euclid`, and `pow_i64`; the `I64_MIN`, `I64_MAX`, `PI`,
  and `E` constants; integer/float conversions `to_f64`, `to_f32`, `to_i64`,
  and `to_i64_lossy`; and `f64`/`f32` forms of `exp`, `ln`, `log2`, `log10`,
  `sin`, `cos`, `tan`, `atan2`, `hypot`, and `copysign`. Truncation,
  saturation, overflow, and trap behavior are documented.
- `std::collections` traversal and containers: `hash_map_keys`,
  `hash_map_values`, `hash_map_entries`, `hash_map_clear`, and
  `hash_map_is_empty`; a `HashSet<K: Eq + Hash>` backed by `HashMap<K, bool>`;
  and a `Deque<T>` with front/back push, pop, get, and clear.
- `std::fs` path operations: `exists`, `remove_file`, `rename`,
  `append_string`, `read_dir`, `create_dir`, and `remove_dir`. `read_dir`
  returns direct child names without `.` or `..`, and `append_string` creates
  the destination when needed.
- `std::env::var`, `std::env::current_dir`, `std::io::read_to_string`,
  `std::io::write_err`, and `std::io::flush`.
- `std::time::monotonic_millis`/`sleep_millis`,
  `std::random::next_i64`/`range`, and
  `std::debug::assert`/`assert_eq`/`panic`. Debug helpers write to stderr and
  exit 1.
- `Ord for bool`, `Eq` and `Hash` for `Option<T>` and `Vec<T>` when their
  element types implement the corresponding trait, and generic
  `std::cmp::min_of`/`max_of`.
- Generic call type arguments are now inferred from an expected return type when
  no turbofish is supplied, so helpers such as `hash_map_new()` and
  `vec_new()` work when the binding or result type provides the element types.
- A native `runtime/stdlib.c` support layer for directory, clock, sleeping,
  random, path, environment, and stderr/flush helpers, embedded and linked into
  executable and `--run` builds in both GC modes.
- The standard-library guide documents every new module, `examples/stdlib.vca`
  exercises the completed surface, and `tests/compiler/stdlib.rs` covers the new
  helpers including filesystem and environment edge cases.

### Changed

- Standard-library globals are pruned with unused functions and impls before
  semantic analysis and generic specialization, so unreachable constants no
  longer reach the specialized program.
- Native standard-library symbols use the reserved `vaca_std_*` prefix, checked
  by semantic analysis and generic specialization in every GC mode.
- `runtime/stdlib.c` is linked only when the emitted module references an
  undeclared `vaca_std_*` helper; precise builds still link `runtime/gc.c`.
  `--check` and `--emit-llvm` declare the ABI without linking either runtime.
- Root user functions may not use C library names reserved by the native
  standard-library runtime: `access`, `clock_gettime`, `closedir`, `fclose`,
  `fflush`, `fopen`, `fwrite`, `getcwd`, `getenv`, `getpid`, `memcpy`, `mkdir`,
  `nanosleep`, `opendir`, `readdir`, `remove`, `rename`, `rmdir`, `strlen`, and
  `unlink`. `clock_gettime` and `getenv` keep the precise-GC diagnostic when
  that runtime is active.
- `std::io::IoError` no longer has the unused `Closed` variant, and
  `std::env::ArgsError` is a struct with an `index` field instead of a
  single-variant enum. `HashMap`, `HashSet`, and `Deque` keep their
  representation private to `std`.
- Compiler-provided `__std_*` primitives now live in a single
  `src/intrinsics.rs` declaration table shared by semantic analysis and generic
  specialization.

### Fixed

- `gcd` uses nonpositive magnitudes so `i64::MIN` stays representable, returns
  1 for a `-1` divisor, and traps only when the result itself overflows.
- `hypot` and `hypot_f32` return infinity for infinite inputs and propagate NaN
  instead of producing `0/0` in the scaling path.
- `pow_i64` returns the special bases `0`, `1`, and `-1` without iterating to
  the exponent, so very large exponents finish promptly.
- Composite `Hash` implementations mask each element before FNV mixing, so
  hashing `i64::MIN`, `i64::MAX`, and other extremes no longer traps on signed
  multiplication.
- `read_to_string` reserves space for the NUL terminator and drains the rest of
  stdin after reporting an embedded NUL, so a following `read_line` sees EOF
  instead of leftover input.
- `current_dir` retries `getcwd` with a larger buffer when the path exceeds the
  initial allocation, and environment values are copied into managed storage
  instead of pointing into libc's environment buffer.
- `read_dir` streams each directory entry once instead of reopening and
  rescanning the directory for every name.
- `remove_file` uses `unlink`, so it removes files and symbolic links but never
  deletes empty directories; use `remove_dir` for directories.

## [0.11.0] - 2026-12-02

### Added

- CodSpeed benchmarks (`codspeed.yml`, `bench/codspeed/`) for compile time
  and for the run time of the GC workloads, run on every pull request and push
  to `main` by `.github/workflows/codspeed.yml` on a CodSpeed macro runner.

### Changed

- Reference loans are non-lexical: a loan now ends at the last use of the
  references derived from it instead of at the end of the enclosing block.
  Liveness is tracked per program point, so a loan used in one `if` or `match`
  arm does not block sibling arms, a use inside a loop keeps the loan live
  across the back edge, and a reference that is never used holds no loan.
  Call-scoped borrows, parameter loans, named lifetimes, reference storage
  rules, and the one-call overlap check are unchanged. `examples/nll.vca`,
  `tests/compiler/nll.rs`, and `tests/fuzz/nll_*.vca` cover the new behavior.
- CI now only run on push to `main` and on pull requests, instead of on every branch push.

### Fixed

- Non-lexical lifetime liveness now keeps reference uses reachable where they
  occur. Reference arguments are uses at call invocation, so a write in a later
  argument no longer slips past a live loan; assignment targets and the index
  expressions that compute them stay live through the right-hand side; the skip
  path of `&&`/`||` remains reachable; and a `while` condition completes before
  the body reads start.
- Range and collection `for` loops start their loop header after the bounds or
  iterable are evaluated, so their one-time uses are not reachable through the
  back edge while uses later in the body still keep a loan live across
  iterations.
- A wildcard reference binding (`let _ = reference`) registers no loan, since
  it can never use the reference; the unknown-origin validation is unchanged.

## [0.10.0] - 2026-12-01

### Added

- A precise tracing collector, enabled by default and also selectable with
  `--gc=precise`, implemented as a non-moving mark/sweep heap for managed
  vectors, strings, closure environments, and values nested in aggregates.
- Backend-generated typed scanners and per-function root frames cover locals,
  temporaries, globals, structs, tuples, fixed arrays, active enum payloads,
  vector elements, and closure captures; allocation and vector growth can
  reclaim unreachable cycles.
- `VACA_GC_THRESHOLD` sets the positive minimum allocation headroom in bytes
  (default 262,144), `VACA_GC_GROWTH` scales that headroom as a percentage of
  the live heap (default 100), and `VACA_GC_MAX_HEAP` caps managed bytes.
  Adaptive pacing (`VACA_GC_ADAPTIVE`, default on) raises the effective growth
  factor up to four times the base after collections that reclaim at least a
  third of the heap, while `VACA_GC_SOFT_HEAP` triggers an early `soft`
  collection before the hard cap. Invalid numeric settings fail at startup with
  a diagnostic instead of being ignored. `VACA_GC_STRESS` collects before every
  allocation and growth, `VACA_GC_STATS` reports collection, allocation, and
  pause-time counters to stderr at exit, and `VACA_GC_TRACE` writes one line per
  collection with its reason, live before/after sizes, reclaimed objects, next
  budget, effective growth percentage, and pause time.
- A default-on generational nursery (`VACA_GC_GENERATIONAL=1`, fallback `0`)
  keeps short-lived strings, vectors, and aggregates young; minors trace the
  nursery plus remembered old-to-young slots, then promote survivors in place.
  A slot-level write barrier covers heap assignments, closure capture
  initialization, and vector push/growth while preserving pins, raw pointers,
  and the non-moving heap contract. `VACA_GC_NURSERY` and `VACA_GC_LARGE` tune
  the nursery and the scan-expensive large-object threshold.
- A default-on incremental major cycle (`VACA_GC_INCREMENTAL=1`, fallback `0`)
  splits marking and sweeping across bounded allocation safepoints. Vector buffers resume at
  element boundaries, and `VACA_GC_SLICE_OBJECTS`/`VACA_GC_SLICE_US` bound each
  slice. `VACA_GC_STRESS_MINOR`, `VACA_GC_STRESS_SLICE`, and `VACA_GC_VERIFY`
  exercise minor, slice, and barrier verification paths, and
  `VACA_GC_TRACE_SLICES` reports per-slice pauses separately from collection
  lines. `GcStats` and the exit summary expose minor/major counts, promotions,
  remembered slots, generation sizes, and incremental slices.
- Native C code can retain managed addresses across calls with
  `vaca_gc_pin`/`vaca_gc_unpin` through the shipped `runtime/vaca_gc.h`.
  `vaca_gc_push_root`/`vaca_gc_pop_root` keep native-held managed buffers
  reachable across incremental cycles, and `vaca_gc_write_barrier` reports
  native writes into managed object payloads.
- Generational and incremental regression fixtures cover young reclamation,
  promotion, old-to-young struct/vector/closure edges, vector growth, large old
  objects, mutation between tiny slices, allocation during mark/sweep, root
  drops, slice pause fields, and an IR check that heap stores emit a slot
  barrier while stack stores do not. Additional checks verify aggregate
  retention before replacement, every incremental mutation element, root-drop
  slice and major progress, and a fresh minor after native write-barrier setup;
  incremental pause-time bounds are opt-in for performance runs.
- `std::gc` exposes `is_precise()`, explicit `collect()`, and a `GcStats`
  snapshot backed by `vaca_gc_collect` and `vaca_gc_stat`; with `--gc=off`,
  collection is a no-op and all statistics are zero.
- GC regression tests cover precise roots under stress at `-O0` and `-O3`,
  process-exit heap draining, reserved runtime symbols, explicit collection,
  cycle reclamation, dead-root liveness at statement/branch/match/loop
  boundaries, aggregate and inactive-payload reclamation, interior-pointer
  native pins after later allocations, and heap-pacing settings including
  invalid-value rejection and the hard heap limit.
- `bench/run.py` is a self-contained precise-GC benchmark and regression
  harness. It validates five allocation workloads at `-O0` and `-O3`, then
  records wall time, allocation throughput, managed live/peak heap, peak RSS,
  collection reasons, and pause percentiles. Results can be saved as a baseline
  and compared with configurable tolerances; CI runs a quick smoke matrix.
- Standard-library byte-buffer growth is audited and documented: runtime
  helpers pass their previous allocation to `vaca_gc_bytes`, which roots and
  copies it across a forced collection, and a long-line/long-file fixture
  exercises `read_line`, `read_to_string`, `slice`, and `to_string` under stress
  and Valgrind.
- Resource and finalizer semantics are now explicit: Vaca has no finalizers,
  destructors, or automatic close hooks. `std::fs` helpers close their files
  before returning, and native resources retained through C FFI require explicit
  cleanup; cleanup at process exit is left to the operating system.
- The precise-GC CI matrix runs every GC fixture at `-O0` and `-O3` under both
  Valgrind memcheck and AddressSanitizer/UndefinedBehaviorSanitizer through
  `scripts/test-gc-sanitizers.sh`. Native helpers are built in plain and
  instrumented forms, and `gc/mixed_workload.vca` combines strings, vectors,
  closures, enums, aggregates, a closure cycle, and pinned C FFI.
- The GC scanner boundary is documented: managed aggregates and closures have
  typed scanners, while safe references cannot yet be stored in managed
  storage and weak references do not exist. Reference-bearing aggregates and
  weak-reference scanning are marked as requiring those language features.
- The collector's single-mutator restriction is documented: root frames, object
  lists, pins, registered roots, and statistics are process-global, and there is
  no collector lock or stop-the-world protocol. Native callbacks must reenter on
  the Vaca thread; cross-thread root frames and collection are marked as
  requiring async/await and concurrency.

### Changed

- Precise GC is now the compiler default. `--gc=off` remains as an explicit
  legacy mode that retains allocations until process exit; no `--gc=auto` mode
  is added. The example runner and test/fuzz matrices default to precise mode
  and accept `off` for the legacy matrix.
- GC pause accounting and incremental slice deadlines now use a monotonic clock.
  Slice limits are documented as bounding object processing rather than root
  scanning or the entire pause, and a budget trigger no longer restarts or
  synchronously drains an incremental major already started by the nursery.
  Adaptive pacing uses the bytes actually freed by the sweep instead of the net
  live-heap change.
- Documentation now states precise-mode lifetimes for closures and concatenated
  strings, requires both `VACA_GC_GENERATIONAL=0` and `VACA_GC_INCREMENTAL=0`
  for the legacy full-major path, and notes that the final drain clears the
  remembered-slot and generation-size gauges before the exit summary prints.
  Native integration guidance now requires pins or roots for retained managed
  pointers, warns that non-moving addresses are still reclaimed, that pins do
  not survive the heap drain before libc `atexit` handlers, and that switching
  only to `--gc=off` is not a complete rollback because precise-only runtime
  symbols are not linked in legacy builds. It also lists explicit
  `std::gc::collect()` and native `vaca_gc_collect()` calls alongside allocation
  and vector growth as collection triggers.
- `vacac --run` creates its temporary build directory with owner-only
  permissions on Unix.

### Fixed

- The precise-GC write barrier now records each dirty owner at most once and
  coalesces pending full rescans, while an expired slice deadline can no longer
  stop a non-complete mark slice before any work is done.
- Precise-GC builds reject user declarations named `calloc`, `clock_gettime`,
  or `memset`, matching the other libc symbols used by the runtime.
- `bench/run.py` reports zero-to-positive regressions for higher-is-worse
  metrics instead of skipping zero baselines, rejects `--baseline` and
  `--save-baseline` paths that identify the same file, and rejects either input
  that overlaps the effective JSON result report, including the default
  `OUTPUT/results.json`.
- The lazy sorted interior-address index is invalidated by allocation and
  sweep, so native pins of newer allocations can no longer miss the object.
- `objects_at_exit` reports the live managed-object count immediately before the
  final drain instead of the post-drain zero.
- Lambda callees root their environment parameter, keeping capture storage
  reachable independently of the caller's temporary roots.

## [0.9.0] - 2026-11-29

Rich diagnostics with hints, notes, and fix-its complete the corresponding TODO
roadmap item.

### Added

- Related notes on a diagnostic, optionally pointing at a source location that
  may live in another file, so errors can cite the declaration they conflict
  with.
- Suggestion kinds: plain help text, and machine-applicable edits carrying a
  half-open range, the expected original text, and a replacement.
- Fix-its for a missing `;` after a complete binding, global initializer, or
  import; for turning a `let` reference binding into `const`; and for a unique
  close misspelling of a struct literal field name.
- Typo matching for field names using a threshold-banded Damerau-Levenshtein
  distance, which rejects distant candidates without materializing the full
  edit table.
- `--json` diagnostics gain `notes` and `suggestions` arrays, present only when
  nonempty; a fix-it adds `applicability` and an `edit` object.
- `docs/diagnostics.md` documents the note, suggestion, and fix-it schema in
  both renderings, and the adversarial corpus covers them.

### Changed

- The human-readable renderer prints notes and help after the primary error,
  with their own file, line, and caret excerpt when a location is available.
- A fix-it is emitted only when the target is a project file read from disk, its
  path survives UTF-8 conversion, and the expected source text still matches the
  snapshot the diagnostic came from. Otherwise the suggestion degrades to a
  plain help message. Edits are never applied automatically.
- `applicability` distinguishes `machine_applicable` edits from `maybe_incorrect`
  ones, since an empty `expected` cannot detect a stale insertion point.

### Fixed

- Backend errors that carry a span but no file now default to the first loaded
  source, so their locations are reported instead of dropped.

## [0.8.0] - 2026-11-29

An embedded standard library and a shadowable prelude complete the corresponding
TODO roadmap item.

### Added

- An embedded standard library available without a source file on disk. Sources
  are compiled into the `vacac` binary and exposed as `std::*` modules; the top
  level `std` namespace is reserved and cannot be declared by user code.
- Grouped `use path::{name, other as alias,}` imports with aliases and a
  trailing comma; `std::str` is accepted even though `str` is a type keyword.
- `Option<T>` in the implicit prelude alongside `Result<T, E>`, with `Some` and
  `None` constructors and patterns and postfix `?` propagation in functions
  returning `Option<U>`. Prelude names are ordinary, shadowable names and can
  still be named explicitly as `std::prelude::Option` and `std::prelude::Result`.
- `std::str` byte, slice, search, and integer helpers: byte length and access,
  lexicographic comparison, concatenation, UTF-8-boundary-checked slices,
  `find`/`contains`/prefix and suffix tests, UTF-8 validation, strict signed
  decimal parsing, and locale-independent integer formatting.
- `std::vec` access and mutation helpers: bounds-checked `vec_get`/`vec_set`,
  `vec_pop`, `vec_clear`, `vec_insert`, `vec_remove`, an unstable in-place
  `vec_sort_by` heapsort, and a generic `vec_sort` through `Ord`.
- `std::math` scalar helpers: integer `abs`/`min`/`max` and `f64`/`f32` forms of
  `sqrt`, `pow`, `floor`, `ceil`, `round`, `trunc`, `abs`, `min`, and `max`,
  backed by LLVM floating-point intrinsics so they need no user C declarations.
- `std::io`, `std::fs`, `std::env`, and `std::process`: buffered line reading,
  complete file read/write returning `Result`, UTF-8-validated program
  arguments, and process exit. Runtime arguments can be forwarded to the
  program with `vacac app.vca --run -- <args...>`.
- `std::cmp::Eq`, `std::cmp::Ord`, and `std::hash::Hash` traits with primitive
  implementations, plus an open-addressed `std::collections::HashMap<K, V>`
  with tombstones, doubling rehash, and private fields.
- `--json` is honored before the `--` separator for command-line argument
  errors, matching errors reported after the separator.
- A standard library guide (`docs/stdlib.md`) and a runnable `examples/stdlib.vca`
  tour.

### Changed

- Std loading is demand-driven: unreachable standard-library functions and impls
  are pruned before semantic analysis and generic specialization, and native
  helpers are emitted only for used library modules. Programs that do not use
  the library keep the same generic-instance budget and IR surface as before.
- A prelude enum imported with `use std::prelude::Option` no longer shadows its
  own variants on qualified paths or paths with explicit type arguments, so
  `Option::<T>::None` resolves correctly.
- Vector iteration still starts from the length at loop entry, so appended
  elements are ignored, but a shrinking live length now ends iteration early.

### Fixed

- The `--json` argument prescan now skips option values and stops only at a real
  `--` separator, so `--json` used as an `-o` value or placed after `--` no
  longer switches diagnostics to JSON.
- User-defined functions named `pow`, `powf`, `floor`, `ceil`, `round`, or
  `trunc` (and their `f32` variants) are rejected as libc/libm symbol
  collisions, since the backend lowers them to those symbols.
- `Hash for str` now uses a 32-bit FNV-1a mix with a final avalanche step and
  folds high bits into the buckets, so inputs differing by a fixed byte pattern
  no longer collapse to the same hash; the state is masked to 32 bits because
  signed `i64` multiplication traps on overflow.
- Library privacy boundaries are enforced during module resolution and
  collision checks, and standard-library runtime error handling is hardened.

## [0.7.0] - 2026-11-28

### Added

- User-selectable `-O0`, `-O1`, `-O2`, and `-O3` emitted-code optimization
  levels for executables, `--run`, and `--emit-llvm`. O1/O2/O3 run LLVM's
  `default<O*>` module pipelines with matching target-machine optimization
  levels; optimized `--emit-llvm` output is written after those passes.
- `tests/fuzz/run.py` accepts an optional optimization level, and CI exercises
  the adversarial corpus at `-O3`.

### Changed

- Omitting an optimization flag preserves the existing no-IR-pipeline behavior
  and LLVM's default machine-code optimization level. `-O0` explicitly disables
  machine-code optimization as well, and `--check` rejects optimization flags.

### Fixed

- Vaca-defined functions and user-written C declarations are marked
  `nobuiltin`, so LLVM cannot replace or remove calls to names such as `labs`
  based on assumed C library semantics.

## [0.6.0] - 2026-11-28

Practical raw-pointer and C-string interoperability completes the
corresponding TODO roadmap item.

### Added

- `extern "C"` parameters and results may use `str` and typed raw pointers.
  Strings cross as non-null, NUL-terminated `const char *` values without
  copying; a null C string result traps instead of entering Vaca as `str`.
- Typed null expressions (`null::<*const T>()` and `null::<*mut T>()`) and
  address equality (`==`/`!=`) for raw pointers of the same type.
- `&raw const place` and `&raw mut place` now accept struct fields, fixed-array
  elements, vector elements, and nested combinations, with single evaluation of
  selectors and vector-storage reloads when a later index grows the vector.
- Documented ABI and lifetime rules for C strings, nullable raw-pointer results,
  vector-backed addresses, and non-ABI Vaca aggregate layouts.

### Changed

- Raw-pointer comparisons now lower directly to LLVM pointer comparisons instead
  of being rejected.
- Mutable raw address-taking follows ordinary place mutability, including
  mutable vector elements through `const` handles.

### Fixed

- A stray `>` after a typed null pointer type is now rejected with an
  "unexpected `>` after the null pointer type" diagnostic.

## [0.5.0] - 2026-11-28

Mutable-reference reborrowing and named mutable returns complete the
corresponding TODO roadmap item.

### Added

- Mutable reborrows (`&mut *reference`) and shared views of mutable references
  (`&*reference`), including field and constant-index projections. Child loans
  block overlapping parent access until their lexical scope ends, while
  known-disjoint places remain usable.
- Named-lifetime mutable returns (`fn get<'a>(value: &'a mut T) -> &'a mut T`)
  through direct returns, reborrows, forwarding calls, and `if`/`match`
  selections. Callers retain loans on every eligible argument origin, and local
  borrows still cannot escape through a return.

### Changed

- Safe-reference tracking now uses a unified shared/mutable loan model with
  per-value loan lineages. Direct and indirect call arguments reserve reference
  origins during argument evaluation, and overlapping shared/mutable call
  arguments are rejected.

### Fixed

- Reference origins returned from lifetime-annotated calls are now opaque.
  Projecting a field through a returned reference keeps the whole argument
  borrowed, so mutating an argument's field while that reference is live is
  rejected instead of being allowed through a narrowed loan.
- Borrow checking is now scoped per function or lambda, so parameters of
  different callables at the same position no longer appear to alias and
  spurious overlapping-mutable-argument errors are gone.
- Reference-typed `if`/`match` results can no longer escape a block-local
  binding or a pattern binding, while scalar results computed by dereferencing
  a block-local reference are now accepted.
- Loans created inside a block end with that block, while references that
  escape keep their ancestor loans, so using the parent after a branch no
  longer reports a stale conflict.
- Reborrow index selectors are now type-checked, and non-constant indices
  remain usable in reborrows.

## [0.4.0] - 2026-11-27

Generic traits and generic trait functions complete the corresponding TODO
roadmap item.

### Added

- Generic traits and generic trait functions. Traits and their functions may
  declare type parameters, impl heads carry ordered trait arguments, and trait
  and function arguments are inferred from value arguments or supplied with
  qualified calls and `::<...>` turbofish. Coherence and overlap check the full
  impl head, inherited defaults specialize trait and function parameters with
  capture-avoiding renaming, and concrete bound proofs and specialization share
  the existing instance and proof-depth limits.

### Fixed

- Generic trait inference now finds trait arguments nested inside aggregate
  payloads, so an argument supplied deep in a tuple, array, or struct field
  still specializes the impl.
- Generic trait argument inference no longer depends on the order in which
  value arguments appear, so an impl head is selected correctly when an earlier
  parameter is only narrowed by a later one.

## [0.3.0] - 2026-11-25

Match arms can now combine aggregate and nested patterns, completing the
generalized aggregate and nested matching item on the TODO roadmap.

### Added

- Generalized aggregate and nested matching. Match arms can combine enum
  variants, scalar literals, tuples, fixed arrays, and struct fields at any
  depth, and an aggregate scrutinee can now use several arms. Reachability and
  exhaustiveness are computed from the whole pattern, so coverage of every
  payload combination is required instead of only every top-level variant.

### Fixed

- Generic specialization now normalizes the scrutinee type and infers match
  result types from every arm, including statements and `loop` break values, so
  a generic call can infer from a value bound by a nested pattern.
- Generic inference resolves an `if` branch tail type in its own binding scope,
  so a branch-local binding no longer shadows an outer binding of a different
  type.
- Pattern-matrix limit errors now point at the `match` expression instead of an
  internal location.

## [0.2.0] - 2026-11-25

Closures can now mutate captured state, completing the persistent mutable
capture item on the TODO roadmap.

### Added

- Persistent mutable closure captures. A lambda now stores its captured values
  in a heap environment shared by every copy of that closure, so assignments to
  captured mutable locals persist across calls while separately evaluated
  lambdas remain independent. Nested lambdas snapshot their parent's current
  state, and `const` bindings and loop variables stay immutable in captures.

### Fixed

- Vector element assignment now reloads the vector data pointer when it applies
  the store, so a right-hand side that grows the vector cannot leave the store
  targeting freed storage. Target indexes and bounds checks are still evaluated
  exactly once, before the right-hand side.

## [0.1.0] - 2026-11-24

Initial public release. `vacac` is a handwritten compiler for the Vaca language that
checks source in Rust and emits native Linux ELF executables through LLVM 23.

### Added

#### Compiler pipeline

- A handwritten lexer, Pratt parser, hierarchical module loader and resolver,
  semantic analyzer, and LLVM code generator built with Inkwell.
- Native object-file generation and linking through the system `cc`, producing
  an executable whose exit status is the low 8 bits of `main`.
- LLVM module verification before artifacts are written.
- Trait validation and coherence checking, monomorphized generic
  specialization, conservative borrow and lifetime checking, and rejection of
  recursive by-value aggregate layouts.

#### Command-line interface

- Executable output with `-o`, explicit object paths with `--emit-obj`, and
  temporary build-and-run mode with `--run`.
- Check-only mode (`--check`) and verified LLVM IR emission (`--emit-llvm`).
- Repeatable native linker inputs: `--link-object`, `--link-search`, and
  `--link-lib` for executable and `--run` modes.
- `--json` diagnostics, `-q`/`--quiet`, `--help`, and `--version`.
- Options accepted before or after the source path, `--` to end option parsing,
  and output-path collision checks that prevent overwriting compiler inputs.

#### Language

- Scalar types `i64`, `f32`, `f64`, `bool`, and `str`; no implicit numeric
  conversions; IEEE 754 floating-point behavior; checked signed-integer
  overflow.
- Zero-sized `unit` (`()`), usable in locals, generic arguments, and enum
  payloads, including `Result<unit, E>`.
- `let` and `const` bindings, mutable assignment, struct-field updates,
  array/vector element assignment, and enforcement of immutable bindings.
- Expression `if`/`else`, `while`, range and collection `for` loops, and
  value-producing `loop` with `break` values; short-circuiting `&&` and `||`.
- `match` over enums, `bool`, `i64`, and floating-point values, with
  exhaustiveness checks, duplicate and unreachable-arm rejection, and
  recursive payload destructuring.
- Tuples and destructuring patterns for tuples, fixed arrays, and structs.
- Fixed-size arrays `[T; N]` with nesting, indexing, iteration, copying, and
  recursive equality.
- Heap-backed `Vec<T>` sequences with `vec_new`, `vec_push`, indexing,
  iteration, and length queries.
- Named structs with nesting, field access, mutation, and recursive equality.
- Enums with optional ordered payloads, construction, exhaustive matching, and
  recursive equality.
- Immutable strings with content equality, `+` concatenation, printing, and
  rejection of embedded NUL characters.
- Built-ins `print_i64`, `print_f32`, `print_f64`, `print`, `println`,
  `read_i64`, `len`, `vec_new`, and `vec_push`.
- Monomorphized generics for functions, structs, and enums, with argument
  inference, turbofish syntax, inline trait bounds, and a 512-instance
  specialization limit.
- Nominal traits with required functions, explicit implementations, coherence
  and visibility rules, and fully static dispatch, usable as bounds on generic
  declarations.
- Trait default function bodies, inherited and specialized per implementation.
- First-class function values and lambdas, including closures that capture
  locals by value into heap-backed environments.
- Shared and mutable references with conservative lexical borrow checking,
  named lifetimes, shared-reference reborrows, and lifetime-aware returns.
- Typed raw pointers (`*const T` and `*mut T`) with explicit `&raw const` and
  `&raw mut` address formation and unchecked dereference.
- Recoverable errors through the prelude `Result<T, E>` enum and the postfix
  `?` operator.
- Module-level `const` and `let` globals with compile-time constant
  initializers and static storage.
- Hierarchical modules (`mod name;`) with `pub` visibility, qualified paths,
  and private `use path::name [as alias];` imports for modules, functions,
  extern functions, globals, structs, enums, traits, and enum variants.
- Scalar C FFI through `extern "C"` declarations with `i64`, `f32`, and `f64`
  parameters and `i64`, `f32`, `f64`, or `unit` returns, together with native
  linker inputs.

#### Diagnostics

- Structured diagnostics in human-readable and JSON forms, with one-based
  source locations, source excerpts, and carets aligned for tabs and Unicode
  scalar values.
- Parser recovery at top-level declaration boundaries and within function
  bodies and match arms, reporting multiple errors where possible.
- JSON diagnostics containing `severity`, `file`, `line`, `column`,
  `end_column`, and `message`.
- Source identity preserved through module loading and code generation so
  backend errors point at the relevant declaration.

#### Documentation, examples, and testing

- User documentation for the CLI, diagnostics, scalar C FFI, testing, and the
  Vaca language, plus a documentation index.
- Example programs covering arithmetic, control flow, arrays, vectors, structs,
  enums, tuples, generics, traits, closures, references, pointers, modules,
  globals, `Result`, floating-point values, and C FFI.
- Feature-grouped Rust unit and integration tests.
- `scripts/test-examples.sh` to check and run every example entry point.
- A deterministic adversarial corpus covering references and lifetimes, generic
  specialization limits, trait coherence, parser recovery and JSON diagnostics,
  deep modules, imports, overflow, IEEE floating-point values, closures, scalar
  C FFI, and LLVM emission.
- CI for formatting, tests, release builds, examples, and the adversarial
  corpus, plus a tag-driven release workflow that publishes statically linked
  Linux x86_64 binaries and `SHA256SUMS`.
- Apache License 2.0.

[0.15.2]: https://github.com/CodeTease/vacac/releases/tag/v0.15.2
[0.15.1]: https://github.com/CodeTease/vacac/releases/tag/v0.15.1
[0.15.0]: https://github.com/CodeTease/vacac/releases/tag/v0.15.0
[0.14.0]: https://github.com/CodeTease/vacac/releases/tag/v0.14.0
[0.13.0]: https://github.com/CodeTease/vacac/releases/tag/v0.13.0
[0.12.0]: https://github.com/CodeTease/vacac/releases/tag/v0.12.0
[0.11.0]: https://github.com/CodeTease/vacac/releases/tag/v0.11.0
[0.10.0]: https://github.com/CodeTease/vacac/releases/tag/v0.10.0
[0.9.0]: https://github.com/CodeTease/vacac/releases/tag/v0.9.0
[0.8.0]: https://github.com/CodeTease/vacac/releases/tag/v0.8.0
[0.7.0]: https://github.com/CodeTease/vacac/releases/tag/v0.7.0
[0.6.0]: https://github.com/CodeTease/vacac/releases/tag/v0.6.0
[0.5.0]: https://github.com/CodeTease/vacac/releases/tag/v0.5.0
[0.4.0]: https://github.com/CodeTease/vacac/releases/tag/v0.4.0
[0.3.0]: https://github.com/CodeTease/vacac/releases/tag/v0.3.0
[0.2.0]: https://github.com/CodeTease/vacac/releases/tag/v0.2.0
[0.1.0]: https://github.com/CodeTease/vacac/releases/tag/v0.1.0
