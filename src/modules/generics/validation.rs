use super::*;
pub(super) fn validate_templates(program: &Program) -> Result<(), Diagnostic> {
    let generic_structs = program
        .structs
        .iter()
        .filter(|declaration| !declaration.generic_params.is_empty())
        .map(|declaration| (declaration.name.as_str(), declaration.generic_params.len()))
        .collect::<HashMap<_, _>>();
    let generic_enums = program
        .enums
        .iter()
        .filter(|declaration| !declaration.generic_params.is_empty())
        .map(|declaration| (declaration.name.as_str(), declaration.generic_params.len()))
        .collect::<HashMap<_, _>>();
    let lifetime_structs = program
        .structs
        .iter()
        .filter(|declaration| !declaration.lifetime_params.is_empty())
        .map(|declaration| (declaration.name.as_str(), declaration.lifetime_params.len()))
        .collect::<HashMap<_, _>>();
    let lifetime_enums = program
        .enums
        .iter()
        .filter(|declaration| !declaration.lifetime_params.is_empty())
        .map(|declaration| (declaration.name.as_str(), declaration.lifetime_params.len()))
        .collect::<HashMap<_, _>>();
    let known_types = program
        .structs
        .iter()
        .map(|declaration| declaration.name.as_str())
        .chain(
            program
                .enums
                .iter()
                .map(|declaration| declaration.name.as_str()),
        )
        .collect::<crate::collections::HashSet<_>>();

    fn check_type(
        ty: &Type,
        parameters: &crate::collections::HashSet<&str>,
        generic_structs: &HashMap<&str, usize>,
        generic_enums: &HashMap<&str, usize>,
        lifetime_structs: &HashMap<&str, usize>,
        lifetime_enums: &HashMap<&str, usize>,
        known_types: &crate::collections::HashSet<&str>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match ty {
            Type::Parameter(name) if !parameters.contains(name.as_str()) => Err(Diagnostic::at(
                span.into(),
                format!("unknown generic type parameter `{name}`"),
            )),
            Type::Applied(name, arguments) => {
                let struct_arity = generic_structs.get(name.as_str());
                let enum_arity = generic_enums.get(name.as_str());
                let is_struct = struct_arity.is_some();
                let expected_arity = struct_arity.or(enum_arity);
                let type_arguments = arguments
                    .iter()
                    .filter(|argument| !matches!(argument, Type::Lifetime(_)))
                    .collect::<Vec<_>>();
                let lifetime_arguments = arguments
                    .iter()
                    .filter(|argument| matches!(argument, Type::Lifetime(_)))
                    .count();
                let declared_lifetimes = lifetime_structs
                    .get(name.as_str())
                    .copied()
                    .or_else(|| lifetime_enums.get(name.as_str()).copied())
                    .unwrap_or(0);
                if lifetime_arguments != declared_lifetimes {
                    let kind = if generic_structs.contains_key(name.as_str())
                        || lifetime_structs.contains_key(name.as_str())
                    {
                        "struct"
                    } else if generic_enums.contains_key(name.as_str())
                        || lifetime_enums.contains_key(name.as_str())
                    {
                        "enum"
                    } else {
                        "type"
                    };
                    return Err(Diagnostic::at(
                        span.into(),
                        format!(
                            "{kind} `{name}` expects {declared_lifetimes} lifetime argument(s), got {lifetime_arguments}"
                        ),
                    ));
                }
                let Some(expected) = expected_arity else {
                    if !type_arguments.is_empty() {
                        return Err(Diagnostic::at(
                            span.into(),
                            format!("`{name}` is not a generic type"),
                        ));
                    }
                    if !known_types.contains(name.as_str()) {
                        return Err(Diagnostic::at(
                            span.into(),
                            format!("unknown type `{name}`"),
                        ));
                    }
                    return Ok(());
                };
                if type_arguments.len() != *expected {
                    return Err(Diagnostic::at(
                        span.into(),
                        format!(
                            "generic {} `{name}` expects {expected} type argument(s), got {}",
                            if is_struct { "struct" } else { "enum" },
                            type_arguments.len()
                        ),
                    ));
                }
                for argument in type_arguments {
                    check_type(
                        argument,
                        parameters,
                        generic_structs,
                        generic_enums,
                        lifetime_structs,
                        lifetime_enums,
                        known_types,
                        span,
                    )?;
                }
                Ok(())
            }
            Type::Named(name)
                if generic_structs.contains_key(name.as_str())
                    || generic_enums.contains_key(name.as_str()) =>
            {
                Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "generic {} `{name}` requires explicit type arguments",
                        if generic_structs.contains_key(name.as_str()) {
                            "struct"
                        } else {
                            "enum"
                        }
                    ),
                ))
            }
            Type::Named(name) if !known_types.contains(name.as_str()) => Err(Diagnostic::at(
                span.into(),
                format!("unknown type `{name}`"),
            )),
            Type::Array(element, _) | Type::Vector(element) => check_type(
                element,
                parameters,
                generic_structs,
                generic_enums,
                lifetime_structs,
                lifetime_enums,
                known_types,
                span,
            ),
            Type::Reference(element, _) => check_type(
                element,
                parameters,
                generic_structs,
                generic_enums,
                lifetime_structs,
                lifetime_enums,
                known_types,
                span,
            ),
            Type::MutableReference(element, _)
            | Type::Weak(element)
            | Type::Future(element)
            | Type::NativeTask(element)
            | Type::RawPointer(element, _) => check_type(
                element,
                parameters,
                generic_structs,
                generic_enums,
                lifetime_structs,
                lifetime_enums,
                known_types,
                span,
            ),
            Type::Tuple(elements) => {
                if elements.is_empty() {
                    return Err(Diagnostic::at(
                        span.into(),
                        "tuple types must contain at least one element",
                    ));
                }
                for element in elements {
                    check_type(
                        element,
                        parameters,
                        generic_structs,
                        generic_enums,
                        lifetime_structs,
                        lifetime_enums,
                        known_types,
                        span,
                    )?;
                }
                Ok(())
            }
            Type::Function(params, result) => {
                for param in params {
                    if *param == Type::Unit {
                        return Err(Diagnostic::at(
                            span.into(),
                            "function type parameters cannot have type `unit`",
                        ));
                    }
                    check_type(
                        param,
                        parameters,
                        generic_structs,
                        generic_enums,
                        lifetime_structs,
                        lifetime_enums,
                        known_types,
                        span,
                    )?;
                }
                check_type(
                    result,
                    parameters,
                    generic_structs,
                    generic_enums,
                    lifetime_structs,
                    lifetime_enums,
                    known_types,
                    span,
                )
            }
            Type::Parameter(_)
            | Type::Named(_)
            | Type::I64
            | Type::F32
            | Type::F64
            | Type::Bool
            | Type::Str
            | Type::Unit
            | Type::Lifetime(_) => Ok(()),
            Type::SelfType => Err(Diagnostic::at(
                span.into(),
                "unresolved `Self` type reached generic validation",
            )),
        }
    }

    for declaration in program
        .structs
        .iter()
        .filter(|declaration| !declaration.generic_params.is_empty())
    {
        let parameters = declaration
            .generic_params
            .iter()
            .map(|parameter| parameter.name.as_str())
            .collect::<crate::collections::HashSet<_>>();
        let mut seen = crate::collections::HashSet::default();
        for field in &declaration.fields {
            if !seen.insert(field.name.as_str()) {
                return Err(Diagnostic::at(
                    field.span.into(),
                    format!("struct field `{}` is defined more than once", field.name),
                ));
            }
            if field.ty == Type::Unit {
                return Err(Diagnostic::at(
                    field.span.into(),
                    "struct fields cannot have type `unit`",
                ));
            }
            check_type(
                &field.ty,
                &parameters,
                &generic_structs,
                &generic_enums,
                &lifetime_structs,
                &lifetime_enums,
                &known_types,
                field.span,
            )?;
        }
    }
    for declaration in program
        .enums
        .iter()
        .filter(|declaration| !declaration.generic_params.is_empty())
    {
        let parameters = declaration
            .generic_params
            .iter()
            .map(|parameter| parameter.name.as_str())
            .collect::<crate::collections::HashSet<_>>();
        let mut variants = crate::collections::HashSet::default();
        for variant in &declaration.variants {
            if !variants.insert(variant.name.as_str()) {
                return Err(Diagnostic::at(
                    variant.span.into(),
                    format!("enum variant `{}` is defined more than once", variant.name),
                ));
            }
            for payload in &variant.payload {
                check_type(
                    payload,
                    &parameters,
                    &generic_structs,
                    &generic_enums,
                    &lifetime_structs,
                    &lifetime_enums,
                    &known_types,
                    variant.span,
                )?;
            }
        }
    }
    for function in program
        .functions
        .iter()
        .filter(|function| !function.generic_params.is_empty())
    {
        let parameters = function
            .generic_params
            .iter()
            .map(|parameter| parameter.name.as_str())
            .collect::<crate::collections::HashSet<_>>();
        let mut seen = crate::collections::HashSet::default();
        for param in &function.params {
            if !seen.insert(param.name.as_str()) {
                return Err(Diagnostic::at(
                    param.span.into(),
                    format!("duplicate parameter `{}`", param.name),
                ));
            }
            if param.ty == Type::Unit {
                return Err(Diagnostic::at(
                    param.span.into(),
                    "parameters cannot have type `unit`",
                ));
            }
            if function.is_async && type_mentions_reference(&param.ty) {
                return Err(Diagnostic::at(
                    param.span.into(),
                    "async function parameters cannot contain safe references yet",
                ));
            }
            check_type(
                &param.ty,
                &parameters,
                &generic_structs,
                &generic_enums,
                &lifetime_structs,
                &lifetime_enums,
                &known_types,
                param.span,
            )?;
        }
        if function.is_async && type_mentions_reference(&function.return_type) {
            return Err(Diagnostic::at(
                function.span.into(),
                "async function results cannot contain safe references yet",
            ));
        }
        check_type(
            &function.return_type,
            &parameters,
            &generic_structs,
            &generic_enums,
            &lifetime_structs,
            &lifetime_enums,
            &known_types,
            function.span,
        )?;
    }
    Ok(())
}

/// Async declarations reject borrowed state before generic specialization.
/// At this stage a type parameter is unresolved, so reference wrappers must be
/// found syntactically rather than through sema's concrete `ValueType` graph.
fn type_mentions_reference(ty: &Type) -> bool {
    match ty {
        Type::Reference(_, _) | Type::MutableReference(_, _) => true,
        Type::Array(element, _)
        | Type::Vector(element)
        | Type::Weak(element)
        | Type::Future(element)
        | Type::NativeTask(element)
        | Type::RawPointer(element, _) => type_mentions_reference(element),
        Type::Tuple(elements) | Type::Applied(_, elements) => {
            elements.iter().any(type_mentions_reference)
        }
        Type::Function(params, result) => {
            params.iter().any(type_mentions_reference) || type_mentions_reference(result)
        }
        Type::I64
        | Type::F32
        | Type::F64
        | Type::Bool
        | Type::Str
        | Type::Unit
        | Type::Lifetime(_)
        | Type::Named(_)
        | Type::Parameter(_)
        | Type::SelfType => false,
    }
}
