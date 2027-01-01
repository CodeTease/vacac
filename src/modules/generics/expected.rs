use super::inference::type_key;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AwaitTaskKind {
    Future,
    NativeTask,
}

fn await_task_kind_of_type(ty: &Type) -> Option<AwaitTaskKind> {
    match ty {
        Type::Future(_) => Some(AwaitTaskKind::Future),
        Type::NativeTask(_) => Some(AwaitTaskKind::NativeTask),
        _ => None,
    }
}

fn merge_await_task_kind(
    current: Option<AwaitTaskKind>,
    next: Option<AwaitTaskKind>,
) -> Option<AwaitTaskKind> {
    match (current, next) {
        (Some(current), Some(next)) if current == next => Some(current),
        (Some(_), Some(_)) => None,
        (Some(kind), None) | (None, Some(kind)) => Some(kind),
        (None, None) => None,
    }
}

impl Specializer {
    fn shadow_pattern_bindings(pattern: &MatchPattern, variables: &mut HashMap<String, Type>) {
        match pattern {
            MatchPattern::Wildcard
            | MatchPattern::Bool(_)
            | MatchPattern::I64(_)
            | MatchPattern::F32(_)
            | MatchPattern::F64(_) => {}
            MatchPattern::Binding(name) => {
                variables.insert(name.clone(), Type::Unit);
            }
            MatchPattern::Tuple(patterns) | MatchPattern::Array(patterns) => {
                for pattern in patterns {
                    Self::shadow_pattern_bindings(pattern, variables);
                }
            }
            MatchPattern::Struct { fields, .. } => {
                for (_, pattern, _) in fields {
                    Self::shadow_pattern_bindings(pattern, variables);
                }
            }
            MatchPattern::Variant { bindings, .. } => {
                for pattern in bindings.iter().flatten() {
                    Self::shadow_pattern_bindings(pattern, variables);
                }
            }
            MatchPattern::ImportedVariant { bindings, .. } => {
                for pattern in bindings {
                    Self::shadow_pattern_bindings(pattern, variables);
                }
            }
        }
    }

    fn await_block_task_kind(
        &self,
        block: &Block,
        variables: &HashMap<String, Type>,
    ) -> Option<AwaitTaskKind> {
        let mut block_variables = variables.clone();
        for statement in &block.statements {
            match statement {
                Stmt::Let {
                    pattern, ty, value, ..
                } => {
                    let binding_type = ty
                        .clone()
                        .or_else(|| self.infer_expr_type(value, &block_variables));
                    if let Some(binding_type) = binding_type {
                        let mut pattern = pattern.clone();
                        self.infer_pattern_bindings(
                            &mut pattern,
                            &binding_type,
                            &mut block_variables,
                        );
                    } else {
                        Self::shadow_pattern_bindings(pattern, &mut block_variables);
                    }
                }
                Stmt::Assign { name, value, .. } => {
                    if let Some(ty) = self.infer_expr_type(value, &block_variables) {
                        block_variables.insert(name.clone(), ty);
                    }
                }
                _ => {}
            }
        }
        block
            .tail
            .as_ref()
            .and_then(|tail| self.await_operand_task_kind(tail, &block_variables))
    }

    fn await_operand_task_kind(
        &self,
        value: &Expr,
        variables: &HashMap<String, Type>,
    ) -> Option<AwaitTaskKind> {
        if let Expr::Call { name, .. } = value
            && let Some(local_type) = variables.get(name)
        {
            return match local_type {
                Type::Function(_, result) => await_task_kind_of_type(result),
                _ => None,
            };
        }
        if let Some(kind) = self
            .infer_expr_type(value, variables)
            .as_ref()
            .and_then(await_task_kind_of_type)
        {
            return Some(kind);
        }
        match value {
            Expr::Call { name, .. } => {
                if variables.contains_key(name) {
                    return None;
                }
                let lookup_name = name.strip_prefix("::").unwrap_or(name.as_str());
                let template = self.generic_functions.get(lookup_name)?;
                await_task_kind_of_type(&public_return_type(template))
            }
            Expr::TraitCall {
                trait_name,
                function_name,
                ..
            } => {
                let trait_info = self.traits.trait_by_name(trait_name)?;
                let function = trait_info
                    .functions
                    .iter()
                    .find(|function| function.name == *function_name)?;
                if function.is_async {
                    Some(AwaitTaskKind::Future)
                } else {
                    await_task_kind_of_type(&function.return_type)
                }
            }
            Expr::If {
                then_block,
                else_block,
                ..
            } => merge_await_task_kind(
                self.await_block_task_kind(then_block, variables),
                self.await_block_task_kind(else_block, variables),
            ),
            Expr::Match { value, arms, .. } => {
                let matched = self.infer_expr_type(value, variables);
                let mut kind = None;
                for arm in arms {
                    let mut arm_variables = variables.clone();
                    if let Some(matched) = &matched {
                        let mut pattern = arm.pattern.clone();
                        self.infer_pattern_bindings(&mut pattern, matched, &mut arm_variables);
                    }
                    kind = merge_await_task_kind(
                        kind,
                        self.await_block_task_kind(&arm.body, &arm_variables),
                    );
                }
                kind
            }
            _ => None,
        }
    }

    pub(super) fn process_expr_with_expected(
        &mut self,
        expr: &mut Expr,
        substitutions: &Substitution,
        variables: &mut HashMap<String, Type>,
        expected: &Type,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match expr {
            Expr::Await { value, .. } => {
                let payload = expected.clone();
                match self.await_operand_task_kind(value, variables) {
                    Some(AwaitTaskKind::Future) => {
                        let task_expected = Type::Future(Box::new(payload));
                        self.process_expr_with_expected(
                            value,
                            substitutions,
                            variables,
                            &task_expected,
                            span,
                        )
                    }
                    Some(AwaitTaskKind::NativeTask) => {
                        let task_expected = Type::NativeTask(Box::new(payload));
                        self.process_expr_with_expected(
                            value,
                            substitutions,
                            variables,
                            &task_expected,
                            span,
                        )
                    }
                    None => {
                        // A generic pass-through may not reveal whether it
                        // returns Future<T> or NativeTask<T> until its
                        // arguments are specialized. Defer the expectation so
                        // argument inference determines the task kind.
                        let previous = self.expected_call_return.take();
                        let result = self.process_expr(value, substitutions, variables);
                        self.expected_call_return = previous;
                        result
                    }
                }
            }
            Expr::Array(values, _) if let Type::Array(element, length) = expected => {
                if values.len() != *length as usize {
                    return self.process_expr(expr, substitutions, variables);
                }
                for value in values {
                    self.process_expr_with_expected(
                        value,
                        substitutions,
                        variables,
                        element,
                        span,
                    )?;
                }
                Ok(())
            }
            Expr::Tuple(values, _) if let Type::Tuple(elements) = expected => {
                if values.len() != elements.len() {
                    return self.process_expr(expr, substitutions, variables);
                }
                for (value, element) in values.iter_mut().zip(elements) {
                    self.process_expr_with_expected(
                        value,
                        substitutions,
                        variables,
                        element,
                        span,
                    )?;
                }
                Ok(())
            }
            Expr::Struct {
                name,
                type_arguments,
                fields,
                span: struct_span,
            } => {
                let concrete_name = if self.generic_structs.contains_key(name) {
                    if !type_arguments.is_empty() {
                        if let Some(template) = self.generic_structs.get(name)
                            && !template.lifetime_params.is_empty()
                        {
                            return Err(Diagnostic::at(
                                (*struct_span).into(),
                                format!(
                                    "struct `{name}` expects {} lifetime argument(s), got 0",
                                    template.lifetime_params.len()
                                ),
                            ));
                        }
                        let arguments = type_arguments
                            .iter()
                            .cloned()
                            .map(|ty| self.normalize_type(ty, substitutions, *struct_span))
                            .collect::<Result<Vec<_>, _>>()?;
                        match self.instantiate_struct(name, arguments, *struct_span)? {
                            Type::Named(concrete) => concrete,
                            _ => unreachable!(),
                        }
                    } else if let Type::Named(expected_name) = expected {
                        match self.struct_instances.get(expected_name) {
                            Some((template, _)) if template == name => expected_name.clone(),
                            _ => return self.process_expr(expr, substitutions, variables),
                        }
                    } else if let Type::Applied(expected_name, _) = expected {
                        match self.struct_instances.get(expected_name) {
                            Some((template, _)) if template == name => expected_name.clone(),
                            _ => return self.process_expr(expr, substitutions, variables),
                        }
                    } else {
                        return self.process_expr(expr, substitutions, variables);
                    }
                } else {
                    if !type_arguments.is_empty() {
                        return Err(Diagnostic::at(
                            (*struct_span).into(),
                            format!("struct `{name}` does not accept generic type arguments"),
                        ));
                    }
                    name.clone()
                };
                let declaration = self
                    .concrete_structs
                    .get(&concrete_name)
                    .or_else(|| {
                        self.generated_structs
                            .iter()
                            .find(|declaration| declaration.name == concrete_name)
                    })
                    .cloned()
                    .ok_or_else(|| {
                        Diagnostic::at(
                            (*struct_span).into(),
                            format!("unknown struct `{concrete_name}`"),
                        )
                    })?;
                *name = concrete_name;
                type_arguments.clear();
                let supplied_fields = fields
                    .iter()
                    .map(|(name, _, _)| name.clone())
                    .collect::<Vec<_>>();
                for (field_name, value, field_span) in fields.iter_mut() {
                    let field = declaration
                        .fields
                        .iter()
                        .find(|field| field.name == *field_name)
                        .ok_or_else(|| {
                            let mut error = Diagnostic::at(
                                (*field_span).into(),
                                format!(
                                    "struct `{}` has no field `{field_name}`",
                                    declaration.name
                                ),
                            );
                            let candidates = declaration
                                .fields
                                .iter()
                                .filter(|candidate| {
                                    candidate.name != field_name.as_str()
                                        && !supplied_fields.contains(&candidate.name)
                                })
                                .map(|candidate| candidate.name.as_str());
                            if let Some(suggested) =
                                crate::suggest::closest_match(field_name, candidates)
                            {
                                error = error.with_fix(
                                    format!("replace `{field_name}` with `{suggested}`"),
                                    crate::diagnostic::Applicability::MaybeIncorrect,
                                    crate::diagnostic::TextEdit::new(
                                        (*field_span).into(),
                                        field_name.clone(),
                                        suggested,
                                    ),
                                );
                            }
                            error
                        })?;
                    self.process_expr_with_expected(
                        value,
                        substitutions,
                        variables,
                        &field.ty,
                        *field_span,
                    )?;
                }
                Ok(())
            }
            Expr::If {
                condition,
                then_block,
                else_block,
                span: if_span,
            } => {
                self.process_expr(condition, substitutions, variables)?;
                let mut then_variables = variables.clone();
                self.process_block_with_expected(
                    then_block,
                    substitutions,
                    &mut then_variables,
                    expected,
                    *if_span,
                )?;
                let mut else_variables = variables.clone();
                self.process_block_with_expected(
                    else_block,
                    substitutions,
                    &mut else_variables,
                    expected,
                    *if_span,
                )
            }
            Expr::Match {
                value,
                arms,
                span: match_span,
            } => {
                self.process_expr(value, substitutions, variables)?;
                let matched_type = self
                    .infer_expr_type(value, variables)
                    .map(|ty| self.normalize_type(ty, substitutions, *match_span))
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
                        *match_span,
                    )?;
                    if let Some(matched_type) = &matched_type {
                        self.infer_pattern_bindings(
                            &mut arm.pattern,
                            matched_type,
                            &mut arm_variables,
                        );
                    }
                    self.process_block_with_expected(
                        &mut arm.body,
                        substitutions,
                        &mut arm_variables,
                        expected,
                        *match_span,
                    )?;
                }
                Ok(())
            }
            Expr::Lambda {
                params,
                return_type,
                body,
                span: lambda_span,
            } if let Type::Function(_, expected_return) = expected => {
                let Type::Function(expected_params, _) = expected else {
                    unreachable!()
                };
                if params.len() != expected_params.len() {
                    return self.process_expr(expr, substitutions, variables);
                }
                for (param, expected_param) in params.iter().zip(expected_params) {
                    let actual =
                        self.normalize_type(param.ty.clone(), substitutions, param.span)?;
                    let expected =
                        self.normalize_type(expected_param.clone(), substitutions, span)?;
                    // Lifetime names are erased by semantic analysis; only the
                    // structural type decides whether the lambda fits.
                    if type_key(&actual) != type_key(&expected) {
                        return self.process_expr(expr, substitutions, variables);
                    }
                }
                let actual_return =
                    self.normalize_type(return_type.clone(), substitutions, *lambda_span)?;
                // `type_key` erases reference lifetimes, so reject a declared
                // `'static` return before it can be replaced by the expected
                // (shorter) lifetime below.
                if matches!(
                    &actual_return,
                    Type::Reference(_, Some(lifetime))
                        | Type::MutableReference(_, Some(lifetime))
                        if lifetime == "static"
                ) {
                    return Err(Diagnostic::at(
                        (*lambda_span).into(),
                        "lambdas cannot return references with the `'static` lifetime",
                    ));
                }
                // A `'static` return inside a function type is forbidden, so do
                // not let the expected type erase it. Aggregate returns may keep
                // their `'static` references and still use expected matching.
                if type_has_static_function_return(&actual_return) {
                    return self.process_expr(expr, substitutions, variables);
                }
                let expected_return =
                    self.normalize_type((**expected_return).clone(), substitutions, span)?;
                if type_key(&actual_return) != type_key(&expected_return) {
                    return self.process_expr(expr, substitutions, variables);
                }
                for (param, expected_param) in params.iter_mut().zip(expected_params) {
                    param.ty = self.normalize_type(expected_param.clone(), substitutions, span)?;
                }
                *return_type = expected_return;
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
                    *lambda_span,
                );
                self.current_return_type = previous_return_type;
                result
            }
            Expr::Variant {
                enum_name,
                type_arguments,
                variant_name,
                payload,
                span: variant_span,
            } if self.generic_enums.contains_key(enum_name) => {
                let template = self.generic_enums[enum_name].clone();
                let variant = template
                    .variants
                    .iter()
                    .find(|variant| variant.name == *variant_name)
                    .ok_or_else(|| {
                        Diagnostic::at(
                            (*variant_span).into(),
                            format!("enum `{enum_name}` has no variant `{variant_name}`"),
                        )
                    })?;
                if let Some(values) = payload
                    && values.len() != variant.payload.len()
                {
                    return Err(Diagnostic::at(
                        (*variant_span).into(),
                        format!(
                            "variant `{enum_name}::{variant_name}` expects {} payload value(s), got {}",
                            variant.payload.len(),
                            values.len()
                        ),
                    ));
                }
                if !type_arguments.is_empty() && !template.lifetime_params.is_empty() {
                    return Err(Diagnostic::at(
                        (*variant_span).into(),
                        format!(
                            "enum `{enum_name}` expects {} lifetime argument(s), got 0",
                            template.lifetime_params.len()
                        ),
                    ));
                }
                let mut resolved_arguments = if !type_arguments.is_empty() {
                    type_arguments
                        .iter()
                        .cloned()
                        .map(|ty| self.normalize_type(ty, substitutions, *variant_span))
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    match expected {
                        Type::Named(concrete_name) => self
                            .enum_instances
                            .get(concrete_name)
                            .filter(|(template, _)| template == enum_name)
                            .map(|(_, arguments)| arguments.clone())
                            .ok_or_else(|| {
                                Diagnostic::at(
                                    (*variant_span).into(),
                                    format!(
                                        "cannot infer generic arguments for enum `{enum_name}`"
                                    ),
                                )
                            })?,
                        Type::Applied(concrete_name, applied_args) => {
                            let instance = self.enum_instances.get(concrete_name);
                            match instance.filter(|(template, _)| template == enum_name) {
                                Some((_, arguments)) => arguments.clone(),
                                None if concrete_name == enum_name => applied_args
                                    .iter()
                                    .filter(|argument| !matches!(argument, Type::Lifetime(_)))
                                    .cloned()
                                    .map(|ty| self.normalize_type(ty, substitutions, *variant_span))
                                    .collect::<Result<Vec<_>, _>>()?,
                                None => {
                                    return self.process_expr(expr, substitutions, variables);
                                }
                            }
                        }
                        _ => {
                            return self.process_expr(expr, substitutions, variables);
                        }
                    }
                };
                if resolved_arguments.len() != template.generic_params.len() {
                    return Err(Diagnostic::at(
                        (*variant_span).into(),
                        format!(
                            "generic enum `{enum_name}` expects {} type argument(s), got {}",
                            template.generic_params.len(),
                            resolved_arguments.len()
                        ),
                    ));
                }
                let concrete = self.instantiate_enum(
                    enum_name,
                    std::mem::take(&mut resolved_arguments),
                    *variant_span,
                )?;
                let Type::Named(concrete_name) = concrete else {
                    unreachable!()
                };
                *enum_name = concrete_name;
                type_arguments.clear();
                let specialized_variant = self
                    .enum_declarations
                    .get(enum_name)
                    .and_then(|declaration| {
                        declaration
                            .variants
                            .iter()
                            .find(|variant| variant.name == *variant_name)
                    })
                    .cloned()
                    .ok_or_else(|| {
                        Diagnostic::at(
                            (*variant_span).into(),
                            format!("enum `{enum_name}` has no variant `{variant_name}`"),
                        )
                    })?;
                if let Some(values) = payload {
                    for (value, expected_payload) in
                        values.iter_mut().zip(&specialized_variant.payload)
                    {
                        self.process_expr_with_expected(
                            value,
                            substitutions,
                            variables,
                            expected_payload,
                            *variant_span,
                        )?;
                        if let Some(actual) = self.infer_expr_type(value, variables) {
                            let actual =
                                self.normalize_type(actual, substitutions, *variant_span)?;
                            self.unify(
                                expected_payload,
                                &actual,
                                &mut Substitution::default(),
                                *variant_span,
                            )?;
                        }
                    }
                }
                Ok(())
            }
            Expr::Call { .. } | Expr::TraitCall { .. } => {
                let previous = self.expected_call_return.replace(expected.clone());
                let result = self.process_expr(expr, substitutions, variables);
                self.expected_call_return = previous;
                result
            }
            _ => self.process_expr(expr, substitutions, variables),
        }
    }

    pub(super) fn process_block_with_expected(
        &mut self,
        block: &mut Block,
        substitutions: &Substitution,
        variables: &mut HashMap<String, Type>,
        expected: &Type,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let mut tail = block.tail.take();
        let result = self.process_block(block, substitutions, variables, span);
        let result = result.and_then(|()| {
            if let Some(tail) = &mut tail {
                self.process_expr_with_expected(tail, substitutions, variables, expected, span)?;
            }
            Ok(())
        });
        block.tail = tail;
        result
    }
}

fn type_has_static_function_return(ty: &Type) -> bool {
    fn visit(ty: &Type, in_function_return: bool) -> bool {
        match ty {
            Type::Reference(element, lifetime) | Type::MutableReference(element, lifetime) => {
                (in_function_return && lifetime.as_deref() == Some("static"))
                    || visit(element, in_function_return)
            }
            Type::Weak(element)
            | Type::Future(element)
            | Type::NativeTask(element)
            | Type::Vector(element)
            | Type::Array(element, _)
            | Type::RawPointer(element, _) => visit(element, in_function_return),
            Type::Tuple(elements) | Type::Applied(_, elements) => elements
                .iter()
                .any(|element| visit(element, in_function_return)),
            Type::Function(params, result) => {
                visit(result, true) || params.iter().any(|param| visit(param, false))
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

    visit(ty, false)
}
