//! Precompile the bundled C runtimes so every Vaca program build only has to
//! link them. The objects are embedded by `src/main.rs`; the C sources remain
//! the canonical implementation for manual relinking and sanitizer builds.
//!
//! Also generates build metadata (git commit, target triple, LLVM linkage) for
//! the `--version` output.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    for path in [
        "runtime/gc.c",
        "runtime/stdlib.c",
        "runtime/concurrency.c",
        "runtime/threads.c",
        "runtime/vaca_gc.h",
        "runtime/vaca_concurrency.h",
        "runtime/vaca_threads.h",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }

    // Rerun if git state changes (commit, index, or HEAD target).
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/index");

    // Match the flags previously used when compiling the sources at link time.
    // The object files must not depend on the Cargo profile: a debug build of
    // the compiler still needs an optimized collector.
    let objects = cc::Build::new()
        .std("c11")
        .opt_level(2)
        .debug(false)
        .include("runtime")
        .file("runtime/gc.c")
        .file("runtime/stdlib.c")
        .file("runtime/concurrency.c")
        .file("runtime/threads.c")
        .flag_if_supported("-pthread")
        .compile_intermediates();

    let [gc, stdlib, concurrency, threads] = objects.as_slice() else {
        panic!("expected four C runtime objects, got {}", objects.len());
    };

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    fs::copy(gc, out_dir.join("vaca_gc.o"))
        .unwrap_or_else(|error| panic!("could not copy the GC runtime object: {error}"));
    fs::copy(stdlib, out_dir.join("vaca_stdlib.o")).unwrap_or_else(|error| {
        panic!("could not copy the standard-library runtime object: {error}")
    });
    fs::copy(concurrency, out_dir.join("vaca_concurrency.o"))
        .unwrap_or_else(|error| panic!("could not copy the concurrency runtime object: {error}"));
    fs::copy(threads, out_dir.join("vaca_threads.o"))
        .unwrap_or_else(|error| panic!("could not copy the thread runtime object: {error}"));

    // Generate build metadata for --version output.
    generate_build_info(&out_dir);
}

/// Write `build_info.rs` with compile-time constants for version metadata.
fn generate_build_info(out_dir: &Path) {
    let git_commit = git_commit_short();
    let target = env::var("TARGET").unwrap_or_else(|_| "unknown".to_string());
    let static_llvm = env::var("CARGO_FEATURE_STATIC_LLVM").is_ok();

    let contents = format!(
        r#"/// Short git commit hash, with "-dirty" suffix if the working tree was modified.
pub const GIT_COMMIT: &str = {git_commit:?};
/// Target triple the compiler was built for.
pub const TARGET_TRIPLE: &str = {target:?};
/// Whether LLVM was linked statically.
pub const STATIC_LLVM: bool = {static_llvm};
"#
    );

    fs::write(out_dir.join("build_info.rs"), contents).expect("failed to write build_info.rs");
}

/// Get the short git commit hash, with "-dirty" suffix if modified.
fn git_commit_short() -> String {
    // Try to get the short commit hash.
    let commit = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_string());

    let Some(commit) = commit else {
        return "unknown".to_string();
    };

    // Check if the working tree is dirty.
    let dirty = Command::new("git")
        .args(["status", "--porcelain"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .is_some_and(|out| !out.stdout.is_empty());

    if dirty {
        format!("{commit}-dirty")
    } else {
        commit
    }
}
