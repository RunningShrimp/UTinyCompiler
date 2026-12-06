use super::state::VmState;
use super::unwind::push_cleanup_frame;
use super::*;

pub(super) fn step_scope(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let VmState {
        mem,
        frames,
        stack,
        limits,
        ..
    } = st;
    let frame_depth = frames.len();
    let frame = frames.last_mut().expect("active frame");
    match inst {
        InstructionV2::ScopeEnter => {
            frame.scope_depth += 1;
        }
        InstructionV2::ScopeExit => {
            let cur_scope = frame.scope_depth;
            let has_cleanup = frame
                .cleanups
                .last()
                .is_some_and(|(sd, _)| *sd >= cur_scope && cur_scope > 0);
            if has_cleanup {
                let (_, thunk) = frame.cleanups.pop().expect("cleanup");
                // Re-execute ScopeExit once this cleanup finishes so all cleanups in the
                // scope run in strict LIFO order BEFORE stack memory is released!
                frame.instruction -= 1;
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
            } else {
                mem.release_scope(frame_depth, cur_scope);
                frame.scope_depth = cur_scope.saturating_sub(1);
            }
        }
        _ => unreachable!("scope dispatch"),
    }
    Ok(())
}
