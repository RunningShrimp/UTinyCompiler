use super::*;

/// One operation over an opaque channel handle (IR v2 `ChanMakeAt`, `ChanSendAt`, ...).
///
/// A channel handle is a `Ptr`: the LIR keeps the channel runtime opaque,
/// exactly as it keeps maps and interfaces opaque. A checked receive in IR v2
/// pushes the value and then an `ok` bool; LIR has one definition per
/// instruction, so lowering emits `RecvOk` (a non-consuming peek: would a
/// receive yield a value?) before `Recv` and pushes both registers. The peek
/// must come first: receiving would drain a buffered value out of a closed
/// channel and turn the following `ok` into a false negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirChanOp {
    Make { elem: LirType },
    Send { elem: LirType },
    Recv { elem: LirType },
    RecvOk { elem: LirType },
    Close,
    Len,
    Cap,
}

impl LirChanOp {
    /// Number of operands the instruction reads.
    pub fn arity(self) -> usize {
        match self {
            LirChanOp::Make { .. } => 1,
            LirChanOp::Send { .. } => 2,
            LirChanOp::Recv { .. }
            | LirChanOp::RecvOk { .. }
            | LirChanOp::Close
            | LirChanOp::Len
            | LirChanOp::Cap => 1,
        }
    }

    /// The SSA result type of a value-producing op, `None` for `Send`/`Close`.
    pub fn result_ty(self) -> Option<LirType> {
        match self {
            LirChanOp::Make { .. } => Some(LirType::Ptr),
            LirChanOp::Recv { elem } => Some(elem),
            LirChanOp::RecvOk { .. } => Some(LirType::Bool),
            LirChanOp::Len | LirChanOp::Cap => Some(LirType::I64),
            LirChanOp::Send { .. } | LirChanOp::Close => None,
        }
    }
}
