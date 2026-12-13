//! Precompile the bundled C runtimes so every Vaca program build only has to
//! link them. The objects are embedded by `src/main.rs`; the C sources remain
//! the canonical implementation for manual relinking and sanitizer builds.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    for path in ["runtime/gc.c", "runtime/stdlib.c", "runtime/vaca_gc.h"] {
        println!("cargo:rerun-if-changed={path}");
    }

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
        .compile_intermediates();

    let [gc, stdlib] = objects.as_slice() else {
        panic!("expected two C runtime objects, got {}", objects.len());
    };

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    fs::copy(gc, out_dir.join("vaca_gc.o"))
        .unwrap_or_else(|error| panic!("could not copy the GC runtime object: {error}"));
    fs::copy(stdlib, out_dir.join("vaca_stdlib.o")).unwrap_or_else(|error| {
        panic!("could not copy the standard-library runtime object: {error}")
    });
}
