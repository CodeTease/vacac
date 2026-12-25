use super::*;

/// A program point in the per-function control-flow graph. Uses and definitions
/// are attached to the point that is current while the checker walks the
/// corresponding AST node, and deferred borrow conflicts remember the point at
/// which they were observed.
pub(super) type NllNodeId = usize;

/// An interned lexical binding, identified by its scope and name exactly like
/// [`BorrowRoot::Local`].
pub(super) type NllBindingId = usize;

#[derive(Default)]
struct FlowNode {
    preds: Vec<NllNodeId>,
    succs: Vec<NllNodeId>,
    uses: Vec<NllBindingId>,
    defs: Vec<NllBindingId>,
}

/// Where a loan came from, which decides how its live region is computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoanOrigin {
    /// A loan created for a reference binding. Its region follows the bindings
    /// that carry it, so it ends at their last use.
    Binding,
    /// A loan reserved for the duration of a call's argument list.
    Temporary,
    /// A loan owned by a reference parameter; parameters are always live.
    Parameter,
}

struct LoanInfo {
    kind: BorrowKind,
    origin: LoanOrigin,
}

/// Selects the diagnostic wording for a deferred conflict. Variants carry the
/// place root name so the flow graph only has to remember the loan kind.
#[derive(Debug)]
pub(super) enum ConflictKind {
    /// A conflicting loan was found while accessing through a reference.
    Access {
        mode: AccessMode,
        name: String,
    },
    /// A write through a place that is borrowed by any loan.
    WritePlace {
        name: String,
    },
    /// A read of a place that is mutably borrowed.
    MutablePlaceAccess {
        name: String,
    },
    /// A write to a binding, with the message chosen by the loan kind.
    WriteBinding {
        name: String,
    },
    AlreadyMutablyBorrowed {
        name: String,
    },
    ImmutableBorrowBlocked,
    RawMutableAddress {
        name: String,
    },
    Capture {
        name: String,
    },
    OverlappingArguments,
    OverlappingAggregate,
}

impl ConflictKind {
    fn message(&self, kind: BorrowKind) -> String {
        match self {
            Self::Access { mode, name } => match (mode, kind) {
                (AccessMode::Read, BorrowKind::Mutable)
                | (AccessMode::Write, BorrowKind::Mutable) => {
                    format!("cannot access `{name}` while it is mutably borrowed")
                }
                (AccessMode::Write, BorrowKind::Shared) => {
                    format!("cannot modify `{name}` while it is borrowed")
                }
                (AccessMode::BorrowMutable, BorrowKind::Mutable) => {
                    format!("`{name}` is already mutably borrowed")
                }
                (AccessMode::BorrowMutable, BorrowKind::Shared) => {
                    format!("`{name}` is already borrowed")
                }
                (AccessMode::BorrowShared, BorrowKind::Mutable) => format!(
                    "cannot immutably borrow `{name}` because it is already mutably borrowed"
                ),
                (AccessMode::Read, BorrowKind::Shared)
                | (AccessMode::BorrowShared, BorrowKind::Shared) => unreachable!(),
            },
            Self::WritePlace { name } => {
                format!("cannot modify `{name}` while it is borrowed")
            }
            Self::MutablePlaceAccess { name } => {
                format!("cannot access `{name}` while it is mutably borrowed")
            }
            Self::WriteBinding { name } => match kind {
                BorrowKind::Mutable => {
                    format!("cannot access `{name}` while it is mutably borrowed")
                }
                BorrowKind::Shared => format!("cannot modify `{name}` while it is borrowed"),
            },
            Self::AlreadyMutablyBorrowed { name } => {
                format!("`{name}` is already mutably borrowed")
            }
            Self::ImmutableBorrowBlocked => {
                "cannot immutably borrow an already mutably borrowed place".to_owned()
            }
            Self::RawMutableAddress { name } => {
                format!("cannot take a mutable raw pointer to `{name}` while it is borrowed")
            }
            Self::Capture { name } => {
                format!("cannot capture `{name}` while it is mutably borrowed")
            }
            Self::OverlappingArguments => {
                "overlapping mutable references cannot be passed to the same call".to_owned()
            }
            Self::OverlappingAggregate => {
                "overlapping mutable references cannot be stored in the same aggregate".to_owned()
            }
        }
    }
}

pub(super) struct NllConflict {
    node: NllNodeId,
    span: Span,
    kind: ConflictKind,
    candidates: Vec<usize>,
}

#[derive(Clone, Copy)]
struct LoopTargets {
    /// Where `continue` resumes, which is also the back-edge target.
    header: NllNodeId,
    /// Where `break` jumps.
    exit: NllNodeId,
}

/// The per-function flow graph, reference-binding liveness inputs, and deferred
/// borrow conflicts used for non-lexical lifetimes.
///
/// The checker drives graph construction as it walks the body: every statement
/// and every branch construct creates a node, and uses of local bindings are
/// recorded against the node that is current at the time. Duplicated expression
/// checks only add redundant edges, which can over-approximate liveness but
/// never remove an edge that a real path needs.
#[derive(Default)]
pub(super) struct NllState {
    nodes: Vec<FlowNode>,
    current: Option<NllNodeId>,
    bindings: HashMap<(usize, String), NllBindingId>,
    binding_keys: Vec<(usize, String)>,
    loops: Vec<LoopTargets>,
    /// Indexed by loan id. `None` covers ids that were allocated but never
    /// registered as an active loan.
    loans: Vec<Option<LoanInfo>>,
    loan_bindings: HashMap<usize, Vec<NllBindingId>>,
    loan_uses: HashMap<usize, Vec<NllNodeId>>,
    conflicts: Vec<NllConflict>,
}

impl NllState {
    pub(super) fn reset(&mut self) {
        self.nodes.clear();
        self.current = None;
        self.bindings.clear();
        self.binding_keys.clear();
        self.loops.clear();
        self.loans.clear();
        self.loan_bindings.clear();
        self.loan_uses.clear();
        self.conflicts.clear();
        let entry = self.new_node();
        self.current = Some(entry);
    }

    pub(super) fn new_node(&mut self) -> NllNodeId {
        self.nodes.push(FlowNode::default());
        self.nodes.len() - 1
    }

    pub(super) fn current(&self) -> Option<NllNodeId> {
        self.current
    }

    pub(super) fn set_current(&mut self, node: Option<NllNodeId>) {
        self.current = node;
    }

    pub(super) fn link(&mut self, from: NllNodeId, to: NllNodeId) {
        if from == to || self.nodes[from].succs.contains(&to) {
            return;
        }
        self.nodes[from].succs.push(to);
        self.nodes[to].preds.push(from);
    }

    /// Link the current point into `to`. Does nothing when the current point is
    /// unreachable, which is how terminators stop fall-through.
    pub(super) fn link_current(&mut self, to: NllNodeId) {
        if let Some(from) = self.current {
            self.link(from, to);
        }
    }

    /// Start a new statement or construct and make it the current point.
    pub(super) fn fork(&mut self) -> NllNodeId {
        let node = self.new_node();
        self.link_current(node);
        self.current = Some(node);
        node
    }

    /// Create an unlinked root, used for lambda bodies.
    pub(super) fn new_entry(&mut self) -> NllNodeId {
        let node = self.new_node();
        self.current = Some(node);
        node
    }

    fn binding(&mut self, scope: usize, name: &str) -> NllBindingId {
        let key = (scope, name.to_owned());
        if let Some(&id) = self.bindings.get(&key) {
            return id;
        }
        let id = self.binding_keys.len();
        self.binding_keys.push(key.clone());
        self.bindings.insert(key, id);
        id
    }

    pub(super) fn record_use(&mut self, scope: usize, name: &str) {
        let Some(node) = self.current else {
            return;
        };
        let binding = self.binding(scope, name);
        if !self.nodes[node].uses.contains(&binding) {
            self.nodes[node].uses.push(binding);
        }
    }

    pub(super) fn record_def(&mut self, scope: usize, name: &str) {
        let Some(node) = self.current else {
            return;
        };
        let binding = self.binding(scope, name);
        if !self.nodes[node].defs.contains(&binding) {
            self.nodes[node].defs.push(binding);
        }
    }

    /// Record a use at the current point for every binding that carries one of
    /// `loans`. Function calls use this after evaluating all arguments so an
    /// earlier reference argument stays live through the rest of the call.
    pub(super) fn record_loan_carrier_uses(&mut self, loans: &[usize]) {
        let Some(node) = self.current else {
            return;
        };
        let mut carriers = Vec::new();
        for loan in loans {
            if let Some(bindings) = self.loan_bindings.get(loan) {
                for &binding in bindings {
                    if !carriers.contains(&binding) {
                        carriers.push(binding);
                    }
                }
            }
        }
        for binding in carriers {
            if !self.nodes[node].uses.contains(&binding) {
                self.nodes[node].uses.push(binding);
            }
        }
    }

    pub(super) fn record_loan(&mut self, id: usize, kind: BorrowKind, origin: LoanOrigin) {
        if self.loans.len() <= id {
            self.loans.resize_with(id + 1, || None);
        }
        self.loans[id] = Some(LoanInfo { kind, origin });
    }

    /// Record that `binding` carries `loan` through its reference provenance.
    pub(super) fn add_carrier(&mut self, loan: usize, binding: NllBindingId) {
        let carriers = self.loan_bindings.entry(loan).or_default();
        if !carriers.contains(&binding) {
            carriers.push(binding);
        }
    }

    pub(super) fn remove_carrier(&mut self, loan: usize, binding: NllBindingId) {
        if let Some(carriers) = self.loan_bindings.get_mut(&loan) {
            carriers.retain(|candidate| *candidate != binding);
        }
    }

    /// Mark a final use of a loan after its owning capability has been moved
    /// away. Its region reaches this point but does not continue afterward.
    pub(super) fn record_loan_use(&mut self, loan: usize) {
        if let Some(node) = self.current {
            let uses = self.loan_uses.entry(loan).or_default();
            if !uses.contains(&node) {
                uses.push(node);
            }
        }
    }

    pub(super) fn binding_id(&mut self, scope: usize, name: &str) -> NllBindingId {
        self.binding(scope, name)
    }

    pub(super) fn record_conflict(
        &mut self,
        span: Span,
        kind: ConflictKind,
        candidates: Vec<usize>,
    ) {
        debug_assert!(!candidates.is_empty());
        self.push_conflict(span, kind, candidates);
    }

    /// Record a conflict that no reference liveness can excuse, such as two
    /// overlapping mutable arguments in one call. It is still deferred so that
    /// earlier borrow conflicts are reported first.
    pub(super) fn record_unconditional_conflict(&mut self, span: Span, kind: ConflictKind) {
        self.push_conflict(span, kind, Vec::new());
    }

    fn push_conflict(&mut self, span: Span, kind: ConflictKind, candidates: Vec<usize>) {
        let Some(node) = self.current else {
            return;
        };
        self.conflicts.push(NllConflict {
            node,
            span,
            kind,
            candidates,
        });
    }

    pub(super) fn push_loop(&mut self, header: NllNodeId, exit: NllNodeId) {
        self.loops.push(LoopTargets { header, exit });
    }

    pub(super) fn pop_loop(&mut self) {
        self.loops.pop();
    }

    pub(super) fn loop_header(&self) -> Option<NllNodeId> {
        self.loops.last().map(|targets| targets.header)
    }

    pub(super) fn loop_exit(&self) -> Option<NllNodeId> {
        self.loops.last().map(|targets| targets.exit)
    }

    /// Resolve every deferred conflict against reference-binding liveness and
    /// report the first one that is still live.
    pub(super) fn finish(&mut self) -> Result<(), crate::diagnostic::Diagnostic> {
        if self.conflicts.is_empty() {
            return Ok(());
        }
        let mut needed = Vec::new();
        for conflict in &self.conflicts {
            for &loan in &conflict.candidates {
                if self
                    .loans
                    .get(loan)
                    .and_then(|info| info.as_ref())
                    .is_some_and(|info| info.origin == LoanOrigin::Binding)
                    && let Some(carriers) = self.loan_bindings.get(&loan)
                {
                    needed.extend(carriers.iter().copied());
                }
            }
        }
        needed.sort_unstable();
        needed.dedup();
        let mut live = HashMap::default();
        for binding in needed {
            live.insert(binding, self.live_nodes(binding));
        }
        let mut explicit_live = HashMap::default();
        let mut explicit_loans: Vec<usize> = self
            .conflicts
            .iter()
            .flat_map(|conflict| conflict.candidates.iter().copied())
            .filter(|loan| self.loan_uses.contains_key(loan))
            .collect();
        explicit_loans.sort_unstable();
        explicit_loans.dedup();
        for loan in explicit_loans {
            explicit_live.insert(loan, self.live_loan_nodes(loan));
        }
        for conflict in &self.conflicts {
            if conflict.candidates.is_empty() {
                return Err(at(
                    conflict.span,
                    conflict.kind.message(BorrowKind::Mutable),
                ));
            }
            for &loan in &conflict.candidates {
                if self.loan_is_live(loan, conflict.node, &live, &explicit_live) {
                    let kind = self
                        .loans
                        .get(loan)
                        .and_then(|info| info.as_ref())
                        .map(|info| info.kind)
                        .unwrap_or(BorrowKind::Mutable);
                    return Err(at(conflict.span, conflict.kind.message(kind)));
                }
            }
        }
        Ok(())
    }

    /// Nodes from which a use of `binding` is reachable without first passing
    /// through a definition of it, which is the live region of every loan the
    /// binding carries.
    fn live_nodes(&self, binding: NllBindingId) -> Vec<bool> {
        let mut live = vec![false; self.nodes.len()];
        let mut worklist = Vec::new();
        for (id, node) in self.nodes.iter().enumerate() {
            if node.uses.contains(&binding) {
                live[id] = true;
                worklist.push(id);
            }
        }
        while let Some(node) = worklist.pop() {
            for predecessor in &self.nodes[node].preds {
                let predecessor = *predecessor;
                if live[predecessor] || self.nodes[predecessor].defs.contains(&binding) {
                    continue;
                }
                live[predecessor] = true;
                worklist.push(predecessor);
            }
        }
        live
    }

    fn loan_is_live(
        &self,
        loan: usize,
        node: NllNodeId,
        live: &HashMap<NllBindingId, Vec<bool>>,
        explicit_live: &HashMap<usize, Vec<bool>>,
    ) -> bool {
        let Some(Some(info)) = self.loans.get(loan) else {
            return true;
        };
        match info.origin {
            LoanOrigin::Binding => {
                let carriers = self
                    .loan_bindings
                    .get(&loan)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let explicit = explicit_live.get(&loan);
                if carriers.is_empty() && explicit.is_none() {
                    // A binding loan whose carrier was never recorded must stay
                    // conservative rather than silently stop blocking accesses.
                    return true;
                }
                carriers
                    .iter()
                    .any(|binding| live.get(binding).is_some_and(|nodes| nodes[node]))
                    || explicit.is_some_and(|nodes| nodes[node])
            }
            LoanOrigin::Temporary | LoanOrigin::Parameter => true,
        }
    }

    /// Nodes from which an explicit final use of `loan` is reachable. Unlike a
    /// binding region there is no redefinition to stop at: the capability is
    /// consumed where the move happens and does not resume afterward.
    fn live_loan_nodes(&self, loan: usize) -> Vec<bool> {
        let mut live = vec![false; self.nodes.len()];
        for &use_node in self.loan_uses.get(&loan).into_iter().flatten() {
            // The final use consumes the capability. Nodes after that use in a
            // loop must not inherit the old loan on the next iteration, so stop
            // backward propagation at anything reachable forward from the use.
            let mut downstream = vec![false; self.nodes.len()];
            let mut forward = vec![use_node];
            while let Some(node) = forward.pop() {
                if downstream[node] {
                    continue;
                }
                downstream[node] = true;
                for successor in &self.nodes[node].succs {
                    forward.push(*successor);
                }
            }
            let mut worklist = vec![use_node];
            while let Some(node) = worklist.pop() {
                if live[node] {
                    continue;
                }
                live[node] = true;
                for predecessor in &self.nodes[node].preds {
                    let predecessor = *predecessor;
                    if downstream[predecessor] || live[predecessor] {
                        continue;
                    }
                    worklist.push(predecessor);
                }
            }
        }
        live
    }
}

impl Checker {
    /// Record a use of a local binding at the current program point.
    pub(super) fn nll_record_local_use(&mut self, name: &str) {
        if let Some((scope, _)) = self.lookup_local_with_scope(name) {
            self.nll.record_use(scope, name);
        }
    }

    pub(super) fn nll_record_local_def(&mut self, scope: usize, name: &str) {
        self.nll.record_def(scope, name);
    }

    /// Record the loans a freshly bound reference carries, so their regions
    /// follow the new binding as well as their original owners.
    pub(super) fn nll_record_reference_binding(
        &mut self,
        scope: usize,
        name: &str,
        provenance: &ReferenceProvenance,
    ) {
        let binding = self.nll.binding_id(scope, name);
        for source in &provenance.sources {
            for &loan in source.loans() {
                self.nll.add_carrier(loan, binding);
            }
        }
    }

    /// Record a loop binding as a carrier only for the fresh loans created for
    /// it, not inherited ancestor loans whose scope outlives the loop.
    pub(super) fn nll_record_reference_loans(&mut self, scope: usize, name: &str, loans: &[usize]) {
        let binding = self.nll.binding_id(scope, name);
        for &loan in loans {
            self.nll.add_carrier(loan, binding);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny graph by hand: the checker API is exercised through the
    /// end-to-end compiler tests, so these cover the dataflow itself.
    fn graph() -> NllState {
        let mut state = NllState::default();
        state.reset();
        state
    }

    fn use_at(state: &mut NllState, node: NllNodeId, binding: NllBindingId) {
        state.nodes[node].uses.push(binding);
    }

    fn def_at(state: &mut NllState, node: NllNodeId, binding: NllBindingId) {
        state.nodes[node].defs.push(binding);
    }

    #[test]
    fn loan_region_ends_at_last_use_in_straight_line_code() {
        let mut state = graph();
        let bind = state.binding_id(0, "r");
        // entry -> n1 (def r) -> n2 -> n3 (use r) -> n4
        let n1 = state.new_node();
        let n2 = state.new_node();
        let n3 = state.new_node();
        let n4 = state.new_node();
        state.link(0, n1);
        state.link(n1, n2);
        state.link(n2, n3);
        state.link(n3, n4);
        def_at(&mut state, n1, bind);
        use_at(&mut state, n3, bind);
        let live = state.live_nodes(bind);
        assert!(!live[0]);
        assert!(!live[n1]);
        assert!(live[n2]);
        assert!(live[n3]);
        assert!(!live[n4]);
    }

    #[test]
    fn loan_region_covers_branches_until_a_use_reachable_from_them() {
        let mut state = graph();
        let bind = state.binding_id(0, "r");
        // entry -> n1 (def r) -> branch -> then/else -> join -> n5
        let n1 = state.new_node();
        let branch = state.new_node();
        let then_node = state.new_node();
        let else_node = state.new_node();
        let join = state.new_node();
        let n5 = state.new_node();
        state.link(0, n1);
        state.link(n1, branch);
        state.link(branch, then_node);
        state.link(branch, else_node);
        state.link(then_node, join);
        state.link(else_node, join);
        state.link(join, n5);
        def_at(&mut state, n1, bind);
        use_at(&mut state, then_node, bind);
        let live = state.live_nodes(bind);
        assert!(live[branch], "the use is reachable from the branch");
        assert!(live[then_node]);
        assert!(
            !live[else_node],
            "the exclusive branch does not keep the loan live"
        );
        assert!(!live[join]);
        assert!(!live[n5]);
    }

    #[test]
    fn loop_back_edge_keeps_a_loan_live_throughout_the_body() {
        let mut state = graph();
        let bind = state.binding_id(0, "r");
        // entry -> n1 (def r) -> header -> body_use -> body_write -> header
        let n1 = state.new_node();
        let header = state.new_node();
        let body_use = state.new_node();
        let body_write = state.new_node();
        let exit = state.new_node();
        state.link(0, n1);
        state.link(n1, header);
        state.link(header, body_use);
        state.link(body_use, body_write);
        state.link(body_write, header);
        state.link(header, exit);
        def_at(&mut state, n1, bind);
        use_at(&mut state, body_use, bind);
        let live = state.live_nodes(bind);
        assert!(live[header]);
        assert!(live[body_use]);
        assert!(
            live[body_write],
            "the back edge makes the next iteration's use reachable from the later body point"
        );
        assert!(!live[exit]);
    }

    #[test]
    fn definitions_inside_a_loop_stop_the_region_from_escaping_the_iteration() {
        let mut state = graph();
        let bind = state.binding_id(0, "r");
        // header -> body_write -> body_def -> body_use -> header
        let header = state.new_node();
        let body_write = state.new_node();
        let body_def = state.new_node();
        let body_use = state.new_node();
        state.link(header, body_write);
        state.link(body_write, body_def);
        state.link(body_def, body_use);
        state.link(body_use, header);
        def_at(&mut state, body_def, bind);
        use_at(&mut state, body_use, bind);
        let live = state.live_nodes(bind);
        assert!(!live[body_write], "the definition cuts the back edge");
        assert!(!live[body_def]);
        assert!(live[body_use]);
    }

    #[test]
    fn binding_loans_follow_every_carrier() {
        let mut state = graph();
        let owner = state.binding_id(0, "a");
        let alias = state.binding_id(0, "b");
        let n1 = state.new_node();
        let n2 = state.new_node();
        let n3 = state.new_node();
        state.link(0, n1);
        state.link(n1, n2);
        state.link(n2, n3);
        def_at(&mut state, n1, owner);
        def_at(&mut state, n2, alias);
        // `let b = a;` uses the owner at the alias definition point.
        use_at(&mut state, n2, owner);
        use_at(&mut state, n3, alias);
        state.record_loan(7, BorrowKind::Shared, LoanOrigin::Binding);
        state.add_carrier(7, owner);
        state.add_carrier(7, alias);
        let mut live = HashMap::default();
        live.insert(owner, state.live_nodes(owner));
        live.insert(alias, state.live_nodes(alias));
        assert!(!state.loan_is_live(7, n1, &live, &HashMap::default()));
        assert!(state.loan_is_live(7, n2, &live, &HashMap::default()));
        assert!(state.loan_is_live(7, n3, &live, &HashMap::default()));
    }
}
