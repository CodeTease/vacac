use super::common::{
    output_with_timeout, run_compiler_with_args, run_compiler_without_gc_override,
};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NATIVE_GC_HELPERS: AtomicUsize = AtomicUsize::new(0);

fn clear_gc_environment(command: &mut Command) {
    for name in [
        "VACA_GC_STRESS",
        "VACA_GC_STATS",
        "VACA_GC_TRACE",
        "VACA_GC_THRESHOLD",
        "VACA_GC_GROWTH",
        "VACA_GC_MAX_HEAP",
        "VACA_GC_ADAPTIVE",
        "VACA_GC_SOFT_HEAP",
        "VACA_GC_NURSERY",
        "VACA_GC_LARGE",
        "VACA_GC_GENERATIONAL",
        "VACA_GC_INCREMENTAL",
        "VACA_GC_SLICE_OBJECTS",
        "VACA_GC_SLICE_US",
        "VACA_GC_STRESS_MINOR",
        "VACA_GC_STRESS_SLICE",
        "VACA_GC_VERIFY",
        "VACA_GC_TRACE_SLICES",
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

fn build_native_helper(label: &str, source_text: &str) -> (PathBuf, PathBuf) {
    let unique = NATIVE_GC_HELPERS.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "vacac-gc-native-{label}-{}-{unique}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let source = directory.join(format!("{label}.c"));
    fs::write(&source, source_text).unwrap();
    let object = directory.join(format!("{label}.o"));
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

fn build_native_pin_helper() -> (PathBuf, PathBuf) {
    build_native_helper("pin", include_str!("gc/ffi_pin_helper.c"))
}

fn build_runtime_probe(
    label: &str,
    source_text: &str,
    runtime_defines: &[&str],
) -> (PathBuf, PathBuf) {
    let unique = NATIVE_GC_HELPERS.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "vacac-gc-{label}-probe-{}-{unique}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let runtime = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime");
    let probe_source = directory.join("probe.c");
    fs::write(&probe_source, source_text).unwrap();
    let runtime_object = directory.join("gc.o");
    let probe_object = directory.join("probe.o");
    let probe = directory.join("probe");

    let compile_runtime = Command::new("cc")
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread"])
        .arg("-I")
        .arg(&runtime)
        .args(runtime_defines)
        .arg("-c")
        .arg(runtime.join("gc.c"))
        .arg("-o")
        .arg(&runtime_object)
        .output()
        .unwrap();
    assert!(
        compile_runtime.status.success(),
        "failed to build GC runtime probe object:\n{}",
        String::from_utf8_lossy(&compile_runtime.stderr)
    );

    let compile_probe = Command::new("cc")
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
        .arg("-I")
        .arg(&runtime)
        .arg("-c")
        .arg(&probe_source)
        .arg("-o")
        .arg(&probe_object)
        .output()
        .unwrap();
    assert!(
        compile_probe.status.success(),
        "failed to build GC probe:\n{}",
        String::from_utf8_lossy(&compile_probe.stderr)
    );

    let link = Command::new("cc")
        .arg(&probe_object)
        .arg(&runtime_object)
        .arg("-pthread")
        .arg("-o")
        .arg(&probe)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "failed to link GC probe:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    (directory, probe)
}

fn build_gc_failure_probe() -> (PathBuf, PathBuf) {
    build_runtime_probe(
        "failure",
        include_str!("gc/failure_probe.c"),
        &[
            "-Dmalloc=test_malloc",
            "-Dcalloc=test_calloc",
            "-Drealloc=test_realloc",
            "-Dfree=test_free",
        ],
    )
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
fn precise_exit_finalization_is_opt_in_and_diagnostic_modes_force_it() {
    let (helper_directory, object) =
        build_native_helper("exit-probe", include_str!("gc/ffi_exit_probe_helper.c"));
    let source = r#"
        extern "C" fn register_exit_probe() -> unit;
        fn main() -> i64 {
            let value = "exit" + " probe";
            register_exit_probe();
            if value == "unused" { print(value); }
            0
        }
    "#;
    let object = object.to_str().unwrap();
    let compile = |name: &str, extra: &[&str]| {
        let mut args = vec![
            "--gc=precise",
            "-O0",
            "--link-object",
            object,
            "-o",
            "program",
        ];
        args.extend_from_slice(extra);
        let (dir, result) = run_compiler_with_args(source, name, &args);
        assert!(
            result.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        dir.join("program")
    };
    let default_program = compile("precise-exit-default", &[]);
    let finalized_program = compile("precise-exit-finalize", &["--gc-finalize"]);

    let run = run_with_gc_settings(&default_program, &[]);
    assert!(run.status.success(), "{run:?}");
    let stdout = String::from_utf8(run.stdout).unwrap();
    let objects: u64 = stdout
        .trim()
        .strip_prefix("objects_at_exit_probe=")
        .unwrap()
        .parse()
        .unwrap();
    assert!(objects > 0, "{stdout}");

    for (name, program, settings) in [
        ("finalize flag", &finalized_program, &[][..]),
        (
            "stats override",
            &default_program,
            &[("VACA_GC_STATS", "1")][..],
        ),
        (
            "verify override",
            &default_program,
            &[("VACA_GC_VERIFY", "1")][..],
        ),
    ] {
        let run = run_with_gc_settings(program, settings);
        assert!(run.status.success(), "{name}: {run:?}");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout),
            "objects_at_exit_probe=0\n",
            "{name}"
        );
        if name == "stats override" {
            let stderr = String::from_utf8_lossy(&run.stderr);
            assert!(stderr.contains("vaca_gc allocations="), "{stderr}");
        }
    }

    let _ = fs::remove_dir_all(default_program.parent().unwrap());
    let _ = fs::remove_dir_all(finalized_program.parent().unwrap());
    let _ = fs::remove_dir_all(helper_directory);
}

#[test]
fn precise_exit_finalization_flag_is_encoded_in_llvm_ir() {
    for (name, extra, expected) in [
        ("default", &[][..], "i32 0"),
        ("finalize", &["--gc-finalize"][..], "i32 1"),
    ] {
        let mut args = vec!["--gc=precise", "-O0", "--emit-llvm", "module.ll", "--quiet"];
        args.extend_from_slice(extra);
        let (dir, compile) = run_compiler_with_args(
            "fn main() -> i64 { 0 }\n",
            &format!("precise-exit-ir-{name}"),
            &args,
        );
        assert!(
            compile.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
        let call = ir
            .lines()
            .find(|line| line.contains("call void @vaca_gc_init("))
            .unwrap_or_else(|| panic!("{name}: no vaca_gc_init call in {ir}"));
        assert!(
            call.trim_end().ends_with(&format!("{expected})")),
            "{name}: {call}"
        );
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn gc_finalize_flag_rejects_modes_that_cannot_finalize_a_program() {
    let source = "fn main() -> i64 { 0 }\n";
    for (name, args, diagnostic) in [
        (
            "gc-off",
            vec!["--gc=off", "--gc-finalize"],
            "--gc-finalize cannot be used with --gc=off",
        ),
        (
            "check",
            vec!["--check", "--gc-finalize"],
            "--gc-finalize cannot be used with --check",
        ),
        (
            "check-frontend",
            vec!["--check-frontend", "--gc-finalize"],
            "--gc-finalize cannot be used with --check-frontend",
        ),
    ] {
        let (dir, result) =
            run_compiler_with_args(source, &format!("gc-finalize-invalid-{name}"), &args);
        assert!(!result.status.success(), "{name}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(diagnostic), "{name}: {stderr}");
        let _ = fs::remove_dir_all(dir);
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
    let summary = assert_gc_summary(&stats);
    let objects_at_exit: u64 = trace_field(summary, "objects_at_exit=").parse().unwrap();
    assert!(objects_at_exit > 0, "{summary}");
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
    assert!(!stats.contains(" collections=0 "), "{stats}");
}

#[test]
fn precise_inline_vectors_avoid_their_first_buffer_allocation() {
    for level in ["-O0", "-O3"] {
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/inline_vectors.vca"),
            &format!("precise-inline-vectors-{level}"),
            &["--gc=precise", level, "-o", "program"],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        let run = run_with_gc_settings(&dir.join("program"), &[]);
        fs::remove_dir_all(&dir).unwrap();
        assert!(run.status.success(), "{level}: {run:?}");
    }
}

#[test]
fn inline_vectors_work_without_precise_gc() {
    for level in ["-O0", "-O3"] {
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/legacy_vectors.vca"),
            &format!("inline-vectors-legacy-{level}"),
            &["--gc=off", level, "-o", "program"],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        let run = run_with_gc_settings(&dir.join("program"), &[]);
        fs::remove_dir_all(&dir).unwrap();
        assert!(run.status.success(), "{level}: {run:?}");
    }
}

#[test]
fn precise_native_pin_retains_inline_vector_storage_across_growth() {
    let (helper_directory, object) = build_native_pin_helper();
    for level in ["-O0", "-O3"] {
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/ffi_pin_inline.vca"),
            &format!("precise-native-pin-inline-{level}"),
            &[
                "--gc=precise",
                level,
                "--link-object",
                object.to_str().unwrap(),
                "-o",
                "program",
            ],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        for settings in [
            &[("VACA_GC_STRESS", "1")][..],
            &[("VACA_GC_SLICE_OBJECTS", "1"), ("VACA_GC_VERIFY", "1")][..],
        ] {
            let run = run_with_gc_settings(&dir.join("program"), settings);
            assert!(run.status.success(), "{level} {settings:?}: {run:?}");
        }
        fs::remove_dir_all(dir).unwrap();
    }
    fs::remove_dir_all(helper_directory).unwrap();
}

#[test]
fn precise_native_callback_reentry_keeps_pinned_allocations_alive() {
    let (helper_directory, object) =
        build_native_helper("pin-callback", include_str!("gc/ffi_pin_callback_helper.c"));
    for level in ["-O0", "-O3"] {
        let name = format!("precise-native-callback-{level}");
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/ffi_pin_callback.vca"),
            &name,
            &[
                "--gc=precise",
                level,
                "--link-object",
                object.to_str().unwrap(),
                "-o",
                "program",
            ],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        for stress in [false, true] {
            let settings: &[(&str, &str)] = if stress {
                &[("VACA_GC_STRESS", "1"), ("VACA_GC_STATS", "1")]
            } else {
                &[("VACA_GC_STATS", "1")]
            };
            let run = run_with_gc_settings(&dir.join("program"), settings);
            assert!(run.status.success(), "{level} stress={stress}: {run:?}");
            assert_eq!(
                run.stdout, b"callback:pinned\n",
                "{level} stress={stress}: {run:?}"
            );
            let stats = String::from_utf8(run.stderr).unwrap();
            assert!(
                !stats.contains(" collections=0 "),
                "{level} stress={stress}: {stats}"
            );
            assert!(
                !stats.contains("pre_exit_reclaimed=0 "),
                "{level} stress={stress}: {stats}"
            );
            assert!(
                stats.contains("objects_at_exit=0"),
                "{level} stress={stress}: {stats}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
    fs::remove_dir_all(helper_directory).unwrap();
}

#[test]
fn precise_native_root_scanner_tracks_managed_aggregates() {
    let (helper_directory, object) =
        build_native_helper("root", include_str!("gc/ffi_root_helper.c"));
    for level in ["-O0", "-O3"] {
        let name = format!("precise-native-roots-{level}");
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/ffi_roots.vca"),
            &name,
            &[
                "--gc=precise",
                level,
                "--link-object",
                object.to_str().unwrap(),
                "-o",
                "program",
            ],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        for (mode, settings) in [
            (
                "stress",
                &[("VACA_GC_STRESS", "1"), ("VACA_GC_STATS", "1")][..],
            ),
            (
                "generational",
                &[
                    ("VACA_GC_GENERATIONAL", "1"),
                    ("VACA_GC_NURSERY", "1024"),
                    ("VACA_GC_STRESS_MINOR", "1"),
                    ("VACA_GC_STATS", "1"),
                ][..],
            ),
            (
                "incremental",
                &[
                    ("VACA_GC_GENERATIONAL", "1"),
                    ("VACA_GC_INCREMENTAL", "1"),
                    ("VACA_GC_NURSERY", "1024"),
                    ("VACA_GC_THRESHOLD", "1024"),
                    ("VACA_GC_GROWTH", "0"),
                    ("VACA_GC_SLICE_OBJECTS", "16"),
                    ("VACA_GC_STATS", "1"),
                ][..],
            ),
        ] {
            let run = run_with_gc_settings(&dir.join("program"), settings);
            assert!(run.status.success(), "{level} {mode}: {run:?}");
            assert_eq!(
                run.stdout, b"rooted:label:first:element:second:element\n",
                "{level} {mode}: {run:?}"
            );
            let stats = String::from_utf8(run.stderr).unwrap();
            assert!(
                !stats.contains(" collections=0 "),
                "{level} {mode}: {stats}"
            );
            assert!(
                !stats.contains("pre_exit_reclaimed=0 "),
                "{level} {mode}: {stats}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
    fs::remove_dir_all(helper_directory).unwrap();
}

#[test]
fn precise_native_write_barrier_retains_a_young_vector_element() {
    let (helper_directory, object) = build_native_helper(
        "write-barrier",
        include_str!("gc/ffi_write_barrier_helper.c"),
    );
    for level in ["-O0", "-O3"] {
        let name = format!("precise-native-write-barrier-{level}");
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/ffi_write_barrier.vca"),
            &name,
            &[
                "--gc=precise",
                level,
                "--link-object",
                object.to_str().unwrap(),
                "-o",
                "program",
            ],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        for (mode, settings) in [
            (
                "plain",
                &[
                    ("VACA_GC_GENERATIONAL", "1"),
                    ("VACA_GC_NURSERY", "2048"),
                    ("VACA_GC_THRESHOLD", "4194304"),
                    ("VACA_GC_GROWTH", "10000"),
                ][..],
            ),
            (
                "verify-minor-stress",
                &[
                    ("VACA_GC_GENERATIONAL", "1"),
                    ("VACA_GC_NURSERY", "2048"),
                    ("VACA_GC_VERIFY", "1"),
                    ("VACA_GC_STRESS_MINOR", "1"),
                ][..],
            ),
        ] {
            let run = run_with_gc_settings(&dir.join("program"), settings);
            assert!(run.status.success(), "{level} {mode}: {run:?}");
        }
        fs::remove_dir_all(dir).unwrap();
    }
    fs::remove_dir_all(helper_directory).unwrap();
}

#[test]
fn precise_mixed_workload_covers_managed_values_and_ffi() {
    let (helper_directory, object) =
        build_native_helper("mixed-workload", include_str!("gc/mixed_workload_helper.c"));
    for level in ["-O0", "-O3"] {
        let name = format!("precise-mixed-workload-{level}");
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/mixed_workload.vca"),
            &name,
            &[
                "--gc=precise",
                level,
                "--link-object",
                object.to_str().unwrap(),
                "-o",
                "program",
            ],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        let run = run_with_gc_settings(&dir.join("program"), &[("VACA_GC_STRESS", "1")]);
        fs::remove_dir_all(dir).unwrap();
        assert!(run.status.success(), "{level}: {run:?}");
        assert_eq!(run.stdout, b"3598\nmixed:\n", "{level}: {run:?}");
    }
    fs::remove_dir_all(helper_directory).unwrap();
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
        for (mode, settings) in [
            (
                "stress",
                &[("VACA_GC_STRESS", "1"), ("VACA_GC_STATS", "1")][..],
            ),
            (
                "incremental",
                &[
                    ("VACA_GC_GENERATIONAL", "1"),
                    ("VACA_GC_INCREMENTAL", "1"),
                    ("VACA_GC_NURSERY", "256"),
                    ("VACA_GC_THRESHOLD", "256"),
                    ("VACA_GC_GROWTH", "0"),
                    ("VACA_GC_SLICE_OBJECTS", "1"),
                    ("VACA_GC_STATS", "1"),
                ][..],
            ),
        ] {
            let run = run_with_gc_settings_and_input(
                &dir.join("program"),
                settings,
                &long_line,
                &[&long_file],
            );
            assert!(run.status.success(), "{level} {mode}: {run:?}");
            assert_eq!(run.stdout, b"helpers:ok\n", "{level} {mode}: {run:?}");
            let stats = String::from_utf8(run.stderr).unwrap();
            assert!(!stats.contains("growths=0 "), "{level} {mode}: {stats}");
            assert!(
                !stats.contains("pre_exit_reclaimed=0 "),
                "{level} {mode}: {stats}"
            );
            assert!(
                stats.contains("objects_at_exit=0"),
                "{level} {mode}: {stats}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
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

fn function_ir<'a>(ir: &'a str, signature: &str) -> &'a str {
    let start = ir
        .find(signature)
        .unwrap_or_else(|| panic!("missing function {signature}"));
    let rest = &ir[start..];
    let end = rest[1..]
        .find("\ndefine ")
        .map(|offset| offset + 1)
        .unwrap_or(rest.len());
    &rest[..end]
}

fn temporary_root_allocas(function_ir: &str) -> usize {
    function_ir
        .lines()
        .filter(|line| line.contains("= alloca ") && line.contains("gc.temporary"))
        .count()
}

fn trace_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.starts_with("vaca_gc collection="))
        .collect()
}

fn assert_trace_fields(line: &str) {
    for field in [
        "collection=",
        "live_bytes_before=",
        "live_bytes_after=",
        "objects_before=",
        "objects_after=",
        "reclaimed=",
        "pause_ms=",
        "kind=",
        "young_before=",
        "old_before=",
        "young_after=",
        "old_after=",
        "promoted=",
        "remembered_slots=",
        "slices=",
        "max_slice_ms=",
    ] {
        assert!(line.contains(field), "missing {field}: {line}");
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

fn run_gc_fixture(source: &str, name: &str, level: &str, settings: &[(&str, &str)]) -> Output {
    let (dir, compile) =
        run_compiler_with_args(source, name, &["--gc=precise", level, "-o", "program"]);
    assert!(compile.status.success(), "{name} {level}: {compile:?}");
    let run = run_with_gc_settings(&dir.join("program"), settings);
    fs::remove_dir_all(dir).unwrap();
    run
}

fn trace_field<'a>(line: &'a str, name: &str) -> &'a str {
    line.split_whitespace()
        .find_map(|field| field.strip_prefix(name))
        .unwrap_or_else(|| panic!("missing {name}: {line}"))
}

fn assert_gc_summary(stderr: &str) -> &str {
    let summary = stderr
        .lines()
        .find(|line| line.starts_with("vaca_gc allocations="))
        .unwrap_or_else(|| panic!("missing exit summary: {stderr}"));
    for field in [
        "minor_collections=",
        "major_collections=",
        "promoted_objects=",
        "remembered_slots=",
        "young_bytes=",
        "old_bytes=",
        "incremental_slices=",
    ] {
        assert!(summary.contains(field), "missing {field}: {summary}");
    }
    let allocations: u64 = trace_field(summary, "allocations=").parse().unwrap();
    let reclaimed: u64 = trace_field(summary, "reclaimed=").parse().unwrap();
    let pre_exit: u64 = trace_field(summary, "pre_exit_reclaimed=").parse().unwrap();
    let at_exit: u64 = trace_field(summary, "objects_at_exit=").parse().unwrap();
    assert_eq!(reclaimed, allocations, "{summary}");
    assert_eq!(pre_exit + at_exit, allocations, "{summary}");
    summary
}

fn assert_generational_fixture(fixture: &str, name: &str) {
    for level in ["-O0", "-O3"] {
        let (dir, compile) = run_compiler_with_args(
            fixture,
            &format!("{name}-{level}"),
            &["--gc=precise", level, "-o", "program"],
        );
        assert!(compile.status.success(), "{name} {level}: {compile:?}");
        let mut settings = vec![
            ("VACA_GC_GENERATIONAL", "1"),
            ("VACA_GC_NURSERY", "2048"),
            ("VACA_GC_THRESHOLD", "4194304"),
            ("VACA_GC_GROWTH", "10000"),
            ("VACA_GC_STATS", "1"),
        ];
        for verify in [false, true] {
            for stress_minor in [false, true] {
                settings.truncate(5);
                if verify {
                    settings.push(("VACA_GC_VERIFY", "1"));
                }
                if stress_minor {
                    settings.push(("VACA_GC_STRESS_MINOR", "1"));
                }
                let run = run_with_gc_settings(&dir.join("program"), &settings);
                assert!(
                    run.status.success(),
                    "{name} {level} verify={verify} stress_minor={stress_minor}: {run:?}"
                );
                let stderr = String::from_utf8(run.stderr).unwrap();
                assert_gc_summary(&stderr);
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn precise_generational_reclaim_fixture_passes_all_modes() {
    assert_generational_fixture(
        include_str!("gc/generational_reclaim.vca"),
        "generational-reclaim",
    );
}

#[test]
fn precise_generational_promotion_fixture_passes_all_modes() {
    assert_generational_fixture(
        include_str!("gc/generational_promotion.vca"),
        "generational-promotion",
    );
}

#[test]
fn precise_generational_old_to_young_fixture_passes_all_modes() {
    assert_generational_fixture(
        include_str!("gc/generational_old_to_young.vca"),
        "generational-old-to-young",
    );
}

#[test]
fn precise_generational_vector_growth_fixture_passes_all_modes() {
    assert_generational_fixture(
        include_str!("gc/generational_vector_growth.vca"),
        "generational-vector-growth",
    );
}

#[test]
fn precise_generational_large_object_fixture_passes_all_modes() {
    assert_generational_fixture(
        include_str!("gc/generational_large_object.vca"),
        "generational-large-object",
    );
}

#[test]
fn precise_scalar_vec_fast_path_fixture_passes_all_modes() {
    assert_generational_fixture(
        include_str!("gc/scalar_vec_fast_path.vca"),
        "scalar-vec-fast-path",
    );
}

#[test]
fn precise_generational_modes_are_on_by_default_with_explicit_fallbacks() {
    let source = r#"
        use std::gc::stats;
        fn main() -> i64 {
            let index = 0;
            while index < 4000 {
                const text = "defaults:" + "churn";
                if text != "defaults:churn" { return 1; }
                index = index + 1;
            }
            print_i64(stats().minor_collections);
            print_i64(stats().major_collections);
            0
        }
    "#;
    for level in ["-O0", "-O3"] {
        let base = [
            ("VACA_GC_NURSERY", "1024"),
            ("VACA_GC_THRESHOLD", "4194304"),
            ("VACA_GC_GROWTH", "10000"),
        ];
        let run = run_gc_fixture(
            source,
            &format!("generational-defaults-{level}"),
            level,
            &base,
        );
        assert!(run.status.success(), "{level}: {run:?}");
        let text = String::from_utf8(run.stdout).unwrap();
        let counts: Vec<i64> = text.lines().map(|line| line.parse().unwrap()).collect();
        assert_eq!(counts.len(), 2, "{level}: {text}");
        assert!(
            counts[0] > 0,
            "{level}: default nursery did not collect: {text}"
        );

        let mut fallback = base.to_vec();
        fallback.push(("VACA_GC_GENERATIONAL", "0"));
        fallback.push(("VACA_GC_INCREMENTAL", "0"));
        let run = run_gc_fixture(
            source,
            &format!("generational-fallback-{level}"),
            level,
            &fallback,
        );
        assert!(run.status.success(), "{level}: {run:?}");
        let text = String::from_utf8(run.stdout).unwrap();
        let counts: Vec<i64> = text.lines().map(|line| line.parse().unwrap()).collect();
        assert_eq!(counts.len(), 2, "{level}: {text}");
        assert_eq!(counts[0], 0, "{level}: fallback ran minors: {text}");
    }
}

const INCREMENTAL_STRESS_SETTINGS: [(&str, &str); 11] = [
    ("VACA_GC_GENERATIONAL", "1"),
    ("VACA_GC_INCREMENTAL", "1"),
    ("VACA_GC_NURSERY", "2048"),
    ("VACA_GC_THRESHOLD", "1024"),
    ("VACA_GC_GROWTH", "0"),
    ("VACA_GC_SLICE_OBJECTS", "16"),
    ("VACA_GC_STRESS_SLICE", "1"),
    ("VACA_GC_VERIFY", "1"),
    ("VACA_GC_TRACE", "1"),
    ("VACA_GC_TRACE_SLICES", "1"),
    ("VACA_GC_STATS", "1"),
];

#[test]
fn precise_incremental_mutation_interleaves_slices_and_barriers() {
    for level in ["-O0", "-O3"] {
        let run = run_gc_fixture(
            include_str!("gc/incremental_mutation.vca"),
            &format!("incremental-mutation-{level}"),
            level,
            &INCREMENTAL_STRESS_SETTINGS,
        );
        assert!(run.status.success(), "{level}: {run:?}");
        let stderr = String::from_utf8(run.stderr).unwrap();
        let summary = assert_gc_summary(&stderr);
        let collections = trace_lines(&stderr);
        assert!(!collections.is_empty(), "{stderr}");
        let completed: usize = trace_field(summary, "collections=").parse().unwrap();
        assert_eq!(collections.len(), completed, "{summary}");
        let mut saw_major = false;
        for line in &collections {
            assert_trace_fields(line);
            if line.contains(" kind=major ") {
                saw_major = true;
                let slices: u64 = trace_field(line, "slices=").parse().unwrap();
                assert!(
                    slices > 0,
                    "major trace did not report incremental slices: {line}"
                );
            }
        }
        assert!(saw_major, "{stderr}");
        let slices: Vec<&str> = stderr
            .lines()
            .filter(|line| line.starts_with("vaca_gc slice="))
            .collect();
        assert!(
            slices.iter().any(|line| line.contains("phase=mark")),
            "{stderr}"
        );
        assert!(
            slices.iter().any(|line| line.contains("phase=sweep")),
            "{stderr}"
        );
    }
}

#[test]
fn precise_incremental_root_drop_reclaims_cleared_roots() {
    for level in ["-O0", "-O3"] {
        let run = run_gc_fixture(
            include_str!("gc/incremental_root_drop.vca"),
            &format!("incremental-root-drop-{level}"),
            level,
            &INCREMENTAL_STRESS_SETTINGS,
        );
        assert!(run.status.success(), "{level}: {run:?}");
    }
}

#[test]
fn precise_incremental_slice_bounds_respect_object_budget() {
    for level in ["-O0", "-O3"] {
        let run = run_gc_fixture(
            include_str!("gc/incremental_slice_bounds.vca"),
            &format!("incremental-slice-bounds-{level}"),
            level,
            &INCREMENTAL_STRESS_SETTINGS,
        );
        assert!(run.status.success(), "{level}: {run:?}");
        let stderr = String::from_utf8(run.stderr).unwrap();
        let slices: Vec<&str> = stderr
            .lines()
            .filter(|line| line.starts_with("vaca_gc slice="))
            .collect();
        assert!(!slices.is_empty(), "{stderr}");
        for line in slices {
            let work: usize = trace_field(line, "work=").parse().unwrap();
            assert!(work <= 16, "slice exceeded the object budget: {line}");
        }
        for line in trace_lines(&stderr) {
            assert_trace_fields(line);
        }
    }
}

#[test]
fn precise_captured_raw_pointer_store_barriers_the_real_owner() {
    let source = r#"
        use std::gc::collect;
        struct S { s: str }
        fn main() -> i64 {
            let v: Vec<S> = vec_new();
            vec_push(v, S { s: "oldoldoldoldold" + "x" });
            collect();
            const p = &raw mut v[0];
            const setter = fn(value: str) -> unit { (*p).s = value; };
            let value = "youngyoungyoungyoung" + "y";
            setter(value);
            value = "";
            let churn = 0;
            while churn < 200 {
                let junk = "fillerfillerfiller" + "z";
                junk = "";
                churn = churn + 1;
            }
            println(v[0].s);
            0
        }
    "#;
    for level in ["-O0", "-O3"] {
        let (dir, compile) = run_compiler_with_args(
            source,
            &format!("precise-captured-raw-pointer-{level}"),
            &["--gc=precise", level, "-o", "program"],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        for (mode, settings) in [
            (
                "verify",
                &[
                    ("VACA_GC_GENERATIONAL", "1"),
                    ("VACA_GC_NURSERY", "1024"),
                    ("VACA_GC_VERIFY", "1"),
                ][..],
            ),
            (
                "stress-minor",
                &[
                    ("VACA_GC_GENERATIONAL", "1"),
                    ("VACA_GC_NURSERY", "1024"),
                    ("VACA_GC_VERIFY", "1"),
                    ("VACA_GC_STRESS_MINOR", "1"),
                ][..],
            ),
        ] {
            let run = run_with_gc_settings(&dir.join("program"), settings);
            assert!(run.status.success(), "{level} {mode}: {run:?}");
            assert_eq!(
                run.stdout, b"youngyoungyoungyoungy\n",
                "{level} {mode}: {run:?}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn precise_generational_store_barriers_reach_heap_places_only() {
    let (dir, compile) = run_compiler_with_args(
        r#"
            struct Cell { text: str }
            fn main() -> i64 {
                let local = Cell { text: "local:" + "value" };
                local.text = "stack:" + "value";
                let cells: Vec<Cell> = vec_new();
                vec_push(cells, local);
                cells[0].text = "heap:" + "value";
                if cells[0].text == "heap:value" { 0 } else { 1 }
            }
        "#,
        "precise-generational-barrier-ir",
        &["--gc=precise", "-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let main = function_ir(&ir, "define i64 @vaca_main(");
    assert_eq!(
        main.matches("call void @vaca_gc_vec_slot_barrier").count(),
        1,
        "{main}"
    );
    assert_eq!(
        main.matches("call void @vaca_gc_slot_barrier").count(),
        0,
        "{main}"
    );
}

#[test]
fn scalar_vec_push_emits_an_inline_fast_path() {
    let source = r#"
        fn main() -> i64 {
            let values: Vec<i64> = vec_new();
            vec_push(values, 7);
            vec_push(values, 9);
            print_i64(values[0] + values[1]);
            0
        }
    "#;
    for (mode, runtime) in [
        ("--gc=precise", "vaca_gc_vec_push"),
        ("--gc=off", "vaca_vec_push"),
    ] {
        let name = format!("scalar-vec-push-ir-{}", mode.trim_start_matches("--gc="));
        let (dir, compile) = run_compiler_with_args(
            source,
            &name,
            &[mode, "-O0", "--emit-llvm", "module.ll", "--quiet"],
        );
        assert!(compile.status.success(), "{mode}: {compile:?}");
        let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
        fs::remove_dir_all(dir).unwrap();
        let main = function_ir(&ir, "define i64 @vaca_main(");
        assert!(main.contains("vec.push.fast:"), "{mode}:\n{main}");
        assert!(main.contains("vec.push.slow:"), "{mode}:\n{main}");
        assert!(
            main.contains("store i64 7, ptr %vec.push.element.address"),
            "{mode}: scalar append store missing:\n{main}"
        );
        assert_eq!(
            main.matches(&format!("call void @{runtime}(")).count(),
            2,
            "{mode}: slow path call count:\n{main}"
        );
    }
}

#[test]
fn managed_vec_push_emits_a_barrier_commit_fast_path() {
    let (dir, compile) = run_compiler_with_args(
        r#"
            fn main() -> i64 {
                let words: Vec<str> = vec_new();
                vec_push(words, "first");
                vec_push(words, "second");
                len(words) - 2
            }
        "#,
        "managed-vec-push-ir",
        &["--gc=precise", "-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let main = function_ir(&ir, "define i64 @vaca_main(");
    assert!(main.contains("vec.push.fast:"), "{main}");
    assert!(main.contains("vec.push.slow:"), "{main}");
    assert_eq!(
        main.matches("call void @vaca_gc_vec_push_commit(").count(),
        2,
        "{main}"
    );
    assert_eq!(
        main.matches("call void @vaca_gc_vec_push(").count(),
        2,
        "{main}"
    );
    let fast = &main[main.find("vec.push.fast:").unwrap()..main.find("vec.push.slow:").unwrap()];
    assert!(
        !fast.contains("vec.push.source"),
        "managed fast path should not pass the element through a stack slot:\n{fast}"
    );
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
fn precise_gc_ignores_non_heap_pointers_when_building_the_interior_index() {
    for level in ["-O0", "-O3"] {
        for stress in [false, true] {
            let run = run_gc_source(
                include_str!("gc/address_index.vca"),
                &format!("precise-address-index-{level}-{stress}"),
                level,
                stress,
            );
            assert!(run.status.success(), "{level} stress={stress}: {run:?}");
        }
    }
}

#[test]
fn precise_gc_builds_the_base_index_on_demand() {
    for level in ["-O0", "-O3"] {
        for stress in [false, true] {
            let run = run_gc_source(
                include_str!("gc/lazy_base_index.vca"),
                &format!("precise-lazy-base-{level}-{stress}"),
                level,
                stress,
            );
            assert!(run.status.success(), "{level} stress={stress}: {run:?}");
        }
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
        &[
            ("VACA_GC_THRESHOLD", "1"),
            ("VACA_GC_GROWTH", "0"),
            ("VACA_GC_GENERATIONAL", "0"),
            ("VACA_GC_INCREMENTAL", "0"),
        ],
    );
    let high = run_with_gc_settings(
        &program,
        &[
            ("VACA_GC_THRESHOLD", "1"),
            ("VACA_GC_GROWTH", "10000"),
            ("VACA_GC_GENERATIONAL", "0"),
            ("VACA_GC_INCREMENTAL", "0"),
        ],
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

    let generational = run_with_gc_settings(
        &program,
        &[
            ("VACA_GC_GENERATIONAL", "1"),
            ("VACA_GC_INCREMENTAL", "1"),
            ("VACA_GC_NURSERY", "2048"),
            ("VACA_GC_LARGE", "1024"),
            ("VACA_GC_SLICE_OBJECTS", "16"),
            ("VACA_GC_SLICE_US", "100"),
        ],
    );
    assert!(generational.status.success(), "{generational:?}");

    let limited = run_with_gc_settings(&program, &[("VACA_GC_MAX_HEAP", "1024")]);
    assert!(!limited.status.success(), "{limited:?}");
    let stderr = String::from_utf8_lossy(&limited.stderr);
    assert!(stderr.contains("managed heap limit exceeded"), "{stderr}");
    assert!(stderr.contains("VACA_GC_MAX_HEAP=1024"), "{stderr}");
    assert!(stderr.contains("site=allocate"), "{stderr}");
    assert!(stderr.contains("requested_bytes="), "{stderr}");
    assert!(stderr.contains("live_bytes="), "{stderr}");
    assert!(stderr.contains("objects="), "{stderr}");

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
        ("VACA_GC_ADAPTIVE", ""),
        ("VACA_GC_ADAPTIVE", "2"),
        ("VACA_GC_ADAPTIVE", "-1"),
        ("VACA_GC_ADAPTIVE", "yes"),
        ("VACA_GC_SOFT_HEAP", ""),
        ("VACA_GC_SOFT_HEAP", "0"),
        ("VACA_GC_SOFT_HEAP", "-1"),
        ("VACA_GC_SOFT_HEAP", "1m"),
        ("VACA_GC_GENERATIONAL", ""),
        ("VACA_GC_GENERATIONAL", "2"),
        ("VACA_GC_GENERATIONAL", "-1"),
        ("VACA_GC_INCREMENTAL", ""),
        ("VACA_GC_INCREMENTAL", "2"),
        ("VACA_GC_INCREMENTAL", "yes"),
        ("VACA_GC_NURSERY", ""),
        ("VACA_GC_NURSERY", "0"),
        ("VACA_GC_NURSERY", "-1"),
        ("VACA_GC_NURSERY", "1m"),
        ("VACA_GC_LARGE", ""),
        ("VACA_GC_LARGE", "0"),
        ("VACA_GC_LARGE", "-1"),
        ("VACA_GC_LARGE", "1k"),
        ("VACA_GC_SLICE_OBJECTS", ""),
        ("VACA_GC_SLICE_OBJECTS", "0"),
        ("VACA_GC_SLICE_OBJECTS", "-1"),
        ("VACA_GC_SLICE_US", ""),
        ("VACA_GC_SLICE_US", "0"),
        ("VACA_GC_SLICE_US", "-1"),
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

fn pacing_counts(output: &Output) -> (i64, i64) {
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let first = lines.next().unwrap().parse().unwrap();
    let second = lines.next().unwrap().parse().unwrap();
    assert!(lines.next().is_none(), "unexpected pacing output: {text}");
    (first, second)
}

#[test]
fn precise_gc_adaptive_pacing_reduces_churn_collections() {
    for level in ["-O0", "-O3"] {
        let name = format!("precise-gc-pacing-{level}");
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/pacing.vca"),
            &name,
            &["--gc=precise", level, "-o", "program"],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        let program = dir.join("program");
        let fixed = run_with_gc_settings(
            &program,
            &[
                ("VACA_GC_THRESHOLD", "1"),
                ("VACA_GC_GROWTH", "100"),
                ("VACA_GC_ADAPTIVE", "0"),
                ("VACA_GC_GENERATIONAL", "0"),
                ("VACA_GC_INCREMENTAL", "0"),
            ],
        );
        let adaptive = run_with_gc_settings(
            &program,
            &[
                ("VACA_GC_THRESHOLD", "1"),
                ("VACA_GC_GROWTH", "100"),
                ("VACA_GC_ADAPTIVE", "1"),
                ("VACA_GC_GENERATIONAL", "0"),
                ("VACA_GC_INCREMENTAL", "0"),
            ],
        );
        fs::remove_dir_all(dir).unwrap();
        assert!(fixed.status.success(), "{level}: {fixed:?}");
        assert!(adaptive.status.success(), "{level}: {adaptive:?}");
        let fixed_counts = pacing_counts(&fixed);
        let adaptive_counts = pacing_counts(&adaptive);
        assert!(
            fixed_counts.0 > 0 && fixed_counts.1 > 0,
            "{level}: fixture did not collect: {fixed_counts:?}"
        );
        assert!(
            adaptive_counts.0 < fixed_counts.0,
            "{level}: adaptive pacing should reduce first-churn collections: fixed={fixed_counts:?} adaptive={adaptive_counts:?}"
        );
        assert!(
            adaptive_counts.1 < fixed_counts.1,
            "{level}: adaptive pacing should reduce second-churn collections: fixed={fixed_counts:?} adaptive={adaptive_counts:?}"
        );
    }
}

#[test]
fn precise_gc_large_byte_budgets_keep_small_object_churn_minor() {
    let source = r#"
        fn sample(value: i64) -> i64 {
            const items: Vec<i64> = vec_new();
            vec_push(items, value);
            vec_push(items, value ^ 85);
            items[0] + items[1]
        }

        fn main() -> i64 {
            let checksum = 0;
            for index in 0..8000 {
                checksum = checksum + sample(index);
            }
            if checksum == 0 { return 1; }
            0
        }
    "#;
    for level in ["-O0", "-O3"] {
        let name = format!("precise-gc-large-budget-{level}");
        let (dir, compile) =
            run_compiler_with_args(source, &name, &["--gc=precise", level, "-o", "program"]);
        assert!(compile.status.success(), "{level}: {compile:?}");
        let program = dir.join("program");
        for (label, budget, nursery) in [
            ("threshold", "1048576", "1048576"),
            ("nursery", "4194304", "1048576"),
        ] {
            let run = run_with_gc_settings(
                &program,
                &[
                    ("VACA_GC_THRESHOLD", budget),
                    ("VACA_GC_NURSERY", nursery),
                    ("VACA_GC_TRACE", "1"),
                    ("VACA_GC_STATS", "1"),
                ],
            );
            assert!(run.status.success(), "{level} {label}: {run:?}");
            let stderr = String::from_utf8(run.stderr).unwrap();
            let lines = trace_lines(&stderr);
            assert!(!lines.is_empty(), "{level} {label}: {stderr}");
            for line in &lines {
                assert_trace_fields(line);
                assert!(
                    line.contains(" kind=minor "),
                    "{level} {label}: high byte budget fell back to a major collection: {line}"
                );
            }
            let summary = assert_gc_summary(&stderr);
            let minors: u64 = trace_field(summary, "minor_collections=").parse().unwrap();
            let majors: u64 = trace_field(summary, "major_collections=").parse().unwrap();
            let promoted: u64 = trace_field(summary, "promoted_objects=").parse().unwrap();
            assert!(minors > 0, "{level} {label}: expected minors: {summary}");
            assert_eq!(majors, 0, "{level} {label}: unexpected majors: {summary}");
            assert_eq!(
                promoted, 0,
                "{level} {label}: unexpected promotions: {summary}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn precise_gc_weak_slot_creation_keeps_bounded_minors_firing() {
    let source = r#"
        fn main() -> i64 {
            let sum = 0;
            for index in 0..20000 {
                const v: Vec<i64> = vec_new();
                vec_push(v, index);
                const w = weak_new(v);
                if weak_is_alive(w) { sum = sum + 1; }
            }
            0
        }
    "#;
    for level in ["-O0", "-O3"] {
        let name = format!("precise-gc-weak-slot-jump-{level}");
        let (dir, compile) =
            run_compiler_with_args(source, &name, &["--gc=precise", level, "-o", "program"]);
        assert!(compile.status.success(), "{level}: {compile:?}");
        let program = dir.join("program");
        let run = run_with_gc_settings(
            &program,
            &[
                ("VACA_GC_THRESHOLD", "8388608"),
                ("VACA_GC_NURSERY", "8388608"),
                ("VACA_GC_TRACE", "1"),
                ("VACA_GC_STATS", "1"),
            ],
        );
        assert!(run.status.success(), "{level}: {run:?}");
        let stderr = String::from_utf8(run.stderr).unwrap();
        let lines = trace_lines(&stderr);
        assert!(!lines.is_empty(), "{level}: {stderr}");
        for line in &lines {
            assert_trace_fields(line);
            assert!(
                line.contains(" kind=minor "),
                "{level}: bounded work fell back to a major collection: {line}"
            );
        }
        let summary = assert_gc_summary(&stderr);
        let minors: u64 = trace_field(summary, "minor_collections=").parse().unwrap();
        let majors: u64 = trace_field(summary, "major_collections=").parse().unwrap();
        assert!(
            minors > 5,
            "{level}: bounded-work trigger stopped firing: {summary}"
        );
        assert_eq!(majors, 0, "{level}: unexpected majors: {summary}");
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn precise_gc_soft_limit_triggers_early_collections() {
    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/settings.vca"),
        "precise-gc-soft-limit",
        &["--gc=precise", "-O3", "-o", "program"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let run = run_with_gc_settings(
        &dir.join("program"),
        &[("VACA_GC_SOFT_HEAP", "4096"), ("VACA_GC_TRACE", "1")],
    );
    fs::remove_dir_all(dir).unwrap();
    assert!(run.status.success(), "{run:?}");
    let stderr = String::from_utf8_lossy(&run.stderr);
    let lines = trace_lines(&stderr);
    assert!(
        lines.iter().any(|line| line.contains(" reason=soft ")),
        "{stderr}"
    );
    for line in &lines {
        assert_trace_fields(line);
        assert!(
            line.contains(" budget_bytes=") && line.contains(" growth_percent="),
            "missing pacing fields: {line}"
        );
    }
}

#[test]
fn precise_gc_failure_diagnostics_identify_the_failed_operation_and_heap_state() {
    let (directory, probe) = build_gc_failure_probe();
    for (mode, site, message, objects) in [
        (
            "allocation",
            "allocate",
            "managed heap allocation failed",
            "0",
        ),
        (
            "metadata",
            "base_rehash",
            "cannot allocate the GC metadata table",
            "1",
        ),
        (
            "address-index",
            "address_index",
            "cannot allocate the GC address index",
            "1",
        ),
        (
            "root",
            "root_register",
            "cannot allocate a native GC root",
            "0",
        ),
    ] {
        let mut command = Command::new(&probe);
        clear_gc_environment(&mut command);
        let run = command
            .arg(mode)
            .env("VACA_GC_STATS", "1")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.status.code(), Some(1), "{mode}: {run:?}");
        assert!(stderr.contains(message), "{mode}: {stderr}");
        assert!(stderr.contains(&format!("site={site}")), "{mode}: {stderr}");
        assert!(stderr.contains("requested_bytes="), "{mode}: {stderr}");
        assert!(stderr.contains("live_bytes="), "{mode}: {stderr}");
        assert!(
            stderr.contains(&format!("objects={objects}")),
            "{mode}: {stderr}"
        );
        assert!(
            stderr.contains(&format!("objects_at_exit={objects}")),
            "failure must still drain the heap: {mode}: {stderr}"
        );
        let summary = assert_gc_summary(&stderr);
        assert_eq!(
            trace_field(summary, "objects_at_exit="),
            objects,
            "{mode}: {summary}"
        );
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn precise_gc_recycles_small_objects_within_a_size_class() {
    let (directory, probe) =
        build_runtime_probe("size-class", include_str!("gc/size_class_probe.c"), &[]);
    for stress in [false, true] {
        let mut command = Command::new(&probe);
        clear_gc_environment(&mut command);
        command.env("VACA_GC_STATS", "1");
        if stress {
            command.env("VACA_GC_STRESS", "1");
        }
        let run = command.output().unwrap();
        assert_eq!(
            run.status.code(),
            Some(0),
            "size-class probe failed (stress={stress}): {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let stats = String::from_utf8(run.stderr).unwrap();
        assert!(stats.contains("objects_at_exit=64"), "{stats}");
        assert!(!stats.contains(" collections=0 "), "{stats}");
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn precise_gc_coordinates_multiple_native_mutators() {
    let (directory, probe) = build_runtime_probe(
        "multi-mutator",
        include_str!("gc/multi_mutator_probe.c"),
        &[],
    );
    for stress in [false, true] {
        let mut command = Command::new(&probe);
        clear_gc_environment(&mut command);
        command.env("VACA_GC_STATS", "1");
        if stress {
            command.env("VACA_GC_STRESS", "1");
        }
        let run = output_with_timeout(&mut command);
        assert_eq!(
            run.status.code(),
            Some(0),
            "multi-mutator probe failed (stress={stress}): {}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn precise_gc_trace_reports_each_collection_and_keeps_the_exit_summary() {
    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/trace.vca"),
        "precise-gc-trace",
        &["--gc=precise", "-O3", "-o", "program"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let program = dir.join("program");

    let quiet = run_with_gc_settings(&program, &[]);
    assert!(quiet.status.success(), "{quiet:?}");
    let quiet_stderr = String::from_utf8_lossy(&quiet.stderr);
    assert!(
        !quiet_stderr.contains("vaca_gc collection="),
        "trace must be opt-in: {quiet_stderr}"
    );

    let budget = run_with_gc_settings(
        &program,
        &[
            ("VACA_GC_TRACE", "1"),
            ("VACA_GC_THRESHOLD", "1"),
            ("VACA_GC_GROWTH", "0"),
            ("VACA_GC_GENERATIONAL", "0"),
            ("VACA_GC_INCREMENTAL", "0"),
        ],
    );
    assert!(budget.status.success(), "{budget:?}");
    let budget_stderr = String::from_utf8_lossy(&budget.stderr);
    let budget_lines = trace_lines(&budget_stderr);
    assert!(
        budget_lines
            .iter()
            .any(|line| line.contains(" reason=budget ")),
        "{budget_stderr}"
    );
    assert!(
        budget_lines
            .iter()
            .any(|line| line.contains(" reason=explicit ")),
        "{budget_stderr}"
    );
    for line in &budget_lines {
        assert!(
            line.contains(" reason=budget ") || line.contains(" reason=explicit "),
            "unexpected trace reason: {line}"
        );
        assert_trace_fields(line);
    }
    assert!(
        !budget_stderr.contains("vaca_gc allocations="),
        "trace should not imply the exit summary: {budget_stderr}"
    );

    let stressed = run_with_gc_settings(
        &program,
        &[
            ("VACA_GC_TRACE", "1"),
            ("VACA_GC_STRESS", "1"),
            ("VACA_GC_GENERATIONAL", "0"),
            ("VACA_GC_INCREMENTAL", "0"),
        ],
    );
    assert!(stressed.status.success(), "{stressed:?}");
    let stressed_stderr = String::from_utf8_lossy(&stressed.stderr);
    let stressed_lines = trace_lines(&stressed_stderr);
    assert!(
        stressed_lines
            .iter()
            .any(|line| line.contains(" reason=stress ")),
        "{stressed_stderr}"
    );
    assert!(
        stressed_lines
            .iter()
            .any(|line| line.contains(" reason=explicit ")),
        "{stressed_stderr}"
    );

    let limited = run_with_gc_settings(
        &program,
        &[
            ("VACA_GC_TRACE", "1"),
            ("VACA_GC_MAX_HEAP", "3000"),
            ("VACA_GC_GENERATIONAL", "0"),
            ("VACA_GC_INCREMENTAL", "0"),
        ],
    );
    assert!(limited.status.success(), "{limited:?}");
    let limited_stderr = String::from_utf8_lossy(&limited.stderr);
    let limited_lines = trace_lines(&limited_stderr);
    assert!(
        limited_lines
            .iter()
            .any(|line| line.contains(" reason=limit ")),
        "{limited_stderr}"
    );

    let summarized = run_with_gc_settings(
        &program,
        &[
            ("VACA_GC_TRACE", "1"),
            ("VACA_GC_STATS", "1"),
            ("VACA_GC_STRESS", "1"),
            ("VACA_GC_GENERATIONAL", "0"),
            ("VACA_GC_INCREMENTAL", "0"),
        ],
    );
    assert!(summarized.status.success(), "{summarized:?}");
    let summarized_stderr = String::from_utf8_lossy(&summarized.stderr);
    let summary = summarized_stderr
        .lines()
        .find(|line| line.starts_with("vaca_gc allocations="))
        .expect("missing one-line exit summary");
    let collections: usize = summary
        .split_whitespace()
        .find_map(|field| field.strip_prefix("collections="))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(trace_lines(&summarized_stderr).len(), collections);
    assert_eq!(
        summarized_stderr
            .lines()
            .filter(|line| line.starts_with("vaca_gc allocations="))
            .count(),
        1
    );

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
fn precise_gc_is_the_default_mode() {
    let source = r#"
        use std::gc::is_precise;
        fn main() -> i64 { if is_precise() { 0 } else { 1 } }
    "#;
    for level in ["-O0", "-O3"] {
        let name = format!("precise-default-{level}");
        let (dir, compile) =
            run_compiler_without_gc_override(source, &name, &[level, "-o", "program"]);
        assert!(compile.status.success(), "{level}: {compile:?}");
        let run = run_with_gc_settings(&dir.join("program"), &[]);
        fs::remove_dir_all(dir).unwrap();
        assert!(run.status.success(), "{level}: {run:?}");
    }

    let (dir, compile) = run_compiler_without_gc_override(
        "fn main() -> i64 { 0 }\n",
        "precise-default-ir",
        &["-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(ir.contains("@vaca_gc_alloc"), "{ir}");
    assert!(ir.contains("@vaca_gc_enter"), "{ir}");
}

fn ir_function<'a>(ir: &'a str, name: &str) -> &'a str {
    let needle = format!(" @{name}(");
    for definition in ir.split("\ndefine ") {
        if definition
            .lines()
            .next()
            .is_some_and(|line| line.contains(&needle))
        {
            return definition.split("\n}").next().unwrap();
        }
    }
    panic!("missing IR function `{name}`:\n{ir}");
}

#[test]
fn root_frames_cover_only_functions_that_can_reach_a_collection() {
    let source = r#"
        use std::gc::collect;
        use std::str::str_len;

        extern "C" fn native_hook(value: str) -> i64;

        fn inert(value: str) -> i64 {
            str_len(value)
        }

        fn through_value(call: fn(str) -> i64, value: str) -> i64 {
            call(value)
        }

        fn native(value: str) -> i64 {
            native_hook(value)
        }

        fn allocates(value: str) -> Vec<i64> {
            let values: Vec<i64> = vec_new();
            vec_push(values, str_len(value));
            values
        }

        fn collects(value: str) -> i64 {
            collect();
            str_len(value)
        }

        fn main() -> i64 {
            inert("x");
            through_value(inert, "x");
            native("x");
            len(allocates("x"));
            collects("x")
        }
    "#;
    let (dir, compile) = run_compiler_with_args(
        source,
        "root-frame-effects",
        &["--gc=precise", "-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();

    let inert = ir_function(&ir, "inert");
    assert!(!inert.contains("@vaca_gc_enter"), "{inert}");
    assert!(!inert.contains("@vaca_gc_leave"), "{inert}");
    assert!(!inert.contains("gc.roots"), "{inert}");
    for name in ["through_value", "native", "allocates", "collects"] {
        let body = ir_function(&ir, name);
        assert!(body.contains("@vaca_gc_enter"), "{name}:\n{body}");
        assert!(body.contains("@vaca_gc_leave"), "{name}:\n{body}");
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
fn precise_native_interior_pins_survive_allocation_churn() {
    let (helper_directory, object) = build_native_pin_helper();
    for level in ["-O0", "-O3"] {
        let name = format!("precise-native-pin-churn-{level}");
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/ffi_pin_churn.vca"),
            &name,
            &[
                "--gc=precise",
                level,
                "--link-object",
                object.to_str().unwrap(),
                "-o",
                "program",
            ],
        );
        assert!(compile.status.success(), "{level}: {compile:?}");
        for stress in [false, true] {
            let settings: &[(&str, &str)] = if stress {
                &[("VACA_GC_STRESS", "1"), ("VACA_GC_STATS", "1")]
            } else {
                &[("VACA_GC_STATS", "1")]
            };
            let run = run_with_gc_settings(&dir.join("program"), settings);
            assert!(run.status.success(), "{level} stress={stress}: {run:?}");
            let stats = String::from_utf8(run.stderr).unwrap();
            assert!(
                !stats.contains(" collections=0 "),
                "{level} stress={stress}: {stats}"
            );
            assert!(
                !stats.contains("pre_exit_reclaimed=0 "),
                "{level} stress={stress}: {stats}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
    fs::remove_dir_all(helper_directory).unwrap();
}

#[test]
fn precise_gc_roots_an_indirect_callee_once() {
    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/call_value.vca"),
        "precise-call-value-roots",
        &["--gc=precise", "-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let main = function_ir(&ir, "define i64 @vaca_main(");
    // Three temporary slots: the concatenation, the indirect callee, and the
    // returned string. The comparison reuses the released concatenation slot.
    // `emit_expression` already roots the callee, so `emit_indirect_call` must
    // not add a duplicate slot even though the reused slot is still active.
    assert_eq!(temporary_root_allocas(main), 3, "{main}");
    assert!(main.contains("gc.roots = alloca [4 x"), "{main}");

    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/call_value.vca"),
        "precise-call-value-run",
        &["--gc=precise", "-O3", "-o", "program"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let run = run_with_gc_settings(&dir.join("program"), &[("VACA_GC_STRESS", "1")]);
    fs::remove_dir_all(dir).unwrap();
    assert!(run.status.success(), "{run:?}");
}

#[test]
fn precise_gc_reuses_temporary_root_slots_across_statements() {
    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/root_reuse.vca"),
        "precise-root-reuse-ir",
        &["--gc=precise", "-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let main = function_ir(&ir, "define i64 @vaca_main(");
    // Two temporary slots cover the string concatenation and the equality
    // check across every statement, instead of one permanent slot per
    // expression. The rest of the frame belongs to the string and loop
    // variable locals.
    assert_eq!(temporary_root_allocas(main), 2, "{main}");
    assert!(main.contains("gc.roots = alloca [4 x"), "{main}");

    for level in ["-O0", "-O3"] {
        let name = format!("precise-root-reuse-{level}");
        let (dir, compile) = run_compiler_with_args(
            include_str!("gc/root_reuse.vca"),
            &name,
            &["--gc=precise", level, "-o", "program"],
        );
        assert!(compile.status.success(), "{compile:?}");
        let run = run_with_gc_settings(&dir.join("program"), &[("VACA_GC_STRESS", "1")]);
        fs::remove_dir_all(dir).unwrap();
        assert!(run.status.success(), "{level}: {run:?}");
    }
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
        ("precise-gc-auto", &["--gc=auto"][..], "unsupported GC mode"),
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

#[test]
fn precise_runtime_libc_symbols_cannot_be_redefined() {
    for name in [
        "calloc",
        "clock_gettime",
        "free",
        "getenv",
        "memset",
        "qsort",
        "fprintf",
        "stderr",
    ] {
        let source = format!("fn {name}(value: i64) -> i64 {{ value }} fn main() -> i64 {{ 0 }}");
        let (dir, check) = run_compiler_with_args(
            &source,
            &format!("gc-libc-reserved-{name}"),
            &["--gc=precise", "--check"],
        );
        fs::remove_dir_all(dir).unwrap();
        assert!(!check.status.success(), "{name}: {check:?}");
        assert!(
            String::from_utf8_lossy(&check.stderr)
                .contains("conflicts with a C library function used by the precise GC runtime"),
            "{name}: {check:?}"
        );
    }
}

#[test]
fn precise_gc_scans_reference_fields_in_aggregates() {
    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/reference_aggregates.vca"),
        "precise-reference-aggregate-ir",
        &["--gc=precise", "-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(
        ir.matches("call void @vaca_gc_mark_address").count() >= 2,
        "{ir}"
    );
    for level in ["-O0", "-O3"] {
        let run = run_gc_source(
            include_str!("gc/reference_aggregates.vca"),
            &format!("precise-reference-aggregate-{level}"),
            level,
            true,
        );
        assert!(run.status.success(), "{run:?}");
    }
}

#[test]
fn precise_gc_weak_references_do_not_retain_targets() {
    for level in ["-O0", "-O3"] {
        let run = run_gc_source(
            include_str!("gc/weak.vca"),
            &format!("precise-weak-{level}"),
            level,
            true,
        );
        assert!(run.status.success(), "{run:?}");
    }

    let (dir, compile) = run_compiler_with_args(
        include_str!("gc/weak.vca"),
        "precise-weak-ir",
        &["--gc=precise", "-O0", "--emit-llvm", "module.ll", "--quiet"],
    );
    assert!(compile.status.success(), "{compile:?}");
    let ir = fs::read_to_string(dir.join("module.ll")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(ir.contains("call ptr @vaca_gc_weak_new"), "{ir}");
    assert!(ir.contains("call ptr @vaca_gc_weak_get"), "{ir}");
    assert!(ir.contains("call i64 @vaca_gc_weak_is_alive"), "{ir}");
}
