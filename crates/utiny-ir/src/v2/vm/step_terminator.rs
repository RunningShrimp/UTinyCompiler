use super::goroutine::{GoroutineState, build_deadlock_diag};
use super::state::{Flow, VmState};
use super::unwind::{push_cleanup_frame, step_exc_unwind_frames, step_unwind_frames};
use super::*;

pub(super) fn step_terminator(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    terminator: &TerminatorV2,
) -> DiagnosticResult<Flow> {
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
        quantum_left,
        limits,
        oracle,
        ..
    } = st;
    let frame_depth = frames.len();
    let frame = frames.last_mut().expect("active frame");
    match terminator {
        TerminatorV2::Jump { target } => frame.jump(*target),
        TerminatorV2::Branch { if_true, if_false } => {
            let VmValue::Bool { value } = stack.pop().expect("stack") else {
                unreachable!()
            };
            frame.jump(if value { *if_true } else { *if_false });
        }
        TerminatorV2::AsmGoto { .. } => {
            // Verified IR places AsmGoto only right after a labeled `AsmAt`,
            // which already refuses execution above; keep this arm explicit
            // instead of an `unreachable!()` (AG-2).
            return Err(Diagnostic::runtime_fault(
                "E-VM-ASM",
                "inline assembly cannot execute on the portable VM",
                "emit to a native backend instead; the VM stays a pure-software oracle",
                None,
            ));
        }
        TerminatorV2::Return { count } => {
            // Drain remaining scope RAII cleanups in strict LIFO order before popping frame!
            if !frame.cleanups.is_empty() {
                if frame.pending_return.is_none() {
                    let split = stack.len().saturating_sub(*count);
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
                return Ok(Flow::Next);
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
                let split = stack.len().saturating_sub(*count);
                let ret_vals = stack.split_off(split);
                if *cur_gid == 0 {
                    return Ok(Flow::Done(VmExecResult {
                        values: ret_vals,
                        stdout: std::mem::take(stdout_buf),
                        stderr: std::mem::take(stderr_buf),
                    }));
                }
                goroutines[*cur_gid].state = GoroutineState::Finished;
                if ready.is_empty() {
                    return Err(build_deadlock_diag(goroutines));
                }
                let pick = oracle.next(ready.len(), 0) as usize;
                let next_gid = ready.remove(pick).expect("non-empty ready queue");
                *cur_gid = next_gid;
                *frames = std::mem::take(&mut goroutines[*cur_gid].frames);
                *stack = std::mem::take(&mut goroutines[*cur_gid].stack);
                *active_panic = goroutines[*cur_gid].active_panic.take();
                *active_exception = goroutines[*cur_gid].active_exception.take();
                *quantum_left = limits.quantum_steps;
            }
        }
    }
    Ok(Flow::Next)
}
