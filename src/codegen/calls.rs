use super::*;

impl<'ctx> Codegen<'ctx> {
    pub(super) fn emit_indirect_call(
        &mut self,
        callee: TypedValue<'ctx>,
        args: &[Expr],
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let ValueType::Function(function_id) = callee.ty else {
            return Err(Diagnostic::at(
                span.into(),
                "called expression must have a function type".to_string(),
            ));
        };
        let shape = self.function_shapes[function_id].clone();
        // The callee must already be rooted by the caller, because argument
        // evaluation may collect. `emit_expression` roots every managed value;
        // the local-call shortcut below roots its directly loaded closure.
        // Rooting it again here would create a duplicate descriptor that keeps
        // scanning the same environment for the rest of the statement.
        if args.len() != shape.params.len() {
            return Err(Diagnostic::at(
                span.into(),
                format!(
                    "function value expects {} argument(s), got {}",
                    shape.params.len(),
                    args.len()
                ),
            ));
        }
        self.reject_overlapping_mutable_arguments(args, &shape.params)?;
        let closure = callee
            .value
            .ok_or("function value has no closure")?
            .into_struct_value();
        let code_pointer = self
            .builder
            .build_extract_value(closure, 0, "closure.code")
            .map_err(|error| error.to_string())?
            .into_pointer_value();
        let environment = self
            .builder
            .build_extract_value(closure, 1, "closure.environment")
            .map_err(|error| error.to_string())?
            .into_pointer_value();
        let mut values: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(args.len() + 1);
        values.push(environment.into());
        for (index, (arg, expected)) in args.iter().zip(shape.params.iter()).enumerate() {
            let value = self.emit_expression_expected(arg, *expected)?;
            if value.ty != *expected {
                return Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "argument {} to function value expects {}, got {}",
                        index + 1,
                        self.type_name(*expected),
                        self.type_name(value.ty)
                    ),
                ));
            }
            values.push(value.value.ok_or("call argument has no value")?.into());
        }
        let result = self
            .builder
            .build_indirect_call(
                self.llvm_function_type(function_id)?,
                code_pointer,
                &values,
                "call.indirect",
            )
            .map_err(|error| error.to_string())?;
        let value = result.try_as_basic_value().basic();
        if (shape.return_type == ValueType::Unit) != value.is_none() {
            return Err("internal error: indirect call return type mismatch".into());
        }
        Ok(TypedValue {
            value,
            ty: shape.return_type,
        })
    }

    pub(super) fn emit_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        if let Some(local) = self.lookup_local(name) {
            let value = self
                .builder
                .build_load(
                    self.llvm_type(local.ty)
                        .ok_or("function value has no LLVM type")?,
                    local.pointer,
                    name,
                )
                .map_err(|error| error.to_string())?;
            let callee = TypedValue {
                value: Some(value),
                ty: local.ty,
            };
            // This path bypasses `emit_expression`, so root the closure before
            // evaluating arguments that may allocate or collect.
            self.root_value(&callee)?;
            return self.emit_indirect_call(callee, args, span);
        }
        if name == "weak_new" {
            if !self.precise_gc {
                return Err(Diagnostic::at(
                    span.into(),
                    "weak references require precise GC".to_string(),
                ));
            }
            if args.len() != 1 {
                return Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "function `weak_new` expects 1 argument(s), got {}",
                        args.len()
                    ),
                ));
            }
            let value = self.emit_expression(&args[0])?;
            if !matches!(value.ty, ValueType::Vector(_) | ValueType::Str) {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(&args[0]).into(),
                    "`weak_new` requires a managed vector or string value".to_string(),
                ));
            }
            self.root_value(&value)?;
            let pointer = value.value.ok_or("weak target has no value")?;
            let weak_type = self.weak_type(value.ty);
            let slot = self
                .builder
                .build_call(
                    self.gc_runtime("vaca_gc_weak_new"),
                    &[pointer.into()],
                    "weak.new",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("weak constructor returned void")?;
            return Ok(TypedValue {
                value: Some(slot),
                ty: weak_type,
            });
        }
        if name == "weak_get" {
            if !self.precise_gc {
                return Err(Diagnostic::at(
                    span.into(),
                    "weak references require precise GC".to_string(),
                ));
            }
            if args.len() != 2 {
                return Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "function `weak_get` expects 2 argument(s), got {}",
                        args.len()
                    ),
                ));
            }
            let weak = self.emit_expression(&args[0])?;
            let ValueType::Weak(index) = weak.ty else {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(&args[0]).into(),
                    "`weak_get` requires a `Weak<T>` value".to_string(),
                ));
            };
            let target_type = self.weak_types[index];
            self.root_value(&weak)?;
            let fallback = self.emit_expression_expected(&args[1], target_type)?;
            if fallback.ty != target_type {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(&args[1]).into(),
                    format!(
                        "weak fallback has type {}, expected {}",
                        self.type_name(fallback.ty),
                        self.type_name(target_type)
                    ),
                ));
            }
            let value = self
                .builder
                .build_call(
                    self.gc_runtime("vaca_gc_weak_get"),
                    &[
                        weak.value.ok_or("weak value has no slot")?.into(),
                        fallback.value.ok_or("weak fallback has no value")?.into(),
                    ],
                    "weak.get",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("weak load returned void")?;
            return Ok(TypedValue {
                value: Some(value),
                ty: target_type,
            });
        }
        if name == "weak_is_alive" {
            if !self.precise_gc {
                return Err(Diagnostic::at(
                    span.into(),
                    "weak references require precise GC".to_string(),
                ));
            }
            if args.len() != 1 {
                return Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "function `weak_is_alive` expects 1 argument(s), got {}",
                        args.len()
                    ),
                ));
            }
            let weak = self.emit_expression(&args[0])?;
            if !matches!(weak.ty, ValueType::Weak(_)) {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(&args[0]).into(),
                    "`weak_is_alive` requires a `Weak<T>` value".to_string(),
                ));
            }
            let alive = self
                .builder
                .build_call(
                    self.gc_runtime("vaca_gc_weak_is_alive"),
                    &[weak.value.ok_or("weak value has no slot")?.into()],
                    "weak.alive",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("weak liveness returned void")?
                .into_int_value();
            let value = self
                .builder
                .build_int_compare(
                    inkwell::IntPredicate::NE,
                    alive,
                    self.i64_type().const_zero(),
                    "weak.alive.bool",
                )
                .map_err(|error| error.to_string())?;
            return Ok(TypedValue {
                value: Some(value.into()),
                ty: ValueType::Bool,
            });
        }
        if name == "vec_push" {
            if args.len() != 2 {
                return Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "function `vec_push` expects 2 argument(s), got {}",
                        args.len()
                    ),
                ));
            }
            let vector = self.emit_expression(&args[0])?;
            let ValueType::Vector(vector_id) = vector.ty else {
                return Err(Diagnostic::at(
                    span.into(),
                    "argument 1 to `vec_push` must be a vector".to_string(),
                ));
            };
            let element_type = ValueType::from(self.vector_shapes[vector_id].element);
            let value = self.emit_expression_expected(&args[1], element_type)?;
            if value.ty != element_type {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(&args[1]).into(),
                    format!(
                        "argument 2 to `vec_push` has type {}, expected {}",
                        self.type_name(value.ty),
                        self.type_name(element_type)
                    ),
                ));
            }
            let header = vector
                .value
                .ok_or("vector has no handle")?
                .into_pointer_value();
            let element = value.value.ok_or("vector element has no value")?;
            let size = self.vector_element_byte_size(element_type)?;
            let stride = self.vector_element_size(element_type)?;
            let runtime = self.vector_runtime("push")?;
            let scanner = if self.precise_gc {
                self.gc_scanner(element_type)?
            } else {
                None
            };
            self.emit_managed_data_lock()?;
            self.emit_vec_push(
                header,
                element,
                element_type,
                stride,
                size,
                runtime,
                scanner,
            )?;
            self.emit_managed_data_unlock()?;
            return Ok(TypedValue {
                value: None,
                ty: ValueType::Unit,
            });
        }
        if name == "__std_vec_truncate" {
            if args.len() != 2 {
                return Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "function `__std_vec_truncate` expects 2 argument(s), got {}",
                        args.len()
                    ),
                ));
            }
            let vector = self.emit_expression(&args[0])?;
            let ValueType::Vector(_) = vector.ty else {
                return Err(Diagnostic::at(
                    span.into(),
                    "argument 1 to `__std_vec_truncate` must be a vector".to_string(),
                ));
            };
            let length = self.emit_expression_expected(&args[1], ValueType::I64)?;
            if length.ty != ValueType::I64 {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(&args[1]).into(),
                    "argument 2 to `__std_vec_truncate` must be i64".to_string(),
                ));
            }
            let runtime = self.vector_runtime("truncate")?;
            self.emit_managed_data_lock()?;
            self.builder
                .build_call(
                    runtime,
                    &[
                        vector.value.ok_or("vector has no handle")?.into(),
                        length.value.ok_or("vector length has no value")?.into(),
                    ],
                    "vec.truncate",
                )
                .map_err(|error| error.to_string())?;
            self.emit_managed_data_unlock()?;
            return Ok(TypedValue {
                value: None,
                ty: ValueType::Unit,
            });
        }
        if name == "__std_vec_reserve" {
            if args.len() != 2 {
                return Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "function `__std_vec_reserve` expects 2 argument(s), got {}",
                        args.len()
                    ),
                ));
            }
            let vector = self.emit_expression(&args[0])?;
            let ValueType::Vector(_) = vector.ty else {
                return Err(Diagnostic::at(
                    span.into(),
                    "argument 1 to `__std_vec_reserve` must be a vector".to_string(),
                ));
            };
            let additional = self.emit_expression_expected(&args[1], ValueType::I64)?;
            if additional.ty != ValueType::I64 {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(&args[1]).into(),
                    "argument 2 to `__std_vec_reserve` must be i64".to_string(),
                ));
            }
            let runtime = self.vector_runtime("reserve")?;
            self.emit_managed_data_lock()?;
            self.builder
                .build_call(
                    runtime,
                    &[
                        vector.value.ok_or("vector has no handle")?.into(),
                        additional
                            .value
                            .ok_or("vector additional capacity has no value")?
                            .into(),
                    ],
                    "vec.reserve",
                )
                .map_err(|error| error.to_string())?;
            self.emit_managed_data_unlock()?;
            return Ok(TypedValue {
                value: None,
                ty: ValueType::Unit,
            });
        }
        if name == "len" {
            if args.len() != 1 {
                return Err(Diagnostic::at(
                    span.into(),
                    format!("function `len` expects 1 argument(s), got {}", args.len()),
                ));
            }
            let value = self.emit_expression(&args[0])?;
            let length = match value.ty {
                ValueType::Array(index) => self
                    .i64_type()
                    .const_int(u64::from(self.array_shapes[index].length), false),
                ValueType::Vector(_) => {
                    self.emit_managed_data_lock()?;
                    let header = value
                        .value
                        .ok_or("vector has no handle")?
                        .into_pointer_value();
                    let header_type = self.context.struct_type(
                        &[
                            self.context.ptr_type(AddressSpace::default()).into(),
                            self.i64_type().into(),
                            self.i64_type().into(),
                        ],
                        false,
                    );
                    let length_ptr = self
                        .builder
                        .build_struct_gep(header_type, header, 1, "vec.len.ptr")
                        .map_err(|error| error.to_string())?;
                    let length = self
                        .builder
                        .build_load(self.i64_type(), length_ptr, "vec.len")
                        .map_err(|error| error.to_string())?
                        .into_int_value();
                    self.emit_managed_data_unlock()?;
                    length
                }
                _ => {
                    return Err(Diagnostic::at(
                        span.into(),
                        "argument 1 to `len` must be an array (or vector)".to_string(),
                    ));
                }
            };
            return Ok(TypedValue {
                value: Some(length.into()),
                ty: ValueType::I64,
            });
        }
        if matches!(
            name,
            "__std_mutex_new" | "__std_mutex_lock" | "__std_mutex_unlock"
        ) && let Some(value) = self.emit_mutex_intrinsic(name, args, span)?
        {
            return Ok(value);
        }
        if matches!(
            name,
            "__std_thread_spawn" | "__std_thread_join" | "__std_thread_yield"
        ) && let Some(value) = self.emit_thread_intrinsic(name, args, span)?
        {
            return Ok(value);
        }
        if matches!(name, "__std_task_spawn" | "__std_task_block_on") {
            let future = self.emit_expression(&args[0])?;
            let ValueType::Future(index) = future.ty else {
                return Err(Diagnostic::at(
                    span.into(),
                    "task operation requires a Future<T>",
                ));
            };
            let result = self.future_types[index];
            let runtime = self.task_runtime(if name == "__std_task_spawn" {
                "vaca_task_spawn"
            } else {
                "vaca_task_block_on"
            })?;
            let status = self
                .builder
                .build_call(runtime, &[future.value.unwrap().into()], "task.status")
                .map_err(|e| e.to_string())?
                .try_as_basic_value()
                .basic()
                .unwrap()
                .into_int_value();
            self.emit_runtime_trap_unless_zero(status, span)?;
            if name == "__std_task_spawn" {
                return Ok(TypedValue {
                    value: None,
                    ty: ValueType::Unit,
                });
            }
            return self.emit_await_result(&future, result);
        }
        if matches!(name, "__std_task_yield" | "__std_task_sleep") {
            let runtime = self.task_runtime(if name == "__std_task_yield" {
                "vaca_task_yield_now"
            } else {
                "vaca_task_sleep_millis"
            })?;
            let mut arguments = Vec::new();
            if name == "__std_task_sleep" {
                let duration = self.emit_expression(&args[0])?;
                arguments.push(duration.value.unwrap().into());
            }
            self.builder
                .build_call(runtime, &arguments, "")
                .map_err(|e| e.to_string())?;
            return Ok(TypedValue {
                value: None,
                ty: ValueType::Unit,
            });
        }
        self.ensure_builtin(name)?;
        let Some(function_name) = self.resolve_function_name(name) else {
            let callee =
                self.emit_expression(&Expr::Variable(name.to_owned(), span, Vec::new()))?;
            return self.emit_indirect_call(callee, args, span);
        };
        let (params, ret) = self.signatures[&function_name].clone();
        if self
            .function_visibility
            .get(&function_name)
            .is_some_and(|(owner, public)| owner != &self.module_context && !public)
        {
            return Err(Diagnostic::at(
                span.into(),
                format!("function `{name}` is private"),
            ));
        }
        if args.len() != params.len() {
            return Err(Diagnostic::at(
                span.into(),
                format!(
                    "function `{name}` expects {} argument(s), got {}",
                    params.len(),
                    args.len()
                ),
            ));
        }
        self.reject_overlapping_mutable_arguments(args, &params)?;
        let mut values: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(args.len());
        for (index, (arg, expected)) in args.iter().zip(params.iter()).enumerate() {
            let value = self.emit_expression_expected(arg, *expected)?;
            if value.ty != *expected {
                return Err(Diagnostic::at(
                    span.into(),
                    format!(
                        "argument {} to `{name}` expects {}, got {}",
                        index + 1,
                        self.type_name(*expected),
                        self.type_name(value.ty)
                    ),
                ));
            }
            values.push(value.value.ok_or("call argument has no value")?.into());
        }
        let function = self.call_target(&function_name)?;
        let call = self
            .builder
            .build_call(function, &values, "call")
            .map_err(|e| e.to_string())?;
        let value = call.try_as_basic_value().basic();
        if ret == ValueType::Unit && value.is_some() {
            return Err("internal error: void call returned a value".into());
        }
        if ret != ValueType::Unit && value.is_none() {
            return Err("internal error: value call returned void".into());
        }
        Ok(TypedValue { value, ty: ret })
    }

    /// Inline the no-growth append fast path. Scalar elements store directly;
    /// managed elements commit their write barrier and buffer count through the
    /// runtime helper. Growth and overflow checks stay in the runtime.
    fn emit_vec_push(
        &mut self,
        header: PointerValue<'ctx>,
        element: BasicValueEnum<'ctx>,
        element_type: ValueType,
        stride: IntValue<'ctx>,
        size: IntValue<'ctx>,
        runtime: FunctionValue<'ctx>,
        scanner: Option<FunctionValue<'ctx>>,
    ) -> Result<(), Diagnostic> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let i64_type = self.i64_type();
        let header_type = self
            .context
            .struct_type(&[pointer.into(), i64_type.into(), i64_type.into()], false);
        let length_ptr = self
            .builder
            .build_struct_gep(header_type, header, 1, "vec.push.length.ptr")
            .map_err(|error| error.to_string())?;
        let capacity_ptr = self
            .builder
            .build_struct_gep(header_type, header, 2, "vec.push.capacity.ptr")
            .map_err(|error| error.to_string())?;
        let length = self
            .builder
            .build_load(i64_type, length_ptr, "vec.push.length")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let capacity = self
            .builder
            .build_load(i64_type, capacity_ptr, "vec.push.capacity")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let has_capacity = self
            .builder
            .build_int_compare(IntPredicate::ULT, length, capacity, "vec.push.has.capacity")
            .map_err(|error| error.to_string())?;
        let function = self.current_function.ok_or("vec_push outside function")?;
        let fast_block = self.context.append_basic_block(function, "vec.push.fast");
        let slow_block = self.context.append_basic_block(function, "vec.push.slow");
        let done_block = self.context.append_basic_block(function, "vec.push.done");
        self.builder
            .build_conditional_branch(has_capacity, fast_block, slow_block)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(fast_block);
        let data_ptr = self
            .builder
            .build_struct_gep(header_type, header, 0, "vec.push.data.ptr")
            .map_err(|error| error.to_string())?;
        let data = self
            .builder
            .build_load(pointer, data_ptr, "vec.push.data")
            .map_err(|error| error.to_string())?
            .into_pointer_value();
        let llvm_element = self
            .llvm_type(element_type)
            .ok_or("vector element has no LLVM type")?;
        let address = if llvm_element
            .size_of()
            .and_then(|size| size.get_zero_extended_constant())
            == Some(0)
        {
            let offset = self
                .builder
                .build_int_mul(length, stride, "vec.push.element.offset")
                .map_err(|error| error.to_string())?;
            unsafe {
                self.builder.build_gep(
                    self.context.i8_type(),
                    data,
                    &[offset],
                    "vec.push.element.address",
                )
            }
            .map_err(|error| error.to_string())?
        } else {
            unsafe {
                self.builder
                    .build_gep(llvm_element, data, &[length], "vec.push.element.address")
            }
            .map_err(|error| error.to_string())?
        };
        let typed = self
            .builder
            .build_pointer_cast(address, pointer, "vec.push.element.ptr")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_store(typed, element)
            .map_err(|error| error.to_string())?;
        let next_length = self
            .builder
            .build_int_add(length, i64_type.const_int(1, false), "vec.push.next.length")
            .map_err(|error| error.to_string())?;
        if let Some(scanner) = scanner {
            self.builder
                .build_call(
                    self.gc_runtime("vaca_gc_vec_push_commit"),
                    &[
                        header.into(),
                        typed.into(),
                        scanner.as_global_value().as_pointer_value().into(),
                        next_length.into(),
                    ],
                    "vec.push.commit",
                )
                .map_err(|error| error.to_string())?;
        } else {
            self.builder
                .build_store(length_ptr, next_length)
                .map_err(|error| error.to_string())?;
        }
        self.builder
            .build_unconditional_branch(done_block)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(slow_block);
        let slot = self.create_entry_alloca(element_type, "vec.push.element")?;
        self.builder
            .build_store(slot, element)
            .map_err(|error| error.to_string())?;
        let source = self
            .builder
            .build_pointer_cast(slot, pointer, "vec.push.source")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_call(
                runtime,
                &[header.into(), source.into(), stride.into(), size.into()],
                "vec.push",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unconditional_branch(done_block)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(done_block);
        Ok(())
    }
}
