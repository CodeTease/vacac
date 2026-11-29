# TODO

## Language features

* [x] Define and test signed `i64` overflow semantics: addition, subtraction, multiplication, and negation trap at runtime; the minimum literal remains valid.
* [x] Scalar `f32` / `f64` support, including suffixed literals, arithmetic, comparisons, functions, and printing.
* [x] Floating-point values in arrays, vectors, structs, enums, and match patterns.
* [x] User-defined generics / parametric polymorphism for functions, structs, and enums (monomorphized functions, structs, and enums; inferred arguments, full explicit turbofish arguments, and inline trait bounds).
* [x] Non-capturing lambdas and first-class function values (locals, parameters, returns, indirect calls, and function types).
* [x] Capturing closures with immutable by-value environments retained until process exit.
* [x] Function values and captured closures in fixed arrays and vectors.
* [x] Global and module-level constants or variables (compile-time initializers, static storage, qualified module access).
* [x] Module imports and aliases with `use path::name [as alias];`, including collision, privacy, and parser-recovery checks across functions, globals, types, traits, and variants.
* [x] Destructuring patterns for structs, arrays, and tuples; tuple types and values.
* [x] Make `unit` a zero-sized value with a `()` literal, locals, generic arguments, and enum payloads, enabling `Result<unit, E>` and `?` for fallible side-effect-only operations.
* [x] Typed raw pointers (`*const T` / `*mut T`) with explicit raw address-taking and dereference; restricted lexical `&mut T` borrows.
* [x] Bounded named lifetimes and safe-reference borrowing (shared references can be returned from matching shared-reference parameters and propagated through direct named-function calls, local aliases, reborrows, and `if`/`match` joins; local loans use conservative lexical place tracking; references remain unavailable in aggregates, globals, closures, and function-value returns; NLL is deferred).
* [x] Scalar external C FFI declarations and calls (`i64`, `f32`, `f64`, and `unit` returns), with native linker inputs for executables and `--run`.
* [x] Interfaces / traits / protocols.
* [x] Default function bodies in traits, including inherited body specialization, visibility, and static-dispatch tests.
* [x] Generic traits and generic trait functions, including inference, coherence, visibility, and specialization-limit coverage.
* [x] Persistent mutable owned closure captures, with closure aliases sharing environment state and separately created closures remaining independent.
* [x] Unit-producing statement matches that skip result PHI construction.
* [x] Generalized aggregate and nested matching with multiple dispatch arms, nested variant and scalar patterns, and exhaustive/unreachable-arm analysis.
* [x] Mutable-reference reborrowing and named-lifetime returns, preserving overlap and local-escape checks.
* [ ] Non-lexical lifetimes that end shared and mutable loans at last use across branches and loops.
* [ ] ~~Object-oriented features such as methods, classes, inheritance, and polymorphism.~~
* [ ] Macros and compile-time metaprogramming.

## Runtime and libraries

* [x] Practical raw-pointer and C-string interoperability: `str` and typed raw pointers in extern signatures, typed null pointers and pointer equality, and raw address-taking for aggregate and vector subplaces, with documented ABI and string-lifetime rules.
* [ ] Automatic memory management (reference counting or garbage collection); currently heap-backed vectors and concatenated strings are retained until process exit.
* [x] Standard library beyond the current built-ins: a shadowable `Option`/`Result` prelude and embedded `std` modules for strings, vectors, math, I/O, files, arguments, process exit, traits, and a hash map, with demand-driven loading.
* [x] Recoverable error handling with the built-in generic `Result<T, E>` prelude enum and postfix `?` propagation; runtime faults still terminate the process.
* [ ] Async/await and concurrency (threads / multithreading).

# Standard Library

* [ ] Numeric conversion and float formatting intrinsics: `to_f64`/`to_f32` from `i64`, truncating `to_i64`, `to_i64_lossy`, and `str` formatting for `f64`, `f32`, `bool`, and an `i64` radix. There is currently no way to convert between integer and floating types or print a computed float, because `as` casts do not exist.
* [ ] `Option`/`Result` helpers: `option_is_some`, `option_unwrap_or`, `option_map`, `option_ok_or`, `result_is_ok`, `result_unwrap_or`. Every call site currently hand-writes a `match`.
* [ ] `std::str` text helpers: `trim`, `trim_start`, `trim_end`, `strip_prefix`, `strip_suffix`, `split`, `split_whitespace`, `join`, `replace`, `rfind`, `find_all`, `repeat`, `to_ascii_upper`, `to_ascii_lower`, `reverse`, `char_count`, `parse_bool`, `is_empty`, `to_string_bool`.
* [ ] `std::vec` helpers: `vec_contains<T: Eq>`, `vec_index_of<T: Eq>`, `vec_reverse`, `vec_extend`, `vec_clone`, `vec_first`, `vec_last`, `vec_is_empty`, `vec_fill`, `vec_binary_search<T: Ord>`, and a public `vec_swap` (currently a private helper).
* [ ] `std::math` integer helpers and constants: `gcd`, `lcm`, `clamp`, `sign`, `is_even`, `div_euclid`, `rem_euclid`, `pow_i64`, plus `I64_MIN`, `I64_MAX`, `PI`, and `E`.
* [ ] `std::math` float intrinsics: `exp`, `ln`, `log2`, `log10`, `sin`, `cos`, `tan`, `atan2`, `hypot`, `copysign`. Each is a four-place intrinsic table addition (`ast.rs`, `sema/declarations.rs`, `codegen/declarations.rs`, `codegen/runtime/stdlib.rs`); confirm `libm` symbols link through the current `cc` invocation.
* [ ] `HashMap` traversal and maintenance: `hash_map_keys`, `hash_map_values`, `hash_map_entries`, `hash_map_clear`, `hash_map_is_empty`. The map is currently write-only for users because `slots` is private and nothing exposes iteration.
* [ ] `HashSet` and a stack/queue type. `HashSet` must not alias `HashMap<K, unit>`, since `unit` is illegal as an enum payload and vector element; back it with `HashMap<K, bool>` or a dedicated bucket type.
* [ ] `std::fs` beyond read/write: `exists`, `remove_file`, `rename`, `append_string`, `read_dir`, `create_dir`, `remove_dir`, all needing new intrinsics.
* [ ] `std::env` and `std::io` gaps: `env::var(name) -> Option<str>`, `env::current_dir`, `io::write_err`, `io::flush`, `io::read_to_string`.
* [ ] `std::time` and `std::random`: monotonic millisecond clock, `sleep_millis`, `next_i64`, `range`.
* [ ] Test and debugging helpers: `assert`, `assert_eq`, `panic(message)` implemented as print plus `process::exit(1)` until stderr is available.
* [ ] Trait coverage consistency: add `Ord for bool` and `Hash` impls for `Option<T>` and `Vec<T>` so composite keys work; document or implement float ordering separately, since `Eq`/`Ord` for `f64`/`f32` conflict with NaN and `vec_sort_by` remains the supported path.
* [ ] Remaining consistency warts: `Bucket` is `pub` in `collections.vca` but is an internal detail; `IoError::Closed` is never produced by any API; `ArgsError` has a single variant; `hash_map_new` still requires turbofish; `math::min`/`max` look generic but are `i64`-only, so a `cmp::min_of<T: Ord>` would fill that role.
* [ ] Document every addition in `docs/stdlib.md` and cover it in `tests/compiler/stdlib.rs`; pruning keeps unused additions free at runtime, so breadth costs only parse time and embedded source size.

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
