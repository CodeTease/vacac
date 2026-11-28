use super::super::*;

impl<'ctx> Codegen<'ctx> {
    /// Emit native primitives used by the Vaca-written standard library. They
    /// use names beginning with `__std_` and are resolved like ordinary
    /// functions by sema, but their bodies are supplied by the compiler.
    pub(in crate::codegen) fn emit_std_string_builtins(&mut self) -> Result<(), Diagnostic> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let i8_type = self.context.i8_type();
        let i64_type = self.i64_type();
        let str_type = pointer.fn_type(&[pointer.into()], false);
        let strlen = self
            .module
            .get_function("strlen")
            .unwrap_or_else(|| self.module.add_function("strlen", str_type, None));
        self.functions.insert("__std_str_len".into(), strlen);
        self.signatures.insert(
            "__std_str_len".into(),
            (vec![ValueType::Str], ValueType::I64),
        );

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

        let byte = self.module.add_function(
            "vaca_std_str_byte",
            i64_type.fn_type(&[pointer.into(), i64_type.into()], false),
            None,
        );
        {
            let entry = self.context.append_basic_block(byte, "entry");
            self.builder.position_at_end(entry);
            let value = byte.get_nth_param(0).ok_or("missing string")?;
            let index = byte
                .get_nth_param(1)
                .ok_or("missing string index")?
                .into_int_value();
            let address = unsafe {
                self.builder.build_gep(
                    i8_type,
                    value.into_pointer_value(),
                    &[index],
                    "str.byte.ptr",
                )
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
            (vec![ValueType::Str, ValueType::I64], ValueType::I64),
        );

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
            let allocate = self
                .module
                .get_function("vaca_alloc")
                .ok_or("missing allocator runtime function")?;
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
            let copy = self
                .module
                .get_function("memcpy")
                .ok_or("missing memcpy runtime function")?;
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

        let to_string = self.module.add_function(
            "vaca_std_i64_to_str",
            pointer.fn_type(&[i64_type.into()], false),
            None,
        );
        {
            let entry = self.context.append_basic_block(to_string, "entry");
            self.builder.position_at_end(entry);
            let allocate = self
                .module
                .get_function("vaca_alloc")
                .ok_or("missing allocator runtime function")?;
            let buffer = self
                .builder
                .build_call(
                    allocate,
                    &[
                        pointer.const_null().into(),
                        i64_type.const_int(32, false).into(),
                    ],
                    "i64.string.buffer",
                )
                .map_err(|error| error.to_string())?
                .try_as_basic_value()
                .basic()
                .ok_or("allocator returned void")?
                .into_pointer_value();
            let format = self
                .builder
                .build_global_string_ptr("%lld", "vaca_std_i64_format")
                .map_err(|error| error.to_string())?
                .as_pointer_value();
            let snprintf = self.module.get_function("snprintf").unwrap_or_else(|| {
                self.module.add_function(
                    "snprintf",
                    self.context
                        .i32_type()
                        .fn_type(&[pointer.into(), i64_type.into(), pointer.into()], true),
                    None,
                )
            });
            let value = to_string.get_nth_param(0).ok_or("missing integer")?;
            self.builder
                .build_call(
                    snprintf,
                    &[
                        buffer.into(),
                        i64_type.const_int(32, false).into(),
                        format.into(),
                        value.into(),
                    ],
                    "i64.string.format",
                )
                .map_err(|error| error.to_string())?;
            self.builder
                .build_return(Some(&buffer))
                .map_err(|error| error.to_string())?;
        }
        self.functions.insert("__std_i64_to_str".into(), to_string);
        self.signatures.insert(
            "__std_i64_to_str".into(),
            (vec![ValueType::I64], ValueType::Str),
        );
        Ok(())
    }

    /// Map the floating-point math surface onto LLVM intrinsics. Using
    /// intrinsics rather than `extern "C"` declarations keeps user externs with
    /// the same C symbol independent and avoids depending on libm symbols.
    pub(in crate::codegen) fn emit_std_math_builtins(&mut self) -> Result<(), Diagnostic> {
        let f64_type = self.context.f64_type();
        let f32_type = self.context.f32_type();
        for (name, intrinsic, result, arguments) in [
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
        ] {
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
            self.functions.insert(name.into(), function);
            self.signatures
                .insert(name.into(), (vec![result; arguments], result));
        }
        Ok(())
    }
}
