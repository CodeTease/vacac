use crate::ast::{EnumDecl, EnumVariant, GenericParam, PRELUDE_MODULE, Program, Span, Type};
use crate::collections::{HashMap, HashSet};
use crate::diagnostic::{Diagnostic, DiagnosticSet, SourceFile};
use crate::{lexer, parser};
use std::path::{Path, PathBuf};

pub(super) fn load(root: &Path) -> Result<Program, DiagnosticSet> {
    let root = std::fs::canonicalize(root).map_err(|error| {
        Diagnostic::new(format!("cannot read source file: {error}"))
            .with_file(root.display().to_string())
    })?;
    let result_span = Span {
        line: 1,
        column: 1,
        end_column: 1,
        file: None,
    };
    let mut loader = Loader {
        active: HashSet::default(),
        loaded: HashMap::default(),
        embedded: super::stdlib::files().into_iter().collect(),
        diagnostics: Vec::new(),
        program: Program {
            enums: vec![
                prelude_enum(
                    "Option",
                    &["T"],
                    &[("Some", "T"), ("None", "")],
                    result_span,
                ),
                prelude_enum(
                    "Result",
                    &["T", "E"],
                    &[("Ok", "T"), ("Err", "E")],
                    result_span,
                ),
            ],
            structs: Vec::new(),
            globals: Vec::new(),
            functions: Vec::new(),
            extern_functions: Vec::new(),
            traits: Vec::new(),
            impls: Vec::new(),
            modules: Vec::new(),
            uses: Vec::new(),
            sources: Vec::new(),
            functions_are_qualified: false,
            lambda_captures: HashMap::default(),
        },
    };
    if let Err(error) = loader.visit(&root, String::new(), None) {
        loader.diagnostics.push(error);
    }
    let std_span = Span {
        line: 1,
        column: 1,
        end_column: 1,
        file: None,
    };
    if let Err(error) = loader.visit(Path::new(super::stdlib::ROOT), "std".into(), Some(std_span)) {
        loader.diagnostics.push(error);
    }
    loader.program.modules.push(crate::ast::ModuleDecl {
        name: PRELUDE_MODULE.into(),
        span: std_span,
    });
    if !loader.diagnostics.is_empty() {
        return Err(DiagnosticSet::new(loader.diagnostics));
    }
    Ok(loader.program)
}

/// Build a compiler-provided generic enum. Prelude names live in a hidden
/// module so a user declaration with the same short name is an ordinary
/// shadowing declaration, while `?` and constructor fallbacks can identify the
/// compiler's types unambiguously after specialization.
fn prelude_enum(
    name: &str,
    parameters: &[&str],
    variants: &[(&str, &str)],
    span: Span,
) -> EnumDecl {
    EnumDecl {
        name: name.into(),
        generic_params: parameters
            .iter()
            .map(|parameter| GenericParam {
                name: (*parameter).into(),
                bounds: Vec::new(),
                span,
            })
            .collect(),
        lifetime_params: Vec::new(),
        variants: variants
            .iter()
            .map(|(variant, payload)| EnumVariant {
                name: (*variant).into(),
                payload: if payload.is_empty() {
                    Vec::new()
                } else {
                    vec![Type::Parameter((*payload).into())]
                },
                span,
            })
            .collect(),
        span,
        is_public: true,
        module: PRELUDE_MODULE.into(),
    }
}

struct Loader {
    active: HashSet<PathBuf>,
    loaded: HashMap<PathBuf, String>,
    embedded: HashMap<PathBuf, &'static str>,
    diagnostics: Vec<Diagnostic>,
    program: Program,
}

impl Loader {
    fn visit(
        &mut self,
        path: &Path,
        module: String,
        declaration_span: Option<Span>,
    ) -> Result<(), Diagnostic> {
        let embedded_source = self.embedded.get(path).copied();
        let path = if embedded_source.is_some() {
            path.to_path_buf()
        } else if synthetic_module_path(path) {
            return Err(Diagnostic::new(format!(
                "cannot load module source: embedded standard library module `{}` is missing",
                path.display()
            ))
            .with_file(path.display().to_string()));
        } else {
            std::fs::canonicalize(path).map_err(|error| {
                Diagnostic::new(format!("cannot load module source: {error}"))
                    .with_file(path.display().to_string())
            })?
        };
        if self.active.contains(&path) {
            return Err(Diagnostic::new(format!(
                "cyclic module declaration involving `{}`",
                path.display()
            ))
            .with_file(path.display().to_string()));
        }
        if let Some(first_module) = self.loaded.get(&path) {
            return Err(Diagnostic::new(format!(
                "source file is declared more than once as module `{first_module}` and `{module}`"
            ))
            .with_file(path.display().to_string()));
        }
        self.active.insert(path.clone());
        self.loaded.insert(path.clone(), module.clone());
        if !module.is_empty()
            && let Some(span) = declaration_span
        {
            self.program.modules.push(crate::ast::ModuleDecl {
                name: module.clone(),
                span,
            });
        }

        let source = match embedded_source {
            Some(source) => source.to_owned(),
            None => match std::fs::read_to_string(&path) {
                Ok(source) => source,
                Err(error) => {
                    self.active.remove(&path);
                    return Err(Diagnostic::new(format!("cannot read source file: {error}"))
                        .with_file(path.display().to_string()));
                }
            },
        };
        let source_id = self.program.sources.len();
        // Register the source before lexing so a file that fails lexing still
        // has its own identity for any diagnostic that references it later.
        if embedded_source.is_some() {
            self.program
                .sources
                .push(SourceFile::embedded(path.display().to_string(), source));
        } else {
            self.program.sources.push(SourceFile::disk(&path, source));
        }
        let source = self.program.sources[source_id].text.clone();
        let tokens = match lexer::lex_named(&source, Some(source_id)) {
            Ok(tokens) => tokens,
            Err(error) => {
                self.active.remove(&path);
                return Err(error.with_sources(&self.program.sources));
            }
        };
        let (mut parsed, diagnostics) =
            parser::Parser::new_in_module(tokens, module.clone()).parse_program();
        self.diagnostics.extend(
            diagnostics
                .into_iter()
                .map(|error| error.with_sources(&self.program.sources)),
        );

        let declarations = std::mem::take(&mut parsed.modules);
        self.program.enums.append(&mut parsed.enums);
        self.program.structs.append(&mut parsed.structs);
        self.program.globals.append(&mut parsed.globals);
        self.program.functions.append(&mut parsed.functions);
        self.program
            .extern_functions
            .append(&mut parsed.extern_functions);
        self.program.traits.append(&mut parsed.traits);
        self.program.impls.append(&mut parsed.impls);
        self.program.uses.append(&mut parsed.uses);
        for declaration in declarations {
            if declaration.name.is_empty() || declaration.name.contains("::") {
                self.diagnostics.push(Diagnostic::at(
                    declaration.span.into(),
                    "module name must be a single identifier",
                ));
                continue;
            }
            let child_module = if module.is_empty() {
                declaration.name.clone()
            } else {
                format!("{module}::{}", declaration.name)
            };
            let child = module_file_path(&path, &module, &declaration.name);
            if let Err(error) = self.visit(&child, child_module, Some(declaration.span)) {
                self.diagnostics.push(error);
            }
        }
        self.active.remove(&path);
        Ok(())
    }
}

/// The embedded standard library lives under the synthetic `<stdlib>` prefix
/// and must never be resolved against the real filesystem: a working-directory
/// file at a synthetic path would shadow the embedded source.
fn synthetic_module_path(path: &Path) -> bool {
    path.components()
        .next()
        .and_then(|component| component.as_os_str().to_str())
        == Some("<stdlib>")
}

fn module_file_path(parent: &Path, current_module: &str, child_module: &str) -> PathBuf {
    let containing_directory = parent.parent().unwrap_or_else(|| Path::new("."));
    let current_name = current_module.rsplit("::").next().unwrap_or_default();
    let directory = if !current_name.is_empty()
        && parent.file_stem().and_then(|stem| stem.to_str()) == Some(current_name)
    {
        containing_directory.join(current_name)
    } else {
        containing_directory.to_path_buf()
    };
    let flat = directory.join(format!("{child_module}.vca"));
    if synthetic_module_path(parent) {
        return flat;
    }
    if flat.is_file() {
        flat
    } else {
        let fallback = directory.join(child_module).join("mod.vca");
        if fallback.is_file() { fallback } else { flat }
    }
}
