use crate::common::*;
use std::fs;
use std::process::Command;

#[test]
fn help_and_version_are_available_without_a_source_file() {
    let help = Command::new(compiler_bin()).arg("--help").output().unwrap();
    assert!(help.status.success());
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("Usage:"));
    assert!(help.contains("vacac <source.vca>"));
    assert!(help.contains("--run"));
    assert!(help.contains("-O0, -O1, -O2, -O3"));
    assert!(help.contains("--json"));

    let version = Command::new(compiler_bin())
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    let version_output = String::from_utf8_lossy(&version.stdout);
    let lines: Vec<&str> = version_output.lines().collect();
    assert!(
        lines.len() >= 4,
        "expected at least 4 version lines: {version_output}"
    );
    assert_eq!(lines[0], format!("vacac {}", env!("CARGO_PKG_VERSION")));
    assert!(
        lines[1].starts_with("commit: "),
        "line 2 should be commit: {}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("target: "),
        "line 3 should be target: {}",
        lines[2]
    );
    assert!(
        lines[3].starts_with("llvm:   "),
        "line 4 should be llvm: {}",
        lines[3]
    );
    // Check llvm line contains either (static) or (dynamic)
    assert!(
        lines[3].contains("(static)") || lines[3].contains("(dynamic)"),
        "llvm line should indicate static/dynamic linkage: {}",
        lines[3]
    );
}

#[test]
fn run_mode_runs_program_and_leaves_no_build_artifacts() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { print_i64(23); 37 }\n",
        "run-mode",
        &["--run"],
    );
    assert_eq!(result.status.code(), Some(37));
    assert_eq!(String::from_utf8_lossy(&result.stdout), "23\n");
    assert!(!dir.join("a.out").exists());
    assert!(!dir.join("a.o").exists());
    assert!(!dir.join("program").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn quiet_suppresses_success_status_messages() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "quiet-mode",
        &["--check", "--quiet"],
    );
    assert!(result.status.success());
    assert!(result.stdout.is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn json_diagnostics_include_source_location_and_escaped_message() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 {\n    true\n}\n",
        r#"json: "diagnostic\path"#,
        &["--json"],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.starts_with("{\"severity\":\"error\",\"file\":"),
        "{stderr}"
    );
    assert!(stderr.contains("\"line\":2"), "{stderr}");
    assert!(stderr.contains("\"column\":5"), "{stderr}");
    assert!(stderr.contains("\"end_column\":9"), "{stderr}");
    assert!(stderr.contains("function result has type bool"), "{stderr}");
    let source_path = dir.join("test.vca").to_string_lossy().into_owned();
    let escaped_path = source_path.replace('\\', "\\\\").replace('"', "\\\"");
    assert!(
        stderr.contains(&format!("\"file\":\"{escaped_path}\"")),
        "{stderr}"
    );
    assert!(!stderr.contains("^"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn json_diagnostics_include_lexer_spans() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 {\n    println(\"bad \\q\");\n    0\n}\n",
        "json-lexer-span",
        &["--json"],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("\"line\":2"), "{stderr}");
    assert!(stderr.contains("\"column\":18"), "{stderr}");
    assert!(stderr.contains("\"end_column\":20"), "{stderr}");
    assert!(stderr.contains("unknown escape sequence"), "{stderr}");
    assert_eq!(
        stderr.lines().count(),
        1,
        "unexpected multiline JSON: {stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn resolve_and_generics_diagnostics_include_file_and_excerpt() {
    let source = "fn broken<T>(x: Unknown) -> i64 { 0 }\nfn main() -> i64 { 0 }\n";
    let (dir, result) = run_compiler_with_args(source, "generics-source-json", &["--json"]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    let escaped_path = dir
        .join("test.vca")
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    assert!(
        stderr.contains(&format!(
            "\"file\":\"{escaped_path}\",\"line\":1,\"column\":14"
        )),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);

    let (dir, result) = run_compiler_with_args(source, "generics-source-human", &["--check"]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    let path = dir.join("test.vca");
    assert!(
        stderr.contains(&format!("{}:1:14: unknown type", path.display())),
        "{stderr}"
    );
    assert!(stderr.contains("fn broken<T>(x: Unknown)"), "{stderr}");
    assert!(stderr.contains("^"), "{stderr}");
    let _ = fs::remove_dir_all(dir);

    let (dir, result) = run_compiler_with_args(
        "fn dup() -> i64 { 0 }\nfn dup() -> i64 { 1 }\nfn main() -> i64 { 0 }\n",
        "resolve-source-json",
        &["--json"],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("\"file\":") && stderr.contains("\"line\":2"),
        "{stderr}"
    );
    assert!(!stderr.contains("\"file\":null"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn json_diagnostics_use_null_for_unavailable_source_locations() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "json-no-location",
        &["--json", "--unknown"],
    );
    assert!(!result.status.success());
    assert_eq!(
        String::from_utf8_lossy(&result.stderr).trim(),
        r#"{"severity":"error","file":null,"line":null,"column":null,"end_column":null,"message":"unknown argument: --unknown (try --help)"}"#
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn json_before_the_separator_is_used_even_after_an_early_parse_error() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "json-before-separator-parse-error",
        &["-O2", "-O3", "--json"],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.starts_with("{\"severity\":\"error\""), "{stderr}");
    assert!(
        stderr.contains("optimization level may be specified only once"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn json_after_the_separator_does_not_select_compiler_diagnostics() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { true }\n",
        "json-after-separator",
        &["--run", "--", "--json"],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.starts_with("vacac: "), "{stderr}");
    assert!(!stderr.contains("\"severity\""), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn json_prescan_skips_option_values_and_only_stops_at_real_separators() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "json-option-value",
        &["-o", "--json", "--unknown"],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.starts_with("vacac: "), "{stderr}");
    assert!(stderr.contains("unknown argument: --unknown"), "{stderr}");
    let _ = fs::remove_dir_all(dir);

    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "json-consumed-separator",
        &["-o", "--", "--json", "--unknown"],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.starts_with("{\"severity\":\"error\""), "{stderr}");
    assert!(stderr.contains("unknown argument: --unknown"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn run_mode_rejects_output_paths() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "run-output-conflict",
        &["--run", "-o", "program"],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("cannot be used with --run"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_mode_runs_frontend_without_creating_build_artifacts() {
    let (dir, result) =
        run_compiler_with_args("fn main() -> i64 { 0 }\n", "check-mode", &["--check"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("checked"));
    assert!(!dir.join("a.out").exists());
    assert!(!dir.join("a.o").exists());
    let _ = fs::remove_dir_all(dir);

    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { true }\n",
        "check-mode-type-error",
        &["--check"],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("function result has type bool"));
    assert!(!dir.join("a.out").exists());
    assert!(!dir.join("a.o").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn frontend_check_mode_skips_llvm_codegen() {
    // `calloc` is accepted by sema but rejected while building the LLVM module
    // because the precise GC runtime depends on the C library symbol. Passing
    // this source under --check-frontend proves that codegen was skipped.
    let source = "fn calloc(value: i64) -> i64 { value }\nfn main() -> i64 { calloc(0) }\n";
    let (dir, result) = run_compiler_with_args(
        source,
        "check-frontend-mode",
        &["--check-frontend", "--gc=precise"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("checked"));
    assert!(!dir.join("a.out").exists());
    assert!(!dir.join("a.o").exists());
    let _ = fs::remove_dir_all(dir);

    let (dir, result) = run_compiler_with_args(
        source,
        "check-frontend-mode-codegen-error",
        &["--check", "--gc=precise"],
    );
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("conflicts with a C library function used by the precise GC runtime")
    );
    let _ = fs::remove_dir_all(dir);

    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "check-frontend-mode-conflict",
        &["--check-frontend", "-O0"],
    );
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("optimization levels cannot be used with --check-frontend")
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn emit_llvm_writes_a_verified_llvm_ir_module() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "emit-llvm",
        &["--emit-llvm", "module.ll"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    assert!(ir.contains("define i64 @vaca_main()"), "{ir}");
    assert!(ir.contains("target triple"), "{ir}");
    assert!(!dir.join("a.out").exists());
    assert!(!dir.join("a.o").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn output_modes_reject_conflicting_arguments() {
    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "output-mode-conflict",
        &["--check", "--emit-llvm", "module.ll"],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("mutually exclusive"));
    let _ = fs::remove_dir_all(dir);

    let (dir, result) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "output-mode-duplicate",
        &["--check", "--check"],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("may be specified only once"));
    let _ = fs::remove_dir_all(dir);
}

fn cli_test_dir(test_name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vacac-{test_name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn options_may_appear_before_the_source_path() {
    let dir = cli_test_dir("options-before-source");
    fs::write(dir.join("test.vca"), "fn main() -> i64 { 0 }\n").unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["--quiet", "--check", "test.vca"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.stdout.is_empty());
    assert!(!dir.join("a.out").exists());
    assert!(!dir.join("a.o").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn option_values_may_appear_before_the_source_path() {
    let dir = cli_test_dir("option-value-before-source");
    fs::write(dir.join("test.vca"), "fn main() -> i64 { 7 }\n").unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["-o", "program", "test.vca"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let run = Command::new(dir.join("program")).output().unwrap();
    assert_eq!(run.status.code(), Some(7));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn double_dash_allows_a_source_path_that_begins_with_a_dash() {
    let dir = cli_test_dir("dash-source");
    fs::write(dir.join("-program.vca"), "fn main() -> i64 { 0 }\n").unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["--check", "--", "-program.vca"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn dash_prefixed_output_paths_are_passed_safely_to_the_linker() {
    let dir = cli_test_dir("dash-output");
    fs::write(dir.join("test.vca"), "fn main() -> i64 { 5 }\n").unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["test.vca", "-o", "-E"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let executable = dir.join("-E");
    assert!(executable.exists());
    assert!(dir.join("-E.o").exists());
    let run = Command::new(&executable)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(5));
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn native_stdlib_runtime_is_linked_only_when_needed() {
    use std::os::unix::fs::PermissionsExt;

    let dir = cli_test_dir("native-stdlib-link");
    let real_cc = Command::new("sh")
        .args(["-c", "command -v cc"])
        .output()
        .unwrap();
    assert!(real_cc.status.success());
    let real_cc = String::from_utf8(real_cc.stdout).unwrap();
    let real_cc = real_cc.trim();

    let log = dir.join("cc.log");
    let wrapper = dir.join("cc");
    fs::write(
        &wrapper,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$VACAC_CC_LOG\"\nexec \"$REAL_CC\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let compile = |name: &str, args: &[&str], source: &str| {
        fs::write(dir.join(format!("{name}.vca")), source).unwrap();
        let result = Command::new(compiler_bin())
            .current_dir(&dir)
            .arg(format!("{name}.vca"))
            .args(args)
            .arg("-o")
            .arg(name)
            .env("PATH", &path)
            .env("VACAC_CC_LOG", &log)
            .env("REAL_CC", real_cc)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let link_log = fs::read_to_string(&log).unwrap();
        fs::remove_file(&log).unwrap();
        link_log
    };

    let plain_log = compile("plain", &[], "fn main() -> i64 { 0 }\n");
    assert!(plain_log.contains("vaca_gc.o"), "{plain_log}");
    assert!(plain_log.contains("vaca_concurrency.o"), "{plain_log}");
    assert!(plain_log.contains("-pthread"), "{plain_log}");
    assert!(!plain_log.contains("vaca_stdlib.o"), "{plain_log}");
    assert!(!plain_log.contains("-std=c11"), "{plain_log}");
    assert!(!plain_log.contains("runtime/gc.c"), "{plain_log}");
    assert!(!plain_log.contains("runtime/stdlib.c"), "{plain_log}");

    let plain_off_log = compile("plain-off", &["--gc=off"], "fn main() -> i64 { 0 }\n");
    assert!(!plain_off_log.contains("vaca_gc.o"), "{plain_off_log}");
    assert!(!plain_off_log.contains("vaca_stdlib.o"), "{plain_off_log}");

    let fs_source =
        "use std::fs::exists;\nfn main() -> i64 { if exists(\".\") { 0 } else { 1 } }\n";
    let fs_log = compile("fs", &[], fs_source);
    assert!(fs_log.contains("vaca_gc.o"), "{fs_log}");
    assert!(fs_log.contains("vaca_stdlib.o"), "{fs_log}");
    assert!(!fs_log.contains("-std=c11"), "{fs_log}");
    assert!(!fs_log.contains("runtime/gc.c"), "{fs_log}");
    assert!(!fs_log.contains("runtime/stdlib.c"), "{fs_log}");

    let fs_off_log = compile("fs-off", &["--gc=off"], fs_source);
    assert!(!fs_off_log.contains("vaca_gc.o"), "{fs_off_log}");
    assert!(fs_off_log.contains("vaca_stdlib.o"), "{fs_off_log}");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn output_paths_that_match_the_source_file_are_rejected() {
    for (label, args) in [
        ("executable", vec!["test.vca", "-o", "test.vca"]),
        ("object", vec!["--emit-obj", "test.vca", "test.vca"]),
        ("llvm", vec!["--emit-llvm", "test.vca", "test.vca"]),
    ] {
        let dir = cli_test_dir(&format!("collision-source-{label}"));
        let source = "fn main() -> i64 { 0 }\n";
        fs::write(dir.join("test.vca"), source).unwrap();
        let result = Command::new(compiler_bin())
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            !result.status.success(),
            "{label}: compiler unexpectedly succeeded"
        );
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains("would overwrite the source file"),
            "{label}: {stderr}"
        );
        assert_eq!(
            fs::read_to_string(dir.join("test.vca")).unwrap(),
            source,
            "{label}: source file was modified"
        );
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn output_paths_that_match_the_derived_object_are_rejected() {
    let dir = cli_test_dir("collision-derived-object");
    let source = "fn main() -> i64 { 0 }\n";
    fs::write(dir.join("test.vca"), source).unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["test.vca", "-o", "test.vca"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("would overwrite the source file"));
    assert_eq!(fs::read_to_string(dir.join("test.vca")).unwrap(), source);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn executable_and_object_outputs_must_differ() {
    let dir = cli_test_dir("collision-object-executable");
    fs::write(dir.join("test.vca"), "fn main() -> i64 { 0 }\n").unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["test.vca", "-o", "program.o"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("is the same as the executable output path")
    );
    assert!(!dir.join("program.o").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn output_paths_that_match_link_object_inputs_are_rejected() {
    let dir = cli_test_dir("collision-link-object");
    fs::write(dir.join("test.vca"), "fn main() -> i64 { 0 }\n").unwrap();
    let object = dir.join("support.o");
    let object_bytes = b"not a real object file";
    fs::write(&object, object_bytes).unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["test.vca", "--link-object", "support.o", "-o", "support"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("would overwrite the linker input"));
    assert_eq!(fs::read(&object).unwrap(), object_bytes);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn dotted_output_paths_still_detect_source_collisions() {
    let dir = cli_test_dir("collision-dotted-path");
    let source = "fn main() -> i64 { 0 }\n";
    fs::create_dir_all(dir.join("nested")).unwrap();
    fs::write(dir.join("test.vca"), source).unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["test.vca", "-o", "nested/../test.vca"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("would overwrite the source file"));
    assert_eq!(fs::read_to_string(dir.join("test.vca")).unwrap(), source);
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn hard_linked_output_paths_cannot_overwrite_the_source_file() {
    let dir = cli_test_dir("collision-hard-link");
    let source = "fn main() -> i64 { 0 }\n";
    fs::write(dir.join("test.vca"), source).unwrap();
    fs::hard_link(dir.join("test.vca"), dir.join("alias.vca")).unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["test.vca", "-o", "alias.vca"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("would overwrite the source file"));
    assert_eq!(fs::read_to_string(dir.join("test.vca")).unwrap(), source);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn outputs_cannot_overwrite_a_module_source_file() {
    let dir = cli_test_dir("collision-module-source");
    let module_source = "pub fn value() -> i64 { 7 }\n";
    fs::write(
        dir.join("main.vca"),
        "mod child;\nfn main() -> i64 { child::value() }\n",
    )
    .unwrap();
    fs::write(dir.join("child.vca"), module_source).unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .args(["main.vca", "-o", "child.vca"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("would overwrite the source file"),
        "{stderr}"
    );
    assert!(stderr.contains("child.vca"), "{stderr}");
    assert_eq!(
        fs::read_to_string(dir.join("child.vca")).unwrap(),
        module_source
    );
    let _ = fs::remove_dir_all(dir);
}
#[test]
fn runtime_object_paths_beginning_with_a_dash_reach_the_linker_as_files() {
    let dir = cli_test_dir("runtime-object-dash-tmpdir");
    fs::create_dir_all(dir.join("-dash")).unwrap();
    fs::write(dir.join("main.vca"), "fn main() -> i64 { 0 }\n").unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .env("TMPDIR", "-dash")
        .args(["main.vca", "-o", "program"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "linker rejected escaped runtime object paths: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let run = Command::new(dir.join("program")).output().unwrap();
    assert_eq!(run.status.code(), Some(0));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn native_stdlib_object_path_beginning_with_a_dash_reaches_the_linker_as_a_file() {
    let dir = cli_test_dir("native-stdlib-object-dash-tmpdir");
    fs::create_dir_all(dir.join("-dash")).unwrap();
    fs::write(
        dir.join("main.vca"),
        "use std::time::monotonic_millis;\nfn main() -> i64 { if monotonic_millis() >= 0 { 0 } else { 1 } }\n",
    )
    .unwrap();
    let result = Command::new(compiler_bin())
        .current_dir(&dir)
        .env("TMPDIR", "-dash")
        .args(["main.vca", "-o", "program", "--gc=off"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "linker rejected escaped stdlib runtime object paths: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let run = Command::new(dir.join("program")).output().unwrap();
    assert_eq!(run.status.code(), Some(0));
    let _ = fs::remove_dir_all(dir);
}
