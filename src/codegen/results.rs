use super::*;

impl<'ctx> Codegen<'ctx> {
    pub(super) fn emit_try(
        &mut self,
        expression: &Expr,
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let result = self.emit_expression(expression)?;
        let ValueType::Enum(result_id) = result.ty else {
            return Err(Diagnostic::at(
                span.into(),
                "postfix `?` requires a `Result<T, E>` value".to_string(),
            ));
        };
        if is_prelude_enum(&self.enums[result_id].name, "Option") {
            return self.emit_try_option(result, result_id, span);
        }
        if !is_prelude_enum(&self.enums[result_id].name, "Result") {
            return Err(Diagnostic::at(
                span.into(),
                "postfix `?` requires the built-in `Option<T>` or `Result<T, E>` type".to_string(),
            ));
        }
        let result_value = result
            .value
            .ok_or("Result value has no LLVM value")?
            .into_struct_value();
        let tag = self
            .builder
            .build_extract_value(result_value, 0, "result.tag")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let function = self
            .current_function
            .ok_or("postfix `?` outside a function")?;
        let ok_block = self.context.append_basic_block(function, "result.ok");
        let err_block = self.context.append_basic_block(function, "result.err");
        let test = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                tag,
                self.context.i32_type().const_zero(),
                "result.is_ok",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_conditional_branch(test, ok_block, err_block)
            .map_err(|error| error.to_string())?;

        let err_type = self.enums[result_id]
            .variants
            .iter()
            .find(|variant| variant.name == "Err")
            .and_then(|variant| variant.payload.first())
            .cloned()
            .ok_or("invalid built-in Result Err payload")?;
        let result_err_type = self.resolve_type(&err_type, span)?;
        let ValueType::Enum(return_id) = self.return_type else {
            return Err(Diagnostic::at(
                span.into(),
                "postfix `?` can only be used in a function returning `Result<T, E>`".to_string(),
            ));
        };
        if !is_prelude_enum(&self.enums[return_id].name, "Result") {
            return Err(Diagnostic::at(
                span.into(),
                "postfix `?` can only be used in a function returning `Result<T, E>`".to_string(),
            ));
        }
        let return_err_index = self.enums[return_id]
            .variants
            .iter()
            .position(|variant| variant.name == "Err")
            .ok_or("invalid enclosing Result Err variant")?;
        let return_err_type = self.enums[return_id].variants[return_err_index]
            .payload
            .first()
            .cloned()
            .ok_or("invalid enclosing Result Err payload")?;
        let return_err_type = self.resolve_type(&return_err_type, span)?;
        if result_err_type != return_err_type {
            return Err(Diagnostic::at(
                span.into(),
                format!(
                    "propagated error has type {}, but enclosing Result error type is {}",
                    self.type_name(result_err_type),
                    self.type_name(return_err_type)
                ),
            ));
        }

        self.builder.position_at_end(err_block);
        let err_enum = self.enum_types[return_id];
        let mut err_tuple = self.enum_payload_types[return_id][return_err_index].const_zero();
        if result_err_type != ValueType::Unit {
            let err_payload_tuple = self
                .builder
                .build_extract_value(result_value, 2, "result.err.payload")
                .map_err(|error| error.to_string())?
                .into_struct_value();
            let err_payload = self
                .builder
                .build_extract_value(err_payload_tuple, 0, "result.err.value")
                .map_err(|error| error.to_string())?;
            err_tuple = self
                .builder
                .build_insert_value(err_tuple, err_payload, 0, "result.propagated.err.payload")
                .map_err(|error| error.to_string())?
                .into_struct_value();
        }
        let err_enum_value = self
            .builder
            .build_insert_value(
                err_enum.const_zero(),
                self.context
                    .i32_type()
                    .const_int(return_err_index as u64, false),
                0,
                "result.propagated.err.tag",
            )
            .map_err(|error| error.to_string())?;
        let err_enum_value = self
            .builder
            .build_insert_value(
                err_enum_value.into_struct_value(),
                err_tuple,
                return_err_index as u32 + 1,
                "result.propagated.err",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_return(Some(&err_enum_value))
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(ok_block);
        let ok_type = self.enums[result_id]
            .variants
            .iter()
            .find(|variant| variant.name == "Ok")
            .and_then(|variant| variant.payload.first())
            .cloned()
            .ok_or("invalid built-in Result Ok payload")?;
        let value_type = self.resolve_type(&ok_type, span)?;
        if value_type == ValueType::Unit {
            return Ok(TypedValue {
                value: None,
                ty: ValueType::Unit,
            });
        }
        let ok_tuple = self
            .builder
            .build_extract_value(result_value, 1, "result.ok.payload")
            .map_err(|error| error.to_string())?
            .into_struct_value();
        let ok_value = self
            .builder
            .build_extract_value(ok_tuple, 0, "result.ok.value")
            .map_err(|error| error.to_string())?;
        Ok(TypedValue {
            value: Some(ok_value),
            ty: value_type,
        })
    }

    fn emit_try_option(
        &mut self,
        result: TypedValue<'ctx>,
        result_id: usize,
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let ValueType::Enum(return_id) = self.return_type else {
            return Err(Diagnostic::at(
                span.into(),
                "postfix `?` on `Option<T>` can only be used in a function returning `Option<U>`"
                    .to_string(),
            ));
        };
        if !is_prelude_enum(&self.enums[return_id].name, "Option") {
            return Err(Diagnostic::at(
                span.into(),
                "postfix `?` on `Option<T>` can only be used in a function returning `Option<U>`"
                    .to_string(),
            ));
        }
        let some_index = self.enums[result_id]
            .variants
            .iter()
            .position(|variant| variant.name == "Some")
            .ok_or("invalid built-in Option Some variant")?;
        if !self.enums[result_id]
            .variants
            .iter()
            .any(|variant| variant.name == "None")
        {
            return Err("invalid built-in Option None variant".into());
        }
        let result_value = result
            .value
            .ok_or("Option value has no LLVM value")?
            .into_struct_value();
        let tag = self
            .builder
            .build_extract_value(result_value, 0, "option.tag")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let function = self
            .current_function
            .ok_or("postfix `?` outside a function")?;
        let some_block = self.context.append_basic_block(function, "option.some");
        let none_block = self.context.append_basic_block(function, "option.none");
        let is_some = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                tag,
                self.context.i32_type().const_int(some_index as u64, false),
                "option.is_some",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_conditional_branch(is_some, some_block, none_block)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(none_block);
        let return_none_index = self.enums[return_id]
            .variants
            .iter()
            .position(|variant| variant.name == "None")
            .ok_or("invalid enclosing Option None variant")?;
        let return_enum = self.enum_types[return_id];
        let none_value = self
            .builder
            .build_insert_value(
                return_enum.const_zero(),
                self.context
                    .i32_type()
                    .const_int(return_none_index as u64, false),
                0,
                "option.propagated.none.tag",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_return(Some(&none_value))
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(some_block);
        let some_payload = self.enums[result_id]
            .variants
            .get(some_index)
            .and_then(|variant| variant.payload.first())
            .cloned()
            .ok_or("invalid built-in Option Some payload")?;
        let value_type = self.resolve_type(&some_payload, span)?;
        if value_type == ValueType::Unit {
            return Ok(TypedValue {
                value: None,
                ty: ValueType::Unit,
            });
        }
        let payload_tuple = self
            .builder
            .build_extract_value(result_value, some_index as u32 + 1, "option.some.payload")
            .map_err(|error| error.to_string())?
            .into_struct_value();
        let value = self
            .builder
            .build_extract_value(payload_tuple, 0, "option.some.value")
            .map_err(|error| error.to_string())?;
        Ok(TypedValue {
            value: Some(value),
            ty: value_type,
        })
    }
}
