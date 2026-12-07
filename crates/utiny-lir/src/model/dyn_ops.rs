use serde::{Deserialize, Serialize};

use super::LirType;

/// A compile-time dynamic-value literal, mirroring the IR v2 `DynLiteral`
/// one-for-one without making LIR depend on the HIR type system. A
/// `ConstDyn` materializes it at run time as an 8-byte `Dyn` handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum LirDynLiteral {
    Null,
    Bool(bool),
    BigInt(String),
    Float(u64),
    Complex { re_bits: u64, im_bits: u64 },
    Str(Vec<u8>),
    Bytes(Vec<u8>),
}

/// Dynamic unary operators (ADR-017 boxed values), mirroring IR v2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirDynUnaryOp {
    Neg,
    Pos,
    BitNot,
    Not,
    Truthy,
    TypeTag,
    Len,
    ToStr,
    Repr,
    Clone,
}

impl LirDynUnaryOp {
    /// The SSA result type, mirroring the IR v2 verifier table.
    pub fn result_ty(self) -> LirType {
        match self {
            LirDynUnaryOp::Truthy => LirType::Bool,
            LirDynUnaryOp::TypeTag => LirType::I32,
            LirDynUnaryOp::Len => LirType::I64,
            LirDynUnaryOp::Neg
            | LirDynUnaryOp::Pos
            | LirDynUnaryOp::BitNot
            | LirDynUnaryOp::Not
            | LirDynUnaryOp::ToStr
            | LirDynUnaryOp::Repr
            | LirDynUnaryOp::Clone => LirType::Dyn,
        }
    }
}

/// Dynamic binary operators (ADR-017 boxed values), mirroring IR v2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirDynBinaryOp {
    Add,
    Sub,
    Mul,
    TrueDiv,
    FloorDiv,
    Mod,
    Pow,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Is,
    Contains,
    GetItem,
}

impl LirDynBinaryOp {
    /// The SSA result type, mirroring the IR v2 verifier table.
    pub fn result_ty(self) -> LirType {
        match self {
            LirDynBinaryOp::Eq
            | LirDynBinaryOp::Ne
            | LirDynBinaryOp::Lt
            | LirDynBinaryOp::Le
            | LirDynBinaryOp::Gt
            | LirDynBinaryOp::Ge
            | LirDynBinaryOp::Is
            | LirDynBinaryOp::Contains => LirType::Bool,
            _ => LirType::Dyn,
        }
    }
}

/// Dynamic container operators (ADR-017 boxed values), mirroring IR v2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirDynContainerOp {
    MakeTuple,
    MakeList,
    MakeSet,
    MakeDict,
    MakeObject { class_id: u32 },
    ListPush,
    ListPop,
    ListExtend,
    ListInsert,
    ListRemove,
    ListReverse,
    ListSort,
    SliceGet,
    SliceSet,
    SetItem,
    DelItem,
    DictKeys,
    DictValues,
    DictItems,
    DictGetDefault,
    DictPop,
    DictUpdate,
    SetAdd,
    SetDiscard,
    SetUnion,
    SetInter,
    SetDiff,
    ObjClassId,
    ObjGetAttr,
    ObjSetAttr,
    ObjHasAttr,
    ObjDelAttr,
    ObjAttrsDict,
    CallDyn,
}

impl LirDynContainerOp {
    /// The SSA result type of a value-producing op, mirroring IR v2; `None`
    /// for the pure-effect ops that push nothing.
    pub fn result_ty(self) -> Option<LirType> {
        match self {
            LirDynContainerOp::ListPush
            | LirDynContainerOp::ListExtend
            | LirDynContainerOp::ListRemove
            | LirDynContainerOp::DelItem
            | LirDynContainerOp::DictUpdate
            | LirDynContainerOp::SetAdd
            | LirDynContainerOp::SetDiscard
            | LirDynContainerOp::ObjDelAttr
            | LirDynContainerOp::ListInsert
            | LirDynContainerOp::SetItem
            | LirDynContainerOp::ObjSetAttr
            | LirDynContainerOp::ListReverse
            | LirDynContainerOp::ListSort
            | LirDynContainerOp::SliceSet => None,
            LirDynContainerOp::ObjClassId => Some(LirType::I64),
            LirDynContainerOp::ObjHasAttr => Some(LirType::Bool),
            LirDynContainerOp::MakeTuple
            | LirDynContainerOp::MakeList
            | LirDynContainerOp::MakeSet
            | LirDynContainerOp::MakeDict
            | LirDynContainerOp::MakeObject { .. }
            | LirDynContainerOp::ListPop
            | LirDynContainerOp::SliceGet
            | LirDynContainerOp::DictKeys
            | LirDynContainerOp::DictValues
            | LirDynContainerOp::DictItems
            | LirDynContainerOp::DictGetDefault
            | LirDynContainerOp::DictPop
            | LirDynContainerOp::SetUnion
            | LirDynContainerOp::SetInter
            | LirDynContainerOp::SetDiff
            | LirDynContainerOp::ObjGetAttr
            | LirDynContainerOp::ObjAttrsDict
            | LirDynContainerOp::CallDyn => Some(LirType::Dyn),
        }
    }
}
