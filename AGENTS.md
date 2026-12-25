# vacac - Developer Notes

User-facing docs live in `README.md` (the landing page) and `docs/` (the full
guides, indexed by `docs/README.md`). This file covers building, the compiler
pipeline, and rules that are easy to break.

## Requirements

- Rust with the 2024 edition; CI pins 1.100.0 with the `rustfmt` and `clippy`
  components
- **LLVM 23**; inkwell uses feature `llvm23-1`. Provide `llvm-config` or
  `llvm-config-23`, or set `LLVM_SYS_231_PREFIX` (CI uses `/usr/lib/llvm-23`)
- C compiler/linker as `cc`; `build.rs` compiles the embedded runtime objects
  and generated programs are linked through it
- Python 3 for the adversarial corpus

## Commands

| Action | Command |
|---|---|
| Build | `cargo build --release` |
| Test | `cargo test` (CI uses `cargo test --locked`) |
| Format | `cargo fmt` |
| Lint | `cargo clippy --all-targets -- -D warnings` |
| Check/run all examples | `scripts/test-examples.sh` (after `cargo build --release`) |
| Build/test tool demos | `scripts/test-demos.sh` (after `cargo build --release`) |
| Adversarial corpus | `python3 tests/fuzz/run.py target/release/vacac` |
| Optimized corpus | `python3 tests/fuzz/run.py target/release/vacac -O3` |
| CodSpeed benchmarks | `bench/codspeed/prepare.sh && codspeed run -m walltime` (CI: `.github/workflows/codspeed.yml`) |
| Full check/test matrices | `p ci`, `p ci-precise`, `p ci-full` when the Pavidi `p` runner is installed (see below) |

`[lints.clippy]` in `Cargo.toml` allows exactly four lints (`result_large_err`,
`too_many_arguments`, `type_complexity`, `enum_variant_names`), each with a
comment. Everything else must stay warning free; add a new `allow` only with a
comment explaining why the lint is wrong for this codebase. GitHub Actions
(`.github/workflows/ci.yml`) checks `cargo fmt --all -- --check`, runs
`cargo clippy --all-targets --locked -- -D warnings`, runs tests, builds the
release compiler, checks and runs all examples, builds and tests the tool demos,
runs `tests/fuzz/run.py` with both the default settings and `-O3`, and runs a
precise-GC stress matrix with `VACA_GC_STRESS=1`.

## Task runner (`p.toml`)

Pavidi is part of CodeTease.

`p.toml` at the repository root defines
[Pavidi](https://codetease.gitbook.io/pavidi) tasks that wrap the commands above
and both CI jobs. **If `p` is already on `PATH`, prefer it** over retyping
multi-step sequences: `p fmt-check`, `p clippy`, `p test`, `p examples`,
`p fuzz`, `p fuzz-o3`, `p gc-sanitizers`, `p bench`, `p codspeed`,
`p ci` (the CI `build` job), `p ci-precise` (the `precise-gc` job), and
`p ci-full` (both jobs plus the Valgrind/ASan matrix). Use `p --list` to see
every task, `p <task> --dry-run` to preview it, and `p --env` to inspect the
resolved `[env]`. If `p` is not installed, run the commands in the table
directly; do not install it only to run one task.

The tasks are thin wrappers, so behavior changes belong in the underlying
`cargo` invocation, Python runner, or `scripts/` helper, not duplicated in
`p.toml`. Two details matter when editing the file: `build` caches on
`sources`/`outputs`, so a new stdlib, runtime, or source path must be added
there or a stale `target/release/vacac` can be reused; and `[project].version`
duplicates `Cargo.toml`. `p gc-sanitizers` skips itself when Valgrind is
missing and `p codspeed` when the CodSpeed CLI is missing. Pavidi 0.3.0, which
these tasks were verified against, does not deduplicate a shared dependency
within one invocation, so script tasks each re-enter `build`; the first call
builds and the later ones hit the cache.

## Architecture

Pipeline stages, all entered through `src/main.rs`. Before the compiler is
built, **build.rs** compiles `runtime/gc.c` and `runtime/stdlib.c` into object
files under `OUT_DIR`, which `src/main.rs` embeds with `include_bytes!`:

1. **lexer.rs** - tokenizes `.vca` source into `Vec<Token>` with line/column tracking
2. **parser.rs** - Pratt parser producing `Program`; split across `parser/declarations.rs`, `expressions.rs`, `matching.rs`, `statements.rs`
3. **modules/loader.rs** - loads the root and nested module sources, plus the in-binary `stdlib/` tree, into one `Program`
4. **modules/resolve.rs** - resolves per-module `use` imports, qualifies names, and enforces module visibility
5. **modules/prune.rs** - removes unreachable `std` declarations before trait
   preparation, then removes unreachable concrete `std` functions and globals
   again after monomorphization; user functions remain roots so native code can
   re-enter them. Native std helpers are emitted only for surviving modules
6. **modules/traits.rs** - validates traits and impls, checks coherence, lowers impl functions, and materializes inherited default bodies as specialized impl functions
7. **modules/generics/** - specializes functions, structs, and enums; inference, validation, trait bounds, and static trait dispatch (512 instance limit)
8. **sema.rs** - type checker: scopes, signatures, immutability, place-based borrows, named lifetimes, return paths and unreachable code; split across `sema/` (declarations, expressions, matching, places, statements, types)
9. **aggregate_validation.rs** - rejects recursive by-value struct/enum/array layouts; called from sema
10. **codegen.rs** - Inkwell/LLVM 23 backend; builds and verifies the module, gives standard-library functions and compiler-emitted helpers internal linkage while keeping user functions and entry points external for native re-entry, applies the selected `default<O1>`/`default<O2>`/`default<O3>` pass pipeline and matching target-machine optimization level, emits an object file, then links with external `cc`; split across `codegen/`, with `codegen/gc.rs` emitting typed scanners, root frames, and collector calls for `--gc=precise`
11. **diagnostic.rs** - structured diagnostics with human-readable and JSON rendering

`src/intrinsics.rs` is the single declaration table for compiler-provided
`__std_*` primitives: names, owning standard-library modules, and fixed
signatures. Sema derives visibility and signatures from it, and
`is_std_intrinsic` delegates to it. Code generation still supplies each native
body in `codegen/runtime/stdlib.rs`.

Trait calls and bounds are fully resolved to ordinary direct calls during module
loading and generic specialization; there are no trait objects or runtime
vtables. Checkers exist in **both sema.rs and codegen.rs** for immutability,
place assignment, and overlapping mutable arguments. If you add a rule, update
both layers.

`runtime/gc.c` implements the precise collector, which is enabled by default.
`build.rs` compiles it into an object file that `src/main.rs` embeds with
`include_bytes!` and links into default and `--gc=precise` executables and
`--run` builds; `--check` and `--emit-llvm` only declare its ABI. The collector is a non-moving
mark/sweep heap: allocations keep fixed addresses, and allocation, vector
growth, and explicit `std::gc::collect()` or `vaca_gc_collect()` calls trigger
collection. Small objects are rounded to aligned size
classes, carved from slabs, and recycled through per-class free lists; the mark
worklist is a reusable metadata buffer rather than an intrusive object field.
`VACA_GC_GENERATIONAL=1` (the default) adds a logical nursery
(`young_objects`) with in-place promotion and slot-level remembered edges.
`VACA_GC_INCREMENTAL=1` (the default) splits major mark/sweep work into bounded
allocation safepoints, resuming large vector-buffer scans at element
boundaries. Setting either variable to `0` selects the legacy path. Write
barriers are emitted from `src/codegen/places.rs` and closure initialization;
vector push/growth barriers live in the runtime. Vectors store up to 32 bytes of
elements inline in their header; wider elements allocate only the base vector header.
Runtime scanners and barriers use the header as owner for inline storage.
Growth or truncation under an active native pin retains a detached inline
generation until the last pin is released. Inline pin metadata reuses the
vector header's `Object.count` field, so `scan_object` scans vector headers once
via `OBJECT_VECTOR`. Both GC modes implement the same inline layout, while
`--gc=off` omits scanners and pin retention. Scalar and managed `vec_push` calls
inline the no-growth path; managed appends commit barriers and buffer counts
through `vaca_gc_vec_push_commit`. `src/codegen/gc.rs` generates
the typed scanners and root metadata that the C runtime walks, and
`runtime/vaca_gc.h` exposes pins, native root scopes, and the native write
barrier. Standard-library growable byte buffers push a native root slot for the
whole helper call so an incremental cycle cannot free them between growths.
`src/codegen/gc_effect.rs` computes which generated functions can reach a
collection and omits root frames from the rest. Collection is cooperative, so a
function without an allocation or collection call needs no published roots.
Calls through function values, user FFI, and unknown declarations stay
may-collect; compiler-owned helpers classified as GC-inert must never allocate
from the managed heap, trigger collection, or invoke generated or arbitrary
native callbacks.

`runtime/stdlib.c` is the small native support layer for the standard library.
`build.rs` compiles it into an object file that `src/main.rs` embeds with
`include_bytes!` and links into executable and `--run` builds that use its
directory, clock, sleeping, random, path, environment, or stderr/flush helpers,
in both GC modes. `--check` and `--emit-llvm` only declare its ABI. Native
standard-library and runtime symbols use the `vaca_std_*` prefix, which is
reserved like `vaca_gc_*`.

## Compiler usage

```
vacac <source.vca> [-o <executable>] [--emit-obj <object.o>] [--gc=precise|off] [-O0|-O1|-O2|-O3]
vacac <source.vca> --run [--gc=precise|off] [-O0|-O1|-O2|-O3]
vacac <source.vca> --check [--gc=precise|off]
vacac <source.vca> --emit-llvm <module.ll> [--gc=precise|off] [-O0|-O1|-O2|-O3]
```

Options may appear before or after the source path; `--` ends option parsing.
Add `--link-object <path>`, `--link-search <dir>`, and `--link-lib <name>` for
native inputs (repeatable, executable and `--run` only). `--json` renders errors
as JSON, `-q`/`--quiet` suppresses success messages, and `--help`/`--version` are
available. An optimization level may be specified once and is rejected with
`--check`. Omitting it selects `-O1` for `--run`; other modes preserve the
historical no-IR-pipeline behavior with LLVM's default machine-code
optimization level. `-O0` also disables machine-code optimization and
overrides the `--run` default. `-O1`/`-O2`/`-O3` run
`default<O1>`/`default<O2>`/`default<O3>` and use the matching machine level;
`--emit-llvm` writes the module after those IR passes.

Precise tracing collection, a non-moving mark/sweep heap, is the default and can
also be selected explicitly with `--gc=precise`. `--gc=off` selects the legacy
leak-until-exit allocation behavior. Executable and `--run` builds link the
embedded object built by `build.rs` from `runtime/gc.c` when precise GC is
enabled and the embedded object built from `runtime/stdlib.c` when the program
uses native standard-library helpers; `--check` and `--emit-llvm` declare the
same runtime ABI without linking it. The mode may be specified only once. By
default a precise build leaves its heap for the OS to reclaim at process exit;
`--gc-finalize` requests the full drain, and GC diagnostics force it. The flag
is rejected with `--gc=off` and `--check`.

The default executable is `a.out`. The object file is derived from the
executable path unless `--emit-obj` is given (`-o bar` writes `bar.o`).
`--run` builds in a temporary directory and runs the result. `--check` runs
sema and builds and verifies the LLVM module without writing artifacts.
`--emit-llvm` verifies the module and writes IR. `--run`, `--check`, and
`--emit-llvm` are mutually exclusive and cannot be combined with `-o` or
`--emit-obj`.

Entry point must be exactly `fn main() -> i64` in the root source. The emitted
C-ABI wrapper returns its low 8 bits as the process exit status.

Types: `i64`, `f32`, `f64`, `bool`, `str`, tuples, fixed arrays `[T; N]`,
vectors `Vec<T>`, named structs and enums, function types `fn(T) -> U`, shared
and mutable references `&T`/`&mut T`, and raw pointers `*const T`/`*mut T`.
`unit` is a zero-sized value: `()` is its literal and `()`/`unit` name the
type. Unit values can be bound to locals, used as generic arguments, and stored
in enum payloads (`Result<unit, E>` works with `?`). Unit parameters, struct
fields, tuple/array/vector elements, and globals remain unsupported. Unsuffixed
float literals are `f64`; an `f32` suffix such
as `1.25f32` produces an `f32`. There are no implicit numeric conversions.
`Result<T, E>` is a compiler-provided prelude enum; `?` propagates its error.
Built-ins are `print_i64(i64)`, `print_f32(f32)` (9 significant digits plus
newline), `print_f64(f64)` (17 significant digits plus newline), `print(str)`
(no newline), `println(str)`, `read_i64() -> i64` (signed decimal token from
stdin; invalid or out-of-range input exits 1), `len(array_or_vector) -> i64`,
`vec_new()` (needs an expected `Vec<T>` type), and `vec_push(vector, value)`
(returns unit).

## Testing

Integration tests are rooted at `tests/compiler.rs` and grouped by feature in
`tests/compiler/` (`cli`, `runtime`, `language` with `control_flow`,
`diagnostics`, and `semantics`/`values` submodules, `strings`, `arrays`,
`vectors`, `structs`, `enums`, `tuples`, `generics`, `traits`, `function_values`,
`gc`, `globals`, `pointers`, `references`, `results`, `ffi`, `floats`, `bitwise`,
`equality`, `matching_loops`, `optimization`, and `modules`). Shared helpers are in
`tests/compiler/common/mod.rs`. Each test invokes the already-built binary via
`env!("CARGO_BIN_EXE_vacac")`, writes a temporary `.vca` under
`std::env::temp_dir()`, compiles, runs, asserts stdout/status, and removes the
directory. Unit tests also live beside sema and CLI code.

`tests/compiler/gc.rs` covers precise-mode roots under `VACA_GC_STRESS=1` at
`-O0` and `-O3`, shutdown through `std::process::exit`, native pin/unpin through
`runtime/vaca_gc.h`, reservation of the whole `vaca_gc_*` runtime-symbol
prefix, and the default-on generational/incremental modes with their explicit
fallbacks. `scripts/test-gc-sanitizers.sh` runs every GC fixture at `-O0`/`-O3`
under Valgrind and ASan/UBSan. The generational fixtures
cover nursery reclamation, promotion, old-to-young struct/vector/closure edges,
vector growth, and large old objects at `-O0`/`-O3` with `VACA_GC_VERIFY` and
`VACA_GC_STRESS_MINOR`; the incremental fixtures mutate live graphs between
tiny slices, allocate during marking and sweeping, drop roots, and assert slice
pause fields. Long-line and long-file helper growth is also run with
`VACA_GC_INCREMENTAL=1` and a one-object slice budget.

`scripts/test-examples.sh` checks and runs every top-level `examples/*.vca` and
nested `main.vca` entry point outside `examples/demos/` (module implementation
files are not independent programs), using `--check` and `--run`. It supplies
`42` to `read_number.vca` and accepts `VACAC=/path/to/vacac`.
`scripts/test-demos.sh` checks, builds, and tests the full CLI tools under
`examples/demos/` (`json`, `vacacut`, `vacawc`), which link native C shims and
run their own command-line test suites.

`tests/fuzz/run.py` is a deterministic adversarial corpus for references,
lifetimes, generics limits, trait coherence, parser recovery/JSON diagnostics,
deep modules, overflow, IEEE floats, closures, and C FFI. Expected
compile failures and runtime traps are intentional; the runner checks messages
and exit statuses and fails on a compiler panic or unexpected success. Its
`README.md` documents current limitations.

## Gotchas

- Integer literal `9223372036854775808` (u64 max) is accepted only under unary minus, producing `i64::MIN`. Positive use outside `-` errors.
- Signed `i64` add, subtract, multiply, and negate trap on overflow. Division/remainder by zero, `i64::MIN / -1` or `% -1`, a negative shift count, and a shift count of 64 or more exit with status 1.
- `const` bindings, `for` loop variables, and reference bindings are immutable. Direct assignment and struct-field or array-element assignment through them are rejected at both sema and codegen layers. Reference bindings must be `const` and cannot be reassigned. `let` bindings remain mutable. A `const` vector handle can still be appended to or have elements mutated; only rebinding is forbidden.
- Function bodies return via `return expr;` or a final expression; all paths must produce a value. `unit` functions may finish without a value or use `return;`.
- `print_i64`, `print`, `println`, `vec_push` return unit; their results cannot be bound or used as values. `unit` is not a parameter, struct field, vector element, or enum payload type.
- Empty array literals need an explicit array type. Array and vector indexes are `i64`; negative or out-of-range indexes exit with status 1.
- Structs and enums support by-value fields containing arrays, tuples, enums, and other structs. Recursive by-value layouts are rejected; vectors and pointers break the cycle because they are indirect.
- Reserved names: `print_i64`, `print_f32`, `print_f64`, `print`, `println`, `read_i64`, `len`, `vec_new`, `vec_push`, `weak_new`, `weak_get`, `weak_is_alive`, `printf`, `strcmp`, `vaca_main`, `getchar`, `exit`, `strlen`, `malloc`, `realloc`, `memcpy`, `vaca_alloc`, `vaca_str_concat`, `vaca_vec_new`, `vaca_vec_push`, every name with the `vaca_gc_` prefix, every name with the `vaca_std_` prefix, and the compiler-owned `__std_*` intrinsics. The type name `Weak` is reserved. The whole `vaca_gc_` and `vaca_std_` prefixes are reserved by sema and generic specialization even in `--gc=off` builds. `Self` cannot name a user type, the top-level `std` namespace is reserved for the embedded library, and extern C symbols may not collide with these or `main`.
- The prelude defines `Option<T>` and `Result<T, E>` in `std::prelude`; ordinary user declarations can shadow their short names. `std` sources live under `stdlib/std/` and are embedded with `include_str!`; unreachable std declarations are pruned before trait preparation and concrete std functions are pruned again after monomorphization, before sema, and only used std runtime helpers are emitted.
- Shift and bitwise operators require `i64` operands; arithmetic and comparisons are type-matched with no float/int mixing. `&&` and `||` short-circuit. Float `match` patterns use IEEE equality, treat signed zeros as equal for duplicate checks, never match NaN, and require a wildcard arm.
- `match` arms are ordered and only the first matching arm runs. Scalar, tuple, array, struct, and enum patterns nest to any supported depth, and an aggregate scrutinee may use several arms. Exhaustiveness and unreachability are computed from the whole pattern matrix, so covering each field independently is not enough; booleans and enums need every constructor, while integer and float positions still need a catch-all. `let`/`const` patterns remain irrefutable and reject variants and literals.
- Traits use nominal `impl Trait for Type` blocks and static dispatch. Traits and trait functions may declare type parameters; an impl is identified by the trait, `Self`, and every trait argument, while function type arguments only select a specialized member. Trait arguments and function arguments are inferred from value arguments or supplied with `<Type as Trait<A>>::function::<U>(...)`; `Trait::<A>::function` is rejected as ambiguous. Bounds are checked per concrete instantiation, including trait parameter bounds and impl parameter bounds, with a bounded proof-depth guard for expanding chains. Impl functions are rewritten to unspellable internal names, and overlapping impl heads (target plus trait arguments) are rejected conservatively. Trait functions may end in a default body; an impl that omits the function inherits a copy specialized with `Self` replaced by the impl target, trait parameters replaced by the impl's trait arguments, and function parameters renamed on collision with impl parameters. Inherited bodies keep the trait's module for privacy checks, call sibling functions through `<Self as Trait<...>>::function(...)`, and are type-checked once per implementation (a trait with no impls only has its bodies resolved). Explicit impls override defaults and must match the trait signature, including function generic arity and bounds. No `dyn Trait`, method syntax, orphan rule, supertraits, associated items, lifetime-generic trait functions, or reference trait arguments yet.
- Generics are monomorphized. Type arguments are inferred when possible; turbofish requires every parameter. More than 512 concrete instances is rejected.
- Lambdas use a fully annotated `fn(T) -> U { ... }` signature. Captures are copied by value into a heap environment when the lambda is evaluated. With `--gc=off` that environment is retained until process exit; precise GC reclaims it once the closure and all of its copies are unreachable. Closure copies share that environment, so mutable captures persist across calls and remain independent from separately evaluated lambdas; `const` bindings and loop variables stay immutable inside the closure. Capture slots cannot be borrowed or addressed. A lambda may return a reference only when the reference originates from one of its own reference parameters; captured references and locals cannot escape. Function values compare by code and environment pointer. Global function-value initializers are unsupported.
- Globals use `const` or `let` with compile-time constant initializers. Function calls, mutable-global dependencies, and initializer cycles are rejected, and there is no startup initializer execution.
- `str` is an LLVM `ptr` to a NUL-terminated global constant, deduplicated per module. `std::str` exposes byte-oriented parsing, slicing, and search; slices reject non-UTF-8 boundaries. `+` calls a runtime helper and returns a heap allocation; `--gc=off` retains it until process exit, while precise GC may reclaim it once no live reference remains. `==`/`!=` call `strcmp`. `\0` escapes and raw `0x00` bytes are rejected in the lexer. Other operators on `str` are type errors.
- References are checked with non-lexical lifetimes: a loan ends at the last use of the references derived from it, tracked across `if`/`match` arms and loop back edges, and a reference that is never used holds no loan. Shared references can be stored in structs, enums, tuples, fixed arrays, vectors, closure captures, and static globals; mutable references are limited to structs, enums, tuples, and fixed arrays. Aggregates containing `&mut T` are affine: they move rather than copy, mutable-reference fields move when read as values, and `&mut *place` reborrows a field in place. Moved fields can be restored by assignment, and partial moves keep unrelated fields usable while making the whole value unavailable; moving borrowed content, moving through a non-constant index, and overlapping mutable capabilities in one aggregate are rejected. Shared references remain copyable. A fresh `&mut place` must initialize a `const` local or an aggregate component. Named lifetimes support shared and mutable reference returns tied to eligible parameters, including aggregates that carry the lifetime, forwarding calls, and `if`/`match` selections. Function values and lambdas may return references too: a function type with a reference result needs a matching-kind reference parameter, a lambda may only return a reference originating from one of its own parameters, and indirect calls conservatively propagate every same-kind reference argument. Function values also carry capture origins: closures capturing reference parameters may be returned and keep the caller place loaned, while closures capturing block locals cannot escape. Per-function capture effects avoid extending loans for ignored arguments; unknown, recursive, or function-valued-parameter effects conservatively treat every argument as a capture source. Storing a function-bearing parameter through caller-owned mutable storage is rejected. A `'static` reference result is unsupported for named functions, function types, and lambdas. One call or aggregate constructor cannot receive overlapping mutable-reference origins in multiple positions. Raw pointers are typed but unchecked and cannot implicitly become references.
- C FFI: `extern "C" fn name(...) -> T;` accepts `i64`, `f32`, `f64`, `str`, and typed raw-pointer parameters; results may also be `unit`. `str` is a non-null NUL-terminated `const char *`; a null `str` result traps via an internal wrapper. Raw-pointer results stay nullable. No aggregate-layout, safe-reference, boolean, or variadic FFI. The C symbol is the declared name. User-defined Vaca functions remain externally linkable so native code can enter them by symbol; standard-library functions and compiler-generated helpers are internal and are not a native ABI.
- Hierarchical modules use `mod name;`; child source may be `name.vca` or `name/mod.vca`, relative to the declaring module file. Cross-module declarations must be `pub`, names are qualified with `::`, and only the root defines `main`. `use path::name [as alias];` imports a module, function, extern function, global, struct, enum, trait, or enum variant into one module; paths resolve relative to the declaring module and then the root. Imports are private to that module (no `pub use` or glob imports; grouped imports with aliases are supported), aliases are collision-checked against local declarations and submodules, private targets are rejected, and directly imported enum variants work as values, call targets, and match patterns.
- Parser recovery reports multiple diagnostics where possible in recovery order, not necessarily source order. Any parser or module-loading diagnostic stops compilation before sema and codegen.
- Object files land next to the output executable by default. Output paths are checked before anything is written: the executable, object file, and `--emit-llvm` path may not resolve to the root source, a module source, or a `--link-object` input, and the executable and object paths must differ. Hard links and symlinks count as collisions.
