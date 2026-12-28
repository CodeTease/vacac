# References and raw pointers

## Shared and mutable references

Shared references use `&T`; `&value` borrows an eligible local, including a mutable `let` binding, and `*reference` reads through it. Mutable references use `&mut T` and `&mut value`:

```vaca
fn read(value: &i64) -> i64 { *value }
fn increment(value: &mut i64) -> unit { *value = *value + 1; }

fn main() -> i64 {
    const answer = 42;
    let count = 41;
    if true {
        const count_ref: &mut i64 = &mut count;
        increment(count_ref);
        0
    } else {
        0
    };
    read(&answer) + count - 84
}
```

## Borrow rules

A fresh mutable reference borrows a place rooted at a named mutable local binding (`let`, never `const` or loop variables), including a struct field or fixed-array element. It must initialize a `const` local or an aggregate component (a struct field, enum payload, tuple element, or fixed-array element) before it can be passed to a function or written through with `*reference`; a bare fresh borrow cannot be passed directly to a call. Mutable references cannot be copied into another local binding, and one call cannot receive overlapping mutable-reference origins in multiple parameters.

An existing reference can be reborrowed through a direct dereference. `&mut *reference` creates an exclusive child and `&*reference` creates a shared view; both accept field and constant-index projections such as `&mut (*reference).left` and `&(*reference).items[0]`. A reborrow may be bound directly or passed to a call, while a fresh `&mut place` must initialize a `const` local or an aggregate component and cannot be passed directly to a call.

A loan is **non-lexical**: it begins at the borrow expression and ends at the last use of any reference value derived from it. A reference binding that is never used therefore holds no loan after its own statement, a write that follows the last use is allowed, and a reference passed to a call is live for that call. Uses inside a single statement, including every call argument, count as uses at that point.

Uses are tracked per program point, so a loan used in one `if` or `match` arm does not block the sibling arms, and a loan consumed only inside one arm is released when that arm ends. A use inside a loop keeps the loan live across the back edge, so a write earlier in the same body still conflicts even when the use follows it. A loan never outlives its lexical scope.

While a child reborrow is live, it blocks overlapping access through its parent. An exclusive child blocks parent reads, writes, and borrows; a shared child blocks parent writes and exclusive borrows but permits overlapping reads and other shared views. Access through the child itself is always allowed. Known-disjoint fields and constant array indices remain usable, while an unknown index conservatively overlaps. After the child's last use the parent is usable again.

Shared references can borrow either `let` or `const` locals, including struct fields and fixed-array elements. Overlapping shared loans are allowed, but prevent overlapping writes and exclusive borrows while any of them is still live. Constant field names and constant array indices are tracked precisely; unknown indices conservatively overlap. Vector elements remain ineligible.

## Named lifetimes

Named lifetimes can be declared on function signatures (`fn identity<'a>(value: &'a i64) -> &'a i64`) to return a reference tied to an input lifetime. A shared return may originate from more than one shared-reference parameter when every possible origin has the declared lifetime. A mutable return (`-> &'a mut T`) is also supported when the declared lifetime appears on at least one `&'a mut` parameter; it may return that parameter directly, a reborrow such as `&mut *value`, a forwarding call result, or an `if`/`match` selection over eligible mutable parameters. A result may point at a subplace of a parameter, so the input and output pointee types need not match.

Generic type parameters can appear behind named references (for example, `fn identity<'a, T>(value: &'a mut T) -> &'a mut T`); specialization infers the referenced type while the named lifetime remains a checked signature contract. Shared returns still accept only shared-reference origins. A matching lifetime on an `&mut T` parameter does not authorize returning a shared reference, and a shared `&T` parameter does not authorize returning `&mut T`.

Calls that return references conservatively propagate every argument corresponding to an eligible parameter with the return lifetime. A local alias created from the result therefore keeps every possible caller place loaned until the alias's last use. An origin the checker cannot establish is rejected rather than treated as a local-safe value. Returning a local borrow, a reborrow of a local binding that does not originate from a parameter, or a reference with an origin from another or undeclared lifetime is rejected.

Reading a shared reference field out of a reference parameter yields the reference that field's own type names, not one tied to the enclosing borrow. With `struct Holder<'b> { r: &'b i64 }`, `(*h).r` for `h: &'a Holder<'b>` is a `&'b i64`, so `fn get_r<'a, 'b>(h: &'a Holder<'b>, other: &'b i64) -> &'b i64 { (*h).r }` type-checks while returning it under `'a` is rejected. The projections are followed through nested aggregates, fixed-array elements, and references stored in other fields. Only a shared reference carries its own lifetime out this way; a mutable reference stored behind a borrow can only be reborrowed within the enclosing borrow, so it keeps the enclosing parameter's lifetime.

`if` and `match` results can be returned when every branch has only parameter origins with the function's declared lifetime; a branch that can refer to a local cannot escape. A branch-local reference binding may yield a reborrow of an outliving place, which is promoted to the enclosing scope. Function lifetime parameters are scoped to their declaration, and every reference type in a lifetime-generic signature must name one of those parameters.

Function values and lambdas may also return references. A function type `fn(&'a T) -> &'a T` names a return lifetime tied to a parameter; when the return lifetime is elided (`fn(&T) -> &T`), the type is accepted when at least one parameter carries a reference of the same kind. A `'static` reference result is not supported. Named functions with named-lifetime reference returns can be used as function values. A lambda may return a reference obtained from one of its own parameters; returning a reference to a captured binding, a local, or static storage is rejected. Function types erase lifetime names, so an indirect call conservatively treats every reference argument of the result's kind as a possible origin. This keeps those arguments loaned until the result's last use and can be more restrictive than a direct call to the same signature; give the relevant parameters one lifetime when returning an indirect call result from a lifetime-generic function.

Capture origins travel with function values too. A closure that captures a reference parameter can be returned from its source function, and the returned function value keeps the original place loaned through calls, copies, fields, and aggregates, including when it returns another closure that captures the same environment. A closure that captures a block-local binding cannot escape that block. The compiler summarizes each function's capture effect, so a factory that ignores a reference argument does not keep it borrowed just because the function returns a function value. Effects are conservative when the body is unavailable: a function-valued parameter, a recursive function, a function value returned from another call, or a value whose provenance was lost treats every call argument as a possible capture source. A function-bearing parameter stored through caller-owned mutable storage is rejected conservatively. A direct `'static` reference return remains unsupported.

```vaca
fn apply<'a>(function: fn(&'a i64) -> &'a i64, value: &'a i64) -> &'a i64 {
    function(value)
}

fn main() -> i64 {
    let answer = 42;
    let identity = fn(value: &i64) -> &i64 { value };
    *apply(identity, &answer) - 42
}
```

## Reference limitations

Shared references (`&T`) may now be stored in structs, enums, tuples, fixed
arrays, vectors, and closure captures. They may also initialize
`'static` globals that point at other immutable global storage. A value
containing references keeps its source loans live until the value's last use,
and returning such a value is allowed only when every reference originates from
a parameter (or static storage); a reference to a local binding cannot escape
through a returned aggregate. A closure that captures a reference parameter may
be returned as a function value, with the capture origin tracked through copies
and calls. A closure that captures a block-local binding cannot escape that
block, including through the break value of a value-producing `loop`. Capture-effect summaries are conservative for function-valued
parameters, recursive bodies, and values whose provenance was lost; such a call
treats every argument as a possible capture source. Storing a function-bearing
parameter through caller-owned mutable storage is rejected conservatively.

Mutable references (`&mut T`) may be stored in structs, enums, tuples, and
fixed arrays. A value containing a mutable reference is **affine**: it cannot be
copied, and evaluating it as a value moves it. Reading a mutable-reference field
as a value moves that field; use `&mut *value.field` to reborrow it and keep the
aggregate usable. A moved field may be restored by assigning a fresh reference,
and assigning the whole aggregate restores all of its fields. Moving only part
of an aggregate makes the whole value unavailable until the moved parts are
restored, while unrelated fields remain readable and assignable. Moving a value
that is itself borrowed, moving out of borrowed content, and moving through a
non-constant index are rejected. References assembled into one aggregate may not
overlap mutably, and a value containing mutable references may not be moved
while a derived reborrow is live.

Mutable references cannot be stored in vectors, closure captures, or globals.
References to vector elements and references to values containing vectors also
remain unsupported. These restrictions also apply to aggregate types reached
through generic instantiation.

References are still not allowed in extern declarations or direct trait-function
returns. Named-lifetime traits and trait functions are not supported. Closure
capture slots are not borrowable: a closure cannot take a shared reference,
mutable reference, or raw address of a binding it captured. Provenance
propagation covers direct named-function calls, function-value calls, local
reference aliases, reborrows, aggregate construction/destructuring,
function-value capture effects, and `if`/`match` joins; other expression forms
do not propagate reference origins. Liveness granularity is per statement and
per branch arm: every use inside one statement keeps a loan live for that whole
statement, so a write inside a value-producing expression is checked against
uses later in the same statement.

Reference-bearing managed storage is traced by the precise collector; see
[Current scanner limits](../usage.md#current-scanner-limits). Weak references
are described below.

## Raw pointers

Raw pointers use `*const T` and `*mut T`. Form them explicitly with `&raw const place` or `&raw mut place`, then dereference with `*pointer`. Raw pointers retain their target and mutability in Vaca's type checker, are not implicitly convertible to references or between const and mutable forms, and may be stored in aggregates or passed/returned by functions. A `*const T` cannot be assigned through; `*mut T` can.

Address-taking accepts a named local or global variable and projections through struct fields, fixed-array elements, and vector elements, such as `&raw mut rows[0].cells[1]`. Each index is checked and evaluated once; a later index may grow a vector earlier on the path, and the address is computed from the vector's current storage. Mutable address-taking follows ordinary place assignment: vector elements stay mutable through a `const` handle, while fields and array elements of an immutable binding cannot be addressed mutably. An overlapping mutable loan blocks either form, and an overlapping shared loan blocks `&raw mut`. Safe-reference storage is not a valid raw-pointer pointee.

Raw pointers of the same type can be compared with `==` and `!=`; comparison checks the addresses, not the pointees. Typed null uses `null::<*const T>()` or `null::<*mut T>()`. Null cannot be used for non-pointer types or global initializers.

Dereferencing raw pointers has **no runtime validity or lifetime check**: the programmer must ensure the pointer is valid, aligned, and points to live storage. A pointer into a vector refers to that vector's current backing storage and may be invalidated by a later growth. Pointer arithmetic, casts, ordering, null patterns, and raw-pointer global initializers remain unsupported. Raw pointers and safe references are distinct and do not implicitly coerce between one another. See [C FFI](../c-ffi.md) for pointer and string interoperability with native code.

## Weak references

`Weak<T>` is a non-owning managed handle for `Vec<T>` and `str` targets. Create
it with `weak_new(value)`, inspect it with `weak_is_alive(weak)`, and recover a
strong handle with `weak_get(weak, fallback)`. `weak_get` returns a fresh strong
vector/string handle while the target is alive and returns the evaluated
fallback after the target has been reclaimed. A weak handle never keeps its
target alive. Weak handles may be stored in structs, enums, tuples, arrays,
vectors, and closure environments; the collector traces the weak slot itself but
not its target. Weak references require precise GC.
