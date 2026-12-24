# Runtime-sized vectors

`Vec<T>` is a heap-backed, runtime-sized sequence with `i64`, `f32`, `f64`, `bool`, `str`, named enum/struct, fixed-array, and nested-vector element types (but not `unit`). Create an empty vector with a type annotation and append values with `vec_push`:

```vaca
fn main() -> i64 {
    let values: Vec<i64> = vec_new();
    vec_push(values, 10);
    vec_push(values, 20);
    values[1] = 42;
    print_i64(len(values));
    print_i64(values[1]);
    0
}
```

## Creation and mutation

`vec_new()` requires an expected `Vec<T>` type (usually a binding annotation), while `vec_push(vector, value)` appends one type-checked element and returns `unit`. `std::vec` adds checked `vec_get`/`vec_set`, `vec_pop`, `vec_clear`, capacity-reserving `vec_reserve`, `vec_insert`, `vec_remove`, comparator-based `vec_sort_by`, and `vec_sort<T: Ord>`; see the [standard library](../stdlib.md#stdvec).

Vector handles are copied shallowly: assigning, passing, or returning a vector aliases the same contents, and vector equality/inequality compares handle identity. `const` makes only the handle binding immutable; appending and indexed element mutation through that handle are permitted, but rebinding it is not.

## Indexing

Indexing uses signed `i64` indexes and invalid indexes exit with status 1.

## Iteration

Vector iteration evaluates the handle once and captures its starting length. Each iteration visits the next position only while that position is below both the captured starting length and the vector's live length, so appending alone cannot extend the positional bound. An appended element can still be visited when it occupies a position below both limits, such as after an earlier removal. Structural removals are observed, and clearing the vector ends the loop early; clearing and repopulating follows the same positional rule. Element bindings remain immutable. Vector allocations stay alive while a handle or managed reference reaches them; `--gc=off` retains them until process exit.

Raw addresses can target vector elements, including nested subplaces such as `&raw mut rows[i].cells[j]`. The resulting pointer refers to the vector's current backing storage; a later `vec_push` through any alias may relocate that storage, so reacquire the address afterward. See [References and raw pointers](references-and-pointers.md).
