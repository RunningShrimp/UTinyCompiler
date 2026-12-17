//! Interpreter value model (N-01b, AC-NATIVE-12): the constant-expression
//! stack values, the string-literal backing buffers and the write-recording
//! half of the `Interp` impl.

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::inst::InstructionV2;
use utiny_ir::v2::types::TypeId;

use super::dynamic_init;
use super::global_const::GlobalConst;
use super::interp_fn::Interp;

#[derive(Debug, Clone, Default)]
pub(super) enum Value {
    Bits(u64),
    Float(u64),
    Str(Vec<u8>),
    #[default]
    Null,
    Agg(Vec<GlobalConst>),
    CellPtr {
        name: String,
        elem_offset: i64,
    },
    Zero,
    /// Address of a string-literal backing buffer (a `HeapAllocAt` inside the
    /// init function); the buffer's bytes become a private static object.
    HeapRef(usize),
}

/// Backing storage of one string-literal allocation.
#[derive(Debug)]
pub(super) struct HeapBuf {
    pub(super) content_ty: TypeId,
    pub(super) content: Option<GlobalConst>,
}

impl Interp {
    pub(super) fn const_of(&mut self, v: Value, ty_hint: TypeId) -> DiagnosticResult<GlobalConst> {
        match v {
            Value::Bits(bits) | Value::Float(bits) => {
                // The type travels with the cell; the renderer masks/renders by
                // the cell's own scalar width.
                Ok(GlobalConst::Scalar { ty: ty_hint, bits })
            }
            Value::Str(b) => Ok(GlobalConst::Str(b)),
            Value::Null => Ok(GlobalConst::Null),
            Value::Agg(items) => Ok(GlobalConst::Agg(items)),
            Value::CellPtr { name, elem_offset } => Ok(GlobalConst::PtrCell {
                base: name,
                elem_offset,
            }),
            Value::HeapRef(id) => {
                // A pointer cell whose value is a string-literal buffer points
                // at the private static object the emitter emits for it.
                Ok(GlobalConst::PtrCell {
                    base: format!("utiny_lit{id}"),
                    elem_offset: 0,
                })
            }
            Value::Zero => Ok(GlobalConst::Null),
        }
    }

    pub(super) fn record_write(
        &mut self,
        name: String,
        offset: i64,
        konst: GlobalConst,
    ) -> DiagnosticResult<()> {
        let slot = self.writes.entry(name).or_insert(None);
        match slot {
            Some(existing) => match (&mut *existing, konst) {
                (GlobalConst::Agg(items), GlobalConst::Agg(items2)) => {
                    if items2.len() != items.len() {
                        return Err(dynamic_init("conflicting whole-block initializers"));
                    }
                    *existing = GlobalConst::Agg(items2);
                }
                (GlobalConst::Agg(items), other) => {
                    let idx = usize::try_from(offset)
                        .map_err(|_| dynamic_init("a negative element offset"))?;
                    if idx >= items.len() {
                        return Err(dynamic_init("an element write beyond the cell"));
                    }
                    items[idx] = other;
                }
                (_, other) => {
                    if offset != 0 {
                        return Err(dynamic_init("an element write on a scalar cell"));
                    }
                    *slot = Some(other);
                }
            },
            None => {
                *slot = Some(match offset {
                    0 => konst,
                    _ => {
                        return Err(dynamic_init(
                            "an element write on a cell whose whole-block initializer is unknown",
                        ));
                    }
                });
            }
        }
        Ok(())
    }
}

pub(super) fn inst_opcode(inst: &InstructionV2) -> &'static str {
    match inst {
        InstructionV2::CallDirect { .. } => "CallDirect",
        InstructionV2::CallExtern { .. } => "CallExtern",
        InstructionV2::IntOpAt { .. } => "IntOpAt",
        InstructionV2::FloatOpAt { .. } => "FloatOpAt",
        InstructionV2::CompareAt { .. } => "CompareAt",
        InstructionV2::CastAt { .. } => "CastAt",
        InstructionV2::SliceMakeAt { .. } => "SliceMakeAt",
        InstructionV2::MapMake { .. } => "MapMake",
        InstructionV2::HeapAllocAt { .. } => "HeapAllocAt",
        InstructionV2::StackAllocAt { .. } => "StackAllocAt",
        _ => "a non-constant instruction",
    }
}
