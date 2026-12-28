use super::super::*;

impl<'ctx> Codegen<'ctx> {
    /// Runtime C helpers must not reuse a user-defined Vaca function that
    /// happens to have the same LLVM symbol name.
    pub(in crate::codegen) fn reject_runtime_libc_collisions(
        &self,
        names: &[&str],
        used_by: &str,
    ) -> Result<(), Diagnostic> {
        for name in names {
            if let Some(span) = self.function_symbols.get(*name) {
                return Err(Diagnostic::at(
                    (*span).into(),
                    format!(
                        "function `{name}` conflicts with a C library function used by {used_by}"
                    ),
                ));
            }
            if let Some(span) = self.extern_symbols.get(*name) {
                return Err(Diagnostic::at(
                    (*span).into(),
                    format!(
                        "extern function `{name}` conflicts with a C library function used by {used_by}"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Emit one native primitive used by the Vaca-written standard library.
    /// Names beginning with `__std_` are resolved like ordinary functions by
    /// sema, but their bodies are supplied lazily by the compiler.
    pub(in crate::codegen) fn emit_std_string_builtin(
        &mut self,
        name: &str,
    ) -> Result<(), Diagnostic> {
        self.reject_runtime_libc_collisions(&["strstr", "snprintf"], "the standard library")?;
        let pointer = self.context.ptr_type(AddressSpace::default());
        let i8_type = self.context.i8_type();
        let i32_type = self.context.i32_type();
        let i64_type = self.i64_type();
        if name == "__std_str_len" {
            let strlen = self.strlen_function();
            self.functions.insert("__std_str_len".into(), strlen);
            self.signatures.insert(
                "__std_str_len".into(),
                (vec![ValueType::Str], ValueType::I64),
            );
            return Ok(());
        }
        if name == "__std_str_cmp" {
            let compare = self.module.add_function(
                "vaca_std_str_cmp",
                i64_type.fn_type(&[pointer.into(), pointer.into()], false),
                None,
            );
            {
                let entry = self.context.append_basic_block(compare, "entry");
                self.builder.position_at_end(entry);
                let strcmp = self.strcmp_function();
                let left = compare.get_nth_param(0).ok_or("missing left string")?;
                let right = compare.get_nth_param(1).ok_or("missing right string")?;
                let result = self
                    .builder
                    .build_call(strcmp, &[left.into(), right.into()], "str.cmp")
                    .map_err(|error| error.to_string())?
                    .try_as_basic_value()
                    .basic()
                    .ok_or("strcmp returned void")?
                    .into_int_value();
                let widened = self
                    .builder
                    .build_int_s_extend(result, i64_type, "str.cmp.value")
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_return(Some(&widened))
                    .map_err(|error| error.to_string())?;
            }
            self.functions.insert("__std_str_cmp".into(), compare);
            self.signatures.insert(
                "__std_str_cmp".into(),
                (vec![ValueType::Str, ValueType::Str], ValueType::I64),
            );
        }
        if name == "__std_str_byte" {
            let byte = self.module.add_function(
                "vaca_std_str_byte",
                i64_type.fn_type(&[pointer.into(), i64_type.into(), i64_type.into()], false),
                None,
            );
            {
                let entry = self.context.append_basic_block(byte, "entry");
                self.builder.position_at_end(entry);
                let value = byte
                    .get_nth_param(0)
                    .ok_or("missing string")?
                    .into_pointer_value();
                let index = byte
                    .get_nth_param(1)
                    .ok_or("missing string index")?
                    .into_int_value();
                let length = byte
                    .get_nth_param(2)
                    .ok_or("missing string length")?
                    .into_int_value();
                let previous_function = self.current_function.replace(byte);
                let checked = self.emit_dynamic_bounds_check(index, length);
                self.current_function = previous_function;
                checked?;
                let address = unsafe {
                    self.builder
                        .build_gep(i8_type, value, &[index], "str.byte.ptr")
                }
                .map_err(|error| error.to_string())?;
                let loaded = self
                    .builder
                    .build_load(i8_type, address, "str.byte")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let widened = self
                    .builder
                    .build_int_z_extend(loaded, i64_type, "str.byte.value")
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_return(Some(&widened))
                    .map_err(|error| error.to_string())?;
            }
            self.functions.insert("__std_str_byte".into(), byte);
            self.signatures.insert(
                "__std_str_byte".into(),
                (
                    vec![ValueType::Str, ValueType::I64, ValueType::I64],
                    ValueType::I64,
                ),
            );
        }
        if name == "__std_str_slice" {
            let slice = self.module.add_function(
                "vaca_std_str_slice",
                pointer.fn_type(&[pointer.into(), i64_type.into(), i64_type.into()], false),
                None,
            );
            {
                let entry = self.context.append_basic_block(slice, "entry");
                self.builder.position_at_end(entry);
                let value = slice
                    .get_nth_param(0)
                    .ok_or("missing string")?
                    .into_pointer_value();
                let start = slice
                    .get_nth_param(1)
                    .ok_or("missing slice start")?
                    .into_int_value();
                let end = slice
                    .get_nth_param(2)
                    .ok_or("missing slice end")?
                    .into_int_value();
                let length = self
                    .builder
                    .build_int_sub(end, start, "str.slice.length")
                    .map_err(|error| error.to_string())?;
                let allocation_size = self
                    .builder
                    .build_int_add(length, i64_type.const_int(1, false), "str.slice.size")
                    .map_err(|error| error.to_string())?;
                // The allocation can collect. The generated caller keeps `value`
                // rooted until this call returns, so its bytes remain valid for the
                // copy below even when the input is the only managed reference.
                let allocate = self.byte_allocator()?;
                let result = self
                    .builder
                    .build_call(
                        allocate,
                        &[pointer.const_null().into(), allocation_size.into()],
                        "str.slice.allocation",
                    )
                    .map_err(|error| error.to_string())?
                    .try_as_basic_value()
                    .basic()
                    .ok_or("allocator returned void")?
                    .into_pointer_value();
                let source = unsafe {
                    self.builder
                        .build_gep(i8_type, value, &[start], "str.slice.source")
                }
                .map_err(|error| error.to_string())?;
                let copy = self.memcpy_function();
                self.builder
                    .build_call(
                        copy,
                        &[result.into(), source.into(), length.into()],
                        "str.slice.copy",
                    )
                    .map_err(|error| error.to_string())?;
                let terminator = unsafe {
                    self.builder
                        .build_gep(i8_type, result, &[length], "str.slice.terminator")
                }
                .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(terminator, i8_type.const_zero())
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_return(Some(&result))
                    .map_err(|error| error.to_string())?;
            }
            self.functions.insert("__std_str_slice".into(), slice);
            self.signatures.insert(
                "__std_str_slice".into(),
                (
                    vec![ValueType::Str, ValueType::I64, ValueType::I64],
                    ValueType::Str,
                ),
            );
        }
        if name == "__std_str_find" {
            let find = self.module.add_function(
                "vaca_std_str_find",
                i64_type.fn_type(&[pointer.into(), pointer.into(), i64_type.into()], false),
                None,
            );
            {
                let entry = self.context.append_basic_block(find, "entry");
                let found = self.context.append_basic_block(find, "found");
                let missing = self.context.append_basic_block(find, "missing");
                self.builder.position_at_end(entry);
                let haystack = find
                    .get_nth_param(0)
                    .ok_or("missing haystack")?
                    .into_pointer_value();
                let needle = find.get_nth_param(1).ok_or("missing needle")?;
                let start = find
                    .get_nth_param(2)
                    .ok_or("missing search start")?
                    .into_int_value();
                let search = unsafe {
                    self.builder
                        .build_gep(i8_type, haystack, &[start], "str.find.start")
                }
                .map_err(|error| error.to_string())?;
                let strstr = self.module.get_function("strstr").unwrap_or_else(|| {
                    self.module.add_function(
                        "strstr",
                        pointer.fn_type(&[pointer.into(), pointer.into()], false),
                        None,
                    )
                });
                let result = self
                    .builder
                    .build_call(strstr, &[search.into(), needle.into()], "str.find")
                    .map_err(|error| error.to_string())?
                    .try_as_basic_value()
                    .basic()
                    .ok_or("strstr returned void")?
                    .into_pointer_value();
                let is_null = self
                    .builder
                    .build_is_null(result, "str.find.missing")
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_conditional_branch(is_null, missing, found)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(missing);
                self.builder
                    .build_return(Some(&i64_type.const_all_ones()))
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(found);
                let result_address = self
                    .builder
                    .build_ptr_to_int(result, i64_type, "str.find.address")
                    .map_err(|error| error.to_string())?;
                let search_address = self
                    .builder
                    .build_ptr_to_int(search, i64_type, "str.find.search.address")
                    .map_err(|error| error.to_string())?;
                let offset = self
                    .builder
                    .build_int_sub(result_address, search_address, "str.find.offset")
                    .map_err(|error| error.to_string())?;
                let absolute = self
                    .builder
                    .build_int_add(offset, start, "str.find.absolute")
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_return(Some(&absolute))
                    .map_err(|error| error.to_string())?;
            }
            self.functions.insert("__std_str_find".into(), find);
            self.signatures.insert(
                "__std_str_find".into(),
                (
                    vec![ValueType::Str, ValueType::Str, ValueType::I64],
                    ValueType::I64,
                ),
            );
        }
        if name == "__std_str_alloc" {
            let allocate_string = self.module.add_function(
                "vaca_std_str_alloc",
                pointer.fn_type(&[i64_type.into()], false),
                None,
            );
            let entry = self
                .context
                .append_basic_block(allocate_string, "str.alloc.entry");
            let invalid_size = self
                .context
                .append_basic_block(allocate_string, "str.alloc.size.error");
            let allocate = self
                .context
                .append_basic_block(allocate_string, "str.alloc.allocate");
            self.builder.position_at_end(entry);
            let length = allocate_string
                .get_nth_param(0)
                .ok_or("missing string allocation length")?
                .into_int_value();
            let maximum_payload = i64_type.const_int(i64::MAX as u64 - 1, false);
            let negative = self
                .builder
                .build_int_compare(
                    IntPredicate::SLT,
                    length,
                    i64_type.const_zero(),
                    "str.alloc.negative",
                )
                .map_err(|error| error.to_string())?;
            let too_long = self
                .builder
                .build_int_compare(
                    IntPredicate::SGT,
                    length,
                    maximum_payload,
                    "str.alloc.too.long",
                )
                .map_err(|error| error.to_string())?;
            let size_overflow = self
                .builder
                .build_or(negative, too_long, "str.alloc.size.overflow")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(size_overflow, invalid_size, allocate)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(invalid_size);
            let exit = self.runtime_exit_function();
            self.builder
                .build_call(
                    exit,
                    &[self.context.i32_type().const_int(1, false).into()],
                    "str.alloc.size.exit",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unreachable()
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(allocate);
            let allocation_size = self
                .builder
                .build_int_add(length, i64_type.const_int(1, false), "str.alloc.size")
                .map_err(|error| error.to_string())?;
            let allocator = self.byte_allocator()?;
            let result = self
                .builder
                .build_call(
                    allocator,
                    &[pointer.const_null().into(), allocation_size.into()],
                    "str.alloc.result",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("str allocator returned void")?
                .into_pointer_value();
            let terminator = unsafe {
                self.builder
                    .build_gep(i8_type, result, &[length], "str.alloc.terminator")
            }
            .map_err(|error| error.to_string())?;
            self.builder
                .build_store(terminator, i8_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&result))
                .map_err(|error| error.to_string())?;

            self.functions
                .insert("__std_str_alloc".into(), allocate_string);
            self.signatures.insert(
                "__std_str_alloc".into(),
                (vec![ValueType::I64], ValueType::Str),
            );
        }
        if name == "__std_str_copy" {
            let copy_range = self.module.add_function(
                "vaca_std_str_copy",
                self.context.void_type().fn_type(
                    &[
                        pointer.into(),
                        i64_type.into(),
                        i64_type.into(),
                        pointer.into(),
                        i64_type.into(),
                        i64_type.into(),
                        i64_type.into(),
                    ],
                    false,
                ),
                None,
            );
            let entry = self
                .context
                .append_basic_block(copy_range, "str.copy.entry");
            self.builder.position_at_end(entry);
            let destination = copy_range
                .get_nth_param(0)
                .ok_or("missing string copy destination")?
                .into_pointer_value();
            let destination_offset = copy_range
                .get_nth_param(1)
                .ok_or("missing string copy destination offset")?
                .into_int_value();
            let destination_length = copy_range
                .get_nth_param(2)
                .ok_or("missing string copy destination length")?
                .into_int_value();
            let source = copy_range
                .get_nth_param(3)
                .ok_or("missing string copy source")?
                .into_pointer_value();
            let source_offset = copy_range
                .get_nth_param(4)
                .ok_or("missing string copy source offset")?
                .into_int_value();
            let source_length = copy_range
                .get_nth_param(5)
                .ok_or("missing string copy source length")?
                .into_int_value();
            let count = copy_range
                .get_nth_param(6)
                .ok_or("missing string copy count")?
                .into_int_value();
            let previous_function = self.current_function.replace(copy_range);
            let destination_checked =
                self.emit_dynamic_range_bounds_check(destination_offset, count, destination_length);
            let source_checked = destination_checked.and_then(|()| {
                self.emit_dynamic_range_bounds_check(source_offset, count, source_length)
            });
            self.current_function = previous_function;
            source_checked?;
            let destination_pointer = unsafe {
                self.builder.build_gep(
                    i8_type,
                    destination,
                    &[destination_offset],
                    "str.copy.destination",
                )
            }
            .map_err(|error| error.to_string())?;
            let source_pointer = unsafe {
                self.builder
                    .build_gep(i8_type, source, &[source_offset], "str.copy.source")
            }
            .map_err(|error| error.to_string())?;
            let copy = self.memcpy_function();
            self.builder
                .build_call(
                    copy,
                    &[
                        destination_pointer.into(),
                        source_pointer.into(),
                        count.into(),
                    ],
                    "str.copy.bytes",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(None)
                .map_err(|error| error.to_string())?;

            self.functions.insert("__std_str_copy".into(), copy_range);
            self.signatures.insert(
                "__std_str_copy".into(),
                (
                    vec![
                        ValueType::Str,
                        ValueType::I64,
                        ValueType::I64,
                        ValueType::Str,
                        ValueType::I64,
                        ValueType::I64,
                        ValueType::I64,
                    ],
                    ValueType::Unit,
                ),
            );
        }
        if name == "__std_i64_to_str" {
            let to_string = self.module.add_function(
                "vaca_std_i64_to_str",
                pointer.fn_type(&[i64_type.into()], false),
                None,
            );
            {
                let entry = self.context.append_basic_block(to_string, "entry");
                let loop_block = self
                    .context
                    .append_basic_block(to_string, "i64.string.digit.loop");
                let after_digits = self
                    .context
                    .append_basic_block(to_string, "i64.string.after.digits");
                let sign_block = self
                    .context
                    .append_basic_block(to_string, "i64.string.sign");
                let finish_sign = self
                    .context
                    .append_basic_block(to_string, "i64.string.finish.sign");
                let copy_condition = self
                    .context
                    .append_basic_block(to_string, "i64.string.copy.condition");
                let copy_body = self
                    .context
                    .append_basic_block(to_string, "i64.string.copy.body");
                let terminate = self
                    .context
                    .append_basic_block(to_string, "i64.string.terminate");

                self.builder.position_at_end(entry);
                let value = to_string
                    .get_nth_param(0)
                    .ok_or("missing integer")?
                    .into_int_value();
                let negative = self
                    .builder
                    .build_int_compare(
                        IntPredicate::SLT,
                        value,
                        i64_type.const_zero(),
                        "i64.string.negative",
                    )
                    .map_err(|error| error.to_string())?;
                // Unsigned wrap turns i64::MIN into 2^63 without overflowing.
                let negated = self
                    .builder
                    .build_int_sub(i64_type.const_zero(), value, "i64.string.negated")
                    .map_err(|error| error.to_string())?;
                let magnitude = self
                    .builder
                    .build_select(negative, negated, value, "i64.string.magnitude")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let digits_type = i8_type.array_type(20);
                let digits = self
                    .builder
                    .build_alloca(digits_type, "i64.string.digits")
                    .map_err(|error| error.to_string())?;
                let cursor_slot = self
                    .builder
                    .build_alloca(i64_type, "i64.string.cursor")
                    .map_err(|error| error.to_string())?;
                let current_slot = self
                    .builder
                    .build_alloca(i64_type, "i64.string.current")
                    .map_err(|error| error.to_string())?;
                let copy_slot = self
                    .builder
                    .build_alloca(i64_type, "i64.string.copy.index")
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(cursor_slot, i64_type.const_int(20, false))
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(current_slot, magnitude)
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_unconditional_branch(loop_block)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(loop_block);
                let current = self
                    .builder
                    .build_load(i64_type, current_slot, "i64.string.current.value")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let ten = i64_type.const_int(10, false);
                let quotient = self
                    .builder
                    .build_int_unsigned_div(current, ten, "i64.string.quotient")
                    .map_err(|error| error.to_string())?;
                let remainder = self
                    .builder
                    .build_int_unsigned_rem(current, ten, "i64.string.remainder")
                    .map_err(|error| error.to_string())?;
                let digit = self
                    .builder
                    .build_int_truncate(remainder, i8_type, "i64.string.digit")
                    .map_err(|error| error.to_string())?;
                let ascii = self
                    .builder
                    .build_int_add(
                        digit,
                        i8_type.const_int(u64::from(b'0'), false),
                        "i64.string.ascii",
                    )
                    .map_err(|error| error.to_string())?;
                let cursor = self
                    .builder
                    .build_load(i64_type, cursor_slot, "i64.string.cursor.value")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let next_cursor = self
                    .builder
                    .build_int_sub(
                        cursor,
                        i64_type.const_int(1, false),
                        "i64.string.next.cursor",
                    )
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(cursor_slot, next_cursor)
                    .map_err(|error| error.to_string())?;
                let digit_address = unsafe {
                    self.builder.build_gep(
                        i8_type,
                        digits,
                        &[next_cursor],
                        "i64.string.digit.address",
                    )
                }
                .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(digit_address, ascii)
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(current_slot, quotient)
                    .map_err(|error| error.to_string())?;
                let more_digits = self
                    .builder
                    .build_int_compare(
                        IntPredicate::NE,
                        quotient,
                        i64_type.const_zero(),
                        "i64.string.more.digits",
                    )
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_conditional_branch(more_digits, loop_block, after_digits)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(after_digits);
                self.builder
                    .build_conditional_branch(negative, sign_block, finish_sign)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(sign_block);
                let cursor = self
                    .builder
                    .build_load(i64_type, cursor_slot, "i64.string.sign.cursor.value")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let sign_cursor = self
                    .builder
                    .build_int_sub(
                        cursor,
                        i64_type.const_int(1, false),
                        "i64.string.sign.cursor",
                    )
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(cursor_slot, sign_cursor)
                    .map_err(|error| error.to_string())?;
                let sign_address = unsafe {
                    self.builder.build_gep(
                        i8_type,
                        digits,
                        &[sign_cursor],
                        "i64.string.sign.address",
                    )
                }
                .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(sign_address, i8_type.const_int(u64::from(b'-'), false))
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_unconditional_branch(finish_sign)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(finish_sign);
                let start = self
                    .builder
                    .build_load(i64_type, cursor_slot, "i64.string.start")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let length = self
                    .builder
                    .build_int_sub(i64_type.const_int(20, false), start, "i64.string.length")
                    .map_err(|error| error.to_string())?;
                let allocation_size = self
                    .builder
                    .build_int_add(
                        length,
                        i64_type.const_int(1, false),
                        "i64.string.allocation.size",
                    )
                    .map_err(|error| error.to_string())?;
                // No managed input is live across this allocation. The formatted
                // digits are in a stack buffer, and the newly allocated string is
                // returned directly to the caller, whose temporary root keeps it
                // alive until the call completes.
                let allocate = self.byte_allocator()?;
                let result = self
                    .builder
                    .build_call(
                        allocate,
                        &[pointer.const_null().into(), allocation_size.into()],
                        "i64.string.buffer",
                    )
                    .map_err(|error| error.to_string())?
                    .try_as_basic_value()
                    .basic()
                    .ok_or("allocator returned void")?
                    .into_pointer_value();
                self.builder
                    .build_store(copy_slot, i64_type.const_zero())
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_unconditional_branch(copy_condition)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(copy_condition);
                let copy_index = self
                    .builder
                    .build_load(i64_type, copy_slot, "i64.string.copy.index.value")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let copy_done = self
                    .builder
                    .build_int_compare(
                        IntPredicate::SGE,
                        copy_index,
                        length,
                        "i64.string.copy.done",
                    )
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_conditional_branch(copy_done, terminate, copy_body)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(copy_body);
                let source_index = self
                    .builder
                    .build_int_add(start, copy_index, "i64.string.copy.source.index")
                    .map_err(|error| error.to_string())?;
                let source = unsafe {
                    self.builder.build_gep(
                        i8_type,
                        digits,
                        &[source_index],
                        "i64.string.copy.source",
                    )
                }
                .map_err(|error| error.to_string())?;
                let byte = self
                    .builder
                    .build_load(i8_type, source, "i64.string.copy.byte")
                    .map_err(|error| error.to_string())?;
                let destination = unsafe {
                    self.builder.build_gep(
                        i8_type,
                        result,
                        &[copy_index],
                        "i64.string.copy.destination",
                    )
                }
                .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(destination, byte)
                    .map_err(|error| error.to_string())?;
                let next_copy_index = self
                    .builder
                    .build_int_add(
                        copy_index,
                        i64_type.const_int(1, false),
                        "i64.string.copy.next",
                    )
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(copy_slot, next_copy_index)
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_unconditional_branch(copy_condition)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(terminate);
                let terminator = unsafe {
                    self.builder
                        .build_gep(i8_type, result, &[length], "i64.string.terminator")
                }
                .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(terminator, i8_type.const_zero())
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_return(Some(&result))
                    .map_err(|error| error.to_string())?;
            }
            self.functions.insert("__std_i64_to_str".into(), to_string);
            self.signatures.insert(
                "__std_i64_to_str".into(),
                (vec![ValueType::I64], ValueType::Str),
            );
        }
        if matches!(name, "__std_f64_to_str" | "__std_f32_to_str") {
            let snprintf = self.module.get_function("snprintf").unwrap_or_else(|| {
                self.module.add_function(
                    "snprintf",
                    self.context
                        .i32_type()
                        .fn_type(&[pointer.into(), i64_type.into(), pointer.into()], true),
                    None,
                )
            });
            let f64_type = self.context.f64_type();
            let f32_type = self.context.f32_type();
            for (builtin, format, is_f32) in [
                ("__std_f64_to_str", "%.17g", false),
                ("__std_f32_to_str", "%.9g", true),
            ] {
                if builtin != name {
                    continue;
                }
                let scalar = if is_f32 {
                    f32_type.into()
                } else {
                    f64_type.into()
                };
                let function_type = pointer.fn_type(&[scalar], false);
                let function = self.module.add_function(
                    if is_f32 {
                        "vaca_std_f32_to_str"
                    } else {
                        "vaca_std_f64_to_str"
                    },
                    function_type,
                    None,
                );
                let entry = self.context.append_basic_block(function, "entry");
                self.builder.position_at_end(entry);
                let allocate = self.byte_allocator()?;
                let buffer = self
                    .builder
                    .build_call(
                        allocate,
                        &[
                            pointer.const_null().into(),
                            i64_type.const_int(32, false).into(),
                        ],
                        "float.string.buffer",
                    )
                    .map_err(|error| error.to_string())?
                    .try_as_basic_value()
                    .basic()
                    .ok_or("allocator returned void")?
                    .into_pointer_value();
                let format = self
                    .builder
                    .build_global_string_ptr(format, "vaca_std_float_format")
                    .map_err(|error| error.to_string())?
                    .as_pointer_value();
                let mut value = function.get_nth_param(0).ok_or("missing float")?;
                if is_f32 {
                    value = self
                        .builder
                        .build_float_ext(
                            value.into_float_value(),
                            f64_type,
                            "float.string.promoted",
                        )
                        .map_err(|error| error.to_string())?
                        .into();
                }
                self.builder
                    .build_call(
                        snprintf,
                        &[
                            buffer.into(),
                            i64_type.const_int(32, false).into(),
                            format.into(),
                            value.into(),
                        ],
                        "float.string.format",
                    )
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_return(Some(&buffer))
                    .map_err(|error| error.to_string())?;
                self.functions.insert(builtin.into(), function);
                self.signatures.insert(
                    builtin.into(),
                    (
                        vec![if is_f32 {
                            ValueType::F32
                        } else {
                            ValueType::F64
                        }],
                        ValueType::Str,
                    ),
                );
            }
        }
        if matches!(name, "__std_str_ascii_upper" | "__std_str_ascii_lower") {
            let strlen = self.strlen_function();
            let allocate = self.byte_allocator()?;
            for (builtin, symbol, upper) in [
                ("__std_str_ascii_upper", "vaca_std_str_ascii_upper", true),
                ("__std_str_ascii_lower", "vaca_std_str_ascii_lower", false),
            ] {
                if builtin != name {
                    continue;
                }
                let function = self.module.add_function(
                    symbol,
                    pointer.fn_type(&[pointer.into()], false),
                    None,
                );
                let entry = self.context.append_basic_block(function, "entry");
                let condition = self.context.append_basic_block(function, "case.condition");
                let body = self.context.append_basic_block(function, "case.body");
                let finish = self.context.append_basic_block(function, "case.finish");
                self.builder.position_at_end(entry);
                let value = function
                    .get_nth_param(0)
                    .ok_or("missing string")?
                    .into_pointer_value();
                let length = self
                    .builder
                    .build_call(strlen, &[value.into()], "case.length")
                    .map_err(|error| error.to_string())?
                    .try_as_basic_value()
                    .basic()
                    .ok_or("strlen returned void")?
                    .into_int_value();
                let allocation_size = self
                    .builder
                    .build_int_add(length, i64_type.const_int(1, false), "case.size")
                    .map_err(|error| error.to_string())?;
                let result = self
                    .builder
                    .build_call(
                        allocate,
                        &[pointer.const_null().into(), allocation_size.into()],
                        "case.buffer",
                    )
                    .map_err(|error| error.to_string())?
                    .try_as_basic_value()
                    .basic()
                    .ok_or("allocator returned void")?
                    .into_pointer_value();
                let index_slot = self
                    .builder
                    .build_alloca(i64_type, "case.index")
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(index_slot, i64_type.const_zero())
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_unconditional_branch(condition)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(condition);
                let index = self
                    .builder
                    .build_load(i64_type, index_slot, "case.current")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let done = self
                    .builder
                    .build_int_compare(IntPredicate::SGE, index, length, "case.done")
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_conditional_branch(done, finish, body)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(body);
                let source = unsafe {
                    self.builder
                        .build_gep(i8_type, value, &[index], "case.source")
                }
                .map_err(|error| error.to_string())?;
                let byte = self
                    .builder
                    .build_load(i8_type, source, "case.byte")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let wide = self
                    .builder
                    .build_int_z_extend(byte, i32_type, "case.wide")
                    .map_err(|error| error.to_string())?;
                let lower = if upper {
                    i32_type.const_int(u64::from(b'a'), false)
                } else {
                    i32_type.const_int(u64::from(b'A'), false)
                };
                let upper_bound = if upper {
                    i32_type.const_int(u64::from(b'z'), false)
                } else {
                    i32_type.const_int(u64::from(b'Z'), false)
                };
                let at_least = self
                    .builder
                    .build_int_compare(IntPredicate::SGE, wide, lower, "case.at.least")
                    .map_err(|error| error.to_string())?;
                let at_most = self
                    .builder
                    .build_int_compare(IntPredicate::SLE, wide, upper_bound, "case.at.most")
                    .map_err(|error| error.to_string())?;
                let in_range = self
                    .builder
                    .build_and(at_least, at_most, "case.in.range")
                    .map_err(|error| error.to_string())?;
                let delta = i32_type.const_int(32, false);
                let shifted = if upper {
                    self.builder
                        .build_int_sub(wide, delta, "case.shifted")
                        .map_err(|error| error.to_string())?
                } else {
                    self.builder
                        .build_int_add(wide, delta, "case.shifted")
                        .map_err(|error| error.to_string())?
                };
                let converted = self
                    .builder
                    .build_select(in_range, shifted, wide, "case.converted")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                let narrowed = self
                    .builder
                    .build_int_truncate(converted, i8_type, "case.narrowed")
                    .map_err(|error| error.to_string())?;
                let destination = unsafe {
                    self.builder
                        .build_gep(i8_type, result, &[index], "case.destination")
                }
                .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(destination, narrowed)
                    .map_err(|error| error.to_string())?;
                let next = self
                    .builder
                    .build_int_add(index, i64_type.const_int(1, false), "case.next")
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(index_slot, next)
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_unconditional_branch(condition)
                    .map_err(|error| error.to_string())?;

                self.builder.position_at_end(finish);
                let terminator = unsafe {
                    self.builder
                        .build_gep(i8_type, result, &[length], "case.terminator")
                }
                .map_err(|error| error.to_string())?;
                self.builder
                    .build_store(terminator, i8_type.const_zero())
                    .map_err(|error| error.to_string())?;
                self.builder
                    .build_return(Some(&result))
                    .map_err(|error| error.to_string())?;
                self.functions.insert(builtin.into(), function);
                self.signatures
                    .insert(builtin.into(), (vec![ValueType::Str], ValueType::Str));
            }
        }
        if name == "__std_str_reverse" {
            let strlen = self.strlen_function();
            let memcpy = self.memcpy_function();
            let allocate = self.byte_allocator()?;
            let reverse = self.module.add_function(
                "vaca_std_str_reverse",
                pointer.fn_type(&[pointer.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(reverse, "entry");
            let outer = self.context.append_basic_block(reverse, "reverse.outer");
            let scan = self.context.append_basic_block(reverse, "reverse.scan");
            let previous = self.context.append_basic_block(reverse, "reverse.previous");
            let copy = self.context.append_basic_block(reverse, "reverse.copy");
            let finish = self.context.append_basic_block(reverse, "reverse.finish");
            self.builder.position_at_end(entry);
            let value = reverse
                .get_nth_param(0)
                .ok_or("missing string")?
                .into_pointer_value();
            let length = self
                .builder
                .build_call(strlen, &[value.into()], "reverse.length")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("strlen returned void")?
                .into_int_value();
            let allocation_size = self
                .builder
                .build_int_add(length, i64_type.const_int(1, false), "reverse.size")
                .map_err(|error| error.to_string())?;
            let result = self
                .builder
                .build_call(
                    allocate,
                    &[pointer.const_null().into(), allocation_size.into()],
                    "reverse.buffer",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?
                .into_pointer_value();
            let source_slot = self
                .builder
                .build_alloca(i64_type, "reverse.source")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(source_slot, length)
                .map_err(|error| error.to_string())?;
            let destination_slot = self
                .builder
                .build_alloca(i64_type, "reverse.destination")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(destination_slot, i64_type.const_zero())
                .map_err(|error| error.to_string())?;
            let start_slot = self
                .builder
                .build_alloca(i64_type, "reverse.start")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(outer)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(outer);
            let source_index = self
                .builder
                .build_load(i64_type, source_slot, "reverse.source.value")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let empty = self
                .builder
                .build_int_compare(
                    IntPredicate::SLE,
                    source_index,
                    i64_type.const_zero(),
                    "reverse.empty",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(empty, finish, scan)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(scan);
            let start = self
                .builder
                .build_int_sub(
                    source_index,
                    i64_type.const_int(1, false),
                    "reverse.start.value",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(start_slot, start)
                .map_err(|error| error.to_string())?;
            let scan_condition = self
                .context
                .append_basic_block(reverse, "reverse.scan.condition");
            self.builder
                .build_unconditional_branch(scan_condition)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(scan_condition);
            let start = self
                .builder
                .build_load(i64_type, start_slot, "reverse.scan.start")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let at_start = self
                .builder
                .build_int_compare(
                    IntPredicate::SLE,
                    start,
                    i64_type.const_zero(),
                    "reverse.at.start",
                )
                .map_err(|error| error.to_string())?;
            let start_address = unsafe {
                self.builder
                    .build_gep(i8_type, value, &[start], "reverse.scan.address")
            }
            .map_err(|error| error.to_string())?;
            let start_byte = self
                .builder
                .build_load(i8_type, start_address, "reverse.scan.byte")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let continuation_mask = i8_type.const_int(0xC0, false);
            let masked = self
                .builder
                .build_and(start_byte, continuation_mask, "reverse.scan.masked")
                .map_err(|error| error.to_string())?;
            let is_continuation = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    masked,
                    i8_type.const_int(0x80, false),
                    "reverse.scan.continuation",
                )
                .map_err(|error| error.to_string())?;
            let scan_done = self
                .builder
                .build_or(
                    at_start,
                    self.builder
                        .build_not(is_continuation, "reverse.scan.not")
                        .map_err(|error| error.to_string())?,
                    "reverse.scan.done",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(scan_done, copy, previous)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(previous);
            let start = self
                .builder
                .build_load(i64_type, start_slot, "reverse.previous.start")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let previous_start = self
                .builder
                .build_int_sub(
                    start,
                    i64_type.const_int(1, false),
                    "reverse.previous.value",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(start_slot, previous_start)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(scan_condition)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(copy);
            let start = self
                .builder
                .build_load(i64_type, start_slot, "reverse.copy.start")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let segment = self
                .builder
                .build_int_sub(source_index, start, "reverse.segment")
                .map_err(|error| error.to_string())?;
            let destination_index = self
                .builder
                .build_load(i64_type, destination_slot, "reverse.copy.destination")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let destination = unsafe {
                self.builder.build_gep(
                    i8_type,
                    result,
                    &[destination_index],
                    "reverse.copy.address",
                )
            }
            .map_err(|error| error.to_string())?;
            let segment_source = unsafe {
                self.builder
                    .build_gep(i8_type, value, &[start], "reverse.copy.source")
            }
            .map_err(|error| error.to_string())?;
            self.builder
                .build_call(
                    memcpy,
                    &[destination.into(), segment_source.into(), segment.into()],
                    "reverse.copy",
                )
                .map_err(|error| error.to_string())?;
            let next_destination = self
                .builder
                .build_int_add(destination_index, segment, "reverse.next.destination")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(destination_slot, next_destination)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(source_slot, start)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(outer)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(finish);
            let terminator = unsafe {
                self.builder
                    .build_gep(i8_type, result, &[length], "reverse.terminator")
            }
            .map_err(|error| error.to_string())?;
            self.builder
                .build_store(terminator, i8_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&result))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_str_reverse".into(), reverse);
            self.signatures.insert(
                "__std_str_reverse".into(),
                (vec![ValueType::Str], ValueType::Str),
            );
        }
        Ok(())
    }

    /// Map the floating-point math surface onto LLVM intrinsics. Using
    /// intrinsics rather than `extern "C"` declarations keeps user externs with
    /// the same C symbol independent and avoids depending on libm symbols.
    pub(in crate::codegen) fn emit_std_math_builtin(
        &mut self,
        name: &str,
    ) -> Result<(), Diagnostic> {
        // The backend lowers `llvm.pow`, `llvm.floor`, `llvm.ceil`,
        // `llvm.round`, and `llvm.trunc` to the matching libm symbol when no
        // native instruction is available, so user functions with those names
        // would silently replace the intrinsic.
        self.reject_runtime_libc_collisions(
            &[
                "pow",
                "powf",
                "floor",
                "floorf",
                "ceil",
                "ceilf",
                "round",
                "roundf",
                "trunc",
                "truncf",
                "exp",
                "expf",
                "log",
                "logf",
                "log2",
                "log2f",
                "log10",
                "log10f",
                "sin",
                "sinf",
                "cos",
                "cosf",
                "tan",
                "tanf",
                "atan2",
                "atan2f",
                "copysign",
                "copysignf",
            ],
            "the standard library",
        )?;
        let f64_type = self.context.f64_type();
        let f32_type = self.context.f32_type();
        let i64_type = self.i64_type();
        for (builtin, intrinsic, result, arguments) in [
            ("__std_sqrt_f64", "llvm.sqrt.f64", ValueType::F64, 1),
            ("__std_sqrt_f32", "llvm.sqrt.f32", ValueType::F32, 1),
            ("__std_pow_f64", "llvm.pow.f64", ValueType::F64, 2),
            ("__std_pow_f32", "llvm.pow.f32", ValueType::F32, 2),
            ("__std_floor_f64", "llvm.floor.f64", ValueType::F64, 1),
            ("__std_floor_f32", "llvm.floor.f32", ValueType::F32, 1),
            ("__std_ceil_f64", "llvm.ceil.f64", ValueType::F64, 1),
            ("__std_ceil_f32", "llvm.ceil.f32", ValueType::F32, 1),
            ("__std_round_f64", "llvm.round.f64", ValueType::F64, 1),
            ("__std_round_f32", "llvm.round.f32", ValueType::F32, 1),
            ("__std_trunc_f64", "llvm.trunc.f64", ValueType::F64, 1),
            ("__std_trunc_f32", "llvm.trunc.f32", ValueType::F32, 1),
            ("__std_abs_f64", "llvm.fabs.f64", ValueType::F64, 1),
            ("__std_abs_f32", "llvm.fabs.f32", ValueType::F32, 1),
            ("__std_exp_f64", "llvm.exp.f64", ValueType::F64, 1),
            ("__std_exp_f32", "llvm.exp.f32", ValueType::F32, 1),
            ("__std_ln_f64", "llvm.log.f64", ValueType::F64, 1),
            ("__std_ln_f32", "llvm.log.f32", ValueType::F32, 1),
            ("__std_log2_f64", "llvm.log2.f64", ValueType::F64, 1),
            ("__std_log2_f32", "llvm.log2.f32", ValueType::F32, 1),
            ("__std_log10_f64", "llvm.log10.f64", ValueType::F64, 1),
            ("__std_log10_f32", "llvm.log10.f32", ValueType::F32, 1),
            ("__std_sin_f64", "llvm.sin.f64", ValueType::F64, 1),
            ("__std_sin_f32", "llvm.sin.f32", ValueType::F32, 1),
            ("__std_cos_f64", "llvm.cos.f64", ValueType::F64, 1),
            ("__std_cos_f32", "llvm.cos.f32", ValueType::F32, 1),
            ("__std_tan_f64", "llvm.tan.f64", ValueType::F64, 1),
            ("__std_tan_f32", "llvm.tan.f32", ValueType::F32, 1),
            ("__std_atan2_f64", "llvm.atan2.f64", ValueType::F64, 2),
            ("__std_atan2_f32", "llvm.atan2.f32", ValueType::F32, 2),
            ("__std_copysign_f64", "llvm.copysign.f64", ValueType::F64, 2),
            ("__std_copysign_f32", "llvm.copysign.f32", ValueType::F32, 2),
        ] {
            if builtin != name {
                continue;
            }
            let scalar = match result {
                ValueType::F64 => f64_type.into(),
                ValueType::F32 => f32_type.into(),
                _ => unreachable!(),
            };
            let parameters = vec![scalar; arguments];
            let function_type = match result {
                ValueType::F64 => f64_type.fn_type(&parameters, false),
                ValueType::F32 => f32_type.fn_type(&parameters, false),
                _ => unreachable!(),
            };
            let function = self
                .module
                .get_function(intrinsic)
                .unwrap_or_else(|| self.module.add_function(intrinsic, function_type, None));
            self.functions.insert(builtin.into(), function);
            self.signatures
                .insert(builtin.into(), (vec![result; arguments], result));
            return Ok(());
        }

        if name == "__std_i64_to_f64" {
            let to_f64 = self.module.add_function(
                "vaca_std_i64_to_f64",
                f64_type.fn_type(&[i64_type.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(to_f64, "entry");
            self.builder.position_at_end(entry);
            let value = to_f64
                .get_nth_param(0)
                .ok_or("missing integer")?
                .into_int_value();
            let converted = self
                .builder
                .build_signed_int_to_float(value, f64_type, "i64.to.f64")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&converted))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_i64_to_f64".into(), to_f64);
            self.signatures.insert(
                "__std_i64_to_f64".into(),
                (vec![ValueType::I64], ValueType::F64),
            );
        }
        if name == "__std_i64_to_f32" {
            let to_f32 = self.module.add_function(
                "vaca_std_i64_to_f32",
                f32_type.fn_type(&[i64_type.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(to_f32, "entry");
            self.builder.position_at_end(entry);
            let value = to_f32
                .get_nth_param(0)
                .ok_or("missing integer")?
                .into_int_value();
            let converted = self
                .builder
                .build_signed_int_to_float(value, f32_type, "i64.to.f32")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&converted))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_i64_to_f32".into(), to_f32);
            self.signatures.insert(
                "__std_i64_to_f32".into(),
                (vec![ValueType::I64], ValueType::F32),
            );
        }

        // f64 can represent 2^63 exactly. Values in [-2^63, 2^63) convert
        // exactly to i64 after truncation; everything else traps (strict) or
        // saturates (lossy).
        let minimum = f64_type.const_float(-9_223_372_036_854_775_808.0);
        let upper_bound = f64_type.const_float(9_223_372_036_854_775_808.0);

        if name == "__std_f64_to_i64" {
            let exit = self.runtime_exit_function();
            let to_i64 = self.module.add_function(
                "vaca_std_f64_to_i64",
                i64_type.fn_type(&[f64_type.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(to_i64, "entry");
            let trap = self.context.append_basic_block(to_i64, "trap");
            let convert = self.context.append_basic_block(to_i64, "convert");
            self.builder.position_at_end(entry);
            let value = to_i64
                .get_nth_param(0)
                .ok_or("missing float")?
                .into_float_value();
            let nan = self
                .builder
                .build_float_compare(FloatPredicate::UNO, value, value, "f64.nan")
                .map_err(|error| error.to_string())?;
            let below = self
                .builder
                .build_float_compare(FloatPredicate::OLT, value, minimum, "f64.below")
                .map_err(|error| error.to_string())?;
            let above = self
                .builder
                .build_float_compare(FloatPredicate::OGE, value, upper_bound, "f64.above")
                .map_err(|error| error.to_string())?;
            let range = self
                .builder
                .build_or(below, above, "f64.out.of.range")
                .map_err(|error| error.to_string())?;
            let invalid = self
                .builder
                .build_or(nan, range, "f64.invalid")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(invalid, trap, convert)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(trap);
            self.builder
                .build_call(
                    exit,
                    &[self.context.i32_type().const_int(1, false).into()],
                    "f64.conversion.exit",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unreachable()
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(convert);
            let converted = self
                .builder
                .build_float_to_signed_int(value, i64_type, "f64.to.i64")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&converted))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_f64_to_i64".into(), to_i64);
            self.signatures.insert(
                "__std_f64_to_i64".into(),
                (vec![ValueType::F64], ValueType::I64),
            );
        }
        if name == "__std_f64_to_i64_lossy" {
            let to_i64_lossy = self.module.add_function(
                "vaca_std_f64_to_i64_lossy",
                i64_type.fn_type(&[f64_type.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(to_i64_lossy, "entry");
            self.builder.position_at_end(entry);
            let value = to_i64_lossy
                .get_nth_param(0)
                .ok_or("missing float")?
                .into_float_value();
            let nan = self
                .builder
                .build_float_compare(FloatPredicate::UNO, value, value, "f64.lossy.nan")
                .map_err(|error| error.to_string())?;
            let below = self
                .builder
                .build_float_compare(FloatPredicate::OLT, value, minimum, "f64.lossy.below")
                .map_err(|error| error.to_string())?;
            let above = self
                .builder
                .build_float_compare(FloatPredicate::OGE, value, upper_bound, "f64.lossy.above")
                .map_err(|error| error.to_string())?;
            let zero_float = f64_type.const_float(0.0);
            let finite = self
                .builder
                .build_select(above, zero_float, value, "f64.lossy.high")
                .map_err(|error| error.to_string())?
                .into_float_value();
            let finite = self
                .builder
                .build_select(below, zero_float, finite, "f64.lossy.low")
                .map_err(|error| error.to_string())?
                .into_float_value();
            let finite = self
                .builder
                .build_select(nan, zero_float, finite, "f64.lossy.nan.value")
                .map_err(|error| error.to_string())?
                .into_float_value();
            let converted = self
                .builder
                .build_float_to_signed_int(finite, i64_type, "f64.lossy.convert")
                .map_err(|error| error.to_string())?;
            let result = self
                .builder
                .build_select(
                    above,
                    i64_type.const_int(i64::MAX as u64, false),
                    converted,
                    "f64.lossy.max",
                )
                .map_err(|error| error.to_string())?
                .into_int_value();
            let result = self
                .builder
                .build_select(
                    below,
                    i64_type.const_int(i64::MIN as u64, false),
                    result,
                    "f64.lossy.min",
                )
                .map_err(|error| error.to_string())?
                .into_int_value();
            let result = self
                .builder
                .build_select(nan, i64_type.const_zero(), result, "f64.lossy.zero")
                .map_err(|error| error.to_string())?
                .into_int_value();
            self.builder
                .build_return(Some(&result))
                .map_err(|error| error.to_string())?;
            self.functions
                .insert("__std_f64_to_i64_lossy".into(), to_i64_lossy);
            self.signatures.insert(
                "__std_f64_to_i64_lossy".into(),
                (vec![ValueType::F64], ValueType::I64),
            );
        }
        Ok(())
    }

    pub(in crate::codegen) fn emit_std_io_builtin(&mut self, name: &str) -> Result<(), Diagnostic> {
        // `vaca_std_write_err` and `vaca_std_flush` live in the native runtime
        // and refer to the libc `stderr`/`stdout` stream globals. A Vaca
        // function with either name would interpose those globals in the link,
        // and the native helpers would treat code as a `FILE`.
        self.reject_runtime_libc_collisions(
            &[
                "ferror", "fflush", "free", "fwrite", "stderr", "stdin", "stdout",
            ],
            "the standard library",
        )?;
        let pointer = self.context.ptr_type(AddressSpace::default());
        let i32_type = self.context.i32_type();
        let i64_type = self.i64_type();
        let i8_type = self.context.i8_type();
        if name == "__std_write_err" {
            let write_err = self.module.add_function(
                "vaca_std_write_err",
                i64_type.fn_type(&[pointer.into()], false),
                None,
            );
            self.functions.insert("__std_write_err".into(), write_err);
            self.signatures.insert(
                "__std_write_err".into(),
                (vec![ValueType::Str], ValueType::I64),
            );
            return Ok(());
        }
        if name == "__std_flush" {
            let flush =
                self.module
                    .add_function("vaca_std_flush", i64_type.fn_type(&[], false), None);
            self.functions.insert("__std_flush".into(), flush);
            self.signatures
                .insert("__std_flush".into(), (vec![], ValueType::I64));
            return Ok(());
        }
        let getchar = self.getchar_function();
        let allocate = self.byte_allocator()?;
        let free = (!self.precise_gc).then(|| {
            self.module.get_function("free").unwrap_or_else(|| {
                self.module.add_function(
                    "free",
                    self.context.void_type().fn_type(&[pointer.into()], false),
                    None,
                )
            })
        });
        let ferror = self.module.get_function("ferror").unwrap_or_else(|| {
            self.module
                .add_function("ferror", i32_type.fn_type(&[pointer.into()], false), None)
        });
        let stdin = self
            .module
            .get_global("stdin")
            .unwrap_or_else(|| self.module.add_global(pointer, None, "stdin"));
        // This helper has no generated root frame. Its growable buffer lives
        // only in the `line.buffer` native stack slot, so each growth passes the
        // old allocation as `byte_allocator`'s previous argument. In precise
        // mode `vaca_gc_bytes` roots that allocation during collection and then
        // copies it. Do not allocate between loading the buffer and passing it.
        if name == "__std_read_line" {
            let read_line = self.module.add_function(
                "vaca_std_read_line",
                i64_type.fn_type(&[pointer.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(read_line, "entry");
            let loop_block = self.context.append_basic_block(read_line, "line.loop");
            let grow = self.context.append_basic_block(read_line, "line.grow");
            let store_byte = self.context.append_basic_block(read_line, "line.store");
            let newline = self.context.append_basic_block(read_line, "line.newline");
            let eof = self.context.append_basic_block(read_line, "line.eof");
            let finish = self.context.append_basic_block(read_line, "line.finish");
            let invalid = self.context.append_basic_block(read_line, "line.invalid");
            let read_error = self
                .context
                .append_basic_block(read_line, "line.read.error");
            let discard = self.context.append_basic_block(read_line, "line.discard");
            self.builder.position_at_end(entry);
            let slot = read_line
                .get_nth_param(0)
                .ok_or("missing line output slot")?
                .into_pointer_value();
            let buffer_slot = self
                .builder
                .build_alloca(pointer, "line.buffer")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(buffer_slot, pointer.const_null())
                .map_err(|error| error.to_string())?;
            if self.precise_gc {
                self.builder
                    .build_call(
                        self.gc_runtime("vaca_gc_push_root"),
                        &[buffer_slot.into()],
                        "line.root",
                    )
                    .map_err(|error| error.to_string())?;
            }
            let length_slot = self
                .builder
                .build_alloca(i64_type, "line.length")
                .map_err(|error| error.to_string())?;
            let capacity_slot = self
                .builder
                .build_alloca(i64_type, "line.capacity")
                .map_err(|error| error.to_string())?;
            let character_slot = self
                .builder
                .build_alloca(i32_type, "line.character")
                .map_err(|error| error.to_string())?;
            let initial = self
                .builder
                .build_call(
                    allocate,
                    &[
                        pointer.const_null().into(),
                        i64_type.const_int(64, false).into(),
                    ],
                    "line.allocation",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?;
            self.builder
                .build_store(buffer_slot, initial)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(length_slot, i64_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, i64_type.const_int(64, false))
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(loop_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(loop_block);
            let character = self
                .builder
                .build_call(getchar, &[], "line.getchar")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("getchar returned void")?
                .into_int_value();
            self.builder
                .build_store(character_slot, character)
                .map_err(|error| error.to_string())?;
            let eof_test = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    character,
                    i32_type.const_all_ones(),
                    "line.eof.test",
                )
                .map_err(|error| error.to_string())?;
            let nul_test = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    character,
                    i32_type.const_zero(),
                    "line.nul.test",
                )
                .map_err(|error| error.to_string())?;
            let newline_test = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    character,
                    i32_type.const_int(10, false),
                    "line.newline.test",
                )
                .map_err(|error| error.to_string())?;
            let not_eof = self.context.append_basic_block(read_line, "line.not.eof");
            let not_nul = self.context.append_basic_block(read_line, "line.not.nul");
            self.builder
                .build_conditional_branch(eof_test, eof, not_eof)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(not_eof);
            self.builder
                .build_conditional_branch(nul_test, discard, not_nul)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(not_nul);
            self.builder
                .build_conditional_branch(newline_test, newline, store_byte)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(store_byte);
            let length = self
                .builder
                .build_load(i64_type, length_slot, "line.store.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "line.store.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let next = self
                .builder
                .build_int_add(length, i64_type.const_int(1, false), "line.next.length")
                .map_err(|error| error.to_string())?;
            let full = self
                .builder
                .build_int_compare(IntPredicate::SGE, next, capacity, "line.full")
                .map_err(|error| error.to_string())?;
            let room = self.context.append_basic_block(read_line, "line.room");
            self.builder
                .build_conditional_branch(full, grow, room)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(grow);
            // The old buffer is the allocator's protected previous allocation.
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "line.grow.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let new_capacity = self
                .builder
                .build_int_mul(
                    capacity,
                    i64_type.const_int(2, false),
                    "line.grow.capacity.value",
                )
                .map_err(|error| error.to_string())?;
            let old_buffer = self
                .builder
                .build_load(pointer, buffer_slot, "line.grow.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let new_buffer = self
                .builder
                .build_call(
                    allocate,
                    &[old_buffer.into(), new_capacity.into()],
                    "line.grow.allocation",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?;
            self.builder
                .build_store(buffer_slot, new_buffer)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, new_capacity)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(room)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(room);
            let length = self
                .builder
                .build_load(i64_type, length_slot, "line.room.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let buffer = self
                .builder
                .build_load(pointer, buffer_slot, "line.room.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let character = self
                .builder
                .build_load(i32_type, character_slot, "line.room.character")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let byte = self
                .builder
                .build_int_truncate(character, i8_type, "line.byte")
                .map_err(|error| error.to_string())?;
            let address = unsafe {
                self.builder
                    .build_gep(i8_type, buffer, &[length], "line.address")
            }
            .map_err(|error| error.to_string())?;
            self.builder
                .build_store(address, byte)
                .map_err(|error| error.to_string())?;
            let next = self
                .builder
                .build_int_add(length, i64_type.const_int(1, false), "line.stored.length")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(length_slot, next)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(loop_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(newline);
            let mut length_value = self
                .builder
                .build_load(i64_type, length_slot, "line.newline.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let buffer_value = self
                .builder
                .build_load(pointer, buffer_slot, "line.newline.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let has_prefix = self
                .builder
                .build_int_compare(
                    IntPredicate::SGT,
                    length_value,
                    i64_type.const_zero(),
                    "line.has.prefix",
                )
                .map_err(|error| error.to_string())?;
            let strip_cr = self.context.append_basic_block(read_line, "line.strip.cr");
            let terminate = self.context.append_basic_block(read_line, "line.terminate");
            self.builder
                .build_conditional_branch(has_prefix, strip_cr, terminate)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(strip_cr);
            let last_index = self
                .builder
                .build_int_sub(
                    length_value,
                    i64_type.const_int(1, false),
                    "line.last.index",
                )
                .map_err(|error| error.to_string())?;
            let last_address = unsafe {
                self.builder
                    .build_gep(i8_type, buffer_value, &[last_index], "line.last.address")
            }
            .map_err(|error| error.to_string())?;
            let last = self
                .builder
                .build_load(i8_type, last_address, "line.last.byte")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let is_cr = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    last,
                    i8_type.const_int(13, false),
                    "line.is.cr",
                )
                .map_err(|error| error.to_string())?;
            let keep = self.context.append_basic_block(read_line, "line.keep");
            let strip = self.context.append_basic_block(read_line, "line.strip");
            self.builder
                .build_conditional_branch(is_cr, strip, keep)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(strip);
            length_value = self
                .builder
                .build_int_sub(
                    length_value,
                    i64_type.const_int(1, false),
                    "line.stripped.length",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(length_slot, length_value)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(terminate)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(keep);
            self.builder
                .build_unconditional_branch(terminate)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(eof);
            let stdin_stream = self
                .builder
                .build_load(pointer, stdin.as_pointer_value(), "line.stdin")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let read_status = self
                .builder
                .build_call(ferror, &[stdin_stream.into()], "line.ferror")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("ferror returned void")?
                .into_int_value();
            let read_failed = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    read_status,
                    i32_type.const_zero(),
                    "line.read.failed",
                )
                .map_err(|error| error.to_string())?;
            let eof_check = self.context.append_basic_block(read_line, "line.eof.check");
            self.builder
                .build_conditional_branch(read_failed, read_error, eof_check)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(eof_check);
            let eof_length = self
                .builder
                .build_load(i64_type, length_slot, "line.eof.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let is_empty = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    eof_length,
                    i64_type.const_zero(),
                    "line.eof.empty",
                )
                .map_err(|error| error.to_string())?;
            let eof_data = self.context.append_basic_block(read_line, "line.eof.data");
            self.builder
                .build_conditional_branch(is_empty, finish, eof_data)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(eof_data);
            self.builder
                .build_store(length_slot, eof_length)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(terminate)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(terminate);
            let final_length = self
                .builder
                .build_load(i64_type, length_slot, "line.final.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let final_buffer = self
                .builder
                .build_load(pointer, buffer_slot, "line.final.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let terminator = unsafe {
                self.builder
                    .build_gep(i8_type, final_buffer, &[final_length], "line.terminator")
            }
            .map_err(|error| error.to_string())?;
            self.builder
                .build_store(terminator, i8_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(slot, final_buffer)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&i64_type.const_zero()))
                .map_err(|error| error.to_string())?;

            for (block, status, label) in [
                (finish, i64_type.const_all_ones(), "line.finish.free"),
                (invalid, i64_type.const_int(1, false), "line.invalid.free"),
                (
                    read_error,
                    i64_type.const_int(2, false),
                    "line.read.error.free",
                ),
            ] {
                self.builder.position_at_end(block);
                if let Some(free) = free {
                    let buffer = self
                        .builder
                        .build_load(pointer, buffer_slot, label)
                        .map_err(|error| error.to_string())?;
                    self.builder
                        .build_call(free, &[buffer.into()], label)
                        .map_err(|error| error.to_string())?;
                }
                self.builder
                    .build_return(Some(&status))
                    .map_err(|error| error.to_string())?;
            }

            self.builder.position_at_end(discard);
            let discarded = self
                .builder
                .build_call(getchar, &[], "line.discard.getchar")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("getchar returned void")?
                .into_int_value();
            let at_eof = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    discarded,
                    i32_type.const_all_ones(),
                    "line.discard.eof",
                )
                .map_err(|error| error.to_string())?;
            let at_newline = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    discarded,
                    i32_type.const_int(10, false),
                    "line.discard.newline",
                )
                .map_err(|error| error.to_string())?;
            let discard_end = self
                .builder
                .build_or(at_eof, at_newline, "line.discard.end")
                .map_err(|error| error.to_string())?;
            let discard_next = self
                .context
                .append_basic_block(read_line, "line.discard.next");
            self.builder
                .build_conditional_branch(discard_end, invalid, discard_next)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(discard_next);
            self.builder
                .build_unconditional_branch(discard)
                .map_err(|error| error.to_string())?;

            self.finish_gc_root_scope(read_line)?;
            self.functions.insert("__std_read_line".into(), read_line);
            let slot_type = self.resolve_type(
                &Type::RawPointer(Box::new(Type::Str), true),
                Span {
                    line: 1,
                    column: 1,
                    end_column: 1,
                    file: None,
                },
            )?;
            self.signatures
                .insert("__std_read_line".into(), (vec![slot_type], ValueType::I64));
        }
        if name == "__std_read_to_string" {
            let read_to_string = self.module.add_function(
                "vaca_std_read_to_string",
                i64_type.fn_type(&[pointer.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(read_to_string, "entry");
            let loop_block = self
                .context
                .append_basic_block(read_to_string, "read.to.string.loop");
            let check = self
                .context
                .append_basic_block(read_to_string, "read.to.string.check");
            let full = self
                .context
                .append_basic_block(read_to_string, "read.to.string.full");
            let grow = self
                .context
                .append_basic_block(read_to_string, "read.to.string.grow");
            let store = self
                .context
                .append_basic_block(read_to_string, "read.to.string.store");
            let eof = self
                .context
                .append_basic_block(read_to_string, "read.to.string.eof");
            let invalid = self
                .context
                .append_basic_block(read_to_string, "read.to.string.invalid");
            let discard = self
                .context
                .append_basic_block(read_to_string, "read.to.string.discard");
            let discard_next = self
                .context
                .append_basic_block(read_to_string, "read.to.string.discard.next");
            let read_error = self
                .context
                .append_basic_block(read_to_string, "read.to.string.error");
            let success = self
                .context
                .append_basic_block(read_to_string, "read.to.string.success");
            self.builder.position_at_end(entry);
            let out_slot = read_to_string
                .get_nth_param(0)
                .ok_or("missing read output slot")?
                .into_pointer_value();
            let buffer_slot = self
                .builder
                .build_alloca(pointer, "read.to.string.buffer")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(buffer_slot, pointer.const_null())
                .map_err(|error| error.to_string())?;
            if self.precise_gc {
                self.builder
                    .build_call(
                        self.gc_runtime("vaca_gc_push_root"),
                        &[buffer_slot.into()],
                        "read.to.string.root",
                    )
                    .map_err(|error| error.to_string())?;
            }
            let length_slot = self
                .builder
                .build_alloca(i64_type, "read.to.string.length")
                .map_err(|error| error.to_string())?;
            let capacity_slot = self
                .builder
                .build_alloca(i64_type, "read.to.string.capacity")
                .map_err(|error| error.to_string())?;
            let character_slot = self
                .builder
                .build_alloca(i32_type, "read.to.string.character")
                .map_err(|error| error.to_string())?;
            let initial = self
                .builder
                .build_call(
                    allocate,
                    &[
                        pointer.const_null().into(),
                        i64_type.const_int(4096, false).into(),
                    ],
                    "read.to.string.initial",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?;
            self.builder
                .build_store(buffer_slot, initial)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(length_slot, i64_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, i64_type.const_int(4096, false))
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(loop_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(loop_block);
            let character = self
                .builder
                .build_call(getchar, &[], "read.to.string.getchar")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("getchar returned void")?
                .into_int_value();
            self.builder
                .build_store(character_slot, character)
                .map_err(|error| error.to_string())?;
            let at_eof = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    character,
                    i32_type.const_all_ones(),
                    "read.to.string.eof",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(at_eof, eof, check)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(check);
            let at_nul = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    character,
                    i32_type.const_zero(),
                    "read.to.string.nul",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(at_nul, discard, full)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(full);
            let length = self
                .builder
                .build_load(i64_type, length_slot, "read.to.string.current.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "read.to.string.current.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let required = self
                .builder
                .build_int_add(
                    length,
                    i64_type.const_int(1, false),
                    "read.to.string.required",
                )
                .map_err(|error| error.to_string())?;
            let is_full = self
                .builder
                .build_int_compare(IntPredicate::SGE, required, capacity, "read.to.string.full")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(is_full, grow, store)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(grow);
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "read.to.string.grow.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let new_capacity = self
                .builder
                .build_int_mul(
                    capacity,
                    i64_type.const_int(2, false),
                    "read.to.string.new.capacity",
                )
                .map_err(|error| error.to_string())?;
            let old_buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.to.string.old.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let new_buffer = self
                .builder
                .build_call(
                    allocate,
                    &[old_buffer.into(), new_capacity.into()],
                    "read.to.string.grow.allocation",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?;
            self.builder
                .build_store(buffer_slot, new_buffer)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, new_capacity)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(store)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(store);
            let character = self
                .builder
                .build_load(i32_type, character_slot, "read.to.string.store.character")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let byte = self
                .builder
                .build_int_truncate(character, i8_type, "read.to.string.byte")
                .map_err(|error| error.to_string())?;
            let length = self
                .builder
                .build_load(i64_type, length_slot, "read.to.string.store.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.to.string.store.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let address = unsafe {
                self.builder
                    .build_gep(i8_type, buffer, &[length], "read.to.string.address")
            }
            .map_err(|error| error.to_string())?;
            self.builder
                .build_store(address, byte)
                .map_err(|error| error.to_string())?;
            let next = self
                .builder
                .build_int_add(length, i64_type.const_int(1, false), "read.to.string.next")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(length_slot, next)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(loop_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(eof);
            let stdin_stream = self
                .builder
                .build_load(pointer, stdin.as_pointer_value(), "read.to.string.stdin")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let error = self
                .builder
                .build_call(ferror, &[stdin_stream.into()], "read.to.string.ferror")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("ferror returned void")?
                .into_int_value();
            let failed = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    error,
                    i32_type.const_zero(),
                    "read.to.string.failed",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(failed, read_error, success)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(success);
            let length = self
                .builder
                .build_load(i64_type, length_slot, "read.to.string.final.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.to.string.final.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let terminator = unsafe {
                self.builder
                    .build_gep(i8_type, buffer, &[length], "read.to.string.terminator")
            }
            .map_err(|error| error.to_string())?;
            self.builder
                .build_store(terminator, i8_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(out_slot, buffer)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&i64_type.const_zero()))
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(discard);
            let discarded = self
                .builder
                .build_call(getchar, &[], "read.to.string.discard.getchar")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("getchar returned void")?
                .into_int_value();
            let at_eof = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    discarded,
                    i32_type.const_all_ones(),
                    "read.to.string.discard.eof",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(at_eof, invalid, discard_next)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(discard_next);
            self.builder
                .build_unconditional_branch(discard)
                .map_err(|error| error.to_string())?;

            for (block, status, label) in [
                (invalid, 1u64, "read.to.string.invalid.free"),
                (read_error, 2, "read.to.string.error.free"),
            ] {
                self.builder.position_at_end(block);
                if let Some(free) = free {
                    let buffer = self
                        .builder
                        .build_load(pointer, buffer_slot, label)
                        .map_err(|error| error.to_string())?;
                    self.builder
                        .build_call(free, &[buffer.into()], label)
                        .map_err(|error| error.to_string())?;
                }
                self.builder
                    .build_return(Some(&i64_type.const_int(status, false)))
                    .map_err(|error| error.to_string())?;
            }
            self.finish_gc_root_scope(read_to_string)?;
            self.functions
                .insert("__std_read_to_string".into(), read_to_string);
            let slot_type = self.resolve_type(
                &Type::RawPointer(Box::new(Type::Str), true),
                Span {
                    line: 1,
                    column: 1,
                    end_column: 1,
                    file: None,
                },
            )?;
            self.signatures.insert(
                "__std_read_to_string".into(),
                (vec![slot_type], ValueType::I64),
            );
        }
        Ok(())
    }

    pub(in crate::codegen) fn emit_std_fs_builtin(&mut self, name: &str) -> Result<(), Diagnostic> {
        self.reject_runtime_libc_collisions(
            &[
                "access",
                "closedir",
                "fclose",
                "ferror",
                "fopen",
                "fread",
                "fwrite",
                "mkdir",
                "opendir",
                "readdir",
                "remove",
                "rename",
                "rmdir",
                "unlink",
                "__errno_location",
            ],
            "the standard library",
        )?;
        let pointer = self.context.ptr_type(AddressSpace::default());
        let i8_type = self.context.i8_type();
        let i32_type = self.context.i32_type();
        let i64_type = self.i64_type();
        for (intrinsic, symbol, arity) in [
            ("__std_fs_exists", "vaca_std_fs_exists", 1usize),
            ("__std_fs_remove", "vaca_std_fs_remove", 1),
            ("__std_fs_mkdir", "vaca_std_fs_mkdir", 1),
            ("__std_fs_rmdir", "vaca_std_fs_rmdir", 1),
            ("__std_fs_dir_open", "vaca_std_fs_dir_open", 1),
            ("__std_fs_rename", "vaca_std_fs_rename", 2),
            ("__std_fs_append", "vaca_std_fs_append", 2),
        ] {
            if intrinsic == name {
                let parameters = vec![pointer.into(); arity];
                let function =
                    self.module
                        .add_function(symbol, i64_type.fn_type(&parameters, false), None);
                self.functions.insert(intrinsic.into(), function);
                self.signatures.insert(
                    intrinsic.into(),
                    (vec![ValueType::Str; arity], ValueType::I64),
                );
                return Ok(());
            }
        }
        if name == "__std_fs_dir_close" {
            let dir_close = self.module.add_function(
                "vaca_std_fs_dir_close",
                i64_type.fn_type(&[i64_type.into()], false),
                None,
            );
            self.functions
                .insert("__std_fs_dir_close".into(), dir_close);
            self.signatures.insert(
                "__std_fs_dir_close".into(),
                (vec![ValueType::I64], ValueType::I64),
            );
            return Ok(());
        }
        let strlen = self.strlen_function();
        let fopen = self.module.get_function("fopen").unwrap_or_else(|| {
            self.module.add_function(
                "fopen",
                pointer.fn_type(&[pointer.into(), pointer.into()], false),
                None,
            )
        });
        let fclose = self.module.get_function("fclose").unwrap_or_else(|| {
            self.module
                .add_function("fclose", i32_type.fn_type(&[pointer.into()], false), None)
        });
        let ferror = self.module.get_function("ferror").unwrap_or_else(|| {
            self.module
                .add_function("ferror", i32_type.fn_type(&[pointer.into()], false), None)
        });
        let fread = self.module.get_function("fread").unwrap_or_else(|| {
            self.module.add_function(
                "fread",
                i64_type.fn_type(
                    &[
                        pointer.into(),
                        i64_type.into(),
                        i64_type.into(),
                        pointer.into(),
                    ],
                    false,
                ),
                None,
            )
        });

        // Like `vaca_std_read_line`, this helper keeps its growable file buffer
        // only in native stack storage. Every growth must pass the previous
        // allocation to `byte_allocator`, which roots it across the collection
        // and copies it in precise mode.
        if name == "__std_fs_read" {
            let allocate = self.byte_allocator()?;
            let read = self.module.add_function(
                "vaca_std_fs_read",
                i64_type.fn_type(&[pointer.into(), pointer.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(read, "entry");
            let loop_block = self.context.append_basic_block(read, "read.loop");
            let grow = self.context.append_basic_block(read, "read.grow");
            let read_status = self.context.append_basic_block(read, "read.status");
            let eof = self.context.append_basic_block(read, "read.eof");
            let grow_eof = self.context.append_basic_block(read, "read.eof.grow");
            let terminate = self.context.append_basic_block(read, "read.terminate");
            let scan = self.context.append_basic_block(read, "read.scan");
            let scan_next = self.context.append_basic_block(read, "read.scan.next");
            let success = self.context.append_basic_block(read, "read.success");
            let invalid = self.context.append_basic_block(read, "read.invalid");
            let read_error = self.context.append_basic_block(read, "read.error");
            let open_error = self.context.append_basic_block(read, "read.open.error");
            self.builder.position_at_end(entry);
            let path = read.get_nth_param(0).ok_or("missing file path")?;
            let out_slot = read
                .get_nth_param(1)
                .ok_or("missing file output slot")?
                .into_pointer_value();
            let buffer_slot = self
                .builder
                .build_alloca(pointer, "read.buffer")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(buffer_slot, pointer.const_null())
                .map_err(|error| error.to_string())?;
            if self.precise_gc {
                self.builder
                    .build_call(
                        self.gc_runtime("vaca_gc_push_root"),
                        &[buffer_slot.into()],
                        "read.root",
                    )
                    .map_err(|error| error.to_string())?;
            }
            let length_slot = self
                .builder
                .build_alloca(i64_type, "read.length")
                .map_err(|error| error.to_string())?;
            let capacity_slot = self
                .builder
                .build_alloca(i64_type, "read.capacity")
                .map_err(|error| error.to_string())?;
            let file_slot = self
                .builder
                .build_alloca(pointer, "read.file")
                .map_err(|error| error.to_string())?;
            let scan_slot = self
                .builder
                .build_alloca(i64_type, "read.scan.index")
                .map_err(|error| error.to_string())?;
            let mode = self
                .builder
                .build_global_string_ptr("rb", "read.mode")
                .map_err(|error| error.to_string())?
                .as_pointer_value();
            let file = self
                .builder
                .build_call(fopen, &[path.into(), mode.into()], "read.file.open")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("fopen returned void")?
                .into_pointer_value();
            self.builder
                .build_store(file_slot, file)
                .map_err(|error| error.to_string())?;
            let open_failed = self
                .builder
                .build_is_null(file, "read.file.null")
                .map_err(|error| error.to_string())?;
            let open_success = self.context.append_basic_block(read, "read.open.success");
            self.builder
                .build_conditional_branch(open_failed, open_error, open_success)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(open_success);
            let initial = self
                .builder
                .build_call(
                    allocate,
                    &[
                        pointer.const_null().into(),
                        i64_type.const_int(4096, false).into(),
                    ],
                    "read.allocation",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?;
            self.builder
                .build_store(buffer_slot, initial)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(length_slot, i64_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, i64_type.const_int(4096, false))
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(loop_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(loop_block);
            let length = self
                .builder
                .build_load(i64_type, length_slot, "read.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "read.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let full = self
                .builder
                .build_int_compare(IntPredicate::SGE, length, capacity, "read.full")
                .map_err(|error| error.to_string())?;
            let do_read = self.context.append_basic_block(read, "read.do");
            self.builder
                .build_conditional_branch(full, grow, do_read)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(grow);
            // The old buffer is the allocator's protected previous allocation.
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "read.grow.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let new_capacity = self
                .builder
                .build_int_mul(
                    capacity,
                    i64_type.const_int(2, false),
                    "read.grow.capacity.value",
                )
                .map_err(|error| error.to_string())?;
            let old_buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.grow.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let new_buffer = self
                .builder
                .build_call(
                    allocate,
                    &[old_buffer.into(), new_capacity.into()],
                    "read.grow.allocation",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?;
            self.builder
                .build_store(buffer_slot, new_buffer)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, new_capacity)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(loop_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(do_read);
            let length = self
                .builder
                .build_load(i64_type, length_slot, "read.do.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "read.do.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let available = self
                .builder
                .build_int_sub(capacity, length, "read.available")
                .map_err(|error| error.to_string())?;
            let buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.do.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let destination = unsafe {
                self.builder
                    .build_gep(i8_type, buffer, &[length], "read.destination")
            }
            .map_err(|error| error.to_string())?;
            let file = self
                .builder
                .build_load(pointer, file_slot, "read.do.file")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let got = self
                .builder
                .build_call(
                    fread,
                    &[
                        destination.into(),
                        i64_type.const_int(1, false).into(),
                        available.into(),
                        file.into(),
                    ],
                    "read.count",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("fread returned void")?
                .into_int_value();
            let no_data = self
                .builder
                .build_int_compare(IntPredicate::EQ, got, i64_type.const_zero(), "read.no.data")
                .map_err(|error| error.to_string())?;
            let store_data = self.context.append_basic_block(read, "read.store");
            self.builder
                .build_conditional_branch(no_data, read_status, store_data)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(store_data);
            let next_length = self
                .builder
                .build_int_add(length, got, "read.next.length")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(length_slot, next_length)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(loop_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(read_status);
            let file = self
                .builder
                .build_load(pointer, file_slot, "read.status.file")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let error = self
                .builder
                .build_call(ferror, &[file.into()], "read.ferror")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("ferror returned void")?
                .into_int_value();
            let failed = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    error,
                    i32_type.const_zero(),
                    "read.failed",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(failed, read_error, eof)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(eof);
            let length = self
                .builder
                .build_load(i64_type, length_slot, "read.eof.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "read.eof.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let needs_room = self
                .builder
                .build_int_compare(IntPredicate::SGE, length, capacity, "read.eof.full")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(needs_room, grow_eof, terminate)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(grow_eof);
            // Reserve the trailing NUL through the same protected-growth path.
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "read.eof.grow.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let new_capacity = self
                .builder
                .build_int_add(
                    capacity,
                    i64_type.const_int(1, false),
                    "read.eof.grow.capacity.value",
                )
                .map_err(|error| error.to_string())?;
            let old_buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.eof.grow.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let new_buffer = self
                .builder
                .build_call(
                    allocate,
                    &[old_buffer.into(), new_capacity.into()],
                    "read.eof.grow.allocation",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?;
            self.builder
                .build_store(buffer_slot, new_buffer)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, new_capacity)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(terminate)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(terminate);
            let length = self
                .builder
                .build_load(i64_type, length_slot, "read.terminate.length")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.terminate.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let terminator = unsafe {
                self.builder
                    .build_gep(i8_type, buffer, &[length], "read.terminator")
            }
            .map_err(|error| error.to_string())?;
            self.builder
                .build_store(terminator, i8_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(scan_slot, i64_type.const_zero())
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(scan)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(scan);
            let scan_index = self
                .builder
                .build_load(i64_type, scan_slot, "read.scan.index")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let scan_done = self
                .builder
                .build_int_compare(IntPredicate::SGE, scan_index, length, "read.scan.done")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(scan_done, success, scan_next)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(scan_next);
            let buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.scan.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let address = unsafe {
                self.builder
                    .build_gep(i8_type, buffer, &[scan_index], "read.scan.address")
            }
            .map_err(|error| error.to_string())?;
            let byte = self
                .builder
                .build_load(i8_type, address, "read.scan.byte")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let is_nul = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    byte,
                    i8_type.const_zero(),
                    "read.scan.nul",
                )
                .map_err(|error| error.to_string())?;
            let scan_advance = self.context.append_basic_block(read, "read.scan.advance");
            self.builder
                .build_conditional_branch(is_nul, invalid, scan_advance)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(scan_advance);
            let next_scan = self
                .builder
                .build_int_add(
                    scan_index,
                    i64_type.const_int(1, false),
                    "read.scan.next.index",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(scan_slot, next_scan)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(scan)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(success);
            let file = self
                .builder
                .build_load(pointer, file_slot, "read.success.file")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let close_status = self
                .builder
                .build_call(fclose, &[file.into()], "read.close")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("fclose returned void")?
                .into_int_value();
            let close_failed = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    close_status,
                    i32_type.const_zero(),
                    "read.close.failed",
                )
                .map_err(|error| error.to_string())?;
            let store_result = self.context.append_basic_block(read, "read.store.result");
            let close_error = self.context.append_basic_block(read, "read.close.error");
            self.builder
                .build_conditional_branch(close_failed, close_error, store_result)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(store_result);
            let buffer = self
                .builder
                .build_load(pointer, buffer_slot, "read.result.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            self.builder
                .build_store(out_slot, buffer)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&i64_type.const_zero()))
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(close_error);
            self.builder
                .build_return(Some(&i64_type.const_int(2, false)))
                .map_err(|error| error.to_string())?;

            for (block, status) in [(invalid, 3u64), (read_error, 2), (open_error, 1)] {
                self.builder.position_at_end(block);
                if status != 1 {
                    let file = self
                        .builder
                        .build_load(pointer, file_slot, "read.error.file")
                        .map_err(|error| error.to_string())?
                        .into_pointer_value();
                    self.builder
                        .build_call(fclose, &[file.into()], "read.error.close")
                        .map_err(|error| error.to_string())?;
                }
                self.builder
                    .build_return(Some(&i64_type.const_int(status, false)))
                    .map_err(|error| error.to_string())?;
            }
            self.finish_gc_root_scope(read)?;
            self.functions.insert("__std_fs_read".into(), read);
            let slot_type = self.resolve_type(
                &Type::RawPointer(Box::new(Type::Str), true),
                Span {
                    line: 1,
                    column: 1,
                    end_column: 1,
                    file: None,
                },
            )?;
            self.signatures.insert(
                "__std_fs_read".into(),
                (vec![ValueType::Str, slot_type], ValueType::I64),
            );
        }
        if name == "__std_fs_write" {
            let write = self.module.add_function(
                "vaca_std_fs_write",
                i64_type.fn_type(&[pointer.into(), pointer.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(write, "entry");
            let open_error = self.context.append_basic_block(write, "write.open.error");
            let write_error = self.context.append_basic_block(write, "write.error");
            let success = self.context.append_basic_block(write, "write.success");
            self.builder.position_at_end(entry);
            let path = write.get_nth_param(0).ok_or("missing write path")?;
            let contents = write
                .get_nth_param(1)
                .ok_or("missing write contents")?
                .into_pointer_value();
            let length = self
                .builder
                .build_call(strlen, &[contents.into()], "write.length")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("strlen returned void")?
                .into_int_value();
            let mode = self
                .builder
                .build_global_string_ptr("wb", "write.mode")
                .map_err(|error| error.to_string())?
                .as_pointer_value();
            let file = self
                .builder
                .build_call(fopen, &[path.into(), mode.into()], "write.file.open")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("fopen returned void")?
                .into_pointer_value();
            let open_failed = self
                .builder
                .build_is_null(file, "write.file.null")
                .map_err(|error| error.to_string())?;
            let do_write = self.context.append_basic_block(write, "write.do");
            self.builder
                .build_conditional_branch(open_failed, open_error, do_write)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(do_write);
            let fwrite = self.module.get_function("fwrite").unwrap_or_else(|| {
                self.module.add_function(
                    "fwrite",
                    i64_type.fn_type(
                        &[
                            pointer.into(),
                            i64_type.into(),
                            i64_type.into(),
                            pointer.into(),
                        ],
                        false,
                    ),
                    None,
                )
            });
            let written = self
                .builder
                .build_call(
                    fwrite,
                    &[
                        contents.into(),
                        i64_type.const_int(1, false).into(),
                        length.into(),
                        file.into(),
                    ],
                    "write.count",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("fwrite returned void")?
                .into_int_value();
            let short = self
                .builder
                .build_int_compare(IntPredicate::NE, written, length, "write.short")
                .map_err(|error| error.to_string())?;
            let close_once = self.context.append_basic_block(write, "write.close");
            self.builder
                .build_unconditional_branch(close_once)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(close_once);
            let close_status = self
                .builder
                .build_call(fclose, &[file.into()], "write.close.call")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("fclose returned void")?
                .into_int_value();
            let close_failed = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    close_status,
                    i32_type.const_zero(),
                    "write.close.failed",
                )
                .map_err(|error| error.to_string())?;
            let failed = self
                .builder
                .build_or(short, close_failed, "write.failed")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(failed, write_error, success)
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(open_error);
            self.builder
                .build_return(Some(&i64_type.const_int(1, false)))
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(write_error);
            self.builder
                .build_return(Some(&i64_type.const_int(2, false)))
                .map_err(|error| error.to_string())?;
            self.builder.position_at_end(success);
            self.builder
                .build_return(Some(&i64_type.const_zero()))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_fs_write".into(), write);
            self.signatures.insert(
                "__std_fs_write".into(),
                (vec![ValueType::Str, ValueType::Str], ValueType::I64),
            );
        }
        if name == "__std_fs_dir_next" {
            let allocate = self.byte_allocator()?;
            let dir_next_native = self.module.add_function(
                "vaca_std_fs_dir_next",
                i64_type.fn_type(&[i64_type.into(), pointer.into(), i64_type.into()], false),
                None,
            );
            let dir_next = self.module.add_function(
                "vaca_std_fs_dir_next_value",
                i64_type.fn_type(&[i64_type.into(), pointer.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(dir_next, "entry");
            let available = self
                .context
                .append_basic_block(dir_next, "dir.next.available");
            self.builder.position_at_end(entry);
            let handle = dir_next
                .get_nth_param(0)
                .ok_or("missing directory handle")?;
            let out_slot = dir_next
                .get_nth_param(1)
                .ok_or("missing directory output slot")?
                .into_pointer_value();
            let buffer = self
                .builder
                .build_array_alloca(i8_type, i64_type.const_int(4096, false), "dir.next.buffer")
                .map_err(|error| error.to_string())?;
            let status = self
                .builder
                .build_call(
                    dir_next_native,
                    &[
                        handle.into(),
                        buffer.into(),
                        i64_type.const_int(4096, false).into(),
                    ],
                    "dir.next.status",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("directory entry helper returned void")?
                .into_int_value();
            let failed = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    status,
                    i64_type.const_zero(),
                    "dir.next.failed",
                )
                .map_err(|error| error.to_string())?;
            let done = self.context.append_basic_block(dir_next, "dir.next.done");
            self.builder
                .build_conditional_branch(failed, done, available)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(available);
            let length = self
                .builder
                .build_call(strlen, &[buffer.into()], "dir.next.length")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("strlen returned void")?
                .into_int_value();
            let size = self
                .builder
                .build_int_add(length, i64_type.const_int(1, false), "dir.next.size")
                .map_err(|error| error.to_string())?;
            let value = self
                .builder
                .build_call(
                    allocate,
                    &[pointer.const_null().into(), size.into()],
                    "dir.next.value",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?
                .into_pointer_value();
            let copy = self.memcpy_function();
            self.builder
                .build_call(
                    copy,
                    &[value.into(), buffer.into(), size.into()],
                    "dir.next.copy",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(out_slot, value)
                .map_err(|error| error.to_string())?;
            let success = i64_type.const_zero();
            self.builder
                .build_unconditional_branch(done)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(done);
            let result = self
                .builder
                .build_phi(i64_type, "dir.next.result")
                .map_err(|error| error.to_string())?;
            result.add_incoming(&[(&status, entry), (&success, available)]);
            let result = result.as_basic_value();
            self.builder
                .build_return(Some(&result))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_fs_dir_next".into(), dir_next);
            let slot_type = self.raw_pointer_type(ValueType::Str, true);
            self.signatures.insert(
                "__std_fs_dir_next".into(),
                (vec![ValueType::I64, slot_type], ValueType::I64),
            );
        }
        Ok(())
    }

    pub(in crate::codegen) fn emit_std_process_builtin(
        &mut self,
        name: &str,
    ) -> Result<(), Diagnostic> {
        // `vaca_std_env_var` and `vaca_std_current_dir` in the native runtime
        // call these libc entry points.
        self.reject_runtime_libc_collisions(
            &["getcwd", "getenv", "__errno_location"],
            "the standard library",
        )?;
        let pointer = self.context.ptr_type(AddressSpace::default());
        let i32_type = self.context.i32_type();
        let i64_type = self.i64_type();
        if matches!(name, "__std_arg_count" | "__std_arg_at") {
            let argc_global = self.module.get_global("vaca_std_argc").unwrap_or_else(|| {
                let global = self.module.add_global(i64_type, None, "vaca_std_argc");
                global.set_initializer(&i64_type.const_zero());
                global.set_linkage(Linkage::Internal);
                global
            });
            let argv_global = self.module.get_global("vaca_std_argv").unwrap_or_else(|| {
                let global = self.module.add_global(pointer, None, "vaca_std_argv");
                global.set_initializer(&pointer.const_null());
                global.set_linkage(Linkage::Internal);
                global
            });
            if name == "__std_arg_count" {
                let arg_count = self.module.add_function(
                    "vaca_std_arg_count",
                    i64_type.fn_type(&[], false),
                    None,
                );
                let entry = self.context.append_basic_block(arg_count, "entry");
                self.builder.position_at_end(entry);
                let count = self
                    .builder
                    .build_load(i64_type, argc_global.as_pointer_value(), "argc")
                    .map_err(|error| error.to_string())?
                    .into_int_value();
                self.builder
                    .build_return(Some(&count))
                    .map_err(|error| error.to_string())?;
                self.functions.insert("__std_arg_count".into(), arg_count);
                self.signatures
                    .insert("__std_arg_count".into(), (vec![], ValueType::I64));
                return Ok(());
            }
            let arg_at = self.module.add_function(
                "vaca_std_arg_at",
                pointer.fn_type(&[i64_type.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(arg_at, "entry");
            self.builder.position_at_end(entry);
            let index = arg_at
                .get_nth_param(0)
                .ok_or("missing argument index")?
                .into_int_value();
            let argv = self
                .builder
                .build_load(pointer, argv_global.as_pointer_value(), "argv")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let slot = unsafe { self.builder.build_gep(pointer, argv, &[index], "argv.slot") }
                .map_err(|error| error.to_string())?;
            let value = self
                .builder
                .build_load(pointer, slot, "argv.value")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&value))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_arg_at".into(), arg_at);
            self.signatures.insert(
                "__std_arg_at".into(),
                (vec![ValueType::I64], ValueType::Str),
            );
            return Ok(());
        }
        if name == "__std_exit" {
            let exit = self.runtime_exit_function();
            let process_exit = self.module.add_function(
                "vaca_std_exit",
                self.context.void_type().fn_type(&[i64_type.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(process_exit, "entry");
            self.builder.position_at_end(entry);
            let code = process_exit
                .get_nth_param(0)
                .ok_or("missing exit code")?
                .into_int_value();
            let status = self
                .builder
                .build_int_truncate(code, i32_type, "exit.status")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_call(exit, &[status.into()], "exit.call")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unreachable()
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_exit".into(), process_exit);
            self.signatures
                .insert("__std_exit".into(), (vec![ValueType::I64], ValueType::Unit));
            return Ok(());
        }

        if name == "__std_env_var" {
            let env_var_native = self.module.add_function(
                "vaca_std_env_var",
                i64_type.fn_type(&[pointer.into(), pointer.into()], false),
                None,
            );
            let env_var = self.module.add_function(
                "vaca_std_env_var_value",
                i64_type.fn_type(&[pointer.into(), pointer.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(env_var, "entry");
            let available = self
                .context
                .append_basic_block(env_var, "env.var.available");
            let done = self.context.append_basic_block(env_var, "env.var.done");
            self.builder.position_at_end(entry);
            let name = env_var
                .get_nth_param(0)
                .ok_or("missing environment variable name")?;
            let out_slot = env_var
                .get_nth_param(1)
                .ok_or("missing environment variable output slot")?
                .into_pointer_value();
            let native_value_slot = self
                .builder
                .build_alloca(pointer, "env.var.native.value")
                .map_err(|error| error.to_string())?;
            let status = self
                .builder
                .build_call(
                    env_var_native,
                    &[name.into(), native_value_slot.into()],
                    "env.var.status",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("environment variable helper returned void")?
                .into_int_value();
            let missing = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    status,
                    i64_type.const_zero(),
                    "env.var.missing",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(missing, done, available)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(available);
            let source = self
                .builder
                .build_load(pointer, native_value_slot, "env.var.source")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let strlen = self.strlen_function();
            let length = self
                .builder
                .build_call(strlen, &[source.into()], "env.var.length")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("strlen returned void")?
                .into_int_value();
            let size = self
                .builder
                .build_int_add(length, i64_type.const_int(1, false), "env.var.size")
                .map_err(|error| error.to_string())?;
            let allocate = self.byte_allocator()?;
            let value = self
                .builder
                .build_call(
                    allocate,
                    &[pointer.const_null().into(), size.into()],
                    "env.var.value",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?
                .into_pointer_value();
            let copy = self.memcpy_function();
            self.builder
                .build_call(
                    copy,
                    &[value.into(), source.into(), size.into()],
                    "env.var.copy",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(out_slot, value)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(done)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(done);
            let result = self
                .builder
                .build_phi(i64_type, "env.var.result")
                .map_err(|error| error.to_string())?;
            result.add_incoming(&[(&status, entry), (&status, available)]);
            let result = result.as_basic_value();
            self.builder
                .build_return(Some(&result))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_env_var".into(), env_var);
            let slot_type = self.raw_pointer_type(ValueType::Str, true);
            self.signatures.insert(
                "__std_env_var".into(),
                (vec![ValueType::Str, slot_type], ValueType::I64),
            );
        }
        if name == "__std_current_dir" {
            let current_dir_native = self.module.add_function(
                "vaca_std_current_dir",
                i64_type.fn_type(&[pointer.into(), i64_type.into()], false),
                None,
            );
            let current_dir = self.module.add_function(
                "vaca_std_env_current_dir_value",
                i64_type.fn_type(&[pointer.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(current_dir, "entry");
            let try_block = self
                .context
                .append_basic_block(current_dir, "current.dir.try");
            let grow = self
                .context
                .append_basic_block(current_dir, "current.dir.grow");
            let check = self
                .context
                .append_basic_block(current_dir, "current.dir.check");
            let available = self
                .context
                .append_basic_block(current_dir, "current.dir.available");
            let done = self
                .context
                .append_basic_block(current_dir, "current.dir.done");
            self.builder.position_at_end(entry);
            let out_slot = current_dir
                .get_nth_param(0)
                .ok_or("missing current directory output slot")?
                .into_pointer_value();
            let i8_type = self.context.i8_type();
            let capacity_slot = self
                .builder
                .build_alloca(i64_type, "current.dir.capacity")
                .map_err(|error| error.to_string())?;
            let buffer_slot = self
                .builder
                .build_alloca(pointer, "current.dir.buffer")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, i64_type.const_int(4096, false))
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(try_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(try_block);
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "current.dir.try.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let buffer = self
                .builder
                .build_array_alloca(i8_type, capacity, "current.dir.buffer.value")
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(buffer_slot, buffer)
                .map_err(|error| error.to_string())?;
            let status = self
                .builder
                .build_call(
                    current_dir_native,
                    &[buffer.into(), capacity.into()],
                    "current.dir.status",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("current directory helper returned void")?
                .into_int_value();
            let range_error = self
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    status,
                    i64_type.const_int(2, false),
                    "current.dir.range.error",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(range_error, grow, check)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(grow);
            let capacity = self
                .builder
                .build_load(i64_type, capacity_slot, "current.dir.grow.capacity")
                .map_err(|error| error.to_string())?
                .into_int_value();
            let new_capacity = self
                .builder
                .build_int_mul(
                    capacity,
                    i64_type.const_int(2, false),
                    "current.dir.new.capacity",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(capacity_slot, new_capacity)
                .map_err(|error| error.to_string())?;
            self.builder
                .build_unconditional_branch(try_block)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(check);
            let failed = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    status,
                    i64_type.const_zero(),
                    "current.dir.failed",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_conditional_branch(failed, done, available)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(available);
            let buffer = self
                .builder
                .build_load(pointer, buffer_slot, "current.dir.available.buffer")
                .map_err(|error| error.to_string())?
                .into_pointer_value();
            let strlen = self.strlen_function();
            let length = self
                .builder
                .build_call(strlen, &[buffer.into()], "current.dir.length")
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("strlen returned void")?
                .into_int_value();
            let size = self
                .builder
                .build_int_add(length, i64_type.const_int(1, false), "current.dir.size")
                .map_err(|error| error.to_string())?;
            let allocate = self.byte_allocator()?;
            let value = self
                .builder
                .build_call(
                    allocate,
                    &[pointer.const_null().into(), size.into()],
                    "current.dir.value",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?
                .into_pointer_value();
            let copy = self.memcpy_function();
            self.builder
                .build_call(
                    copy,
                    &[value.into(), buffer.into(), size.into()],
                    "current.dir.copy",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_store(out_slot, value)
                .map_err(|error| error.to_string())?;
            let success = i64_type.const_zero();
            self.builder
                .build_unconditional_branch(done)
                .map_err(|error| error.to_string())?;

            self.builder.position_at_end(done);
            let result = self
                .builder
                .build_phi(i64_type, "current.dir.result")
                .map_err(|error| error.to_string())?;
            result.add_incoming(&[(&status, check), (&success, available)]);
            let result = result.as_basic_value();
            self.builder
                .build_return(Some(&result))
                .map_err(|error| error.to_string())?;
            self.functions
                .insert("__std_current_dir".into(), current_dir);
            let slot_type = self.raw_pointer_type(ValueType::Str, true);
            self.signatures.insert(
                "__std_current_dir".into(),
                (vec![slot_type], ValueType::I64),
            );
        }
        Ok(())
    }

    pub(in crate::codegen) fn emit_std_gc_builtin(&mut self, name: &str) -> Result<(), Diagnostic> {
        let void_type = self.context.void_type();
        let i64_type = self.i64_type();

        if name == "__std_gc_collect" {
            let collect = self.module.add_function(
                "vaca_std_gc_collect",
                void_type.fn_type(&[], false),
                None,
            );
            let entry = self.context.append_basic_block(collect, "entry");
            self.builder.position_at_end(entry);
            if self.precise_gc {
                self.builder
                    .build_call(self.gc_runtime("vaca_gc_collect"), &[], "gc.collect")
                    .map_err(|error| error.to_string())?;
            }
            self.builder
                .build_return(None)
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_gc_collect".into(), collect);
            self.signatures
                .insert("__std_gc_collect".into(), (vec![], ValueType::Unit));
            return Ok(());
        }
        if name == "__std_gc_is_precise" {
            let is_precise = self.module.add_function(
                "vaca_std_gc_is_precise",
                i64_type.fn_type(&[], false),
                None,
            );
            let entry = self.context.append_basic_block(is_precise, "entry");
            self.builder.position_at_end(entry);
            let precise = i64_type.const_int(u64::from(self.precise_gc), false);
            self.builder
                .build_return(Some(&precise))
                .map_err(|error| error.to_string())?;
            self.functions
                .insert("__std_gc_is_precise".into(), is_precise);
            self.signatures
                .insert("__std_gc_is_precise".into(), (vec![], ValueType::I64));
            return Ok(());
        }
        if name == "__std_gc_stat" {
            let stat = self.module.add_function(
                "vaca_std_gc_stat",
                i64_type.fn_type(&[i64_type.into()], false),
                None,
            );
            let entry = self.context.append_basic_block(stat, "entry");
            self.builder.position_at_end(entry);
            let field = stat.get_nth_param(0).ok_or("missing GC statistic field")?;
            let value = if self.precise_gc {
                self.builder
                    .build_call(self.gc_runtime("vaca_gc_stat"), &[field.into()], "gc.stat")
                    .map_err(|error| error.to_string())?
                    .try_as_basic_value()
                    .basic()
                    .ok_or("vaca_gc_stat returned void")?
            } else {
                i64_type.const_zero().into()
            };
            self.builder
                .build_return(Some(&value))
                .map_err(|error| error.to_string())?;
            self.functions.insert("__std_gc_stat".into(), stat);
            self.signatures.insert(
                "__std_gc_stat".into(),
                (vec![ValueType::I64], ValueType::I64),
            );
        }
        Ok(())
    }

    pub(in crate::codegen) fn emit_std_time_builtin(
        &mut self,
        name: &str,
    ) -> Result<(), Diagnostic> {
        // The native clock and sleep helpers call these libc functions.
        self.reject_runtime_libc_collisions(
            &["clock_gettime", "nanosleep", "__errno_location"],
            "the standard library",
        )?;
        let i64_type = self.i64_type();
        if name == "__std_monotonic_millis" {
            let monotonic = self.module.add_function(
                "vaca_std_monotonic_millis",
                i64_type.fn_type(&[], false),
                None,
            );
            self.functions
                .insert("__std_monotonic_millis".into(), monotonic);
            self.signatures
                .insert("__std_monotonic_millis".into(), (vec![], ValueType::I64));
        }
        if name == "__std_sleep_millis" {
            let sleep = self.module.add_function(
                "vaca_std_sleep_millis",
                self.context.void_type().fn_type(&[i64_type.into()], false),
                None,
            );
            self.functions.insert("__std_sleep_millis".into(), sleep);
            self.signatures.insert(
                "__std_sleep_millis".into(),
                (vec![ValueType::I64], ValueType::Unit),
            );
        }
        Ok(())
    }

    pub(in crate::codegen) fn emit_std_random_builtin(&mut self) -> Result<(), Diagnostic> {
        // Seeding the native generator calls these libc functions.
        self.reject_runtime_libc_collisions(&["clock_gettime", "getpid"], "the standard library")?;
        let i64_type = self.i64_type();
        let random =
            self.module
                .add_function("vaca_std_random_i64", i64_type.fn_type(&[], false), None);
        self.functions.insert("__std_random_i64".into(), random);
        self.signatures
            .insert("__std_random_i64".into(), (vec![], ValueType::I64));
        Ok(())
    }
}
