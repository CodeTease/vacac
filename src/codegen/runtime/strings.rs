use super::super::*;

impl<'ctx> Codegen<'ctx> {
    pub(in crate::codegen) fn strlen_function(&self) -> FunctionValue<'ctx> {
        let pointer_type = self.context.ptr_type(AddressSpace::default());
        let size_type = self.i64_type();
        self.module.get_function("strlen").unwrap_or_else(|| {
            self.module.add_function(
                "strlen",
                size_type.fn_type(&[pointer_type.into()], false),
                None,
            )
        })
    }

    pub(in crate::codegen) fn memcpy_function(&self) -> FunctionValue<'ctx> {
        let pointer_type = self.context.ptr_type(AddressSpace::default());
        let size_type = self.i64_type();
        self.module.get_function("memcpy").unwrap_or_else(|| {
            self.module.add_function(
                "memcpy",
                pointer_type.fn_type(
                    &[pointer_type.into(), pointer_type.into(), size_type.into()],
                    false,
                ),
                None,
            )
        })
    }

    pub(in crate::codegen) fn ensure_string_concat_builtin(&mut self) -> Result<(), Diagnostic> {
        if self.module.get_function("vaca_str_concat").is_some() {
            return Ok(());
        }
        let saved = self.builder.get_insert_block();
        let result = self.emit_string_concat_builtin();
        if let Some(block) = saved {
            self.builder.position_at_end(block);
        }
        result
    }

    pub(in crate::codegen) fn string_concat_function(
        &mut self,
    ) -> Result<FunctionValue<'ctx>, Diagnostic> {
        self.ensure_string_concat_builtin()?;
        self.module
            .get_function("vaca_str_concat")
            .ok_or_else(|| "missing string concatenation runtime function".into())
    }

    pub(in crate::codegen) fn emit_string_concat_builtin(&mut self) -> Result<(), Diagnostic> {
        let pointer_type = self.context.ptr_type(AddressSpace::default());
        let size_type = self.i64_type();
        let string_length = self.strlen_function();
        let allocate = self.byte_allocator()?;
        let copy = self.memcpy_function();
        let exit = self.runtime_exit_function();
        let function = self.module.add_function(
            "vaca_str_concat",
            pointer_type.fn_type(&[pointer_type.into(), pointer_type.into()], false),
            None,
        );
        let entry = self.context.append_basic_block(function, "entry");
        let invalid_size = self.context.append_basic_block(function, "size.error");
        let allocate_block = self.context.append_basic_block(function, "allocate");
        let copy_block = self.context.append_basic_block(function, "copy");

        self.builder.position_at_end(entry);
        let left = function.get_nth_param(0).ok_or("missing left string")?;
        let right = function.get_nth_param(1).ok_or("missing right string")?;
        let left_length = self
            .builder
            .build_call(string_length, &[left.into()], "str.left.length")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("internal error: strlen returned void")?
            .into_int_value();
        let right_length = self
            .builder
            .build_call(string_length, &[right.into()], "str.right.length")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("internal error: strlen returned void")?
            .into_int_value();
        let max_payload_length = self
            .builder
            .build_int_sub(
                size_type.const_all_ones(),
                size_type.const_int(1, false),
                "str.maximum.payload.length",
            )
            .map_err(|e| e.to_string())?;
        let available = self
            .builder
            .build_int_sub(max_payload_length, left_length, "str.available")
            .map_err(|e| e.to_string())?;
        let left_too_long = self
            .builder
            .build_int_compare(
                IntPredicate::UGT,
                left_length,
                max_payload_length,
                "str.left.too.long",
            )
            .map_err(|e| e.to_string())?;
        let right_too_long = self
            .builder
            .build_int_compare(
                IntPredicate::UGT,
                right_length,
                available,
                "str.right.too.long",
            )
            .map_err(|e| e.to_string())?;
        let size_overflow = self
            .builder
            .build_or(left_too_long, right_too_long, "str.size.overflow")
            .map_err(|e| e.to_string())?;
        self.builder
            .build_conditional_branch(size_overflow, invalid_size, allocate_block)
            .map_err(|e| e.to_string())?;

        self.builder.position_at_end(invalid_size);
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "str.size.exit",
            )
            .map_err(|e| e.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|e| e.to_string())?;

        self.builder.position_at_end(allocate_block);
        let combined_length = self
            .builder
            .build_int_add(left_length, right_length, "str.combined.length")
            .map_err(|e| e.to_string())?;
        let allocation_size = self
            .builder
            .build_int_add(
                combined_length,
                size_type.const_int(1, false),
                "str.allocation.size",
            )
            .map_err(|e| e.to_string())?;
        // The allocation can collect. Both inputs are managed arguments that
        // the generated caller roots until this call returns, so the copies
        // below still read valid bytes.
        let result = self
            .builder
            .build_call(
                allocate,
                &[pointer_type.const_null().into(), allocation_size.into()],
                "str.allocation",
            )
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("internal error: allocator returned void")?
            .into_pointer_value();
        self.builder
            .build_unconditional_branch(copy_block)
            .map_err(|e| e.to_string())?;

        self.builder.position_at_end(copy_block);
        self.builder
            .build_call(
                copy,
                &[result.into(), left.into(), left_length.into()],
                "str.copy.left",
            )
            .map_err(|e| e.to_string())?;
        let byte_type = self.context.i8_type();
        let right_destination = unsafe {
            self.builder
                .build_gep(byte_type, result, &[left_length], "str.right.destination")
        }
        .map_err(|e| e.to_string())?;
        self.builder
            .build_call(
                copy,
                &[right_destination.into(), right.into(), right_length.into()],
                "str.copy.right",
            )
            .map_err(|e| e.to_string())?;
        let terminator = unsafe {
            self.builder.build_gep(
                byte_type,
                right_destination,
                &[right_length],
                "str.terminator",
            )
        }
        .map_err(|e| e.to_string())?;
        self.builder
            .build_store(terminator, byte_type.const_zero())
            .map_err(|e| e.to_string())?;
        self.builder
            .build_return(Some(&result))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Wrap an extern function that returns `str` so a `NULL` C string cannot
    /// enter Vaca as a non-null `str`. The wrapper is created only when the
    /// declaration is actually called or used as a value, so an unused extern
    /// does not reference the C symbol.
    pub(in crate::codegen) fn emit_c_string_wrapper(
        &mut self,
        name: &str,
    ) -> Result<(), Diagnostic> {
        let function = self
            .extern_string_functions
            .get(name)
            .cloned()
            .ok_or_else(|| {
                Diagnostic::new(format!("missing extern string declaration `{name}`"))
            })?;
        let link = self
            .module
            .get_function(&function.link_name)
            .ok_or_else(|| {
                Diagnostic::at(
                    function.span.into(),
                    format!("missing C symbol `{}`", function.link_name),
                )
            })?;
        let wrapper_name = format!("vaca.extern.str.{}", self.c_string_wrappers.len());
        let wrapper =
            self.module
                .add_function(&wrapper_name, link.get_type(), Some(Linkage::Internal));
        let saved = self.builder.get_insert_block();
        let entry = self.context.append_basic_block(wrapper, "entry");
        let failure = self.context.append_basic_block(wrapper, "string.null");
        let success = self.context.append_basic_block(wrapper, "string.valid");

        self.builder.position_at_end(entry);
        let mut arguments = Vec::with_capacity(function.params.len());
        for parameter in 0..function.params.len() {
            arguments.push(
                wrapper
                    .get_nth_param(parameter as u32)
                    .ok_or("extern string wrapper parameter missing")?
                    .into(),
            );
        }
        let result = self
            .builder
            .build_call(link, &arguments, "extern.string")
            .map_err(|error| error.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("extern string call returned void")?
            .into_pointer_value();
        let is_null = self
            .builder
            .build_is_null(result, "extern.string.null")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_conditional_branch(is_null, failure, success)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(failure);
        let exit = self.runtime_exit_function();
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "extern.string.exit",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(success);
        self.builder
            .build_return(Some(&result))
            .map_err(|error| error.to_string())?;
        if let Some(saved) = saved {
            self.builder.position_at_end(saved);
        }
        self.functions.insert(function.name.clone(), wrapper);
        self.c_string_wrappers
            .insert(function.name.clone(), wrapper);
        Ok(())
    }

    pub(in crate::codegen) fn strcmp_function(&self) -> FunctionValue<'ctx> {
        self.module.get_function("strcmp").unwrap_or_else(|| {
            let ptr = self.context.ptr_type(AddressSpace::default());
            let strcmp_type = self
                .context
                .i32_type()
                .fn_type(&[ptr.into(), ptr.into()], false);
            self.module.add_function("strcmp", strcmp_type, None)
        })
    }

    pub(in crate::codegen) fn string_literal(
        &mut self,
        value: &str,
    ) -> Result<PointerValue<'ctx>, Diagnostic> {
        if let Some(pointer) = self.string_literals.get(value) {
            return Ok(*pointer);
        }
        let name = format!("vaca_str.{}", self.string_literals.len());
        let pointer = self
            .builder
            .build_global_string_ptr(value, &name)
            .map_err(|e| e.to_string())?
            .as_pointer_value();
        self.string_literals.insert(value.to_owned(), pointer);
        Ok(pointer)
    }

    pub(in crate::codegen) fn emit_c_main_wrapper(
        &mut self,
        program: &Program,
    ) -> Result<(), Diagnostic> {
        let vaca_main = *self.functions.get("main").ok_or("missing main function")?;
        let pointer = self.context.ptr_type(AddressSpace::default());
        let wrapper_type = self
            .context
            .i32_type()
            .fn_type(&[self.context.i32_type().into(), pointer.into()], false);
        let wrapper = self.module.add_function("main", wrapper_type, None);
        let entry = self.context.append_basic_block(wrapper, "entry");
        self.builder.position_at_end(entry);
        let argc = wrapper
            .get_nth_param(0)
            .ok_or("missing argc")?
            .into_int_value();
        let argv = wrapper.get_nth_param(1).ok_or("missing argv")?;
        if let Some(argc_global) = self.module.get_global("vaca_std_argc") {
            let argc_i64 = self
                .builder
                .build_int_s_extend(argc, self.i64_type(), "argc.value")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(argc_global.as_pointer_value(), argc_i64)
                .map_err(|error| error.to_string())?;
        }
        if let Some(argv_global) = self.module.get_global("vaca_std_argv") {
            self.builder
                .build_store(argv_global.as_pointer_value(), argv)
                .map_err(|error| error.to_string())?;
        }
        if self.precise_gc {
            let globals = self.gc_global_scanner(program)?;
            let finalize = self
                .context
                .i32_type()
                .const_int(self.finalize_gc as u64, false);
            self.builder
                .build_call(
                    self.gc_runtime("vaca_gc_init"),
                    &[self.gc_scanner_pointer(globals).into(), finalize.into()],
                    "",
                )
                .map_err(|e| e.to_string())?;
        }
        let task_init = self.task_runtime("vaca_task_init_current")?;
        let task_status = self
            .builder
            .build_call(task_init, &[], "task.init.status")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("task runtime initialization returned void")?
            .into_int_value();
        let init_failed = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::NE,
                task_status,
                self.context.i32_type().const_zero(),
                "task.init.failed",
            )
            .map_err(|e| e.to_string())?;
        let init_trap = self.context.append_basic_block(wrapper, "task.init.trap");
        let init_ready = self.context.append_basic_block(wrapper, "task.init.ready");
        self.builder
            .build_conditional_branch(init_failed, init_trap, init_ready)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(init_trap);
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
        self.builder.position_at_end(init_ready);
        let thread_init = self.thread_runtime("vaca_thread_init")?;
        self.builder
            .build_call(
                thread_init,
                &[self
                    .context
                    .i32_type()
                    .const_int(self.threads_enabled as u64, false)
                    .into()],
                "",
            )
            .map_err(|e| e.to_string())?;
        let result = self
            .builder
            .build_call(vaca_main, &[], "vaca_result")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("internal error: Vaca main returned void")?
            .into_int_value();
        let task_shutdown = self.task_runtime("vaca_task_shutdown")?;
        let shutdown_status = self
            .builder
            .build_call(task_shutdown, &[], "task.shutdown.status")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("task runtime shutdown returned void")?
            .into_int_value();
        let shutdown_failed = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::NE,
                shutdown_status,
                self.context.i32_type().const_zero(),
                "task.shutdown.failed",
            )
            .map_err(|e| e.to_string())?;
        let shutdown_trap = self
            .context
            .append_basic_block(wrapper, "task.shutdown.trap");
        let shutdown_ready = self
            .context
            .append_basic_block(wrapper, "task.shutdown.ready");
        self.builder
            .build_conditional_branch(shutdown_failed, shutdown_trap, shutdown_ready)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(shutdown_trap);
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
        self.builder.position_at_end(shutdown_ready);
        let thread_shutdown = self.thread_runtime("vaca_thread_shutdown")?;
        self.builder
            .build_call(thread_shutdown, &[], "")
            .map_err(|e| e.to_string())?;
        let process_shutdown = self.task_runtime("vaca_task_process_shutdown")?;
        self.builder
            .build_call(process_shutdown, &[], "")
            .map_err(|e| e.to_string())?;
        if self.precise_gc {
            self.builder
                .build_call(self.gc_runtime("vaca_gc_finish"), &[], "")
                .map_err(|e| e.to_string())?;
        }
        let process_status = self
            .builder
            .build_int_truncate(result, self.context.i32_type(), "process.status")
            .map_err(|e| e.to_string())?;
        self.builder
            .build_return(Some(&process_status))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
