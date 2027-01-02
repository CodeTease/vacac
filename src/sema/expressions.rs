use super::borrows::ReferencePlaceAccess;
use super::declarations::{declared_reference_lifetime, reference_kind};
use super::nll::ConflictKind;
use super::types::ReferencedPlaceKind;
use super::*;

#[derive(Clone)]
struct FallbackBinding {
    sources: Vec<usize>,
    ty: Option<ValueType>,
    vector_site: Option<OriginSite>,
}

// Parameter indices occupy every real scheduling source. This final-pass-only
// sentinel lets the same loop transfer analysis carry a borrow of a local.
const LOOP_LOCAL_SCHEDULING_SOURCE: usize = usize::MAX;

impl Checker {
    /// Whether `name` is hidden from the module currently being checked.
    ///
    /// Compiler intrinsics live in the embedded standard library, whose
    /// modules may share them. User modules cannot enter the reserved `std`
    /// namespace, so this widening stays internal.
    fn function_is_private(&self, name: &str) -> bool {
        let Some((module, public)) = self.function_visibility.get(name) else {
            return false;
        };
        if *public || module == &self.module_context {
            return false;
        }
        let is_std_module = |module: &str| module == "std" || module.starts_with("std::");
        !(is_std_intrinsic(name) && is_std_module(&self.module_context) && is_std_module(module))
    }

    fn record_spawned_future(&mut self, argument: &Expr) {
        if self.collecting_effects {
            return;
        }
        let sites = self.expression_retained_vector_sites(argument);
        if !sites.is_empty() {
            self.spawned_future_vectors.push(sites);
        }
    }

    fn provenance_borrows_local(origin: &ReferenceProvenance) -> bool {
        origin.sources.iter().any(|source| {
            matches!(
                source,
                ReferenceSource::Borrowed {
                    place: BorrowPlace {
                        root: BorrowRoot::Local { .. },
                        ..
                    },
                    ..
                }
            )
        }) || origin
            .components
            .as_ref()
            .is_some_and(|components| components.values().any(Self::provenance_borrows_local))
    }

    fn reject_spawn_local_borrow(&mut self, argument: &Expr, span: Span) -> Result<(), Diagnostic> {
        // Capture and scheduling summaries are not final during effect
        // collection, so a provenance-based rejection here must not abort the
        // traversal before later scheduling edges are recorded. The final pass
        // still reports the error once summaries are complete.
        if self.collecting_effects {
            return Ok(());
        }
        let borrowed = self
            .reference_origin(argument)?
            .is_some_and(|origin| Self::provenance_borrows_local(&origin))
            || self
                .scheduling_expr_sources(argument)
                .contains(&LOOP_LOCAL_SCHEDULING_SOURCE);
        if borrowed {
            return Err(at(
                span,
                "`task::spawn` cannot schedule a future that borrows a local binding",
            ));
        }
        Ok(())
    }

    fn reject_thread_spawn_local_borrow(
        &mut self,
        argument: &Expr,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.collecting_effects {
            return Ok(());
        }
        let borrowed = self
            .reference_origin(argument)?
            .is_some_and(|origin| Self::provenance_borrows_local(&origin))
            || self
                .scheduling_expr_sources(argument)
                .contains(&LOOP_LOCAL_SCHEDULING_SOURCE);
        if borrowed {
            return Err(at(
                span,
                "`thread::spawn` cannot run a closure that borrows a local binding",
            ));
        }
        Ok(())
    }

    pub(super) fn extend_scheduling_sources(
        out: &mut Vec<usize>,
        sources: impl IntoIterator<Item = usize>,
    ) {
        for source in sources {
            if !out.contains(&source) {
                out.push(source);
            }
        }
    }

    fn extend_scheduling_evaluation_sources(out: &mut Vec<usize>, sources: &[usize]) {
        Self::extend_scheduling_sources(
            out,
            sources
                .iter()
                .copied()
                .filter(|source| *source != LOOP_LOCAL_SCHEDULING_SOURCE),
        );
    }

    fn scheduling_return_can_carry_local(&mut self, ty: ValueType) -> bool {
        self.type_has_references(ty).unwrap_or(true)
            || self.type_contains_function(ty).unwrap_or(true)
            || self.type_contains_future(ty).unwrap_or(true)
    }

    fn extend_call_loop_local_sources(
        &mut self,
        out: &mut Vec<usize>,
        return_type: ValueType,
        effect: &CaptureEffect,
        callee_sources: &[usize],
        arguments: &[Vec<usize>],
    ) {
        if self.collecting_effects || !self.scheduling_return_can_carry_local(return_type) {
            return;
        }
        if (effect.all || effect.environment)
            && callee_sources.contains(&LOOP_LOCAL_SCHEDULING_SOURCE)
        {
            out.push(LOOP_LOCAL_SCHEDULING_SOURCE);
            return;
        }
        if effect.all
            && arguments
                .iter()
                .any(|sources| sources.contains(&LOOP_LOCAL_SCHEDULING_SOURCE))
        {
            out.push(LOOP_LOCAL_SCHEDULING_SOURCE);
            return;
        }
        if effect.parameters.iter().any(|index| {
            arguments
                .get(*index)
                .is_some_and(|sources| sources.contains(&LOOP_LOCAL_SCHEDULING_SOURCE))
        }) {
            out.push(LOOP_LOCAL_SCHEDULING_SOURCE);
        }
    }

    pub(super) fn extend_scheduling_origins_at(
        &mut self,
        scope: usize,
        name: &str,
        sources: &[usize],
    ) {
        if sources.is_empty() {
            return;
        }
        let existing = self
            .scheduling_origins
            .entry((scope, name.to_owned()))
            .or_default();
        Self::extend_scheduling_sources(existing, sources.iter().copied());
    }

    fn extend_scheduling_destinations(
        &mut self,
        destinations: &[(usize, String)],
        sources: &[usize],
    ) {
        if sources.is_empty() {
            return;
        }
        for (scope, name) in destinations {
            self.extend_scheduling_origins_at(*scope, name, sources);
        }
    }

    fn scheduling_local_sources(&self, name: &str) -> Vec<usize> {
        let Some((scope, _)) = self.lookup_local_with_scope(name) else {
            return Vec::new();
        };
        self.scheduling_origins
            .get(&(scope, name.to_owned()))
            .cloned()
            .unwrap_or_default()
    }

    fn record_expression_scheduling_origin(&mut self, expr: &Expr) {
        if !self.collecting_effects {
            return;
        }
        let local_sources = match expr {
            Expr::Variable(name, ..) if self.lookup_local(name).is_some() => {
                Some(self.scheduling_local_sources(name))
            }
            Expr::Call { name, .. } if self.lookup_local(name).is_some() => {
                Some(self.scheduling_local_sources(name))
            }
            _ => None,
        };
        if let Some(sources) = local_sources {
            self.expression_scheduling_origins
                .insert(expr as *const Expr, sources);
        }
    }

    fn scheduling_type_can_carry(ty: ValueType) -> bool {
        !matches!(
            ty,
            ValueType::I64
                | ValueType::F32
                | ValueType::F64
                | ValueType::Bool
                | ValueType::Str
                | ValueType::Unit
        )
    }

    pub(super) fn function_reference_effect(
        &self,
        name: &str,
        signature: &Signature,
    ) -> CaptureEffect {
        if signature.is_async {
            CaptureEffect::all()
        } else {
            self.function_capture_effects
                .get(name)
                .cloned()
                .unwrap_or_else(CaptureEffect::all)
        }
    }

    fn collect_scheduling_expr_sources(&mut self, expr: &Expr, out: &mut Vec<usize>) {
        if let Some(&ty) = self.checked_expression_types.get(&(expr as *const Expr))
            && !Self::scheduling_type_can_carry(ty)
        {
            return;
        }
        match expr {
            Expr::Integer(..)
            | Expr::Float32(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::String(..)
            | Expr::Null { .. }
            | Expr::Unit(..) => {}
            Expr::Variable(name, ..) => {
                if let Some(sources) = self
                    .expression_scheduling_origins
                    .get(&(expr as *const Expr))
                {
                    Self::extend_scheduling_sources(out, sources.iter().copied());
                } else {
                    Self::extend_scheduling_sources(out, self.scheduling_local_sources(name));
                }
            }
            Expr::Tuple(values, _) | Expr::Array(values, _) => {
                for value in values {
                    self.collect_scheduling_expr_sources(value, out);
                }
            }
            Expr::Index { array, index, .. } => {
                self.collect_scheduling_expr_sources(array, out);
                self.collect_scheduling_expr_sources(index, out);
            }
            Expr::Field { value, .. }
            | Expr::Unary { value, .. }
            | Expr::Await { value, .. }
            | Expr::Try { value, .. } => self.collect_scheduling_expr_sources(value, out),
            Expr::Struct { fields, .. } => {
                for (_, value, _) in fields {
                    self.collect_scheduling_expr_sources(value, out);
                }
            }
            Expr::Binary { left, right, .. } => {
                self.collect_scheduling_expr_sources(left, out);
                self.collect_scheduling_expr_sources(right, out);
            }
            Expr::Call { name, args, .. } => {
                let local_sources = self
                    .expression_scheduling_origins
                    .get(&(expr as *const Expr))
                    .cloned()
                    .unwrap_or_else(|| self.scheduling_local_sources(name));
                Self::extend_scheduling_evaluation_sources(out, &local_sources);
                let arguments: Vec<Vec<usize>> = args
                    .iter()
                    .map(|argument| {
                        let mut sources = Vec::new();
                        self.collect_scheduling_expr_sources(argument, &mut sources);
                        Self::extend_scheduling_evaluation_sources(out, &sources);
                        sources
                    })
                    .collect();
                if let Some(ValueType::Function(id)) = self.lookup_local(name) {
                    if let Some(shape) = self.function_shapes.get(id) {
                        self.extend_call_loop_local_sources(
                            out,
                            shape.return_type,
                            &CaptureEffect::all(),
                            &local_sources,
                            &arguments,
                        );
                    }
                } else if let Some(target) = self.find_function_name(name)
                    && let Some(signature) = self.signatures.get(&target).cloned()
                {
                    let effect = if signature.is_async {
                        CaptureEffect::all()
                    } else {
                        self.function_reference_effect(&target, &signature)
                    };
                    self.extend_call_loop_local_sources(
                        out,
                        signature.return_type,
                        &effect,
                        &local_sources,
                        &arguments,
                    );
                } else if local_sources.contains(&LOOP_LOCAL_SCHEDULING_SOURCE)
                    || arguments
                        .iter()
                        .any(|sources| sources.contains(&LOOP_LOCAL_SCHEDULING_SOURCE))
                {
                    out.push(LOOP_LOCAL_SCHEDULING_SOURCE);
                }
            }
            Expr::TraitCall { args, .. } => {
                for argument in args {
                    self.collect_scheduling_expr_sources(argument, out);
                }
            }
            Expr::CallValue { callee, args, .. } => {
                let mut callee_sources = Vec::new();
                self.collect_scheduling_expr_sources(callee, &mut callee_sources);
                Self::extend_scheduling_evaluation_sources(out, &callee_sources);
                let arguments: Vec<Vec<usize>> = args
                    .iter()
                    .map(|argument| {
                        let mut sources = Vec::new();
                        self.collect_scheduling_expr_sources(argument, &mut sources);
                        Self::extend_scheduling_evaluation_sources(out, &sources);
                        sources
                    })
                    .collect();
                let return_type = self
                    .checked_expression_types
                    .get(&(callee.as_ref() as *const Expr))
                    .and_then(|ty| match ty {
                        ValueType::Function(id) => self.function_shapes.get(*id),
                        _ => None,
                    })
                    .map(|shape| shape.return_type);
                if let Some(return_type) = return_type {
                    self.extend_call_loop_local_sources(
                        out,
                        return_type,
                        &CaptureEffect::all(),
                        &callee_sources,
                        &arguments,
                    );
                } else if callee_sources.contains(&LOOP_LOCAL_SCHEDULING_SOURCE)
                    || arguments
                        .iter()
                        .any(|sources| sources.contains(&LOOP_LOCAL_SCHEDULING_SOURCE))
                {
                    out.push(LOOP_LOCAL_SCHEDULING_SOURCE);
                }
            }
            Expr::Lambda { span, .. } => {
                let Some(captures) = self
                    .lambda_captures
                    .get(&LambdaKey::new(&self.current_function_owner, *span))
                else {
                    return;
                };
                for capture in captures {
                    let can_carry = self
                        .scopes
                        .get(capture.scope_index)
                        .and_then(|scope| scope.get(&capture.name))
                        .is_some_and(|ty| Self::scheduling_type_can_carry(*ty));
                    if !can_carry {
                        continue;
                    }
                    if let Some(sources) = self
                        .scheduling_origins
                        .get(&(capture.scope_index, capture.name.clone()))
                    {
                        Self::extend_scheduling_sources(out, sources.iter().copied());
                    }
                }
            }
            Expr::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.collect_scheduling_expr_sources(condition, out);
                self.collect_scheduling_block_sources(then_block, out);
                self.collect_scheduling_block_sources(else_block, out);
            }
            Expr::Match { value, arms, .. } => {
                self.collect_scheduling_expr_sources(value, out);
                for arm in arms {
                    self.collect_scheduling_block_sources(&arm.body, out);
                }
            }
            Expr::Loop { body, .. } => self.collect_scheduling_block_sources(body, out),
            Expr::Variant { payload, .. } => {
                for value in payload.iter().flatten() {
                    self.collect_scheduling_expr_sources(value, out);
                }
            }
        }
    }

    fn collect_scheduling_block_sources(&mut self, block: &Block, out: &mut Vec<usize>) {
        for statement in &block.statements {
            match statement {
                Stmt::Let { value, .. }
                | Stmt::Assign { value, .. }
                | Stmt::AssignPlace { value, .. }
                | Stmt::Expr(value) => self.collect_scheduling_expr_sources(value, out),
                Stmt::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.collect_scheduling_expr_sources(condition, out);
                    self.collect_scheduling_block_sources(then_block, out);
                    if let Some(block) = else_block {
                        self.collect_scheduling_block_sources(block, out);
                    }
                }
                Stmt::While { condition, body } => {
                    self.collect_scheduling_expr_sources(condition, out);
                    self.collect_scheduling_block_sources(body, out);
                }
                Stmt::For {
                    start, end, body, ..
                } => {
                    self.collect_scheduling_expr_sources(start, out);
                    self.collect_scheduling_expr_sources(end, out);
                    self.collect_scheduling_block_sources(body, out);
                }
                Stmt::ForArray { array, body, .. } => {
                    self.collect_scheduling_expr_sources(array, out);
                    self.collect_scheduling_block_sources(body, out);
                }
                Stmt::Break { value, .. } | Stmt::Return { value, .. } => {
                    if let Some(value) = value {
                        self.collect_scheduling_expr_sources(value, out);
                    }
                }
                Stmt::Continue { .. } => {}
            }
        }
        if let Some(tail) = &block.tail {
            self.collect_scheduling_expr_sources(tail, out);
        }
    }

    pub(super) fn scheduling_expr_sources(&mut self, expr: &Expr) -> Vec<usize> {
        let mut sources = Vec::new();
        self.collect_scheduling_expr_sources(expr, &mut sources);
        sources
    }

    fn record_scheduling_call(&mut self, target: &str, args: &[Expr]) {
        if !self.collecting_effects {
            return;
        }
        let arguments = args
            .iter()
            .map(|argument| self.scheduling_expr_sources(argument))
            .collect();
        let argument_retained_vectors = args
            .iter()
            .map(|argument| self.expression_retained_vector_sites(argument))
            .collect();
        self.push_scheduling_call_with_vectors(target, arguments, argument_retained_vectors);
    }

    fn expression_retained_vector_sites(&mut self, expr: &Expr) -> Vec<OriginSite> {
        self.reference_origin(expr)
            .ok()
            .flatten()
            .map(|origin| origin.retained_vector_sites())
            .unwrap_or_default()
    }

    fn push_scheduling_call(&mut self, target: &str, arguments: Vec<Vec<usize>>) {
        let argument_retained_vectors = vec![Vec::new(); arguments.len()];
        self.push_scheduling_call_with_vectors(target, arguments, argument_retained_vectors);
    }

    fn push_scheduling_call_with_vectors(
        &mut self,
        target: &str,
        arguments: Vec<Vec<usize>>,
        argument_retained_vectors: Vec<Vec<OriginSite>>,
    ) {
        if self.scheduling_prepass {
            return;
        }
        self.function_scheduling_calls
            .entry(self.current_function_owner.clone())
            .or_default()
            .push(SchedulingCall {
                target: target.to_owned(),
                arguments,
                argument_retained_vectors,
            });
    }

    fn fallback_lookup_binding(
        scopes: &[HashMap<String, FallbackBinding>],
        name: &str,
    ) -> Option<FallbackBinding> {
        scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    fn fallback_lookup_binding_index(
        scopes: &[HashMap<String, FallbackBinding>],
        name: &str,
    ) -> Option<(usize, String)> {
        scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, scope)| scope.contains_key(name).then(|| (index, name.to_owned())))
    }

    fn fallback_expr_vector_site(
        expr: &Expr,
        scopes: &[HashMap<String, FallbackBinding>],
    ) -> Option<OriginSite> {
        match expr {
            Expr::Call {
                name, args, span, ..
            } if name == "vec_new" && args.is_empty() => Some((span.file, span.line, span.column)),
            Expr::Call { name, args, .. }
                if name == "weak_new"
                    && args.len() == 1
                    && Self::fallback_lookup_binding(scopes, name).is_none() =>
            {
                Self::fallback_expr_vector_site(&args[0], scopes)
            }
            Expr::Variable(name, ..) => {
                Self::fallback_lookup_binding(scopes, name).and_then(|binding| binding.vector_site)
            }
            _ => None,
        }
    }

    fn fallback_extend_aliases(
        scopes: &mut [HashMap<String, FallbackBinding>],
        root: &str,
        site: Option<OriginSite>,
        root_type: Option<ValueType>,
        sources: &[usize],
    ) {
        if sources.is_empty() {
            return;
        }
        for scope in scopes.iter_mut() {
            for (name, binding) in scope.iter_mut() {
                if name == root {
                    continue;
                }
                let shares_storage = match (site, binding.vector_site) {
                    (Some(site), Some(other)) => site == other,
                    (None, _) => {
                        matches!(root_type, Some(ValueType::Vector(_))) && binding.ty == root_type
                    }
                    _ => false,
                };
                if shares_storage {
                    Self::extend_scheduling_sources(&mut binding.sources, sources.iter().copied());
                }
            }
        }
    }

    fn fallback_extend_binding(
        scopes: &mut [HashMap<String, FallbackBinding>],
        name: &str,
        sources: &[usize],
    ) -> Option<Vec<usize>> {
        let (scope_index, binding_name) = Self::fallback_lookup_binding_index(scopes, name)?;
        let binding = scopes[scope_index].get_mut(&binding_name)?;
        let previous = binding.sources.clone();
        Self::extend_scheduling_sources(&mut binding.sources, sources.iter().copied());
        Some(previous)
    }

    fn fallback_binding_keys(scopes: &[HashMap<String, FallbackBinding>]) -> Vec<(usize, String)> {
        scopes
            .iter()
            .enumerate()
            .flat_map(|(scope_index, scope)| {
                scope.keys().map(move |name| (scope_index, name.clone()))
            })
            .collect()
    }

    fn fallback_bindings_changed(
        scopes: &[HashMap<String, FallbackBinding>],
        keys: &[(usize, String)],
        before: &[Vec<usize>],
    ) -> bool {
        keys.iter().enumerate().any(|(index, (scope_index, name))| {
            scopes
                .get(*scope_index)
                .and_then(|scope| scope.get(name))
                .map(|binding| &binding.sources)
                != Some(&before[index])
        })
    }

    fn fallback_binding_sources(
        scopes: &[HashMap<String, FallbackBinding>],
        keys: &[(usize, String)],
    ) -> Vec<Vec<usize>> {
        keys.iter()
            .map(|(scope_index, name)| {
                scopes
                    .get(*scope_index)
                    .and_then(|scope| scope.get(name))
                    .map(|binding| binding.sources.clone())
                    .unwrap_or_default()
            })
            .collect()
    }

    /// Run a fallback loop body repeatedly without recording calls until the
    /// scheduling sources of every enclosing binding stop growing.
    fn converge_fallback_block_silent(
        &mut self,
        body: &Block,
        scopes: &mut Vec<HashMap<String, FallbackBinding>>,
    ) {
        let keys = Self::fallback_binding_keys(scopes);
        let saved_prepass = self.scheduling_prepass;
        self.scheduling_prepass = true;
        loop {
            let before = Self::fallback_binding_sources(scopes, &keys);
            let mut ignored = Vec::new();
            self.collect_fallback_block(body, scopes, &mut ignored);
            if !Self::fallback_bindings_changed(scopes, &keys, &before) {
                break;
            }
        }
        self.scheduling_prepass = saved_prepass;
    }

    /// Converge a nested loop and emit its outgoing sources and call edges in
    /// the same final traversal instead of walking a stable body twice.
    fn collect_fallback_loop(
        &mut self,
        body: &Block,
        scopes: &mut Vec<HashMap<String, FallbackBinding>>,
        out: &mut Vec<usize>,
    ) {
        let keys = Self::fallback_binding_keys(scopes);
        let owner = self.current_function_owner.clone();
        let call_count = self
            .function_scheduling_calls
            .get(&owner)
            .map_or(0, Vec::len);
        loop {
            let before = Self::fallback_binding_sources(scopes, &keys);
            if let Some(calls) = self.function_scheduling_calls.get_mut(&owner) {
                calls.truncate(call_count);
            }
            self.collect_fallback_block(body, scopes, out);
            if !Self::fallback_bindings_changed(scopes, &keys, &before) {
                break;
            }
        }
    }

    /// Preseed enclosing bindings with the fixed point of assignments in a
    /// loop body before the normal semantic check records its call edges.
    pub(super) fn converge_loop_scheduling(&mut self, body: &Block) {
        if !self.collecting_effects && self.function_scheduling_effects.is_empty() {
            return;
        }
        let keys = self
            .scopes
            .iter()
            .enumerate()
            .flat_map(|(scope_index, scope)| {
                scope.keys().map(move |name| (scope_index, name.clone()))
            })
            .collect::<Vec<_>>();
        let mut scopes: Vec<HashMap<String, FallbackBinding>> = self
            .scopes
            .iter()
            .enumerate()
            .map(|(scope_index, scope)| {
                scope
                    .iter()
                    .map(|(name, ty)| {
                        let key = (scope_index, name.clone());
                        let reference_origin = self.reference_origins.get(&key);
                        let mut sources = self
                            .scheduling_origins
                            .get(&key)
                            .cloned()
                            .unwrap_or_default();
                        if !self.collecting_effects
                            && Self::scheduling_type_can_carry(*ty)
                            && reference_origin.is_some_and(Self::provenance_borrows_local)
                        {
                            sources.push(LOOP_LOCAL_SCHEDULING_SOURCE);
                        }
                        (
                            name.clone(),
                            FallbackBinding {
                                sources,
                                ty: Some(*ty),
                                vector_site: reference_origin.and_then(|origin| origin.vector_site),
                            },
                        )
                    })
                    .collect()
            })
            .collect();
        self.converge_fallback_block_silent(body, &mut scopes);
        for (scope_index, name) in keys {
            let Some(binding) = scopes.get(scope_index).and_then(|scope| scope.get(&name)) else {
                continue;
            };
            let sources = binding.sources.clone();
            self.extend_scheduling_origins_at(scope_index, &name, &sources);
        }
    }

    fn collect_fallback_pattern_bindings(pattern: &MatchPattern, out: &mut Vec<String>) {
        match pattern {
            MatchPattern::Wildcard
            | MatchPattern::Bool(_)
            | MatchPattern::I64(_)
            | MatchPattern::F32(_)
            | MatchPattern::F64(_) => {}
            MatchPattern::Binding(name) => out.push(name.clone()),
            MatchPattern::Tuple(patterns) | MatchPattern::Array(patterns) => {
                for pattern in patterns {
                    Self::collect_fallback_pattern_bindings(pattern, out);
                }
            }
            MatchPattern::Struct {
                fields, shorthand, ..
            } => {
                for ((field, pattern, _), shorthand) in fields.iter().zip(shorthand) {
                    if *shorthand {
                        out.push(field.clone());
                    } else {
                        Self::collect_fallback_pattern_bindings(pattern, out);
                    }
                }
            }
            MatchPattern::Variant { bindings, .. } => {
                if let Some(bindings) = bindings {
                    for binding in bindings {
                        Self::collect_fallback_pattern_bindings(binding, out);
                    }
                }
            }
            MatchPattern::ImportedVariant { bindings, .. } => {
                for binding in bindings {
                    Self::collect_fallback_pattern_bindings(binding, out);
                }
            }
        }
    }

    fn fallback_expr_type(
        &mut self,
        expr: &Expr,
        scopes: &[HashMap<String, FallbackBinding>],
    ) -> Option<ValueType> {
        if let Some(ty) = self.checked_expression_types.get(&(expr as *const Expr)) {
            return Some(*ty);
        }
        match expr {
            Expr::Integer(..) => Some(ValueType::I64),
            Expr::Float32(..) => Some(ValueType::F32),
            Expr::Float(..) => Some(ValueType::F64),
            Expr::Bool(..) => Some(ValueType::Bool),
            Expr::String(..) => Some(ValueType::Str),
            Expr::Unit(..) => Some(ValueType::Unit),
            Expr::Variable(name, ..) => {
                Self::fallback_lookup_binding(scopes, name).and_then(|binding| binding.ty)
            }
            Expr::Call { name, .. } => {
                if let Some(binding) = Self::fallback_lookup_binding(scopes, name) {
                    if let Some(ValueType::Function(id)) = binding.ty {
                        return self.function_shapes.get(id).map(|shape| shape.return_type);
                    }
                    return None;
                }
                if name == "__std_task_spawn" || name == "__std_task_block_on" {
                    return Some(ValueType::Unit);
                }
                self.find_function_name(name)
                    .and_then(|target| self.signatures.get(&target))
                    .map(|signature| signature.return_type)
            }
            Expr::CallValue { callee, .. } => match self.fallback_expr_type(callee, scopes)? {
                ValueType::Function(id) => {
                    self.function_shapes.get(id).map(|shape| shape.return_type)
                }
                _ => None,
            },
            Expr::Await { value, .. } => match self.fallback_expr_type(value, scopes)? {
                ValueType::Future(id) => self.future_types.get(id).copied(),
                _ => None,
            },
            Expr::Unary { value, .. } => self.fallback_expr_type(value, scopes),
            Expr::Field { value, name, .. } => {
                let ValueType::Struct(struct_id) = self.fallback_expr_type(value, scopes)? else {
                    return None;
                };
                let (field_type, field_span) = self
                    .structs
                    .get(struct_id)?
                    .fields
                    .iter()
                    .find(|field| field.name == *name)
                    .map(|field| (field.ty.clone(), field.span))?;
                self.resolve_type(&field_type, field_span).ok()
            }
            Expr::Index { array, .. } => match self.fallback_expr_type(array, scopes)? {
                ValueType::Array(id) => self
                    .array_shapes
                    .get(id)
                    .map(|shape| ValueType::from(shape.element)),
                ValueType::Vector(id) => self
                    .vector_shapes
                    .get(id)
                    .map(|shape| ValueType::from(shape.element)),
                _ => None,
            },
            _ => None,
        }
    }

    fn fallback_shape_for_type(&self, ty: ValueType) -> Option<FunctionShape> {
        match ty {
            ValueType::Function(id) => self.function_shapes.get(id).cloned(),
            _ => None,
        }
    }

    fn record_fallback_call_arguments(
        &mut self,
        shape: Option<&FunctionShape>,
        arguments: &[Vec<usize>],
    ) {
        let Some(shape) = shape else {
            return;
        };
        for (index, sources) in arguments.iter().enumerate() {
            let schedules = shape
                .params
                .get(index)
                .is_some_and(|parameter| self.type_contains_future(*parameter).unwrap_or(true));
            if schedules {
                self.push_scheduling_call("__std_task_spawn", vec![sources.clone()]);
            }
        }
    }

    /// Rebuild scheduling edges for a function whose body failed to check
    /// during effect collection. The partial semantic pass may have stopped
    /// before later calls, so walk the whole body syntactically instead; the
    /// original error is still reported by the final checking pass.
    pub(super) fn recollect_scheduling_after_body_error(&mut self, function: &Function) {
        self.function_scheduling_calls.remove(&function.name);
        let mut scopes = vec![HashMap::default()];
        for (index, param) in function.params.iter().enumerate() {
            let ty = self.resolve_type(&param.ty, param.span).ok();
            scopes[0].insert(
                param.name.clone(),
                FallbackBinding {
                    sources: vec![index],
                    ty,
                    vector_site: None,
                },
            );
        }
        let mut ignored = Vec::new();
        self.collect_fallback_block(&function.body, &mut scopes, &mut ignored);
    }

    fn collect_fallback_block(
        &mut self,
        block: &Block,
        scopes: &mut Vec<HashMap<String, FallbackBinding>>,
        out: &mut Vec<usize>,
    ) {
        scopes.push(HashMap::default());
        for statement in &block.statements {
            match statement {
                Stmt::Let {
                    pattern, ty, value, ..
                } => {
                    let mut sources = Vec::new();
                    self.collect_fallback_expr(value, scopes, &mut sources);
                    Self::extend_scheduling_sources(out, sources.iter().copied());
                    let binding_ty = match ty {
                        Some(ty) => self.resolve_type(ty, span_of_expr(value)).ok(),
                        None => self.fallback_expr_type(value, scopes),
                    };
                    let mut bindings = Vec::new();
                    Self::collect_fallback_pattern_bindings(pattern, &mut bindings);
                    let binding_ty = if bindings.len() == 1 {
                        binding_ty
                    } else {
                        None
                    };
                    let vector_site = Self::fallback_expr_vector_site(value, scopes);
                    for binding in bindings {
                        scopes.last_mut().unwrap().insert(
                            binding,
                            FallbackBinding {
                                sources: sources.clone(),
                                ty: binding_ty,
                                vector_site,
                            },
                        );
                    }
                }
                Stmt::Assign { name, value, .. } => {
                    let mut sources = Vec::new();
                    self.collect_fallback_expr(value, scopes, &mut sources);
                    let value_ty = self.fallback_expr_type(value, scopes);
                    let value_site = Self::fallback_expr_vector_site(value, scopes);
                    let mut updated = None;
                    for scope in scopes.iter_mut().rev() {
                        if let Some(existing) = scope.get_mut(name) {
                            let previous = existing.sources.clone();
                            Self::extend_scheduling_sources(&mut existing.sources, sources.clone());
                            if existing.ty.is_none() {
                                existing.ty = value_ty;
                            }
                            if existing.vector_site.is_none() {
                                existing.vector_site = value_site;
                            }
                            updated = Some((existing.vector_site, existing.ty, previous));
                            break;
                        }
                    }
                    if let Some((site, ty, previous)) = updated {
                        Self::extend_scheduling_sources(out, previous.iter().copied());
                        Self::fallback_extend_aliases(scopes, name, site, ty, &sources);
                    }
                }
                Stmt::AssignPlace { target, value, .. } => {
                    let mut ignored = Vec::new();
                    self.collect_fallback_expr(target, scopes, &mut ignored);
                    let mut sources = Vec::new();
                    self.collect_fallback_expr(value, scopes, &mut sources);
                    if let Some(name) = assignment_root(target) {
                        if let Some(previous) =
                            Self::fallback_extend_binding(scopes, name, &sources)
                        {
                            Self::extend_scheduling_sources(out, previous.iter().copied());
                        }
                        if let Some(binding) = Self::fallback_lookup_binding(scopes, name) {
                            let site = binding.vector_site;
                            let ty = binding.ty;
                            let root = name.to_owned();
                            Self::fallback_extend_aliases(scopes, &root, site, ty, &sources);
                        }
                    } else {
                        Self::extend_scheduling_sources(out, sources);
                    }
                }
                Stmt::Expr(value) => self.collect_fallback_expr(value, scopes, out),
                Stmt::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.collect_fallback_expr(condition, scopes, out);
                    self.collect_fallback_block(then_block, scopes, out);
                    if let Some(else_block) = else_block {
                        self.collect_fallback_block(else_block, scopes, out);
                    }
                }
                Stmt::While { condition, body } => {
                    self.collect_fallback_expr(condition, scopes, out);
                    self.collect_fallback_loop(body, scopes, out);
                }
                Stmt::For {
                    name,
                    start,
                    end,
                    body,
                } => {
                    self.collect_fallback_expr(start, scopes, out);
                    self.collect_fallback_expr(end, scopes, out);
                    let mut loop_scope = HashMap::default();
                    loop_scope.insert(
                        name.clone(),
                        FallbackBinding {
                            sources: Vec::new(),
                            ty: Some(ValueType::I64),
                            vector_site: None,
                        },
                    );
                    scopes.push(loop_scope);
                    self.collect_fallback_loop(body, scopes, out);
                    scopes.pop();
                }
                Stmt::ForArray {
                    name, array, body, ..
                } => {
                    let mut sources = Vec::new();
                    self.collect_fallback_expr(array, scopes, &mut sources);
                    Self::extend_scheduling_sources(out, sources.iter().copied());
                    let element_ty = match self.fallback_expr_type(array, scopes) {
                        Some(ValueType::Array(id)) => self
                            .array_shapes
                            .get(id)
                            .map(|shape| ValueType::from(shape.element)),
                        Some(ValueType::Vector(id)) => self
                            .vector_shapes
                            .get(id)
                            .map(|shape| ValueType::from(shape.element)),
                        _ => None,
                    };
                    let mut loop_scope = HashMap::default();
                    loop_scope.insert(
                        name.clone(),
                        FallbackBinding {
                            sources,
                            ty: element_ty,
                            vector_site: None,
                        },
                    );
                    scopes.push(loop_scope);
                    self.collect_fallback_loop(body, scopes, out);
                    scopes.pop();
                }
                Stmt::Break { value, .. } | Stmt::Return { value, .. } => {
                    if let Some(value) = value {
                        self.collect_fallback_expr(value, scopes, out);
                    }
                }
                Stmt::Continue { .. } => {}
            }
        }
        if let Some(tail) = &block.tail {
            self.collect_fallback_expr(tail, scopes, out);
        }
        scopes.pop();
    }

    fn collect_fallback_expr(
        &mut self,
        expr: &Expr,
        scopes: &mut Vec<HashMap<String, FallbackBinding>>,
        out: &mut Vec<usize>,
    ) {
        match expr {
            Expr::Integer(..)
            | Expr::Float32(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::String(..)
            | Expr::Null { .. }
            | Expr::Unit(..) => {}
            Expr::Variable(name, ..) => {
                if let Some(binding) = Self::fallback_lookup_binding(scopes, name) {
                    Self::extend_scheduling_sources(out, binding.sources);
                }
            }
            Expr::Tuple(values, _) | Expr::Array(values, _) => {
                for value in values {
                    self.collect_fallback_expr(value, scopes, out);
                }
            }
            Expr::Index { array, index, .. } => {
                self.collect_fallback_expr(array, scopes, out);
                self.collect_fallback_expr(index, scopes, out);
            }
            Expr::Unary {
                op: UnaryOp::Borrow | UnaryOp::BorrowMut,
                value,
                ..
            } => {
                if !self.collecting_effects
                    && Self::direct_local_place_root(value)
                        .and_then(|root| Self::fallback_lookup_binding(scopes, root))
                        .is_some()
                {
                    out.push(LOOP_LOCAL_SCHEDULING_SOURCE);
                }
                self.collect_fallback_expr(value, scopes, out);
            }
            Expr::Field { value, .. }
            | Expr::Unary { value, .. }
            | Expr::Await { value, .. }
            | Expr::Try { value, .. } => self.collect_fallback_expr(value, scopes, out),
            Expr::Struct { fields, .. } => {
                for (_, value, _) in fields {
                    self.collect_fallback_expr(value, scopes, out);
                }
            }
            Expr::Binary { left, right, .. } => {
                self.collect_fallback_expr(left, scopes, out);
                self.collect_fallback_expr(right, scopes, out);
            }
            Expr::Call { name, args, .. } => {
                let local_binding = Self::fallback_lookup_binding(scopes, name);
                let mut arguments = Vec::with_capacity(args.len());
                for argument in args {
                    let mut sources = Vec::new();
                    self.collect_fallback_expr(argument, scopes, &mut sources);
                    Self::extend_scheduling_evaluation_sources(out, &sources);
                    arguments.push(sources);
                }
                // Weak handles and upgrades retain their target/fallback
                // sources, unlike sources used only to evaluate an argument.
                if local_binding.is_none()
                    && ((name == "weak_new" && args.len() == 1)
                        || (name == "weak_get" && args.len() == 2))
                {
                    for sources in &arguments {
                        Self::extend_scheduling_sources(out, sources.iter().copied());
                    }
                }
                if local_binding.is_none()
                    && name == "vec_push"
                    && args.len() == 2
                    && let Some(root) = assignment_root(&args[0])
                {
                    if let Some(previous) =
                        Self::fallback_extend_binding(scopes, root, &arguments[1])
                    {
                        Self::extend_scheduling_sources(out, previous.iter().copied());
                    }
                    if let Some(binding) = Self::fallback_lookup_binding(scopes, root) {
                        let site = binding.vector_site;
                        let ty = binding.ty;
                        let root = root.to_owned();
                        Self::fallback_extend_aliases(scopes, &root, site, ty, &arguments[1]);
                    }
                }
                if let Some(binding) = local_binding {
                    Self::extend_scheduling_evaluation_sources(out, &binding.sources);
                    if let Some(shape) = binding.ty.and_then(|ty| self.fallback_shape_for_type(ty))
                    {
                        self.extend_call_loop_local_sources(
                            out,
                            shape.return_type,
                            &CaptureEffect::all(),
                            &binding.sources,
                            &arguments,
                        );
                        self.record_fallback_call_arguments(Some(&shape), &arguments);
                    }
                } else if name != "__std_task_block_on" {
                    if name == "__std_task_spawn" {
                        self.push_scheduling_call(name, arguments);
                    } else if let Some(target) = self.find_function_name(name) {
                        if let Some(signature) = self.signatures.get(&target).cloned() {
                            let effect = if signature.is_async {
                                CaptureEffect::all()
                            } else {
                                self.function_reference_effect(&target, &signature)
                            };
                            self.extend_call_loop_local_sources(
                                out,
                                signature.return_type,
                                &effect,
                                &[],
                                &arguments,
                            );
                        }
                        self.push_scheduling_call(&target, arguments);
                    }
                }
            }
            Expr::TraitCall { args, .. } => {
                for argument in args {
                    self.collect_fallback_expr(argument, scopes, out);
                }
            }
            Expr::CallValue { callee, args, .. } => {
                let mut callee_sources = Vec::new();
                self.collect_fallback_expr(callee, scopes, &mut callee_sources);
                Self::extend_scheduling_evaluation_sources(out, &callee_sources);
                let shape = self
                    .fallback_expr_type(callee, scopes)
                    .and_then(|ty| self.fallback_shape_for_type(ty));
                let mut arguments = Vec::with_capacity(args.len());
                for argument in args {
                    let mut sources = Vec::new();
                    self.collect_fallback_expr(argument, scopes, &mut sources);
                    Self::extend_scheduling_evaluation_sources(out, &sources);
                    arguments.push(sources);
                }
                if let Some(shape) = &shape {
                    self.extend_call_loop_local_sources(
                        out,
                        shape.return_type,
                        &CaptureEffect::all(),
                        &callee_sources,
                        &arguments,
                    );
                }
                self.record_fallback_call_arguments(shape.as_ref(), &arguments);
            }
            Expr::Lambda {
                params, body, span, ..
            } => {
                // A lambda value retains captured bindings, not its body's
                // result. Traverse the body separately to recover call edges.
                let captures = self
                    .lambda_captures
                    .get(&LambdaKey::new(&self.current_function_owner, *span))
                    .cloned();
                if let Some(captures) = &captures {
                    for capture in captures {
                        if let Some(binding) = scopes
                            .get(capture.scope_index)
                            .and_then(|scope| scope.get(&capture.name))
                        {
                            Self::extend_scheduling_sources(out, binding.sources.iter().copied());
                        }
                    }
                }
                let mut lambda_scope = HashMap::default();
                for param in params {
                    let ty = self.resolve_type(&param.ty, param.span).ok();
                    lambda_scope.insert(
                        param.name.clone(),
                        FallbackBinding {
                            sources: Vec::new(),
                            ty,
                            vector_site: None,
                        },
                    );
                }
                scopes.push(lambda_scope);
                let mut body_sources = Vec::new();
                self.collect_fallback_block(body, scopes, &mut body_sources);
                scopes.pop();
                if captures.is_none() {
                    Self::extend_scheduling_sources(out, body_sources);
                }
            }
            Expr::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.collect_fallback_expr(condition, scopes, out);
                self.collect_fallback_block(then_block, scopes, out);
                self.collect_fallback_block(else_block, scopes, out);
            }
            Expr::Match { value, arms, .. } => {
                let mut value_sources = Vec::new();
                self.collect_fallback_expr(value, scopes, &mut value_sources);
                Self::extend_scheduling_sources(out, value_sources.iter().copied());
                let value_site = Self::fallback_expr_vector_site(value, scopes);
                for arm in arms {
                    let mut arm_scope = HashMap::default();
                    let mut bindings = Vec::new();
                    Self::collect_fallback_pattern_bindings(&arm.pattern, &mut bindings);
                    for binding in bindings {
                        arm_scope.insert(
                            binding,
                            FallbackBinding {
                                sources: value_sources.clone(),
                                ty: None,
                                vector_site: value_site,
                            },
                        );
                    }
                    scopes.push(arm_scope);
                    self.collect_fallback_block(&arm.body, scopes, out);
                    scopes.pop();
                }
            }
            Expr::Loop { body, .. } => self.collect_fallback_loop(body, scopes, out),
            Expr::Variant { payload, .. } => {
                for value in payload.iter().flatten() {
                    self.collect_fallback_expr(value, scopes, out);
                }
            }
        }
    }

    fn validate_scheduling_call(
        &mut self,
        target: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(effect) = self.function_scheduling_effects.get(target).cloned() else {
            return Ok(());
        };
        for index in effect {
            if let Some(argument) = args.get(index) {
                self.reject_spawn_local_borrow(argument, span)?;
                self.record_spawned_future(argument);
            }
        }
        Ok(())
    }

    pub(super) fn finalize_scheduling_effects(&mut self) {
        let mut effects = HashMap::<String, Vec<usize>>::default();
        effects.insert("__std_task_spawn".to_owned(), vec![0]);
        effects.insert("__std_thread_spawn".to_owned(), vec![0]);
        loop {
            let mut changed = false;
            for (caller, calls) in &self.function_scheduling_calls {
                let mut effect = effects.get(caller).cloned().unwrap_or_default();
                for call in calls {
                    let Some(target_effect) = effects.get(&call.target) else {
                        continue;
                    };
                    let scheduled = target_effect.clone();
                    for parameter in scheduled {
                        if let Some(sources) = call.arguments.get(parameter) {
                            for &source in sources {
                                if !effect.contains(&source) {
                                    effect.push(source);
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                if effects.get(caller) != Some(&effect) {
                    effects.insert(caller.clone(), effect);
                }
            }
            if !changed {
                break;
            }
        }
        self.function_scheduling_effects = effects;
    }

    pub(super) fn check_expr(
        &mut self,
        expr: &Expr,
        allow_min_magnitude: bool,
    ) -> Result<ValueType, Diagnostic> {
        let ty = self.check_expr_inner(expr, allow_min_magnitude)?;
        if matches!(
            expr,
            Expr::Variable(..)
                | Expr::Field { .. }
                | Expr::Index { .. }
                | Expr::Unary {
                    op: UnaryOp::Dereference,
                    ..
                }
        ) {
            self.consume_place_value(expr, ty, span_of_expr(expr))?;
        }
        self.checked_expression_types.insert(expr, ty);
        self.record_expression_scheduling_origin(expr);
        Ok(ty)
    }

    /// Type-check an expression whose result is only inspected or borrowed,
    /// not consumed as a value. This is used for the reference operand of a
    /// dereference and for a field expression that still names a place.
    pub(super) fn check_expr_no_place_move(
        &mut self,
        expr: &Expr,
        allow_min_magnitude: bool,
    ) -> Result<ValueType, Diagnostic> {
        let ty = self.check_expr_inner(expr, allow_min_magnitude)?;
        self.checked_expression_types.insert(expr, ty);
        self.record_expression_scheduling_origin(expr);
        Ok(ty)
    }

    fn check_expr_inner(
        &mut self,
        expr: &Expr,
        allow_min_magnitude: bool,
    ) -> Result<ValueType, Diagnostic> {
        match expr {
            Expr::Integer(value, span) => {
                if *value <= i64::MAX as u64
                    || (allow_min_magnitude && *value == (i64::MAX as u64) + 1)
                {
                    Ok(ValueType::I64)
                } else {
                    Err(at(*span, "integer literal is out of range for i64"))
                }
            }
            Expr::Float32(_, _) => Ok(ValueType::F32),
            Expr::Float(_, _) => Ok(ValueType::F64),
            Expr::Bool(_, _) => Ok(ValueType::Bool),
            Expr::String(_, _) => Ok(ValueType::Str),
            Expr::Null { ty, span } => {
                let resolved = self.resolve_type(ty, *span)?;
                if matches!(resolved, ValueType::RawPointer(_)) {
                    Ok(resolved)
                } else {
                    Err(at(
                        *span,
                        format!(
                            "null requires a raw pointer type, got {}",
                            self.type_name(resolved)
                        ),
                    ))
                }
            }
            Expr::Unit(_) => Ok(ValueType::Unit),
            Expr::TraitCall { span, .. } => Err(at(
                *span,
                "trait call reached semantic analysis without being resolved",
            )),
            Expr::Array(elements, span) => {
                if elements.is_empty() {
                    return Err(at(
                        *span,
                        "empty array literals require an array type annotation",
                    ));
                }
                let Some(first) = elements.first() else {
                    unreachable!()
                };
                if elements.len() > u32::MAX as usize {
                    return Err(at(*span, "array literal is too large"));
                }
                let previous_borrow_permission = self.allow_mutable_borrow_initializer;
                self.allow_mutable_borrow_initializer = true;
                let first_result = self.check_expr(first, false);
                self.allow_mutable_borrow_initializer = previous_borrow_permission;
                let first_type = first_result?;
                let element = match first_type {
                    ValueType::I64 => ArrayElementType::I64,
                    ValueType::F32 => ArrayElementType::F32,
                    ValueType::F64 => ArrayElementType::F64,
                    ValueType::Bool => ArrayElementType::Bool,
                    ValueType::Str => ArrayElementType::Str,
                    ValueType::Enum(index) => ArrayElementType::Enum(index),
                    ValueType::Struct(index) => ArrayElementType::Struct(index),
                    ValueType::Array(index) => ArrayElementType::Array(index),
                    ValueType::Vector(index) => ArrayElementType::Vector(index),
                    ValueType::Tuple(index) => ArrayElementType::Tuple(index),
                    ValueType::Function(index) => ArrayElementType::Function(index),
                    ValueType::RawPointer(index) => ArrayElementType::RawPointer(index),
                    ValueType::Reference(index) => ArrayElementType::Reference(index),
                    ValueType::MutableReference(index) => ArrayElementType::MutableReference(index),
                    ValueType::Weak(index) => ArrayElementType::Weak(index),
                    ValueType::Future(index) => ArrayElementType::Future(index),
                    ValueType::NativeTask(index) => ArrayElementType::NativeTask(index),
                    ValueType::Unit => {
                        return Err(at(*span, "array elements cannot have type `unit`"));
                    }
                };
                self.consume_plain_reference_for_storage(first, first_type, span_of_expr(first))?;
                for value in &elements[1..] {
                    let previous_borrow_permission = self.allow_mutable_borrow_initializer;
                    self.allow_mutable_borrow_initializer = true;
                    let checked = if matches!(
                        element,
                        ArrayElementType::Array(_)
                            | ArrayElementType::Vector(_)
                            | ArrayElementType::Tuple(_)
                            | ArrayElementType::Function(_)
                    ) {
                        self.check_expr_expected(value, first_type)
                    } else {
                        self.check_expr(value, false)
                    };
                    self.allow_mutable_borrow_initializer = previous_borrow_permission;
                    let value_type = checked?;
                    self.expect_type(value_type, first_type, span_of_expr(value), "array element")?;
                    self.consume_plain_reference_for_storage(
                        value,
                        value_type,
                        span_of_expr(value),
                    )?;
                }
                let component_exprs: Vec<&Expr> = elements.iter().collect();
                self.reject_overlapping_checked_components(&component_exprs)?;
                Ok(self.array_type(element, elements.len() as u32))
            }
            Expr::Tuple(elements, span) => {
                let mut types = Vec::with_capacity(elements.len());
                for element in elements {
                    let previous_borrow_permission = self.allow_mutable_borrow_initializer;
                    self.allow_mutable_borrow_initializer = true;
                    let checked = self.check_expr(element, false);
                    self.allow_mutable_borrow_initializer = previous_borrow_permission;
                    let ty = checked?;
                    if ty == ValueType::Unit {
                        return Err(at(*span, "tuple elements cannot have type `unit`"));
                    }
                    self.consume_plain_reference_for_storage(element, ty, span_of_expr(element))?;
                    types.push(ty);
                }
                let component_exprs: Vec<&Expr> = elements.iter().collect();
                self.reject_overlapping_checked_components(&component_exprs)?;
                Ok(self.tuple_type(types))
            }
            Expr::Variable(name, span, _) => {
                self.reject_mutably_borrowed(name, *span)?;
                if let Some((_, ty)) = self.lookup_local_with_scope(name) {
                    self.record_capture_use(name, *span)?;
                    self.nll_record_local_use(name);
                    Ok(ty)
                } else if let Some(global) = self.find_global_name(name) {
                    let declaration = self.global_declarations[&global].clone();
                    if declaration.module != self.module_context && !declaration.is_public {
                        return Err(at(*span, format!("global `{name}` is private")));
                    }
                    self.check_global(&global, *span)
                } else if let Some(function_name) = self.find_function_name(name)
                    && let Some(signature) = self.signatures.get(&function_name).cloned()
                {
                    if self.function_is_private(&function_name) {
                        return Err(at(*span, format!("function `{name}` is private")));
                    }
                    let ty = self.function_type(signature.params.clone(), signature.return_type);
                    if self.type_contains_function(signature.return_type)?
                        || self.type_contains_future(signature.return_type)?
                    {
                        let effect = self.function_reference_effect(&function_name, &signature);
                        self.expression_reference_origins.insert(
                            (span.file, span.line, span.column),
                            ReferenceProvenance::default().with_capture_effect(effect),
                        );
                    }
                    Ok(ty)
                } else {
                    Err(at(*span, format!("undefined variable `{name}`")))
                }
            }
            Expr::Index { array, index, span } => {
                match self.reference_place_access(expr, *span)? {
                    Some(ReferencePlaceAccess::Safe {
                        target_type,
                        provenance,
                        projections,
                        ..
                    }) => {
                        self.check_reference_access(
                            &provenance,
                            &projections,
                            AccessMode::Read,
                            *span,
                        )?;
                        self.record_referenced_place_origin(
                            &provenance,
                            &projections,
                            target_type,
                            ReferencedPlaceKind::from_projection(target_type),
                            *span,
                        )?;
                        return Ok(target_type);
                    }
                    Some(ReferencePlaceAccess::Raw { target_type }) => {
                        return Ok(target_type);
                    }
                    None => {}
                }
                if let Some(place_type) = self.check_local_place_read(expr)? {
                    return Ok(place_type);
                }
                let array_type = self.check_expr(array, false)?;
                let index_type = self.check_expr(index, false)?;
                self.expect_type(
                    index_type,
                    ValueType::I64,
                    span_of_expr(index),
                    "array index",
                )?;
                match array_type {
                    ValueType::Array(index) => {
                        Ok(ValueType::from(self.array_shapes[index].element))
                    }
                    ValueType::Vector(index) => {
                        Ok(ValueType::from(self.vector_shapes[index].element))
                    }
                    _ => Err(at(*span, "indexing requires an array (or vector)")),
                }
            }
            Expr::Field { value, name, span } => {
                match self.reference_place_access(expr, *span)? {
                    Some(ReferencePlaceAccess::Safe {
                        target_type,
                        provenance,
                        projections,
                        ..
                    }) => {
                        self.check_reference_access(
                            &provenance,
                            &projections,
                            AccessMode::Read,
                            *span,
                        )?;
                        self.record_referenced_place_origin(
                            &provenance,
                            &projections,
                            target_type,
                            ReferencedPlaceKind::from_projection(target_type),
                            *span,
                        )?;
                        return Ok(target_type);
                    }
                    Some(ReferencePlaceAccess::Raw { target_type }) => {
                        return Ok(target_type);
                    }
                    None => {}
                }
                if let Some(value_type) = self.check_local_place_read(expr)? {
                    return Ok(value_type);
                }
                let value_type = self.check_expr(value, false)?;
                let ValueType::Struct(struct_id) = value_type else {
                    return Err(at(*span, "field access requires a struct value"));
                };
                self.reject_opaque_std_struct(&self.structs[struct_id], *span)?;
                let field = self.structs[struct_id]
                    .fields
                    .iter()
                    .find(|field| field.name == *name)
                    .ok_or_else(|| {
                        at(
                            *span,
                            format!(
                                "struct `{}` has no field `{name}`",
                                self.structs[struct_id].name
                            ),
                        )
                    })?;
                let field_type = field.ty.clone();
                let field_span = field.span;
                let resolved = self.resolve_type(&field_type, field_span)?;
                if (self.type_has_references(resolved)?
                    || self.type_contains_function(resolved)?
                    || self.type_contains_future(resolved)?)
                    && let Some(origin) = self.reference_origin(value)?
                {
                    self.expression_reference_origins.insert(
                        (span.file, span.line, span.column),
                        origin.project(&OriginComponent::Field(name.clone())),
                    );
                }
                Ok(resolved)
            }
            Expr::Struct {
                name, fields, span, ..
            } => {
                let struct_id = self
                    .struct_ids
                    .get(name)
                    .copied()
                    .ok_or_else(|| at(*span, format!("unknown struct `{name}`")))?;
                if self.structs[struct_id].module != self.module_context
                    && !self.structs[struct_id].is_public
                {
                    return Err(at(*span, format!("struct `{name}` is private")));
                }
                self.reject_opaque_std_struct(&self.structs[struct_id], *span)?;
                let declaration = self.structs[struct_id].clone();
                let mut seen = crate::collections::HashSet::default();
                for (field_name, value, field_span) in fields {
                    if !seen.insert(field_name.as_str()) {
                        return Err(at(
                            *field_span,
                            format!("struct field `{field_name}` is initialized more than once"),
                        ));
                    }
                    let field = declaration
                        .fields
                        .iter()
                        .find(|field| field.name == *field_name)
                        .ok_or_else(|| {
                            let mut error = at(
                                *field_span,
                                format!("struct `{name}` has no field `{field_name}`"),
                            );
                            let candidates = declaration
                                .fields
                                .iter()
                                .filter(|candidate| {
                                    candidate.name != *field_name
                                        && !fields
                                            .iter()
                                            .any(|(supplied, _, _)| supplied == &candidate.name)
                                })
                                .map(|candidate| candidate.name.as_str());
                            if let Some(suggested) =
                                crate::suggest::closest_match(field_name, candidates)
                            {
                                error = error.with_fix(
                                    format!("replace `{field_name}` with `{suggested}`"),
                                    crate::diagnostic::Applicability::MaybeIncorrect,
                                    crate::diagnostic::TextEdit::new(
                                        (*field_span).into(),
                                        field_name.clone(),
                                        suggested,
                                    ),
                                );
                            }
                            error
                        })?;
                    let expected = self.resolve_type(&field.ty, field.span)?;
                    let previous_borrow_permission = self.allow_mutable_borrow_initializer;
                    self.allow_mutable_borrow_initializer = true;
                    let checked = self.check_expr_expected(value, expected);
                    self.allow_mutable_borrow_initializer = previous_borrow_permission;
                    let actual = checked?;
                    self.expect_type(
                        actual,
                        expected,
                        span_of_expr(value),
                        &format!("initializer for field `{field_name}`"),
                    )?;
                    self.consume_plain_reference_for_storage(value, actual, span_of_expr(value))?;
                }
                if fields.len() != declaration.fields.len() {
                    let missing = declaration
                        .fields
                        .iter()
                        .filter(|field| !seen.contains(field.name.as_str()))
                        .map(|field| field.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(at(
                        *span,
                        format!("struct `{name}` is missing field(s): {missing}"),
                    ));
                }
                let component_exprs: Vec<&Expr> =
                    fields.iter().map(|(_, value, _)| value).collect();
                self.reject_overlapping_checked_components(&component_exprs)?;
                Ok(ValueType::Struct(struct_id))
            }
            Expr::Unary { op, value, span } => {
                if matches!(op, UnaryOp::Borrow) {
                    if let Some((target_type, provenance, projections, _kind)) =
                        self.reference_access_type(value, *span)?
                    {
                        self.check_reference_access(
                            &provenance,
                            &projections,
                            AccessMode::BorrowShared,
                            *span,
                        )?;
                        return Ok(self.reference_type(target_type));
                    }
                    let Some(name) = Self::direct_local_place_root(value) else {
                        return Err(at(
                            *span,
                            "borrowing currently requires a named local binding",
                        ));
                    };
                    let local = self.lookup_local_with_scope(name);
                    let root_type = if let Some((_, root_type)) = local {
                        root_type
                    } else if let Some(global) = self.find_global_name(name) {
                        let declaration = self.global_declarations[&global].clone();
                        if declaration.module != self.module_context && !declaration.is_public {
                            return Err(at(*span, format!("global `{name}` is private")));
                        }
                        if declaration.mutable {
                            return Err(at(
                                *span,
                                "shared references cannot borrow mutable globals yet",
                            ));
                        }
                        self.check_global(&global, *span)?
                    } else {
                        return Err(at(*span, "only local bindings can be borrowed"));
                    };
                    if let Some((scope_index, _)) = local
                        && self
                            .lambda_scope_boundaries
                            .last()
                            .is_some_and(|boundary| scope_index < *boundary)
                    {
                        return Err(at(*span, "closures cannot capture references"));
                    }
                    let target_type = self.check_place(value, root_type)?;
                    self.ensure_place_available(value, *span)?;
                    if target_type == ValueType::Unit {
                        return Err(at(*span, "references cannot target `unit`"));
                    }
                    if self.place_crosses_vector(value, root_type)? {
                        return Err(at(
                            *span,
                            "references to values containing vectors are not supported",
                        ));
                    }
                    if local.is_some() {
                        let borrow_place = self.borrow_place(value, *span)?;
                        let candidates = self.mutably_borrowed_candidates(&borrow_place);
                        if !candidates.is_empty() {
                            self.nll.record_conflict(
                                *span,
                                ConflictKind::ImmutableBorrowBlocked,
                                candidates,
                            );
                        }
                    }
                    if matches!(
                        target_type,
                        ValueType::Reference(_) | ValueType::MutableReference(_)
                    ) {
                        return Err(at(*span, "references to references are not supported"));
                    }
                    if !self.reference_target_is_supported(
                        target_type,
                        &mut crate::collections::HashSet::default(),
                    )? {
                        return Err(at(
                            *span,
                            "references to values containing vectors are not supported",
                        ));
                    }
                    if let Some((scope_index, _)) = local
                        && self.is_immutable_binding(name)
                    {
                        self.record_lambda_capture(name, scope_index);
                    }
                    return Ok(self.reference_type(target_type));
                }
                if matches!(op, UnaryOp::BorrowMut) {
                    if let Some((target_type, provenance, projections, kind)) =
                        self.reference_access_type(value, *span)?
                    {
                        if kind != BorrowKind::Mutable {
                            return Err(at(
                                *span,
                                "cannot mutably borrow through a shared reference",
                            ));
                        }
                        self.check_reference_access(
                            &provenance,
                            &projections,
                            AccessMode::BorrowMutable,
                            *span,
                        )?;
                        return Ok(self.mutable_reference_type(target_type));
                    }
                    if !self.allow_mutable_borrow_initializer {
                        return Err(at(
                            *span,
                            "mutable borrows must initialize a local reference binding",
                        ));
                    }
                    let Some(name) = Self::direct_local_place_root(value) else {
                        return Err(at(
                            *span,
                            "mutable borrowing currently requires a named local binding",
                        ));
                    };
                    let Some((scope_index, root_type)) = self.lookup_local_with_scope(name) else {
                        return Err(at(*span, "only local bindings can be borrowed"));
                    };
                    if self.is_immutable_binding(name) || self.is_loop_variable(name) {
                        return Err(at(
                            *span,
                            "mutable borrowing requires a mutable local binding",
                        ));
                    }
                    let target_type = self.check_place(value, root_type)?;
                    self.ensure_place_available(value, *span)?;
                    if target_type == ValueType::Unit {
                        return Err(at(*span, "references cannot target `unit`"));
                    }
                    if self.place_crosses_vector(value, root_type)? {
                        return Err(at(
                            *span,
                            "references to values containing vectors are not supported",
                        ));
                    }
                    let borrow_place = self.borrow_place(value, *span)?;
                    let candidates = self.borrowed_candidates(&borrow_place);
                    if !candidates.is_empty() {
                        self.nll.record_conflict(
                            *span,
                            ConflictKind::AlreadyMutablyBorrowed {
                                name: name.to_owned(),
                            },
                            candidates,
                        );
                    }
                    if self
                        .lambda_scope_boundaries
                        .last()
                        .is_some_and(|boundary| scope_index < *boundary)
                    {
                        return Err(at(*span, "closures cannot capture mutable references"));
                    }
                    if matches!(
                        target_type,
                        ValueType::Reference(_) | ValueType::MutableReference(_)
                    ) {
                        return Err(at(*span, "references to references are not supported"));
                    }
                    if !self.reference_target_is_supported(
                        target_type,
                        &mut crate::collections::HashSet::default(),
                    )? {
                        return Err(at(
                            *span,
                            "references to values containing vectors are not supported",
                        ));
                    }
                    if matches!(value.as_ref(), Expr::Variable(..))
                        && let Some(origin) = self
                            .reference_origins
                            .get_mut(&(scope_index, name.to_owned()))
                    {
                        origin.vector_site = None;
                    }
                    return Ok(self.mutable_reference_type(target_type));
                }
                if matches!(op, UnaryOp::RawBorrowConst | UnaryOp::RawBorrowMut) {
                    let place_type = self.check_raw_pointer_place(
                        value,
                        *span,
                        matches!(op, UnaryOp::RawBorrowMut),
                    )?;
                    if place_type == ValueType::Unit {
                        return Err(at(*span, "raw pointers cannot target `unit`"));
                    }
                    return Ok(
                        self.raw_pointer_type(place_type, matches!(op, UnaryOp::RawBorrowMut))
                    );
                }
                if matches!(op, UnaryOp::Dereference) {
                    self.ensure_place_available(value, *span)?;
                    let reference_type = self.check_expr_no_place_move(value, false)?;
                    let target = match reference_type {
                        ValueType::Reference(index) => self.reference_types[index],
                        ValueType::MutableReference(index) => self.mutable_reference_types[index],
                        ValueType::RawPointer(index) => {
                            return Ok(self.raw_pointer_types[index].0);
                        }
                        other => {
                            return Err(at(
                                *span,
                                format!(
                                    "unary `*` requires a reference or raw pointer, got {}",
                                    self.type_name(other)
                                ),
                            ));
                        }
                    };
                    let provenance = self.reference_origin(value)?.ok_or_else(|| {
                        at(*span, "cannot establish the origin of this reference")
                    })?;
                    self.check_reference_access(&provenance, &[], AccessMode::Read, *span)?;
                    self.record_referenced_place_origin(
                        &provenance,
                        &[],
                        target,
                        ReferencedPlaceKind::Dereference(target),
                        *span,
                    )?;
                    return Ok(target);
                }
                let value_type = self.check_expr(
                    value,
                    matches!(op, UnaryOp::Negate) && matches!(value.as_ref(), Expr::Integer(_, _)),
                )?;
                let expected = match op {
                    UnaryOp::Negate if value_type == ValueType::F32 => ValueType::F32,
                    UnaryOp::Negate if value_type == ValueType::F64 => ValueType::F64,
                    UnaryOp::Negate => ValueType::I64,
                    UnaryOp::Not => ValueType::Bool,
                    UnaryOp::Borrow
                    | UnaryOp::BorrowMut
                    | UnaryOp::RawBorrowConst
                    | UnaryOp::RawBorrowMut
                    | UnaryOp::Dereference => unreachable!(),
                };
                self.expect_type(value_type, expected, *span, "unary operator operand")?;
                Ok(expected)
            }
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => {
                let left_type = self.check_expr(left, false)?;
                let short_circuit_join = if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    // The right operand is evaluated conditionally. Keep a direct
                    // path from the left operand to the continuation so it stays
                    // reachable when the right operand cannot complete.
                    let join = self.nll.new_node();
                    self.nll.link_current(join);
                    let rhs = self.nll.new_node();
                    self.nll.link_current(rhs);
                    self.nll.set_current(Some(rhs));
                    let skipped_bindings = self.reference_origins.clone();
                    let conditional = self.begin_conditional();
                    let skipped_moves = self.move_snapshot();
                    Some((join, skipped_bindings, conditional, skipped_moves))
                } else {
                    None
                };
                let conditional = short_circuit_join.is_some();
                if conditional {
                    if let Some((_, _, context, _)) = &short_circuit_join {
                        // The skipped path is an empty branch: an assignment in
                        // the right operand can never be definite.
                        self.begin_conditional_branch(context);
                        self.begin_conditional_branch(context);
                    }
                    self.conditional_depth += 1;
                }
                let right_result = self.check_expr(right, false);
                if conditional {
                    self.conditional_depth -= 1;
                }
                let right_type = right_result?;
                if let Some((join, skipped_bindings, context, skipped_moves)) = short_circuit_join {
                    let right_reachable = self.nll.current().is_some();
                    let right_loans = self.end_conditional_branch(right_reachable);
                    let right_bindings = self.reference_origins.clone();
                    let right_moves = self.move_snapshot();
                    self.nll.link_current(join);
                    self.nll.set_current(Some(join));
                    let mut branch_bindings = vec![skipped_bindings];
                    if right_reachable {
                        branch_bindings.push(right_bindings);
                    }
                    self.merge_reference_origins(branch_bindings);
                    let mut branch_loans = Vec::new();
                    if right_reachable {
                        branch_loans.push(right_loans);
                    }
                    self.finish_conditional(context, branch_loans);
                    let mut branch_moves = vec![skipped_moves];
                    if right_reachable {
                        branch_moves.push(right_moves);
                    }
                    self.merge_move_states(branch_moves);
                }
                if left_type != right_type {
                    return Err(at(
                        *span,
                        format!(
                            "operator operands have different types: {} and {}",
                            self.type_name(left_type),
                            self.type_name(right_type)
                        ),
                    ));
                }
                let result_type = match op {
                    BinaryOp::Add if left_type == ValueType::Str => ValueType::Str,
                    BinaryOp::Add
                    | BinaryOp::Subtract
                    | BinaryOp::Multiply
                    | BinaryOp::Divide
                    | BinaryOp::Remainder => {
                        if matches!(left_type, ValueType::F32 | ValueType::F64) {
                            return Ok(left_type);
                        }
                        self.expect_type(left_type, ValueType::I64, *span, "arithmetic operands")?;
                        ValueType::I64
                    }
                    BinaryOp::BitAnd | BinaryOp::BitXor | BinaryOp::BitOr => {
                        self.expect_type(left_type, ValueType::I64, *span, "bitwise operands")?;
                        ValueType::I64
                    }
                    BinaryOp::ShiftLeft | BinaryOp::ShiftRight => {
                        self.expect_type(left_type, ValueType::I64, *span, "shift operands")?;
                        ValueType::I64
                    }
                    BinaryOp::Equal | BinaryOp::NotEqual => {
                        if left_type == ValueType::Unit {
                            return Err(at(*span, "void expressions cannot be compared"));
                        }
                        if matches!(
                            left_type,
                            ValueType::Reference(_) | ValueType::MutableReference(_)
                        ) {
                            return Err(at(*span, "references cannot be compared"));
                        }
                        if !matches!(left_type, ValueType::RawPointer(_))
                            && self.contains_raw_pointer(
                                left_type,
                                &mut crate::collections::HashSet::default(),
                            )?
                        {
                            return Err(at(
                                *span,
                                "values containing raw pointers cannot be compared",
                            ));
                        }
                        ValueType::Bool
                    }
                    BinaryOp::Less
                    | BinaryOp::LessEqual
                    | BinaryOp::Greater
                    | BinaryOp::GreaterEqual => {
                        if matches!(left_type, ValueType::F32 | ValueType::F64) {
                            return Ok(ValueType::Bool);
                        }
                        self.expect_type(left_type, ValueType::I64, *span, "comparison operands")?;
                        ValueType::Bool
                    }
                    BinaryOp::And | BinaryOp::Or => {
                        self.expect_type(left_type, ValueType::Bool, *span, "logical operands")?;
                        ValueType::Bool
                    }
                };
                Ok(result_type)
            }
            Expr::Call {
                name, args, span, ..
            } => {
                if is_std_intrinsic(name) && self.function_is_private(name) {
                    return Err(at(*span, format!("function `{name}` is private")));
                }
                // A local binding shadows a builtin callee just like any other
                // function name; only an unshadowed name reaches the builtin
                // special cases below. The local path records closure captures.
                let local_callee = self.lookup_local(name).is_some();
                if !local_callee && name == "vec_new" {
                    if !args.is_empty() {
                        return Err(at(
                            *span,
                            format!(
                                "function `vec_new` expects 0 argument(s), got {}",
                                args.len()
                            ),
                        ));
                    }
                    return Err(at(*span, "`vec_new()` requires a `Vec<T>` type annotation"));
                }
                if !local_callee && name == "vec_push" {
                    if args.len() != 2 {
                        return Err(at(
                            *span,
                            format!(
                                "function `vec_push` expects 2 argument(s), got {}",
                                args.len()
                            ),
                        ));
                    }
                    let vector_type = self.check_expr(&args[0], false)?;
                    let ValueType::Vector(index) = vector_type else {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "argument 1 to `vec_push` must be a vector",
                        ));
                    };
                    let element_type = ValueType::from(self.vector_shapes[index].element);
                    let value_type = self.check_expr_expected(&args[1], element_type)?;
                    self.expect_type(
                        value_type,
                        element_type,
                        span_of_expr(&args[1]),
                        "vector element",
                    )?;
                    let origin = self.component_origin(&args[1])?;
                    let scheduling_sources = self.scheduling_expr_sources(&args[1]);
                    let carries_origin =
                        !origin.sources.is_empty() || !origin.retained_vector_sites().is_empty();
                    if carries_origin {
                        self.record_vector_push_origin(
                            &args[0],
                            origin,
                            &scheduling_sources,
                            *span,
                        )?;
                    } else if !scheduling_sources.is_empty() {
                        self.record_vector_push_scheduling_sources(&args[0], &scheduling_sources)?;
                    }
                    return Ok(ValueType::Unit);
                }
                if !local_callee && name == "weak_new" {
                    if args.len() != 1 {
                        return Err(at(
                            *span,
                            format!(
                                "function `weak_new` expects 1 argument(s), got {}",
                                args.len()
                            ),
                        ));
                    }
                    let value_type = self.check_expr(&args[0], false)?;
                    if !matches!(value_type, ValueType::Vector(_) | ValueType::Str) {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "`weak_new` requires a managed vector or string value",
                        ));
                    }
                    return Ok(self.weak_type(value_type));
                }
                if !local_callee && name == "weak_is_alive" {
                    if args.len() != 1 {
                        return Err(at(
                            *span,
                            format!(
                                "function `weak_is_alive` expects 1 argument(s), got {}",
                                args.len()
                            ),
                        ));
                    }
                    let weak_type = self.check_expr(&args[0], false)?;
                    if !matches!(weak_type, ValueType::Weak(_)) {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "`weak_is_alive` requires a `Weak<T>` value",
                        ));
                    }
                    return Ok(ValueType::Bool);
                }
                if !local_callee && name == "weak_get" {
                    if args.len() != 2 {
                        return Err(at(
                            *span,
                            format!(
                                "function `weak_get` expects 2 argument(s), got {}",
                                args.len()
                            ),
                        ));
                    }
                    let weak_type = self.check_expr(&args[0], false)?;
                    let ValueType::Weak(index) = weak_type else {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "`weak_get` requires a `Weak<T>` value",
                        ));
                    };
                    let target = self.weak_types[index];
                    let fallback = self.check_expr_expected(&args[1], target)?;
                    self.expect_type(fallback, target, span_of_expr(&args[1]), "weak fallback")?;
                    return Ok(target);
                }
                if !local_callee
                    && matches!(
                        name.as_str(),
                        "__std_thread_spawn"
                            | "__std_thread_join"
                            | "__std_thread_yield"
                            | "__std_mutex_new"
                            | "__std_mutex_lock"
                            | "__std_mutex_unlock"
                    )
                {
                    if name.starts_with("__std_mutex_") {
                        if name == "__std_mutex_new" {
                            if !args.is_empty() {
                                return Err(at(*span, "sync::mutex_new expects 0 arguments"));
                            }
                            if !self.is_sync_mutex(self.current_return_type) {
                                return Err(at(
                                    *span,
                                    "mutex constructor wrapper must return Mutex",
                                ));
                            }
                            return Ok(self.current_return_type);
                        }
                        if args.len() != 1 {
                            return Err(at(*span, format!("function `{name}` expects 1 argument")));
                        }
                        let mutex = self.check_expr(&args[0], false)?;
                        if !self.is_sync_mutex(mutex) {
                            return Err(at(
                                span_of_expr(&args[0]),
                                "mutex operation requires Mutex",
                            ));
                        }
                        return Ok(ValueType::Unit);
                    }
                    if name == "__std_thread_yield" {
                        if !args.is_empty() {
                            return Err(at(*span, "thread::yield_now expects 0 arguments"));
                        }
                        return Ok(ValueType::Unit);
                    }
                    if args.len() != 1 {
                        return Err(at(
                            *span,
                            format!("function `{name}` expects 1 argument, got {}", args.len()),
                        ));
                    }
                    let value = self.check_expr(&args[0], false)?;
                    if name == "__std_thread_join" {
                        if !self.is_thread_handle(value) {
                            return Err(at(
                                span_of_expr(&args[0]),
                                "thread::join requires a Thread<T> handle",
                            ));
                        }
                        if !self.thread_type_is_supported(self.current_return_type)? {
                            return Err(at(
                                *span,
                                "thread results cannot contain references, raw pointers, function values, futures, or native tasks",
                            ));
                        }
                        return Ok(self.current_return_type);
                    }

                    let ValueType::Function(function_id) = value else {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "thread::spawn requires a fn() -> T value",
                        ));
                    };
                    let shape = self.function_shapes[function_id].clone();
                    if !shape.params.is_empty() {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "thread::spawn requires a zero-parameter function",
                        ));
                    }
                    if !self.thread_type_is_supported(shape.return_type)? {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "thread results cannot contain references, raw pointers, function values, futures, or native tasks",
                        ));
                    }
                    if !self.is_thread_handle(self.current_return_type) {
                        return Err(at(*span, "thread spawn wrapper must return Thread<T>"));
                    }
                    self.record_scheduling_call(name, args);
                    self.reject_spawn_local_borrow(&args[0], span_of_expr(&args[0]))?;
                    return Ok(self.current_return_type);
                }
                if !local_callee
                    && matches!(name.as_str(), "__std_task_spawn" | "__std_task_block_on")
                {
                    if args.len() != 1 {
                        return Err(at(
                            *span,
                            format!(
                                "function `{name}` expects 1 argument(s), got {}",
                                args.len()
                            ),
                        ));
                    }
                    let future = self.check_expr(&args[0], false)?;
                    let ValueType::Future(index) = future else {
                        return Err(at(
                            span_of_expr(&args[0]),
                            format!("`{name}` requires a Future<T> value"),
                        ));
                    };
                    if name == "__std_task_spawn" {
                        self.record_scheduling_call(name, args);
                        self.reject_spawn_local_borrow(&args[0], span_of_expr(&args[0]))?;
                        self.record_spawned_future(&args[0]);
                    } else if let Some(origin) = self.reference_origin(&args[0])? {
                        self.expression_reference_origins
                            .insert((span.file, span.line, span.column), origin);
                    }
                    return Ok(if name == "__std_task_spawn" {
                        ValueType::Unit
                    } else {
                        self.future_types[index]
                    });
                }
                if !local_callee && name == "__std_task_yield" {
                    if !self.current_function_is_async {
                        return Err(at(
                            *span,
                            "task::yield_now is only available inside an async function",
                        ));
                    }
                    if !args.is_empty() {
                        return Err(at(*span, "function `__std_task_yield` expects 0 arguments"));
                    }
                    return Ok(ValueType::Unit);
                }
                if !local_callee && name == "__std_task_sleep" {
                    if !self.current_function_is_async {
                        return Err(at(
                            *span,
                            "task::sleep_millis is only available inside an async function",
                        ));
                    }
                    if args.len() != 1 {
                        return Err(at(*span, "function `__std_task_sleep` expects 1 argument"));
                    }
                    let milliseconds = self.check_expr(&args[0], false)?;
                    self.expect_type(
                        milliseconds,
                        ValueType::I64,
                        span_of_expr(&args[0]),
                        "sleep duration",
                    )?;
                    return Ok(ValueType::Unit);
                }
                if !local_callee && name == "__std_vec_truncate" {
                    if args.len() != 2 {
                        return Err(at(
                            *span,
                            format!(
                                "function `__std_vec_truncate` expects 2 argument(s), got {}",
                                args.len()
                            ),
                        ));
                    }
                    let vector_type = self.check_expr(&args[0], false)?;
                    if !matches!(vector_type, ValueType::Vector(_)) {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "argument 1 to `__std_vec_truncate` must be a vector",
                        ));
                    }
                    let length_type = self.check_expr(&args[1], false)?;
                    self.expect_type(
                        length_type,
                        ValueType::I64,
                        span_of_expr(&args[1]),
                        "vector length",
                    )?;
                    return Ok(ValueType::Unit);
                }
                if !local_callee && name == "__std_vec_reserve" {
                    if args.len() != 2 {
                        return Err(at(
                            *span,
                            format!(
                                "function `__std_vec_reserve` expects 2 argument(s), got {}",
                                args.len()
                            ),
                        ));
                    }
                    let vector_type = self.check_expr(&args[0], false)?;
                    if !matches!(vector_type, ValueType::Vector(_)) {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "argument 1 to `__std_vec_reserve` must be a vector",
                        ));
                    }
                    let additional_type = self.check_expr(&args[1], false)?;
                    self.expect_type(
                        additional_type,
                        ValueType::I64,
                        span_of_expr(&args[1]),
                        "additional vector capacity",
                    )?;
                    return Ok(ValueType::Unit);
                }
                if !local_callee && name == "len" {
                    if args.len() != 1 {
                        return Err(at(
                            *span,
                            format!("function `len` expects 1 argument(s), got {}", args.len()),
                        ));
                    }
                    self.ensure_place_available(&args[0], span_of_expr(&args[0]))?;
                    let array_type = self.check_expr_no_place_move(&args[0], false)?;
                    if !matches!(array_type, ValueType::Array(_) | ValueType::Vector(_)) {
                        return Err(at(
                            span_of_expr(&args[0]),
                            "argument 1 to `len` must be an array (or vector)",
                        ));
                    }
                    return Ok(ValueType::I64);
                }
                if !local_callee
                    && self.find_global_name(name).is_none()
                    && self.find_function_name(name).is_none()
                {
                    return Err(at(*span, format!("unknown function `{name}`")));
                }
                let Some(signature) = (!local_callee)
                    .then(|| self.find_function_name(name))
                    .flatten()
                    .and_then(|name| self.signatures.get(&name).cloned())
                else {
                    let callee_expr = Expr::Variable(name.clone(), *span, Vec::new());
                    let callee = self.check_expr(&callee_expr, false)?;
                    let ValueType::Function(function_id) = callee else {
                        return Err(at(*span, format!("unknown function `{name}`")));
                    };
                    let callee_origin = self.reference_origin(&callee_expr)?;
                    return self.check_function_value_call(function_id, args, *span, callee_origin);
                };
                let is_async_call = signature.is_async;
                let function_name = self
                    .find_function_name(name)
                    .unwrap_or_else(|| name.clone());
                if self.function_is_private(&function_name) {
                    return Err(at(*span, format!("function `{name}` is private")));
                }
                if args.len() != signature.params.len() {
                    return Err(at(
                        *span,
                        format!(
                            "function `{name}` expects {} argument(s), got {}",
                            signature.params.len(),
                            args.len()
                        ),
                    ));
                }
                let params = signature.params.clone();
                let return_type = signature.return_type;
                self.reject_known_overlapping_reference_arguments(args, &params)?;
                self.push_loan_scope();
                let checked_arguments: Result<(), Diagnostic> = (|| {
                    let mut origins = Vec::with_capacity(args.len());
                    let mut actuals = Vec::with_capacity(args.len());
                    for (index, (arg, expected)) in args.iter().zip(&params).enumerate() {
                        if let Expr::Unary {
                            op: UnaryOp::BorrowMut,
                            value,
                            ..
                        } = arg
                            && let Expr::Variable(source, source_span, _) = value.as_ref()
                        {
                            let borrow_place = self.borrow_place(value, *source_span)?;
                            let candidates = self.mutably_borrowed_candidates(&borrow_place);
                            if !candidates.is_empty() {
                                self.nll.record_conflict(
                                    *source_span,
                                    ConflictKind::AlreadyMutablyBorrowed {
                                        name: source.clone(),
                                    },
                                    candidates,
                                );
                            }
                        }
                        let previous_shared_borrow_permission = self.allow_shared_borrow;
                        if matches!(*expected, ValueType::Reference(_)) {
                            self.allow_shared_borrow = true;
                        }
                        let checked_argument = self.check_expr_expected(arg, *expected);
                        self.allow_shared_borrow = previous_shared_borrow_permission;
                        let actual = checked_argument?;
                        self.expect_type(
                            actual,
                            *expected,
                            span_of_expr(arg),
                            &format!("argument {} to `{name}`", index + 1),
                        )?;
                        let origin = self.reference_origin(arg)?;
                        self.reserve_reference_argument_for_type(
                            arg,
                            *expected,
                            actual,
                            origin.as_ref(),
                        )?;
                        origins.push(origin);
                        actuals.push(actual);
                    }
                    self.reject_overlapping_reference_arguments(args, &actuals, &origins)?;
                    self.record_reference_argument_uses(&actuals, &origins);
                    if name == "vec_push" && args.len() == 2 {
                        let scheduling_sources = self.scheduling_expr_sources(&args[1]);
                        if let Some(origin) = origins.get(1).cloned().flatten() {
                            self.record_vector_push_origin(
                                &args[0],
                                origin,
                                &scheduling_sources,
                                *span,
                            )?;
                        } else if !scheduling_sources.is_empty() {
                            self.record_vector_push_scheduling_sources(
                                &args[0],
                                &scheduling_sources,
                            )?;
                        }
                    }
                    Ok(())
                })();
                self.pop_loan_scope();
                checked_arguments?;
                self.record_scheduling_call(&function_name, args);
                if function_name == "std::task::spawn"
                    || function_name.starts_with("std::task::spawn::<")
                {
                    self.reject_spawn_local_borrow(&args[0], *span)?;
                    self.record_spawned_future(&args[0]);
                }
                if function_name == "std::thread::spawn"
                    || function_name.starts_with("std::thread::spawn::<")
                {
                    self.reject_thread_spawn_local_borrow(&args[0], *span)?;
                }
                self.validate_scheduling_call(&function_name, args, *span)?;
                if is_async_call {
                    // An async call captures its inputs in the future even
                    // though the body has not produced its payload yet.
                    let origin = self.future_call_origin(&CaptureEffect::all(), None, args)?;
                    self.expression_reference_origins
                        .insert((span.file, span.line, span.column), origin);
                } else if self.type_contains_future(return_type)? {
                    // Synchronous factories return a retained result rather
                    // than capturing every input as an async entry point does.
                    let effect = self.function_reference_effect(&function_name, &signature);
                    let origin = self.future_call_origin(&effect, None, args)?;
                    self.expression_reference_origins
                        .insert((span.file, span.line, span.column), origin);
                }
                Ok(return_type)
            }
            Expr::CallValue { callee, args, span } => {
                let callee_type = self.check_expr(callee, false)?;
                let ValueType::Function(function_id) = callee_type else {
                    return Err(at(*span, "called expression must have a function type"));
                };
                let callee_origin = self.reference_origin(callee)?;
                self.check_function_value_call(function_id, args, *span, callee_origin)
            }
            Expr::Lambda {
                params,
                return_type,
                body,
                span,
            } => {
                let mut param_types = Vec::with_capacity(params.len());
                let mut seen = crate::collections::HashSet::default();
                for param in params {
                    if !seen.insert(param.name.as_str()) {
                        return Err(at(
                            param.span,
                            format!("duplicate lambda parameter `{}`", param.name),
                        ));
                    }
                    let ty = self.resolve_type(&param.ty, param.span)?;
                    if ty == ValueType::Unit {
                        return Err(at(param.span, "parameters cannot have type `unit`"));
                    }
                    param_types.push(ty);
                }
                let return_lifetime = declared_reference_lifetime(return_type);
                let return_type = self.resolve_type(return_type, *span)?;
                if matches!(return_lifetime.as_deref(), Some("static")) {
                    return Err(at(
                        *span,
                        "lambdas cannot return references with the `'static` lifetime",
                    ));
                }
                let return_kind = reference_kind(return_type);
                let previous_function_is_async = self.current_function_is_async;
                // `await` belongs to the enclosing async function, not to a
                // nested synchronous lambda. Its captures are still discovered
                // by the normal expression walk below.
                self.current_function_is_async = false;
                let return_parameter_indices = if let Some(kind) = return_kind {
                    let param_pairs: Vec<(&Type, ValueType)> = params
                        .iter()
                        .map(|param| &param.ty)
                        .zip(param_types.iter().copied())
                        .collect();
                    let indices = self.reference_return_parameter_indices(
                        &param_pairs,
                        return_lifetime.as_deref(),
                        kind,
                    )?;
                    if indices.is_empty() {
                        let kind_name = match kind {
                            BorrowKind::Shared => "shared-reference",
                            BorrowKind::Mutable => "mutable-reference",
                        };
                        return Err(at(
                            *span,
                            match return_lifetime.as_deref() {
                                Some(lifetime) if lifetime != "_" => format!(
                                    "return lifetime `'{lifetime}` must appear on a {kind_name} parameter of the lambda"
                                ),
                                _ => format!(
                                    "a lambda returning a {} reference requires a {kind_name} parameter",
                                    if kind == BorrowKind::Shared {
                                        "shared"
                                    } else {
                                        "mutable"
                                    }
                                ),
                            },
                        ));
                    }
                    indices
                } else {
                    Vec::new()
                };
                let boundary = self.scopes.len();
                let borrow_snapshot = self.loans.clone();
                let previous_capture_effect = std::mem::take(&mut self.current_capture_effect);
                self.lambda_scope_boundaries.push(boundary);
                self.lambda_capture_scopes.push(Vec::new());
                self.lambda_capture_borrow_snapshots.push(borrow_snapshot);
                self.scopes.push(HashMap::default());
                let lambda_scope = self.scopes.len() - 1;
                self.immutable_scopes
                    .push(crate::collections::HashSet::default());
                self.loop_scopes
                    .push(crate::collections::HashSet::default());
                self.push_loan_scope();
                let previous_callable_id = self.current_callable_id;
                self.current_callable_id = self.next_callable_id;
                self.next_callable_id += 1;
                let previous_parameter_types = std::mem::replace(
                    &mut self.parameter_types,
                    params.iter().map(|param| param.ty.clone()).collect(),
                );
                // A lambda declares no lifetime parameters of its own, so a
                // projected reference keeps the enclosing callable's source.
                let previous_callable_lifetimes = std::mem::take(&mut self.callable_lifetimes);
                for (index, (param, ty)) in params.iter().zip(param_types.iter()).enumerate() {
                    self.scopes
                        .last_mut()
                        .unwrap()
                        .insert(param.name.clone(), *ty);
                    self.scheduling_origins
                        .insert((lambda_scope, param.name.clone()), Vec::new());
                    self.initialize_move_binding(lambda_scope, &param.name, *ty)?;
                    let contains_function = self.type_contains_function(*ty)?;
                    let contains_future = self.type_contains_future(*ty)?;
                    let may_yield_function = self.type_may_yield_function(*ty)?;
                    if let Some(kind) = match ty {
                        ValueType::Reference(_) => Some(BorrowKind::Shared),
                        ValueType::MutableReference(_) => Some(BorrowKind::Mutable),
                        _ => None,
                    } {
                        let provenance = self.parameter_loan(index, None, kind);
                        self.reference_origins
                            .insert((lambda_scope, param.name.clone()), provenance);
                        self.immutable_scopes
                            .last_mut()
                            .unwrap()
                            .insert(param.name.clone());
                    } else if self.type_has_references(*ty)? {
                        let kind = if self.type_has_mutable_references(*ty)? {
                            BorrowKind::Mutable
                        } else {
                            BorrowKind::Shared
                        };
                        let mut provenance = self.parameter_loan(index, None, kind);
                        let loans = provenance
                            .sources
                            .first()
                            .map(|source| source.loans().to_vec())
                            .unwrap_or_default();
                        if let Some(detailed) = self.parameter_type_component_origin(
                            &param.ty,
                            &[],
                            &BorrowPlace::parameter(self.current_callable_id, index),
                            index,
                            &loans,
                            None,
                            false,
                            param.span,
                        ) {
                            provenance = detailed;
                        }
                        self.reference_origins
                            .insert((lambda_scope, param.name.clone()), provenance);
                    }
                    if !matches!(ty, ValueType::Reference(_) | ValueType::MutableReference(_))
                        && contains_function
                    {
                        let effect = CaptureEffect::all();
                        if let Some(origin) = self
                            .reference_origins
                            .get_mut(&(lambda_scope, param.name.clone()))
                        {
                            origin.merge_capture_effect(effect);
                        } else {
                            let provenance = self
                                .parameter_loan(index, None, BorrowKind::Shared)
                                .with_capture_effect(effect);
                            self.reference_origins
                                .insert((lambda_scope, param.name.clone()), provenance);
                        }
                    } else if !may_yield_function
                        && let Some(origin) = self
                            .reference_origins
                            .get_mut(&(lambda_scope, param.name.clone()))
                    {
                        // This parameter can never hand out a function value,
                        // not even through a dereference, so a missing capture
                        // effect is exact rather than lost.
                        origin.mark_function_free();
                    }
                    if !matches!(ty, ValueType::Reference(_) | ValueType::MutableReference(_))
                        && contains_future
                        && !self
                            .reference_origins
                            .contains_key(&(lambda_scope, param.name.clone()))
                    {
                        let mut provenance = self.parameter_loan(index, None, BorrowKind::Shared);
                        if !may_yield_function {
                            provenance.mark_function_free();
                        }
                        self.reference_origins
                            .insert((lambda_scope, param.name.clone()), provenance);
                    }
                }
                let previous_return_type = self.current_return_type;
                let previous_loops = std::mem::take(&mut self.loop_contexts);
                let previous_return_lifetime = self.return_lifetime.take();
                let previous_return_lifetime_elided = self.return_lifetime_elided;
                let previous_return_parameter_indices =
                    std::mem::take(&mut self.return_parameter_indices);
                self.current_return_type = return_type;
                self.return_lifetime_elided = return_kind.is_some();
                self.return_parameter_indices = return_parameter_indices;
                let saved_point = self.nll.current();
                let _ = self.nll.new_entry();
                let checked = self.check_block(body, return_type, true);
                self.nll.set_current(saved_point);
                let lambda_effect =
                    std::mem::replace(&mut self.current_capture_effect, previous_capture_effect);
                self.current_callable_id = previous_callable_id;
                self.parameter_types = previous_parameter_types;
                self.callable_lifetimes = previous_callable_lifetimes;
                self.current_return_type = previous_return_type;
                self.return_lifetime = previous_return_lifetime;
                self.return_lifetime_elided = previous_return_lifetime_elided;
                self.return_parameter_indices = previous_return_parameter_indices;
                self.loop_contexts = previous_loops;
                self.scopes.pop();
                self.immutable_scopes.pop();
                self.loop_scopes.pop();
                self.pop_loan_scope();
                self.scheduling_origins
                    .retain(|(scope, _), _| *scope < lambda_scope);
                self.clear_move_scope(lambda_scope);
                self.lambda_scope_boundaries.pop();
                let captures = self.lambda_capture_scopes.pop().unwrap_or_default();
                let borrow_snapshot = self
                    .lambda_capture_borrow_snapshots
                    .pop()
                    .unwrap_or_default();
                self.lambda_captures.insert(
                    LambdaKey::new(&self.current_function_owner, *span),
                    captures.clone(),
                );
                let mut capture_origin = ReferenceProvenance::default();
                for capture in &captures {
                    let Some((scope, _)) = self.lookup_local_with_scope(&capture.name) else {
                        continue;
                    };
                    let Some(origin) = self
                        .reference_origins
                        .get(&(scope, capture.name.clone()))
                        .cloned()
                    else {
                        continue;
                    };
                    capture_origin.extend(origin);
                }
                capture_origin.set_capture_effect(lambda_effect);
                self.expression_reference_origins
                    .insert((span.file, span.line, span.column), capture_origin);
                let returns = checked;
                self.current_function_is_async = previous_function_is_async;
                let returns = returns?;
                self.validate_lambda_capture_borrows(&captures, &borrow_snapshot, *span)?;
                if return_type != ValueType::Unit && !returns {
                    return Err(at(
                        *span,
                        "lambda can reach its end without returning a value",
                    ));
                }
                Ok(self.function_type(param_types, return_type))
            }
            Expr::If {
                condition,
                then_block,
                else_block,
                span,
            } => {
                let condition_type = self.check_expr(condition, false)?;
                self.expect_type(
                    condition_type,
                    ValueType::Bool,
                    span_of_expr(condition),
                    "if condition",
                )?;
                let fork = self.nll.current();
                let then_entry = self.nll.new_node();
                let else_entry = self.nll.new_node();
                let join = self.nll.new_node();
                if let Some(fork) = fork {
                    self.nll.link(fork, then_entry);
                    self.nll.link(fork, else_entry);
                }
                let snapshot = self.reference_origins.clone();
                let conditional = self.begin_conditional();
                let move_snapshot = self.move_snapshot();
                self.conditional_depth += 1;
                self.nll.set_current(Some(then_entry));
                self.reference_origins = snapshot.clone();
                self.begin_conditional_branch(&conditional);
                self.restore_move_snapshot(&move_snapshot);
                let (then_type, then_origin) = self.check_block_result(then_block, *span)?;
                let then_reachable = self.nll.current().is_some();
                let then_loans = self.end_conditional_branch(then_reachable);
                let then_bindings = self.reference_origins.clone();
                let then_moves = self.move_snapshot();
                self.nll.link_current(join);
                self.nll.set_current(Some(else_entry));
                self.reference_origins = snapshot.clone();
                self.begin_conditional_branch(&conditional);
                self.restore_move_snapshot(&move_snapshot);
                let (else_type, else_origin) = self.check_block_result(else_block, *span)?;
                let else_reachable = self.nll.current().is_some();
                let else_loans = self.end_conditional_branch(else_reachable);
                let else_bindings = self.reference_origins.clone();
                let else_moves = self.move_snapshot();
                self.nll.link_current(join);
                self.nll.set_current(Some(join));
                let mut branch_bindings = Vec::new();
                if then_reachable {
                    branch_bindings.push(then_bindings);
                }
                if else_reachable {
                    branch_bindings.push(else_bindings);
                }
                self.merge_reference_origins(branch_bindings);
                let mut branch_loans = Vec::new();
                if then_reachable {
                    branch_loans.push(then_loans);
                }
                if else_reachable {
                    branch_loans.push(else_loans);
                }
                self.finish_conditional(conditional, branch_loans);
                let mut branch_moves = Vec::new();
                if then_reachable {
                    branch_moves.push(then_moves);
                }
                if else_reachable {
                    branch_moves.push(else_moves);
                }
                self.merge_move_states(branch_moves);
                self.conditional_depth -= 1;
                if then_type != else_type {
                    return Err(at(
                        *span,
                        format!(
                            "`if` expression branches have different types: {} and {}",
                            self.type_name(then_type),
                            self.type_name(else_type)
                        ),
                    ));
                }
                if then_type == ValueType::Unit {
                    return Err(at(*span, "`if` expression branches must produce a value"));
                }
                self.record_reference_join(
                    *span,
                    then_type,
                    vec![then_origin, else_origin],
                    "`if`",
                )?;
                Ok(then_type)
            }
            Expr::Variant {
                enum_name,
                variant_name,
                payload,
                span,
                ..
            } => {
                let enum_id = self
                    .enum_ids
                    .get(enum_name)
                    .copied()
                    .ok_or_else(|| at(*span, format!("unknown enum `{enum_name}`")))?;
                if self.enums[enum_id].module != self.module_context
                    && !self.enums[enum_id].is_public
                {
                    return Err(at(*span, format!("enum `{enum_name}` is private")));
                }
                let variant = self.enums[enum_id]
                    .variants
                    .iter()
                    .find(|variant| variant.name == *variant_name)
                    .cloned()
                    .ok_or_else(|| {
                        at(
                            *span,
                            format!("enum `{enum_name}` has no variant `{variant_name}`"),
                        )
                    })?;
                match (&variant.payload[..], payload) {
                    ([], None) => {}
                    (expected, Some(values)) if expected.len() == values.len() => {
                        for (expected, value) in expected.iter().zip(values) {
                            let expected = self.resolve_type(expected, variant.span)?;
                            let previous_borrow_permission = self.allow_mutable_borrow_initializer;
                            self.allow_mutable_borrow_initializer = true;
                            let checked = self.check_expr_expected(value, expected);
                            self.allow_mutable_borrow_initializer = previous_borrow_permission;
                            let actual = checked?;
                            self.expect_type(
                                actual,
                                expected,
                                span_of_expr(value),
                                "enum payload",
                            )?;
                            self.consume_plain_reference_for_storage(
                                value,
                                actual,
                                span_of_expr(value),
                            )?;
                        }
                    }
                    (expected, Some(values)) => {
                        return Err(at(
                            *span,
                            format!(
                                "variant `{enum_name}::{variant_name}` expects {} payload value(s), got {}",
                                expected.len(),
                                values.len()
                            ),
                        ));
                    }
                    (_, None) => {
                        return Err(at(
                            *span,
                            format!("variant `{enum_name}::{variant_name}` requires a payload"),
                        ));
                    }
                }
                if let Some(values) = payload {
                    let component_exprs: Vec<&Expr> = values.iter().collect();
                    self.reject_overlapping_checked_components(&component_exprs)?;
                }
                Ok(ValueType::Enum(enum_id))
            }
            Expr::Await { value, span } => {
                if !self.current_function_is_async {
                    return Err(at(*span, "`await` is only allowed in an `async fn` body"));
                }
                let future_type = self.check_expr(value, false)?;
                let payload_type = match future_type {
                    ValueType::Future(index) => self.future_types[index],
                    ValueType::NativeTask(index) => self.native_task_types[index],
                    _ => {
                        return Err(at(
                            *span,
                            format!(
                                "`await` requires a Future or NativeTask value, got {}",
                                self.type_name(future_type)
                            ),
                        ));
                    }
                };
                // Await transfers the future's captured provenance to its
                // result. In particular, generic payloads must not become
                // reference-free merely because the runtime is opaque here.
                if let Some(origin) = self.reference_origin(value)? {
                    self.expression_reference_origins
                        .insert((span.file, span.line, span.column), origin);
                }
                Ok(payload_type)
            }
            Expr::Try { value, span } => {
                let operand_type = self.check_expr(value, false)?;
                let ValueType::Enum(operand_id) = operand_type else {
                    return Err(at(*span, "postfix `?` requires a `Result<T, E>` value"));
                };
                let operand = self.enums[operand_id].clone();
                if !is_prelude_enum(&operand.name, "Result")
                    && !is_prelude_enum(&operand.name, "Option")
                {
                    return Err(at(
                        *span,
                        "postfix `?` requires the built-in `Option<T>` or `Result<T, E>` type",
                    ));
                }
                if is_prelude_enum(&operand.name, "Option") {
                    let ValueType::Enum(return_id) = self.current_return_type else {
                        return Err(at(
                            *span,
                            "postfix `?` on `Option<T>` can only be used in a function returning `Option<U>`",
                        ));
                    };
                    let return_enum = &self.enums[return_id];
                    if !is_prelude_enum(&return_enum.name, "Option") {
                        return Err(at(
                            *span,
                            "postfix `?` on `Option<T>` can only be used in a function returning `Option<U>`",
                        ));
                    }
                    let Some(some) = operand
                        .variants
                        .iter()
                        .find(|variant| variant.name == "Some")
                    else {
                        return Err(at(*span, "built-in `Option<T>` has no `Some` variant"));
                    };
                    if some.payload.len() != 1 {
                        return Err(at(
                            *span,
                            "built-in `Option<T>` must have one payload in `Some`",
                        ));
                    }
                    let payload_type = self.resolve_type(&some.payload[0], *span)?;
                    self.record_try_payload_origin(value, *span, "Some", payload_type)?;
                    return Ok(payload_type);
                }
                let ok = operand.variants.iter().find(|variant| variant.name == "Ok");
                let err = operand
                    .variants
                    .iter()
                    .find(|variant| variant.name == "Err");
                let (Some(ok), Some(err)) = (ok, err) else {
                    return Err(at(
                        *span,
                        "built-in `Result<T, E>` has an invalid variant definition",
                    ));
                };
                if ok.payload.len() != 1 || err.payload.len() != 1 {
                    return Err(at(
                        *span,
                        "built-in `Result<T, E>` must have one payload in each variant",
                    ));
                }
                let error_type = self.resolve_type(&err.payload[0], *span)?;
                let ValueType::Enum(return_id) = self.current_return_type else {
                    return Err(at(
                        *span,
                        "postfix `?` can only be used in a function returning `Result<T, E>`",
                    ));
                };
                let return_enum = &self.enums[return_id];
                if !is_prelude_enum(&return_enum.name, "Result") {
                    return Err(at(
                        *span,
                        "postfix `?` can only be used in a function returning `Result<T, E>`",
                    ));
                }
                let return_error = return_enum
                    .variants
                    .iter()
                    .find(|variant| variant.name == "Err")
                    .and_then(|variant| {
                        (variant.payload.len() == 1).then(|| variant.payload[0].clone())
                    })
                    .ok_or_else(|| {
                        at(
                            *span,
                            "enclosing `Result<T, E>` has an invalid `Err` variant",
                        )
                    })?;
                let return_error_type = self.resolve_type(&return_error, *span)?;
                self.expect_type(error_type, return_error_type, *span, "error propagation")?;
                let error_origin = self.try_payload_origin(value, "Err", error_type)?;
                self.validate_try_error_provenance(error_origin.as_ref(), error_type, *span)?;
                let payload_type = self.resolve_type(&ok.payload[0], *span)?;
                self.record_try_payload_origin(value, *span, "Ok", payload_type)?;
                Ok(payload_type)
            }
            Expr::Match { value, arms, span } => self.check_match_expr(value, arms, *span),
            Expr::Loop { body, span } => {
                let fork = self.nll.current();
                let entry = self.nll.new_node();
                let join = self.nll.new_node();
                if let Some(fork) = fork {
                    self.nll.link(fork, entry);
                }
                self.nll.push_loop(entry, join);
                self.nll.set_current(Some(entry));
                let snapshot = self.reference_origins.clone();
                self.loop_contexts.push(LoopContext {
                    value_loop: true,
                    result_type: None,
                    break_origins: Vec::new(),
                    continue_origins: Vec::new(),
                    break_value_origins: Vec::new(),
                    enclosing_scopes: self.scopes.len(),
                    enclosing_loans: self.loans.len(),
                    moves: ownership::LoopMoveContext {
                        entry: self.move_snapshot(),
                        breaks: Vec::new(),
                        continues: Vec::new(),
                    },
                });
                self.converge_loop_scheduling(body);
                let body_result = self.check_block(body, self.current_return_type, false);
                let mut context = self.loop_contexts.pop().expect("loop context exists");
                let body_reachable = self.nll.current().is_some();
                let body_moves = body_reachable.then(|| self.move_snapshot());
                self.nll.link_current(entry);
                self.nll.pop_loop();
                self.nll.set_current(Some(join));
                body_result?;
                self.finish_loop_moves(&context.moves, body_moves.as_ref(), *span)?;
                let result_type = context.result_type;
                let break_value_origins = std::mem::take(&mut context.break_value_origins);
                self.merge_loop_origins(context, snapshot, body_reachable);
                let result_type = result_type.ok_or_else(|| {
                    at(
                        *span,
                        "value-producing loop must contain a `break` with a value",
                    )
                })?;
                // The break values are the loop's branch results: join their
                // provenance so the loop expression hands its binding the same
                // origin an `if` expression would, and so a function value
                // keeps its capture effect.
                self.record_reference_join(*span, result_type, break_value_origins, "`loop`")?;
                Ok(result_type)
            }
        }
    }

    fn try_payload_origin(
        &mut self,
        value: &Expr,
        variant_name: &str,
        payload_type: ValueType,
    ) -> Result<Option<ReferenceProvenance>, Diagnostic> {
        let has_references = self.type_has_references(payload_type)?;
        // A payload that is a reference to a function-bearing target still
        // hands out function values through a dereference, so it must not be
        // treated as function-free.
        let may_yield_function = self.type_may_yield_function(payload_type)?;
        let contains_future = self.type_contains_future(payload_type)?;
        if !has_references && !may_yield_function && !contains_future {
            return Ok(None);
        }
        let Some(origin) = self.reference_origin(value)? else {
            return Ok(Some(if has_references {
                ReferenceProvenance::unknown()
            } else {
                ReferenceProvenance::default()
            }));
        };
        let component = OriginComponent::Payload(variant_name.to_owned(), 0);
        let selected_payload_present = origin
            .components
            .as_ref()
            .is_some_and(|components| components.contains_key(&component));
        let mut projected = origin.project(&component);
        if !selected_payload_present {
            // Flat origins, and origins whose component map does not describe
            // this payload, must keep the whole value's sources and effect.
            projected.include_sources(origin.sources.iter().cloned());
            projected.may_hold_function |= origin.may_hold_function;
            if let Some(effect) = origin.capture_effect.clone() {
                projected.capture_effect = Some(match projected.capture_effect.take() {
                    Some(current) => current.merge(effect),
                    None => effect,
                });
            }
        }
        if !may_yield_function {
            projected.mark_function_free();
        }
        Ok(Some(projected))
    }

    fn record_try_payload_origin(
        &mut self,
        value: &Expr,
        span: Span,
        variant_name: &str,
        payload_type: ValueType,
    ) -> Result<(), Diagnostic> {
        if let Some(origin) = self.try_payload_origin(value, variant_name, payload_type)? {
            self.expression_reference_origins
                .insert((span.file, span.line, span.column), origin);
        }
        Ok(())
    }

    fn check_function_value_call(
        &mut self,
        function_id: usize,
        args: &[Expr],
        span: Span,
        callee_origin: Option<ReferenceProvenance>,
    ) -> Result<ValueType, Diagnostic> {
        let shape = self.function_shapes[function_id].clone();
        if args.len() != shape.params.len() {
            return Err(at(
                span,
                format!(
                    "function value expects {} argument(s), got {}",
                    shape.params.len(),
                    args.len()
                ),
            ));
        }
        self.reject_known_overlapping_reference_arguments(args, &shape.params)?;
        self.push_loan_scope();
        let checked_arguments: Result<(), Diagnostic> = (|| {
            let mut origins = Vec::with_capacity(args.len());
            let mut actuals = Vec::with_capacity(args.len());
            for (index, (arg, expected)) in args.iter().zip(&shape.params).enumerate() {
                let previous_shared_borrow_permission = self.allow_shared_borrow;
                if matches!(*expected, ValueType::Reference(_)) {
                    self.allow_shared_borrow = true;
                }
                let checked_argument = self.check_expr_expected(arg, *expected);
                self.allow_shared_borrow = previous_shared_borrow_permission;
                let actual = checked_argument?;
                self.expect_type(
                    actual,
                    *expected,
                    span_of_expr(arg),
                    &format!("argument {} to function value", index + 1),
                )?;
                let origin = self.reference_origin(arg)?;
                self.reserve_reference_argument_for_type(arg, *expected, actual, origin.as_ref())?;
                origins.push(origin);
                actuals.push(actual);
            }
            self.reject_overlapping_reference_arguments(args, &actuals, &origins)?;
            self.record_reference_argument_uses(&actuals, &origins);
            Ok(())
        })();
        self.pop_loan_scope();
        checked_arguments?;
        for (arg, parameter) in args.iter().zip(&shape.params) {
            if self.type_contains_future(*parameter)? {
                if self.collecting_effects {
                    self.record_scheduling_call("__std_task_spawn", std::slice::from_ref(arg));
                }
                self.reject_spawn_local_borrow(arg, span_of_expr(arg))?;
                self.record_spawned_future(arg);
            }
        }
        let callee_effect = callee_origin
            .as_ref()
            .and_then(|origin| origin.capture_effect.clone())
            .unwrap_or_else(CaptureEffect::all);
        if let Some(origin) = self.function_value_return_origin(
            function_id,
            args,
            &callee_effect,
            callee_origin.as_ref(),
        )? {
            self.expression_reference_origins
                .insert((span.file, span.line, span.column), origin);
        }
        Ok(shape.return_type)
    }

    /// Merge the caller places named by a known capture effect into a returned
    /// function value. An unknown effect is handled as `All`.
    pub(super) fn capture_call_origin(
        &mut self,
        effect: &CaptureEffect,
        callee_origin: Option<&ReferenceProvenance>,
        args: &[Expr],
    ) -> Result<Option<ReferenceProvenance>, Diagnostic> {
        let mut origin = ReferenceProvenance::default();
        if (effect.all || effect.environment)
            && let Some(callee_origin) = callee_origin
        {
            origin.extend(callee_origin.clone());
        }
        let indices: Vec<usize> = if effect.all {
            (0..args.len()).collect()
        } else {
            effect.parameters.clone()
        };
        for index in indices {
            let Some(argument) = args.get(index) else {
                continue;
            };
            let mut argument_origin = self.component_origin(argument)?;
            self.widen_argument_origin(&mut argument_origin);
            origin.extend(argument_origin);
        }
        // Like future result origins, a function-bearing aggregate result has no
        // component mapping from its argument positions; keep all sources flat.
        origin.components = None;
        origin.map_places(|place| place.projections.push(BorrowProjection::Unknown));
        origin.clear_owned_capability();
        origin.vector_site = None;
        if !origin.sources.is_empty() {
            origin = origin.into_derived();
        }
        // The returned function value's own body is not summarized at this
        // call site, so later indirect calls must assume it can capture any
        // argument or its environment.
        origin.set_capture_effect(CaptureEffect::all());
        Ok(Some(origin))
    }

    fn future_call_origin(
        &mut self,
        effect: &CaptureEffect,
        callee_origin: Option<&ReferenceProvenance>,
        args: &[Expr],
    ) -> Result<ReferenceProvenance, Diagnostic> {
        let mut origin = ReferenceProvenance::default();
        if (effect.all || effect.environment)
            && let Some(callee_origin) = callee_origin
        {
            origin.extend(callee_origin.clone());
        }
        let indices: Vec<usize> = if effect.all {
            (0..args.len()).collect()
        } else {
            effect.parameters.clone()
        };
        for index in indices {
            if let Some(argument) = args.get(index) {
                let mut argument_origin = self.component_origin(argument)?;
                self.widen_argument_origin(&mut argument_origin);
                origin.extend(argument_origin);
            }
        }
        // Capture summaries map parameter positions, not result fields, so an
        // argument's component layout must not be projected as the call's
        // result layout. Flattening keeps every source while avoiding bogus
        // component matches (and misses) after the call boundary.
        origin.components = None;
        origin.set_capture_effect(CaptureEffect::all());
        Ok(origin)
    }

    /// Conservative origin of a reference returned by a function value.
    ///
    /// Function types erase lifetime names, so an indirect call treats every
    /// argument whose parameter type carries a reference of the result's kind
    /// as a possible origin. Aggregate returns mirror the direct-call rule used
    /// when a signature has no declared return lifetime.
    fn function_value_return_origin(
        &mut self,
        function_id: usize,
        args: &[Expr],
        callee_effect: &CaptureEffect,
        callee_origin: Option<&ReferenceProvenance>,
    ) -> Result<Option<ReferenceProvenance>, Diagnostic> {
        let shape = self.function_shapes[function_id].clone();
        if let Some(kind) = reference_kind(shape.return_type) {
            let mut origin: Option<ReferenceProvenance> = None;
            for (argument, parameter) in args.iter().zip(&shape.params) {
                let (shared, mutable) = self.type_reference_kinds(*parameter)?;
                let eligible = match kind {
                    BorrowKind::Shared => shared,
                    BorrowKind::Mutable => mutable,
                };
                if !eligible {
                    continue;
                }
                let mut argument_origin = self.component_origin(argument)?;
                self.widen_argument_origin(&mut argument_origin);
                if let Some(origin) = &mut origin {
                    origin.extend(argument_origin);
                } else {
                    origin = Some(argument_origin);
                }
            }
            let Some(mut origin) = origin else {
                return Ok(Some(ReferenceProvenance::unknown()));
            };
            if origin.sources.is_empty() {
                return Ok(Some(ReferenceProvenance::unknown()));
            }
            // A callee can return a subplace of an argument, but the caller
            // cannot recover that projection.
            origin.map_places(|place| place.projections.push(BorrowProjection::Unknown));
            origin.clear_owned_capability();
            return Ok(Some(origin.into_derived()));
        }
        if self.type_contains_future(shape.return_type)? {
            let origin = self.future_call_origin(callee_effect, callee_origin, args)?;
            return Ok(Some(origin));
        }
        if !self.type_has_references(shape.return_type)? {
            if self.type_contains_function(shape.return_type)? {
                return self.capture_call_origin(callee_effect, callee_origin, args);
            }
            return Ok(None);
        }
        let return_affine = self.type_needs_move_tracking(shape.return_type)?;
        let mut transferred = return_affine;
        let mut origin: Option<ReferenceProvenance> = None;
        for (argument, parameter) in args.iter().zip(&shape.params) {
            let mut argument_origin = self.component_origin(argument)?;
            if !argument_origin.sources.is_empty() {
                let parameter_moves = self.type_needs_move_tracking(*parameter)?;
                if !parameter_moves || !argument_origin.owned_capability {
                    transferred = false;
                }
            }
            self.widen_argument_origin(&mut argument_origin);
            if let Some(origin) = &mut origin {
                origin.extend(argument_origin);
            } else {
                origin = Some(argument_origin);
            }
        }
        Ok(origin
            .filter(|origin| !origin.sources.is_empty())
            .map(|origin| {
                ReferenceProvenance {
                    sources: origin.sources,
                    owned_capability: transferred,
                    ..ReferenceProvenance::default()
                }
                .into_derived()
            }))
    }

    /// Record an invocation-time use for every reference argument after all
    /// arguments have been evaluated. This covers existing reference bindings,
    /// which do not need a temporary reservation while later arguments run but
    /// must still stay loaned until the call actually happens.
    fn record_vector_push_origin(
        &mut self,
        vector: &Expr,
        pushed: ReferenceProvenance,
        scheduling_sources: &[usize],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(root) = Self::direct_local_place_root(vector) else {
            return Err(at(
                span,
                "cannot push a reference-bearing value into an untracked vector",
            ));
        };
        let Some((scope, ty)) = self.lookup_local_with_scope(root) else {
            return Err(at(
                span_of_expr(vector),
                "cannot push a reference-bearing value into an untracked vector",
            ));
        };
        let ValueType::Vector(_) = ty else {
            return Err(at(
                span_of_expr(vector),
                "cannot push a reference-bearing value into a vector stored in an aggregate field",
            ));
        };
        if scope == 0 {
            return Err(at(
                span,
                "cannot push a reference-bearing value into a vector parameter",
            ));
        }
        if pushed
            .sources
            .iter()
            .any(|source| matches!(source, ReferenceSource::Unknown))
        {
            return Err(at(
                span,
                "cannot establish the origin of this vector element",
            ));
        }
        let destinations = self.vector_alias_destinations(
            matches!(vector, Expr::Variable(..)).then_some((scope, root)),
            ty,
        )?;
        let mut checked_scopes = crate::collections::HashSet::default();
        for (scope, _) in &destinations {
            if checked_scopes.insert(*scope) {
                self.validate_assignment_origin(&pushed, *scope, span)?;
            }
        }
        let bound = self.bind_assignment_reference(pushed, span)?;
        let sites = self.vector_retained_sites(scope, root, &destinations);
        self.record_vector_origins(&destinations, &bound);
        self.extend_scheduling_destinations(&destinations, scheduling_sources);
        self.propagate_vector_write_scheduling(&sites, scheduling_sources);
        self.propagate_vector_write_provenance(&sites, &bound, span)?;
        Ok(())
    }

    fn record_vector_push_scheduling_sources(
        &mut self,
        vector: &Expr,
        sources: &[usize],
    ) -> Result<(), Diagnostic> {
        if sources.is_empty() {
            return Ok(());
        }
        let Some(root) = Self::direct_local_place_root(vector) else {
            return Ok(());
        };
        let Some((scope, ty)) = self.lookup_local_with_scope(root) else {
            return Ok(());
        };
        if !matches!(ty, ValueType::Vector(_)) {
            return Ok(());
        }
        let destinations = self.vector_alias_destinations(
            matches!(vector, Expr::Variable(..)).then_some((scope, root)),
            ty,
        )?;
        let sites = self.vector_retained_sites(scope, root, &destinations);
        self.extend_scheduling_origins_at(scope, root, sources);
        self.extend_scheduling_destinations(&destinations, sources);
        self.propagate_vector_write_scheduling(&sites, sources);
        Ok(())
    }

    /// Update any binding that could share the modified vector storage.
    pub(super) fn record_vector_origin_aliases(
        &mut self,
        scope: usize,
        root: &str,
        ty: ValueType,
        origin: &ReferenceProvenance,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let destinations = self.vector_alias_destinations(Some((scope, root)), ty)?;
        let sites = self.vector_retained_sites(scope, root, &destinations);
        self.record_vector_origins(&destinations, origin);
        self.propagate_vector_write_provenance(&sites, origin, span)?;
        Ok(())
    }

    pub(super) fn extend_vector_scheduling_aliases(
        &mut self,
        scope: usize,
        root: &str,
        ty: ValueType,
        sources: &[usize],
    ) -> Result<(), Diagnostic> {
        if sources.is_empty() {
            return Ok(());
        }
        self.extend_scheduling_origins_at(scope, root, sources);
        let destinations = self.vector_alias_destinations(Some((scope, root)), ty)?;
        let sites = self.vector_retained_sites(scope, root, &destinations);
        self.extend_scheduling_destinations(&destinations, sources);
        self.propagate_vector_write_scheduling(&sites, sources);
        Ok(())
    }

    fn vector_retained_sites(
        &self,
        scope: usize,
        root: &str,
        destinations: &[(usize, String)],
    ) -> Vec<OriginSite> {
        let mut sites = Vec::new();
        let mut add = |scope: usize, name: &str| {
            let Some(site) = self.vector_site(scope, name) else {
                return;
            };
            if !sites.contains(&site) {
                sites.push(site);
            }
        };
        add(scope, root);
        for (scope_index, name) in destinations {
            add(*scope_index, name);
        }
        sites
    }

    fn propagate_vector_write_scheduling(&mut self, sites: &[OriginSite], sources: &[usize]) {
        if sites.is_empty() || sources.is_empty() || !self.collecting_effects {
            return;
        }
        let keys: Vec<(usize, String)> = self
            .scopes
            .iter()
            .enumerate()
            .flat_map(|(scope_index, scope)| {
                scope.keys().map(move |name| (scope_index, name.clone()))
            })
            .collect();
        for (scope_index, name) in keys {
            let retains = self
                .reference_origins
                .get(&(scope_index, name.clone()))
                .is_some_and(|origin| origin.retains_any_vector_site(sites));
            if retains {
                self.extend_scheduling_origins_at(scope_index, &name, sources);
            }
        }
        let owner = self.current_function_owner.clone();
        if let Some(calls) = self.function_scheduling_calls.get_mut(&owner) {
            for call in calls {
                for (index, vectors) in call.argument_retained_vectors.iter().enumerate() {
                    if vectors.iter().any(|site| sites.contains(site))
                        && let Some(argument_sources) = call.arguments.get_mut(index)
                    {
                        Self::extend_scheduling_sources(argument_sources, sources.iter().copied());
                    }
                }
            }
        }
    }

    fn propagate_vector_write_provenance(
        &mut self,
        sites: &[OriginSite],
        bound: &ReferenceProvenance,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if sites.is_empty() {
            return Ok(());
        }
        let local_escape = bound.sources.iter().any(|source| {
            matches!(
                source,
                ReferenceSource::Borrowed {
                    place: BorrowPlace {
                        root: BorrowRoot::Local { .. },
                        ..
                    },
                    ..
                }
            )
        });
        if local_escape
            && self
                .spawned_future_vectors
                .iter()
                .any(|vectors| vectors.iter().any(|site| sites.contains(site)))
        {
            return Err(at(
                span,
                "cannot schedule a future that borrows a local binding",
            ));
        }
        let added_sites = bound.retained_vector_sites();
        if !added_sites.is_empty() {
            for vectors in &mut self.spawned_future_vectors {
                if vectors.iter().any(|site| sites.contains(site)) {
                    for site in &added_sites {
                        if !vectors.contains(site) {
                            vectors.push(*site);
                        }
                    }
                }
            }
            let owner = self.current_function_owner.clone();
            if let Some(calls) = self.function_scheduling_calls.get_mut(&owner) {
                for call in calls {
                    for vectors in &mut call.argument_retained_vectors {
                        if vectors.iter().any(|site| sites.contains(site)) {
                            for site in &added_sites {
                                if !vectors.contains(site) {
                                    vectors.push(*site);
                                }
                            }
                        }
                    }
                }
            }
        }
        let keys: Vec<(usize, String)> = self
            .scopes
            .iter()
            .enumerate()
            .flat_map(|(scope_index, scope)| {
                scope.keys().map(move |name| (scope_index, name.clone()))
            })
            .collect();
        for (scope_index, name) in keys {
            let key = (scope_index, name.clone());
            let Some(mut updated) = self.reference_origins.get(&key).cloned() else {
                continue;
            };
            if !updated.retains_any_vector_site(sites) {
                continue;
            }
            if updated.extend_retained_vector_origins(sites, bound) {
                self.reference_origins.insert(key, updated.clone());
                self.nll_record_reference_binding(scope_index, &name, &updated);
            }
        }
        let expression_keys: Vec<(Option<usize>, usize, usize)> = self
            .expression_reference_origins
            .iter()
            .filter(|(_, origin)| origin.retains_any_vector_site(sites))
            .map(|(key, _)| *key)
            .collect();
        for key in expression_keys {
            let Some(mut updated) = self.expression_reference_origins.get(&key).cloned() else {
                continue;
            };
            if updated.extend_retained_vector_origins(sites, bound) {
                self.expression_reference_origins.insert(key, updated);
            }
        }
        Ok(())
    }

    fn vector_alias_destinations(
        &mut self,
        receiver: Option<(usize, &str)>,
        ty: ValueType,
    ) -> Result<Vec<(usize, String)>, Diagnostic> {
        // Inside a loop the next iteration can see a different handle than
        // the one available during this single pass through the body.
        let site = self
            .loop_contexts
            .is_empty()
            .then_some(receiver)
            .flatten()
            .and_then(|(scope, root)| self.vector_site(scope, root));
        let mut bindings = Vec::new();
        for (scope, names) in self.scopes.iter().enumerate() {
            for (name, binding_type) in names {
                bindings.push((scope, name.clone(), *binding_type));
            }
        }
        let mut aliases = Vec::new();
        for (scope, name, binding_type) in bindings {
            if site.is_some()
                && let Some(other) = self.vector_site(scope, &name)
                && site != Some(other)
            {
                continue;
            }
            if self.type_may_hold_vector(
                binding_type,
                ty,
                &mut crate::collections::HashSet::default(),
            )? {
                aliases.push((scope, name));
            }
        }
        Ok(aliases)
    }

    fn vector_site(&self, scope: usize, name: &str) -> Option<OriginSite> {
        self.reference_origins
            .get(&(scope, name.to_owned()))?
            .vector_site
    }

    fn record_vector_origins(
        &mut self,
        destinations: &[(usize, String)],
        origin: &ReferenceProvenance,
    ) {
        for (scope, name) in destinations {
            let key = (*scope, name.clone());
            let mut combined = self
                .reference_origins
                .get(&key)
                .cloned()
                .unwrap_or_default();
            combined.include_sources(origin.sources.iter().cloned());
            combined.may_hold_function |= origin.may_hold_function;
            let retained = origin.retained_vector_sites();
            combined.record_retained_vectors(retained);
            if let Some(effect) = origin.capture_effect.clone() {
                combined.capture_effect = Some(match combined.capture_effect.take() {
                    Some(current) => current.merge(effect),
                    None => effect,
                });
            }
            if !origin.sources.is_empty() {
                combined.components = None;
            }
            self.reference_origins.insert(key, combined.clone());
            self.nll_record_reference_binding(*scope, name, &combined);
        }
    }

    fn record_reference_argument_uses(
        &mut self,
        actuals: &[ValueType],
        origins: &[Option<ReferenceProvenance>],
    ) {
        let mut loans = Vec::new();
        for (origin, actual) in origins.iter().zip(actuals) {
            if !self.type_has_references(*actual).unwrap_or(false)
                && !self.type_contains_function(*actual).unwrap_or(false)
                && !self.type_contains_future(*actual).unwrap_or(false)
            {
                continue;
            }
            let Some(origin) = origin else {
                continue;
            };
            for source in &origin.sources {
                for &loan in source.loans() {
                    if !loans.contains(&loan) {
                        loans.push(loan);
                    }
                }
            }
        }
        self.nll.record_loan_carrier_uses(&loans);
    }

    fn reserve_reference_argument_for_type(
        &mut self,
        argument: &Expr,
        expected: ValueType,
        actual: ValueType,
        origin: Option<&ReferenceProvenance>,
    ) -> Result<(), Diagnostic> {
        let kind = match actual {
            ValueType::Reference(_) => BorrowKind::Shared,
            ValueType::MutableReference(_) => BorrowKind::Mutable,
            _ => return Ok(()),
        };
        let mode = match expected {
            ValueType::MutableReference(_) => AccessMode::Write,
            _ => AccessMode::Read,
        };
        let Some(origin) = origin else {
            return Ok(());
        };
        self.check_reference_access(origin, &[], mode, span_of_expr(argument))?;
        // Passing an existing reference by value does not create another
        // borrow. Only a newly formed borrow or reborrow needs a temporary
        // reservation while later arguments are evaluated.
        if !matches!(
            argument,
            Expr::Unary {
                op: UnaryOp::Borrow | UnaryOp::BorrowMut,
                ..
            } | Expr::Call { .. }
                | Expr::CallValue { .. }
                | Expr::If { .. }
                | Expr::Match { .. }
                | Expr::Try { .. }
        ) {
            return Ok(());
        }
        self.reserve_reference_argument(origin, kind);
        Ok(())
    }
}
