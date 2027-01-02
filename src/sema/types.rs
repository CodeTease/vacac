use super::declarations::{declared_reference_lifetime, reference_kind};
use super::nll::ConflictKind;
use super::*;

/// Reference layers followed when widening an origin with the places its
/// references reach. The visited-place set already stops cycles; this bounds
/// how far a chain of distinct places is followed.
const MAX_REFERENCE_LAYERS: usize = 8;

/// Places resolved while widening a single origin. Beyond this the widened
/// origin is marked unknown, which is conservative, so a dense provenance
/// graph cannot stall compilation.
const MAX_WIDENED_PLACES: usize = 512;

/// Distinct sources merged while widening a single origin. The widened origin
/// is carried through later checks that scan sources linearly, so an unbounded
/// merge turns a dense provenance graph into minutes of compilation. Past this
/// bound the widened origin is marked unknown instead, which every later check
/// treats conservatively.
const MAX_WIDENED_SOURCES: usize = 1024;

/// Maximum provenance tree nodes expanded while computing component origins for
/// one parameter-derived aggregate or pointee. Once exhausted, remaining
/// subtrees switch to flat origins so nested arrays or wide aggregates cannot
/// trigger superlinear work.
const MAX_PARAMETER_COMPONENT_NODES: usize = 1024;

#[derive(Clone, Copy)]
pub(super) enum ReferencedPlaceKind {
    /// A field or index access whose result is the selected shared reference
    /// itself.
    SharedReference,
    /// A field or index access whose result is a mutable reference.
    MutableReference,
    /// A field or index access whose result is a non-reference value.
    ProjectedValue(ValueType),
    /// A dereference (`*ref`) yielding the pointee value.
    Dereference(ValueType),
}

impl ReferencedPlaceKind {
    pub(super) fn from_projection(ty: ValueType) -> Self {
        match ty {
            ValueType::Reference(_) => Self::SharedReference,
            ValueType::MutableReference(_) => Self::MutableReference,
            other => Self::ProjectedValue(other),
        }
    }

    fn target_type(self) -> Option<ValueType> {
        match self {
            Self::SharedReference | Self::MutableReference => None,
            Self::ProjectedValue(ty) | Self::Dereference(ty) => Some(ty),
        }
    }
}

impl Checker {
    pub(super) fn record_reference_join(
        &mut self,
        span: Span,
        ty: ValueType,
        origins: Vec<ReferenceProvenance>,
        construct: &str,
    ) -> Result<(), Diagnostic> {
        let mut origins = origins.into_iter();
        let Some(mut origin) = origins.next() else {
            return Ok(());
        };
        for other in origins {
            origin.extend(other);
        }
        let has_references = self.type_has_references(ty)?;
        let tracks_hidden_origin =
            self.type_contains_function(ty)? || self.type_contains_future(ty)?;
        if !has_references
            && (!tracks_hidden_origin
                || (origin.sources.is_empty() && origin.capture_effect.is_none()))
        {
            return Ok(());
        }
        if !self.collecting_effects
            && origin.sources.iter().any(|source| {
                !matches!(
                    source,
                    ReferenceSource::Parameter { .. }
                        | ReferenceSource::Borrowed { derived: true, .. }
                        | ReferenceSource::Static
                )
            })
        {
            return Err(at(
                span,
                format!("references cannot escape through {construct} expressions"),
            ));
        }
        self.expression_reference_origins
            .insert((span.file, span.line, span.column), origin);
        Ok(())
    }

    pub(super) fn reference_origin(
        &mut self,
        expr: &Expr,
    ) -> Result<Option<ReferenceProvenance>, Diagnostic> {
        match expr {
            Expr::Variable(name, span, _) => {
                if let Some((scope, _)) = self.lookup_local_with_scope(name) {
                    return Ok(self.reference_origins.get(&(scope, name.clone())).cloned());
                }
                if let Some(global) = self.find_global_name(name) {
                    let ty = self.check_global(&global, *span)?;
                    if self.type_has_references(ty)? {
                        return Ok(Some(ReferenceProvenance::statically_borrowed()));
                    }
                }
                if let Some(function_name) = self.find_function_name(name)
                    && let Some(signature) = self.signatures.get(&function_name).cloned()
                    && (self.type_contains_function(signature.return_type)?
                        || self.type_contains_future(signature.return_type)?)
                {
                    let effect = self.function_reference_effect(&function_name, &signature);
                    return Ok(Some(
                        ReferenceProvenance::default().with_capture_effect(effect),
                    ));
                }
                Ok(None)
            }
            Expr::Unary {
                op: UnaryOp::Borrow | UnaryOp::BorrowMut,
                value,
                ..
            } => {
                if let Some(name) = Self::direct_local_place_root(value)
                    && self.lookup_local(name).is_none()
                    && self.find_global_name(name).is_some()
                {
                    return Ok(Some(ReferenceProvenance::statically_borrowed()));
                }
                if let Some((reference, projections)) = self.reborrow_parts(value, false)? {
                    let Some(mut origin) = self.reference_origin(reference)? else {
                        return Ok(None);
                    };
                    origin.map_places(|place| place.projections.extend(projections.clone()));
                    origin.clear_owned_capability();
                    return Ok(Some(origin.into_derived()));
                }
                Ok(self
                    .borrow_place(value, span_of_expr(value))
                    .ok()
                    .map(ReferenceProvenance::borrowed)
                    .or_else(|| Some(ReferenceProvenance::unknown())))
            }
            Expr::Field { span, .. } => Ok(self
                .expression_reference_origins
                .get(&(span.file, span.line, span.column))
                .cloned()),
            Expr::Array(elements, _) | Expr::Tuple(elements, _) => {
                let mut components = HashMap::default();
                for (index, element) in elements.iter().enumerate() {
                    components.insert(
                        OriginComponent::Element(index),
                        self.component_origin(element)?,
                    );
                }
                Ok(Some(ReferenceProvenance::product(components)))
            }
            Expr::Struct { fields, .. } => {
                let mut components = HashMap::default();
                for (name, value, _) in fields {
                    components.insert(
                        OriginComponent::Field(name.clone()),
                        self.component_origin(value)?,
                    );
                }
                Ok(Some(ReferenceProvenance::product(components)))
            }
            Expr::Variant {
                variant_name,
                payload,
                ..
            } => {
                let mut components = HashMap::default();
                for (index, value) in payload.iter().flatten().enumerate() {
                    components.insert(
                        OriginComponent::Payload(variant_name.clone(), index),
                        self.component_origin(value)?,
                    );
                }
                Ok(Some(ReferenceProvenance::product(components)))
            }
            Expr::Index { array, index, span } => {
                if let Some(origin) =
                    self.expression_reference_origins
                        .get(&(span.file, span.line, span.column))
                {
                    return Ok(Some(origin.clone()));
                }
                Ok(self.reference_origin(array)?.map(|origin| {
                    if let Expr::Integer(index, _) = index.as_ref()
                        && let Ok(index) = usize::try_from(*index)
                    {
                        origin.project(&OriginComponent::Element(index))
                    } else {
                        ReferenceProvenance {
                            sources: origin.sources,
                            ..ReferenceProvenance::default()
                        }
                    }
                }))
            }
            Expr::Call {
                name, args, span, ..
            } => {
                if self.lookup_local(name).is_some() {
                    return Ok(self
                        .expression_reference_origins
                        .get(&(span.file, span.line, span.column))
                        .cloned());
                }
                if name == "vec_new" && args.is_empty() {
                    return Ok(Some(ReferenceProvenance {
                        vector_site: Some((span.file, span.line, span.column)),
                        ..ReferenceProvenance::default()
                    }));
                }
                if name == "weak_new" && args.len() == 1 {
                    return self.reference_origin(&args[0]);
                }
                if name == "weak_get" && args.len() == 2 {
                    let mut origin = self.component_origin(&args[0])?;
                    origin.extend(self.component_origin(&args[1])?);
                    return Ok(Some(origin));
                }
                if name == "__std_task_block_on" && args.len() == 1 {
                    return self.reference_origin(&args[0]);
                }
                let Some(name) = self.find_function_name(name) else {
                    return Ok(None);
                };
                let Some(signature) = self.signatures.get(&name).cloned() else {
                    return Ok(None);
                };
                if signature.return_lifetime.is_none() {
                    if self.type_contains_future(signature.return_type)? {
                        return Ok(self
                            .expression_reference_origins
                            .get(&(span.file, span.line, span.column))
                            .cloned());
                    }
                    if !self.type_has_references(signature.return_type)? {
                        if self.type_contains_function(signature.return_type)? {
                            let effect = self
                                .function_capture_effects
                                .get(&name)
                                .cloned()
                                .unwrap_or(CaptureEffect::all());
                            return self.capture_call_origin(&effect, None, args);
                        }
                        return Ok(None);
                    }
                    let return_affine = self.type_needs_move_tracking(signature.return_type)?;
                    let mut transferred = return_affine;
                    let mut origin: Option<ReferenceProvenance> = None;
                    for (index, argument) in args.iter().enumerate() {
                        let mut argument_origin = self.component_origin(argument)?;
                        if !argument_origin.sources.is_empty() {
                            let parameter_moves = signature
                                .params
                                .get(index)
                                .copied()
                                .map(|parameter| self.type_needs_move_tracking(parameter))
                                .transpose()?
                                .unwrap_or(false);
                            if !parameter_moves || !argument_origin.owned_capability {
                                transferred = false;
                            }
                        }
                        self.widen_argument_origin(&mut argument_origin);
                        if let Some(origin) = &mut origin {
                            origin.extend(argument_origin);
                        } else {
                            origin = Some(argument_origin);
                        }
                    }
                    return Ok(origin
                        .filter(|origin| !origin.sources.is_empty())
                        .map(|origin| {
                            ReferenceProvenance {
                                sources: origin.sources,
                                owned_capability: transferred,
                                ..ReferenceProvenance::default()
                            }
                            .into_derived()
                        }));
                }
                let return_parameter_indices = signature.return_parameter_indices.clone();
                let mut origin: Option<ReferenceProvenance> = None;
                for argument_index in &return_parameter_indices {
                    let mut argument_origin = match args.get(*argument_index) {
                        Some(argument) => self
                            .reference_origin(argument)?
                            .unwrap_or_else(ReferenceProvenance::unknown),
                        None => ReferenceProvenance::unknown(),
                    };
                    self.widen_argument_origin(&mut argument_origin);
                    if let Some(origin) = &mut origin {
                        origin.extend(argument_origin);
                    } else {
                        origin = Some(argument_origin);
                    }
                }
                Ok(origin
                    .map(|mut origin| {
                        // A callee can return a subplace of an argument, but the
                        // caller cannot recover that projection. Keep the
                        // argument coverage opaque so later reborrows of the
                        // returned reference cannot narrow it.
                        origin
                            .map_places(|place| place.projections.push(BorrowProjection::Unknown));
                        origin.clear_owned_capability();
                        origin.into_derived()
                    })
                    .or_else(|| Some(ReferenceProvenance::unknown())))
            }
            Expr::If { span, .. }
            | Expr::Match { span, .. }
            | Expr::Await { span, .. }
            | Expr::Try { span, .. }
            | Expr::Lambda { span, .. }
            | Expr::CallValue { span, .. }
            | Expr::Loop { span, .. } => Ok(self
                .expression_reference_origins
                .get(&(span.file, span.line, span.column))
                .cloned()),
            Expr::Unary {
                op: UnaryOp::Dereference,
                value,
                span,
            } => {
                // Expression checking already resolved what the pointee carries;
                // reuse it so provenance lookups and the recorded origin cannot
                // disagree.
                if let Some(origin) = self
                    .expression_reference_origins
                    .get(&(span.file, span.line, span.column))
                    .cloned()
                {
                    return Ok(Some(origin));
                }
                let Some(mut origin) = self.reference_origin(value)? else {
                    return Ok(None);
                };
                // The forwarded provenance described the reference, not what it
                // points at. A reference never carries a function value itself,
                // so recompute the flag from the dereferenced target type:
                // carrying a function-free reference flag through the
                // dereference would drop the widening an unknown function value
                // needs.
                let pointee = self.dereference_target_type(value).or_else(|| {
                    self.checked_expression_types
                        .get(&(expr as *const Expr))
                        .copied()
                });
                let may_yield_function = match pointee {
                    Some(ty) => self.type_may_yield_function(ty)?,
                    None => true,
                };
                origin.may_hold_function |= may_yield_function;
                Ok(Some(origin))
            }
            _ => Ok(None),
        }
    }

    /// Stored origin of a local place, projected along the place's own path.
    ///
    /// Returns `None` for a parameter place, so callers can keep the forwarded
    /// provenance of the source they could not resolve.
    ///
    /// The component map is walked by reference and only the origin it lands on
    /// is cloned. Cloning a whole stored origin for every place that reaches it
    /// is what makes widening expensive on dense provenance graphs.
    fn local_place_stored_origin(&self, place: &BorrowPlace) -> Option<ReferenceProvenance> {
        let BorrowRoot::Local { scope_index, name } = &place.root else {
            return None;
        };
        let mut current = self.reference_origins.get(&(*scope_index, name.clone()))?;
        let mut projected = false;
        let mut opaque = false;
        for projection in &place.projections {
            let component = match projection {
                BorrowProjection::Field(name) => Some(OriginComponent::Field(name.clone())),
                BorrowProjection::Index(Some(index)) => {
                    usize::try_from(*index).ok().map(OriginComponent::Element)
                }
                BorrowProjection::Payload(variant, index) => {
                    Some(OriginComponent::Payload(variant.clone(), *index))
                }
                _ => None,
            };
            let Some(component) = component else {
                opaque = true;
                break;
            };
            projected = true;
            let Some(components) = &current.components else {
                // A flat origin keeps its sources through every projection.
                let mut origin = current.clone();
                origin.components = None;
                origin.vector_site = None;
                return Some(origin);
            };
            match components.get(&component) {
                Some(child) => current = child,
                // A component the map does not describe projects to an empty
                // origin, exactly like `ReferenceProvenance::project`.
                None => return Some(ReferenceProvenance::default()),
            }
        }
        let mut origin = current.clone();
        if opaque {
            origin.components = None;
            origin.vector_site = None;
        } else if projected {
            // `project` clears the vector site on every projection step.
            origin.vector_site = None;
        }
        Some(origin)
    }

    /// Forwarded provenance of a source whose place this function cannot
    /// resolve. Keeping it means a joined reference does not silently lose its
    /// parameter or opaque side when the other side resolves.
    ///
    /// `projected_lifetime` is the declared lifetime of a reference the
    /// projections select out of the source's own place. It replaces the
    /// lifetime of a parameter source, because a reference read out of a
    /// parameter's pointee carries the lifetime its own type names, not the
    /// enclosing borrow's.
    fn forwarded_source_origin(
        source: &ReferenceSource,
        projections: &[BorrowProjection],
        projected_lifetime: Option<String>,
    ) -> ReferenceProvenance {
        let mut source = source.clone();
        if let Some(place) = source.place_mut() {
            place.projections.extend_from_slice(projections);
        }
        if let (ReferenceSource::Parameter { lifetime, .. }, Some(projected_lifetime)) =
            (&mut source, projected_lifetime)
        {
            *lifetime = Some(projected_lifetime);
        }
        ReferenceProvenance {
            sources: vec![source],
            ..ReferenceProvenance::default()
        }
    }

    /// Lifetime `name` stands for in the scope `bound` describes, or `None`
    /// when that scope does not declare it.
    ///
    /// `bound` pairs every lifetime name in scope with the name it stands for
    /// at the aggregate use site. A name the scope does not declare is not
    /// established, so a declaration's own parameter name never leaks into a
    /// callable scope.
    fn scoped_lifetime(bound: &[(String, String)], name: &str) -> Option<String> {
        if matches!(name, "static" | "_") {
            return Some(name.to_owned());
        }
        bound
            .iter()
            .find(|(declared, _)| declared == name)
            .map(|(_, argument)| argument.clone())
    }

    /// Walk `projections` out of `ty` (whose lifetime names resolve through
    /// `bound`), returning the target AST type, the lifetime mapping at that
    /// site, and whether any reference indirection was crossed along the path.
    fn projected_type_and_bound<'a, 'p>(
        &'a self,
        ty: &'a Type,
        mut bound: Vec<(String, String)>,
        projections: impl Iterator<Item = &'p BorrowProjection>,
    ) -> Option<(&'a Type, Vec<(String, String)>, bool)> {
        let mut current = ty;
        let mut behind_reference = false;
        for projection in projections {
            if let Type::Reference(element, _) | Type::MutableReference(element, _) = current {
                current = element;
                behind_reference = true;
            }
            match projection {
                BorrowProjection::Field(name) => {
                    let (aggregate, arguments) = match current {
                        Type::Named(aggregate) => (aggregate, &[][..]),
                        Type::Applied(aggregate, arguments) => (aggregate, arguments.as_slice()),
                        _ => return None,
                    };
                    let declaration = &self.structs[*self.struct_ids.get(aggregate)?];
                    let field = declaration
                        .fields
                        .iter()
                        .find(|field| field.name == *name)?;
                    // The field's type names this declaration's parameters, so
                    // they are re-bound to the names its use site applied. A use
                    // site that does not apply every parameter leaves those
                    // names open, and a name that scope does not declare is not
                    // established either.
                    let use_site = arguments
                        .iter()
                        .filter_map(|argument| match argument {
                            Type::Lifetime(argument) => {
                                Some(Self::scoped_lifetime(&bound, argument))
                            }
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if use_site.len() != declaration.lifetime_params.len() {
                        return None;
                    }
                    if !(declaration.lifetime_params.is_empty() && aggregate.contains("::<")) {
                        bound = declaration
                            .lifetime_params
                            .iter()
                            .cloned()
                            .zip(use_site)
                            .collect();
                    }
                    current = &field.ty;
                }
                BorrowProjection::Index(index) => match current {
                    Type::Array(element, _) | Type::Vector(element) => current = element,
                    Type::Tuple(elements) => {
                        let element_index =
                            (*index).and_then(|value| usize::try_from(value).ok())?;
                        current = elements.get(element_index)?;
                    }
                    _ => return None,
                },
                BorrowProjection::Payload(variant_name, payload_index) => {
                    let (aggregate, arguments) = match current {
                        Type::Named(aggregate) => (aggregate, &[][..]),
                        Type::Applied(aggregate, arguments) => (aggregate, arguments.as_slice()),
                        _ => return None,
                    };
                    let declaration = &self.enums[*self.enum_ids.get(aggregate)?];
                    let variant = declaration
                        .variants
                        .iter()
                        .find(|variant| variant.name == *variant_name)?;
                    let payload = variant.payload.get(*payload_index)?;
                    let use_site = arguments
                        .iter()
                        .filter_map(|argument| match argument {
                            Type::Lifetime(argument) => {
                                Some(Self::scoped_lifetime(&bound, argument))
                            }
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if use_site.len() != declaration.lifetime_params.len() {
                        return None;
                    }
                    if !(declaration.lifetime_params.is_empty() && aggregate.contains("::<")) {
                        bound = declaration
                            .lifetime_params
                            .iter()
                            .cloned()
                            .zip(use_site)
                            .collect();
                    }
                    current = payload;
                }
                BorrowProjection::Unknown => return None,
            }
        }
        Some((current, bound, behind_reference))
    }

    /// Declared lifetime of the reference a source's place, extended by
    /// `projections`, selects out of the callable being checked.
    ///
    /// Reading through a reference copies the selected field's own reference, so
    /// `(*h).r` with `h: &'a Holder<'b>` and `r: &'b i64` yields `&'b i64`
    /// rather than a reference tied to the enclosing borrow's `'a`. The
    /// callable's own lifetime parameters stand for themselves, which is what
    /// keeps a name only a declaration introduces unestablished.
    ///
    /// Only a shared reference carries its own lifetime out of a place. A
    /// mutable reference read out of borrowed content cannot be copied, only
    /// reborrowed for at most the enclosing borrow, so it keeps the enclosing
    /// source's lifetime.
    fn projected_parameter_lifetime(
        &self,
        place: &BorrowPlace,
        projections: &[BorrowProjection],
    ) -> Option<String> {
        let BorrowRoot::Parameter { callable, index } = &place.root else {
            return None;
        };
        if *callable != self.current_callable_id {
            return None;
        }
        let parameter_ty = self.parameter_types.get(*index)?;
        let bound = self
            .callable_lifetimes
            .iter()
            .map(|name| (name.clone(), name.clone()))
            .collect();
        let (current, bound, _) = self.projected_type_and_bound(
            parameter_ty,
            bound,
            place.projections.iter().chain(projections.iter()),
        )?;
        let Type::Reference(_, Some(declared)) = current else {
            return None;
        };
        let lifetime = Self::scoped_lifetime(&bound, declared)?;
        // `'static` and elided references do not name a lifetime a declared
        // return contract can be matched against, so the enclosing source is
        // kept for them.
        match lifetime.as_str() {
            "static" | "_" => None,
            _ => Some(lifetime),
        }
    }

    /// Component provenance for an aggregate or pointee value described by AST
    /// type `ty`, with lifetime names mapped via `bound`, rooted at `place`.
    pub(super) fn parameter_type_component_origin(
        &mut self,
        ty: &Type,
        bound: &[(String, String)],
        place: &BorrowPlace,
        index: usize,
        loans: &[usize],
        enclosing_lifetime: Option<&str>,
        behind_reference: bool,
        span: Span,
    ) -> Option<ReferenceProvenance> {
        let mut budget = MAX_PARAMETER_COMPONENT_NODES;
        self.parameter_type_component_origin_with_budget(
            ty,
            bound,
            place,
            index,
            loans,
            enclosing_lifetime,
            behind_reference,
            span,
            &mut budget,
        )
    }

    fn parameter_type_component_origin_with_budget(
        &mut self,
        ty: &Type,
        bound: &[(String, String)],
        place: &BorrowPlace,
        index: usize,
        loans: &[usize],
        enclosing_lifetime: Option<&str>,
        behind_reference: bool,
        span: Span,
        budget: &mut usize,
    ) -> Option<ReferenceProvenance> {
        let resolved = self.resolve_type(ty, span).ok()?;
        let has_references = self.type_has_references(resolved).ok()?;
        let may_yield_function = self.type_may_yield_function(resolved).ok()?;
        let contains_future = self.type_contains_future(resolved).ok()?;
        if !has_references && !may_yield_function && !contains_future {
            return Some(ReferenceProvenance::function_free());
        }
        if *budget == 0 {
            return self.flat_parameter_type_origin(
                ty,
                bound,
                place,
                index,
                loans,
                enclosing_lifetime,
                behind_reference,
                span,
            );
        }
        *budget -= 1;
        match ty {
            Type::Reference(_, declared) => {
                let lifetime = declared
                    .as_deref()
                    .and_then(|name| Self::scoped_lifetime(bound, name))
                    .filter(|name| !matches!(name.as_str(), "static" | "_"))
                    .or_else(|| enclosing_lifetime.map(str::to_owned));
                let mut origin = ReferenceProvenance {
                    sources: vec![ReferenceSource::Parameter {
                        index,
                        lifetime,
                        place: place.clone(),
                        loans: loans.to_vec(),
                    }],
                    ..ReferenceProvenance::default()
                };
                if !may_yield_function {
                    origin.mark_function_free();
                }
                Some(origin)
            }
            Type::MutableReference(_, declared) => {
                let lifetime = if behind_reference {
                    enclosing_lifetime.map(str::to_owned)
                } else {
                    declared
                        .as_deref()
                        .and_then(|name| Self::scoped_lifetime(bound, name))
                        .filter(|name| !matches!(name.as_str(), "static" | "_"))
                        .or_else(|| enclosing_lifetime.map(str::to_owned))
                };
                let mut origin = ReferenceProvenance {
                    sources: vec![ReferenceSource::Parameter {
                        index,
                        lifetime,
                        place: place.clone(),
                        loans: loans.to_vec(),
                    }],
                    ..ReferenceProvenance::default()
                };
                if !may_yield_function {
                    origin.mark_function_free();
                }
                Some(origin)
            }
            Type::Tuple(elements) => {
                if elements.len() > *budget {
                    *budget = 0;
                    return self.flat_parameter_type_origin(
                        ty,
                        bound,
                        place,
                        index,
                        loans,
                        enclosing_lifetime,
                        behind_reference,
                        span,
                    );
                }
                let mut components = HashMap::default();
                for (element_index, element) in elements.iter().enumerate() {
                    let mut element_place = place.clone();
                    element_place
                        .projections
                        .push(BorrowProjection::Index(Some(element_index as i64)));
                    let child = self.parameter_type_component_origin_with_budget(
                        element,
                        bound,
                        &element_place,
                        index,
                        loans,
                        enclosing_lifetime,
                        behind_reference,
                        span,
                        budget,
                    )?;
                    components.insert(OriginComponent::Element(element_index), child);
                }
                Some(ReferenceProvenance::product(components))
            }
            Type::Array(element, length) => {
                if (*length as usize) > *budget {
                    *budget = 0;
                    return self.flat_parameter_type_origin(
                        ty,
                        bound,
                        place,
                        index,
                        loans,
                        enclosing_lifetime,
                        behind_reference,
                        span,
                    );
                }
                let mut components = HashMap::default();
                for element_index in 0..(*length as usize) {
                    let mut element_place = place.clone();
                    element_place
                        .projections
                        .push(BorrowProjection::Index(Some(element_index as i64)));
                    let child = self.parameter_type_component_origin_with_budget(
                        element,
                        bound,
                        &element_place,
                        index,
                        loans,
                        enclosing_lifetime,
                        behind_reference,
                        span,
                        budget,
                    )?;
                    components.insert(OriginComponent::Element(element_index), child);
                }
                Some(ReferenceProvenance::product(components))
            }
            Type::Named(aggregate) | Type::Applied(aggregate, _) => {
                let arguments = match ty {
                    Type::Applied(_, arguments) => arguments.as_slice(),
                    _ => &[],
                };
                if let Some(&struct_id) = self.struct_ids.get(aggregate) {
                    let declaration = self.structs[struct_id].clone();
                    let use_site = arguments
                        .iter()
                        .filter_map(|argument| match argument {
                            Type::Lifetime(argument) => {
                                Some(Self::scoped_lifetime(bound, argument))
                            }
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if use_site.len() != declaration.lifetime_params.len() {
                        return None;
                    }
                    let child_bound =
                        if declaration.lifetime_params.is_empty() && aggregate.contains("::<") {
                            bound.to_vec()
                        } else {
                            declaration
                                .lifetime_params
                                .iter()
                                .cloned()
                                .zip(use_site)
                                .collect()
                        };
                    if declaration.fields.len() > *budget {
                        *budget = 0;
                        return self.flat_parameter_type_origin(
                            ty,
                            bound,
                            place,
                            index,
                            loans,
                            enclosing_lifetime,
                            behind_reference,
                            span,
                        );
                    }
                    let mut components = HashMap::default();
                    for field in &declaration.fields {
                        let mut field_place = place.clone();
                        field_place
                            .projections
                            .push(BorrowProjection::Field(field.name.clone()));
                        let child = self.parameter_type_component_origin_with_budget(
                            &field.ty,
                            &child_bound,
                            &field_place,
                            index,
                            loans,
                            enclosing_lifetime,
                            behind_reference,
                            field.span,
                            budget,
                        )?;
                        components.insert(OriginComponent::Field(field.name.clone()), child);
                    }
                    Some(ReferenceProvenance::product(components))
                } else if let Some(&enum_id) = self.enum_ids.get(aggregate) {
                    let declaration = self.enums[enum_id].clone();
                    let use_site = arguments
                        .iter()
                        .filter_map(|argument| match argument {
                            Type::Lifetime(argument) => {
                                Some(Self::scoped_lifetime(bound, argument))
                            }
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if use_site.len() != declaration.lifetime_params.len() {
                        return None;
                    }
                    let child_bound =
                        if declaration.lifetime_params.is_empty() && aggregate.contains("::<") {
                            bound.to_vec()
                        } else {
                            declaration
                                .lifetime_params
                                .iter()
                                .cloned()
                                .zip(use_site)
                                .collect()
                        };
                    let total_payloads: usize = declaration
                        .variants
                        .iter()
                        .map(|variant| variant.payload.len())
                        .sum();
                    if total_payloads > *budget {
                        *budget = 0;
                        return self.flat_parameter_type_origin(
                            ty,
                            bound,
                            place,
                            index,
                            loans,
                            enclosing_lifetime,
                            behind_reference,
                            span,
                        );
                    }
                    let mut components = HashMap::default();
                    for variant in &declaration.variants {
                        for (payload_index, payload) in variant.payload.iter().enumerate() {
                            let mut payload_place = place.clone();
                            payload_place.projections.push(BorrowProjection::Payload(
                                variant.name.clone(),
                                payload_index,
                            ));
                            let child = self.parameter_type_component_origin_with_budget(
                                payload,
                                &child_bound,
                                &payload_place,
                                index,
                                loans,
                                enclosing_lifetime,
                                behind_reference,
                                variant.span,
                                budget,
                            )?;
                            components.insert(
                                OriginComponent::Payload(variant.name.clone(), payload_index),
                                child,
                            );
                        }
                    }
                    Some(ReferenceProvenance::product(components))
                } else {
                    None
                }
            }
            Type::Function(_, _) | Type::Weak(_) | Type::Future(_) | Type::Vector(_) => {
                let mut origin = ReferenceProvenance {
                    sources: vec![ReferenceSource::Parameter {
                        index,
                        lifetime: enclosing_lifetime.map(str::to_owned),
                        place: place.clone(),
                        loans: loans.to_vec(),
                    }],
                    ..ReferenceProvenance::default()
                };
                if !may_yield_function {
                    origin.mark_function_free();
                }
                Some(origin)
            }
            _ => None,
        }
    }

    fn flat_parameter_type_origin(
        &mut self,
        ty: &Type,
        bound: &[(String, String)],
        place: &BorrowPlace,
        index: usize,
        loans: &[usize],
        enclosing_lifetime: Option<&str>,
        behind_reference: bool,
        span: Span,
    ) -> Option<ReferenceProvenance> {
        let resolved = self.resolve_type(ty, span).ok()?;
        let has_references = self.type_has_references(resolved).ok()?;
        let may_yield_function = self.type_may_yield_function(resolved).ok()?;
        let contains_future = self.type_contains_future(resolved).ok()?;
        if !has_references && !may_yield_function && !contains_future {
            return Some(ReferenceProvenance::function_free());
        }
        let mut sources = Vec::new();
        let mut collected_function = false;
        let mut visited = crate::collections::HashSet::default();
        self.collect_flat_parameter_sources(
            ty,
            bound,
            place,
            index,
            loans,
            enclosing_lifetime,
            behind_reference,
            span,
            &mut visited,
            &mut sources,
            &mut collected_function,
        )?;
        let mut origin = ReferenceProvenance {
            sources,
            ..ReferenceProvenance::default()
        };
        if !collected_function {
            origin.mark_function_free();
        }
        Some(origin)
    }

    fn collect_flat_parameter_sources(
        &mut self,
        ty: &Type,
        bound: &[(String, String)],
        place: &BorrowPlace,
        index: usize,
        loans: &[usize],
        enclosing_lifetime: Option<&str>,
        behind_reference: bool,
        span: Span,
        visited: &mut crate::collections::HashSet<(ValueType, Vec<(String, String)>)>,
        sources: &mut Vec<ReferenceSource>,
        may_hold_function: &mut bool,
    ) -> Option<()> {
        let resolved = self.resolve_type(ty, span).ok()?;
        let has_references = self.type_has_references(resolved).ok()?;
        let may_yield_function = self.type_may_yield_function(resolved).ok()?;
        let contains_future = self.type_contains_future(resolved).ok()?;
        if !has_references && !may_yield_function && !contains_future {
            return Some(());
        }
        let mut push_source = |lifetime: Option<String>| {
            let source = ReferenceSource::Parameter {
                index,
                lifetime,
                place: place.clone(),
                loans: loans.to_vec(),
            };
            if !sources.contains(&source) {
                sources.push(source);
            }
        };
        match ty {
            Type::Reference(_, declared) => {
                let lifetime = declared
                    .as_deref()
                    .and_then(|name| Self::scoped_lifetime(bound, name))
                    .filter(|name| !matches!(name.as_str(), "static" | "_"))
                    .or_else(|| enclosing_lifetime.map(str::to_owned));
                push_source(lifetime);
                *may_hold_function |= may_yield_function;
                Some(())
            }
            Type::MutableReference(_, declared) => {
                let lifetime = if behind_reference {
                    enclosing_lifetime.map(str::to_owned)
                } else {
                    declared
                        .as_deref()
                        .and_then(|name| Self::scoped_lifetime(bound, name))
                        .filter(|name| !matches!(name.as_str(), "static" | "_"))
                        .or_else(|| enclosing_lifetime.map(str::to_owned))
                };
                push_source(lifetime);
                *may_hold_function |= may_yield_function;
                Some(())
            }
            Type::Function(_, _) | Type::Weak(_) | Type::Future(_) | Type::Vector(_) => {
                push_source(enclosing_lifetime.map(str::to_owned));
                *may_hold_function |= may_yield_function;
                Some(())
            }
            Type::Tuple(elements) => {
                let mut visited_bound = bound.to_vec();
                visited_bound.sort();
                if !visited.insert((resolved, visited_bound)) {
                    return Some(());
                }
                for element in elements {
                    self.collect_flat_parameter_sources(
                        element,
                        bound,
                        place,
                        index,
                        loans,
                        enclosing_lifetime,
                        behind_reference,
                        span,
                        visited,
                        sources,
                        may_hold_function,
                    )?;
                }
                Some(())
            }
            Type::Array(element, length) => {
                if *length == 0 {
                    return Some(());
                }
                let mut visited_bound = bound.to_vec();
                visited_bound.sort();
                if !visited.insert((resolved, visited_bound)) {
                    return Some(());
                }
                self.collect_flat_parameter_sources(
                    element,
                    bound,
                    place,
                    index,
                    loans,
                    enclosing_lifetime,
                    behind_reference,
                    span,
                    visited,
                    sources,
                    may_hold_function,
                )
            }
            Type::Named(aggregate) | Type::Applied(aggregate, _) => {
                let arguments = match ty {
                    Type::Applied(_, arguments) => arguments.as_slice(),
                    _ => &[],
                };
                if let Some(&struct_id) = self.struct_ids.get(aggregate) {
                    let declaration = self.structs[struct_id].clone();
                    let use_site = arguments
                        .iter()
                        .filter_map(|argument| match argument {
                            Type::Lifetime(argument) => {
                                Some(Self::scoped_lifetime(bound, argument))
                            }
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if use_site.len() != declaration.lifetime_params.len() {
                        return None;
                    }
                    let child_bound =
                        if declaration.lifetime_params.is_empty() && aggregate.contains("::<") {
                            bound.to_vec()
                        } else {
                            declaration
                                .lifetime_params
                                .iter()
                                .cloned()
                                .zip(use_site)
                                .collect()
                        };
                    let mut visited_bound = child_bound.clone();
                    visited_bound.sort();
                    if !visited.insert((resolved, visited_bound)) {
                        return Some(());
                    }
                    for field in &declaration.fields {
                        self.collect_flat_parameter_sources(
                            &field.ty,
                            &child_bound,
                            place,
                            index,
                            loans,
                            enclosing_lifetime,
                            behind_reference,
                            field.span,
                            visited,
                            sources,
                            may_hold_function,
                        )?;
                    }
                    Some(())
                } else if let Some(&enum_id) = self.enum_ids.get(aggregate) {
                    let declaration = self.enums[enum_id].clone();
                    let use_site = arguments
                        .iter()
                        .filter_map(|argument| match argument {
                            Type::Lifetime(argument) => {
                                Some(Self::scoped_lifetime(bound, argument))
                            }
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if use_site.len() != declaration.lifetime_params.len() {
                        return None;
                    }
                    let child_bound =
                        if declaration.lifetime_params.is_empty() && aggregate.contains("::<") {
                            bound.to_vec()
                        } else {
                            declaration
                                .lifetime_params
                                .iter()
                                .cloned()
                                .zip(use_site)
                                .collect()
                        };
                    let mut visited_bound = child_bound.clone();
                    visited_bound.sort();
                    if !visited.insert((resolved, visited_bound)) {
                        return Some(());
                    }
                    for variant in &declaration.variants {
                        for payload in &variant.payload {
                            self.collect_flat_parameter_sources(
                                payload,
                                &child_bound,
                                place,
                                index,
                                loans,
                                enclosing_lifetime,
                                behind_reference,
                                variant.span,
                                visited,
                                sources,
                                may_hold_function,
                            )?;
                        }
                    }
                    Some(())
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Recompute component provenance for a parameter-derived aggregate or
    /// dereferenced pointee so fields inside it keep their own declared
    /// lifetimes instead of inheriting the enclosing reference's lifetime.
    fn projected_parameter_origin(
        &mut self,
        source: &ReferenceSource,
        projections: &[BorrowProjection],
        dereference: bool,
        span: Span,
    ) -> Option<ReferenceProvenance> {
        let ReferenceSource::Parameter {
            index: source_index,
            lifetime: enclosing_lifetime,
            place,
            loans,
        } = source
        else {
            return None;
        };
        let BorrowRoot::Parameter { callable, index } = &place.root else {
            return None;
        };
        if *callable != self.current_callable_id {
            return None;
        }
        let parameter_ty = self.parameter_types.get(*index)?;
        let bound = self
            .callable_lifetimes
            .iter()
            .map(|name| (name.clone(), name.clone()))
            .collect();
        let (mut current, bound, mut behind_reference) = self.projected_type_and_bound(
            parameter_ty,
            bound,
            place.projections.iter().chain(projections.iter()),
        )?;
        if dereference
            && let Type::Reference(element, _) | Type::MutableReference(element, _) = current
        {
            current = element;
            behind_reference = true;
        }
        let current = current.clone();
        let mut full_place = place.clone();
        full_place.projections.extend_from_slice(projections);
        self.parameter_type_component_origin(
            &current,
            &bound,
            &full_place,
            *source_index,
            loans,
            enclosing_lifetime.as_deref(),
            behind_reference,
            span,
        )
    }

    pub(super) fn referenced_component_origin(
        &mut self,
        reference: &ReferenceProvenance,
        projections: &[BorrowProjection],
        kind: ReferencedPlaceKind,
        span: Span,
    ) -> Option<ReferenceProvenance> {
        let mut result: Option<ReferenceProvenance> = None;
        for source in &reference.sources {
            let resolved = source.place().and_then(|place| {
                let mut place = place.clone();
                place.projections.extend_from_slice(projections);
                self.local_place_stored_origin(&place)
            });
            let origin = match resolved {
                Some(origin) => origin,
                // A parameter place, an unknown projection, or a source without a
                // place cannot be resolved locally. Dropping it would lose the
                // provenance of that side of a joined reference, so it is
                // handled according to what the access produced:
                // - Only a field/index access selecting a shared reference
                //   itself replaces the parameter lifetime with the field's own
                //   declared lifetime.
                // - A mutable reference keeps the enclosing borrow's lifetime.
                // - A dereference or projected aggregate recomputes component
                //   provenance from the pointee's declared type so inner fields
                //   keep their own lifetimes rather than inheriting the
                //   dereferenced pointer's lifetime.
                None => match kind {
                    ReferencedPlaceKind::SharedReference => Self::forwarded_source_origin(
                        source,
                        projections,
                        source.place().and_then(|place| {
                            self.projected_parameter_lifetime(place, projections)
                        }),
                    ),
                    ReferencedPlaceKind::MutableReference => {
                        Self::forwarded_source_origin(source, projections, None)
                    }
                    ReferencedPlaceKind::ProjectedValue(_)
                    | ReferencedPlaceKind::Dereference(_) => {
                        self.projected_parameter_origin(
                            source,
                            projections,
                            matches!(kind, ReferencedPlaceKind::Dereference(_)),
                            span,
                        )
                        .unwrap_or_else(|| Self::forwarded_source_origin(source, projections, None))
                    }
                },
            };
            if let Some(result) = &mut result {
                result.extend(origin);
            } else {
                result = Some(origin);
            }
        }
        result
    }

    /// Widen an origin with the provenance of every place reachable through the
    /// references it carries.
    ///
    /// A callee can read a closure or a reference back out through a reference
    /// argument, or through a reference stored inside a by-value argument, and
    /// those values keep their own loans alive. Resolution therefore follows
    /// reference layers until no new place resolves.
    ///
    /// The walk is keyed by place with a hash set, so each place is resolved once
    /// however many duplicate edges reach it, and the frontier keeps first-seen
    /// order so results stay deterministic. Every resolved contribution is
    /// merged, because a contribution whose sources are already present can
    /// still widen the accumulated capture effect and other metadata. Work is
    /// bounded by `MAX_REFERENCE_LAYERS`, `MAX_WIDENED_PLACES`, and
    /// `MAX_WIDENED_SOURCES`: when a bound is reached the widened origin is
    /// marked unknown, which every later check treats conservatively, instead of
    /// stalling on a dense provenance graph.
    fn widen_reachable_place_origins(&self, origin: &ReferenceProvenance) -> ReferenceProvenance {
        // Start from an empty origin that is known to hold no function value, so
        // merging the first contribution keeps its precise capture summary.
        // `ReferenceProvenance::default()` may hold a function value, which
        // would make that first merge widen the summary to `All` before any
        // unknown contribution was seen. Contributions that may hold a function
        // value still widen it, so this only removes the spurious widening.
        let mut widened = ReferenceProvenance::function_free();
        let mut queued: crate::collections::HashSet<BorrowPlace> =
            crate::collections::HashSet::default();
        let mut frontier: Vec<BorrowPlace> = Vec::new();
        for source in &origin.sources {
            if let Some(place) = source.place()
                && queued.insert(place.clone())
            {
                frontier.push(place.clone());
            }
        }
        let mut layers = 0;
        let mut resolved_places = 0;
        let mut merged_sources = 0;
        while !frontier.is_empty() && layers < MAX_REFERENCE_LAYERS {
            let mut next = Vec::new();
            for place in frontier {
                if resolved_places == MAX_WIDENED_PLACES {
                    widened.include_sources([ReferenceSource::Unknown]);
                    return widened;
                }
                resolved_places += 1;
                let Some(contribution) = self.local_place_stored_origin(&place) else {
                    continue;
                };
                merged_sources += contribution.sources.len();
                if merged_sources > MAX_WIDENED_SOURCES {
                    widened.include_sources([ReferenceSource::Unknown]);
                    return widened;
                }
                for source in &contribution.sources {
                    if let Some(place) = source.place()
                        && queued.insert(place.clone())
                    {
                        next.push(place.clone());
                    }
                }
                // Every contribution is merged, including one whose sources are
                // already present: `extend` still widens the accumulated capture
                // effect when a contribution may hold a function value but
                // carries no summary, and still updates the function, ownership,
                // and vector-site metadata. Traversal stays deduplicated through
                // `queued`, and `include_sources` deduplicates the sources.
                widened.extend(contribution);
            }
            frontier = next;
            layers += 1;
        }
        widened
    }

    /// Record the provenance of a value read out of a place behind a reference.
    ///
    /// Reading through a reference copies the pointee, so the value inherits the
    /// borrowed place's own provenance: the loans that place carries and any
    /// captures stored inside it (`referenced_component_origin`). Recording it
    /// keeps later returns, joins, and calls from treating such a value as if
    /// it captured nothing.
    ///
    /// Sources whose place cannot be resolved here (a parameter place, an
    /// unknown projection, or an opaque source) keep their forwarded
    /// provenance, so a joined reference does not lose the side that could not
    /// be resolved.
    pub(super) fn record_referenced_place_origin(
        &mut self,
        reference: &ReferenceProvenance,
        projections: &[BorrowProjection],
        target_type: ValueType,
        kind: ReferencedPlaceKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        debug_assert!(
            kind.target_type().is_none_or(|ty| ty == target_type),
            "referenced place access kind must match target type"
        );
        let may_yield_function = self.type_may_yield_function(target_type)?;
        let has_references = self.type_has_references(target_type)?;
        let contains_future = self.type_contains_future(target_type)?;
        if !may_yield_function && !has_references && !contains_future {
            self.expression_reference_origins
                .remove(&(span.file, span.line, span.column));
            return Ok(());
        }
        let mut origin = self
            .referenced_component_origin(reference, projections, kind, span)
            .unwrap_or_else(|| reference.clone());
        if !may_yield_function {
            origin.mark_function_free();
        }
        self.expression_reference_origins
            .insert((span.file, span.line, span.column), origin);
        Ok(())
    }

    /// Widen a call argument's origin with the provenance of every place
    /// reachable through the references it carries.
    ///
    /// A callee can read a closure or a reference back out through a reference
    /// argument, or through a reference stored inside a by-value parameter, and
    /// those values keep their own loans alive, so they have to travel into the
    /// call's result together with the argument's own origin. Resolution
    /// follows every reference layer, not just the outermost one.
    pub(super) fn widen_argument_origin(&self, origin: &mut ReferenceProvenance) {
        let reachable = self.widen_reachable_place_origins(origin);
        if reachable.carries_pointee_provenance() {
            origin.extend(reachable);
        }
    }

    pub(super) fn component_origin(
        &mut self,
        expr: &Expr,
    ) -> Result<ReferenceProvenance, Diagnostic> {
        // Scalar literals never carry references or function values, which is
        // the common case for call arguments and aggregate elements.
        match expr {
            Expr::Integer(..)
            | Expr::Float32(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::String(..)
            | Expr::Unit(..)
            | Expr::Null { .. } => return Ok(ReferenceProvenance::function_free()),
            _ => {}
        }
        let mut function_free = false;
        let has_references =
            if let Some(&ty) = self.checked_expression_types.get(&(expr as *const Expr)) {
                let target = match ty {
                    ValueType::Weak(index) => self.weak_types[index],
                    _ => ty,
                };
                let has_references = self.type_has_references(target)?;
                let may_yield_function = self.type_may_yield_function(target)?;
                let contains_future = self.type_contains_future(target)?;
                if !contains_future && !has_references && !may_yield_function {
                    return Ok(ReferenceProvenance::function_free());
                }
                // A reference-bearing component that can never hand out a
                // function value keeps a missing capture effect instead of
                // widening.
                function_free = !may_yield_function;
                has_references
            } else {
                false
            };
        let mut origin = self.reference_origin(expr)?.unwrap_or_else(|| {
            if has_references {
                ReferenceProvenance::unknown()
            } else {
                ReferenceProvenance::default()
            }
        });
        if function_free {
            origin.mark_function_free();
        }
        Ok(origin)
    }

    pub(super) fn validate_return_provenance(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.type_contains_function(self.current_return_type)?
            || self.type_contains_future(self.current_return_type)?
        {
            self.record_return_capture_effect(expr)?;
        }
        if self.collecting_effects {
            return Ok(());
        }
        if matches!(self.current_return_type, ValueType::Function(_)) {
            if let Some(origin) = self.reference_origin(expr)? {
                Self::validate_function_value_return_origin(&origin, span)?;
            }
            return Ok(());
        }
        if self.return_lifetime_elided {
            let kind = reference_kind(self.current_return_type).unwrap_or(BorrowKind::Shared);
            let kind_error = match kind {
                BorrowKind::Shared => {
                    "a lambda returning a shared reference requires a shared-reference parameter"
                }
                BorrowKind::Mutable => {
                    "a lambda returning a mutable reference requires a mutable-reference parameter"
                }
            };
            let Some(origin) = self.reference_origin(expr)? else {
                return Err(at(
                    span,
                    "a lambda cannot return a reference that does not originate from one of its parameters",
                ));
            };
            let mut parameter_indices = crate::collections::HashSet::default();
            for source in &origin.sources {
                match source {
                    ReferenceSource::Parameter { index, place, .. }
                        if matches!(
                            &place.root,
                            BorrowRoot::Parameter { callable, .. }
                                if *callable == self.current_callable_id
                        ) =>
                    {
                        parameter_indices.insert(*index);
                    }
                    ReferenceSource::Borrowed {
                        derived: true,
                        place,
                        ..
                    } => match &place.root {
                        BorrowRoot::Parameter { callable, index }
                            if *callable == self.current_callable_id =>
                        {
                            parameter_indices.insert(*index);
                        }
                        _ => {
                            return Err(at(
                                span,
                                "a lambda cannot return a reference that does not originate from one of its parameters",
                            ));
                        }
                    },
                    _ => {
                        return Err(at(
                            span,
                            "a lambda cannot return a reference that does not originate from one of its parameters",
                        ));
                    }
                }
            }
            if parameter_indices.is_empty()
                || parameter_indices
                    .iter()
                    .any(|index| !self.return_parameter_indices.contains(index))
            {
                return Err(at(span, kind_error));
            }
            return Ok(());
        }
        if !matches!(
            self.current_return_type,
            ValueType::Reference(_) | ValueType::MutableReference(_)
        ) {
            let origin = self.reference_origin(expr)?;
            return self.validate_aggregate_return_origin(
                origin.as_ref(),
                self.current_return_type,
                span,
            );
        }
        let expected = self.return_lifetime.clone().ok_or_else(|| {
            at(
                span,
                "functions cannot return references without a named lifetime",
            )
        })?;
        let Some(origin) = self.reference_origin(expr)? else {
            return Err(at(
                span,
                "cannot return a reference that does not originate from a parameter with the declared lifetime",
            ));
        };
        let mut parameter_indices = crate::collections::HashSet::default();
        let mut parameter_lifetimes = Vec::new();
        let mut saw_non_parameter = false;
        for source in &origin.sources {
            match source {
                ReferenceSource::Parameter {
                    index, lifetime, ..
                } => {
                    parameter_indices.insert(*index);
                    parameter_lifetimes.push(lifetime.as_deref());
                }
                ReferenceSource::Borrowed { .. } => {
                    saw_non_parameter = true;
                }
                ReferenceSource::Static => {
                    if expected != "static" {
                        return Err(at(
                            span,
                            format!(
                                "returned reference has lifetime `'static`, expected `'{expected}`"
                            ),
                        ));
                    }
                }
                ReferenceSource::Unknown => {
                    return Err(at(
                        span,
                        "cannot return a reference whose parameter origin is unknown",
                    ));
                }
            }
        }
        if parameter_indices.is_empty() && saw_non_parameter {
            return Err(at(
                span,
                "cannot return a reference that does not originate from a parameter with the declared lifetime",
            ));
        }
        if saw_non_parameter
            || parameter_lifetimes
                .iter()
                .any(|lifetime| *lifetime != parameter_lifetimes.first().copied().flatten())
        {
            return Err(at(
                span,
                format!("not all returned reference paths originate from lifetime `'{expected}`"),
            ));
        }
        match parameter_lifetimes.first().copied().flatten() {
            Some(actual) if actual == expected.as_str() => {}
            Some(actual) => {
                return Err(at(
                    span,
                    format!("returned reference has lifetime `'{actual}`, expected `'{expected}`"),
                ));
            }
            None => {
                return Err(at(
                    span,
                    "returned reference parameter must declare a lifetime",
                ));
            }
        }
        if parameter_indices
            .iter()
            .any(|index| !self.return_parameter_indices.contains(index))
        {
            return Err(at(
                span,
                format!("not all returned reference paths originate from lifetime `'{expected}`"),
            ));
        }
        Ok(())
    }

    fn validate_aggregate_return_origin(
        &mut self,
        origin: Option<&ReferenceProvenance>,
        ty: ValueType,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let has_references = self.type_has_references(ty)?;
        if !has_references {
            let Some(origin) = origin else {
                return Ok(());
            };
            if origin.sources.is_empty()
                || (!self.type_contains_function(ty)? && !self.type_contains_future(ty)?)
            {
                return Ok(());
            }
        }
        let Some(origin) = origin else {
            return Err(at(
                span,
                "cannot return a value containing references whose origins cannot be established",
            ));
        };
        for source in &origin.sources {
            match source {
                ReferenceSource::Parameter { .. } => {}
                ReferenceSource::Borrowed {
                    derived: true,
                    place,
                    ..
                } if matches!(place.root, BorrowRoot::Parameter { .. }) => {}
                ReferenceSource::Borrowed { .. } => {
                    return Err(at(
                        span,
                        "cannot return a value containing a reference to a local binding",
                    ));
                }
                ReferenceSource::Static => {}
                ReferenceSource::Unknown => {
                    return Err(at(
                        span,
                        "cannot return a value containing an unknown reference origin",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn validate_try_error_provenance(
        &mut self,
        origin: Option<&ReferenceProvenance>,
        ty: ValueType,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if (self.type_contains_function(ty)? || self.type_contains_future(ty)?)
            && let Some(origin) = origin
        {
            self.record_capture_effect_origin(origin);
        }
        if self.collecting_effects {
            return Ok(());
        }
        self.validate_aggregate_return_origin(origin, ty, span)
    }

    /// Fold the capture origins of one return value into the enclosing
    /// function or lambda effect summary.
    fn record_return_capture_effect(&mut self, expr: &Expr) -> Result<(), Diagnostic> {
        let Some(origin) = self.reference_origin(expr)? else {
            return Ok(());
        };
        self.record_capture_effect_origin(&origin);
        Ok(())
    }

    fn record_capture_effect_origin(&mut self, origin: &ReferenceProvenance) {
        let current_callable = self.current_callable_id;
        for source in &origin.sources {
            match source {
                ReferenceSource::Unknown => {
                    self.current_capture_effect = CaptureEffect::all();
                    return;
                }
                ReferenceSource::Static => {}
                ReferenceSource::Parameter { place, .. }
                | ReferenceSource::Borrowed {
                    derived: true,
                    place,
                    ..
                } => match &place.root {
                    BorrowRoot::Parameter { callable, index } if *callable == current_callable => {
                        self.current_capture_effect.add_parameter(*index);
                    }
                    BorrowRoot::Parameter { .. } | BorrowRoot::Local { .. } => {
                        self.current_capture_effect.add_environment();
                    }
                },
                ReferenceSource::Borrowed { .. } => {
                    self.current_capture_effect.add_environment();
                }
            }
        }
    }

    /// A returned function value may carry captures from a parameter or static
    /// storage. Captures from a local binding cannot escape their scope.
    fn validate_function_value_return_origin(
        origin: &ReferenceProvenance,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for source in &origin.sources {
            match source {
                ReferenceSource::Parameter { .. } | ReferenceSource::Static => {}
                ReferenceSource::Borrowed {
                    derived: true,
                    place:
                        BorrowPlace {
                            root: BorrowRoot::Parameter { .. },
                            ..
                        },
                    ..
                } => {}
                ReferenceSource::Borrowed { .. } => {
                    return Err(at(
                        span,
                        "closures that capture references cannot escape their source scope",
                    ));
                }
                ReferenceSource::Unknown => {
                    return Err(at(
                        span,
                        "cannot return a function value whose capture origin is unknown",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn resolve_type(&mut self, ty: &Type, span: Span) -> Result<ValueType, Diagnostic> {
        Ok(match ty {
            Type::I64 => ValueType::I64,
            Type::F32 => ValueType::F32,
            Type::F64 => ValueType::F64,
            Type::Bool => ValueType::Bool,
            Type::Str => ValueType::Str,
            Type::Unit => ValueType::Unit,
            Type::SelfType => {
                return Err(at(span, "unresolved `Self` type reached semantic analysis"));
            }
            Type::Lifetime(_) => {
                return Err(at(span, "lifetime argument used as a type"));
            }
            Type::Reference(element, _) => {
                let element = self.resolve_type(element, span)?;
                if element == ValueType::Unit {
                    return Err(at(span, "references cannot target `unit`"));
                }
                if matches!(
                    element,
                    ValueType::Reference(_) | ValueType::MutableReference(_)
                ) {
                    return Err(at(span, "references to references are not supported"));
                }
                if !self.reference_target_is_supported(
                    element,
                    &mut crate::collections::HashSet::default(),
                )? {
                    return Err(at(
                        span,
                        "references to values containing vectors are not supported",
                    ));
                }
                self.reference_type(element)
            }
            Type::MutableReference(element, _) => {
                let element = self.resolve_type(element, span)?;
                if element == ValueType::Unit {
                    return Err(at(span, "references cannot target `unit`"));
                }
                if matches!(
                    element,
                    ValueType::Reference(_) | ValueType::MutableReference(_)
                ) {
                    return Err(at(span, "references to references are not supported"));
                }
                if !self.reference_target_is_supported(
                    element,
                    &mut crate::collections::HashSet::default(),
                )? {
                    return Err(at(
                        span,
                        "references to values containing vectors are not supported",
                    ));
                }
                self.mutable_reference_type(element)
            }
            Type::Future(element) => {
                let payload = self.resolve_type(element, span)?;
                self.future_type(payload)
            }
            Type::NativeTask(element) => {
                let payload = self.resolve_type(element, span)?;
                self.native_task_type(payload)
            }
            Type::Weak(element) => {
                let element = self.resolve_type(element, span)?;
                if !matches!(element, ValueType::Vector(_) | ValueType::Str) {
                    return Err(at(
                        span,
                        "`Weak<T>` currently supports only managed vectors and strings",
                    ));
                }
                self.weak_type(element)
            }
            Type::RawPointer(element, mutable) => {
                let element = self.resolve_type(element, span)?;
                if element == ValueType::Unit {
                    return Err(at(span, "raw pointers cannot target `unit`"));
                }
                if matches!(
                    element,
                    ValueType::Reference(_) | ValueType::MutableReference(_)
                ) {
                    return Err(at(span, "raw pointers cannot target safe references"));
                }
                self.raw_pointer_type(element, *mutable)
            }
            Type::Tuple(elements) => {
                let mut types = Vec::with_capacity(elements.len());
                for element in elements {
                    let element_type = self.resolve_type(element, span)?;
                    if element_type == ValueType::Unit {
                        return Err(at(span, "tuple elements cannot have type `unit`"));
                    }
                    types.push(element_type);
                }
                if types.is_empty() {
                    return Err(at(span, "tuple types must contain at least one element"));
                }
                self.tuple_type(types)
            }
            Type::Function(params, result) => {
                let mut param_types = Vec::with_capacity(params.len());
                for param in params {
                    let param_type = self.resolve_type(param, span)?;
                    if param_type == ValueType::Unit {
                        return Err(at(span, "function type parameters cannot have type `unit`"));
                    }
                    param_types.push(param_type);
                }
                let return_type = self.resolve_type(result, span)?;
                if let Some(kind) = reference_kind(return_type) {
                    let lifetime = declared_reference_lifetime(result);
                    if matches!(lifetime.as_deref(), Some("static")) {
                        return Err(at(
                            span,
                            "function types cannot return references with the `'static` lifetime",
                        ));
                    }
                    let param_pairs: Vec<(&Type, ValueType)> =
                        params.iter().zip(param_types.iter().copied()).collect();
                    let indices = self.reference_return_parameter_indices(
                        &param_pairs,
                        lifetime.as_deref(),
                        kind,
                    )?;
                    if indices.is_empty() {
                        let kind_name = match kind {
                            BorrowKind::Shared => "shared-reference",
                            BorrowKind::Mutable => "mutable-reference",
                        };
                        return Err(at(
                            span,
                            match lifetime.as_deref() {
                                Some(lifetime) if lifetime != "_" => format!(
                                    "return lifetime `'{lifetime}` must appear on a {kind_name} parameter of a function type"
                                ),
                                _ => format!(
                                    "a function type returning a {} reference requires a {kind_name} parameter",
                                    if kind == BorrowKind::Shared {
                                        "shared"
                                    } else {
                                        "mutable"
                                    }
                                ),
                            },
                        ));
                    }
                }
                self.function_type(param_types, return_type)
            }
            Type::Array(element, length) => {
                let element = self.resolve_array_element(element, span)?;
                self.array_type(element, *length)
            }
            Type::Vector(element) => {
                let element = self.resolve_array_element(element, span)?;
                if self.type_has_mutable_references(ValueType::from(element))? {
                    return Err(at(
                        span,
                        "types containing mutable references cannot be stored in vectors",
                    ));
                }
                self.vector_type(element)
            }
            Type::Named(name) => {
                if let Some(index) = self.enum_ids.get(name) {
                    ValueType::Enum(*index)
                } else if let Some(index) = self.struct_ids.get(name) {
                    ValueType::Struct(*index)
                } else {
                    return Err(at(span, format!("unknown type `{name}`")));
                }
            }
            Type::Applied(name, arguments)
                if arguments
                    .iter()
                    .all(|argument| matches!(argument, Type::Lifetime(_))) =>
            {
                let resolved = if let Some(&index) = self.enum_ids.get(name) {
                    Some((
                        ValueType::Enum(index),
                        self.enums[index].lifetime_params.len(),
                    ))
                } else if let Some(&index) = self.struct_ids.get(name) {
                    Some((
                        ValueType::Struct(index),
                        self.structs[index].lifetime_params.len(),
                    ))
                } else {
                    None
                };
                let Some((value, declared)) = resolved else {
                    return Err(at(span, format!("unknown type `{name}`")));
                };
                if arguments.len() != declared {
                    let kind = if matches!(value, ValueType::Enum(_)) {
                        "enum"
                    } else {
                        "struct"
                    };
                    return Err(at(
                        span,
                        format!(
                            "{kind} `{name}` expects {declared} lifetime argument(s), got {}",
                            arguments.len()
                        ),
                    ));
                }
                value
            }
            Type::Applied(name, _) => {
                return Err(at(
                    span,
                    format!("generic type `{name}` was not specialized"),
                ));
            }
            Type::Parameter(name) => {
                return Err(at(
                    span,
                    format!("generic parameter `{name}` was not specialized"),
                ));
            }
        })
    }

    pub(super) fn type_name(&self, ty: ValueType) -> String {
        match ty {
            ValueType::Array(index) => self.array_shape_name(index),
            ValueType::Vector(index) => format!(
                "Vec<{}>",
                self.array_element_type_name(self.vector_shapes[index].element)
            ),
            ValueType::Tuple(index) => {
                let elements = self.tuple_shapes[index]
                    .iter()
                    .map(|ty| self.type_name(*ty))
                    .collect::<Vec<_>>();
                let trailing_comma = if elements.len() == 1 { "," } else { "" };
                format!("({}{trailing_comma})", elements.join(", "))
            }
            ValueType::Function(index) => {
                let shape = &self.function_shapes[index];
                format!(
                    "fn({}) -> {}",
                    shape
                        .params
                        .iter()
                        .map(|ty| self.type_name(*ty))
                        .collect::<Vec<_>>()
                        .join(", "),
                    self.type_name(shape.return_type)
                )
            }
            ValueType::Reference(index) => {
                format!("&{}", self.type_name(self.reference_types[index]))
            }
            ValueType::MutableReference(index) => {
                format!(
                    "&mut {}",
                    self.type_name(self.mutable_reference_types[index])
                )
            }
            ValueType::Weak(index) => {
                format!("Weak<{}>", self.type_name(self.weak_types[index]))
            }
            ValueType::Future(index) => {
                format!("Future<{}>", self.type_name(self.future_types[index]))
            }
            ValueType::NativeTask(index) => {
                format!(
                    "NativeTask<{}>",
                    self.type_name(self.native_task_types[index])
                )
            }
            ValueType::RawPointer(index) => {
                let (target, mutable) = self.raw_pointer_types[index];
                format!(
                    "*{} {}",
                    if mutable { "mut" } else { "const" },
                    self.type_name(target)
                )
            }
            ValueType::Enum(index) => self
                .enums
                .get(index)
                .map(|declaration| declaration.name.clone())
                .unwrap_or_else(|| "<invalid enum>".into()),
            ValueType::Struct(index) => self
                .structs
                .get(index)
                .map(|declaration| declaration.name.clone())
                .unwrap_or_else(|| "<invalid struct>".into()),
            ValueType::I64 => "i64".into(),
            ValueType::F32 => "f32".into(),
            ValueType::F64 => "f64".into(),
            ValueType::Bool => "bool".into(),
            ValueType::Str => "str".into(),
            ValueType::Unit => "unit".into(),
        }
    }

    fn array_element_type_name(&self, element: ArrayElementType) -> String {
        match element {
            ArrayElementType::I64 => "i64".into(),
            ArrayElementType::F32 => "f32".into(),
            ArrayElementType::F64 => "f64".into(),
            ArrayElementType::Bool => "bool".into(),
            ArrayElementType::Str => "str".into(),
            ArrayElementType::Enum(index) => self.enums[index].name.clone(),
            ArrayElementType::Struct(index) => self.structs[index].name.clone(),
            ArrayElementType::Array(index) => self.array_shape_name(index),
            ArrayElementType::Vector(index) => format!(
                "Vec<{}>",
                self.array_element_type_name(self.vector_shapes[index].element)
            ),
            ArrayElementType::Tuple(index) => format!(
                "({})",
                self.tuple_shapes[index]
                    .iter()
                    .map(|ty| self.type_name(*ty))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ArrayElementType::Function(index) => {
                let shape = &self.function_shapes[index];
                format!(
                    "fn({}) -> {}",
                    shape
                        .params
                        .iter()
                        .map(|ty| self.type_name(*ty))
                        .collect::<Vec<_>>()
                        .join(", "),
                    self.type_name(shape.return_type)
                )
            }
            ArrayElementType::Reference(index) => {
                format!("&{}", self.type_name(self.reference_types[index]))
            }
            ArrayElementType::MutableReference(index) => {
                format!(
                    "&mut {}",
                    self.type_name(self.mutable_reference_types[index])
                )
            }
            ArrayElementType::Weak(index) => {
                format!("Weak<{}>", self.type_name(self.weak_types[index]))
            }
            ArrayElementType::Future(index) => {
                format!("Future<{}>", self.type_name(self.future_types[index]))
            }
            ArrayElementType::NativeTask(index) => {
                format!(
                    "NativeTask<{}>",
                    self.type_name(self.native_task_types[index])
                )
            }
            ArrayElementType::RawPointer(index) => {
                let (target, mutable) = self.raw_pointer_types[index];
                format!(
                    "*{} {}",
                    if mutable { "mut" } else { "const" },
                    self.type_name(target)
                )
            }
        }
    }

    fn array_shape_name(&self, index: usize) -> String {
        let shape = self.array_shapes[index];
        format!(
            "[{}; {}]",
            self.array_element_type_name(shape.element),
            shape.length
        )
    }

    pub(super) fn array_type(&mut self, element: ArrayElementType, length: u32) -> ValueType {
        let key = (element, length);
        let index = if let Some(index) = self.array_shape_ids.get(&key) {
            *index
        } else {
            let index = self.array_shapes.len();
            self.array_shapes.push(ArrayShape { element, length });
            self.array_shape_ids.insert(key, index);
            index
        };
        ValueType::Array(index)
    }

    pub(super) fn vector_type(&mut self, element: ArrayElementType) -> ValueType {
        let index = if let Some(index) = self.vector_shape_ids.get(&element) {
            *index
        } else {
            let index = self.vector_shapes.len();
            self.vector_shapes.push(VectorShape { element });
            self.vector_shape_ids.insert(element, index);
            index
        };
        ValueType::Vector(index)
    }

    fn resolve_array_element(
        &mut self,
        element: &Type,
        span: Span,
    ) -> Result<ArrayElementType, Diagnostic> {
        Ok(match element {
            Type::I64 => ArrayElementType::I64,
            Type::F32 => ArrayElementType::F32,
            Type::F64 => ArrayElementType::F64,
            Type::Bool => ArrayElementType::Bool,
            Type::Str => ArrayElementType::Str,
            Type::SelfType => {
                return Err(at(span, "unresolved `Self` type reached semantic analysis"));
            }
            Type::Lifetime(_) => {
                return Err(at(span, "lifetime argument used as an array element type"));
            }
            Type::Named(name) => {
                if let Some(index) = self.enum_ids.get(name) {
                    ArrayElementType::Enum(*index)
                } else if let Some(index) = self.struct_ids.get(name) {
                    ArrayElementType::Struct(*index)
                } else {
                    return Err(at(span, format!("unknown type `{name}`")));
                }
            }
            Type::Array(nested_element, length) => {
                let nested_element = self.resolve_array_element(nested_element, span)?;
                let ValueType::Array(index) = self.array_type(nested_element, *length) else {
                    unreachable!()
                };
                ArrayElementType::Array(index)
            }
            Type::Vector(nested_element) => {
                let nested_element = self.resolve_array_element(nested_element, span)?;
                if self.type_has_mutable_references(ValueType::from(nested_element))? {
                    return Err(at(
                        span,
                        "types containing mutable references cannot be stored in vectors",
                    ));
                }
                let ValueType::Vector(index) = self.vector_type(nested_element) else {
                    unreachable!()
                };
                ArrayElementType::Vector(index)
            }
            Type::Tuple(elements) => {
                let types = elements
                    .iter()
                    .map(|element| self.resolve_type(element, span))
                    .collect::<Result<Vec<_>, _>>()?;
                if types.contains(&ValueType::Unit) {
                    return Err(at(span, "tuple elements cannot have type `unit`"));
                }
                if types.is_empty() {
                    return Err(at(span, "tuple types must contain at least one element"));
                }
                ArrayElementType::Tuple(self.tuple_shape(types))
            }
            Type::Reference(_, _) => {
                let ValueType::Reference(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                ArrayElementType::Reference(index)
            }
            Type::MutableReference(_, _) => {
                return Err(at(
                    span,
                    "mutable references cannot be stored in aggregates yet",
                ));
            }
            Type::Weak(_) => {
                let ValueType::Weak(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                ArrayElementType::Weak(index)
            }
            Type::Future(_) => {
                let ValueType::Future(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                ArrayElementType::Future(index)
            }
            Type::NativeTask(_) => {
                let ValueType::NativeTask(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                ArrayElementType::NativeTask(index)
            }
            Type::RawPointer(element, mutable) => {
                let ValueType::RawPointer(index) =
                    self.resolve_type(&Type::RawPointer(element.clone(), *mutable), span)?
                else {
                    unreachable!()
                };
                ArrayElementType::RawPointer(index)
            }
            Type::Function(_, _) => {
                let ValueType::Function(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                ArrayElementType::Function(index)
            }
            Type::Unit => return Err(at(span, "array elements cannot have type `unit`")),
            Type::Applied(name, arguments)
                if arguments
                    .iter()
                    .all(|argument| matches!(argument, Type::Lifetime(_))) =>
            {
                if let Some(index) = self.enum_ids.get(name) {
                    ArrayElementType::Enum(*index)
                } else if let Some(index) = self.struct_ids.get(name) {
                    ArrayElementType::Struct(*index)
                } else {
                    return Err(at(span, format!("unknown type `{name}`")));
                }
            }
            Type::Applied(name, _) => {
                return Err(at(
                    span,
                    format!("generic type `{name}` was not specialized"),
                ));
            }
            Type::Parameter(name) => {
                return Err(at(
                    span,
                    format!("generic parameter `{name}` was not specialized"),
                ));
            }
        })
    }

    pub(super) fn type_reference_kinds(
        &mut self,
        ty: ValueType,
    ) -> Result<(bool, bool), Diagnostic> {
        match ty {
            ValueType::Reference(_) => return Ok((true, false)),
            ValueType::MutableReference(_) => return Ok((false, true)),
            ValueType::Future(index) => return self.type_reference_kinds(self.future_types[index]),
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit
            | ValueType::Function(_)
            | ValueType::Weak(_)
            | ValueType::NativeTask(_)
            | ValueType::RawPointer(_) => return Ok((false, false)),
            ValueType::Array(_)
            | ValueType::Vector(_)
            | ValueType::Tuple(_)
            | ValueType::Struct(_)
            | ValueType::Enum(_) => {}
        }
        if let Some(kinds) = self.reference_kinds.get(&ty) {
            return Ok(*kinds);
        }
        if !self.reference_checks_in_progress.insert(ty) {
            // Only a genuine cycle re-enters this query while its traversal is
            // still active; the fields that close the cycle add no new kinds.
            return Ok((false, false));
        }
        let result = self.type_reference_flags(ty, &mut crate::collections::HashSet::default());
        self.reference_checks_in_progress.remove(&ty);
        if let Ok(kinds) = &result {
            self.reference_kinds.insert(ty, *kinds);
        }
        result
    }

    pub(super) fn type_has_references(&mut self, ty: ValueType) -> Result<bool, Diagnostic> {
        let kinds = self.type_reference_kinds(ty)?;
        Ok(kinds.0 || kinds.1)
    }

    pub(super) fn type_contains_future(&mut self, ty: ValueType) -> Result<bool, Diagnostic> {
        let mut visited = crate::collections::HashSet::default();
        self.type_contains_future_inner(ty, &mut visited)
    }

    fn type_contains_future_inner(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        if matches!(ty, ValueType::Future(_)) {
            return Ok(true);
        }
        if !matches!(
            ty,
            ValueType::Array(_)
                | ValueType::Vector(_)
                | ValueType::Tuple(_)
                | ValueType::Struct(_)
                | ValueType::Enum(_)
        ) {
            return Ok(false);
        }
        if !visited.insert(ty) {
            return Ok(false);
        }
        match ty {
            ValueType::Array(index) => {
                self.element_contains_future(self.array_shapes[index].element, visited)
            }
            ValueType::Vector(index) => {
                self.element_contains_future(self.vector_shapes[index].element, visited)
            }
            ValueType::Tuple(index) => {
                for element in self.tuple_shapes[index].clone() {
                    if self.type_contains_future_inner(element, visited)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            ValueType::Struct(index) => {
                for field in self.structs[index].fields.clone() {
                    let field_type = self.resolve_type(&field.ty, field.span)?;
                    if self.type_contains_future_inner(field_type, visited)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            ValueType::Enum(index) => {
                for variant in self.enums[index].variants.clone() {
                    for payload in variant.payload {
                        let payload_type = self.resolve_type(&payload, variant.span)?;
                        if self.type_contains_future_inner(payload_type, visited)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    fn element_contains_future(
        &mut self,
        element: ArrayElementType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        match element {
            ArrayElementType::Future(_) => Ok(true),
            _ => self.type_contains_future_inner(ValueType::from(element), visited),
        }
    }

    pub(super) fn type_has_mutable_references(
        &mut self,
        ty: ValueType,
    ) -> Result<bool, Diagnostic> {
        Ok(self.type_reference_kinds(ty)?.1)
    }

    pub(super) fn type_contains_function(&mut self, ty: ValueType) -> Result<bool, Diagnostic> {
        match ty {
            ValueType::Function(_) => return Ok(true),
            ValueType::Future(index) => {
                return self.type_contains_function(self.future_types[index]);
            }
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit
            | ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::Weak(_)
            | ValueType::NativeTask(_)
            | ValueType::RawPointer(_) => return Ok(false),
            ValueType::Array(_)
            | ValueType::Vector(_)
            | ValueType::Tuple(_)
            | ValueType::Struct(_)
            | ValueType::Enum(_) => {}
        }
        if let Some(contains_function) = self.function_flags.get(&ty) {
            return Ok(*contains_function);
        }
        let contains_function =
            self.type_function_flags(ty, &mut crate::collections::HashSet::default())?;
        self.function_flags.insert(ty, contains_function);
        Ok(contains_function)
    }

    /// Whether a value of this type can hand out a function value through a
    /// provenance-preserving projection. A reference, weak handle, or raw
    /// pointer carries no function value itself, but `reference_origin`
    /// forwards its provenance through a dereference, so the pointee has to be
    /// inspected as well.
    pub(super) fn type_may_yield_function(&mut self, ty: ValueType) -> Result<bool, Diagnostic> {
        let mut current = ty;
        let mut visited = crate::collections::HashSet::default();
        loop {
            if self.type_contains_function(current)? {
                return Ok(true);
            }
            if !visited.insert(current) {
                return Ok(false);
            }
            let target = match current {
                ValueType::Reference(index) => self.reference_types[index],
                ValueType::MutableReference(index) => self.mutable_reference_types[index],
                ValueType::Weak(index) => self.weak_types[index],
                ValueType::RawPointer(index) => self.raw_pointer_types[index].0,
                _ => return Ok(false),
            };
            current = target;
        }
    }

    /// The pointee type of a dereference operand, when its checked type is
    /// already known.
    fn dereference_target_type(&self, value: &Expr) -> Option<ValueType> {
        let ty = self
            .checked_expression_types
            .get(&(value as *const Expr))
            .copied()?;
        match ty {
            ValueType::Reference(index) => Some(self.reference_types[index]),
            ValueType::MutableReference(index) => Some(self.mutable_reference_types[index]),
            ValueType::Weak(index) => Some(self.weak_types[index]),
            ValueType::RawPointer(index) => Some(self.raw_pointer_types[index].0),
            _ => None,
        }
    }

    pub(super) fn type_may_hold_vector(
        &mut self,
        ty: ValueType,
        vector: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        if ty == vector {
            return Ok(true);
        }
        if !visited.insert(ty) {
            return Ok(false);
        }
        match ty {
            ValueType::Array(index) => {
                self.element_contains_vector_type(self.array_shapes[index].element, vector, visited)
            }
            ValueType::Vector(index) => self.element_contains_vector_type(
                self.vector_shapes[index].element,
                vector,
                visited,
            ),
            ValueType::Tuple(index) => {
                for element in self.tuple_shapes[index].clone() {
                    if self.type_may_hold_vector(element, vector, visited)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            ValueType::Struct(index) => {
                for field in self.structs[index].fields.clone() {
                    let field_type = self.resolve_type(&field.ty, field.span)?;
                    if self.type_may_hold_vector(field_type, vector, visited)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            ValueType::Enum(index) => {
                for variant in self.enums[index].variants.clone() {
                    for payload in variant.payload {
                        let payload_type = self.resolve_type(&payload, variant.span)?;
                        if self.type_may_hold_vector(payload_type, vector, visited)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
            ValueType::Weak(index) => {
                self.type_may_hold_vector(self.weak_types[index], vector, visited)
            }
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit
            | ValueType::Function(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_)
            | ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::RawPointer(_) => Ok(false),
        }
    }

    fn element_contains_vector_type(
        &mut self,
        element: ArrayElementType,
        vector: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        self.type_may_hold_vector(ValueType::from(element), vector, visited)
    }

    fn type_function_flags(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        if !visited.insert(ty) {
            return Ok(false);
        }
        match ty {
            ValueType::Function(_) => Ok(true),
            ValueType::Future(index) => self.type_function_flags(self.future_types[index], visited),
            ValueType::Array(index) => {
                self.element_contains_function(self.array_shapes[index].element, visited)
            }
            ValueType::Vector(index) => {
                self.element_contains_function(self.vector_shapes[index].element, visited)
            }
            ValueType::Tuple(index) => {
                for element in self.tuple_shapes[index].clone() {
                    if self.type_function_flags(element, visited)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            ValueType::Struct(index) => {
                for field in self.structs[index].fields.clone() {
                    let field_type = self.resolve_type(&field.ty, field.span)?;
                    if self.type_function_flags(field_type, visited)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            ValueType::Enum(index) => {
                for variant in self.enums[index].variants.clone() {
                    for payload in variant.payload {
                        let payload_type = self.resolve_type(&payload, variant.span)?;
                        if self.type_function_flags(payload_type, visited)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit
            | ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::Weak(_)
            | ValueType::NativeTask(_)
            | ValueType::RawPointer(_) => Ok(false),
        }
    }

    fn element_contains_function(
        &mut self,
        element: ArrayElementType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        match element {
            ArrayElementType::Function(_) => Ok(true),
            _ => self.type_function_flags(ValueType::from(element), visited),
        }
    }

    fn type_reference_flags(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<(bool, bool), Diagnostic> {
        if !visited.insert(ty) {
            return Ok((false, false));
        }
        match ty {
            ValueType::Reference(_) => Ok((true, false)),
            ValueType::MutableReference(_) => Ok((false, true)),
            ValueType::Future(index) => {
                self.type_reference_flags(self.future_types[index], visited)
            }
            ValueType::Array(index) => {
                self.element_reference_flags(self.array_shapes[index].element, visited)
            }
            ValueType::Vector(index) => {
                self.element_reference_flags(self.vector_shapes[index].element, visited)
            }
            ValueType::Tuple(index) => {
                let elements = self.tuple_shapes[index].clone();
                let mut flags = (false, false);
                for element in elements {
                    let element_flags = self.type_reference_flags(element, visited)?;
                    flags = (flags.0 || element_flags.0, flags.1 || element_flags.1);
                }
                Ok(flags)
            }
            ValueType::Struct(index) => {
                let fields = self.structs[index].fields.clone();
                let mut flags = (false, false);
                for field in fields {
                    let field_flags = self.type_reference_flags_in_type(&field.ty, visited);
                    flags = (flags.0 || field_flags.0, flags.1 || field_flags.1);
                }
                Ok(flags)
            }
            ValueType::Enum(index) => {
                let variants = self.enums[index].variants.clone();
                let mut flags = (false, false);
                for variant in variants {
                    for payload in variant.payload {
                        let payload_flags = self.type_reference_flags_in_type(&payload, visited);
                        flags = (flags.0 || payload_flags.0, flags.1 || payload_flags.1);
                    }
                }
                Ok(flags)
            }
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit
            | ValueType::Function(_)
            | ValueType::Weak(_)
            | ValueType::NativeTask(_)
            | ValueType::RawPointer(_) => Ok((false, false)),
        }
    }

    /// Reference kinds reachable through a declared field or payload type.
    /// This deliberately traverses the syntax tree instead of calling
    /// `resolve_type`, whose vector invariant asks for these same flags; the
    /// direct traversal keeps that query from re-entering a type that is still
    /// being checked.
    fn type_reference_flags_in_type(
        &mut self,
        ty: &Type,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> (bool, bool) {
        match ty {
            Type::Reference(_, _) => (true, false),
            Type::MutableReference(_, _) => (false, true),
            Type::Tuple(elements) => {
                let mut flags = (false, false);
                for element in elements {
                    let element_flags = self.type_reference_flags_in_type(element, visited);
                    flags = (flags.0 || element_flags.0, flags.1 || element_flags.1);
                }
                flags
            }
            Type::Array(element, _)
            | Type::Vector(element)
            | Type::Weak(element)
            | Type::Future(element)
            | Type::NativeTask(element) => self.type_reference_flags_in_type(element, visited),
            Type::Named(name) | Type::Applied(name, _) => {
                let aggregate = self
                    .struct_ids
                    .get(name)
                    .copied()
                    .map(ValueType::Struct)
                    .or_else(|| self.enum_ids.get(name).copied().map(ValueType::Enum));
                let Some(aggregate) = aggregate else {
                    return (false, false);
                };
                if !visited.insert(aggregate) {
                    return (false, false);
                }
                match aggregate {
                    ValueType::Struct(index) => {
                        let fields = self.structs[index].fields.clone();
                        let mut flags = (false, false);
                        for field in fields {
                            let field_flags = self.type_reference_flags_in_type(&field.ty, visited);
                            flags = (flags.0 || field_flags.0, flags.1 || field_flags.1);
                        }
                        flags
                    }
                    ValueType::Enum(index) => {
                        let variants = self.enums[index].variants.clone();
                        let mut flags = (false, false);
                        for variant in variants {
                            for payload in variant.payload {
                                let payload_flags =
                                    self.type_reference_flags_in_type(&payload, visited);
                                flags = (flags.0 || payload_flags.0, flags.1 || payload_flags.1);
                            }
                        }
                        flags
                    }
                    _ => (false, false),
                }
            }
            Type::I64
            | Type::F32
            | Type::F64
            | Type::Bool
            | Type::Str
            | Type::Unit
            | Type::Lifetime(_)
            | Type::Function(_, _)
            | Type::RawPointer(_, _)
            | Type::Parameter(_)
            | Type::SelfType => (false, false),
        }
    }

    fn element_reference_flags(
        &mut self,
        element: ArrayElementType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<(bool, bool), Diagnostic> {
        match element {
            ArrayElementType::Reference(_) => Ok((true, false)),
            ArrayElementType::MutableReference(_) => Ok((false, true)),
            _ => self.type_reference_flags(ValueType::from(element), visited),
        }
    }

    pub(super) fn reference_target_is_supported(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        if self.reference_targets_in_progress.contains(&ty) {
            return Ok(true);
        }
        if !visited.insert(ty) {
            return Ok(true);
        }
        self.reference_targets_in_progress.insert(ty);
        let result = self.reference_target_is_supported_inner(ty, visited);
        self.reference_targets_in_progress.remove(&ty);
        result
    }

    fn reference_target_is_supported_inner(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        match ty {
            ValueType::Vector(_) => Ok(false),
            ValueType::Array(index) => {
                self.reference_element_is_supported(self.array_shapes[index].element, visited)
            }
            ValueType::Tuple(index) => {
                for element in self.tuple_shapes[index].clone() {
                    if !self.reference_target_is_supported(element, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueType::Struct(index) => {
                for field in self.structs[index].fields.clone() {
                    let field_type = self.resolve_type(&field.ty, field.span)?;
                    if !self.reference_target_is_supported(field_type, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueType::Enum(index) => {
                for variant in self.enums[index].variants.clone() {
                    for payload in variant.payload {
                        let payload_type = self.resolve_type(&payload, variant.span)?;
                        if !self.reference_target_is_supported(payload_type, visited)? {
                            return Ok(false);
                        }
                    }
                }
                Ok(true)
            }
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit
            | ValueType::Function(_)
            | ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::Weak(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_)
            | ValueType::RawPointer(_) => Ok(true),
        }
    }

    fn reference_element_is_supported(
        &mut self,
        element: ArrayElementType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        self.reference_target_is_supported(ValueType::from(element), visited)
    }

    fn tuple_shape(&mut self, elements: Vec<ValueType>) -> usize {
        if let Some(index) = self.tuple_shape_ids.get(&elements) {
            *index
        } else {
            let index = self.tuple_shapes.len();
            self.tuple_shapes.push(elements.clone());
            self.tuple_shape_ids.insert(elements, index);
            index
        }
    }

    pub(super) fn tuple_type(&mut self, elements: Vec<ValueType>) -> ValueType {
        ValueType::Tuple(self.tuple_shape(elements))
    }

    pub(super) fn function_type(
        &mut self,
        params: Vec<ValueType>,
        return_type: ValueType,
    ) -> ValueType {
        let shape = FunctionShape {
            params,
            return_type,
        };
        let index = if let Some(index) = self.function_shape_ids.get(&shape) {
            *index
        } else {
            let index = self.function_shapes.len();
            self.function_shapes.push(shape.clone());
            self.function_shape_ids.insert(shape, index);
            index
        };
        ValueType::Function(index)
    }

    pub(super) fn reference_type(&mut self, element: ValueType) -> ValueType {
        let index = if let Some(index) = self.reference_type_ids.get(&element) {
            *index
        } else {
            let index = self.reference_types.len();
            self.reference_types.push(element);
            self.reference_type_ids.insert(element, index);
            index
        };
        ValueType::Reference(index)
    }

    pub(super) fn mutable_reference_type(&mut self, element: ValueType) -> ValueType {
        let index = if let Some(index) = self.mutable_reference_type_ids.get(&element) {
            *index
        } else {
            let index = self.mutable_reference_types.len();
            self.mutable_reference_types.push(element);
            self.mutable_reference_type_ids.insert(element, index);
            index
        };
        ValueType::MutableReference(index)
    }

    pub(super) fn weak_type(&mut self, element: ValueType) -> ValueType {
        let index = if let Some(index) = self.weak_type_ids.get(&element) {
            *index
        } else {
            let index = self.weak_types.len();
            self.weak_types.push(element);
            self.weak_type_ids.insert(element, index);
            index
        };
        ValueType::Weak(index)
    }

    pub(super) fn future_type(&mut self, payload: ValueType) -> ValueType {
        let index = if let Some(index) = self.future_type_ids.get(&payload) {
            *index
        } else {
            let index = self.future_types.len();
            self.future_types.push(payload);
            self.future_type_ids.insert(payload, index);
            index
        };
        ValueType::Future(index)
    }

    pub(super) fn native_task_type(&mut self, payload: ValueType) -> ValueType {
        let index = if let Some(index) = self.native_task_type_ids.get(&payload) {
            *index
        } else {
            let index = self.native_task_types.len();
            self.native_task_types.push(payload);
            self.native_task_type_ids.insert(payload, index);
            index
        };
        ValueType::NativeTask(index)
    }

    pub(super) fn raw_pointer_type(&mut self, element: ValueType, mutable: bool) -> ValueType {
        let key = (element, mutable);
        let index = if let Some(index) = self.raw_pointer_type_ids.get(&key) {
            *index
        } else {
            let index = self.raw_pointer_types.len();
            self.raw_pointer_types.push(key);
            self.raw_pointer_type_ids.insert(key, index);
            index
        };
        ValueType::RawPointer(index)
    }

    pub(super) fn check_block_result(
        &mut self,
        block: &Block,
        span: Span,
    ) -> Result<(ValueType, ReferenceProvenance), Diagnostic> {
        self.scopes.push(HashMap::default());
        let exited_scope = self.scopes.len() - 1;
        self.immutable_scopes
            .push(crate::collections::HashSet::default());
        self.loop_scopes
            .push(crate::collections::HashSet::default());
        self.push_loan_scope();
        let result = (|| {
            for statement in &block.statements {
                match statement {
                    Stmt::Let { .. }
                    | Stmt::Assign { .. }
                    | Stmt::AssignPlace { .. }
                    | Stmt::Expr(_) => {
                        self.check_statement(statement, ValueType::Unit)?;
                    }
                    _ => {
                        return Err(at(
                            span,
                            "`if` expression branches do not allow control-flow statements",
                        ));
                    }
                }
            }
            let Some(tail) = &block.tail else {
                return Err(at(
                    span,
                    "`if` expression branches must end with a value expression",
                ));
            };
            self.nll.fork();
            let ty = self.check_expr(tail, false)?;
            let has_references = self.type_has_references(ty)?;
            let origin = match self.reference_origin(tail)? {
                Some(origin) => origin,
                None if has_references => ReferenceProvenance::unknown(),
                None => ReferenceProvenance::default(),
            };
            if !self.collecting_effects
                && (has_references
                    || (!origin.sources.is_empty()
                        && (self.type_contains_function(ty)? || self.type_contains_future(ty)?)))
                && origin.sources.iter().any(|source| match source {
                    ReferenceSource::Borrowed { place, .. } => {
                        matches!(
                            place.root,
                            BorrowRoot::Local { scope_index, .. } if scope_index == exited_scope
                        )
                    }
                    ReferenceSource::Parameter { .. }
                    | ReferenceSource::Unknown
                    | ReferenceSource::Static => false,
                })
            {
                return Err(at(
                    span_of_expr(tail),
                    "a reference to a block-local binding cannot escape its scope",
                ));
            }
            Ok((ty, origin))
        })();
        let exited_loans = self
            .loans
            .last()
            .map(|loans| loans.iter().map(|loan| loan.id).collect::<Vec<_>>())
            .unwrap_or_default();
        let result = result.map(|(ty, mut origin)| {
            origin.remove_loans(&exited_loans);
            (ty, origin)
        });
        self.scopes.pop();
        self.immutable_scopes.pop();
        self.loop_scopes.pop();
        self.pop_loan_scope();
        self.reference_origins
            .retain(|(index, _), _| *index < exited_scope);
        self.scheduling_origins
            .retain(|(index, _), _| *index < exited_scope);
        result
    }

    pub(super) fn expect_type(
        &self,
        actual: ValueType,
        expected: ValueType,
        span: Span,
        context: &str,
    ) -> Result<(), Diagnostic> {
        if actual == expected {
            Ok(())
        } else {
            Err(at(
                span,
                format!(
                    "{context} has type {}, expected {}",
                    self.type_name(actual),
                    self.type_name(expected)
                ),
            ))
        }
    }

    pub(super) fn lookup_local(&self, name: &str) -> Option<ValueType> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    pub(super) fn lookup_local_with_scope(&self, name: &str) -> Option<(usize, ValueType)> {
        self.scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, scope)| scope.get(name).copied().map(|ty| (index, ty)))
    }

    /// Records that `name` crosses one or more lambda boundaries. Reads and writes
    /// both count: a write-only capture still needs a slot in every intervening
    /// environment.
    pub(super) fn record_capture_use(&mut self, name: &str, _span: Span) -> Result<(), Diagnostic> {
        // Only uses that cross a lambda boundary are captures.
        if self.lambda_scope_boundaries.is_empty() {
            return Ok(());
        }
        let Some((scope_index, _ty)) = self.lookup_local_with_scope(name) else {
            return Ok(());
        };
        if !self
            .lambda_scope_boundaries
            .last()
            .is_some_and(|boundary| scope_index < *boundary)
        {
            return Ok(());
        }
        let ty = self.scopes[scope_index][name];
        if matches!(ty, ValueType::MutableReference(_)) {
            return Err(at(_span, "closures cannot capture references"));
        }
        if self.type_has_mutable_references(ty)? {
            return Err(at(
                _span,
                "closures cannot capture values containing mutable references",
            ));
        }
        self.record_lambda_capture(name, scope_index);
        Ok(())
    }

    /// True when `name` resolves outside the innermost lambda, so a write targets
    /// the closure environment slot instead of the source binding.
    pub(super) fn is_captured_binding(&self, name: &str) -> bool {
        if self.lambda_scope_boundaries.is_empty() {
            return false;
        }
        let Some((scope_index, _)) = self.lookup_local_with_scope(name) else {
            return false;
        };
        self.lambda_scope_boundaries
            .last()
            .is_some_and(|boundary| scope_index < *boundary)
    }

    pub(super) fn record_lambda_capture(&mut self, name: &str, scope_index: usize) {
        let immutable = self.is_immutable_binding(name);
        let loop_variable = self.is_loop_variable(name);
        for (boundary, captures) in self
            .lambda_scope_boundaries
            .iter()
            .copied()
            .zip(self.lambda_capture_scopes.iter_mut())
        {
            if scope_index < boundary && !captures.iter().any(|capture| capture.name == name) {
                captures.push(LambdaCapture {
                    name: name.to_owned(),
                    scope_index,
                    immutable,
                    loop_variable,
                });
            }
        }
    }

    /// A lambda reads all of its captured sources when it is evaluated. Shared
    /// loans permit that read; an overlapping mutable loan does not.
    pub(super) fn validate_lambda_capture_borrows(
        &mut self,
        captures: &[LambdaCapture],
        borrow_snapshot: &[Vec<ActiveLoan>],
        span: Span,
    ) -> Result<(), Diagnostic> {
        for capture in captures {
            let Some(scope) = self.scopes.get(capture.scope_index) else {
                continue;
            };
            if !scope.contains_key(&capture.name) {
                continue;
            }
            let place = BorrowPlace::local(capture.scope_index, capture.name.clone());
            let candidates: Vec<usize> = borrow_snapshot
                .iter()
                .flatten()
                .filter(|loan| loan.kind == BorrowKind::Mutable)
                .filter(|loan| loan.place.overlaps(&place))
                .map(|loan| loan.id)
                .collect();
            if !candidates.is_empty() {
                self.nll.record_conflict(
                    span,
                    ConflictKind::Capture {
                        name: capture.name.clone(),
                    },
                    candidates,
                );
            }
        }
        Ok(())
    }

    pub(super) fn is_immutable_binding(&self, name: &str) -> bool {
        self.scopes
            .iter()
            .zip(&self.immutable_scopes)
            .rev()
            .find_map(|(scope, immutable)| {
                scope.contains_key(name).then(|| immutable.contains(name))
            })
            .unwrap_or(false)
    }

    pub(super) fn is_loop_variable(&self, name: &str) -> bool {
        self.scopes
            .iter()
            .zip(&self.loop_scopes)
            .rev()
            .find_map(|(scope, loop_variables)| {
                scope
                    .contains_key(name)
                    .then(|| loop_variables.contains(name))
            })
            .unwrap_or(false)
    }

    pub(super) fn borrow_place(&self, expr: &Expr, span: Span) -> Result<BorrowPlace, Diagnostic> {
        fn collect_projections(
            expr: &Expr,
            projections: &mut Vec<BorrowProjection>,
        ) -> Option<String> {
            match expr {
                Expr::Variable(name, _, _) => Some(name.clone()),
                Expr::Field { value, name, .. } => {
                    let root = collect_projections(value, projections)?;
                    projections.push(BorrowProjection::Field(name.clone()));
                    Some(root)
                }
                Expr::Index { array, index, .. } => {
                    let root = collect_projections(array, projections)?;
                    projections.push(BorrowProjection::Index(constant_i64(index)));
                    Some(root)
                }
                _ => None,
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

        let mut projections = Vec::new();
        let Some(name) = collect_projections(expr, &mut projections) else {
            return Err(at(span, "borrowed place must start with a local binding"));
        };
        let Some((scope_index, _)) = self.lookup_local_with_scope(&name) else {
            return Err(at(span, "only local bindings can be borrowed"));
        };
        Ok(BorrowPlace::local(scope_index, name).with_projections(projections))
    }

    pub(super) fn direct_local_place_root(expr: &Expr) -> Option<&str> {
        match expr {
            Expr::Variable(name, _, _) => Some(name),
            Expr::Field { value, .. } => Self::direct_local_place_root(value),
            Expr::Index { array, .. } => Self::direct_local_place_root(array),
            _ => None,
        }
    }

    fn loan_candidates(&self, place: &BorrowPlace, kind: Option<BorrowKind>) -> Vec<usize> {
        self.loans
            .iter()
            .flatten()
            .filter(|loan| loan.place.overlaps(place))
            .filter(|loan| kind.is_none_or(|kind| loan.kind == kind))
            .map(|loan| loan.id)
            .collect()
    }

    pub(super) fn mutably_borrowed_candidates(&self, place: &BorrowPlace) -> Vec<usize> {
        self.loan_candidates(place, Some(BorrowKind::Mutable))
    }

    pub(super) fn borrowed_candidates(&self, place: &BorrowPlace) -> Vec<usize> {
        self.loan_candidates(place, None)
    }

    pub(super) fn shared_borrowed_candidates(&self, place: &BorrowPlace) -> Vec<usize> {
        self.loan_candidates(place, Some(BorrowKind::Shared))
    }

    pub(super) fn reject_mutably_borrowed_place(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let place = self.borrow_place(expr, span)?;
        let candidates = self.mutably_borrowed_candidates(&place);
        if !candidates.is_empty() {
            let name = place.root_name().to_owned();
            self.nll
                .record_conflict(span, ConflictKind::MutablePlaceAccess { name }, candidates);
        }
        Ok(())
    }

    pub(super) fn reject_borrowed_place(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let place = self.borrow_place(expr, span)?;
        let candidates = self.borrowed_candidates(&place);
        if !candidates.is_empty() {
            let name = place.root_name().to_owned();
            self.nll
                .record_conflict(span, ConflictKind::WritePlace { name }, candidates);
        }
        Ok(())
    }

    pub(super) fn reject_borrowed(&mut self, name: &str, span: Span) -> Result<(), Diagnostic> {
        let Some((scope_index, _)) = self.lookup_local_with_scope(name) else {
            return Ok(());
        };
        let place = BorrowPlace::local(scope_index, name);
        let mut candidates = self.mutably_borrowed_candidates(&place);
        candidates.extend(self.shared_borrowed_candidates(&place));
        if !candidates.is_empty() {
            self.nll.record_conflict(
                span,
                ConflictKind::WriteBinding {
                    name: name.to_owned(),
                },
                candidates,
            );
        }
        Ok(())
    }

    pub(super) fn reject_mutably_borrowed(
        &mut self,
        name: &str,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some((scope_index, _)) = self.lookup_local_with_scope(name) else {
            return Ok(());
        };
        let place = BorrowPlace::local(scope_index, name);
        let candidates = self.mutably_borrowed_candidates(&place);
        if !candidates.is_empty() {
            self.nll.record_conflict(
                span,
                ConflictKind::MutablePlaceAccess {
                    name: name.to_owned(),
                },
                candidates,
            );
        }
        Ok(())
    }

    pub(super) fn place_is_mutable(&mut self, expr: &Expr) -> Result<bool, Diagnostic> {
        match expr {
            Expr::Unary {
                op: UnaryOp::Dereference,
                value,
                span,
            } => match self.check_expr_no_place_move(value, false)? {
                ValueType::MutableReference(_) => Ok(true),
                ValueType::Reference(_) => Ok(false),
                ValueType::RawPointer(index) => Ok(self.raw_pointer_types[index].1),
                other => Err(at(
                    *span,
                    format!("cannot dereference {}", self.type_name(other)),
                )),
            },
            Expr::Field { value, .. } => self.place_is_mutable(value),
            Expr::Index { array, .. } => self.place_is_mutable(array),
            _ => Ok(false),
        }
    }

    pub(super) fn contains_raw_pointer(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        if matches!(ty, ValueType::RawPointer(_)) {
            return Ok(true);
        }
        if !visited.insert(ty) {
            return Ok(false);
        }
        match ty {
            ValueType::Array(index) => self
                .contains_raw_pointer(ValueType::from(self.array_shapes[index].element), visited),
            ValueType::Vector(index) => self
                .contains_raw_pointer(ValueType::from(self.vector_shapes[index].element), visited),
            ValueType::Tuple(index) => {
                for element in self.tuple_shapes[index].clone() {
                    if self.contains_raw_pointer(element, visited)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            ValueType::Struct(index) => {
                for field in self.structs[index].fields.clone() {
                    let field_type = self.resolve_type(&field.ty, field.span)?;
                    if self.contains_raw_pointer(field_type, visited)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            ValueType::Enum(index) => {
                for variant in self.enums[index].variants.clone() {
                    for payload in variant.payload {
                        let field_type = self.resolve_type(&payload, variant.span)?;
                        if self.contains_raw_pointer(field_type, visited)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
            ValueType::RawPointer(_) => Ok(true),
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit
            | ValueType::Function(_)
            | ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::Weak(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_) => Ok(false),
        }
    }

    pub(super) fn thread_type_is_supported(&mut self, ty: ValueType) -> Result<bool, Diagnostic> {
        let mut visited = crate::collections::HashSet::default();
        self.thread_type_is_supported_inner(ty, &mut visited)
    }

    fn thread_type_is_supported_inner(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        if let ValueType::Struct(index) = ty {
            let name = &self.structs[index].name;
            if name == "std::thread::Thread"
                || name.starts_with("std::thread::Thread::<")
                || name == "std::sync::Mutex"
            {
                return Ok(true);
            }
        }
        if !visited.insert(ty) {
            return Ok(true);
        }
        match ty {
            ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::RawPointer(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_)
            | ValueType::Function(_) => Ok(false),
            ValueType::Array(index) => self.thread_type_is_supported_inner(
                ValueType::from(self.array_shapes[index].element),
                visited,
            ),
            ValueType::Vector(index) => self.thread_type_is_supported_inner(
                ValueType::from(self.vector_shapes[index].element),
                visited,
            ),
            ValueType::Tuple(index) => {
                for element in self.tuple_shapes[index].clone() {
                    if !self.thread_type_is_supported_inner(element, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueType::Struct(index) => {
                for field in self.structs[index].fields.clone() {
                    let field = self.resolve_type(&field.ty, field.span)?;
                    if !self.thread_type_is_supported_inner(field, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueType::Enum(index) => {
                for variant in self.enums[index].variants.clone() {
                    for payload in variant.payload {
                        let payload = self.resolve_type(&payload, variant.span)?;
                        if !self.thread_type_is_supported_inner(payload, visited)? {
                            return Ok(false);
                        }
                    }
                }
                Ok(true)
            }
            ValueType::Weak(index) => {
                self.thread_type_is_supported_inner(self.weak_types[index], visited)
            }
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit => Ok(true),
        }
    }

    pub(super) fn is_thread_handle(&self, ty: ValueType) -> bool {
        let ValueType::Struct(index) = ty else {
            return false;
        };
        let name = &self.structs[index].name;
        name == "std::thread::Thread" || name.starts_with("std::thread::Thread::<")
    }

    pub(super) fn is_sync_mutex(&self, ty: ValueType) -> bool {
        let ValueType::Struct(index) = ty else {
            return false;
        };
        self.structs[index].name == "std::sync::Mutex"
    }

    pub(super) fn type_from_value(&self, ty: ValueType) -> Type {
        match ty {
            ValueType::I64 => Type::I64,
            ValueType::F32 => Type::F32,
            ValueType::F64 => Type::F64,
            ValueType::Bool => Type::Bool,
            ValueType::Str => Type::Str,
            ValueType::Unit => Type::Unit,
            ValueType::Array(index) => {
                let shape = self.array_shapes[index];
                Type::Array(
                    Box::new(self.type_from_element(shape.element)),
                    shape.length,
                )
            }
            ValueType::Vector(index) => Type::Vector(Box::new(
                self.type_from_element(self.vector_shapes[index].element),
            )),
            ValueType::Reference(index) => Type::Reference(
                Box::new(self.type_from_value(self.reference_types[index])),
                None,
            ),
            ValueType::MutableReference(index) => Type::MutableReference(
                Box::new(self.type_from_value(self.mutable_reference_types[index])),
                None,
            ),
            ValueType::Weak(index) => {
                Type::Weak(Box::new(self.type_from_value(self.weak_types[index])))
            }
            ValueType::Future(index) => {
                Type::Future(Box::new(self.type_from_value(self.future_types[index])))
            }
            ValueType::NativeTask(index) => Type::NativeTask(Box::new(
                self.type_from_value(self.native_task_types[index]),
            )),
            ValueType::RawPointer(index) => {
                let (target, mutable) = self.raw_pointer_types[index];
                Type::RawPointer(Box::new(self.type_from_value(target)), mutable)
            }
            ValueType::Tuple(index) => Type::Tuple(
                self.tuple_shapes[index]
                    .iter()
                    .map(|element| self.type_from_value(*element))
                    .collect(),
            ),
            ValueType::Function(index) => {
                let shape = &self.function_shapes[index];
                Type::Function(
                    shape
                        .params
                        .iter()
                        .map(|ty| self.type_from_value(*ty))
                        .collect(),
                    Box::new(self.type_from_value(shape.return_type)),
                )
            }
            ValueType::Enum(index) => Type::Named(self.enums[index].name.clone()),
            ValueType::Struct(index) => Type::Named(self.structs[index].name.clone()),
        }
    }

    fn type_from_element(&self, element: ArrayElementType) -> Type {
        match element {
            ArrayElementType::I64 => Type::I64,
            ArrayElementType::F32 => Type::F32,
            ArrayElementType::F64 => Type::F64,
            ArrayElementType::Bool => Type::Bool,
            ArrayElementType::Str => Type::Str,
            ArrayElementType::Enum(index) => Type::Named(self.enums[index].name.clone()),
            ArrayElementType::Struct(index) => Type::Named(self.structs[index].name.clone()),
            ArrayElementType::Array(index) => self.type_from_value(ValueType::Array(index)),
            ArrayElementType::Vector(index) => self.type_from_value(ValueType::Vector(index)),
            ArrayElementType::Tuple(index) => self.type_from_value(ValueType::Tuple(index)),
            ArrayElementType::Function(index) => self.type_from_value(ValueType::Function(index)),
            ArrayElementType::Reference(index) => self.type_from_value(ValueType::Reference(index)),
            ArrayElementType::MutableReference(index) => {
                self.type_from_value(ValueType::MutableReference(index))
            }
            ArrayElementType::Weak(index) => self.type_from_value(ValueType::Weak(index)),
            ArrayElementType::Future(index) => self.type_from_value(ValueType::Future(index)),
            ArrayElementType::NativeTask(index) => {
                self.type_from_value(ValueType::NativeTask(index))
            }
            ArrayElementType::RawPointer(index) => {
                let (target, mutable) = self.raw_pointer_types[index];
                Type::RawPointer(Box::new(self.type_from_value(target)), mutable)
            }
        }
    }

    pub(super) fn global_type_is_static(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        if !visited.insert(ty) {
            return Ok(true);
        }
        match ty {
            ValueType::Reference(index) => {
                self.global_type_is_static(self.reference_types[index], visited)
            }
            ValueType::Unit
            | ValueType::Vector(_)
            | ValueType::Function(_)
            | ValueType::MutableReference(_)
            | ValueType::Weak(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_) => Ok(false),
            ValueType::RawPointer(_) => Ok(false),
            ValueType::Array(index) => {
                self.global_element_is_static(self.array_shapes[index].element, visited)
            }
            ValueType::Tuple(index) => {
                let elements = self.tuple_shapes[index].clone();
                for element in elements {
                    if !self.global_type_is_static(element, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueType::Struct(index) => {
                let fields = self.structs[index].fields.clone();
                for field in fields {
                    let field_type = self.resolve_type(&field.ty, field.span)?;
                    if !self.global_type_is_static(field_type, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueType::Enum(index) => {
                let variants = self.enums[index].variants.clone();
                for variant in variants {
                    for field in variant.payload {
                        let field_type = self.resolve_type(&field, variant.span)?;
                        if !self.global_type_is_static(field_type, visited)? {
                            return Ok(false);
                        }
                    }
                }
                Ok(true)
            }
            ValueType::I64 | ValueType::F32 | ValueType::F64 | ValueType::Bool | ValueType::Str => {
                Ok(true)
            }
        }
    }

    fn global_element_is_static(
        &mut self,
        element: ArrayElementType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        self.global_type_is_static(ValueType::from(element), visited)
    }
}

pub(super) fn span_of_expr(expr: &Expr) -> Span {
    match expr {
        Expr::Integer(_, span)
        | Expr::Float32(_, span)
        | Expr::Float(_, span)
        | Expr::Variable(_, span, _)
        | Expr::Call { span, .. }
        | Expr::TraitCall { span, .. }
        | Expr::CallValue { span, .. }
        | Expr::Lambda { span, .. }
        | Expr::Unary { span, .. }
        | Expr::Binary { span, .. }
        | Expr::Array(_, span)
        | Expr::Tuple(_, span)
        | Expr::Index { span, .. }
        | Expr::Field { span, .. }
        | Expr::Struct { span, .. }
        | Expr::If { span, .. }
        | Expr::Match { span, .. }
        | Expr::Await { span, .. }
        | Expr::Try { span, .. }
        | Expr::Loop { span, .. }
        | Expr::Variant { span, .. } => *span,
        Expr::Null { span, .. }
        | Expr::Bool(_, span)
        | Expr::String(_, span)
        | Expr::Unit(span) => *span,
    }
}

pub(super) fn assignment_root(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Variable(name, _, _) => Some(name),
        Expr::Field { value, .. } => assignment_root(value),
        Expr::Index { array, .. } => assignment_root(array),
        Expr::Unary {
            op: UnaryOp::Dereference,
            value,
            ..
        } => assignment_root(value),
        _ => None,
    }
}

pub(super) fn at(span: Span, message: impl std::fmt::Display) -> Diagnostic {
    Diagnostic::at(span.into(), message.to_string())
}

impl From<ArrayElementType> for ValueType {
    fn from(element: ArrayElementType) -> Self {
        match element {
            ArrayElementType::I64 => Self::I64,
            ArrayElementType::F32 => Self::F32,
            ArrayElementType::F64 => Self::F64,
            ArrayElementType::Bool => Self::Bool,
            ArrayElementType::Str => Self::Str,
            ArrayElementType::Enum(index) => Self::Enum(index),
            ArrayElementType::Struct(index) => Self::Struct(index),
            ArrayElementType::Array(index) => Self::Array(index),
            ArrayElementType::Vector(index) => Self::Vector(index),
            ArrayElementType::Tuple(index) => Self::Tuple(index),
            ArrayElementType::Function(index) => Self::Function(index),
            ArrayElementType::Reference(index) => Self::Reference(index),
            ArrayElementType::MutableReference(index) => Self::MutableReference(index),
            ArrayElementType::Weak(index) => Self::Weak(index),
            ArrayElementType::Future(index) => Self::Future(index),
            ArrayElementType::NativeTask(index) => Self::NativeTask(index),
            ArrayElementType::RawPointer(index) => Self::RawPointer(index),
        }
    }
}

#[cfg(test)]
mod projected_origin_tests {
    use super::*;

    fn count_provenance_nodes(origin: &ReferenceProvenance) -> usize {
        1 + origin
            .components
            .as_ref()
            .map(|components| {
                components
                    .values()
                    .map(count_provenance_nodes)
                    .sum::<usize>()
            })
            .unwrap_or(0)
    }

    #[test]
    fn single_dereference_unwraps_only_one_reference_layer() {
        let mut checker = Checker::new();
        let span = Span {
            line: 1,
            column: 1,
            end_column: 1,
            file: None,
        };
        checker.structs.push(crate::ast::StructDecl {
            name: "Inner".to_owned(),
            generic_params: Vec::new(),
            lifetime_params: vec!["c".to_owned()],
            fields: vec![crate::ast::StructField {
                name: "r".to_owned(),
                ty: Type::Reference(Box::new(Type::I64), Some("c".to_owned())),
                span,
            }],
            span,
            is_public: true,
            module: String::new(),
        });
        checker.struct_ids.insert("Inner".to_owned(), 0);
        checker.callable_lifetimes = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        checker.parameter_types = vec![Type::Reference(
            Box::new(Type::Reference(
                Box::new(Type::Applied(
                    "Inner".to_owned(),
                    vec![Type::Lifetime("c".to_owned())],
                )),
                Some("b".to_owned()),
            )),
            Some("a".to_owned()),
        )];
        let source = ReferenceSource::Parameter {
            index: 0,
            lifetime: Some("a".to_owned()),
            place: BorrowPlace::parameter(0, 0),
            loans: vec![0],
        };
        let origin = checker
            .projected_parameter_origin(&source, &[], true, span)
            .expect("single dereference origin");
        assert!(origin.components.is_none());
        assert_eq!(
            origin.sources,
            vec![ReferenceSource::Parameter {
                index: 0,
                lifetime: Some("b".to_owned()),
                place: BorrowPlace::parameter(0, 0),
                loans: vec![0],
            }]
        );
    }

    #[test]
    fn component_budget_collapses_deep_nested_arrays_to_flat_origins() {
        let mut checker = Checker::new();
        let span = Span {
            line: 1,
            column: 1,
            end_column: 1,
            file: None,
        };
        checker.callable_lifetimes = vec!["a".to_owned(), "b".to_owned()];
        let leaf = Type::Reference(Box::new(Type::I64), Some("b".to_owned()));
        let big_2d = Type::Array(Box::new(Type::Array(Box::new(leaf.clone()), 1024)), 1024);
        checker.parameter_types = vec![Type::Reference(Box::new(big_2d), Some("a".to_owned()))];
        let source = ReferenceSource::Parameter {
            index: 0,
            lifetime: Some("a".to_owned()),
            place: BorrowPlace::parameter(0, 0),
            loans: vec![0],
        };
        let origin = checker
            .projected_parameter_origin(&source, &[], true, span)
            .expect("bounded 2d array origin");
        assert!(count_provenance_nodes(&origin) <= MAX_PARAMETER_COMPONENT_NODES);
        assert!(origin.components.is_none());
        assert_eq!(
            origin.sources,
            vec![ReferenceSource::Parameter {
                index: 0,
                lifetime: Some("b".to_owned()),
                place: BorrowPlace::parameter(0, 0),
                loans: vec![0],
            }]
        );

        let deep_3d = Type::Array(
            Box::new(Type::Array(Box::new(Type::Array(Box::new(leaf), 16)), 16)),
            16,
        );
        checker.parameter_types = vec![Type::Reference(Box::new(deep_3d), Some("a".to_owned()))];
        let origin_3d = checker
            .projected_parameter_origin(&source, &[], true, span)
            .expect("bounded 3d array origin");
        assert!(count_provenance_nodes(&origin_3d) <= MAX_PARAMETER_COMPONENT_NODES * 2);
        let projected = origin_3d
            .project(&OriginComponent::Element(15))
            .project(&OriginComponent::Element(15))
            .project(&OriginComponent::Element(15));
        assert_eq!(projected.sources.len(), 1);
        match &projected.sources[0] {
            ReferenceSource::Parameter { lifetime, .. } => {
                assert_eq!(lifetime.as_deref(), Some("b"));
            }
            other => panic!("expected parameter source, got {other:?}"),
        }
    }
}
