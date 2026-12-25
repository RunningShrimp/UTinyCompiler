use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InitState {
    Uninitialized,
    MaybeInit,
    Initialized,
}

#[derive(Clone)]
pub(super) struct Local {
    pub(super) slot: usize,
    pub(super) ty: C11Type,
    pub(super) quals: Qualifiers,
    pub(super) is_stack_cell: bool,
    pub(super) is_param: bool,
    pub(super) is_static_or_global: bool,
    pub(super) declaration: Range<usize>,
    pub(super) poison_root: Option<String>,
    pub(super) init: InitState,
    pub(super) uninit_branch_span: Option<Range<usize>>,
    pub(super) read_count: usize,
    pub(super) write_count: usize,
    pub(super) last_write_span: Option<Range<usize>>,
    pub(super) suppressed_unused: bool,
    pub(super) definitely_null: bool,
    pub(super) value_fact: ValueFact,
    pub(super) init_guard: Vec<String>,
    pub(super) null_assign_span: Option<Range<usize>>,
    pub(super) origins: Vec<ValueOrigin>,
    pub(super) conditional_init: bool,
}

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
            value_fact: ValueFact::Unknown,
            init_guard: Vec::new(),
            null_assign_span: None,
            origins: Vec::new(),
            conditional_init: false,
        }
    }
}

#[derive(Default)]
pub(super) struct LoopCtx {
    pub(super) continue_block: Option<usize>,
    /// True only for the `switch` pseudo-context (it exists for `break`
    /// bookkeeping and must be skipped by `continue` resolution, W5-T2).
    pub(super) is_switch: bool,
    pub(super) breaks: Vec<usize>,
    /// W5-P: init-state snapshot taken at each `break;`, merged into the
    /// loop-exit state so "may be uninitialized" semantics survive breaks.
    pub(super) break_inits: Vec<InitSnap>,
    /// r15 card 2: init-state snapshot taken at each `continue;` of a `for`
    /// loop, merged before lowering the post expression so it sees every path
    /// that reaches it.
    pub(super) continue_inits: Vec<InitSnap>,
    /// Flag names known zero at each break/continue snapshot, parallel to
    /// `break_inits`/`continue_inits`; used to validate condition guards at
    /// loop-exit merges.
    pub(super) break_zero_flags: Vec<BTreeSet<String>>,
    pub(super) continue_zero_flags: Vec<BTreeSet<String>>,
    /// r18-c66: flow-fact snapshots at reachable break/continue jumps so
    /// facts invalidated on a jump path cannot survive the loop exit.
    pub(super) break_flows: Vec<Vec<String>>,
    pub(super) continue_flows: Vec<Vec<String>>,
    pub(super) has_break: bool,
    pub(super) carry: LoopCarry,
}

#[derive(Debug, Clone)]
pub(super) enum InitDesigStep {
    Field(String),
    Index(i128),
}

#[derive(Debug, Clone)]
pub(super) struct InitDesig {
    pub(super) steps: Vec<InitDesigStep>,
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
    WideStringLit(Vec<u16>, Range<usize>),
    Null(Range<usize>),
    Nullptr(Range<usize>),
    Var(String, Range<usize>),
    Field(Box<Expr>, String, Range<usize>),
    Arrow(Box<Expr>, String, Range<usize>),
    Index(Box<Expr>, Box<Expr>, Range<usize>),
    SizeofType(C11Type, Range<usize>),
    SizeofValue(Box<Expr>, Range<usize>),
    AlignofType(C11Type, Range<usize>),
    AlignofValue(Box<Expr>, Range<usize>),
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
            | Self::WideStringLit(_, s)
            | Self::Null(s)
            | Self::Nullptr(s)
            | Self::Var(_, s)
            | Self::Field(_, _, s)
            | Self::Arrow(_, _, s)
            | Self::Index(_, _, s)
            | Self::SizeofType(_, s)
            | Self::SizeofValue(_, s)
            | Self::AlignofType(_, s)
            | Self::AlignofValue(_, s)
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

    /// True while lowering code in a lexically/analysis dead zone
    /// (`const_dead > 0`). A terminated current block alone (`current == None`)
    /// is not dead: a reachable label inside a dead `while`/`for` body or a
    /// type-checked `for` post/statement expression can restore live flow
    /// while the CFG block stays absent. Diagnostics and state commits must
    /// agree on this single definition so live reads are not suppressed.
    pub(super) fn in_dead_state(&self) -> bool {
        self.const_dead > 0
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
