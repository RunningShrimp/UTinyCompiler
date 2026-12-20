use std::cell::RefCell;
use std::rc::Rc;

use super::frame::FrameV2;
use super::limits::validate_limits;
use super::state::{Flow, VmState};
use super::step_builtin::step_builtin;
use super::step_call::step_call;
use super::step_chan::step_chan;
use super::step_defer::step_defer;
use super::step_enum_dyn::step_enum_dyn;
use super::step_exception::step_exception;
use super::step_goroutine::step_goroutine;
use super::step_interface::step_interface;
use super::step_map::step_map;
use super::step_numeric::step_numeric;
use super::step_ptr::step_ptr;
use super::step_rc::step_rc;
use super::step_scope::step_scope;
use super::step_select::step_select;
use super::step_slice::step_slice;
use super::step_string::step_string;
use super::step_terminator::step_terminator;
use super::step_values::step_values;
use super::*;

pub(super) fn run_function_v2(
    verified: &VerifiedIrV2,
    entry: usize,
    arguments: &[VmValue],
    limits: RunLimitsV2,
) -> DiagnosticResult<VmExecResult> {
    run_function_v2_with_oracle(
        verified,
        entry,
        arguments,
        limits,
        Vec::new(),
        Rc::new(RefCell::new(Vec::new())),
    )
}

/// P5.1b exploration entry: identical stepping loop, but the scheduler
/// consults a replay-capable decision oracle so alternative goroutine
/// schedules can be enumerated. Every (choice, arity) scheduling decision is
/// appended to `decisions`.
pub(super) fn run_function_v2_with_oracle(
    verified: &VerifiedIrV2,
    entry: usize,
    arguments: &[VmValue],
    limits: RunLimitsV2,
    replay: Vec<u64>,
    decisions: Rc<RefCell<Vec<(u64, u64)>>>,
) -> DiagnosticResult<VmExecResult> {
    validate_limits(limits)?;
    let program = verified.program();
    let mut st = VmState::with_exploration(verified, entry, arguments, limits, replay, decisions);
    // R2-01 rework: synthesized global-initializer functions (named with the
    // reserved "__utiny_globals_init" prefix, emitted in declaration order)
    // run before the entry function. Pre-pushing their frames in REVERSE
    // program order makes the LIFO frame stack execute them in forward order:
    // each Ret pops back to the next initializer until the entry frame, still
    // parked at instruction 0, resumes. The globals map lives in the same
    // VmState, so cells created here are shared with the whole program.
    let init_indices: Vec<usize> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.name.starts_with("__utiny_globals_init"))
        .map(|(i, _)| i)
        .collect();
    for idx in init_indices.into_iter().rev() {
        st.frames.push(FrameV2::new(verified, idx));
    }

    loop {
        if st.quantum_left == 0 && !st.ready.is_empty() {
            st.switch_to_ready();
        }
        let VmState {
            frames,
            remaining,
            quantum_left,
            total_steps,
            ..
        } = &mut st;
        let frame = frames.last_mut().expect("active frame");
        let fn_idx = frame.function;
        let blk_idx = frame.block;
        let func = &program.functions[fn_idx];
        let block = &func.blocks[blk_idx];

        *remaining = remaining.checked_sub(1).ok_or_else(|| {
            Diagnostic::project_config(
                "E-VM-BUDGET",
                "execution step budget is exhausted",
                "increase max_steps or inspect program control flow",
            )
        })?;
        *total_steps += 1;
        *quantum_left = quantum_left.saturating_sub(1);

        if let Some(inst) = block.instructions.get(frame.instruction) {
            frame.instruction += 1;
            match inst {
                InstructionV2::ConstUnit
                | InstructionV2::ConstBool(..)
                | InstructionV2::ConstInt { .. }
                | InstructionV2::ConstFloat { .. }
                | InstructionV2::ConstComplex { .. }
                | InstructionV2::ConstString(..)
                | InstructionV2::ConstNull(..)
                | InstructionV2::ConstFunc { .. }
                | InstructionV2::ZeroInit(..)
                | InstructionV2::Local(..)
                | InstructionV2::LoadLocal(..)
                | InstructionV2::StoreLocal(..)
                | InstructionV2::MakeArray { .. }
                | InstructionV2::MakeStruct { .. }
                | InstructionV2::MakeUnion { .. }
                | InstructionV2::IndexArrayAt { .. }
                | InstructionV2::SetArrayElemAt { .. }
                | InstructionV2::ProjectField { .. }
                | InstructionV2::SetField { .. }
                | InstructionV2::ReadUnionFieldAt { .. }
                | InstructionV2::WriteUnionFieldAt { .. }
                | InstructionV2::WrapNamed { .. }
                | InstructionV2::UnwrapNamed { .. } => {
                    step_values(verified, &mut st, inst)?;
                }
                InstructionV2::ScopeEnter | InstructionV2::ScopeExit => {
                    step_scope(verified, &mut st, inst)?;
                }
                InstructionV2::StackAllocAt { .. }
                | InstructionV2::GlobalCell { .. }
                | InstructionV2::HeapAllocAt { .. }
                | InstructionV2::HeapFreeAt { .. }
                | InstructionV2::MarkReadonly { .. }
                | InstructionV2::LoadPtrAt { .. }
                | InstructionV2::StorePtrAt { .. }
                | InstructionV2::PtrAddAt { .. }
                | InstructionV2::PtrDiffAt { .. }
                | InstructionV2::FieldPtr { .. } => {
                    step_ptr(verified, &mut st, inst)?;
                }
                InstructionV2::SliceMakeAt { .. }
                | InstructionV2::SliceSubAt { .. }
                | InstructionV2::SliceLen(..)
                | InstructionV2::SliceCap(..)
                | InstructionV2::SliceGetAt { .. }
                | InstructionV2::SliceSetAt { .. }
                | InstructionV2::SliceAppendAt { .. }
                | InstructionV2::SliceCopyAt { .. } => {
                    step_slice(verified, &mut st, inst)?;
                }
                InstructionV2::StringLen
                | InstructionV2::StringIndexAt { .. }
                | InstructionV2::StringSliceAt { .. }
                | InstructionV2::StringConcatAt { .. } => {
                    step_string(verified, &mut st, inst)?;
                }
                InstructionV2::IntOpAt { .. }
                | InstructionV2::FloatOpAt { .. }
                | InstructionV2::ComplexOpAt { .. }
                | InstructionV2::CompareAt { .. }
                | InstructionV2::Not
                | InstructionV2::CastAt { .. } => {
                    step_numeric(verified, &mut st, inst)?;
                }
                InstructionV2::CallDirect { .. }
                | InstructionV2::CallExtern { .. }
                | InstructionV2::CallIndirectAt { .. }
                | InstructionV2::CallDirectVariadic { .. }
                | InstructionV2::CallExternVariadic { .. }
                | InstructionV2::CallIndirectVariadic { .. } => {
                    step_call(verified, &mut st, inst)?;
                }
                InstructionV2::MapMake { .. }
                | InstructionV2::MapGetAt { .. }
                | InstructionV2::MapSetAt { .. }
                | InstructionV2::MapDeleteAt { .. }
                | InstructionV2::MapLen(..)
                | InstructionV2::MapEntriesAt { .. } => {
                    step_map(verified, &mut st, inst)?;
                }
                InstructionV2::MakeClosure { .. }
                | InstructionV2::MakeInterface { .. }
                | InstructionV2::WidenInterface { .. }
                | InstructionV2::CallInterfaceAt { .. }
                | InstructionV2::TypeAssertAt { .. }
                | InstructionV2::InterfaceTypeId(..) => {
                    step_interface(verified, &mut st, inst)?;
                }
                InstructionV2::ChanMakeAt { .. }
                | InstructionV2::ChanSendAt { .. }
                | InstructionV2::ChanRecvAt { .. }
                | InstructionV2::ChanCloseAt { .. }
                | InstructionV2::ChanLen(..)
                | InstructionV2::ChanCap(..) => {
                    step_chan(verified, &mut st, inst)?;
                }
                InstructionV2::SpawnGoroutineDirect { .. }
                | InstructionV2::SpawnGoroutineIndirect { .. } => {
                    step_goroutine(verified, &mut st, inst)?;
                }
                InstructionV2::SelectAt { .. } => {
                    step_select(verified, &mut st, inst)?;
                }
                InstructionV2::BuiltinAt { .. } => {
                    step_builtin(verified, &mut st, inst)?;
                }
                InstructionV2::DeferPush { .. }
                | InstructionV2::DeferRun { .. }
                | InstructionV2::PanicAt { .. }
                | InstructionV2::Recover { .. } => match step_defer(verified, &mut st, inst)? {
                    Flow::Next => {}
                    Flow::Done(done) => return Ok(done),
                },
                InstructionV2::SliceFromArrayPtr { .. }
                | InstructionV2::MakeTaggedEnum { .. }
                | InstructionV2::TaggedEnumTag { .. }
                | InstructionV2::TaggedEnumPayloadAt { .. }
                | InstructionV2::DynBox { .. }
                | InstructionV2::DynUnboxAt { .. }
                | InstructionV2::DynConst { .. }
                | InstructionV2::DynUnaryAt { .. }
                | InstructionV2::DynBinaryAt { .. }
                | InstructionV2::DynContainerAt { .. } => {
                    step_enum_dyn(verified, &mut st, inst)?;
                }
                InstructionV2::CleanupPush { .. }
                | InstructionV2::TryPush { .. }
                | InstructionV2::TryPop
                | InstructionV2::ThrowAt { .. }
                | InstructionV2::CatchValue { .. }
                | InstructionV2::RethrowAt { .. }
                | InstructionV2::ClearException => {
                    step_exception(verified, &mut st, inst)?;
                }
                InstructionV2::RcNewAt { .. }
                | InstructionV2::RcClone { .. }
                | InstructionV2::RcDropAt { .. }
                | InstructionV2::RcDerefAt { .. }
                | InstructionV2::RcAsPtrAt { .. }
                | InstructionV2::RcStrongCount { .. }
                | InstructionV2::RefCellNewAt { .. }
                | InstructionV2::RefCellBorrowAt { .. }
                | InstructionV2::RefCellReleaseAt { .. }
                | InstructionV2::Drop => {
                    step_rc(verified, &mut st, inst)?;
                }
                InstructionV2::AsmAt { source, .. } => {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-ASM",
                        "inline assembly cannot execute on the portable VM",
                        "emit to a native backend instead; the VM stays a pure-software oracle",
                        Some(source),
                    ));
                }
                // W13-A (VA-1 D): the marker is signature metadata only.
                InstructionV2::MarkVariadic => {}
                InstructionV2::VaStart { .. }
                | InstructionV2::VaEnd { .. }
                | InstructionV2::VaCopy { .. }
                | InstructionV2::VaArg { .. } => {
                    return Err(super::varargs::variadic_definition_unsupported());
                }
                InstructionV2::FrameAddr { .. } | InstructionV2::ReturnAddr { .. } => {
                    return Err(super::varargs::address_builtin_unsupported());
                }
            }
            continue;
        }

        match step_terminator(verified, &mut st, &block.terminator)? {
            Flow::Next => {}
            Flow::Done(done) => return Ok(done),
        }
    }
}
