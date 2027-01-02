# C FFI

Vaca can call native C functions through declarations such as:

```vaca
extern "C" fn labs(value: i64) -> i64;
extern "C" fn native_label() -> str;
extern "C" fn native_fill(label: str, out: *mut i64) -> i64;
```

The C symbol is the declared function name. The following types cross the boundary:

| Vaca type | C representation |
|---|---|
| `i64` | `int64_t` |
| `f32` | `float` |
| `f64` | `double` |
| `str` | `const char *` to non-null, NUL-terminated UTF-8 bytes |
| `*const T`, `*mut T` | Native object pointer; Vaca still checks the pointee type and mutability |
| `unit` | `void`, return only |

Raw pointers may target nested pointers and other legal raw-pointer pointees. Safe references, booleans, tuples, fixed arrays, vectors, structs, enums, function values, and variadic functions are not extern types.

## Strings

A `str` argument is passed as a pointer to its existing bytes. Vaca does not copy the string or transfer ownership; C must not modify or free it. String literals live until process exit. With precise GC, a concatenation result remains alive while Vaca keeps it reachable; in legacy `--gc=off` mode, concatenation results also live until process exit. Native code that retains the bytes after the call must pin the containing allocation, as described below.

A `str` result is treated as a borrowed, NUL-terminated C string. The returned buffer must remain readable and unchanged for as long as Vaca uses the string; static immutable storage is the simplest choice. Vaca copies no bytes and cannot validate a foreign pointer beyond a `NULL` check. A `NULL` direct `str` result is a fatal runtime error (process status 1) so a null pointer is never observed as a Vaca `str`. Raw-pointer results may be null and should be compared with typed null.

`*mut str` is a pointer to a writable **string slot** (`const char **`), not a pointer to writable string bytes. C may replace the slot with a valid borrowed string pointer. For nullable C-string APIs, prefer a C shim that returns a status and writes a valid string into a `*mut str` out slot only on success.

## Raw pointers

Raw pointers can be passed and returned directly. Type and mutability must match exactly; there is no implicit const/mut conversion, and a C pointer cannot become a safe reference. Use typed null in Vaca:

```vaca
const missing = native_lookup();
if missing == null::<*const Item>() {
    return 1;
}
```

Form pointers to local or global storage with `&raw const place` or `&raw mut place`, including struct fields, fixed-array elements, and vector elements. Vector element pointers point into the vector's current backing storage. A later `vec_push` through any alias may relocate that storage, so reacquire the pointer afterward and never let C retain it beyond the storage's lifetime.

Dereferencing a raw pointer, including one returned by C, has **no runtime validity, lifetime, or alignment check**. Vaca's struct, enum, vector, and closure layouts are not a promised C ABI. Pass scalar subplaces when C needs typed access, and use pointers to other Vaca values only as opaque handles.

## Native async jobs

Declare a worker callback with the explicit `async_native` modifier:

```vaca
use std::task;

async_native extern "C" fn parallel_double(value: i64) -> i64;

async fn run() -> i64 {
    const first = parallel_double(20);
    const second = parallel_double(21);
    await first + await second - 82
}

fn main() -> i64 { task::block_on(run()) }
```

Calling an `async_native` declaration returns `NativeTask<T>` rather than invoking
C synchronously. Awaiting it is valid only in an async function; the executor
parks the task until the callback completes and wakes it through the native
completion signal. Repeated awaits return a memoized result. A nonzero callback
status, missing result, or wrong result size terminates the process with status
1. Worker threads are created lazily on the first native job submission.

Parameters may be `i64`, `f32`, `f64`, or `bool`; results may also be `unit`.
There are at most eight parameters. Managed strings, vectors, aggregates,
references, raw pointers, closures, futures, and weak handles cannot cross this
boundary. The Vaca side packs arguments in declaration order into a packed C
struct and the runtime copies those bytes before submission returns. The C
symbol must have this worker-callback signature, **not** the ordinary scalar FFI
signature:

```c
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct __attribute__((packed)) {
    int64_t value;
} DoubleInput;

void *parallel_double(const void *input, size_t input_size,
                      size_t *output_size, int *status) {
    if (input_size != sizeof(DoubleInput)) {
        *status = 2;
        return NULL;
    }
    DoubleInput *output = malloc(sizeof(*output));
    if (output == NULL) {
        *status = 3;
        return NULL;
    }
    output->value = ((const DoubleInput *)input)->value * 2;
    *output_size = sizeof(*output);
    *status = 0;
    return output;
}
```

Multiple parameters form one `__attribute__((packed))` struct in declaration
order. A non-unit result is a `malloc`-allocated buffer containing exactly the
result scalar in its native representation (`int64_t`, `float`, `double`, or
`bool`/`_Bool`), with the corresponding byte size. A unit result returns `NULL`.
The runtime owns returned output after the callback returns and frees it unless
Vaca first takes ownership while materializing the result. Set `*status` to zero
on success and nonzero on failure.

The callback executes on a native worker thread. It must eventually return and
must not enter Vaca, call Vaca/GC/task APIs, access Vaca managed storage or
globals, or retain its input pointer. Additional native shared state needs its
own synchronization. `NativeTask<T>` handles are executor-local and are not a
general `Send` type. Link callback objects normally with `--link-object`; the
compiler supplies the worker runtime and pthread link flags.

## Precise GC

With the default precise collector (also selectable with `--gc=precise`),
managed allocations stay at fixed addresses. The compiler
keeps typed string and pointer arguments live for a synchronous C call, even if
the call synchronously reenters Vaca on the same thread. A typed string or raw
pointer into the managed heap keeps its containing allocation alive. The collector
does not scan native storage or follow arbitrary raw pointers into it. Foreign
string results outside the heap are still borrowed from C; C owns their lifetime.

Rebuilding an existing native integration with the default precise mode changes
its retention contract: any managed address kept after a call must be pinned or
covered by a registered root, even if an older leak-until-exit build allowed the
native code to retain it without those hooks. The native source can keep
compiling unchanged, so this is a silent migration risk. Non-moving allocation
keeps an address numerically stable but does not keep the allocation alive; once
the collector reclaims it, later native reads or writes through the old address
are invalid and its storage can be reused.

Native code that retains a managed address after the call can pin it before
returning and unpin it when done. The public C-side declarations ship in
[`runtime/vaca_gc.h`](../runtime/vaca_gc.h), which is C11- and C++-compatible:

```c
#include "vaca_gc.h"

#include <stddef.h>

static const char *held;

void retain(const char *text) {
    held = text;
    vaca_gc_pin(held);
}

void release(void) {
    vaca_gc_unpin(held);
    held = NULL;
}
```

Compile native code against the header from the same `vacac` release that
builds the executable, for example:

```sh
cc -std=c11 -I /path/to/vacac/runtime -c support.c -o support.o
```

A C-owned struct or array that holds several managed pointers can register a
root scanner instead of pinning each field:

```c
#include "vaca_gc.h"

#include <stddef.h>

typedef struct {
    const char *name;
    const void *vector;
} Holder;

static Holder holder;
static vaca_gc_root *holder_root;

static void scan_holder(const void *address) {
    const Holder *value = (const Holder *)address;
    vaca_gc_mark_address(value->name);
    vaca_gc_mark_address(value->vector);
}

void hold(const char *name, const void *vector) {
    holder.name = name;
    holder.vector = vector;
    /* A null handle is a no-op, so the first call is safe and repeated calls
       replace the earlier registration instead of stacking a second root. */
    vaca_gc_root_unregister(holder_root);
    holder_root = vaca_gc_root_register(&holder, scan_holder);
}

void release(void) {
    vaca_gc_root_unregister(holder_root);
    holder_root = NULL;
}
```

The scanner runs during every collection with the address passed to
`vaca_gc_root_register`, on whichever registered Vaca thread performs that
collection. It must mark each managed field with `vaca_gc_mark_address`, which
accepts either a base or an interior managed address, and it must not allocate,
trigger a collection, enter Vaca, or register or unregister roots. Keep the
registered address and callback valid until
`vaca_gc_root_unregister` is called, and unregister before freeing the C
storage. Passing a null handle is a no-op, so a release path may run before the
first registration and re-registration may drop the previous handle. A
registered root keeps its marked allocations reachable while it
remains registered; it does not pin them permanently. The ordinary single-field
pin/unpin hooks remain appropriate for short-lived native references.

Native code that writes a managed pointer into a managed object's payload must
notify the generational barrier with `vaca_gc_write_barrier(address)`, where
`address` is any address inside the containing object. Writes into C-owned
storage covered by a registered root scanner do not need this call because the
registered scanner sees the new fields directly. A native helper that keeps a
managed buffer only in its own stack storage while it may allocate should push
the slot with `vaca_gc_push_root(&buffer)` and pop it with
`vaca_gc_pop_root()` before returning. This keeps the buffer reachable across
an incremental major cycle, not just across the allocation that grows it.

The header declares `void vaca_gc_pin(const void *address);`,
`void vaca_gc_unpin(const void *address);`, `void vaca_gc_collect(void);`,
`int64_t vaca_gc_stat(int64_t field);`,
`vaca_gc_root *vaca_gc_root_register(const void *address, vaca_gc_scan_fn scan);`,
`void vaca_gc_root_unregister(vaca_gc_root *root);`,
`void vaca_gc_mark_address(const void *address);`,
`void vaca_gc_push_root(const void **slot);`, `void vaca_gc_pop_root(void);`, and
`void vaca_gc_write_barrier(const void *address);`. These symbols exist only in
precise-GC executables; a `--gc=off` build does not link them. Changing only
the Vaca compiler flag to `--gc=off` is not a complete rollback: the legacy
link omits the runtime that supplies these symbols. Rebuild the native
integration in a legacy-compatible form, or use a previously built legacy
executable, before switching back. Pin, unpin, and root registration calls must
be balanced and must run on registered Vaca mutator threads, never on an
`async_native` worker or an independently created native thread.
`vaca_gc_collect` may run while native code holds a pinned address or registered
root and uses the same restriction. Native root push/pop scopes must also remain
balanced on their owning Vaca thread. Do not mix headers, object files, or a
runtime from different compiler versions.

Pins, registered roots, temporary `vaca_gc_push_root` slots, and raw pointers
remain valid across generational and incremental cycles because the heap never
moves. A minor collection ignores unreachable old objects and promotes young
survivors in place; an incremental major marks and sweeps in bounded slices
between allocations.

Pinning keeps the containing managed allocation and its traced contents alive.
For a vector element it pins the current backing storage. Small vectors whose
elements are at most 32 bytes keep their first elements inline in the vector
header; wider elements use the base header. If growth moves such a vector to a
heap buffer or truncation drops slots while an inline element is pinned, the
old inline generation remains identical and traced until the last inline pin is
released. A saved pointer never follows the vector into its new buffer, so
reacquire element addresses after growth.
The collector recognizes both base and interior managed addresses. It traces
strings, vectors, closure environments, and managed values nested in structs,
tuples, fixed arrays, and active enum payloads. It does not scan native storage
or follow arbitrary raw pointers into it. Pinning has no effect on stack
addresses, literals, or native allocations. Raw pointers to Vaca locals are valid
only while their lexical storage is live. Native code must release its own
resources, must not free or directly resize Vaca-managed storage, and must finish
using pinned addresses before Vaca exits. A pin prevents collection while Vaca
runs; it does not extend the allocation into process teardown. By default Vaca
leaves the managed heap for the OS to reclaim instead of draining it at process
exit. A build with `--gc-finalize`, or a run with GC diagnostics enabled,
drains before libc `atexit` handlers run. Native cleanup must not rely on
managed addresses surviving or being freed in an `atexit` handler; finish it
before Vaca shuts down. Unwinding across Vaca frames (e.g. with `longjmp`) and
reentry from an independent native thread are unsupported. Reentry from C on
another registered Vaca thread is supported only when that thread entered C
synchronously itself; the collector stops or blocks all other mutators during
root scanning. See [Threading and root frames](usage.md#threading-and-root-frames).

`VACA_GC_STAT_LIVE_BYTES` reports live object footprints after size-class
rounding, including object headers; it does not include free slots retained by
the allocator's slabs. The field constants are declared in `vaca_gc.h`:
`VACA_GC_STAT_LIVE_BYTES`, `VACA_GC_STAT_OBJECT_COUNT`,
`VACA_GC_STAT_ALLOCATIONS`, `VACA_GC_STAT_GROWTHS`,
`VACA_GC_STAT_COLLECTIONS`, `VACA_GC_STAT_RECLAIMED`,
`VACA_GC_STAT_PEAK_BYTES`, `VACA_GC_STAT_PAUSE_NANOSECONDS`, and
`VACA_GC_STAT_MAX_PAUSE_NANOSECONDS`. Unknown fields return zero. The same
counters are available to Vaca through `std::gc::stats()`.

## Linking native code

For native object files or libraries, pass repeatable linker inputs while building or running:

```sh
vacac app.vca --link-object support.o --link-search ./lib --link-lib support -o app
vacac app.vca --run --link-lib m
```

`--link-object <path>`, `--link-search <directory>`, and `--link-lib <name>` are available for executable and `--run` modes only; they are not used by `--check` or `--emit-llvm`. See [Using the compiler](usage.md#linking-native-code) for the full CLI description.

[`examples/c_ffi.vca`](../examples/c_ffi.vca) calls the C standard library's `labs()` and `atol()` functions.
