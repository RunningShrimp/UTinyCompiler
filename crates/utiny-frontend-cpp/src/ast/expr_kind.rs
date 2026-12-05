use super::*;

#[derive(Debug, Clone)]
pub enum ExprKind {
    IntLit {
        value: u128,
        suffix: IntSuffix,
    },
    FloatLit {
        value: f64,
        is_f32: bool,
    },
    BoolLit(bool),
    CharLit(i8),
    StrLit(Vec<u8>),
    Nullptr,
    This,
    Ident(QualifiedName),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    PostIncDec {
        is_inc: bool,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Assign {
        op: AssignOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Member {
        base: Box<Expr>,
        is_arrow: bool,
        name: String,
        template_args: Vec<TemplateArg>,
        member_span: Span,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Cast {
        kind: CastKind,
        target: TypeExpr,
        expr: Box<Expr>,
    },
    Construct {
        ty: TypeExpr,
        args: Vec<Expr>,
        is_brace: bool,
    },
    InitList(Vec<Expr>),
    New {
        ty: TypeExpr,
        args: Vec<Expr>,
        is_array: bool,
        array_len: Option<Box<Expr>>,
    },
    Delete {
        expr: Box<Expr>,
        is_array: bool,
    },
    SizeofType(TypeExpr),
    SizeofExpr(Box<Expr>),
    Lambda {
        capture_default: CaptureDefault,
        captures: Vec<LambdaCapture>,
        params: Vec<ParamDecl>,
        ret_type: Option<TypeExpr>,
        body: Vec<Stmt>,
    },
    ThrowExpr(Option<Box<Expr>>),
}
