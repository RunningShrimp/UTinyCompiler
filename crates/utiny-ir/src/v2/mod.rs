use utiny_base::diagnostic::SourceSpan;

pub mod analysis;
pub mod inst;
pub mod inst_span;
pub use inst_span::instruction_span;
pub mod linker;
pub mod module;
pub mod types;
pub mod verify;

pub use inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, DynBinaryOp, DynContainerOp, DynLiteral,
    DynUnaryOp, FloatOp, FunctionIrV2, ITableDef, InstructionV2, IntOp, OverflowMode, ProgramIrV2,
    SelectCaseOp, StdlibBuiltinOp, TerminatorV2, VerifiedIrV2,
};
pub use linker::{link_modules_v2, link_modules_v2_bag, link_modules_v2_bag_extern};
pub use module::{
    ExportFunc, ImportFunc, LIBRARY_FORMAT_V1, LibraryArchive, MODULE_FORMAT_V1, ModuleArtifact,
    ModuleIrV2, VerifiedLibraryArchive, VerifiedModuleIrV2, verify_module_ir_v2,
};
pub use types::{
    BitFieldSpec, ChanDir, FloatWidth, IntWidth, InterfaceMethodSig, MAX_BY_VALUE_AGGREGATE_BYTES,
    MAX_TYPE_DEPTH, MAX_TYPE_TABLE_ENTRIES, NominalId, Qualifiers, StructFieldDef,
    TaggedVariantDef, TypeId, TypeKind, TypeTable, UnionFieldDef,
};
pub use verify::{
    default_entry_policy, verify_ir_v2, verify_ir_v2_library, verify_ir_v2_with_policy,
};

// --- unwind_scan ---
// Static unwinding scan for ABI-CC-10 (SPEC-ABI-001 7.6).
//
// Answers one question per function: can an exception statically escape the
// function while no exception handler is active? If the function is a
// public export, such an escape unwinds out of the utiny.abi.v1 boundary.
//
// Handler depth is propagated along the control-flow graph: a `TryPush`
// raises the depth inside its own block and, through the exception edge,
// inside its `catch_block` (the handler is still active while the catch
// body runs); `TryPop` lowers it. A `ThrowAt` or `RethrowAt` executed at
// depth 0 escapes the function.
//
// Known conservative gap, recorded in the SPEC: the rethrow tail the
// compiler emits for unmatched catch types runs inside an active handler,
// and catch-match reachability is not statically decidable here because the
// thrown payload type is erased into the exception box. An unmatched-catch
// rethrow that escapes the function is therefore accepted by this scan and
// remains on the SPEC runtime-guard TODO path.

/// Returns the source span of the first instruction that provably unwinds
/// out of `function` while no exception handler is active.
pub(crate) fn first_unwind_escape(function: &FunctionIrV2) -> Option<SourceSpan> {
    let entry_depths = propagate_handler_depths(function);
    for (block_index, block) in function.blocks.iter().enumerate() {
        let mut depth = entry_depths[block_index].unwrap_or(0);
        for instruction in &block.instructions {
            match instruction {
                InstructionV2::TryPush { .. } => depth += 1,
                InstructionV2::TryPop => depth = depth.saturating_sub(1),
                InstructionV2::ThrowAt { source, .. } if depth == 0 => return Some(source.clone()),
                InstructionV2::RethrowAt { source } if depth == 0 => return Some(source.clone()),
                _ => {}
            }
        }
    }
    None
}

/// Propagates the exception-handler depth of every block entry: normal edges
/// (`Jump`/`Branch`) carry the depth after the block's `TryPush`/`TryPop`
/// instructions; the `TryPush` exception edge carries the raised depth into
/// the `catch_block`, because the handler is still active inside it. Depth
/// merges take the maximum, which can only under-report escapes — the same
/// conservative direction as the documented gap.
fn propagate_handler_depths(function: &FunctionIrV2) -> Vec<Option<usize>> {
    let mut entry_depths: Vec<Option<usize>> = vec![None; function.blocks.len()];
    let mut worklist: Vec<(usize, usize)> = vec![(function.entry, 0)];
    while let Some((index, depth)) = worklist.pop() {
        if entry_depths[index].is_some_and(|known| known >= depth) {
            continue;
        }
        entry_depths[index] = Some(entry_depths[index].unwrap_or(0).max(depth));
        let mut current = depth;
        for instruction in &function.blocks[index].instructions {
            match instruction {
                InstructionV2::TryPush { catch_block, .. } => {
                    current += 1;
                    worklist.push((*catch_block, current));
                }
                InstructionV2::TryPop => current = current.saturating_sub(1),
                _ => {}
            }
        }
        match &function.blocks[index].terminator {
            TerminatorV2::Jump { target } => worklist.push((*target, current)),
            TerminatorV2::Branch { if_true, if_false } => {
                worklist.push((*if_true, current));
                worklist.push((*if_false, current));
            }
            TerminatorV2::Return { .. } => {}
        }
    }
    entry_depths
}
