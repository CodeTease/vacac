# vacac - Developer Notes

User-facing docs live in `README.md` and `docs/` (indexed by `docs/README.md`);
language semantics belong there. This file covers building, the compiler
pipeline, and developer-facing rules that are easy to break.

## Requirements

- Rust 2024 edition; CI pins 1.100.0 with `rustfmt` and `clippy`
- **LLVM 23**; inkwell uses feature `llvm23-1`. Provide `llvm-config` or
  `llvm-config-23`, or set `LLVM_SYS_231_PREFIX` (CI uses `/usr/lib/llvm-23`)
- C compiler/linker as `cc` (`build.rs` compiles embedded runtime objects;
  generated programs link through it)
- Python 3 for the adversarial corpus

## Commands

| Action | Command |
|---|---|
| Build | `cargo build --release` |
| Test | `cargo test` (CI: `cargo test --locked`) |
| Format | `cargo fmt` |
| Lint | `cargo clippy --all-targets -- -D warnings` |
| Check/run all examples | `scripts/test-examples.sh` (after release build) |
| Build/test tool demos | `scripts/test-demos.sh` (after release build) |
| Adversarial corpus | `python3 tests/fuzz/run.py target/release/vacac` (CI also `-O3`) |
| CodSpeed benchmarks | `bench/codspeed/prepare.sh && codspeed run -m walltime` |
| Full check/test matrices | `p ci`, `p ci-precise`, `p ci-full` if `p` is installed |

`[lints.clippy]` in `Cargo.toml` allows exactly four lints
(`result_large_err`, `too_many_arguments`, `type_complexity`,
`enum_variant_names`), each comment-justified. Everything else must stay
warning-free; add new `allow`s only with a comment explaining why the lint is
wrong here. CI (`.github/workflows/ci.yml`) runs fmt check, clippy with
`--locked -D warnings`, tests, release build, examples, demos, the corpus at
default and `-O3`, and a `VACA_GC_STRESS=1` precise-GC matrix.

## Task runner (`p.toml`)

`p.toml` defines [Pavidi](https://codetease.gitbook.io/pavidi) tasks wrapping
the commands above and both CI jobs. **If `p` is on `PATH`, prefer it** (`p
--list`, `p <task> --dry-run`, `p --env`); don't install it just to run one
task. Tasks are thin wrappers: change behavior in the cargo invocation, Python
runner, or `scripts/` helper, not duplicated in `p.toml`. When editing it,
keep `build` cache `sources`/`outputs` in sync with new stdlib/runtime/source
paths (else a stale `target/release/vacac` is reused), and keep
`[project].version` in sync with `Cargo.toml`. `p gc-sanitizers` skips itself
without Valgrind, `p codspeed` without the CodSpeed CLI.

## Architecture

Pipeline stages, all entered through `src/main.rs`. Before the compiler is
built, **build.rs** compiles `runtime/gc.c`, `runtime/stdlib.c`,
`runtime/concurrency.c`, and `runtime/threads.c` into objects under `OUT_DIR`
that `src/main.rs` embeds with `include_bytes!`:

1. **lexer.rs** - tokens with line/column tracking
2. **parser.rs** - Pratt parser producing `Program`; split under `parser/`
3. **modules/loader.rs** - loads root, nested modules, and in-binary `stdlib/`
4. **modules/resolve.rs** - resolves `use` imports, qualifies names, checks visibility
5. **modules/prune.rs** - prunes unreachable `std` before traits and again after
   monomorphization; user functions remain roots; emit only used std helpers
6. **modules/traits.rs** - validates traits/impls, coherence, impl lowering, inherited default bodies
7. **modules/generics/** - specialization, inference, bounds, static dispatch (512 instance limit)
8. **sema.rs** - type checker; split under `sema/` (scopes, types, borrows, lifetimes, return paths, reachability)
9. **aggregate_validation.rs** - rejects recursive by-value struct/enum/array layouts
10. **codegen.rs** - Inkwell/LLVM 23 backend; verifies module, gives std and
    compiler helpers internal linkage while user functions/entry points stay
    external for native re-entry, applies `default<O1|O2|O3>` plus matching
    machine level, emits object, links via `cc`; `codegen/` split, with
    `codegen/gc.rs` emitting typed scanners, root frames, and collector calls
11. **diagnostic.rs** - structured human and JSON diagnostics

`src/intrinsics.rs` is the single declaration table for compiler-provided
`__std_*` primitives (names, owning modules, fixed signatures): sema derives
visibility and signatures from it; native bodies stay in
`codegen/runtime/stdlib.rs`. Trait calls and bounds resolve to direct calls
during loading/specialization; there are no trait objects or vtables. **Sema and
codegen both check immutability, place assignment, and overlapping mutable
arguments — update both layers when adding a rule.**

Precise GC (`runtime/gc.c`, default; `--gc=off` is legacy leak-until-exit) is a
non-moving mark/sweep heap. Allocation, vector growth, and explicit `collect`
trigger collection. Small objects use aligned size classes/slabs/free lists; the
mark worklist is a reusable buffer. Generational nursery and incremental
sliced majors are default-on (`VACA_GC_GENERATIONAL=0` / `VACA_GC_INCREMENTAL=0`
select legacy paths). Write barriers are emitted from `src/codegen/places.rs`
and closure init; vector push/growth barriers live in the runtime. Vectors
store up to 32 bytes inline in the header; scanners/barriers treat the header as
owner, and inline pin metadata reuses header `Object.count` so `scan_object`
scans headers once via `OBJECT_VECTOR`. Growth/truncation under an active pin
retains a detached inline generation until the last unpin; both modes share the
inline layout, `--gc=off` omits scanners and pin retention. Scalar and managed
`vec_push` inline the no-growth path; managed appends commit via
`vaca_gc_vec_push_commit`. `src/codegen/gc_effect.rs` omits root frames for
functions that cannot reach a collection; indirect/user-FFI/unknown calls stay
may-collect, and GC-inert compiler helpers must not allocate managed memory,
collect, or invoke generated/arbitrary native callbacks. `runtime/vaca_gc.h`
exposes pins, native root scopes, and the native barrier. Std growable byte
buffers push a root slot across the whole helper call.

`runtime/threads.c` registers each Vaca OS thread as a mutator. Root-frame and
native-root-scope stacks are thread-local, while object metadata, barriers,
pins, weak slots, and statistics are synchronized process-wide. Every minor,
complete major, and incremental slice stops all mutators; runtime
join/mutex/scheduler waits use the blocked state, and thread-using programs emit entry and
loop-back-edge safepoints plus managed-data guards for vectors, closure
environments, and mutable globals. `runtime/concurrency.c` keeps one cooperative
executor per Vaca thread and a separate process-wide native worker pool.

`runtime/stdlib.c` is the small native support layer for std directory, clock,
sleep, random, path, environment, and stderr/flush helpers; linked in both GC
modes only when used, while `--check`/`--emit-llvm` just declare its ABI. Native
std/runtime symbols use the reserved `vaca_std_*` prefix (like `vaca_gc_*`).

## Compiler usage

```
vacac <source.vca> [-o <executable>] [--emit-obj <object.o>] [--gc=precise|off] [-O0|-O1|-O2|-O3]
vacac <source.vca> --run [--gc=precise|off] [-O0|-O1|-O2|-O3]
vacac <source.vca> --check [--gc=precise|off]
vacac <source.vca> --emit-llvm <module.ll> [--gc=precise|off] [-O0|-O1|-O2|-O3]
```

Full details in `docs/usage.md`. Highlights: options may surround the source,
`--` ends options; `--link-object/-search/-lib` add native inputs (repeatable,
executable/`--run` only); `--json`, `-q`/`--quiet`, `--help`, `--version`.
Optimization is specified once and rejected with `--check`; omitted selects
`-O1` for `--run`, otherwise no IR pipeline (LLVM default machine level);
`-O0` disables machine optimization and overrides the `--run` default;
`-O1..-O3` run `default<On>` plus matching machine level, with `--emit-llvm`
written after IR passes. GC mode is specified once; precise is default; precise
builds skip the exit drain unless `--gc-finalize` (rejected with `--gc=off` and
`--check`; GC diagnostics force it). Default executable is `a.out`; object comes
from the executable path (`-o bar` writes `bar.o`) unless `--emit-obj`.
`--run` builds in a temp dir; `--check` runs sema and verifies IR with no
artifacts; `--emit-llvm` verifies and writes IR. `--run`, `--check`, and
`--emit-llvm` are mutually exclusive and reject `-o`/`--emit-obj`. Entry point
must be `fn main() -> i64` in the root; the C-ABI wrapper returns its low 8 bits.

## Testing

Integration tests are rooted at `tests/compiler.rs` and grouped by feature under
`tests/compiler/`; shared helpers are in `tests/compiler/common/mod.rs`. Each
test invokes `env!("CARGO_BIN_EXE_vacac")`, writes a temporary `.vca` under
`std::env::temp_dir()`, compiles, runs, asserts stdout/status, and cleans up.
Unit tests also live beside sema and CLI code. See `docs/testing.md` for GC
fixtures, stress env vars, sanitizer matrix, and benchmark harness details.

- `tests/compiler/gc.rs` covers precise roots under `VACA_GC_STRESS=1` at
  `-O0`/`-O3`, `std::process::exit`, pins via `runtime/vaca_gc.h`, `vaca_gc_*`
  reservation, and generational/incremental defaults plus fallbacks.
  `scripts/test-gc-sanitizers.sh` runs every GC fixture under Valgrind and
  ASan/UBSan; generational fixtures use `VACA_GC_VERIFY`/`VACA_GC_STRESS_MINOR`,
  incremental fixtures use tiny slices and assert pause fields.
- `scripts/test-examples.sh` checks and runs top-level `examples/*.vca` and
  nested `main.vca` outside `examples/demos/` (module impl files excluded),
  feeding `42` to `read_number.vca`, honoring `VACAC=`. `scripts/test-demos.sh`
  checks/builds/tests `examples/demos/` tools (`json`, `vacacut`, `vacawc`)
  with their C shims and own CLI suites.
- `tests/fuzz/run.py` is a deterministic adversarial corpus (references,
  lifetimes, limits, coherence, parser recovery/JSON, modules, overflow, floats,
  closures, C FFI); expected failures/traps are intentional and the runner fails
  on panics or unexpected success. Limitations are in `tests/fuzz/README.md`.

## Gotchas

Language semantics are documented in `docs/language/`; these are the
developer-facing rules most likely to be broken or forgotten.

- Integer literal `9223372036854775808` is legal only under unary minus
  (`i64::MIN`). Signed `i64` add/sub/mul/negate trap on overflow. Div/rem by
  zero, `i64::MIN / -1` or `% -1`, negative shift counts, and shifts >= 64 exit 1.
- `const` bindings, `for` variables, and reference bindings are immutable;
  direct, field, and element assignment through them is rejected in **both**
  sema and codegen. Reference bindings must be `const` and cannot be
  reassigned. `let` is mutable. A `const` vector handle can still be appended
  to or have elements mutated.
- Functions return via `return expr;` or final expression, all paths yielding a
  value; `unit` functions may end without a value or use `return;`. `unit` is a
  zero-sized type usable in locals, generic arguments, and enum payloads
  (`Result<unit, E>` works with `?`), but not as parameters, struct fields,
  tuple/array/vector elements, or globals. `print_i64`, `print`, `println`,
  `vec_push` return unit and can't be bound/used as values.
- Unsuffixed float literals are `f64` (`1.25f32` for `f32`); no implicit numeric
  conversions. `Result<T, E>` is a prelude enum. Built-ins: `print_i64`,
  `print_f32` (9 sig digits + newline), `print_f64` (17 + newline), `print`
  (no newline), `println`, `read_i64` (signed decimal; bad/out-of-range input
  exits 1), `len`, `vec_new` (needs expected `Vec<T>`), `vec_push`.
- Empty array literals need an explicit type. Array/vector indexes are `i64`;
  negative/out-of-range exits 1. Structs/enums allow by-value nested aggregates,
  but recursive by-value layouts are rejected (vectors/pointers break cycles).
- Reserved names: built-ins above, `weak_new`, `weak_get`, `weak_is_alive`,
  `printf`, `strcmp`, `vaca_main`, `getchar`, `exit`, `strlen`, `malloc`,
  `realloc`, `memcpy`, `vaca_alloc`, `vaca_str_concat`, `vaca_vec_new`,
  `vaca_vec_push`, all `vaca_gc_*`, `vaca_thread_*`, `vaca_std_*`, and `__std_*` intrinsics; the
  type `Weak`; `Self`; the top-level `std` namespace; and extern C symbols may
  not collide with these or `main`. `vaca_gc_*`/`vaca_thread_*`/`vaca_std_*`
  stay reserved even with `--gc=off`.
- Prelude defines `Option<T>` and `Result<T, E>` in `std::prelude`; user
  declarations can shadow short names. `std` sources under `stdlib/std/` are
  embedded with `include_str!` and pruned as described in Architecture.
- Shifts/bitwise require `i64`; arithmetic/comparisons are type-matched (no
  float/int mixing); `&&`/`||` short-circuit. See `docs/language/control-flow.md`
  for `match` (ordered arms, full pattern-matrix exhaustiveness/unreachability,
  irrefutable `let`/`const` patterns) and `docs/language/enums.md` (float match
  uses IEEE equality, signed zeros equal for duplicate checks, never matches
  NaN, requires a wildcard).
- Traits are nominal `impl Trait for Type` with static dispatch; impl identity =
  trait + `Self` + trait args; generic traits/trait functions and per-instantiation
  bounds with a proof-depth guard; impls rewritten to unspellable names;
  overlapping impl heads rejected conservatively; inherited default bodies are
  specialized per impl, keep the trait's module for privacy, and are checked once
  per impl. `<Type as Trait<A>>::function::<U>(...)` is the qualified form
  (`Trait::<A>::function` is ambiguous). No `dyn Trait`, method syntax, orphan
  rule, supertraits, associated items, lifetime-generic trait functions, or
  reference trait arguments. Details: `docs/language/traits.md`.
- Generics are monomorphized; inference when possible; turbofish requires all
  parameters; >512 concrete instances rejected.
- Lambdas use annotated `fn(T) -> U { ... }`; captures copy by value into a heap
  environment shared by closure copies (mutable captures persist across calls;
  `const` bindings/loop vars stay immutable; capture slots can't be borrowed or
  addressed). Lambdas return references only from their own reference
  parameters. Function values compare by code and environment pointer; global
  function-value initializers unsupported. Details:
  `docs/language/functions-and-closures.md`.
- Globals use `const`/`let` with compile-time constant initializers; calls,
  mutable-global dependencies, and cycles are rejected; no startup initializer.
- `str` is `ptr` to a NUL-terminated global constant, deduplicated per module;
  `std::str` parsing/slicing/search is byte-oriented (slices reject non-UTF-8
  boundaries). `+` allocates via runtime helper; `==`/`!=` use `strcmp`; `\0`
  escapes and raw `0x00` rejected in lexer; other operators are type errors.
- References use NLL across arms/back-edges; shared refs may live in aggregates,
  vectors, captures, static globals; mutable refs only in structs, enums,
  tuples, and fixed arrays. Aggregates containing `&mut` are affine (move, not
  copy; `&mut *place` reborrows; partial moves leave other fields usable).
  Named lifetimes tie returns to eligible parameters; indirect calls and unknown
  capture effects conservatively propagate same-kind references. Fresh
  `&mut place` must initialize a `const` local or aggregate component; one call
  or aggregate constructor can't receive overlapping mutable origins in multiple
  positions; `'static` ref results are unsupported; raw pointers are unchecked and
  don't implicitly become references. Full rules: `docs/language/references-and-pointers.md`.
- C FFI: `extern "C" fn name(...) -> T;` accepts `i64`, `f32`, `f64`, `str`,
  typed raw pointers; results may also be `unit`. `str` is non-null
  NUL-terminated `const char *` (null result traps via wrapper); raw-pointer
  results stay nullable. No aggregate-layout, safe-reference, boolean, or
  variadic FFI. Vaca functions stay externally linkable; std/compiler helpers
  are internal, not a native ABI. Details: `docs/c-ffi.md`.
- Modules use `mod name;` (`name.vca` or `name/mod.vca`); cross-module
  declarations must be `pub`, names use `::`, only root defines `main`. `use
  path::name [as alias];` imports modules, functions, extern functions, globals,
  structs, enums, traits, or variants; paths resolve relative to the declaring
  module then root. Imports are private (no `pub use`/glob; aliases
  collision-checked; private targets rejected). Details: `docs/language/modules.md`.
- Parser recovery reports multiple diagnostics in recovery order (not source
  order). Any parser/module-loading diagnostic stops before sema/codegen.
- Object files land next to the executable by default. Output paths are checked
  before writing: executable, object, and `--emit-llvm` paths may not resolve to
  the root source, a module source, or a `--link-object` input, and executable
  and object paths must differ. Hard links and symlinks count as collisions.
