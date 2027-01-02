use super::super::*;

impl<'ctx> Codegen<'ctx> {
    pub(in crate::codegen) fn vector_runtime(
        &mut self,
        operation: &str,
    ) -> Result<FunctionValue<'ctx>, Diagnostic> {
        let prefix = if self.precise_gc {
            "vaca_gc_vec"
        } else {
            "vaca_vec"
        };
        let symbol = format!("{prefix}_{operation}");
        if !self.precise_gc && self.module.get_function(&symbol).is_none() {
            let saved = self.builder.get_insert_block();
            let result = self.emit_vector_runtime();
            if let Some(block) = saved {
                self.builder.position_at_end(block);
            }
            result?;
        }
        self.module
            .get_function(&symbol)
            .ok_or_else(|| format!("missing vector runtime function `{symbol}`").into())
    }

    pub(in crate::codegen) fn emit_vector_runtime(&mut self) -> Result<(), Diagnostic> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let i64_type = self.i64_type();
        let i8_type = self.context.i8_type();
        let allocate = self.byte_allocator()?;
        let exit = self.runtime_exit_function();
        let inline_bytes = i8_type.array_type(32);
        let header_type = self.context.struct_type(
            &[
                pointer.into(),
                i64_type.into(),
                i64_type.into(),
                i64_type.into(),
                inline_bytes.into(),
            ],
            false,
        );
        let vec_new = self.module.add_function(
            "vaca_vec_new",
            pointer.fn_type(&[i64_type.into()], false),
            None,
        );
        let entry = self.context.append_basic_block(vec_new, "entry");
        let init = self.context.append_basic_block(vec_new, "initialize");
        self.builder.position_at_end(entry);
        let header_size = header_type.size_of().ok_or("vector header has no size")?;
        let header = self
            .builder
            .build_call(
                allocate,
                &[pointer.const_null().into(), header_size.into()],
                "vec.header",
            )
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("allocator returned void")?
            .into_pointer_value();
        self.builder
            .build_unconditional_branch(init)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(init);
        let data_field = self
            .builder
            .build_struct_gep(header_type, header, 0, "vec.data.field")
            .map_err(|e| e.to_string())?;
        let length_field = self
            .builder
            .build_struct_gep(header_type, header, 1, "vec.length.field")
            .map_err(|e| e.to_string())?;
        let capacity_field = self
            .builder
            .build_struct_gep(header_type, header, 2, "vec.capacity.field")
            .map_err(|e| e.to_string())?;
        let stride_field = self
            .builder
            .build_struct_gep(header_type, header, 3, "vec.stride.field")
            .map_err(|e| e.to_string())?;
        let inline_field = self
            .builder
            .build_struct_gep(header_type, header, 4, "vec.inline.field")
            .map_err(|e| e.to_string())?;
        let inline_pointer = self
            .builder
            .build_pointer_cast(inline_field, pointer, "vec.inline.pointer")
            .map_err(|e| e.to_string())?;
        let stride = vec_new
            .get_nth_param(0)
            .ok_or("missing vector element stride")?
            .into_int_value();
        let nonzero = self
            .builder
            .build_int_compare(
                IntPredicate::UGT,
                stride,
                i64_type.const_zero(),
                "vec.stride.nonzero",
            )
            .map_err(|e| e.to_string())?;
        let small = self
            .builder
            .build_int_compare(
                IntPredicate::ULE,
                stride,
                i64_type.const_int(32, false),
                "vec.stride.inline",
            )
            .map_err(|e| e.to_string())?;
        let inline_storage = self
            .builder
            .build_and(nonzero, small, "vec.use.inline")
            .map_err(|e| e.to_string())?;
        let safe_stride = self
            .builder
            .build_select(
                nonzero,
                stride,
                i64_type.const_int(1, false),
                "vec.safe.stride",
            )
            .map_err(|e| e.to_string())?
            .into_int_value();
        let inline_capacity = self
            .builder
            .build_int_unsigned_div(
                i64_type.const_int(32, false),
                safe_stride,
                "vec.inline.capacity",
            )
            .map_err(|e| e.to_string())?;
        let capacity = self
            .builder
            .build_select(
                inline_storage,
                inline_capacity,
                i64_type.const_zero(),
                "vec.initial.capacity",
            )
            .map_err(|e| e.to_string())?
            .into_int_value();
        let data = self
            .builder
            .build_select(
                inline_storage,
                inline_pointer,
                pointer.const_null(),
                "vec.initial.data",
            )
            .map_err(|e| e.to_string())?
            .into_pointer_value();
        self.builder
            .build_store(data_field, data)
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(length_field, i64_type.const_zero())
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(capacity_field, capacity)
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(stride_field, stride)
            .map_err(|e| e.to_string())?;
        self.builder
            .build_return(Some(&header))
            .map_err(|e| e.to_string())?;

        let push = self.module.add_function(
            "vaca_vec_push",
            self.context.void_type().fn_type(
                &[
                    pointer.into(),
                    pointer.into(),
                    i64_type.into(),
                    i64_type.into(),
                ],
                false,
            ),
            None,
        );
        let entry = self.context.append_basic_block(push, "entry");
        let append = self.context.append_basic_block(push, "append");
        let failure = self.context.append_basic_block(push, "allocation.error");
        self.builder.position_at_end(entry);
        let header = push
            .get_nth_param(0)
            .ok_or("missing vector header")?
            .into_pointer_value();
        let data_value = push
            .get_nth_param(1)
            .ok_or("missing vector element")?
            .into_pointer_value();
        let storage_stride = push
            .get_nth_param(2)
            .ok_or("missing vector storage stride")?
            .into_int_value();
        let element_size = push
            .get_nth_param(3)
            .ok_or("missing vector element size")?
            .into_int_value();
        let len_ptr = self
            .builder
            .build_struct_gep(header_type, header, 1, "vec.len.ptr")
            .map_err(|e| e.to_string())?;
        let cap_ptr = self
            .builder
            .build_struct_gep(header_type, header, 2, "vec.cap.ptr")
            .map_err(|e| e.to_string())?;
        let data_ptr = self
            .builder
            .build_struct_gep(header_type, header, 0, "vec.data.ptr")
            .map_err(|e| e.to_string())?;
        let len = self
            .builder
            .build_load(i64_type, len_ptr, "vec.len")
            .map_err(|e| e.to_string())?
            .into_int_value();
        let cap = self
            .builder
            .build_load(i64_type, cap_ptr, "vec.cap")
            .map_err(|e| e.to_string())?
            .into_int_value();
        let enough = self
            .builder
            .build_int_compare(IntPredicate::ULT, len, cap, "vec.has.capacity")
            .map_err(|e| e.to_string())?;
        let length_overflow = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                len,
                i64_type.const_all_ones(),
                "vec.length.overflow",
            )
            .map_err(|e| e.to_string())?;
        let append_ready = self.context.append_basic_block(push, "append.ready");
        let grow = self.context.append_basic_block(push, "grow");
        self.builder
            .build_conditional_branch(length_overflow, failure, append_ready)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(append_ready);
        self.builder
            .build_conditional_branch(enough, append, grow)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(grow);
        let below_minimum = self
            .builder
            .build_int_compare(
                IntPredicate::ULT,
                cap,
                i64_type.const_int(4, false),
                "vec.below.minimum",
            )
            .map_err(|e| e.to_string())?;
        let doubled = self
            .builder
            .build_int_mul(cap, i64_type.const_int(2, false), "vec.doubled")
            .map_err(|e| e.to_string())?;
        let new_cap = self
            .builder
            .build_select(
                below_minimum,
                i64_type.const_int(4, false),
                doubled,
                "vec.new.capacity",
            )
            .map_err(|e| e.to_string())?
            .into_int_value();
        let too_large = self
            .builder
            .build_int_compare(IntPredicate::ULT, new_cap, cap, "vec.capacity.overflow")
            .map_err(|e| e.to_string())?;
        let safe_element_size = self
            .builder
            .build_select(
                self.builder
                    .build_int_compare(
                        IntPredicate::EQ,
                        storage_stride,
                        i64_type.const_zero(),
                        "vec.zero.size",
                    )
                    .map_err(|e| e.to_string())?,
                i64_type.const_int(1, false),
                storage_stride,
                "vec.safe.size",
            )
            .map_err(|e| e.to_string())?
            .into_int_value();
        let maximum_count = self
            .builder
            .build_int_unsigned_div(
                i64_type.const_all_ones(),
                safe_element_size,
                "vec.max.count",
            )
            .map_err(|e| e.to_string())?;
        let size_overflow = self
            .builder
            .build_int_compare(
                IntPredicate::UGT,
                new_cap,
                maximum_count,
                "vec.size.overflow",
            )
            .map_err(|e| e.to_string())?;
        let overflow = self
            .builder
            .build_or(too_large, size_overflow, "vec.overflow")
            .map_err(|e| e.to_string())?;
        let allocation_size = self
            .builder
            .build_int_mul(new_cap, safe_element_size, "vec.allocation.size")
            .map_err(|e| e.to_string())?;
        let resize = self.context.append_basic_block(push, "resize");
        self.builder
            .build_conditional_branch(overflow, failure, resize)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(resize);
        let old_data = self
            .builder
            .build_load(pointer, data_ptr, "vec.old.data")
            .map_err(|e| e.to_string())?
            .into_pointer_value();
        let inline_field = self
            .builder
            .build_struct_gep(header_type, header, 4, "vec.inline.field")
            .map_err(|e| e.to_string())?;
        let inline_pointer = self
            .builder
            .build_pointer_cast(inline_field, pointer, "vec.inline.pointer")
            .map_err(|e| e.to_string())?;
        let old_inline = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                self.builder
                    .build_ptr_to_int(old_data, i64_type, "vec.old.inline.address")
                    .map_err(|e| e.to_string())?,
                self.builder
                    .build_ptr_to_int(inline_pointer, i64_type, "vec.inline.address")
                    .map_err(|e| e.to_string())?,
                "vec.old.inline",
            )
            .map_err(|e| e.to_string())?;
        let allocation_previous = self
            .builder
            .build_select(
                old_inline,
                pointer.const_null(),
                old_data,
                "vec.allocation.previous",
            )
            .map_err(|e| e.to_string())?
            .into_pointer_value();
        let new_data = self
            .builder
            .build_call(
                allocate,
                &[allocation_previous.into(), allocation_size.into()],
                "vec.allocation",
            )
            .map_err(|e| e.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("allocator returned void")?
            .into_pointer_value();
        let copy_inline = self.context.append_basic_block(push, "vec.copy.inline");
        let resized = self.context.append_basic_block(push, "vec.resized");
        self.builder
            .build_conditional_branch(old_inline, copy_inline, resized)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(copy_inline);
        let inline_bytes = self
            .builder
            .build_int_mul(len, safe_element_size, "vec.inline.bytes")
            .map_err(|e| e.to_string())?;
        let memcpy = self.memcpy_function();
        self.builder
            .build_call(
                memcpy,
                &[new_data.into(), old_data.into(), inline_bytes.into()],
                "vec.copy.inline",
            )
            .map_err(|e| e.to_string())?;
        self.builder
            .build_unconditional_branch(resized)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(resized);
        self.builder
            .build_store(data_ptr, new_data)
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(cap_ptr, new_cap)
            .map_err(|e| e.to_string())?;
        self.builder
            .build_unconditional_branch(append)
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(failure);
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "vec.realloc.exit",
            )
            .map_err(|e| e.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|e| e.to_string())?;
        self.builder.position_at_end(append);
        self.emit_vector_append(
            data_ptr,
            len_ptr,
            data_value,
            storage_stride,
            element_size,
            pointer,
            i8_type,
            i64_type,
        )?;

        let reserve = self.module.add_function(
            "vaca_vec_reserve",
            self.context
                .void_type()
                .fn_type(&[pointer.into(), i64_type.into()], false),
            None,
        );
        let entry = self.context.append_basic_block(reserve, "entry");
        let ready = self
            .context
            .append_basic_block(reserve, "vec.reserve.ready");
        let resize = self
            .context
            .append_basic_block(reserve, "vec.reserve.resize");
        let copied = self
            .context
            .append_basic_block(reserve, "vec.reserve.copied");
        let done = self.context.append_basic_block(reserve, "vec.reserve.done");
        let failure = self
            .context
            .append_basic_block(reserve, "vec.reserve.error");
        self.builder.position_at_end(entry);
        let reserve_header = reserve
            .get_nth_param(0)
            .ok_or("missing vector header")?
            .into_pointer_value();
        let additional = reserve
            .get_nth_param(1)
            .ok_or("missing additional capacity")?
            .into_int_value();
        let data_ptr = self
            .builder
            .build_struct_gep(header_type, reserve_header, 0, "vec.reserve.data.ptr")
            .map_err(|error| error.to_string())?;
        let len_ptr = self
            .builder
            .build_struct_gep(header_type, reserve_header, 1, "vec.reserve.len.ptr")
            .map_err(|error| error.to_string())?;
        let cap_ptr = self
            .builder
            .build_struct_gep(header_type, reserve_header, 2, "vec.reserve.cap.ptr")
            .map_err(|error| error.to_string())?;
        let stride_ptr = self
            .builder
            .build_struct_gep(header_type, reserve_header, 3, "vec.reserve.stride.ptr")
            .map_err(|error| error.to_string())?;
        let current_len = self
            .builder
            .build_load(i64_type, len_ptr, "vec.reserve.len")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let current_cap = self
            .builder
            .build_load(i64_type, cap_ptr, "vec.reserve.cap")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let storage_stride = self
            .builder
            .build_load(i64_type, stride_ptr, "vec.reserve.stride")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let negative = self
            .builder
            .build_int_compare(
                IntPredicate::SLT,
                additional,
                i64_type.const_zero(),
                "vec.reserve.negative",
            )
            .map_err(|error| error.to_string())?;
        let required = self
            .builder
            .build_int_add(current_len, additional, "vec.reserve.required")
            .map_err(|error| error.to_string())?;
        let overflow = self
            .builder
            .build_int_compare(
                IntPredicate::SLT,
                required,
                current_len,
                "vec.reserve.overflow",
            )
            .map_err(|error| error.to_string())?;
        let invalid = self
            .builder
            .build_or(negative, overflow, "vec.reserve.invalid")
            .map_err(|error| error.to_string())?;
        let already_ready = self
            .builder
            .build_int_compare(
                IntPredicate::SLE,
                required,
                current_cap,
                "vec.reserve.has.capacity",
            )
            .map_err(|error| error.to_string())?;
        let noop = self.context.append_basic_block(reserve, "vec.reserve.noop");
        self.builder
            .build_conditional_branch(invalid, failure, ready)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(ready);
        self.builder
            .build_conditional_branch(already_ready, noop, resize)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(noop);
        self.builder
            .build_return(None)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(resize);
        let minimum_capacity = i64_type.const_int(4, false);
        let capacity_below_minimum = self
            .builder
            .build_int_compare(
                IntPredicate::SLT,
                current_cap,
                minimum_capacity,
                "vec.reserve.grow.below.minimum",
            )
            .map_err(|error| error.to_string())?;
        let initial_capacity = self
            .builder
            .build_select(
                capacity_below_minimum,
                minimum_capacity,
                current_cap,
                "vec.reserve.grow.initial",
            )
            .map_err(|error| error.to_string())?
            .into_int_value();
        let grow_loop = self
            .context
            .append_basic_block(reserve, "vec.reserve.grow.loop");
        let grow_step = self
            .context
            .append_basic_block(reserve, "vec.reserve.grow.step");
        let grow_done = self
            .context
            .append_basic_block(reserve, "vec.reserve.grow.done");
        let grow_slot = self
            .builder
            .build_alloca(i64_type, "vec.reserve.grow.slot")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_store(grow_slot, initial_capacity)
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unconditional_branch(grow_loop)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(grow_loop);
        let candidate = self
            .builder
            .build_load(i64_type, grow_slot, "vec.reserve.grow.candidate")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let grown_enough = self
            .builder
            .build_int_compare(
                IntPredicate::SGE,
                candidate,
                required,
                "vec.reserve.grow.enough",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_conditional_branch(grown_enough, grow_done, grow_step)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(grow_step);
        let doubled_capacity = self
            .builder
            .build_int_add(candidate, candidate, "vec.reserve.grow.doubled")
            .map_err(|error| error.to_string())?;
        let doubling_overflow = self
            .builder
            .build_int_compare(
                IntPredicate::SGT,
                candidate,
                i64_type.const_int(0x3fff_ffff_ffff_ffff, false),
                "vec.reserve.grow.overflow",
            )
            .map_err(|error| error.to_string())?;
        let next_capacity = self
            .builder
            .build_select(
                doubling_overflow,
                required,
                doubled_capacity,
                "vec.reserve.grow.next",
            )
            .map_err(|error| error.to_string())?
            .into_int_value();
        self.builder
            .build_store(grow_slot, next_capacity)
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unconditional_branch(grow_loop)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(grow_done);
        let new_cap = self
            .builder
            .build_load(i64_type, grow_slot, "vec.reserve.capacity")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let safe_stride = self
            .builder
            .build_select(
                self.builder
                    .build_int_compare(
                        IntPredicate::EQ,
                        storage_stride,
                        i64_type.const_zero(),
                        "vec.reserve.zero.stride",
                    )
                    .map_err(|error| error.to_string())?,
                i64_type.const_int(1, false),
                storage_stride,
                "vec.reserve.safe.stride",
            )
            .map_err(|error| error.to_string())?
            .into_int_value();
        let maximum_count = self
            .builder
            .build_int_unsigned_div(
                i64_type.const_all_ones(),
                safe_stride,
                "vec.reserve.max.count",
            )
            .map_err(|error| error.to_string())?;
        let size_overflow = self
            .builder
            .build_int_compare(
                IntPredicate::UGT,
                new_cap,
                maximum_count,
                "vec.reserve.size.overflow",
            )
            .map_err(|error| error.to_string())?;
        let allocation_size = self
            .builder
            .build_int_mul(new_cap, safe_stride, "vec.reserve.allocation.size")
            .map_err(|error| error.to_string())?;
        let valid_allocation = self
            .context
            .append_basic_block(reserve, "vec.reserve.allocate");
        self.builder
            .build_conditional_branch(size_overflow, failure, valid_allocation)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(valid_allocation);
        let old_data = self
            .builder
            .build_load(pointer, data_ptr, "vec.reserve.old.data")
            .map_err(|error| error.to_string())?
            .into_pointer_value();
        let inline_field = self
            .builder
            .build_struct_gep(header_type, reserve_header, 4, "vec.reserve.inline.field")
            .map_err(|error| error.to_string())?;
        let inline_pointer = self
            .builder
            .build_pointer_cast(inline_field, pointer, "vec.reserve.inline.pointer")
            .map_err(|error| error.to_string())?;
        let old_inline = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                self.builder
                    .build_ptr_to_int(old_data, i64_type, "vec.reserve.old.inline.address")
                    .map_err(|error| error.to_string())?,
                self.builder
                    .build_ptr_to_int(inline_pointer, i64_type, "vec.reserve.inline.address")
                    .map_err(|error| error.to_string())?,
                "vec.reserve.old.inline",
            )
            .map_err(|error| error.to_string())?;
        let allocation_previous = self
            .builder
            .build_select(
                old_inline,
                pointer.const_null(),
                old_data,
                "vec.reserve.allocation.previous",
            )
            .map_err(|error| error.to_string())?
            .into_pointer_value();
        let new_data = self
            .builder
            .build_call(
                allocate,
                &[allocation_previous.into(), allocation_size.into()],
                "vec.reserve.allocation",
            )
            .map_err(|error| error.to_string())?
            .try_as_basic_value()
            .basic()
            .ok_or("allocator returned void")?
            .into_pointer_value();
        self.builder
            .build_conditional_branch(old_inline, copied, done)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(copied);
        let inline_bytes = self
            .builder
            .build_int_mul(current_len, safe_stride, "vec.reserve.inline.bytes")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_call(
                self.memcpy_function(),
                &[new_data.into(), old_data.into(), inline_bytes.into()],
                "vec.reserve.copy.inline",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unconditional_branch(done)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(done);
        self.builder
            .build_store(data_ptr, new_data)
            .map_err(|error| error.to_string())?;
        self.builder
            .build_store(cap_ptr, new_cap)
            .map_err(|error| error.to_string())?;
        self.builder
            .build_return(None)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(failure);
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "vec.reserve.exit",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|error| error.to_string())?;

        let truncate = self.module.add_function(
            "vaca_vec_truncate",
            self.context
                .void_type()
                .fn_type(&[pointer.into(), i64_type.into()], false),
            None,
        );
        let entry = self.context.append_basic_block(truncate, "entry");
        let failure = self
            .context
            .append_basic_block(truncate, "vector.truncate.error");
        let valid = self
            .context
            .append_basic_block(truncate, "vector.truncate.valid");
        self.builder.position_at_end(entry);
        let truncate_header = truncate
            .get_nth_param(0)
            .ok_or("missing vector header")?
            .into_pointer_value();
        let new_length = truncate
            .get_nth_param(1)
            .ok_or("missing vector length")?
            .into_int_value();
        let truncate_len_ptr = self
            .builder
            .build_struct_gep(header_type, truncate_header, 1, "vector.truncate.len.ptr")
            .map_err(|error| error.to_string())?;
        let current_length = self
            .builder
            .build_load(i64_type, truncate_len_ptr, "vector.truncate.len")
            .map_err(|error| error.to_string())?
            .into_int_value();
        let negative = self
            .builder
            .build_int_compare(
                IntPredicate::SLT,
                new_length,
                i64_type.const_zero(),
                "vector.truncate.negative",
            )
            .map_err(|error| error.to_string())?;
        let too_large = self
            .builder
            .build_int_compare(
                IntPredicate::SGT,
                new_length,
                current_length,
                "vector.truncate.too.large",
            )
            .map_err(|error| error.to_string())?;
        let invalid = self
            .builder
            .build_or(negative, too_large, "vector.truncate.invalid")
            .map_err(|error| error.to_string())?;
        self.builder
            .build_conditional_branch(invalid, failure, valid)
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(failure);
        self.builder
            .build_call(
                exit,
                &[self.context.i32_type().const_int(1, false).into()],
                "vector.truncate.exit",
            )
            .map_err(|error| error.to_string())?;
        self.builder
            .build_unreachable()
            .map_err(|error| error.to_string())?;
        self.builder.position_at_end(valid);
        self.builder
            .build_store(truncate_len_ptr, new_length)
            .map_err(|error| error.to_string())?;
        self.builder
            .build_return(None)
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    fn emit_vector_append(
        &mut self,
        data_ptr: PointerValue<'ctx>,
        len_ptr: PointerValue<'ctx>,
        data_value: PointerValue<'ctx>,
        storage_stride: IntValue<'ctx>,
        element_size: IntValue<'ctx>,
        pointer: inkwell::types::PointerType<'ctx>,
        i8_type: inkwell::types::IntType<'ctx>,
        i64_type: inkwell::types::IntType<'ctx>,
    ) -> Result<(), Diagnostic> {
        let current_data = self
            .builder
            .build_load(pointer, data_ptr, "vec.current.data")
            .map_err(|e| e.to_string())?
            .into_pointer_value();
        let current_len = self
            .builder
            .build_load(i64_type, len_ptr, "vec.current.len")
            .map_err(|e| e.to_string())?
            .into_int_value();
        let offset = self
            .builder
            .build_int_mul(current_len, storage_stride, "vec.element.offset")
            .map_err(|e| e.to_string())?;
        let element_address = unsafe {
            self.builder
                .build_gep(i8_type, current_data, &[offset], "vec.element.address")
        }
        .map_err(|e| e.to_string())?;
        let memcpy = self.memcpy_function();
        if element_size.get_zero_extended_constant() != Some(0) {
            self.builder
                .build_call(
                    memcpy,
                    &[
                        element_address.into(),
                        data_value.into(),
                        element_size.into(),
                    ],
                    "vec.copy.element",
                )
                .map_err(|e| e.to_string())?;
        }
        let next_len = self
            .builder
            .build_int_add(current_len, i64_type.const_int(1, false), "vec.next.len")
            .map_err(|e| e.to_string())?;
        self.builder
            .build_store(len_ptr, next_len)
            .map_err(|e| e.to_string())?;
        self.builder.build_return(None).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(in crate::codegen) fn vector_type(&mut self, element: ArrayElementType) -> ValueType {
        let index = if let Some(index) = self.vector_shape_ids.get(&element) {
            *index
        } else {
            let index = self.vector_shapes.len();
            self.vector_shapes.push(VectorShape { element });
            self.vector_shape_ids.insert(element, index);
            index
        };
        ValueType::Vector(index)
    }

    pub(in crate::codegen) fn resolve_array_element(
        &mut self,
        element: &Type,
        span: Span,
    ) -> Result<ArrayElementType, Diagnostic> {
        match element {
            Type::I64 => Ok(ArrayElementType::I64),
            Type::F32 => Ok(ArrayElementType::F32),
            Type::F64 => Ok(ArrayElementType::F64),
            Type::Bool => Ok(ArrayElementType::Bool),
            Type::Str => Ok(ArrayElementType::Str),
            Type::Array(_, _) => {
                let ValueType::Array(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::Array(index))
            }
            Type::Tuple(_) => {
                let ValueType::Tuple(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::Tuple(index))
            }
            Type::Function(_, _) => {
                let ValueType::Function(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::Function(index))
            }
            Type::Vector(_) => {
                let ValueType::Vector(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::Vector(index))
            }
            Type::Unit => Err(Diagnostic::at(
                span.into(),
                "array elements cannot have type `unit`".to_string(),
            )),
            Type::SelfType => Err(Diagnostic::at(
                span.into(),
                "unresolved `Self` type reached code generation".to_string(),
            )),
            Type::Lifetime(_) => Err(Diagnostic::at(
                span.into(),
                "lifetime argument used as a type".to_string(),
            )),
            Type::Reference(_, _) => {
                let ValueType::Reference(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::Reference(index))
            }
            Type::MutableReference(_, _) => {
                let ValueType::MutableReference(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::MutableReference(index))
            }
            Type::Future(_) => {
                let ValueType::Future(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::Future(index))
            }
            Type::NativeTask(_) => {
                let ValueType::NativeTask(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::NativeTask(index))
            }
            Type::Weak(_) => {
                let ValueType::Weak(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::Weak(index))
            }
            Type::Applied(name, arguments)
                if arguments
                    .iter()
                    .all(|argument| matches!(argument, Type::Lifetime(_))) =>
            {
                if let Some(index) = self.enum_ids.get(name) {
                    Ok(ArrayElementType::Enum(*index))
                } else if let Some(index) = self.struct_ids.get(name) {
                    Ok(ArrayElementType::Struct(*index))
                } else {
                    Err(Diagnostic::at(
                        span.into(),
                        format!("unknown type `{name}`"),
                    ))
                }
            }
            Type::RawPointer(_, _) => {
                let ValueType::RawPointer(index) = self.resolve_type(element, span)? else {
                    unreachable!()
                };
                Ok(ArrayElementType::RawPointer(index))
            }
            Type::Named(name) if self.enum_ids.contains_key(name) => {
                Ok(ArrayElementType::Enum(self.enum_ids[name]))
            }
            Type::Named(name) if self.struct_ids.contains_key(name) => {
                Ok(ArrayElementType::Struct(self.struct_ids[name]))
            }
            Type::Named(name) => Err(Diagnostic::at(
                span.into(),
                format!("unknown type `{name}`"),
            )),
            Type::Applied(name, _) => Err(Diagnostic::at(
                span.into(),
                format!("generic type `{name}` was not specialized"),
            )),
            Type::Parameter(name) => Err(Diagnostic::at(
                span.into(),
                format!("generic parameter `{name}` was not specialized"),
            )),
        }
    }
}
