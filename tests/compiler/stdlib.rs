use crate::common::*;

#[test]
fn embedded_std_modules_support_grouped_imports_and_aliases() {
    let result = compile_and_run(
        r#"
        use std::math::{abs, max as largest};
        use std::math::{min,};

        fn main() -> i64 {
            abs(-40) + largest(1, 2) + min(3, 4) - 44
        }
        "#,
        "stdlib-grouped-imports",
    );
    assert_eq!(result.status.code(), Some(1));
}

#[test]
fn std_str_module_path_is_usable() {
    let result = compile_and_run(
        r#"
        use std::str::strings_placeholder;

        fn main() -> i64 {
            strings_placeholder()
        }
        "#,
        "stdlib-str-path",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn the_std_namespace_is_reserved() {
    assert_compile_error(
        "mod std;\nfn main() -> i64 { 0 }",
        "stdlib-reserved-module",
        "the `std` module namespace is reserved for the standard library",
    );
    assert_compile_error(
        "use std::math::missing;\nfn main() -> i64 { 0 }",
        "stdlib-missing-member",
        "no module or declaration has that path",
    );
}
