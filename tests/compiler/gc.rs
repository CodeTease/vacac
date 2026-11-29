use super::common::run_compiler_with_args;
use std::fs;
use std::process::Command;

#[test]
fn precise_roots_survive_a_collection_at_every_allocation() {
    let source = include_str!("gc/roots.vca");
    for level in ["-O0", "-O3"] {
        let name = format!("precise-roots-{level}");
        let (dir, compile) =
            run_compiler_with_args(source, &name, &["--gc=precise", level, "-o", "program"]);
        assert!(compile.status.success(), "{compile:?}");
        let run = Command::new(dir.join("program"))
            .env("VACA_GC_STRESS", "1")
            .env("VACA_GC_STATS", "1")
            .output()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(run.status.success(), "{run:?}");
        assert_eq!(
            run.stdout,
            b"only:global\nfirst:value!\nfirst:value!!\nearly:error\ndone:!\n"
        );
        let stats = String::from_utf8(run.stderr).unwrap();
        assert!(stats.contains("objects_at_exit=0"), "{stats}");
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
    let run = Command::new(dir.join("program"))
        .env("VACA_GC_STATS", "1")
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(run.status.code(), Some(7));
    assert_eq!(run.stdout, b"exit\n");
    assert!(
        String::from_utf8(run.stderr)
            .unwrap()
            .contains("objects_at_exit=0")
    );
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
