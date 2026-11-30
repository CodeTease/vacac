use super::common::run_compiler_with_args;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NATIVE_PIN_HELPERS: AtomicUsize = AtomicUsize::new(0);

fn clear_gc_environment(command: &mut Command) {
    for name in [
        "VACA_GC_STRESS",
        "VACA_GC_STATS",
        "VACA_GC_THRESHOLD",
        "VACA_GC_GROWTH",
        "VACA_GC_MAX_HEAP",
    ] {
        command.env_remove(name);
    }
}

fn run_with_gc_settings(program: &Path, settings: &[(&str, &str)]) -> Output {
    let mut command = Command::new(program);
    clear_gc_environment(&mut command);
    for &(name, value) in settings {
        command.env(name, value);
    }
    command.output().unwrap()
}

fn run_with_gc_settings_and_input(
    program: &Path,
    settings: &[(&str, &str)],
    input: &[u8],
    args: &[&Path],
) -> Output {
    let mut command = Command::new(program);
    clear_gc_environment(&mut command);
    for &(name, value) in settings {
        command.env(name, value);
    }
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn build_native_pin_helper() -> (PathBuf, PathBuf) {
    let unique = NATIVE_PIN_HELPERS.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "vacac-gc-native-pin-helper-{}-{unique}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let source = directory.join("ffi_pin_helper.c");
    fs::write(&source, include_str!("gc/ffi_pin_helper.c")).unwrap();
    let object = directory.join("ffi_pin_helper.o");
    let runtime = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime");
    let result = Command::new("cc")
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
        .arg("-I")
        .arg(&runtime)
        .arg("-c")
        .arg(&source)
        .arg("-o")
        .arg(&object)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "failed to build native GC helper:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    (directory, object)
}

#[test]
fn precise_roots_survive_a_collection_at_every_allocation() {
    let source = include_str!("gc/roots.vca");
    for level in ["-O0", "-O3"] {
        let name = format!("precise-roots-{level}");
        let (dir, compile) =
            run_compiler_with_args(source, &name, &["--gc=precise", level, "-o", "program"]);
        assert!(compile.status.success(), "{compile:?}");
        let run = run_with_gc_settings(
            &dir.join("program"),
            &[("VACA_GC_STRESS", "1"), ("VACA_GC_STATS", "1")],
        );
        fs::remove_dir_all(dir).unwrap();
        assert!(run.status.success(), "{run:?}");
        assert_eq!(
            run.stdout,
            b"only:global\nfirst:value!\nfirst:value!!\nearly:error\ndone:!\n"
        );
        let stats = String::from_utf8(run.stderr).unwrap();
        // The exit summary reports the live set before the final drain, not the
        // post-drain state.
        assert!(!stats.contains("objects_at_exit=0"), "{stats}");
        assert!(!stats.contains("pre_exit_reclaimed=0 "), "{stats}");
        assert!(stats.contains("pause_ms="), "{stats}");
        assert!(stats.contains("max_pause_ms="), "{stats}");
    }
}

#[test]
fn precise_process_exit_drains_active_frames() {
    let (dir, compile) = run_compiler_with_args(
        r#"
            use std::process::exit;
            fn done(text: str) -> unit { println(text); exit(7); }
            fn main() -> i64 { done("ex" + "it"); 0 }
        "#,
        "precise-exit",
        &["--gc=precise", "-O3", "-o", "program"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let run = run_with_gc_settings(&dir.join("program"), &[("VACA_GC_STATS", "1")]);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(run.status.code(), Some(7));
    assert_eq!(run.stdout, b"exit\n");
    let stats = String::from_utf8(run.stderr).unwrap();
    assert!(!stats.contains("objects_at_exit=0"), "{stats}");
}

#[test]
fn precise_native_pin_retains_a_managed_string_across_collections() {
    let (helper_directory, object) = build_native_pin_helper();
    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/ffi_pin.vca"),
        "precise-native-pin",
        &[
            "--gc=precise",
            "-O3",
            "--link-object",
            object.to_str().unwrap(),
            "-o",
            "program",
        ],
    );
    assert!(compile.status.success(), "{compile:?}");
    let run = run_with_gc_settings(
        &dir.join("program"),
        &[("VACA_GC_STRESS", "1"), ("VACA_GC_STATS", "1")],
    );
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(helper_directory).unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"native:held\n");
    let stats = String::from_utf8(run.stderr).unwrap();
    assert!(!stats.contains("objects_at_exit=0"), "{stats}");
    assert!(!stats.contains("collections=0 "), "{stats}");
}

#[test]
fn precise_runtime_helper_growth_survives_long_inputs() {
    let input_directory =
        std::env::temp_dir().join(format!("vacac-gc-helpers-{}", std::process::id()));
    let _ = fs::remove_dir_all(&input_directory);
    fs::create_dir_all(&input_directory).unwrap();
    let long_file = input_directory.join("long.txt");
    fs::write(&long_file, vec![b'x'; 50_000]).unwrap();
    let mut long_line = b"line:".to_vec();
    long_line.extend(std::iter::repeat_n(b'a', 19_990));
    long_line.extend_from_slice(b"end!!\r\n");

    for level in ["-O0", "-O3"] {
        let name = format!("precise-helpers-{level}");
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/helpers.vca"),
            &name,
            &["--gc=precise", level, "-o", "program"],
        );
        assert!(compile.status.success(), "{compile:?}");
        let run = run_with_gc_settings_and_input(
            &dir.join("program"),
            &[("VACA_GC_STRESS", "1"), ("VACA_GC_STATS", "1")],
            &long_line,
            &[&long_file],
        );
        fs::remove_dir_all(dir).unwrap();
        assert!(run.status.success(), "{level}: {run:?}");
        assert_eq!(run.stdout, b"helpers:ok\n", "{level}: {run:?}");
        let stats = String::from_utf8(run.stderr).unwrap();
        assert!(!stats.contains("growths=0 "), "{level}: {stats}");
        assert!(!stats.contains("pre_exit_reclaimed=0 "), "{level}: {stats}");
        assert!(stats.contains("objects_at_exit=0"), "{level}: {stats}");
    }

    fs::remove_dir_all(input_directory).unwrap();
}

#[test]
fn precise_vector_growth_and_nested_captures_survive_stress() {
    let source = include_str!("gc/growth.vca");
    for level in ["-O0", "-O3"] {
        let name = format!("precise-growth-{level}");
        let (dir, compile) =
            run_compiler_with_args(source, &name, &["--gc=precise", level, "-o", "program"]);
        assert!(compile.status.success(), "{compile:?}");
        let run = run_with_gc_settings(
            &dir.join("program"),
            &[("VACA_GC_STRESS", "1"), ("VACA_GC_STATS", "1")],
        );
        fs::remove_dir_all(dir).unwrap();
        assert!(run.status.success(), "{run:?}");
        assert_eq!(
            run.stdout,
            b"local:17|group:9:8\nlarge:123\ngroup:11:11\nlarge:299\n"
        );
        let stats = String::from_utf8(run.stderr).unwrap();
        assert!(!stats.contains("objects_at_exit=0"), "{stats}");
        assert!(!stats.contains("growths=0 "), "{stats}");
    }
}

fn run_gc_source(source: &str, name: &str, level: &str, stress: bool) -> std::process::Output {
    let (dir, compile) =
        run_compiler_with_args(source, name, &["--gc=precise", level, "-o", "program"]);
    assert!(compile.status.success(), "{compile:?}");
    let settings: &[(&str, &str)] = if stress {
        &[("VACA_GC_STRESS", "1")]
    } else {
        &[]
    };
    let run = run_with_gc_settings(&dir.join("program"), settings);
    fs::remove_dir_all(dir).unwrap();
    run
}

#[test]
fn precise_gc_stats_and_explicit_collection_are_observable() {
    for level in ["-O0", "-O3"] {
        let run = run_gc_source(
            include_str!("gc/stats.vca"),
            &format!("precise-stats-{level}"),
            level,
            false,
        );
        assert!(run.status.success(), "{run:?}");
        assert!(run.stdout.is_empty(), "{run:?}");
    }
}

#[test]
fn precise_gc_settings_validate_and_shape_pacing() {
    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/settings.vca"),
        "precise-gc-settings",
        &["--gc=precise", "-O3", "-o", "program"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let program = dir.join("program");

    let low = run_with_gc_settings(
        &program,
        &[("VACA_GC_THRESHOLD", "1"), ("VACA_GC_GROWTH", "0")],
    );
    let high = run_with_gc_settings(
        &program,
        &[("VACA_GC_THRESHOLD", "1"), ("VACA_GC_GROWTH", "10000")],
    );
    assert!(low.status.success(), "{low:?}");
    assert!(high.status.success(), "{high:?}");
    let low_collections: i64 = std::str::from_utf8(&low.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let high_collections: i64 = std::str::from_utf8(&high.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        low_collections > high_collections,
        "growth=0 collected {low_collections} times, growth=10000 collected {high_collections} times"
    );

    let capped = run_with_gc_settings(&program, &[("VACA_GC_MAX_HEAP", "1048576")]);
    assert!(capped.status.success(), "{capped:?}");

    let limited = run_with_gc_settings(&program, &[("VACA_GC_MAX_HEAP", "1024")]);
    assert!(!limited.status.success(), "{limited:?}");
    let stderr = String::from_utf8_lossy(&limited.stderr);
    assert!(stderr.contains("managed heap limit exceeded"), "{stderr}");
    assert!(stderr.contains("VACA_GC_MAX_HEAP=1024"), "{stderr}");

    for (name, value) in [
        ("VACA_GC_THRESHOLD", ""),
        ("VACA_GC_THRESHOLD", "0"),
        ("VACA_GC_THRESHOLD", "-1"),
        ("VACA_GC_THRESHOLD", "12x"),
        (
            "VACA_GC_THRESHOLD",
            "9999999999999999999999999999999999999999",
        ),
        ("VACA_GC_GROWTH", ""),
        ("VACA_GC_GROWTH", "-1"),
        ("VACA_GC_GROWTH", "2.5"),
        ("VACA_GC_GROWTH", "9999999999999999999999999999999999999999"),
        ("VACA_GC_MAX_HEAP", ""),
        ("VACA_GC_MAX_HEAP", "0"),
        ("VACA_GC_MAX_HEAP", "1k"),
        (
            "VACA_GC_MAX_HEAP",
            "9999999999999999999999999999999999999999",
        ),
    ] {
        let run = run_with_gc_settings(&program, &[(name, value)]);
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(!run.status.success(), "{name}={value:?}: {run:?}");
        assert!(
            stderr.contains("invalid") && stderr.contains(name),
            "{name}={value:?}: {stderr}"
        );
    }

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn precise_gc_reclaims_dead_roots_and_cycles_while_running() {
    for (fixture, name) in [
        (include_str!("gc/liveness.vca"), "liveness"),
        (include_str!("gc/cycles.vca"), "cycles"),
        (include_str!("gc/aggregates.vca"), "aggregates"),
    ] {
        for level in ["-O0", "-O3"] {
            let run = run_gc_source(fixture, &format!("precise-{name}-{level}"), level, false);
            assert!(run.status.success(), "{name} {level}: {run:?}");
        }
    }
}

#[test]
fn precise_gc_api_degrades_safely_without_precise_gc() {
    let (dir, compile) = run_compiler_with_args(
        r#"
            use std::gc::{collect, is_precise, stats};
            fn main() -> i64 {
                if is_precise() { return 1; }
                collect();
                let snapshot = stats();
                if snapshot.live_bytes != 0 || snapshot.object_count != 0 { return 2; }
                if snapshot.collections != 0 || snapshot.reclaimed != 0 { return 3; }
                0
            }
        "#,
        "precise-gc-api-off",
        &["--gc=off", "-O3", "-o", "program"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let run = run_with_gc_settings(&dir.join("program"), &[]);
    fs::remove_dir_all(dir).unwrap();
    assert!(run.status.success(), "{run:?}");
}

#[test]
fn precise_native_pin_sees_allocations_after_the_index_is_built() {
    let (helper_directory, object) = build_native_pin_helper();
    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/ffi_pin_index.vca"),
        "precise-native-pin-index",
        &[
            "--gc=precise",
            "-O3",
            "--link-object",
            object.to_str().unwrap(),
            "-o",
            "program",
        ],
    );
    assert!(compile.status.success(), "{compile:?}");
    for stress in [false, true] {
        let settings: &[(&str, &str)] = if stress {
            &[("VACA_GC_STRESS", "1")]
        } else {
            &[]
        };
        let run = run_with_gc_settings(&dir.join("program"), settings);
        assert!(run.status.success(), "stress={stress}: {run:?}");
    }
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(helper_directory).unwrap();
}

#[test]
fn precise_gc_cli_mode_is_validated() {
    for (name, args, diagnostic) in [
        (
            "precise-gc-duplicate",
            &["--gc=precise", "--gc=off"][..],
            "may be specified only once",
        ),
        (
            "precise-gc-unsupported",
            &["--gc=bogus"][..],
            "unsupported GC mode",
        ),
        (
            "precise-gc-missing-mode",
            &["--gc"][..],
            "unsupported GC mode",
        ),
    ] {
        let (dir, result) = run_compiler_with_args("fn main() -> i64 { 0 }\n", name, args);
        let stderr = String::from_utf8_lossy(&result.stderr);
        fs::remove_dir_all(dir).unwrap();
        assert!(!result.status.success(), "{name}: {result:?}");
        assert!(stderr.contains(diagnostic), "{name}: {stderr}");
    }

    let (dir, check) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "precise-gc-check",
        &["--gc=precise", "--check"],
    );
    assert!(check.status.success(), "{check:?}");
    fs::remove_dir_all(dir).unwrap();

    let (dir, llvm) = run_compiler_with_args(
        "fn main() -> i64 { 0 }\n",
        "precise-gc-ir",
        &["--gc=precise", "--emit-llvm", "module.ll"],
    );
    assert!(llvm.status.success(), "{llvm:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(ir.contains("@vaca_gc_alloc"), "{ir}");
    assert!(ir.contains("@vaca_gc_enter"), "{ir}");
}

#[test]
fn precise_runtime_symbols_are_reserved() {
    for (name, source) in [
        (
            "function",
            "fn vaca_gc_finish() -> unit {} fn main() -> i64 { 0 }",
        ),
        (
            "generic",
            "fn vaca_gc_finish<T>(value: T) -> T { value } fn main() -> i64 { 0 }",
        ),
        (
            "global",
            "let vaca_gc_finish: i64 = 0; fn main() -> i64 { 0 }",
        ),
        (
            "extern",
            "extern \"C\" fn vaca_gc_pin(value: str) -> unit; fn main() -> i64 { 0 }",
        ),
    ] {
        let (dir, check) =
            run_compiler_with_args(source, &format!("gc-reserved-{name}"), &["--check"]);
        fs::remove_dir_all(dir).unwrap();
        assert!(!check.status.success());
        assert!(
            String::from_utf8_lossy(&check.stderr).contains("reserved"),
            "{check:?}"
        );
    }
}
