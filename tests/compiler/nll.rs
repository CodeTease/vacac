use crate::common::*;

/// A loan ends at the last use of the references derived from it, including
/// references that alias the same place.
#[test]
fn shared_and_mutable_loans_end_at_last_use() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 1;
            const mutable: &mut i64 = &mut value;
            *mutable = 2;
            value = 3;

            const first: &i64 = &value;
            const second: &i64 = &value;
            let total = *first + *second;
            value = 4;

            total + value - 10
        }
        "#,
        "nll-straight-line-last-use",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn unused_reference_bindings_hold_no_loan() {
    let result = compile_and_run(
        r#"
        struct Pair { left: i64, right: i64 }

        fn main() -> i64 {
            let value = 1;
            const mutable: &mut i64 = &mut value;
            value = 2;

            const shared: &i64 = &value;
            let seen = *shared;
            value = 3;

            let pair = Pair { left: 3, right: 4 };
            const field: &mut i64 = &mut pair.left;
            pair.left = 5;

            seen + pair.left + value - 10
        }
        "#,
        "nll-unused-borrows",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn wildcard_reference_bindings_hold_no_loan() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let first = 1;
            const _: &i64 = &first;
            first = 2;

            let second = 1;
            const _: &mut i64 = &mut second;
            second = 2;

            first + second - 4
        }
        "#,
        "nll-wildcard-reference-release",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn a_loan_survives_any_later_use() {
    assert_compile_error(
        "fn main() -> i64 { let value = 1; const reference: &i64 = &value; value = 2; *reference }",
        "nll-shared-use-after-write",
        "cannot modify `value` while it is borrowed",
    );
    assert_compile_error(
        "fn main() -> i64 { let value = 1; const reference: &mut i64 = &mut value; value = 2; *reference }",
        "nll-mutable-use-after-write",
        "cannot access `value` while it is mutably borrowed",
    );
    assert_compile_error(
        "fn main() -> i64 { let value = 1; const first: &mut i64 = &mut value; const second: &mut i64 = &mut value; *first }",
        "nll-second-borrow-before-first-use",
        "`value` is already mutably borrowed",
    );
}

/// Uses on one branch do not keep a loan live on a sibling branch, and a loan
/// that is only used inside a branch is released when the branch ends.
#[test]
fn branch_exclusive_uses_release_loans() {
    let result = compile_and_run(
        r#"
        struct Point { x: i64, y: i64 }

        fn main() -> i64 {
            let value = 0;
            const mutable: &mut i64 = &mut value;
            if true {
                *mutable = 1;
            } else {
                value = 2;
            }
            value = 3;

            let point = Point { x: 0, y: 0 };
            const field: &mut i64 = &mut point.x;
            if false {
                *field = 4;
            } else {
                point.y = 5;
            }
            point.x = 6;

            value + point.y + point.x - 14
        }
        "#,
        "nll-branch-exclusive",
    );
    assert_eq!(result.status.code(), Some(0));
}

/// A value-producing `if` is a branch expression; the write in the untaken arm
/// must not conflict with a use that only happens in the other arm.
#[test]
fn if_expression_arms_are_analyzed_separately() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 0;
            const mutable: &mut i64 = &mut value;
            const selected = if true {
                *mutable = 7;
                1
            } else {
                value = 9;
                2
            };
            value = selected + 1;
            value - 2
        }
        "#,
        "nll-if-expression-arms",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 0;
            const mutable: &mut i64 = &mut value;
            const selected = if true {
                *mutable = 7;
                1
            } else {
                value = 9;
                *mutable
            };
            selected
        }
        "#,
        "nll-if-expression-live-on-other-arm",
        "cannot access `value` while it is mutably borrowed",
    );
}

#[test]
fn match_arms_release_loans_exclusively() {
    let result = compile_and_run(
        r#"
        struct Point { x: i64, y: i64 }

        fn main() -> i64 {
            let point = Point { x: 1, y: 2 };
            const field: &mut i64 = &mut point.x;
            const selected = match true {
                true => { *field = 5; 0 },
                false => { point.y = 7; 0 },
            };
            point.x = 6;
            selected + point.x + point.y - 8
        }
        "#,
        "nll-match-arms-exclusive",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        struct Point { x: i64, y: i64 }

        fn main() -> i64 {
            let point = Point { x: 1, y: 2 };
            const field: &mut i64 = &mut point.x;
            const selected = match true {
                true => { *field = 5; 0 },
                false => { point.x = 7; 0 },
            };
            *field + selected
        }
        "#,
        "nll-match-arm-live-after",
        "cannot modify `point` while it is borrowed",
    );
}

/// A loan used inside a loop stays live across the back edge, so a write before
/// that use in the body still conflicts. After the loop the loan is dead.
#[test]
fn loops_keep_loans_live_across_the_back_edge() {
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            let index = 0;
            while index < 3 {
                value = 1;
                *reference = 2;
            }
            value
        }
        "#,
        "nll-loop-back-edge-write",
        "cannot access `value` while it is mutably borrowed",
    );

    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            let index = 0;
            while index < 3 {
                *reference = 1;
                index = index + 1;
                value = 2;
            }
            value
        }
        "#,
        "nll-loop-back-edge-tail-write",
        "cannot access `value` while it is mutably borrowed",
    );

    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            let index = 0;
            while index < 3 {
                *reference = 1;
                index = index + 1;
            }
            value = 4;
            value - 4
        }
        "#,
        "nll-loop-post-release",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            let index = 0;
            while index < 3 {
                const local: &mut i64 = &mut value;
                *local = 1;
                value = 2;
                index = index + 1;
            }
            value - 2
        }
        "#,
        "nll-loop-local-redefinition",
    );
    assert_eq!(result.status.code(), Some(0));
}

/// A branching RHS must not hide the target reference's use when the result is
/// stored, so a write to the borrowed place inside the RHS still conflicts.
#[test]
fn assignment_target_stays_live_through_a_branching_rhs() {
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            *reference = if true {
                value = 2;
                3
            } else {
                3
            };
            0
        }
        "#,
        "nll-assignment-target-after-rhs",
        "cannot access `value` while it is mutably borrowed",
    );

    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            *reference = 3;
            value - 3
        }
        "#,
        "nll-assignment-target-straight-line",
    );
    assert_eq!(result.status.code(), Some(0));
}

/// An index expression is a target read too, so a reference used to compute
/// the index must stay live through the right-hand side.
#[test]
fn assignment_index_reads_stay_live_through_the_rhs() {
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let index = 0;
            const reference: &mut i64 = &mut index;
            let numbers = [1, 2, 3];
            numbers[*reference] = if true {
                index = 2;
                4
            } else {
                4
            };
            0
        }
        "#,
        "nll-assignment-index-after-rhs",
        "cannot access `index` while it is mutably borrowed",
    );

    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let index = 1;
            const reference: &mut i64 = &mut index;
            let numbers = [1, 2, 3];
            numbers[*reference] = 9;
            numbers[1] - 9
        }
        "#,
        "nll-assignment-index-straight-line",
    );
    assert_eq!(result.status.code(), Some(0));
}

/// The array expression is evaluated once before the loop, so its reference
/// uses are not reachable through the back edge; body uses still keep the loan
/// live across it.
#[test]
fn array_iteration_ends_before_the_loop_body() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            for item in [*reference] {
                value = 1;
            }
            value - 1
        }
        "#,
        "nll-for-array-bounds-before-body",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            for item in [*reference] {
                value = 1;
                let seen = *reference;
            }
            0
        }
        "#,
        "nll-for-array-body-use",
        "cannot access `value` while it is mutably borrowed",
    );
}

/// Range bounds are evaluated once before the loop, so their uses must not be
/// reachable through the loop body's back edge.
#[test]
fn range_bounds_end_before_the_loop_body() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 2;
            const reference: &mut i64 = &mut value;
            let sum = 0;
            for index in 0..*reference {
                value = 1;
                sum = sum + index;
            }
            value + sum
        }
        "#,
        "nll-range-bounds-before-body",
    );
    assert_eq!(result.status.code(), Some(2));
}

/// The short-circuit skip path must remain reachable when the right operand
/// cannot complete normally.
#[test]
fn short_circuit_skip_path_keeps_left_operand_uses_live() {
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            let flag = (if true { value = 2; true } else { true })
                && loop { if false { continue; } break true; };
            *reference + if flag { 0 } else { 1 }
        }
        "#,
        "nll-short-circuit-skip-path",
        "cannot access `value` while it is mutably borrowed",
    );
}

/// The loop body reads from the end of the condition, so a write inside the
/// condition is live even though the condition itself has internal joins.
#[test]
fn while_body_starts_after_the_condition_completes() {
    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            let index = 0;
            while index < 3 && (if true { value = 2; true } else { true }) {
                let seen = *reference;
                index = index + seen;
            }
            value
        }
        "#,
        "nll-while-condition-completion",
        "cannot access `value` while it is mutably borrowed",
    );
}

#[test]
fn break_continue_and_return_end_the_region() {
    let result = compile_and_run(
        r#"
        fn pick(flag: bool) -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            if flag {
                *reference = 1;
                return value;
            }
            value = 2;
            value
        }

        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            let index = 0;
            while index < 3 {
                *reference = 1;
                break;
            }
            value = 2;

            let second = 0;
            const second_reference: &mut i64 = &mut second;
            let other_index = 0;
            while other_index < 3 {
                other_index = other_index + 1;
                continue;
                *second_reference = 1;
            }
            second = 3;

            pick(true) + pick(false) + value + second - 8
        }
        "#,
        "nll-terminators",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn reborrow_children_release_the_parent_at_last_use() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let value = 0;
            const parent: &mut i64 = &mut value;
            const child: &mut i64 = &mut *parent;
            *child = 42;
            *parent = 7;
            value - 7
        }
        "#,
        "nll-reborrow-child-release",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn main() -> i64 { let value = 0; const parent: &mut i64 = &mut value; const child: &mut i64 = &mut *parent; *parent = 1; *child }",
        "nll-reborrow-child-live",
        "cannot access `value` while it is mutably borrowed",
    );
}

#[test]
fn aliases_keep_their_loans_alive_until_the_last_use() {
    let result = compile_and_run(
        "fn main() -> i64 { let value = 1; const first: &i64 = &value; const second: &i64 = first; *second - 1 }",
        "nll-shared-alias-read",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn main() -> i64 { let value = 1; const first: &i64 = &value; const second: &i64 = first; value = 2; *second }",
        "nll-shared-alias-after-original",
        "cannot modify `value` while it is borrowed",
    );
}

/// Reference results keep every possible caller place loaned for as long as the
/// returned reference is used.
#[test]
fn returned_references_still_track_their_origins() {
    let result = compile_and_run(
        r#"
        fn identity<'a>(value: &'a i64) -> &'a i64 { value }

        fn main() -> i64 {
            let answer = 42;
            const reference = identity(&answer);
            let seen = *reference;
            let bumped = answer + 1;
            seen + bumped - 85
        }
        "#,
        "nll-returned-reference-release",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn identity<'a>(value: &'a i64) -> &'a i64 { value } fn main() -> i64 { let answer = 42; const reference = identity(&answer); answer = 43; *reference }",
        "nll-returned-reference-live",
        "cannot modify `answer` while it is borrowed",
    );
}

/// Loans reserved for a call's argument list are never shortened: a later
/// argument cannot invalidate storage an earlier argument reserved.
#[test]
fn call_argument_borrows_stay_live_for_the_whole_call() {
    assert_compile_error(
        "fn observe(value: &mut i64, other: i64) -> i64 { *value + other } fn main() -> i64 { let value = 0; const parent: &mut i64 = &mut value; observe(&mut *parent, loop { *parent = 9; break 0; }) }",
        "nll-call-argument-reservation",
        "cannot access `value` while it is mutably borrowed",
    );
}

/// Existing reference arguments are used when the call is invoked, not only
/// when the argument expression is checked.
#[test]
fn existing_reference_arguments_stay_live_until_invocation() {
    assert_compile_error(
        r#"
        fn observe(value: &mut i64, other: i64) -> i64 { *value + other }

        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            observe(reference, if true { value = 2; 0 } else { 0 })
        }
        "#,
        "nll-direct-call-reference-invocation",
        "cannot access `value` while it is mutably borrowed",
    );

    assert_compile_error(
        r#"
        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            const observe: fn(&mut i64, i64) -> i64 =
                fn(value: &mut i64, other: i64) -> i64 { *value + other };
            observe(reference, if true { value = 2; 0 } else { 0 })
        }
        "#,
        "nll-function-value-call-reference-invocation",
        "cannot access `value` while it is mutably borrowed",
    );

    let result = compile_and_run(
        r#"
        fn observe(value: &mut i64) -> i64 { *value }

        fn main() -> i64 {
            let value = 0;
            const reference: &mut i64 = &mut value;
            let seen = observe(reference);
            value = 2;
            seen + value - 2
        }
        "#,
        "nll-completed-call-reference-release",
    );
    assert_eq!(result.status.code(), Some(0));
}

/// Each lambda body is checked as its own region, and a capture is only
/// rejected when a mutable loan is still live at the closure expression.
#[test]
fn lambda_bodies_and_captures_use_their_own_region() {
    let result = compile_and_run(
        r#"
        struct Pair { left: i64, right: i64 }

        fn main() -> i64 {
            let pair = Pair { left: 1, right: 2 };
            const reference: &mut i64 = &mut pair.left;
            *reference = 5;
            const closure: fn() -> i64 = fn() -> i64 { pair.right };
            closure() + pair.left - 7
        }
        "#,
        "nll-capture-after-last-use",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            const closure: fn() -> i64 = fn() -> i64 {
                let value = 0;
                const reference: &mut i64 = &mut value;
                *reference = 3;
                value = 4;
                value - 4
            };
            closure()
        }
        "#,
        "nll-lambda-local-region",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "struct Pair { left: i64, right: i64 } fn main() -> i64 { let pair = Pair { left: 1, right: 2 }; const reference: &mut i64 = &mut pair.left; let closure = fn() -> i64 { pair.right }; closure() + *reference }",
        "nll-capture-while-live",
        "cannot capture `pair` while it is mutably borrowed",
    );
}

/// Raw pointers participate in the same overlap rules, so a shared loan that is
/// still live blocks `&raw mut` while a dead one does not.
#[test]
fn raw_address_taking_respects_loan_liveness() {
    let result = compile_and_run(
        "fn main() -> i64 { let value = 1; const reference: &i64 = &value; let seen = *reference; const pointer: *mut i64 = &raw mut value; *pointer = 2; seen + value - 3 }",
        "nll-raw-address-after-use",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "fn main() -> i64 { let value = 1; const reference: &i64 = &value; const pointer: *mut i64 = &raw mut value; *reference }",
        "nll-raw-address-while-live",
        "cannot take a mutable raw pointer to `value` while it is borrowed",
    );
}
