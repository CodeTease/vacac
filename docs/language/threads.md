# Vaca threads and synchronization

## Spawning and joining

`std::thread` executes a zero-parameter function value on a new POSIX thread. The
thread is a registered Vaca mutator and shares the process's non-moving managed
heap with all other Vaca threads.

```vaca
use std::thread;

fn main() -> i64 {
    const worker = thread::spawn(fn() -> str {
        "managed:" + "result"
    });
    println(thread::join(worker));
    0
}
```

`spawn<T>(function: fn() -> T) -> Thread<T>` returns an opaque, copyable handle.
`join<T>(handle) -> T` waits for completion and returns the cached result. A join
is idempotent: copied handles, repeated joins, and concurrent joiners all read
the same managed result. `thread::yield_now()` offers the current OS time slice
to other threads.

The entry closure's environment and typed result are retained independently of
source-handle lifetime. Dropping every handle does not cancel execution and no
separate `detach` call is needed. Thread-creation or executor setup failures and
self-join terminate the process with status 1. Fatal runtime faults in any Vaca
thread terminate the whole process; there is no thread-local unwinding or panic
payload.

Results cannot contain safe references, raw pointers, function values,
`Future<T>`, or `NativeTask<T>`. The public spawn boundary also rejects a
closure that borrows a local binding. Raw pointers created or obtained inside a
worker retain their existing unchecked lifetime and aliasing rules; they are
not a safe way to bypass those boundary rules.

Normal return from `main` drains the main executor, rejects new thread creation,
and waits for every running Vaca thread to finish and detach its GC roots. It
then shuts down the shared native-worker pool and finalizes the collector. A
program with permanently running workers therefore does not exit normally.
`std::process::exit` terminates immediately instead of performing this drain.

## Shared managed values and compound invariants

Vectors, strings, aggregates, closure environments, thread handles, and mutexes
can be shared through captured values. The collector registers every Vaca
thread and stops all mutators for each minor collection, complete major, and
incremental mark/sweep slice. Allocation, barrier metadata, weak handles, pins,
and native-root registration are synchronized. Function entry and loop
back-edges are cooperative safepoints in thread-using programs.

Thread-using programs also emit managed-data guards for vector operations,
closure-environment accesses, and mutable-global accesses. These guards preserve
managed heap and container invariants: concurrent appends cannot corrupt a
vector, and aggregate or closure-value copies do not tear into invalid managed
pointers. Programs that do not spawn threads do not emit these guards.

This is **not** a guarantee that compound algorithms are deterministic or
race-free. For example, a read-modify-write sequence on a global counter needs a
mutex even though each individual load and store is guarded. Standard-library
helpers consisting of several vector operations are not automatically one atomic
transaction.

Use `std::sync` for those invariants:

```vaca
use std::sync;
use std::thread;

let total = 0;

fn main() -> i64 {
    const mutex = sync::mutex_new();
    const worker = thread::spawn(fn() -> unit {
        for value in 0..100 {
            sync::with_lock(mutex, fn() -> unit { total = total + 1; });
        }
    });
    thread::join(worker);
    print_i64(total); // 100
    0
}
```

`Mutex` handles alias the same native lock. `with_lock(mutex, callback)` locks,
runs the callback, unlocks on every normal return path, and returns its result.
Fatal traps end the process, so mutexes are not poisoned. Deadlock from lock
cycles, joining while holding a required lock, or unlocking discipline errors is
not detected generally. Raw-pointer accesses are outside the managed-data
guarantee.

## Async functions on threads

Each Vaca thread has an independent cooperative executor. `task::block_on` runs
and drains that thread's coroutines without migrating them. Futures and native
job handles carry their creator's executor identity; scheduling or awaiting one
on another Vaca thread fails instead of moving the coroutine. Suspended root
chains on every executor are visible to the collector.

`async_native` workers remain different from Vaca threads. They run C callbacks
over copied scalar transport and cannot enter Vaca, call GC/task APIs, or access
managed storage. An ordinary synchronous C callback may reenter Vaca only on the
same registered Vaca thread that called it. Arbitrary FFI calls remain running
for GC purposes, so a collection can wait for them to return; runtime-managed
join, mutex, and scheduler waits use the collector's blocked state instead.
