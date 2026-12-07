use super::*;

/// One operation over an opaque map handle (IR v2 `MapMake`/`MapGetAt`/...).
///
/// A map handle is a `Ptr`: the LIR keeps the map runtime opaque, exactly as
/// it keeps slices opaque. Keys and values are passed in operand-push order.
/// `GetAt` in IR v2 pushes the value and then an `ok` bool; LIR has one
/// definition per instruction, so lowering emits `Get` followed by `Has`
/// (two lookups of the same unchanged map) and pushes both registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirMapOp {
    Make,
    Get { value: LirType },
    Has,
    Set,
    Delete,
    Len,
    Keys,
    Values,
}

impl LirMapOp {
    /// Number of operands the instruction reads.
    pub fn arity(self) -> usize {
        match self {
            LirMapOp::Make => 0,
            LirMapOp::Get { .. } | LirMapOp::Has | LirMapOp::Delete => 2,
            LirMapOp::Set => 3,
            LirMapOp::Len | LirMapOp::Keys | LirMapOp::Values => 1,
        }
    }

    /// The SSA result type of a value-producing op, `None` for the pure-effect
    /// ops (`Set`, `Delete`).
    pub fn result_ty(self) -> Option<LirType> {
        match self {
            LirMapOp::Make => Some(LirType::Ptr),
            LirMapOp::Get { value } => Some(value),
            LirMapOp::Has => Some(LirType::Bool),
            LirMapOp::Len => Some(LirType::I64),
            LirMapOp::Keys | LirMapOp::Values => Some(LirType::Slice),
            LirMapOp::Set | LirMapOp::Delete => None,
        }
    }
}
