use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

mod process;
pub(crate) use process::output_with_timeout;

pub(crate) fn compiler_bin() -> OsString {
    match std::env::var_os("VACAC_TEST_BIN") {
        Some(value) => {
            let path = std::path::PathBuf::from(&value);
            if path.is_relative() {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(path)
                    .into_os_string()
            } else {
                value
            }
        }
        None => OsString::from(env!("CARGO_BIN_EXE_vacac")),
    }
}

/// The GC matrix sets `VACAC_TEST_GC` to `precise` or `off` for the whole test
/// process. Append the matching compiler flag to every invocation unless the
/// test already selects a GC mode for itself. Without the variable, the
/// compiler's default (precise) is used.
fn test_gc_args(args: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let flag = match std::env::var("VACAC_TEST_GC").as_deref() {
        Ok("precise") => "--gc=precise",
        Ok("off") => "--gc=off",
        _ => return args,
    };
    // Program arguments after a real `--` separator must not receive compiler
    // flags, and a `--` consumed as an option value is not a separator.
    let mut insert_at = args.len();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--" => {
                insert_at = index;
                break;
            }
            "--gc" => return args,
            arg if arg.starts_with("--gc=") => return args,
            "-o" | "--emit-obj" | "--link-object" | "--link-search" | "--link-lib"
            | "--emit-llvm" => index += 1,
            _ => {}
        }
        index += 1;
    }
    args.insert(insert_at, flag.to_owned());
    args
}

pub(crate) fn compile_source(
    source: &str,
    test_name: &str,
) -> (std::path::PathBuf, std::process::Output) {
    let dir = std::env::temp_dir().join(format!("vacac-{test_name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("test.vca");
    let executable = dir.join("program");
    fs::write(&source_path, source).unwrap();
    let compile = Command::new(compiler_bin())
        .arg(&source_path)
        .arg("-O0")
        .arg("-o")
        .arg(&executable)
        .args(test_gc_args(&[]))
        .output()
        .unwrap();
    (dir, compile)
}

pub(crate) fn run_compiler_with_args(
    source: &str,
    test_name: &str,
    args: &[&str],
) -> (std::path::PathBuf, std::process::Output) {
    let dir = std::env::temp_dir().join(format!("vacac-{test_name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("test.vca");
    fs::write(&source_path, source).unwrap();
    let output = output_with_timeout(
        Command::new(compiler_bin())
            .arg(&source_path)
            .args(test_gc_args(args))
            .current_dir(&dir),
    );
    (dir, output)
}

/// Like `run_compiler_with_args`, but never injects a GC-mode flag. Use this
/// only for tests that need to observe the compiler's built-in default.
pub(crate) fn run_compiler_without_gc_override(
    source: &str,
    test_name: &str,
    args: &[&str],
) -> (std::path::PathBuf, std::process::Output) {
    let dir = std::env::temp_dir().join(format!("vacac-{test_name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("test.vca");
    fs::write(&source_path, source).unwrap();
    let output = Command::new(compiler_bin())
        .arg(&source_path)
        .args(args)
        .current_dir(&dir)
        .env_remove("VACAC_TEST_GC")
        .output()
        .unwrap();
    (dir, output)
}

pub(crate) fn compile_and_run(source: &str, test_name: &str) -> std::process::Output {
    let (dir, compile) = compile_source(source, test_name);
    if !compile.status.success() {
        let error = String::from_utf8_lossy(&compile.stderr).into_owned();
        let _ = fs::remove_dir_all(dir);
        panic!("compiler failed:\n{error}");
    }
    let executable = dir.join("program");
    let run = output_with_timeout(&mut Command::new(&executable));
    let _ = fs::remove_dir_all(dir);
    run
}

pub(crate) fn compile_and_run_with_stdin(
    source: &str,
    test_name: &str,
    input: &[u8],
) -> std::process::Output {
    let (dir, compile) = compile_source(source, test_name);
    if !compile.status.success() {
        let error = String::from_utf8_lossy(&compile.stderr).into_owned();
        let _ = fs::remove_dir_all(dir);
        panic!("compiler failed:\n{error}");
    }
    let executable = dir.join("program");
    let mut child = Command::new(&executable)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let run = child.wait_with_output().unwrap();
    let _ = fs::remove_dir_all(dir);
    run
}

pub(crate) fn assert_compile_error(source: &str, test_name: &str, diagnostic: &str) {
    let (dir, compile) = run_compiler_with_args(source, test_name, &["--check"]);
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(!compile.status.success(), "compiler unexpectedly succeeded");
    assert!(
        stderr.contains(diagnostic),
        "expected diagnostic {diagnostic:?}, got:\n{stderr}"
    );
    let _ = fs::remove_dir_all(dir);
}
