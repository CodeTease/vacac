use super::super::*;

impl<'ctx> Codegen<'ctx> {
    pub(in crate::codegen) fn thread_runtime(
        &mut self,
        name: &str,
    ) -> Result<FunctionValue<'ctx>, Diagnostic> {
        if let Some(function) = self.module.get_function(name) {
            return Ok(function);
        }
        let ptr = self.context.ptr_type(AddressSpace::default());
        let void = self.context.void_type();
        let signature = match name {
            "vaca_thread_shutdown"
            | "vaca_thread_yield"
            | "vaca_thread_data_lock"
            | "vaca_thread_data_unlock" => void.fn_type(&[], false),
            "vaca_thread_init" => void.fn_type(&[self.context.i32_type().into()], false),
            "vaca_thread_start" | "vaca_mutex_init" => {
                self.context.i32_type().fn_type(&[ptr.into()], false)
            }
            "vaca_thread_join" => ptr.fn_type(&[ptr.into()], false),
            "vaca_mutex_lock" | "vaca_mutex_unlock" => void.fn_type(&[ptr.into()], false),
            _ => return Err(format!("unknown thread runtime function `{name}`").into()),
        };
        Ok(self.module.add_function(name, signature, None))
    }

    pub(in crate::codegen) fn emit_managed_data_lock(&mut self) -> Result<(), Diagnostic> {
        if self.threads_enabled {
            let lock = self.thread_runtime("vaca_thread_data_lock")?;
            self.builder
                .build_call(lock, &[], "")
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(in crate::codegen) fn emit_managed_data_unlock(&mut self) -> Result<(), Diagnostic> {
        if self.threads_enabled {
            let unlock = self.thread_runtime("vaca_thread_data_unlock")?;
            self.builder
                .build_call(unlock, &[], "")
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// VacaThread in runtime/vaca_threads.h. Typed result storage is a separate
    /// managed allocation so the native side never knows its layout.
    fn thread_control_layout(&self) -> StructType<'ctx> {
        let ptr = self.context.ptr_type(AddressSpace::default());
        self.context.struct_type(
            &[ptr.into(), ptr.into(), ptr.into(), ptr.into(), ptr.into()],
            false,
        )
    }

    fn thread_result_layout(&self, result: ValueType) -> StructType<'ctx> {
        let fields = self
            .llvm_type(result)
            .map(|ty| vec![ty])
            .unwrap_or_default();
        self.context.struct_type(&fields, false)
    }

    fn thread_control_scanner(&mut self) -> Result<Option<FunctionValue<'ctx>>, Diagnostic> {
        if !self.precise_gc {
            return Ok(None);
        }
        let scan = self.new_scanner("thread.control");
        let builder = self.context.create_builder();
        builder.position_at_end(self.context.append_basic_block(scan, "entry"));
        let control = scan.get_nth_param(0).unwrap().into_pointer_value();
        let ptr = self.context.ptr_type(AddressSpace::default());
        for (index, name) in [(2, "environment"), (4, "result")] {
            let slot = builder
                .build_struct_gep(self.thread_control_layout(), control, index, name)
                .map_err(|e| e.to_string())?;
            let value = builder
                .build_load(ptr, slot, "thread.managed")
                .map_err(|e| e.to_string())?;
            builder
                .build_call(self.gc_runtime("vaca_gc_mark"), &[value.into()], "")
                .map_err(|e| e.to_string())?;
        }
        builder.build_return(None).map_err(|e| e.to_string())?;
        Ok(Some(scan))
    }

    fn emit_thread_entry(
        &mut self,
        function_id: usize,
        result: ValueType,
    ) -> Result<FunctionValue<'ctx>, Diagnostic> {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let entry = self.module.add_function(
            &format!("vaca.thread.entry.{}", self.next_adapter_id),
            self.context
                .void_type()
                .fn_type(&[ptr.into(), ptr.into(), ptr.into()], false),
            Some(Linkage::Internal),
        );
        self.next_adapter_id += 1;
        let builder = self.context.create_builder();
        let saved = std::mem::replace(&mut self.builder, builder);
        let block = self.context.append_basic_block(entry, "entry");
        self.builder.position_at_end(block);
        let environment = entry.get_nth_param(0).unwrap();
        let control = entry.get_nth_param(1).unwrap().into_pointer_value();
        let result_pointer = entry.get_nth_param(2).unwrap().into_pointer_value();
        let code_slot = self
            .builder
            .build_struct_gep(self.thread_control_layout(), control, 1, "thread.function")
            .map_err(|e| e.to_string())?;
        let code = self
            .builder
            .build_load(ptr, code_slot, "thread.code")
            .map_err(|e| e.to_string())?
            .into_pointer_value();
        let returned = self
            .builder
            .build_indirect_call(
                self.llvm_function_type(function_id)?,
                code,
                &[environment.into()],
                "thread.result",
            )
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic();
        if result != ValueType::Unit {
            let slot = self
                .builder
                .build_struct_gep(
                    self.thread_result_layout(result),
                    result_pointer,
                    0,
                    "thread.result.slot",
                )
                .map_err(|e| e.to_string())?;
            self.builder
                .build_store(slot, returned.unwrap())
                .map_err(|e| e.to_string())?;
            if self.precise_gc {
                self.emit_gc_slot_barrier(slot, result)?;
            }
        }
        self.builder.build_return(None).map_err(|e| e.to_string())?;
        self.builder = saved;
        Ok(entry)
    }

    fn emit_thread_spawn(
        &mut self,
        args: &[Expr],
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let function = self.emit_expression(&args[0])?;
        let ValueType::Function(function_id) = function.ty else {
            return Err(Diagnostic::at(
                span.into(),
                "thread spawn requires a function value",
            ));
        };
        let result = self.function_shapes[function_id].return_type;
        let handle_type = self.return_type;
        let closure = function.value.unwrap().into_struct_value();
        let code = self
            .builder
            .build_extract_value(closure, 0, "thread.closure.code")
            .map_err(|e| e.to_string())?;
        let environment = self
            .builder
            .build_extract_value(closure, 1, "thread.closure.environment")
            .map_err(|e| e.to_string())?;

        let result_layout = self.thread_result_layout(result);
        let result_scanner = if self.precise_gc {
            self.gc_scanner(result)?
        } else {
            None
        };
        let result_pointer =
            self.allocate_managed_object(result_layout, result_scanner, "thread.result.storage")?;
        self.root_managed_pointer(result_pointer, false)?;
        let control_layout = self.thread_control_layout();
        let control_scanner = self.thread_control_scanner()?;
        let control =
            self.allocate_managed_object(control_layout, control_scanner, "thread.control")?;
        self.root_managed_pointer(control, false)?;
        let entry = self.emit_thread_entry(function_id, result)?;
        for (index, value) in [
            (0, entry.as_global_value().as_pointer_value()),
            (1, code.into_pointer_value()),
            (2, environment.into_pointer_value()),
            (4, result_pointer),
        ] {
            let slot = self
                .builder
                .build_struct_gep(control_layout, control, index, "thread.field")
                .map_err(|e| e.to_string())?;
            self.builder
                .build_store(slot, value)
                .map_err(|e| e.to_string())?;
        }
        let start = self.thread_runtime("vaca_thread_start")?;
        let status = self
            .builder
            .build_call(start, &[control.into()], "thread.start.status")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .unwrap()
            .into_int_value();
        self.emit_runtime_trap_unless_zero(status, span)?;

        let ValueType::Struct(handle_id) = handle_type else {
            return Err("thread spawn wrapper must return Thread<T>".into());
        };
        let handle = self
            .builder
            .build_insert_value(
                self.struct_types[handle_id].const_zero(),
                control,
                0,
                "thread.handle",
            )
            .map_err(|e| e.to_string())?;
        Ok(TypedValue {
            value: Some(handle.as_basic_value_enum()),
            ty: handle_type,
        })
    }

    fn emit_thread_join(
        &mut self,
        args: &[Expr],
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let handle = self.emit_expression(&args[0])?;
        let ValueType::Struct(handle_id) = handle.ty else {
            return Err(Diagnostic::at(
                span.into(),
                "thread join requires Thread<T>",
            ));
        };
        let control = self
            .builder
            .build_extract_value(
                handle.value.unwrap().into_struct_value(),
                0,
                "thread.join.control",
            )
            .map_err(|e| e.to_string())?
            .into_pointer_value();
        let join = self.thread_runtime("vaca_thread_join")?;
        let result_pointer = self
            .builder
            .build_call(join, &[control.into()], "thread.join.result")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .unwrap()
            .into_pointer_value();
        let failed = self
            .builder
            .build_is_null(result_pointer, "thread.join.failed")
            .map_err(|e| e.to_string())?;
        let function = self
            .current_function
            .ok_or("thread join outside function")?;
        let trap = self
            .context
            .append_basic_block(function, "thread.join.trap");
        let ready = self
            .context
            .append_basic_block(function, "thread.join.ready");
        self.builder
            .build_conditional_branch(failed, trap, ready)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(trap);
        self.builder
            .build_call(
                self.runtime_exit_function(),
                &[self.context.i32_type().const_int(1, false).into()],
                "",
            )
            .map_err(|e| e.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(ready);

        let result = self.return_type;
        if handle_id >= self.structs.len() {
            return Err("invalid thread handle type".into());
        }
        if result == ValueType::Unit {
            return Ok(TypedValue {
                value: None,
                ty: result,
            });
        }
        let value = self
            .builder
            .build_load(
                self.llvm_type(result).unwrap(),
                result_pointer,
                "thread.join.value",
            )
            .map_err(|e| e.to_string())?;
        Ok(TypedValue {
            value: Some(value),
            ty: result,
        })
    }

    fn emit_mutex_new(&mut self, span: Span) -> Result<TypedValue<'ctx>, Diagnostic> {
        let handle_type = self.return_type;
        let ValueType::Struct(handle_id) = handle_type else {
            return Err(Diagnostic::at(
                span.into(),
                "mutex wrapper must return Mutex",
            ));
        };
        let ptr = self.context.ptr_type(AddressSpace::default());
        let control = self.allocate_managed_object(
            self.context.struct_type(&[ptr.into()], false),
            None,
            "mutex.control",
        )?;
        self.root_managed_pointer(control, false)?;
        let init = self.thread_runtime("vaca_mutex_init")?;
        let status = self
            .builder
            .build_call(init, &[control.into()], "mutex.init.status")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .unwrap()
            .into_int_value();
        self.emit_runtime_trap_unless_zero(status, span)?;
        let handle = self
            .builder
            .build_insert_value(
                self.struct_types[handle_id].const_zero(),
                control,
                0,
                "mutex.handle",
            )
            .map_err(|e| e.to_string())?;
        Ok(TypedValue {
            value: Some(handle.as_basic_value_enum()),
            ty: handle_type,
        })
    }

    fn emit_mutex_operation(
        &mut self,
        name: &str,
        args: &[Expr],
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let mutex = self.emit_expression(&args[0])?;
        let control = self
            .builder
            .build_extract_value(mutex.value.unwrap().into_struct_value(), 0, "mutex.control")
            .map_err(|e| e.to_string())?
            .into_pointer_value();
        let runtime = self.thread_runtime(if name == "__std_mutex_lock" {
            "vaca_mutex_lock"
        } else {
            "vaca_mutex_unlock"
        })?;
        self.builder
            .build_call(runtime, &[control.into()], "")
            .map_err(|e| e.to_string())?;
        Ok(TypedValue {
            value: None,
            ty: ValueType::Unit,
        })
    }

    pub(in crate::codegen) fn emit_mutex_intrinsic(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<Option<TypedValue<'ctx>>, Diagnostic> {
        match name {
            "__std_mutex_new" => self.emit_mutex_new(span).map(Some),
            "__std_mutex_lock" | "__std_mutex_unlock" => {
                self.emit_mutex_operation(name, args).map(Some)
            }
            _ => Ok(None),
        }
    }

    pub(in crate::codegen) fn emit_thread_intrinsic(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<Option<TypedValue<'ctx>>, Diagnostic> {
        match name {
            "__std_thread_spawn" => self.emit_thread_spawn(args, span).map(Some),
            "__std_thread_join" => self.emit_thread_join(args, span).map(Some),
            "__std_thread_yield" => {
                let runtime = self.thread_runtime("vaca_thread_yield")?;
                self.builder
                    .build_call(runtime, &[], "")
                    .map_err(|e| e.to_string())?;
                Ok(Some(TypedValue {
                    value: None,
                    ty: ValueType::Unit,
                }))
            }
            _ => Ok(None),
        }
    }
}
