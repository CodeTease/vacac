use super::*;
use crate::collections::HashSet;

/// A field or fixed-array index along an owned aggregate place. Dynamic
/// indices and projections through references are represented separately and
/// cannot be moved through.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum MoveSegment {
    Field(String),
    Index(usize),
}

pub(super) type MovePath = Vec<MoveSegment>;
pub(super) type MoveKey = (usize, String);

/// Places below an ownable root that have been moved out. Paths are kept
/// minimal: moving a whole aggregate replaces all of its field markers.
#[derive(Debug, Clone, Default)]
pub(super) struct MoveState {
    moved: HashMap<MoveKey, HashSet<MovePath>>,
}

impl MoveState {
    fn clear_scope(&mut self, scope: usize) {
        self.moved.retain(|(key_scope, _), _| *key_scope < scope);
    }

    fn initialize(&mut self, key: MoveKey) {
        self.moved.entry(key).or_default();
    }

    fn mark_moved(&mut self, key: &MoveKey, path: MovePath) {
        let paths = self.moved.entry(key.clone()).or_default();
        paths.retain(|existing| !is_prefix(&path, existing));
        paths.insert(path);
    }

    fn restore(&mut self, key: &MoveKey, path: &MovePath) {
        let paths = self.moved.entry(key.clone()).or_default();
        paths.retain(|existing| !is_prefix(path, existing));
    }

    fn first_overlap(&self, key: &MoveKey, path: &MovePath) -> Option<&MovePath> {
        self.moved.get(key).and_then(|paths| {
            paths
                .iter()
                .find(|existing| is_prefix(existing, path) || is_prefix(path, existing))
        })
    }

    fn has_strict_ancestor(&self, key: &MoveKey, path: &MovePath) -> Option<&MovePath> {
        self.moved.get(key).and_then(|paths| {
            paths
                .iter()
                .find(|existing| existing.len() < path.len() && is_prefix(existing, path))
        })
    }

    fn has_any_moved(&self, key: &MoveKey, path: &MovePath) -> bool {
        self.moved.get(key).is_some_and(|paths| {
            paths
                .iter()
                .any(|existing| is_prefix(existing, path) || is_prefix(path, existing))
        })
    }
}

/// Snapshot of the ownership states that reach a loop back edge, together
/// with the entry state used to reject moves that would be observed on the
/// next iteration.
#[derive(Debug, Clone)]
pub(super) struct LoopMoveContext {
    pub(super) entry: MoveState,
    pub(super) breaks: Vec<MoveState>,
    pub(super) continues: Vec<MoveState>,
}

/// A destination that an assignment definitely overwrote on every continuing
/// path through a conditional.
type ConditionalAssignment = (MoveKey, MovePath);

/// Assignment targets recorded while checking one conditional. `branches`
/// holds the targets overwritten by each continuing branch; their intersection
/// is what every path overwrites.
pub(super) struct ConditionalAssignments {
    baseline: BindingOrigins,
    branches: Vec<HashSet<ConditionalAssignment>>,
}

/// State that sibling branches restore so a branch-local borrow is invisible
/// to code that cannot reach it.
pub(super) struct ConditionalContext {
    loans: Vec<Vec<ActiveLoan>>,
}

fn is_prefix(prefix: &[MoveSegment], path: &[MoveSegment]) -> bool {
    prefix.len() <= path.len() && prefix.iter().zip(path).all(|(left, right)| left == right)
}

enum OwnedPlace {
    Local {
        scope: usize,
        name: String,
        path: MovePath,
    },
    UnknownIndex {
        scope: usize,
        name: String,
        path: MovePath,
    },
    ThroughReference,
    Temporary,
    Global,
}

fn constant_index(expr: &Expr) -> Option<usize> {
    let value = match expr {
        Expr::Integer(value, _) if *value <= i64::MAX as u64 => *value as i64,
        Expr::Unary {
            op: UnaryOp::Negate,
            value,
            ..
        } => match value.as_ref() {
            Expr::Integer(value, _) if *value <= i64::MAX as u64 => -(*value as i64),
            _ => return None,
        },
        _ => return None,
    };
    usize::try_from(value).ok()
}

impl Checker {
    /// Only by-value aggregates can own a mutable-reference capability. A
    /// plain `&mut T` binding keeps its existing special restrictions.
    pub(super) fn type_needs_move_tracking(&mut self, ty: ValueType) -> Result<bool, Diagnostic> {
        if !matches!(
            ty,
            ValueType::Struct(_) | ValueType::Enum(_) | ValueType::Tuple(_) | ValueType::Array(_)
        ) {
            return Ok(false);
        }
        self.type_has_mutable_references(ty)
    }

    pub(super) fn reset_move_state(&mut self) {
        self.move_state = MoveState::default();
    }

    pub(super) fn move_snapshot(&self) -> MoveState {
        self.move_state.clone()
    }

    pub(super) fn restore_move_snapshot(&mut self, snapshot: &MoveState) {
        self.move_state = snapshot.clone();
    }

    pub(super) fn merge_move_states(&mut self, states: Vec<MoveState>) {
        let mut merged = MoveState::default();
        for state in states {
            for (key, paths) in state.moved {
                merged.moved.entry(key).or_default().extend(paths);
            }
        }
        self.move_state = merged;
    }

    /// Start a conditional construct. The baseline origins let the join end
    /// loans that every continuing branch overwrote without consulting a
    /// branch's already-replaced origin.
    pub(super) fn begin_conditional(&mut self) -> ConditionalContext {
        self.conditional_assignments.push(ConditionalAssignments {
            baseline: self.reference_origins.clone(),
            branches: Vec::new(),
        });
        ConditionalContext {
            loans: self.loans.clone(),
        }
    }

    /// Enter one branch of the innermost conditional. A sibling path must not
    /// see the borrows this branch creates, so its active-loan list is reset
    /// to the enclosing snapshot.
    pub(super) fn begin_conditional_branch(&mut self, context: &ConditionalContext) {
        self.loans = context.loans.clone();
        if let Some(frame) = self.conditional_assignments.last_mut() {
            frame.branches.push(HashSet::default());
        }
    }

    /// Finish a branch and return the active loans it leaves behind. An
    /// unreachable branch contributes neither assignments nor loans.
    pub(super) fn end_conditional_branch(&mut self, reachable: bool) -> Vec<Vec<ActiveLoan>> {
        if !reachable && let Some(frame) = self.conditional_assignments.last_mut() {
            frame.branches.pop();
        }
        self.loans.clone()
    }

    /// Merge a conditional. Assignments overwritten on every continuing path
    /// end their old loans at the join, and branch-local loans become visible
    /// to code after the join without blocking sibling branches.
    pub(super) fn finish_conditional(
        &mut self,
        context: ConditionalContext,
        branches: Vec<Vec<Vec<ActiveLoan>>>,
    ) {
        let frame = self.conditional_assignments.pop();
        if let Some(frame) = frame {
            let mut definite: Option<HashSet<ConditionalAssignment>> = None;
            for branch in frame.branches {
                definite = Some(match definite {
                    Some(existing) => existing.intersection(&branch).cloned().collect(),
                    None => branch,
                });
            }
            let definite = definite.unwrap_or_default();
            if let Some(current) = self
                .conditional_assignments
                .last_mut()
                .and_then(|parent| parent.branches.last_mut())
            {
                // A nested conditional only contributes to the enclosing
                // branch. The enclosing join decides whether every path
                // overwrote the target.
                current.extend(definite);
            } else {
                for (key, path) in &definite {
                    self.end_overwritten_origin(&frame.baseline, key, path);
                }
            }
        }
        let mut merged = context.loans;
        // Every continuing branch carries the baseline loans, so seed one ID
        // set per scope once instead of rescanning the merged vector for each
        // branch loan.
        let mut seen: Vec<HashSet<usize>> = merged
            .iter()
            .map(|loans| loans.iter().map(|loan| loan.id).collect())
            .collect();
        for branch in branches {
            for (index, loans) in branch.into_iter().enumerate() {
                if merged.len() <= index {
                    merged.push(Vec::new());
                    seen.push(HashSet::default());
                }
                for loan in loans {
                    if seen[index].insert(loan.id) {
                        merged[index].push(loan);
                    }
                }
            }
        }
        self.loans = merged;
    }

    /// End the loans stored below an assignment target that every path
    /// overwrote. The old origin comes from the pre-branch snapshot because the
    /// merged origin already holds the branch values.
    fn end_overwritten_origin(
        &mut self,
        baseline: &BindingOrigins,
        key: &MoveKey,
        path: &MovePath,
    ) {
        let Some(origin) = baseline.get(key) else {
            return;
        };
        let mut origin = origin.clone();
        let loans = if path.is_empty() {
            origin.referenced_loans()
        } else {
            let components: Vec<OriginComponent> = path
                .iter()
                .map(|segment| match segment {
                    MoveSegment::Field(name) => OriginComponent::Field(name.clone()),
                    MoveSegment::Index(index) => OriginComponent::Element(*index),
                })
                .collect();
            origin
                .take_component_path(&components)
                .map(|removed| removed.referenced_loans())
                .unwrap_or_default()
        };
        let binding = self.nll.binding_id(key.0, &key.1);
        for loan in loans {
            if self.detached_loans.insert(loan) {
                self.nll.record_loan_use(loan);
            }
            self.nll.remove_carrier(loan, binding);
        }
    }

    pub(super) fn clear_move_scope(&mut self, scope: usize) {
        self.move_state.clear_scope(scope);
    }

    pub(super) fn initialize_move_binding(
        &mut self,
        scope: usize,
        name: &str,
        ty: ValueType,
    ) -> Result<(), Diagnostic> {
        if self.type_has_mutable_references(ty)? {
            self.move_state.initialize((scope, name.to_owned()));
        }
        Ok(())
    }

    fn locate_place(&self, expr: &Expr) -> OwnedPlace {
        fn collect(expr: &Expr) -> OwnedPlace {
            match expr {
                Expr::Variable(name, _, _) => OwnedPlace::Local {
                    scope: 0,
                    name: name.clone(),
                    path: Vec::new(),
                },
                Expr::Field { value, name, .. } => match collect(value) {
                    OwnedPlace::Local {
                        scope,
                        name: root,
                        mut path,
                    } => {
                        path.push(MoveSegment::Field(name.clone()));
                        OwnedPlace::Local {
                            scope,
                            name: root,
                            path,
                        }
                    }
                    OwnedPlace::UnknownIndex {
                        scope,
                        name: root,
                        mut path,
                    } => {
                        path.push(MoveSegment::Field(name.clone()));
                        OwnedPlace::UnknownIndex {
                            scope,
                            name: root,
                            path,
                        }
                    }
                    other => other,
                },
                Expr::Index { array, index, .. } => match collect(array) {
                    OwnedPlace::Local {
                        scope,
                        name: root,
                        mut path,
                    } => {
                        if let Some(index) = constant_index(index) {
                            path.push(MoveSegment::Index(index));
                            OwnedPlace::Local {
                                scope,
                                name: root,
                                path,
                            }
                        } else {
                            OwnedPlace::UnknownIndex {
                                scope,
                                name: root,
                                path,
                            }
                        }
                    }
                    OwnedPlace::UnknownIndex {
                        scope,
                        name: root,
                        path,
                    } => OwnedPlace::UnknownIndex {
                        scope,
                        name: root,
                        path,
                    },
                    other => other,
                },
                Expr::Unary {
                    op: UnaryOp::Dereference,
                    ..
                } => OwnedPlace::ThroughReference,
                _ => OwnedPlace::Temporary,
            }
        }

        match collect(expr) {
            OwnedPlace::Local {
                scope: _,
                name,
                path,
            } => {
                let Some((scope, _)) = self.lookup_local_with_scope(&name) else {
                    if self.find_global_name(&name).is_some() {
                        return OwnedPlace::Global;
                    }
                    return OwnedPlace::Temporary;
                };
                OwnedPlace::Local { scope, name, path }
            }
            OwnedPlace::UnknownIndex {
                scope: _,
                name,
                path,
            } => {
                let Some((scope, _)) = self.lookup_local_with_scope(&name) else {
                    return OwnedPlace::Temporary;
                };
                OwnedPlace::UnknownIndex { scope, name, path }
            }
            other => other,
        }
    }

    fn tracked_move_root(&mut self, scope: usize, name: &str) -> Result<bool, Diagnostic> {
        let Some(ty) = self
            .scopes
            .get(scope)
            .and_then(|scope| scope.get(name))
            .copied()
        else {
            return Ok(false);
        };
        self.type_needs_move_tracking(ty)
    }

    fn reference_paths_in_type(
        &mut self,
        ty: ValueType,
        prefix: &MovePath,
        paths: &mut Vec<MovePath>,
        visited: &mut HashSet<ValueType>,
    ) -> Result<(), Diagnostic> {
        if !self.type_has_references(ty)? {
            return Ok(());
        }
        match ty {
            ValueType::Reference(_) | ValueType::MutableReference(_) => {
                paths.push(prefix.clone());
            }
            ValueType::Struct(index) => {
                if !visited.insert(ValueType::Struct(index)) {
                    paths.push(prefix.clone());
                    return Ok(());
                }
                for field in self.structs[index].fields.clone() {
                    let field_type = self.resolve_type(&field.ty, field.span)?;
                    let mut path = prefix.clone();
                    path.push(MoveSegment::Field(field.name));
                    self.reference_paths_in_type(field_type, &path, paths, visited)?;
                }
            }
            ValueType::Tuple(index) => {
                if !visited.insert(ValueType::Tuple(index)) {
                    paths.push(prefix.clone());
                    return Ok(());
                }
                for (position, element) in self.tuple_shapes[index].clone().into_iter().enumerate()
                {
                    let mut path = prefix.clone();
                    path.push(MoveSegment::Index(position));
                    self.reference_paths_in_type(element, &path, paths, visited)?;
                }
            }
            ValueType::Array(_)
            | ValueType::Enum(_)
            | ValueType::Vector(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_) => {
                // Payload and dynamic-index projections are not individually
                // nameable, so the containing component is the safe unit.
                paths.push(prefix.clone());
            }
            _ => {}
        }
        Ok(())
    }

    fn reference_paths_of_root(&mut self, ty: ValueType) -> Result<Vec<MovePath>, Diagnostic> {
        let mut paths = Vec::new();
        let mut visited = HashSet::default();
        self.reference_paths_in_type(ty, &Vec::new(), &mut paths, &mut visited)?;
        Ok(paths)
    }

    fn has_opaque_borrowed_origin(&self, key: &MoveKey) -> bool {
        self.reference_origins.get(key).is_some_and(|origin| {
            origin.owned_capability
                && origin.components.is_none()
                && origin
                    .sources
                    .iter()
                    .any(|source| matches!(source, ReferenceSource::Borrowed { .. }))
        })
    }

    /// Storing an existing mutable reference in an aggregate moves its
    /// capability. Direct function calls keep treating an existing reference
    /// as a reborrow, but aggregate storage must not leave the source usable.
    pub(super) fn consume_plain_reference_for_storage(
        &mut self,
        expr: &Expr,
        ty: ValueType,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !matches!(ty, ValueType::MutableReference(_)) {
            return Ok(());
        }
        let OwnedPlace::Local { scope, name, path } = self.locate_place(expr) else {
            return Ok(());
        };
        if !path.is_empty() {
            return Ok(());
        }
        let is_plain_reference = self
            .scopes
            .get(scope)
            .and_then(|scope| scope.get(&name))
            .is_some_and(|ty| matches!(ty, ValueType::MutableReference(_)));
        if !is_plain_reference {
            return Ok(());
        }
        let key = (scope, name);
        if self.move_state.first_overlap(&key, &path).is_some() {
            return Err(self.moved_access_error(&key.1, span));
        }
        self.move_state.mark_moved(&key, path);
        Ok(())
    }

    /// Check the value use of a place expression. Copyable components can be
    /// read without consuming the aggregate; affine components move out.
    pub(super) fn consume_place_value(
        &mut self,
        expr: &Expr,
        ty: ValueType,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.type_has_mutable_references(ty)? {
            return Ok(());
        }
        let place = self.locate_place(expr);
        match place {
            OwnedPlace::Temporary | OwnedPlace::Global => Ok(()),
            OwnedPlace::ThroughReference => Err(at(
                span,
                "cannot move a value containing mutable references out of borrowed content",
            )),
            OwnedPlace::UnknownIndex { .. } => Err(at(
                span,
                "cannot move a value containing mutable references through a non-constant index",
            )),
            OwnedPlace::Local { scope, name, path } => {
                let tracked = self.tracked_move_root(scope, &name)?;
                let key = (scope, name);
                if self.move_state.first_overlap(&key, &path).is_some() {
                    return Err(self.moved_access_error(&key.1, span));
                }
                if !tracked {
                    // A plain `&mut T` local can be reborrowed by later uses.
                    // Its own storage move is recorded separately when it is
                    // placed into an aggregate.
                    return Ok(());
                }
                self.reject_borrowed_place(expr, span)?;
                if !path.is_empty() && self.has_opaque_borrowed_origin(&key) {
                    let root_type = self.scopes[scope]
                        .get(&key.1)
                        .copied()
                        .expect("tracked local exists");
                    let paths = self.reference_paths_of_root(root_type)?;
                    if paths.len() == 1 && paths[0] == path {
                        // The aggregate has exactly one reference-bearing
                        // component, so detaching its opaque origin cannot
                        // discard another live capability. A fresh assignment
                        // can then restore the component without waiting for
                        // the source binding's old loan.
                        self.detach_origin_path(&key, &Vec::new());
                    }
                }
                self.move_state.mark_moved(&key, path);
                Ok(())
            }
        }
    }

    /// Reject reads and borrows of a place whose owning aggregate has already
    /// lost the requested component. This also runs for copyable fields, which
    /// do not consume the aggregate but still need initialized storage.
    pub(super) fn ensure_place_available(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let place = self.locate_place(expr);
        match place {
            OwnedPlace::Local { scope, name, path } => {
                let key = (scope, name);
                if self.move_state.first_overlap(&key, &path).is_some() {
                    return Err(self.moved_access_error(&key.1, span));
                }
                Ok(())
            }
            OwnedPlace::UnknownIndex { scope, name, path } => {
                if !self.tracked_move_root(scope, &name)? {
                    return Ok(());
                }
                let key = (scope, name);
                if self.move_state.has_any_moved(&key, &path) {
                    return Err(at(
                        span,
                        format!(
                            "cannot access `{}` because part of it may have been moved",
                            key.1
                        ),
                    ));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn moved_access_error(&self, name: &str, span: Span) -> Diagnostic {
        at(span, format!("cannot use `{name}` after it was moved"))
    }

    /// Apply the ownership effect of assigning to a place. Assigning a whole
    /// aggregate restores all its components; assigning a field restores that
    /// field and its descendants, provided the aggregate itself still exists.
    pub(super) fn restore_assigned_place(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let place = self.locate_place(expr);
        let OwnedPlace::Local { scope, name, path } = place else {
            return Ok(());
        };
        if !self.tracked_move_root(scope, &name)? {
            return Ok(());
        }
        let key = (scope, name);
        if let Some(moved) = self.move_state.has_strict_ancestor(&key, &path) {
            let _ = moved;
            return Err(at(
                span,
                format!(
                    "cannot assign to `{}` because the aggregate containing it was moved",
                    key.1
                ),
            ));
        }
        self.move_state.restore(&key, &path);
        Ok(())
    }

    fn detach_origin_path(&mut self, key: &MoveKey, path: &MovePath) {
        let binding = self.nll.binding_id(key.0, &key.1);
        if path.is_empty() {
            if let Some(origin) = self.reference_origins.remove(key) {
                for loan in origin.referenced_loans() {
                    if self.detached_loans.insert(loan) {
                        self.nll.record_loan_use(loan);
                    }
                    self.nll.remove_carrier(loan, binding);
                }
            }
            return;
        }
        let components: Vec<OriginComponent> = path
            .iter()
            .map(|segment| match segment {
                MoveSegment::Field(name) => OriginComponent::Field(name.clone()),
                MoveSegment::Index(index) => OriginComponent::Element(*index),
            })
            .collect();
        let Some(origin) = self.reference_origins.get_mut(key) else {
            return;
        };
        let Some(removed) = origin.take_component_path(&components) else {
            return;
        };
        let after = origin.referenced_loans();
        for loan in removed.referenced_loans() {
            if after.contains(&loan) {
                continue;
            }
            if self.detached_loans.insert(loan) {
                self.nll.record_loan_use(loan);
            }
            // A sibling branch may restore the enclosing carrier snapshot, so
            // removal must happen on every detach, not only the first one.
            self.nll.remove_carrier(loan, binding);
        }
    }

    /// Convert an assignment target that projects only through fields and
    /// constant indices into an origin component path. A projection through a
    /// reference or an unknown index has no statically known component.
    pub(super) fn assignment_origin_path(expr: &Expr) -> Option<Vec<OriginComponent>> {
        fn collect(expr: &Expr, path: &mut Vec<OriginComponent>) -> bool {
            match expr {
                Expr::Variable(..) => true,
                Expr::Field { value, name, .. } => {
                    if !collect(value, path) {
                        return false;
                    }
                    path.push(OriginComponent::Field(name.clone()));
                    true
                }
                Expr::Index { array, index, .. } => {
                    if !collect(array, path) {
                        return false;
                    }
                    let Some(index) = constant_index(index) else {
                        return false;
                    };
                    path.push(OriginComponent::Element(index));
                    true
                }
                _ => false,
            }
        }
        let mut path = Vec::new();
        collect(expr, &mut path).then_some(path)
    }

    /// Destroy the old capability stored at an assignment target. The new
    /// value's origin is recorded separately after the assignment completes.
    /// A conditional assignment is recorded instead and only ends its old loan
    /// once every continuing branch overwrites the same target.
    pub(super) fn detach_assigned_place(&mut self, expr: &Expr) {
        if self.conditional_depth > 0 {
            if self.loop_contexts.is_empty()
                && let OwnedPlace::Local { scope, name, path } = self.locate_place(expr)
                && self.tracked_move_root(scope, &name).unwrap_or(false)
                && let Some(frame) = self.conditional_assignments.last_mut()
                && let Some(branch) = frame.branches.last_mut()
            {
                branch.insert(((scope, name), path));
            }
            return;
        }
        if let OwnedPlace::Local { scope, name, path } = self.locate_place(expr)
            && self.tracked_move_root(scope, &name).unwrap_or(false)
        {
            let key = (scope, name);
            self.detach_origin_path(&key, &path);
        }
    }

    /// Drop moved capabilities from their source binding's provenance after
    /// the enclosing statement has finished checking. The move state has
    /// already merged branches by then, so a component that is unavailable on
    /// every continuing path no longer keeps its old loan alive through the
    /// source aggregate.
    pub(super) fn flush_moved_origins(&mut self) {
        let moved = self.move_state.moved.clone();
        for (key, paths) in moved {
            for path in paths {
                self.detach_origin_path(&key, &path);
            }
        }
    }

    /// Record a loop-edge snapshot for ownership checking.
    pub(super) fn record_loop_move_edge(&mut self, is_break: bool) {
        let state = self.move_state.clone();
        let Some(context) = self.loop_contexts.last_mut() else {
            return;
        };
        if is_break {
            context.moves.breaks.push(state);
        } else {
            context.moves.continues.push(state);
        }
    }

    /// Validate loop backedges and merge the ownership states that can reach
    /// the loop exit. A component may be moved inside a loop only when it was
    /// already unavailable on entry (typically because this iteration restored
    /// and re-moved it), otherwise the next iteration could observe the move.
    pub(super) fn finish_loop_moves(
        &mut self,
        context: &LoopMoveContext,
        body: Option<&MoveState>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let mut backedges: Vec<&MoveState> = context.continues.iter().collect();
        if let Some(body) = body {
            backedges.push(body);
        }
        for backedge in backedges {
            for (key, paths) in &backedge.moved {
                for path in paths {
                    let already_moved = context
                        .entry
                        .moved
                        .get(key)
                        .is_some_and(|entry| entry.iter().any(|p| is_prefix(p, path)));
                    if !already_moved {
                        return Err(at(
                            span,
                            format!(
                                "cannot move `{}` in a loop because it would be used after being moved on the next iteration",
                                key.1
                            ),
                        ));
                    }
                }
            }
        }
        let mut states = vec![context.entry.clone()];
        states.extend(context.breaks.iter().cloned());
        states.extend(context.continues.iter().cloned());
        if let Some(body) = body {
            states.push(body.clone());
        }
        self.merge_move_states(states);
        Ok(())
    }
}
