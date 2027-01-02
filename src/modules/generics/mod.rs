use crate::ast::*;
use crate::collections::HashMap;
use crate::diagnostic::Diagnostic;
use std::collections::VecDeque;

mod expected;

type Substitution = HashMap<String, Type>;

struct PendingFunction {
    function: Function,
    substitutions: Substitution,
}

fn public_return_type(function: &Function) -> Type {
    if function.is_async {
        Type::Future(Box::new(function.return_type.clone()))
    } else {
        function.return_type.clone()
    }
}

struct Specializer {
    traits: crate::modules::traits::TraitRegistry,
    trait_selections: HashMap<(usize, String, Vec<String>), (usize, Substitution)>,
    active_trait_selections: crate::collections::HashSet<(usize, String, Vec<String>)>,
    trait_proof_depth: usize,
    global_declarations: HashMap<String, GlobalDecl>,
    module_context: String,
    current_return_type: Option<Type>,
    /// Expected type for the immediate call expression being specialized.
    /// `process_expr_with_expected` sets this only for `Expr::Call`; the call
    /// branch takes it before traversing arguments so nested calls cannot
    /// accidentally inherit the outer expectation.
    expected_call_return: Option<Type>,
    generic_functions: HashMap<String, Function>,
    generic_structs: HashMap<String, StructDecl>,
    generic_enums: HashMap<String, EnumDecl>,
    enum_names: crate::collections::HashSet<String>,
    enum_declarations: HashMap<String, EnumDecl>,
    concrete_structs: HashMap<String, StructDecl>,
    function_instances: HashMap<(String, Vec<String>), String>,
    struct_instances: HashMap<String, (String, Vec<Type>)>,
    enum_instances: HashMap<String, (String, Vec<Type>)>,
    signatures: HashMap<String, (Vec<Type>, Type)>,
    function_queue: VecDeque<PendingFunction>,
    generated_structs: Vec<StructDecl>,
    generated_enums: Vec<EnumDecl>,
    instance_count: usize,
}

const MAX_INSTANCES: usize = 512;
const MAX_TRAIT_PROOF_DEPTH: usize = 128;

pub(super) fn monomorphize(
    program: &mut Program,
    traits: &crate::modules::traits::TraitRegistry,
) -> Result<(), Diagnostic> {
    validation::validate_templates(program)?;
    const RESERVED_FUNCTIONS: &[&str] = &[
        "print_i64",
        "print_f32",
        "print_f64",
        "print",
        "println",
        "read_i64",
        "len",
        "vec_new",
        "vec_push",
        "weak_new",
        "weak_get",
        "weak_is_alive",
        "printf",
        "strcmp",
        "vaca_main",
        "getchar",
        "exit",
        "strlen",
        "malloc",
        "vaca_alloc",
        "memcpy",
        "vaca_str_concat",
        "realloc",
        "vaca_vec_new",
        "vaca_vec_push",
        "vaca_vec_reserve",
        "vaca_vec_truncate",
    ];
    for function in program
        .functions
        .iter()
        .filter(|function| !function.generic_params.is_empty())
    {
        if function.name == "main" {
            return Err(Diagnostic::at(
                function.span.into(),
                "the entry point `main` cannot be generic",
            ));
        }
        if RESERVED_FUNCTIONS.contains(&function.name.as_str())
            || is_std_intrinsic(&function.name)
            || function.name.starts_with("vaca_gc_")
            || function.name.starts_with("vaca_thread_")
            || function.name.starts_with("vaca_std_")
            || function.name.starts_with("vaca_task_")
            || function.name.starts_with("vaca_native_job_")
        {
            return Err(Diagnostic::at(
                function.span.into(),
                format!("`{}` is a reserved compiler/runtime name", function.name),
            ));
        }
    }
    let mut specializer = Specializer {
        traits: traits.clone(),
        trait_selections: HashMap::default(),
        active_trait_selections: crate::collections::HashSet::default(),
        trait_proof_depth: 0,
        global_declarations: program
            .globals
            .iter()
            .map(|global| (global.name.clone(), global.clone()))
            .collect(),
        module_context: String::new(),
        current_return_type: None,
        expected_call_return: None,
        generic_functions: program
            .functions
            .iter()
            .filter(|function| !function.generic_params.is_empty())
            .map(|function| (function.name.clone(), function.clone()))
            .collect(),
        generic_structs: program
            .structs
            .iter()
            .filter(|declaration| !declaration.generic_params.is_empty())
            .map(|declaration| (declaration.name.clone(), declaration.clone()))
            .collect(),
        generic_enums: program
            .enums
            .iter()
            .filter(|declaration| !declaration.generic_params.is_empty())
            .map(|declaration| (declaration.name.clone(), declaration.clone()))
            .collect(),
        enum_names: program
            .enums
            .iter()
            .map(|declaration| declaration.name.clone())
            .collect(),
        enum_declarations: program
            .enums
            .iter()
            .map(|declaration| (declaration.name.clone(), declaration.clone()))
            .collect(),
        concrete_structs: program
            .structs
            .iter()
            .filter(|declaration| declaration.generic_params.is_empty())
            .map(|declaration| (declaration.name.clone(), declaration.clone()))
            .collect(),
        function_instances: HashMap::default(),
        struct_instances: HashMap::default(),
        enum_instances: HashMap::default(),
        signatures: HashMap::default(),
        function_queue: VecDeque::new(),
        generated_structs: Vec::new(),
        generated_enums: Vec::new(),
        instance_count: 0,
    };

    program
        .functions
        .retain(|function| function.generic_params.is_empty());
    program
        .structs
        .retain(|declaration| declaration.generic_params.is_empty());
    program
        .enums
        .retain(|declaration| declaration.generic_params.is_empty());

    // Normalize concrete aggregate declarations before anything reads their
    // field or payload types. `concrete_structs` and `enum_declarations` are
    // snapshots taken from the program, so refresh them afterwards.
    for declaration in &mut program.structs {
        for field in &mut declaration.fields {
            field.ty = specializer.normalize_type(
                field.ty.clone(),
                &Substitution::default(),
                field.span,
            )?;
        }
    }
    for declaration in &mut program.enums {
        for variant in &mut declaration.variants {
            for payload in &mut variant.payload {
                *payload = specializer.normalize_type(
                    payload.clone(),
                    &Substitution::default(),
                    variant.span,
                )?;
            }
        }
    }
    for declaration in &program.structs {
        specializer
            .concrete_structs
            .insert(declaration.name.clone(), declaration.clone());
    }
    for declaration in &program.enums {
        specializer
            .enum_declarations
            .insert(declaration.name.clone(), declaration.clone());
    }

    for global in &mut program.globals {
        specializer.module_context = global.module.clone();
        if let Some(ty) = global.ty.take() {
            let ty = specializer.normalize_type(ty, &Substitution::default(), global.span)?;
            specializer.process_expr_with_expected(
                &mut global.value,
                &Substitution::default(),
                &mut HashMap::default(),
                &ty,
                global.span,
            )?;
            global.ty = Some(ty);
        } else {
            specializer.process_expr(
                &mut global.value,
                &Substitution::default(),
                &mut HashMap::default(),
            )?;
        }
    }
    specializer.module_context.clear();

    // Register every concrete signature before visiting any body, permitting forward calls.
    for function in &mut program.functions {
        for param in &mut function.params {
            param.ty = specializer.normalize_type(
                param.ty.clone(),
                &Substitution::default(),
                param.span,
            )?;
        }
        function.return_type = specializer.normalize_type(
            function.return_type.clone(),
            &Substitution::default(),
            function.span,
        )?;
        specializer.signatures.insert(
            function.name.clone(),
            (
                function
                    .params
                    .iter()
                    .map(|param| param.ty.clone())
                    .collect(),
                public_return_type(function),
            ),
        );
        specializer.function_queue.push_back(PendingFunction {
            function: function.clone(),
            substitutions: Substitution::default(),
        });
    }
    for function in &mut program.extern_functions {
        for param in &mut function.params {
            param.ty = specializer.normalize_type(
                param.ty.clone(),
                &Substitution::default(),
                param.span,
            )?;
        }
        function.return_type = specializer.normalize_type(
            function.return_type.clone(),
            &Substitution::default(),
            function.span,
        )?;
        let return_type = if function.is_async_native {
            Type::NativeTask(Box::new(function.return_type.clone()))
        } else {
            function.return_type.clone()
        };
        specializer.signatures.insert(
            function.name.clone(),
            (
                function
                    .params
                    .iter()
                    .map(|param| param.ty.clone())
                    .collect(),
                return_type,
            ),
        );
    }

    while let Some(mut pending) = specializer.function_queue.pop_front() {
        specializer.process_function(&mut pending.function, &pending.substitutions)?;
        if let Some(concrete) = program
            .functions
            .iter_mut()
            .find(|function| function.name == pending.function.name)
        {
            concrete.body = pending.function.body;
        } else {
            program.functions.push(pending.function);
        }
    }

    program.structs.append(&mut specializer.generated_structs);
    program.enums.append(&mut specializer.generated_enums);
    Ok(())
}

mod inference;
mod specialization;
mod traits;
mod traversal;
mod validation;
