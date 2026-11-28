use crate::common::*;

#[test]
fn option_constructors_patterns_and_question_mark_work() {
    let result = compile_and_run(
        r#"
        fn maybe(flag: bool) -> Option<i64> {
            if flag { Some(41) } else { None }
        }
        fn increment(flag: bool) -> Option<i64> {
            let value = maybe(flag)?;
            Some(value + 1)
        }
        fn main() -> i64 {
            let success = match increment(true) {
                Some(value) => { value - 42 },
                None => { 1 },
            };
            let missing = match increment(false) {
                Some(_) => { 1 },
                None => { 0 },
            };
            let explicit: Option<i64> = Option::None;
            let explicit_match = match explicit {
                Option::Some(_) => { 1 },
                Option::None => { 0 },
            };
            success + missing + explicit_match
        }
        "#,
        "prelude-option",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn option_question_mark_requires_an_option_return_type() {
    assert_compile_error(
        "fn value() -> Option<i64> { Some(1) } fn main() -> i64 { value()? }",
        "prelude-option-try-return",
        "postfix `?` on `Option<T>` can only be used in a function returning `Option<U>`",
    );
    assert_compile_error(
        "enum Lookalike { Some(i64), None } fn value() -> Lookalike { Lookalike::Some(1) } fn main() -> i64 { value()? }",
        "prelude-lookalike-try",
        "postfix `?` requires the built-in `Option<T>` or `Result<T, E>` type",
    );
}

#[test]
fn qualified_prelude_variants_keep_explicit_type_arguments_when_option_is_imported() {
    let result = compile_and_run(
        r#"
        use std::prelude::Option;

        fn main() -> i64 {
            let direct = Option::<i64>::None;
            let qualified = std::prelude::Option::<i64>::None;
            let a = match direct {
                Option::Some(value) => { value },
                Option::None => { 0 },
            };
            let b = match qualified {
                std::prelude::Option::Some(value) => { value },
                std::prelude::Option::None => { 0 },
            };
            a + b
        }
        "#,
        "prelude-option-import-type-arguments",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn user_types_shadow_the_prelude_names() {
    let result = compile_and_run(
        r#"
        enum Option<T> { Yes(T), No }
        enum Result<T, E> { Fine(T), Bad(E) }
        fn main() -> i64 {
            let option_value: Option<i64> = Option::Yes(40);
            let result_value: Result<i64, bool> = Result::Fine(2);
            let a = match option_value {
                Option::Yes(value) => { value },
                Option::No => { 0 },
            };
            let b = match result_value {
                Result::Fine(value) => { value },
                Result::Bad(_) => { 0 },
            };
            a + b - 42
        }
        "#,
        "prelude-shadowing",
    );
    assert_eq!(result.status.code(), Some(0));
}
