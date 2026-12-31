use super::*;

impl<'ctx> Codegen<'ctx> {
    pub(super) fn vector_element_size(
        &self,
        element: ValueType,
    ) -> Result<IntValue<'ctx>, Diagnostic> {
        let llvm_type = self
            .llvm_type(element)
            .ok_or("vector element has no LLVM type")?;
        let size = llvm_type.size_of().ok_or("vector element has no size")?;
        if size.get_zero_extended_constant() == Some(0) {
            Ok(self.i64_type().const_int(1, false))
        } else {
            Ok(size)
        }
    }

    pub(super) fn vector_element_byte_size(
        &self,
        element: ValueType,
    ) -> Result<IntValue<'ctx>, Diagnostic> {
        Ok(self
            .llvm_type(element)
            .ok_or("vector element has no LLVM type")?
            .size_of()
            .ok_or_else(|| "vector element has no size".to_owned())?)
    }

    pub(super) fn emit_expression_expected(
        &mut self,
        expression: &Expr,
        expected: ValueType,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let needs_context = match (expression, expected) {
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
            (Expr::Tuple(_, _), ValueType::Tuple(_)) => true,
            (Expr::Call { name, args, .. }, ValueType::Vector(_)) => {
                name == "vec_new" && args.is_empty() && self.lookup_local(name).is_none()
            }
            _ => false,
        };
        if needs_context {
            let span = match expression {
                Expr::Array(_, span) => *span,
                Expr::Tuple(_, span) => *span,
                Expr::Call { span, .. } => *span,
                _ => unreachable!(),
            };
            let value = self.emit_array_literal_with_type(expression, expected, span)?;
            self.root_value(&value)?;
            Ok(value)
        } else {
            self.emit_expression(expression)
        }
    }

    pub(super) fn emit_array_literal_with_type(
        &mut self,
        expression: &Expr,
        array_type: ValueType,
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        if let (Expr::Call { name, args, .. }, ValueType::Vector(vector_id)) =
            (expression, array_type)
            && name == "vec_new"
            && self.lookup_local(name).is_none()
        {
            if !args.is_empty() {
                return Err(Diagnostic::at(
                    span.into(),
                    format!("`vec_new` expects 0 arguments, got {}", args.len()),
                ));
            }
            let element_type = ValueType::from(self.vector_shapes[vector_id].element);
            let stride = self.vector_element_size(element_type)?;
            let mut args = if self.precise_gc {
                let scanner = self.gc_scanner(element_type)?;
                vec![self.gc_scanner_pointer(scanner).into()]
            } else {
                Vec::new()
            };
            args.push(stride.into());
            let function = self.vector_runtime("new")?;
            let value = self
                .builder
                .build_call(function, &args, "vec.new")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("vector constructor returned void")?;
            return Ok(TypedValue {
                value: Some(value),
                ty: array_type,
            });
        }
        if let (Expr::Tuple(elements, tuple_span), ValueType::Tuple(tuple_id)) =
            (expression, array_type)
        {
            let expected_elements = self.tuple_shapes[tuple_id].clone();
            if elements.len() != expected_elements.len() {
                return Err(Diagnostic::at(
                    tuple_span.into(),
                    format!(
                        "tuple expression has {} element(s), expected {}",
                        elements.len(),
                        expected_elements.len()
                    ),
                ));
            }
            let llvm_type = self.llvm_type(array_type).ok_or("tuple has no LLVM type")?;
            let mut aggregate = llvm_type.const_zero().as_basic_value_enum();
            for (index, (expression, element_type)) in
                elements.iter().zip(expected_elements).enumerate()
            {
                let value = self.emit_expression_expected(expression, element_type)?;
                if value.ty != element_type {
                    return Err(Diagnostic::at(
                        tuple_span.into(),
                        format!(
                            "tuple element has type {}, expected {}",
                            self.type_name(value.ty),
                            self.type_name(element_type)
                        ),
                    ));
                }
                aggregate = self
                    .builder
                    .build_insert_value(
                        aggregate.into_struct_value(),
                        value.value.ok_or("tuple element has no value")?,
                        index as u32,
                        "tuple.insert",
                    )
                    .map_err(|error| error.to_string())?
                    .as_basic_value_enum();
            }
            return Ok(TypedValue {
                value: Some(aggregate),
                ty: array_type,
            });
        }
        let Expr::Array(elements, _) = expression else {
            return self.emit_expression(expression);
        };
        let ValueType::Array(array_id) = array_type else {
            return self.emit_array_literal(elements, span);
        };
        let shape = self.array_shapes[array_id];
        if elements.is_empty() {
            if shape.length != 0 {
                return Err(Diagnostic::at(
                    span.into(),
                    "empty array literal must have array length 0".to_string(),
                ));
            }
            return Ok(TypedValue {
                value: Some(
                    self.llvm_type(array_type)
                        .ok_or("array has no LLVM type")?
                        .const_zero(),
                ),
                ty: array_type,
            });
        }
        if elements.len() != shape.length as usize {
            return Err(Diagnostic::at(
                span.into(),
                format!(
                    "array literal has length {}, expected {}",
                    elements.len(),
                    shape.length
                ),
            ));
        }
        let llvm_type = self
            .llvm_array_type(array_id)
            .ok_or("array has no LLVM type")?;
        let mut aggregate = llvm_type.const_zero().as_basic_value_enum();
        for (index, expression) in elements.iter().enumerate() {
            let element_type = ValueType::from(shape.element);
            let value = if matches!(
                shape.element,
                ArrayElementType::Array(_)
                    | ArrayElementType::Vector(_)
                    | ArrayElementType::Tuple(_)
                    | ArrayElementType::Function(_)
            ) {
                self.emit_expression_expected(expression, element_type)?
            } else {
                self.emit_expression(expression)?
            };
            if value.ty != element_type {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(expression).into(),
                    format!(
                        "array element has type {}, expected {}",
                        self.type_name(value.ty),
                        self.type_name(element_type)
                    ),
                ));
            }
            aggregate = self
                .builder
                .build_insert_value(
                    aggregate.into_array_value(),
                    value.value.ok_or("array element has no value")?,
                    index as u32,
                    "array.insert",
                )
                .map_err(|error| error.to_string())?
                .as_basic_value_enum();
        }
        Ok(TypedValue {
            value: Some(aggregate),
            ty: array_type,
        })
    }

    pub(super) fn emit_array_literal(
        &mut self,
        elements: &[Expr],
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        if elements.is_empty() {
            return Err(Diagnostic::at(
                span.into(),
                "empty array literals require an array type annotation".to_string(),
            ));
        }
        let Some(first) = elements.first() else {
            return Err(Diagnostic::at(
                span.into(),
                "array literals must contain at least one element".to_string(),
            ));
        };
        if elements.len() > u32::MAX as usize {
            return Err(Diagnostic::at(
                span.into(),
                "array literal is too large".to_string(),
            ));
        }
        let first = self.emit_expression(first)?;
        let element = match first.ty {
            ValueType::I64 => ArrayElementType::I64,
            ValueType::F32 => ArrayElementType::F32,
            ValueType::F64 => ArrayElementType::F64,
            ValueType::Bool => ArrayElementType::Bool,
            ValueType::Str => ArrayElementType::Str,
            ValueType::Enum(index) => ArrayElementType::Enum(index),
            ValueType::Struct(index) => ArrayElementType::Struct(index),
            ValueType::Array(index) => ArrayElementType::Array(index),
            ValueType::Vector(index) => ArrayElementType::Vector(index),
            ValueType::Tuple(index) => ArrayElementType::Tuple(index),
            ValueType::Function(index) => ArrayElementType::Function(index),
            ValueType::RawPointer(index) => ArrayElementType::RawPointer(index),
            ValueType::Reference(index) => ArrayElementType::Reference(index),
            ValueType::MutableReference(index) => ArrayElementType::MutableReference(index),
            ValueType::Weak(index) => ArrayElementType::Weak(index),
            ValueType::Future(index) => ArrayElementType::Future(index),
            ValueType::NativeTask(index) => ArrayElementType::NativeTask(index),
            ValueType::Unit => return Err("array elements cannot have type `unit`".into()),
        };
        let array_type = self.array_type(element, elements.len() as u32);
        let ValueType::Array(array_id) = array_type else {
            unreachable!()
        };
        let llvm_array_type = self
            .llvm_array_type(array_id)
            .ok_or("array has no LLVM type")?;
        let mut aggregate = llvm_array_type.const_zero().as_basic_value_enum();
        let first_value = first.value.ok_or("array element has no value")?;
        aggregate = self
            .builder
            .build_insert_value(aggregate.into_array_value(), first_value, 0, "array.init")
            .map_err(|e| e.to_string())?
            .as_basic_value_enum();
        for (index, expression) in elements.iter().enumerate().skip(1) {
            let value = if matches!(
                element,
                ArrayElementType::Array(_)
                    | ArrayElementType::Vector(_)
                    | ArrayElementType::Tuple(_)
                    | ArrayElementType::Function(_)
            ) {
                self.emit_expression_expected(expression, ValueType::from(element))?
            } else {
                self.emit_expression(expression)?
            };
            if value.ty != ValueType::from(element) {
                return Err(Diagnostic::at(
                    codegen_span_of_expr(expression).into(),
                    format!(
                        "array element has type {}, expected {}",
                        self.type_name(value.ty),
                        self.type_name(ValueType::from(element))
                    ),
                ));
            }
            aggregate = self
                .builder
                .build_insert_value(
                    aggregate.into_array_value(),
                    value.value.ok_or("array element has no value")?,
                    index as u32,
                    "array.insert",
                )
                .map_err(|e| e.to_string())?
                .as_basic_value_enum();
        }
        Ok(TypedValue {
            value: Some(aggregate),
            ty: array_type,
        })
    }

    pub(super) fn emit_tuple_literal(
        &mut self,
        elements: &[Expr],
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        if elements.is_empty() {
            return Err(Diagnostic::at(
                span.into(),
                "tuple literals must contain at least one element".to_string(),
            ));
        }
        let mut values = Vec::with_capacity(elements.len());
        let mut types = Vec::with_capacity(elements.len());
        for element in elements {
            let value = self.emit_expression(element)?;
            if value.ty == ValueType::Unit {
                return Err(Diagnostic::at(
                    span.into(),
                    "tuple elements cannot have type `unit`".to_string(),
                ));
            }
            types.push(value.ty);
            values.push(value.value.ok_or("tuple element has no value")?);
        }
        let tuple_type = self.tuple_type(types);
        let llvm_type = self.llvm_type(tuple_type).ok_or("tuple has no LLVM type")?;
        let mut aggregate = llvm_type.const_zero().as_basic_value_enum();
        for (index, value) in values.into_iter().enumerate() {
            aggregate = self
                .builder
                .build_insert_value(
                    aggregate.into_struct_value(),
                    value,
                    index as u32,
                    "tuple.insert",
                )
                .map_err(|error| error.to_string())?
                .as_basic_value_enum();
        }
        Ok(TypedValue {
            value: Some(aggregate),
            ty: tuple_type,
        })
    }

    pub(super) fn array_element_pointer(
        &self,
        pointer: PointerValue<'ctx>,
        array_type: ValueType,
        index: IntValue<'ctx>,
    ) -> Result<PointerValue<'ctx>, Diagnostic> {
        let zero = self.i64_type().const_zero();
        let llvm_array_type = self.llvm_type(array_type).ok_or("array has no LLVM type")?;
        unsafe {
            Ok(self
                .builder
                .build_in_bounds_gep(
                    llvm_array_type,
                    pointer,
                    &[zero, index],
                    "array.element.ptr",
                )
                .map_err(|e| e.to_string())?)
        }
    }

    pub(super) fn emit_bounds_check(
        &mut self,
        index: IntValue<'ctx>,
        length: u32,
    ) -> Result<(), Diagnostic> {
        let is_negative = self
            .builder
            .build_int_compare(
                IntPredicate::SLT,
                index,
                self.i64_type().const_zero(),
                "index.negative",
            )
            .map_err(|e| e.to_string())?;
        let too_large = self
            .builder
            .build_int_compare(
                IntPredicate::SGE,
                index,
                self.i64_type().const_int(u64::from(length), false),
                "index.too.large",
            )
            .map_err(|e| e.to_string())?;
        let invalid = self
            .builder
            .build_or(is_negative, too_large, "index.invalid")
            .map_err(|e| e.to_string())?;
        let function = self
            .current_function
            .ok_or("array index outside function")?;
        let failure = self.context.append_basic_block(function, "bounds.error");
        let valid = self.context.append_basic_block(function, "bounds.valid");
        self.builder
            .build_conditional_branch(invalid, failure, valid)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(failure);
        let exit = self.runtime_exit_function();
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "bounds.exit",
            )
            .map_err(|e| e.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(valid);
        Ok(())
    }

    pub(super) fn emit_dynamic_bounds_check(
        &mut self,
        index: IntValue<'ctx>,
        length: IntValue<'ctx>,
    ) -> Result<(), Diagnostic> {
        let negative = self
            .builder
            .build_int_compare(
                IntPredicate::SLT,
                index,
                self.i64_type().const_zero(),
                "index.negative",
            )
            .map_err(|error| error.to_string())?;
        let too_large = self
            .builder
            .build_int_compare(IntPredicate::SGE, index, length, "index.too.large")
            .map_err(|error| error.to_string())?;
        let invalid = self
            .builder
            .build_or(negative, too_large, "index.invalid")
            .map_err(|error| error.to_string())?;
        let function = self
            .current_function
            .ok_or("vector index outside function")?;
        let failure = self.context.append_basic_block(function, "bounds.error");
        let valid = self.context.append_basic_block(function, "bounds.valid");
        self.builder
            .build_conditional_branch(invalid, failure, valid)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(failure);
        let exit = self.runtime_exit_function();
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "bounds.exit",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(valid);
        Ok(())
    }

    /// Check that `[offset, offset + count)` fits inside a byte sequence of
    /// `length` bytes without forming `offset + count` when either may be near
    /// the integer limits.
    pub(super) fn emit_dynamic_range_bounds_check(
        &mut self,
        offset: IntValue<'ctx>,
        count: IntValue<'ctx>,
        length: IntValue<'ctx>,
    ) -> Result<(), Diagnostic> {
        let zero = self.i64_type().const_zero();
        let negative_offset = self
            .builder
            .build_int_compare(IntPredicate::SLT, offset, zero, "range.offset.negative")
            .map_err(|error| error.to_string())?;
        let negative_count = self
            .builder
            .build_int_compare(IntPredicate::SLT, count, zero, "range.count.negative")
            .map_err(|error| error.to_string())?;
        let offset_too_large = self
            .builder
            .build_int_compare(IntPredicate::SGT, offset, length, "range.offset.too.large")
            .map_err(|error| error.to_string())?;
        let remaining = self
            .builder
            .build_int_sub(length, offset, "range.remaining")
            .map_err(|error| error.to_string())?;
        let count_exceeds = self
            .builder
            .build_int_compare(IntPredicate::SGT, count, remaining, "range.count.too.large")
            .map_err(|error| error.to_string())?;
        let negative = self
            .builder
            .build_or(negative_offset, negative_count, "range.negative")
            .map_err(|error| error.to_string())?;
        let outside = self
            .builder
            .build_or(offset_too_large, count_exceeds, "range.outside")
            .map_err(|error| error.to_string())?;
        let invalid = self
            .builder
            .build_or(negative, outside, "range.invalid")
            .map_err(|error| error.to_string())?;
        let function = self
            .current_function
            .ok_or("range bounds check outside function")?;
        let failure = self.context.append_basic_block(function, "range.error");
        let valid = self.context.append_basic_block(function, "range.valid");
        self.builder
            .build_conditional_branch(invalid, failure, valid)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(failure);
        let exit = self.runtime_exit_function();
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "range.exit",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(valid);
        Ok(())
    }
}
