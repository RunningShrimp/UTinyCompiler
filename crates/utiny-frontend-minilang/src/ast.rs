//! Abstract syntax tree for `minilang/0.1`.

use std::ops::Range;

#[derive(Debug, Clone)]
pub struct FileAst {
    pub file: String,
    pub imports: Vec<ImportDecl>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub module_name: String,
    pub name_span: Range<usize>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Struct(StructDecl),
    Function(FnDecl),
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub is_pub: bool,
    pub name: String,
    pub name_span: Range<usize>,
    pub fields: Vec<StructFieldAst>,
}

#[derive(Debug, Clone)]
pub struct StructFieldAst {
    pub name: String,
    pub name_span: Range<usize>,
    pub ty: TypeRef,
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub struct FnDecl {
    pub is_pub: bool,
    pub name: String,
    pub name_span: Range<usize>,
    pub params: Vec<ParamAst>,
    pub ret_ty: TypeRef,
    pub body: BlockAst,
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub struct ParamAst {
    pub name: String,
    pub name_span: Range<usize>,
    pub ty: TypeRef,
}

#[derive(Debug, Clone)]
pub struct TypeRef {
    pub module: Option<String>,
    pub name: String,
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub struct BlockAst {
    pub stmts: Vec<Stmt>,
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        name: String,
        name_span: Range<usize>,
        ty: Option<TypeRef>,
        init: Expr,
    },
    Assign {
        target: String,
        target_span: Range<usize>,
        value: Expr,
    },
    If {
        cond: Expr,
        then_block: BlockAst,
        else_block: Option<BlockAst>,
        span: Range<usize>,
    },
    While {
        cond: Expr,
        body: BlockAst,
    },
    Return {
        value: Expr,
    },
    Expr {
        expr: Expr,
    },
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastTarget {
    I32,
    I64,
    F64,
}

impl CastTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::F64 => "f64",
        }
    }
}

#[derive(Debug, Clone)]
pub struct StructLitField {
    pub name: String,
    pub name_span: Range<usize>,
    pub value: Expr,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    IntLit(u128),
    FloatLit(f64),
    BoolLit(bool),
    Ident(String),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Cast {
        target: CastTarget,
        expr: Box<Expr>,
    },
    StructLit {
        module: Option<String>,
        name: String,
        name_span: Range<usize>,
        fields: Vec<StructLitField>,
    },
    FieldAccess {
        base: Box<Expr>,
        field: String,
        field_span: Range<usize>,
    },
    Call {
        module: Option<String>,
        callee: String,
        callee_span: Range<usize>,
        args: Vec<Expr>,
    },
    Error,
}
