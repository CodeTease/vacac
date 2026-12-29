use crate::common::*;

fn vaca_string_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ => escaped.push(character),
        }
    }
    escaped
}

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

    let result = compile_and_run(
        r#"
        use std::{str};

        fn main() -> i64 {
            str::str_len("vaca") - 4
        }
        "#,
        "stdlib-str-module-import",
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
fn string_text_helpers_cover_trim_split_join_replace_and_unicode() {
    let result = compile_and_run(
        r#"
        use std::str::{char_count, find_all, is_empty, join, parse_bool, repeat, replace, reverse, rfind, split, split_whitespace, strip_prefix, strip_suffix, to_ascii_lower, to_ascii_upper, trim, trim_end, trim_start};

        fn main() -> i64 {
            if trim("  hi \n") != "hi" { return 1; }
            if trim_start("  hi ") != "hi " { return 2; }
            if trim_end(" hi  ") != " hi" { return 3; }
            if !is_empty("") || is_empty("x") { return 4; }
            let pref = match strip_prefix("hello", "he") { Some(v) => { v }, None => { "?" } };
            let suff = match strip_suffix("hello", "lo") { Some(v) => { v }, None => { "?" } };
            if pref != "llo" || suff != "hel" { return 5; }
            if match strip_prefix("hello", "xx") { Some(_) => { true }, None => { false } } { return 6; }
            let parts = split("a,b,c", ",");
            if len(parts) != 3 || parts[0] != "a" || parts[1] != "b" || parts[2] != "c" { return 7; }
            let chars = split("hé", "");
            if len(chars) != 2 || chars[0] != "h" || chars[1] != "é" { return 8; }
            let words = split_whitespace("  a\tb\n c ");
            if len(words) != 3 || words[0] != "a" || words[2] != "c" { return 9; }
            if join(words, "-") != "a-b-c" { return 10; }
            if replace("a-b-a", "a", "x") != "x-b-x" { return 11; }
            let last = match rfind("abcabc", "bc") { Some(v) => { v }, None => { -1 } };
            if last != 4 { return 12; }
            let all = find_all("aaaa", "aa");
            if len(all) != 2 || all[0] != 0 || all[1] != 2 { return 13; }
            let rep = match repeat("ab", 3) { Some(v) => { v }, None => { "" } };
            if rep != "ababab" { return 14; }
            if match repeat("x", -1) { Some(_) => { true }, None => { false } } { return 15; }
            if to_ascii_upper("héllo") != "HéLLO" { return 16; }
            if to_ascii_lower("HÉLLO") != "hÉllo" { return 17; }
            if reverse("héllo") != "olléh" { return 18; }
            if char_count("héllo") != 5 { return 19; }
            let parsed_true = parse_bool("true");
            let parsed_false = parse_bool("false");
            if match parsed_true { Some(value) => { !value }, None => { true } } { return 20; }
            if match parsed_false { Some(value) => { value }, None => { true } } { return 21; }
            if match parse_bool("TRUE") { Some(_) => { true }, None => { false } } { return 22; }
            0
        }
        "#,
        "stdlib-string-text-helpers",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn vector_helpers_mutate_grow_shrink_and_sort() {
    let result = compile_and_run(
        r#"
        use std::vec::{vec_clear, vec_get, vec_insert, vec_pop, vec_remove, vec_set, vec_sort_by};

        fn descending(left: i64, right: i64) -> i64 { right - left }

        fn main() -> i64 {
            let values: Vec<i64> = vec_new();
            vec_push(values, 30);
            vec_push(values, 10);
            vec_push(values, 20);
            if !vec_set(values, 1, 15) { return 1; }
            if vec_set(values, 9, 0) { return 2; }
            if !vec_insert(values, 3, 99) { return 3; }
            if vec_insert(values, 9, 1) { return 4; }
            let removed = match vec_remove(values, 0) { Some(value) => { value }, None => { -1 } };
            if removed < 0 { return 5; }
            vec_sort_by(values, descending);
            let expected = [99, 20, 15];
            let index = 0;
            for value in values {
                if value != expected[index] { return 6; }
                index = index + 1;
            }
            let popped = match vec_pop(values) { Some(value) => { value }, None => { -1 } };
            if popped < 0 { return 7; }
            let missing = match vec_get(values, 99) { Some(_) => { 1 }, None => { 0 } };
            vec_clear(values);
            if len(values) != 0 { return 8; }
            if !vec_insert(values, 0, 7) { return 9; }
            removed - 30 + popped - 15 + missing + values[0] - 7
        }
        "#,
        "stdlib-vector-helpers",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn vector_helpers_search_extend_clone_fill_and_binary_search() {
    let result = compile_and_run(
        r#"
        use std::vec::{vec_binary_search, vec_clone, vec_contains, vec_extend, vec_fill, vec_first, vec_index_of, vec_is_empty, vec_last, vec_reverse, vec_swap};

        fn main() -> i64 {
            let values: Vec<i64> = vec_new();
            if !vec_is_empty(values) { return 1; }
            vec_push(values, 30);
            vec_push(values, 10);
            vec_push(values, 20);
            if !vec_contains(values, 10) || vec_contains(values, 99) { return 2; }
            let index = match vec_index_of(values, 20) { Some(v) => { v }, None => { -1 } };
            if index != 2 { return 3; }
            vec_reverse(values);
            if values[0] != 20 || values[1] != 10 || values[2] != 30 { return 4; }
            let first = match vec_first(values) { Some(v) => { v }, None => { -1 } };
            let last = match vec_last(values) { Some(v) => { v }, None => { -1 } };
            if first != 20 || last != 30 { return 5; }
            let other: Vec<i64> = vec_new();
            vec_push(other, 40);
            vec_push(other, 50);
            vec_extend(values, other);
            if len(values) != 5 || values[3] != 40 || values[4] != 50 { return 6; }
            let cloned = vec_clone(values);
            if len(cloned) != 5 || cloned[0] != 20 { return 7; }
            vec_push(cloned, 60);
            if len(values) != 5 || len(cloned) != 6 { return 8; }
            vec_fill(cloned, 7);
            if cloned[0] != 7 || cloned[5] != 7 { return 9; }
            let sorted: Vec<i64> = vec_new();
            vec_push(sorted, 1);
            vec_push(sorted, 3);
            vec_push(sorted, 5);
            vec_push(sorted, 7);
            let found = match vec_binary_search(sorted, 5) { Some(v) => { v }, None => { -1 } };
            if found != 2 { return 10; }
            if match vec_binary_search(sorted, 4) { Some(_) => { true }, None => { false } } { return 11; }
            vec_swap(sorted, 0, 3);
            if sorted[0] != 7 || sorted[3] != 1 { return 12; }
            0
        }
        "#,
        "stdlib-vector-more-helpers",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn vector_iteration_observes_shrinks_but_not_appends() {
    let result = compile_and_run(
        r#"
        use std::vec::{vec_clear, vec_pop};

        fn main() -> i64 {
            let values: Vec<i64> = vec_new();
            vec_push(values, 1);
            vec_push(values, 2);
            vec_push(values, 3);
            let visited = 0;
            for value in values {
                visited = visited + 1;
                if value == 2 { vec_pop(values); }
            }
            if visited != 2 { return 1; }

            let appended: Vec<i64> = vec_new();
            vec_push(appended, 10);
            vec_push(appended, 20);
            let appended_visits = 0;
            for value in appended {
                appended_visits = appended_visits + value;
                if value == 10 { vec_push(appended, 1000); }
            }
            if appended_visits != 30 { return 2; }

            let cleared: Vec<i64> = vec_new();
            vec_push(cleared, 1);
            vec_push(cleared, 2);
            vec_push(cleared, 3);
            let clear_visits = 0;
            for _ in cleared {
                clear_visits = clear_visits + 1;
                vec_clear(cleared);
            }
            if clear_visits != 1 { return 3; }
            0
        }
        "#,
        "stdlib-vector-iteration-live-length",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn vector_sorting_handles_empty_and_single_element_vectors() {
    let result = compile_and_run(
        r#"
        use std::vec::{vec_sort_by};

        fn ascending(left: i64, right: i64) -> i64 { left - right }

        fn main() -> i64 {
            let empty: Vec<i64> = vec_new();
            vec_sort_by(empty, ascending);
            let single: Vec<i64> = vec_new();
            vec_push(single, 42);
            vec_sort_by(single, ascending);
            single[0] - 42
        }
        "#,
        "stdlib-vector-sort-empty",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn direct_calls_to_standard_library_intrinsics_are_private() {
    assert_compile_error(
        "fn main() -> i64 {\n    let value = __std_sqrt_f64(4.0);\n    0\n}\n",
        "stdlib-intrinsic-private",
        "function `__std_sqrt_f64` is private",
    );
}

#[test]
fn standard_library_runtime_rejects_c_library_name_collisions() {
    for (name, use_source) in [
        ("fopen", "std::fs::exists(\"x\");"),
        ("access", "std::fs::exists(\"x\");"),
        ("remove", "std::fs::exists(\"x\");"),
        ("rename", "std::fs::exists(\"x\");"),
        ("unlink", "std::fs::exists(\"x\");"),
        ("getcwd", "std::env::var(\"HOME\");"),
    ] {
        assert_compile_error(
            &format!("fn {name}() -> i64 {{ 0 }}\nfn main() -> i64 {{ {use_source} 0 }}\n"),
            "stdlib-libc-name-collision",
            &format!(
                "function `{name}` conflicts with a C library function used by the standard library"
            ),
        );
    }
    // The native runtime is not linked for a program that uses no standard
    // module, so these names are only conditionally reserved.
    let result = compile_and_run(
        "fn remove() -> i64 { 5 }\nfn main() -> i64 { remove() }\n",
        "stdlib-libc-name-without-runtime",
    );
    assert_eq!(result.status.code(), Some(5));
}

#[test]
fn standard_library_rejects_errno_location_name_collisions() {
    for (use_source, label) in [
        (
            "match std::fs::read_dir(\"/tmp\") { Ok(_) => { 0 }, Err(_) => { 1 } }",
            "fs",
        ),
        (
            "match std::env::current_dir() { Ok(_) => { 0 }, Err(_) => { 1 } }",
            "env",
        ),
        ("std::time::sleep_millis(1)", "time"),
    ] {
        assert_compile_error(
            &format!(
                "fn __errno_location() -> i64 {{ 42 }}\nfn main() -> i64 {{ {use_source}; 0 }}\n"
            ),
            &format!("stdlib-errno-location-collision-{label}"),
            "function `__errno_location` conflicts with a C library function used by the standard library",
        );
    }
    assert_compile_error(
        "extern \"C\" fn __errno_location() -> i64;\nfn main() -> i64 { match std::fs::read_dir(\"/tmp\") { Ok(_) => { 0 }, Err(_) => { 1 } } }\n",
        "stdlib-errno-location-extern-collision",
        "extern function `__errno_location` conflicts with a C library function used by the standard library",
    );
}

#[test]
fn precise_gc_runtime_toolchain_symbol_collisions_are_rejected() {
    for source in [
        "fn __fprintf_chk(a: i64, b: i64, c: i64, d: i64) -> i64 { 0 }\nfn main() -> i64 { 0 }\n",
        "fn __stack_chk_fail() -> unit { () }\nfn main() -> i64 { 0 }\n",
    ] {
        let (dir, compile) = run_compiler_with_args(
            source,
            "gc-toolchain-symbol-collision",
            &["--gc=precise", "--check"],
        );
        let stderr = String::from_utf8_lossy(&compile.stderr);
        assert!(!compile.status.success(), "compiler unexpectedly succeeded");
        assert!(
            stderr.contains("conflicts with a C library function used by the precise GC runtime"),
            "expected collision diagnostic, got:\n{stderr}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    let (dir, compile) = run_compiler_with_args(
        "extern \"C\" fn __fprintf_chk(a: i64, b: i64, c: i64, d: i64) -> i64;\nfn main() -> i64 { 0 }\n",
        "gc-toolchain-extern-collision",
        &["--gc=precise", "--check"],
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success(), "compiler unexpectedly succeeded");
    assert!(
        stderr.contains("extern function `__fprintf_chk` conflicts with a C library function used by the precise GC runtime"),
        "expected collision diagnostic, got:\n{stderr}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn standard_library_stack_chk_fail_collision_is_rejected_with_native_stdlib() {
    let source = "use std::fs::read_dir;\nfn __stack_chk_fail() -> unit { () }\nfn main() -> i64 { match read_dir(\"/tmp\") { Ok(_) => { 0 }, Err(_) => { 1 } } }\n";
    let (dir, compile) = run_compiler_with_args(
        source,
        "stdlib-stack-chk-fail-collision",
        &["--gc=off", "--check"],
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success(), "compiler unexpectedly succeeded");
    assert!(
        stderr.contains(
            "function `__stack_chk_fail` conflicts with a C library function used by the standard library"
        ),
        "expected collision diagnostic, got:\n{stderr}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn standard_library_math_rejects_pow_library_name_collisions() {
    assert_compile_error(
        "use std::math::sqrt;\nfn pow(base: f64, exponent: f64) -> f64 { base + exponent }\nfn main() -> i64 { if sqrt(4.0) == 2.0 { 0 } else { 1 } }\n",
        "stdlib-math-libc-name-collision",
        "function `pow` conflicts with a C library function used by the standard library",
    );
}

#[test]
fn standard_library_math_rejects_rounding_library_name_collisions() {
    for (name, signature) in [
        ("floor", "value: f64"),
        ("ceil", "value: f64"),
        ("round", "value: f64"),
        ("trunc", "value: f64"),
    ] {
        assert_compile_error(
            &format!(
                "use std::math::sqrt;\nfn {name}({signature}) -> f64 {{ value }}\nfn main() -> i64 {{ if sqrt(4.0) == 2.0 {{ 0 }} else {{ 1 }} }}\n"
            ),
            "stdlib-math-rounding-libc-name-collision",
            &format!(
                "function `{name}` conflicts with a C library function used by the standard library"
            ),
        );
    }
}

#[test]
fn math_helpers_wrap_llvm_floating_point_intrinsics() {
    let result = compile_and_run(
        r#"
        use std::math::{abs, abs_f32, abs_f64, ceil, floor, max, max_f32, min, min_f64, pow, pow_f32, round, sqrt, sqrt_f32, trunc};

        fn main() -> i64 {
            if sqrt(81.0) != 9.0 { return 1; }
            if sqrt_f32(16.0f32) != 4.0f32 { return 2; }
            if pow(2.0, 10.0) != 1024.0 { return 3; }
            if pow_f32(2.0f32, 3.0f32) != 8.0f32 { return 4; }
            if floor(2.9) != 2.0 { return 5; }
            if ceil(2.1) != 3.0 { return 6; }
            if round(2.5) != 3.0 { return 7; }
            if trunc(-2.9) != -2.0 { return 8; }
            if abs(-3) != 3 { return 9; }
            if abs_f64(-3.5) != 3.5 { return 10; }
            if abs_f32(-3.5f32) != 3.5f32 { return 11; }
            if min(-2, 5) != -2 { return 12; }
            if max(-2, 5) != 5 { return 13; }
            if min_f64(-2.0, 5.0) != -2.0 { return 14; }
            if max_f32(-2.0f32, 5.0f32) != 5.0f32 { return 15; }
            0
        }
        "#,
        "stdlib-math",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn option_and_result_helpers_cover_common_flows() {
    let result = compile_and_run(
        r#"
        use std::option::{option_is_some, option_map, option_ok_or, option_unwrap_or};
        use std::result::{result_is_ok, result_unwrap_or};

        fn main() -> i64 {
            let nothing: Option<i64> = None;
            if !option_is_some(Some(1)) || option_is_some(nothing) { return 1; }
            if option_unwrap_or(Some(3), 9) != 3 { return 2; }
            if option_unwrap_or(nothing, 9) != 9 { return 3; }
            let mapped = option_map(Some(4), fn(value: i64) -> i64 { value + 1 });
            if option_unwrap_or(mapped, 0) != 5 { return 4; }
            let mapped_none = option_map(nothing, fn(value: i64) -> i64 { value + 1 });
            if option_is_some(mapped_none) { return 5; }
            let ok = option_ok_or(Some(7), "missing");
            if !result_is_ok(ok) { return 6; }
            if result_unwrap_or(ok, 0) != 7 { return 7; }
            let bad = option_ok_or(nothing, "missing");
            if result_is_ok(bad) { return 8; }
            if result_unwrap_or(bad, 11) != 11 { return 9; }
            0
        }
        "#,
        "stdlib-option-result",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn math_integer_helpers_and_constants_work() {
    let result = compile_and_run(
        r#"
        use std::math::{E, I64_MAX, I64_MIN, PI, clamp, div_euclid, gcd, is_even, lcm, pow_i64, rem_euclid, sign};

        fn main() -> i64 {
            if gcd(48, 18) != 6 || gcd(-48, 18) != 6 || gcd(0, 0) != 0 { return 1; }
            if lcm(4, 6) != 12 || lcm(-4, 6) != 12 || lcm(0, 6) != 0 { return 2; }
            if clamp(5, 1, 3) != 3 || clamp(-1, 1, 3) != 1 || clamp(2, 1, 3) != 2 { return 3; }
            if sign(-5) != -1 || sign(0) != 0 || sign(5) != 1 { return 4; }
            if !is_even(4) || is_even(5) { return 5; }
            if div_euclid(-7, 3) != -3 || rem_euclid(-7, 3) != 2 { return 6; }
            if div_euclid(7, -3) != -2 || rem_euclid(7, -3) != 1 { return 7; }
            if pow_i64(2, 10) != 1024 || pow_i64(0, 0) != 1 { return 8; }
            if I64_MIN + I64_MAX + 1 != 0 { return 9; }
            if PI < 3.14 || PI > 3.15 { return 10; }
            if E < 2.71 || E > 2.72 { return 11; }
            if pow_i64(0, I64_MAX) != 0 || pow_i64(1, I64_MAX) != 1 { return 12; }
            if pow_i64(-1, I64_MAX) != -1 || pow_i64(-1, I64_MAX - 1) != 1 { return 13; }
            0
        }
        "#,
        "stdlib-math-integers",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn math_gcd_handles_extreme_signed_values() {
    let result = compile_and_run(
        r#"
        use std::math::{I64_MIN, gcd};

        fn main() -> i64 {
            if gcd(I64_MIN, 1) != 1 || gcd(I64_MIN, -1) != 1 { return 1; }
            if gcd(I64_MIN, 2) != 2 || gcd(I64_MIN, 4) != 4 { return 2; }
            if gcd(I64_MIN, 3) != 1 || gcd(-1, I64_MIN) != 1 { return 3; }
            if gcd(0, 7) != 7 || gcd(7, 0) != 7 || gcd(0, 0) != 0 { return 4; }
            0
        }
        "#,
        "stdlib-math-gcd-extremes",
    );
    assert_eq!(result.status.code(), Some(0));

    for expression in ["gcd(I64_MIN, 0)", "gcd(I64_MIN, I64_MIN)"] {
        let result = compile_and_run(
            &format!(
                "use std::math::{{I64_MIN, gcd}};\nfn main() -> i64 {{ let value = {expression}; 0 }}\n"
            ),
            "stdlib-math-gcd-overflow",
        );
        assert_eq!(result.status.code(), Some(1), "{expression}");
    }
}

#[test]
fn math_invalid_clamp_and_negative_exponent_trap() {
    for (expression, label) in [("clamp(0, 5, 1)", "clamp"), ("pow_i64(2, -1)", "pow")] {
        let result = compile_and_run(
            &format!(
                "use std::math::{{{}}};\nfn main() -> i64 {{ let value = {expression}; 0 }}\n",
                if label == "clamp" { "clamp" } else { "pow_i64" }
            ),
            &format!("stdlib-math-trap-{label}"),
        );
        assert_eq!(result.status.code(), Some(1), "{label}");
    }
}

#[test]
fn math_float_transcendentals_and_special_operations_work() {
    let result = compile_and_run(
        r#"
        use std::math::{abs_f64, abs_f32, atan2, atan2_f32, copysign, copysign_f32, cos, cos_f32, exp, exp_f32, hypot, hypot_f32, ln, ln_f32, log10, log10_f32, log2, log2_f32, sin, sin_f32, tan, tan_f32};

        fn close(value: f64, expected: f64) -> bool {
            abs_f64(value - expected) <= 1.0e-12
        }

        fn close_f32(value: f32, expected: f32) -> bool {
            abs_f32(value - expected) <= 1.0e-5f32
        }

        fn main() -> i64 {
            if !close(exp(0.0), 1.0) { return 1; }
            if !close(ln(1.0), 0.0) { return 2; }
            if !close(log2(8.0), 3.0) { return 3; }
            if !close(log10(1000.0), 3.0) { return 4; }
            if !close(sin(0.0), 0.0) { return 5; }
            if !close(cos(0.0), 1.0) { return 6; }
            if !close(tan(0.0), 0.0) { return 7; }
            if !close(atan2(1.0, 1.0), 0.7853981633974483) { return 8; }
            if !close(hypot(3.0, 4.0), 5.0) { return 9; }
            if copysign(2.0, -0.0) != -2.0 { return 10; }
            if !close_f32(exp_f32(0.0f32), 1.0f32) { return 11; }
            if !close_f32(ln_f32(1.0f32), 0.0f32) { return 12; }
            if !close_f32(log2_f32(8.0f32), 3.0f32) { return 13; }
            if !close_f32(log10_f32(1000.0f32), 3.0f32) { return 14; }
            if !close_f32(sin_f32(0.0f32), 0.0f32) { return 15; }
            if !close_f32(cos_f32(0.0f32), 1.0f32) { return 16; }
            if !close_f32(tan_f32(0.0f32), 0.0f32) { return 17; }
            if !close_f32(atan2_f32(1.0f32, 1.0f32), 0.7853982f32) { return 18; }
            if !close_f32(hypot_f32(3.0f32, 4.0f32), 5.0f32) { return 19; }
            if copysign_f32(2.0f32, -0.0f32) != -2.0f32 { return 20; }
            let infinity = 1.0 / 0.0;
            let nan = 0.0 / 0.0;
            if hypot(-infinity, 3.0) != infinity { return 21; }
            if hypot(infinity, nan) != infinity || hypot(nan, infinity) != infinity { return 22; }
            if hypot(nan, 0.0) == hypot(nan, 0.0) { return 23; }
            if hypot(0.0, nan) == hypot(0.0, nan) { return 24; }
            let infinity_f32 = 1.0f32 / 0.0f32;
            let nan_f32 = 0.0f32 / 0.0f32;
            if hypot_f32(-infinity_f32, 3.0f32) != infinity_f32 { return 25; }
            if hypot_f32(infinity_f32, nan_f32) != infinity_f32 || hypot_f32(nan_f32, infinity_f32) != infinity_f32 { return 26; }
            if hypot_f32(nan_f32, 0.0f32) == hypot_f32(nan_f32, 0.0f32) { return 27; }
            if hypot_f32(0.0f32, nan_f32) == hypot_f32(0.0f32, nan_f32) { return 28; }
            0
        }
        "#,
        "stdlib-math-floats",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_io_read_line_handles_crlf_blank_lines_eof_and_nul() {
    let result = compile_and_run_with_stdin(
        r#"
        use std::io::{read_line, IoError};

        fn next(line: Result<Option<str>, IoError>) -> str {
            match line {
                Ok(Some(value)) => { value },
                Ok(None) => { "<eof>" },
                Err(_) => { "<error>" },
            }
        }

        fn main() -> i64 {
            println(next(read_line()));
            println(next(read_line()));
            println(next(read_line()));
            println(next(read_line()));
            0
        }
        "#,
        "stdlib-read-line",
        b"first\r\n\r\nlast",
    );
    assert_eq!(result.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&result.stdout),
        "first\n\nlast\n<eof>\n"
    );

    let result = compile_and_run_with_stdin(
        r#"
        use std::io::{read_line, IoError};

        fn main() -> i64 {
            let invalid = match read_line() {
                Ok(_) => { false },
                Err(IoError::InvalidText) => { true },
                Err(_) => { false },
            };
            if !invalid { return 1; }
            match read_line() {
                Ok(Some(value)) => { if value == "next" { 0 } else { 2 } },
                _ => { 3 },
            }
        }
        "#,
        "stdlib-read-line-nul",
        b"a\0b\nnext",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_env_exposes_variables_and_current_directory() {
    let expected = std::env::current_dir().unwrap();
    let result = compile_and_run(
        r#"
        use std::env::{current_dir, var};

        fn main() -> i64 {
            let path = var("PATH");
            if match path { Some(_) => { false }, None => { true } } { return 1; }
            let missing = var("VACAC_STDLIB_MISSING_6B0F0F2C");
            if match missing { Some(_) => { true }, None => { false } } { return 2; }
            match current_dir() {
                Ok(value) => { println(value); 0 },
                Err(_) => { 3 },
            }
        }
        "#,
        "stdlib-env-var-current-dir",
    );
    assert_eq!(result.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&result.stdout),
        format!("{}\n", expected.to_string_lossy())
    );
}

#[test]
fn std_env_var_copies_values_away_from_the_environment_buffer() {
    let result = compile_and_run(
        r#"
        extern "C" fn setenv(name: str, value: str, overwrite: i64) -> i64;

        use std::env::var;

        fn main() -> i64 {
            if setenv("VACAC_STDLIB_ENV_COPY", "original", 1) != 0 { return 1; }
            let original = match var("VACAC_STDLIB_ENV_COPY") {
                Some(value) => { value },
                None => { "" },
            };
            if original != "original" { return 2; }
            if setenv("VACAC_STDLIB_ENV_COPY", "changed", 1) != 0 { return 3; }
            if original != "original" { return 4; }
            let changed = match var("VACAC_STDLIB_ENV_COPY") {
                Some(value) => { value },
                None => { "" },
            };
            if changed != "changed" { return 5; }
            0
        }
        "#,
        "stdlib-env-var-copy",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_debug_assertions_and_panic_report_to_stderr() {
    let result = compile_and_run(
        r#"
        use std::debug::{assert, assert_eq};

        fn main() -> i64 {
            assert(true);
            assert_eq(1, 1);
            assert_eq("a", "a");
            0
        }
        "#,
        "stdlib-debug-success",
    );
    assert_eq!(result.status.code(), Some(0));

    let result = compile_and_run(
        "use std::debug::assert_eq;\nfn main() -> i64 { assert_eq(1, 2); 0 }\n",
        "stdlib-debug-failure",
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("assertion failed"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );

    let result = compile_and_run(
        "use std::debug::panic;\nfn main() -> i64 { panic(\"boom\"); 0 }\n",
        "stdlib-debug-panic",
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("panic: boom"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn std_time_and_random_helpers_work() {
    let result = compile_and_run(
        r#"
        use std::random::{next_i64, range};
        use std::time::{monotonic_millis, sleep_millis};

        fn main() -> i64 {
            let first = monotonic_millis();
            let second = monotonic_millis();
            if second < first { return 1; }
            sleep_millis(5);
            if monotonic_millis() - first < 4 { return 2; }
            let index = 0;
            while index < 1000 {
                let value = range(10, 20);
                if value < 10 || value >= 20 { return 3; }
                index = index + 1;
            }
            let low = range(-5, 5);
            if low < -5 || low >= 5 { return 4; }
            let value = next_i64();
            if value == 0 && next_i64() == 0 { return 5; }
            0
        }
        "#,
        "stdlib-time-random",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_random_range_rejects_empty_ranges() {
    let result = compile_and_run(
        "use std::random::range;\nfn main() -> i64 { range(5, 5); 0 }\n",
        "stdlib-random-empty-range",
    );
    assert_eq!(result.status.code(), Some(1));
}

#[test]
fn std_io_reads_all_stdin_and_writes_stderr() {
    let result = compile_and_run_with_stdin(
        r#"
        use std::io::{flush, read_to_string, write_err, IoError};

        fn main() -> i64 {
            if match write_err("stderr-ok") { Ok(_) => { false }, Err(_) => { true } } { return 1; }
            if match flush() { Ok(_) => { false }, Err(_) => { true } } { return 2; }
            match read_to_string() {
                Ok(contents) => { print(contents); 0 },
                Err(IoError::InvalidText) => { 3 },
                Err(_) => { 4 },
            }
        }
        "#,
        "stdlib-io-read-to-string",
        b"first\nsecond\n",
    );
    assert_eq!(result.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&result.stdout), "first\nsecond\n");
    assert_eq!(String::from_utf8_lossy(&result.stderr), "stderr-ok");
}

#[test]
fn std_io_read_to_string_rejects_embedded_nul() {
    let result = compile_and_run_with_stdin(
        r#"
        use std::io::{read_line, read_to_string, IoError};

        fn main() -> i64 {
            let status = match read_to_string() {
                Ok(_) => { 1 },
                Err(IoError::InvalidText) => { 0 },
                Err(_) => { 2 },
            };
            if status != 0 { return status; }
            match read_line() {
                Ok(None) => { 0 },
                _ => { 3 },
            }
        }
        "#,
        "stdlib-io-read-to-string-nul",
        b"a\0b\nnext",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_io_read_to_string_reserves_space_for_the_terminator() {
    let input = vec![b'a'; 4096];
    let result = compile_and_run_with_stdin(
        r#"
        use std::io::read_to_string;
        use std::str::{byte_at, str_len};

        fn main() -> i64 {
            let contents = match read_to_string() {
                Ok(value) => { value },
                Err(_) => { "" },
            };
            if str_len(contents) != 4096 { return 1; }
            let index = 0;
            while index < 4096 {
                if byte_at(contents, index) != 97 { return 3; }
                index = index + 1;
            }
            0
        }
        "#,
        "stdlib-io-read-to-string-capacity",
        &input,
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_str_byte_intrinsic_takes_the_caller_supplied_length() {
    let source = r#"
        use std::str::{byte_at, byte_at_len, str_len};

        fn main() -> i64 {
            const value = "hé";
            const length = str_len(value);
            if byte_at_len(value, 1, length) != byte_at(value, 1) { return 1; }
            if byte_at_len(value, 2, length) != 169 { return 2; }
            0
        }
    "#;
    let run = compile_and_run(source, "stdlib-str-byte-length-run");
    assert_eq!(run.status.code(), Some(0), "{run:?}");

    let (directory, result) = run_compiler_with_args(
        source,
        "stdlib-str-byte-length",
        &["-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(result.status.success(), "{result:?}");
    let ir = std::fs::read_to_string(directory.join("module.ll")).unwrap();
    std::fs::remove_dir_all(directory).unwrap();
    let body_start = ir
        .lines()
        .position(|line| line.starts_with("define ") && line.contains("@vaca_std_str_byte("))
        .expect("missing vaca_std_str_byte");
    let body = ir
        .lines()
        .skip(body_start)
        .take_while(|line| *line != "}")
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!body.contains("@strlen"), "{body}");
}

#[test]
fn std_str_byte_at_len_does_not_trust_an_inflated_length() {
    let result = compile_and_run(
        r#"
        use std::str::byte_at_len;

        fn main() -> i64 {
            const value = "abc";
            if byte_at_len(value, 1, 1000) != 98 { return 2; }
            byte_at_len(value, 100, 1000);
            0
        }
        "#,
        "stdlib-str-byte-length-oob",
    );
    assert_eq!(result.status.code(), Some(1), "{result:?}");
}

#[test]
fn std_fs_reads_writes_and_reports_text_errors() {
    let directory = std::env::temp_dir().join(format!(
        "vacac-stdlib-fs-{}-{}",
        std::process::id(),
        "read-write"
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("data.txt");
    let invalid_path = directory.join("invalid.txt");
    let missing_path = directory.join("missing.txt");
    let _ = std::fs::remove_file(&missing_path);
    std::fs::write(&invalid_path, [0x66u8, 0x80, 0x6f]).unwrap();
    let path = path.to_string_lossy();
    let invalid_path = invalid_path.to_string_lossy();
    let missing_path = missing_path.to_string_lossy();
    let source = format!(
        r#"
        use std::fs::{{read_to_string, write_string}};
        use std::io::IoError;

        fn main() -> i64 {{
            let written = match write_string("{path}", "hello\nworld") {{
                Ok(_) => {{ true }},
                Err(_) => {{ false }},
            }};
            if !written {{ return 1; }}
            let contents = match read_to_string("{path}") {{
                Ok(value) => {{ value }},
                Err(_) => {{ "" }},
            }};
            if contents != "hello\nworld" {{ return 2; }}
            let opened = match read_to_string("{missing_path}") {{
                Ok(_) => {{ false }},
                Err(IoError::Open) => {{ true }},
                Err(_) => {{ false }},
            }};
            let invalid = match read_to_string("{invalid_path}") {{
                Ok(_) => {{ false }},
                Err(IoError::InvalidText) => {{ true }},
                Err(_) => {{ false }},
            }};
            if !opened || !invalid {{ return 3; }}
            0
        }}
        "#
    );
    let result = compile_and_run(&source, "stdlib-fs");
    assert_eq!(result.status.code(), Some(0));
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn std_fs_supports_paths_directories_append_and_rename() {
    let directory = std::env::temp_dir().join(format!(
        "vacac-stdlib-fs-{}-{}",
        std::process::id(),
        "paths"
    ));
    let _ = std::fs::remove_dir_all(&directory);
    let first = directory.join("a.txt");
    let second = directory.join("b.txt");
    let missing = directory.join("missing");
    let directory_text = vaca_string_literal(&directory.to_string_lossy());
    let first_text = vaca_string_literal(&first.to_string_lossy());
    let second_text = vaca_string_literal(&second.to_string_lossy());
    let missing_text = vaca_string_literal(&missing.to_string_lossy());
    let source = format!(
        r#"
        use std::fs::{{append_string, create_dir, exists, read_dir, read_to_string, remove_dir, remove_file, rename, write_string}};
        use std::io::IoError;
        use std::vec::vec_sort;

        fn main() -> i64 {{
            if exists("{directory_text}") {{ return 1; }}
            if match create_dir("{directory_text}") {{ Ok(_) => {{ false }}, Err(_) => {{ true }} }} {{ return 2; }}
            if !exists("{directory_text}") {{ return 3; }}
            if match write_string("{first_text}", "hello") {{ Ok(_) => {{ false }}, Err(_) => {{ true }} }} {{ return 4; }}
            if match append_string("{first_text}", " world") {{ Ok(_) => {{ false }}, Err(_) => {{ true }} }} {{ return 5; }}
            let contents = match read_to_string("{first_text}") {{ Ok(value) => {{ value }}, Err(_) => {{ "" }} }};
            if contents != "hello world" {{ return 6; }}
            if match rename("{first_text}", "{second_text}") {{ Ok(_) => {{ false }}, Err(_) => {{ true }} }} {{ return 7; }}
            if exists("{first_text}") || !exists("{second_text}") {{ return 8; }}
            let names = match read_dir("{directory_text}") {{ Ok(value) => {{ value }}, Err(_) => {{ let empty: Vec<str> = vec_new(); empty }} }};
            vec_sort(names);
            if len(names) != 1 || names[0] != "b.txt" {{ return 9; }}
            if match remove_file("{second_text}") {{ Ok(_) => {{ false }}, Err(_) => {{ true }} }} {{ return 10; }}
            if match remove_dir("{directory_text}") {{ Ok(_) => {{ false }}, Err(_) => {{ true }} }} {{ return 11; }}
            if exists("{directory_text}") {{ return 12; }}
            if match read_dir("{missing_text}") {{ Ok(_) => {{ true }}, Err(IoError::Open) => {{ false }}, Err(_) => {{ true }} }} {{ return 13; }}
            0
        }}
        "#
    );
    let result = compile_and_run(&source, "stdlib-fs-paths");
    assert_eq!(result.status.code(), Some(0));
    let _ = std::fs::remove_dir_all(directory);
}

#[cfg(unix)]
#[test]
fn std_fs_remove_file_removes_links_but_not_directories() {
    use std::os::unix::fs::symlink;

    let directory = std::env::temp_dir().join(format!(
        "vacac-stdlib-fs-{}-{}",
        std::process::id(),
        "remove-file"
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let target = directory.join("target.txt");
    let link = directory.join("link.txt");
    let empty = directory.join("empty");
    std::fs::write(&target, "target").unwrap();
    symlink(&target, &link).unwrap();
    std::fs::create_dir(&empty).unwrap();
    let target_text = target.to_string_lossy();
    let link_text = link.to_string_lossy();
    let empty_text = empty.to_string_lossy();
    let source = format!(
        r#"
        use std::fs::{{exists, read_to_string, remove_file}};

        fn main() -> i64 {{
            if match remove_file("{empty_text}") {{ Ok(_) => {{ true }}, Err(_) => {{ false }} }} {{ return 1; }}
            if !exists("{empty_text}") {{ return 2; }}
            if match remove_file("{link_text}") {{ Ok(_) => {{ false }}, Err(_) => {{ true }} }} {{ return 3; }}
            if exists("{link_text}") {{ return 4; }}
            match read_to_string("{target_text}") {{
                Ok(value) => {{ if value == "target" {{ 0 }} else {{ 5 }} }},
                Err(_) => {{ 6 }},
            }}
        }}
        "#
    );
    let result = compile_and_run(&source, "stdlib-fs-remove-file");
    assert_eq!(result.status.code(), Some(0));
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn std_env_args_and_process_exit_are_available() {
    let (directory, result) = run_compiler_with_args(
        r#"
        use std::env::args;
        use std::process::exit;
        use std::vec::vec_get;

        fn main() -> i64 {
            let values = match args() {
                Ok(value) => { value },
                Err(_) => { let empty: Vec<str> = vec_new(); empty },
            };
            if len(values) != 3 { return 1; }
            let second = match vec_get(values, 1) { Some(value) => { value }, None => { "" } };
            let third = match vec_get(values, 2) { Some(value) => { value }, None => { "" } };
            if second != "alpha" || third != "two words" { return 2; }
            exit(7);
            0
        }
        "#,
        "stdlib-env-exit",
        &["--run", "--", "alpha", "two words"],
    );
    assert_eq!(result.status.code(), Some(7), "{result:?}");
    assert!(
        result.status.success() || result.status.code() == Some(7),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn program_arguments_require_run_mode() {
    let (directory, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }",
        "stdlib-args-without-run",
        &["--", "argument"],
    );
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("program arguments after `--` require --run")
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn hash_map_supports_collisions_resizing_replacement_and_removal() {
    let result = compile_and_run(
        r#"
        use std::cmp::Eq;
        use std::collections::{HashMap, hash_map_contains_key, hash_map_get, hash_map_insert, hash_map_len, hash_map_new, hash_map_remove};
        use std::hash::Hash;

        struct Key { id: i64 }

        impl Hash for Key {
            fn hash(value: Key) -> i64 { 1 }
        }

        impl Eq for Key {
            fn eq(left: Key, right: Key) -> bool { left.id == right.id }
        }

        fn main() -> i64 {
            let map: HashMap<Key, i64> = hash_map_new::<Key, i64>();
            let index = 0;
            while index < 20 {
                let prior = hash_map_insert(map, Key { id: index }, index * 10);
                if index == 0 {
                    let was_missing = match prior { Some(_) => { true }, None => { false } };
                    if was_missing { return 1; }
                }
                index = index + 1;
            }
            if hash_map_len(map) != 20 { return 2; }
            let replaced = hash_map_insert(map, Key { id: 7 }, 777);
            let old = match replaced { Some(v) => { v }, None => { -1 } };
            if old != 70 { return 3; }
            let found = match hash_map_get(map, Key { id: 7 }) { Some(v) => { v }, None => { -1 } };
            if found != 777 { return 4; }
            let removed = match hash_map_remove(map, Key { id: 3 }) { Some(v) => { v }, None => { -1 } };
            if removed != 30 { return 5; }
            if hash_map_contains_key(map, Key { id: 3 }) { return 6; }
            if hash_map_len(map) != 19 { return 7; }
            let alias = map;
            if hash_map_len(alias) != 19 { return 9; }
            let missing = hash_map_get(map, Key { id: 3 });
            match missing { Some(_) => { 8 }, None => { 0 } }
        }
        "#,
        "stdlib-hash-map",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn hash_map_traversal_hash_set_and_deque_helpers_work() {
    let result = compile_and_run(
        r#"
        use std::collections::{Deque, HashMap, HashSet, deque_clear, deque_get, deque_is_empty, deque_len, deque_new, deque_pop_back, deque_pop_front, deque_push_back, deque_push_front, hash_map_clear, hash_map_entries, hash_map_insert, hash_map_is_empty, hash_map_keys, hash_map_new, hash_map_values, hash_set_clear, hash_set_contains, hash_set_insert, hash_set_is_empty, hash_set_len, hash_set_new, hash_set_remove, hash_set_values};
        use std::vec::vec_sort;

        fn main() -> i64 {
            let map: HashMap<i64, str> = hash_map_new();
            hash_map_insert(map, 3, "c");
            hash_map_insert(map, 1, "a");
            hash_map_insert(map, 2, "b");
            let keys = hash_map_keys(map);
            vec_sort(keys);
            if len(keys) != 3 || keys[0] != 1 || keys[2] != 3 { return 1; }
            let values = hash_map_values(map);
            if len(values) != 3 { return 2; }
            let entries = hash_map_entries(map);
            if len(entries) != 3 { return 3; }
            let total = 0;
            for entry in entries {
                let (key, _) = entry;
                total = total + key;
            }
            if total != 6 { return 4; }
            if hash_map_is_empty(map) { return 5; }
            hash_map_clear(map);
            if !hash_map_is_empty(map) || len(hash_map_keys(map)) != 0 { return 6; }

            let set: HashSet<str> = hash_set_new();
            if !hash_set_insert(set, "a") || hash_set_insert(set, "a") { return 7; }
            if !hash_set_contains(set, "a") || hash_set_contains(set, "b") { return 8; }
            if hash_set_len(set) != 1 { return 9; }
            if !hash_set_remove(set, "a") || hash_set_remove(set, "a") { return 10; }
            if !hash_set_is_empty(set) { return 11; }
            hash_set_insert(set, "x");
            hash_set_insert(set, "y");
            let set_values = hash_set_values(set);
            if len(set_values) != 2 { return 12; }
            hash_set_clear(set);
            if !hash_set_is_empty(set) { return 13; }

            let queue: Deque<i64> = deque_new();
            deque_push_back(queue, 2);
            deque_push_front(queue, 1);
            deque_push_back(queue, 3);
            if deque_len(queue) != 3 { return 14; }
            let front = match deque_pop_front(queue) { Some(v) => { v }, None => { -1 } };
            let back = match deque_pop_back(queue) { Some(v) => { v }, None => { -1 } };
            if front != 1 || back != 3 { return 15; }
            let middle = match deque_get(queue, 0) { Some(v) => { v }, None => { -1 } };
            if middle != 2 { return 16; }
            deque_clear(queue);
            if !deque_is_empty(queue) { return 17; }

            let many: Deque<i64> = deque_new();
            let index = 0;
            while index < 100 {
                deque_push_back(many, index);
                index = index + 1;
            }
            index = 0;
            while index < 50 {
                let value = match deque_pop_front(many) { Some(v) => { v }, None => { -1 } };
                if value != index { return 18; }
                index = index + 1;
            }
            if deque_len(many) != 50 { return 19; }
            0
        }
        "#,
        "stdlib-collections-traversal",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn hash_map_string_keys_with_shared_suffix_spread_across_initial_buckets() {
    let result = compile_and_run(
        r#"
        use std::collections::{HashMap, hash_map_get, hash_map_insert, hash_map_len, hash_map_new};
        use std::hash::Hash;

        fn main() -> i64 {
            let keys = [
                "00000.json", "00001.json", "00002.json", "00003.json",
                "00004.json", "00005.json", "00006.json", "00007.json",
                "00008.json", "00009.json", "00010.json", "00011.json",
                "00012.json", "00013.json", "00014.json", "00015.json",
            ];
            let count = len(keys);
            let map: HashMap<str, i64> = hash_map_new::<str, i64>();
            let index = 0;
            while index < count {
                hash_map_insert(map, keys[index], index);
                index = index + 1;
            }
            if hash_map_len(map) != count { return 1; }
            index = 0;
            while index < count {
                let value = match hash_map_get(map, keys[index]) {
                    Some(value) => { value },
                    None => { -1 },
                };
                if value != index { return 2; }
                index = index + 1;
            }
            let bucket = Hash::hash(keys[0]) & 7;
            let spread = false;
            index = 0;
            while index < count {
                if (Hash::hash(keys[index]) & 7) != bucket { spread = true; }
                index = index + 1;
            }
            if !spread { return 3; }
            0
        }
        "#,
        "stdlib-hash-map-shared-suffix-buckets",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn string_hash_does_not_collide_on_fixed_byte_differences() {
    let result = compile_and_run(
        r#"
        use std::hash::Hash;

        fn main() -> i64 {
            if Hash::hash("A!") == Hash::hash("@a") { return 1; }
            if Hash::hash("prefixA!") == Hash::hash("prefix@a") { return 2; }
            if Hash::hash("some longer prefix A!") == Hash::hash("some longer prefix @a") { return 3; }
            if Hash::hash("") == Hash::hash("A") { return 4; }
            0
        }
        "#,
        "stdlib-hash-block-collision",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn composite_trait_impls_cover_option_vec_and_bool() {
    let result = compile_and_run(
        r#"
        use std::cmp::{Eq, max_of, min_of};
        use std::hash::Hash;

        fn main() -> i64 {
            let a: Option<i64> = Some(3);
            let b: Option<i64> = Some(3);
            let c: Option<i64> = Some(4);
            let n: Option<i64> = None;
            if !Eq::eq(a, b) || Eq::eq(a, c) || Eq::eq(a, n) { return 1; }
            if Hash::hash(a) != Hash::hash(b) || Hash::hash(a) == Hash::hash(c) || Hash::hash(a) == Hash::hash(n) { return 2; }
            let v1: Vec<i64> = vec_new();
            let v2: Vec<i64> = vec_new();
            vec_push(v1, 1);
            vec_push(v1, 2);
            vec_push(v2, 1);
            vec_push(v2, 2);
            if !Eq::eq(v1, v2) || Hash::hash(v1) != Hash::hash(v2) { return 3; }
            vec_push(v2, 3);
            if Eq::eq(v1, v2) || Hash::hash(v1) == Hash::hash(v2) { return 4; }
            let high: Vec<i64> = vec_new();
            let low: Vec<i64> = vec_new();
            vec_push(high, -9223372036854775808);
            vec_push(high, 9223372036854775807);
            vec_push(low, 0);
            vec_push(low, -1);
            if Hash::hash(high) != Hash::hash(low) { return 5; }
            if min_of(3, 5) != 3 || max_of(3, 5) != 5 { return 6; }
            if min_of(false, true) != false || max_of(false, true) != true { return 7; }
            if min_of("a", "b") != "a" || max_of("a", "b") != "b" { return 8; }
            0
        }
        "#,
        "stdlib-composite-traits",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn ord_and_generic_vector_sorting_use_static_dispatch() {
    let result = compile_and_run(
        r#"
        use std::vec::vec_sort;

        fn main() -> i64 {
            let values: Vec<i64> = vec_new();
            vec_push(values, 3);
            vec_push(values, 1);
            vec_push(values, 2);
            vec_sort(values);
            if values[0] != 1 || values[1] != 2 || values[2] != 3 { return 1; }
            let text: Vec<str> = vec_new();
            vec_push(text, "z");
            vec_push(text, "a");
            vec_push(text, "m");
            vec_sort(text);
            if text[0] != "a" || text[1] != "m" || text[2] != "z" { return 2; }
            0
        }
        "#,
        "stdlib-vec-sort-ord",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn hash_map_representation_is_private() {
    assert_compile_error(
        r#"
        use std::collections::{HashMap, hash_map_new};
        fn main() -> i64 {
            let map: HashMap<i64, i64> = hash_map_new::<i64, i64>();
            len(map.slots)
        }
        "#,
        "stdlib-hash-map-opaque",
        "the fields of `std::collections::HashMap::<i64,i64>` are private to the standard library",
    );
    assert_compile_error(
        r#"
        use std::collections::{HashMap, hash_map_new};
        fn main() -> i64 {
            let map: HashMap<i64, i64> = hash_map_new::<i64, i64>();
            let HashMap { .. } = map;
            0
        }
        "#,
        "stdlib-hash-map-opaque-pattern",
        "the fields of `std::collections::HashMap::<i64,i64>` are private to the standard library",
    );
}

#[test]
fn standard_library_collection_internals_stay_private() {
    assert_compile_error(
        "use std::collections::Bucket;\nfn main() -> i64 { 0 }\n",
        "stdlib-bucket-private",
        "enum `std::collections::Bucket` is private",
    );
    assert_compile_error(
        r#"
        use std::collections::{HashSet, hash_set_new};
        fn main() -> i64 {
            let set: HashSet<i64> = hash_set_new();
            len(set.map)
        }
        "#,
        "stdlib-hash-set-opaque",
        "the fields of `std::collections::HashSet::<i64>` are private to the standard library",
    );
    assert_compile_error(
        r#"
        use std::collections::{Deque, deque_new};
        fn main() -> i64 {
            let queue: Deque<i64> = deque_new();
            len(queue.values)
        }
        "#,
        "stdlib-deque-opaque",
        "the fields of `std::collections::Deque::<i64>` are private to the standard library",
    );
}

#[test]
fn std_env_args_error_is_a_struct_with_an_index() {
    let result = compile_and_run(
        r#"
        use std::env::{args, ArgsError};

        fn index_of(error: ArgsError) -> i64 {
            error.index
        }

        fn main() -> i64 {
            match args() {
                Ok(_) => { 0 },
                Err(error) => { index_of(error) + 1 },
            }
        }
        "#,
        "stdlib-args-error-struct",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_io_error_no_longer_has_a_closed_variant() {
    assert_compile_error(
        "use std::io::IoError;\nfn main() -> i64 { match IoError::Closed { _ => { 0 } } }\n",
        "stdlib-io-error-closed",
        "enum `std::io::IoError` has no variant `Closed`",
    );
}

#[test]
fn std_prelude_types_remain_addressable_when_shadowed() {
    let result = compile_and_run(
        r#"
        use std::str::find;

        enum Option<T> { Custom(T) }

        fn main() -> i64 {
            let found = find("vaca", "ca", 0);
            match found {
                std::prelude::Option::Some(index) => { index },
                std::prelude::Option::None => { -1 },
            }
        }
        "#,
        "stdlib-prelude-qualified",
    );
    assert_eq!(result.status.code(), Some(2));
}

#[test]
fn unused_std_functions_and_runtime_are_not_emitted() {
    let (directory, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }",
        "stdlib-unused-ir",
        &["--emit-llvm", "minimal.ll", "--quiet"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let ir = std::fs::read_to_string(directory.join("minimal.ll")).unwrap();
    assert!(!ir.contains("std::"), "{ir}");
    assert!(!ir.contains("vaca_std_"), "{ir}");
    assert!(!ir.contains("vaca.global.std"), "{ir}");
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn unused_std_impl_specializations_are_pruned() {
    let source = r#"
        use std::cmp::Eq;

        fn main() -> i64 {
            if <i64 as Eq>::eq(4, 4) { 1 } else { 0 }
        }
    "#;
    let (directory, result) = run_compiler_with_args(
        source,
        "stdlib-prune-impl-specializations",
        &["-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let ir = std::fs::read_to_string(directory.join("module.ll")).unwrap();
    let _ = std::fs::remove_dir_all(directory);

    assert!(
        ir.contains(r#"define internal i1 @"std::cmp::Eq for i64::eq""#),
        "{ir}"
    );
    assert!(!ir.contains(r#""std::cmp::Eq for bool::eq""#), "{ir}");
    assert!(!ir.contains(r#""std::cmp::Eq for str::eq""#), "{ir}");
}

#[test]
fn std_impls_survive_trait_and_impl_signatures_using_std_types() {
    let result = compile_and_run(
        r#"
        use std::collections::HashMap;

        trait Holder {
            fn size(map: HashMap<i64, i64>) -> i64;
        }

        struct S {
            x: i64,
        }

        impl Holder for S {
            fn size(map: HashMap<i64, i64>) -> i64 {
                0
            }
        }

        fn main() -> i64 {
            0
        }
        "#,
        "stdlib-prune-trait-impl-signature",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_impls_survive_trait_default_body_signature_using_std_types() {
    let result = compile_and_run(
        r#"
        use std::collections::HashMap;

        trait Holder {
            fn size(map: HashMap<i64, i64>) -> i64 {
                0
            }
        }

        struct S {
            x: i64,
        }

        impl Holder for S {}

        fn main() -> i64 {
            0
        }
        "#,
        "stdlib-prune-trait-default-body-signature",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn std_impls_survive_generic_bounds_using_std_types() {
    let result = compile_and_run(
        r#"
        use std::collections::HashMap;

        trait Wrap<A> {}

        impl Wrap<HashMap<i64, i64>> for i64 {}

        fn pick<T: Wrap<HashMap<i64, i64>>>(value: T) -> i64 {
            0
        }

        fn main() -> i64 {
            pick(3)
        }
        "#,
        "stdlib-prune-generic-bound",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn compiler_owned_functions_are_internal_but_user_symbols_stay_external() {
    let source = r#"
        use std::cmp::Eq;
        use std::str::{str_len, to_string};

        fn helper(value: i64) -> i64 {
            value + 1
        }

        fn main() -> i64 {
            print_i64(str_len(to_string(helper(-42))));
            if <i64 as Eq>::eq(1, 1) { 0 } else { 1 }
        }
    "#;
    for mode in ["precise", "off"] {
        let (directory, result) = run_compiler_with_args(
            source,
            &format!("stdlib-internal-linkage-{mode}"),
            &[
                &format!("--gc={mode}"),
                "-O0",
                "--emit-llvm",
                "module.ll",
                "--quiet",
            ],
        );
        assert!(
            result.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let ir = std::fs::read_to_string(directory.join("module.ll")).unwrap();
        let _ = std::fs::remove_dir_all(directory);

        let definition = |needle: &str| {
            ir.lines()
                .find(|line| line.starts_with("define ") && line.contains(needle))
                .unwrap_or_else(|| panic!("{mode}: missing definition containing {needle}:\n{ir}"))
        };
        assert!(
            definition("@helper(").starts_with("define i64 @helper("),
            "{mode}: {ir}"
        );
        assert!(
            definition("@vaca_main(").starts_with("define i64 @vaca_main("),
            "{mode}: {ir}"
        );
        assert!(
            definition("@main(").starts_with("define i32 @main("),
            "{mode}: {ir}"
        );
        for internal in [
            r#"@"std::str::str_len""#,
            r#"@"std::cmp::Eq for i64::eq""#,
            "@print_i64(",
            "@vaca_std_i64_to_str(",
        ] {
            assert!(
                definition(internal).starts_with("define internal "),
                "{mode}: {internal}:\n{ir}"
            );
        }

        let declarations: Vec<&str> = ir
            .lines()
            .filter(|line| line.starts_with("declare "))
            .collect();
        assert!(declarations.iter().any(|line| line.contains("@printf(")));
        assert!(declarations.iter().all(|line| !line.contains("internal")));
    }
}

#[test]
fn internalized_std_function_values_keep_distinct_addresses() {
    for level in ["-O0", "-O3"] {
        let (directory, result) = run_compiler_with_args(
            r#"
            use std::str::{to_ascii_lower, to_ascii_upper};

            fn main() -> i64 {
                let upper: fn(str) -> str = to_ascii_upper;
                let lower: fn(str) -> str = to_ascii_lower;
                if upper == lower { 1 } else { 0 }
            }
            "#,
            &format!("stdlib-internal-function-values-{level}"),
            &["--run", level],
        );
        assert_eq!(
            result.status.code(),
            Some(0),
            "{level}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let _ = std::fs::remove_dir_all(directory);
    }
}

#[test]
fn std_functions_used_as_values_survive_specialization_pruning() {
    let result = compile_and_run(
        r#"
        use std::str::str_len;

        fn apply(function: fn(str) -> i64, value: str) -> i64 {
            function(value)
        }

        fn main() -> i64 {
            apply(str_len, "vaca")
        }
        "#,
        "stdlib-prune-function-value",
    );
    assert_eq!(result.status.code(), Some(4));
}

#[test]
fn std_calls_inside_lambdas_survive_specialization_pruning() {
    let result = compile_and_run(
        r#"
        use std::str::{str_len, to_string};

        fn main() -> i64 {
            const format: fn(i64) -> str = fn(value: i64) -> str { to_string(value) };
            str_len(format(-42))
        }
        "#,
        "stdlib-prune-lambda-call",
    );
    assert_eq!(result.status.code(), Some(3));
}

#[test]
fn unused_user_functions_survive_specialization_pruning() {
    let (directory, result) = run_compiler_with_args(
        "fn native_entry() -> i64 { 9 } fn main() -> i64 { 0 }",
        "stdlib-prune-user-entry",
        &["-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let ir = std::fs::read_to_string(directory.join("module.ll")).unwrap();
    let _ = std::fs::remove_dir_all(directory);

    assert!(ir.contains("define i64 @native_entry()"), "{ir}");
}

#[test]
fn specialization_pruning_preserves_bare_same_module_dependencies() {
    let gcd = compile_and_run(
        r#"
        use std::math::gcd;

        fn main() -> i64 {
            gcd(48, 18)
        }
        "#,
        "stdlib-prune-bare-global",
    );
    assert_eq!(gcd.status.code(), Some(6));

    let lcm = compile_and_run(
        r#"
        use std::math::lcm;

        fn main() -> i64 {
            lcm(21, 6)
        }
        "#,
        "stdlib-prune-bare-function",
    );
    assert_eq!(lcm.status.code(), Some(42));
}

#[test]
fn builtins_are_emitted_on_demand() {
    for mode in ["precise", "off"] {
        let (directory, result) = run_compiler_with_args(
            "fn main() -> i64 { 0 }",
            &format!("stdlib-on-demand-minimal-{mode}"),
            &[
                &format!("--gc={mode}"),
                "-O0",
                "--emit-llvm",
                "minimal.ll",
                "--quiet",
            ],
        );
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let ir = std::fs::read_to_string(directory.join("minimal.ll")).unwrap();
        let _ = std::fs::remove_dir_all(directory);
        let definitions = ir
            .lines()
            .filter(|line| line.starts_with("define "))
            .collect::<Vec<_>>();
        assert_eq!(definitions.len(), 2, "{ir}");
        assert!(definitions[0].contains("@vaca_main("), "{ir}");
        assert!(definitions[1].contains("@main("), "{ir}");
        for absent in [
            "print_i64",
            "print_f32",
            "print_f64",
            "println",
            "read_i64",
            "vaca_str_concat",
            "vaca_std_",
        ] {
            assert!(!ir.contains(absent), "unexpected {absent} in {ir}");
        }
    }

    let source = r#"
        use std::str::{str_len, to_string};
        fn main() -> i64 {
            print_i64(str_len(to_string(-42)));
            0
        }
    "#;
    for mode in ["precise", "off"] {
        let (directory, result) = run_compiler_with_args(
            source,
            &format!("stdlib-on-demand-selective-{mode}"),
            &[
                &format!("--gc={mode}"),
                "-O0",
                "--emit-llvm",
                "module.ll",
                "--quiet",
            ],
        );
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let ir = std::fs::read_to_string(directory.join("module.ll")).unwrap();
        let _ = std::fs::remove_dir_all(directory);
        for present in [
            "define internal void @print_i64(",
            "define internal ptr @vaca_std_i64_to_str(",
        ] {
            assert!(ir.contains(present), "missing {present} in {ir}");
        }
        for absent in [
            "vaca_std_str_find",
            "vaca_std_str_slice",
            "vaca_std_f64_to_str",
            "vaca_std_f32_to_str",
            "vaca_std_str_ascii_upper",
            "vaca_std_str_ascii_lower",
            "vaca_std_str_reverse",
            "vaca_str_concat",
            "read_i64",
            "vaca_std_fs_",
            "vaca_std_sqrt_",
        ] {
            assert!(!ir.contains(absent), "unexpected {absent} in {ir}");
        }
    }
}

#[test]
fn std_i64_to_string_formats_boundaries() {
    let cases = [
        (0i64, "0"),
        (1, "1"),
        (-1, "-1"),
        (9, "9"),
        (-9, "-9"),
        (10, "10"),
        (-10, "-10"),
        (99, "99"),
        (100, "100"),
        (-100, "-100"),
        (999_999_999, "999999999"),
        (1_000_000_000, "1000000000"),
        (999_999_999_999_999_999, "999999999999999999"),
        (1_000_000_000_000_000_000, "1000000000000000000"),
        (i64::MAX, "9223372036854775807"),
        (i64::MAX - 1, "9223372036854775806"),
        (i64::MIN + 1, "-9223372036854775807"),
        (i64::MIN, "-9223372036854775808"),
        (-1_000_000_000_000_000_000, "-1000000000000000000"),
        (-999_999_999_999_999_999, "-999999999999999999"),
    ];
    let mut source = String::from("use std::str::to_string;\nfn main() -> i64 {\n");
    for (index, (value, expected)) in cases.into_iter().enumerate() {
        let code = index + 1;
        source.push_str(&format!(
            "    if to_string({value}) != \"{expected}\" {{ return {code}; }}\n"
        ));
    }
    source.push_str("    0\n}\n");

    let result = compile_and_run(&source, "stdlib-i64-to-string-boundaries");
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn std_i64_to_string_does_not_use_snprintf() {
    let (directory, result) = run_compiler_with_args(
        "use std::str::to_string;\nfn main() -> i64 { if to_string(-42) != \"-42\" { return 1; } 0 }\n",
        "stdlib-i64-to-string-ir",
        &["-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let ir = std::fs::read_to_string(directory.join("module.ll")).unwrap();
    std::fs::remove_dir_all(directory).unwrap();
    let body_start = ir
        .lines()
        .position(|line| line.starts_with("define ") && line.contains("@vaca_std_i64_to_str("))
        .expect("missing vaca_std_i64_to_str");
    let body = ir
        .lines()
        .skip(body_start)
        .take_while(|line| *line != "}")
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!body.contains("@snprintf"), "{body}");
    assert!(!body.contains("vaca_std_i64_format"), "{body}");
    assert!(body.contains("udiv i64"), "{body}");
}

#[test]
fn numeric_conversions_formatting_and_radix_helpers_work() {
    let result = compile_and_run(
        r#"
        use std::math::{to_f32, to_f64, to_i64, to_i64_lossy};
        use std::str::{to_string_bool, to_string_f32, to_string_f64, to_string_radix};

        fn main() -> i64 {
            if to_f64(42) != 42.0 { return 1; }
            if to_f32(-7) != -7.0f32 { return 2; }
            if to_i64(3.9) != 3 { return 3; }
            if to_i64(-3.9) != -3 { return 4; }
            if to_i64_lossy(1.0e300) != 9223372036854775807 { return 5; }
            if to_i64_lossy(-1.0e300) != -9223372036854775808 { return 6; }
            let nan = 0.0 / 0.0;
            if to_i64_lossy(nan) != 0 { return 7; }
            if to_string_f64(1.5) != "1.5" { return 8; }
            if to_string_f32(1.5f32) != "1.5" { return 9; }
            if to_string_bool(true) != "true" { return 10; }
            if to_string_bool(false) != "false" { return 11; }
            let hex = match to_string_radix(255, 16) { Some(value) => { value }, None => { "" } };
            if hex != "ff" { return 12; }
            let binary = match to_string_radix(10, 2) { Some(value) => { value }, None => { "" } };
            if binary != "1010" { return 13; }
            let minimum = match to_string_radix(-9223372036854775808, 16) { Some(value) => { value }, None => { "" } };
            if minimum != "-8000000000000000" { return 14; }
            let invalid = match to_string_radix(1, 1) { Some(_) => { true }, None => { false } };
            if invalid { return 15; }
            0
        }
        "#,
        "stdlib-numeric-formatting",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn string_builders_handle_empty_unicode_and_integer_boundaries() {
    let result = compile_and_run(
        r#"
        use std::str::{join, repeat, replace, to_string_radix};

        fn main() -> i64 {
            let empty: Vec<str> = vec_new();
            if join(empty, ",") != "" { return 1; }
            let parts: Vec<str> = vec_new();
            vec_push(parts, "a");
            vec_push(parts, "");
            vec_push(parts, "é");
            if join(parts, ", ") != "a, , é" { return 2; }
            let adjacent: Vec<str> = vec_new();
            vec_push(adjacent, "a");
            vec_push(adjacent, "b");
            if join(adjacent, "") != "ab" { return 3; }
            if replace("abcabc", "bc", "X") != "aXaX" { return 4; }
            if replace("abc", "z", "x") != "abc" { return 5; }
            if replace("abc", "", "x") != "abc" { return 6; }
            if replace("a-b-a", "a", "") != "-b-" { return 7; }
            if replace("aaaa", "aa", "b") != "bb" { return 8; }
            if replace("hé-é", "é", "x") != "hx-x" { return 9; }
            if replace("", "a", "b") != "" { return 10; }
            let zero: Option<str> = repeat("ab", 0);
            let empty_value: Option<str> = repeat("", 5);
            let repeated: Option<str> = repeat("é", 2);
            if match zero { Some(v) => { v != "" }, None => { true } } { return 11; }
            if match empty_value { Some(v) => { v != "" }, None => { true } } { return 12; }
            if match repeated { Some(v) => { v != "éé" }, None => { true } } { return 13; }
            if match repeat("x", -1) { Some(_) => { true }, None => { false } } { return 14; }
            if match repeat("ab", 9223372036854775807) { Some(_) => { true }, None => { false } } { return 15; }
            let decimal_zero = match to_string_radix(0, 10) { Some(v) => { v }, None => { "" } };
            if decimal_zero != "0" { return 16; }
            let binary = match to_string_radix(10, 2) { Some(v) => { v }, None => { "" } };
            if binary != "1010" { return 17; }
            let digits = match to_string_radix(35, 36) { Some(v) => { v }, None => { "" } };
            if digits != "z" { return 18; }
            let hexadecimal = match to_string_radix(255, 16) { Some(v) => { v }, None => { "" } };
            if hexadecimal != "ff" { return 19; }
            let minimum = match to_string_radix(-9223372036854775808, 16) { Some(v) => { v }, None => { "" } };
            if minimum != "-8000000000000000" { return 20; }
            if match to_string_radix(1, 1) { Some(_) => { true }, None => { false } } { return 21; }
            if match to_string_radix(1, 37) { Some(_) => { true }, None => { false } } { return 22; }
            0
        }
        "#,
        "stdlib-string-builders",
    );
    assert_eq!(result.status.code(), Some(0), "{result:?}");
}

#[test]
fn string_builders_allocate_only_the_result() {
    if std::env::var("VACAC_TEST_GC").as_deref() != Ok("off") {
        let result = compile_and_run(
            r#"
        use std::gc::{is_precise, stats};
        use std::str::{join, repeat, replace, to_string_radix};

        fn main() -> i64 {
            if !is_precise() { return 0; }
            let parts: Vec<str> = vec_new();
            let index = 0;
            while index < 64 {
                vec_push(parts, "segment");
                index = index + 1;
            }
            let start = stats().allocations;
            let joined = join(parts, ", ");
            if stats().allocations != start + 1 { return 1; }
            if joined == "" { return 2; }

            let before_replace = stats().allocations;
            let replaced = replace("abababababababababab", "ab", "xyz");
            if stats().allocations != before_replace + 1 { return 3; }
            if replaced == "" { return 4; }

            let before_repeat = stats().allocations;
            let repeated: Option<str> = repeat("abc", 100);
            if stats().allocations != before_repeat + 1 { return 5; }
            if match repeated { Some(value) => { value == "" }, None => { true } } { return 6; }

            let before_radix = stats().allocations;
            let radix = to_string_radix(-9223372036854775808, 2);
            if stats().allocations != before_radix + 1 { return 7; }
            if match radix { Some(value) => { value == "" }, None => { true } } { return 8; }
            0
        }
        "#,
            "stdlib-string-builder-allocations",
        );
        assert_eq!(result.status.code(), Some(0), "{result:?}");
    }
}

#[test]
fn strict_float_to_integer_conversion_traps_out_of_range_and_nan() {
    for (expression, label) in [
        ("to_i64(1.0e300)", "overflow"),
        ("to_i64(-1.0e300)", "underflow"),
        ("to_i64(0.0 / 0.0)", "nan"),
    ] {
        let result = compile_and_run(
            &format!(
                "use std::math::to_i64;\nfn main() -> i64 {{ let value = {expression}; 0 }}\n"
            ),
            &format!("stdlib-to-i64-{label}"),
        );
        assert_eq!(
            result.status.code(),
            Some(1),
            "{expression}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn the_std_namespace_is_reserved() {
    assert_compile_error(
        "mod std;\nfn main() -> i64 { 0 }",
        "stdlib-reserved-module",
        "the `std` module namespace is reserved for the standard library",
    );
    assert_compile_error(
        "use std::math as std;\nfn main() -> i64 { 0 }",
        "stdlib-reserved-alias",
        "the `std` namespace is reserved for the standard library",
    );
    assert_compile_error(
        "use std::math::missing;\nfn main() -> i64 { 0 }",
        "stdlib-missing-member",
        "no module or declaration has that path",
    );
}

#[test]
fn vec_reserve_preserves_length_and_elements_across_gc_stress() {
    let result = compile_and_run(
        r#"
        use std::vec::vec_reserve;

        fn main() -> i64 {
            let values: Vec<i64> = vec_new();
            vec_push(values, 7);
            vec_push(values, 9);
            vec_reserve(values, 200);
            if len(values) != 2 || values[0] != 7 || values[1] != 9 { return 1; }
            let index = 0;
            while index < 200 {
                vec_push(values, index);
                index = index + 1;
            }
            if len(values) != 202 || values[201] != 199 { return 2; }
            vec_reserve(values, 0);
            if len(values) != 202 || values[0] != 7 { return 3; }

            let names: Vec<str> = vec_new();
            vec_push(names, "first");
            vec_reserve(names, 100);
            if len(names) != 1 || names[0] != "first" { return 4; }
            index = 0;
            while index < 100 {
                let name = if index % 2 == 0 { "even" } else { "odd" };
                vec_push(names, name);
                index = index + 1;
            }
            if len(names) != 101 || names[100] != "odd" || names[1] != "even" || names[0] != "first" { return 5; }
            0
        }
        "#,
        "stdlib-vec-reserve",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn deque_ring_handles_wraparound_growth_and_aliases() {
    let result = compile_and_run(
        r#"
        use std::collections::{Deque, deque_new, deque_push_back, deque_push_front, deque_pop_front, deque_pop_back, deque_get, deque_len, deque_clear, deque_is_empty};

        fn main() -> i64 {
            let queue: Deque<i64> = deque_new();
            let alias = queue;
            let index = 0;
            while index < 10 {
                deque_push_back(queue, index);
                index = index + 1;
            }
            index = 0;
            while index < 3 {
                let value = match deque_pop_front(alias) { Some(value) => { value }, None => { -1 } };
                if value != index { return 1; }
                index = index + 1;
            }
            deque_push_front(queue, 20);
            deque_push_front(alias, 21);
            deque_push_back(queue, 10);
            deque_push_back(alias, 11);
            if deque_len(queue) != 11 { return 2; }
            index = 0;
            while index < 11 {
                let expected = if index == 0 { 21 } else { if index == 1 { 20 } else { index + 1 } };
                let value = match deque_get(queue, index) { Some(value) => { value }, None => { -1 } };
                if value != expected { return 3; }
                index = index + 1;
            }
            index = 0;
            while index < 11 {
                let expected = if index == 0 { 11 } else { if index == 1 { 10 } else { if index < 9 { 11 - index } else { 20 + index - 9 } } };
                let value = match deque_pop_back(queue) { Some(value) => { value }, None => { -1 } };
                if value != expected { return 4; }
                index = index + 1;
            }
            if !deque_is_empty(alias) { return 5; }
            deque_push_front(alias, 42);
            if deque_len(queue) != 1 { return 6; }
            let only = match deque_pop_front(queue) { Some(value) => { value }, None => { -1 } };
            if only != 42 { return 7; }
            deque_push_back(queue, 1);
            deque_push_back(queue, 2);
            deque_clear(queue);
            if !deque_is_empty(alias) { return 8; }
            deque_push_back(alias, 99);
            if deque_len(queue) != 1 { return 9; }
            0
        }
        "#,
        "stdlib-deque-ring",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn hash_map_compacts_tombstones_under_collision_churn() {
    let result = compile_and_run(
        r#"
        use std::cmp::Eq;
        use std::collections::{HashMap, hash_map_get, hash_map_insert, hash_map_remove, hash_map_len, hash_map_new};
        use std::hash::Hash;

        struct Key { id: i64 }
        impl Hash for Key { fn hash(value: Key) -> i64 { 3 } }
        impl Eq for Key { fn eq(left: Key, right: Key) -> bool { left.id == right.id } }

        fn main() -> i64 {
            let map: HashMap<Key, i64> = hash_map_new();
            let index = 0;
            while index < 3000 {
                hash_map_insert(map, Key { id: index }, index);
                if index >= 100 {
                    let removed = match hash_map_remove(map, Key { id: index - 100 }) { Some(value) => { value }, None => { -1 } };
                    if removed != index - 100 { return 1; }
                }
                if hash_map_len(map) != if index < 100 { index + 1 } else { 100 } { return 2; }
                index = index + 1;
            }
            index = 0;
            while index < 2900 {
                let found = match hash_map_get(map, Key { id: index }) { Some(_) => { true }, None => { false } };
                if found { return 3; }
                index = index + 1;
            }
            index = 2900;
            while index < 3000 {
                let value = match hash_map_get(map, Key { id: index }) { Some(value) => { value }, None => { -1 } };
                if value != index { return 4; }
                index = index + 1;
            }
            0
        }
        "#,
        "stdlib-hash-map-tombstones",
    );
    assert_eq!(result.status.code(), Some(0));
}

#[test]
fn vec_reserve_grows_geometrically_without_precise_gc() {
    let source = r#"
        use std::vec::vec_reserve;

        fn main() -> i64 {
            let values: Vec<i64> = vec_new();
            let index = 0;
            while index < 100 {
                vec_reserve(values, 1);
                vec_push(values, index);
                index = index + 1;
            }
            if len(values) != 100 || values[99] != 99 { return 1; }
            0
        }
    "#;
    let (run_directory, run) =
        run_compiler_with_args(source, "stdlib-vec-reserve-growth", &["--gc=off", "--run"]);
    let _ = std::fs::remove_dir_all(run_directory);
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    let (directory, emitted) = run_compiler_with_args(
        source,
        "stdlib-vec-reserve-growth-ir",
        &["--gc=off", "--emit-llvm", "program.ll", "--quiet"],
    );
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let ir = std::fs::read_to_string(directory.join("program.ll")).unwrap();
    let _ = std::fs::remove_dir_all(directory);
    assert!(ir.contains("vec.reserve.grow.loop"), "{ir}");
    assert!(ir.contains("vec.reserve.grow.doubled"), "{ir}");
}

#[test]
fn vec_reserve_rejects_invalid_capacity_requests() {
    for (setup, expression, label) in [
        (
            "let values: Vec<i64> = vec_new(); vec_push(values, 1);",
            "vec_reserve(values, -1)",
            "negative",
        ),
        (
            "let values: Vec<i64> = vec_new(); vec_push(values, 1);",
            "vec_reserve(values, 9223372036854775807)",
            "overflow",
        ),
        (
            "let values: Vec<i64> = vec_new();",
            "vec_reserve(values, -1)",
            "empty-negative",
        ),
        (
            "let values: Vec<i64> = vec_new();",
            "vec_reserve(values, -9223372036854775808)",
            "empty-minimum",
        ),
        (
            "let values: Vec<bool> = vec_new();",
            "vec_reserve(values, -9223372036854775808)",
            "empty-bool-minimum",
        ),
    ] {
        let result = compile_and_run(
            &format!(
                "use std::vec::vec_reserve;\nfn main() -> i64 {{ {setup} {expression}; 0 }}\n"
            ),
            &format!("stdlib-vec-reserve-{label}"),
        );
        assert_eq!(result.status.code(), Some(1), "{expression}");
    }
}
