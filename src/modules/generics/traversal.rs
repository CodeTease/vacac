use super::inference::{lifetime_erased_equal, type_key};
use super::*;

impl Specializer {
    pub(super) fn process_function(
        &mut self,
        function: &mut Function,
        substitutions: &Substitution,
    ) -> Result<(), Diagnostic> {
        let previous_module = self.module_context.clone();
        let previous_return_type = self.current_return_type.clone();
        self.module_context = function.module.clone();
        self.current_return_type = Some(function.return_type.clone());
        let mut variables = function
            .params
            .iter()
            .map(|param| (param.name.clone(), param.ty.clone()))
            .collect::<HashMap<_, _>>();
        for global in self.global_declarations.values() {
            let Some(ty) = global
                .ty
                .clone()
                .or_else(|| self.infer_expr_type(&global.value, &variables))
            else {
                continue;
            };
            variables
                .entry(global.name.clone())
                .or_insert_with(|| ty.clone());
            if global.module == function.module {
                let local_name = global.name.rsplit("::").next().unwrap_or(&global.name);
                variables.entry(local_name.to_owned()).or_insert(ty);
            }
        }
        let mut tail = function.body.tail.take();
        let result = self.process_block(
            &mut function.body,
            substitutions,
            &mut variables,
            function.span,
        );
        let result = result.and_then(|()| {
            if let Some(tail) = &mut tail {
                let expected = function.return_type.clone();
                self.process_expr_with_expected(
                    tail,
                    substitutions,
                    &mut variables,
                    &expected,
                    function.span,
                )?;
            }
            Ok(())
        });
        function.body.tail = tail;
        self.current_return_type = previous_return_type;
        self.module_context = previous_module;
        result
    }

    pub(super) fn process_block(
        &mut self,
        block: &mut Block,
        substitutions: &Substitution,
        variables: &mut HashMap<String, Type>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for statement in &mut block.statements {
            match statement {
                Stmt::Let {
                    pattern,
                    ty,
                    value,
                    span,
                    ..
                } => {
                    if let Some(ty) = ty {
                        *ty = self.normalize_type(ty.clone(), substitutions, *span)?;
                    }
                    if let Some(expected) = ty.as_ref() {
                        self.process_expr_with_expected(
                            value,
                            substitutions,
                            variables,
                            expected,
                            *span,
                        )?;
                    } else {
                        self.process_expr(value, substitutions, variables)?;
                    }
                    let binding_type = ty
                        .clone()
                        .or_else(|| self.infer_expr_type(value, variables));
                    self.normalize_pattern_typed(
                        pattern,
                        binding_type.as_ref(),
                        substitutions,
                        *span,
                    )?;
                    if let Some(ty) = binding_type {
                        self.infer_pattern_bindings(pattern, &ty, variables);
                    }
                }
                Stmt::Assign { name, value, .. } => {
                    if let Some(expected) = variables.get(name).cloned() {
                        self.process_expr_with_expected(
                            value,
                            substitutions,
                            variables,
                            &expected,
                            span,
                        )?;
                        // Keep the declared target type; a generic constructor
                        // on the right-hand side need not infer its arguments.
                        variables.insert(name.clone(), expected);
                    } else {
                        self.process_expr(value, substitutions, variables)?;
                        if let Some(ty) = self.infer_expr_type(value, variables) {
                            variables.insert(name.clone(), ty);
                        }
                    }
                }
                Stmt::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.process_expr(condition, substitutions, variables)?;
                    let mut then_variables = variables.clone();
                    self.process_block(then_block, substitutions, &mut then_variables, span)?;
                    if let Some(else_block) = else_block {
                        let mut else_variables = variables.clone();
                        self.process_block(else_block, substitutions, &mut else_variables, span)?;
                    }
                }
                Stmt::While { condition, body } => {
                    self.process_expr(condition, substitutions, variables)?;
                    let mut body_variables = variables.clone();
                    self.process_block(body, substitutions, &mut body_variables, span)?;
                }
                Stmt::For {
                    name,
                    start,
                    end,
                    body,
                } => {
                    self.process_expr(start, substitutions, variables)?;
                    self.process_expr(end, substitutions, variables)?;
                    let mut body_variables = variables.clone();
                    body_variables.insert(name.clone(), Type::I64);
                    self.process_block(body, substitutions, &mut body_variables, span)?;
                }
                Stmt::ForArray {
                    name, array, body, ..
                } => {
                    self.process_expr(array, substitutions, variables)?;
                    let mut body_variables = variables.clone();
                    if let Some(element) =
                        self.infer_expr_type(array, variables)
                            .and_then(|ty| match ty {
                                Type::Array(element, _) | Type::Vector(element) => Some(*element),
                                _ => None,
                            })
                    {
                        body_variables.insert(name.clone(), element);
                    }
                    self.process_block(body, substitutions, &mut body_variables, span)?;
                }
                Stmt::Break { value, .. } => {
                    if let Some(value) = value {
                        self.process_expr(value, substitutions, variables)?;
                    }
                }
                Stmt::Return { value, .. } => {
                    if let Some(value) = value {
                        if let Some(expected) = self.current_return_type.clone() {
                            self.process_expr_with_expected(
                                value,
                                substitutions,
                                variables,
                                &expected,
                                span,
                            )?;
                        } else {
                            self.process_expr(value, substitutions, variables)?;
                        }
                    }
                }
                Stmt::Continue { .. } => {}
                Stmt::AssignPlace { target, value, .. } => {
                    self.process_expr(target, substitutions, variables)?;
                    if let Some(expected) = self.infer_expr_type(target, variables) {
                        self.process_expr_with_expected(
                            value,
                            substitutions,
                            variables,
                            &expected,
                            span,
                        )?;
                    } else {
                        self.process_expr(value, substitutions, variables)?;
                    }
                }
                Stmt::Expr(value) => self.process_expr(value, substitutions, variables)?,
            }
        }
        if let Some(tail) = &mut block.tail {
            self.process_expr(tail, substitutions, variables)?;
        }
        Ok(())
    }

    pub(super) fn process_expr(
        &mut self,
        expr: &mut Expr,
        substitutions: &Substitution,
        variables: &mut HashMap<String, Type>,
    ) -> Result<(), Diagnostic> {
        match expr {
            Expr::Null { ty, span } => {
                *ty = self.normalize_type(ty.clone(), substitutions, *span)?;
            }
            Expr::Array(values, _) => {
                for value in values {
                    self.process_expr(value, substitutions, variables)?;
                }
            }
            Expr::Tuple(values, _) => {
                for value in values {
                    self.process_expr(value, substitutions, variables)?;
                }
            }
            Expr::Index { array, index, .. } => {
                self.process_expr(array, substitutions, variables)?;
                self.process_expr(index, substitutions, variables)?;
            }
            Expr::Field { value, .. } | Expr::Unary { value, .. } => {
                self.process_expr(value, substitutions, variables)?;
            }
            Expr::Await { value, .. } => {
                // `expected_call_return` belongs to the call it wrapped, not
                // to a nested awaited call. Payload expectations arrive through
                // `process_expr_with_expected` instead.
                let previous = self.expected_call_return.take();
                let result = self.process_expr(value, substitutions, variables);
                self.expected_call_return = previous;
                result?;
            }
            Expr::Try { value, .. } => {
                self.process_expr(value, substitutions, variables)?;
            }
            Expr::Lambda {
                params,
                return_type,
                body,
                span,
            } => {
                for param in params.iter_mut() {
                    param.ty = self.normalize_type(param.ty.clone(), substitutions, param.span)?;
                }
                *return_type = self.normalize_type(return_type.clone(), substitutions, *span)?;
                let mut lambda_variables = variables.clone();
                for param in params.iter() {
                    lambda_variables.insert(param.name.clone(), param.ty.clone());
                }
                let body_expected = return_type.clone();
                let previous_return_type = self.current_return_type.replace(body_expected.clone());
                let result = self.process_block_with_expected(
                    body,
                    substitutions,
                    &mut lambda_variables,
                    &body_expected,
                    *span,
                );
                self.current_return_type = previous_return_type;
                result?;
            }
            Expr::CallValue { callee, args, .. } => {
                self.process_expr(callee, substitutions, variables)?;
                for arg in args {
                    self.process_expr(arg, substitutions, variables)?;
                }
            }
            Expr::TraitCall { .. } => {
                self.process_trait_call(expr, substitutions, variables)?;
            }
            Expr::Struct {
                name,
                type_arguments,
                fields,
                span,
            } => {
                for argument in type_arguments.iter_mut() {
                    *argument = self.normalize_type(argument.clone(), substitutions, *span)?;
                }
                if self.generic_structs.contains_key(name) {
                    if !type_arguments.is_empty()
                        && let Some(template) = self.generic_structs.get(name)
                        && !template.lifetime_params.is_empty()
                    {
                        return Err(Diagnostic::at(
                            (*span).into(),
                            format!(
                                "struct `{name}` expects {} lifetime argument(s), got 0",
                                template.lifetime_params.len()
                            ),
                        ));
                    }
                    let concrete_type =
                        self.instantiate_struct(name, type_arguments.clone(), *span)?;
                    let Type::Named(concrete_name) = concrete_type else {
                        unreachable!()
                    };
                    *name = concrete_name;
                    type_arguments.clear();
                } else if !type_arguments.is_empty() {
                    return Err(Diagnostic::at(
                        (*span).into(),
                        format!("struct `{name}` does not accept generic type arguments"),
                    ));
                }
                let declaration = self.concrete_structs.get(name).cloned().or_else(|| {
                    self.generated_structs
                        .iter()
                        .find(|declaration| declaration.name == *name)
                        .cloned()
                });
                let field_types = declaration
                    .map(|declaration| {
                        declaration
                            .fields
                            .iter()
                            .map(|field| (field.name.clone(), field.ty.clone()))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                for (field_name, value, field_span) in fields.iter_mut() {
                    if let Some((_, expected)) =
                        field_types.iter().find(|(name, _)| name == field_name)
                    {
                        self.process_expr_with_expected(
                            value,
                            substitutions,
                            variables,
                            expected,
                            *field_span,
                        )?;
                    } else {
                        self.process_expr(value, substitutions, variables)?;
                    }
                }
            }
            Expr::Binary { left, right, .. } => {
                self.process_expr(left, substitutions, variables)?;
                self.process_expr(right, substitutions, variables)?;
            }
            Expr::Call {
                name,
                type_arguments,
                args,
                span,
                ..
            } => {
                let expected_return = self.expected_call_return.take();
                let local_callee = variables.contains_key(name);
                // A leading `::` is an imported root declaration's identity; look
                // it up exactly so it is not confused with a same-named local.
                let lookup_name = name.strip_prefix("::").unwrap_or(name.as_str());
                let generic_template = (!local_callee)
                    .then(|| self.generic_functions.get(lookup_name).cloned())
                    .flatten();
                // Explicit type arguments and the expected return type are
                // available before the arguments are traversed, so nested
                // generic constructors such as `None` can be checked against
                // their concrete parameter type.
                for argument in type_arguments.iter_mut() {
                    *argument = self.normalize_type(argument.clone(), substitutions, *span)?;
                }
                let explicit_type_arguments = !type_arguments.is_empty();
                let mut explicit_arguments = HashMap::default();
                let mut inferred = HashMap::default();
                if let Some(template) = &generic_template {
                    if explicit_type_arguments {
                        if type_arguments.len() != template.generic_params.len() {
                            return Err(Diagnostic::at(
                                (*span).into(),
                                format!(
                                    "generic function `{name}` expects {} type argument(s), got {}",
                                    template.generic_params.len(),
                                    type_arguments.len()
                                ),
                            ));
                        }
                        for (parameter, argument) in
                            template.generic_params.iter().zip(type_arguments.iter())
                        {
                            explicit_arguments.insert(parameter.name.clone(), argument.clone());
                        }
                    } else if !template.is_async
                        && let Some(expected) = expected_return.as_ref()
                    {
                        let expected =
                            self.normalize_type(expected.clone(), substitutions, *span)?;
                        self.unify(&template.return_type, &expected, &mut inferred, *span)?;
                    }
                }
                let mut expected_substitutions = inferred.clone();
                for (name, ty) in &explicit_arguments {
                    expected_substitutions.insert(name.clone(), ty.clone());
                }
                let expected_parameters = match variables.get(name) {
                    Some(Type::Function(parameters, _)) => Some(parameters.clone()),
                    _ => self
                        .signatures
                        .get(lookup_name)
                        .map(|(parameters, _)| parameters.clone()),
                };
                // `vec_push` is a compiler builtin without a signature entry,
                // but its second argument has the vector's element type.
                let builtin_push_element = (name == "vec_push" && args.len() == 2)
                    .then(|| self.infer_expr_type(&args[0], variables))
                    .flatten()
                    .and_then(|ty| match ty {
                        Type::Vector(element) => Some(*element),
                        _ => None,
                    });
                for (index, argument) in args.iter_mut().enumerate() {
                    // Result expectations are for this call, not its arguments.
                    // Clear the slot while descending into nested calls; the
                    // saved value below is used only after this call's argument
                    // evidence has been collected.
                    self.expected_call_return = None;
                    let expected = expected_parameters
                        .as_ref()
                        .and_then(|parameters| parameters.get(index))
                        .cloned();
                    let expected = match expected {
                        Some(expected) => {
                            Some(self.normalize_type(expected, substitutions, *span)?)
                        }
                        None => {
                            let expected = if name == "vec_push" && index == 1 {
                                builtin_push_element.clone()
                            } else {
                                generic_template
                                    .as_ref()
                                    .and_then(|template| template.params.get(index))
                                    .and_then(|parameter| {
                                        self.substitute_known_type(
                                            &parameter.ty,
                                            &expected_substitutions,
                                        )
                                    })
                            };
                            expected
                                .map(|expected| self.normalize_type(expected, substitutions, *span))
                                .transpose()?
                        }
                    };
                    if let Some(expected) = expected {
                        self.process_expr_with_expected(
                            argument,
                            substitutions,
                            variables,
                            &expected,
                            *span,
                        )?;
                    } else {
                        self.process_expr(argument, substitutions, variables)?;
                    }
                }
                if let Some(template) = generic_template {
                    if args.len() != template.params.len() {
                        return Err(Diagnostic::at(
                            (*span).into(),
                            format!(
                                "function `{name}` expects {} argument(s), got {}",
                                template.params.len(),
                                args.len()
                            ),
                        ));
                    }
                    for (parameter, argument) in template.params.iter().zip(args.iter()) {
                        if let Some(actual) = self.infer_expr_type(argument, variables) {
                            self.unify(&parameter.ty, &actual, &mut inferred, *span)?;
                        }
                    }
                    if explicit_type_arguments {
                        for (parameter, argument) in
                            template.generic_params.iter().zip(type_arguments.iter())
                        {
                            if let Some(inferred_type) = inferred.get(&parameter.name)
                                && !lifetime_erased_equal(inferred_type, argument)
                            {
                                return Err(Diagnostic::at(
                                    (*span).into(),
                                    format!(
                                        "explicit type argument `{}` conflicts with inferred type `{}`",
                                        type_key(argument),
                                        type_key(inferred_type)
                                    ),
                                ));
                            }
                            inferred.insert(parameter.name.clone(), argument.clone());
                        }
                    }
                    let mut resolved_arguments = Vec::new();
                    for parameter in &template.generic_params {
                        resolved_arguments.push(inferred.get(&parameter.name).cloned().ok_or_else(|| {
                            Diagnostic::at(
                                (*span).into(),
                                format!(
                                    "cannot infer generic type parameter `{}` for `{name}`; provide explicit type arguments with `::<...>`",
                                    parameter.name
                                ),
                            )
                        })?);
                    }
                    for (parameter, argument) in template.params.iter().zip(args.iter()) {
                        if let Some(actual) = self.infer_expr_type(argument, variables) {
                            let mut checked = inferred.clone();
                            self.unify(&parameter.ty, &actual, &mut checked, *span)?;
                        }
                    }
                    if template.is_async
                        && !explicit_type_arguments
                        && let Some(expected) = expected_return.as_ref()
                    {
                        let expected =
                            self.normalize_type(expected.clone(), substitutions, *span)?;
                        self.unify(
                            &public_return_type(&template),
                            &expected,
                            &mut inferred,
                            *span,
                        )?;
                        resolved_arguments = template
                            .generic_params
                            .iter()
                            .map(|parameter| {
                                inferred.get(&parameter.name).cloned().ok_or_else(|| {
                                    Diagnostic::at(
                                        (*span).into(),
                                        format!(
                                            "cannot infer generic type parameter `{}` for `{name}`; provide explicit type arguments with `::<...>`",
                                            parameter.name
                                        ),
                                    )
                                })
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                    }
                    *name = self.instantiate_function(lookup_name, resolved_arguments, *span)?;
                    type_arguments.clear();
                } else if !type_arguments.is_empty() {
                    return Err(Diagnostic::at(
                        (*span).into(),
                        format!("function `{name}` is not generic"),
                    ));
                }
            }
            Expr::If {
                condition,
                then_block,
                else_block,
                span,
            } => {
                self.process_expr(condition, substitutions, variables)?;
                let mut then_variables = variables.clone();
                self.process_block(then_block, substitutions, &mut then_variables, *span)?;
                let mut else_variables = variables.clone();
                self.process_block(else_block, substitutions, &mut else_variables, *span)?;
            }
            Expr::Match { value, arms, span } => {
                self.process_expr(value, substitutions, variables)?;
                let matched_type = self
                    .infer_expr_type(value, variables)
                    .map(|ty| self.normalize_type(ty, substitutions, *span))
                    .transpose()?;
                for arm in arms {
                    let mut arm_variables = variables.clone();
                    if let (
                        MatchPattern::Variant { enum_name, .. },
                        Some(Type::Named(concrete_name)),
                    ) = (&mut arm.pattern, matched_type.as_ref())
                    {
                        self.specialize_variant_pattern(enum_name, concrete_name, arm.span)?;
                    }
                    self.normalize_pattern_typed(
                        &mut arm.pattern,
                        matched_type.as_ref(),
                        substitutions,
                        *span,
                    )?;
                    if let Some(matched_type) = &matched_type {
                        self.infer_pattern_bindings(
                            &mut arm.pattern,
                            matched_type,
                            &mut arm_variables,
                        );
                    }
                    self.process_block(&mut arm.body, substitutions, &mut arm_variables, *span)?;
                }
            }
            Expr::Loop { body, span } => {
                let mut body_variables = variables.clone();
                self.process_block(body, substitutions, &mut body_variables, *span)?;
            }
            Expr::Variant {
                enum_name,
                type_arguments,
                variant_name,
                payload,
                span,
            } if self.generic_enums.contains_key(enum_name) => {
                if let Some(payload) = payload {
                    for value in payload {
                        self.process_expr(value, substitutions, variables)?;
                    }
                }
                let template = self.generic_enums[enum_name].clone();
                let variant = template
                    .variants
                    .iter()
                    .find(|variant| variant.name == *variant_name)
                    .ok_or_else(|| {
                        Diagnostic::at(
                            (*span).into(),
                            format!("enum `{enum_name}` has no variant `{variant_name}`"),
                        )
                    })?;
                let mut inferred = HashMap::default();
                if let Some(values) = payload {
                    if values.len() != variant.payload.len() {
                        return Err(Diagnostic::at(
                            (*span).into(),
                            format!(
                                "variant `{enum_name}::{variant_name}` expects {} payload value(s), got {}",
                                variant.payload.len(),
                                values.len()
                            ),
                        ));
                    }
                    for (formal, value) in variant.payload.iter().zip(values) {
                        if let Some(actual) = self.infer_expr_type(value, variables) {
                            self.unify(formal, &actual, &mut inferred, *span)?;
                        }
                    }
                }
                let arguments = if !type_arguments.is_empty() {
                    type_arguments
                        .iter()
                        .cloned()
                        .map(|ty| self.normalize_type(ty, substitutions, *span))
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    template
                        .generic_params
                        .iter()
                        .map(|parameter| {
                            inferred.get(&parameter.name).cloned().ok_or_else(|| {
                                Diagnostic::at(
                                    (*span).into(),
                                    format!("cannot infer generic type parameter `{}` for `{enum_name}`; provide an expected type or explicit type arguments", parameter.name),
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?
                };
                if !type_arguments.is_empty() && !template.lifetime_params.is_empty() {
                    return Err(Diagnostic::at(
                        (*span).into(),
                        format!(
                            "enum `{enum_name}` expects {} lifetime argument(s), got 0",
                            template.lifetime_params.len()
                        ),
                    ));
                }
                let concrete = self.instantiate_enum(enum_name, arguments, *span)?;
                let Type::Named(concrete_name) = concrete else {
                    unreachable!()
                };
                *enum_name = concrete_name;
                type_arguments.clear();
            }
            Expr::Variant {
                enum_name,
                type_arguments,
                variant_name,
                payload,
                span,
            } => {
                if !type_arguments.is_empty() {
                    let declaration = self.enum_declarations.get(enum_name);
                    let plain = declaration
                        .map(|declaration| {
                            declaration.generic_params.is_empty()
                                && declaration.lifetime_params.is_empty()
                        })
                        .unwrap_or(false);
                    if plain {
                        return Err(Diagnostic::at(
                            (*span).into(),
                            format!(
                                "enum `{enum_name}` is not generic; explicit type arguments are not supported"
                            ),
                        ));
                    }
                }
                let payload_types = self
                    .enum_declarations
                    .get(enum_name)
                    .and_then(|declaration| {
                        declaration
                            .variants
                            .iter()
                            .find(|variant| variant.name == *variant_name)
                    })
                    .map(|variant| variant.payload.clone())
                    .unwrap_or_default();
                if let Some(payload) = payload {
                    for (index, value) in payload.iter_mut().enumerate() {
                        if let Some(expected) = payload_types.get(index) {
                            self.process_expr_with_expected(
                                value,
                                substitutions,
                                variables,
                                expected,
                                *span,
                            )?;
                        } else {
                            self.process_expr(value, substitutions, variables)?;
                        }
                    }
                }
            }
            Expr::Integer(..)
            | Expr::Float32(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::String(..)
            | Expr::Unit(..)
            | Expr::Variable(..) => {}
        }
        Ok(())
    }
}
