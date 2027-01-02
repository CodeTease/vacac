use super::borrows::ReferencePlaceAccess;
use super::declarations::reference_kind;
use super::nll::ConflictKind;
use super::*;

impl Checker {
    pub(super) fn check_block(
        &mut self,
        block: &Block,
        return_type: ValueType,
        function_body: bool,
    ) -> Result<bool, Diagnostic> {
        self.scopes.push(HashMap::default());
        let exited_scope = self.scopes.len() - 1;
        self.immutable_scopes
            .push(crate::collections::HashSet::default());
        self.loop_scopes
            .push(crate::collections::HashSet::default());
        self.push_loan_scope();
        let mut returns = false;
        let mut unreachable = false;
        for statement in &block.statements {
            if returns {
                return Err(at(
                    span_of_stmt(statement),
                    "unreachable statement after `return`",
                ));
            }
            if unreachable {
                // Code generation stops after a break or continue. Do not keep
                // checking statements that can never execute, which previously
                // rejected unreachable break values against the live type.
                break;
            }
            returns = self.check_statement(statement, return_type)?;
            if !returns && self.nll.current().is_none() {
                unreachable = true;
            }
        }

        if !unreachable
            && returns
            && let Some(tail) = &block.tail
        {
            return Err(at(
                span_of_expr(tail),
                "unreachable expression after `return`",
            ));
        }

        if !unreachable && let Some(tail) = &block.tail {
            self.nll.fork();
            let tail_type = if function_body {
                self.check_expr_expected(tail, return_type)?
            } else {
                self.check_expr(tail, false)?
            };
            if function_body {
                let tail_origin = self.reference_origin(tail)?;
                if self.type_has_references(tail_type)?
                    || (tail_origin
                        .as_ref()
                        .is_some_and(|origin| !origin.sources.is_empty())
                        && (self.type_contains_function(tail_type)?
                            || self.type_contains_future(tail_type)?))
                {
                    self.validate_return_provenance(tail, span_of_expr(tail))?;
                }
                self.expect_type(
                    tail_type,
                    return_type,
                    span_of_expr(tail),
                    "function result",
                )?;
                returns = true;
            }
        } else if function_body && return_type == ValueType::Unit {
            // Unit functions may complete normally without an explicit return.
            returns = true;
        }
        self.scopes.pop();
        self.immutable_scopes.pop();
        self.loop_scopes.pop();
        self.pop_loan_scope();
        self.reference_origins
            .retain(|(index, _), _| *index < exited_scope);
        self.scheduling_origins
            .retain(|(index, _), _| *index < exited_scope);
        self.clear_move_scope(exited_scope);
        Ok(returns)
    }

    pub(super) fn merge_reference_origins(&mut self, states: Vec<BindingOrigins>) {
        let mut merged = HashMap::default();
        for state in states {
            for (key, origin) in state {
                merged
                    .entry(key)
                    .and_modify(|existing: &mut ReferenceProvenance| {
                        existing.extend(origin.clone())
                    })
                    .or_insert(origin);
            }
        }
        self.reference_origins = merged;
    }

    fn record_loop_origin_edge(&mut self, is_break: bool) {
        if self.nll.current().is_none() {
            return;
        }
        let context = self.loop_contexts.last_mut().expect("loop context exists");
        let state = self
            .reference_origins
            .iter()
            .filter(|((scope, _), _)| *scope < context.enclosing_scopes)
            .map(|(key, origin)| (key.clone(), origin.clone()))
            .collect();
        if is_break {
            context.break_origins.push(state);
        } else {
            context.continue_origins.push(state);
        }
    }

    pub(super) fn merge_loop_origins(
        &mut self,
        context: LoopContext,
        entry: BindingOrigins,
        body_reachable: bool,
    ) {
        let mut states = context.break_origins;
        states.extend(context.continue_origins);
        // A back edge can reach an exit on a later iteration; while/for can
        // also exit through their header without ever entering the body.
        if !context.value_loop {
            states.push(entry);
        }
        if body_reachable {
            states.push(self.reference_origins.clone());
        }
        self.merge_reference_origins(states);
    }

    /// Provenance of a value `break`. A reference-bearing value whose origin
    /// cannot be resolved stays unknown, exactly like an `if` branch tail, so
    /// the join rejects it instead of treating it as reference-free.
    fn break_value_origin(
        &mut self,
        value: &Expr,
        value_type: ValueType,
    ) -> Result<ReferenceProvenance, Diagnostic> {
        let has_references = self.type_has_references(value_type)?;
        Ok(match self.reference_origin(value)? {
            Some(origin) => origin,
            None if has_references => ReferenceProvenance::unknown(),
            None => ReferenceProvenance::default(),
        })
    }

    /// A value `break` leaves every scope inside the loop body at once, so a
    /// reference to any binding declared there escapes with the value. This is
    /// the loop counterpart of the block-local check on an `if` branch tail,
    /// widened to every nested body scope because the break may sit deep
    /// inside an inner block.
    fn reject_loop_local_escape(
        &mut self,
        origin: &ReferenceProvenance,
        value_type: ValueType,
        enclosing_scopes: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let has_references = self.type_has_references(value_type)?;
        let tracks_origins = has_references
            || (!origin.sources.is_empty()
                && (self.type_contains_function(value_type)?
                    || self.type_contains_future(value_type)?));
        if self.collecting_effects || !tracks_origins {
            return Ok(());
        }
        let escapes = origin.sources.iter().any(|source| {
            matches!(
                source,
                ReferenceSource::Borrowed {
                    place: BorrowPlace {
                        root: BorrowRoot::Local { scope_index, .. },
                        ..
                    },
                    ..
                } if *scope_index >= enclosing_scopes
            )
        });
        if escapes {
            return Err(at(
                span,
                "a reference to a block-local binding cannot escape its scope",
            ));
        }
        Ok(())
    }

    pub(super) fn check_statement(
        &mut self,
        statement: &Stmt,
        return_type: ValueType,
    ) -> Result<bool, Diagnostic> {
        self.nll.fork();
        let result = self.check_statement_inner(statement, return_type);
        if result.is_ok() && self.conditional_depth == 0 {
            self.flush_moved_origins();
        }
        result
    }

    fn check_statement_inner(
        &mut self,
        statement: &Stmt,
        return_type: ValueType,
    ) -> Result<bool, Diagnostic> {
        match statement {
            Stmt::Let {
                pattern,
                ty,
                value,
                immutable,
                span,
            } => {
                let current_scope_index = self.scopes.len() - 1;
                if matches!(
                    ty,
                    Some(Type::Reference(_, _) | Type::MutableReference(_, _))
                ) && !*immutable
                {
                    return Err(crate::diagnostic::immutable_reference_binding(*span));
                }
                let previous_mutable_borrow_permission = self.allow_mutable_borrow_initializer;
                let previous_shared_borrow_permission = self.allow_shared_borrow;
                self.allow_shared_borrow = matches!(ty, Some(Type::Reference(_, _)))
                    || matches!(
                        value,
                        Expr::Unary {
                            op: UnaryOp::Borrow,
                            ..
                        }
                    );
                self.allow_mutable_borrow_initializer = matches!(
                    value,
                    Expr::Unary {
                        op: UnaryOp::BorrowMut,
                        ..
                    }
                );
                let checked_value_type = (|| {
                    if let Some(ty) = ty {
                        let expected = self.resolve_type(ty, *span)?;
                        self.check_expr_expected(value, expected)
                    } else if let Expr::Call { name, args, .. } = value
                        && name == "vec_new"
                        && args.is_empty()
                    {
                        Err(at(
                            span_of_expr(value),
                            "`vec_new()` requires a `Vec<T>` type annotation",
                        ))
                    } else {
                        self.check_expr(value, false)
                    }
                })();
                self.allow_mutable_borrow_initializer = previous_mutable_borrow_permission;
                self.allow_shared_borrow = previous_shared_borrow_permission;
                let value_type = checked_value_type?;
                if matches!(value_type, ValueType::MutableReference(_))
                    && !matches!(
                        value,
                        Expr::Unary {
                            op: UnaryOp::BorrowMut,
                            ..
                        } | Expr::Call { .. }
                            | Expr::CallValue { .. }
                            | Expr::If { .. }
                            | Expr::Match { .. }
                            | Expr::Field { .. }
                            | Expr::Index { .. }
                    )
                {
                    return Err(at(
                        span_of_expr(value),
                        "mutable references cannot be copied into another binding",
                    ));
                }
                if let Expr::Unary {
                    op: UnaryOp::BorrowMut,
                    value: borrowed,
                    ..
                } = value
                    && self.reborrow_parts(borrowed, false)?.is_none()
                {
                    let Some(source) = Self::direct_local_place_root(borrowed) else {
                        return Err(at(
                            span_of_expr(borrowed),
                            "borrowed place must start with a local binding",
                        ));
                    };
                    if self.is_immutable_binding(source) || self.is_loop_variable(source) {
                        return Err(at(
                            span_of_expr(borrowed),
                            "mutable borrowing requires a mutable local binding",
                        ));
                    }
                    let borrow_place = self.borrow_place(borrowed, span_of_expr(borrowed))?;
                    let candidates = self.mutably_borrowed_candidates(&borrow_place);
                    if !candidates.is_empty() {
                        self.nll.record_conflict(
                            span_of_expr(borrowed),
                            ConflictKind::AlreadyMutablyBorrowed {
                                name: source.to_owned(),
                            },
                            candidates,
                        );
                    }
                }
                if matches!(
                    value_type,
                    ValueType::Reference(_) | ValueType::MutableReference(_)
                ) && !*immutable
                {
                    return Err(crate::diagnostic::immutable_reference_binding(*span));
                }
                if matches!(value, Expr::Array(elements, _) if elements.is_empty()) && ty.is_none()
                {
                    return Err(at(
                        span_of_expr(value),
                        "empty array literals require an array type annotation",
                    ));
                }
                let binding_type = match ty {
                    Some(ty) => self.resolve_type(ty, *span)?,
                    None => value_type,
                };
                let context = match (pattern, ty) {
                    (MatchPattern::Binding(name), Some(_)) => format!("initializer for `{name}`"),
                    _ => "binding initializer".to_owned(),
                };
                self.expect_type(value_type, binding_type, span_of_expr(value), &context)?;
                let mut bindings = Vec::new();
                let mut seen = crate::collections::HashSet::default();
                self.check_pattern(pattern, binding_type, *span, &mut bindings, &mut seen)?;
                if let Some((name, _)) = bindings
                    .iter()
                    .find(|(name, _)| self.scopes.last().unwrap().contains_key(name))
                {
                    return Err(at(
                        *span,
                        format!("`{name}` is already declared in this scope"),
                    ));
                }
                let mut origins = HashMap::default();
                let origin = self.component_origin(value)?;
                Self::pattern_origins(pattern, &origin, &mut origins);
                let scheduling_sources = self.scheduling_expr_sources(value);
                if bindings.is_empty()
                    && let Some(kind) = reference_kind(binding_type)
                {
                    self.validate_reference_binding(&origin, kind, *span)?;
                }
                for (name, binding_type) in bindings {
                    self.nll_record_local_def(current_scope_index, &name);
                    self.scheduling_origins.insert(
                        (current_scope_index, name.clone()),
                        scheduling_sources.clone(),
                    );
                    let mut provenance = origins.remove(&name).unwrap_or_default();
                    provenance.strip_owned_capabilities();
                    if self.type_has_references(binding_type)?
                        || matches!(
                            binding_type,
                            ValueType::Vector(_)
                                | ValueType::Weak(_)
                                | ValueType::Future(_)
                                | ValueType::NativeTask(_)
                        )
                        || self.type_contains_future(binding_type)?
                        || (self.type_contains_function(binding_type)?
                            && (!provenance.sources.is_empty()
                                || provenance.capture_effect.is_some()))
                    {
                        let bound = self.bind_reference(
                            provenance,
                            reference_kind(binding_type).unwrap_or(BorrowKind::Shared),
                            *span,
                        )?;
                        self.nll_record_reference_binding(current_scope_index, &name, &bound);
                        self.reference_origins
                            .insert((current_scope_index, name.clone()), bound);
                    }
                    self.scopes
                        .last_mut()
                        .unwrap()
                        .insert(name.clone(), binding_type);
                    self.initialize_move_binding(current_scope_index, &name, binding_type)?;
                    if *immutable {
                        self.immutable_scopes.last_mut().unwrap().insert(name);
                    }
                }
                Ok(false)
            }
            Stmt::Assign { name, value, span } => {
                let captured = self.is_captured_binding(name);
                self.nll_record_local_use(name);
                if !captured {
                    self.reject_borrowed(name, *span)?;
                }
                let binding_type = if let Some(ty) = self.lookup_local(name) {
                    ty
                } else if let Some(global) = self.find_global_name(name) {
                    let declaration = self.global_declarations[&global].clone();
                    if declaration.module != self.module_context && !declaration.is_public {
                        return Err(at(*span, format!("global `{name}` is private")));
                    }
                    if !declaration.mutable {
                        return Err(at(
                            *span,
                            format!("cannot assign to immutable global `{name}`"),
                        ));
                    }
                    self.check_global(&global, *span)?
                } else {
                    return Err(at(*span, format!("undefined variable `{name}`")));
                };
                self.record_capture_use(name, *span)?;
                if self.is_loop_variable(name) {
                    return Err(at(
                        *span,
                        format!("cannot assign to immutable loop variable `{name}`"),
                    ));
                }
                if self.is_immutable_binding(name) {
                    return Err(at(
                        *span,
                        format!("cannot assign to immutable binding `{name}`"),
                    ));
                }
                if matches!(
                    binding_type,
                    ValueType::Reference(_) | ValueType::MutableReference(_)
                ) {
                    return Err(at(*span, "reference bindings cannot be reassigned"));
                }
                if !captured {
                    self.reject_borrowed(name, *span)?;
                }
                let value_type = self.check_expr_expected(value, binding_type)?;
                self.expect_type(
                    value_type,
                    binding_type,
                    span_of_expr(value),
                    &format!("assignment to `{name}`"),
                )?;
                let value_origin = self.reference_origin(value)?.map(|mut origin| {
                    origin.vector_site = None;
                    origin
                });
                if let Some((scope, _)) = self.lookup_local_with_scope(name) {
                    let scheduling_sources = self.scheduling_expr_sources(value);
                    let origins = self
                        .scheduling_origins
                        .entry((scope, name.clone()))
                        .or_default();
                    Self::extend_scheduling_sources(origins, scheduling_sources);
                }
                let target = Expr::Variable(name.clone(), *span, Vec::new());
                self.detach_assigned_place(&target);
                self.restore_assigned_place(&target, *span)?;
                let value_has_references = self.type_has_references(binding_type)?
                    || (value_origin.as_ref().is_some_and(|origin| {
                        !origin.sources.is_empty() || origin.capture_effect.is_some()
                    }) && (self.type_contains_function(binding_type)?
                        || self.type_contains_future(binding_type)?
                        || matches!(binding_type, ValueType::Weak(_) | ValueType::NativeTask(_))));
                if value_has_references
                    || matches!(
                        binding_type,
                        ValueType::Vector(_)
                            | ValueType::Weak(_)
                            | ValueType::Future(_)
                            | ValueType::NativeTask(_)
                    )
                    || self.type_contains_future(binding_type)?
                {
                    if let Some((scope, _)) = self.lookup_local_with_scope(name) {
                        self.nll_record_local_def(scope, name);
                        if let Some(mut provenance) = value_origin {
                            provenance.strip_owned_capabilities();
                            self.validate_assignment_origin(&provenance, scope, *span)?;
                            let bound = self.bind_assignment_reference(provenance, *span)?;
                            if captured {
                                self.extend_reference_origin(scope, name, &bound);
                            } else {
                                self.reference_origins
                                    .insert((scope, name.clone()), bound.clone());
                                self.nll_record_reference_binding(scope, name, &bound);
                            }
                        } else if !captured {
                            self.reference_origins
                                .insert((scope, name.clone()), ReferenceProvenance::unknown());
                        }
                    } else if value_has_references && self.find_global_name(name).is_some() {
                        let Some(provenance) = value_origin else {
                            return Err(at(
                                *span,
                                "cannot establish the origin of this global assignment",
                            ));
                        };
                        self.validate_global_assignment_origin(&provenance, *span)?;
                    }
                } else if self.type_contains_function(binding_type)?
                    && let Some((scope, _)) = self.lookup_local_with_scope(name)
                {
                    self.nll_record_local_def(scope, name);
                    if captured {
                        if let Some(provenance) = value_origin {
                            self.extend_reference_origin(scope, name, &provenance);
                        }
                    } else {
                        self.reference_origins
                            .insert((scope, name.clone()), value_origin.unwrap_or_default());
                    }
                }
                Ok(false)
            }
            Stmt::AssignPlace {
                target,
                value,
                span,
            } => {
                let root = assignment_root(target)
                    .ok_or_else(|| at(*span, "assignment target must start with a variable"))?;
                let through_pointer = place_contains_dereference(target);
                let binding_type = if let Some(ty) = self.lookup_local(root) {
                    ty
                } else if let Some(global) = self.find_global_name(root) {
                    let declaration = self.global_declarations[&global].clone();
                    if declaration.module != self.module_context && !declaration.is_public {
                        return Err(at(*span, format!("global `{root}` is private")));
                    }
                    if !declaration.mutable {
                        return Err(at(
                            *span,
                            format!("cannot assign through immutable global `{root}`"),
                        ));
                    }
                    self.check_global(&global, *span)?
                } else {
                    return Err(at(*span, format!("undefined variable `{root}`")));
                };
                self.record_capture_use(root, *span)?;
                self.nll_record_local_use(root);
                let mut destination_origin = None;
                let target_type = if through_pointer {
                    match self.reference_place_access(target, *span)? {
                        Some(ReferencePlaceAccess::Raw { target_type }) => target_type,
                        Some(ReferencePlaceAccess::Safe {
                            target_type,
                            provenance,
                            projections,
                            ..
                        }) => {
                            self.check_reference_access(
                                &provenance,
                                &projections,
                                AccessMode::Write,
                                *span,
                            )?;
                            destination_origin = Some(provenance);
                            target_type
                        }
                        None => self.check_place(target, binding_type)?,
                    }
                } else {
                    self.check_place(target, binding_type)?
                };
                if !through_pointer
                    && self.lookup_local(root).is_some()
                    && !self.is_captured_binding(root)
                {
                    self.reject_borrowed_place(target, *span)?;
                }
                if matches!(
                    target_type,
                    ValueType::Reference(_) | ValueType::MutableReference(_)
                ) && matches!(target, Expr::Variable(..))
                {
                    return Err(at(*span, "reference bindings cannot be reassigned"));
                }
                if through_pointer && !self.place_is_mutable(target)? {
                    if let Expr::Unary { value: pointer, .. } = target
                        && matches!(
                            self.check_expr_no_place_move(pointer, false)?,
                            ValueType::Reference(_)
                        )
                    {
                        return Err(at(*span, "assignment target must start with a variable"));
                    }
                    return Err(at(*span, "cannot assign through an immutable pointer"));
                }
                let vector_place = self.place_crosses_vector(target, binding_type)?;
                if vector_place {
                    let value_type = self.check_expr_expected(value, target_type)?;
                    self.expect_type(
                        value_type,
                        target_type,
                        span_of_expr(value),
                        "vector element assignment",
                    )?;
                    let value_origin = self.reference_origin(value)?;
                    let scheduling_sources = self.scheduling_expr_sources(value);
                    self.record_place_assignment_origin(
                        root,
                        target,
                        target_type,
                        through_pointer,
                        vector_place,
                        destination_origin.as_ref(),
                        value_origin,
                        &scheduling_sources,
                        *span,
                    )?;
                    self.nll_record_target_uses(target);
                    return Ok(false);
                }
                let is_global = self.lookup_local(root).is_none();
                if !through_pointer && !is_global && self.is_loop_variable(root) {
                    return Err(at(
                        *span,
                        format!("cannot assign through immutable loop variable `{root}`"),
                    ));
                }
                if !through_pointer && !is_global && self.is_immutable_binding(root) {
                    return Err(at(
                        *span,
                        format!("cannot assign through immutable binding `{root}`"),
                    ));
                }
                let previous_borrow_permission = self.allow_mutable_borrow_initializer;
                if matches!(target, Expr::Field { .. } | Expr::Index { .. })
                    && self.type_has_mutable_references(target_type)?
                {
                    self.allow_mutable_borrow_initializer = true;
                }
                let checked_value = self.check_expr_expected(value, target_type);
                self.allow_mutable_borrow_initializer = previous_borrow_permission;
                let value_type = checked_value?;
                let context = match target {
                    Expr::Field { name, .. } => format!("assignment to field `{name}`"),
                    Expr::Index { .. } => format!("array element assignment to `{root}`"),
                    _ => format!("assignment to `{root}`"),
                };
                self.expect_type(value_type, target_type, span_of_expr(value), &context)?;
                if matches!(target, Expr::Field { .. } | Expr::Index { .. }) {
                    self.consume_plain_reference_for_storage(
                        value,
                        value_type,
                        span_of_expr(value),
                    )?;
                }
                let value_origin = self.reference_origin(value)?;
                let scheduling_sources = self.scheduling_expr_sources(value);
                if !through_pointer {
                    self.detach_assigned_place(target);
                    self.restore_assigned_place(target, *span)?;
                }
                self.record_place_assignment_origin(
                    root,
                    target,
                    target_type,
                    through_pointer,
                    vector_place,
                    destination_origin.as_ref(),
                    value_origin,
                    &scheduling_sources,
                    *span,
                )?;
                self.nll_record_target_uses(target);
                Ok(false)
            }
            Stmt::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                let condition_type = self.check_expr(condition, false)?;
                self.expect_type(
                    condition_type,
                    ValueType::Bool,
                    span_of_expr(condition),
                    "if condition",
                )?;
                let fork = self.nll.current();
                let then_entry = self.nll.new_node();
                let else_entry = self.nll.new_node();
                let join = self.nll.new_node();
                if let Some(fork) = fork {
                    self.nll.link(fork, then_entry);
                    self.nll.link(fork, else_entry);
                }
                let snapshot = self.reference_origins.clone();
                let conditional = self.begin_conditional();
                let move_snapshot = self.move_snapshot();
                self.conditional_depth += 1;
                self.nll.set_current(Some(then_entry));
                self.reference_origins = snapshot.clone();
                self.begin_conditional_branch(&conditional);
                self.restore_move_snapshot(&move_snapshot);
                let then_returns = self.check_block(then_block, return_type, false)?;
                let then_reachable = self.nll.current().is_some();
                let then_loans = self.end_conditional_branch(then_reachable);
                let then_origins = self.reference_origins.clone();
                let then_moves = self.move_snapshot();
                self.nll.link_current(join);
                self.nll.set_current(Some(else_entry));
                self.reference_origins = snapshot.clone();
                self.begin_conditional_branch(&conditional);
                self.restore_move_snapshot(&move_snapshot);
                let else_returns = if let Some(block) = else_block {
                    self.check_block(block, return_type, false)?
                } else {
                    false
                };
                let else_reachable = self.nll.current().is_some();
                let else_loans = self.end_conditional_branch(else_reachable);
                let else_origins = self.reference_origins.clone();
                let else_moves = self.move_snapshot();
                self.nll.link_current(join);
                self.nll
                    .set_current((then_reachable || else_reachable).then_some(join));
                let mut branch_origins = Vec::new();
                if then_reachable {
                    branch_origins.push(then_origins);
                }
                if else_reachable {
                    branch_origins.push(else_origins);
                }
                self.merge_reference_origins(branch_origins);
                let mut branch_loans = Vec::new();
                if then_reachable {
                    branch_loans.push(then_loans);
                }
                if else_reachable {
                    branch_loans.push(else_loans);
                }
                self.finish_conditional(conditional, branch_loans);
                let mut branch_moves = Vec::new();
                if then_reachable {
                    branch_moves.push(then_moves);
                }
                if else_reachable {
                    branch_moves.push(else_moves);
                }
                self.merge_move_states(branch_moves);
                self.conditional_depth -= 1;
                Ok(then_returns && else_returns)
            }
            Stmt::While {
                condition, body, ..
            } => {
                self.converge_loop_scheduling(body);
                let header = self.nll.current().expect("statement point exists");
                let condition_type = self.check_expr(condition, false)?;
                self.expect_type(
                    condition_type,
                    ValueType::Bool,
                    span_of_expr(condition),
                    "while condition",
                )?;
                let condition_exit = self.nll.current();
                let body_entry = self.nll.new_node();
                let exit = self.nll.new_node();
                if let Some(condition_exit) = condition_exit {
                    self.nll.link(condition_exit, body_entry);
                    self.nll.link(condition_exit, exit);
                }
                self.nll.push_loop(header, exit);
                self.nll.set_current(Some(body_entry));
                let snapshot = self.reference_origins.clone();
                self.loop_contexts.push(LoopContext {
                    value_loop: false,
                    result_type: None,
                    break_origins: Vec::new(),
                    continue_origins: Vec::new(),
                    break_value_origins: Vec::new(),
                    enclosing_scopes: self.scopes.len(),
                    enclosing_loans: self.loans.len(),
                    moves: ownership::LoopMoveContext {
                        entry: self.move_snapshot(),
                        breaks: Vec::new(),
                        continues: Vec::new(),
                    },
                });
                let body_result = self.check_block(body, return_type, false);
                let context = self.loop_contexts.pop().expect("loop context exists");
                let body_reachable = self.nll.current().is_some();
                let body_moves = body_reachable.then(|| self.move_snapshot());
                self.nll.link_current(header);
                self.nll.pop_loop();
                self.nll.set_current(Some(exit));
                body_result?;
                self.finish_loop_moves(
                    &context.moves,
                    body_moves.as_ref(),
                    span_of_expr(condition),
                )?;
                self.merge_loop_origins(context, snapshot, body_reachable);
                Ok(false)
            }
            Stmt::For {
                name,
                start,
                end,
                body,
                ..
            } => {
                let start_type = self.check_expr(start, false)?;
                self.expect_type(
                    start_type,
                    ValueType::I64,
                    span_of_expr(start),
                    "for range start",
                )?;
                let end_type = self.check_expr(end, false)?;
                self.expect_type(end_type, ValueType::I64, span_of_expr(end), "for range end")?;

                let header = self.nll.fork();
                self.scopes.push(crate::collections::map_from([(
                    name.clone(),
                    ValueType::I64,
                )]));
                self.immutable_scopes
                    .push(crate::collections::set_from([name.clone()]));
                self.loop_scopes
                    .push(crate::collections::set_from([name.clone()]));
                let loop_scope = self.scopes.len() - 1;
                self.scheduling_origins
                    .insert((loop_scope, name.clone()), Vec::new());
                self.nll.record_def(loop_scope, name);
                let body_entry = self.nll.new_node();
                let exit = self.nll.new_node();
                self.nll.link(header, body_entry);
                self.nll.link(header, exit);
                self.nll.push_loop(header, exit);
                self.nll.set_current(Some(body_entry));
                let enclosing_loans = self.loans.len();
                self.push_loan_scope();
                let snapshot = self.reference_origins.clone();
                self.loop_contexts.push(LoopContext {
                    value_loop: false,
                    result_type: None,
                    break_origins: Vec::new(),
                    continue_origins: Vec::new(),
                    break_value_origins: Vec::new(),
                    enclosing_scopes: loop_scope,
                    enclosing_loans,
                    moves: ownership::LoopMoveContext {
                        entry: self.move_snapshot(),
                        breaks: Vec::new(),
                        continues: Vec::new(),
                    },
                });
                self.converge_loop_scheduling(body);
                let body_result = self.check_block(body, return_type, false);
                let context = self.loop_contexts.pop().expect("loop context exists");
                let body_reachable = self.nll.current().is_some();
                let body_moves = body_reachable.then(|| self.move_snapshot());
                self.nll.link_current(header);
                self.nll.pop_loop();
                self.nll.set_current(Some(exit));
                body_result?;
                self.scopes.pop();
                self.immutable_scopes.pop();
                self.loop_scopes.pop();
                self.pop_loan_scope();
                self.scheduling_origins
                    .retain(|(scope, _), _| *scope < loop_scope);
                self.finish_loop_moves(&context.moves, body_moves.as_ref(), span_of_expr(start))?;
                self.merge_loop_origins(context, snapshot, body_reachable);
                Ok(false)
            }
            Stmt::ForArray {
                name,
                array,
                body,
                span,
            } => {
                let array_type = self.check_expr(array, false)?;
                let element = match array_type {
                    ValueType::Array(index) => self.array_shapes[index].element,
                    ValueType::Vector(index) => self.vector_shapes[index].element,
                    _ => return Err(at(*span, "array iteration requires an array or vector")),
                };
                if self.type_has_mutable_references(ValueType::from(element))? {
                    return Err(at(
                        *span,
                        "array iteration cannot move elements containing mutable references",
                    ));
                }
                let mut element_origin = self.component_origin(array)?.element_origin();
                let header = self.nll.fork();
                let element_type = ValueType::from(element);
                self.scopes
                    .push(crate::collections::map_from([(name.clone(), element_type)]));
                self.immutable_scopes
                    .push(crate::collections::set_from([name.clone()]));
                self.loop_scopes
                    .push(crate::collections::set_from([name.clone()]));
                let loop_scope = self.scopes.len() - 1;
                let element_scheduling = self.scheduling_expr_sources(array);
                self.scheduling_origins
                    .insert((loop_scope, name.clone()), element_scheduling);
                self.nll.record_def(loop_scope, name);
                let body_entry = self.nll.new_node();
                let exit = self.nll.new_node();
                self.nll.link(header, body_entry);
                self.nll.link(header, exit);
                self.nll.push_loop(header, exit);
                self.nll.set_current(Some(body_entry));
                let enclosing_loans = self.loans.len();
                self.push_loan_scope();
                let snapshot = self.reference_origins.clone();
                if self.type_has_references(element_type)?
                    || matches!(
                        element_type,
                        ValueType::Vector(_)
                            | ValueType::Weak(_)
                            | ValueType::Future(_)
                            | ValueType::NativeTask(_)
                    )
                    || self.type_contains_future(element_type)?
                    || (self.type_contains_function(element_type)?
                        && (!element_origin.sources.is_empty()
                            || element_origin.capture_effect.is_some()))
                {
                    element_origin.strip_owned_capabilities();
                    let (bound, fresh_loans) = self.bind_reference_with_fresh_loans(
                        element_origin,
                        BorrowKind::Shared,
                        *span,
                    )?;
                    self.reference_origins
                        .insert((loop_scope, name.clone()), bound);
                    self.nll_record_reference_loans(loop_scope, name, &fresh_loans);
                }
                self.loop_contexts.push(LoopContext {
                    value_loop: false,
                    result_type: None,
                    break_origins: Vec::new(),
                    continue_origins: Vec::new(),
                    break_value_origins: Vec::new(),
                    enclosing_scopes: loop_scope,
                    enclosing_loans,
                    moves: ownership::LoopMoveContext {
                        entry: self.move_snapshot(),
                        breaks: Vec::new(),
                        continues: Vec::new(),
                    },
                });
                self.converge_loop_scheduling(body);
                let body_result = self.check_block(body, return_type, false);
                let context = self.loop_contexts.pop().expect("loop context exists");
                let body_reachable = self.nll.current().is_some();
                let body_moves = body_reachable.then(|| self.move_snapshot());
                self.nll.link_current(header);
                self.nll.pop_loop();
                self.nll.set_current(Some(exit));
                body_result?;
                self.scopes.pop();
                self.immutable_scopes.pop();
                self.loop_scopes.pop();
                self.pop_loan_scope();
                self.finish_loop_moves(&context.moves, body_moves.as_ref(), *span)?;
                self.reference_origins
                    .retain(|(scope, _), _| *scope < loop_scope);
                self.scheduling_origins
                    .retain(|(scope, _), _| *scope < loop_scope);
                self.merge_loop_origins(context, snapshot, body_reachable);
                Ok(false)
            }
            Stmt::Break { value, span } => {
                let Some(context) = self.loop_contexts.last() else {
                    return Err(at(*span, "`break` is only valid inside a loop"));
                };
                if context.value_loop != value.is_some() {
                    return Err(at(
                        *span,
                        if context.value_loop {
                            "a value-producing loop requires `break` with a value"
                        } else {
                            "`break` with a value is only valid inside a value-producing `loop`"
                        },
                    ));
                }
                if let Some(value) = value {
                    if let Expr::Unary {
                        op: UnaryOp::BorrowMut,
                        value: borrowed,
                        ..
                    } = value
                        && let Expr::Variable(source, source_span, _) = borrowed.as_ref()
                    {
                        let borrow_place = self.borrow_place(borrowed, *source_span)?;
                        let candidates = self.mutably_borrowed_candidates(&borrow_place);
                        if !candidates.is_empty() {
                            self.nll.record_conflict(
                                *source_span,
                                ConflictKind::AlreadyMutablyBorrowed {
                                    name: source.clone(),
                                },
                                candidates,
                            );
                        }
                    }
                    let value_type = self.check_expr(value, false)?;
                    if matches!(
                        value_type,
                        ValueType::Reference(_) | ValueType::MutableReference(_)
                    ) {
                        return Err(at(*span, "references cannot escape through loop breaks"));
                    }
                    if value_type == ValueType::Unit {
                        return Err(at(*span, "a loop break value cannot have type `unit`"));
                    }
                    let mut value_origin = self.break_value_origin(value, value_type)?;
                    let expected = self
                        .loop_contexts
                        .last()
                        .and_then(|context| context.result_type);
                    if let Some(expected) = expected {
                        self.expect_type(
                            value_type,
                            expected,
                            span_of_expr(value),
                            "loop break value",
                        )?;
                    } else {
                        self.loop_contexts.last_mut().unwrap().result_type = Some(value_type);
                    }
                    let (enclosing_scopes, enclosing_loans) = {
                        let context = self.loop_contexts.last().expect("loop context exists");
                        (context.enclosing_scopes, context.enclosing_loans)
                    };
                    self.reject_loop_local_escape(
                        &value_origin,
                        value_type,
                        enclosing_scopes,
                        span_of_expr(value),
                    )?;
                    // The break leaves every loan scope opened inside the loop
                    // body, so a loan created there is already dead by the time
                    // the loop result is bound. Drop those loans and the owned
                    // capability they backed, as an `if` branch tail does, so
                    // the consumer rebinds the value with live loans instead of
                    // inheriting stale ones.
                    let exited_loans: Vec<usize> = self.loans[enclosing_loans..]
                        .iter()
                        .flatten()
                        .map(|loan| loan.id)
                        .collect();
                    value_origin.remove_loans(&exited_loans);
                    self.loop_contexts
                        .last_mut()
                        .unwrap()
                        .break_value_origins
                        .push(value_origin);
                }
                self.record_loop_origin_edge(true);
                self.record_loop_move_edge(true);
                if let Some(exit) = self.nll.loop_exit() {
                    self.nll.link_current(exit);
                }
                self.nll.set_current(None);
                Ok(false)
            }
            Stmt::Continue { span } => {
                if self.loop_contexts.is_empty() {
                    return Err(at(*span, "`continue` is only valid inside a loop"));
                }
                self.record_loop_origin_edge(false);
                self.record_loop_move_edge(false);
                if let Some(header) = self.nll.loop_header() {
                    self.nll.link_current(header);
                }
                self.nll.set_current(None);
                Ok(false)
            }
            Stmt::Return { value, span } => {
                if let Some(value) = value {
                    let value_type = self.check_expr_expected(value, return_type)?;
                    let value_origin = self.reference_origin(value)?;
                    if self.type_has_references(value_type)?
                        || (value_origin
                            .as_ref()
                            .is_some_and(|origin| !origin.sources.is_empty())
                            && (self.type_contains_function(value_type)?
                                || self.type_contains_future(value_type)?))
                    {
                        self.validate_return_provenance(value, *span)?;
                    }
                    self.expect_type(value_type, return_type, span_of_expr(value), "return value")?;
                } else if return_type != ValueType::Unit {
                    return Err(at(
                        *span,
                        "`return;` is only valid in a function returning `unit`",
                    ));
                }
                self.nll.set_current(None);
                Ok(true)
            }
            Stmt::Expr(expr) => {
                self.check_expr(expr, false)?;
                Ok(false)
            }
        }
    }

    fn record_place_assignment_origin(
        &mut self,
        root: &str,
        target: &Expr,
        target_type: ValueType,
        through_pointer: bool,
        crosses_vector: bool,
        destination: Option<&ReferenceProvenance>,
        value_origin: Option<ReferenceProvenance>,
        scheduling_sources: &[usize],
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !scheduling_sources.is_empty()
            && let Some((scope, root_type)) = self.lookup_local_with_scope(root)
        {
            self.extend_scheduling_origins_at(scope, root, scheduling_sources);
            if !through_pointer {
                if matches!(root_type, ValueType::Vector(_)) {
                    self.extend_vector_scheduling_aliases(
                        scope,
                        root,
                        root_type,
                        scheduling_sources,
                    )?;
                }
            } else if let Some(destination) = destination {
                let mut destinations = Vec::new();
                for source in &destination.sources {
                    let Some(place) = source.place() else {
                        continue;
                    };
                    let BorrowRoot::Local { scope_index, name } = &place.root else {
                        continue;
                    };
                    let key = (*scope_index, name.clone());
                    if key != (scope, root.to_owned()) && !destinations.contains(&key) {
                        destinations.push(key);
                    }
                }
                for (destination_scope, destination_name) in destinations {
                    self.extend_scheduling_origins_at(
                        destination_scope,
                        &destination_name,
                        scheduling_sources,
                    );
                }
            }
        }
        let value_has_references = self.type_has_references(target_type)?
            || value_origin
                .as_ref()
                .is_some_and(|origin| !origin.retained_vector_sites().is_empty())
            || (value_origin.as_ref().is_some_and(|origin| {
                !origin.sources.is_empty() || origin.capture_effect.is_some()
            }) && (self.type_contains_function(target_type)?
                || self.type_contains_future(target_type)?
                || matches!(target_type, ValueType::Weak(_))));
        if !value_has_references {
            return Ok(());
        }
        let Some((scope, root_type)) = self.lookup_local_with_scope(root) else {
            if self.find_global_name(root).is_some() {
                let Some(provenance) = value_origin else {
                    return Err(at(
                        span,
                        "cannot establish the origin of this global assignment",
                    ));
                };
                self.validate_global_assignment_origin(&provenance, span)?;
            }
            return Ok(());
        };
        let Some(mut provenance) = value_origin else {
            return Ok(());
        };
        provenance.strip_owned_capabilities();
        if !through_pointer
            && scope == 0
            && (crosses_vector || matches!(root_type, ValueType::Vector(_)))
        {
            return Err(at(
                span,
                "cannot assign a reference-bearing value through a vector parameter",
            ));
        }
        if through_pointer {
            let Some(destination) = destination else {
                return Err(at(
                    span,
                    "cannot assign a reference-bearing value through an untracked pointer",
                ));
            };
            self.validate_dereferenced_assignment_origin(&provenance, destination, span)?;
        } else {
            self.validate_assignment_origin(&provenance, scope, span)?;
        }
        let bound = self.bind_assignment_reference(provenance, span)?;
        if !through_pointer && matches!(root_type, ValueType::Vector(_)) {
            self.record_vector_origin_aliases(scope, root, root_type, &bound, span)?;
        } else {
            if !through_pointer
                && !matches!(root_type, ValueType::Vector(_))
                && let Some(path) = Self::assignment_origin_path(target)
            {
                self.set_reference_origin_path(scope, root, &path, &bound);
            } else {
                self.extend_reference_origin(scope, root, &bound);
            }
            if through_pointer && let Some(destination) = destination {
                let mut destinations = Vec::new();
                for source in &destination.sources {
                    let Some(place) = source.place() else {
                        continue;
                    };
                    let BorrowRoot::Local { scope_index, name } = &place.root else {
                        continue;
                    };
                    let key = (*scope_index, name.clone());
                    if key != (scope, root.to_owned()) && !destinations.contains(&key) {
                        destinations.push(key);
                    }
                }
                for (destination_scope, destination_name) in destinations {
                    self.extend_reference_origin(destination_scope, &destination_name, &bound);
                }
            }
        }
        Ok(())
    }

    fn set_reference_origin_path(
        &mut self,
        scope: usize,
        name: &str,
        path: &[OriginComponent],
        origin: &ReferenceProvenance,
    ) {
        let key = (scope, name.to_owned());
        let mut combined = if path.is_empty() {
            ReferenceProvenance::default()
        } else {
            self.reference_origins
                .get(&key)
                .cloned()
                .unwrap_or_default()
        };
        combined.set_component_path(path, origin.clone());
        self.reference_origins.insert(key, combined.clone());
        self.nll_record_reference_binding(scope, name, &combined);
    }

    fn extend_reference_origin(&mut self, scope: usize, name: &str, origin: &ReferenceProvenance) {
        let key = (scope, name.to_owned());
        let mut combined = self
            .reference_origins
            .get(&key)
            .cloned()
            .unwrap_or_default();
        combined.components = None;
        combined.vector_site = None;
        combined.include_sources(origin.sources.iter().cloned());
        self.reference_origins.insert(key, combined.clone());
        self.nll_record_reference_binding(scope, name, &combined);
    }

    /// Record every local read an assignment target performs at the current
    /// program point. The target is evaluated before the value, but its uses
    /// must stay live through the right-hand side because the result is stored
    /// into it; index expressions can read references too.
    fn nll_record_target_uses(&mut self, target: &Expr) {
        self.nll_record_expr_uses(target);
    }

    fn nll_record_expr_uses(&mut self, expr: &Expr) {
        let mut pending = vec![expr];
        while let Some(expr) = pending.pop() {
            match expr {
                Expr::Variable(name, _, _) => self.nll_record_local_use(name),
                Expr::Tuple(elements, _) | Expr::Array(elements, _) => pending.extend(elements),
                Expr::Index { array, index, .. } => {
                    pending.push(array);
                    pending.push(index);
                }
                Expr::Field { value, .. }
                | Expr::Unary { value, .. }
                | Expr::Await { value, .. }
                | Expr::Try { value, .. } => pending.push(value),
                Expr::Binary { left, right, .. } => {
                    pending.push(left);
                    pending.push(right);
                }
                Expr::Call { name, args, .. } => {
                    self.nll_record_local_use(name);
                    pending.extend(args);
                }
                Expr::TraitCall { args, .. } => pending.extend(args),
                Expr::CallValue { callee, args, .. } => {
                    pending.push(callee);
                    pending.extend(args);
                }
                Expr::Struct { fields, .. } => {
                    pending.extend(fields.iter().map(|(_, value, _)| value));
                }
                Expr::Variant { payload, .. } => {
                    if let Some(payload) = payload {
                        pending.extend(payload);
                    }
                }
                Expr::If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    pending.push(condition);
                    self.nll_record_block_uses(then_block);
                    self.nll_record_block_uses(else_block);
                }
                Expr::Match { value, arms, .. } => {
                    pending.push(value);
                    for arm in arms {
                        self.nll_record_block_uses(&arm.body);
                    }
                }
                Expr::Loop { body, .. } => self.nll_record_block_uses(body),
                Expr::Integer(_, _)
                | Expr::Float32(_, _)
                | Expr::Float(_, _)
                | Expr::Bool(_, _)
                | Expr::String(_, _)
                | Expr::Null { .. }
                | Expr::Unit(_)
                | Expr::Lambda { .. } => {}
            }
        }
    }

    fn nll_record_block_uses(&mut self, block: &Block) {
        for statement in &block.statements {
            self.nll_record_statement_uses(statement);
        }
        if let Some(tail) = &block.tail {
            self.nll_record_expr_uses(tail);
        }
    }

    fn nll_record_statement_uses(&mut self, statement: &Stmt) {
        match statement {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } | Stmt::Expr(value) => {
                self.nll_record_expr_uses(value);
            }
            Stmt::If {
                condition,
                then_block,
                else_block,
            } => {
                self.nll_record_expr_uses(condition);
                self.nll_record_block_uses(then_block);
                if let Some(else_block) = else_block {
                    self.nll_record_block_uses(else_block);
                }
            }
            Stmt::While { condition, body } => {
                self.nll_record_expr_uses(condition);
                self.nll_record_block_uses(body);
            }
            Stmt::For {
                start, end, body, ..
            } => {
                self.nll_record_expr_uses(start);
                self.nll_record_expr_uses(end);
                self.nll_record_block_uses(body);
            }
            Stmt::ForArray { array, body, .. } => {
                self.nll_record_expr_uses(array);
                self.nll_record_block_uses(body);
            }
            Stmt::Break { value, .. } | Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.nll_record_expr_uses(value);
                }
            }
            Stmt::Continue { .. } => {}
            Stmt::AssignPlace { target, value, .. } => {
                self.nll_record_target_uses(target);
                self.nll_record_expr_uses(value);
            }
        }
    }
}

fn span_of_stmt(statement: &Stmt) -> Span {
    match statement {
        Stmt::Let { span, .. }
        | Stmt::Assign { span, .. }
        | Stmt::ForArray { span, .. }
        | Stmt::Break { span, .. }
        | Stmt::Continue { span, .. }
        | Stmt::Return { span, .. }
        | Stmt::AssignPlace { span, .. } => *span,
        Stmt::If { condition, .. } | Stmt::While { condition, .. } => span_of_expr(condition),
        Stmt::For { start, .. } => span_of_expr(start),
        Stmt::Expr(expr) => span_of_expr(expr),
    }
}

fn place_contains_dereference(expr: &Expr) -> bool {
    match expr {
        Expr::Unary {
            op: UnaryOp::Dereference,
            ..
        } => true,
        Expr::Field { value, .. } => place_contains_dereference(value),
        Expr::Index { array, .. } => place_contains_dereference(array),
        _ => false,
    }
}
