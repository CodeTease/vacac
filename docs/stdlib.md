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

## `std::str`

| Function | Behavior |
|---|---|
| `str_len(value) -> i64` | UTF-8 byte length. |
| `byte_at(value, index) -> i64` | Raw byte at a valid index; intended for low-level code. |
| `compare(left, right) -> i64` | Byte-wise lexicographic result (`-1`, `0`, `1`). |
| `concat(left, right) -> str` | Allocates a new concatenated string. |
| `slice(value, start, end) -> Option<str>` | Half-open byte range; rejects invalid, reversed, or non-UTF-8-boundary ranges. |
| `find(value, needle, start) -> Option<i64>` | First byte offset at or after `start`. |
| `contains(value, needle) -> bool` | Substring test. |
| `starts_with`, `ends_with` | Prefix and suffix tests. |
| `parse_i64(value) -> Option<i64>` | Strict full-string signed decimal parse, including `i64::MIN`. |
| `to_string(value: i64) -> str` | Locale-independent decimal formatting. |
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
| `vec_insert(values, index, value) -> bool` | Inserts at `0..=len`. |
| `vec_remove(values, index) -> Option<T>` | Removes and shifts the suffix. |
| `vec_sort_by(values, compare) -> unit` | In-place unstable heapsort with `fn(T, T) -> i64`. |
| `vec_sort<T: Ord>(values) -> unit` | In-place sort through `std::cmp::Ord`. |

`vec_sort_by` is not stable; equal elements may reorder. The comparator must be
consistent and must not mutate the vector being sorted. Structural changes
through an alias can invalidate raw element pointers.

`for value in vector` still starts with the length at loop entry, so appends do
not extend the iteration. Clear, pop, and remove are observed between
iterations: shrinking can end the loop early.

## `std::math`

Integer helpers are `abs`, `min`, and `max`; `abs(i64::MIN)` follows the normal
signed-overflow trap. Floating-point helpers come in `f64` and `_f32` forms:

- `sqrt`, `pow`, `floor`, `ceil`, `round`, `trunc`
- `abs_f64`, `abs_f32`
- `min_f64`, `min_f32`, `max_f64`, `max_f32`

The scalar functions use LLVM floating-point intrinsics. `min`/`max` variants
return the right operand when the comparison is false, so NaN behavior follows
ordinary Vaca comparisons.

## `std::io`, `std::fs`, and `std::process`

`std::io::IoError` has `Open`, `Read`, `Write`, `InvalidText`, and `Closed`
variants.

| Function | Behavior |
|---|---|
| `io::read_line() -> Result<Option<str>, IoError>` | Reads one line, strips LF and CRLF, returns `Ok(None)` at clean EOF. Blank lines are `Ok(Some(""))`. Embedded NUL and invalid UTF-8 report `InvalidText`. |
| `fs::read_to_string(path) -> Result<str, IoError>` | Reads a complete regular file and rejects NUL or invalid UTF-8. |
| `fs::write_string(path, contents) -> Result<unit, IoError>` | Replaces the destination. A write or close failure can leave partial output. |
| `process::exit(code) -> unit` | Exits with the low eight bits of `code`, matching a return from `main`. |

The line reader uses the same C stdin stream as `read_i64()`, so the two can be
mixed.

The file helpers do not retain handles after they return; each call opens, uses,
and closes the file before reporting success or failure. Vaca has no finalizers
or destructors, so native resources obtained through C FFI must be released by
explicit calls. See [Resource lifetime and finalizers](usage.md#resource-lifetime-and-finalizers).

## `std::gc`

`std::gc` exposes the precise collector to Vaca code. These functions are safe
to call in both GC modes; without `--gc=precise` the queries report the legacy
leak-until-exit mode.

| Function | Behavior |
|---|---|
| `gc::is_precise() -> bool` | Whether the program uses the precise tracing collector. |
| `gc::collect() -> unit` | Runs a collection immediately. A no-op with `--gc=off`. |
| `gc::stats() -> GcStats` | Snapshots the collector counters. |

`GcStats` fields are `live_bytes`, `object_count`, `allocations`, `growths`,
`collections`, `reclaimed`, `peak_bytes`, `pause_nanoseconds`,
`max_pause_nanoseconds`, `minor_collections`, `major_collections`,
`promoted_objects`, `remembered_slots`, `young_bytes`, `old_bytes`, and
`incremental_slices`. `live_bytes` and `object_count` describe the current
managed heap. `young_bytes` and `old_bytes` split it by generation, and
`remembered_slots` is the current old-to-young barrier table size. The other
counters are process-lifetime totals; the time fields are wall-clock
nanoseconds spent inside collections, not mutator time.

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

## `std::env`

`std::env::args() -> Result<Vec<str>, ArgsError>` returns the complete process
argument vector, including `argv[0]`. `ArgsError::NotUnicode(index)` identifies
the first argument that is not valid UTF-8. The program entry point remains
`fn main() -> i64`.

Runtime arguments can be passed through `--run`:

```sh
vacac app.vca --run -- alpha "two words"
```

Arguments after the separator are forwarded unchanged as operating-system
strings. Without `--run`, program arguments are rejected.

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
    let map: HashMap<str, i64> = hash_map_new::<str, i64>();
    hash_map_insert(map, "answer", 41);
    hash_map_insert(map, "answer", 42);
    match hash_map_get(map, "answer") {
        Some(value) => { value - 42 },
        None => { 1 },
    }
}
```

Available functions are `hash_map_new`, `hash_map_len`, `hash_map_get`,
`hash_map_contains_key`, `hash_map_insert`, and `hash_map_remove`. The
constructor needs explicit type arguments because function return types do not
participate in generic inference. Capacity starts at eight slots and grows by
doubling before the occupied load factor reaches three quarters. Removal uses a
tombstone so later keys in the same probe chain remain reachable.

## Loading and emitted code

The standard-library sources are compiled into the `vacac` binary. Loading them
only makes their names available: after name resolution, functions and impls
that cannot be reached from user declarations are removed before semantic
analysis and specialization. Native helper functions are emitted only for
library modules that survive that pass. A program that does not use the library
therefore has the same generic-instance budget and IR surface as before the
standard library existed.
