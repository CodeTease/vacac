use crate::ast::{Block, Expr, Program, Stmt};
use std::collections::{HashMap, HashSet};

fn is_std_module(module: &str) -> bool {
    module == "std" || module.starts_with("std::")
}

/// Remove standard-library functions that cannot be reached from user code.
///
/// Loading the library always makes all names available to the resolver. Only
/// the transitive callees of user declarations are checked and emitted, so an
/// unused library does not consume generic instances, force file/console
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
    let mut reachable = HashSet::new();
    let mut pending = Vec::new();
    let record = |expr: &Expr, reachable: &mut HashSet<String>, pending: &mut Vec<String>| {
        collect_expr_references(expr, &std_names, reachable, pending);
    };

    for function in &program.functions {
        if is_std_module(&function.module) {
            continue;
        }
        collect_block_references(&function.body, &std_names, &mut reachable, &mut pending);
    }
    for global in &program.globals {
        record(&global.value, &mut reachable, &mut pending);
    }
    for implementation in &program.impls {
        if is_std_module(&implementation.module) {
            continue;
        }
        for function in &implementation.functions {
            collect_block_references(&function.body, &std_names, &mut reachable, &mut pending);
        }
    }
    for declaration in &program.traits {
        if is_std_module(&declaration.module) {
            continue;
        }
        for function in &declaration.functions {
            if let Some(body) = &function.body {
                collect_block_references(body, &std_names, &mut reachable, &mut pending);
            }
        }
    }

    let by_name: HashMap<&str, &crate::ast::Function> = program
        .functions
        .iter()
        .filter(|function| is_std_module(&function.module))
        .map(|function| (function.name.as_str(), function))
        .collect();
    while let Some(name) = pending.pop() {
        let Some(function) = by_name.get(name.as_str()) else {
            continue;
        };
        collect_block_references(&function.body, &std_names, &mut reachable, &mut pending);
    }
    program
        .functions
        .retain(|function| !is_std_module(&function.module) || reachable.contains(&function.name));
}

fn collect_block_references(
    block: &Block,
    std_names: &HashSet<String>,
    reachable: &mut HashSet<String>,
    pending: &mut Vec<String>,
) {
    for statement in &block.statements {
        match statement {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } | Stmt::Expr(value) => {
                collect_expr_references(value, std_names, reachable, pending)
            }
            Stmt::If {
                condition,
                then_block,
                else_block,
            } => {
                collect_expr_references(condition, std_names, reachable, pending);
                collect_block_references(then_block, std_names, reachable, pending);
                if let Some(block) = else_block {
                    collect_block_references(block, std_names, reachable, pending);
                }
            }
            Stmt::While { condition, body } => {
                collect_expr_references(condition, std_names, reachable, pending);
                collect_block_references(body, std_names, reachable, pending);
            }
            Stmt::For {
                start, end, body, ..
            } => {
                collect_expr_references(start, std_names, reachable, pending);
                collect_expr_references(end, std_names, reachable, pending);
                collect_block_references(body, std_names, reachable, pending);
            }
            Stmt::ForArray { array, body, .. } => {
                collect_expr_references(array, std_names, reachable, pending);
                collect_block_references(body, std_names, reachable, pending);
            }
            Stmt::Break { value, .. } | Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    collect_expr_references(value, std_names, reachable, pending);
                }
            }
            Stmt::Continue { .. } => {}
            Stmt::AssignPlace { target, value, .. } => {
                collect_expr_references(target, std_names, reachable, pending);
                collect_expr_references(value, std_names, reachable, pending);
            }
        }
    }
    if let Some(tail) = &block.tail {
        collect_expr_references(tail, std_names, reachable, pending);
    }
}

fn collect_expr_references(
    expression: &Expr,
    std_names: &HashSet<String>,
    reachable: &mut HashSet<String>,
    pending: &mut Vec<String>,
) {
    match expression {
        Expr::Variable(name, _) => mark(name, std_names, reachable, pending),
        Expr::Call { name, args, .. } => {
            mark(name, std_names, reachable, pending);
            for argument in args {
                collect_expr_references(argument, std_names, reachable, pending);
            }
        }
        Expr::CallValue { callee, args, .. } => {
            collect_expr_references(callee, std_names, reachable, pending);
            for argument in args {
                collect_expr_references(argument, std_names, reachable, pending);
            }
        }
        Expr::TraitCall { args, .. } => {
            for argument in args {
                collect_expr_references(argument, std_names, reachable, pending);
            }
        }
        Expr::Array(values, _) | Expr::Tuple(values, _) => {
            for value in values {
                collect_expr_references(value, std_names, reachable, pending);
            }
        }
        Expr::Index { array, index, .. } => {
            collect_expr_references(array, std_names, reachable, pending);
            collect_expr_references(index, std_names, reachable, pending);
        }
        Expr::Field { value, .. } | Expr::Unary { value, .. } | Expr::Try { value, .. } => {
            collect_expr_references(value, std_names, reachable, pending)
        }
        Expr::Struct { fields, .. } => {
            for (_, value, _) in fields {
                collect_expr_references(value, std_names, reachable, pending);
            }
        }
        Expr::Binary { left, right, .. } => {
            collect_expr_references(left, std_names, reachable, pending);
            collect_expr_references(right, std_names, reachable, pending);
        }
        Expr::Lambda { body, .. } | Expr::Loop { body, .. } => {
            collect_block_references(body, std_names, reachable, pending)
        }
        Expr::If {
            condition,
            then_block,
            else_block,
            ..
        } => {
            collect_expr_references(condition, std_names, reachable, pending);
            collect_block_references(then_block, std_names, reachable, pending);
            collect_block_references(else_block, std_names, reachable, pending);
        }
        Expr::Match { value, arms, .. } => {
            collect_expr_references(value, std_names, reachable, pending);
            for arm in arms {
                collect_block_references(&arm.body, std_names, reachable, pending);
            }
        }
        Expr::Variant { payload, .. } => {
            if let Some(payload) = payload {
                for value in payload {
                    collect_expr_references(value, std_names, reachable, pending);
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

fn mark(
    name: &str,
    std_names: &HashSet<String>,
    reachable: &mut HashSet<String>,
    pending: &mut Vec<String>,
) {
    let name = name.strip_prefix("::").unwrap_or(name);
    if std_names.contains(name) && reachable.insert(name.to_owned()) {
        pending.push(name.to_owned());
    }
}
