use crate::ast::Program;
use crate::diagnostic::{Diagnostic, DiagnosticSet};
use std::path::Path;

mod generics;
mod loader;
mod prune;
mod resolve;
mod stdlib;
mod traits;

/// Whether a module belongs to the embedded standard library.
pub(crate) fn is_std_module(module: &str) -> bool {
    module == "std" || module.starts_with("std::")
}

pub(crate) fn load(root: &Path) -> Result<Program, DiagnosticSet> {
    let mut program = loader::load(root)?;
    resolve::resolve_names(&mut program).map_err(|error| with_source(&program, error))?;
    prune::prune_unused_std(&mut program);
    program.modules.clear();
    let traits = traits::prepare(&mut program).map_err(|error| with_source(&program, error))?;
    generics::monomorphize(&mut program, &traits).map_err(|error| with_source(&program, error))?;
    prune::prune_unreachable_std(&mut program);
    program.functions_are_qualified = true;
    Ok(program)
}

/// Attach the originating file and source excerpt to diagnostics that were
/// created with a span but never mapped back through `program.sources`.
fn with_source(program: &Program, error: Diagnostic) -> Diagnostic {
    error.with_sources(&program.sources)
}
