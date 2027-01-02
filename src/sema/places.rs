use super::nll::ConflictKind;
use super::*;

impl Checker {
    pub(super) fn check_local_place_read(
        &mut self,
        expr: &Expr,
    ) -> Result<Option<ValueType>, Diagnostic> {
        let Some(root) = Self::direct_local_place_root(expr) else {
            return Ok(None);
        };
        let Some((_, root_type)) = self.lookup_local_with_scope(root) else {
            return Ok(None);
        };
        self.record_capture_use(root, span_of_expr(expr))?;
        self.nll_record_local_use(root);
        let ty = self.check_place(expr, root_type)?;
        self.ensure_place_available(expr, span_of_expr(expr))?;
        if (self.type_has_references(ty)?
            || self.type_contains_function(ty)?
            || self.type_contains_future(ty)?)
            && let Some(origin) = self.local_place_origin(expr)?
        {
            self.expression_reference_origins.insert(
                {
                    let span = span_of_expr(expr);
                    (span.file, span.line, span.column)
                },
                origin,
            );
        }
        self.reject_mutably_borrowed_place(expr, span_of_expr(expr))?;
        Ok(Some(ty))
    }

    fn local_place_origin(
        &mut self,
        expr: &Expr,
    ) -> Result<Option<ReferenceProvenance>, Diagnostic> {
        match expr {
            Expr::Field { value, name, .. } => Ok(self
                .local_place_origin(value)?
                .map(|origin| origin.project(&OriginComponent::Field(name.clone())))),
            Expr::Index { array, index, .. } => Ok(self.local_place_origin(array)?.map(|origin| {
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
            })),
            _ => self.reference_origin(expr),
        }
    }

    pub(super) fn check_expr_expected(
        &mut self,
        expr: &Expr,
        expected: ValueType,
    ) -> Result<ValueType, Diagnostic> {
        let needs_context = match (expr, expected) {
            (Expr::Array(elements, _), ValueType::Array(index)) => {
                elements.is_empty()
                    || matches!(
                        self.array_shapes[index].element,
                        ArrayElementType::Array(_)
                            | ArrayElementType::Vector(_)
                            | ArrayElementType::Tuple(_)
                            | ArrayElementType::Function(_)
                    )
            }
            (Expr::Tuple(elements, _), ValueType::Tuple(_)) => !elements.is_empty(),
            (Expr::Call { name, args, .. }, ValueType::Vector(_)) => {
                name == "vec_new" && args.is_empty() && self.lookup_local(name).is_none()
            }
            _ => false,
        };
        if needs_context {
            self.check_expr_with_type(expr, expected)
        } else {
            self.check_expr(expr, false)
        }
    }

    pub(super) fn check_expr_with_type(
        &mut self,
        expr: &Expr,
        expected: ValueType,
    ) -> Result<ValueType, Diagnostic> {
        let ty = self.check_expr_with_type_inner(expr, expected)?;
        self.checked_expression_types.insert(expr, ty);
        Ok(ty)
    }

    fn check_expr_with_type_inner(
        &mut self,
        expr: &Expr,
        expected: ValueType,
    ) -> Result<ValueType, Diagnostic> {
        if let (Expr::Tuple(elements, span), ValueType::Tuple(tuple_id)) = (expr, expected) {
            let expected_elements = self.tuple_shapes[tuple_id].clone();
            if elements.len() != expected_elements.len() {
                return Err(at(
                    *span,
                    format!(
                        "tuple expression has {} element(s), expected {}",
                        elements.len(),
                        expected_elements.len()
                    ),
                ));
            }
            for (element, expected_element) in elements.iter().zip(expected_elements) {
                let previous_borrow_permission = self.allow_mutable_borrow_initializer;
                self.allow_mutable_borrow_initializer = true;
                let checked = self.check_expr_expected(element, expected_element);
                self.allow_mutable_borrow_initializer = previous_borrow_permission;
                let actual = checked?;
                self.expect_type(
                    actual,
                    expected_element,
                    span_of_expr(element),
                    "tuple element",
                )?;
                self.consume_plain_reference_for_storage(element, actual, span_of_expr(element))?;
            }
            let component_exprs: Vec<&Expr> = elements.iter().collect();
            self.reject_overlapping_checked_components(&component_exprs)?;
            return Ok(expected);
        }
        if let (
            Expr::Call {
                name, args, span, ..
            },
            ValueType::Vector(index),
        ) = (expr, expected)
            && name == "vec_new"
            && self.lookup_local(name).is_none()
        {
            if !args.is_empty() {
                return Err(at(
                    *span,
                    format!(
                        "function `vec_new` expects 0 argument(s), got {}",
                        args.len()
                    ),
                ));
            }
            let _ = index;
            return Ok(expected);
        }
        let Expr::Array(elements, span) = expr else {
            return self.check_expr(expr, false);
        };
        let ValueType::Array(array_id) = expected else {
            return self.check_expr(expr, false);
        };
        let shape = self.array_shapes[array_id];
        if elements.is_empty() {
            if shape.length != 0 {
                return Err(at(*span, "empty array literal must have array length 0"));
            }
            return Ok(expected);
        }
        if elements.len() != shape.length as usize {
            return Err(at(
                *span,
                format!(
                    "array literal has length {}, expected {}",
                    elements.len(),
                    shape.length
                ),
            ));
        }
        let element_type = ValueType::from(shape.element);
        for element in elements {
            let previous_borrow_permission = self.allow_mutable_borrow_initializer;
            self.allow_mutable_borrow_initializer = true;
            let checked = if matches!(
                shape.element,
                ArrayElementType::Array(_)
                    | ArrayElementType::Vector(_)
                    | ArrayElementType::Tuple(_)
            ) || matches!(element, Expr::Array(children, _) if children.is_empty())
            {
                self.check_expr_with_type(element, element_type)
            } else {
                self.check_expr(element, false)
            };
            self.allow_mutable_borrow_initializer = previous_borrow_permission;
            let actual = checked?;
            self.expect_type(actual, element_type, span_of_expr(element), "array element")?;
            self.consume_plain_reference_for_storage(element, actual, span_of_expr(element))?;
        }
        let component_exprs: Vec<&Expr> = elements.iter().collect();
        self.reject_overlapping_checked_components(&component_exprs)?;
        Ok(expected)
    }

    pub(super) fn check_place(
        &mut self,
        expr: &Expr,
        ty: ValueType,
    ) -> Result<ValueType, Diagnostic> {
        match expr {
            Expr::Variable(_, _, _) => Ok(ty),
            Expr::Unary {
                op: UnaryOp::Dereference,
                value,
                span,
            } => match self.check_expr_no_place_move(value, false)? {
                ValueType::Reference(index) => Ok(self.reference_types[index]),
                ValueType::MutableReference(index) => Ok(self.mutable_reference_types[index]),
                ValueType::RawPointer(index) => Ok(self.raw_pointer_types[index].0),
                other => Err(at(
                    *span,
                    format!("cannot dereference {}", self.type_name(other)),
                )),
            },
            Expr::Field { value, name, span } => {
                let ty = self.check_place(value, ty)?;
                let ValueType::Struct(struct_id) = ty else {
                    if let Expr::Variable(name, _, _) = value.as_ref() {
                        return Err(at(*span, format!("`{name}` is not a struct")));
                    }
                    return Err(at(*span, "field access requires a struct value"));
                };
                self.reject_opaque_std_struct(&self.structs[struct_id], *span)?;
                if self.structs[struct_id].module != self.module_context
                    && !self.structs[struct_id].is_public
                {
                    return Err(at(
                        *span,
                        format!("struct `{}` is private", self.structs[struct_id].name),
                    ));
                }
                let field = self.structs[struct_id]
                    .fields
                    .iter()
                    .find(|field| field.name == *name)
                    .ok_or_else(|| {
                        at(
                            *span,
                            format!(
                                "struct `{}` has no field `{name}`",
                                self.structs[struct_id].name
                            ),
                        )
                    })?;
                let field_type = field.ty.clone();
                let field_span = field.span;
                self.resolve_type(&field_type, field_span)
            }
            Expr::Index { array, index, span } => {
                if let Expr::Unary {
                    op: UnaryOp::Dereference,
                    ..
                } = array.as_ref()
                {
                    let array_type = self.check_place(array, ty)?;
                    let index_type = self.check_expr(index, false)?;
                    self.expect_type(
                        index_type,
                        ValueType::I64,
                        span_of_expr(index),
                        "array index",
                    )?;
                    return match array_type {
                        ValueType::Array(index) => {
                            Ok(ValueType::from(self.array_shapes[index].element))
                        }
                        ValueType::Vector(index) => {
                            Ok(ValueType::from(self.vector_shapes[index].element))
                        }
                        _ => Err(at(*span, "indexing requires an array (or vector)")),
                    };
                }
                let ty = self.check_place(array, ty)?;
                let index_type = self.check_expr(index, false)?;
                self.expect_type(
                    index_type,
                    ValueType::I64,
                    span_of_expr(index),
                    "array index",
                )?;
                match ty {
                    ValueType::Array(index) => {
                        let element = self.array_shapes[index].element;
                        Ok(ValueType::from(element))
                    }
                    ValueType::Vector(index) => {
                        Ok(ValueType::from(self.vector_shapes[index].element))
                    }
                    _ => Err(at(*span, "indexing requires an array (or vector)")),
                }
            }
            _ => Err(at(
                span_of_expr(expr),
                "assignment target must be a local variable, field, or array element",
            )),
        }
    }

    pub(super) fn check_raw_pointer_place(
        &mut self,
        expr: &Expr,
        span: Span,
        mutable: bool,
    ) -> Result<ValueType, Diagnostic> {
        let root = Self::direct_local_place_root(expr).ok_or_else(|| {
            at(
                span,
                "raw address-taking requires a named local or global variable",
            )
        })?;
        let local_root = self.lookup_local_with_scope(root);
        let root_type = if let Some((scope_index, ty)) = local_root {
            if self
                .lambda_scope_boundaries
                .last()
                .is_some_and(|boundary| scope_index < *boundary)
            {
                return Err(at(
                    span,
                    format!("closures cannot take the raw address of enclosing local `{root}`"),
                ));
            }
            ty
        } else if let Some(global) = self.find_global_name(root) {
            let declaration = self.global_declarations[&global].clone();
            if declaration.module != self.module_context && !declaration.is_public {
                return Err(at(span, format!("global `{root}` is private")));
            }
            self.check_global(&global, span)?
        } else {
            return Err(at(span, format!("undefined variable `{root}`")));
        };
        if local_root.is_some() {
            self.reject_mutably_borrowed_place(expr, span)?;
        }
        if mutable {
            // Vector elements remain mutable through a `const` handle, matching
            // ordinary indexed assignment.
            if !self.place_crosses_vector(expr, root_type)?
                && ((local_root.is_some()
                    && (self.is_immutable_binding(root) || self.is_loop_variable(root)))
                    || (local_root.is_none()
                        && self
                            .find_global_name(root)
                            .is_some_and(|global| !self.global_declarations[&global].mutable)))
            {
                return Err(at(
                    span,
                    if local_root.is_some() {
                        "cannot take a mutable raw pointer to an immutable binding"
                    } else {
                        "cannot take a mutable raw pointer to an immutable global"
                    },
                ));
            }
            if local_root.is_some() {
                if matches!(expr, Expr::Variable(..))
                    && let Some((scope, _)) = local_root
                    && let Some(origin) = self.reference_origins.get_mut(&(scope, root.to_owned()))
                {
                    origin.vector_site = None;
                }
                let borrow_place = self.borrow_place(expr, span)?;
                let candidates = self.shared_borrowed_candidates(&borrow_place);
                if !candidates.is_empty() {
                    self.nll.record_conflict(
                        span,
                        ConflictKind::RawMutableAddress {
                            name: root.to_owned(),
                        },
                        candidates,
                    );
                }
            }
        }
        let place_type = self.check_place(expr, root_type)?;
        if matches!(
            place_type,
            ValueType::Reference(_) | ValueType::MutableReference(_)
        ) {
            return Err(at(span, "raw pointers cannot target safe references"));
        }
        Ok(place_type)
    }

    pub(super) fn place_crosses_vector(
        &mut self,
        expr: &Expr,
        ty: ValueType,
    ) -> Result<bool, Diagnostic> {
        match expr {
            Expr::Variable(_, _, _) => Ok(false),
            Expr::Field { value, .. } => self.place_crosses_vector(value, ty),
            Expr::Index { array, .. } => {
                let base_type = self.check_place(array, ty)?;
                match base_type {
                    ValueType::Vector(_) => Ok(true),
                    ValueType::Array(_) => self.place_crosses_vector(array, ty),
                    _ => Ok(false),
                }
            }
            _ => Ok(false),
        }
    }
}
