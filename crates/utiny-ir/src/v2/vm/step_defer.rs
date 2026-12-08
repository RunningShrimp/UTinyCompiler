use super::goroutine::{GoroutineState, build_deadlock_diag};
use super::state::{Flow, VmState};
use super::unwind::{push_defer_thunk_frame, step_unwind_frames};
use super::*;

pub(super) fn step_defer(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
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
        quantum_left,
        limits,
        oracle,
        ..
    } = st;
    match inst {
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
                    return Ok(Flow::Done(VmExecResult {
                        values: Vec::new(),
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
        _ => unreachable!("defer dispatch"),
    }
    Ok(Flow::Next)
}
