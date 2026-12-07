use super::*;

/// One operation over an opaque [`LirType::Slice`] handle. A slice value is
/// a runtime descriptor (data pointer, length, capacity); LIR keeps it opaque
/// so passes treat it as an ordinary scalar and only slice instructions
/// produce or consume it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LirSliceOp {
    /// Build a slice from a length and, when `has_cap`, a capacity.
    Make { has_cap: bool },
    /// Reslice `slice[low:high]`, bounded by `max` when `has_max`.
    Sub { has_max: bool },
    /// The current length as an `I64`.
    Len,
    /// The current capacity as an `I64`.
    Cap,
    /// Load one element of type `elem`.
    Get { elem: LirType },
    /// Store one element of type `elem`; has no result.
    Set { elem: LirType },
    /// Append one element of type `elem`, returning the (possibly grown)
    /// slice.
    Append { elem: LirType },
    /// Copy the shorter of two slices into the destination; returns the number
    /// of elements copied.
    Copy,
}

impl LirSliceOp {
    /// Number of operands, in operand-push order.
    pub fn arity(&self) -> usize {
        match self {
            LirSliceOp::Make { has_cap } => 1 + usize::from(*has_cap),
            LirSliceOp::Sub { has_max } => 3 + usize::from(*has_max),
            LirSliceOp::Len | LirSliceOp::Cap => 1,
            LirSliceOp::Get { .. } | LirSliceOp::Append { .. } | LirSliceOp::Copy => 2,
            LirSliceOp::Set { .. } => 3,
        }
    }

    /// The result type, or `None` when the operation only has an effect.
    pub fn result_ty(&self) -> Option<LirType> {
        match self {
            LirSliceOp::Make { .. } | LirSliceOp::Sub { .. } | LirSliceOp::Append { .. } => {
                Some(LirType::Slice)
            }
            LirSliceOp::Len | LirSliceOp::Cap | LirSliceOp::Copy => Some(LirType::I64),
            LirSliceOp::Get { elem } => Some(*elem),
            LirSliceOp::Set { .. } => None,
        }
    }
}
