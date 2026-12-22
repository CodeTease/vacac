use super::super::*;

impl<'ctx> Codegen<'ctx> {
    /// Return the allocator used for strings and growable standard-library
    /// byte buffers.
    ///
    /// In precise mode this is `vaca_gc_bytes(previous, size)`, which marks
    /// `previous` for the duration of the allocation-triggered collection and
    /// then copies it into the replacement. Runtime helpers have no generated
    /// root frame, so a growable managed buffer kept only in a native stack
    /// slot must pass its old allocation as `previous` on every growth.
    pub(in crate::codegen) fn byte_allocator(&mut self) -> Result<FunctionValue<'ctx>, Diagnostic> {
        if self.precise_gc {
            return self
                .module
                .get_function("vaca_gc_bytes")
                .ok_or_else(|| "missing allocator runtime function".into());
        }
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
            .ok_or_else(|| "missing allocator runtime function".into())
    }

    pub(in crate::codegen) fn runtime_exit_name(&self) -> &'static str {
        if self.precise_gc {
            "vaca_gc_exit"
        } else {
            "exit"
        }
    }

    /// Return the runtime's process-termination declaration, creating it on
    /// first use instead of emitting it for every module.
    pub(in crate::codegen) fn runtime_exit_function(&self) -> FunctionValue<'ctx> {
        let name = self.runtime_exit_name();
        if let Some(function) = self.module.get_function(name) {
            return function;
        }
        let i32_type = self.context.i32_type();
        self.module.add_function(
            name,
            self.context.void_type().fn_type(&[i32_type.into()], false),
            None,
        )
    }

    pub(in crate::codegen) fn emit_allocator_builtin(&mut self) -> Result<(), Diagnostic> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let size_type = self.i64_type();
        let realloc = self.module.add_function(
            "realloc",
            pointer.fn_type(&[pointer.into(), size_type.into()], false),
            None,
        );
        let exit = self.runtime_exit_function();
        let allocate = self.module.add_function(
            "vaca_alloc",
            pointer.fn_type(&[pointer.into(), size_type.into()], false),
            None,
        );
        let entry = self.context.append_basic_block(allocate, "entry");
        let failed = self
            .context
            .append_basic_block(allocate, "allocation.error");
        let success = self
            .context
            .append_basic_block(allocate, "allocation.success");

        self.builder.position_at_end(entry);
        let old_pointer = allocate
            .get_nth_param(0)
            .ok_or("missing pointer to resize")?;
        let size = allocate.get_nth_param(1).ok_or("missing allocation size")?;
        let result = self
            .builder
            .build_call(realloc, &[old_pointer.into(), size.into()], "allocation")
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("realloc returned void")?
            .into_pointer_value();
        let is_null = self
            .builder
            .build_is_null(result, "allocation.failed")
            .map_err(|e| e.to_string())?;
        self.builder
            .build_conditional_branch(is_null, failed, success)
            .map_err(|e| e.to_string())?;

        self.builder.position_at_end(failed);
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "allocation.exit",
            )
            .map_err(|e| e.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|e| e.to_string())?;

        self.builder.position_at_end(success);
        self.builder
            .build_return(Some(&result))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
