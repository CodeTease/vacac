use super::*;
use crate::collections::HashSet;
use crate::modules::is_std_module;

impl<'ctx> Codegen<'ctx> {
    pub(super) fn build_module(
        context: &'ctx Context,
        program: &Program,
        precise_gc: bool,
        finalize_gc: bool,
    ) -> Result<(Module<'ctx>, bool), Diagnostic> {
        let mut codegen = Self::new(context, "vaca");
        codegen.precise_gc = precise_gc;
        codegen.finalize_gc = finalize_gc;
        codegen.threads_enabled = program
            .functions
            .iter()
            .any(|function| function.name.starts_with("std::thread::spawn"));
        codegen.record_program_symbols(program);
        if precise_gc {
            codegen.reject_runtime_libc_collisions(
                &[
                    "calloc",
                    "clock_gettime",
                    "free",
                    "getenv",
                    "memset",
                    "qsort",
                    "fprintf",
                    "__fprintf_chk",
                    "stderr",
                    "__assert_fail",
                    "__stack_chk_fail",
                ],
                "the precise GC runtime",
            )?;
            codegen.declare_gc_runtime();
        }
        codegen.lambda_captures = program.lambda_captures.clone();
        codegen.declare_enums(program)?;
        codegen.declare_structs(program)?;
        codegen.define_enums()?;
        codegen.declare_functions(program)?;
        for function in &program.extern_functions {
            if function.is_async_native {
                codegen
                    .async_native_functions
                    .insert(function.name.clone(), function.clone());
            }
        }
        codegen.declare_globals(program).map_err(|error| {
            if error.span.is_some() {
                error
            } else if let Some(declaration) = program.globals.first() {
                error.with_span(declaration.span.into())
            } else {
                error
            }
        })?;
        // Builtins and standard-library helper bodies are emitted lazily by
        // `ensure_builtin` at the first call site, so unused helpers never
        // enter the module.
        codegen.define_globals(program)?;
        for function in &program.functions {
            codegen.module_context = function.module.clone();
            codegen.lambda_owner = function.name.clone();
            codegen.emit_function(function).map_err(|error| {
                if error.span.is_some() {
                    error
                } else {
                    error.with_span(function.span.into())
                }
            })?;
        }
        codegen.emit_async_stubs(program)?;
        codegen.emit_c_main_wrapper(program)?;
        codegen.emit_pending_gc_frames()?;
        codegen.internalize_compiler_functions(program);
        codegen
            .module
            .verify()
            .map_err(|e| format!("invalid LLVM module: {e}"))?;
        // Native standard-library helpers are declared by name when their
        // module is emitted and defined by `runtime/stdlib.c`; emitted IR
        // helpers with the same prefix have bodies instead.
        let needs_native_stdlib = codegen.module.get_functions().any(|function| {
            function.count_basic_blocks() == 0
                && function
                    .get_name()
                    .to_str()
                    .is_ok_and(|name| name.starts_with("vaca_std_"))
        });
        if needs_native_stdlib {
            // `runtime/stdlib.c` is compiled with stack protection, so the
            // object references `__stack_chk_fail` even when the program
            // itself never smashes a canary.
            codegen
                .reject_runtime_libc_collisions(&["__stack_chk_fail"], "the standard library")?;
        }
        codegen.reject_runtime_libc_collisions(
            &[
                "abort",
                "calloc",
                "clock_gettime",
                "fputs",
                "free",
                "fwrite",
                "getcontext",
                "makecontext",
                "malloc",
                "memcpy",
                "mmap",
                "mprotect",
                "munmap",
                "pthread_cond_broadcast",
                "pthread_cond_destroy",
                "pthread_cond_init",
                "pthread_cond_signal",
                "pthread_cond_timedwait",
                "pthread_cond_wait",
                "pthread_condattr_destroy",
                "pthread_condattr_init",
                "pthread_condattr_setclock",
                "pthread_create",
                "pthread_detach",
                "pthread_equal",
                "pthread_join",
                "pthread_mutex_destroy",
                "pthread_mutex_init",
                "pthread_mutex_lock",
                "pthread_mutex_unlock",
                "pthread_self",
                "sched_yield",
                "stderr",
                "swapcontext",
                "sysconf",
                "__memcpy_chk",
                "__stack_chk_fail",
            ],
            "the task runtime",
        )?;
        Ok((codegen.module, needs_native_stdlib))
    }

    pub(super) fn new(context: &'ctx Context, name: &str) -> Self {
        Self {
            context,
            module: context.create_module(name),
            builder: context.create_builder(),
            functions: HashMap::default(),
            signatures: HashMap::default(),
            enums: Vec::new(),
            enum_ids: HashMap::default(),
            enum_types: Vec::new(),
            enum_payload_types: Vec::new(),
            structs: Vec::new(),
            struct_ids: HashMap::default(),
            struct_types: Vec::new(),
            tuple_shapes: Vec::new(),
            tuple_shape_ids: HashMap::default(),
            array_shapes: Vec::new(),
            array_shape_ids: HashMap::default(),
            vector_shapes: Vec::new(),
            vector_shape_ids: HashMap::default(),
            function_shapes: Vec::new(),
            function_shape_ids: HashMap::default(),
            reference_types: Vec::new(),
            reference_type_ids: HashMap::default(),
            reference_targets_in_progress: crate::collections::HashSet::default(),
            mutable_reference_types: Vec::new(),
            mutable_reference_type_ids: HashMap::default(),
            weak_types: Vec::new(),
            weak_type_ids: HashMap::default(),
            future_types: Vec::new(),
            future_type_ids: HashMap::default(),
            native_task_types: Vec::new(),
            native_task_type_ids: HashMap::default(),
            async_functions: HashMap::default(),
            async_native_functions: HashMap::default(),
            raw_pointer_types: Vec::new(),
            raw_pointer_type_ids: HashMap::default(),
            scopes: Vec::new(),
            string_literals: HashMap::default(),
            loop_targets: Vec::new(),
            current_function: None,
            return_type: ValueType::I64,
            module_context: String::new(),
            function_visibility: HashMap::default(),
            enum_visibility: HashMap::default(),
            struct_visibility: HashMap::default(),
            global_declarations: HashMap::default(),
            global_types: HashMap::default(),
            globals: HashMap::default(),
            global_constant_values: HashMap::default(),
            global_states: HashMap::default(),
            next_lambda_id: 0,
            next_binding_id: 0,
            lambda_captures: HashMap::default(),
            lambda_capture_types: HashMap::default(),
            lambda_owner: String::new(),
            function_adapters: HashMap::default(),
            next_adapter_id: 0,
            c_string_wrappers: HashMap::default(),
            extern_string_functions: HashMap::default(),
            function_symbols: HashMap::default(),
            extern_symbols: HashMap::default(),
            precise_gc: false,
            finalize_gc: false,
            threads_enabled: false,
            gc_frame: gc::GcFrame::default(),
            pending_gc_frames: Vec::new(),
            gc_scanners: HashMap::default(),
            gc_pointer_scanner: None,
            next_gc_scanner_id: 0,
        }
    }

    /// Vaca functions and user-written C declarations are not the C library
    /// functions that LLVM recognizes by name. Without this attribute the
    /// optimizer may replace or delete calls to names such as `labs`.
    pub(super) fn mark_not_builtin(&self, function: FunctionValue<'ctx>) -> Result<(), Diagnostic> {
        let kind = Attribute::get_named_enum_kind_id("nobuiltin");
        if kind == 0 {
            return Err("LLVM does not recognize the `nobuiltin` function attribute".into());
        }
        function.add_attribute(
            AttributeLoc::Function,
            self.context.create_enum_attribute(kind, 0),
        );
        Ok(())
    }

    pub(super) fn next_binding_id(&mut self) -> usize {
        let id = self.next_binding_id;
        self.next_binding_id += 1;
        id
    }

    pub(super) fn argument_origin(&self, expression: &Expr) -> Option<MutableReferenceOrigin> {
        if let Some((reference, mut projections)) =
            super::expressions::codegen_reborrow_parts(expression)
        {
            let Expr::Variable(name, _, _) = reference else {
                return Some(MutableReferenceOrigin::Unknown);
            };
            let local = self.lookup_local(name)?;
            let origin =
                local
                    .mutable_reference_origin
                    .clone()
                    .unwrap_or(MutableReferenceOrigin::Place {
                        binding_id: local.binding_id,
                        projections: Vec::new(),
                    });
            return Some(match origin {
                MutableReferenceOrigin::Place {
                    binding_id,
                    projections: mut existing,
                } => {
                    existing.append(&mut projections);
                    MutableReferenceOrigin::Place {
                        binding_id,
                        projections: existing,
                    }
                }
                MutableReferenceOrigin::Unknown => MutableReferenceOrigin::Unknown,
            });
        }
        match expression {
            Expr::Unary {
                op: UnaryOp::BorrowMut,
                value,
                ..
            } => {
                let name = super::expressions::codegen_borrow_root(value)?;
                let local = self.lookup_local(name)?;
                Some(
                    super::expressions::codegen_mutable_borrow_origin(value, local.binding_id)
                        .unwrap_or(MutableReferenceOrigin::Place {
                            binding_id: local.binding_id,
                            projections: Vec::new(),
                        }),
                )
            }
            Expr::Variable(name, _, _) => {
                let local = self.lookup_local(name)?;
                if !matches!(local.ty, ValueType::MutableReference(_)) {
                    return None;
                }
                Some(local.mutable_reference_origin.clone().unwrap_or(
                    MutableReferenceOrigin::Place {
                        binding_id: local.binding_id,
                        projections: Vec::new(),
                    },
                ))
            }
            _ => None,
        }
    }

    pub(super) fn reject_overlapping_mutable_arguments(
        &self,
        args: &[Expr],
        params: &[ValueType],
    ) -> Result<(), Diagnostic> {
        let mut origins: Vec<MutableReferenceOrigin> = Vec::new();
        for (argument, parameter) in args.iter().zip(params) {
            if matches!(parameter, ValueType::MutableReference(_)) {
                let Some(origin) = self.argument_origin(argument) else {
                    continue;
                };
                if matches!(origin, MutableReferenceOrigin::Unknown) {
                    continue;
                }
                if origins.iter().any(|prior| prior.overlaps(&origin)) {
                    return Err(Diagnostic::at(
                        codegen_span_of_expr(argument).into(),
                        "overlapping mutable references cannot be passed to the same call",
                    ));
                }
                origins.push(origin);
            }
        }
        Ok(())
    }

    pub(super) fn i64_type(&self) -> inkwell::types::IntType<'ctx> {
        self.context.i64_type()
    }

    pub(super) fn bool_type(&self) -> inkwell::types::IntType<'ctx> {
        self.context.bool_type()
    }

    pub(super) fn llvm_type(&self, ty: ValueType) -> Option<BasicTypeEnum<'ctx>> {
        match ty {
            ValueType::I64 => Some(self.i64_type().into()),
            ValueType::F32 => Some(self.context.f32_type().into()),
            ValueType::F64 => Some(self.context.f64_type().into()),
            ValueType::Bool => Some(self.bool_type().into()),
            ValueType::Str => Some(self.context.ptr_type(AddressSpace::default()).into()),
            ValueType::Function(_) => Some(
                self.context
                    .struct_type(
                        &[
                            self.context.ptr_type(AddressSpace::default()).into(),
                            self.context.ptr_type(AddressSpace::default()).into(),
                        ],
                        false,
                    )
                    .into(),
            ),
            ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::Weak(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_)
            | ValueType::RawPointer(_) => {
                Some(self.context.ptr_type(AddressSpace::default()).into())
            }
            ValueType::Array(index) => Some(self.llvm_array_type(index)?.into()),
            ValueType::Tuple(index) => {
                let elements = self.tuple_shapes[index].clone();
                let types = elements
                    .into_iter()
                    .map(|ty| self.llvm_type(ty))
                    .collect::<Option<Vec<_>>>()?;
                Some(self.context.struct_type(&types, false).into())
            }
            ValueType::Vector(_) => Some(self.context.ptr_type(AddressSpace::default()).into()),
            ValueType::Enum(index) => self.enum_types.get(index).copied().map(Into::into),
            ValueType::Struct(index) => self.struct_types.get(index).copied().map(Into::into),
            ValueType::Unit => None,
        }
    }

    pub(super) fn llvm_fn_type(
        &self,
        params: &[ValueType],
        ret: ValueType,
    ) -> Result<FunctionType<'ctx>, Diagnostic> {
        let params: Vec<BasicMetadataTypeEnum<'ctx>> = params
            .iter()
            .map(|ty| {
                self.llvm_type(*ty)
                    .ok_or_else(|| "unit is not a valid parameter type".to_owned())
                    .map(Into::into)
            })
            .collect::<Result<_, _>>()?;
        match self.llvm_type(ret) {
            Some(ret) => Ok(ret.fn_type(&params, false)),
            None => Ok(self.context.void_type().fn_type(&params, false)),
        }
    }

    pub(super) fn resolve_type(&mut self, ty: &Type, span: Span) -> Result<ValueType, Diagnostic> {
        Ok(match ty {
            Type::I64 => ValueType::I64,
            Type::F32 => ValueType::F32,
            Type::F64 => ValueType::F64,
            Type::Bool => ValueType::Bool,
            Type::Str => ValueType::Str,
            Type::Unit => ValueType::Unit,
            Type::SelfType => {
                return Err(Diagnostic::at(
                    span.into(),
                    "unresolved `Self` type reached code generation".to_string(),
                ));
            }
            Type::Lifetime(_) => {
                return Err(Diagnostic::at(
                    span.into(),
                    "lifetime argument used as a type".to_string(),
                ));
            }
            Type::Reference(element, _) => {
                let element = self.resolve_type(element, span)?;
                if element == ValueType::Unit {
                    return Err(Diagnostic::at(
                        span.into(),
                        "references cannot target `unit`".to_string(),
                    ));
                }
                if matches!(
                    element,
                    ValueType::Reference(_) | ValueType::MutableReference(_)
                ) {
                    return Err(Diagnostic::at(
                        span.into(),
                        "references to references are not supported".to_string(),
                    ));
                }
                if !self.reference_target_is_supported(
                    element,
                    &mut crate::collections::HashSet::default(),
                )? {
                    return Err(Diagnostic::at(
                        span.into(),
                        "references to values containing vectors are not supported".to_string(),
                    ));
                }
                self.reference_type(element)
            }
            Type::MutableReference(element, _) => {
                let element = self.resolve_type(element, span)?;
                if element == ValueType::Unit
                    || matches!(
                        element,
                        ValueType::Reference(_) | ValueType::MutableReference(_)
                    )
                {
                    return Err(Diagnostic::at(
                        span.into(),
                        "invalid mutable reference target".to_string(),
                    ));
                }
                if !self.reference_target_is_supported(
                    element,
                    &mut crate::collections::HashSet::default(),
                )? {
                    return Err(Diagnostic::at(
                        span.into(),
                        "references to values containing vectors are not supported".to_string(),
                    ));
                }
                self.mutable_reference_type(element)
            }
            Type::Future(element) => {
                let result = self.resolve_type(element, span)?;
                self.future_type(result)
            }
            Type::NativeTask(element) => {
                let result = self.resolve_type(element, span)?;
                self.native_task_type(result)
            }
            Type::Weak(element) => {
                let element = self.resolve_type(element, span)?;
                if !matches!(element, ValueType::Vector(_) | ValueType::Str) {
                    return Err(Diagnostic::at(
                        span.into(),
                        "`Weak<T>` currently supports only managed vectors and strings".to_string(),
                    ));
                }
                self.weak_type(element)
            }
            Type::RawPointer(element, mutable) => {
                let element = self.resolve_type(element, span)?;
                if element == ValueType::Unit {
                    return Err(Diagnostic::at(
                        span.into(),
                        "raw pointers cannot target `unit`".to_string(),
                    ));
                }
                if matches!(
                    element,
                    ValueType::Reference(_) | ValueType::MutableReference(_)
                ) {
                    return Err(Diagnostic::at(
                        span.into(),
                        "raw pointers cannot target safe references".to_string(),
                    ));
                }
                self.raw_pointer_type(element, *mutable)
            }
            Type::Tuple(elements) => {
                if elements.is_empty() {
                    return Err(Diagnostic::at(
                        span.into(),
                        "tuple types must contain at least one element".to_string(),
                    ));
                }
                let mut types = Vec::with_capacity(elements.len());
                for element in elements {
                    let ty = self.resolve_type(element, span)?;
                    if ty == ValueType::Unit {
                        return Err(Diagnostic::at(
                            span.into(),
                            "tuple elements cannot have type `unit`".to_string(),
                        ));
                    }
                    types.push(ty);
                }
                self.tuple_type(types)
            }
            Type::Function(params, result) => {
                let mut param_types = Vec::with_capacity(params.len());
                for param in params {
                    let param_type = self.resolve_type(param, span)?;
                    if param_type == ValueType::Unit {
                        return Err(Diagnostic::at(
                            span.into(),
                            "function type parameters cannot have type `unit`".to_string(),
                        ));
                    }
                    param_types.push(param_type);
                }
                let return_type = self.resolve_type(result, span)?;
                self.function_type(param_types, return_type)
            }
            Type::Array(element, length) => {
                let element = self.resolve_array_element(element, span)?;
                self.array_type(element, *length)
            }
            Type::Vector(element) => {
                let element = self.resolve_array_element(element, span)?;
                self.vector_type(element)
            }
            Type::Named(name) => {
                if let Some(index) = self.enum_ids.get(name) {
                    ValueType::Enum(*index)
                } else if let Some(index) = self.struct_ids.get(name) {
                    ValueType::Struct(*index)
                } else {
                    return Err(Diagnostic::at(
                        span.into(),
                        format!("unknown type `{name}`"),
                    ));
                }
            }
            Type::Applied(name, arguments)
                if arguments
                    .iter()
                    .all(|argument| matches!(argument, Type::Lifetime(_))) =>
            {
                if let Some(index) = self.enum_ids.get(name) {
                    ValueType::Enum(*index)
                } else if let Some(index) = self.struct_ids.get(name) {
                    ValueType::Struct(*index)
                } else {
                    return Err(Diagnostic::at(
                        span.into(),
                        format!("unknown type `{name}`"),
                    ));
                }
            }
            Type::Applied(name, _) => {
                return Err(Diagnostic::at(
                    span.into(),
                    format!("generic type `{name}` was not specialized"),
                ));
            }
            Type::Parameter(name) => {
                return Err(Diagnostic::at(
                    span.into(),
                    format!("generic parameter `{name}` was not specialized"),
                ));
            }
        })
    }

    pub(super) fn array_type(&mut self, element: ArrayElementType, length: u32) -> ValueType {
        let key = (element, length);
        let index = if let Some(index) = self.array_shape_ids.get(&key) {
            *index
        } else {
            let index = self.array_shapes.len();
            self.array_shapes.push(ArrayShape { element, length });
            self.array_shape_ids.insert(key, index);
            index
        };
        ValueType::Array(index)
    }

    pub(super) fn tuple_type(&mut self, elements: Vec<ValueType>) -> ValueType {
        let index = if let Some(index) = self.tuple_shape_ids.get(&elements) {
            *index
        } else {
            let index = self.tuple_shapes.len();
            self.tuple_shapes.push(elements.clone());
            self.tuple_shape_ids.insert(elements, index);
            index
        };
        ValueType::Tuple(index)
    }

    pub(super) fn reference_type(&mut self, element: ValueType) -> ValueType {
        let index = if let Some(index) = self.reference_type_ids.get(&element) {
            *index
        } else {
            let index = self.reference_types.len();
            self.reference_types.push(element);
            self.reference_type_ids.insert(element, index);
            index
        };
        ValueType::Reference(index)
    }

    pub(super) fn future_type(&mut self, result: ValueType) -> ValueType {
        let index = if let Some(index) = self.future_type_ids.get(&result) {
            *index
        } else {
            let index = self.future_types.len();
            self.future_types.push(result);
            self.future_type_ids.insert(result, index);
            index
        };
        ValueType::Future(index)
    }

    pub(super) fn native_task_type(&mut self, result: ValueType) -> ValueType {
        let index = if let Some(index) = self.native_task_type_ids.get(&result) {
            *index
        } else {
            let index = self.native_task_types.len();
            self.native_task_types.push(result);
            self.native_task_type_ids.insert(result, index);
            index
        };
        ValueType::NativeTask(index)
    }

    pub(super) fn mutable_reference_type(&mut self, element: ValueType) -> ValueType {
        let index = if let Some(index) = self.mutable_reference_type_ids.get(&element) {
            *index
        } else {
            let index = self.mutable_reference_types.len();
            self.mutable_reference_types.push(element);
            self.mutable_reference_type_ids.insert(element, index);
            index
        };
        ValueType::MutableReference(index)
    }

    pub(super) fn weak_type(&mut self, element: ValueType) -> ValueType {
        let index = if let Some(index) = self.weak_type_ids.get(&element) {
            *index
        } else {
            let index = self.weak_types.len();
            self.weak_types.push(element);
            self.weak_type_ids.insert(element, index);
            index
        };
        ValueType::Weak(index)
    }

    pub(super) fn raw_pointer_type(&mut self, element: ValueType, mutable: bool) -> ValueType {
        let key = (element, mutable);
        let index = if let Some(index) = self.raw_pointer_type_ids.get(&key) {
            *index
        } else {
            let index = self.raw_pointer_types.len();
            self.raw_pointer_types.push(key);
            self.raw_pointer_type_ids.insert(key, index);
            index
        };
        ValueType::RawPointer(index)
    }

    pub(super) fn reference_target_is_supported(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        if self.reference_targets_in_progress.contains(&ty) {
            return Ok(true);
        }
        if !visited.insert(ty) {
            return Ok(true);
        }
        self.reference_targets_in_progress.insert(ty);
        let result = self.reference_target_is_supported_inner(ty, visited);
        self.reference_targets_in_progress.remove(&ty);
        result
    }

    fn reference_target_is_supported_inner(
        &mut self,
        ty: ValueType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        match ty {
            ValueType::Vector(_) => Ok(false),
            ValueType::Array(index) => {
                self.reference_element_is_supported(self.array_shapes[index].element, visited)
            }
            ValueType::Tuple(index) => {
                for element in self.tuple_shapes[index].clone() {
                    if !self.reference_target_is_supported(element, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueType::Struct(index) => {
                for field in self.structs[index].fields.clone() {
                    let field_type = self.resolve_type(&field.ty, field.span)?;
                    if !self.reference_target_is_supported(field_type, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueType::Enum(index) => {
                for variant in self.enums[index].variants.clone() {
                    for payload in variant.payload {
                        let payload_type = self.resolve_type(&payload, variant.span)?;
                        if !self.reference_target_is_supported(payload_type, visited)? {
                            return Ok(false);
                        }
                    }
                }
                Ok(true)
            }
            ValueType::I64
            | ValueType::F32
            | ValueType::F64
            | ValueType::Bool
            | ValueType::Str
            | ValueType::Unit
            | ValueType::Function(_)
            | ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::Weak(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_)
            | ValueType::RawPointer(_) => Ok(true),
        }
    }

    fn reference_element_is_supported(
        &mut self,
        element: ArrayElementType,
        visited: &mut crate::collections::HashSet<ValueType>,
    ) -> Result<bool, Diagnostic> {
        self.reference_target_is_supported(ValueType::from(element), visited)
    }

    pub(super) fn function_type(
        &mut self,
        params: Vec<ValueType>,
        return_type: ValueType,
    ) -> ValueType {
        let shape = FunctionShape {
            params,
            return_type,
        };
        let index = if let Some(index) = self.function_shape_ids.get(&shape) {
            *index
        } else {
            let index = self.function_shapes.len();
            self.function_shapes.push(shape.clone());
            self.function_shape_ids.insert(shape, index);
            index
        };
        ValueType::Function(index)
    }

    pub(super) fn llvm_function_type(
        &self,
        function_id: usize,
    ) -> Result<FunctionType<'ctx>, Diagnostic> {
        let shape = &self.function_shapes[function_id];
        self.closure_function_type(&shape.params, shape.return_type)
    }

    pub(super) fn closure_function_type(
        &self,
        params: &[ValueType],
        ret: ValueType,
    ) -> Result<FunctionType<'ctx>, Diagnostic> {
        let mut closure_params = vec![self.context.ptr_type(AddressSpace::default()).into()];
        for ty in params {
            closure_params.push(
                self.llvm_type(*ty)
                    .ok_or("unit is not a valid parameter type")?
                    .into(),
            );
        }
        match self.llvm_type(ret) {
            Some(ret) => Ok(ret.fn_type(&closure_params, false)),
            None => Ok(self.context.void_type().fn_type(&closure_params, false)),
        }
    }

    /// Resolve the emitted function used by a call or a function value. Extern
    /// string results get their NULL-checking wrapper only when referenced, so
    /// an unused declaration does not create a link dependency.
    pub(super) fn call_target(&mut self, name: &str) -> Result<FunctionValue<'ctx>, Diagnostic> {
        self.ensure_builtin(name)?;
        if self.async_native_functions.contains_key(name)
            && self
                .module
                .get_function(&format!("vaca.native.call.{name}"))
                .is_none()
        {
            self.emit_async_native_stub(name)?;
        }
        if self.extern_string_functions.contains_key(name)
            && !self.c_string_wrappers.contains_key(name)
        {
            self.emit_c_string_wrapper(name)?;
        }
        self.functions
            .get(name)
            .copied()
            .ok_or_else(|| Diagnostic::new(format!("missing function `{name}` in code generation")))
    }

    /// Return the closure-ABI adapter for `name`, creating it on first use.
    /// Eager adapters for extern declarations would reference the C symbol even
    /// when the Vaca program never mentions the declaration.
    pub(super) fn function_adapter(
        &mut self,
        name: &str,
    ) -> Result<FunctionValue<'ctx>, Diagnostic> {
        if let Some(adapter) = self.function_adapters.get(name) {
            return Ok(*adapter);
        }
        let target = self.call_target(name)?;
        let (params, ret) = self.signatures.get(name).cloned().ok_or_else(|| {
            Diagnostic::new(format!("missing signature for `{name}` in code generation"))
        })?;
        let adapter_name = format!("vaca.adapter.{}", self.next_adapter_id);
        self.next_adapter_id += 1;
        let adapter = self.module.add_function(
            &adapter_name,
            self.closure_function_type(&params, ret)?,
            Some(Linkage::Internal),
        );
        let saved = self.builder.get_insert_block();
        let entry = self.context.append_basic_block(adapter, "entry");
        self.builder.position_at_end(entry);
        let mut arguments = Vec::with_capacity(params.len());
        for (param_index, _) in params.iter().enumerate() {
            arguments.push(
                adapter
                    .get_nth_param(param_index as u32 + 1)
                    .ok_or("adapter parameter missing")?
                    .into(),
            );
        }
        let _environment = adapter
            .get_nth_param(0)
            .ok_or("adapter environment parameter missing")?
            .into_pointer_value();
        let call = self
            .builder
            .build_call(target, &arguments, "adapter.call")
            .map_err(|error| error.to_string())?;
        let value = call.try_as_basic_value().basic();
        if ret == ValueType::Unit {
            self.builder
                .build_return(None)
                .map_err(|error| error.to_string())?;
        } else {
            self.builder
                .build_return(Some(&value.ok_or("adapter call returned void")?))
                .map_err(|error| error.to_string())?;
        }
        if let Some(saved) = saved {
            self.builder.position_at_end(saved);
        }
        self.function_adapters.insert(name.to_owned(), adapter);
        Ok(adapter)
    }

    pub(super) fn closure_environment_type(
        &self,
        captures: &[CaptureLayout],
    ) -> Result<StructType<'ctx>, Diagnostic> {
        let fields = captures
            .iter()
            .map(|capture| {
                self.llvm_type(capture.ty)
                    .unwrap_or_else(|| self.context.i8_type().as_basic_type_enum())
            })
            .collect::<Vec<_>>();
        Ok(self.context.struct_type(&fields, false))
    }

    pub(super) fn make_closure(
        &mut self,
        code: PointerValue<'ctx>,
        environment: PointerValue<'ctx>,
        function_type: ValueType,
    ) -> Result<TypedValue<'ctx>, Diagnostic> {
        let ValueType::Function(_) = function_type else {
            return Err("internal error: closure requires a function type".into());
        };
        let mut result = self
            .llvm_type(function_type)
            .ok_or("function has no LLVM type")?
            .into_struct_type()
            .const_zero()
            .as_basic_value_enum();
        result = self
            .builder
            .build_insert_value(result.into_struct_value(), code, 0, "closure.code")
            .map_err(|error| error.to_string())?
            .as_basic_value_enum();
        result = self
            .builder
            .build_insert_value(result.into_struct_value(), environment, 1, "closure.env")
            .map_err(|error| error.to_string())?
            .as_basic_value_enum();
        Ok(TypedValue {
            value: Some(result),
            ty: function_type,
        })
    }

    pub(super) fn llvm_array_type(&self, index: usize) -> Option<inkwell::types::ArrayType<'ctx>> {
        let shape = self.array_shapes[index];
        Some(
            self.llvm_element_type(shape.element)?
                .array_type(shape.length),
        )
    }

    pub(super) fn llvm_element_type(
        &self,
        element: ArrayElementType,
    ) -> Option<BasicTypeEnum<'ctx>> {
        match element {
            ArrayElementType::Reference(_) | ArrayElementType::MutableReference(_) => {
                Some(self.context.ptr_type(AddressSpace::default()).into())
            }
            ArrayElementType::Array(index) => Some(self.llvm_array_type(index)?.into()),
            _ => self.llvm_type(ValueType::from(element)),
        }
    }

    pub(super) fn declare_enums(&mut self, program: &Program) -> Result<(), Diagnostic> {
        self.enums = program.enums.clone();
        for (index, declaration) in program.enums.iter().enumerate() {
            self.enum_visibility.insert(
                declaration.name.clone(),
                (declaration.module.clone(), declaration.is_public),
            );
            if self
                .enum_ids
                .insert(declaration.name.clone(), index)
                .is_some()
            {
                return Err(Diagnostic::at(
                    declaration.span.into(),
                    format!("enum `{}` is defined more than once", declaration.name),
                ));
            }
            self.enum_types.push(
                self.context
                    .opaque_struct_type(&format!("vaca.enum.{}", declaration.name)),
            );
            self.enum_payload_types.push(Vec::new());
            self.enum_visibility.insert(
                declaration.name.clone(),
                (declaration.module.clone(), declaration.is_public),
            );
        }
        Ok(())
    }

    pub(super) fn define_enums(&mut self) -> Result<(), Diagnostic> {
        for enum_id in 0..self.enums.len() {
            let declaration = self.enums[enum_id].clone();
            let mut fields: Vec<BasicTypeEnum<'ctx>> = vec![self.context.i32_type().into()];
            let mut payload_types = Vec::with_capacity(declaration.variants.len());
            for variant in &declaration.variants {
                let mut payload_fields = Vec::with_capacity(variant.payload.len());
                for ty in &variant.payload {
                    let value_type = self.resolve_type(ty, variant.span)?;
                    if value_type == ValueType::Unit {
                        payload_fields.push(self.context.struct_type(&[], false).into());
                        continue;
                    }
                    payload_fields.push(
                        self.llvm_type(value_type)
                            .ok_or("enum payload has no LLVM type")?,
                    );
                }
                let payload_type = self.context.struct_type(&payload_fields, false);
                fields.push(payload_type.into());
                payload_types.push(payload_type);
            }
            if !self.enum_types[enum_id].set_body(&fields, false) {
                return Err(Diagnostic::at(
                    declaration.span.into(),
                    format!("enum `{}` was already defined", declaration.name),
                ));
            }
            self.enum_payload_types[enum_id] = payload_types;
        }
        Ok(())
    }

    pub(super) fn declare_structs(&mut self, program: &Program) -> Result<(), Diagnostic> {
        self.structs = program.structs.clone();
        for (index, declaration) in program.structs.iter().enumerate() {
            if self.enum_ids.contains_key(&declaration.name)
                || self
                    .struct_ids
                    .insert(declaration.name.clone(), index)
                    .is_some()
            {
                return Err(Diagnostic::at(
                    declaration.span.into(),
                    format!("type `{}` is defined more than once", declaration.name),
                ));
            }
            self.struct_types.push(
                self.context
                    .opaque_struct_type(&format!("vaca.struct.{}", declaration.name)),
            );
            self.struct_visibility.insert(
                declaration.name.clone(),
                (declaration.module.clone(), declaration.is_public),
            );
        }
        for declaration in &self.structs {
            self.module_context = declaration.module.clone();
            for field in &declaration.fields {
                match &field.ty {
                    Type::I64
                    | Type::Bool
                    | Type::Str
                    | Type::Array(_, _)
                    | Type::Vector(_)
                    | Type::Reference(_, _)
                    | Type::MutableReference(_, _)
                    | Type::Weak(_)
                    | Type::Future(_)
                    | Type::NativeTask(_)
                    | Type::RawPointer(_, _) => {}
                    Type::Tuple(_) => {}
                    Type::F32 | Type::F64 => {}
                    Type::Function(_, _) => {}
                    Type::Named(name) if self.struct_ids.contains_key(name) => {}
                    Type::Named(name) if self.enum_ids.contains_key(name) => {}
                    Type::Named(name) => {
                        return Err(Diagnostic::at(
                            field.span.into(),
                            format!("unknown type `{name}`"),
                        ));
                    }
                    Type::Applied(name, arguments)
                        if arguments
                            .iter()
                            .all(|argument| matches!(argument, Type::Lifetime(_)))
                            && (self.struct_ids.contains_key(name)
                                || self.enum_ids.contains_key(name)) => {}
                    Type::Applied(name, arguments)
                        if arguments
                            .iter()
                            .all(|argument| matches!(argument, Type::Lifetime(_))) =>
                    {
                        return Err(Diagnostic::at(
                            field.span.into(),
                            format!("unknown type `{name}`"),
                        ));
                    }
                    Type::Unit => {
                        return Err(Diagnostic::at(
                            field.span.into(),
                            "struct fields cannot have type `unit`".to_string(),
                        ));
                    }
                    Type::SelfType => {
                        return Err(Diagnostic::at(
                            field.span.into(),
                            "unresolved `Self` type reached code generation".to_string(),
                        ));
                    }
                    Type::Lifetime(_) => {
                        return Err(Diagnostic::at(
                            field.span.into(),
                            "lifetime argument used as a type".to_string(),
                        ));
                    }
                    Type::Applied(name, _) => {
                        return Err(Diagnostic::at(
                            field.span.into(),
                            format!("generic type `{name}` was not specialized"),
                        ));
                    }
                    Type::Parameter(name) => {
                        return Err(Diagnostic::at(
                            field.span.into(),
                            format!("generic parameter `{name}` was not specialized"),
                        ));
                    }
                }
            }
        }
        crate::aggregate_validation::validate_aggregate_cycles(&self.enums, &self.structs)?;
        for declaration in program.structs.iter() {
            self.module_context = declaration.module.clone();
            self.module_context = declaration.module.clone();
            let mut field_types = Vec::with_capacity(declaration.fields.len());
            let mut names = crate::collections::HashSet::default();
            for field in &declaration.fields {
                if !names.insert(field.name.as_str()) {
                    return Err(Diagnostic::at(
                        field.span.into(),
                        format!("struct field `{}` is defined more than once", field.name),
                    ));
                }
                let ty = self.resolve_type(&field.ty, field.span)?;
                let llvm_type = self.llvm_type(ty).ok_or("struct field has no LLVM type")?;
                field_types.push(llvm_type);
            }
            if !self.struct_types[self.struct_ids[&declaration.name]].set_body(&field_types, false)
            {
                return Err(Diagnostic::at(
                    declaration.span.into(),
                    format!("struct `{}` was already defined", declaration.name),
                ));
            }
        }
        Ok(())
    }

    /// Whether `ty` can hand out a reference of `kind` named `lifetime`, as a
    /// mirror of the sema origin walk.
    ///
    /// `behind_reference` records that `ty` was reached by reading through a
    /// reference parameter. A shared reference read out of such a pointee keeps
    /// its own declared lifetime, and reference pointees keep being walked, so a
    /// shared reference stored further in is reached too. A mutable reference
    /// behind a borrow contributes nothing of its own: it cannot be copied out
    /// of borrowed content, only reborrowed within the enclosing borrow.
    fn type_has_reference_lifetime(
        &self,
        ty: &Type,
        lifetime: &str,
        kind: ReferenceKind,
        substitutions: &crate::collections::HashMap<String, String>,
        visited: &mut crate::collections::HashSet<(ValueType, Vec<(String, String)>)>,
        behind_reference: bool,
    ) -> bool {
        let matches = |found: &str| {
            substitutions
                .get(found)
                .map(String::as_str)
                .unwrap_or(found)
                == lifetime
        };
        match ty {
            Type::Reference(element, found) => {
                let declared =
                    kind == ReferenceKind::Shared && found.as_deref().is_some_and(matches);
                declared
                    || (behind_reference
                        && self.type_has_reference_lifetime(
                            element,
                            lifetime,
                            kind,
                            substitutions,
                            visited,
                            behind_reference,
                        ))
            }
            Type::MutableReference(element, _) if behind_reference => self
                .type_has_reference_lifetime(
                    element,
                    lifetime,
                    kind,
                    substitutions,
                    visited,
                    behind_reference,
                ),
            Type::MutableReference(_, found) => {
                kind == ReferenceKind::Mutable && found.as_deref().is_some_and(matches)
            }
            Type::Tuple(elements) => elements.iter().any(|element| {
                self.type_has_reference_lifetime(
                    element,
                    lifetime,
                    kind,
                    substitutions,
                    visited,
                    behind_reference,
                )
            }),
            Type::Array(element, _) | Type::Vector(element) | Type::Weak(element) => self
                .type_has_reference_lifetime(
                    element,
                    lifetime,
                    kind,
                    substitutions,
                    visited,
                    behind_reference,
                ),
            Type::Named(name) | Type::Applied(name, _) => {
                let aggregate = self
                    .struct_ids
                    .get(name)
                    .copied()
                    .map(ValueType::Struct)
                    .or_else(|| self.enum_ids.get(name).copied().map(ValueType::Enum));
                let Some(aggregate) = aggregate else {
                    return false;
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
                            Type::Lifetime(found) => Some(
                                substitutions
                                    .get(found)
                                    .cloned()
                                    .unwrap_or_else(|| found.clone()),
                            ),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let field_substitutions: crate::collections::HashMap<String, String> =
                    lifetime_params.into_iter().zip(use_site).collect();
                let mut visited_key: Vec<(String, String)> = field_substitutions
                    .iter()
                    .map(|(declared, used)| (declared.clone(), used.clone()))
                    .collect();
                visited_key.sort();
                if !visited.insert((aggregate, visited_key)) {
                    return false;
                }
                match aggregate {
                    ValueType::Struct(index) => self.structs[index].fields.iter().any(|field| {
                        self.type_has_reference_lifetime(
                            &field.ty,
                            lifetime,
                            kind,
                            &field_substitutions,
                            visited,
                            behind_reference,
                        )
                    }),
                    ValueType::Enum(index) => self.enums[index].variants.iter().any(|variant| {
                        variant.payload.iter().any(|payload| {
                            self.type_has_reference_lifetime(
                                payload,
                                lifetime,
                                kind,
                                &field_substitutions,
                                visited,
                                behind_reference,
                            )
                        })
                    }),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    pub(super) fn declare_functions(&mut self, program: &Program) -> Result<(), Diagnostic> {
        let mut saw_main = false;
        let mut c_symbols = crate::collections::HashMap::<String, Span>::default();
        for function in &program.functions {
            self.module_context = function.module.clone();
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
                    | "realloc"
                    | "vaca_vec_new"
                    | "vaca_vec_push"
            ) || is_std_intrinsic(&function.name)
                || function.name.starts_with("vaca_gc_")
                || function.name.starts_with("vaca_thread_")
                || function.name.starts_with("vaca_std_")
                || function.name.starts_with("vaca_task_")
                || function.name.starts_with("vaca_native_job_")
            {
                return Err(Diagnostic::at(
                    function.span.into(),
                    format!("`{}` is a reserved compiler/runtime name", function.name),
                ));
            }
            if self.signatures.contains_key(&function.name) {
                return Err(Diagnostic::at(
                    function.span.into(),
                    format!("function `{}` is defined more than once", function.name),
                ));
            }
            let mut names = crate::collections::HashSet::default();
            for param in &function.params {
                if param.ty == Type::Unit {
                    return Err(Diagnostic::at(
                        param.span.into(),
                        "parameters cannot have type `unit`".to_string(),
                    ));
                }
                if !names.insert(param.name.as_str()) {
                    return Err(Diagnostic::at(
                        param.span.into(),
                        format!("duplicate parameter `{}`", param.name),
                    ));
                }
            }
            let params: Vec<ValueType> = function
                .params
                .iter()
                .map(|p| self.resolve_type(&p.ty, p.span))
                .collect::<Result<_, _>>()?;
            let body_ret: ValueType = self.resolve_type(&function.return_type, function.span)?;
            let ret = if function.is_async {
                self.future_type(body_ret)
            } else {
                body_ret
            };
            if let Some(return_kind) = codegen_reference_kind(body_ret) {
                let lifetime =
                    codegen_reference_lifetime(&function.return_type).ok_or_else(|| {
                        Diagnostic::at(
                            function.span.into(),
                            "functions returning references must specify a named return lifetime",
                        )
                    })?;
                if !function.lifetime_params.contains(&lifetime)
                    || !function.params.iter().any(|param| {
                        let substitutions = crate::collections::HashMap::default();
                        // The parameter's own declared reference authorizes a
                        // return of its own borrow.
                        let own = self.type_has_reference_lifetime(
                            &param.ty,
                            &lifetime,
                            return_kind,
                            &substitutions,
                            &mut crate::collections::HashSet::default(),
                            false,
                        );
                        // A shared reference stored inside a reference
                        // parameter's pointee keeps its own declared lifetime,
                        // exactly as sema records it.
                        let pointee = match &param.ty {
                            Type::Reference(element, _) | Type::MutableReference(element, _) => {
                                self.type_has_reference_lifetime(
                                    element,
                                    &lifetime,
                                    return_kind,
                                    &substitutions,
                                    &mut crate::collections::HashSet::default(),
                                    true,
                                )
                            }
                            _ => false,
                        };
                        own || pointee
                    })
                {
                    return Err(Diagnostic::at(
                        function.span.into(),
                        format!(
                            "returned reference lifetime must be declared and appear on a {kind} parameter",
                            kind = match return_kind {
                                ReferenceKind::Shared => "shared-reference",
                                ReferenceKind::Mutable => "mutable-reference",
                            }
                        ),
                    ));
                }
            }
            let llvm_name = if function.name == "main" {
                "vaca_main"
            } else {
                &function.name
            };
            let llvm_fn =
                self.module
                    .add_function(llvm_name, self.llvm_fn_type(&params, ret)?, None);
            self.mark_not_builtin(llvm_fn)?;
            c_symbols.insert(llvm_name.to_owned(), function.span);
            self.functions.insert(function.name.clone(), llvm_fn);
            if function.is_async {
                let body = self.module.add_function(
                    &format!("vaca.async.body.{llvm_name}"),
                    self.llvm_fn_type(&params, body_ret)?,
                    Some(Linkage::Internal),
                );
                self.async_functions.insert(function.name.clone(), body);
            }
            self.signatures.insert(function.name.clone(), (params, ret));
            if function.name == "main" {
                if !function.params.is_empty() || ret != ValueType::I64 {
                    return Err(Diagnostic::at(
                        function.span.into(),
                        "entry point must have signature `fn main() -> i64`",
                    ));
                }
                saw_main = true;
            }
            self.function_visibility.insert(
                function.name.clone(),
                (function.module.clone(), function.is_public),
            );
        }
        for function in &program.extern_functions {
            self.module_context = function.module.clone();
            if function.link_name.starts_with("vaca_gc_")
                || function.link_name.starts_with("vaca_thread_")
                || function.link_name.starts_with("vaca_std_")
                || function.link_name.starts_with("vaca_task_")
                || function.link_name.starts_with("vaca_native_job_")
            {
                return Err(Diagnostic::at(
                    function.span.into(),
                    format!(
                        "C symbol `{}` conflicts with a reserved compiler/runtime symbol",
                        function.link_name
                    ),
                ));
            }
            if function.is_async_native {
                if function.params.len() > 8
                    || function.params.iter().any(|param| {
                        !matches!(param.ty, Type::I64 | Type::F32 | Type::F64 | Type::Bool)
                    })
                    || !matches!(
                        function.return_type,
                        Type::I64 | Type::F32 | Type::F64 | Type::Bool | Type::Unit
                    )
                {
                    return Err(Diagnostic::at(
                        function.span.into(),
                        format!(
                            "unsupported async_native ABI type in extern function `{}`",
                            function.name
                        ),
                    ));
                }
            } else if function.params.iter().any(|param| {
                !matches!(
                    param.ty,
                    Type::I64 | Type::F32 | Type::F64 | Type::Str | Type::RawPointer(_, _)
                )
            }) || !matches!(
                function.return_type,
                Type::I64 | Type::F32 | Type::F64 | Type::Str | Type::RawPointer(_, _) | Type::Unit
            ) {
                return Err(Diagnostic::at(
                    function.span.into(),
                    format!(
                        "unsupported C ABI type in extern function `{}`",
                        function.name
                    ),
                ));
            }
            if let Some(previous) = c_symbols.get(&function.link_name) {
                return Err(Diagnostic::at(
                    function.span.into(),
                    format!(
                        "C symbol `{}` conflicts with another LLVM function declared at {}:{}:{}",
                        function.link_name,
                        previous
                            .file
                            .and_then(|source_id| program.sources.get(source_id))
                            .map(|source| source.path.as_str())
                            .unwrap_or("unknown source"),
                        previous.line,
                        previous.column
                    ),
                ));
            }
            if self.signatures.contains_key(&function.name) {
                return Err(Diagnostic::at(
                    function.span.into(),
                    format!("function `{}` is defined more than once", function.name),
                ));
            }
            let params = function
                .params
                .iter()
                .map(|param| self.resolve_type(&param.ty, param.span))
                .collect::<Result<Vec<_>, _>>()?;
            let result = self.resolve_type(&function.return_type, function.span)?;
            let ret = if function.is_async_native {
                self.native_task_type(result)
            } else {
                result
            };
            let unsupported_types = if function.is_async_native {
                params.iter().any(|ty| {
                    !matches!(
                        ty,
                        ValueType::I64 | ValueType::F32 | ValueType::F64 | ValueType::Bool
                    )
                }) || !matches!(
                    result,
                    ValueType::I64
                        | ValueType::F32
                        | ValueType::F64
                        | ValueType::Bool
                        | ValueType::Unit
                )
            } else {
                params.iter().any(|ty| {
                    !matches!(
                        ty,
                        ValueType::I64
                            | ValueType::F32
                            | ValueType::F64
                            | ValueType::Str
                            | ValueType::RawPointer(_)
                    )
                }) || !matches!(
                    result,
                    ValueType::I64
                        | ValueType::F32
                        | ValueType::F64
                        | ValueType::Str
                        | ValueType::RawPointer(_)
                        | ValueType::Unit
                )
            };
            if unsupported_types {
                return Err(Diagnostic::at(
                    function.span.into(),
                    format!(
                        "unsupported C ABI type in extern function `{}`",
                        function.name
                    ),
                ));
            }
            let external = if function.is_async_native {
                // The callback has a worker ABI rather than this source-level
                // signature. Emit the submission stub and C declaration only
                // when the declaration is actually called.
                None
            } else {
                let external = self.module.add_function(
                    &function.link_name,
                    self.llvm_fn_type(&params, ret)?,
                    None,
                );
                self.mark_not_builtin(external)?;
                Some(external)
            };
            if result == ValueType::Str {
                self.extern_string_functions
                    .insert(function.name.clone(), function.clone());
            }
            c_symbols.insert(function.link_name.clone(), function.span);
            if let Some(external) = external {
                self.functions.insert(function.name.clone(), external);
            }
            self.signatures.insert(function.name.clone(), (params, ret));
            self.function_visibility.insert(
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
                .map(|function| Diagnostic::at(function.span.into(), message))
                .unwrap_or_else(|| {
                    if program.sources.is_empty() {
                        Diagnostic::new(message)
                    } else {
                        Diagnostic::at(
                            crate::diagnostic::SourceSpan {
                                line: 1,
                                column: 1,
                                end_column: 1,
                                file: Some(0),
                            },
                            message,
                        )
                    }
                }));
        }
        self.signatures
            .insert("print_i64".into(), (vec![ValueType::I64], ValueType::Unit));
        self.signatures
            .insert("print_f64".into(), (vec![ValueType::F64], ValueType::Unit));
        self.signatures
            .insert("print_f32".into(), (vec![ValueType::F32], ValueType::Unit));
        for name in ["print", "println"] {
            self.signatures
                .insert(name.into(), (vec![ValueType::Str], ValueType::Unit));
        }
        self.signatures
            .insert("read_i64".into(), (vec![], ValueType::I64));
        for (name, params, result) in [
            ("__std_str_len", vec![ValueType::Str], ValueType::I64),
            (
                "__std_str_cmp",
                vec![ValueType::Str, ValueType::Str],
                ValueType::I64,
            ),
            (
                "__std_str_byte",
                vec![ValueType::Str, ValueType::I64, ValueType::I64],
                ValueType::I64,
            ),
            (
                "__std_str_slice",
                vec![ValueType::Str, ValueType::I64, ValueType::I64],
                ValueType::Str,
            ),
            (
                "__std_str_find",
                vec![ValueType::Str, ValueType::Str, ValueType::I64],
                ValueType::I64,
            ),
            ("__std_i64_to_str", vec![ValueType::I64], ValueType::Str),
        ] {
            self.signatures.insert(name.into(), (params, result));
        }
        Ok(())
    }
}

impl<'ctx> Codegen<'ctx> {
    pub(super) fn record_program_symbols(&mut self, program: &Program) {
        for function in &program.functions {
            self.function_symbols
                .entry(function.name.clone())
                .or_insert(function.span);
        }
        for function in &program.extern_functions {
            self.extern_symbols
                .entry(function.link_name.clone())
                .or_insert(function.span);
        }
    }

    /// Compiler-owned definitions use internal linkage so LLVM can inline and
    /// remove them without assuming an external ABI. User functions and both
    /// entry-point wrappers stay external because native code can enter them by
    /// symbol. Bodyless declarations name runtime C and libc functions and must
    /// remain externally resolvable.
    fn internalize_compiler_functions(&self, program: &Program) {
        let exported = external_function_symbols(program);
        for function in self.module.get_functions() {
            if function.count_basic_blocks() == 0 {
                continue;
            }
            let Ok(name) = function.get_name().to_str() else {
                continue;
            };
            if exported.contains(name) {
                continue;
            }
            match function.get_linkage() {
                Linkage::Internal | Linkage::Private => {}
                _ => function.set_linkage(Linkage::Internal),
            }
        }
    }
}

fn external_function_symbols(program: &Program) -> HashSet<String> {
    let mut exported = crate::collections::set_from(["main".to_owned(), "vaca_main".to_owned()]);
    for function in &program.functions {
        if !is_std_module(&function.module) {
            let symbol = if function.name == "main" {
                "vaca_main"
            } else {
                function.name.as_str()
            };
            exported.insert(symbol.to_owned());
        }
    }
    exported
}

fn codegen_reference_lifetime(ty: &Type) -> Option<String> {
    match ty {
        Type::Reference(_, lifetime) | Type::MutableReference(_, lifetime) => lifetime.clone(),
        _ => None,
    }
}

fn codegen_reference_kind(ty: ValueType) -> Option<ReferenceKind> {
    match ty {
        ValueType::Reference(_) => Some(ReferenceKind::Shared),
        ValueType::MutableReference(_) => Some(ReferenceKind::Mutable),
        _ => None,
    }
}
