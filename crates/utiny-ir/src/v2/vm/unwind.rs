use super::frame::FrameV2;
use super::*;

pub(super) fn push_cleanup_frame(
    verified: &VerifiedIrV2,
    frames: &mut Vec<FrameV2>,
    stack: &[VmValue],
    thunk: VmValue,
    max_frames: usize,
    is_unwind: bool,
    source: &SourceSpan,
) -> DiagnosticResult<()> {
    let (function, env) = match thunk {
        VmValue::FuncPtr { function } => (function, None),
        VmValue::Closure { function, env } => (function, env),
        _ => unreachable!("CleanupPush verified Func TypeId"),
    };
    let Some(callee) = function else {
        return Err(Diagnostic::runtime_fault(
            "E-VM-NULL-CALL",
            "attempted scope cleanup through null function value",
            "register a valid cleanup function or closure",
            Some(source),
        ));
    };
    if frames.len() >= max_frames {
        return Err(Diagnostic::project_config(
            "E-VM-FRAME-BUDGET",
            "execution call depth budget is exhausted",
            "increase max_frames or inspect recursive destructors",
        ));
    }
    let mut called = FrameV2::new(verified, callee);
    if let Some(handle) = env {
        called.locals[0] = Some(VmValue::Pointer { handle });
    }
    called.is_cleanup_frame = true;
    called.is_unwind_cleanup_frame = is_unwind;
    called.stack_base = stack.len();
    frames.push(called);
    Ok(())
}

pub(super) fn step_exc_unwind_frames(
    verified: &VerifiedIrV2,
    frames: &mut Vec<FrameV2>,
    stack: &mut Vec<VmValue>,
    mem: &mut MemoryStore,
    active_exception: &mut Option<(TypeId, VmValue, SourceSpan)>,
    max_frames: usize,
) -> Option<Box<Diagnostic>> {
    loop {
        let depth = frames.len();
        let Some(top) = frames.last_mut() else {
            if let Some((_, val, span)) = active_exception.take() {
                return Some(Diagnostic::runtime_fault(
                    "E-VM-UNCAUGHT-EXCEPTION",
                    format!("uncaught exception: {}", val.display_cli()),
                    "handle the exception with a matching try/catch or try/except block",
                    Some(&span),
                ));
            }
            return None;
        };
        let target_scope = top.try_handlers.last().map(|h| h.scope_depth);
        let should_run_cleanup = match (top.cleanups.last(), target_scope) {
            (Some((sd, _)), Some(ts)) => *sd > ts,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if should_run_cleanup {
            let (_, thunk) = top.cleanups.pop().expect("cleanup");
            let source = active_exception
                .as_ref()
                .map(|(_, _, s)| s.clone())
                .unwrap_or_else(|| SourceSpan {
                    file: String::new(),
                    start: 0,
                    end: 0,
                });
            if let Err(err) =
                push_cleanup_frame(verified, frames, stack, thunk, max_frames, true, &source)
            {
                return Some(err);
            }
            return None;
        }
        if let Some(handler) = top.try_handlers.pop() {
            while top.scope_depth > handler.scope_depth {
                mem.release_scope(depth, top.scope_depth);
                top.scope_depth -= 1;
            }
            let matches_ty = active_exception
                .as_ref()
                .is_some_and(|(et, _, _)| *et == handler.exc_ty);
            if !matches_ty {
                continue;
            }
            top.exc_unwinding = false;
            top.caught_exception = active_exception.take();
            stack.truncate(handler.stack_height);
            top.jump(handler.catch_block);
            return None;
        }
        // No handler in this frame: release its stack allocations and unwind into caller.
        mem.release_frame(depth);
        let popped = frames.pop().expect("top frame");
        stack.truncate(popped.stack_base);
        if let Some(caller) = frames.last_mut() {
            caller.exc_unwinding = true;
            caller.pending_return = None;
            stack.truncate(caller.stack_base);
        }
    }
}

pub(super) fn push_defer_thunk_frame(
    verified: &VerifiedIrV2,
    frames: &mut Vec<FrameV2>,
    stack: &[VmValue],
    thunk: VmValue,
    max_frames: usize,
    source: &SourceSpan,
) -> DiagnosticResult<()> {
    let (function, env) = match thunk {
        VmValue::FuncPtr { function } => (function, None),
        VmValue::Closure { function, env } => (function, env),
        _ => unreachable!("DeferPush verified Func TypeId"),
    };
    let Some(callee) = function else {
        return Err(Diagnostic::runtime_fault(
            "E-VM-NULL-CALL",
            "attempted deferred call through nil function value",
            "check function value before deferring",
            Some(source),
        ));
    };
    if frames.len() >= max_frames {
        return Err(Diagnostic::project_config(
            "E-VM-FRAME-BUDGET",
            "execution call depth budget is exhausted",
            "increase max_frames or inspect recursive calls",
        ));
    }
    let mut called = FrameV2::new(verified, callee);
    if let Some(handle) = env {
        called.locals[0] = Some(VmValue::Pointer { handle });
    }
    called.is_defer_frame = true;
    called.is_defer_wrapper = true;
    called.stack_base = stack.len();
    frames.push(called);
    Ok(())
}

pub(super) fn step_unwind_frames(
    verified: &VerifiedIrV2,
    frames: &mut Vec<FrameV2>,
    stack: &mut Vec<VmValue>,
    mem: &mut MemoryStore,
    active_panic: &mut Option<(VmValue, SourceSpan)>,
    max_frames: usize,
) -> Option<Box<Diagnostic>> {
    let program = verified.program();
    loop {
        let Some(top) = frames.last_mut() else {
            if let Some((_, span)) = active_panic.take() {
                return Some(Diagnostic::runtime_fault(
                    "E-VM-PANIC",
                    "unrecovered Go panic",
                    "catch panics using recover() inside a deferred function",
                    Some(&span),
                ));
            }
            return None;
        };
        if let Some(thunk) = top.defers.pop() {
            let source = active_panic
                .as_ref()
                .map(|(_, s)| s.clone())
                .unwrap_or_else(|| SourceSpan {
                    file: String::new(),
                    start: 0,
                    end: 0,
                });
            if let Err(err) =
                push_defer_thunk_frame(verified, frames, stack, thunk, max_frames, &source)
            {
                return Some(err);
            }
            return None;
        }
        // All defers in `top` have completed.
        if active_panic.is_none() {
            top.unwinding = false;
            if let Some(rb) = top.recover_block {
                top.jump(rb);
                return None;
            }
            // No recover block: return default zero values for this frame and resume caller.
            let res_tys: Vec<TypeId> = program.functions[top.function].results.clone();
            let depth = frames.len();
            mem.release_frame(depth);
            let popped = frames.pop().expect("top frame");
            stack.truncate(popped.stack_base);
            for rty in res_tys {
                stack.push(zero_value(&program.type_table, rty));
            }
            if frames.last().is_some_and(|f| f.unwinding) {
                continue;
            }
            return None;
        }
        // Still panicking: pop this frame and propagate to caller.
        let depth = frames.len();
        mem.release_frame(depth);
        let popped = frames.pop().expect("top frame");
        stack.truncate(popped.stack_base);
        if let Some(caller) = frames.last_mut() {
            caller.unwinding = true;
            stack.truncate(caller.stack_base);
        }
    }
}
