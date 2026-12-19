use crate::common::*;

#[test]
fn mutable_reference_fields_reborrow_move_and_restore() {
    let result = compile_and_run(
        r#"
        struct Holder { slot: &mut i64 }
        fn inc(value: &mut i64) -> unit { *value = *value + 1; }

        fn main() -> i64 {
            let x = 1;
            let y = 10;
            let holder = Holder { slot: &mut x };
            inc(&mut *holder.slot);
            inc(&mut *holder.slot);
            inc(holder.slot);
            holder.slot = &mut y;
            inc(holder.slot);
            holder.slot = &mut x;
            inc(&mut *holder.slot);
            if x != 5 { return 1; }
            if y != 11 { return 2; }
            0
        }
        "#,
        "affine-field-reborrow-restore",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn affine_aggregates_move_through_branches_loops_and_functions() {
    let result = compile_and_run(
        r#"
        struct Holder { slot: &mut i64 }
        fn inc(value: &mut i64) -> unit { *value = *value + 1; }
        fn take(holder: Holder) -> unit { inc(holder.slot); }
        fn identity(holder: Holder) -> Holder { holder }

        fn main() -> i64 {
            let x = 100;
            let holder = Holder { slot: &mut x };
            let selected = if true { holder } else { holder };
            let restored = identity(selected);
            let i = 0;
            while i < 2 {
                inc(restored.slot);
                restored.slot = &mut x;
                i = i + 1;
            }
            take(restored);
            x - 103
        }
        "#,
        "affine-field-control-flow",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn mutable_reference_fields_work_in_tuples_arrays_and_enums() {
    let result = compile_and_run(
        r#"
        enum Maybe { None, Some(&mut i64) }
        fn inc(value: &mut i64) -> unit { *value = *value + 1; }

        fn main() -> i64 {
            let x = 1;
            let y = 2;
            let pair = (&mut x, &mut y);
            let (first, second) = pair;
            inc(&mut *first);
            inc(second);
            if x != 2 || y != 3 { return 1; }

            let left = 10;
            let right = 20;
            let values = [&mut left, &mut right];
            inc(values[0]);
            inc(values[1]);
            let maybe = Maybe::Some(&mut left);
            match maybe {
                Maybe::Some(slot) => { inc(slot); 0 },
                Maybe::None => { 1 },
            };
            if left != 12 || right != 21 { return 2; }
            0
        }
        "#,
        "affine-field-aggregate-kinds",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn aggregate_lifetimes_can_forward_and_extract_mutable_references() {
    let result = compile_and_run(
        r#"
        struct Holder<'a> { slot: &'a mut i64 }
        fn make<'a>(value: &'a mut i64) -> Holder<'a> {
            Holder { slot: value }
        }
        fn extract<'a>(holder: Holder<'a>) -> &'a mut i64 { holder.slot }
        fn inc(value: &mut i64) -> unit { *value = *value + 1; }

        fn main() -> i64 {
            let x = 1;
            const reference = &mut x;
            let holder = make(reference);
            const output = extract(holder);
            inc(output);
            x - 2
        }
        "#,
        "affine-field-lifetime-extract",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn aggregate_lifetimes_are_substituted_from_use_site_arguments() {
    let result = compile_and_run(
        r#"
        struct Holder<'b> { slot: &'b mut i64 }
        struct Span<'b> { value: &'b i64 }
        fn extract<'a>(holder: Holder<'a>) -> &'a mut i64 { holder.slot }
        fn first<'a>(span: Span<'a>) -> &'a i64 { span.value }
        fn inc(value: &mut i64) -> unit { *value = *value + 1; }

        fn main() -> i64 {
            let x = 1;
            const reference = &mut x;
            let holder = Holder { slot: reference };
            const output = extract(holder);
            inc(output);
            const answer = 41;
            let span = Span { value: &answer };
            if x != 2 { return 1; }
            *first(span) + x - 43
        }
        "#,
        "affine-field-use-site-lifetime-substitution",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn mutable_reference_aggregates_reject_double_moves_and_borrowed_moves() {
    for (source, name, diagnostic) in [
        (
            "struct Holder { slot: &mut i64 } fn inc(value: &mut i64) -> unit { *value = *value + 1; } fn main() -> i64 { let x = 1; let holder = Holder { slot: &mut x }; inc(holder.slot); inc(holder.slot); 0 }",
            "affine-field-double-move",
            "cannot use `holder` after it was moved",
        ),
        (
            "struct Pair { slot: &mut i64, count: i64 } fn inc(value: &mut i64) -> unit { *value = *value + 1; } fn main() -> i64 { let x = 1; let pair = Pair { slot: &mut x, count: 2 }; inc(pair.slot); let copy = pair; copy.count }",
            "affine-parent-after-field-move",
            "cannot use `pair` after it was moved",
        ),
        (
            "struct Holder { slot: &mut i64 } fn main() -> i64 { let x = 1; let holder = Holder { slot: &mut x }; const pointer = &holder; const value = (*pointer).slot; 0 }",
            "affine-move-through-shared-reference",
            "cannot move a value containing mutable references out of borrowed content",
        ),
        (
            "fn inc(value: &mut i64) -> unit { *value = *value + 1; } fn main() -> i64 { let x = 1; let y = 2; let values = [&mut x, &mut y]; let i = 0; inc(values[i]); 0 }",
            "affine-dynamic-index-move",
            "cannot move a value containing mutable references through a non-constant index",
        ),
        (
            "struct Holder { slot: &mut i64 } fn make() -> Holder { let x = 1; Holder { slot: &mut x } } fn main() -> i64 { 0 }",
            "affine-local-return",
            "cannot return a value containing a reference to a local binding",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn conditional_assignments_release_overwritten_mutable_references() {
    let result = compile_and_run(
        r#"
        struct Holder { slot: &mut i64 }

        fn main() -> i64 {
            let x = 1;
            let y = 2;
            let holder = Holder { slot: &mut x };
            if true {
                holder.slot = &mut y;
            } else {
                holder.slot = &mut y;
            }
            x = 3;
            *holder.slot
        }
        "#,
        "affine-field-conditional-detach",
    );
    assert_eq!(result.status.code(), Some(2));

    let result = compile_and_run(
        r#"
        struct Holder { slot: &mut i64 }

        fn main() -> i64 {
            let x = 1;
            let y = 2;
            let holder = Holder { slot: &mut x };
            match true {
                true => { holder.slot = &mut y; 0 },
                false => { holder.slot = &mut y; 0 },
            };
            x = 3;
            *holder.slot
        }
        "#,
        "affine-field-match-detach",
    );
    assert_eq!(result.status.code(), Some(2));

    for (source, name, diagnostic) in [
        (
            "struct Holder { slot: &mut i64 } fn main() -> i64 { let x = 1; let y = 2; let holder = Holder { slot: &mut x }; if true { holder.slot = &mut y; } x = 3; *holder.slot }",
            "affine-field-single-branch-keeps-loan",
            "cannot modify `x` while it is borrowed",
        ),
        (
            "struct Holder { slot: &mut i64 } fn main() -> i64 { let x = 1; let y = 2; let holder = Holder { slot: &mut x }; true || if true { holder.slot = &mut y; true } else { holder.slot = &mut y; true }; x = 3; *holder.slot }",
            "affine-field-short-circuit-keeps-loan",
            "cannot modify `x` while it is borrowed",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn mutable_reference_aggregates_reject_bad_storage_and_aliasing() {
    for (source, name, diagnostic) in [
        (
            "struct Holder { slot: &mut i64 } fn main() -> i64 { let x = 1; let holder = Holder { slot: &mut x }; let values: Vec<Holder> = vec_new(); 0 }",
            "affine-vector-storage",
            "types containing mutable references cannot be stored in vectors",
        ),
        (
            "struct X { children: Vec<X>, slot: &mut i64 } fn main() -> i64 { 0 }",
            "affine-recursive-vector-storage",
            "types containing mutable references cannot be stored in vectors",
        ),
        (
            "struct X { children: [Vec<X>; 1], slot: &mut i64 } fn main() -> i64 { 0 }",
            "affine-recursive-array-vector-storage",
            "types containing mutable references cannot be stored in vectors",
        ),
        (
            "struct Holder { slot: &mut i64 } fn main() -> i64 { let x = 1; let holder = Holder { slot: &mut x }; let closure = fn() -> i64 { holder.slot; 0 }; 0 }",
            "affine-closure-capture",
            "closures cannot capture values containing mutable references",
        ),
        (
            "struct Holder { slot: &mut i64 } fn main() -> i64 { let x = 1; let holder = Holder { slot: &mut x }; x = 2; *holder.slot }",
            "affine-target-write",
            "cannot modify `x` while it is borrowed",
        ),
        (
            "struct Holder { slot: &mut i64 } fn take(left: Holder, right: Holder) -> unit { } fn main() -> i64 { let x = 1; take(Holder { slot: &mut x }, Holder { slot: &mut x }); 0 }",
            "affine-overlapping-arguments",
            "overlapping mutable references cannot be passed to the same call",
        ),
        (
            "fn main() -> i64 { let x = 1; let values = [&mut x, &mut x]; 0 }",
            "affine-overlapping-aggregate",
            "overlapping mutable references cannot be stored in the same aggregate",
        ),
        (
            "fn inc(value: &mut i64) -> unit { *value = *value + 1; } fn main() -> i64 { let x = 1; const reference = &mut x; let pair = (reference, 2); inc(reference); 0 }",
            "affine-plain-reference-storage-move",
            "cannot use `reference` after it was moved",
        ),
        (
            "struct Holder { slot: &mut i64 } fn inc(value: &mut i64) -> unit { *value = *value + 1; } fn main() -> i64 { let x = 1; let holder = Holder { slot: &mut x }; let i = 0; while i < 2 { inc(holder.slot); i = i + 1; } 0 }",
            "affine-loop-new-move",
            "cannot move `holder` in a loop",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}
