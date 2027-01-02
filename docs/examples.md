# Examples

The [`examples/`](../examples/) directory contains complete programs that can be checked or compiled with `vacac`. For instance:

```sh
target/release/vacac examples/enum_match.vca --check
target/release/vacac examples/enum_match.vca -o enum_match
./enum_match
```

Some examples to explore:

- [`if_expression.vca`](../examples/if_expression.vca) — choose a value with an expression conditional.
- [`enum_match.vca`](../examples/enum_match.vca) — construct enum variants and handle each one with an exhaustive `match`.
- [`nested_match.vca`](../examples/nested_match.vca) — dispatch on nested enum payloads, struct fields, and array slots in one ordered `match`.
- [`result_propagation.vca`](../examples/result_propagation.vca) — return recoverable errors with `Result<T, E>` and propagate them with `?`.
- [`stdlib.vca`](../examples/stdlib.vca) — import grouped standard-library APIs and use strings, vectors, traits, and a hash map.
- [`loop_control.vca`](../examples/loop_control.vca) — use `continue` and `break` in a range loop.
- [`read_number.vca`](../examples/read_number.vca) — read and classify an integer from standard input.
- [`c_ffi.vca`](../examples/c_ffi.vca) — call the C standard library's `labs()` through a scalar `extern "C"` declaration.
- [`array_stats.vca`](../examples/array_stats.vca) — iterate over a fixed-size array.
- [`array_iteration.vca`](../examples/array_iteration.vca) — use read-only array iteration to calculate a sum and maximum.
- [`struct_inventory.vca`](../examples/struct_inventory.vca) — define, construct, pass, and read named structs.
- [`const_and_struct_fields.vca`](../examples/const_and_struct_fields.vca) — use an immutable `const` value and update fields of a mutable local struct.
- [`traits.vca`](../examples/traits.vca) — define traits with default functions, implement them for primitives and generic structs, and dispatch through a trait bound.
- [`generic_traits.vca`](../examples/generic_traits.vca) — implement a parameterized trait for primitives and generic structs, infer trait and function arguments, and relay through a generic default body.
- [`stateful_closures.vca`](../examples/stateful_closures.vca) — keep mutable captured state in a closure environment shared by its aliases.
- [`threads.vca`](../examples/threads.vca) — join a managed worker result and update a global under a shared mutex.
- [`nll.vca`](../examples/nll.vca) — end reference loans at their last use across branches and loops.
- [`reference_fields.vca`](../examples/reference_fields.vca) — store shared references in a struct and a vector.
- [`weak_reference.vca`](../examples/weak_reference.vca) — observe a managed vector without retaining it.
- [`pointers.rs`](../tests/compiler/pointers.rs) — checked mutable references and explicitly raw pointer reads/writes.
- [`modules/`](../examples/modules/) — split a program across nested source files and use qualified public structs, enums, and functions, plus `use` imports and aliases.

The modules example is described in more detail in [Modules and imports](language/modules.md#hierarchical-modules). To check and run every example in the repository, see [Testing](testing.md#checking-and-running-examples).

## Tool demos

[`examples/demos/`](../examples/demos/) contains complete command-line tools
written in Vaca with small native C shims and their own test suites:

- [`json/`](../examples/demos/json/) — strict RFC 8259 JSON parser, validator, and pretty-printer.
- [`vacacut/`](../examples/demos/vacacut/) — GNU `cut`-compatible byte, character, and field selector.
- [`vacawc/`](../examples/demos/vacawc/) — GNU `wc`-compatible line, word, character, byte, and display-width counter.

Each demo directory has a `build.sh`, a README with usage details, and its own
tests. To check, build, and test all of them in a temporary directory, run
`scripts/test-demos.sh` after building the release compiler.
