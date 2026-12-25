//! r18-K1: capture pointer assignment origins.

use super::*;

/// `goto`/`switch` can enter a lexically enclosed branch without its
/// condition; provenance is disabled for the whole function in that case.
pub(super) fn pointer_origins_enabled(tokens: &[Token]) -> bool {
    !tokens
        .iter()
        .any(|tok| matches!(&tok.kind, TokenKind::Keyword(k) if k == "goto" || k == "switch"))
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn origin_ref_stable(&self, name: &str, loc: &Local) -> bool {
        !loc.is_static_or_global
            && !loc.quals.is_volatile
            && !loc.quals.is_atomic
            && !loc.ty.is_poisoned()
            && self.var_resolves_to_local(name)
            && !self.addressed.contains(name)
            && !self.guard_escapes.contains_name(name)
    }

    pub(super) fn pointer_origin_eligible(&self, name: &str, loc: &Local) -> bool {
        self.origin_proofs_enabled
            && !loc.is_stack_cell
            && matches!(loc.ty.strip_aligned(), C11Type::Pointer { .. })
            && self.origin_ref_stable(name, loc)
    }

    /// Analyzes all enclosing `if` condition frames for an assignment to
    /// `assigned`, dropping tags that mention it or whose referenced binding
    /// changed since the condition was evaluated.
    pub(super) fn capture_guard_facts_at(&self, assigned: &str) -> Vec<OriginFact> {
        if !self.origin_proofs_enabled || self.conditional_expr_depth > 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for frame in &self.origin_fact_frames {
            for fact in frame {
                if fact.refs.iter().any(|(name, _, _)| name == assigned)
                    || !self.origin_refs_match(&fact.refs)
                {
                    continue;
                }
                if !out
                    .iter()
                    .any(|existing: &OriginFact| existing.tag == fact.tag)
                {
                    out.push(fact.clone());
                }
            }
        }
        out
    }

    pub(super) fn origin_fact_refs_valid(&self, fact: &OriginFact) -> bool {
        !fact.refs.is_empty() && self.origin_refs_match(&fact.refs)
    }

    fn origin_refs_match(&self, refs: &[(String, Range<usize>, usize)]) -> bool {
        refs.iter().all(|(name, decl, writes)| {
            self.find_local(name).is_some_and(|loc| {
                loc.declaration == *decl
                    && loc.write_count == *writes
                    && self.origin_ref_stable(name, &loc)
            })
        })
    }

    pub(super) fn origin_implied_init(&self, assigned: &str) -> Vec<(String, Range<usize>)> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (name, loc) in sc {
                if !seen.insert(name.clone()) {
                    continue;
                }
                if name == assigned
                    || loc.is_param
                    || loc.is_static_or_global
                    || loc.quals.is_volatile
                    || loc.quals.is_atomic
                    || loc.ty.is_poisoned()
                    || loc.is_stack_cell
                    || loc.conditional_init
                    || loc.init != InitState::Initialized
                    || !loc.init_guard.is_empty()
                    || self.addressed.contains(name)
                    || self.guard_escapes.contains_name(name)
                    || !self.var_resolves_to_local(name)
                {
                    continue;
                }
                out.push((name.clone(), loc.declaration.clone()));
            }
        }
        out
    }

    pub(super) fn assignment_origins(
        &self,
        name: &str,
        compound: Option<BinOp>,
        rhs_is_null: bool,
    ) -> Vec<ValueOrigin> {
        if self.conditional_expr_depth > 0 {
            return Vec::new();
        }
        let Some(loc) = self.find_local(name) else {
            return Vec::new();
        };
        if !self.pointer_origin_eligible(name, &loc) {
            return Vec::new();
        }
        if compound.is_none() && rhs_is_null {
            return Vec::new();
        }
        vec![ValueOrigin {
            guard_facts: self.capture_guard_facts_at(name),
            implied_init: self.origin_implied_init(name),
        }]
    }

    pub(super) fn declaration_origins(
        &self,
        name: &str,
        ty: &C11Type,
        init: &InitItem,
        is_null: bool,
    ) -> Vec<ValueOrigin> {
        if !self.origin_proofs_enabled || !matches!(ty.strip_aligned(), C11Type::Pointer { .. }) {
            return Vec::new();
        }
        let Some(loc) = self.find_local(name) else {
            return Vec::new();
        };
        if !self.pointer_origin_eligible(name, &loc) || is_null {
            return Vec::new();
        }
        match init {
            InitItem::Expr(_) => vec![ValueOrigin {
                guard_facts: self.capture_guard_facts_at(name),
                implied_init: self.origin_implied_init(name),
            }],
            InitItem::List(..) => vec![ValueOrigin::unknown()],
        }
    }
}
