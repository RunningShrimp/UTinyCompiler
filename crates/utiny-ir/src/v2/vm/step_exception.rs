use super::frame::TryHandler;
use super::state::VmState;
use super::unwind::step_exc_unwind_frames;
use super::*;

pub(super) fn step_exception(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let VmState {
        mem,
        frames,
        stack,
        active_exception,
        limits,
        ..
    } = st;
    match inst {
        InstructionV2::CleanupPush { .. } => {
            let thunk = stack.pop().expect("stack");
            let cur = frames.last_mut().expect("active frame");
            let sd = cur.scope_depth;
            cur.cleanups.push((sd, thunk));
        }
        InstructionV2::TryPush {
            catch_block,
            exc_ty,
        } => {
            let cur = frames.last_mut().expect("active frame");
            let sd = cur.scope_depth;
            cur.try_handlers.push(TryHandler {
                catch_block: *catch_block,
                exc_ty: *exc_ty,
                scope_depth: sd,
                stack_height: stack.len(),
            });
        }
        InstructionV2::TryPop => {
            let cur = frames.last_mut().expect("active frame");
            if cur.try_handlers.pop().is_none() {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-TRY-UNDERFLOW",
                    "TryPop executed with no active exception handler",
                    "pair every TryPush with a matching TryPop",
                    None,
                ));
            }
        }
        InstructionV2::ThrowAt { exc_ty, source } => {
            let val = stack.pop().expect("stack");
            if frames.iter().any(|f| f.is_unwind_cleanup_frame) {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-DOUBLE-THROW",
                    "exception thrown while unwinding a scope cleanup/destructor",
                    "avoid throwing uncaught exceptions from destructors or Drop::drop",
                    Some(source),
                ));
            }
            *active_exception = Some((*exc_ty, val, source.clone()));
            let cur = frames.last_mut().expect("active frame");
            cur.exc_unwinding = true;
            cur.pending_return = None;
            stack.truncate(cur.stack_base);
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
        InstructionV2::CatchValue { exc_ty } => {
            let cur = frames.last().expect("active frame");
            let Some((caught_ty, val, span)) = &cur.caught_exception else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-EXCEPTION-TYPE",
                    "CatchValue executed with no active caught exception",
                    "only execute CatchValue inside a catch handler before ClearException",
                    None,
                ));
            };
            if *caught_ty != *exc_ty {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-EXCEPTION-TYPE",
                    "caught exception type does not match CatchValue TypeId",
                    "match the exception payload type in TryPush and CatchValue",
                    Some(span),
                ));
            }
            stack.push(val.clone());
        }
        InstructionV2::RethrowAt { source } => {
            if frames.iter().any(|f| f.is_unwind_cleanup_frame) {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-DOUBLE-THROW",
                    "exception rethrown while unwinding a scope cleanup/destructor",
                    "avoid rethrowing from destructors during stack unwinding",
                    Some(source),
                ));
            }
            let cur = frames.last_mut().expect("active frame");
            let Some((exc_ty, val, orig_span)) = cur.caught_exception.take() else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-EXCEPTION-TYPE",
                    "RethrowAt executed with no active caught exception",
                    "only execute bare rethrow inside an active catch handler",
                    Some(source),
                ));
            };
            *active_exception = Some((exc_ty, val, orig_span));
            cur.exc_unwinding = true;
            cur.pending_return = None;
            stack.truncate(cur.stack_base);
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
        InstructionV2::ClearException => {
            frames.last_mut().expect("active frame").caught_exception = None;
        }
        _ => unreachable!("exception dispatch"),
    }
    Ok(())
}
