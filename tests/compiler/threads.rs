use super::common::{assert_compile_error, compile_and_run, run_compiler_with_args};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn native_helper() -> PathBuf {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compiler/thread_helper.c");
    let object = std::env::temp_dir().join(format!("vacac-thread-helper-{}.o", std::process::id()));
    let status = Command::new("cc")
        .args([
            "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-pthread", "-c",
        ])
        .arg(source)
        .arg("-o")
        .arg(&object)
        .status()
        .unwrap();
    assert!(status.success());
    object
}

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
fn vaca_threads_execute_in_parallel() {
    let object = native_helper();
    let (dir, output) = run_compiler_with_args(
        r#"
        use std::thread;
        extern "C" fn thread_test_barrier() -> unit;

        fn rendezvous() -> i64 {
            thread_test_barrier();
            7
        }

        fn main() -> i64 {
            const first = thread::spawn(rendezvous);
            const second = thread::spawn(rendezvous);
            thread::join(first) + thread::join(second) - 14
        }
    "#,
        "threads-native-barrier",
        &["--run", "--link-object", object.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "status: {:?}, stdout: {}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(object);
}

#[test]
fn non_allocating_loops_reach_gc_safepoints() {
    let object = native_helper();
    let (dir, output) = run_compiler_with_args(
        r#"
        use std::thread;
        use std::gc;
        extern "C" fn thread_test_loop_start() -> unit;
        extern "C" fn thread_test_loop_finish() -> unit;
        extern "C" fn thread_test_loop_state() -> i64;
        extern "C" fn thread_test_loop_release() -> unit;

        fn main() -> i64 {
            const worker = thread::spawn(fn() -> unit {
                thread_test_loop_start();
                for value in 0..10000000 { }
                thread_test_loop_finish();
            });
            while thread_test_loop_state() == -1 { }
            gc::collect();
            const failed = thread_test_loop_state() != 0;
            thread_test_loop_release();
            thread::join(worker);
            if failed { return 1; }
            0
        }
    "#,
        "threads-loop-safepoint",
        &["--run", "--gc=precise", "--link-object", object.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "status: {:?}, stdout: {}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(object);
}

#[test]
fn spawned_threads_run_independent_async_executors() {
    assert_success(
        r#"
        use std::thread;
        use std::task;
        use std::gc;

        async fn answer() -> str {
            const text = "async:" + "managed";
            await task::yield_now();
            gc::collect();
            text
        }

        fn main() -> i64 {
            const first = thread::spawn(fn() -> str { task::block_on(answer()) });
            const second = thread::spawn(fn() -> str { task::block_on(answer()) });
            println(thread::join(first));
            println(thread::join(second));
            0
        }
    "#,
        "threads-async-executors",
        "async:managed\nasync:managed\n",
    );
}

#[test]
fn threaded_allocation_churn_survives_gc_at_o0_and_o3() {
    let source = include_str!("gc/threads.vca");
    for optimization in ["-O0", "-O3"] {
        let (dir, output) =
            run_compiler_with_args(source, "threads-gc-churn", &["--run", optimization]);
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "160\n160\n");
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn futures_cannot_migrate_between_vaca_threads() {
    let (dir, output) = run_compiler_with_args(
        r#"
        use std::thread;
        use std::task;
        async fn answer() -> i64 { 42 }
        fn main() -> i64 {
            const future = answer();
            const worker = thread::spawn(fn() -> i64 { task::block_on(future) });
            thread::join(worker)
        }
    "#,
        "threads-future-owner",
        &["--run"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("another executor"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn shared_vectors_and_mutex_protected_globals_keep_their_invariants() {
    assert_success(
        r#"
        use std::thread;
        use std::sync;

        let total = 0;

        fn main() -> i64 {
            const shared: Vec<i64> = vec_new();
            const mutex = sync::mutex_new();
            const first = thread::spawn(fn() -> unit {
                for value in 0..250 {
                    vec_push(shared, 1);
                    sync::with_lock(mutex, fn() -> unit { total = total + 1; });
                }
            });
            const second = thread::spawn(fn() -> unit {
                for value in 0..250 {
                    vec_push(shared, 2);
                    sync::with_lock(mutex, fn() -> unit { total = total + 1; });
                }
            });
            const third = thread::spawn(fn() -> unit {
                for value in 0..250 {
                    vec_push(shared, 3);
                    sync::with_lock(mutex, fn() -> unit { total = total + 1; });
                }
            });
            thread::join(first);
            thread::join(second);
            thread::join(third);
            print_i64(len(shared));
            let sum = 0;
            for value in shared { sum = sum + value; }
            print_i64(sum);
            print_i64(total);
            if len(shared) != 750 || sum != 1500 || total != 750 { return 1; }
            0
        }
    "#,
        "threads-shared-state",
        "750\n1500\n750\n",
    );
}

#[test]
fn managed_data_guards_are_emitted_only_for_thread_users() {
    let plain = "fn main() -> i64 { const values: Vec<i64> = vec_new(); vec_push(values, 1); len(values) - 1 }";
    let (plain_dir, plain_output) =
        run_compiler_with_args(plain, "thread-guards-plain", &["--emit-llvm", "plain.ll"]);
    assert!(plain_output.status.success());
    let plain_ir = fs::read_to_string(plain_dir.join("plain.ll")).unwrap();
    assert!(!plain_ir.contains("vaca_thread_data_lock"));
    let _ = fs::remove_dir_all(plain_dir);

    let (thread_dir, thread_output) = run_compiler_with_args(
        r#"
        use std::thread;
        fn main() -> i64 {
            const values: Vec<i64> = vec_new();
            const worker = thread::spawn(fn() -> unit { vec_push(values, 1); });
            thread::join(worker);
            len(values) - 1
        }
    "#,
        "thread-guards-enabled",
        &["--emit-llvm", "thread.ll"],
    );
    assert!(thread_output.status.success());
    let thread_ir = fs::read_to_string(thread_dir.join("thread.ll")).unwrap();
    assert!(thread_ir.contains("vaca_thread_data_lock"));
    let _ = fs::remove_dir_all(thread_dir);
}

#[test]
fn thread_boundaries_and_runtime_symbols_are_checked() {
    assert_compile_error(
        r#"
        use std::thread;
        fn main() -> i64 {
            let value = 1;
            const reference = &value;
            const worker = thread::spawn(fn() -> i64 { *reference });
            value = 2;
            thread::join(worker)
        }
    "#,
        "thread-borrowed-capture",
        "`thread::spawn` cannot run a closure that borrows a local binding",
    );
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
