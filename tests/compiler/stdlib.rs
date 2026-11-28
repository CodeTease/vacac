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
        use std::str::str_len;

        fn main() -> i64 {
            str_len("vaca") - 4
        }
        "#,
        "stdlib-str-path",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn string_helpers_validate_ranges_and_convert_integers() {
    let result = compile_and_run(
        r#"
        use std::str::{compare, concat, ends_with, find, parse_i64, slice, starts_with, str_len, to_string};

        fn main() -> i64 {
            let text = concat("héllo ", "world");
            let part = match slice(text, 1, 3) { Some(value) => { value }, None => { "?" } };
            let invalid = match slice(text, 2, 3) { Some(_) => { 1 }, None => { 0 } };
            let missing = match find(text, "absent", 0) { Some(_) => { 1 }, None => { 0 } };
            let min = match parse_i64("-9223372036854775808") { Some(value) => { value }, None => { 1 } };
            let too_large = match parse_i64("9223372036854775808") { Some(_) => { 1 }, None => { 0 } };
            let trailing = match parse_i64("12x") { Some(_) => { 1 }, None => { 0 } };
            let spaced = match parse_i64(" 1") { Some(_) => { 1 }, None => { 0 } };
            if part != "é" { return 1; }
            if compare("a", "b") != -1 { return 1; }
            if !starts_with(text, "hé") || !ends_with(text, "world") { return 1; }
            print_i64(str_len(text));
            println(to_string(min));
            invalid + missing + too_large + trailing + spaced
        }
        "#,
        "stdlib-string-helpers",
    );
    assert_eq!(result.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&result.stdout),
        "12\n-9223372036854775808\n"
    );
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
