use super::*;

#[derive(Clone)]
pub(super) enum ExprKind {
    Const(ConstValue),
    Load(usize),
    LoadCell {
        slot: usize,
        ty: GoType,
    },
    AddrOf(Box<Expr>),
    Deref(Box<Expr>),
    Field {
        base: Box<Expr>,
        path: Vec<(usize, usize)>,
    },
    PtrField {
        base_ptr: Box<Expr>,
        path: Vec<(usize, usize)>,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        array_ty: GoType,
    },
    SliceIndex {
        base: Box<Expr>,
        index: Box<Expr>,
        slice_ty: GoType,
    },
    StringIndex {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    SliceSub {
        base: Box<Expr>,
        low: Option<Box<Expr>>,
        high: Option<Box<Expr>>,
        max: Option<Box<Expr>>,
        slice_ty: GoType,
    },
    StringSub {
        base: Box<Expr>,
        low: Option<Box<Expr>>,
        high: Option<Box<Expr>>,
    },
    ArrayLit {
        array_ty: GoType,
        elems: Vec<Expr>,
    },
    SliceLit {
        slice_ty: GoType,
        elems: Vec<Expr>,
    },
    StructLit {
        struct_ty: GoType,
        fields: Vec<Option<Expr>>,
    },
    BuiltinNew(GoType),
    /// Go 1.26: `new(expr)` allocates a variable initialized to `expr` and returns `*T`.
    BuiltinNewExpr {
        elem_ty: GoType,
        init: Box<Expr>,
    },
    /// Go `recover()` built-in returning `any`.
    BuiltinRecover,
    /// Go 1.27: uninstantiated generic function reference awaiting expected concrete `func` type.
    GenericFuncRef(String),
    BuiltinMakeSlice {
        slice_ty: GoType,
        len: Box<Expr>,
        cap: Option<Box<Expr>>,
    },
    BuiltinLen(Box<Expr>),
    BuiltinCap(Box<Expr>),
    BuiltinMinMax {
        is_min: bool,
        args: Vec<Expr>,
    },
    BuiltinAppend {
        slice: Box<Expr>,
        elems: Vec<Expr>,
        slice_ty: GoType,
        spread: bool,
    },
    BuiltinCopy {
        dst: Box<Expr>,
        src: Box<Expr>,
        slice_ty: GoType,
    },
    Call {
        function: usize,
        args: Vec<Expr>,
    },
    // M4: Maps, Closures, Methods & Interfaces
    MapMake {
        map_ty: GoType,
    },
    MapLit {
        map_ty: GoType,
        entries: Vec<(Expr, Expr)>,
    },
    MapIndex {
        base: Box<Expr>,
        key: Box<Expr>,
        map_ty: GoType,
    },
    FuncValue {
        func_ty: GoType,
        function: usize,
    },
    ClosureLit {
        func_ty: GoType,
        function: usize,
        env_struct: Option<ClosureEnvSpec>,
    },
    CallIndirect {
        callee: Box<Expr>,
        func_ty: GoType,
        args: Vec<Expr>,
    },
    CallMethod {
        receiver: Box<Expr>,
        auto_addr: bool,
        auto_deref: bool,
        embed_path: Vec<(usize, usize)>,
        function: usize,
        param_tys: Vec<GoType>,
        args: Vec<Expr>,
    },
    CallInterface {
        receiver: Box<Expr>,
        iface_ty: GoType,
        method_idx: usize,
        param_tys: Vec<GoType>,
        args: Vec<Expr>,
    },
    TypeAssert {
        base: Box<Expr>,
        src_iface_ty: GoType,
        target_ty: GoType,
        checked: bool,
    },
    // M5: Channels & Monomorphized Generic Calls
    ChanMake {
        chan_ty: GoType,
        cap: Option<Box<Expr>>,
    },
    ChanRecv {
        chan: Box<Expr>,
        chan_ty: GoType,
        checked: bool,
    },
    CallDirectTyped {
        function: usize,
        param_tys: Vec<GoType>,
        args: Vec<Expr>,
    },
    StdlibIntrinsic {
        op: StdlibBuiltinOp,
        param_tys: Vec<GoType>,
        args: Vec<Expr>,
    },
    BuiltinComplex(Box<Expr>, Box<Expr>),
    BuiltinReal(Box<Expr>),
    BuiltinImag(Box<Expr>),
    Convert {
        target: GoType,
        inner: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        op_span: Range<usize>,
        operand: Box<Expr>,
    },
    Binary {
        op: BinOp,
        op_span: Range<usize>,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Error {
        root_fp: Option<String>,
        cascade_recorded: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) enum UnaryOp {
    Plus,
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    BitClear,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone)]
pub(super) enum GoLvalueStep {
    Field(usize /* struct_id */, usize /* field_idx */),
    Index(GoType, usize /* idx_slot */, Range<usize>),
}
