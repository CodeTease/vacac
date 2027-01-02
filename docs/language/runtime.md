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
