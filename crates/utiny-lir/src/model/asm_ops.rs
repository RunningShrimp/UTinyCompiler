use super::*;

/// One GNU extended-assembly operand in lowered form.
///
/// Output operands carry the destination pointer register the asm block
/// writes through; an exact-`"m"` input operand carries the pointer to the
/// original lvalue object it names, and every other input carries the value
/// register it reads. The constraint string passes through to the downstream
/// C emitter verbatim; the mid-end treats the whole instruction as an opaque
/// barrier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LirAsmOperand {
    /// Symbolic name for `%[name]` template references, when present.
    pub name: Option<String>,
    /// GCC constraint letter(s), verbatim (e.g. `=r`, `r`, `m`).
    pub constraint: String,
    /// The LIR type of the value behind `reg`.
    pub ty: LirType,
    /// Output or exact-`m` input: the pointer register to the storage; other
    /// inputs: the value register read.
    pub reg: Reg,
    /// Byte size of an aggregate operand accepted as a strict GNU memory
    /// operand (`m`/`=m`/`+m`); `None` for scalar operands. The emitter
    /// prints `*(unsigned char (*)[aggregate_bytes])vR` so the downstream
    /// compiler receives the whole object with its exact size.
    #[serde(default)]
    pub aggregate_bytes: Option<u64>,
}
