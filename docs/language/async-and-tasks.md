# Async functions and tasks

## Cooperative execution

Declare an asynchronous function with `async fn`. Its declared result is the
logical body result `T`; calling it produces a cold `Future<T>` and does not run
the body yet. `await` returns the body's result and is valid only in another
`async fn` body.

```vaca
use std::task;

async fn answer(value: i64) -> i64 {
    await task::yield_now();
    value + 1
}

fn main() -> i64 {
    task::block_on(answer(41)) - 42
}
```

Vaca uses cooperative coroutines on each Vaca thread's independent executor. A
task runs until it returns or suspends at `await`, `task::yield_now`, or
`task::sleep_millis`. Synchronous Vaca code, ordinary blocking FFI, and long
non-yielding loops block other tasks on that executor, but not coroutines owned
by another Vaca thread. The current Linux/POSIX implementation gives each
coroutine a private 256 KiB native stack with a `PROT_NONE` guard region; this is
an implementation detail, not a stable ABI. A single oversized stack frame can
still overflow the stack, so async bodies should avoid very large by-value
locals.

`Future<T>` values are executor-local. They can be copied and stored in local
aggregates and vectors, and compare by identity. Their creator's executor token
prevents them from being scheduled or awaited on native worker threads or
another Vaca executor. See [Vaca threads and synchronization](threads.md) for OS
threads.

## Spawning and shutdown

`task::spawn(future)` schedules a cold future and returns an alias to it. Await
or `task::block_on` also starts a cold future. Each body runs at most once;
repeated awaits return the same cached result, including normal Vaca aliasing
for vectors and closures.

`task::block_on` is intended for synchronous code on any registered Vaca thread.
It runs the target and all work spawned on the current executor to completion
before returning. This structured shutdown means a dropped task handle does not
abandon live work before GC finalization. Nested `block_on`, dependency cycles
with no runnable task, and native setup failures terminate the program with
status 1.

`task::yield_now()` is an async function returning `Future<unit>`.
`task::sleep_millis(milliseconds)` suspends for at least the requested duration
without blocking other coroutines. Scheduling is currently FIFO and cooperative.

## Restrictions

Async function parameters and results cannot contain safe references yet.
`async main`, async lambdas, and async blocks are unsupported. Async functions
may be generic and may be used through function values with their public
`fn(...) -> Future<T>` signature.

Precise GC scans every suspended coroutine stack, scheduler-rooted future,
managed argument environment, and completed result. Awaiting a child therefore
preserves it through both the parent's saved roots and the child's scheduler
registration. Legacy `--gc=off` retains those allocations until process exit as
usual.

## Native parallel jobs

Native jobs are a separate facility from Vaca threads. Each Vaca executor stays
cooperative and executor-local while registered C callbacks execute on a bounded
process-wide worker pool created lazily on the first submission. Workers receive
copied native input and return copied native results. They may not enter Vaca,
use managed pointers or globals, or call GC/task APIs.

See [C FFI](../c-ffi.md#native-async-jobs) for the declaration syntax and callback
ABI. No general `Send` guarantee exists: shallow Vaca vectors, closure
environments, references, raw pointers, and managed strings do not cross native
worker boundaries. Use `std::thread` for parallel execution of Vaca functions;
its multi-mutator collector and managed-data rules are documented in
[Vaca threads and synchronization](threads.md).
