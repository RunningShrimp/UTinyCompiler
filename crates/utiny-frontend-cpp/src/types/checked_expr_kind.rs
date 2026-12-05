use super::*;

#[derive(Debug, Clone)]
pub enum CheckedExprKind {
    IntLit(i64),
    UIntLit(u64),
    FloatLit(f64),
    BoolLit(bool),
    CharLit(i8),
    StrLit(Vec<u8>),
    Nullptr,
    This,
    Var(String),
    StaticConst(i64),
    FuncRef(String),
    Unary {
        op: UnaryOp,
        expr: Box<CheckedExpr>,
    },
    PostIncDec {
        is_inc: bool,
        expr: Box<CheckedExpr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<CheckedExpr>,
        rhs: Box<CheckedExpr>,
    },
    Assign {
        op: AssignOp,
        lhs: Box<CheckedExpr>,
        rhs: Box<CheckedExpr>,
    },
    Ternary {
        cond: Box<CheckedExpr>,
        then_expr: Box<CheckedExpr>,
        else_expr: Box<CheckedExpr>,
    },
    CallDirect {
        mangled: String,
        args: Vec<CheckedExpr>,
    },
    CallVirtual {
        receiver: Box<CheckedExpr>,
        base_class: String,
        vtable_slot: usize,
        args: Vec<CheckedExpr>,
    },
    CallIndirect {
        callee: Box<CheckedExpr>,
        args: Vec<CheckedExpr>,
    },
    Construct {
        class_name: String,
        ctor_mangled: Option<String>,
        args: Vec<CheckedExpr>,
        is_aggregate: bool,
    },
    FieldAccess {
        base: Box<CheckedExpr>,
        is_arrow: bool,
        owner_class: String,
        field_idx: usize,
        base_path: Vec<usize>,
    },
    ArrayIndex {
        base: Box<CheckedExpr>,
        index: Box<CheckedExpr>,
    },
    Cast {
        expr: Box<CheckedExpr>,
        from: CppType,
        to: CppType,
    },
    DerivedToBasePtr {
        expr: Box<CheckedExpr>,
        base_path: Vec<usize>,
        target_ptr_ty: CppType,
    },
    NewObj {
        elem_ty: CppType,
        ctor_mangled: Option<String>,
        args: Vec<CheckedExpr>,
        array_len: Option<Box<CheckedExpr>>,
    },
    DeleteObj {
        expr: Box<CheckedExpr>,
        elem_ty: CppType,
        dtor_mangled: Option<String>,
        is_virtual_dtor: bool,
        is_array: bool,
    },
    MoveExpr(Box<CheckedExpr>),
    MakeLambda {
        lambda_id: usize,
        captures: Vec<(String, CppType, bool)>,
    },
    StlOp {
        op: StlCallOp,
        args: Vec<CheckedExpr>,
    },
    InitList(Vec<CheckedExpr>),
    OStreamRef {
        is_err: bool,
    },
    Endl,
    Error,
}
