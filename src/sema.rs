use crate::collections::HashMap;
use crate::diagnostic::Diagnostic;
use crate::parser::{
    ArrayElementType, BinaryOp, Block, EnumDecl, Expr, Function, GlobalDecl, LambdaCapture,
    LambdaKey, MatchArm, MatchPattern, Program, Span, Stmt, StructDecl, Type, UnaryOp,
    is_prelude_enum, is_std_intrinsic, is_std_opaque_struct,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ValueType {
    I64,
    F32,
    F64,
    Bool,
    Str,
    Unit,
    Array(usize),
    Enum(usize),
    Struct(usize),
    Tuple(usize),
    Vector(usize),
    Function(usize),
    Reference(usize),
    MutableReference(usize),
    Weak(usize),
    Future(usize),
    NativeTask(usize),
    RawPointer(usize),
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FunctionShape {
    params: Vec<ValueType>,
    return_type: ValueType,
}

#[derive(Clone, Copy)]
struct ArrayShape {
    element: ArrayElementType,
    length: u32,
}

#[derive(Clone, Copy)]
struct VectorShape {
    element: ArrayElementType,
}

#[derive(Clone)]
struct Signature {
    params: Vec<ValueType>,
    return_type: ValueType,
    is_async: bool,
    return_lifetime: Option<String>,
    return_parameter_indices: Vec<usize>,
}

#[derive(Clone)]
struct SchedulingCall {
    target: String,
    arguments: Vec<Vec<usize>>,
    /// Vector allocation sites each argument may retain, so a later write
    /// through one of those handles can update this already-recorded edge.
    argument_retained_vectors: Vec<Vec<OriginSite>>,
}

type OriginSite = (Option<usize>, usize, usize);
type BindingOrigins = HashMap<(usize, String), ReferenceProvenance>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum OriginComponent {
    Field(String),
    Element(usize),
    Payload(String, usize),
}

/// Which arguments or environment a function value may take capture origins
/// from when it returns another function-bearing value.
///
/// Function types erase lifetime names, so a value of function type does not
/// identify the body that will run. The effect is attached to the function
/// value's provenance and travels with copies, fields, and bindings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CaptureEffect {
    /// Argument positions whose captures may flow into the result.
    parameters: Vec<usize>,
    /// The result may capture a reference already held by this function value's
    /// environment. This matters for returned closures that close over an
    /// enclosing function's parameters.
    environment: bool,
    /// The body is unavailable or recursive, so every argument and the
    /// environment are possible sources.
    all: bool,
}

impl CaptureEffect {
    fn all() -> Self {
        Self {
            all: true,
            ..Self::default()
        }
    }

    fn merge(mut self, other: Self) -> Self {
        self.all |= other.all;
        self.environment |= other.environment;
        for index in other.parameters {
            if !self.parameters.contains(&index) {
                self.parameters.push(index);
            }
        }
        self.parameters.sort_unstable();
        self
    }

    fn add_parameter(&mut self, index: usize) {
        if !self.parameters.contains(&index) {
            self.parameters.push(index);
        }
    }

    fn add_environment(&mut self) {
        self.environment = true;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReferenceProvenance {
    sources: Vec<ReferenceSource>,
    components: Option<HashMap<OriginComponent, Self>>,
    // A definite allocation site for a vector handle. Copies preserve this
    // identity; merging different or opaque handles discards it.
    vector_site: Option<OriginSite>,
    // Vector allocation sites whose storage this value may reach, even when its
    // static type hides them behind a future environment or an aggregate.
    retained_vectors: Vec<OriginSite>,
    // For a function value, which of its call arguments may contribute capture
    // origins to a returned function-bearing value. `None` means the value is
    // not a function or its effect was lost; call sites then use `All`.
    capture_effect: Option<CaptureEffect>,
    // True when the final loan on each source is the capability owned by this
    // value rather than an ancestor loan. Binding a moved value replaces that
    // capability with a fresh loan for its new owner.
    owned_capability: bool,
    // True when this value may hold a function value, itself or inside one of
    // its components. Only such values need a capture effect: on anything else
    // a missing `capture_effect` means "carries no function value", not "the
    // body is unknown", so merging must not widen it to `All`. Origins built
    // without type knowledge stay `true`.
    may_hold_function: bool,
}

impl Default for ReferenceProvenance {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            components: None,
            vector_site: None,
            retained_vectors: Vec::new(),
            capture_effect: None,
            owned_capability: false,
            // Without type knowledge the value could still be a function, so a
            // missing effect has to keep widening.
            may_hold_function: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BorrowKind {
    Shared,
    Mutable,
}

impl BorrowKind {
    fn conflicts_with(self, access: AccessMode) -> bool {
        match self {
            Self::Mutable => true,
            Self::Shared => matches!(access, AccessMode::Write | AccessMode::BorrowMutable),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessMode {
    Read,
    Write,
    BorrowShared,
    BorrowMutable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveLoan {
    id: usize,
    place: BorrowPlace,
    kind: BorrowKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ReferenceSource {
    Parameter {
        index: usize,
        lifetime: Option<String>,
        place: BorrowPlace,
        loans: Vec<usize>,
    },
    Borrowed {
        place: BorrowPlace,
        loans: Vec<usize>,
        /// True when the value came from an existing reference or a call that
        /// promises to preserve one. Fresh owner borrows stay false so they
        /// cannot escape through an `if`/`match` expression.
        derived: bool,
    },
    Unknown,
    /// A reference into immutable global/static storage.
    Static,
}

impl ReferenceSource {
    fn loans(&self) -> &[usize] {
        match self {
            Self::Parameter { loans, .. } | Self::Borrowed { loans, .. } => loans,
            Self::Unknown | Self::Static => &[],
        }
    }

    fn loans_mut(&mut self) -> Option<&mut Vec<usize>> {
        match self {
            Self::Parameter { loans, .. } | Self::Borrowed { loans, .. } => Some(loans),
            Self::Unknown | Self::Static => None,
        }
    }

    fn place(&self) -> Option<&BorrowPlace> {
        match self {
            Self::Parameter { place, .. } | Self::Borrowed { place, .. } => Some(place),
            Self::Unknown | Self::Static => None,
        }
    }

    fn place_mut(&mut self) -> Option<&mut BorrowPlace> {
        match self {
            Self::Parameter { place, .. } | Self::Borrowed { place, .. } => Some(place),
            Self::Unknown | Self::Static => None,
        }
    }

    fn as_derived(&mut self) {
        if let Self::Borrowed { derived, .. } = self {
            *derived = true;
        }
    }
}

/// Product of incoming and accumulated source counts above which source
/// deduplication switches from a linear scan to a hash set. Small merges stay on
/// the cheap path; large ones stop paying a quadratic scan.
const HASH_DEDUP_THRESHOLD: usize = 1024;

/// Whether a missing capture effect on a merged path has to widen to `All`.
/// Only values that may hold a function value can lose a body summary; a path
/// known to carry no function value has no body to lose.
fn widen_missing(may_hold_function: bool) -> bool {
    may_hold_function
}

impl ReferenceProvenance {
    fn parameter(index: usize, lifetime: Option<String>, loan_id: usize, callable: usize) -> Self {
        Self {
            sources: vec![ReferenceSource::Parameter {
                index,
                lifetime,
                place: BorrowPlace::parameter(callable, index),
                loans: vec![loan_id],
            }],
            ..Self::default()
        }
    }

    fn borrowed(place: BorrowPlace) -> Self {
        Self {
            sources: vec![ReferenceSource::Borrowed {
                place,
                loans: Vec::new(),
                derived: false,
            }],
            ..Self::default()
        }
    }

    fn statically_borrowed() -> Self {
        Self {
            sources: vec![ReferenceSource::Static],
            ..Self::default()
        }
    }

    fn unknown() -> Self {
        Self {
            sources: vec![ReferenceSource::Unknown],
            ..Self::default()
        }
    }

    /// An origin for a value whose type is known to carry no function value,
    /// so a missing capture effect must stay missing instead of widening.
    fn function_free() -> Self {
        let mut origin = Self::default();
        origin.mark_function_free();
        origin
    }

    /// Record that this value's type carries no function value, itself or in
    /// any component. Such a value cannot lose a body summary, so a missing
    /// capture effect stays exact. An effect that is already attached is kept:
    /// it can only make the value more conservative.
    fn mark_function_free(&mut self) {
        self.may_hold_function = false;
        if let Some(components) = &mut self.components {
            for child in components.values_mut() {
                child.mark_function_free();
            }
        }
    }

    fn with_capture_effect(mut self, effect: CaptureEffect) -> Self {
        self.set_capture_effect(effect);
        self
    }

    fn record_retained_vectors(&mut self, sites: impl IntoIterator<Item = OriginSite>) {
        for site in sites {
            if !self.retained_vectors.contains(&site) {
                self.retained_vectors.push(site);
            }
        }
    }

    fn collect_retained_vector_sites(&self, out: &mut Vec<OriginSite>) {
        if let Some(site) = self.vector_site
            && !out.contains(&site)
        {
            out.push(site);
        }
        for site in &self.retained_vectors {
            if !out.contains(site) {
                out.push(*site);
            }
        }
        if let Some(components) = &self.components {
            for child in components.values() {
                child.collect_retained_vector_sites(out);
            }
        }
    }

    fn retained_vector_sites(&self) -> Vec<OriginSite> {
        let mut sites = Vec::new();
        self.collect_retained_vector_sites(&mut sites);
        sites
    }

    fn retains_any_vector_site(&self, sites: &[OriginSite]) -> bool {
        self.vector_site.is_some_and(|site| sites.contains(&site))
            || self
                .retained_vectors
                .iter()
                .any(|site| sites.contains(site))
            || self.components.as_ref().is_some_and(|components| {
                components
                    .values()
                    .any(|child| child.retains_any_vector_site(sites))
            })
    }

    fn merge_origin_metadata(&mut self, other: &Self) {
        self.include_sources(other.sources.iter().cloned());
        self.may_hold_function |= other.may_hold_function;
        let mut effect = other.capture_effect.clone();
        if let Some(current) = self.capture_effect.take() {
            effect = Some(match effect {
                Some(effect) => current.merge(effect),
                None => current,
            });
        }
        self.capture_effect = effect;
        let sites = other.retained_vector_sites();
        self.record_retained_vectors(sites);
    }

    /// Extend every flat origin node that reaches one of `sites` with the
    /// provenance introduced by a vector write, rebuilding aggregate summaries
    /// from their components afterwards.
    fn extend_retained_vector_origins(&mut self, sites: &[OriginSite], bound: &Self) -> bool {
        let direct = self.retains_any_vector_site(sites);
        let mut child_changed = false;
        if let Some(components) = &mut self.components {
            for child in components.values_mut() {
                child_changed |= child.extend_retained_vector_origins(sites, bound);
            }
            if child_changed {
                let remaining: Vec<ReferenceSource> = components
                    .values()
                    .flat_map(|child| child.sources.iter().cloned())
                    .collect();
                let mut effect: Option<CaptureEffect> = None;
                let mut may_hold_function = self.may_hold_function;
                for child in components.values() {
                    may_hold_function |= child.may_hold_function;
                    if let Some(child_effect) = &child.capture_effect {
                        effect = Some(match effect {
                            Some(current) => current.merge(child_effect.clone()),
                            None => child_effect.clone(),
                        });
                    }
                }
                self.capture_effect = effect;
                self.may_hold_function = may_hold_function;
                self.sources.clear();
                self.include_sources(remaining);
            }
        }
        if direct {
            self.merge_origin_metadata(bound);
        }
        direct || child_changed
    }

    fn set_capture_effect(&mut self, effect: CaptureEffect) {
        self.may_hold_function = true;
        self.capture_effect = Some(effect.clone());
        if let Some(components) = &mut self.components {
            for child in components.values_mut() {
                child.set_capture_effect(effect.clone());
            }
        }
    }

    fn merge_capture_effect(&mut self, effect: CaptureEffect) {
        // A component that cannot hold a function value never needs an effect:
        // its missing effect means "no function value here", not "an unknown
        // body". Widening it would poison the parent summary that is rebuilt
        // from the components, even when the function-bearing component has a
        // precise summary.
        if !self.may_hold_function && self.capture_effect.is_none() {
            return;
        }
        self.may_hold_function = true;
        self.capture_effect = Some(match self.capture_effect.take() {
            Some(current) => current.merge(effect.clone()),
            None => effect.clone().merge(CaptureEffect::all()),
        });
        if let Some(components) = &mut self.components {
            for child in components.values_mut() {
                child.merge_capture_effect(effect.clone());
            }
        }
    }

    fn product(components: HashMap<OriginComponent, Self>) -> Self {
        // An aggregate holds a function value only through its components.
        let mut result = Self {
            may_hold_function: false,
            ..Self::default()
        };
        let mut effect: Option<CaptureEffect> = None;
        let mut retained_vectors = Vec::new();
        for child in components.values() {
            result.include_sources(child.sources.iter().cloned());
            result.may_hold_function |= child.may_hold_function;
            child.collect_retained_vector_sites(&mut retained_vectors);
            if let Some(child_effect) = &child.capture_effect {
                effect = Some(match effect {
                    Some(current) => current.merge(child_effect.clone()),
                    None => child_effect.clone(),
                });
            }
        }
        result.capture_effect = effect;
        result.components = Some(components);
        result.record_retained_vectors(retained_vectors);
        result
    }

    fn project(&self, component: &OriginComponent) -> Self {
        match &self.components {
            Some(components) => {
                let mut origin = components.get(component).cloned().unwrap_or_default();
                // Projected handles can be replaced by a write through another
                // place. Use the conservative alias check for those handles.
                origin.vector_site = None;
                origin
            }
            None => Self {
                sources: self.sources.clone(),
                capture_effect: self.capture_effect.clone(),
                owned_capability: self.owned_capability,
                may_hold_function: self.may_hold_function,
                retained_vectors: self.retained_vectors.clone(),
                ..Self::default()
            },
        }
    }

    /// Origin of an arbitrary element of an array/vector value. Every possible
    /// element contributes so a loop binding cannot drop the captures of the
    /// element it may hold.
    fn element_origin(&self) -> Self {
        let Some(components) = &self.components else {
            return Self {
                sources: self.sources.clone(),
                capture_effect: self.capture_effect.clone(),
                owned_capability: self.owned_capability,
                may_hold_function: self.may_hold_function,
                retained_vectors: self.retained_vectors.clone(),
                ..Self::default()
            };
        };
        let mut elements = components
            .iter()
            .filter(|(component, _)| matches!(component, OriginComponent::Element(_)))
            .map(|(_, child)| child);
        let Some(first) = elements.next() else {
            return Self {
                sources: self.sources.clone(),
                capture_effect: self.capture_effect.clone(),
                owned_capability: self.owned_capability,
                may_hold_function: self.may_hold_function,
                retained_vectors: self.retained_vectors.clone(),
                ..Self::default()
            };
        };
        let mut origin = first.clone();
        origin.include_sources(self.sources.iter().cloned());
        // An element that cannot hold a function value keeps a missing effect
        // instead of inheriting the value's effect as an unknown body.
        if origin.may_hold_function
            && let Some(effect) = &self.capture_effect
        {
            origin.capture_effect = Some(match origin.capture_effect.take() {
                Some(current) => current.merge(effect.clone()),
                None => effect.clone().merge(CaptureEffect::all()),
            });
        }
        origin.owned_capability |= self.owned_capability;
        let parent_sites = self.retained_vector_sites();
        origin.record_retained_vectors(parent_sites);
        for child in elements {
            origin.extend(child.clone());
        }
        origin
    }

    fn mark_owned_capability(&mut self) {
        self.owned_capability = true;
        if let Some(children) = &mut self.components {
            for child in children.values_mut() {
                child.mark_owned_capability();
            }
        }
    }

    fn clear_owned_capability(&mut self) {
        self.owned_capability = false;
        if let Some(children) = &mut self.components {
            for child in children.values_mut() {
                child.clear_owned_capability();
            }
        }
    }

    /// Remove each owned capability loan before a moved value is rebound. The
    /// remaining earlier loans are ancestors that must stay live, such as the
    /// parent of a reborrow stored inside the moved aggregate.
    fn strip_owned_capabilities(&mut self) {
        if self.owned_capability {
            for source in &mut self.sources {
                if let Some(loans) = source.loans_mut() {
                    loans.pop();
                }
            }
            self.owned_capability = false;
        }
        if let Some(children) = &mut self.components {
            for child in children.values_mut() {
                child.strip_owned_capabilities();
            }
        }
    }

    /// Remove the origin at `path` from a product-origin and return it. The
    /// flat source list is rebuilt from the remaining components so a detached
    /// mutable-reference capability no longer keeps its old loan alive through
    /// this binding.
    fn take_component_path(&mut self, path: &[OriginComponent]) -> Option<Self> {
        let components = self.components.as_mut()?;
        let (first, rest) = path.split_first()?;
        let removed = if rest.is_empty() {
            components.remove(first)
        } else {
            components.get_mut(first).and_then(|child| {
                let removed = child.take_component_path(rest)?;
                Some(removed)
            })
        }?;
        let remaining: Vec<ReferenceSource> = components
            .values()
            .flat_map(|child| child.sources.iter().cloned())
            .collect();
        let mut effect: Option<CaptureEffect> = None;
        let mut may_hold_function = self.may_hold_function;
        for child in components.values() {
            may_hold_function |= child.may_hold_function;
            if let Some(child_effect) = &child.capture_effect {
                effect = Some(match effect {
                    Some(current) => current.merge(child_effect.clone()),
                    None => child_effect.clone(),
                });
            }
        }
        self.capture_effect = effect;
        self.may_hold_function = may_hold_function;
        self.sources.clear();
        self.include_sources(remaining);
        Some(removed)
    }

    fn set_component_path(&mut self, path: &[OriginComponent], origin: Self) {
        let origin_sites = origin.retained_vector_sites();
        let Some((first, rest)) = path.split_first() else {
            *self = origin;
            return;
        };
        if self.components.is_none() {
            self.may_hold_function |= origin.may_hold_function;
            self.include_sources(origin.sources);
            if let Some(effect) = origin.capture_effect {
                self.capture_effect = Some(match self.capture_effect.take() {
                    Some(current) => current.merge(effect),
                    None => effect,
                });
            }
            self.record_retained_vectors(origin_sites);
            return;
        }
        let components = self.components.as_mut().unwrap();
        if rest.is_empty() {
            components.insert(first.clone(), origin);
        } else {
            let child = components.entry(first.clone()).or_default();
            child.set_component_path(rest, origin);
        }
        let remaining: Vec<ReferenceSource> = components
            .values()
            .flat_map(|child| child.sources.iter().cloned())
            .collect();
        let mut effect: Option<CaptureEffect> = None;
        let mut may_hold_function = self.may_hold_function;
        for child in components.values() {
            may_hold_function |= child.may_hold_function;
            if let Some(child_effect) = &child.capture_effect {
                effect = Some(match effect {
                    Some(current) => current.merge(child_effect.clone()),
                    None => child_effect.clone(),
                });
            }
        }
        self.capture_effect = effect;
        self.may_hold_function = may_hold_function;
        self.sources.clear();
        self.include_sources(remaining);
        self.record_retained_vectors(origin_sites);
    }

    fn referenced_loans(&self) -> Vec<usize> {
        let mut loans = Vec::new();
        for source in &self.sources {
            for &loan in source.loans() {
                if !loans.contains(&loan) {
                    loans.push(loan);
                }
            }
        }
        if let Some(components) = &self.components {
            for child in components.values() {
                for loan in child.referenced_loans() {
                    if !loans.contains(&loan) {
                        loans.push(loan);
                    }
                }
            }
        }
        loans
    }

    fn extend(&mut self, other: Self) {
        let other_retained = other.retained_vector_sites();
        let ReferenceProvenance {
            sources: other_sources,
            components: other_components,
            capture_effect: other_effect,
            owned_capability: other_owned,
            vector_site: other_vector_site,
            retained_vectors: _,
            may_hold_function: other_may_hold_function,
        } = other;
        let merged_owned = if self.sources.is_empty() && self.components.is_none() {
            other_owned
        } else {
            self.owned_capability && other_owned
        };
        self.record_retained_vectors(other_retained);
        if self.vector_site != other_vector_site {
            self.vector_site = None;
        }
        let self_may_hold_function = self.may_hold_function;
        let self_effect = self.capture_effect.take();
        match (&mut self.components, other_components) {
            (Some(left), Some(right)) => {
                for (key, child) in right {
                    left.entry(key)
                        .and_modify(|existing| existing.extend(child.clone()))
                        .or_insert(child);
                }
            }
            (None, Some(right)) if self.sources.is_empty() => {
                let mut right = right;
                // A flat branch has no component map, so its effect applies
                // to every component projection from the adopted map.
                match (self_effect.as_ref(), other_effect.as_ref()) {
                    (Some(effect), Some(_)) => {
                        for child in right.values_mut() {
                            child.merge_capture_effect(effect.clone());
                        }
                    }
                    // A side whose effect is missing could be any function
                    // body, so widen the adopted components. A side that
                    // cannot hold a function value has no body to lose.
                    (Some(_), None) if widen_missing(other_may_hold_function) => {
                        for child in right.values_mut() {
                            child.merge_capture_effect(CaptureEffect::all());
                        }
                    }
                    (None, Some(_)) if widen_missing(self_may_hold_function) => {
                        for child in right.values_mut() {
                            child.merge_capture_effect(CaptureEffect::all());
                        }
                    }
                    _ => {}
                }
                self.components = Some(right);
            }
            (Some(left), None) if other_sources.is_empty() => {
                match (self_effect.as_ref(), other_effect.as_ref()) {
                    (Some(_), Some(effect)) => {
                        for child in left.values_mut() {
                            child.merge_capture_effect(effect.clone());
                        }
                    }
                    (Some(_), None) if widen_missing(other_may_hold_function) => {
                        for child in left.values_mut() {
                            child.merge_capture_effect(CaptureEffect::all());
                        }
                    }
                    (None, Some(_)) if widen_missing(self_may_hold_function) => {
                        for child in left.values_mut() {
                            child.merge_capture_effect(CaptureEffect::all());
                        }
                    }
                    _ => {}
                }
            }
            (Some(_), None) => self.components = None,
            _ => {}
        }
        if let Some(components) = &self.components {
            let mut effect: Option<CaptureEffect> = None;
            let mut may_hold_function = self_may_hold_function || other_may_hold_function;
            for child in components.values() {
                may_hold_function |= child.may_hold_function;
                if let Some(child_effect) = &child.capture_effect {
                    effect = Some(match effect {
                        Some(current) => current.merge(child_effect.clone()),
                        None => child_effect.clone(),
                    });
                }
            }
            self.capture_effect = effect;
            self.may_hold_function = may_hold_function;
        } else {
            self.capture_effect = match (self_effect, other_effect) {
                (Some(left), Some(right)) => Some(left.merge(right)),
                // An effect that is missing on one path could be any function
                // body, so do not narrow the merged value. A path known to
                // carry no function value cannot be such a body.
                (Some(effect), None) => {
                    if widen_missing(other_may_hold_function) {
                        Some(effect.merge(CaptureEffect::all()))
                    } else {
                        Some(effect)
                    }
                }
                (None, Some(effect)) => {
                    if widen_missing(self_may_hold_function) {
                        Some(effect.merge(CaptureEffect::all()))
                    } else {
                        Some(effect)
                    }
                }
                (None, None) => None,
            };
            self.may_hold_function = self_may_hold_function || other_may_hold_function;
        }
        self.include_sources(other_sources);
        self.owned_capability = merged_owned;
    }

    fn include_sources(&mut self, sources: impl IntoIterator<Item = ReferenceSource>) {
        let sources: Vec<ReferenceSource> = sources.into_iter().collect();
        if sources.is_empty() {
            return;
        }
        // Deduplication is a linear scan per source, which is fine for the small
        // merges this compiler usually sees but quadratic when one origin
        // accumulates thousands of sources. Past a threshold, deduplicate with a
        // hash set instead: the resulting source order is unchanged.
        if sources.len() * self.sources.len() < HASH_DEDUP_THRESHOLD {
            for source in sources {
                if !self.sources.contains(&source) {
                    self.sources.push(source);
                }
            }
            return;
        }
        let mut seen: crate::collections::HashSet<ReferenceSource> =
            self.sources.iter().cloned().collect();
        for source in sources {
            if seen.insert(source.clone()) {
                self.sources.push(source);
            }
        }
    }

    fn for_each_source(&mut self, visit: &mut impl FnMut(&mut ReferenceSource)) {
        self.sources.iter_mut().for_each(&mut *visit);
        if let Some(children) = &mut self.components {
            for child in children.values_mut() {
                child.for_each_source(visit);
            }
        }
    }

    fn map_places(&mut self, mut map: impl FnMut(&mut BorrowPlace)) {
        self.for_each_source(&mut |source| match source {
            ReferenceSource::Parameter { place, .. } | ReferenceSource::Borrowed { place, .. } => {
                map(place)
            }
            ReferenceSource::Unknown | ReferenceSource::Static => {}
        });
    }

    /// Forget loans that ended with a block scope. Keep every source place and
    /// the loans inherited from enclosing scopes, so origins that escape an
    /// `if`/`match` still block their actual ancestors.
    fn remove_loans(&mut self, exited: &[usize]) {
        let mut lost_owned_capability = false;
        self.for_each_source(&mut |source| {
            if let Some(loans) = source.loans_mut() {
                if loans.last().is_some_and(|loan| exited.contains(loan)) {
                    lost_owned_capability = true;
                }
                loans.retain(|loan| !exited.contains(loan));
            }
        });
        if lost_owned_capability {
            self.clear_owned_capability();
        }
    }

    fn into_derived(mut self) -> Self {
        self.for_each_source(&mut ReferenceSource::as_derived);
        self
    }

    fn is_unknown(&self) -> bool {
        self.sources
            .iter()
            .any(|source| matches!(source, ReferenceSource::Unknown))
    }

    /// Whether this origin describes a value that can keep loans alive on its
    /// own: it may hold a function value, it summarizes a function body, or it
    /// carries reference sources. An origin with none of those describes a
    /// value that a borrow of it cannot leak anything from, so it need not
    /// travel with the borrow.
    fn carries_pointee_provenance(&self) -> bool {
        self.may_hold_function || self.capture_effect.is_some() || !self.sources.is_empty()
    }
}

/// A place borrowed by a safe reference. The root identifies a particular
/// lexical binding, not just its spelling, and projections retain enough
/// structure for precise overlap checks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BorrowPlace {
    root: BorrowRoot,
    projections: Vec<BorrowProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum BorrowRoot {
    Local { scope_index: usize, name: String },
    Parameter { callable: usize, index: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum BorrowProjection {
    Field(String),
    Index(Option<i64>),
    Payload(String, usize),
    /// A subplace that is not known at the use site, such as the pointee of a
    /// reference returned from a call. Later projections must not narrow it.
    Unknown,
}

impl BorrowPlace {
    fn parameter(callable: usize, index: usize) -> Self {
        Self {
            root: BorrowRoot::Parameter { callable, index },
            projections: Vec::new(),
        }
    }

    fn local(scope_index: usize, name: impl Into<String>) -> Self {
        Self {
            root: BorrowRoot::Local {
                scope_index,
                name: name.into(),
            },
            projections: Vec::new(),
        }
    }

    fn root_name(&self) -> &str {
        match &self.root {
            BorrowRoot::Local { name, .. } => name,
            BorrowRoot::Parameter { .. } => "reference parameter",
        }
    }

    fn with_projections(mut self, projections: Vec<BorrowProjection>) -> Self {
        self.projections = projections;
        self
    }

    fn overlaps(&self, other: &Self) -> bool {
        if self.root != other.root {
            return false;
        }

        for (left, right) in self.projections.iter().zip(&other.projections) {
            match (left, right) {
                (BorrowProjection::Field(left), BorrowProjection::Field(right))
                    if left == right => {}
                (BorrowProjection::Index(Some(left)), BorrowProjection::Index(Some(right)))
                    if left == right => {}
                (
                    BorrowProjection::Payload(left_variant, left_index),
                    BorrowProjection::Payload(right_variant, right_index),
                ) if left_variant == right_variant && left_index == right_index => {}
                (BorrowProjection::Field(_), BorrowProjection::Field(_))
                | (BorrowProjection::Index(Some(_)), BorrowProjection::Index(Some(_))) => {
                    return false;
                }
                (
                    BorrowProjection::Payload(left_variant, _),
                    BorrowProjection::Payload(right_variant, _),
                ) if left_variant == right_variant => {
                    return false;
                }
                // An unknown index or projection, or different projection
                // kinds, may refer to the same memory. Remain conservative.
                _ => return true,
            }
        }

        // A place overlaps any of its descendants (for example `point` and
        // `point.x`).
        true
    }
}

struct Checker {
    signatures: HashMap<String, Signature>,
    scopes: Vec<HashMap<String, ValueType>>,
    immutable_scopes: Vec<crate::collections::HashSet<String>>,
    loans: Vec<Vec<ActiveLoan>>,
    next_loan_id: usize,
    current_callable_id: usize,
    next_callable_id: usize,
    reference_origins: BindingOrigins,
    reference_targets_in_progress: crate::collections::HashSet<ValueType>,
    reference_checks_in_progress: crate::collections::HashSet<ValueType>,
    reference_kinds: HashMap<ValueType, (bool, bool)>,
    /// Whether an aggregate type carries a function value anywhere inside it.
    /// Computed lazily because several checks ask the same question per
    /// parameter and per call argument.
    function_flags: HashMap<ValueType, bool>,
    expression_reference_origins: HashMap<(Option<usize>, usize, usize), ReferenceProvenance>,
    checked_expression_types: HashMap<*const Expr, ValueType>,
    loop_scopes: Vec<crate::collections::HashSet<String>>,
    loop_contexts: Vec<LoopContext>,
    current_return_type: ValueType,
    return_lifetime: Option<String>,
    /// True while checking a lambda or another inferred return contract whose
    /// reference origins are matched by callable and parameter index instead of
    /// a named lifetime.
    return_lifetime_elided: bool,
    /// True only while checking an async function body, where `await` is legal.
    current_function_is_async: bool,
    return_parameter_indices: Vec<usize>,
    /// Declared parameter types of the callable being checked, indexed like
    /// `parameter_loan`. Reading a reference out of a parameter's pointee needs
    /// the declared types to tell which lifetime that reference names.
    parameter_types: Vec<Type>,
    /// Lifetime parameters the callable being checked declares. A projected
    /// reference only keeps a lifetime this scope declares.
    callable_lifetimes: Vec<String>,
    enum_ids: HashMap<String, usize>,
    enums: Vec<EnumDecl>,
    struct_ids: HashMap<String, usize>,
    structs: Vec<StructDecl>,
    tuple_shapes: Vec<Vec<ValueType>>,
    tuple_shape_ids: HashMap<Vec<ValueType>, usize>,
    array_shapes: Vec<ArrayShape>,
    array_shape_ids: HashMap<(ArrayElementType, u32), usize>,
    vector_shapes: Vec<VectorShape>,
    vector_shape_ids: HashMap<ArrayElementType, usize>,
    function_shapes: Vec<FunctionShape>,
    function_shape_ids: HashMap<FunctionShape, usize>,
    reference_types: Vec<ValueType>,
    reference_type_ids: HashMap<ValueType, usize>,
    mutable_reference_types: Vec<ValueType>,
    mutable_reference_type_ids: HashMap<ValueType, usize>,
    weak_types: Vec<ValueType>,
    weak_type_ids: HashMap<ValueType, usize>,
    future_types: Vec<ValueType>,
    future_type_ids: HashMap<ValueType, usize>,
    native_task_types: Vec<ValueType>,
    native_task_type_ids: HashMap<ValueType, usize>,
    raw_pointer_types: Vec<(ValueType, bool)>,
    raw_pointer_type_ids: HashMap<(ValueType, bool), usize>,
    allow_shared_borrow: bool,
    allow_mutable_borrow_initializer: bool,
    lambda_scope_boundaries: Vec<usize>,
    lambda_capture_scopes: Vec<Vec<LambdaCapture>>,
    lambda_capture_borrow_snapshots: Vec<Vec<Vec<ActiveLoan>>>,
    lambda_captures: HashMap<LambdaKey, Vec<LambdaCapture>>,
    /// Capture effect of every named function body checked so far. A missing
    /// entry is treated as `CaptureEffect::all()` at call sites.
    function_capture_effects: HashMap<String, CaptureEffect>,
    /// Parameter positions of each function whose values may be passed to
    /// `task::spawn`, directly or through user-defined wrappers.
    function_scheduling_effects: HashMap<String, Vec<usize>>,
    /// Call edges collected on the first pass to propagate scheduling effects
    /// through wrappers regardless of declaration order.
    function_scheduling_calls: HashMap<String, Vec<SchedulingCall>>,
    /// Current function parameter indices flowing into each local binding
    /// while scheduling effects are collected.
    scheduling_origins: HashMap<(usize, String), Vec<usize>>,
    /// Scheduling sources recorded for scope-local variable uses while effect
    /// summary passes check their bodies, so a match/if expression result can
    /// still forward those sources after the branch scope is popped.
    expression_scheduling_origins: HashMap<*const Expr, Vec<usize>>,
    /// True during speculative scheduling-only body walks used to converge
    /// loop-carried parameter sources before checking the loop normally.
    scheduling_prepass: bool,
    /// Vector sites retained by futures already passed to `task::spawn` in the
    /// current function, so a later write cannot hide a new local borrow.
    spawned_future_vectors: Vec<Vec<OriginSite>>,
    /// Accumulator for the function or lambda body currently being checked.
    /// Every checked return value that contains a function value contributes
    /// its parameter origins here.
    current_capture_effect: CaptureEffect,
    /// First pass used only to summarize capture effects before enforcing
    /// provenance rules. Effect-dependent diagnostics are deferred so a
    /// forward-referenced callee cannot make an earlier caller overly
    /// conservative.
    collecting_effects: bool,
    nll: nll::NllState,
    current_function_owner: String,
    module_context: String,
    function_visibility: HashMap<String, (String, bool)>,
    global_declarations: HashMap<String, GlobalDecl>,
    global_types: HashMap<String, ValueType>,
    global_states: HashMap<String, u8>,
    move_state: ownership::MoveState,
    conditional_depth: usize,
    conditional_assignments: Vec<ownership::ConditionalAssignments>,
    detached_loans: crate::collections::HashSet<usize>,
}

struct LoopContext {
    value_loop: bool,
    result_type: Option<ValueType>,
    break_origins: Vec<BindingOrigins>,
    continue_origins: Vec<BindingOrigins>,
    /// Provenance of each reachable value `break`, joined into the loop
    /// expression's result the same way `if` branches are.
    break_value_origins: Vec<ReferenceProvenance>,
    enclosing_scopes: usize,
    /// Loan scopes open when the loop was entered. Every loan created in a
    /// scope at or after this depth dies when a `break` leaves the loop, so a
    /// break value must not carry it outward.
    enclosing_loans: usize,
    moves: ownership::LoopMoveContext,
}

impl Checker {
    fn new() -> Self {
        Self {
            signatures: HashMap::default(),
            scopes: Vec::new(),
            immutable_scopes: Vec::new(),
            loans: Vec::new(),
            next_loan_id: 0,
            current_callable_id: 0,
            next_callable_id: 0,
            reference_origins: HashMap::default(),
            reference_targets_in_progress: crate::collections::HashSet::default(),
            reference_checks_in_progress: crate::collections::HashSet::default(),
            reference_kinds: HashMap::default(),
            function_flags: HashMap::default(),
            expression_reference_origins: HashMap::default(),
            checked_expression_types: HashMap::default(),
            loop_scopes: Vec::new(),
            loop_contexts: Vec::new(),
            current_return_type: ValueType::Unit,
            return_lifetime: None,
            return_lifetime_elided: false,
            current_function_is_async: false,
            return_parameter_indices: Vec::new(),
            parameter_types: Vec::new(),
            callable_lifetimes: Vec::new(),
            enum_ids: HashMap::default(),
            enums: Vec::new(),
            struct_ids: HashMap::default(),
            structs: Vec::new(),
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
            mutable_reference_types: Vec::new(),
            mutable_reference_type_ids: HashMap::default(),
            weak_types: Vec::new(),
            weak_type_ids: HashMap::default(),
            future_types: Vec::new(),
            future_type_ids: HashMap::default(),
            native_task_types: Vec::new(),
            native_task_type_ids: HashMap::default(),
            raw_pointer_types: Vec::new(),
            raw_pointer_type_ids: HashMap::default(),
            allow_shared_borrow: false,
            allow_mutable_borrow_initializer: false,
            lambda_scope_boundaries: Vec::new(),
            lambda_capture_scopes: Vec::new(),
            lambda_capture_borrow_snapshots: Vec::new(),
            lambda_captures: HashMap::default(),
            function_capture_effects: HashMap::default(),
            function_scheduling_effects: HashMap::default(),
            function_scheduling_calls: HashMap::default(),
            scheduling_origins: HashMap::default(),
            expression_scheduling_origins: HashMap::default(),
            scheduling_prepass: false,
            spawned_future_vectors: Vec::new(),
            current_capture_effect: CaptureEffect::default(),
            collecting_effects: false,
            nll: nll::NllState::default(),
            current_function_owner: String::new(),
            module_context: String::new(),
            function_visibility: HashMap::default(),
            global_declarations: HashMap::default(),
            global_types: HashMap::default(),
            global_states: HashMap::default(),
            move_state: ownership::MoveState::default(),
            conditional_depth: 0,
            conditional_assignments: Vec::new(),
            detached_loans: crate::collections::HashSet::default(),
        }
    }
}

pub fn check(program: &mut Program) -> Result<(), Diagnostic> {
    let mut checker = Checker::new();
    checker.collect_signatures(program)?;
    for global in &program.globals {
        checker.check_global(&global.name, global.span)?;
    }
    for global in &mut program.globals {
        if global.ty.is_none() {
            let ty = checker.global_types[&global.name];
            global.ty = Some(checker.type_from_value(ty));
        }
    }
    // First summarize capture and scheduling effects without enforcing
    // effect-dependent provenance rules. This makes a call to a function
    // declared later no more conservative than a call to one declared earlier.
    // Capture summaries are only needed for functions that can produce a
    // function-bearing value; scheduling summaries are needed for every body
    // when the program uses task spawning.
    let collects_scheduling = program.functions.iter().any(|function| {
        function.name == "std::task::spawn"
            || function.name.starts_with("std::task::spawn::<")
            || function.name == "__std_task_spawn"
    });
    checker.collecting_effects = true;
    for function in &program.functions {
        let return_type = checker
            .signatures
            .get(&function.name)
            .map(|signature| signature.return_type);
        let needs_effect_summary = match return_type {
            Some(return_type) => {
                checker.type_contains_function(return_type).unwrap_or(true)
                    || (!function.is_async
                        && checker.type_contains_future(return_type).unwrap_or(true))
            }
            None => true,
        };
        if !needs_effect_summary && !collects_scheduling {
            continue;
        }
        checker.module_context = function.module.clone();
        let _ = checker.check_function(function);
    }
    let sync_future_functions: Vec<String> = program
        .functions
        .iter()
        .filter_map(|function| {
            let return_type = checker
                .signatures
                .get(&function.name)
                .map(|signature| signature.return_type)?;
            (!function.is_async && checker.type_contains_future(return_type).unwrap_or(false))
                .then(|| function.name.clone())
        })
        .collect();
    if !sync_future_functions.is_empty() {
        let max_iterations = sync_future_functions.len().saturating_mul(4).max(8);
        for _ in 0..max_iterations {
            let previous: Vec<Option<CaptureEffect>> = sync_future_functions
                .iter()
                .map(|name| checker.function_capture_effects.get(name).cloned())
                .collect();
            for function in &program.functions {
                if !sync_future_functions.contains(&function.name) {
                    continue;
                }
                checker.module_context = function.module.clone();
                let _ = checker.check_function(function);
            }
            let changed = sync_future_functions
                .iter()
                .zip(previous)
                .any(|(name, previous)| {
                    checker.function_capture_effects.get(name) != previous.as_ref()
                });
            if !changed {
                break;
            }
        }
    }
    checker.collecting_effects = false;
    if collects_scheduling {
        checker.finalize_scheduling_effects();
    }
    for function in &program.functions {
        checker.module_context = function.module.clone();
        checker.check_function(function)?;
    }
    program.lambda_captures = checker.lambda_captures;
    Ok(())
}

mod borrows;
mod declarations;
mod expressions;
mod matching;
mod nll;
mod ownership;
mod places;
mod statements;
mod types;

use types::{assignment_root, at, span_of_expr};

#[cfg(test)]
mod pointer_mutability_tests {
    use super::*;

    #[test]
    fn vector_element_store_through_const_pointer_is_rejected() {
        let source = "struct H { v: Vec<i64> } fn main() -> i64 { let v: Vec<i64> = vec_new(); vec_push(v, 1); let h = H { v: v }; let p: *const H = &raw const h; (*p).v[0] = 2; 0 }";
        let tokens = crate::lexer::lex(source).expect("source lexes");
        let (mut program, diagnostics) = crate::parser::Parser::new(tokens).parse_program();
        assert!(diagnostics.is_empty(), "parse diagnostics: {diagnostics:?}");
        let error = check(&mut program).expect_err("sema must reject the store");
        assert_eq!(error.message, "cannot assign through an immutable pointer");
    }
}

#[cfg(test)]
mod provenance_tests {
    use super::{CaptureEffect, HashMap, OriginComponent, ReferenceProvenance};

    fn function_component() -> ReferenceProvenance {
        ReferenceProvenance::default().with_capture_effect(CaptureEffect::default())
    }

    fn mixed_product() -> ReferenceProvenance {
        let mut components = HashMap::default();
        components.insert(
            OriginComponent::Field("callback".to_owned()),
            function_component(),
        );
        components.insert(
            OriginComponent::Field("tag".to_owned()),
            ReferenceProvenance::function_free(),
        );
        ReferenceProvenance::product(components)
    }

    #[test]
    fn merging_capture_effect_widens_missing_component_effect() {
        let mut components = HashMap::default();
        components.insert(OriginComponent::Element(0), ReferenceProvenance::default());
        let mut origin = ReferenceProvenance::product(components);
        origin.merge_capture_effect(CaptureEffect::default());
        assert_eq!(origin.capture_effect, Some(CaptureEffect::all()));
        assert_eq!(
            origin
                .components
                .as_ref()
                .unwrap()
                .get(&OriginComponent::Element(0))
                .unwrap()
                .capture_effect,
            Some(CaptureEffect::all())
        );
    }

    #[test]
    fn merging_capture_effect_keeps_function_free_components_precise() {
        let mut origin = mixed_product();
        origin.merge_capture_effect(CaptureEffect::default());
        assert_eq!(origin.capture_effect, Some(CaptureEffect::default()));
        let components = origin.components.as_ref().expect("product components");
        assert_eq!(
            components
                .get(&OriginComponent::Field("callback".to_owned()))
                .unwrap()
                .capture_effect,
            Some(CaptureEffect::default())
        );
        assert_eq!(
            components
                .get(&OriginComponent::Field("tag".to_owned()))
                .unwrap()
                .capture_effect,
            None
        );
    }

    #[test]
    fn extending_keeps_the_component_summary_instead_of_poisoning_it() {
        let mut origin = function_component();
        origin.extend(mixed_product());
        assert_eq!(origin.capture_effect, Some(CaptureEffect::default()));
    }

    #[test]
    fn element_origins_keep_function_free_elements_precise() {
        let mut components = HashMap::default();
        components.insert(
            OriginComponent::Element(0),
            ReferenceProvenance::function_free(),
        );
        let origin = ReferenceProvenance::product(components);
        let element = origin.element_origin();
        assert_eq!(element.capture_effect, None);
    }
}

#[cfg(test)]
mod borrow_place_tests {
    use super::{BorrowPlace, BorrowProjection};

    fn place(name: &str, projections: Vec<BorrowProjection>) -> BorrowPlace {
        BorrowPlace::local(0, name).with_projections(projections)
    }

    #[test]
    fn place_overlap_distinguishes_disjoint_fields_and_constant_indices() {
        assert!(
            !place("point", vec![BorrowProjection::Field("x".into())])
                .overlaps(&place("point", vec![BorrowProjection::Field("y".into())]))
        );
        assert!(
            !place("values", vec![BorrowProjection::Index(Some(0))])
                .overlaps(&place("values", vec![BorrowProjection::Index(Some(1))]))
        );
    }

    #[test]
    fn place_overlap_is_conservative_for_unknown_or_parent_projections() {
        assert!(
            place("values", vec![BorrowProjection::Index(None)])
                .overlaps(&place("values", vec![BorrowProjection::Index(Some(1))]))
        );
        assert!(
            place("point", Vec::new())
                .overlaps(&place("point", vec![BorrowProjection::Field("x".into())]))
        );
        assert!(!place("point", Vec::new()).overlaps(&place("other", Vec::new())));
    }

    #[test]
    fn shadowed_names_have_distinct_borrow_roots() {
        let outer = place("value", Vec::new());
        let inner = BorrowPlace::local(1, "value");
        assert!(!outer.overlaps(&inner));
    }
}
