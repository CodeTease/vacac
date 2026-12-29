use crate::common::*;

#[test]
fn generic_function_type_inference_reads_global_constants() {
    let result = compile_and_run(
        r#"
const VALUE = 42;
fn identity<T>(value: T) -> T { value }
fn main() -> i64 { identity::<i64>(VALUE) - 42 }
"#,
        "generics-global-inference",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_functions_infer_types_and_specialize_independently() {
    let result = compile_and_run(
        r#"
        fn identity<T>(value: T) -> T { value }
        fn main() -> i64 {
            let integer = identity(42);
            let text = identity::<str>("generic");
            println(text);
            integer - 42
        }
        "#,
        "generics-functions-inference",
    );
    assert_eq!(result.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&result.stdout), "generic\n");
}

#[test]
fn generic_structs_can_be_constructed_nested_and_passed_to_functions() {
    let result = compile_and_run(
        r#"
        struct Box<T> { value: T }
        struct Pair<L, R> { left: L, right: R }
        fn unbox<T>(value: Box<T>) -> T { value.value }
        fn main() -> i64 {
            let nested = Pair<i64, Box<str>> {
                left: 42,
                right: Box<str> { value: "nested" },
            };
            println(unbox(nested.right));
            nested.left - 42
        }
        "#,
        "generics-structs-nested",
    );
    assert_eq!(result.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&result.stdout), "nested\n");
}

#[test]
fn generic_struct_literal_lookahead_stops_at_expression_boundaries() {
    let result = compile_and_run(
        r#"
        struct X { value: i64 }
        fn main() -> i64 {
            let X = 1;
            let ok = X < 5;
            match ok {
                true => { 0 },
                false => { 1 },
            }
        }
        "#,
        "generics-struct-lookahead-boundary",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_functions_can_construct_and_return_specialized_structs() {
    let result = compile_and_run(
        r#"
        struct Box<T> { value: T }
        fn make<T>(value: T) -> Box<T> {
            Box<T> { value: value }
        }
        fn main() -> i64 {
            let boxed = make(42);
            boxed.value - 42
        }
        "#,
        "generics-return-struct",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_structs_can_be_used_in_enum_payloads() {
    let result = compile_and_run(
        r#"
        struct Box<T> { value: T }
        enum Wrapped { Value(Box<i64>) }
        fn main() -> i64 {
            match Wrapped::Value(Box<i64> { value: 42 }) {
                Wrapped::Value(boxed) => { boxed.value - 42 },
            }
        }
        "#,
        "generics-enum-payload",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn expected_enum_payloads_use_specialized_formal_types() {
    let result = compile_and_run(
        r#"
struct Box<T> { value: T }
enum Maybe<T> { Some(T), None }
const VALUE: Box<i64> = Box<i64> { value: 42 };
fn main() -> i64 {
    let maybe: Maybe<Box<i64>> = Maybe::Some(VALUE);
    match maybe {
        Maybe::Some(boxed) => { boxed.value - 42 },
        Maybe::None => { 1 },
    }
}
"#,
        "generics-specialized-enum-payload",
    );
    assert_eq!(result.status.code(), Some(0));

    assert_compile_error(
        "struct Box<T> { value: T } enum Maybe<T> { Some(T), None } fn main() -> i64 { let maybe: Maybe<Box<i64>> = Maybe::Some(Box<bool> { value: true }); 0 }",
        "generics-conflicting-specialized-enum-payload",
        "expected `Box::<i64>`",
    );
}

#[test]
fn match_patterns_keep_their_enum_when_specializing_the_scrutinee() {
    assert_compile_error(
        r#"
        enum Box<T> { Some(T), None }
        enum Other { A }
        fn first<T>(value: Box<T>) -> i64 {
            match value {
                Other::A => { 0 },
                Box::Some(_) => { 1 },
                Box::None => { 0 },
            }
        }
        fn main() -> i64 { first(Box::Some(7)) - 1 }
        "#,
        "generics-match-pattern-enum-mismatch",
        "match pattern uses enum `Other`, expected `Box::<i64>`",
    );
}

#[test]
fn generic_inference_uses_enum_payload_bindings() {
    let result = compile_and_run(
        r#"
        enum Maybe { Some(i64), None }
        fn identity<T>(value: T) -> T { value }
        fn main() -> i64 {
            match Maybe::Some(42) {
                Maybe::Some(value) => { identity(value) - 42 },
                Maybe::None => { 1 },
            }
        }
        "#,
        "generics-match-payload-binding",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_inference_reads_match_arm_statements_and_value_loop_scrutinees() {
    let result = compile_and_run(
        r#"
        enum Choice<T> { Some(T), None }
        fn identity<T>(value: T) -> T { value }
        fn unwrap_or<T>(value: T, fallback: T) -> T {
            match loop { break Choice::Some(value); } {
                Choice::Some(inner) => {
                    let inner = identity(inner);
                    inner
                },
                Choice::None => { fallback },
            }
        }
        fn main() -> i64 {
            identity(match 40 {
                number => {
                    let number = number + 2;
                    number
                },
            }) + unwrap_or(0, 1) - 42
        }
        "#,
        "generics-match-statements-loop",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_functions_can_call_themselves_after_specialization() {
    let result = compile_and_run(
        r#"
        fn countdown<T>(value: T) -> T {
            if false { countdown::<T>(value) } else { value }
        }
        fn main() -> i64 { countdown(42) - 42 }
        "#,
        "generics-recursion",
    );
    assert_eq!(result.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&result.stdout).is_empty());
}

#[test]
fn generic_functions_infer_types_inside_arrays_vectors_and_nested_calls() {
    let result = compile_and_run(
        r#"
        fn first<T>(values: Vec<T>) -> T { values[0] }
        fn head<T>(values: [T; 2]) -> T { values[0] }
        fn identity<T>(value: T) -> T { value }
        fn main() -> i64 {
            let values: Vec<i64> = vec_new();
            vec_push(values, 42);
            first(values) - head([identity(42), 0])
        }
        "#,
        "generics-vectors-arrays",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_inference_requires_all_type_parameters_to_be_determined() {
    assert_compile_error(
        "fn make<T>() -> i64 { 1 } fn main() -> i64 { make() }",
        "generics-inference-missing",
        "cannot infer generic type parameter `T`",
    );
}

#[test]
fn generic_type_arguments_are_checked() {
    assert_compile_error(
        "fn identity<T>(value: T) -> T { value } fn main() -> i64 { identity::<bool>(1) }",
        "generics-argument-mismatch",
        "explicit type argument `bool` conflicts with inferred type `i64`",
    );
}

#[test]
fn generic_structs_reject_missing_or_extra_type_arguments() {
    assert_compile_error(
        "struct Box<T> { value: T } fn main() -> i64 { let value: Box = Box { value: 1 }; value.value - 1 }",
        "generics-struct-missing-arguments",
        "generic struct `Box` requires explicit type arguments",
    );
    assert_compile_error(
        "struct Box<T> { value: T } fn main() -> i64 { let value = Box<i64, bool> { value: 1 }; 0 }",
        "generics-struct-extra-arguments",
        "generic struct `Box` expects 1 type argument(s), got 2",
    );
}

#[test]
fn generic_struct_templates_are_validated_even_when_unused() {
    assert_compile_error(
        "struct Broken<T> { value: Missing } fn main() -> i64 { 0 }",
        "generics-invalid-unused-struct",
        "unknown type `Missing`",
    );
    assert_compile_error(
        "fn broken<T>(value: U) -> i64 { 0 } fn main() -> i64 { 0 }",
        "generics-invalid-unused-function",
        "unknown type `U`",
    );
}

#[test]
fn expanding_generic_recursion_is_stopped_by_the_specialization_limit() {
    assert_compile_error(
        "fn grow<T>(value: T) -> i64 { let next: Vec<T> = vec_new(); grow::<Vec<T>>(next) } fn main() -> i64 { grow(1) }",
        "generics-specialization-limit",
        "generic specialization exceeded the limit of 512",
    );
}

#[test]
fn generic_calls_inside_lambdas_see_captured_locals() {
    let result = compile_and_run(
        r#"
        fn identity<T>(value: T) -> T { value }
        fn main() -> i64 {
            let outer = 40;
            let f: fn() -> i64 = fn() -> i64 {
                let inner: fn() -> i64 = fn() -> i64 { identity(outer) };
                inner() + 2
            };
            f() - 42
        }
        "#,
        "generics-lambda-capture-inference",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn expected_if_branches_keep_independent_binding_scopes() {
    let result = compile_and_run(
        r#"
fn identity<T>(value: T) -> T { value }
fn main() -> i64 {
    let value = 42;
    let result: i64 = if false {
        let value = true;
        0
    } else {
        identity(value)
    };
    result - 42
}
"#,
        "generics-expected-if-scope",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn inferred_if_branches_keep_local_binding_scopes() {
    let result = compile_and_run(
        r#"
fn identity<T>(value: T) -> T { value }
fn main() -> i64 {
    let value = 42;
    let flag = if true {
        let value = true;
        value
    } else {
        false
    };
    let other = identity(flag);
    if other { 0 } else { 1 }
}
"#,
        "generics-if-scope",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_constructors_and_patterns_follow_function_value_types() {
    let result = compile_and_run(
        r#"
        fn main() -> i64 {
            let annotated: fn() -> Result<i64, str> = fn() -> Result<i64, str> { Result::Ok(42) };
            let inferred = fn() -> Result<i64, str> { Result::Ok(42) };
            let direct = match annotated() {
                Result::Ok(value) => { value - 42 },
                Result::Err(_) => { 1 },
            };
            let stored = inferred();
            let matched = match stored {
                Result::Ok(value) => { value - 42 },
                Result::Err(_) => { 1 },
            };
            direct + matched
        }
        "#,
        "generics-function-value-enums",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_unification_ignores_reference_lifetime_names() {
    let result = compile_and_run(
        r#"
        fn same<T>(left: T, right: T) -> i64 { 0 }
        fn pick<'a, 'b>(left: &'a i64, right: &'b i64) -> i64 {
            same(left, right) + same::<&i64>(left, right)
        }
        fn main() -> i64 {
            const LEFT: i64 = 1;
            const RIGHT: i64 = 2;
            pick(&LEFT, &RIGHT)
        }
        "#,
        "generics-unification-ignores-lifetime-names",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn generic_unification_ignores_lifetime_arguments_of_applied_types() {
    let result = compile_and_run(
        r#"
        struct Span<'a> { reference: &'a i64 }
        fn same<T>(left: T, right: T) -> i64 { 0 }
        fn pick<'a, 'b>(left: Span<'a>, right: Span<'b>) -> i64 { same(left, right) }
        fn main() -> i64 {
            const BASE: i64 = 42;
            pick(Span { reference: &BASE }, Span { reference: &BASE })
        }
        "#,
        "generics-unification-ignores-applied-lifetimes",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn trait_impl_matches_lifetime_applied_use_site() {
    let result = compile_and_run(
        r#"
        struct View<'a> { reference: &'a i64 }
        trait Tag { fn tag(value: Self) -> i64; }
        impl Tag for View { fn tag(value: View) -> i64 { *value.reference } }
        const BASE: i64 = 42;
        fn main() -> i64 {
            let view: View<'static> = View { reference: &BASE };
            <View<'static> as Tag>::tag(view) - 42
        }
        "#,
        "generics-impl-matches-lifetime-applied-use-site",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn contextual_expected_type_supplies_arguments_for_lifetime_parameterized_struct() {
    let result = compile_and_run(
        r#"
        struct Pair<'a, T> { value: T, reference: &'a i64 }
        fn main() -> i64 {
            const BASE: i64 = 42;
            let pair: Pair<'static, i64> = Pair { value: 1, reference: &BASE };
            pair.value - 1
        }
        "#,
        "generics-expected-type-lifetime-struct",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn contextual_expected_type_supplies_arguments_for_lifetime_parameterized_enum() {
    let result = compile_and_run(
        r#"
        enum Wrap<'a, T> { A(T, &'a i64), B }
        fn main() -> i64 {
            let wrap: Wrap<'static, i64> = Wrap::B;
            let text: Wrap<'static, str> = Wrap::B;
            0
        }
        "#,
        "generics-expected-type-lifetime-enum",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn reserved_runtime_names_reject_generic_functions() {
    for name in ["vaca_vec_reserve", "vaca_vec_truncate"] {
        assert_compile_error(
            &format!("fn {name}<T>(x: T) -> T {{ x }}\nfn main() -> i64 {{ 0 }}\n"),
            &format!("generics-reserved-{name}"),
            &format!("`{name}` is a reserved compiler/runtime name"),
        );
    }
}

#[test]
fn explicit_type_arguments_on_non_call_paths_are_checked_or_rejected() {
    assert_compile_error(
        "fn main() -> i64 { let x: Option<str> = None::<i64>; 0 }",
        "generics-non-call-type-arguments-variant",
        "initializer for `x` has type std::prelude::Option::<i64>, expected std::prelude::Option::<str>",
    );
    assert_compile_error(
        "fn identity<T>(x: T) -> T { x }\nfn main() -> i64 { let f = identity::<i64>; 0 }",
        "generics-non-call-type-arguments-function-value",
        "explicit type arguments are not supported on a value path",
    );
}

#[test]
fn explicit_type_arguments_on_non_generic_enum_variants_are_rejected() {
    assert_compile_error(
        "enum Plain { A }\nfn main() -> i64 { let x = Plain::<i64>::A; 0 }",
        "generics-non-generic-enum-type-arguments-local-enum",
        "is not generic; explicit type arguments are not supported",
    );
}

#[test]
fn lifetime_argument_arity_is_validated_for_aggregate_types() {
    assert_compile_error(
        "struct S { x: i64 }\nfn main() -> i64 { let s: S<'static, 'static> = S { x: 5 }; s.x - 5 }",
        "generics-lifetime-arity-extra-on-non-generic-struct",
        "expects 0 lifetime argument(s), got 2",
    );
    assert_compile_error(
        "struct Span<'a> { x: &'a i64 }\nfn main() -> i64 { const B: i64 = 5; let s: Span<'static, 'static> = Span { x: &B }; *s.x - 5 }",
        "generics-lifetime-arity-extra-on-lifetime-struct",
        "expects 1 lifetime argument(s), got 2",
    );
    assert_compile_error(
        "struct Pair<'a, 'b> { x: i64 }\nfn main() -> i64 { let p: Pair<'static> = Pair { x: 1 }; p.x - 1 }",
        "generics-lifetime-arity-missing-on-all-lifetime-struct",
        "expects 2 lifetime argument(s), got 1",
    );
    assert_compile_error(
        "struct Pair<'a, T> { value: T }\nfn main() -> i64 { let p: Pair<i64> = Pair { value: 1 }; p.value - 1 }",
        "generics-lifetime-arity-missing-on-mixed-struct",
        "expects 1 lifetime argument(s), got 0",
    );
    assert_compile_error(
        "enum Maybe<'a> { Some(&'a i64), None }\nfn main() -> i64 { let m: Maybe<'static, 'static> = Maybe::None; 0 }",
        "generics-lifetime-arity-extra-on-enum",
        "expects 1 lifetime argument(s), got 2",
    );
    assert_compile_error(
        "enum Maybe<'a, 'b> { Some(&'a i64), None }\nfn main() -> i64 { let m: Maybe<'static> = Maybe::None; 0 }",
        "generics-lifetime-arity-missing-on-enum",
        "expects 2 lifetime argument(s), got 1",
    );
    assert_compile_error(
        "struct Pair<'a, T> { value: T }\nfn f<T>(x: Pair<i64>) -> i64 { x.value }\nfn main() -> i64 { 0 }",
        "generics-lifetime-arity-missing-in-generic-function",
        "expects 1 lifetime argument(s), got 0",
    );
    assert_compile_error(
        "struct Pair<'a, T> { value: T }\nfn main() -> i64 { let q = Pair::<i64> { value: 1 }; q.value - 1 }",
        "generics-lifetime-arity-missing-on-constructor-turbofish",
        "expects 1 lifetime argument(s), got 0",
    );
    assert_compile_error(
        "struct Span<'a> { x: &'a i64 }\nfn main() -> i64 { const B: i64 = 5; let arr: [Span<'static, 'static>; 2] = [Span { x: &B }, Span { x: &B }]; 0 }",
        "generics-lifetime-arity-extra-on-array-element",
        "expects 1 lifetime argument(s), got 2",
    );
    assert_compile_error(
        "struct Pair<'a, T> { value: T }\nfn main() -> i64 { let p: Pair<'static, i64> = Pair::<i64> { value: 1 }; p.value - 1 }",
        "generics-lifetime-arity-missing-turbofish-with-expected-struct",
        "expects 1 lifetime argument(s), got 0",
    );
    assert_compile_error(
        "enum Wrap<'a, T> { A(T), B }\nfn main() -> i64 { let w = Wrap::<i64>::B; 0 }",
        "generics-lifetime-arity-missing-enum-variant-turbofish",
        "expects 1 lifetime argument(s), got 0",
    );
    assert_compile_error(
        "enum Wrap<'a, T> { A(T), B }\nfn main() -> i64 { const b: i64 = 1; let w: Wrap<'static, i64> = Wrap::<i64>::A(1); 0 }",
        "generics-lifetime-arity-missing-enum-variant-turbofish-with-expected",
        "expects 1 lifetime argument(s), got 0",
    );
    assert_compile_error(
        "struct Span<'a> { x: &'a i64 }\nstruct Holder<T> { s: Span<'static, 'static>, v: T }\nfn main() -> i64 { 0 }",
        "generics-lifetime-arity-extra-lifetime-only-in-generic-struct-field",
        "expects 1 lifetime argument(s), got 2",
    );
    assert_compile_error(
        "struct Span<'a> { x: &'a i64 }\nfn f<T>(s: Span<'static, 'static>) -> i64 { 0 }\nfn main() -> i64 { f::<i64>(0); 0 }",
        "generics-lifetime-arity-extra-lifetime-only-generic-function-param",
        "expects 1 lifetime argument(s), got 2",
    );
    assert_compile_error(
        "enum Maybe<'a> { Some(&'a i64), None }\nfn f<T>(s: Maybe<'static, 'static>) -> i64 { 0 }\nfn main() -> i64 { f::<i64>(Maybe::None); 0 }",
        "generics-lifetime-arity-extra-lifetime-only-enum-generic-function-param",
        "expects 1 lifetime argument(s), got 2",
    );
}
