//! Scalar local value facts (zero / nonzero / exact constant) and
//! condition-driven refinement used by label-merge init guards (r18 card 56).

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum ValueFact {
    #[default]
    Unknown,
    Zero,
    NonZero,
    Exact(i128),
}

impl ValueFact {
    pub(super) fn trackable(ty: &C11Type) -> bool {
        let t = ty.strip_aligned();
        t.is_integer() || matches!(t, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
    }

    pub(super) fn exact(v: i128) -> Self {
        if v == 0 { Self::Zero } else { Self::Exact(v) }
    }

    pub(super) fn is_known(self) -> bool {
        !matches!(self, Self::Unknown)
    }

    pub(super) fn is_zero(self) -> bool {
        matches!(self, Self::Zero)
    }

    pub(super) fn is_nonzero(self) -> bool {
        match self {
            Self::NonZero => true,
            Self::Exact(v) => v != 0,
            _ => false,
        }
    }

    pub(super) fn exact_value(self) -> Option<i128> {
        match self {
            Self::Zero => Some(0),
            Self::Exact(v) => Some(v),
            _ => None,
        }
    }

    pub(super) fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Zero, Self::Zero) => Self::Zero,
            (Self::NonZero, Self::NonZero) => Self::NonZero,
            (Self::Exact(a), Self::Exact(b)) if a == b => Self::Exact(a),
            (Self::Exact(a), Self::NonZero) | (Self::NonZero, Self::Exact(a)) if a != 0 => {
                Self::NonZero
            }
            (Self::Exact(a), Self::Exact(b)) if a != 0 && b != 0 => Self::NonZero,
            _ => Self::Unknown,
        }
    }
}

pub(super) fn normalize_int_fact(ty: &C11Type, value: i128, env: &C11TypeEnv) -> ValueFact {
    let t = ty.strip_aligned();
    if matches!(t, C11Type::Bool) {
        return if value == 0 {
            ValueFact::Zero
        } else {
            ValueFact::Exact(1)
        };
    }
    let Some((w, signed)) = t.int_info(env) else {
        return ValueFact::Unknown;
    };
    let width = w.bits();
    let mask = if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    };
    let raw = (value as u64) & mask;
    let normalized = if signed {
        i128::from(utiny_core::numerics::sign_extend(raw, width))
    } else {
        i128::from(raw)
    };
    ValueFact::exact(normalized)
}

fn source_width(ty: &C11Type, env: &C11TypeEnv) -> Option<u8> {
    let t = ty.strip_aligned();
    if matches!(t, C11Type::Bool) {
        return Some(1);
    }
    t.int_info(env).map(|(w, _)| w.bits())
}

fn convert_fact(fact: ValueFact, from: &C11Type, to: &C11Type, env: &C11TypeEnv) -> ValueFact {
    let (from_t, to_t) = (from.strip_aligned(), to.strip_aligned());
    match fact {
        ValueFact::Unknown => ValueFact::Unknown,
        ValueFact::Zero => ValueFact::Zero,
        ValueFact::Exact(v) => {
            if to_t.is_integer() {
                normalize_int_fact(to_t, v, env)
            } else if matches!(to_t, C11Type::Pointer { .. } | C11Type::FuncPtr { .. }) && v == 0 {
                ValueFact::Zero
            } else {
                ValueFact::Unknown
            }
        }
        ValueFact::NonZero => {
            if matches!(to_t, C11Type::Bool) {
                ValueFact::Exact(1)
            } else if to_t.is_integer() && from_t.is_integer() {
                match (source_width(from_t, env), source_width(to_t, env)) {
                    (Some(fw), Some(tw)) if tw >= fw => ValueFact::NonZero,
                    _ => ValueFact::Unknown,
                }
            } else if matches!(to_t, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
                && matches!(from_t, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
            {
                ValueFact::NonZero
            } else {
                ValueFact::Unknown
            }
        }
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn value_fact_suspended(&self) -> bool {
        !self.loops.is_empty()
    }

    pub(super) fn clear_value_facts(&mut self) {
        if self.const_dead > 0 {
            return;
        }
        for sc in &mut self.scopes {
            for loc in sc.values_mut() {
                loc.value_fact = ValueFact::Unknown;
            }
        }
    }

    /// Restores pre-loop value facts for locals the loop never names and that
    /// were not address-taken. `clear_value_facts` conservatively wipes every
    /// fact while lowering a loop body; a local not mentioned in the loop
    /// tokens (and not address-taken) cannot change through that loop, so a
    /// zero/null fact captured on entry stays valid for later loop proofs.
    pub(super) fn restore_unmentioned_value_facts(
        &mut self,
        snap: &[BTreeMap<String, ValueFact>],
        range: Range<usize>,
    ) {
        let end = range.end.min(self.tokens.len());
        let start = range.start.min(end);
        let mentioned: BTreeSet<String> = self.tokens[start..end]
            .iter()
            .filter_map(|t| match &t.kind {
                TokenKind::Ident(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        for (scope, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (name, fact) in saved {
                if mentioned.contains(name) || self.addressed.contains(name) {
                    continue;
                }
                let Some(loc) = scope.get_mut(name) else {
                    continue;
                };
                if loc.is_static_or_global || loc.quals.is_volatile || loc.quals.is_atomic {
                    continue;
                }
                loc.value_fact = *fact;
            }
        }
    }

    pub(super) fn assigned_value_fact(&self, name: &str, rhs: &Expr, ty: &C11Type) -> ValueFact {
        if self.value_fact_suspended() || self.in_dead_state() || !ValueFact::trackable(ty) {
            return ValueFact::Unknown;
        }
        let Some(loc) = self.find_local(name) else {
            return ValueFact::Unknown;
        };
        if loc.is_static_or_global
            || loc.quals.is_volatile
            || loc.quals.is_atomic
            || self.addressed.contains(name)
        {
            return ValueFact::Unknown;
        }
        self.expr_value_fact(rhs, ty)
    }

    fn expr_value_fact(&self, rhs: &Expr, ty: &C11Type) -> ValueFact {
        let t = ty.strip_aligned();
        if matches!(t, C11Type::Pointer { .. } | C11Type::FuncPtr { .. }) {
            if self.is_null_ptr_const(rhs) {
                return ValueFact::Zero;
            }
            if let Expr::Var(src, _) = rhs
                && let Some((fact, src_ty)) = self.local_source_fact(src)
            {
                return convert_fact(fact, &src_ty, ty, self.env);
            }
            return ValueFact::Unknown;
        }
        if !t.is_integer() {
            return ValueFact::Unknown;
        }
        if let Some(v) = self.const_int_operand(rhs) {
            return normalize_int_fact(t, v, self.env);
        }
        if let Expr::Var(src, _) = rhs
            && let Some((fact, src_ty)) = self.local_source_fact(src)
        {
            return convert_fact(fact, &src_ty, ty, self.env);
        }
        ValueFact::Unknown
    }

    fn local_source_fact(&self, src: &str) -> Option<(ValueFact, C11Type)> {
        let loc = self.find_local(src)?;
        if loc.init != InitState::Initialized
            || loc.is_static_or_global
            || loc.quals.is_volatile
            || loc.quals.is_atomic
            || self.addressed.contains(src)
            || !ValueFact::trackable(&loc.ty)
        {
            return None;
        }
        Some((loc.value_fact, loc.ty.clone()))
    }
}
