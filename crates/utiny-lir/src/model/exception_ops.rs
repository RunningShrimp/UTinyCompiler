use super::*;

/// One operation of the IR v2 exception family (`TryPush`, `TryPop`,
/// `ThrowAt`, `CatchValue`, `RethrowAt`, `ClearException`).
///
/// An exception value is an opaque handle, a `Ptr`: the LIR keeps unwinding
/// opaque, so the CFG has no edge from a throw to its handler and a `Catch` is
/// the only value the family produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirExceptionOp {
    /// Mark the start of a try region; `catch_block` is the block that runs
    /// when an exception unwinds through it.
    TryPush {
        catch_block: u32,
    },
    TryPop,
    Throw {
        value: LirType,
    },
    Catch {
        value: LirType,
    },
    Rethrow,
    Clear,
}

impl LirExceptionOp {
    /// Number of operands the instruction reads.
    pub fn arity(self) -> usize {
        match self {
            LirExceptionOp::Throw { .. } => 1,
            LirExceptionOp::TryPush { .. }
            | LirExceptionOp::TryPop
            | LirExceptionOp::Catch { .. }
            | LirExceptionOp::Rethrow
            | LirExceptionOp::Clear => 0,
        }
    }

    /// The SSA result type of a value-producing op, `None` for the rest.
    pub fn result_ty(self) -> Option<LirType> {
        match self {
            LirExceptionOp::Catch { value } => Some(value),
            LirExceptionOp::TryPush { .. }
            | LirExceptionOp::TryPop
            | LirExceptionOp::Throw { .. }
            | LirExceptionOp::Rethrow
            | LirExceptionOp::Clear => None,
        }
    }
}
