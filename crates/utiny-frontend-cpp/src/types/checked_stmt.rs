use super::*;

#[derive(Debug, Clone)]
pub enum CheckedStmt {
    Block(Vec<CheckedStmt>, Span),
    VarDecl(CheckedVarDecl),
    Expr(CheckedExpr, Span),
    Return(Option<CheckedExpr>, Span),
    If {
        cond: CheckedExpr,
        then_branch: Box<CheckedStmt>,
        else_branch: Option<Box<CheckedStmt>>,
        span: Span,
    },
    While {
        cond: CheckedExpr,
        body: Box<CheckedStmt>,
        span: Span,
    },
    DoWhile {
        body: Box<CheckedStmt>,
        cond: CheckedExpr,
        span: Span,
    },
    For {
        init: Option<Box<CheckedStmt>>,
        cond: Option<CheckedExpr>,
        step: Option<CheckedExpr>,
        body: Box<CheckedStmt>,
        span: Span,
    },
    Switch {
        cond: CheckedExpr,
        cases: Vec<CheckedSwitchCase>,
        span: Span,
    },
    Break(Span),
    Continue(Span),
    Try {
        try_body: Vec<CheckedStmt>,
        catches: Vec<CheckedCatch>,
        span: Span,
    },
    Throw {
        expr: Option<CheckedExpr>,
        span: Span,
    },
    Empty,
}

#[derive(Debug, Clone)]
pub struct CheckedSwitchCase {
    pub label: Option<i64>,
    pub stmts: Vec<CheckedStmt>,
}

#[derive(Debug, Clone)]
pub struct CheckedCatch {
    pub catch_ty: Option<CppType>, // None = catch (...)
    pub match_class: Option<String>,
    pub match_kind: Option<String>,
    pub var_name: Option<String>,
    pub by_ref: bool,
    pub body: Vec<CheckedStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CheckedExpr {
    pub kind: CheckedExprKind,
    pub ty: CppType,
    pub cat: ValueCat,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StlCallOp {
    // std::string / std::string_view
    StrFromCStr,
    StrFromLiteral(Vec<u8>),
    StrSize,
    StrEmpty,
    StrPushBack,
    StrAppend,
    StrAppendCStr,
    StrSubstr,
    StrFind,
    StrRFind,
    StrCompare,
    StrCStr,
    StrIndex,
    StrConcat,
    StrEq,
    StrNe,
    StrLt,
    StrLe,
    StrGt,
    StrGe,
    StrClear,
    StrBegin,
    StrEnd,
    ToStringI64,
    ToStringU64,
    ToStringF64,
    Stoi,
    Stod,
    // std::vector<T>
    VecNew(CppType),
    VecPushBack(CppType),
    VecPopBack(CppType),
    VecSize(CppType),
    VecEmpty(CppType),
    VecCapacity(CppType),
    VecReserve(CppType),
    VecResize(CppType),
    VecClear(CppType),
    VecFront(CppType),
    VecBack(CppType),
    VecIndex(CppType),
    VecData(CppType),
    VecBegin(CppType),
    VecEnd(CppType),
    VecInsert(CppType),
    VecErase(CppType),
    // std::array<T, N>
    ArrSize(u64),
    ArrEmpty(u64),
    ArrIndex(CppType, u64),
    ArrFront(CppType, u64),
    ArrBack(CppType, u64),
    ArrFill(CppType, u64),
    ArrData(CppType, u64),
    ArrBegin(CppType, u64),
    ArrEnd(CppType, u64),
    // std::map<K, V> / std::unordered_map<K, V>
    MapNew(CppType, CppType),
    MapIndexGetOrInsert(CppType, CppType),
    MapAt(CppType, CppType),
    MapInsert(CppType, CppType),
    MapEmplace(CppType, CppType),
    MapContains(CppType, CppType),
    MapCount(CppType, CppType),
    MapErase(CppType, CppType),
    MapSize(CppType, CppType),
    MapEmpty(CppType, CppType),
    MapClear(CppType, CppType),
    MapFind(CppType, CppType),
    MapBegin(CppType, CppType),
    MapEnd(CppType, CppType),
    // std::pair<A, B>
    PairMake(CppType, CppType),
    // std::optional<T>
    OptNone(CppType),
    OptSome(CppType),
    OptHasValue(CppType),
    OptValue(CppType),
    OptValueOr(CppType),
    OptReset(CppType),
    // std::unique_ptr<T>
    UniqueNull(CppType),
    UniqueMake(CppType, Option<String>), // elem_ty, dtor_mangled
    UniqueGet(CppType),
    UniqueDeref(CppType), // operator* on unique_ptr: load the pointee value
    UniqueRelease(CppType),
    UniqueReset(CppType, Option<String>),
    UniqueBool(CppType),
    UniqueUpcast {
        from_elem: CppType,
        to_elem: CppType,
        base_field_path: Vec<usize>,
    },
    // std::shared_ptr<T> (ADR-017 Rc)
    SharedNull(CppType),
    SharedMake(CppType, Option<String>), // elem_ty, dtor_mangled
    SharedClone(CppType),
    SharedUseCount(CppType),
    SharedGet(CppType),
    SharedDeref(CppType), // operator* on shared_ptr: load the pointee value
    SharedReset(CppType),
    SharedBool(CppType),
    SharedUpcast {
        from_elem: CppType,
        to_elem: CppType,
        base_field_path: Vec<usize>,
    },
    // Iterators
    IterDeref(CppType),
    IterInc(CppType),
    IterDec(CppType),
    IterAdd(CppType),
    IterSub(CppType),
    IterEq(CppType),
    IterNe(CppType),
    IterLt(CppType),
    // <algorithm> & <numeric>
    AlgoSort(CppType),
    AlgoStableSort(CppType),
    AlgoReverse(CppType),
    AlgoFill(CppType),
    AlgoCopy(CppType),
    AlgoTransform(CppType),
    AlgoFind(CppType),
    AlgoFindIf(CppType),
    AlgoCount(CppType),
    AlgoCountIf(CppType),
    AlgoLowerBound(CppType),
    AlgoUpperBound(CppType),
    AlgoBinarySearch(CppType),
    AlgoAccumulate(CppType),
    AlgoMin(CppType),
    AlgoMax(CppType),
    AlgoClamp(CppType),
    AlgoSwap(CppType),
    // <iostream> & <sstream>
    StreamWrite {
        is_err: bool,
    },
    OStringStreamNew,
    OStringStreamWrite,
    OStringStreamStr,
    // <utility>
    BackInserter(CppType),
    BackInsertPush(CppType),
}
