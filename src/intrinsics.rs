//! Compiler-provided primitives behind the Vaca-written standard library.
//!
//! Keeping the names, owning modules, and signatures in one table means a new
//! intrinsic cannot be visible in one compiler layer and missing in another.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntrinsicType {
    I64,
    F32,
    F64,
    Str,
    Unit,
    /// `*mut str`, used by helpers that return a managed string through an out
    /// slot so the caller can distinguish a missing value from the empty string.
    StrSlot,
}

pub struct IntrinsicSpec {
    pub name: &'static str,
    pub module: &'static str,
    /// `None` marks an intrinsic whose argument types are checked by its own
    /// special case rather than a fixed signature.
    pub signature: Option<(&'static [IntrinsicType], IntrinsicType)>,
}

const fn fixed(
    name: &'static str,
    module: &'static str,
    params: &'static [IntrinsicType],
    result: IntrinsicType,
) -> IntrinsicSpec {
    IntrinsicSpec {
        name,
        module,
        signature: Some((params, result)),
    }
}

pub const INTRINSICS: &[IntrinsicSpec] = &[
    fixed(
        "__std_str_len",
        "std::str",
        &[IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_str_cmp",
        "std::str",
        &[IntrinsicType::Str, IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_str_byte",
        "std::str",
        &[IntrinsicType::Str, IntrinsicType::I64, IntrinsicType::I64],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_str_slice",
        "std::str",
        &[IntrinsicType::Str, IntrinsicType::I64, IntrinsicType::I64],
        IntrinsicType::Str,
    ),
    fixed(
        "__std_str_find",
        "std::str",
        &[IntrinsicType::Str, IntrinsicType::Str, IntrinsicType::I64],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_str_alloc",
        "std::str",
        &[IntrinsicType::I64],
        IntrinsicType::Str,
    ),
    fixed(
        "__std_str_copy",
        "std::str",
        &[
            IntrinsicType::Str,
            IntrinsicType::I64,
            IntrinsicType::I64,
            IntrinsicType::Str,
            IntrinsicType::I64,
            IntrinsicType::I64,
            IntrinsicType::I64,
        ],
        IntrinsicType::Unit,
    ),
    fixed(
        "__std_i64_to_str",
        "std::str",
        &[IntrinsicType::I64],
        IntrinsicType::Str,
    ),
    IntrinsicSpec {
        name: "__std_vec_truncate",
        module: "std::vec",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_task_spawn",
        module: "std::task",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_task_block_on",
        module: "std::task",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_task_yield",
        module: "std::task",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_task_sleep",
        module: "std::task",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_thread_spawn",
        module: "std::thread",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_thread_join",
        module: "std::thread",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_thread_yield",
        module: "std::thread",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_mutex_new",
        module: "std::sync",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_mutex_lock",
        module: "std::sync",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_mutex_unlock",
        module: "std::sync",
        signature: None,
    },
    IntrinsicSpec {
        name: "__std_vec_reserve",
        module: "std::vec",
        signature: None,
    },
    fixed(
        "__std_sqrt_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_sqrt_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_pow_f64",
        "std::math",
        &[IntrinsicType::F64, IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_pow_f32",
        "std::math",
        &[IntrinsicType::F32, IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_floor_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_floor_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_ceil_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_ceil_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_round_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_round_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_trunc_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_trunc_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_abs_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_abs_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_exp_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_exp_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_ln_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_ln_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_log2_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_log2_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_log10_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_log10_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_sin_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_sin_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_cos_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_cos_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_tan_f64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_tan_f32",
        "std::math",
        &[IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_atan2_f64",
        "std::math",
        &[IntrinsicType::F64, IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_atan2_f32",
        "std::math",
        &[IntrinsicType::F32, IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_copysign_f64",
        "std::math",
        &[IntrinsicType::F64, IntrinsicType::F64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_copysign_f32",
        "std::math",
        &[IntrinsicType::F32, IntrinsicType::F32],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_i64_to_f64",
        "std::math",
        &[IntrinsicType::I64],
        IntrinsicType::F64,
    ),
    fixed(
        "__std_i64_to_f32",
        "std::math",
        &[IntrinsicType::I64],
        IntrinsicType::F32,
    ),
    fixed(
        "__std_f64_to_i64",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_f64_to_i64_lossy",
        "std::math",
        &[IntrinsicType::F64],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_f64_to_str",
        "std::str",
        &[IntrinsicType::F64],
        IntrinsicType::Str,
    ),
    fixed(
        "__std_f32_to_str",
        "std::str",
        &[IntrinsicType::F32],
        IntrinsicType::Str,
    ),
    fixed(
        "__std_str_ascii_upper",
        "std::str",
        &[IntrinsicType::Str],
        IntrinsicType::Str,
    ),
    fixed(
        "__std_str_ascii_lower",
        "std::str",
        &[IntrinsicType::Str],
        IntrinsicType::Str,
    ),
    fixed(
        "__std_str_reverse",
        "std::str",
        &[IntrinsicType::Str],
        IntrinsicType::Str,
    ),
    fixed(
        "__std_exit",
        "std::process",
        &[IntrinsicType::I64],
        IntrinsicType::Unit,
    ),
    fixed("__std_arg_count", "std::env", &[], IntrinsicType::I64),
    fixed(
        "__std_arg_at",
        "std::env",
        &[IntrinsicType::I64],
        IntrinsicType::Str,
    ),
    fixed(
        "__std_env_var",
        "std::env",
        &[IntrinsicType::Str, IntrinsicType::StrSlot],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_current_dir",
        "std::env",
        &[IntrinsicType::StrSlot],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_write_err",
        "std::io",
        &[IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed("__std_flush", "std::io", &[], IntrinsicType::I64),
    fixed(
        "__std_read_to_string",
        "std::io",
        &[IntrinsicType::StrSlot],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_read_line",
        "std::io",
        &[IntrinsicType::StrSlot],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_read",
        "std::fs",
        &[IntrinsicType::Str, IntrinsicType::StrSlot],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_write",
        "std::fs",
        &[IntrinsicType::Str, IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_exists",
        "std::fs",
        &[IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_remove",
        "std::fs",
        &[IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_rename",
        "std::fs",
        &[IntrinsicType::Str, IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_append",
        "std::fs",
        &[IntrinsicType::Str, IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_mkdir",
        "std::fs",
        &[IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_rmdir",
        "std::fs",
        &[IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_dir_open",
        "std::fs",
        &[IntrinsicType::Str],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_dir_next",
        "std::fs",
        &[IntrinsicType::I64, IntrinsicType::StrSlot],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_fs_dir_close",
        "std::fs",
        &[IntrinsicType::I64],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_monotonic_millis",
        "std::time",
        &[],
        IntrinsicType::I64,
    ),
    fixed(
        "__std_sleep_millis",
        "std::time",
        &[IntrinsicType::I64],
        IntrinsicType::Unit,
    ),
    fixed("__std_random_i64", "std::random", &[], IntrinsicType::I64),
    fixed("__std_gc_collect", "std::gc", &[], IntrinsicType::Unit),
    fixed("__std_gc_is_precise", "std::gc", &[], IntrinsicType::I64),
    fixed(
        "__std_gc_stat",
        "std::gc",
        &[IntrinsicType::I64],
        IntrinsicType::I64,
    ),
];

pub fn is_intrinsic(name: &str) -> bool {
    INTRINSICS.iter().any(|spec| spec.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::HashSet;

    #[test]
    fn intrinsic_names_are_unique_and_live_in_std_modules() {
        let mut names = HashSet::default();
        for spec in INTRINSICS {
            assert!(names.insert(spec.name), "duplicate intrinsic {}", spec.name);
            assert!(
                spec.module == "std" || spec.module.starts_with("std::"),
                "intrinsic {} has non-std module {}",
                spec.name,
                spec.module
            );
        }
    }
}
