//! The `instruction_span` accessor lives apart from the instruction model so
//! `inst.rs` stays within the TEST-LAYOUT-07 line budget while still offering
//! one canonical span lookup for lowerers and backends.

use crate::v2::inst::InstructionV2;

pub fn instruction_span(inst: &InstructionV2) -> Option<&utiny_core::diagnostic::SourceSpan> {
    match inst {
        InstructionV2::IndexArrayAt { source, .. }
        | InstructionV2::SetArrayElemAt { source, .. }
        | InstructionV2::ReadUnionFieldAt { source, .. }
        | InstructionV2::WriteUnionFieldAt { source, .. }
        | InstructionV2::StackAllocAt { source, .. }
        | InstructionV2::HeapAllocAt { source, .. }
        | InstructionV2::HeapFreeAt { source, .. }
        | InstructionV2::LoadPtrAt { source, .. }
        | InstructionV2::StorePtrAt { source, .. }
        | InstructionV2::PtrAddAt { source, .. }
        | InstructionV2::PtrDiffAt { source, .. }
        | InstructionV2::SliceMakeAt { source, .. }
        | InstructionV2::SliceSubAt { source, .. }
        | InstructionV2::SliceGetAt { source, .. }
        | InstructionV2::SliceSetAt { source, .. }
        | InstructionV2::SliceAppendAt { source, .. }
        | InstructionV2::SliceCopyAt { source, .. }
        | InstructionV2::StringIndexAt { source }
        | InstructionV2::StringSliceAt { source }
        | InstructionV2::StringConcatAt { source }
        | InstructionV2::IntOpAt { source, .. }
        | InstructionV2::FloatOpAt { source, .. }
        | InstructionV2::ComplexOpAt { source, .. }
        | InstructionV2::CompareAt { source, .. }
        | InstructionV2::CastAt { source, .. }
        | InstructionV2::CallIndirectAt { source, .. }
        | InstructionV2::CallIndirectVariadic { source, .. }
        | InstructionV2::VaStart { source, .. }
        | InstructionV2::VaEnd { source, .. }
        | InstructionV2::VaCopy { source, .. }
        | InstructionV2::VaArg { source, .. }
        | InstructionV2::FrameAddr { source, .. }
        | InstructionV2::ReturnAddr { source, .. }
        | InstructionV2::BuiltinAt { source, .. } => Some(source),
        _ => None,
    }
}
