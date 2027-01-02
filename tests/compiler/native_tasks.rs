use super::common::{assert_compile_error, run_compiler_with_args};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn native_helper(test_name: &str) -> PathBuf {
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compiler/async_native_helper.c");
    let object =
        std::env::temp_dir().join(format!("vacac-{test_name}-helper-{}.o", std::process::id()));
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

#[test]
fn native_jobs_execute_in_parallel_and_memoize_results() {
    let cpus = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1);
    if cpus < 2 {
        eprintln!("skipping native parallelism test: only one CPU is available");
        return;
    }
    let helper = native_helper("parallel");
    let object = helper.to_str().unwrap();
    let (dir, output) = run_compiler_with_args(
        r#"
        use std::task;
        async_native extern "C" fn parallel_double(value: i64) -> i64;

        async fn run() -> i64 {
            const a = parallel_double(1);
            const b = parallel_double(2);
            const c = parallel_double(3);
            const d = parallel_double(4);
            const first = await a;
            const repeated = await a;
            const total = first + repeated + await b + await c + await d;
            print_i64(total);
            total - 22
        }

        fn main() -> i64 { task::block_on(run()) }
    "#,
        "native_parallel",
        &["--run", "--link-object", object],
    );
    assert!(
        output.status.success(),
        "status: {:?}, stdout: {}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "22\n");
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(helper);
}

#[test]
fn native_jobs_memoize_two_waiters_without_parallelism() {
    let helper = native_helper("waiters");
    let object = helper.to_str().unwrap();
    let (dir, output) = run_compiler_with_args(
        r#"
        use std::task;
        async_native extern "C" fn mixed_result(left: i64, right: f64, flag: bool) -> f64;

        async fn waiter(job: NativeTask<f64>) -> f64 {
            await job
        }

        async fn run() -> i64 {
            const job = mixed_result(40, 1.25, true);
            const first = task::spawn(waiter(job));
            const second = task::spawn(waiter(job));
            const a = await first;
            const b = await second;
            if a != 41.75 || b != 41.75 { return 1; }
            0
        }

        fn main() -> i64 { task::block_on(run()) }
    "#,
        "native_two_waiters",
        &["--run", "--link-object", object],
    );
    assert!(
        output.status.success(),
        "status: {:?}, stdout: {}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(helper);
}

#[test]
fn native_job_release_wakes_parked_waiters_when_another_task_completes_job() {
    let helper = native_helper("release_waiter");
    let object = helper.to_str().unwrap();
    let (dir, output) = run_compiler_with_args(
        r#"
        use std::task;
        async_native extern "C" fn gated_double(value: i64) -> i64;
        extern "C" fn release_gated_job() -> unit;

        async fn waiter(job: NativeTask<i64>) -> i64 {
            await job
        }

        async fn late_waiter(job: NativeTask<i64>) -> i64 {
            release_gated_job();
            await job
        }

        async fn run() -> i64 {
            const job = gated_double(21);
            const first = task::spawn(waiter(job));
            const second = task::spawn(late_waiter(job));
            const a = await first;
            const b = await second;
            if a != 42 || b != 42 { return 1; }
            0
        }

        fn main() -> i64 { task::block_on(run()) }
    "#,
        "native_release_waiter",
        &["--run", "--link-object", object],
    );
    assert!(
        output.status.success(),
        "status: {:?}, stdout: {}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(helper);
}

#[test]
fn native_jobs_transport_scalar_values_and_report_callback_failure() {
    let helper = native_helper("mixed");
    let object = helper.to_str().unwrap();
    let (dir, output) = run_compiler_with_args(
        r#"
        use std::task;
        async_native extern "C" fn mixed_result(left: i64, right: f64, flag: bool) -> f64;
        async_native extern "C" fn fail_job() -> i64;

        async fn run() -> i64 {
            const job = mixed_result(40, 1.25, true);
            const value = await job;
            print_f64(value);
            if value != 41.75 { return 2; }
            if await job != value { return 2; }
            await fail_job()
        }

        fn main() -> i64 { task::block_on(run()) }
    "#,
        "native_mixed_failure",
        &["--run", "--link-object", object],
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "41.75\n");
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(helper);
}

#[test]
fn unused_async_native_declaration_has_no_link_dependency() {
    let (dir, output) = run_compiler_with_args(
        "async_native extern \"C\" fn missing_worker() -> i64; fn main() -> i64 { 0 }",
        "native_unused_declaration",
        &["--run"],
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn async_native_rejects_managed_transport_and_await_in_sync_code() {
    assert_compile_error(
        "async_native extern \"C\" fn bad(value: str) -> i64; fn main() -> i64 { 0 }",
        "native_string_transport",
        "parameters support only",
    );
    assert_compile_error(
        "async_native extern \"C\" fn bad(value: *mut i64) -> i64; fn main() -> i64 { 0 }",
        "native_pointer_transport",
        "parameters support only",
    );
    assert_compile_error(
        "async_native extern \"C\" fn bad() -> Vec<i64>; fn main() -> i64 { 0 }",
        "native_vector_result",
        "return types support only",
    );
    assert_compile_error(
        "async_native extern \"C\" fn job() -> i64; fn main() -> i64 { await job() }",
        "native_await_sync",
        "only allowed",
    );
}
