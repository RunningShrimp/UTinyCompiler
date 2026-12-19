use super::*;

impl Local {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        slot: usize,
        ty: C11Type,
        quals: Qualifiers,
        is_stack_cell: bool,
        is_param: bool,
        is_static_or_global: bool,
        declaration: Range<usize>,
        init: InitState,
    ) -> Self {
        Self {
            slot,
            ty,
            quals,
            is_stack_cell,
            is_param,
            is_static_or_global,
            declaration,
            poison_root: None,
            init,
            uninit_branch_span: None,
            read_count: 0,
            write_count: 0,
            last_write_span: None,
            suppressed_unused: false,
            definitely_null: false,
            null_assign_span: None,
        }
    }
}

pub(super) struct LoopCtx {
    pub(super) continue_block: Option<usize>,
    /// True only for the `switch` pseudo-context (it exists for `break`
    /// bookkeeping and must be skipped by `continue` resolution, W5-T2).
    pub(super) is_switch: bool,
    pub(super) breaks: Vec<usize>,
    /// W5-P: init-state snapshot taken at each `break;`, merged into the
    /// loop-exit state so "may be uninitialized" semantics survive breaks.
    pub(super) break_inits: Vec<Vec<BTreeMap<String, (InitState, bool)>>>,
    pub(super) has_break: bool,
}

#[derive(Debug, Clone)]
pub(super) enum InitDesig {
    Field(String),
    Index(i128),
}

#[derive(Debug, Clone)]
pub(super) enum InitItem {
    Expr(Expr),
    List(Vec<(Option<InitDesig>, InitItem)>, Range<usize>),
}

#[derive(Debug, Clone)]
pub(super) enum Expr {
    IntLit(C11Type, u64, Range<usize>),
    FloatLit(C11Type, u64, bool, Range<usize>),
    BoolLit(bool, Range<usize>),
    StringLit(Vec<u8>, Range<usize>),
    Null(Range<usize>),
    Nullptr(Range<usize>),
    Var(String, Range<usize>),
    Field(Box<Expr>, String, Range<usize>),
    Arrow(Box<Expr>, String, Range<usize>),
    Index(Box<Expr>, Box<Expr>, Range<usize>),
    SizeofType(C11Type, Range<usize>),
    SizeofValue(Box<Expr>, Range<usize>),
    AlignofType(C11Type, Range<usize>),
    Cast(C11Type, Box<Expr>, Range<usize>),
    CompoundLiteral(C11Type, Box<InitItem>, Range<usize>),
    Generic {
        ctrl: Box<Expr>,
        assocs: Vec<(Option<C11Type>, Expr)>,
        span: Range<usize>,
    },
    AddrOf(Box<Expr>, Range<usize>),
    Deref(Box<Expr>, Range<usize>),
    Unary(UnaryOp, Box<Expr>, Range<usize>),
    Binary(BinOp, Box<Expr>, Box<Expr>, Range<usize>),
    Comma(Box<Expr>, Box<Expr>, Range<usize>),
    PostIncDec(Box<Expr>, bool, Range<usize>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>, Range<usize>),
    /// GNU `a ?: b`: the condition is the taken-as-is truth branch, so
    /// `a` is evaluated exactly once and its own value is the result
    /// when non-zero (GCC "Omitted Operands"); not an lvalue.
    CondOmitted(Box<Expr>, Box<Expr>, Range<usize>),
    Assign(Box<Expr>, Option<BinOp>, Box<Expr>, Range<usize>),
    Call(Box<Expr>, Vec<Expr>, Range<usize>),
    /// W13-A: `__builtin_va_arg(ap, type-name)`: operand, read type, span.
    VaArg(Box<Expr>, C11Type, Range<usize>),
    StatementExpression {
        body: Range<usize>,
        span: Range<usize>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(super) enum UnaryOp {
    Plus,
    Neg,
    Not,
    BitNot,
    Real,
    Imag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BitAnd,
    BitXor,
    BitOr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl Expr {
    pub(super) fn span(&self) -> Range<usize> {
        match self {
            Self::IntLit(_, _, s)
            | Self::FloatLit(_, _, _, s)
            | Self::BoolLit(_, s)
            | Self::StringLit(_, s)
            | Self::Null(s)
            | Self::Nullptr(s)
            | Self::Var(_, s)
            | Self::Field(_, _, s)
            | Self::Arrow(_, _, s)
            | Self::Index(_, _, s)
            | Self::SizeofType(_, s)
            | Self::SizeofValue(_, s)
            | Self::AlignofType(_, s)
            | Self::Cast(_, _, s)
            | Self::CompoundLiteral(_, _, s)
            | Self::Generic { span: s, .. }
            | Self::AddrOf(_, s)
            | Self::Deref(_, s)
            | Self::Unary(_, _, s)
            | Self::Binary(_, _, _, s)
            | Self::Comma(_, _, s)
            | Self::PostIncDec(_, _, s)
            | Self::Ternary(_, _, _, s)
            | Self::CondOmitted(_, _, s)
            | Self::Assign(_, _, _, s)
            | Self::Call(_, _, s)
            | Self::VaArg(_, _, s)
            | Self::StatementExpression { span: s, .. } => s.clone(),
        }
    }

    pub(super) fn can_branch(&self) -> bool {
        match self {
            Self::Binary(BinOp::And | BinOp::Or, _, _, _)
            | Self::Ternary(..)
            | Self::CondOmitted(..) => true,
            Self::Unary(_, e, _)
            | Self::PostIncDec(e, _, _)
            | Self::Cast(_, e, _)
            | Self::Field(e, _, _)
            | Self::Arrow(e, _, _)
            | Self::AddrOf(e, _)
            | Self::Deref(e, _) => e.can_branch(),
            Self::Assign(l, _, r, _)
            | Self::Index(l, r, _)
            | Self::Binary(_, l, r, _)
            | Self::Comma(l, r, _) => l.can_branch() || r.can_branch(),
            Self::Call(callee, args, _) => callee.can_branch() || args.iter().any(Expr::can_branch),
            Self::VaArg(ap, _, _) => ap.can_branch(),
            Self::Generic { assocs, .. } => assocs.iter().any(|(_, e)| e.can_branch()),
            _ => false,
        }
    }

    pub(super) fn const_int_value(&self, env: &C11TypeEnv) -> Option<i128> {
        match self {
            Self::IntLit(ty, bits, _) => {
                let (w, signed) = ty.int_info(env)?;
                Some(if signed {
                    i128::from(utiny_core::numerics::sign_extend(*bits, w.bits()))
                } else {
                    i128::from(*bits)
                })
            }
            Self::BoolLit(b, _) => Some(i128::from(*b)),
            Self::SizeofType(ty, _) => env.size_and_align(ty).map(|(sz, _)| i128::from(sz)),
            Self::AlignofType(ty, _) => env.size_and_align(ty).map(|(_, al)| i128::from(al)),
            Self::Unary(UnaryOp::Neg, inner, _) => Some(-inner.const_int_value(env)?),
            Self::Unary(UnaryOp::Plus, inner, _) => inner.const_int_value(env),
            Self::Unary(UnaryOp::BitNot, inner, _) => Some(!inner.const_int_value(env)?),
            Self::Unary(UnaryOp::Not, inner, _) => {
                Some(i128::from(inner.const_int_value(env)? == 0))
            }
            Self::Binary(op, l, r, _) => {
                let lv = l.const_int_value(env)?;
                let rv = r.const_int_value(env)?;
                Some(match op {
                    BinOp::Add => lv.checked_add(rv)?,
                    BinOp::Sub => lv.checked_sub(rv)?,
                    BinOp::Mul => lv.checked_mul(rv)?,
                    BinOp::Div => lv.checked_div(rv)?,
                    BinOp::Rem => lv.checked_rem(rv)?,
                    BinOp::Shl => lv.wrapping_shl(rv.clamp(0, 127) as u32),
                    BinOp::Shr => lv.wrapping_shr(rv.clamp(0, 127) as u32),
                    BinOp::BitAnd => lv & rv,
                    BinOp::BitXor => lv ^ rv,
                    BinOp::BitOr => lv | rv,
                    BinOp::Eq => i128::from(lv == rv),
                    BinOp::Ne => i128::from(lv != rv),
                    BinOp::Lt => i128::from(lv < rv),
                    BinOp::Le => i128::from(lv <= rv),
                    BinOp::Gt => i128::from(lv > rv),
                    BinOp::Ge => i128::from(lv >= rv),
                    BinOp::And => i128::from(lv != 0 && rv != 0),
                    BinOp::Or => i128::from(lv != 0 || rv != 0),
                })
            }
            Self::CondOmitted(a, b, _) => {
                let av = a.const_int_value(env)?;
                let bv = b.const_int_value(env)?;
                Some(if av != 0 { av } else { bv })
            }
            // C11 6.6p6: an integer cast of an integer constant is an integer
            // constant (W9M-4a: `(long)(1 + 2) * 0l` is 0, so the `(void *)`
            // cast of it is a null pointer constant). The value wraps into
            // the target width; pointer and floating targets stay unknown.
            Self::Cast(to, inner, _) if to.is_integer() => {
                let v = inner.const_int_value(env)?;
                let (w, signed) = to.int_info(env)?;
                let width = w.bits();
                let raw = (v as u64) & (u64::MAX >> (64 - width.min(64)));
                Some(if signed {
                    i128::from(utiny_core::numerics::sign_extend(raw, width))
                } else {
                    i128::from(raw)
                })
            }
            Self::Var(name, _) => env
                .enum_consts
                .get(name)
                .or_else(|| env.constexpr_vals.get(name))
                .map(|(_, v)| *v),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub(super) enum LvalueStep {
    Field(C11Type, usize),
    UnionField(C11Type, usize, Range<usize>),
    Index(C11Type, usize, Range<usize>),
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn in_recovery_mode(&self) -> bool {
        self.bag.is_some()
    }

    pub(super) fn push_diag(&mut self, mut diag: Box<Diagnostic>) -> String {
        let fp = diag
            .fingerprint
            .clone()
            .unwrap_or_else(|| diag.compute_fingerprint().0);
        diag.fingerprint = Some(fp.clone());
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.push_boxed(diag);
        }
        self.emit_ir = false;
        fp
    }

    pub(super) fn push_warning(&mut self, mut diag: Box<Diagnostic>) {
        let fp = diag
            .fingerprint
            .clone()
            .unwrap_or_else(|| diag.compute_fingerprint().0);
        diag.fingerprint = Some(fp);
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.push_boxed(diag);
        }
    }
}
