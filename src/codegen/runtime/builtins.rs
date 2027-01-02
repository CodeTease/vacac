use super::super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LazyBuiltin {
    Print,
    ReadI64,
    StringConcat,
    StdString,
    StdMath,
    StdIo,
    StdFs,
    StdProcess,
    StdGc,
    StdTime,
    StdRandom,
    Inline,
}

/// Classify every compiler-provided call target that can be lowered through
/// `emit_call`. Names handled inline in call lowering are `Inline`; every other
/// kind maps to a lazy emitter body.
fn builtin_kind(name: &str) -> Option<LazyBuiltin> {
    Some(match name {
        "print_i64" | "print_f32" | "print_f64" | "print" | "println" => LazyBuiltin::Print,
        "read_i64" => LazyBuiltin::ReadI64,
        "vaca_str_concat" => LazyBuiltin::StringConcat,
        "len"
        | "vec_new"
        | "vec_push"
        | "weak_new"
        | "weak_get"
        | "weak_is_alive"
        | "__std_vec_truncate"
        | "__std_vec_reserve"
        | "__std_task_spawn"
        | "__std_task_block_on"
        | "__std_task_yield"
        | "__std_task_sleep"
        | "__std_thread_spawn"
        | "__std_thread_join"
        | "__std_thread_yield"
        | "__std_mutex_new"
        | "__std_mutex_lock"
        | "__std_mutex_unlock" => LazyBuiltin::Inline,
        "__std_str_len"
        | "__std_str_cmp"
        | "__std_str_byte"
        | "__std_str_slice"
        | "__std_str_find"
        | "__std_str_alloc"
        | "__std_str_copy"
        | "__std_i64_to_str"
        | "__std_f64_to_str"
        | "__std_f32_to_str"
        | "__std_str_ascii_upper"
        | "__std_str_ascii_lower"
        | "__std_str_reverse" => LazyBuiltin::StdString,
        "__std_sqrt_f64"
        | "__std_sqrt_f32"
        | "__std_pow_f64"
        | "__std_pow_f32"
        | "__std_floor_f64"
        | "__std_floor_f32"
        | "__std_ceil_f64"
        | "__std_ceil_f32"
        | "__std_round_f64"
        | "__std_round_f32"
        | "__std_trunc_f64"
        | "__std_trunc_f32"
        | "__std_abs_f64"
        | "__std_abs_f32"
        | "__std_exp_f64"
        | "__std_exp_f32"
        | "__std_ln_f64"
        | "__std_ln_f32"
        | "__std_log2_f64"
        | "__std_log2_f32"
        | "__std_log10_f64"
        | "__std_log10_f32"
        | "__std_sin_f64"
        | "__std_sin_f32"
        | "__std_cos_f64"
        | "__std_cos_f32"
        | "__std_tan_f64"
        | "__std_tan_f32"
        | "__std_atan2_f64"
        | "__std_atan2_f32"
        | "__std_copysign_f64"
        | "__std_copysign_f32"
        | "__std_i64_to_f64"
        | "__std_i64_to_f32"
        | "__std_f64_to_i64"
        | "__std_f64_to_i64_lossy" => LazyBuiltin::StdMath,
        "__std_write_err" | "__std_flush" | "__std_read_to_string" | "__std_read_line" => {
            LazyBuiltin::StdIo
        }
        "__std_fs_read" | "__std_fs_write" | "__std_fs_exists" | "__std_fs_remove"
        | "__std_fs_rename" | "__std_fs_append" | "__std_fs_mkdir" | "__std_fs_rmdir"
        | "__std_fs_dir_open" | "__std_fs_dir_next" | "__std_fs_dir_close" => LazyBuiltin::StdFs,
        "__std_exit" | "__std_arg_count" | "__std_arg_at" | "__std_env_var"
        | "__std_current_dir" => LazyBuiltin::StdProcess,
        "__std_monotonic_millis" | "__std_sleep_millis" => LazyBuiltin::StdTime,
        "__std_random_i64" => LazyBuiltin::StdRandom,
        "__std_gc_collect" | "__std_gc_is_precise" | "__std_gc_stat" => LazyBuiltin::StdGc,
        _ => return None,
    })
}

impl<'ctx> Codegen<'ctx> {
    /// Emit a builtin or standard-library intrinsic body the first time its
    /// symbol is referenced. Generated helpers are only known to the module
    /// through `self.functions`, so callers dispatch here before lookup.
    pub(in crate::codegen) fn ensure_builtin(&mut self, raw_name: &str) -> Result<(), Diagnostic> {
        let name = raw_name.strip_prefix("::").unwrap_or(raw_name);
        let Some(kind) = builtin_kind(name) else {
            return Ok(());
        };
        if kind == LazyBuiltin::Inline {
            return Ok(());
        }
        if self.functions.contains_key(name)
            || (kind == LazyBuiltin::StringConcat
                && self.module.get_function("vaca_str_concat").is_some())
        {
            return Ok(());
        }
        let saved_block = self.builder.get_insert_block();
        let saved_function = self.current_function;
        let result = match kind {
            LazyBuiltin::Print => self.emit_print_builtin(name),
            LazyBuiltin::ReadI64 => self.emit_read_i64_builtin(),
            LazyBuiltin::StringConcat => self.ensure_string_concat_builtin(),
            LazyBuiltin::StdString => self.emit_std_string_builtin(name),
            LazyBuiltin::StdMath => self.emit_std_math_builtin(name),
            LazyBuiltin::StdIo => self.emit_std_io_builtin(name),
            LazyBuiltin::StdFs => self.emit_std_fs_builtin(name),
            LazyBuiltin::StdProcess => self.emit_std_process_builtin(name),
            LazyBuiltin::StdGc => self.emit_std_gc_builtin(name),
            LazyBuiltin::StdTime => self.emit_std_time_builtin(name),
            LazyBuiltin::StdRandom => self.emit_std_random_builtin(),
            LazyBuiltin::Inline => unreachable!(),
        };
        self.current_function = saved_function;
        if let Some(block) = saved_block {
            self.builder.position_at_end(block);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::HashSet;

    #[test]
    fn lazy_builtin_dispatcher_covers_every_intrinsic_and_reserved_builtin() {
        let mut reserved = HashSet::default();
        for spec in crate::intrinsics::INTRINSICS {
            assert!(
                builtin_kind(spec.name).is_some(),
                "intrinsic {} has no lazy builtin handler",
                spec.name
            );
            assert!(
                reserved.insert(spec.name),
                "duplicate intrinsic {}",
                spec.name
            );
        }
        for name in [
            "print_i64",
            "print_f32",
            "print_f64",
            "print",
            "println",
            "read_i64",
            "len",
            "vec_new",
            "vec_push",
            "weak_new",
            "weak_get",
            "weak_is_alive",
            "vaca_str_concat",
        ] {
            assert!(
                builtin_kind(name).is_some(),
                "reserved builtin {name} has no lazy builtin handler"
            );
        }
    }
}
