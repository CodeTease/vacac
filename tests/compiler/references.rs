use crate::common::*;

#[test]
fn immutable_local_references_can_be_passed_and_dereferenced() {
    let result = compile_and_run(
        r#"
        fn read<T>(value: &T) -> T { *value }

        fn main() -> i64 {
            const answer: i64 = 42;
            const reference: &i64 = &answer;
            read(reference) - *reference
        }
        "#,
        "references-local-readonly",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn named_lifetimes_allow_parameter_derived_reference_returns() {
    let result = compile_and_run(
        r#"
        fn identity<'a, T>(value: &'a T) -> &'a T { return value; }
        fn forward<'a>(value: &'a i64) -> &'a i64 { return identity(value); }

        fn main() -> i64 {
            const answer: i64 = 42;
            const reference: &i64 = forward(&answer);
            *reference - 42
        }
        "#,
        "references-named-lifetime-return",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn select_if<'a>(condition: bool, first: &'a i64, second: &'a i64) -> &'a i64 {
            if condition { first } else { second }
        }
        fn select_match<'a>(condition: bool, first: &'a i64, second: &'a i64) -> &'a i64 {
            match condition { true => { first }, false => { second } }
        }
        fn main() -> i64 {
            const first = 40;
            const second = 42;
            *select_if(false, &first, &second) + *select_match(true, &first, &second) - 82
        }
        "#,
        "references-named-lifetime-control-flow-joins",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        "fn choose<'a>(shared: &'a i64, mutable: &'a mut i64) -> &'a i64 { shared } fn main() -> i64 { let value = 42; let other = 1; const mutable: &mut i64 = &mut other; *choose(&value, mutable) - 42 }",
        "references-named-lifetime-shared-origin-with-mutable-parameter",
    );
    assert_eq!(result.status.code(), Some(0));

    for (source, name, diagnostic) in [
        (
            "fn identity<'a>(value: &'a i64) -> &'a i64 { value } fn escape<'a>(input: &'a i64) -> &'a i64 { const local = 1; &local } fn main() -> i64 { 0 }",
            "references-named-lifetime-local-escape",
            "cannot return a reference that does not originate from a parameter",
        ),
        (
            "fn choose<'a, 'b>(first: &'a i64, second: &'b i64) -> &'a i64 { second } fn main() -> i64 { 0 }",
            "references-named-lifetime-wrong-origin",
            "returned reference has lifetime `'b`, expected `'a`",
        ),
        (
            "fn choose<'a, 'b>(condition: bool, first: &'a i64, second: &'b i64) -> &'a i64 { if condition { first } else { second } } fn main() -> i64 { 0 }",
            "references-named-lifetime-mixed-if-origins",
            "not all returned reference paths originate from lifetime `'a`",
        ),
        (
            "fn choose<'a, 'b>(condition: bool, first: &'a i64, second: &'b i64) -> &'a i64 { match condition { true => { first }, false => { second } } } fn main() -> i64 { 0 }",
            "references-named-lifetime-mixed-match-origins",
            "not all returned reference paths originate from lifetime `'a`",
        ),
        (
            "fn escape<'a>(input: &'a i64) -> &'a i64 { const local = 1; &local } fn main() -> i64 { 0 }",
            "references-named-lifetime-local-shadow-return",
            "cannot return a reference that does not originate from a parameter",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }

    assert_compile_error(
        "fn choose<'a, 'b>(first: &'a i64, second: &'b i64) -> &'a i64 { const alias = second; alias } fn main() -> i64 { 0 }",
        "references-named-lifetime-local-alias-origin",
        "returned reference has lifetime `'b`, expected `'a`",
    );
    assert_compile_error(
        "fn invalid<'a>(value: &'b i64) -> i64 { 0 } fn main() -> i64 { 0 }",
        "references-named-lifetime-undeclared",
        "undeclared lifetime `'b`",
    );
    assert_compile_error(
        "fn missing_origin<'a>(value: &'a i64, unused: i64) -> &'a i64 { const local = 1; &local } fn main() -> i64 { 0 }",
        "references-named-lifetime-missing-origin",
        "cannot return a reference that does not originate from a parameter",
    );
    assert_compile_error(
        "fn escape<'a>(input: &'a i64) -> &'a i64 { const local = 1; const alias = &local; alias } fn main() -> i64 { 0 }",
        "references-named-lifetime-local-alias-escape",
        "cannot return a reference that does not originate from a parameter",
    );
    assert_compile_error(
        "fn invalid<'a>(value: &'a mut i64) -> &'a i64 { value } fn main() -> i64 { 0 }",
        "references-named-lifetime-mutable-only-origin",
        "return lifetime `'a` must appear on a shared-reference parameter",
    );
    assert_compile_error(
        "fn wrong_parameter<'a>(shared: &'a i64, mutable: &'a mut i64) -> &'a i64 { mutable } fn main() -> i64 { 0 }",
        "references-named-lifetime-mutable-parameter-return",
        "not all returned reference paths originate from lifetime `'a`",
    );
}

#[test]
fn generic_functions_preserve_named_lifetimes_during_type_specialization() {
    let result = compile_and_run(
        r#"
        fn identity<'a, T>(value: &'a T) -> &'a T { value }
        fn choose<'a, T>(condition: bool, first: &'a T, second: &'a T) -> &'a T {
            if condition { first } else { second }
        }
        fn main() -> i64 {
            const first = 10;
            const second = 32;
            *identity(&first) + *identity::<i64>(&second)
                + *choose(false, &first, &second) - 74
        }
        "#,
        "references-generic-named-lifetimes",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn choose<'a, 'b, T>(first: &'a T, second: &'b T) -> &'a T { second } fn main() -> i64 { const first = 1; const second = 2; *choose(&first, &second) }",
        "references-generic-named-lifetime-invalid-return",
        "returned reference has lifetime `'b`, expected `'a`",
    );

    assert_compile_error(
        "fn identity<'a, T>(value: &'a T) -> &'a T { value } fn main() -> i64 { let value = 42; const reference = identity(&value); value = 43; *reference }",
        "references-generic-return-loan",
        "cannot modify `value` while it is borrowed",
    );
}

#[test]
fn generic_mutable_references_infer_types_without_weakening_borrow_rules() {
    let result = compile_and_run(
        r#"
        fn set<'a, T>(value: &'a mut T, replacement: T) -> unit {
            *value = replacement;
        }
        fn main() -> i64 {
            let inferred = 1;
            let explicit = 2;
            if true {
                const reference: &mut i64 = &mut inferred;
                set(reference, 20);
                *reference - 20
            } else { 1 };
            if true {
                const reference: &mut i64 = &mut explicit;
                set::<i64>(reference, 22);
                *reference - 22
            } else { 1 };
            inferred + explicit - 42
        }
        "#,
        "references-generic-mutable-inference",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn set<'a, T>(value: &'a mut T, replacement: T) -> unit { *value = replacement; } fn main() -> i64 { let value = 1; const reference: &i64 = &value; set(reference, 2); 0 }",
        "references-generic-mutable-rejects-shared-reference",
        "generic argument has type `&i64`, expected `&mut T`",
    );

    assert_compile_error(
        "fn invalid<'a, T>(value: &'a mut T) -> &'a T { value } fn main() -> i64 { let value = 1; const reference: &mut i64 = &mut value; *invalid(reference) }",
        "references-generic-mutable-cannot-authorize-shared-return",
        "return lifetime `'a` must appear on a shared-reference parameter",
    );

    assert_compile_error(
        "fn set<'a, T>(value: &'a mut T, replacement: T) -> unit { *value = replacement; } fn main() -> i64 { let value = 1; if true { const reference: &mut i64 = &mut value; set(reference, 2); value; *reference } else { 0 } 0 }",
        "references-generic-mutable-loan-blocks-access",
        "cannot access `value` while it is mutably borrowed",
    );
}

#[test]
fn named_lifetime_provenance_unions_same_lifetime_parameters() {
    let result = compile_and_run(
        r#"
        fn choose<'a>(condition: bool, first: &'a i64, second: &'a i64) -> &'a i64 {
            if condition { first } else { second }
        }
        fn forward<'a>(condition: bool, first: &'a i64, second: &'a i64) -> &'a i64 {
            const alias = choose(condition, first, second);
            alias
        }
        fn main() -> i64 {
            const first = 10;
            const second = 32;
            *forward(false, &first, &second) - 32
        }
        "#,
        "references-named-lifetime-same-lifetime-origins",
    );
    assert_eq!(result.status.code(), Some(0));

    for (place, name) in [("first", "first"), ("second", "second")] {
        let source = format!(
            "fn choose<'a>(condition: bool, first: &'a i64, second: &'a i64) -> &'a i64 {{ if condition {{ first }} else {{ second }} }} fn main() -> i64 {{ let first = 10; let second = 32; const selected = choose(true, &first, &second); {place} = 42; *selected }}"
        );
        assert_compile_error(
            &source,
            &format!("references-call-return-loans-{name}"),
            &format!("cannot modify `{name}` while it is borrowed"),
        );
    }
}

#[test]
fn match_returned_references_keep_loans_for_every_possible_origin() {
    let result = compile_and_run(
        r#"
        fn select<'a>(condition: bool, first: &'a i64, second: &'a i64) -> &'a i64 {
            match condition {
                true => { first },
                false => { second },
            }
        }
        fn main() -> i64 {
            const first = 20;
            const second = 22;
            *select(false, &first, &second) - 22
        }
        "#,
        "references-match-return-loan-readable",
    );
    assert_eq!(result.status.code(), Some(0));

    for (place, name) in [("first", "first"), ("second", "second")] {
        let source = format!(
            "fn select<'a>(condition: bool, first: &'a i64, second: &'a i64) -> &'a i64 {{ match condition {{ true => {{ first }}, false => {{ second }} }} }} fn main() -> i64 {{ let first = 20; let second = 22; const selected = select(true, &first, &second); {place} = 42; *selected }}"
        );
        assert_compile_error(
            &source,
            &format!("references-match-return-loans-{name}"),
            &format!("cannot modify `{name}` while it is borrowed"),
        );
    }
}

#[test]
fn named_lifetime_signature_parameters_are_scoped_and_well_formed() {
    for (source, name, diagnostic) in [
        (
            "fn invalid<'a, 'a>(value: &'a i64) -> i64 { 0 } fn main() -> i64 { 0 }",
            "references-duplicate-lifetime-parameter",
            "lifetime parameter `'a` is defined more than once",
        ),
        (
            "fn invalid<'a, a>(value: &'a i64) -> i64 { 0 } fn main() -> i64 { 0 }",
            "references-type-lifetime-name-collision",
            "`a` cannot be both a type and lifetime parameter",
        ),
        (
            "fn invalid<'a>(value: &i64) -> i64 { 0 } fn main() -> i64 { 0 }",
            "references-named-lifetime-required-in-generic-signature",
            "references in lifetime-generic declarations must name a lifetime",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn returned_reference_calls_propagate_shared_loans_through_aliases() {
    let source = "fn identity<'a>(value: &'a i64) -> &'a i64 { value } fn relay<'a>(value: &'a i64) -> &'a i64 { const alias = identity(value); alias } fn main() -> i64 { let answer = 42; const reference = relay(&answer); answer = 43; *reference }";
    assert_compile_error(
        source,
        "references-call-return-loan-through-alias",
        "cannot modify `answer` while it is borrowed",
    );
    assert_compile_error(
        "fn identity<'a>(value: &'a i64) -> &'a i64 { value } fn main() -> i64 { let answer = 42; const reference = identity(&answer); const mutable: &mut i64 = &mut answer; *reference }",
        "references-call-return-loan-blocks-mutable-borrow",
        "`answer` is already mutably borrowed",
    );

    let result = compile_and_run(
        "fn identity<'a>(value: &'a i64) -> &'a i64 { value } fn main() -> i64 { let answer = 42; const reference = identity(&answer); *reference - 42 }",
        "references-call-return-loan-readable",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn returned_reference_projections_do_not_narrow_argument_loans() {
    assert_compile_error(
        r#"
        struct Point { x: i64, y: i64 }
        struct Holder { left: Point, right: Point }

        fn left<'a>(holder: &'a Holder) -> &'a Point { &(*holder).left }

        fn main() -> i64 {
            let holder = Holder {
                left: Point { x: 1, y: 2 },
                right: Point { x: 3, y: 4 },
            };
            const x: &i64 = &(*left(&holder)).x;
            holder.left.x = 99;
            *x - 1
        }
        "#,
        "references-returned-projection-does-not-narrow",
        "cannot modify `holder` while it is borrowed",
    );
}

#[test]
fn shared_references_can_be_reborrowed_through_direct_dereferences() {
    let result = compile_and_run(
        r#"
        fn read(value: &i64) -> i64 { *value }
        fn reborrow<'a>(value: &'a i64) -> &'a i64 {
            const alias: &'a i64 = &*value;
            alias
        }
        fn main() -> i64 {
            let answer = 42;
            const original: &i64 = &answer;
            const alias: &i64 = &*original;
            read(alias) + *reborrow(original) - 84
        }
        "#,
        "references-shared-direct-reborrow",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn escape<'a>(input: &'a i64) -> &'a i64 { let local = 1; const reference: &i64 = &local; &*reference } fn main() -> i64 { 0 }",
        "references-reborrow-local-lifetime-escape",
        "cannot return a reference that does not originate from a parameter",
    );
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let answer = 42;
            const mutable: &mut i64 = &mut answer;
            const shared: &i64 = &*mutable;
            *shared - 42
        }
        "#,
        "references-shared-mutable-reborrow",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn main() -> i64 { let answer = 42; const mutable: &mut i64 = &mut answer; const shared: &i64 = &*mutable; *mutable = 1; *shared }",
        "references-shared-reborrow-blocks-parent-write",
        "cannot modify `answer` while it is borrowed",
    );
    assert_compile_error(
        "fn main() -> i64 { let answer = 42; const shared: &i64 = &answer; const mutable: &mut i64 = &mut *shared; 0 }",
        "references-mutable-through-shared-reborrow",
        "cannot mutably borrow through a shared reference",
    );
}

#[test]
fn mutable_reborrows_nest_and_release_parent_loans_at_last_use() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 0;
            if true {
                const parent: &mut i64 = &mut value;
                const child: &mut i64 = &mut *parent;
                *child = 42;
                0
            } else {
                0
            };
            value - 42
        }
        "#,
        "references-mutable-reborrow-scope-release",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        struct Pair { left: i64, right: i64 }

        fn main() -> i64 {
            let pair = Pair { left: 0, right: 0 };
            const whole: &mut Pair = &mut pair;
            const left: &mut i64 = &mut (*whole).left;
            (*whole).right = 40;
            *left = 2;
            (*whole).right + *left - 42
        }
        "#,
        "references-mutable-reborrow-projected-places",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let first = 0;
            let second = 0;
            if true {
                const first_ref: &mut i64 = &mut first;
                const second_ref: &mut i64 = &mut second;
                const selected = if false {
                    const child: &mut i64 = &mut *first_ref;
                    child
                } else {
                    const child: &mut i64 = &mut *second_ref;
                    child
                };
                *selected = 42;
                0
            } else {
                0
            };
            if first != 0 { return 1; }
            if second != 42 { return 2; }
            if true {
                const first_ref: &mut i64 = &mut first;
                const second_ref: &mut i64 = &mut second;
                const selected = if true {
                    const child: &mut i64 = &mut *first_ref;
                    child
                } else {
                    const child: &mut i64 = &mut *second_ref;
                    child
                };
                *selected = 12;
                0
            } else {
                0
            };
            if first != 12 { return 3; }
            if second != 42 { return 4; }
            first + second - 54
        }
        "#,
        "references-mutable-reborrow-branch-join",
    );
    assert_eq!(result.status.code(), Some(0));

    for (source, name, diagnostic) in [
        (
            "fn main() -> i64 { let value = 0; const parent: &mut i64 = &mut value; const child: &mut i64 = &mut *parent; *parent = 1; *child }",
            "references-mutable-reborrow-parent-write",
            "cannot access `value` while it is mutably borrowed",
        ),
        (
            "fn main() -> i64 { let value = 0; const parent: &mut i64 = &mut value; const first: &mut i64 = &mut *parent; const second: &mut i64 = &mut *parent; *first }",
            "references-mutable-reborrow-sibling",
            "`value` is already mutably borrowed",
        ),
        (
            "struct Pair { left: i64, right: i64 } fn main() -> i64 { let pair = Pair { left: 0, right: 0 }; const whole: &mut Pair = &mut pair; const left: &mut i64 = &mut (*whole).left; *whole = Pair { left: 1, right: 2 }; *left }",
            "references-mutable-reborrow-parent-whole-write",
            "cannot access `pair` while it is mutably borrowed",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn named_lifetimes_allow_mutable_reference_returns() {
    let result = compile_and_run(
        r#"
        fn identity<'a, T>(value: &'a mut T) -> &'a mut T { value }
        fn forward<'a>(value: &'a mut i64) -> &'a mut i64 { identity(value) }
        fn choose<'a>(condition: bool, first: &'a mut i64, second: &'a mut i64) -> &'a mut i64 {
            if condition { first } else { second }
        }

        fn main() -> i64 {
            let value = 0;
            if true {
                const parent: &mut i64 = &mut value;
                const child = forward(parent);
                *child = 42;
                0
            } else {
                0
            };
            value - 42
        }
        "#,
        "references-mutable-named-lifetime-return",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn select<'a>(condition: bool, first: &'a mut i64, second: &'a mut i64) -> &'a mut i64 {
            match condition {
                true => { first },
                false => { second },
            }
        }

        fn main() -> i64 {
            let first = 0;
            let second = 0;
            if true {
                const first_ref: &mut i64 = &mut first;
                const second_ref: &mut i64 = &mut second;
                const selected = select(false, first_ref, second_ref);
                *selected = 42;
                0
            } else {
                0
            };
            if first != 0 { return 1; }
            if second != 42 { return 2; }
            if true {
                const first_ref: &mut i64 = &mut first;
                const second_ref: &mut i64 = &mut second;
                const selected = select(true, first_ref, second_ref);
                *selected = 12;
                0
            } else {
                0
            };
            if first != 12 { return 3; }
            if second != 42 { return 4; }
            first + second - 54
        }
        "#,
        "references-mutable-named-lifetime-match",
    );
    assert_eq!(result.status.code(), Some(0));

    for (source, name, diagnostic) in [
        (
            "fn escape<'a>(input: &'a mut i64) -> &'a mut i64 { let local = 1; const reference: &mut i64 = &mut local; reference } fn main() -> i64 { 0 }",
            "references-mutable-return-local-escape",
            "cannot return a reference that does not originate from a parameter",
        ),
        (
            "fn choose<'a, 'b>(first: &'a mut i64, second: &'b mut i64) -> &'a mut i64 { second } fn main() -> i64 { 0 }",
            "references-mutable-return-wrong-lifetime",
            "returned reference has lifetime `'b`, expected `'a`",
        ),
        (
            "fn choose<'a, 'b>(condition: bool, first: &'a mut i64, second: &'b mut i64) -> &'a mut i64 { if condition { first } else { second } } fn main() -> i64 { 0 }",
            "references-mutable-return-mixed-lifetimes",
            "not all returned reference paths originate from lifetime `'a`",
        ),
        (
            "fn invalid<'a>(value: &'a i64) -> &'a mut i64 { value } fn main() -> i64 { 0 }",
            "references-mutable-return-shared-origin",
            "return lifetime `'a` must appear on a mutable-reference parameter",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn mutable_reborrow_and_return_loans_cover_call_arguments() {
    let result = compile_and_run(
        r#"
        struct Pair { left: i64, right: i64 }
        fn set_both(first: &mut i64, second: &mut i64) -> unit {
            *first = 20;
            *second = 22;
        }

        fn main() -> i64 {
            let pair = Pair { left: 0, right: 0 };
            const whole: &mut Pair = &mut pair;
            set_both(&mut (*whole).left, &mut (*whole).right);
            (*whole).left + (*whole).right - 42
        }
        "#,
        "references-reborrow-disjoint-call-arguments",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn set_both(first: &mut i64, second: &mut i64) -> unit { *first = 1; *second = 2; } fn main() -> i64 { let values = [0, 0]; const parent: &mut [i64; 2] = &mut values; set_both(&mut (*parent)[0], &mut (*parent)[0]); 0 }",
        "references-reborrow-overlapping-call-arguments",
        "overlapping mutable references cannot be passed to the same call",
    );
    assert_compile_error(
        "fn observe(value: &mut i64, other: i64) -> i64 { *value + other } fn main() -> i64 { let value = 0; const parent: &mut i64 = &mut value; observe(&mut *parent, loop { *parent = 9; break 0; }) }",
        "references-reborrow-later-call-argument",
        "cannot access `value` while it is mutably borrowed",
    );

    let result = compile_and_run(
        r#"
        fn identity<'a>(value: &'a mut i64) -> &'a mut i64 { value }

        fn main() -> i64 {
            let value = 0;
            const parent: &mut i64 = &mut value;
            const child = identity(parent);
            *child = 42;
            0
        }
        "#,
        "references-call-return-blocks-parent",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn identity<'a>(value: &'a mut i64) -> &'a mut i64 { value } fn main() -> i64 { let value = 0; const parent: &mut i64 = &mut value; const child = identity(parent); *parent = 1; *child }",
        "references-call-return-parent-write",
        "cannot access `value` while it is mutably borrowed",
    );
}

#[test]
fn borrow_overlap_distinguishes_parameter_roots_and_known_places() {
    let result = compile_and_run(
        r#"
        struct Pair { left: i64, right: i64 }
        fn take(first: &mut i64, second: &mut i64) -> unit {
            *first = 1;
            *second = 2;
        }
        fn nested(pair: &mut Pair) -> i64 {
            if true {
                const left: &mut i64 = &mut (*pair).left;
                const right: &mut i64 = &mut (*pair).right;
                take(left, right);
                0
            } else { 0 };
            if (*pair).left != 1 { return 1; }
            if (*pair).right != 2 { return 2; }
            0
        }
        fn main() -> i64 {
            let pair = Pair { left: 0, right: 0 };
            if true {
                const reference: &mut Pair = &mut pair;
                nested(reference)
            } else { 0 }
        }
        "#,
        "references-parameter-disjoint-fields",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn take(first: &mut i64, second: &mut i64) -> unit {
            *first = 1;
            *second = 2;
        }
        fn nested(parameter: &mut i64) -> i64 {
            let local = 0;
            if true {
                const reference: &mut i64 = &mut local;
                take(parameter, reference);
                0
            } else { 0 };
            local - 2
        }
        fn main() -> i64 {
            let value = 0;
            let result = if true {
                const reference: &mut i64 = &mut value;
                nested(reference)
            } else { 0 };
            if result != 0 { return 1; }
            value - 1
        }
        "#,
        "references-parameter-and-local-disjoint",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn outer(value: &mut i64) -> i64 {
            let identity: fn(&mut i64) -> i64 = fn(param: &mut i64) -> i64 { *param };
            identity(value)
        }
        fn main() -> i64 {
            let value = 42;
            if true {
                const reference: &mut i64 = &mut value;
                outer(reference) - 42
            } else { 0 }
        }
        "#,
        "references-parameter-callable-identity",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn pick(condition: bool, parent: &mut i64) -> i64 {
            const selected = if condition {
                const child: &mut i64 = &mut *parent;
                child
            } else {
                const child: &mut i64 = &mut *parent;
                child
            };
            *selected = 42;
            *selected - 42
        }
        fn main() -> i64 {
            let value = 0;
            if true {
                const reference: &mut i64 = &mut value;
                pick(true, reference)
            } else { 0 }
        }
        "#,
        "references-alternative-origins-share-one-binding-loan",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn read(value: &i64) -> i64 { *value }
        fn main() -> i64 {
            let value = 42;
            const parent: &mut i64 = &mut value;
            const child: &i64 = &*parent;
            read(child) - 42
        }
        "#,
        "references-by-value-child-reference",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        struct Pair { left: i64, right: i64 }
        fn take(first: &mut i64, second: &mut i64) -> unit { *first = 1; *second = 2; }
        fn nested(pair: &mut Pair) -> i64 {
            if true {
                const left: &mut i64 = &mut (*pair).left;
                const other: &mut i64 = &mut (*pair).left;
                take(left, other);
                0
            } else { 0 }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-parameter-duplicate-field",
        "`reference parameter` is already mutably borrowed",
    );
    assert_compile_error(
        r#"
        fn set(value: &mut i64) -> unit { *value = 1; }
        fn main() -> i64 {
            let value = 0;
            const parent: &mut i64 = &mut value;
            const shared: &i64 = &*parent;
            set(parent);
            *shared
        }
        "#,
        "references-by-value-mutable-argument-blocks-shared",
        "cannot modify `value` while it is borrowed",
    );
}

#[test]
fn reborrow_index_selectors_require_i64_and_dynamic_indices_stay_usable() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let values = [10, 20];
            const reference: &[i64; 2] = &values;
            let index = 1;
            const child: &i64 = &(*reference)[index];
            *child - 20
        }
        "#,
        "references-dynamic-reborrow-index",
    );
    assert_eq!(result.status.code(), Some(0));

    for (source, name) in [
        (
            "fn main() -> i64 { let values = [10, 20]; const reference: &[i64; 2] = &values; (*reference)[true] }",
            "references-direct-reborrow-index-type",
        ),
        (
            "fn main() -> i64 { let values = [[10, 20], [30, 40]]; const reference: &[[i64; 2]; 2] = &values; (*reference)[0][true] }",
            "references-nested-reborrow-index-type",
        ),
        (
            "fn main() -> i64 { let values = [10, 20]; const reference: &mut [i64; 2] = &mut values; const selected: &mut i64 = &mut (*reference)[true]; 0 }",
            "references-borrowed-reborrow-index-type",
        ),
    ] {
        assert_compile_error(source, name, "array index has type bool, expected i64");
    }
}

#[test]
fn scalar_block_results_can_dereference_local_references() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let result = if true {
                let local = 42;
                const reference: &i64 = &local;
                *reference
            } else {
                0
            };
            result - 42
        }
        "#,
        "references-branch-local-scalar-deref",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        enum Number { One(i64) }
        fn main() -> i64 {
            let result = match Number::One(42) {
                Number::One(value) => {
                    const reference: &i64 = &value;
                    *reference
                },
            };
            result - 42
        }
        "#,
        "references-match-binding-scalar-deref",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        fn main() -> i64 {
            let other = 0;
            const selected = if true {
                let local = 42;
                const reference: &i64 = &local;
                reference
            } else {
                const reference: &i64 = &other;
                reference
            };
            *selected - 42
        }
        "#,
        "references-branch-local-reference-escape",
        "a reference to a block-local binding cannot escape its scope",
    );
}

#[test]
fn immutable_aggregate_values_can_be_borrowed() {
    let result = compile_and_run(
        r#"
        struct Point { x: i64, y: i64 }
        fn sum(point: &Point) -> i64 { (*point).x + (*point).y }
        fn main() -> i64 {
            const point = Point { x: 19, y: 23 };
            sum(&point) - 42
        }
        "#,
        "references-struct-readonly",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn shared_references_borrow_mutable_local_bindings() {
    let result = compile_and_run(
        r#"
        fn read(value: &i64) -> i64 { *value }
        fn main() -> i64 {
            let answer = 42;
            const first: &i64 = &answer;
            const second: &i64 = &answer;
            read(first) + read(second) - 84
        }
        "#,
        "shared-reference-mutable-local",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        "fn main() -> i64 { let answer = 42; if true { const reference: &i64 = &answer; *reference - 42 } else { 0 }; answer = 43; answer - 43 }",
        "shared-reference-lexical-release",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn main() -> i64 { let answer = 1; const reference: &i64 = &answer; answer = 2; *reference }",
        "shared-reference-blocks-write",
        "cannot modify `answer` while it is borrowed",
    );
    assert_compile_error(
        "fn main() -> i64 { let answer = 1; const reference: &i64 = &answer; const mutable: &mut i64 = &mut answer; *reference }",
        "shared-reference-blocks-mutable-borrow",
        "`answer` is already mutably borrowed",
    );
}

#[test]
fn shared_borrows_span_sibling_call_arguments() {
    assert_compile_error(
        r#"
        fn mutate(value: &mut i64) -> i64 { *value = 999; 1 }
        fn observe(reference: &i64, computed: i64) -> i64 { *reference + computed }
        fn main() -> i64 {
            let answer = 10;
            observe(&answer, loop {
                const mutable: &mut i64 = &mut answer;
                break mutate(mutable);
            })
        }
        "#,
        "references-sibling-argument-mutable-borrow",
        "`answer` is already mutably borrowed",
    );
    assert_compile_error(
        "fn observe(reference: &i64, other: i64) -> i64 { 0 } fn main() -> i64 { let answer = 10; observe(&answer, loop { answer = 999; break 0; }) }",
        "references-sibling-argument-write",
        "cannot modify `answer` while it is borrowed",
    );
    assert_compile_error(
        "fn main() -> i64 { let answer = 10; let forward: fn(&i64, i64) -> i64 = fn(reference: &i64, other: i64) -> i64 { *reference + other }; forward(&answer, loop { const mutable: &mut i64 = &mut answer; break 0; }) }",
        "references-sibling-argument-function-value",
        "`answer` is already mutably borrowed",
    );

    let result = compile_and_run(
        r#"
        fn read(value: &i64, other: i64) -> i64 { *value + other }

        fn main() -> i64 {
            let answer = 10;
            read(&answer, 0);
            answer = 32;
            answer - 32
        }
        "#,
        "references-sibling-argument-loan-release",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        struct Point { x: i64, y: i64 }
        fn read(value: &i64, other: i64) -> i64 { *value + other }

        fn main() -> i64 {
            let point = Point { x: 20, y: 22 };
            read(&point.x, loop {
                const mutable: &mut i64 = &mut point.y;
                break *mutable;
            }) - 42
        }
        "#,
        "references-sibling-argument-disjoint-fields",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn references_borrow_struct_fields_and_track_projection_overlap() {
    let result = compile_and_run(
        r#"
        struct Point { x: i64, y: i64 }

        fn main() -> i64 {
            let point = Point { x: 19, y: 20 };
            const first: &i64 = &point.x;
            const second: &i64 = &point.x;
            const other: &mut i64 = &mut point.y;
            *other = 23;
            *first + *second + *other - 61
        }
        "#,
        "shared-reference-struct-field-projections",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        struct Point { x: i64, y: i64 }

        fn set_both(first: &mut i64, second: &mut i64) -> unit {
            *first = 20;
            *second = 22;
        }

        fn main() -> i64 {
            let point = Point { x: 20, y: 21 };
            const field: &mut i64 = &mut point.x;
            const other: &mut i64 = &mut point.y;
            set_both(field, other);
            *field + *other - 42
        }
        "#,
        "mutable-reference-struct-field-projections",
    );
    assert_eq!(result.status.code(), Some(0));

    for (source, name, diagnostic) in [
        (
            "struct Point { x: i64, y: i64 } fn main() -> i64 { let point = Point { x: 1, y: 2 }; const field: &i64 = &point.x; point.x = 3; *field }",
            "shared-reference-struct-field-blocks-write",
            "cannot modify `point` while it is borrowed",
        ),
        (
            "struct Point { x: i64, y: i64 } fn main() -> i64 { let point = Point { x: 1, y: 2 }; const field: &i64 = &point.x; point = Point { x: 3, y: 4 }; *field }",
            "shared-reference-struct-field-blocks-whole-write",
            "cannot modify `point` while it is borrowed",
        ),
        (
            "struct Point { x: i64, y: i64 } fn main() -> i64 { let point = Point { x: 1, y: 2 }; const field: &mut i64 = &mut point.x; const other: &mut i64 = &mut point.x; *field }",
            "mutable-reference-same-struct-field-overlap",
            "`point` is already mutably borrowed",
        ),
        (
            "struct Point { x: i64, y: i64 } fn main() -> i64 { let point = Point { x: 1, y: 2 }; const field: &mut i64 = &mut point.x; point.x; *field }",
            "mutable-reference-struct-field-blocks-read",
            "cannot access `point` while it is mutably borrowed",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn references_borrow_fixed_array_elements_and_track_index_overlap() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let values = [10, 20];
            const first: &i64 = &values[0];
            values[1] = 21;
            *first + values[1] - 31
        }
        "#,
        "shared-reference-array-element-projections",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn set_both(first: &mut i64, second: &mut i64) -> unit {
            *first = 11;
            *second = 21;
        }

        fn main() -> i64 {
            let values = [10, 20];
            const first: &mut i64 = &mut values[0];
            const second: &mut i64 = &mut values[1];
            set_both(first, second);
            *first + *second - 32
        }
        "#,
        "mutable-reference-array-element-projections",
    );
    assert_eq!(result.status.code(), Some(0));

    for (source, name, diagnostic) in [
        (
            "fn main() -> i64 { let values = [1, 2]; const first: &i64 = &values[0]; values[0] = 3; *first }",
            "shared-reference-array-element-blocks-write",
            "cannot modify `values` while it is borrowed",
        ),
        (
            "fn main() -> i64 { let values = [1, 2]; const first: &i64 = &values[0]; values = [3, 4]; *first }",
            "shared-reference-array-element-blocks-whole-write",
            "cannot modify `values` while it is borrowed",
        ),
        (
            "fn main() -> i64 { let values = [1, 2]; let index = 0; const first: &mut i64 = &mut values[index]; const other: &mut i64 = &mut values[1]; *first }",
            "mutable-reference-unknown-array-index-overlap",
            "`values` is already mutably borrowed",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn references_reject_unsafe_or_unsupported_uses() {
    for (source, name, diagnostic) in [
        (
            "fn main() -> i64 { let value = 1; const reference: &i64 = &value; value = 2; *reference }",
            "references-shared-loan-write",
            "cannot modify `value` while it is borrowed",
        ),
        (
            "fn main() -> i64 { const value = 1; let reference = &(value + 1); 0 }",
            "references-rvalue",
            "borrowing currently requires a named local binding",
        ),
        (
            "fn main() -> i64 { const value = 1; const reference: &i64 = &value; *reference = 2; 0 }",
            "references-write-through",
            "assignment target must start with a variable",
        ),
        (
            "fn escape() -> &i64 { const value = 1; &value } fn main() -> i64 { 0 }",
            "references-return",
            "functions returning references must specify a named return lifetime",
        ),
        (
            "const REFERENCE: &i64 = 1; fn main() -> i64 { 0 }",
            "references-global-storage",
            "initializer for global `REFERENCE` has type i64, expected &i64",
        ),
        (
            "fn main() -> i64 { const value = 1; if true { &value } else { &value }; 0 }",
            "references-if-escape",
            "references cannot escape through `if` expressions",
        ),
        (
            "fn main() -> i64 { const value = 1; match true { true => { &value }, false => { &value } }; 0 }",
            "references-match-escape",
            "references cannot escape through `match` expressions",
        ),
        (
            "fn main() -> i64 { const values: Vec<i64> = vec_new(); let reference = &values; 0 }",
            "references-vector-alias",
            "references to values containing vectors are not supported",
        ),
        (
            "struct Buffer { values: Vec<i64> } fn main() -> i64 { let buffer = Buffer { values: vec_new() }; let reference = &buffer.values; 0 }",
            "references-vector-field-alias",
            "references to values containing vectors are not supported",
        ),
        (
            "fn reassign(reference: &i64, other: &i64) -> i64 { reference = other; 0 } fn main() -> i64 { const value = 1; reassign(&value, &value) }",
            "references-parameter-reassignment",
            "cannot assign to immutable binding `reference`",
        ),
        (
            "fn main() -> i64 { const value = 1; const reference: &unit = &value; 0 }",
            "references-unit-target",
            "references cannot target `unit`",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn reference_returning_function_values_and_lambdas_are_supported() {
    let result = compile_and_run(
        r#"
        struct Point { x: i64, y: i64 }
        struct Holder { reference: &i64 }

        fn identity<'a>(value: &'a i64) -> &'a i64 { value }
        fn make<'a>(value: &'a i64) -> Holder { Holder { reference: value } }
        fn apply<'a>(function: fn(&'a i64) -> &'a i64, value: &'a i64) -> &'a i64 {
            function(value)
        }
        fn apply_generic<'a, T>(function: fn(&'a T) -> &'a T, value: &'a T) -> &'a T {
            function(value)
        }
        fn make_identity() -> fn(&i64) -> &i64 {
            fn(value: &i64) -> &i64 { value }
        }

        fn main() -> i64 {
            let first = 40;
            let second = 2;
            let point = Point { x: 40, y: 2 };
            let lambda: fn(&i64) -> &i64 = fn(value: &i64) -> &i64 { value };
            let named: fn(&i64) -> &i64 = identity;
            let inferred = identity;
            let returned = make_identity();
            let make_holder: fn(&i64) -> Holder = make;
            let field = fn(value: &Point) -> &i64 { &(*value).x };

            const lambda_ref = lambda(&first);
            const named_ref = named(&second);
            const inferred_ref = inferred(&second);
            const applied = apply(lambda, &first);
            const generic_applied = apply_generic(named, &first);
            const holder = make_holder(&second);

            if *lambda_ref != 40 { return 1; }
            if *named_ref != 2 { return 2; }
            if *inferred_ref != 2 { return 3; }
            if *applied != 40 { return 4; }
            if *generic_applied != 40 { return 5; }
            if *returned(&second) != 2 { return 6; }
            if *field(&point) != 40 { return 7; }
            if *holder.reference != 2 { return 8; }
            0
        }
        "#,
        "references-function-values-shared-return",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn identity<'a>(value: &'a mut i64) -> &'a mut i64 { value }

        fn main() -> i64 {
            let first = 0;
            let second = 0;
            if true {
                const original: &mut i64 = &mut first;
                let lambda: fn(&mut i64) -> &mut i64 =
                    fn(target: &mut i64) -> &mut i64 { target };
                const returned = lambda(original);
                *returned = 40;
                0
            } else {
                0
            };
            if true {
                const original: &mut i64 = &mut second;
                let function: fn(&mut i64) -> &mut i64 = identity;
                const returned = function(original);
                *returned = 2;
                0
            } else {
                0
            };
            first + second - 42
        }
        "#,
        "references-function-values-mutable-return",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn lambda_aggregate_static_returns_use_expected_function_types() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 42;
            let function: fn(&i64) -> Vec<&i64> = fn(input: &i64) -> Vec<&'static i64> {
                let values: Vec<&'static i64> = vec_new();
                vec_push(values, input);
                values
            };
            let values = function(&value);
            *values[0] - 42
        }
        "#,
        "references-lambda-aggregate-static-return",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn reference_returning_function_values_propagate_loans() {
    assert_compile_error(
        "fn main() -> i64 { let answer = 42; let identity: fn(&i64) -> &i64 = fn(value: &i64) -> &i64 { value }; const reference = identity(&answer); answer = 43; *reference }",
        "references-function-values-lambda-loan",
        "cannot modify `answer` while it is borrowed",
    );
    assert_compile_error(
        "fn identity<'a>(value: &'a i64) -> &'a i64 { value } fn main() -> i64 { let answer = 42; let function: fn(&i64) -> &i64 = identity; const reference = function(&answer); answer = 43; *reference }",
        "references-function-values-named-loan",
        "cannot modify `answer` while it is borrowed",
    );
    assert_compile_error(
        "fn main() -> i64 { let first = 1; let second = 2; let select: fn(&i64, &i64) -> &i64 = fn(left: &i64, right: &i64) -> &i64 { left }; const reference = select(&first, &second); second = 3; *reference }",
        "references-function-values-conservative-origins",
        "cannot modify `second` while it is borrowed",
    );
}

#[test]
fn invalid_reference_returning_function_values_are_rejected() {
    for (source, name, diagnostic) in [
        (
            "fn main() -> i64 { let f: fn(i64) -> &i64 = fn(value: i64) -> &i64 { 0 }; 0 }",
            "references-function-type-missing-source",
            "a function type returning a shared reference requires a shared-reference parameter",
        ),
        (
            "fn main() -> i64 { let f: fn(&mut i64) -> &i64 = fn(value: &mut i64) -> &i64 { value }; 0 }",
            "references-function-type-wrong-kind",
            "a function type returning a shared reference requires a shared-reference parameter",
        ),
        (
            "fn apply<'a, 'b>(f: fn(&'a i64) -> &'b i64) -> i64 { 0 } fn main() -> i64 { 0 }",
            "references-function-type-wrong-lifetime",
            "return lifetime `'b` must appear on a shared-reference parameter of a function type",
        ),
        (
            "fn apply(f: fn() -> &'static i64) -> i64 { 0 } fn main() -> i64 { 0 }",
            "references-function-type-static-return",
            "function types cannot return references with the `'static` lifetime",
        ),
        (
            "fn main() -> i64 { let leak = fn(ignored: i64) -> &i64 { 0 }; 0 }",
            "references-lambda-missing-source",
            "a lambda returning a shared reference requires a shared-reference parameter",
        ),
        (
            "fn main() -> i64 { let leak = fn(value: &i64) -> &mut i64 { value }; 0 }",
            "references-lambda-wrong-kind",
            "a lambda returning a mutable reference requires a mutable-reference parameter",
        ),
        (
            "fn main() -> i64 { let f: fn(&i64) -> &i64 = fn(value: &i64) -> &'static i64 { value }; 0 }",
            "references-lambda-static-return-with-expected-type",
            "lambdas cannot return references with the `'static` lifetime",
        ),
        (
            "fn id<'a>(value: &'a i64) -> &'a i64 { value } fn main() -> i64 { let f: fn(i64) -> fn(&i64) -> &i64 = fn(ignored: i64) -> fn(&i64) -> &'static i64 { id }; 0 }",
            "references-lambda-nested-static-return-with-expected-type",
            "function types cannot return references with the `'static` lifetime",
        ),
        (
            "fn main() -> i64 { let value = 1; const reference = &value; let leak = fn(ignored: &i64) -> &i64 { reference }; 0 }",
            "references-lambda-captured-origin",
            "a lambda cannot return a reference that does not originate from one of its parameters",
        ),
        (
            "fn main() -> i64 { let leak = fn(ignored: &i64) -> &i64 { let local = 1; &local }; 0 }",
            "references-lambda-local-origin",
            "a lambda cannot return a reference that does not originate from one of its parameters",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }

    assert_compile_error(
        "extern \"C\" fn borrow(value: i64) -> &i64; fn main() -> i64 { 0 }",
        "references-ffi-return",
        "C extern return types support only `i64`, `f32`, `f64`, `str`, raw pointer types, and `unit`",
    );
}

#[test]
fn function_values_track_parameter_captures_through_calls_and_returns() {
    let result = compile_and_run(
        r#"
        fn make(value: &i64) -> fn() -> i64 {
            fn() -> i64 { *value }
        }
        fn forward(callback: fn() -> i64) -> fn() -> i64 { callback }
        fn ignore(value: &i64) -> fn() -> i64 { fn() -> i64 { 0 } }

        fn main() -> i64 {
            let first = 40;
            let direct = make(&first);
            if direct() != 40 { return 1; }

            let second = 2;
            let forwarded = forward(make(&second));
            if forwarded() != 2 { return 2; }

            let make_local = fn(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } };
            let third = 41;
            let local = make_local(&third);
            if local() != 41 { return 3; }

            let snapshot = 40;
            let ignored = ignore(&snapshot);
            snapshot = 42;
            if ignored() != 0 { return 4; }
            0
        }
        "#,
        "references-function-value-capture-effects",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn outer(value: &i64) -> fn() -> fn() -> i64 {
            fn() -> fn() -> i64 { fn() -> i64 { *value } }
        }
        fn main() -> i64 {
            let value = 42;
            let first = outer(&value);
            let second = first();
            second() - 42
        }
        "#,
        "references-nested-function-value-capture",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn make(value: &i64) -> fn() -> i64 {
            let outer = fn() -> fn() -> i64 { fn() -> i64 { *value } };
            outer()
        }
        fn main() -> i64 {
            let value = 42;
            let callback = make(&value);
            callback() - 42
        }
        "#,
        "references-nested-local-function-value-capture",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 40;
            let ignored = ignore(&value);
            value = 42;
            if ignored() != 0 { return 1; }
            0
        }
        fn ignore(value: &i64) -> fn() -> i64 { fn() -> i64 { 0 } }
        "#,
        "references-function-value-forward-effect",
    );
    assert_eq!(result.status.code(), Some(0));

    for (source, name, diagnostic) in [
        (
            "fn make(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } } fn main() -> i64 { let value = 42; let callback = make(&value); value = 43; callback() }",
            "references-function-value-capture-loan",
            "cannot modify `value` while it is borrowed",
        ),
        (
            "fn make(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } } fn main() -> i64 { let callback = if true { let value = 42; make(&value) } else { let value = 42; make(&value) }; callback() }",
            "references-function-value-capture-block-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn make(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } } fn forward(callback: fn() -> i64) -> fn() -> i64 { callback } fn main() -> i64 { let callback = if true { let value = 42; forward(make(&value)) } else { let value = 42; forward(make(&value)) }; callback() }",
            "references-function-value-capture-forwarded-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn main() -> i64 { let make = fn(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } }; let callback = if true { let value = 42; make(&value) } else { let value = 42; make(&value) }; callback() }",
            "references-lambda-capture-block-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            r#"
            struct Holder { callback: fn() -> i64 }
            fn wrap(value: &i64) -> Holder { Holder { callback: fn() -> i64 { *value } } }
            fn main() -> i64 {
                let holders: Vec<Holder> = vec_new();
                let index = 0;
                while index < 2 {
                    let value = index * 10;
                    vec_push(holders, wrap(&value));
                    index = index + 1;
                }
                holders[0].callback()
            }
            "#,
            "references-function-value-capture-vector-escape",
            "cannot assign a reference to a binding that does not outlive the destination",
        ),
        (
            "fn main() -> i64 { let value = 42; let callback = make(&value); value = 43; callback() } fn make(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } }",
            "references-function-value-forward-capture",
            "cannot modify `value` while it is borrowed",
        ),
        (
            "fn outer(value: &i64) -> fn() -> fn() -> i64 { fn() -> fn() -> i64 { fn() -> i64 { *value } } } fn main() -> i64 { let callback = if true { let value = 42; let first = outer(&value); first() } else { let value = 42; let first = outer(&value); first() }; callback() }",
            "references-nested-function-value-capture-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn make(value: &i64) -> fn() -> i64 { let outer = fn() -> fn() -> i64 { fn() -> i64 { *value } }; outer() } fn main() -> i64 { let value = 42; let callback = make(&value); value = 43; callback() }",
            "references-nested-local-function-value-capture-loan",
            "cannot modify `value` while it is borrowed",
        ),
        (
            "struct Holder { callback: fn() -> i64 } fn store(target: &mut Holder, source: Holder) -> unit { *target = source; } fn main() -> i64 { 0 }",
            "references-function-value-store-through-reference",
            "cannot assign a reference to a binding that does not outlive the destination",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn loop_break_values_carry_reference_and_function_provenance() {
    // A value `break` is the loop's branch result. Like an `if` branch it may
    // hand out a closure or aggregate that references an outliving binding,
    // and the binding stays loaned until the result's last use. Loans created
    // inside the loop body die with it, so a `match` over the loop rebinds the
    // scrutinee with live loans instead of inheriting the dead ones.
    let result = compile_and_run(
        r#"
        struct Pair { a: i64, b: &i64 }
        struct Holder { callback: fn() -> i64 }
        fn make(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } }

        fn main() -> i64 {
            let x = 40;
            const r: &i64 = &x;
            let callback: fn() -> i64 = loop {
                if false {
                    break fn() -> i64 { *r + 2 };
                }
                break fn() -> i64 { *r };
            };
            const pair = Pair { a: 1, b: &x };
            let copy = loop { break pair; };
            let forwarded = loop { break make(&x); };
            let copied = loop {
                let local = 2;
                const inner: &i64 = &local;
                break *inner;
            };
            let matched = match loop {
                const inner: &i64 = &x;
                const holder = Holder { callback: fn() -> i64 { *inner } };
                break holder;
            } {
                other => { other.callback() }
            };
            // 40 + (1 + 40) + 40 + 2 + 40
            callback() + copy.a + *copy.b + forwarded() + copied + matched
        }
        "#,
        "references-loop-break-provenance",
    );
    assert_eq!(result.status.code(), Some(163));

    for (source, name, diagnostic) in [
        (
            "fn main() -> i64 { let f: fn() -> i64 = loop { let x = 42; const r: &i64 = &x; break fn() -> i64 { *r }; }; f() }",
            "references-loop-break-closure-local-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "struct Pair { a: i64, b: &i64 } fn main() -> i64 { let p = loop { let x = 42; break Pair { a: 1, b: &x }; }; *p.b }",
            "references-loop-break-aggregate-local-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn main() -> i64 { let pair = loop { let x = 42; const r: &i64 = &x; break (fn() -> i64 { *r }, fn() -> i64 { 2 }); }; let (first, second) = pair; first() + second() }",
            "references-loop-break-tuple-closure-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn main() -> i64 { let items: Vec<&i64> = loop { let x = 42; const r: &i64 = &x; const one: Vec<&i64> = vec_new(); vec_push(one, r); break one; }; len(items) }",
            "references-loop-break-vector-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn main() -> i64 { let flag = true; let f: fn() -> i64 = loop { if flag { let x = 42; const r: &i64 = &x; break fn() -> i64 { *r }; } break fn() -> i64 { 0 }; }; f() }",
            "references-loop-break-nested-block-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn main() -> i64 { let f: fn() -> i64 = loop { let x = 42; const r: &i64 = &x; let g = loop { break fn() -> i64 { *r }; }; break g; }; f() }",
            "references-loop-break-nested-loop-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn make(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } } fn main() -> i64 { let callback = loop { let value = 42; break make(&value); }; callback() }",
            "references-loop-break-call-capture-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "fn make() -> fn() -> i64 { loop { let value = 42; const r: &i64 = &value; break fn() -> i64 { *r }; } } fn main() -> i64 { make()() }",
            "references-loop-break-return-capture-escape",
            "a reference to a block-local binding cannot escape its scope",
        ),
        (
            "struct Pair { a: i64, b: &i64 } fn main() -> i64 { let x = 42; let p = loop { break Pair { a: 1, b: &x }; }; *p.b }",
            "references-loop-break-fresh-borrow-escape",
            "references cannot escape through `loop` expressions",
        ),
        (
            "fn make(value: &i64) -> fn() -> i64 { loop { break fn() -> i64 { *value }; } } fn main() -> i64 { let value = 42; let callback = make(&value); value = 43; callback() }",
            "references-loop-break-capture-effect-loan",
            "cannot modify `value` while it is borrowed",
        ),
        (
            "fn main() -> i64 { let x = 42; const r: &i64 = &x; let f: fn() -> i64 = loop { break fn() -> i64 { *r }; }; x = 43; f() }",
            "references-loop-break-result-loan",
            "cannot modify `x` while it is borrowed",
        ),
        (
            "struct Holder { callback: fn() -> i64 } fn main() -> i64 { let x = 40; match loop { const r: &i64 = &x; const holder = Holder { callback: fn() -> i64 { *r } }; break holder; } { other => { x = 1; other.callback() } } }",
            "references-loop-break-scrutinee-drops-dead-loans",
            "cannot modify `x` while it is borrowed",
        ),
        (
            "struct Holder { callback: fn() -> i64 } fn main() -> i64 { let x = 40; match loop { const r: &i64 = &x; const holder = Holder { callback: fn() -> i64 { *r } }; break holder; } { other => { const m = &mut x; *m = 1; other.callback() } } }",
            "references-loop-break-scrutinee-blocks-mutable-reborrow",
            "`x` is already mutably borrowed",
        ),
        (
            "struct Holder { callback: fn() -> i64 } fn main() -> i64 { let x = 40; let flag = true; match loop { if flag { const r: &i64 = &x; const holder = Holder { callback: fn() -> i64 { *r } }; break holder; } } { other => { x = 1; other.callback() } } }",
            "references-loop-break-scrutinee-drops-nested-block-loans",
            "cannot modify `x` while it is borrowed",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}

#[test]
fn shared_references_can_be_stored_in_aggregates_and_vectors() {
    let result = compile_and_run(
        r#"
        struct Holder { reference: &i64, offset: i64 }
        enum Choice { Value(&i64), Empty }

        fn make<'a>(reference: &'a i64, offset: i64) -> Holder {
            Holder { reference: reference, offset: offset }
        }

        fn read(holder: Holder) -> i64 { *holder.reference + holder.offset }

        fn main() -> i64 {
            let first = 40;
            let second = 2;
            let holder = make(&first, second);
            let Holder { reference, offset } = holder;
            let pair = (reference, offset);
            let (pair_reference, pair_offset) = pair;
            let values = [&first, &second];
            let choice = Choice::Value(&second);
            let vector: Vec<&i64> = vec_new();
            vec_push(vector, &first);
            vec_push(vector, &second);
            const captured = &first;
            let closure = fn() -> i64 { *captured };
            let selected = match choice {
                Choice::Value(value) => { *value },
                Choice::Empty => { 1 },
            };
            if read(make(&first, second)) != 42 { return 1; }
            if *pair_reference + pair_offset != 42 { return 2; }
            if *values[0] + *values[1] != 42 { return 3; }
            if *vector[0] + *vector[1] != 42 { return 4; }
            if selected != 2 { return 5; }
            if closure() != 40 { return 6; }
            0
        }
        "#,
        "references-shared-aggregate-storage",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn vector_push_origins_cover_aggregate_and_outer_aliases() {
    let result = compile_and_run(
        r#"
        struct Holder { refs: Vec<&i64> }

        fn main() -> i64 {
            let value = 1;
            let vector: Vec<&i64> = vec_new();
            let holder = Holder { refs: vector };
            vec_push(vector, &value);
            if *holder.refs[0] != 1 { return 1; }
            0
        }
        "#,
        "references-vector-push-aggregate-alias",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        struct Holder { refs: Vec<&i64> }

        fn main() -> i64 {
            let value = 1;
            let vector: Vec<&i64> = vec_new();
            let holder = Holder { refs: vector };
            vec_push(vector, &value);
            value = 2;
            *holder.refs[0]
        }
        "#,
        "references-vector-push-aggregate-loan",
        "cannot modify `value` while it is borrowed",
    );

    assert_compile_error(
        r#"
        fn main() -> i64 {
            let vector: Vec<&i64> = vec_new();
            if true {
                let local = 1;
                let alias = vector;
                vec_push(alias, &local);
            }
            0
        }
        "#,
        "references-vector-push-outer-alias",
        "does not outlive the destination",
    );
}

#[test]
fn function_containing_aggregates_keep_capture_origins() {
    assert_compile_error(
        r#"
        struct Holder { callback: fn() -> i64 }
        enum Maybe { Some(Holder), None }

        fn main() -> i64 {
            let value = 1;
            const reference = &value;
            let maybe = Maybe::Some(Holder {
                callback: fn() -> i64 { *reference },
            });
            let selected = match maybe {
                Maybe::Some(holder) => { holder },
                Maybe::None => { Holder { callback: fn() -> i64 { 0 } } },
            };
            value = 2;
            (selected.callback)()
        }
        "#,
        "references-function-containing-match-binding",
        "cannot modify `value` while it is borrowed",
    );
}

#[test]
fn shared_reference_aggregates_keep_borrows_live_and_reject_local_escapes() {
    assert_compile_error(
        "struct Holder { reference: &i64 } fn main() -> i64 { let value = 1; let holder = Holder { reference: &value }; value = 2; *holder.reference }",
        "references-aggregate-loan-conflict",
        "cannot modify `value` while it is borrowed",
    );
    assert_compile_error(
        "struct Holder { reference: &i64 } fn make() -> Holder { let value = 1; Holder { reference: &value } } fn main() -> i64 { 0 }",
        "references-aggregate-local-return",
        "cannot return a value containing a reference to a local binding",
    );
    assert_compile_error(
        "fn leak() -> fn() -> i64 { let value = 1; const reference = &value; fn() -> i64 { *reference } } fn main() -> i64 { 0 }",
        "references-closure-aggregate-escape",
        "closures that capture references cannot escape their source scope",
    );
}

#[test]
fn loop_assignments_keep_the_zero_iteration_origin() {
    assert_compile_error(
        r#"
        struct Holder { reference: &i64 }
        fn main() -> i64 {
            let first = 1;
            let second = 2;
            let holder = Holder { reference: &first };
            while false {
                holder = Holder { reference: &second };
            }
            first = 3;
            *holder.reference
        }
        "#,
        "references-loop-assignment-zero-iterations",
        "cannot modify `first` while it is borrowed",
    );
}

#[test]
fn weak_upgrades_keep_target_and_fallback_origins() {
    if std::env::var("VACAC_TEST_GC").as_deref() != Ok("off") {
        let result = compile_and_run(
            r#"
        fn main() -> i64 {
            let value = 42;
            let vector: Vec<&i64> = vec_new();
            vec_push(vector, &value);
            let weak = weak_new(vector);
            let fallback: Vec<&i64> = vec_new();
            let recovered = weak_get(weak, fallback);
            *recovered[0] - 42
        }
        "#,
            "references-weak-upgrade-target",
        );
        assert_eq!(result.status.code(), Some(0));
    }

    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 1;
            let vector: Vec<&i64> = vec_new();
            vec_push(vector, &value);
            let weak = weak_new(vector);
            let fallback: Vec<&i64> = vec_new();
            let recovered = weak_get(weak, fallback);
            value = 2;
            *recovered[0]
        }
        "#,
        "references-weak-upgrade-target-origin",
        "cannot modify `value` while it is borrowed",
    );

    assert_compile_error(
        r#"
        fn main() -> i64 {
            let target: Vec<&i64> = vec_new();
            let weak = weak_new(target);
            let fallback_value = 2;
            let fallback: Vec<&i64> = vec_new();
            vec_push(fallback, &fallback_value);
            let recovered = weak_get(weak, fallback);
            fallback_value = 3;
            *recovered[0]
        }
        "#,
        "references-weak-upgrade-fallback-origin",
        "cannot modify `fallback_value` while it is borrowed",
    );
}

#[test]
fn branch_assignments_merge_every_reachable_origin() {
    assert_compile_error(
        r#"
        struct Holder { reference: &i64 }
        fn main() -> i64 {
            let first = 1;
            let second = 2;
            let holder = Holder { reference: &first };
            if true {
                holder = Holder { reference: &second };
            } else {
                holder = Holder { reference: &first };
            }
            second = 3;
            *holder.reference
        }
        "#,
        "references-branch-assignment-merge",
        "cannot modify `second` while it is borrowed",
    );
}

#[test]
fn dereferenced_assignments_use_the_destination_aggregate_scope() {
    let result = compile_and_run(
        r#"
        struct Inner { reference: &i64 }
        struct Outer { inner: Inner }
        const BASE: i64 = 1;
        fn main() -> i64 {
            let holder = Outer { inner: Inner { reference: &BASE } };
            let outer = 3;
            if true {
                const reference = &mut holder;
                (*reference).inner = Inner { reference: &outer };
            }
            *holder.inner.reference - 3
        }
        "#,
        "references-dereference-assignment-destination",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        struct Inner { reference: &i64 }
        struct Outer { inner: Inner }
        const BASE: i64 = 1;
        fn main() -> i64 {
            let holder = Outer { inner: Inner { reference: &BASE } };
            if true {
                const reference = &mut holder;
                let local = 2;
                (*reference).inner = Inner { reference: &local };
            }
            *holder.inner.reference
        }
        "#,
        "references-dereference-assignment-local",
        "does not outlive the destination",
    );
}

#[test]
fn global_assignments_reject_non_static_reference_origins() {
    let result = compile_and_run(
        r#"
        struct Inner { reference: &i64 }
        struct Outer { inner: Inner }
        const FIRST: i64 = 1;
        const SECOND: i64 = 2;
        let global: Outer = Outer { inner: Inner { reference: &FIRST } };
        fn main() -> i64 {
            global = Outer { inner: Inner { reference: &SECOND } };
            if *global.inner.reference != 2 { return 1; }
            global.inner = Inner { reference: &FIRST };
            *global.inner.reference - 1
        }
        "#,
        "references-global-static-assignment",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        struct Holder { reference: &i64 }
        const BASE: i64 = 1;
        let global: Holder = Holder { reference: &BASE };
        fn main() -> i64 {
            let local = 2;
            global = Holder { reference: &local };
            *global.reference
        }
        "#,
        "references-global-local-whole-assignment",
        "global assignments require references to static storage",
    );

    assert_compile_error(
        r#"
        struct Inner { reference: &i64 }
        struct Outer { inner: Inner }
        const BASE: i64 = 1;
        let global: Outer = Outer { inner: Inner { reference: &BASE } };
        fn main() -> i64 {
            let local = 2;
            global.inner = Inner { reference: &local };
            *global.inner.reference
        }
        "#,
        "references-global-local-projected-assignment",
        "global assignments require references to static storage",
    );
}

#[test]
fn static_globals_can_store_references_to_other_globals() {
    let result = compile_and_run(
        r#"
        const BASE: i64 = 42;
        const REFERENCE: &'static i64 = &BASE;
        struct Holder { reference: &'static i64 }
        const HOLDER: Holder = Holder { reference: &BASE };
        fn main() -> i64 {
            if *REFERENCE != 42 { return 1; }
            if *HOLDER.reference != 42 { return 2; }
            0
        }
        "#,
        "references-static-global-storage",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn caller_owned_aggregate_rejects_references_to_by_value_parameters() {
    assert_compile_error(
        r#"
        struct Inner { reference: &i64 }
        struct Holder { inner: Inner }
        fn store(destination: &mut Holder, value: i64) -> unit {
            (*destination).inner = Inner { reference: &value };
        }
        fn main() -> i64 { 0 }
        "#,
        "references-dereferenced-store-parameter-slot",
        "does not outlive the destination",
    );
}

#[test]
fn caller_owned_aggregate_rejects_reference_parameters_and_reborrows() {
    assert_compile_error(
        r#"
        struct Inner { reference: &i64 }
        struct Holder { inner: Inner }
        fn store(destination: &mut Holder, source: &i64) -> unit {
            (*destination).inner = Inner { reference: source };
        }
        fn main() -> i64 { 0 }
        "#,
        "references-dereferenced-store-reference-parameter",
        "does not outlive the destination",
    );
    assert_compile_error(
        r#"
        struct Inner { reference: &i64 }
        struct Holder { inner: Inner }
        fn store(destination: &mut Holder, source: &i64) -> unit {
            (*destination).inner = Inner { reference: &*source };
        }
        fn main() -> i64 { 0 }
        "#,
        "references-dereferenced-store-reference-reborrow",
        "does not outlive the destination",
    );
}

#[test]
fn projected_callbacks_keep_only_their_own_capture_origins() {
    for (name, expression) in [
        ("local", "holder.capturing"),
        (
            "temporary",
            "Holder { capturing: holder.capturing, free: holder.free }.capturing",
        ),
        ("borrowed", "(*borrowed).capturing"),
    ] {
        assert_compile_error(
            &format!(
                r#"
            struct Holder {{ capturing: fn() -> i64, free: fn() -> i64 }}
            fn leak() -> fn() -> i64 {{
                let value = 42;
                const reference = &value;
                let holder = Holder {{
                    capturing: fn() -> i64 {{ *reference }},
                    free: fn() -> i64 {{ 0 }},
                }};
                const borrowed = &holder;
                {expression}
            }}
            fn main() -> i64 {{ 0 }}
            "#
            ),
            &format!("references-projected-callback-{name}"),
            "closures that capture references cannot escape their source scope",
        );
    }

    let result = compile_and_run(
        r#"
        struct Holder { capturing: fn() -> i64, free: fn() -> i64 }
        fn select() -> fn() -> i64 {
            let value = 42;
            const reference = &value;
            let holder = Holder {
                capturing: fn() -> i64 { *reference },
                free: fn() -> i64 { 0 },
            };
            holder.free
        }
        fn main() -> i64 { let callback = select(); callback() }
        "#,
        "references-project-capture-free-callback",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn vector_push_distinguishes_separate_allocations_from_copies() {
    let test = |initializer| {
        format!(
            r#"
        fn main() -> i64 {{
            let outer: Vec<&i64> = vec_new();
            if true {{
                let value = 42;
                let inner: Vec<&i64> = {initializer};
                vec_push(inner, &value);
                if *inner[0] != 42 {{ return 1; }}
            }}
            len(outer)
        }}
        "#
        )
    };
    let result = compile_and_run(&test("vec_new()"), "references-distinct-vector-handles");
    assert_eq!(result.status.code(), Some(0));
    assert_compile_error(
        &test("outer"),
        "references-copied-vector-handle",
        "does not outlive the destination",
    );
}

#[test]
fn match_bindings_do_not_inherit_sibling_capture_origins() {
    let result = compile_and_run(
        r#"
        fn select() -> fn() -> i64 {
            let value = 42;
            const reference = &value;
            let pair = (fn() -> i64 { *reference }, fn() -> i64 { 0 });
            match pair { (_, callback) => { callback } }
        }
        fn main() -> i64 { let callback = select(); callback() }
        "#,
        "references-match-independent-callback",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        fn select() -> fn() -> i64 {
            let value = 42;
            const reference = &value;
            let pair = (fn() -> i64 { *reference }, fn() -> i64 { 0 });
            match pair { (callback, _) => { callback } }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-match-bound-callback-capture",
        "closures that capture references cannot escape their source scope",
    );
}

#[test]
fn break_origins_reach_the_loop_exit_but_not_the_branch_continuation() {
    let source = |after_loop| {
        format!(
            r#"
        struct Holder {{ reference: &i64 }}
        const BASE: i64 = 0;
        fn select(flag: bool) -> Holder {{
            let value = 42;
            let holder = Holder {{ reference: &BASE }};
            while true {{
                if flag {{
                    holder = Holder {{ reference: &value }};
                    break;
                }}
                return holder;
            }}
            {after_loop}
        }}
        fn two_exits(flag: bool) -> i64 {{
            loop {{
                if flag {{ break 1; }} else {{ break 2; }}
                break false;
            }}
        }}
        fn main() -> i64 {{ let result = select(true); two_exits(true) - 1 }}
        "#
        )
    };
    let result = compile_and_run(
        &source("Holder { reference: &BASE }"),
        "references-break-edge-continuation",
    );
    assert_eq!(result.status.code(), Some(0));
    assert_compile_error(
        &source("holder"),
        "references-break-edge-exit",
        "cannot return a value containing a reference to a local binding",
    );
}

#[test]
fn for_array_bindings_preserve_element_origins() {
    assert_compile_error(
        r#"
        fn leak() -> fn() -> i64 {
            let value = 42;
            const reference: &i64 = &value;
            let callbacks: [fn() -> i64; 1] = [fn() -> i64 { *reference }];
            for callback in callbacks { return callback; }
            fn() -> i64 { 0 }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-for-array-callback-origin",
        "closures that capture references cannot escape their source scope",
    );
    assert_compile_error(
        r#"
        fn leak() -> fn() -> i64 {
            let value = 42;
            const reference: &i64 = &value;
            let callbacks: Vec<fn() -> i64> = vec_new();
            vec_push(callbacks, fn() -> i64 { *reference });
            for callback in callbacks { return callback; }
            fn() -> i64 { 0 }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-for-vector-callback-origin",
        "closures that capture references cannot escape their source scope",
    );
    assert_compile_error(
        r#"
        struct Holder { reference: &i64 }
        fn leak() -> Holder {
            let value = 42;
            let holders = [Holder { reference: &value }];
            for holder in holders { return holder; }
            Holder { reference: &value }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-for-array-aggregate-origin",
        "cannot return a value containing a reference to a local binding",
    );
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 1;
            for reference in [&value] {
                value = 2;
                if *reference == 2 { return 1; }
            }
            0
        }
        "#,
        "references-for-array-element-loan",
        "cannot modify `value` while it is borrowed",
    );

    let result = compile_and_run(
        r#"
        fn first<'a>(reference: &'a i64) -> &'a i64 {
            let items: [&'a i64; 1] = [reference];
            for item in items { return item; }
            reference
        }
        fn main() -> i64 {
            const VALUE: i64 = 42;
            *first(&VALUE) - 42
        }
        "#,
        "references-for-array-parameter-origin",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn for_array_bindings_keep_flat_origins_and_release_loop_scope_state() {
    assert_compile_error(
        r#"
        struct Holder { callback: fn() -> i64 }
        fn wrap(holder: Holder) -> [fn() -> i64; 1] { [holder.callback] }
        fn leak() -> fn() -> i64 {
            let value = 42;
            const reference: &i64 = &value;
            let holder = Holder { callback: fn() -> i64 { *reference } };
            let callbacks = wrap(holder);
            for callback in callbacks { return callback; }
            fn() -> i64 { 0 }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-for-array-flat-call-origin",
        "closures that capture references cannot escape their source scope",
    );

    let result = compile_and_run(
        r#"
        fn choose(index: i64) -> fn() -> i64 {
            let value = 42;
            const reference: &i64 = &value;
            let callbacks: [fn() -> i64; 1] = [fn() -> i64 { *reference }];
            for callback in callbacks {
                if callback() != 42 { return fn() -> i64 { 1 }; }
            }
            let free: [fn() -> i64; 1] = [fn() -> i64 { 42 }];
            if true {
                let callback = free[index];
                callback
            } else {
                fn() -> i64 { 42 }
            }
        }
        fn main() -> i64 { let callback = choose(0); callback() - 42 }
        "#,
        "references-for-array-loop-scope-origin-cleanup",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 1;
            const reference: &i64 = &value;
            let callbacks: [fn() -> i64; 1] = [fn() -> i64 { *reference }];
            for callback in callbacks {
                if callback() != 1 { return 1; }
            }
            if true {
                let callback = 5;
                value = 2;
                if callback != 5 { return 2; }
            }
            value - 2
        }
        "#,
        "references-for-array-loop-carrier-cleanup",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn for_array_bindings_treat_missing_element_capture_effects_conservatively() {
    assert_compile_error(
        r#"
        fn outer(value: &i64) -> fn() -> fn() -> i64 {
            fn() -> fn() -> i64 { fn() -> i64 { *value } }
        }
        fn idle() -> fn() -> i64 {
            fn() -> i64 { 0 }
        }
        fn choose(index: i64) -> fn() -> i64 {
            let local = 42;
            let first = outer(&local);
            let pool: [fn() -> fn() -> i64; 1] = [first];
            let dynamic = pool[index];
            let callbacks: [fn() -> fn() -> i64; 2] = [dynamic, idle];
            for callback in callbacks {
                let result = callback();
                return result;
            }
            idle()
        }
        fn main() -> i64 { 0 }
        "#,
        "references-for-array-missing-capture-effect",
        "closures that capture references cannot escape their source scope",
    );
}

#[test]
fn empty_variants_can_join_and_return_without_bypassing_payload_checks() {
    let result = compile_and_run(
        r#"
        enum Maybe { Some(&i64), None, Number(i64) }
        fn empty() -> Maybe { Maybe::None }
        fn choose(value: &i64, flag: bool) -> Maybe {
            if flag { Maybe::Some(value) } else { Maybe::Number(2) }
        }
        fn main() -> i64 {
            let value = 1;
            match (empty(), choose(&value, false)) {
                (Maybe::None, Maybe::Number(2)) => { 0 },
                _ => { 1 },
            }
        }
        "#,
        "references-return-empty-variants",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        enum Maybe { Some(&i64), None }
        fn leak(flag: bool) -> Maybe {
            let value = 42;
            const reference = &value;
            if flag { Maybe::Some(reference) } else { Maybe::None }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-variant-join-with-local-payload",
        "cannot return a value containing a reference to a local binding",
    );
}

#[test]
fn local_functions_named_like_weak_builtins_do_not_forward_origins() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 42;
            const reference = &value;
            let weak_new = fn(reference: &i64) -> fn() -> i64 { fn() -> i64 { 0 } };
            let weak_get = fn(reference: &i64, fallback: &i64) -> fn() -> i64 {
                fn() -> i64 { 0 }
            };
            let first = weak_new(reference);
            let second = weak_get(reference, reference);
            value = 1;
            first() + second()
        }
        "#,
        "references-shadowed-weak-builtins",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn captured_assignments_preserve_outer_reference_origins() {
    assert_compile_error(
        r#"
        struct Holder { reference: &i64 }
        fn leak() -> Holder {
            let value = 42;
            let holder = Holder { reference: &value };
            let write: fn(&i64) -> i64 = fn(source: &i64) -> i64 {
                holder = Holder { reference: source };
                0
            };
            holder
        }
        fn main() -> i64 { 0 }
        "#,
        "references-captured-aggregate-assignment-origin",
        "cannot return a value containing a reference to a local binding",
    );
    assert_compile_error(
        r#"
        fn leak() -> fn() -> i64 {
            let value = 42;
            const reference = &value;
            let callback: fn() -> i64 = fn() -> i64 { *reference };
            fn() -> i64 {
                callback = fn() -> i64 { 0 };
                callback()
            }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-captured-function-assignment-origin",
        "closures that capture references cannot escape their source scope",
    );
}

#[test]
fn vector_places_through_parameters_reject_reference_stores() {
    assert_compile_error(
        r#"
        struct Holder { reference: &i64 }
        struct Boxed { values: Vec<Holder> }
        fn store(target: Boxed, source: &i64) -> unit {
            target.values[0] = Holder { reference: source };
        }
        fn main() -> i64 { 0 }
        "#,
        "references-vector-field-parameter-store",
        "cannot assign a reference-bearing value through a vector parameter",
    );
}

#[test]
fn vector_places_through_parameters_allow_reference_free_allocations() {
    let result = compile_and_run(
        r#"
        fn store(target: Vec<Vec<i64>>) -> unit {
            target[0] = vec_new();
        }
        fn main() -> i64 {
            const target: Vec<Vec<i64>> = vec_new();
            const initial: Vec<i64> = vec_new();
            vec_push(target, initial);
            store(target);
            0
        }
    "#,
        "references-vector-parameter-scalar-allocation",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn short_circuit_operands_merge_skipped_right_origins() {
    assert_compile_error(
        r#"
        struct Holder { reference: &i64 }
        const BASE: i64 = 0;
        fn leak(flag: bool) -> Holder {
            let value = 42;
            let holder = Holder { reference: &value };
            if false
                && (if flag {
                    holder = Holder { reference: &BASE };
                    true
                } else {
                    holder = Holder { reference: &BASE };
                    true
                })
            {
                return Holder { reference: &BASE };
            }
            holder
        }
        fn main() -> i64 { 0 }
        "#,
        "references-short-circuit-skipped-right-origin",
        "cannot return a value containing a reference to a local binding",
    );
}

#[test]
fn try_payloads_preserve_reference_and_capture_origins() {
    assert_compile_error(
        r#"
        fn leak() -> Result<fn() -> i64, i64> {
            let value = 42;
            const reference: &i64 = &value;
            let result: Result<fn() -> i64, i64> =
                Result::Ok(fn() -> i64 { *reference });
            let callback = result?;
            Result::Ok(callback)
        }
        fn main() -> i64 { 0 }
        "#,
        "references-try-result-callback-origin",
        "cannot return a value containing a reference to a local binding",
    );
    assert_compile_error(
        r#"
        fn leak() -> Option<fn() -> i64> {
            let value = 42;
            const reference: &i64 = &value;
            let result: Option<fn() -> i64> = Some(fn() -> i64 { *reference });
            let callback = result?;
            Some(callback)
        }
        fn main() -> i64 { 0 }
        "#,
        "references-try-option-callback-origin",
        "cannot return a value containing a reference to a local binding",
    );
    assert_compile_error(
        r#"
        struct Holder { reference: &i64 }
        fn leak() -> Result<Holder, i64> {
            let value = 42;
            let holder = Holder { reference: &value };
            let result: Result<Holder, i64> = Result::Ok(holder);
            let out = result?;
            Result::Ok(out)
        }
        fn main() -> i64 { 0 }
        "#,
        "references-try-aggregate-origin",
        "cannot return a value containing a reference to a local binding",
    );

    let result = compile_and_run(
        r#"
        enum Fault { Bad }
        fn passthrough<'a>(
            value: &'a i64,
            result: Result<&'a i64, Fault>,
        ) -> Result<&'a i64, Fault> {
            const selected = result?;
            if *selected == *value {
                Result::Ok(selected)
            } else {
                Result::Err(Fault::Bad)
            }
        }
        fn main() -> i64 {
            const VALUE: i64 = 42;
            const reference: &i64 = &VALUE;
            const input: Result<&i64, Fault> = Result::Ok(reference);
            match passthrough(reference, input) {
                Result::Ok(out) => { *out - 42 },
                Result::Err(_) => { 1 },
            }
        }
        "#,
        "references-try-parameter-origin",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn try_paths_keep_merged_capture_effects_and_validate_error_payloads() {
    assert_compile_error(
        r#"
        fn factory() -> Result<fn(&i64) -> fn() -> i64, i64> {
            Result::Ok(fn(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } })
        }
        fn leak(flag: bool) -> Result<fn() -> i64, i64> {
            let local = 42;
            let result: Result<fn(&i64) -> fn() -> i64, i64> = if flag {
                factory()
            } else {
                Result::Ok(fn(value: &i64) -> fn() -> i64 { fn() -> i64 { 0 } })
            };
            let make_closure = result?;
            let callback = make_closure(&local);
            Result::Ok(callback)
        }
        fn main() -> i64 { 0 }
        "#,
        "references-try-merged-capture-effect",
        "cannot return a value containing a reference to a local binding",
    );
    assert_compile_error(
        r#"
        fn leak() -> Result<i64, fn() -> i64> {
            let value = 42;
            const reference: &i64 = &value;
            let result: Result<i64, fn() -> i64> =
                Result::Err(fn() -> i64 { *reference });
            let ok = result?;
            Result::Ok(ok)
        }
        fn main() -> i64 { 0 }
        "#,
        "references-try-error-callback-origin",
        "cannot return a value containing a reference to a local binding",
    );

    let result = compile_and_run(
        r#"
        fn passthrough<'a>(value: &'a i64) -> Result<i64, &'a i64> {
            let result: Result<i64, &'a i64> = Result::Err(value);
            let ok = result?;
            Result::Ok(ok)
        }
        fn main() -> i64 {
            const answer: i64 = 42;
            const input: &i64 = &answer;
            match passthrough(input) {
                Result::Ok(_) => { 1 },
                Result::Err(reference) => { *reference - 42 },
            }
        }
        "#,
        "references-try-error-parameter-origin",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn select<'a>(flag: bool, p: &'a i64) -> Result<i64, &'a i64> {
            let local = 1;
            const local_ref: &i64 = &local;
            let result: Result<&i64, &'a i64> = if flag {
                Result::Ok(local_ref)
            } else {
                Result::Err(p)
            };
            const ok = result?;
            Result::Ok(*ok)
        }
        fn main() -> i64 {
            const answer: i64 = 42;
            const p: &i64 = &answer;
            match select(false, p) {
                Result::Ok(_) => { 1 },
                Result::Err(r) => { *r - 42 },
            }
        }
        "#,
        "references-try-sibling-variant-sources",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn try_payload_projection_keeps_sibling_sources_and_effects_isolated() {
    assert_compile_error(
        r#"
        const BASE: i64 = 42;
        const OK: Result<&'static i64, i64> = Result::Ok(&BASE);
        fn passthrough<'a>(
            option: Option<&'a i64>,
            result_ref: &'a Result<&'a i64, i64>,
        ) -> &'a Result<&'a i64, i64> {
            result_ref
        }
        fn leak() -> Result<&i64, i64> {
            let local = 1;
            const local_ref: &i64 = &local;
            const target = passthrough(Option::Some(local_ref), &OK);
            const value = (*target)?;
            Result::Ok(value)
        }
        fn main() -> i64 { 0 }
        "#,
        "references-try-missing-payload-component",
        "cannot return a value containing a reference to a local binding",
    );

    let result = compile_and_run(
        r#"
        fn ignore(value: &i64) -> fn() -> i64 { fn() -> i64 { 0 } }
        fn capture(value: &i64) -> fn() -> i64 { fn() -> i64 { *value } }
        fn select(flag: bool, value: &i64) -> Result<fn() -> i64, fn(&i64) -> fn() -> i64> {
            let result: Result<fn(&i64) -> fn() -> i64, fn(&i64) -> fn() -> i64> = if flag {
                Result::Ok(ignore)
            } else {
                Result::Err(capture)
            };
            let selected = result?;
            let local = 1;
            let callback = selected(&local);
            Result::Ok(callback)
        }
        fn main() -> i64 {
            const VALUE: i64 = 42;
            const reference: &i64 = &VALUE;
            match select(true, reference) {
                Result::Ok(callback) => { callback() },
                Result::Err(_) => { 1 },
            }
        }
        "#,
        "references-try-sibling-effect-isolation",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn try_reference_arguments_reserve_call_scope() {
    assert_compile_error(
        r#"
        fn observe(value: &i64, other: i64) -> i64 { *value + other }
        fn make<'a>(value: &'a i64) -> Result<&'a i64, i64> { Result::Ok(value) }
        fn caller() -> Result<i64, i64> {
            let value = 1;
            let out = observe(make(&value)?, if true { value = 5; 0 } else { 0 });
            Result::Ok(out)
        }
        fn main() -> i64 { 0 }
        "#,
        "references-try-argument-reservation",
        "cannot modify `value` while it is borrowed",
    );

    let result = compile_and_run(
        r#"
        fn observe(value: &i64, other: i64) -> i64 { *value + other }
        fn make<'a>(value: &'a i64) -> Result<&'a i64, i64> { Result::Ok(value) }
        fn caller() -> Result<i64, i64> {
            let value = 41;
            let out = observe(make(&value)?, 1);
            Result::Ok(out - 42)
        }
        fn main() -> i64 {
            match caller() {
                Result::Ok(result) => { result },
                Result::Err(_) => { 1 },
            }
        }
        "#,
        "references-try-argument-reservation-positive",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn self_referential_reference_fields_do_not_recurse() {
    let result = compile_and_run(
        r#"
        struct Node { next: &Node }
        struct ArrayNode { next: [&ArrayNode; 2] }
        struct TupleNode { next: (&TupleNode, i64) }
        enum ListNode { Cons(&ListNode), Nil }
        fn main() -> i64 { 0 }
        "#,
        "references-self-referential-targets",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn dereferenced_function_references_keep_missing_capture_effects_widening() {
    // The provenance of a reference never carries a function value itself, but
    // a dereference forwards it unchanged. A callee reached that way must still
    // widen its unknown effect to `All`, even when it is merged with a closure
    // that has a precise summary.
    assert_compile_error(
        r#"
        fn idle(_ignored: &i64) -> fn() -> i64 {
            return fn() -> i64 { 0 };
        }
        fn leak(callee: &fn(&i64) -> fn() -> i64, flag: bool) -> fn() -> i64 {
            let local = 42;
            const reference: &i64 = &local;
            let dereferenced = *callee;
            let precise: fn(&i64) -> fn() -> i64 = idle;
            let picked = if flag { dereferenced } else { precise };
            let callback = picked(reference);
            return callback;
        }
        fn main() -> i64 { 0 }
        "#,
        "references-dereferenced-callee-capture-effect",
        "closures that capture references cannot escape their source scope",
    );
    assert_compile_error(
        r#"
        fn leak(callee: &fn(&i64) -> fn() -> i64) -> fn() -> i64 {
            let local = 42;
            const reference: &i64 = &local;
            let dereferenced = *callee;
            let callback = dereferenced(reference);
            return callback;
        }
        fn main() -> i64 { 0 }
        "#,
        "references-dereferenced-callee-without-merge",
        "closures that capture references cannot escape their source scope",
    );

    // A reference whose target can never hold a function value still keeps the
    // narrow summary it was merged with.
    let result = compile_and_run(
        r#"
        fn idle(_ignored: &i64) -> fn() -> i64 {
            return fn() -> i64 { 0 };
        }
        fn run(value: &i64, flag: bool) -> fn() -> i64 {
            let dereferenced = *value;
            let precise: fn(&i64) -> fn() -> i64 = idle;
            let picked = if flag { precise } else { precise };
            return picked(&dereferenced);
        }
        fn main() -> i64 {
            let answer = 42;
            run(&answer, true)() - 0
        }
        "#,
        "references-dereferenced-scalar-keeps-precise-effect",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn dereferenced_and_reference_indexed_values_keep_place_provenance() {
    // A closure or reference read out of a place behind a reference inherits
    // what that place holds, so a captured local cannot be mutated while the
    // read-out value is still reachable through it.
    assert_compile_error(
        r#"
        fn get_first<'a>(arr: &'a [fn() -> i64; 1]) -> fn() -> i64 { (*arr)[0] }
        fn main() -> i64 {
            let x = 42;
            const rr: &i64 = &x;
            const f0 = fn() -> i64 { *rr };
            let arr: [fn() -> i64; 1] = [f0];
            const f = get_first(&arr);
            x = 43;
            f()
        }
        "#,
        "references-reference-index-parameter-origin",
        "cannot modify `x` while it is borrowed",
    );
    assert_compile_error(
        r#"
        fn get_f<'a>(r: &'a fn() -> i64) -> fn() -> i64 { *r }
        fn main() -> i64 {
            let x = 42;
            const rr: &i64 = &x;
            const f0 = fn() -> i64 { *rr };
            const f = get_f(&f0);
            x = 43;
            f()
        }
        "#,
        "references-dereference-parameter-origin",
        "cannot modify `x` while it is borrowed",
    );
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let x = 42;
            const rr: &i64 = &x;
            const f0 = fn() -> i64 { *rr };
            let arr: [fn() -> i64; 1] = [f0];
            const a = &arr;
            const f = (*a)[0];
            x = 43;
            f()
        }
        "#,
        "references-reference-index-local-origin",
        "cannot modify `x` while it is borrowed",
    );
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let x = 42;
            const rr: &i64 = &x;
            const f0 = fn() -> i64 { *rr };
            const a = &f0;
            const f = *a;
            x = 43;
            f()
        }
        "#,
        "references-dereference-local-origin",
        "cannot modify `x` while it is borrowed",
    );
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let x = 42;
            let arr: [&i64; 1] = [&x];
            const a = &arr;
            const out = (*a)[0];
            x = 43;
            *out
        }
        "#,
        "references-reference-index-reference-origin",
        "cannot modify `x` while it is borrowed",
    );
    assert_compile_error(
        r#"
        fn first<'a>(arr: &'a [&'a i64; 1]) -> &'a i64 { (*arr)[0] }
        fn main() -> i64 {
            let x = 42;
            let arr: [&i64; 1] = [&x];
            const out = first(&arr);
            x = 43;
            *out
        }
        "#,
        "references-reference-index-parameter-reference-origin",
        "cannot modify `x` while it is borrowed",
    );

    // The value that is actually read stays precise: an element that captures
    // nothing does not keep the captures of its siblings alive.
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let x = 42;
            const rr: &i64 = &x;
            const f0 = fn() -> i64 { *rr };
            let arr: [fn() -> i64; 2] = [f0, fn() -> i64 { 7 }];
            const a = &arr;
            const f = (*a)[1];
            x = 43;
            f() - 7
        }
        "#,
        "references-reference-index-precise-element",
    );
    assert_eq!(result.status.code(), Some(0));

    // Values read through a reference stay usable locally, and parameter-derived
    // results keep flowing out of such reads.
    let result = compile_and_run(
        r#"
        fn forward<'a>(r: &'a fn() -> i64) -> fn() -> i64 { *r }
        fn apply<'a>(r: &'a fn() -> i64, flag: bool) -> i64 {
            let f = *r;
            let picked = if flag { f } else { fn() -> i64 { 0 } };
            picked()
        }
        fn main() -> i64 {
            const f0 = fn() -> i64 { 42 };
            if forward(&f0)() != 42 { return 1; }
            if apply(&f0, true) != 42 { return 2; }
            0
        }
        "#,
        "references-dereference-parameter-kept-usable",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn first<'a>(arr: &'a [&'a i64; 1]) -> &'a i64 { (*arr)[0] }
        fn main() -> i64 {
            const BASE: i64 = 42;
            let arr: [&i64; 1] = [&BASE];
            *first(&arr) - 42
        }
        "#,
        "references-reference-index-parameter-reference-return",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn argument_origins_follow_every_reference_layer_and_keep_unresolved_sources() {
    // A by-value argument can hold a reference to a closure. Reading that
    // closure back out must keep the captured local borrowed.
    assert_compile_error(
        r#"
        struct Holder { callback: &fn() -> i64 }
        fn leak(holder: Holder) -> fn() -> i64 { *holder.callback }
        fn main() -> i64 {
            let x = 42;
            const rr: &i64 = &x;
            const f0 = fn() -> i64 { *rr };
            const holder = Holder { callback: &f0 };
            const f = leak(holder);
            x = 43;
            f()
        }
        "#,
        "references-by-value-argument-reference-field",
        "cannot modify `x` while it is borrowed",
    );
    // Widening follows every reference layer, not just the outermost one: the
    // argument here is a copy read through a borrow of a struct that itself
    // holds a reference to the closure.
    assert_compile_error(
        r#"
        struct Inner { callback: &fn() -> i64 }
        fn leak(inner: Inner) -> fn() -> i64 { *inner.callback }
        fn main() -> i64 {
            let x = 42;
            const rr: &i64 = &x;
            const f0 = fn() -> i64 { *rr };
            const inner = Inner { callback: &f0 };
            const a = &inner;
            const f = leak(*a);
            x = 43;
            f()
        }
        "#,
        "references-nested-reference-layers",
        "cannot modify `x` while it is borrowed",
    );
    // A joined reference keeps the provenance of the side that cannot be
    // resolved: its parameter source must not be dropped because the local side
    // resolved.
    assert_compile_error(
        r#"
        fn build<'a>(p: &'a fn() -> i64, flag: bool) -> fn() -> i64 {
            const pure = fn() -> i64 { 0 };
            const a = &pure;
            const joined = if flag { a } else { p };
            *joined
        }
        fn main() -> i64 {
            let x = 42;
            const rr: &i64 = &x;
            const f0 = fn() -> i64 { *rr };
            const f = build(&f0, false);
            x = 43;
            f()
        }
        "#,
        "references-joined-reference-unresolved-source",
        "cannot modify `x` while it is borrowed",
    );

    // Values reached through such references stay usable.
    let result = compile_and_run(
        r#"
        struct Holder { callback: &fn() -> i64 }
        fn call(holder: Holder) -> i64 { (*holder.callback)() }
        fn leak(holder: Holder) -> fn() -> i64 { *holder.callback }
        fn main() -> i64 {
            const f0 = fn() -> i64 { 7 };
            const holder = Holder { callback: &f0 };
            if call(holder) != 7 { return 1; }
            if leak(holder)() != 7 { return 2; }
            0
        }
        "#,
        "references-by-value-argument-reference-field-kept-usable",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn widening_stays_precise_on_dense_provenance_graphs() {
    // Every Mid references the same leaves, so widening walks many duplicate
    // edges across three reference layers. It must stay precise and bounded.
    let result = compile_and_run(
        r#"
        struct Leaf { r: &i64 }
        struct Mid { leaves: [&Leaf; 6] }
        struct Top { mids: [&Mid; 6], v: i64 }
        fn sink<'a>(top: &'a Top) -> &'a i64 { &(*top).v }
        fn main() -> i64 {
            let v0 = 0;
            let v1 = 1;
            let v2 = 2;
            let v3 = 3;
            let v4 = 4;
            let v5 = 5;
            let l0 = Leaf { r: &v0 };
            let l1 = Leaf { r: &v1 };
            let l2 = Leaf { r: &v2 };
            let l3 = Leaf { r: &v3 };
            let l4 = Leaf { r: &v4 };
            let l5 = Leaf { r: &v5 };
            let m0 = Mid { leaves: [&l0, &l1, &l2, &l3, &l4, &l5] };
            let m1 = Mid { leaves: [&l0, &l1, &l2, &l3, &l4, &l5] };
            let m2 = Mid { leaves: [&l0, &l1, &l2, &l3, &l4, &l5] };
            let m3 = Mid { leaves: [&l0, &l1, &l2, &l3, &l4, &l5] };
            let m4 = Mid { leaves: [&l0, &l1, &l2, &l3, &l4, &l5] };
            let m5 = Mid { leaves: [&l0, &l1, &l2, &l3, &l4, &l5] };
            let top = Top { mids: [&m0, &m1, &m2, &m3, &m4, &m5], v: 0 };
            const out = sink(&top);
            *out
        }
        "#,
        "references-dense-provenance-graph",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn reference_field_access_preserves_parameter_and_aggregate_provenance() {
    // Reading a closure field through a reference parameter must keep the
    // caller's captured local borrowed.
    assert_compile_error(
        r#"
        struct Holder { f: fn() -> i64 }
        fn get_f<'a>(h: &'a Holder) -> fn() -> i64 { (*h).f }
        fn main() -> i64 {
            let x = 42;
            const r: &i64 = &x;
            let holder = Holder { f: fn() -> i64 { *r } };
            const f = get_f(&holder);
            x = 43;
            f()
        }
        "#,
        "references-field-access-closure-parameter-origin",
        "cannot modify `x` while it is borrowed",
    );

    // Reading a reference field through a reference parameter must preserve
    // the parameter origin so valid lifetime-annotated returns type-check.
    let result = compile_and_run(
        r#"
        struct Holder<'a> { r: &'a i64 }
        fn get_r<'a>(h: &'a Holder<'a>) -> &'a i64 { (*h).r }
        fn main() -> i64 {
            const base = 42;
            let holder = Holder { r: &base };
            *get_r(&holder) - 42
        }
        "#,
        "references-field-access-reference-parameter-origin",
    );
    assert_eq!(result.status.code(), Some(0));

    // A reference-bearing field read through a reference preserves its
    // parameter origin, so returning it under the wrong lifetime is rejected.
    assert_compile_error(
        r#"
        struct Holder<'a> { r: &'a i64 }
        fn get_r<'a, 'b>(other: &'a i64, h: &'b Holder<'b>) -> &'a i64 { (*h).r }
        fn main() -> i64 { 0 }
        "#,
        "references-field-access-mismatched-lifetime",
        "returned reference has lifetime `'b`, expected `'a`",
    );

    // Reading a function-bearing field from a joined reference keeps both the
    // local and parameter provenance sides.
    assert_compile_error(
        r#"
        struct Holder { f: fn() -> i64 }
        fn pick<'a>(h: &'a Holder, flag: bool) -> fn() -> i64 {
            let pure = Holder { f: fn() -> i64 { 0 } };
            const a = &pure;
            const joined = if flag { a } else { h };
            (*joined).f
        }
        fn main() -> i64 {
            let x = 42;
            const r: &i64 = &x;
            let holder = Holder { f: fn() -> i64 { *r } };
            const f = pick(&holder, false);
            x = 43;
            f()
        }
        "#,
        "references-field-access-joined-reference-origin",
        "cannot modify `x` while it is borrowed",
    );

    // Nested aggregate field holding a closure accessed through a reference
    // preserves provenance as well.
    assert_compile_error(
        r#"
        struct Inner { f: fn() -> i64 }
        struct Outer { inner: Inner }
        fn get_inner<'a>(o: &'a Outer) -> Inner { (*o).inner }
        fn main() -> i64 {
            let x = 42;
            const r: &i64 = &x;
            let outer = Outer { inner: Inner { f: fn() -> i64 { *r } } };
            let inner = get_inner(&outer);
            x = 43;
            (inner.f)()
        }
        "#,
        "references-field-access-nested-aggregate-origin",
        "cannot modify `x` while it is borrowed",
    );

    // Pure sibling field read through a reference does not keep a captured
    // local borrowed when reading the field from a local struct.
    let result = compile_and_run(
        r#"
        struct Pair { f: fn() -> i64, g: fn() -> i64 }
        fn main() -> i64 {
            let x = 42;
            const r: &i64 = &x;
            let pair = Pair { f: fn() -> i64 { *r }, g: fn() -> i64 { 7 } };
            const p = &pair;
            const g = (*p).g;
            x = 43;
            g() - 7
        }
        "#,
        "references-field-access-sibling-precision",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn reference_field_access_records_the_projected_fields_own_lifetime() {
    // A reference field read through a reference parameter keeps the lifetime
    // its own type names, not the enclosing borrow's. The outer borrow of
    // `holder` and the inner lifetime must be distinct here.
    let result = compile_and_run(
        r#"
        struct Holder<'b> { r: &'b i64 }
        fn get_r<'a, 'b>(h: &'a Holder<'b>, other: &'b i64) -> &'b i64 { (*h).r }
        fn main() -> i64 {
            const inner = 7;
            const outer = 42;
            let holder = Holder { r: &inner };
            *get_r(&holder, &outer) - 7
        }
        "#,
        "references-field-access-projected-own-lifetime",
    );
    assert_eq!(result.status.code(), Some(0));

    // The same lifetime swap in the other direction stays rejected: the field
    // names `'b`, so it cannot be returned under `'a`.
    assert_compile_error(
        r#"
        struct Holder<'b> { r: &'b i64 }
        fn get_r<'a, 'b>(h: &'a Holder<'b>, other: &'b i64) -> &'a i64 { (*h).r }
        fn main() -> i64 { 0 }
        "#,
        "references-field-access-projected-wrong-lifetime",
        "returned reference has lifetime `'b`, expected `'a`",
    );

    // A nested aggregate projects through each field's own use site.
    let result = compile_and_run(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b> { inner: Inner<'b>, tag: i64 }
        fn get_r<'a, 'b>(o: &'a Outer<'b>, other: &'b i64) -> &'b i64 { (*o).inner.r }
        fn main() -> i64 {
            const inner = 7;
            const outer = 42;
            let o = Outer { inner: Inner { r: &inner }, tag: 0 };
            *get_r(&o, &outer) - 7
        }
        "#,
        "references-field-access-nested-projected-lifetime",
    );
    assert_eq!(result.status.code(), Some(0));

    // A fixed-array element selects the same way.
    let result = compile_and_run(
        r#"
        struct Holder<'b> { rs: [&'b i64; 2] }
        fn get_r<'a, 'b>(h: &'a Holder<'b>, other: &'b i64) -> &'b i64 { (*h).rs[1] }
        fn main() -> i64 {
            const first = 3;
            const second = 4;
            const outer = 42;
            let holder = Holder { rs: [&first, &second] };
            *get_r(&holder, &outer) - 4
        }
        "#,
        "references-field-access-array-element-projected-lifetime",
    );
    assert_eq!(result.status.code(), Some(0));

    // A field read through a reference stored in another field follows the
    // stored reference's own pointee.
    let result = compile_and_run(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b> { inner: &'b Inner<'b> }
        fn get_r<'a, 'b>(o: &'a Outer<'b>, other: &'b i64) -> &'b i64 { (*(*o).inner).r }
        fn main() -> i64 {
            const inner = 7;
            const outer = 42;
            const stored = Inner { r: &inner };
            let o = Outer { inner: &stored };
            *get_r(&o, &outer) - 7
        }
        "#,
        "references-field-access-stored-reference-projected-lifetime",
    );
    assert_eq!(result.status.code(), Some(0));

    // The loan really is the inner one: the holder's own binding is done, but
    // the place the field points at stays borrowed.
    assert_compile_error(
        r#"
        struct Holder<'b> { r: &'b i64 }
        fn get_r<'a, 'b>(h: &'a Holder<'b>, other: &'b i64) -> &'b i64 { (*h).r }
        fn main() -> i64 {
            let x = 1;
            let y = 2;
            const holder = Holder { r: &x };
            const alias = get_r(&holder, &y);
            x = 3;
            *alias
        }
        "#,
        "references-field-access-projected-lifetime-keeps-inner-loan",
        "cannot modify `x` while it is borrowed",
    );

    // A mutably borrowed pointer's own return is unaffected when the field
    // names another lifetime, and joining the two paths is still rejected.
    assert_compile_error(
        r#"
        struct Holder<'b> { r: &'b i64 }
        fn pick<'a, 'b>(h: &'a Holder<'b>, other: &'a i64, flag: bool) -> &'a i64 {
            if flag { (*h).r } else { other }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-field-access-projected-joined-origin",
        "not all returned reference paths originate from lifetime `'a`",
    );

    // A mutable reference stored behind a shared borrow can only be reborrowed
    // within the enclosing borrow, so it never picks up its own lifetime.
    assert_compile_error(
        r#"
        struct Holder<'b> { r: &'b mut i64 }
        fn get_r<'a, 'b>(h: &'a Holder<'b>, slot: &'b mut i64) -> &'b mut i64 { &mut *(*h).r }
        fn main() -> i64 { 0 }
        "#,
        "references-field-access-mutable-field-keeps-enclosing-lifetime",
        "returned reference has lifetime `'a`, expected `'b`",
    );
}

#[test]
fn dereferenced_projected_aggregates_keep_pointee_component_lifetimes() {
    // Dereferencing a projected reference field into an aggregate must keep
    // each component's own declared lifetime instead of assigning the
    // enclosing reference's lifetime `'b` to `inner.r`.
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_r<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'b i64) -> &'b i64 {
            const inner = *(*o).inner;
            inner.r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-projected-field-wrong-outer-field-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_r<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'a i64) -> &'a i64 {
            const inner = *(*o).inner;
            inner.r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-projected-field-wrong-param-lifetime",
        "returned reference has lifetime `'c`, expected `'a`",
    );
    let result = compile_and_run(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_r<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'c i64) -> &'c i64 {
            const inner = *(*o).inner;
            inner.r
        }
        fn main() -> i64 {
            const val = 7;
            const other = 42;
            const stored = Inner { r: &val };
            let o = Outer { inner: &stored };
            *get_r(&o, &other) - 7
        }
        "#,
        "references-deref-projected-field-own-component-lifetime",
    );
    assert_eq!(result.status.code(), Some(0));

    // Caller loans through the dereferenced projected field stay tracked.
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_r<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'c i64) -> &'c i64 {
            const inner = *(*o).inner;
            inner.r
        }
        fn main() -> i64 {
            let x = 7;
            let other = 42;
            const stored = Inner { r: &x };
            let o = Outer { inner: &stored };
            const alias = get_r(&o, &other);
            x = 8;
            *alias
        }
        "#,
        "references-deref-projected-field-keeps-caller-loan",
        "cannot modify `x` while it is borrowed",
    );

    // Pattern destructuring and `match` over a dereferenced projected field
    // see the same component lifetimes.
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_r<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'b i64) -> &'b i64 {
            const Inner { r } = *(*o).inner;
            r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-projected-destructure-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_r<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'b i64) -> &'b i64 {
            match *(*o).inner {
                Inner { r } => { r },
            }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-projected-match-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );

    // Direct parameter dereferences, by-value aggregate projections, and
    // by-value aggregate parameters also preserve inner component lifetimes.
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        fn get_r<'a, 'c>(h: &'a Inner<'c>, other: &'a i64) -> &'a i64 {
            const inner = *h;
            inner.r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-param-aggregate-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'a`",
    );
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: Inner<'c>, tag: &'b i64 }
        fn get_r<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'b i64) -> &'b i64 {
            const inner = (*o).inner;
            inner.r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-projected-by-value-aggregate-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_r<'b, 'c>(o: Outer<'b, 'c>, other: &'b i64) -> &'b i64 {
            const inner = *o.inner;
            inner.r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-by-value-param-projected-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );

    // Tuples, fixed arrays (constant and dynamic index), enums, and
    // multi-level references all recompute component lifetimes accurately.
    assert_compile_error(
        r#"
        struct Outer<'b, 'c> { pair: &'b (&'c i64, &'b i64) }
        fn get_left<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'b i64) -> &'b i64 {
            const (left, _right) = *(*o).pair;
            left
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-projected-tuple-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );
    assert_compile_error(
        r#"
        struct Outer<'b, 'c> { arr: &'b [&'c i64; 2] }
        fn get_elem<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, i: i64, other: &'b i64) -> &'b i64 {
            const arr = *(*o).arr;
            arr[i]
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-projected-array-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );
    assert_compile_error(
        r#"
        enum Choice<'b, 'c> { Left(&'b i64), Right(&'c i64) }
        struct Outer<'b, 'c> { choice: &'b Choice<'b, 'c> }
        fn pick<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, other: &'b i64) -> &'b i64 {
            match *(*o).choice {
                Choice::Left(r) => { r },
                Choice::Right(r) => { r },
            }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-projected-enum-wrong-lifetime",
        "not all returned reference paths originate from lifetime `'b`",
    );
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn pick<'a, 'b, 'c>(
            o1: &'a Outer<'b, 'c>,
            o2: &'a Outer<'c, 'b>,
            flag: bool,
        ) -> &'c i64 {
            const p = if flag { (*o1).inner } else { (*o2).inner };
            const inner = *p;
            inner.r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-deref-projected-joined-swapped-lifetimes",
        "not all returned reference paths originate from lifetime `'c`",
    );

    let result = compile_and_run(
        r#"
        struct Leaf<'d> { r: &'d i64 }
        struct Mid<'c, 'd> { leaf: &'c Leaf<'d> }
        struct Top<'b, 'c, 'd> {
            mid: &'b Mid<'c, 'd>,
            pair: &'b (&'c i64, &'d i64),
            arr: &'b [&'d i64; 2],
        }
        fn from_nested<'a, 'b, 'c, 'd>(t: &'a Top<'b, 'c, 'd>, other: &'d i64) -> &'d i64 {
            const mid = *(*t).mid;
            const leaf = *mid.leaf;
            leaf.r
        }
        fn from_reborrow<'a, 'b, 'c, 'd>(t: &'a Top<'b, 'c, 'd>, other: &'d i64) -> &'d i64 {
            const p = &*(*t).mid;
            const mid = *p;
            const leaf = *mid.leaf;
            leaf.r
        }
        fn from_match<'a, 'b, 'c, 'd>(t: &'a Top<'b, 'c, 'd>, other: &'d i64) -> &'d i64 {
            match *(*(*t).mid).leaf {
                Leaf { r } => { r },
            }
        }
        fn from_tuple<'a, 'b, 'c, 'd>(t: &'a Top<'b, 'c, 'd>, other: &'d i64) -> &'d i64 {
            const (_left, right) = *(*t).pair;
            right
        }
        fn from_array<'a, 'b, 'c, 'd>(t: &'a Top<'b, 'c, 'd>, i: i64, other: &'d i64) -> &'d i64 {
            const arr = *(*t).arr;
            arr[i]
        }
        fn main() -> i64 {
            const v1 = 10;
            const v2 = 20;
            const v3 = 12;
            const leaf = Leaf { r: &v1 };
            const mid = Mid { leaf: &leaf };
            const pair = (&v2, &v3);
            const arr = [&v1, &v3];
            let top = Top { mid: &mid, pair: &pair, arr: &arr };
            *from_nested(&top, &v1)
                + *from_reborrow(&top, &v1)
                + *from_match(&top, &v1)
                + *from_tuple(&top, &v1)
                + *from_array(&top, 1, &v1)
                - 54
        }
        "#,
        "references-deref-projected-multi-level-and-aggregates",
    );
    assert_eq!(result.status.code(), Some(0));

    // Local pointee component provenance is preserved across dereferences of
    // projected fields and local overrides.
    let result = compile_and_run(
        r#"
        struct Inner { r: &i64, s: &i64 }
        struct Outer { inner: &Inner }
        fn main() -> i64 {
            let x = 1;
            let y = 42;
            const stored = Inner { r: &x, s: &y };
            const outer = Outer { inner: &stored };
            const p = &outer;
            const inner = *(*p).inner;
            const s = inner.s;
            x = 2;
            *s - 42
        }
        "#,
        "references-deref-projected-local-preserves-component-provenance",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn override_and_deref<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, replacement: &'b i64) -> &'b i64 {
            let inner = *(*o).inner;
            inner.r = replacement;
            const p = &inner;
            const copy = *p;
            copy.r
        }
        fn main() -> i64 {
            const v1 = 1;
            const v2 = 7;
            const stored = Inner { r: &v1 };
            let o = Outer { inner: &stored };
            *override_and_deref(&o, &v2) - 7
        }
        "#,
        "references-deref-projected-rebound-local-preserves-overwritten-field",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn nested_references_tuple_elements_and_bounded_arrays_keep_provenance() {
    // Returning a nested reference field through either `(*o).inner` or
    // dereferencing `*o` first yields `&'b Inner<'c>`, rejecting `'a` and `'c`.
    let result = compile_and_run(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_inner_proj<'a, 'b, 'c>(o: &'a Outer<'b, 'c>) -> &'b Inner<'c> {
            (*o).inner
        }
        fn get_inner_deref<'a, 'b, 'c>(o: &'a Outer<'b, 'c>) -> &'b Inner<'c> {
            const outer = *o;
            outer.inner
        }
        fn main() -> i64 {
            const val = 21;
            const stored = Inner { r: &val };
            let o = Outer { inner: &stored };
            *(*get_inner_proj(&o)).r + *(*get_inner_deref(&o)).r - 42
        }
        "#,
        "references-nested-reference-return-accepted",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_inner<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, fallback: &'a Inner<'c>) -> &'a Inner<'c> {
            const outer = *o;
            outer.inner
        }
        fn main() -> i64 { 0 }
        "#,
        "references-nested-reference-return-wrong-outer-lifetime",
        "returned reference has lifetime `'b`, expected `'a`",
    );
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { inner: &'b Inner<'c> }
        fn get_inner<'a, 'b, 'c>(o: &'a Outer<'b, 'c>, fallback: &'c Inner<'c>) -> &'c Inner<'c> {
            const outer = *o;
            outer.inner
        }
        fn main() -> i64 { 0 }
        "#,
        "references-nested-reference-return-wrong-inner-lifetime",
        "returned reference has lifetime `'b`, expected `'c`",
    );

    // Dereferencing a tuple element obtained from destructuring a dereferenced
    // tuple parameter (or projected tuple field) must resolve that element's
    // own pointee type instead of rebuilding the enclosing tuple's provenance.
    let result = compile_and_run(
        r#"
        struct Inner<'c> { r: &'c i64 }
        struct Outer<'b, 'c> { pair: &'b (Inner<'c>, &'b Inner<'c>) }
        enum Choice<'b, 'c> { One(&'b Inner<'c>), Empty }
        fn from_tuple_deref<'a, 'b, 'c>(
            pair: &'a (&'b i64, &'b Inner<'c>),
            other: &'c i64,
        ) -> &'c i64 {
            const (_left, right) = *pair;
            const inner = *right;
            inner.r
        }
        fn from_tuple_field<'a, 'b, 'c>(
            pair: &'a (&'b i64, &'b Inner<'c>),
            other: &'c i64,
        ) -> &'c i64 {
            const (_left, right) = *pair;
            (*right).r
        }
        fn from_nested_tuple<'a, 'b, 'c>(
            o: &'a Outer<'b, 'c>,
            other: &'c i64,
        ) -> &'c i64 {
            const (_first, second) = *(*o).pair;
            const inner = *second;
            inner.r
        }
        fn from_enum_payload<'a, 'b, 'c>(
            c: &'a Choice<'b, 'c>,
            other: &'c i64,
        ) -> &'c i64 {
            match *c {
                Choice::One(p) => {
                    const inner = *p;
                    inner.r
                },
                Choice::Empty => { other },
            }
        }
        fn main() -> i64 {
            const v1 = 10;
            const v2 = 11;
            const inner = Inner { r: &v2 };
            const pair = (&v1, &inner);
            const outer_pair = (Inner { r: &v2 }, &inner);
            let o = Outer { pair: &outer_pair };
            let c = Choice::One(&inner);
            *from_tuple_deref(&pair, &v2)
                + *from_tuple_field(&pair, &v2)
                + *from_nested_tuple(&o, &v2)
                + *from_enum_payload(&c, &v2)
                - 44
        }
        "#,
        "references-tuple-and-enum-element-deref-own-lifetime",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        fn get_r<'a, 'b, 'c>(pair: &'a (&'b i64, &'b Inner<'c>), other: &'b i64) -> &'b i64 {
            const (_left, right) = *pair;
            const inner = *right;
            inner.r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-tuple-element-deref-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        fn get_r<'a, 'b, 'c>(pair: &'a (&'b i64, &'b Inner<'c>), other: &'b i64) -> &'b i64 {
            const (_left, right) = *pair;
            (*right).r
        }
        fn main() -> i64 { 0 }
        "#,
        "references-tuple-element-field-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );
    assert_compile_error(
        r#"
        struct Inner<'c> { r: &'c i64 }
        enum Choice<'b, 'c> { One(&'b Inner<'c>), Empty }
        fn get_r<'a, 'b, 'c>(c: &'a Choice<'b, 'c>, other: &'b i64) -> &'b i64 {
            match *c {
                Choice::One(p) => {
                    const inner = *p;
                    inner.r
                },
                Choice::Empty => { other },
            }
        }
        fn main() -> i64 { 0 }
        "#,
        "references-enum-payload-deref-wrong-lifetime",
        "not all returned reference paths originate from lifetime `'b`",
    );

    // Deep/large nested fixed arrays stay bounded via the shared component
    // budget while preserving the element lifetime in collapsed flat subtrees.
    assert_compile_error(
        r#"
        fn bad<'a, 'b, 'c>(arr: &'a [[&'c i64; 1024]; 1024], other: &'b i64) -> &'b i64 {
            const copy = *arr;
            copy[1023][1023]
        }
        fn main() -> i64 { 0 }
        "#,
        "references-nested-large-array-budget-wrong-lifetime",
        "returned reference has lifetime `'c`, expected `'b`",
    );
    let result = compile_and_run(
        r#"
        fn good<'a, 'b, 'c>(arr: &'a [[&'c i64; 16]; 80], other: &'c i64) -> &'c i64 {
            const copy = *arr;
            copy[79][15]
        }
        fn main() -> i64 {
            const v = 9;
            let row: [&i64; 16] = [
                &v, &v, &v, &v, &v, &v, &v, &v, &v, &v, &v, &v, &v, &v, &v, &v,
            ];
            let grid: [[&i64; 16]; 80] = [
                row, row, row, row, row, row, row, row, row, row,
                row, row, row, row, row, row, row, row, row, row,
                row, row, row, row, row, row, row, row, row, row,
                row, row, row, row, row, row, row, row, row, row,
                row, row, row, row, row, row, row, row, row, row,
                row, row, row, row, row, row, row, row, row, row,
                row, row, row, row, row, row, row, row, row, row,
                row, row, row, row, row, row, row, row, row, row,
            ];
            *good(&grid, &v) - 9
        }
        "#,
        "references-nested-array-budget-collapsed-tail-preserved",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn variables_named_raw_can_be_borrowed() {
    let result = compile_and_run(
        r#"
        struct Point { x: i64 }

        fn main() -> i64 {
            let raw = 5;
            const shared: &i64 = &raw;
            if *shared != 5 { return 1; }
            const mutable: &mut i64 = &mut raw;
            *mutable = 6;
            if raw != 6 { return 2; }
            let point = Point { x: 7 };
            const field: &i64 = &point.x;
            if *field != 7 { return 3; }
            const again: &i64 = &raw;
            if *again != 6 { return 4; }
            const raw_const: *const i64 = &raw const raw;
            if *raw_const != 6 { return 5; }
            let target = 3;
            const raw_mut: *mut i64 = &raw mut target;
            *raw_mut = 9;
            if target != 9 { return 6; }
            const plain_const: *const i64 = &raw const target;
            if *plain_const != 9 { return 7; }
            0
        }
        "#,
        "references-borrow-variable-named-raw",
    );
    assert_eq!(result.status.code(), Some(0));
}
