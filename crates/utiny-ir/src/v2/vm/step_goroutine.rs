use super::frame::FrameV2;
use super::goroutine::{Goroutine, GoroutineState};
use super::state::VmState;
use super::*;

pub(super) fn step_goroutine(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        goroutines,
        ready,
        stack,
        limits,
        ..
    } = st;
    match inst {
        InstructionV2::SpawnGoroutineDirect { function, source } => {
            if goroutines.len() >= limits.max_goroutines {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-GOROUTINE-BUDGET",
                    format!(
                        "goroutine count reached max_goroutines ({})",
                        limits.max_goroutines
                    ),
                    "reduce spawned goroutines or increase max_goroutines",
                    Some(source),
                ));
            }
            let argc = program.functions[*function].params.len();
            let split = stack.len() - argc;
            let args = stack.split_off(split);
            let mut child_frame = FrameV2::new(verified, *function);
            for (slot, arg) in child_frame.locals[..argc].iter_mut().zip(args) {
                *slot = Some(arg);
            }
            let new_gid = goroutines.len();
            goroutines.push(Goroutine {
                frames: vec![child_frame],
                stack: Vec::new(),
                state: GoroutineState::Runnable,
                active_panic: None,
                active_exception: None,
            });
            ready.push_back(new_gid);
        }
        InstructionV2::SpawnGoroutineIndirect { func_ty, source } => {
            if goroutines.len() >= limits.max_goroutines {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-GOROUTINE-BUDGET",
                    format!(
                        "goroutine count reached max_goroutines ({})",
                        limits.max_goroutines
                    ),
                    "reduce spawned goroutines or increase max_goroutines",
                    Some(source),
                ));
            }
            let TypeKind::Func { params, .. } =
                table.get(table.unwrap_named(*func_ty)).expect("func ty")
            else {
                unreachable!()
            };
            let argc = params.len();
            let split = stack.len() - argc;
            let args = stack.split_off(split);
            let (function, env) = match stack.pop().expect("stack") {
                VmValue::FuncPtr { function } => (function, None),
                VmValue::Closure { function, env } => (function, env),
                _ => unreachable!(),
            };
            let Some(callee) = function else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-NULL-CALL",
                    "attempted go call through nil function value",
                    "check function value before spawning goroutine",
                    Some(source),
                ));
            };
            let mut child_frame = FrameV2::new(verified, callee);
            let mut slot_idx = 0;
            if let Some(handle) = env {
                child_frame.locals[0] = Some(VmValue::Pointer { handle });
                slot_idx = 1;
            }
            for (slot, arg) in child_frame.locals[slot_idx..slot_idx + argc]
                .iter_mut()
                .zip(args)
            {
                *slot = Some(arg);
            }
            let new_gid = goroutines.len();
            goroutines.push(Goroutine {
                frames: vec![child_frame],
                stack: Vec::new(),
                state: GoroutineState::Runnable,
                active_panic: None,
                active_exception: None,
            });
            ready.push_back(new_gid);
        }
        _ => unreachable!("goroutine dispatch"),
    }
    Ok(())
}
