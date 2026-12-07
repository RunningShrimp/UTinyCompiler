use serde::{Deserialize, Serialize};

use super::LirType;

/// String operations on the opaque dynamic-value handle. The LIR models a
/// string as a `Dyn` handle (IR v2 `TypeKind::String`), so the operands are
/// checked as `Dyn` by the verifier; the native string runtime is a later
/// phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirStrOp {
    /// Byte length (`StringLen`), an `I64`.
    Len,
    /// Byte at an index (`StringIndexAt`), a `U8`.
    Index,
    /// Sub-slice by byte range (`StringSliceAt`), a `Dyn` string handle.
    Slice,
    /// Concatenation (`StringConcatAt`), a fresh `Dyn` string handle.
    Concat,
    /// Bytes of a `[]u8` slice as a fresh `Dyn` string handle
    /// (`BytesToString`). The source is the only non-`Dyn` operand of the
    /// family; the runtime copies the bytes.
    FromBytes,
}

impl LirStrOp {
    /// Operand count in operand-push order.
    pub fn arity(self) -> usize {
        match self {
            LirStrOp::Len | LirStrOp::FromBytes => 1,
            LirStrOp::Index | LirStrOp::Concat => 2,
            LirStrOp::Slice => 3,
        }
    }

    /// The SSA result type.
    pub fn result_ty(self) -> LirType {
        match self {
            LirStrOp::Len => LirType::I64,
            LirStrOp::Index => LirType::U8,
            LirStrOp::Slice | LirStrOp::Concat | LirStrOp::FromBytes => LirType::Dyn,
        }
    }
}
