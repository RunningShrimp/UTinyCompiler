use super::goroutine::{GoroutineState, build_deadlock_diag};
use super::limits::validate_limits;
use super::state::VmState;
use super::step_builtin::step_builtin;
use super::step_call::step_call;
use super::step_chan::step_chan;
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
use super::step_values::step_values;
use super::unwind::{
    push_cleanup_frame, push_defer_thunk_frame, step_exc_unwind_frames, step_unwind_frames,
};
use super::*;

pub(super) fn run_function_v2(
    verified: &VerifiedIrV2,
    entry: usize,
    arguments: &[VmValue],
    limits: RunLimitsV2,
) -> DiagnosticResult<VmExecResult> {
    validate_limits(limits)?;
    let program = verified.program();
    let mut st = VmState::new(verified, entry, arguments, limits);

    loop {
        if st.quantum_left == 0 && !st.ready.is_empty() {
            st.switch_to_ready();
        }
        let VmState {
            mem,
            stdout_buf,
            stderr_buf,
            goroutines,
            ready,
            cur_gid,
            frames,
            stack,
            active_panic,
            active_exception,
            remaining,
            quantum_left,
            total_steps,
            limits,
            ..
        } = &mut st;
        let frame_depth = frames.len();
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
                | InstructionV2::CallIndirectAt { .. } => {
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
                InstructionV2::DeferPush { recover_block, .. } => {
                    let thunk = stack.pop().expect("stack");
                    let cur = frames.last_mut().expect("active frame");
                    cur.defers.push(thunk);
                    if let Some(rb) = recover_block {
                        cur.recover_block = Some(*rb);
                    }
                }
                InstructionV2::DeferRun { source } => {
                    let next_thunk = frames.last_mut().expect("active frame").defers.pop();
                    if let Some(thunk) = next_thunk {
                        // Re-execute DeferRun when this deferred thunk returns so all defers run in LIFO order.
                        frames.last_mut().expect("active frame").instruction -= 1;
                        push_defer_thunk_frame(
                            verified,
                            &mut *frames,
                            stack,
                            thunk,
                            limits.max_frames,
                            source,
                        )?;
                    }
                }
                InstructionV2::PanicAt { source, .. } => {
                    let val = stack.pop().expect("stack");
                    *active_panic = Some((val, source.clone()));
                    let cur = frames.last_mut().expect("active frame");
                    cur.unwinding = true;
                    stack.truncate(cur.stack_base);
                    if let Some(err) = step_unwind_frames(
                        verified,
                        &mut *frames,
                        &mut *stack,
                        &mut *mem,
                        &mut *active_panic,
                        limits.max_frames,
                    ) {
                        return Err(err);
                    }
                    if frames.is_empty() {
                        if *cur_gid == 0 {
                            return Ok(VmExecResult {
                                values: Vec::new(),
                                stdout: std::mem::take(stdout_buf),
                                stderr: std::mem::take(stderr_buf),
                            });
                        }
                        goroutines[*cur_gid].state = GoroutineState::Finished;
                        let Some(next_gid) = ready.pop_front() else {
                            return Err(build_deadlock_diag(goroutines));
                        };
                        *cur_gid = next_gid;
                        *frames = std::mem::take(&mut goroutines[*cur_gid].frames);
                        *stack = std::mem::take(&mut goroutines[*cur_gid].stack);
                        *active_panic = goroutines[*cur_gid].active_panic.take();
                        *quantum_left = limits.quantum_steps;
                    }
                }
                InstructionV2::Recover { .. } => {
                    let is_defer = frames.last().is_some_and(|f| f.is_defer_frame);
                    if is_defer {
                        if let Some((val, _)) = active_panic.take() {
                            stack.push(val);
                        } else {
                            stack.push(VmValue::Interface {
                                concrete_ty: None,
                                itable_idx: None,
                                payload: None,
                            });
                        }
                    } else {
                        stack.push(VmValue::Interface {
                            concrete_ty: None,
                            itable_idx: None,
                            payload: None,
                        });
                    }
                }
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
            }
            continue;
        }

        match block.terminator {
            TerminatorV2::Jump { target } => frame.jump(target),
            TerminatorV2::Branch { if_true, if_false } => {
                let VmValue::Bool { value } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                frame.jump(if value { if_true } else { if_false });
            }
            TerminatorV2::Return { count } => {
                // Drain remaining scope RAII cleanups in strict LIFO order before popping frame!
                if !frame.cleanups.is_empty() {
                    if frame.pending_return.is_none() {
                        let split = stack.len().saturating_sub(count);
                        frame.pending_return = Some(stack.split_off(split));
                    }
                    let (_, thunk) = frame.cleanups.pop().expect("cleanup");
                    let dummy = SourceSpan {
                        file: String::new(),
                        start: 0,
                        end: 0,
                    };
                    push_cleanup_frame(
                        verified,
                        &mut *frames,
                        stack,
                        thunk,
                        limits.max_frames,
                        false,
                        &dummy,
                    )?;
                    continue;
                }
                let stashed = frame.pending_return.take();
                mem.release_frame(frame_depth);
                frames.pop();
                if let Some(vals) = stashed {
                    stack.extend(vals);
                }
                if frames.last().is_some_and(|f| f.exc_unwinding) {
                    if let Some(err) = step_exc_unwind_frames(
                        verified,
                        &mut *frames,
                        &mut *stack,
                        &mut *mem,
                        &mut *active_exception,
                        limits.max_frames,
                    ) {
                        return Err(err);
                    }
                }
                if frames.last().is_some_and(|f| f.unwinding) {
                    if let Some(err) = step_unwind_frames(
                        verified,
                        &mut *frames,
                        &mut *stack,
                        &mut *mem,
                        &mut *active_panic,
                        limits.max_frames,
                    ) {
                        return Err(err);
                    }
                }
                if frames.is_empty() {
                    let split = stack.len().saturating_sub(count);
                    let ret_vals = stack.split_off(split);
                    if *cur_gid == 0 {
                        return Ok(VmExecResult {
                            values: ret_vals,
                            stdout: std::mem::take(stdout_buf),
                            stderr: std::mem::take(stderr_buf),
                        });
                    }
                    goroutines[*cur_gid].state = GoroutineState::Finished;
                    let Some(next_gid) = ready.pop_front() else {
                        return Err(build_deadlock_diag(goroutines));
                    };
                    *cur_gid = next_gid;
                    *frames = std::mem::take(&mut goroutines[*cur_gid].frames);
                    *stack = std::mem::take(&mut goroutines[*cur_gid].stack);
                    *active_panic = goroutines[*cur_gid].active_panic.take();
                    *active_exception = goroutines[*cur_gid].active_exception.take();
                    *quantum_left = limits.quantum_steps;
                }
            }
        }
    }
}
