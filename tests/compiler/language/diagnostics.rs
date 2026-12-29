use crate::common::*;
use std::fs;

#[test]
fn parser_diagnostics_highlight_the_offending_source_token() {
    let (dir, compile) = compile_source(
        "fn main() -> i64 {\n    let x = ;\n    0\n}\n",
        "parser-location",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr.contains("test.vca:2:13: expected expression, found `;`"),
        "unexpected diagnostic: {stderr}"
    );
    assert!(
        stderr.contains(" 2 |     let x = ;"),
        "missing source line: {stderr}"
    );
    assert!(
        stderr.contains("   |             ^"),
        "missing caret: {stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parser_recovers_after_bad_top_level_declarations_and_reports_each_error() {
    let (dir, compile) = compile_source(
        "fn first() -> i64 { let value = ; 0 }\nfn second( -> i64 { 0 }\nfn main() -> i64 { 0 }\n",
        "parser-multiple-errors",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(stderr.contains("test.vca:1:"), "{stderr}");
    assert!(stderr.contains("test.vca:2:"), "{stderr}");
    assert!(
        stderr.contains("expected expression, found `;`"),
        "{stderr}"
    );
    assert!(stderr.matches("vacac:").count() == 2, "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parser_recovers_between_bad_statements_inside_a_function() {
    let (dir, compile) = compile_source(
        "fn helper() -> i64 {\n    let first = ;\n    let second = ;\n    0\n}\nfn main() -> i64 { 0 }\n",
        "parser-statement-recovery",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert_eq!(
        stderr.matches("expected expression, found `;`").count(),
        2,
        "{stderr}"
    );
    assert_eq!(stderr.matches("vacac:").count(), 2, "{stderr}");
    assert!(stderr.contains("test.vca:2:"), "{stderr}");
    assert!(stderr.contains("test.vca:3:"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parser_recovers_inside_a_malformed_nested_pattern() {
    let (dir, compile) = compile_source(
        "fn helper() -> i64 { match (1, true) { (1, => { 1 }, _ => { 0 } } }\nfn main() -> i64 { 0 }\n",
        "parser-nested-pattern-recovery",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(stderr.contains("expected pattern, found `=`"), "{stderr}");
    assert!(stderr.contains("test.vca:1:"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parser_recovers_after_a_bad_match_arm_without_consuming_the_match_close() {
    let (dir, compile) = compile_source(
        "fn helper() -> i64 { match true { false => { 0 }, true => { 1, 2 => { 2 } } } }\nfn main() -> i64 { 0 }\n",
        "parser-match-arm-recovery",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert_eq!(stderr.matches("vacac:").count(), 1, "{stderr}");
    assert!(stderr.contains("expected `;` or `}`"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn match_arm_recovery_stops_at_a_str_module_pattern_start() {
    let (dir, compile) = compile_source(
        "fn main() -> i64 { match 1 { broken( => { 0 } str::S { a } => { a }, _ => { 1 } } }\n",
        "parser-str-arm-recovery",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr.contains("expected valid match arm, found `str`"),
        "{stderr}"
    );
    assert!(!stderr.contains("found identifier `S`"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parser_recovers_inside_nested_blocks_and_preserves_later_statements() {
    let (dir, compile) = compile_source(
        "fn helper() -> i64 { if true { let broken = ; } else { 0 } 1 }\nfn main() -> i64 { 0 }\n",
        "parser-nested-block-recovery",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert_eq!(stderr.matches("vacac:").count(), 1, "{stderr}");
    assert!(
        stderr.contains("expected expression, found `;`"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parser_multiple_errors_are_emitted_as_individual_json_diagnostics() {
    let (dir, result) = run_compiler_with_args(
        "fn first() -> i64 { let value = ; 0 }\nfn main( -> i64 { 0 }\n",
        "parser-multiple-json-errors",
        &["--json"],
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert_eq!(stderr.lines().count(), 2, "{stderr}");
    assert!(
        stderr
            .lines()
            .all(|line| line.starts_with("{\"severity\":\"error\"")),
        "{stderr}"
    );
    assert!(stderr.contains("\"line\":1"), "{stderr}");
    assert!(stderr.contains("\"line\":2"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parser_recovers_from_pub_module_error_and_reports_a_malformed_declaration_at_eof() {
    let (dir, result) = run_compiler_with_args(
        "pub mod forbidden;\nfn main( -> i64 { 0",
        "parser-pub-and-eof-errors",
        &["--json"],
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert_eq!(stderr.lines().count(), 2, "{stderr}");
    assert!(stderr.contains("\"line\":1"), "{stderr}");
    assert!(stderr.contains("\"line\":2"), "{stderr}");
    assert!(stderr.contains("`pub mod` is not supported"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn lexer_columns_and_underlines_count_unicode_scalar_values() {
    let (dir, compile) = compile_source(
        "fn main() -> i64 {\n    println(\"λ\\q\");\n    0\n}\n",
        "unicode-diagnostic-column",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr.contains("test.vca:2:15: unknown escape sequence"),
        "{stderr}"
    );
    assert!(stderr.contains("    println(\"λ\\q\");"), "{stderr}");
    assert!(
        stderr.contains(&format!("   | {}^^", " ".repeat(14))),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn unexpected_non_ascii_characters_report_the_complete_scalar_value() {
    let (dir, compile) =
        compile_source("fn main() -> i64 { λ }\n", "unexpected-non-ascii-character");
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr.contains("test.vca:1:20: unexpected character `λ`"),
        "{stderr}"
    );
    assert!(
        !stderr.contains('Î'),
        "reported a Latin-1 rendering of the leading UTF-8 byte: {stderr}"
    );
    assert!(stderr.contains(" 1 | fn main() -> i64 { λ }"), "{stderr}");
    assert!(
        stderr.contains(&format!("   | {}^", " ".repeat(19))),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn unexpected_non_ascii_character_columns_ignore_preceding_multibyte_text() {
    let (dir, compile) = compile_source(
        "fn main() -> i64 {\n    println(\"héllo\"); €\n    0\n}\n",
        "unexpected-non-ascii-column",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr.contains("test.vca:2:23: unexpected character `€`"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("   | {}^", " ".repeat(22))),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn control_characters_are_escaped_in_unexpected_character_diagnostics() {
    let (dir, compile) = compile_source(
        "fn main() -> i64 {\n \u{7} 0\n}\n",
        "unexpected-control-character",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    let message = stderr.lines().next().unwrap_or_default();
    assert!(
        message.contains("test.vca:2:2: unexpected character `\\u{7}`"),
        "{stderr}"
    );
    assert!(
        !message.contains('\u{7}'),
        "leaked a raw control character into the diagnostic: {message:?}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn missing_semicolon_offers_a_machine_applicable_insertion() {
    let source = "fn main() -> i64 {\n    let value = 1\n    return value;\n}\n";
    let (dir, result) = run_compiler_with_args(source, "missing-semicolon-json", &["--json"]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(
        stderr.contains(
            "\"suggestions\":[{\"message\":\"insert `;` after this binding\",\"applicability\":\"machine_applicable\",\"edit\":{"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "\"line\":2,\"column\":18,\"end_column\":18,\"expected\":\"\",\"replacement\":\";\""
        ),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);

    let (dir, compile) = compile_source(source, "missing-semicolon-human");
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr.contains("help: insert `;` after this binding"),
        "{stderr}"
    );
    assert!(stderr.contains(" 2 |     let value = 1"), "{stderr}");
    assert!(stderr.contains("   |                  ^"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn reference_binding_errors_suggest_const_with_a_replacement() {
    let source = "fn main() -> i64 {\n    let value = 1;\n    let reference = &value;\n    0\n}\n";
    let (dir, result) = run_compiler_with_args(source, "reference-const-json", &["--json"]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(
        stderr
            .contains("\"message\":\"reference bindings use `const`; `let` bindings are mutable\""),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "\"message\":\"change `let` to `const`\",\"applicability\":\"maybe_incorrect\",\"edit\":{"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "\"line\":3,\"column\":5,\"end_column\":8,\"expected\":\"let\",\"replacement\":\"const\""
        ),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);

    let (dir, compile) = compile_source(source, "reference-const-human");
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr.contains("help: reference bindings use `const`; `let` bindings are mutable"),
        "{stderr}"
    );
    assert!(stderr.contains("help: change `let` to `const`"), "{stderr}");
    assert!(
        stderr.contains(" 3 |     let reference = &value;"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn struct_literal_typos_offer_a_verified_field_replacement() {
    let source = "struct Pair { left: i64, right: i64 }\nfn main() -> i64 { let pair = Pair { lef: 1, right: 2 }; 0 }\n";
    let (dir, compile) = compile_source(source, "struct-field-typo");
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr.contains("struct `Pair` has no field `lef`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("help: replace `lef` with `left`"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);

    let (dir, result) = run_compiler_with_args(source, "struct-field-typo-json", &["--json"]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(
        stderr.contains("\"applicability\":\"maybe_incorrect\",\"edit\":{\"file\":"),
        "{stderr}"
    );
    assert!(
        stderr.contains("\"expected\":\"lef\",\"replacement\":\"left\""),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ambiguous_struct_field_typos_do_not_offer_an_edit() {
    let source = "struct Pair { left: i64, leff: i64 }\nfn main() -> i64 { let pair = Pair { lef: 1 }; 0 }\n";
    let (dir, result) = run_compiler_with_args(source, "struct-field-typo-tie", &["--json"]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(
        stderr.contains("struct `Pair` has no field `lef`"),
        "{stderr}"
    );
    assert!(!stderr.contains("\"suggestions\""), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn unknown_escapes_list_supported_escapes_and_the_literal_backslash_form() {
    let (dir, compile) = compile_source(
        "fn main() -> i64 {\n    println(\"bad \\q\");\n    0\n}\n",
        "unknown-escape-hints",
    );
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success());
    assert!(
        stderr
            .contains("note: supported string escapes are `\\n`, `\\t`, `\\r`, `\\\\`, and `\\\"`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("help: write a literal backslash as `\\\\`"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn multibyte_escape_characters_get_a_two_column_span() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 {\n    println(\"a\\€a\");\n    0\n}\n",
        "multibyte-escape-span",
        &["--json"],
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(stderr.contains("\"line\":2"), "{stderr}");
    assert!(stderr.contains("\"column\":15"), "{stderr}");
    assert!(stderr.contains("\"end_column\":17"), "{stderr}");
    assert!(
        stderr.contains("unknown escape sequence `\\\\€`"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn stray_extra_greater_after_generic_types_is_rejected_at_its_own_location() {
    for (source, name, diagnostic) in [
        (
            "fn main() -> i64 { let x: Vec<i64>> = vec_new(); 0 }\n",
            "stray-greater-vector",
            "unexpected `>` after the vector type",
        ),
        (
            "trait T { fn f(x: i64) -> i64; }\nimpl T for i64 { fn f(x: i64) -> i64 { x } }\nfn main() -> i64 { <i64 as T>>::f(1) }\n",
            "stray-greater-qualified-trait",
            "unexpected `>` after the qualified trait call",
        ),
        (
            "fn identity<T>(x: T) -> T { x }\nfn main() -> i64 {\n    let a = identity::<i64>>(1);\n    let v: Vec<i64> = vec_new();\n    a\n}\n",
            "stray-greater-expression-type-arguments",
            "unexpected `>` after the generic type arguments",
        ),
        (
            "trait Foo<T> {}\nimpl Foo<i64>> for i64 {}\nfn main() -> i64 { 0 }\n",
            "stray-greater-trait-type-arguments",
            "unexpected `>` after the trait type arguments",
        ),
        (
            "fn main() -> i64 { let w: Weak<i64>> = weak_new(); 0 }\n",
            "stray-greater-weak",
            "unexpected `>` after the weak pointer type",
        ),
        (
            "struct Box<T> { value: T }\nfn main() -> i64 { let b = Box<i64>> { value: 1 }; 0 }\n",
            "stray-greater-struct-type-arguments",
            "unexpected `>` after the generic type arguments",
        ),
    ] {
        assert_compile_error(source, name, diagnostic);
    }
}
