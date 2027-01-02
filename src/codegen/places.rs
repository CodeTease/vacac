use super::*;

/// Write access granted by the first pointer dereferenced along a place path.
#[derive(Clone, Copy)]
enum DerefMutability {
    Mutable,
    SharedReference,
    Immutable,
}

/// An address recipe whose selectors have already been evaluated. Vector data
/// pointers are reloaded when the plan is applied, so an assignment's right-hand
/// side can grow a vector without leaving the store pointed at freed storage.
struct PlacePlan<'ctx> {
    root_pointer: PointerValue<'ctx>,
    root_type: ValueType,
    steps: Vec<PlaceStep<'ctx>>,
    final_type: ValueType,
    mutability: Option<DerefMutability>,
}

enum PlaceStep<'ctx> {
    Deref {
        pointer: PointerValue<'ctx>,
        ty: ValueType,
    },
    Field {
        struct_id: usize,
        field_index: u32,
    },
    Array {
        array_id: usize,
        index: IntValue<'ctx>,
    },
    /// The vector handle captured when the step was planned, before later
    /// selectors and the assignment's right-hand side ran. Applying the plan
    /// re-checks the index against the handle's live length instead of
    /// re-loading the handle from the slot, so a right-hand side that rebinds
    /// the owning local still stores through the vector the target resolved
    /// to, while a clear or reallocation is still re-checked through the
    /// handle's current header.
    Vector {
        handle: PointerValue<'ctx>,
        index: IntValue<'ctx>,
        element_type: ValueType,
    },
}

impl<'ctx> Codegen<'ctx> {
    /// Evaluate place selectors once, then re-derive and load the final address
    /// under the managed-data guard. This closes the vector-growth window
    /// between planning and reading without repeating selector side effects.
    pub(super) fn emit_place_value(
        &mut self,
        expr: &Expr,
        root_name: &str,
        root_pointer: PointerValue<'ctx>,
        root_type: ValueType,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let (_, ty, steps, _) = self.plan_place_path(expr, root_name, root_pointer, root_type)?;
        self.emit_managed_data_lock()?;
        let (pointer, loaded_type, _) = self.apply_place_steps(root_pointer, root_type, &steps)?;
        if loaded_type != ty {
            return Err("indexed place type changed while deriving its value".into());
        }
        let value = self
            .builder
            .build_load(
                self.llvm_type(ty).ok_or("indexed place has no LLVM type")?,
                pointer,
                "array.place",
            )
            .map_err(|error| error.to_string())?;
        self.emit_managed_data_unlock()?;
        Ok(TypedValue {
            value: Some(value),
            ty,
        })
    }

    pub(super) fn emit_place_pointer(
        &mut self,
        expr: &Expr,
        root_name: &str,
        root_pointer: PointerValue<'ctx>,
        root_type: ValueType,
    ) -> Result<(PointerValue<'ctx>, ValueType), Diagnostic> {
        let (pointer, ty, _steps, _mutability) =
            self.plan_place_path(expr, root_name, root_pointer, root_type)?;
        Ok((pointer, ty))
    }

    /// Lower a place rooted at a dereference, such as `(*r).left[0]`. The
    /// synthetic root is never consulted because the path reaches a `Deref`
    /// step before any variable lookup.
    pub(super) fn emit_reborrow_place_pointer(
        &mut self,
        expr: &Expr,
    ) -> Result<(PointerValue<'ctx>, ValueType), Diagnostic> {
        if !codegen_place_rooted_at_dereference(expr) {
            return Err(Diagnostic::at(
                codegen_span_of_expr(expr).into(),
                "reborrow must start with a dereference",
            ));
        }
        let placeholder = self.context.ptr_type(AddressSpace::default()).const_null();
        let (pointer, ty, _steps, _mutability) =
            self.plan_place_path(expr, "", placeholder, ValueType::Unit)?;
        Ok((pointer, ty))
    }

    fn plan_place_path(
        &mut self,
        expr: &Expr,
        root_name: &str,
        root_pointer: PointerValue<'ctx>,
        root_type: ValueType,
    ) -> Result<
        (
            PointerValue<'ctx>,
            ValueType,
            Vec<PlaceStep<'ctx>>,
            Option<DerefMutability>,
        ),
        Diagnostic,
    > {
        match expr {
            Expr::Variable(name, _, _) if name == root_name => {
                Ok((root_pointer, root_type, Vec::new(), None))
            }
            Expr::Unary {
                op: UnaryOp::Dereference,
                value,
                span,
            } => {
                let pointer_value = self.emit_expression(value)?;
                let (target_type, mutability) = match pointer_value.ty {
                    ValueType::MutableReference(index) => (
                        self.mutable_reference_types[index],
                        DerefMutability::Mutable,
                    ),
                    ValueType::Reference(index) => (
                        self.reference_types[index],
                        DerefMutability::SharedReference,
                    ),
                    ValueType::RawPointer(index) => {
                        let (target_type, mutable) = self.raw_pointer_types[index];
                        let mutability = if mutable {
                            DerefMutability::Mutable
                        } else {
                            DerefMutability::Immutable
                        };
                        (target_type, mutability)
                    }
                    other => {
                        return Err(Diagnostic::at(
                            span.into(),
                            format!("cannot dereference {}", self.type_name(other)),
                        ));
                    }
                };
                let pointer = pointer_value
                    .value
                    .ok_or("dereference pointer has no value")?
                    .into_pointer_value();
                Ok((
                    pointer,
                    target_type,
                    vec![PlaceStep::Deref {
                        pointer,
                        ty: target_type,
                    }],
                    Some(mutability),
                ))
            }
            Expr::Field { value, name, span } => {
                let (base_pointer, base_type, mut steps, mutability) =
                    self.plan_place_path(value, root_name, root_pointer, root_type)?;
                let ValueType::Struct(struct_id) = base_type else {
                    return Err(Diagnostic::at(
                        span.into(),
                        "field access requires a struct value".to_string(),
                    ));
                };
                if is_std_opaque_struct(&self.structs[struct_id].name)
                    && self.structs[struct_id].module != self.module_context
                {
                    return Err(Diagnostic::at(
                        span.into(),
                        format!(
                            "the fields of `{}` are private to the standard library",
                            self.structs[struct_id].name
                        ),
                    ));
                }
                let (owner, public) = self
                    .struct_visibility
                    .get(&self.structs[struct_id].name)
                    .cloned()
                    .unwrap_or_default();
                if owner != self.module_context && !public {
                    return Err(Diagnostic::at(
                        span.into(),
                        format!("struct `{}` is private", self.structs[struct_id].name),
                    ));
                }
                let field_index = self.structs[struct_id]
                    .fields
                    .iter()
                    .position(|field| field.name == *name)
                    .ok_or_else(|| {
                        Diagnostic::at(
                            span.into(),
                            format!(
                                "struct `{}` has no field `{name}`",
                                self.structs[struct_id].name
                            ),
                        )
                    })?;
                let field = &self.structs[struct_id].fields[field_index];
                let field_declaration_type = field.ty.clone();
                let field_span = field.span;
                let field_type = self.resolve_type(&field_declaration_type, field_span)?;
                let field_pointer = self
                    .builder
                    .build_struct_gep(
                        self.struct_types[struct_id],
                        base_pointer,
                        field_index as u32,
                        "struct.field.ptr",
                    )
                    .map_err(|error| error.to_string())?;
                steps.push(PlaceStep::Field {
                    struct_id,
                    field_index: field_index as u32,
                });
                Ok((field_pointer, field_type, steps, mutability))
            }
            Expr::Index { array, index, span } => {
                let (array_pointer, array_type, mut steps, mutability) =
                    self.plan_place_path(array, root_name, root_pointer, root_type)?;
                if let ValueType::Vector(vector_id) = array_type {
                    // Load the vector handle before the index expression runs:
                    // evaluating the index can rebind the local that owns this
                    // slot, and the access must use the vector value present
                    // when the array operand was evaluated.
                    self.emit_managed_data_lock()?;
                    let array_pointer =
                        self.refresh_place_base(array_pointer, root_pointer, root_type, &steps)?;
                    let handle = self
                        .builder
                        .build_load(
                            self.context.ptr_type(AddressSpace::default()),
                            array_pointer,
                            "vec.handle",
                        )
                        .map_err(|error| error.to_string())?
                        .into_pointer_value();
                    // A later selector or the RHS can allocate and detach
                    // this handle before the place plan is applied again.
                    self.root_value(&TypedValue {
                        value: Some(handle.into()),
                        ty: array_type,
                    })?;
                    self.emit_managed_data_unlock()?;
                    let index_value = self.emit_expression(index)?;
                    let index_value = self.expect_i64(index_value, "vector index", *span)?;
                    self.emit_managed_data_lock()?;
                    let header_type = self.context.struct_type(
                        &[
                            self.context.ptr_type(AddressSpace::default()).into(),
                            self.i64_type().into(),
                            self.i64_type().into(),
                        ],
                        false,
                    );
                    let len_ptr = self
                        .builder
                        .build_struct_gep(header_type, handle, 1, "vec.length.ptr")
                        .map_err(|error| error.to_string())?;
                    let length = self
                        .builder
                        .build_load(self.i64_type(), len_ptr, "vec.length")
                        .map_err(|error| error.to_string())?
                        .into_int_value();
                    self.emit_dynamic_bounds_check(index_value, length)?;
                    let element_type = ValueType::from(self.vector_shapes[vector_id].element);
                    let element_pointer =
                        self.vector_element_pointer(handle, index_value, element_type)?;
                    self.emit_managed_data_unlock()?;
                    steps.push(PlaceStep::Vector {
                        handle,
                        index: index_value,
                        element_type,
                    });
                    return Ok((element_pointer, element_type, steps, mutability));
                }
                let ValueType::Array(array_id) = array_type else {
                    return Err(Diagnostic::at(
                        span.into(),
                        "indexing requires an array (or vector)".to_string(),
                    ));
                };
                let index_value = self.emit_expression(index)?;
                let index_value = self.expect_i64(index_value, "array index", *span)?;
                let array_pointer =
                    self.refresh_place_base(array_pointer, root_pointer, root_type, &steps)?;
                let shape = self.array_shapes[array_id];
                self.emit_bounds_check(index_value, shape.length)?;
                let element_pointer =
                    self.array_element_pointer(array_pointer, array_type, index_value)?;
                steps.push(PlaceStep::Array {
                    array_id,
                    index: index_value,
                });
                Ok((
                    element_pointer,
                    ValueType::from(shape.element),
                    steps,
                    mutability,
                ))
            }
            _ => Err("invalid assignment target".into()),
        }
    }

    fn plan_assignment_place(
        &mut self,
        expr: &Expr,
        root_name: &str,
        root_pointer: PointerValue<'ctx>,
        root_type: ValueType,
    ) -> Result<PlacePlan<'ctx>, Diagnostic> {
        let (_, final_type, steps, mutability) =
            self.plan_place_path(expr, root_name, root_pointer, root_type)?;
        Ok(PlacePlan {
            root_pointer,
            root_type,
            steps,
            final_type,
            mutability,
        })
    }

    fn apply_place_plan(
        &mut self,
        plan: &PlacePlan<'ctx>,
    ) -> Result<(PointerValue<'ctx>, Option<PointerValue<'ctx>>), Diagnostic> {
        let (pointer, ty, vector_handle) =
            self.apply_place_steps(plan.root_pointer, plan.root_type, &plan.steps)?;
        if ty != plan.final_type {
            return Err("assignment target type changed while planning the store".into());
        }
        Ok((pointer, vector_handle))
    }

    /// Re-derives a place's base address after a selector is evaluated, since the
    /// selector can grow a vector earlier on the path and move the storage that
    /// holds the next element or handle.
    fn refresh_place_base(
        &mut self,
        base_pointer: PointerValue<'ctx>,
        root_pointer: PointerValue<'ctx>,
        root_type: ValueType,
        steps: &[PlaceStep<'ctx>],
    ) -> Result<PointerValue<'ctx>, Diagnostic> {
        if steps
            .iter()
            .any(|step| matches!(step, PlaceStep::Vector { .. }))
        {
            Ok(self.apply_place_steps(root_pointer, root_type, steps)?.0)
        } else {
            Ok(base_pointer)
        }
    }

    /// Walks already-evaluated place steps from the root. Every vector step
    /// uses the handle captured when the step was planned, roots it, and
    /// re-checks the index against the live length through that handle's
    /// header before deriving the element address.
    ///
    /// The steps were planned before later selectors and the assignment's
    /// right-hand side ran, so neither an earlier bound nor a slot re-load is
    /// trustworthy here: the right-hand side may clear or reallocate the
    /// vector, which the live header re-check catches, but it may also rebind
    /// the owning local, which must not redirect the store away from the
    /// vector the target resolved to. Re-checking prevents reading a slot
    /// that a clear or reallocation removed.
    fn apply_place_steps(
        &mut self,
        root_pointer: PointerValue<'ctx>,
        root_type: ValueType,
        steps: &[PlaceStep<'ctx>],
    ) -> Result<(PointerValue<'ctx>, ValueType, Option<PointerValue<'ctx>>), Diagnostic> {
        let pointer_type = self.context.ptr_type(AddressSpace::default());
        let mut pointer = root_pointer;
        let mut ty = root_type;
        let mut vector_handle = None;
        for step in steps {
            match step {
                PlaceStep::Deref {
                    pointer: dereferenced,
                    ty: target_type,
                } => {
                    pointer = *dereferenced;
                    ty = *target_type;
                }
                PlaceStep::Field {
                    struct_id,
                    field_index,
                } => {
                    let ValueType::Struct(_) = ty else {
                        return Err("field assignment target is not a struct".into());
                    };
                    pointer = self
                        .builder
                        .build_struct_gep(
                            self.struct_types[*struct_id],
                            pointer,
                            *field_index,
                            "struct.field.ptr",
                        )
                        .map_err(|error| error.to_string())?;
                    let field = &self.structs[*struct_id].fields[*field_index as usize];
                    let field_declaration_type = field.ty.clone();
                    let field_span = field.span;
                    ty = self.resolve_type(&field_declaration_type, field_span)?;
                }
                PlaceStep::Array { array_id, index } => {
                    pointer =
                        self.array_element_pointer(pointer, ValueType::Array(*array_id), *index)?;
                    ty = ValueType::from(self.array_shapes[*array_id].element);
                }
                PlaceStep::Vector {
                    handle,
                    index,
                    element_type,
                } => {
                    if !matches!(ty, ValueType::Vector(_)) {
                        return Err("vector assignment target is not a vector".into());
                    }
                    let handle = *handle;
                    self.root_value(&TypedValue {
                        value: Some(handle.into()),
                        ty,
                    })?;
                    self.emit_managed_data_lock()?;
                    let header_type = self.context.struct_type(
                        &[
                            pointer_type.into(),
                            self.i64_type().into(),
                            self.i64_type().into(),
                        ],
                        false,
                    );
                    let len_ptr = self
                        .builder
                        .build_struct_gep(header_type, handle, 1, "vec.length.ptr")
                        .map_err(|error| error.to_string())?;
                    let length = self
                        .builder
                        .build_load(self.i64_type(), len_ptr, "vec.length")
                        .map_err(|error| error.to_string())?
                        .into_int_value();
                    self.emit_dynamic_bounds_check(*index, length)?;
                    pointer = self.vector_element_pointer(handle, *index, *element_type)?;
                    self.emit_managed_data_unlock()?;
                    ty = *element_type;
                    vector_handle = Some(handle);
                }
            }
        }
        Ok((pointer, ty, vector_handle))
    }

    fn vector_element_pointer(
        &mut self,
        handle: PointerValue<'ctx>,
        index: IntValue<'ctx>,
        element_type: ValueType,
    ) -> Result<PointerValue<'ctx>, Diagnostic> {
        let header_type = self.context.struct_type(
            &[
                self.context.ptr_type(AddressSpace::default()).into(),
                self.i64_type().into(),
                self.i64_type().into(),
            ],
            false,
        );
        let data_ptr = self
            .builder
            .build_struct_gep(header_type, handle, 0, "vec.data.ptr")
            .map_err(|error| error.to_string())?;
        let data = self
            .builder
            .build_load(
                self.context.ptr_type(AddressSpace::default()),
                data_ptr,
                "vec.data",
            )
            .map_err(|error| error.to_string())?
            .into_pointer_value();
        let size = self.vector_element_size(element_type)?;
        let offset = self
            .builder
            .build_int_mul(index, size, "vec.element.offset")
            .map_err(|error| error.to_string())?;
        let address = unsafe {
            self.builder.build_gep(
                self.context.i8_type(),
                data,
                &[offset],
                "vec.element.address",
            )
        }
        .map_err(|error| error.to_string())?;
        Ok(self
            .builder
            .build_pointer_cast(
                address,
                self.context.ptr_type(AddressSpace::default()),
                "vec.element.ptr",
            )
            .map_err(|error| error.to_string())?)
    }

    pub(super) fn emit_raw_pointer_place(
        &mut self,
        expr: &Expr,
        mutable: bool,
    ) -> Result<(PointerValue<'ctx>, ValueType), Diagnostic> {
        let span = codegen_span_of_expr(expr);
        let name = super::expressions::codegen_borrow_root(expr).ok_or_else(|| {
            Diagnostic::at(
                span.into(),
                "raw address-taking requires a named local or global variable".to_string(),
            )
        })?;
        let (root_pointer, root_type, binding_mutable, local_root) =
            if let Some(local) = self.lookup_local(name) {
                (
                    local.pointer,
                    local.ty,
                    !local.immutable && !local.loop_variable,
                    true,
                )
            } else {
                let global_name = self.resolve_global_name(name).ok_or_else(|| {
                    Diagnostic::at(span.into(), format!("undefined variable `{name}`"))
                })?;
                let declaration = self.global_declarations[&global_name].clone();
                if declaration.module != self.module_context && !declaration.is_public {
                    return Err(Diagnostic::at(
                        span.into(),
                        format!("global `{name}` is private"),
                    ));
                }
                (
                    self.globals[&global_name].as_pointer_value(),
                    self.global_types[&global_name],
                    declaration.mutable,
                    false,
                )
            };
        if mutable && !self.place_mutates_vector(expr, name, root_type)? && !binding_mutable {
            return Err(Diagnostic::at(
                span.into(),
                if local_root {
                    "cannot take a mutable raw pointer to an immutable binding"
                } else {
                    "cannot take a mutable raw pointer to an immutable global"
                }
                .to_string(),
            ));
        }
        let (pointer, target_type) =
            self.emit_place_pointer(expr, name, root_pointer, root_type)?;
        if matches!(
            target_type,
            ValueType::Reference(_) | ValueType::MutableReference(_)
        ) {
            return Err(Diagnostic::at(
                span.into(),
                "raw pointers cannot target safe references".to_string(),
            ));
        }
        Ok((pointer, target_type))
    }

    pub(super) fn emit_assignment_statement(
        &mut self,
        statement: &Stmt,
    ) -> Result<bool, Diagnostic> {
        match statement {
            Stmt::Assign { name, value, span } => {
                let (pointer, ty, heap_backed, heap_owner) =
                    if let Some(local) = self.lookup_local(name) {
                        if matches!(
                            local.ty,
                            ValueType::Reference(_) | ValueType::MutableReference(_)
                        ) {
                            return Err(Diagnostic::at(
                                span.into(),
                                "reference bindings cannot be reassigned".to_string(),
                            ));
                        }
                        if local.immutable {
                            let reason = if local.loop_variable {
                                format!("cannot assign to immutable loop variable `{name}`")
                            } else {
                                format!("cannot assign to immutable binding `{name}`")
                            };
                            return Err(Diagnostic::at(span.into(), reason.to_string()));
                        }
                        (local.pointer, local.ty, local.heap_backed, local.heap_owner)
                    } else {
                        let global_name = self.resolve_global_name(name).ok_or_else(|| {
                            Diagnostic::at(span.into(), format!("undefined variable `{name}`"))
                        })?;
                        let declaration = self.global_declarations[&global_name].clone();
                        if declaration.module != self.module_context && !declaration.is_public {
                            return Err(Diagnostic::at(
                                span.into(),
                                format!("global `{name}` is private"),
                            ));
                        }
                        if !declaration.mutable {
                            return Err(Diagnostic::at(
                                span.into(),
                                format!("cannot assign to immutable global `{name}`"),
                            ));
                        }
                        (
                            self.globals[&global_name].as_pointer_value(),
                            self.global_types[&global_name],
                            false,
                            None,
                        )
                    };
                let value = self.emit_expression_expected(value, ty)?;
                if ty != value.ty {
                    return Err(Diagnostic::at(
                        span.into(),
                        format!(
                            "cannot assign {} to `{name}` of type {}",
                            self.type_name(value.ty),
                            self.type_name(ty)
                        ),
                    ));
                }
                if ty == ValueType::Unit {
                    return Ok(false);
                }
                self.emit_managed_data_lock()?;
                self.builder
                    .build_store(pointer, value.value.ok_or("missing assignment value")?)
                    .map_err(|e| e.to_string())?;
                if heap_backed {
                    if let Some(owner) = heap_owner {
                        self.emit_gc_owner_slot_barrier(owner, pointer, ty)?;
                    } else {
                        self.emit_gc_slot_barrier(pointer, ty)?;
                    }
                }
                self.emit_managed_data_unlock()?;
                Ok(false)
            }
            Stmt::AssignPlace {
                target,
                value,
                span,
            } => {
                let name = codegen_assignment_root(target).ok_or_else(|| {
                    Diagnostic::at(
                        span.into(),
                        "assignment target must start with a variable".to_string(),
                    )
                })?;
                if matches!(target, Expr::Variable(_, _, _))
                    && self.lookup_local(name).is_some_and(|local| {
                        matches!(
                            local.ty,
                            ValueType::Reference(_) | ValueType::MutableReference(_)
                        )
                    })
                {
                    return Err(Diagnostic::at(
                        span.into(),
                        "reference bindings cannot be reassigned".to_string(),
                    ));
                }
                let (root_pointer, root_type, mutable, loop_variable, heap_backed, heap_owner) =
                    if let Some(local) = self.lookup_local(name) {
                        (
                            local.pointer,
                            local.ty,
                            !local.immutable,
                            local.loop_variable,
                            local.heap_backed,
                            local.heap_owner,
                        )
                    } else {
                        let global_name = self.resolve_global_name(name).ok_or_else(|| {
                            Diagnostic::at(span.into(), format!("undefined variable `{name}`"))
                        })?;
                        let declaration = self.global_declarations[&global_name].clone();
                        if declaration.module != self.module_context && !declaration.is_public {
                            return Err(Diagnostic::at(
                                span.into(),
                                format!("global `{name}` is private"),
                            ));
                        }
                        (
                            self.globals[&global_name].as_pointer_value(),
                            self.global_types[&global_name],
                            declaration.mutable,
                            false,
                            false,
                            None,
                        )
                    };
                let through_pointer = codegen_place_contains_dereference(target);
                let vector_place =
                    !through_pointer && self.place_mutates_vector(target, name, root_type)?;
                let heap_store = through_pointer || vector_place || heap_backed;
                if !through_pointer && !mutable && !vector_place {
                    let reason = if loop_variable {
                        format!("cannot assign through immutable loop variable `{name}`")
                    } else {
                        format!("cannot assign through immutable binding `{name}`")
                    };
                    return Err(Diagnostic::at(span.into(), reason.to_string()));
                }
                let plan = self.plan_assignment_place(target, name, root_pointer, root_type)?;
                let target_type = plan.final_type;
                match plan.mutability {
                    None | Some(DerefMutability::Mutable) => {}
                    Some(DerefMutability::SharedReference) => {
                        return Err(Diagnostic::at(
                            span.into(),
                            "assignment target must start with a variable".to_string(),
                        ));
                    }
                    Some(DerefMutability::Immutable) => {
                        return Err(Diagnostic::at(
                            span.into(),
                            "cannot assign through an immutable pointer".to_string(),
                        ));
                    }
                }
                let value = self.emit_expression_expected(value, target_type)?;
                if value.ty != target_type {
                    return Err(Diagnostic::at(
                        span.into(),
                        format!(
                            "assignment target has type {}, expected {}",
                            self.type_name(value.ty),
                            self.type_name(target_type)
                        ),
                    ));
                }
                if value.ty == ValueType::Unit {
                    return Ok(false);
                }
                self.emit_managed_data_lock()?;
                let (target_pointer, vector_owner) = self.apply_place_plan(&plan)?;
                self.builder
                    .build_store(
                        target_pointer,
                        value.value.ok_or("assignment target value is missing")?,
                    )
                    .map_err(|error| error.to_string())?;
                if heap_store {
                    if let Some(vector) = vector_owner {
                        self.emit_gc_vec_slot_barrier(vector, target_pointer, target_type)?;
                    } else if through_pointer {
                        // A dereference targets an allocation unrelated to the
                        // root local's heap owner (for example a raw pointer
                        // captured in a closure), so look up the real owner.
                        self.emit_gc_slot_barrier(target_pointer, target_type)?;
                    } else if let Some(owner) = heap_owner {
                        self.emit_gc_owner_slot_barrier(owner, target_pointer, target_type)?;
                    } else {
                        self.emit_gc_slot_barrier(target_pointer, target_type)?;
                    }
                }
                self.emit_managed_data_unlock()?;
                Ok(false)
            }
            _ => unreachable!("non-assignment passed to assignment emitter"),
        }
    }

    pub(super) fn place_mutates_vector(
        &mut self,
        expr: &Expr,
        root_name: &str,
        root_type: ValueType,
    ) -> Result<bool, Diagnostic> {
        match expr {
            Expr::Variable(name, _, _) if name == root_name => Ok(false),
            Expr::Field { value, .. } => self.place_mutates_vector(value, root_name, root_type),
            Expr::Index { array, .. } => {
                let array_type = self.place_expression_type(array, root_name, root_type)?;
                if matches!(array_type, ValueType::Vector(_)) {
                    Ok(true)
                } else {
                    self.place_mutates_vector(array, root_name, root_type)
                }
            }
            _ => Ok(false),
        }
    }

    fn place_expression_type(
        &mut self,
        expr: &Expr,
        root_name: &str,
        root_type: ValueType,
    ) -> Result<ValueType, Diagnostic> {
        match expr {
            Expr::Variable(name, _, _) if name == root_name => Ok(root_type),
            Expr::Field { value, name, span } => {
                let ValueType::Struct(struct_id) =
                    self.place_expression_type(value, root_name, root_type)?
                else {
                    return Err(Diagnostic::at(
                        span.into(),
                        "field access requires a struct".to_string(),
                    ));
                };
                let field = self.structs[struct_id]
                    .fields
                    .iter()
                    .find(|field| field.name == *name)
                    .ok_or_else(|| {
                        Diagnostic::at(span.into(), format!("struct has no field `{name}`"))
                    })?;
                self.resolve_type(&field.ty.clone(), field.span)
            }
            Expr::Index { array, span, .. } => match self
                .place_expression_type(array, root_name, root_type)?
            {
                ValueType::Array(index) => Ok(ValueType::from(self.array_shapes[index].element)),
                ValueType::Vector(index) => Ok(ValueType::from(self.vector_shapes[index].element)),
                _ => Err(Diagnostic::at(
                    span.into(),
                    "indexing requires an array or vector".to_string(),
                )),
            },
            _ => Err("invalid place expression".into()),
        }
    }
}

fn codegen_assignment_root(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Variable(name, _, _) => Some(name),
        Expr::Field { value, .. } => codegen_assignment_root(value),
        Expr::Index { array, .. } => codegen_assignment_root(array),
        Expr::Unary {
            op:
                UnaryOp::Dereference
                | UnaryOp::RawBorrowConst
                | UnaryOp::RawBorrowMut
                | UnaryOp::BorrowMut
                | UnaryOp::Borrow,
            value,
            ..
        } => codegen_assignment_root(value),
        _ => None,
    }
}

pub(super) fn codegen_place_rooted_at_dereference(expr: &Expr) -> bool {
    match expr {
        Expr::Unary {
            op: UnaryOp::Dereference,
            ..
        } => true,
        Expr::Field { value, .. } => codegen_place_rooted_at_dereference(value),
        Expr::Index { array, .. } => codegen_place_rooted_at_dereference(array),
        _ => false,
    }
}

fn codegen_place_contains_dereference(expr: &Expr) -> bool {
    match expr {
        Expr::Unary {
            op: UnaryOp::Dereference,
            ..
        } => true,
        Expr::Field { value, .. } => codegen_place_contains_dereference(value),
        Expr::Index { array, .. } => codegen_place_contains_dereference(array),
        _ => false,
    }
}
