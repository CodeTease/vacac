# Runtime and entry point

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

## Threading

Vaca is currently single-threaded. There are no thread, task, or async/await
language features, and the precise collector keeps its root frames, object
lists, pins, registered roots, and statistics in process-global state without a
collector lock. C callbacks must reenter Vaca on the same mutator thread and
must not access managed storage from another thread. See
[Threading and root frames](../usage.md#threading-and-root-frames).

## Standard input

`read_i64()` accepts optional leading ASCII whitespace and an optional `+` or `-`, followed by at least one decimal digit and then whitespace or EOF. The first whitespace after a number is consumed as its delimiter; any following token remains available to the next call.

## Fatal runtime errors

A malformed input token, end-of-file before a number, a value outside the `i64` range, division or remainder by zero, signed division or remainder overflow, invalid shift count, or signed arithmetic overflow terminates the program with status 1.
