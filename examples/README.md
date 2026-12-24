# Vaca examples

This directory contains complete programs written in Vaca. Each top-level
`.vca` file is an independent program with a `fn main() -> i64` entry point,
and `modules/` is a module example whose entry point is `main.vca`.

Check or build any example with `vacac`:

```sh
target/release/vacac examples/enum_match.vca --check
target/release/vacac examples/enum_match.vca -o enum_match
./enum_match
```

To run an example without keeping the executable, use `--run`:

```sh
target/release/vacac examples/enum_match.vca --run
```

`read_number.vca` reads one integer from standard input. `weak_reference.vca`
uses `Weak<T>` and requires the default precise GC (`--gc=precise`). To check
and run every example, use `scripts/test-examples.sh` after building the
release compiler (see [Testing](../docs/testing.md#checking-and-running-examples)).

## Getting started

- [`hello_world.vca`](hello_world.vca) — print a greeting from `main`.
- [`hello.vca`](hello.vca) — define and call a function that returns a string.
- [`factorial.vca`](factorial.vca) — recursive factorial.
- [`fibonacci.vca`](fibonacci.vca) — print the first twelve Fibonacci numbers with a loop.

## Control flow and matching

- [`if_expression.vca`](if_expression.vca) — choose a value with an expression conditional.
- [`loop_control.vca`](loop_control.vca) — use `continue` and `break` in a range loop.
- [`sum_range.vca`](sum_range.vca) — sum a half-open range in a `for` loop.
- [`fizz_buzz.vca`](fizz_buzz.vca) — print FizzBuzz from 1 through 30.
- [`enum_match.vca`](enum_match.vca) — construct enum variants and handle each one with an exhaustive `match`.
- [`nested_match.vca`](nested_match.vca) — dispatch on nested enum payloads, struct fields, and array slots in one ordered `match`.
- [`scalar_match_value_loop.vca`](scalar_match_value_loop.vca) — classify scalars with `match` and use a value-producing `loop`.
- [`result_propagation.vca`](result_propagation.vca) — return recoverable errors with `Result<T, E>` and propagate them with `?`.
- [`read_number.vca`](read_number.vca) — read and classify an integer from standard input.

## Arrays, vectors, and strings

- [`array_stats.vca`](array_stats.vca) — iterate over a fixed-size array to find its sum and largest value.
- [`array_iteration.vca`](array_iteration.vca) — use read-only array iteration to calculate a sum and maximum.
- [`aggregate_arrays.vca`](aggregate_arrays.vca) — store struct and enum values in fixed-size arrays.
- [`nested_arrays_and_enum_payloads.vca`](nested_arrays_and_enum_payloads.vca) — nest fixed-size arrays and enum variants with several payloads.
- [`bubble_sort.vca`](bubble_sort.vca) — sort a fixed-size array in ascending order.
- [`vector_sequences.vca`](vector_sequences.vca) — grow a `Vec<T>`, share its handle, and iterate over a length snapshot.
- [`string_concatenation.vca`](string_concatenation.vca) — build strings from literals, variables, and function results.
- [`stdlib.vca`](stdlib.vca) — import grouped standard-library APIs and use strings, vectors, traits, and collections.

## Structs, enums, tuples, and generics

- [`struct_inventory.vca`](struct_inventory.vca) — define, construct, pass, and read named structs.
- [`nested_struct_fields.vca`](nested_struct_fields.vca) — compose structs with nested records and fixed-size primitive arrays.
- [`const_and_struct_fields.vca`](const_and_struct_fields.vca) — use an immutable `const` value and update fields of a mutable local struct.
- [`destructuring.vca`](destructuring.vca) — destructure tuples, arrays, and structs recursively.
- [`generics.vca`](generics.vca) — infer type arguments for generic functions and specialize per type.
- [`global_values.vca`](global_values.vca) — use compile-time constants and mutable globals.
- [`checked_arithmetic.vca`](checked_arithmetic.vca) — signed integer overflow traps while the `i64` minimum literal stays valid.
- [`floats.vca`](floats.vca) — use `f64` literals and explicitly suffixed `f32` values.

## Traits, closures, and function values

- [`traits.vca`](traits.vca) — define traits with default functions, implement them for primitives and structs, and dispatch through a bound.
- [`generic_traits.vca`](generic_traits.vca) — implement a parameterized trait, infer trait and function arguments, and relay through a generic default body.
- [`function_values.vca`](function_values.vca) — pass named functions and capturing lambdas as function values.
- [`stateful_closures.vca`](stateful_closures.vca) — keep mutable captured state in a closure environment shared by its aliases.
- [`nested_closures.vca`](nested_closures.vca) — return nested closures that retain captures from enclosing scopes.

## References, pointers, and memory

- [`nll.vca`](nll.vca) — end reference loans at their last use across branches and loops.
- [`lifetimes.vca`](lifetimes.vca) — tie returned shared references to input references with named lifetimes.
- [`reference_fields.vca`](reference_fields.vca) — store shared references in a struct and a vector.
- [`pointers.vca`](pointers.vca) — use scoped mutable references and explicit raw pointer reads and writes.
- [`weak_reference.vca`](weak_reference.vca) — observe a managed vector without retaining it.

## Native code and modules

- [`c_ffi.vca`](c_ffi.vca) — call C standard library functions through scalar and string `extern "C"` declarations.
- [`modules/main.vca`](modules/main.vca) — split a program across nested source files and use qualified public declarations, `use` imports, and aliases.

## Other algorithm examples

- [`gcd.vca`](gcd.vca) — Euclid's algorithm.
- [`is_prime.vca`](is_prime.vca) — check whether an integer is prime.
- [`prime_check.vca`](prime_check.vca) — print whether a number is prime as `1` or `0`.

## Full tool demos

- [`demos/`](demos/) — complete command-line tools with small native C shims and their own test suites: a strict JSON parser and pretty-printer, a GNU `cut`-compatible selector, and a GNU `wc`-compatible counter.

The demos are excluded from `scripts/test-examples.sh` because they need native
linker inputs and command-line arguments. Build and test them with
`scripts/test-demos.sh`; see [`demos/README.md`](demos/README.md) for details.
