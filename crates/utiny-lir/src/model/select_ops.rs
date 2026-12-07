use super::*;

/// One case of a select over channel operations.
///
/// The IR `SelectAt` writes a receive's value and `ok` flag into frame locals
/// as a side effect; LIR has one definition per instruction, so a receive case
/// carries the *addresses* of those locals and stores through them. A send case
/// carries the value to send and its declared type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LirSelectCase {
    Send {
        chan: Reg,
        value: Reg,
        value_ty: LirType,
    },
    Recv {
        chan: Reg,
        value_ty: LirType,
        /// Address of the frame local that receives the value, if the IR
        /// carried a destination slot.
        dst: Option<Reg>,
        /// Address of the bool frame local that receives the `ok` flag.
        ok: Option<Reg>,
    },
}
