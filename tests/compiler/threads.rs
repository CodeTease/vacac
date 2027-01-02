use super::common::{assert_compile_error, compile_and_run, run_compiler_with_args};
use std::fs;

fn assert_success(source: &str, name: &str, stdout: &str) {
    let output = compile_and_run(source, name);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout);
}

#[test]
fn threads_return_and_memoize_named_lambda_and_managed_results() {
    let source = r#"
        use std::thread;

        fn named() -> i64 { 40 }

        fn main() -> i64 {
            const first = thread::spawn(named);
            const second = thread::spawn(fn() -> str { "managed:" + "result" });
            print_i64(thread::join(first));
            print_i64(thread::join(first));
            println(thread::join(second));
            0
        }
    "#;
    assert_success(source, "threads-basic", "40\n40\nmanaged:result\n");
    for optimization in ["-O0", "-O3"] {
        let (dir, output) = run_compiler_with_args(source, "threads-opt", &["--run", optimization]);
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "40\n40\nmanaged:result\n"
        );
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn threads_preserve_captures_vector_results_and_concurrent_joins() {
    assert_success(
        r#"
        use std::thread;
        use std::gc;

        fn main() -> i64 {
            const prefix = "worker";
            const handle = thread::spawn(fn() -> Vec<str> {
                const values: Vec<str> = vec_new();
                vec_push(values, prefix + ":one");
                vec_push(values, "two");
                gc::collect();
                values
            });
            const left = thread::spawn(fn() -> i64 { len(thread::join(handle)) });
            const right = thread::spawn(fn() -> i64 { len(thread::join(handle)) });
            const values = thread::join(handle);
            println(values[0]);
            println(values[1]);
            print_i64(thread::join(left) + thread::join(right));
            0
        }
    "#,
        "threads-managed-joiners",
        "worker:one\ntwo\n4\n",
    );
}

#[test]
fn dropped_thread_handles_are_drained_during_shutdown() {
    assert_success(
        r#"
        use std::thread;
        fn main() -> i64 {
            thread::spawn(fn() -> unit { println("drained"); });
            0
        }
    "#,
        "threads-dropped-drain",
        "drained\n",
    );
}

#[test]
fn thread_boundaries_and_runtime_symbols_are_checked() {
    assert_compile_error(
        r#"
        use std::thread;
        fn main() -> i64 {
            thread::spawn(fn() -> *mut i64 { null::<*mut i64>() });
            0
        }
    "#,
        "thread-raw-result",
        "thread results cannot contain",
    );
    assert_compile_error(
        r#"
        use std::thread;
        async fn work() -> i64 { 42 }
        fn main() -> i64 {
            thread::spawn(work);
            0
        }
    "#,
        "thread-future-result",
        "thread results cannot contain",
    );
    assert_compile_error(
        "fn vaca_thread_start() -> i64 { 0 } fn main() -> i64 { 0 }",
        "thread-runtime-reserved",
        "reserved",
    );
    assert_compile_error(
        r#"
        use std::thread;
        fn main() -> i64 {
            const bad = thread::Thread<i64> { state: null::<*mut i64>() };
            0
        }
    "#,
        "thread-handle-opaque",
        "private",
    );
}
