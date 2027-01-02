use super::super::*;

impl<'ctx> Codegen<'ctx> {
    /// Common prefix shared with runtime/vaca_concurrency.h. The typed pending
    /// child and result fields follow this prefix in each Future<T> layout.
    pub(in crate::codegen) fn future_layout(
        &self,
        result: ValueType,
    ) -> Result<StructType<'ctx>, Diagnostic> {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let mut fields = vec![
            ptr.into(),             // coroutine body
            ptr.into(),             // argument environment
            ptr.into(),             // native scheduler task
            ptr.into(),             // owning executor
            self.i64_type().into(), // ready state
            ptr.into(),             // pending awaited child
        ];
        if let Some(result) = self.llvm_type(result) {
            fields.push(result);
        }
        Ok(self.context.struct_type(&fields, false))
    }

    pub(in crate::codegen) fn task_runtime(
        &mut self,
        name: &str,
    ) -> Result<FunctionValue<'ctx>, Diagnostic> {
        if let Some(function) = self.module.get_function(name) {
            return Ok(function);
        }
        let ptr = self.context.ptr_type(AddressSpace::default());
        let int = self.i64_type();
        let void = self.context.void_type();
        let signature = match name {
            "vaca_task_init" => self.context.i32_type().fn_type(&[int.into()], false),
            "vaca_task_init_current" => self.context.i32_type().fn_type(&[], false),
            "vaca_task_owner" => ptr.fn_type(&[], false),
            "vaca_task_shutdown" | "vaca_task_process_shutdown" => {
                self.context.i32_type().fn_type(&[], false)
            }
            "vaca_task_spawn" | "vaca_task_block_on" => {
                self.context.i32_type().fn_type(&[ptr.into()], false)
            }
            "vaca_task_await" => void.fn_type(&[ptr.into()], false),
            "vaca_task_await_native" => void.fn_type(&[ptr.into()], false),
            "vaca_task_yield_now" => void.fn_type(&[], false),
            "vaca_task_sleep_millis" => void.fn_type(&[int.into()], false),
            _ => return Err(format!("unknown task runtime function `{name}`").into()),
        };
        Ok(self.module.add_function(name, signature, None))
    }

    pub(in crate::codegen) fn allocate_managed_object(
        &mut self,
        layout: StructType<'ctx>,
        scanner: Option<FunctionValue<'ctx>>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, Diagnostic> {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let size = layout.size_of().ok_or("future layout has no size")?;
        let allocate = if self.precise_gc {
            self.gc_runtime("vaca_gc_alloc")
        } else {
            if self.module.get_function("vaca_alloc").is_none() {
                let saved = self.builder.get_insert_block();
                let result = self.emit_allocator_builtin();
                if let Some(block) = saved {
                    self.builder.position_at_end(block);
                }
                result?;
            }
            self.module
                .get_function("vaca_alloc")
                .ok_or("missing legacy allocator")?
        };
        let mut arguments = vec![size.into()];
        if self.precise_gc {
            arguments.push(self.gc_scanner_pointer(scanner).into());
        } else {
            arguments.insert(0, ptr.const_null().into());
        }
        let pointer = self
            .builder
            .build_call(allocate, &arguments, name)
            .map_err(|error| error.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("managed allocator returned void")?
            .into_pointer_value();
        self.builder
            .build_store(pointer, layout.const_zero())
            .map_err(|error| error.to_string())?;
        Ok(pointer)
    }

    /// A future's own typed scanner marks its environment, reserved child slot,
    /// and completed result. The scheduler separately roots the Future handle
    /// while its native coroutine exists, including when no source handle
    /// remains. An awaited child is retained by the parent's saved stack root;
    /// the child slot is reserved for a future direct parent/child link.
    pub(in crate::codegen) fn future_scanner(
        &mut self,
        result: ValueType,
    ) -> Result<Option<FunctionValue<'ctx>>, Diagnostic> {
        if !self.precise_gc {
            return Ok(None);
        }
        let result_scanner = self.gc_scanner(result)?;
        let scan = self.new_scanner("future");
        let builder = self.context.create_builder();
        let entry = self.context.append_basic_block(scan, "entry");
        let ready = self.context.append_basic_block(scan, "ready");
        let end = self.context.append_basic_block(scan, "end");
        let layout = self.future_layout(result)?;
        let future = scan.get_nth_param(0).unwrap().into_pointer_value();
        builder.position_at_end(entry);
        let environment = builder
            .build_struct_gep(layout, future, 1, "future.environment.slot")
            .map_err(|e| e.to_string())?;
        let environment = builder
            .build_load(
                self.context.ptr_type(AddressSpace::default()),
                environment,
                "future.environment",
            )
            .map_err(|e| e.to_string())?;
        builder
            .build_call(self.gc_runtime("vaca_gc_mark"), &[environment.into()], "")
            .map_err(|e| e.to_string())?;
        let child = builder
            .build_struct_gep(layout, future, 5, "future.child.slot")
            .map_err(|e| e.to_string())?;
        let child_value = builder
            .build_load(
                self.context.ptr_type(AddressSpace::default()),
                child,
                "future.child",
            )
            .map_err(|e| e.to_string())?;
        builder
            .build_call(self.gc_runtime("vaca_gc_mark"), &[child_value.into()], "")
            .map_err(|e| e.to_string())?;
        let state_slot = builder
            .build_struct_gep(layout, future, 4, "future.state.slot")
            .map_err(|e| e.to_string())?;
        let state = builder
            .build_load(self.i64_type(), state_slot, "future.state")
            .map_err(|e| e.to_string())?
            .into_int_value();
        let is_ready = builder
            .build_int_compare(
                IntPredicate::EQ,
                state,
                self.i64_type().const_int(2, false),
                "future.ready",
            )
            .map_err(|e| e.to_string())?;
        if let Some(result_scanner) = result_scanner {
            let result_slot = builder
                .build_struct_gep(layout, future, 6, "future.result.slot")
                .map_err(|e| e.to_string())?;
            builder
                .build_conditional_branch(is_ready, ready, end)
                .map_err(|e| e.to_string())?;
            builder.position_at_end(ready);
            builder
                .build_call(result_scanner, &[result_slot.into()], "")
                .map_err(|e| e.to_string())?;
            builder
                .build_unconditional_branch(end)
                .map_err(|e| e.to_string())?;
        } else {
            builder
                .build_unconditional_branch(end)
                .map_err(|e| e.to_string())?;
            builder.position_at_end(ready);
            builder.build_unreachable().map_err(|e| e.to_string())?;
        }
        builder.position_at_end(end);
        builder.build_return(None).map_err(|e| e.to_string())?;
        Ok(Some(scan))
    }

    pub(in crate::codegen) fn emit_async_stubs(
        &mut self,
        program: &Program,
    ) -> Result<(), Diagnostic> {
        for function in program
            .functions
            .iter()
            .filter(|function| function.is_async)
        {
            self.emit_async_stub(function)?;
        }
        Ok(())
    }

    fn emit_async_stub(&mut self, function: &Function) -> Result<(), Diagnostic> {
        self.module_context = function.module.clone();
        let stub = self.functions[&function.name];
        let entry_block = self.context.append_basic_block(stub, "entry");
        self.builder.position_at_end(entry_block);
        self.current_function = Some(stub);
        self.scopes.clear();
        self.loop_targets.clear();
        self.scopes.push(HashMap::default());
        let params = function
            .params
            .iter()
            .map(|param| self.resolve_type(&param.ty, param.span))
            .collect::<Result<Vec<_>, _>>()?;
        let result = self.resolve_type(&function.return_type, function.span)?;
        let captures = params
            .iter()
            .zip(&function.params)
            .map(|(ty, param)| CaptureLayout {
                name: param.name.clone(),
                ty: *ty,
                immutable: false,
                loop_variable: false,
            })
            .collect::<Vec<_>>();
        let environment_layout = self.closure_environment_type(&captures)?;
        let environment_scanner = if self.precise_gc {
            self.gc_environment_scanner(environment_layout, &captures)?
        } else {
            None
        };
        let environment = self.allocate_managed_object(
            environment_layout,
            environment_scanner,
            "async.environment",
        )?;
        self.root_managed_pointer(environment, false)?;
        for (index, capture) in captures.iter().enumerate() {
            let slot = self
                .builder
                .build_struct_gep(
                    environment_layout,
                    environment,
                    index as u32,
                    "async.argument",
                )
                .map_err(|e| e.to_string())?;
            self.builder
                .build_store(slot, stub.get_nth_param(index as u32).unwrap())
                .map_err(|e| e.to_string())?;
            self.emit_gc_owner_slot_barrier(environment, slot, capture.ty)?;
        }
        let future_layout = self.future_layout(result)?;
        let future_scanner = self.future_scanner(result)?;
        let future = self.allocate_managed_object(future_layout, future_scanner, "async.future")?;
        self.root_managed_pointer(future, false)?;
        let owner = self.task_runtime("vaca_task_owner")?;
        let owner_value = self
            .builder
            .build_call(owner, &[], "async.owner")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("task owner query returned void")?;
        let owner_slot = self
            .builder
            .build_struct_gep(future_layout, future, 3, "async.owner.slot")
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(owner_slot, owner_value)
            .map_err(|e| e.to_string())?;
        let body_slot = self
            .builder
            .build_struct_gep(future_layout, future, 0, "async.body.slot")
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(
                body_slot,
                self.context.ptr_type(AddressSpace::default()).const_null(),
            )
            .map_err(|e| e.to_string())?;
        let environment_slot = self
            .builder
            .build_struct_gep(future_layout, future, 1, "async.environment.slot")
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(environment_slot, environment)
            .map_err(|e| e.to_string())?;
        if self.precise_gc {
            self.emit_gc_slot_barrier(environment_slot, ValueType::Str)?;
        }
        self.emit_async_entry(function, future_layout, environment_layout, &params, result)?;
        // The body field is replaced with the generated entry wrapper. The
        // wrapper invokes the original body with arguments loaded from the
        // managed environment, then stores the result in the future.
        let entry = self
            .module
            .get_function(&format!("vaca.async.entry.{}", function.name))
            .ok_or("missing async entry")?;
        self.builder
            .build_store(body_slot, entry.as_global_value().as_pointer_value())
            .map_err(|e| e.to_string())?;
        self.current_function = Some(stub);
        self.builder
            .build_return(Some(&future))
            .map_err(|e| e.to_string())?;
        self.finish_gc_frame(stub)?;
        Ok(())
    }

    fn emit_async_entry(
        &mut self,
        function: &Function,
        future_layout: StructType<'ctx>,
        environment_layout: StructType<'ctx>,
        params: &[ValueType],
        result: ValueType,
    ) -> Result<(), Diagnostic> {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let entry = self.module.add_function(
            &format!("vaca.async.entry.{}", function.name),
            self.context
                .void_type()
                .fn_type(&[ptr.into(), ptr.into()], false),
            Some(Linkage::Internal),
        );
        let builder = self.context.create_builder();
        let saved = std::mem::replace(&mut self.builder, builder);
        let saved_function = self.current_function.replace(entry);
        let block = self.context.append_basic_block(entry, "entry");
        self.builder.position_at_end(block);
        let environment = entry.get_nth_param(0).unwrap().into_pointer_value();
        let future = entry.get_nth_param(1).unwrap().into_pointer_value();
        let body = self.async_functions[&function.name];
        let mut arguments = Vec::new();
        for (index, ty) in params.iter().enumerate() {
            let slot = self
                .builder
                .build_struct_gep(
                    environment_layout,
                    environment,
                    index as u32,
                    "async.argument",
                )
                .map_err(|e| e.to_string())?;
            let value = self
                .builder
                .build_load(self.llvm_type(*ty).unwrap(), slot, "async.argument.value")
                .map_err(|e| e.to_string())?;
            arguments.push(value.into());
        }
        let returned = self
            .builder
            .build_call(body, &arguments, "async.result")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic();
        if result != ValueType::Unit {
            let result_slot = self
                .builder
                .build_struct_gep(future_layout, future, 6, "async.result.slot")
                .map_err(|e| e.to_string())?;
            self.builder
                .build_store(result_slot, returned.unwrap())
                .map_err(|e| e.to_string())?;
            self.emit_gc_slot_barrier(result_slot, result)?;
        }
        self.builder.build_return(None).map_err(|e| e.to_string())?;
        self.builder = saved;
        self.current_function = saved_function;
        Ok(())
    }

    pub(in crate::codegen) fn emit_runtime_trap_unless_zero(
        &mut self,
        status: IntValue<'ctx>,
        _span: Span,
    ) -> Result<(), Diagnostic> {
        let failed = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                status,
                self.context.i32_type().const_zero(),
                "task.failed",
            )
            .map_err(|e| e.to_string())?;
        let function = self
            .current_function
            .ok_or("task operation outside function")?;
        let trap = self.context.append_basic_block(function, "task.trap");
        let success = self.context.append_basic_block(function, "task.success");
        self.builder
            .build_conditional_branch(failed, trap, success)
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
        self.builder.position_at_end(success);
        Ok(())
    }

    pub(in crate::codegen) fn emit_await_result(
        &mut self,
        future: &TypedValue<'ctx>,
        result: ValueType,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let pointer = future.value.unwrap().into_pointer_value();
        let layout = self.future_layout(result)?;
        let child_slot = self
            .builder
            .build_struct_gep(layout, pointer, 5, "await.child.slot")
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(
                child_slot,
                self.context.ptr_type(AddressSpace::default()).const_null(),
            )
            .map_err(|e| e.to_string())?;
        let value = if result == ValueType::Unit {
            None
        } else {
            let result_slot = self
                .builder
                .build_struct_gep(layout, pointer, 6, "await.result.slot")
                .map_err(|e| e.to_string())?;
            Some(
                self.builder
                    .build_load(self.llvm_type(result).unwrap(), result_slot, "await.result")
                    .map_err(|e| e.to_string())?,
            )
        };
        Ok(TypedValue { value, ty: result })
    }

    pub(in crate::codegen) fn emit_await(
        &mut self,
        future: &TypedValue<'ctx>,
        result: ValueType,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let ValueType::Future(index) = future.ty else {
            return Err("internal error: await operand is not a future".into());
        };
        if self.future_types[index] != result {
            return Err("internal error: await result type mismatch".into());
        }
        let pointer = future.value.unwrap().into_pointer_value();
        let await_fn = self.task_runtime("vaca_task_await")?;
        self.builder
            .build_call(await_fn, &[pointer.into()], "")
            .map_err(|e| e.to_string())?;
        let layout = self.future_layout(result)?;
        let state_slot = self
            .builder
            .build_struct_gep(layout, pointer, 4, "await.state.slot")
            .map_err(|e| e.to_string())?;
        let state = self
            .builder
            .build_load(self.i64_type(), state_slot, "await.state")
            .map_err(|e| e.to_string())?
            .into_int_value();
        let ready = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                state,
                self.i64_type().const_int(2, false),
                "await.ready",
            )
            .map_err(|e| e.to_string())?;
        let function = self.current_function.ok_or("await outside function")?;
        let trap = self.context.append_basic_block(function, "await.trap");
        let success = self.context.append_basic_block(function, "await.success");
        self.builder
            .build_conditional_branch(ready, success, trap)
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
        self.builder.position_at_end(success);
        self.emit_await_result(future, result)
    }
}
