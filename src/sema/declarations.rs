use super::*;

impl Checker {
    pub(super) fn collect_signatures(&mut self, program: &Program) -> Result<(), Diagnostic> {
        for global in &program.globals {
            if matches!(
                global.name.as_str(),
                "print_i64"
                    | "print_f32"
                    | "print_f64"
                    | "print"
                    | "println"
                    | "read_i64"
                    | "printf"
                    | "strcmp"
                    | "vaca_main"
                    | "getchar"
                    | "exit"
                    | "strlen"
                    | "malloc"
                    | "vaca_alloc"
                    | "memcpy"
                    | "vaca_str_concat"
                    | "len"
                    | "vec_new"
                    | "vec_push"
                    | "weak_new"
                    | "weak_get"
                    | "weak_is_alive"
                    | "realloc"
                    | "vaca_vec_new"
                    | "vaca_vec_push"
                    | "vaca_vec_reserve"
                    | "vaca_vec_truncate"
            ) || crate::ast::is_std_intrinsic(&global.name)
                || global.name.starts_with("vaca_gc_")
                || global.name.starts_with("vaca_thread_")
                || global.name.starts_with("vaca_std_")
                || global.name.starts_with("vaca_task_")
                || global.name.starts_with("vaca_native_job_")
            {
                return Err(at(
                    global.span,
                    format!("`{}` is a reserved compiler/runtime name", global.name),
                ));
            }
            self.global_declarations
                .insert(global.name.clone(), global.clone());
            self.global_states.insert(global.name.clone(), 0);
        }
        for (enum_id, declaration) in program.enums.iter().enumerate() {
            self.module_context = declaration.module.clone();
            if enum_id > u32::MAX as usize {
                return Err(at(
                    declaration.span,
                    "program contains too many enum declarations",
                ));
            }
            if self
                .enum_ids
                .insert(declaration.name.clone(), enum_id)
                .is_some()
            {
                return Err(at(
                    declaration.span,
                    format!("enum `{}` is defined more than once", declaration.name),
                ));
            }
            let mut seen = crate::collections::HashSet::default();
            for variant in &declaration.variants {
                if !seen.insert(variant.name.as_str()) {
                    return Err(at(
                        variant.span,
                        format!("enum variant `{}` is defined more than once", variant.name),
                    ));
                }
            }
        }
        self.enums = program.enums.clone();
        for (struct_id, declaration) in program.structs.iter().enumerate() {
            self.module_context = declaration.module.clone();
            if self.enum_ids.contains_key(&declaration.name)
                || self
                    .struct_ids
                    .insert(declaration.name.clone(), struct_id)
                    .is_some()
            {
                return Err(at(
                    declaration.span,
                    format!("type `{}` is defined more than once", declaration.name),
                ));
            }
            let mut seen = crate::collections::HashSet::default();
            for field in &declaration.fields {
                if !seen.insert(field.name.as_str()) {
                    return Err(at(
                        field.span,
                        format!("struct field `{}` is defined more than once", field.name),
                    ));
                }
            }
        }
        for declaration in &program.enums {
            if self.struct_ids.contains_key(&declaration.name) {
                return Err(at(
                    declaration.span,
                    format!("type `{}` is defined more than once", declaration.name),
                ));
            }
        }
        self.structs = program.structs.clone();
        let enum_declarations = self.enums.clone();
        for declaration in &enum_declarations {
            // Lifetime parameters are validated by the parser and retained on
            // the declaration for diagnostics and future aggregate layouts.
            let _declared_lifetimes = &declaration.lifetime_params;
            for variant in &declaration.variants {
                for payload_type in &variant.payload {
                    let _ = self.resolve_type(payload_type, variant.span)?;
                }
            }
        }
        let struct_fields = self.structs.clone();
        for declaration in &struct_fields {
            let _declared_lifetimes = &declaration.lifetime_params;
            for field in &declaration.fields {
                let field_type = self.resolve_type(&field.ty, field.span)?;
                if field_type == ValueType::Unit {
                    return Err(at(field.span, "struct fields cannot have type `unit`"));
                }
            }
        }
        crate::aggregate_validation::validate_aggregate_cycles(&self.enums, &self.structs)?;
        let mut saw_main = false;
        let mut visibility = HashMap::<String, (String, bool)>::default();
        for function in &program.functions {
            self.module_context = function.module.clone();
            if program.functions_are_qualified
                && function.name == "main"
                && !function.module.is_empty()
            {
                return Err(at(
                    function.span,
                    "`main` may only be defined in the root source file",
                ));
            }
            if matches!(
                function.name.as_str(),
                "print_i64"
                    | "print_f32"
                    | "print_f64"
                    | "print"
                    | "println"
                    | "read_i64"
                    | "printf"
                    | "strcmp"
                    | "vaca_main"
                    | "getchar"
                    | "exit"
                    | "strlen"
                    | "malloc"
                    | "vaca_alloc"
                    | "memcpy"
                    | "vaca_str_concat"
                    | "len"
                    | "vec_new"
                    | "vec_push"
                    | "weak_new"
                    | "weak_get"
                    | "weak_is_alive"
                    | "realloc"
                    | "vaca_vec_new"
                    | "vaca_vec_push"
                    | "vaca_vec_reserve"
                    | "vaca_vec_truncate"
            ) || crate::ast::is_std_intrinsic(&function.name)
                || function.name.starts_with("vaca_gc_")
                || function.name.starts_with("vaca_thread_")
                || function.name.starts_with("vaca_std_")
                || function.name.starts_with("vaca_task_")
                || function.name.starts_with("vaca_native_job_")
            {
                return Err(at(
                    function.span,
                    format!("`{}` is a reserved compiler/runtime name", function.name),
                ));
            }
            if self.signatures.contains_key(&function.name) {
                return Err(at(
                    function.span,
                    format!("function `{}` is defined more than once", function.name),
                ));
            }

            let mut params_seen = crate::collections::HashSet::default();
            for param in &function.params {
                if param.ty == Type::Unit {
                    return Err(at(param.span, "parameters cannot have type `unit`"));
                }
                if !params_seen.insert(param.name.as_str()) {
                    return Err(at(
                        param.span,
                        format!("duplicate parameter `{}`", param.name),
                    ));
                }
            }

            let params: Vec<ValueType> = function
                .params
                .iter()
                .map(|param| self.resolve_type(&param.ty, param.span))
                .collect::<Result<_, _>>()?;
            let body_return_type = self.resolve_type(&function.return_type, function.span)?;
            if function.is_async {
                for (param, ty) in function.params.iter().zip(&params) {
                    if self.type_has_references(*ty)? {
                        return Err(at(
                            param.span,
                            "async function parameters cannot contain safe references yet",
                        ));
                    }
                }
                if self.type_has_references(body_return_type)? {
                    return Err(at(
                        function.span,
                        "async function results cannot contain safe references yet",
                    ));
                }
            }
            let return_type = if function.is_async {
                self.future_type(body_return_type)
            } else {
                body_return_type
            };
            let return_lifetime = declared_reference_lifetime(&function.return_type);
            let return_kind = reference_kind(body_return_type);
            let mut param_lifetimes = Vec::with_capacity(function.params.len());
            for (param, resolved) in function.params.iter().zip(&params) {
                param_lifetimes.push(self.parameter_return_lifetimes(&param.ty, *resolved)?);
            }
            let mut return_parameter_indices = Vec::new();
            if let Some(return_kind) = return_kind {
                let Some(lifetime) = return_lifetime.as_ref() else {
                    return Err(at(
                        function.span,
                        "functions returning references must specify a named return lifetime",
                    ));
                };
                if !function.lifetime_params.contains(lifetime) {
                    return Err(at(
                        function.span,
                        format!("undeclared return lifetime `'{lifetime}`"),
                    ));
                }
                return_parameter_indices = param_lifetimes
                    .iter()
                    .enumerate()
                    .filter_map(|(index, param_lifetimes)| {
                        param_lifetimes
                            .iter()
                            .any(|(param_lifetime, kind)| {
                                param_lifetime == lifetime && *kind == return_kind
                            })
                            .then_some(index)
                    })
                    .collect();
                if return_parameter_indices.is_empty() {
                    let kind = match return_kind {
                        BorrowKind::Shared => "shared-reference",
                        BorrowKind::Mutable => "mutable-reference",
                    };
                    return Err(at(
                        function.span,
                        format!("return lifetime `'{lifetime}` must appear on a {kind} parameter"),
                    ));
                }
            }
            self.signatures.insert(
                function.name.clone(),
                Signature {
                    params,
                    return_type,
                    is_async: function.is_async,
                    return_lifetime,
                    return_parameter_indices,
                },
            );
            visibility.insert(
                function.name.clone(),
                (function.module.clone(), function.is_public),
            );
            if function.name == "main" {
                if function.is_async
                    || !function.params.is_empty()
                    || body_return_type != ValueType::I64
                {
                    return Err(at(
                        function.span,
                        "entry point must have signature `fn main() -> i64`",
                    ));
                }
                saw_main = true;
            }
        }
        let mut c_symbols = crate::collections::HashMap::<&str, Span>::default();
        for function in &program.functions {
            let symbol = if function.name == "main" {
                "vaca_main"
            } else {
                function.name.as_str()
            };
            c_symbols.insert(symbol, function.span);
        }
        const RESERVED_LINK_SYMBOLS: &[&str] = &[
            "print_i64",
            "print_f32",
            "print_f64",
            "print",
            "println",
            "read_i64",
            "printf",
            "strcmp",
            "vaca_main",
            "getchar",
            "exit",
            "strlen",
            "malloc",
            "vaca_alloc",
            "memcpy",
            "vaca_str_concat",
            "len",
            "vec_new",
            "vec_push",
            "weak_new",
            "weak_get",
            "weak_is_alive",
            "realloc",
            "vaca_vec_new",
            "vaca_vec_push",
            "vaca_vec_reserve",
            "vaca_vec_truncate",
            "main",
        ];
        for function in &program.extern_functions {
            self.module_context = function.module.clone();
            let mut params_seen = crate::collections::HashSet::default();
            for param in &function.params {
                if !params_seen.insert(param.name.as_str()) {
                    return Err(at(
                        param.span,
                        format!("duplicate parameter `{}`", param.name),
                    ));
                }
            }
            if RESERVED_LINK_SYMBOLS.contains(&function.link_name.as_str())
                || crate::ast::is_std_intrinsic(&function.link_name)
                || function.link_name.starts_with("vaca_gc_")
                || function.link_name.starts_with("vaca_thread_")
                || function.link_name.starts_with("vaca_std_")
                || function.link_name.starts_with("vaca_task_")
                || function.link_name.starts_with("vaca_native_job_")
            {
                return Err(at(
                    function.span,
                    format!(
                        "C symbol `{}` conflicts with a reserved compiler/runtime symbol",
                        function.link_name
                    ),
                ));
            }
            if let Some(previous) = c_symbols.insert(&function.link_name, function.span) {
                return Err(at(
                    function.span,
                    format!(
                        "C symbol `{}` is declared more than once (previous declaration at line {}:{})",
                        function.link_name, previous.line, previous.column
                    ),
                ));
            }
            if function.is_async_native && function.params.len() > 8 {
                return Err(at(
                    function.span,
                    "async_native functions support at most 8 parameters",
                ));
            }
            let valid_param = |ty: &Type| {
                if function.is_async_native {
                    matches!(ty, Type::I64 | Type::F32 | Type::F64 | Type::Bool)
                } else {
                    matches!(
                        ty,
                        Type::I64 | Type::F32 | Type::F64 | Type::Str | Type::RawPointer(_, _)
                    )
                }
            };
            if let Some(param) = function.params.iter().find(|param| !valid_param(&param.ty)) {
                return Err(at(
                    param.span,
                    if function.is_async_native {
                        "async_native parameters support only `i64`, `f32`, `f64`, and `bool`"
                    } else {
                        "C extern parameters support only `i64`, `f32`, `f64`, `str`, and raw pointer types"
                    },
                ));
            }
            let valid_return = if function.is_async_native {
                matches!(
                    function.return_type,
                    Type::I64 | Type::F32 | Type::F64 | Type::Bool | Type::Unit
                )
            } else {
                matches!(
                    function.return_type,
                    Type::I64
                        | Type::F32
                        | Type::F64
                        | Type::Str
                        | Type::RawPointer(_, _)
                        | Type::Unit
                )
            };
            if !valid_return {
                return Err(at(
                    function.span,
                    if function.is_async_native {
                        "async_native return types support only `i64`, `f32`, `f64`, `bool`, and `unit`"
                    } else {
                        "C extern return types support only `i64`, `f32`, `f64`, `str`, raw pointer types, and `unit`"
                    },
                ));
            }
            if self.signatures.contains_key(&function.name) {
                return Err(at(
                    function.span,
                    format!("function `{}` is defined more than once", function.name),
                ));
            }
            let params: Vec<ValueType> = function
                .params
                .iter()
                .map(|param| self.resolve_type(&param.ty, param.span))
                .collect::<Result<_, _>>()?;
            let result_type = self.resolve_type(&function.return_type, function.span)?;
            let return_type = if function.is_async_native {
                self.native_task_type(result_type)
            } else {
                result_type
            };
            if matches!(
                return_type,
                ValueType::Reference(_) | ValueType::MutableReference(_)
            ) {
                return Err(at(
                    function.span,
                    "extern functions cannot return references",
                ));
            }
            self.signatures.insert(
                function.name.clone(),
                Signature {
                    params,
                    return_type,
                    is_async: false,
                    return_lifetime: None,
                    return_parameter_indices: Vec::new(),
                },
            );
            visibility.insert(
                function.name.clone(),
                (function.module.clone(), function.is_public),
            );
        }
        if !saw_main {
            let message = "program must define the required entry point `fn main() -> i64`";
            return Err(program
                .functions
                .iter()
                .find(|function| function.module.is_empty())
                .map(|function| at(function.span, message))
                .or_else(|| {
                    (!program.sources.is_empty()).then(|| {
                        Diagnostic::at(
                            crate::diagnostic::SourceSpan {
                                line: 1,
                                column: 1,
                                end_column: 1,
                                file: Some(0),
                            },
                            message,
                        )
                    })
                })
                .unwrap_or_else(|| message.into()));
        }
        self.function_visibility = visibility;
        for spec in crate::intrinsics::INTRINSICS {
            self.function_visibility
                .insert(spec.name.into(), (spec.module.into(), false));
        }
        self.signatures.insert(
            "print_i64".into(),
            Signature {
                params: vec![ValueType::I64],
                return_type: ValueType::Unit,
                is_async: false,
                return_lifetime: None,
                return_parameter_indices: Vec::new(),
            },
        );
        self.signatures.insert(
            "print_f64".into(),
            Signature {
                params: vec![ValueType::F64],
                return_type: ValueType::Unit,
                is_async: false,
                return_lifetime: None,
                return_parameter_indices: Vec::new(),
            },
        );
        self.signatures.insert(
            "print_f32".into(),
            Signature {
                params: vec![ValueType::F32],
                return_type: ValueType::Unit,
                is_async: false,
                return_lifetime: None,
                return_parameter_indices: Vec::new(),
            },
        );
        for name in ["print", "println"] {
            self.signatures.insert(
                name.into(),
                Signature {
                    params: vec![ValueType::Str],
                    return_type: ValueType::Unit,
                    is_async: false,
                    return_lifetime: None,
                    return_parameter_indices: Vec::new(),
                },
            );
        }
        self.signatures.insert(
            "read_i64".into(),
            Signature {
                params: vec![],
                return_type: ValueType::I64,
                is_async: false,
                return_lifetime: None,
                return_parameter_indices: Vec::new(),
            },
        );
        for spec in crate::intrinsics::INTRINSICS {
            let Some((params, result)) = spec.signature else {
                continue;
            };
            let params = params
                .iter()
                .map(|ty| self.intrinsic_value_type(*ty))
                .collect();
            let return_type = self.intrinsic_value_type(result);
            self.signatures.insert(
                spec.name.into(),
                Signature {
                    params,
                    return_type,
                    is_async: false,
                    return_lifetime: None,
                    return_parameter_indices: Vec::new(),
                },
            );
        }
        Ok(())
    }

    fn intrinsic_value_type(&mut self, ty: crate::intrinsics::IntrinsicType) -> ValueType {
        use crate::intrinsics::IntrinsicType;
        match ty {
            IntrinsicType::I64 => ValueType::I64,
            IntrinsicType::F32 => ValueType::F32,
            IntrinsicType::F64 => ValueType::F64,
            IntrinsicType::Str => ValueType::Str,
            IntrinsicType::Unit => ValueType::Unit,
            IntrinsicType::StrSlot => self.raw_pointer_type(ValueType::Str, true),
        }
    }

    pub(super) fn check_global(
        &mut self,
        name: &str,
        reference_span: Span,
    ) -> Result<ValueType, Diagnostic> {
        if let Some(ty) = self.global_types.get(name) {
            return Ok(*ty);
        }
        let declaration = self
            .global_declarations
            .get(name)
            .cloned()
            .ok_or_else(|| at(reference_span, format!("undefined variable `{name}`")))?;
        match self.global_states.get(name).copied().unwrap_or(0) {
            1 => {
                return Err(at(
                    declaration.span,
                    format!("global initializer cycle involving `{name}`"),
                ));
            }
            2 => {
                return self.global_types.get(name).copied().ok_or_else(|| {
                    at(
                        declaration.span,
                        format!("could not infer type of global `{name}`"),
                    )
                });
            }
            _ => {}
        }
        self.global_states.insert(name.to_owned(), 1);
        let previous_module = self.module_context.clone();
        self.module_context = declaration.module.clone();
        let result = (|| {
            if let Some(ty) = &declaration.ty {
                let expected = self.resolve_type(ty, declaration.span)?;
                if expected == ValueType::Unit || matches!(expected, ValueType::Vector(_)) {
                    return Err(at(
                        declaration.span,
                        "global initializer type cannot be `unit` or a vector",
                    ));
                }
                if matches!(expected, ValueType::MutableReference(_))
                    || self.type_has_mutable_references(expected)?
                {
                    return Err(at(
                        declaration.span,
                        "mutable references cannot be stored in globals",
                    ));
                }
            }
            self.check_constant_initializer(&declaration.value)?;
            let value_type = if let Some(ty) = &declaration.ty {
                let expected = self.resolve_type(ty, declaration.span)?;
                self.check_expr_expected(&declaration.value, expected)?
            } else if matches!(&declaration.value, Expr::Array(elements, _) if elements.is_empty())
            {
                return Err(at(
                    span_of_expr(&declaration.value),
                    "empty array literals require an array type annotation",
                ));
            } else {
                self.check_expr(&declaration.value, false)?
            };
            let ty = match &declaration.ty {
                Some(ty) => self.resolve_type(ty, declaration.span)?,
                None => value_type,
            };
            self.expect_type(
                value_type,
                ty,
                span_of_expr(&declaration.value),
                &format!("initializer for global `{name}`"),
            )?;
            if self.contains_raw_pointer(ty, &mut crate::collections::HashSet::default())? {
                return Err(at(
                    declaration.span,
                    "global initializers cannot contain raw pointers",
                ));
            }
            if !self.global_type_is_static(ty, &mut crate::collections::HashSet::default())? {
                return Err(at(
                    declaration.span,
                    "global type must be statically storable (vectors and `unit` are not supported)",
                ));
            }
            Ok(ty)
        })();
        self.module_context = previous_module;
        match result {
            Ok(ty) => {
                self.global_types.insert(name.to_owned(), ty);
                self.global_states.insert(name.to_owned(), 2);
                Ok(ty)
            }
            Err(error) => {
                self.global_states.insert(name.to_owned(), 0);
                Err(error)
            }
        }
    }

    fn check_constant_initializer(&mut self, expr: &Expr) -> Result<(), Diagnostic> {
        match expr {
            Expr::Integer(..)
            | Expr::Float32(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::String(..)
            | Expr::Unit(..) => {}
            Expr::Null { span, .. } => {
                return Err(at(*span, "global initializers cannot contain raw pointers"));
            }
            Expr::TraitCall { span, .. } => {
                return Err(at(
                    *span,
                    "trait call reached semantic analysis without being resolved",
                ));
            }
            Expr::Variable(name, span, _) => {
                if self.lookup_local(name).is_some() {
                    return Err(at(
                        *span,
                        "global initializers cannot refer to local variables",
                    ));
                }
                let global = self.find_global_name(name);
                let Some(global) = global else {
                    if self.find_function_name(name).is_some() {
                        return Err(at(
                            *span,
                            "global initializers must be compile-time constant expressions",
                        ));
                    }
                    return Err(at(*span, format!("undefined variable `{name}`")));
                };
                if self.global_declarations[&global].mutable {
                    return Err(at(
                        *span,
                        "global initializers may reference only immutable globals",
                    ));
                }
                self.check_global(&global, *span)?;
            }
            Expr::Array(elements, _) | Expr::Tuple(elements, _) => {
                for element in elements {
                    self.check_constant_initializer(element)?;
                }
            }
            Expr::Struct { fields, .. } => {
                for (_, value, _) in fields {
                    self.check_constant_initializer(value)?;
                }
            }
            Expr::Variant { payload, .. } => {
                if let Some(payload) = payload {
                    for value in payload {
                        self.check_constant_initializer(value)?;
                    }
                }
            }
            Expr::Unary { value, .. } => self.check_constant_initializer(value)?,
            Expr::Await { span, .. } | Expr::Try { span, .. } => {
                return Err(at(
                    *span,
                    "global initializers must be compile-time constant expressions",
                ));
            }
            Expr::Binary { left, right, .. } => {
                self.check_constant_initializer(left)?;
                self.check_constant_initializer(right)?;
            }
            Expr::Field { value, .. } => self.check_constant_initializer(value)?,
            Expr::Index { array, index, .. } => {
                self.check_constant_initializer(array)?;
                self.check_constant_initializer(index)?;
            }
            Expr::Call { span, .. } | Expr::CallValue { span, .. } | Expr::Lambda { span, .. } => {
                return Err(at(
                    *span,
                    "global initializers must be compile-time constant expressions",
                ));
            }
            Expr::If { span, .. } | Expr::Match { span, .. } | Expr::Loop { span, .. } => {
                return Err(at(
                    *span,
                    "global initializers must be compile-time constant expressions",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn reject_opaque_std_struct(
        &self,
        declaration: &StructDecl,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if is_std_opaque_struct(&declaration.name) && declaration.module != self.module_context {
            return Err(at(
                span,
                format!(
                    "the fields of `{}` are private to the standard library",
                    declaration.name
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn find_global_name(&self, name: &str) -> Option<String> {
        if let Some(root) = name.strip_prefix("::") {
            return self
                .global_declarations
                .contains_key(root)
                .then(|| root.to_owned());
        }
        let qualified = if self.module_context.is_empty() {
            name.to_owned()
        } else {
            format!("{}::{name}", self.module_context)
        };
        if self.global_declarations.contains_key(&qualified) {
            Some(qualified)
        } else {
            self.global_declarations
                .contains_key(name)
                .then(|| name.to_owned())
        }
    }

    pub(super) fn find_function_name(&self, name: &str) -> Option<String> {
        if let Some(root) = name.strip_prefix("::") {
            return self.signatures.contains_key(root).then(|| root.to_owned());
        }
        let qualified = if self.module_context.is_empty() {
            name.to_owned()
        } else {
            format!("{}::{name}", self.module_context)
        };
        if self.signatures.contains_key(&qualified) {
            Some(qualified)
        } else {
            self.signatures.contains_key(name).then(|| name.to_owned())
        }
    }

    /// Parameter indices whose declared reference kind and (when named)
    /// lifetime can authorize a reference return.
    ///
    /// A named return lifetime must appear on a parameter with the same borrow
    /// kind, mirroring direct function signatures. An elided return lifetime
    /// falls back to kind matching, which is also the rule used for function
    /// value calls.
    pub(super) fn reference_return_parameter_indices(
        &mut self,
        params: &[(&Type, ValueType)],
        lifetime: Option<&str>,
        kind: BorrowKind,
    ) -> Result<Vec<usize>, Diagnostic> {
        let mut indices = Vec::new();
        for (index, (param, resolved)) in params.iter().enumerate() {
            if let Some(lifetime) = lifetime.filter(|name| *name != "_") {
                let declared = self.parameter_return_lifetimes(param, *resolved)?;
                if declared
                    .iter()
                    .any(|(name, declared_kind)| name == lifetime && *declared_kind == kind)
                {
                    indices.push(index);
                }
            } else {
                let (shared, mutable) = self.type_reference_kinds(*resolved)?;
                let matches = match kind {
                    BorrowKind::Shared => shared,
                    BorrowKind::Mutable => mutable,
                };
                if matches {
                    indices.push(index);
                }
            }
        }
        Ok(indices)
    }

    /// Lifetimes a parameter's own value hands out, with the borrow kind each
    /// one needs.
    ///
    /// A reference parameter only ever hands out a borrow of itself, so its
    /// result is just its own declared lifetime; a reference stored inside the
    /// pointee is not followed. This narrow view is what parameter provenance
    /// uses. Whether a reference stored behind a reference may authorize a
    /// return is answered by `parameter_return_lifetimes`.
    pub(super) fn parameter_reference_lifetimes(
        &mut self,
        ty: &Type,
        resolved: ValueType,
    ) -> Result<Vec<(String, BorrowKind)>, Diagnostic> {
        if let Some(lifetime) = declared_reference_lifetime(ty)
            && let Some(kind) = reference_kind(resolved)
        {
            return Ok(vec![(lifetime, kind)]);
        }
        self.collect_sorted_reference_lifetimes(ty, false)
    }

    /// Lifetimes a parameter can authorize a reference return with, with the
    /// borrow kind each one needs.
    ///
    /// A reference parameter can also hand out a reference stored inside its
    /// pointee: `h: &'a Holder<'b>` yields the field's own `&'b i64` as well as
    /// a borrow of `h` itself. So the pointee's lifetimes are collected
    /// alongside the parameter's declared lifetime.
    ///
    /// Only a shared reference stored in the pointee counts that way, which is
    /// exactly what the body-level origin walk records. A mutable reference read
    /// out of borrowed content cannot be copied, only reborrowed within the
    /// enclosing borrow, so it keeps the parameter's own lifetime.
    fn parameter_return_lifetimes(
        &mut self,
        ty: &Type,
        resolved: ValueType,
    ) -> Result<Vec<(String, BorrowKind)>, Diagnostic> {
        let mut result = match ty {
            Type::Reference(element, _) | Type::MutableReference(element, _) => {
                self.collect_sorted_reference_lifetimes(element, true)?
            }
            _ => self.collect_sorted_reference_lifetimes(ty, false)?,
        };
        if let Some(lifetime) = declared_reference_lifetime(ty)
            && let Some(kind) = reference_kind(resolved)
        {
            result.push((lifetime, kind));
        }
        result.sort_by(|left, right| {
            left.0.cmp(&right.0).then_with(|| {
                matches!(left.1, BorrowKind::Mutable).cmp(&matches!(right.1, BorrowKind::Mutable))
            })
        });
        result.dedup();
        Ok(result)
    }

    fn collect_sorted_reference_lifetimes(
        &mut self,
        ty: &Type,
        behind_reference: bool,
    ) -> Result<Vec<(String, BorrowKind)>, Diagnostic> {
        let mut visited = crate::collections::HashSet::default();
        let mut result = self.collect_type_reference_lifetimes(
            ty,
            &HashMap::default(),
            &mut visited,
            behind_reference,
        );
        result.sort_by(|left, right| {
            left.0.cmp(&right.0).then_with(|| {
                matches!(left.1, BorrowKind::Mutable).cmp(&matches!(right.1, BorrowKind::Mutable))
            })
        });
        result.dedup();
        Ok(result)
    }

    /// Reference lifetimes `ty` carries, with the borrow kind each one needs.
    ///
    /// `behind_reference` records that `ty` was reached by reading through a
    /// reference parameter. Return eligibility needs that view, because it
    /// mirrors what the body-level origin walk can record: a shared reference
    /// read out of a pointee keeps its own declared lifetime, and the walk keeps
    /// following reference pointees, so a shared reference stored further in is
    /// reached too. A shared reference always contributes its own lifetime.
    ///
    /// A mutable reference behind a borrow contributes nothing of its own: it
    /// cannot be copied out of borrowed content, only reborrowed within the
    /// enclosing borrow, so it keeps the parameter's own lifetime.
    fn collect_type_reference_lifetimes(
        &mut self,
        ty: &Type,
        substitutions: &HashMap<String, String>,
        visited: &mut crate::collections::HashSet<(ValueType, Vec<(String, String)>)>,
        behind_reference: bool,
    ) -> Vec<(String, BorrowKind)> {
        let resolve = |lifetime: &str| {
            substitutions
                .get(lifetime)
                .cloned()
                .unwrap_or_else(|| lifetime.to_owned())
        };
        let mut result = Vec::new();
        match ty {
            Type::Reference(element, lifetime) => {
                if let Some(lifetime) = lifetime {
                    result.push((resolve(lifetime), BorrowKind::Shared));
                }
                if behind_reference {
                    result.extend(self.collect_type_reference_lifetimes(
                        element,
                        substitutions,
                        visited,
                        behind_reference,
                    ));
                }
            }
            Type::MutableReference(element, _) if behind_reference => {
                result.extend(self.collect_type_reference_lifetimes(
                    element,
                    substitutions,
                    visited,
                    behind_reference,
                ));
            }
            Type::MutableReference(_, Some(lifetime)) => {
                result.push((resolve(lifetime), BorrowKind::Mutable));
            }
            Type::Tuple(elements) => {
                for element in elements {
                    result.extend(self.collect_type_reference_lifetimes(
                        element,
                        substitutions,
                        visited,
                        behind_reference,
                    ));
                }
            }
            Type::Array(element, _)
            | Type::Vector(element)
            | Type::Weak(element)
            | Type::Future(element)
            | Type::NativeTask(element) => {
                result.extend(self.collect_type_reference_lifetimes(
                    element,
                    substitutions,
                    visited,
                    behind_reference,
                ));
            }
            Type::Named(name) | Type::Applied(name, _) => {
                let aggregate = self
                    .struct_ids
                    .get(name)
                    .copied()
                    .map(ValueType::Struct)
                    .or_else(|| self.enum_ids.get(name).copied().map(ValueType::Enum));
                let Some(aggregate) = aggregate else {
                    return result;
                };
                let lifetime_params = match aggregate {
                    ValueType::Struct(index) => self.structs[index].lifetime_params.clone(),
                    ValueType::Enum(index) => self.enums[index].lifetime_params.clone(),
                    _ => Vec::new(),
                };
                let use_site: Vec<String> = match ty {
                    Type::Applied(_, arguments) => arguments
                        .iter()
                        .filter_map(|argument| match argument {
                            Type::Lifetime(lifetime) => Some(resolve(lifetime)),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let field_substitutions: HashMap<String, String> =
                    lifetime_params.into_iter().zip(use_site).collect();
                let mut visited_key: Vec<(String, String)> = field_substitutions
                    .iter()
                    .map(|(declared, used)| (declared.clone(), used.clone()))
                    .collect();
                visited_key.sort();
                if !visited.insert((aggregate, visited_key)) {
                    return result;
                }
                match aggregate {
                    ValueType::Struct(index) => {
                        let fields = self.structs[index].fields.clone();
                        for field in fields {
                            result.extend(self.collect_type_reference_lifetimes(
                                &field.ty,
                                &field_substitutions,
                                visited,
                                behind_reference,
                            ));
                        }
                    }
                    ValueType::Enum(index) => {
                        let variants = self.enums[index].variants.clone();
                        for variant in variants {
                            for payload in variant.payload {
                                result.extend(self.collect_type_reference_lifetimes(
                                    &payload,
                                    &field_substitutions,
                                    visited,
                                    behind_reference,
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        result
    }

    pub(super) fn check_function(&mut self, function: &Function) -> Result<(), Diagnostic> {
        self.current_function_owner = function.name.clone();
        if self.collecting_effects {
            self.function_scheduling_calls.remove(&function.name);
        }
        self.current_function_is_async = function.is_async;
        self.scopes.clear();
        self.immutable_scopes.clear();
        self.loans.clear();
        self.next_loan_id = 0;
        self.current_callable_id = self.next_callable_id;
        self.next_callable_id += 1;
        self.reference_origins.clear();
        self.expression_reference_origins.clear();
        self.checked_expression_types.clear();
        self.current_capture_effect = CaptureEffect::default();
        self.scheduling_origins.clear();
        self.expression_scheduling_origins.clear();
        self.scheduling_prepass = false;
        self.spawned_future_vectors.clear();
        self.lambda_scope_boundaries.clear();
        self.lambda_capture_scopes.clear();
        self.lambda_capture_borrow_snapshots.clear();
        self.loop_scopes.clear();
        self.loop_contexts.clear();
        self.nll.reset();
        self.reset_move_state();
        self.conditional_assignments.clear();
        self.detached_loans.clear();
        self.conditional_depth = 0;
        self.allow_shared_borrow = false;
        self.allow_mutable_borrow_initializer = false;
        self.scopes.push(HashMap::default());
        self.immutable_scopes
            .push(crate::collections::HashSet::default());
        self.loop_scopes
            .push(crate::collections::HashSet::default());
        self.push_loan_scope();
        let declared_signature = self.signatures.get(&function.name).cloned();
        self.return_parameter_indices = declared_signature
            .as_ref()
            .map(|signature| signature.return_parameter_indices.clone())
            .unwrap_or_default();
        self.parameter_types = function
            .params
            .iter()
            .map(|param| param.ty.clone())
            .collect();
        self.callable_lifetimes = function.lifetime_params.clone();
        for (parameter_index, param) in function.params.iter().enumerate() {
            let ty = self.resolve_type(&param.ty, param.span)?;
            self.scopes[0].insert(param.name.clone(), ty);
            self.scheduling_origins
                .insert((0, param.name.clone()), vec![parameter_index]);
            self.initialize_move_binding(0, &param.name, ty)?;
            let contains_function = self.type_contains_function(ty)?;
            let contains_future = self.type_contains_future(ty)?;
            let may_yield_function = self.type_may_yield_function(ty)?;
            if let Some(kind) = reference_kind(ty) {
                let provenance = self.parameter_loan(
                    parameter_index,
                    declared_reference_lifetime(&param.ty),
                    kind,
                );
                self.reference_origins
                    .insert((0, param.name.clone()), provenance);
            } else if self.type_has_references(ty)? {
                let kind = if self.type_has_mutable_references(ty)? {
                    BorrowKind::Mutable
                } else {
                    BorrowKind::Shared
                };
                let declared = self.parameter_reference_lifetimes(&param.ty, ty)?;
                let mut names = Vec::new();
                for (lifetime, _) in declared {
                    if !names.contains(&lifetime) {
                        names.push(lifetime);
                    }
                }
                let lifetime = (names.len() == 1).then(|| names.remove(0));
                let mut provenance = self.parameter_loan(parameter_index, lifetime.clone(), kind);
                let bound: Vec<(String, String)> = self
                    .callable_lifetimes
                    .iter()
                    .map(|name| (name.clone(), name.clone()))
                    .collect();
                let loans = provenance
                    .sources
                    .first()
                    .map(|source| source.loans().to_vec())
                    .unwrap_or_default();
                if let Some(detailed) = self.parameter_type_component_origin(
                    &param.ty,
                    &bound,
                    &BorrowPlace::parameter(self.current_callable_id, parameter_index),
                    parameter_index,
                    &loans,
                    lifetime.as_deref(),
                    false,
                    param.span,
                ) {
                    provenance = detailed;
                }
                self.reference_origins
                    .insert((0, param.name.clone()), provenance);
            }
            if !matches!(ty, ValueType::Reference(_) | ValueType::MutableReference(_))
                && contains_function
            {
                let effect = CaptureEffect::all();
                if let Some(origin) = self.reference_origins.get_mut(&(0, param.name.clone())) {
                    origin.merge_capture_effect(effect);
                } else {
                    let provenance = self
                        .parameter_loan(parameter_index, None, BorrowKind::Shared)
                        .with_capture_effect(effect);
                    self.reference_origins
                        .insert((0, param.name.clone()), provenance);
                }
            } else if !may_yield_function
                && let Some(origin) = self.reference_origins.get_mut(&(0, param.name.clone()))
            {
                // This parameter can never hand out a function value, not even
                // through a dereference, so a missing capture effect is exact
                // rather than lost.
                origin.mark_function_free();
            }
            if !matches!(ty, ValueType::Reference(_) | ValueType::MutableReference(_))
                && contains_future
                && !self
                    .reference_origins
                    .contains_key(&(0, param.name.clone()))
            {
                let mut provenance = self.parameter_loan(parameter_index, None, BorrowKind::Shared);
                if !may_yield_function {
                    provenance.mark_function_free();
                }
                self.reference_origins
                    .insert((0, param.name.clone()), provenance);
            }
            if matches!(ty, ValueType::Reference(_) | ValueType::MutableReference(_)) {
                self.immutable_scopes[0].insert(param.name.clone());
            }
        }
        // `return_type` remains the body's payload type for async functions.
        // The signature collected above is the public `Future<T>` call type.
        let return_type = self.resolve_type(&function.return_type, function.span)?;
        self.return_lifetime = declared_signature.and_then(|signature| signature.return_lifetime);
        self.return_lifetime_elided = false;
        self.current_return_type = return_type;
        let checked = self.check_block(&function.body, return_type, true);
        if self.collecting_effects && checked.is_err() {
            // A body error must not truncate the scheduling summary: callers
            // still need every edge declared later in this function, and the
            // original error remains visible to the final checking pass.
            self.recollect_scheduling_after_body_error(function);
        }
        let tracks_capture_effect =
            self.type_contains_function(return_type)? || self.type_contains_future(return_type)?;
        if self.collecting_effects {
            if tracks_capture_effect {
                let effect = if checked.is_ok() {
                    std::mem::take(&mut self.current_capture_effect)
                } else {
                    // A body that could not be checked completely must not
                    // publish a partial (and therefore too small) summary.
                    self.current_capture_effect = CaptureEffect::default();
                    CaptureEffect::all()
                };
                self.function_capture_effects
                    .insert(function.name.clone(), effect);
            }
            return Ok(());
        }
        let returns = checked?;
        self.nll.finish()?;
        if return_type != ValueType::Unit && !returns {
            return Err(at(
                function.span,
                format!(
                    "function `{}` can reach its end without returning a value",
                    function.name
                ),
            ));
        }
        if tracks_capture_effect {
            let effect = std::mem::take(&mut self.current_capture_effect);
            self.function_capture_effects
                .insert(function.name.clone(), effect);
        }
        Ok(())
    }

    // Returns true if every path through this block returns from the function.
}

pub(super) fn declared_reference_lifetime(ty: &Type) -> Option<String> {
    match ty {
        Type::Reference(_, lifetime) | Type::MutableReference(_, lifetime) => lifetime.clone(),
        _ => None,
    }
}

pub(super) fn reference_kind(ty: ValueType) -> Option<BorrowKind> {
    match ty {
        ValueType::Reference(_) => Some(BorrowKind::Shared),
        ValueType::MutableReference(_) => Some(BorrowKind::Mutable),
        _ => None,
    }
}
