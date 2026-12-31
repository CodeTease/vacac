use super::is_std_module;
use crate::ast::{Block, Expr, Function, GenericParam, Param, Program, Stmt, TraitRef, Type};
use crate::collections::{HashMap, HashSet};

/// Whether a declared type mentions one of the given named types anywhere in
/// its structure.
fn type_mentions_std(ty: &Type, names: &HashSet<&str>) -> bool {
    match ty {
        Type::Named(name) => names.contains(name.as_str()),
        Type::Applied(name, arguments) => {
            names.contains(name.as_str())
                || arguments
                    .iter()
                    .any(|argument| type_mentions_std(argument, names))
        }
        Type::Array(element, _)
        | Type::Vector(element)
        | Type::Reference(element, _)
        | Type::MutableReference(element, _)
        | Type::Weak(element)
        | Type::Future(element)
        | Type::NativeTask(element)
        | Type::RawPointer(element, _) => type_mentions_std(element, names),
        Type::Tuple(elements) => elements
            .iter()
            .any(|element| type_mentions_std(element, names)),
        Type::Function(parameters, result) => {
            parameters
                .iter()
                .any(|parameter| type_mentions_std(parameter, names))
                || type_mentions_std(result, names)
        }
        Type::I64
        | Type::F32
        | Type::F64
        | Type::Bool
        | Type::Str
        | Type::Unit
        | Type::Parameter(_)
        | Type::Lifetime(_)
        | Type::SelfType => false,
    }
}

/// Whether a generic parameter's bounds carry one of the named types in their
/// type arguments, e.g. the `HashMap` in `T: Wrap<HashMap<i64, i64>>`.
fn bounds_mention_std(parameters: &[GenericParam], names: &HashSet<&str>) -> bool {
    parameters.iter().any(|parameter| {
        parameter.bounds.iter().any(|bound| {
            bound
                .type_arguments
                .iter()
                .any(|argument| type_mentions_std(argument, names))
        })
    })
}

/// Whether a function or trait-method signature mentions one of the named types
/// in its parameters, return type, or generic bounds.
fn signature_mentions_std(
    params: &[Param],
    return_type: &Type,
    generic_params: &[GenericParam],
    names: &HashSet<&str>,
) -> bool {
    params
        .iter()
        .any(|param| type_mentions_std(&param.ty, names))
        || type_mentions_std(return_type, names)
        || bounds_mention_std(generic_params, names)
}

/// Remove standard-library functions and impls that cannot be reached from
/// user code.
///
/// Loading the library always makes all names available to the resolver. Only
/// the transitive dependencies of user declarations are checked and emitted, so
/// an unused library does not consume generic instances, force file/console
/// runtime symbols into the object, or disturb user counts of generated IR.
pub(super) fn prune_unused_std(program: &mut Program) {
    let std_names: HashSet<String> = program
        .functions
        .iter()
        .filter(|function| is_std_module(&function.module))
        .map(|function| function.name.clone())
        .collect();
    if std_names.is_empty() {
        return;
    }
    let std_traits: HashSet<String> = program
        .traits
        .iter()
        .filter(|declaration| is_std_module(&declaration.module))
        .map(|declaration| declaration.name.clone())
        .collect();
    let std_globals: HashSet<String> = program
        .globals
        .iter()
        .filter(|global| is_std_module(&global.module))
        .map(|global| global.name.clone())
        .collect();
    let mut refs = References {
        std_names,
        std_traits,
        std_globals,
        reachable: HashSet::default(),
        pending: Vec::new(),
        reachable_globals: HashSet::default(),
        pending_globals: Vec::new(),
        traits: HashSet::default(),
        module: String::new(),
        qualified: String::new(),
    };

    for function in &program.functions {
        if !is_std_module(&function.module) {
            refs.module = function.module.clone();
            refs.block(&function.body);
            refs.bounds(&function.generic_params);
        }
    }
    for declaration in &program.structs {
        if !is_std_module(&declaration.module) {
            refs.module = declaration.module.clone();
            refs.bounds(&declaration.generic_params);
        }
    }
    for declaration in &program.enums {
        if !is_std_module(&declaration.module) {
            refs.module = declaration.module.clone();
            refs.bounds(&declaration.generic_params);
        }
    }
    for global in &program.globals {
        refs.module = global.module.clone();
        refs.expr(&global.value);
    }
    for implementation in &program.impls {
        if is_std_module(&implementation.module) {
            continue;
        }
        refs.module = implementation.module.clone();
        refs.trait_name(&implementation.trait_name);
        refs.bounds(&implementation.generic_params);
        for function in &implementation.functions {
            refs.block(&function.body);
            refs.bounds(&function.generic_params);
        }
    }
    for declaration in &program.traits {
        if is_std_module(&declaration.module) {
            continue;
        }
        refs.module = declaration.module.clone();
        refs.trait_name(&declaration.name);
        refs.bounds(&declaration.generic_params);
        for function in &declaration.functions {
            refs.bounds(&function.generic_params);
            if let Some(body) = &function.body {
                refs.block(body);
            }
        }
    }

    let by_name: HashMap<&str, &Function> = program
        .functions
        .iter()
        .filter(|function| is_std_module(&function.module))
        .map(|function| (function.name.as_str(), function))
        .collect();
    let by_global: HashMap<&str, &crate::ast::GlobalDecl> = program
        .globals
        .iter()
        .filter(|global| is_std_module(&global.module))
        .map(|global| (global.name.as_str(), global))
        .collect();
    refs.drain(&by_name, &by_global);

    let std_impls_present = program
        .impls
        .iter()
        .any(|implementation| is_std_module(&implementation.module));
    // A user declaration can name a standard-library type without calling any
    // std function. Instantiating `HashMap<K, V>` still proves `K: Eq + Hash`,
    // so the std impls that satisfy those bounds must survive pruning.
    let std_types: HashSet<&str> = program
        .structs
        .iter()
        .filter(|declaration| is_std_module(&declaration.module))
        .map(|declaration| declaration.name.as_str())
        .chain(
            program
                .enums
                .iter()
                .filter(|declaration| is_std_module(&declaration.module))
                .map(|declaration| declaration.name.as_str()),
        )
        .collect();
    let mentions_std_type = !std_types.is_empty()
        && (program
            .functions
            .iter()
            .filter(|function| !is_std_module(&function.module))
            .any(|function| {
                signature_mentions_std(
                    &function.params,
                    &function.return_type,
                    &function.generic_params,
                    &std_types,
                )
            })
            || program
                .structs
                .iter()
                .filter(|declaration| !is_std_module(&declaration.module))
                .any(|declaration| {
                    declaration
                        .fields
                        .iter()
                        .any(|field| type_mentions_std(&field.ty, &std_types))
                        || bounds_mention_std(&declaration.generic_params, &std_types)
                })
            || program
                .enums
                .iter()
                .filter(|declaration| !is_std_module(&declaration.module))
                .any(|declaration| {
                    declaration.variants.iter().any(|variant| {
                        variant
                            .payload
                            .iter()
                            .any(|payload| type_mentions_std(payload, &std_types))
                    }) || bounds_mention_std(&declaration.generic_params, &std_types)
                })
            || program.globals.iter().any(|global| {
                global
                    .ty
                    .as_ref()
                    .is_some_and(|ty| type_mentions_std(ty, &std_types))
            })
            || program.extern_functions.iter().any(|function| {
                function
                    .params
                    .iter()
                    .any(|param| type_mentions_std(&param.ty, &std_types))
                    || type_mentions_std(&function.return_type, &std_types)
            })
            || program
                .traits
                .iter()
                .filter(|declaration| !is_std_module(&declaration.module))
                .any(|declaration| {
                    bounds_mention_std(&declaration.generic_params, &std_types)
                        || declaration.functions.iter().any(|function| {
                            signature_mentions_std(
                                &function.params,
                                &function.return_type,
                                &function.generic_params,
                                &std_types,
                            )
                        })
                })
            || program
                .impls
                .iter()
                .filter(|implementation| !is_std_module(&implementation.module))
                .any(|implementation| {
                    implementation
                        .trait_arguments
                        .iter()
                        .any(|argument| type_mentions_std(argument, &std_types))
                        || type_mentions_std(&implementation.target, &std_types)
                        || bounds_mention_std(&implementation.generic_params, &std_types)
                        || implementation.functions.iter().any(|function| {
                            signature_mentions_std(
                                &function.params,
                                &function.return_type,
                                &function.generic_params,
                                &std_types,
                            )
                        })
                }));
    let keep_std_impls = std_impls_present
        && (!refs.reachable.is_empty() || !refs.traits.is_empty() || mentions_std_type);
    if keep_std_impls {
        for implementation in &program.impls {
            if !is_std_module(&implementation.module) {
                continue;
            }
            refs.module = implementation.module.clone();
            for function in &implementation.functions {
                refs.block(&function.body);
                refs.bounds(&function.generic_params);
            }
        }
        for declaration in &program.traits {
            if !is_std_module(&declaration.module) {
                continue;
            }
            refs.module = declaration.module.clone();
            for function in &declaration.functions {
                refs.bounds(&function.generic_params);
                if let Some(body) = &function.body {
                    refs.block(body);
                }
            }
        }
        refs.drain(&by_name, &by_global);
    }

    program.functions.retain(|function| {
        !is_std_module(&function.module) || refs.reachable.contains(&function.name)
    });
    program.globals.retain(|global| {
        !is_std_module(&global.module) || refs.reachable_globals.contains(&global.name)
    });
    program
        .impls
        .retain(|implementation| !is_std_module(&implementation.module) || keep_std_impls);
}

/// Remove standard-library functions and globals that are unreachable once
/// trait calls are direct and generic instances have concrete names.
///
/// The pass before trait preparation has to keep every std impl whenever a
/// standard-library type is mentioned, since it cannot tell which methods will
/// be selected. After specialization, impl blocks and traits are gone and the
/// remaining functions can be treated uniformly. User functions stay roots so
/// native code can continue to enter them by symbol.
pub(super) fn prune_unreachable_std(program: &mut Program) {
    let function_indices: HashMap<&str, usize> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, function)| is_std_module(&function.module))
        .map(|(index, function)| (function.name.as_str(), index))
        .collect();
    let global_indices: HashMap<&str, usize> = program
        .globals
        .iter()
        .enumerate()
        .filter(|(_, global)| is_std_module(&global.module))
        .map(|(index, global)| (global.name.as_str(), index))
        .collect();
    if function_indices.is_empty() && global_indices.is_empty() {
        return;
    }

    let (reachable_functions, reachable_globals) = {
        let mut refs = ConcreteReferences {
            functions: &function_indices,
            globals: &global_indices,
            reachable_functions: vec![false; program.functions.len()],
            reachable_globals: vec![false; program.globals.len()],
            pending: Vec::new(),
            module: String::new(),
            qualified: String::new(),
            unresolved_dispatch: false,
        };
        for (index, function) in program.functions.iter().enumerate() {
            if !is_std_module(&function.module) {
                refs.pending.push(Work::Function(index));
            }
        }
        for (index, global) in program.globals.iter().enumerate() {
            if !is_std_module(&global.module) {
                refs.pending.push(Work::Global(index));
            }
        }

        while let Some(work) = refs.pending.pop() {
            match work {
                Work::Function(index) => {
                    refs.module = program.functions[index].module.clone();
                    walk_block(&program.functions[index].body, &mut |name| refs.visit(name));
                }
                Work::Global(index) => {
                    refs.module = program.globals[index].module.clone();
                    walk_expr(&program.globals[index].value, &mut |name| refs.visit(name));
                }
            }
        }
        if refs.unresolved_dispatch {
            return;
        }
        (refs.reachable_functions, refs.reachable_globals)
    };

    let mut index = 0;
    program.functions.retain(|function| {
        let keep = !is_std_module(&function.module) || reachable_functions[index];
        index += 1;
        keep
    });
    let mut index = 0;
    program.globals.retain(|global| {
        let keep = !is_std_module(&global.module) || reachable_globals[index];
        index += 1;
        keep
    });
}

#[derive(Clone, Copy)]
enum Work {
    Function(usize),
    Global(usize),
}

struct ConcreteReferences<'program, 'map> {
    functions: &'map HashMap<&'program str, usize>,
    globals: &'map HashMap<&'program str, usize>,
    reachable_functions: Vec<bool>,
    reachable_globals: Vec<bool>,
    pending: Vec<Work>,
    /// Module owning the function or global currently being walked. Names that
    /// resolve within that module can remain bare after name resolution.
    module: String,
    /// Reusable buffer for `module::name` candidates.
    qualified: String,
    unresolved_dispatch: bool,
}

impl ConcreteReferences<'_, '_> {
    fn visit(&mut self, name: NameRef<'_>) {
        match name {
            NameRef::Function(name) => {
                let Some(index) =
                    find_reference(self.functions, &self.module, name, &mut self.qualified)
                else {
                    return;
                };
                if !self.reachable_functions[index] {
                    self.reachable_functions[index] = true;
                    self.pending.push(Work::Function(index));
                }
            }
            NameRef::Global(name) => {
                let Some(index) =
                    find_reference(self.globals, &self.module, name, &mut self.qualified)
                else {
                    return;
                };
                if !self.reachable_globals[index] {
                    self.reachable_globals[index] = true;
                    self.pending.push(Work::Global(index));
                }
            }
            // Calls are direct by this point. Leave the program untouched if
            // an unresolved dispatch construct somehow survived.
            NameRef::Trait(_) => self.unresolved_dispatch = true,
        }
    }
}

/// Resolve a reference from a standard-library body against its owning module
/// as well as literally. Same-module function and global references are left
/// bare by name resolution.
fn find_reference(
    declarations: &HashMap<&str, usize>,
    module: &str,
    name: &str,
    qualified: &mut String,
) -> Option<usize> {
    let name = name.strip_prefix("::").unwrap_or(name);
    if let Some(&index) = declarations.get(name) {
        return Some(index);
    }
    if !name.contains("::") && is_std_module(module) {
        qualified.clear();
        qualified.push_str(module);
        qualified.push_str("::");
        qualified.push_str(name);
        return declarations.get(qualified.as_str()).copied();
    }
    None
}

struct References {
    std_names: HashSet<String>,
    std_traits: HashSet<String>,
    std_globals: HashSet<String>,
    reachable: HashSet<String>,
    pending: Vec<String>,
    reachable_globals: HashSet<String>,
    pending_globals: Vec<String>,
    traits: HashSet<String>,
    /// Module that owns the declaration currently being traversed. Bare global
    /// and function names in standard-library bodies refer to this module.
    module: String,
    /// Reusable buffer for `module::name` candidates.
    qualified: String,
}

fn record_reference(
    std_names: &HashSet<String>,
    reachable: &mut HashSet<String>,
    pending: &mut Vec<String>,
    candidate: &str,
) {
    if !std_names.contains(candidate) {
        return;
    }
    let candidate = candidate.to_owned();
    if reachable.insert(candidate.clone()) {
        pending.push(candidate);
    }
}

impl References {
    fn drain(
        &mut self,
        by_name: &HashMap<&str, &Function>,
        by_global: &HashMap<&str, &crate::ast::GlobalDecl>,
    ) {
        loop {
            if let Some(name) = self.pending.pop() {
                let Some(function) = by_name.get(name.as_str()) else {
                    continue;
                };
                self.module = function.module.clone();
                self.block(&function.body);
                self.bounds(&function.generic_params);
                continue;
            }
            if let Some(name) = self.pending_globals.pop() {
                let Some(global) = by_global.get(name.as_str()) else {
                    continue;
                };
                self.module = global.module.clone();
                self.expr(&global.value);
                continue;
            }
            break;
        }
    }

    fn bounds(&mut self, parameters: &[GenericParam]) {
        for parameter in parameters {
            for bound in &parameter.bounds {
                self.bound(bound);
            }
        }
    }

    fn bound(&mut self, bound: &TraitRef) {
        self.trait_name(&bound.name);
    }

    fn trait_name(&mut self, name: &str) {
        if self.std_traits.contains(name) {
            self.traits.insert(name.to_owned());
        }
    }

    /// Match a bare standard-library name against the module currently being
    /// traversed in addition to a name that is already fully qualified.
    fn mark(&mut self, name: &str) {
        let bare = name.strip_prefix("::").unwrap_or(name);
        record_reference(
            &self.std_names,
            &mut self.reachable,
            &mut self.pending,
            bare,
        );
        if !bare.contains("::") && !self.module.is_empty() {
            self.qualified.clear();
            self.qualified.push_str(&self.module);
            self.qualified.push_str("::");
            self.qualified.push_str(bare);
            record_reference(
                &self.std_names,
                &mut self.reachable,
                &mut self.pending,
                &self.qualified,
            );
        }
    }

    fn mark_global(&mut self, name: &str) {
        let bare = name.strip_prefix("::").unwrap_or(name);
        record_reference(
            &self.std_globals,
            &mut self.reachable_globals,
            &mut self.pending_globals,
            bare,
        );
        if !bare.contains("::") && !self.module.is_empty() {
            self.qualified.clear();
            self.qualified.push_str(&self.module);
            self.qualified.push_str("::");
            self.qualified.push_str(bare);
            record_reference(
                &self.std_globals,
                &mut self.reachable_globals,
                &mut self.pending_globals,
                &self.qualified,
            );
        }
    }

    fn block(&mut self, block: &Block) {
        walk_block(block, &mut |name| self.reference(name));
    }

    fn expr(&mut self, expression: &Expr) {
        walk_expr(expression, &mut |name| self.reference(name));
    }

    fn reference(&mut self, name: NameRef<'_>) {
        match name {
            NameRef::Function(name) => self.mark(name),
            NameRef::Global(name) => self.mark_global(name),
            NameRef::Trait(name) => self.trait_name(name),
        }
    }
}

enum NameRef<'a> {
    Function(&'a str),
    Global(&'a str),
    Trait(&'a str),
}

fn walk_block(block: &Block, visit: &mut impl FnMut(NameRef<'_>)) {
    for statement in &block.statements {
        match statement {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } | Stmt::Expr(value) => {
                walk_expr(value, visit)
            }
            Stmt::If {
                condition,
                then_block,
                else_block,
            } => {
                walk_expr(condition, visit);
                walk_block(then_block, visit);
                if let Some(block) = else_block {
                    walk_block(block, visit);
                }
            }
            Stmt::While { condition, body } => {
                walk_expr(condition, visit);
                walk_block(body, visit);
            }
            Stmt::For {
                start, end, body, ..
            } => {
                walk_expr(start, visit);
                walk_expr(end, visit);
                walk_block(body, visit);
            }
            Stmt::ForArray { array, body, .. } => {
                walk_expr(array, visit);
                walk_block(body, visit);
            }
            Stmt::Break { value, .. } | Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    walk_expr(value, visit);
                }
            }
            Stmt::Continue { .. } => {}
            Stmt::AssignPlace { target, value, .. } => {
                walk_expr(target, visit);
                walk_expr(value, visit);
            }
        }
    }
    if let Some(tail) = &block.tail {
        walk_expr(tail, visit);
    }
}

fn walk_expr(expression: &Expr, visit: &mut impl FnMut(NameRef<'_>)) {
    match expression {
        Expr::Variable(name, _, _) => {
            visit(NameRef::Function(name));
            visit(NameRef::Global(name));
        }
        Expr::Call { name, args, .. } => {
            visit(NameRef::Function(name));
            for argument in args {
                walk_expr(argument, visit);
            }
        }
        Expr::CallValue { callee, args, .. } => {
            walk_expr(callee, visit);
            for argument in args {
                walk_expr(argument, visit);
            }
        }
        Expr::TraitCall {
            trait_name, args, ..
        } => {
            visit(NameRef::Trait(trait_name));
            for argument in args {
                walk_expr(argument, visit);
            }
        }
        Expr::Array(values, _) | Expr::Tuple(values, _) => {
            for value in values {
                walk_expr(value, visit);
            }
        }
        Expr::Index { array, index, .. } => {
            walk_expr(array, visit);
            walk_expr(index, visit);
        }
        Expr::Field { value, .. }
        | Expr::Unary { value, .. }
        | Expr::Await { value, .. }
        | Expr::Try { value, .. } => walk_expr(value, visit),
        Expr::Struct { fields, .. } => {
            for (_, value, _) in fields {
                walk_expr(value, visit);
            }
        }
        Expr::Binary { left, right, .. } => {
            walk_expr(left, visit);
            walk_expr(right, visit);
        }
        Expr::Lambda { body, .. } | Expr::Loop { body, .. } => walk_block(body, visit),
        Expr::If {
            condition,
            then_block,
            else_block,
            ..
        } => {
            walk_expr(condition, visit);
            walk_block(then_block, visit);
            walk_block(else_block, visit);
        }
        Expr::Match { value, arms, .. } => {
            walk_expr(value, visit);
            for arm in arms {
                walk_block(&arm.body, visit);
            }
        }
        Expr::Variant { payload, .. } => {
            if let Some(payload) = payload {
                for value in payload {
                    walk_expr(value, visit);
                }
            }
        }
        Expr::Integer(..)
        | Expr::Float32(..)
        | Expr::Float(..)
        | Expr::Bool(..)
        | Expr::String(..)
        | Expr::Null { .. }
        | Expr::Unit(..) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_reference_only_tracks_std_matches_once() {
        let std_names = crate::collections::set_from(["std::a".to_owned()]);
        let mut reachable = HashSet::default();
        let mut pending = Vec::new();
        record_reference(&std_names, &mut reachable, &mut pending, "user");
        record_reference(&std_names, &mut reachable, &mut pending, "std::a");
        record_reference(&std_names, &mut reachable, &mut pending, "std::a");
        assert_eq!(pending, ["std::a"]);
    }

    #[test]
    fn find_reference_matches_bare_and_qualified_std_names() {
        let declarations: HashMap<&str, usize> =
            crate::collections::map_from([("std::m::a", 1), ("b", 2)]);
        let mut qualified = String::from("stale");
        assert_eq!(
            find_reference(&declarations, "std::m", "a", &mut qualified),
            Some(1)
        );
        assert_eq!(qualified, "std::m::a");
        assert_eq!(
            find_reference(&declarations, "std::m", "b", &mut qualified),
            Some(2)
        );
        assert_eq!(
            find_reference(&declarations, "user::m", "a", &mut qualified),
            None
        );
    }
}
