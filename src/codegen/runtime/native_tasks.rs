use super::super::*;

impl<'ctx> Codegen<'ctx> {
    /// Managed NativeTask<T> storage. `job` is an executor-local native handle;
    /// `state` is zero while pending and one after its scalar result is stored.
    pub(in crate::codegen) fn native_task_layout(
        &self,
        result: ValueType,
    ) -> Result<StructType<'ctx>, Diagnostic> {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let mut fields = vec![ptr.into(), self.i64_type().into()];
        if let Some(result) = self.llvm_type(result) {
            fields.push(result);
        }
        Ok(self.context.struct_type(&fields, false))
    }

    pub(in crate::codegen) fn native_job_runtime(
        &mut self,
        name: &str,
    ) -> Result<FunctionValue<'ctx>, Diagnostic> {
        if name == "free" {
            self.reject_runtime_libc_collisions(&["free"], "native task results")?;
        }
        if let Some(function) = self.module.get_function(name) {
            return Ok(function);
        }
        let ptr = self.context.ptr_type(AddressSpace::default());
        let int = self.i64_type();
        let c_int = self.context.i32_type();
        let void = self.context.void_type();
        let signature = match name {
            "vaca_native_job_submit" => ptr.fn_type(&[ptr.into(), ptr.into(), int.into()], false),
            "vaca_native_job_ready" | "vaca_native_job_status" => {
                c_int.fn_type(&[ptr.into()], false)
            }
            "vaca_native_job_take_result" => ptr.fn_type(&[ptr.into(), ptr.into()], false),
            "vaca_native_job_release" => void.fn_type(&[ptr.into()], false),
            "free" => void.fn_type(&[ptr.into()], false),
            _ => return Err(format!("unknown native-job runtime function `{name}`").into()),
        };
        let function = self.module.add_function(name, signature, None);
        Ok(function)
    }

    pub(in crate::codegen) fn emit_async_native_stub(
        &mut self,
        name: &str,
    ) -> Result<(), Diagnostic> {
        let function = self
            .async_native_functions
            .get(name)
            .cloned()
            .ok_or_else(|| {
                Diagnostic::from(format!("missing async_native declaration `{name}`"))
            })?;
        let callback_type = {
            let ptr = self.context.ptr_type(AddressSpace::default());
            ptr.fn_type(
                &[ptr.into(), self.i64_type().into(), ptr.into(), ptr.into()],
                false,
            )
        };
        let callback = self
            .module
            .add_function(&function.link_name, callback_type, None);
        self.mark_not_builtin(callback)?;
        let stub = self.module.add_function(
            &format!("vaca.native.call.{name}"),
            self.llvm_fn_type(
                &self
                    .signatures
                    .get(name)
                    .ok_or("missing async_native signature")?
                    .0,
                self.signatures
                    .get(name)
                    .ok_or("missing async_native signature")?
                    .1,
            )?,
            Some(Linkage::Internal),
        );
        self.functions.insert(name.to_owned(), stub);
        let saved_block = self.builder.get_insert_block();
        let saved_function = self.current_function.replace(stub);
        // Lazy stub emission happens while lowering a caller. Its roots belong
        // to that caller, not to this independent submission wrapper.
        let saved_gc_frame = std::mem::take(&mut self.gc_frame);
        let entry = self.context.append_basic_block(stub, "entry");
        self.builder.position_at_end(entry);

        let params = self
            .signatures
            .get(name)
            .ok_or("missing async_native signature")?
            .0
            .clone();
        let ValueType::NativeTask(index) = self
            .signatures
            .get(name)
            .ok_or("missing async_native signature")?
            .1
        else {
            return Err("async_native public return is not NativeTask".into());
        };
        let result = self.native_task_types[index];
        let input_fields = params
            .iter()
            .map(|ty| {
                self.llvm_type(*ty)
                    .ok_or_else(|| Diagnostic::from("native input has no LLVM type"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let input_layout = self.context.struct_type(&input_fields, true);
        let input = self.create_entry_alloca_of_type(input_layout.into(), "native.input")?;
        for (index, _) in params.iter().enumerate() {
            let slot = self
                .builder
                .build_struct_gep(input_layout, input, index as u32, "native.input.slot")
                .map_err(|error| error.to_string())?;
            let value = stub
                .get_nth_param(index as u32)
                .ok_or("native declaration parameter missing")?;
            let store = self
                .builder
                .build_store(slot, value)
                .map_err(|error| error.to_string())?;
            store.set_alignment(1).map_err(|error| error.to_string())?;
        }

        let submit = self.native_job_runtime("vaca_native_job_submit")?;
        let job = self
            .builder
            .build_call(
                submit,
                &[
                    callback.as_global_value().as_pointer_value().into(),
                    input.into(),
                    input_layout
                        .size_of()
                        .ok_or("native input layout has no size")?
                        .into(),
                ],
                "native.job",
            )
            .map_err(|error| error.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("native submission returned void")?
            .into_pointer_value();
        self.emit_runtime_trap_if_null(job, function.span, "native job submission failed")?;

        let task_layout = self.native_task_layout(result)?;
        // async_native transport is scalar-only, so neither the native handle
        // nor the completed result needs a GC scanner.
        let task = self.allocate_managed_object(task_layout, None, "native.task")?;
        self.root_managed_pointer(task, false)?;
        let job_slot = self
            .builder
            .build_struct_gep(task_layout, task, 0, "native.job.slot")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_store(job_slot, job)
            .map_err(|error| error.to_string())?;
        if self.precise_gc {
            let ptr = self.context.ptr_type(AddressSpace::default());
            let finalize = self.module.add_function(
                &format!("vaca.native.finalize.{name}"),
                self.context.void_type().fn_type(&[ptr.into()], false),
                Some(Linkage::Internal),
            );
            let saved_finalize_block = self.builder.get_insert_block();
            let saved_finalize_function = self.current_function.replace(finalize);
            let finalize_entry = self.context.append_basic_block(finalize, "entry");
            self.builder.position_at_end(finalize_entry);
            let finalized_task = finalize.get_nth_param(0).unwrap().into_pointer_value();
            let finalize_job_slot = self
                .builder
                .build_struct_gep(task_layout, finalized_task, 0, "native.finalize.job.slot")
                .map_err(|error| error.to_string())?;
            let finalize_job = self
                .builder
                .build_load(ptr, finalize_job_slot, "native.finalize.job")
                .map_err(|error| error.to_string())?;
            let release = self.native_job_runtime("vaca_native_job_release")?;
            self.builder
                .build_call(release, &[finalize_job.into()], "")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(finalize_job_slot, ptr.const_null())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(None)
                .map_err(|error| error.to_string())?;
            if let Some(block) = saved_finalize_block {
                self.builder.position_at_end(block);
            }
            self.current_function = saved_finalize_function;
            let set_finalizer = self.gc_runtime("vaca_gc_set_finalizer");
            self.builder
                .build_call(
                    set_finalizer,
                    &[
                        task.into(),
                        finalize.as_global_value().as_pointer_value().into(),
                    ],
                    "",
                )
                .map_err(|error| error.to_string())?;
        }
        self.builder
            .build_return(Some(&task))
            .map_err(|error| error.to_string())?;
        self.finish_gc_frame(stub)?;
        self.gc_frame = saved_gc_frame;
        self.current_function = saved_function;
        if let Some(block) = saved_block {
            self.builder.position_at_end(block);
        }
        Ok(())
    }

    fn emit_runtime_trap_if_null(
        &mut self,
        pointer: PointerValue<'ctx>,
        _span: Span,
        _operation: &str,
    ) -> Result<(), Diagnostic> {
        let failed = self
            .builder
            .build_is_null(pointer, "native.failed")
            .map_err(|error| error.to_string())?;
        let function = self
            .current_function
            .ok_or("native operation outside function")?;
        let trap = self.context.append_basic_block(function, "native.trap");
        let success = self.context.append_basic_block(function, "native.success");
        self.builder
            .build_conditional_branch(failed, trap, success)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(trap);
        self.builder
            .build_call(
                self.runtime_exit_function(),
                &[self.context.i32_type().const_int(1, false).into()],
                "",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(success);
        Ok(())
    }

    pub(in crate::codegen) fn emit_native_await(
        &mut self,
        task: &TypedValue<'ctx>,
        result: ValueType,
        span: Span,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let ValueType::NativeTask(index) = task.ty else {
            return Err("internal error: await operand is not a native task".into());
        };
        if self.native_task_types[index] != result {
            return Err("internal error: native await result type mismatch".into());
        }
        let task_pointer = task
            .value
            .ok_or("native task has no handle")?
            .into_pointer_value();
        self.root_value(task)?;
        let layout = self.native_task_layout(result)?;
        let state_slot = self
            .builder
            .build_struct_gep(layout, task_pointer, 1, "native.state.slot")
            .map_err(|error| error.to_string())?;
        let function = self.current_function.ok_or("await outside function")?;
        let poll = self
            .context
            .append_basic_block(function, "native.await.poll");
        let check = self
            .context
            .append_basic_block(function, "native.await.check");
        let pending = self
            .context
            .append_basic_block(function, "native.await.pending");
        let ready = self
            .context
            .append_basic_block(function, "native.await.ready");
        let complete = self
            .context
            .append_basic_block(function, "native.await.complete");

        self.builder
            .build_unconditional_branch(poll)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(poll);
        let state = self
            .builder
            .build_load(self.i64_type(), state_slot, "native.state")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let is_complete = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                state,
                self.i64_type().const_zero(),
                "native.complete",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_conditional_branch(is_complete, complete, check)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(check);
        let job_slot = self
            .builder
            .build_struct_gep(layout, task_pointer, 0, "native.await.job.slot")
            .map_err(|error| error.to_string())?;
        let job = self
            .builder
            .build_load(
                self.context.ptr_type(AddressSpace::default()),
                job_slot,
                "native.await.job",
            )
            .map_err(|error| error.to_string())?
            .into_pointer_value();
        let ready_runtime = self.native_job_runtime("vaca_native_job_ready")?;
        let job_ready = self
            .builder
            .build_call(ready_runtime, &[job.into()], "native.await.ready")
            .map_err(|error| error.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("native readiness returned void")?
            .into_int_value();
        let is_ready = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                job_ready,
                self.context.i32_type().const_zero(),
                "native.await.is_ready",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_conditional_branch(is_ready, ready, pending)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(pending);
        let await_native = self.task_runtime("vaca_task_await_native")?;
        self.builder
            .build_call(await_native, &[job.into()], "")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unconditional_branch(poll)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(ready);
        let status_runtime = self.native_job_runtime("vaca_native_job_status")?;
        let status = self
            .builder
            .build_call(status_runtime, &[job.into()], "native.status")
            .map_err(|error| error.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("native status returned void")?
            .into_int_value();
        self.emit_runtime_trap_unless_zero(status, span)?;
        let size_slot =
            self.create_entry_alloca_of_type(self.i64_type().into(), "native.output.size")?;
        let take_result = self.native_job_runtime("vaca_native_job_take_result")?;
        let output = self
            .builder
            .build_call(
                take_result,
                &[job.into(), size_slot.into()],
                "native.output",
            )
            .map_err(|error| error.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("native result transfer returned void")?
            .into_pointer_value();
        if result != ValueType::Unit {
            self.emit_runtime_trap_if_null(output, span, "missing native task result")?;
            let expected_size = self
                .llvm_type(result)
                .unwrap()
                .size_of()
                .ok_or("native result layout has no size")?;
            let output_size = self
                .builder
                .build_load(self.i64_type(), size_slot, "native.output.size.value")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let wrong_size = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    output_size,
                    expected_size,
                    "native.output.wrong_size",
                )
                .map_err(|error| error.to_string())?;
            let invalid = self
                .context
                .append_basic_block(function, "native.output.invalid");
            let valid = self
                .context
                .append_basic_block(function, "native.output.valid");
            self.builder
                .build_conditional_branch(wrong_size, invalid, valid)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(invalid);
            self.builder
                .build_call(
                    self.runtime_exit_function(),
                    &[self.context.i32_type().const_int(1, false).into()],
                    "",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unreachable()
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(valid);
            let value = self
                .builder
                .build_load(self.llvm_type(result).unwrap(), output, "native.result")
                .map_err(|error| error.to_string())?;
            let result_slot = self
                .builder
                .build_struct_gep(layout, task_pointer, 2, "native.result.slot")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(result_slot, value)
                .map_err(|error| error.to_string())?;
            self.emit_gc_slot_barrier(result_slot, result)?;
        }
        let free = self.native_job_runtime("free")?;
        let release = self.native_job_runtime("vaca_native_job_release")?;
        self.builder
            .build_call(free, &[output.into()], "")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_call(release, &[job.into()], "")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_store(
                job_slot,
                self.context.ptr_type(AddressSpace::default()).const_null(),
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_store(state_slot, self.i64_type().const_int(1, false))
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unconditional_branch(complete)
            .map_err(|error| error.to_string())?;

        self.builder.position_at_end(complete);
        let value = if result == ValueType::Unit {
            None
        } else {
            let result_slot = self
                .builder
                .build_struct_gep(layout, task_pointer, 2, "native.result.slot")
                .map_err(|error| error.to_string())?;
            Some(
                self.builder
                    .build_load(
                        self.llvm_type(result).unwrap(),
                        result_slot,
                        "native.memoized",
                    )
                    .map_err(|error| error.to_string())?,
            )
        };
        Ok(TypedValue { value, ty: result })
    }
}
