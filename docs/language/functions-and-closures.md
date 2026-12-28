# Function values and closures

## Function types and lambdas

Functions can be used as values and called indirectly. Function types use `fn(parameter_types...) -> result_type`; lambdas use the same fully annotated signature before their body:

```vaca
fn apply(function: fn(i64) -> i64, value: i64) -> i64 {
    function(value)
}

fn increment(value: i64) -> i64 { value + 1 }

fn main() -> i64 {
    let named: fn(i64) -> i64 = increment;
    let doubled: fn(i64) -> i64 = fn(value: i64) -> i64 { value * 2 };
    apply(named, doubled(21)) - 43
}
```

Function values may be passed to and returned from functions, stored in local bindings, used as struct or tuple fields, and stored directly in fixed arrays and vectors.

Function types and lambdas may also return references, such as `fn(&T) -> &T` or `fn(&mut T) -> &mut T`. The returned reference must originate from one of the function's or lambda's reference parameters; a lambda cannot return a reference to a captured binding, a lambda-local, or static storage. Function-type lifetime names are erased at indirect call sites, so a function-value call conservatively treats every reference argument of the result's kind as a possible origin and keeps those arguments loaned until the result's last use.

Function values also carry the origins of references they capture. A closure that captures a reference **parameter** can be returned, and the caller keeps the captured place loaned until the returned function value's last use. These origins travel through aggregates, vectors, bindings, and indirect calls. A returned function value may itself return another closure that captures the same environment, and the origin reaches that inner closure too. A closure that captures a block-local binding cannot escape that block, including through the break value of a value-producing `loop`. The compiler summarizes each function's capture effect, so a factory that ignores a reference argument does not keep that argument borrowed merely because it returns a function value.

Capture-effect summaries are conservative when the callee body is unavailable: a function-valued parameter, a recursive function, a function value returned from another call, or a value whose provenance was lost treats every call argument as a possible capture source. A function-bearing parameter stored through caller-owned mutable storage is rejected conservatively. A direct `'static` reference return is still unsupported.

## Closures and captures

Lambdas may capture local bindings. Each captured value is copied when the lambda is evaluated into a heap-backed environment. With `--gc=off` that environment is retained until process exit; precise GC reclaims it once the closure and all of its copies are unreachable. The copy is shallow: an aliased `Vec` handle still refers to the same contents, while each closure evaluation owns its own environment slots.

Mutable bindings can be assigned through the closure. Every call through the same closure or one of its copies reads and writes the same environment, so state persists after the creating function returns:

```vaca
fn make_counter(seed: i64) -> fn() -> i64 {
    let count = seed;
    fn() -> i64 {
        count = count + 1;
        count
    }
}

fn main() -> i64 {
    const first = make_counter(0);
    const alias = first;
    const second = make_counter(0);

    print_i64(first()); // 1
    print_i64(alias()); // 2
    print_i64(second()); // 1
    print_i64(first()); // 3
    0
}
```

Writes to the enclosing local after the lambda is evaluated do not change the snapshot, and writes through the closure do not write back to the enclosing local. A `const` binding or loop variable remains immutable in a capture, but mutating an element through a captured `const` vector handle is allowed. A closure handle can itself be `const`; that only prevents rebinding the handle, not updates through its mutable capture slots.

Nested lambdas take a fresh snapshot of the values visible when the inner lambda is evaluated, including the current state of the parent closure's captures. Separate lambdas, even ones created from the same source location with the same starting values, have independent environments. Global names are accessed directly rather than captured.

A closure may capture a shared reference (`&T`), and its environment scanner traces
the reference target. The captured value still cannot outlive the source scope:
a closure that captures a non-static reference cannot be returned from the
enclosing function. Mutable references (`&mut T`) cannot be captured yet, and a
closure cannot take a shared borrow, mutable borrow, or raw address of a binding
it captured because another alias could mutate that slot through a callback.
Capturing a value requires reading the whole source binding at creation time, so
a mutable loan that overlaps any part of that binding prevents the capture; a
shared loan does not.

## Equality, storage, and limitations

Function values compare equal when both their code and environment pointers match; separately created closures therefore need not compare equal even when they capture identical values, and mutations do not change closure identity. Module functions used as values obey the same `pub` visibility rules as direct calls. Fixed arrays and vectors store the complete closure value, so captured environments remain available when values are indexed, copied, or iterated. Global function-value initializers are not supported.
