# Standard library

The compiler embeds a standard library and makes it available without a source
file on disk. The prelude is imported implicitly; everything else lives under
`std::...` and is available either through qualified paths or `use`:

```vaca
use std::math::{max, sqrt};
use std::str::to_string;

fn main() -> i64 {
    println(to_string(max(3, 4)));
    print_f64(sqrt(81.0));
    0
}
```

Grouped imports accept aliases and a trailing comma. Imports remain private to
the declaring module. `std` is a reserved top-level namespace: `mod std;` and
imports that bind the name `std` are rejected.

## Prelude

`Option<T>`, `Result<T, E>`, and their variants `Some`, `None`, `Ok`, and `Err`
are available in every source file. The existing built-ins (`print`,
`println`, `print_i64`, `print_f32`, `print_f64`, `read_i64`, `len`, `vec_new`,
and `vec_push`) remain in the prelude.

Prelude names are ordinary shadowable names. A user enum named `Option` or
`Result`, or a local function named `Some`, takes precedence. The compiler's
prelude declarations can still be named explicitly as
`std::prelude::Option` and `std::prelude::Result`, which is useful when std
APIs return an `Option` while an application type shadows the short name.

`Option<T>` supports postfix `?` in functions returning `Option<U>`:

```vaca
fn first(value: str) -> Option<str> {
    let index = std::str::find(value, "?", 0)?;
    std::str::slice(value, index, std::str::str_len(value))
}
```

`Result<T, E>?` keeps its existing same-error-type propagation rule. `Option?`
and `Result?` do not implicitly convert to each other.

## `std::option` and `std::result`

| Function | Behavior |
|---|---|
| `option_is_some(value) -> bool` | Whether the value is `Some`. |
| `option_unwrap_or(value, fallback) -> T` | Returns the payload or the fallback. |
| `option_map(value, map) -> Option<U>` | Applies a function to a `Some` payload. |
| `option_ok_or(value, error) -> Result<T, E>` | Converts `Some` to `Ok`, and `None` to `Err(error)`. |
| `result_is_ok(value) -> bool` | Whether the value is `Ok`. |
| `result_unwrap_or(value, fallback) -> T` | Returns the success payload or the fallback. |

All helpers are ordinary Vaca functions and dispatch statically.

## `std::str`

| Function | Behavior |
|---|---|
| `str_len(value) -> i64` | UTF-8 byte length. |
| `byte_at(value, index) -> i64` | Raw byte at a valid index; intended for low-level code. |
| `byte_at_len(value, index, length) -> i64` | Length-aware raw byte access for loops that already hold `str_len(value)`; `length` is checked against the real byte length. |
| `compare(left, right) -> i64` | Byte-wise lexicographic result (`-1`, `0`, `1`). |
| `concat(left, right) -> str` | Allocates a new concatenated string. |
| `slice(value, start, end) -> Option<str>` | Half-open byte range; rejects invalid, reversed, or non-UTF-8-boundary ranges. |
| `find(value, needle, start) -> Option<i64>` | First byte offset at or after `start`. |
| `contains(value, needle) -> bool` | Substring test. |
| `starts_with`, `ends_with` | Prefix and suffix tests. |
| `trim`, `trim_start`, `trim_end` | Removes ASCII whitespace from the selected ends. |
| `strip_prefix`, `strip_suffix` | Return the remaining string, or `None`. |
| `split(value, separator) -> Vec<str>` | Splits on a separator. An empty separator yields Unicode scalar pieces. |
| `split_whitespace(value) -> Vec<str>` | Splits on runs of ASCII whitespace. |
| `join(parts, separator) -> str` | Concatenates with separators between parts. |
| `replace(value, from, to) -> str` | Replaces non-overlapping occurrences. An empty `from` leaves the value unchanged. |
| `rfind(value, needle) -> Option<i64>` | Last occurrence; an empty needle returns `None`. |
| `find_all(value, needle) -> Vec<i64>` | Non-overlapping occurrence offsets; an empty needle returns an empty vector. |
| `repeat(value, count) -> Option<str>` | Repetition; `None` for a negative count. |
| `to_ascii_upper`, `to_ascii_lower` | ASCII-only case conversion; other bytes are unchanged. |
| `reverse(value) -> str` | Reverses Unicode scalar values, preserving UTF-8 boundaries. |
| `char_count(value) -> i64` | Counts Unicode scalar values. |
| `parse_i64(value) -> Option<i64>` | Strict full-string signed decimal parse, including `i64::MIN`. |
| `parse_bool(value) -> Option<bool>` | Accepts exactly `"true"` or `"false"`. |
| `is_empty(value) -> bool` | Whether the byte length is zero. |
| `to_string(value: i64) -> str` | Locale-independent decimal formatting. |
| `to_string_radix(value, radix) -> Option<str>` | Radix 2–36 with lowercase digits; `None` for an invalid radix. Supports `i64::MIN`. |
| `to_string_f64`, `to_string_f32` | Floating-point formatting using the same precision as `print_f64` and `print_f32`. |
| `to_string_bool(value) -> str` | `"true"` or `"false"`. |
| `is_valid_utf8(value) -> bool` | UTF-8 validation. |

String APIs use byte offsets, not character counts. Slicing copies the selected
range into a new NUL-terminated allocation; existing strings remain immutable.
`\0` cannot appear in any Vaca string.

## `std::vec`

`Vec<T>` keeps its shared-handle semantics: copies and `const` bindings alias
the same contents. The library adds:

| Function | Behavior |
|---|---|
| `vec_get(values, index) -> Option<T>` | Bounds-checked copy. |
| `vec_set(values, index, value) -> bool` | Replaces an existing element. |
| `vec_pop(values) -> Option<T>` | Removes and returns the last element. |
| `vec_clear(values) -> unit` | Retains capacity and sets the length to zero. |
| `vec_reserve(values, additional) -> unit` | Ensures room for `additional` more elements without changing the length. Negative and overflowing requests exit with status 1. Growth may move existing elements. |
| `vec_insert(values, index, value) -> bool` | Inserts at `0..=len`. |
| `vec_remove(values, index) -> Option<T>` | Removes and shifts the suffix. |
| `vec_contains`, `vec_index_of` | Search using `std::cmp::Eq`. |
| `vec_reverse(values) -> unit` | Reverses in place. |
| `vec_extend(values, other) -> unit` | Appends copies of the other vector's elements. |
| `vec_clone(values) -> Vec<T>` | Creates a new vector with the same element handles. |
| `vec_first`, `vec_last` | Return `Option<T>` for the selected end. |
| `vec_is_empty(values) -> bool` | Whether the length is zero. |
| `vec_fill(values, value) -> unit` | Replaces every existing element; empty vectors are unchanged. |
| `vec_binary_search<T: Ord>(values, value) -> Option<i64>` | Searches an ascending vector and returns any matching index. |
| `vec_swap(values, left, right) -> unit` | Swaps two existing elements; invalid indexes trap. |
| `vec_sort_by(values, compare) -> unit` | In-place unstable heapsort with `fn(T, T) -> i64`. |
| `vec_sort<T: Ord>(values) -> unit` | In-place sort through `std::cmp::Ord`. |

`vec_sort_by` is not stable; equal elements may reorder. The comparator must be
consistent and must not mutate the vector being sorted. Structural changes
through an alias can invalidate raw element pointers. `vec_binary_search`
assumes the vector was sorted with the same `Ord` ordering and does not report
an insertion point.

`for value in vector` still starts with the length at loop entry, so appends do
not extend the iteration. Clear, pop, and remove are observed between
iterations: shrinking can end the loop early.

## `std::math`

Integer helpers are `abs`, `min`, `max`, `gcd`, `lcm`, `clamp`, `sign`,
`is_even`, `div_euclid`, `rem_euclid`, and `pow_i64`.

- `abs(i64::MIN)`, `gcd(i64::MIN, 0)`, `lcm` overflow, and `pow_i64` overflow
  follow the normal signed-overflow trap.
- `div_euclid` and `rem_euclid` use a non-negative remainder.
- `pow_i64` requires a non-negative exponent; `0^0` is 1.
- `clamp` requires `low <= high` and exits 1 for invalid bounds.

The module also exposes `I64_MIN`, `I64_MAX`, `PI`, and `E` as constants.

Numeric conversions are:

| Function | Behavior |
|---|---|
| `to_f64(value: i64) -> f64` | Signed integer conversion; values beyond 2^53 may round. |
| `to_f32(value: i64) -> f32` | Signed integer conversion; values may round. |
| `to_i64(value: f64) -> i64` | Truncates toward zero; NaN, infinities, and out-of-range values exit 1. |
| `to_i64_lossy(value: f64) -> i64` | Truncates toward zero; NaN becomes 0 and out-of-range values saturate. |

Floating-point helpers come in `f64` and `_f32` forms:

- `sqrt`, `pow`, `floor`, `ceil`, `round`, `trunc`
- `exp`, `ln`, `log2`, `log10`
- `sin`, `cos`, `tan`, `atan2`
- `hypot`, `copysign`
- `abs_f64`, `abs_f32`
- `min_f64`, `min_f32`, `max_f64`, `max_f32`

`atan2(y, x)` and `hypot(x, y)` follow the usual argument order. The scalar
functions use LLVM floating-point intrinsics; `hypot` uses a scaled `sqrt` form
to avoid intermediate overflow. `min`/`max` variants return the right operand
when the comparison is false, so NaN behavior follows ordinary Vaca
comparisons. `std::math::min` and `max` remain `i64`-only; use
`std::cmp::min_of`/`max_of` for other `Ord` types.

Floats deliberately have no `Eq` or `Ord` implementation because NaN breaks
their laws. Use `vec_sort_by` with a float-aware comparator when ordering floats.

## `std::cmp`

`std::cmp::Eq`, `std::cmp::Ord`, and `std::hash::Hash` are ordinary Vaca traits.
Implementations exist for `i64`, `bool`, and `str`; `Ord` also covers `bool`.
`Eq` and `Hash` cover `Option<T>` and `Vec<T>` when their element types implement
the corresponding trait, so composite map and set keys work. `min_of` and
`max_of` are generic over `Ord`.

## `std::io`, `std::fs`, and `std::process`

`std::io::IoError` has `Open`, `Read`, `Write`, `InvalidText`, and `Path`
variants.

| Function | Behavior |
|---|---|
| `io::read_line() -> Result<Option<str>, IoError>` | Reads one line, strips LF and CRLF, returns `Ok(None)` at clean EOF. Blank lines are `Ok(Some(""))`. Embedded NUL and invalid UTF-8 report `InvalidText`. |
| `io::read_to_string() -> Result<str, IoError>` | Reads all of stdin. Embedded NUL and invalid UTF-8 report `InvalidText`. |
| `io::write_err(value) -> Result<unit, IoError>` | Writes a string to stderr without adding a newline. |
| `io::flush() -> Result<unit, IoError>` | Flushes stdout. |
| `fs::read_to_string(path) -> Result<str, IoError>` | Reads a complete regular file and rejects NUL or invalid UTF-8. |
| `fs::write_string(path, contents) -> Result<unit, IoError>` | Replaces the destination. A write or close failure can leave partial output. |
| `fs::append_string(path, contents) -> Result<unit, IoError>` | Appends, creating the file if needed. A write or close failure can leave partial output without reporting how many bytes were written, so a blind retry may duplicate data. |
| `fs::exists(path) -> bool` | Whether the path is accessible for existence checking. |
| `fs::remove_file(path) -> Result<unit, IoError>` | Removes a file or symbolic link; use `remove_dir` for directories. |
| `fs::rename(from, to) -> Result<unit, IoError>` | Renames or moves a path. |
| `fs::create_dir(path) -> Result<unit, IoError>` | Creates one directory, non-recursively. |
| `fs::remove_dir(path) -> Result<unit, IoError>` | Removes an empty directory. |
| `fs::read_dir(path) -> Result<Vec<str>, IoError>` | Returns direct child names, excluding `.` and `..`, in unspecified order. Non-UTF-8 names report `InvalidText`. |
| `process::exit(code) -> unit` | Exits with the low eight bits of `code`, matching a return from `main`. |

The line reader uses the same C stdin stream as `read_i64()`, so the two can be
mixed. `read_to_string` consumes stdin through EOF. The file helpers do not
retain handles after they return; each call opens, uses, and closes the file
before reporting success or failure. Vaca has no finalizers or destructors, so
native resources obtained through C FFI must be released by explicit calls. See
[Resource lifetime and finalizers](usage.md#resource-lifetime-and-finalizers).

## `std::env`

`std::env::args() -> Result<Vec<str>, ArgsError>` returns the complete process
argument vector, including `argv[0]`. `ArgsError` has an `index` field that
identifies the first argument that is not valid UTF-8. `var(name)` reads an
environment variable and returns `None` when it is missing or not valid UTF-8.
`current_dir()` returns the process working directory.

Runtime arguments can be passed through `--run`:

```sh
vacac app.vca --run -- alpha "two words"
```

Arguments after the separator are forwarded unchanged as operating-system
strings. Without `--run`, program arguments are rejected.

## `std::time` and `std::random`

| Function | Behavior |
|---|---|
| `time::monotonic_millis() -> i64` | Monotonic millisecond clock. |
| `time::sleep_millis(milliseconds) -> unit` | Sleeps for at least the requested duration; non-positive values return immediately. |
| `random::next_i64() -> i64` | Non-cryptographic pseudo-random value. |
| `random::range(low, high) -> i64` | Half-open `[low, high)`; exits 1 when the range is empty or overflows. |

The random module is suitable for simulations, sampling, and tests, not for
cryptographic keys or security-sensitive tokens.

## `std::debug`

| Function | Behavior |
|---|---|
| `debug::assert(condition) -> unit` | Exits 1 with a message when the condition is false. |
| `debug::assert_eq(left, right) -> unit` | Exits 1 when `Eq::eq` reports false. |
| `debug::panic(message) -> unit` | Writes `panic: <message>` to stderr and exits 1. |

Assertions report to stderr and are ordinary library calls, not compiler or
runtime guarantees.

## Traits and `std::collections`

`std::cmp::Eq`, `std::cmp::Ord`, and `std::hash::Hash` are ordinary Vaca traits
with implementations for primitive types. `Eq::eq` and `Ord::compare` return a
boolean or a negative/zero/positive ordering; `Hash::hash` returns `i64`.
Hash equality is required for equal keys: values that compare equal must hash
the same, and both operations must remain stable while a key is stored.

`std::collections::HashMap<K: Eq + Hash, V>` is an open-addressed map backed by
a shared vector handle. Its fields are private to the standard library. Lookups,
replacement, and removal return `Option<V>` where applicable:

```vaca
use std::collections::{HashMap, hash_map_get, hash_map_insert, hash_map_new};

fn main() -> i64 {
    let map: HashMap<str, i64> = hash_map_new();
    hash_map_insert(map, "answer", 41);
    hash_map_insert(map, "answer", 42);
    match hash_map_get(map, "answer") {
        Some(value) => { value - 42 },
        None => { 1 },
    }
}
```

Available functions are `hash_map_new`, `hash_map_len`, `hash_map_get`,
`hash_map_contains_key`, `hash_map_insert`, `hash_map_remove`, `hash_map_keys`,
`hash_map_values`, `hash_map_entries`, `hash_map_clear`, and
`hash_map_is_empty`. Capacity starts at eight slots and grows by doubling before
occupied entries reach a three-quarter load factor. Removal uses a tombstone so
later keys in the same probe chain remain reachable. Tombstones share that probe
budget: before a new key would exceed it, tombstones are compacted at the same
capacity unless growth is already required. Clear retains capacity. Traversal
order is unspecified.

`HashSet<K: Eq + Hash>` is backed by a `HashMap<K, bool>` rather than using
`unit` as a value. Functions are `hash_set_new`, `hash_set_insert`,
`hash_set_contains`, `hash_set_remove`, `hash_set_len`, `hash_set_is_empty`,
`hash_set_clear`, and `hash_set_values`. Insert and remove return whether the
set changed.

`Deque<T>` supports both stack and queue use. It stores elements in a growable
ring buffer with shared head and length metadata. Functions are `deque_new`,
`deque_len`, `deque_is_empty`, `deque_push_back`, `deque_push_front`,
`deque_pop_back`, `deque_pop_front`, `deque_get`, and `deque_clear`. Use back
push/pop for a stack and back push/front pop for a queue. End operations do not
shift the stored elements; clear releases the elements but retains ring
capacity.

## `std::task`

`std::task` drives cooperative futures on the current Vaca executor thread.

| Function | Behavior |
|---|---|
| `task::spawn<T>(future: Future<T>) -> Future<T>` | Schedule a cold future and return an alias to it. |
| `task::block_on<T>(future: Future<T>) -> T` | Run the future and all spawned work to completion; intended for synchronous `main`. |
| `task::yield_now() -> Future<unit>` | Await to requeue the current coroutine behind other ready tasks. |
| `task::sleep_millis(milliseconds: i64) -> Future<unit>` | Await a monotonic timer without blocking other coroutines. |

Each future body executes at most once and repeated awaits return its cached
result. `block_on` uses structured shutdown, so spawned tasks finish before it
returns and before collector finalization. See
[Async functions and tasks](language/async-and-tasks.md).

## `std::gc`

`std::gc` exposes the precise collector to Vaca code. These functions are safe
to call in both GC modes; with `--gc=off` the queries report the legacy
leak-until-exit mode.

| Function | Behavior |
|---|---|
| `gc::is_precise() -> bool` | Whether the program uses the precise tracing collector. |
| `gc::collect() -> unit` | Runs a collection immediately. A no-op with `--gc=off`. |
| `gc::stats() -> GcStats` | Snapshots the collector counters. |

`GcStats` fields are `live_bytes`, `object_count`, `allocations`, `growths`,
`collections`, `reclaimed`, `peak_bytes`, `pause_nanoseconds`,
`max_pause_nanoseconds`, `minor_collections`, `major_collections`,
`promoted_objects`, `remembered_slots`, `young_bytes`, `old_bytes`,
`incremental_slices`, `address_index_builds`, and `base_index_builds`.
`live_bytes` and `object_count` describe the current managed heap.
`young_bytes` and `old_bytes` split it by generation, and `remembered_slots`
is the current old-to-young barrier table size. The other counters are
process-lifetime totals; the time fields are wall-clock nanoseconds spent
inside collections, not mutator time. `address_index_builds` and
`base_index_builds` count lazily built lookup indexes and are intended for
performance diagnostics.

```vaca
use std::gc;

fn main() -> i64 {
    if !gc::is_precise() { return 0; }
    let before = gc::stats();
    let text = "temporary:" + "value";
    text = "";
    gc::collect();
    print_i64(gc::stats().object_count - before.object_count);
    0
}
```

## `std::thread` and `std::sync`

`thread::spawn(function)` runs a zero-parameter function on a new registered
Vaca OS thread and returns `Thread<T>`. `thread::join(handle)` waits and returns
the memoized result; copied handles and repeated/concurrent joins are valid.
`thread::yield_now()` yields the current OS time slice. Dropping handles does not
cancel work, and normal process shutdown drains running threads before GC
finalization. See [Vaca threads and synchronization](language/threads.md) for
result-type restrictions, managed sharing, shutdown, and executor-local futures.

`sync::mutex_new()` creates a copyable native mutex handle.
`sync::with_lock(mutex, callback)` runs a callback while holding the lock and
returns its result. Use it for compound application-level invariants; individual
managed vector, closure-environment, and mutable-global operations are guarded
separately in thread-using programs. Fatal runtime traps terminate the process,
so mutexes are not poisoned.

## Loading and emitted code

The standard-library sources are compiled into the `vacac` binary. Loading them
only makes their names available: after name resolution, functions, impls, and
constants that cannot be reached from user declarations are removed before
semantic analysis and specialization. Native helper functions are emitted only
for library modules that survive that pass. A program that does not use the
library therefore has the same generic-instance budget and IR surface as before
the standard library existed.

`vacac` links an embedded object built from the small native support file
`runtime/stdlib.c` into executable and `--run` builds that use directory, clock,
sleeping, random, or simple path/environment helpers, in both GC modes. Precise
builds also link the embedded object built from `runtime/gc.c`. Every executable
links `runtime/concurrency.c` for task initialization/shutdown and pthread
support, plus `runtime/threads.c` for Vaca thread and managed-synchronization
support; async programs additionally use cooperative executors and the native
worker pool. The sources are precompiled by `build.rs` when `vacac` itself is
built. When relinking an emitted object yourself, include the corresponding
runtime sources; see
[Linking](usage.md#linking-native-code).
