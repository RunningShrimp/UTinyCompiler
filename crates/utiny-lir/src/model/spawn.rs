use super::*;

/// The callee of a goroutine spawn (IR v2 `SpawnGoroutineDirect` /
/// `SpawnGoroutineIndirect`).
///
/// A direct spawn names the IR function; an indirect spawn consumes a function
/// value or closure handle, exactly like [`LirInst::CallIndirect`]. The
/// argument registers are kept on [`LirInst::Spawn`] itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum LirSpawnTarget {
    /// Start the named IR function; the spawn's `args` are its parameters.
    Direct { callee: String },
    /// Start through a function value or closure handle in `callee` (`Ptr`).
    Indirect { callee: Reg, is_closure: bool },
}
