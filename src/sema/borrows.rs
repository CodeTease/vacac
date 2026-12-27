use super::nll::{ConflictKind, LoanOrigin};
use super::*;

pub(super) enum ReferencePlaceAccess {
    Raw {
        target_type: ValueType,
    },
    Safe {
        target_type: ValueType,
        provenance: ReferenceProvenance,
        projections: Vec<BorrowProjection>,
        kind: BorrowKind,
    },
}

impl Checker {
    pub(super) fn push_loan_scope(&mut self) {
        self.loans.push(Vec::new());
    }

    pub(super) fn pop_loan_scope(&mut self) {
        self.loans.pop();
    }

    pub(super) fn next_loan(
        &mut self,
        place: BorrowPlace,
        kind: BorrowKind,
        origin: LoanOrigin,
    ) -> usize {
        let id = self.next_loan_id;
        self.next_loan_id += 1;
        self.loans
            .last_mut()
            .expect("loan scope exists")
            .push(ActiveLoan { id, place, kind });
        self.nll.record_loan(id, kind, origin);
        id
    }

    pub(super) fn parameter_loan(
        &mut self,
        index: usize,
        lifetime: Option<String>,
        kind: BorrowKind,
    ) -> ReferenceProvenance {
        let callable = self.current_callable_id;
        let id = self.next_loan(
            BorrowPlace::parameter(callable, index),
            kind,
            LoanOrigin::Parameter,
        );
        ReferenceProvenance::parameter(index, lifetime, id, callable)
    }

    pub(super) fn validate_reference_binding(
        &self,
        provenance: &ReferenceProvenance,
        kind: BorrowKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.collecting_effects {
            return Ok(());
        }
        if provenance.is_unknown() && kind == BorrowKind::Mutable {
            return Err(at(
                span,
                "cannot establish the origin of this mutable reference",
            ));
        }
        Ok(())
    }

    /// Retain a new reference value. Every possible origin gains one child loan,
    /// which is what keeps the parent unavailable until this binding's scope ends.
    pub(super) fn bind_reference(
        &mut self,
        provenance: ReferenceProvenance,
        kind: BorrowKind,
        span: Span,
    ) -> Result<ReferenceProvenance, Diagnostic> {
        Ok(self
            .bind_reference_with_fresh_loans(provenance, kind, span)?
            .0)
    }

    /// Like `bind_reference`, and also returns the fresh loan ids created for
    /// this binding so callers can record only those as NLL carriers.
    pub(super) fn bind_reference_with_fresh_loans(
        &mut self,
        provenance: ReferenceProvenance,
        kind: BorrowKind,
        span: Span,
    ) -> Result<(ReferenceProvenance, Vec<usize>), Diagnostic> {
        let scope = self.loans.len() - 1;
        self.bind_reference_in_scope(provenance, kind, span, scope)
    }

    /// Retain a reference value whose loan must outlive the block that performs
    /// the assignment. Assignment loans live in the function-wide scope; NLL
    /// still ends their region at the destination binding's last use.
    pub(super) fn bind_assignment_reference(
        &mut self,
        provenance: ReferenceProvenance,
        span: Span,
    ) -> Result<ReferenceProvenance, Diagnostic> {
        Ok(self
            .bind_reference_in_scope(provenance, BorrowKind::Shared, span, 0)?
            .0)
    }

    fn bind_reference_in_scope(
        &mut self,
        mut provenance: ReferenceProvenance,
        kind: BorrowKind,
        span: Span,
        scope: usize,
    ) -> Result<(ReferenceProvenance, Vec<usize>), Diagnostic> {
        self.validate_reference_binding(&provenance, kind, span)?;
        let mut registered = Vec::new();
        provenance.for_each_source(&mut |source| {
            let Some(place) = source.place().cloned() else {
                return;
            };
            let loan_id = if let Some((_, id)) = registered.iter().find(|(key, _)| *key == place) {
                *id
            } else {
                let id = self.next_loan_id;
                self.next_loan_id += 1;
                self.loans[scope].push(ActiveLoan {
                    id,
                    place: place.clone(),
                    kind,
                });
                self.nll.record_loan(id, kind, LoanOrigin::Binding);
                registered.push((place, id));
                id
            };
            if let Some(loans) = source.loans_mut() {
                loans.push(loan_id);
            }
            source.as_derived();
        });
        provenance.mark_owned_capability();
        let loans = registered.into_iter().map(|(_, id)| id).collect();
        Ok((provenance, loans))
    }

    /// An assigned reference must not point into a binding that dies before the
    /// destination's own scope. A later NLL analysis cannot recover a source
    /// that has already left lexical scope.
    pub(super) fn validate_assignment_origin(
        &self,
        provenance: &ReferenceProvenance,
        destination_scope: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.collecting_effects {
            return Ok(());
        }
        for source in &provenance.sources {
            match source {
                ReferenceSource::Borrowed { place, .. } => match &place.root {
                    BorrowRoot::Local { scope_index, .. } if *scope_index > destination_scope => {
                        return Err(at(
                            span,
                            "cannot assign a reference to a binding that does not outlive the destination",
                        ));
                    }
                    BorrowRoot::Local { .. } | BorrowRoot::Parameter { .. } => {}
                },
                ReferenceSource::Unknown => {
                    return Err(at(span, "cannot establish the origin of this assignment"));
                }
                ReferenceSource::Parameter { .. } | ReferenceSource::Static => {}
            }
        }
        Ok(())
    }

    /// A value stored through a dereferenced mutable reference must outlive the
    /// aggregate that reference points at, not just the reference binding.
    pub(super) fn validate_dereferenced_assignment_origin(
        &self,
        value: &ReferenceProvenance,
        destination: &ReferenceProvenance,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.collecting_effects {
            return Ok(());
        }
        let mut destination_scope = None;
        let mut caller_owned = false;
        for source in &destination.sources {
            let source_scope = match source {
                ReferenceSource::Parameter { place, .. }
                | ReferenceSource::Borrowed { place, .. } => match &place.root {
                    BorrowRoot::Local { scope_index, .. } => *scope_index,
                    BorrowRoot::Parameter { .. } => {
                        caller_owned = true;
                        0
                    }
                },
                ReferenceSource::Static => 0,
                ReferenceSource::Unknown => {
                    return Err(at(
                        span,
                        "cannot establish the destination of this assignment",
                    ));
                }
            };
            destination_scope = Some(
                destination_scope.map_or(source_scope, |scope: usize| scope.min(source_scope)),
            );
        }
        let Some(destination_scope) = destination_scope else {
            return Err(at(
                span,
                "cannot establish the destination of this assignment",
            ));
        };
        if caller_owned && value.sources.iter().any(|source| source.place().is_some()) {
            return Err(at(
                span,
                "cannot assign a reference to a binding that does not outlive the destination",
            ));
        }
        self.validate_assignment_origin(value, destination_scope, span)
    }

    /// A global outlives every function activation, so any reference stored
    /// there must point into static storage rather than a local or parameter.
    pub(super) fn validate_global_assignment_origin(
        &self,
        provenance: &ReferenceProvenance,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.collecting_effects {
            return Ok(());
        }
        if provenance.sources.is_empty()
            || provenance
                .sources
                .iter()
                .any(|source| !matches!(source, ReferenceSource::Static))
        {
            return Err(at(
                span,
                "global assignments require references to static storage",
            ));
        }
        Ok(())
    }

    /// Reserve references that are only live for the duration of a call.
    pub(super) fn reserve_reference_argument(
        &mut self,
        provenance: &ReferenceProvenance,
        kind: BorrowKind,
    ) {
        let mut places = Vec::new();
        for source in &provenance.sources {
            if let Some(place) = source.place()
                && !places.contains(place)
            {
                places.push(place.clone());
            }
        }
        for place in places {
            self.next_loan(place, kind, LoanOrigin::Temporary);
        }
    }

    fn reference_conflict_candidates(
        &self,
        place: &BorrowPlace,
        loans: &[usize],
        mode: AccessMode,
    ) -> Vec<usize> {
        self.loans
            .iter()
            .flatten()
            .filter(|loan| !loans.contains(&loan.id))
            .filter(|loan| loan.place.overlaps(place))
            .filter(|loan| loan.kind.conflicts_with(mode))
            .map(|loan| loan.id)
            .collect()
    }

    pub(super) fn check_reference_access(
        &mut self,
        provenance: &ReferenceProvenance,
        projections: &[BorrowProjection],
        mode: AccessMode,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.collecting_effects {
            return Ok(());
        }
        let owned_loans = provenance.referenced_loans();
        for source in &provenance.sources {
            let Some(place) = source.place() else {
                if matches!(source, ReferenceSource::Static) {
                    continue;
                }
                return Err(at(
                    span,
                    "cannot access a reference whose origin cannot be established",
                ));
            };
            let mut place = place.clone();
            place.projections.extend_from_slice(projections);
            let candidates = self.reference_conflict_candidates(&place, &owned_loans, mode);
            if !candidates.is_empty() {
                let name = place.root_name().to_owned();
                self.nll
                    .record_conflict(span, ConflictKind::Access { mode, name }, candidates);
            }
        }
        Ok(())
    }

    /// Return the reference expression at the base of a place path and the
    /// projections applied to its pointee, e.g. `(*r).left[0]`.
    ///
    /// `check_selectors` is for expression typing. Provenance lookups run after
    /// (or while) the surrounding expression is checked, so they must not
    /// re-check index expressions just to recover the same projections.
    pub(super) fn reborrow_parts<'a>(
        &mut self,
        expr: &'a Expr,
        check_selectors: bool,
    ) -> Result<Option<(&'a Expr, Vec<BorrowProjection>)>, Diagnostic> {
        fn collect<'a>(
            checker: &mut Checker,
            expr: &'a Expr,
            projections: &mut Vec<BorrowProjection>,
            check_selectors: bool,
        ) -> Result<Option<&'a Expr>, Diagnostic> {
            match expr {
                Expr::Unary {
                    op: UnaryOp::Dereference,
                    value,
                    ..
                } => Ok(Some(value)),
                Expr::Field { value, name, .. } => {
                    let Some(reference) = collect(checker, value, projections, check_selectors)?
                    else {
                        return Ok(None);
                    };
                    projections.push(BorrowProjection::Field(name.clone()));
                    Ok(Some(reference))
                }
                Expr::Index { array, index, .. } => {
                    let Some(reference) = collect(checker, array, projections, check_selectors)?
                    else {
                        return Ok(None);
                    };
                    if check_selectors {
                        let index_type = checker.check_expr(index, false)?;
                        checker.expect_type(
                            index_type,
                            ValueType::I64,
                            span_of_expr(index),
                            "array index",
                        )?;
                    }
                    projections.push(BorrowProjection::Index(constant_i64(index)));
                    Ok(Some(reference))
                }
                _ => Ok(None),
            }
        }

        let mut projections = Vec::new();
        let reference = collect(self, expr, &mut projections, check_selectors)?;
        Ok(reference.map(|reference| (reference, projections)))
    }

    pub(super) fn reference_place_access(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<Option<ReferencePlaceAccess>, Diagnostic> {
        let Some((reference, projections)) = self.reborrow_parts(expr, true)? else {
            return Ok(None);
        };
        self.ensure_place_available(reference, span)?;
        let reference_type = self.check_expr_no_place_move(reference, false)?;
        let (target, provenance, kind) = match reference_type {
            ValueType::Reference(index) => {
                let target = self.reference_types[index];
                let provenance = self
                    .reference_origin(reference)?
                    .ok_or_else(|| at(span, "cannot establish the origin of this reference"))?;
                (target, provenance, BorrowKind::Shared)
            }
            ValueType::MutableReference(index) => {
                let target = self.mutable_reference_types[index];
                let provenance = self
                    .reference_origin(reference)?
                    .ok_or_else(|| at(span, "cannot establish the origin of this reference"))?;
                (target, provenance, BorrowKind::Mutable)
            }
            ValueType::RawPointer(index) => {
                let target = self.raw_pointer_types[index].0;
                let target_type = self.project_place_type(target, &projections, span)?;
                return Ok(Some(ReferencePlaceAccess::Raw { target_type }));
            }
            other => {
                return Err(at(
                    span,
                    format!("cannot dereference {}", self.type_name(other)),
                ));
            }
        };
        let target_type = self.project_place_type(target, &projections, span)?;
        Ok(Some(ReferencePlaceAccess::Safe {
            target_type,
            provenance,
            projections,
            kind,
        }))
    }

    pub(super) fn reference_access_type(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<
        Option<(
            ValueType,
            ReferenceProvenance,
            Vec<BorrowProjection>,
            BorrowKind,
        )>,
        Diagnostic,
    > {
        match self.reference_place_access(expr, span)? {
            Some(ReferencePlaceAccess::Safe {
                target_type,
                provenance,
                projections,
                kind,
            }) => Ok(Some((target_type, provenance, projections, kind))),
            Some(ReferencePlaceAccess::Raw { .. }) => Err(at(
                span,
                "safe references cannot be formed through raw pointers",
            )),
            None => Ok(None),
        }
    }

    pub(super) fn project_place_type(
        &mut self,
        mut ty: ValueType,
        projections: &[BorrowProjection],
        span: Span,
    ) -> Result<ValueType, Diagnostic> {
        for projection in projections {
            match projection {
                BorrowProjection::Field(name) => {
                    let ValueType::Struct(struct_id) = ty else {
                        return Err(at(span, "field access requires a struct value"));
                    };
                    self.reject_opaque_std_struct(&self.structs[struct_id], span)?;
                    let field = self.structs[struct_id]
                        .fields
                        .iter()
                        .find(|field| field.name == *name)
                        .ok_or_else(|| {
                            at(
                                span,
                                format!(
                                    "struct `{}` has no field `{name}`",
                                    self.structs[struct_id].name
                                ),
                            )
                        })?;
                    let field_type = field.ty.clone();
                    let field_span = field.span;
                    ty = self.resolve_type(&field_type, field_span)?;
                }
                BorrowProjection::Index(_) => {
                    ty = match ty {
                        ValueType::Array(index) => {
                            ValueType::from(self.array_shapes[index].element)
                        }
                        ValueType::Vector(index) => {
                            ValueType::from(self.vector_shapes[index].element)
                        }
                        _ => return Err(at(span, "indexing requires an array (or vector)")),
                    };
                }
                BorrowProjection::Payload(_, _) => {
                    return Err(at(span, "enum payloads cannot be projected as a place"));
                }
                BorrowProjection::Unknown => {
                    return Err(at(
                        span,
                        "cannot project through an unknown reference origin",
                    ));
                }
            }
        }
        Ok(ty)
    }

    fn provenance_may_overlap(left: &ReferenceProvenance, right: &ReferenceProvenance) -> bool {
        if left.is_unknown() || right.is_unknown() {
            return true;
        }
        for left_source in &left.sources {
            for right_source in &right.sources {
                match (left_source.place(), right_source.place()) {
                    (Some(left), Some(right)) => {
                        if left.overlaps(right) {
                            return true;
                        }
                    }
                    _ => return true,
                }
            }
        }
        false
    }

    fn reject_overlapping_reference_arguments_with(
        &mut self,
        args: &[Expr],
        types: &[ValueType],
        origins: &[Option<ReferenceProvenance>],
        conservative: bool,
    ) -> Result<(), Diagnostic> {
        debug_assert_eq!(args.len(), origins.len());
        let flags = types
            .iter()
            .map(|ty| self.type_reference_kinds(*ty))
            .collect::<Result<Vec<_>, _>>()?;
        for later in 0..args.len() {
            if types.get(later).is_none() {
                continue;
            }
            let later_mutable = flags[later].1;
            let later_reference = flags[later].0 || flags[later].1;
            if !later_reference {
                continue;
            }
            for earlier in 0..later {
                if types.get(earlier).is_none() {
                    continue;
                }
                let earlier_mutable = flags[earlier].1;
                let earlier_reference = flags[earlier].0 || flags[earlier].1;
                if !earlier_reference || (!earlier_mutable && !later_mutable) {
                    continue;
                }
                let overlaps = match (&origins[earlier], &origins[later]) {
                    (Some(earlier), Some(later))
                        if conservative || !(earlier.is_unknown() || later.is_unknown()) =>
                    {
                        Self::provenance_may_overlap(earlier, later)
                    }
                    (Some(_), Some(_)) => false,
                    _ => conservative,
                };
                if overlaps {
                    self.nll.record_unconditional_conflict(
                        span_of_expr(&args[later]),
                        ConflictKind::OverlappingArguments,
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn reject_overlapping_checked_components(
        &mut self,
        expressions: &[&Expr],
    ) -> Result<(), Diagnostic> {
        let mut components = Vec::new();
        for expression in expressions {
            let key = *expression as *const Expr;
            let Some(ty) = self.checked_expression_types.get(&key).copied() else {
                continue;
            };
            let origin = self.reference_origin(expression)?;
            components.push((*expression, ty, origin));
        }
        self.reject_overlapping_reference_components(&components)
    }

    /// Reject overlapping mutable capabilities assembled into one aggregate.
    /// Checking each fresh borrow on its own cannot see another borrow that is
    /// evaluated in the same constructor before the aggregate owns it.
    pub(super) fn reject_overlapping_reference_components(
        &mut self,
        components: &[(&Expr, ValueType, Option<ReferenceProvenance>)],
    ) -> Result<(), Diagnostic> {
        let flags = components
            .iter()
            .map(|(_, ty, _)| self.type_reference_kinds(*ty))
            .collect::<Result<Vec<_>, _>>()?;
        for later in 0..components.len() {
            let (later_expr, _, later_origin) = &components[later];
            let later_mutable = flags[later].1;
            let later_reference = flags[later].0 || flags[later].1;
            if !later_reference {
                continue;
            }
            for earlier in 0..later {
                let (_, _, earlier_origin) = &components[earlier];
                let earlier_mutable = flags[earlier].1;
                let earlier_reference = flags[earlier].0 || flags[earlier].1;
                if !earlier_reference || (!earlier_mutable && !later_mutable) {
                    continue;
                }
                let overlaps = match (earlier_origin, later_origin) {
                    (Some(earlier), Some(later)) => Self::provenance_may_overlap(earlier, later),
                    _ => true,
                };
                if overlaps {
                    self.nll.record_unconditional_conflict(
                        span_of_expr(later_expr),
                        ConflictKind::OverlappingAggregate,
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn reject_known_overlapping_reference_arguments(
        &mut self,
        args: &[Expr],
        params: &[ValueType],
    ) -> Result<(), Diagnostic> {
        let origins = args
            .iter()
            .map(|argument| self.reference_origin(argument))
            .collect::<Result<Vec<_>, _>>()?;
        self.reject_overlapping_reference_arguments_with(args, params, &origins, false)
    }

    pub(super) fn reject_overlapping_reference_arguments(
        &mut self,
        args: &[Expr],
        types: &[ValueType],
        origins: &[Option<ReferenceProvenance>],
    ) -> Result<(), Diagnostic> {
        self.reject_overlapping_reference_arguments_with(args, types, origins, true)
    }
}

fn constant_i64(expr: &Expr) -> Option<i64> {
    match expr {
        Expr::Integer(value, _) if *value <= i64::MAX as u64 => Some(*value as i64),
        Expr::Unary {
            op: UnaryOp::Negate,
            value,
            ..
        } => match value.as_ref() {
            Expr::Integer(value, _) if *value <= i64::MAX as u64 => Some(-(*value as i64)),
            Expr::Integer(value, _) if *value == (i64::MAX as u64) + 1 => Some(i64::MIN),
            _ => None,
        },
        _ => None,
    }
}
