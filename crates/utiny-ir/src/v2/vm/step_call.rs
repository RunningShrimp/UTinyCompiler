use super::frame::FrameV2;
use super::state::VmState;
use super::varargs::variadic_call_unsupported;
use super::*;

pub(super) fn step_call(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        frames,
        stack,
        limits,
        ..
    } = st;
    match inst {
        InstructionV2::CallDirect { function: callee } => {
            if frames.len() == limits.max_frames {
                return Err(Diagnostic::project_config(
                    "E-VM-FRAME-BUDGET",
                    "execution call depth budget is exhausted",
                    "increase max_frames or inspect recursive calls",
                ));
            }
            let mut called = FrameV2::new(verified, *callee);
            let count = program.functions[*callee].params.len();
            for param in called.locals[..count].iter_mut().rev() {
                *param = Some(stack.pop().expect("stack"));
            }
            called.is_defer_frame = frames.last().is_some_and(|f| f.is_defer_wrapper);
            called.stack_base = stack.len();
            frames.push(called);
        }
        // W12-A: the VM does not execute a variadic call (ABI-CC-07); the
        // entry checks in `entry.rs` report it before execution and this arm
        // keeps a hand-driven step from panicking.
        InstructionV2::CallDirectVariadic { .. }
        | InstructionV2::CallExternVariadic { .. }
        | InstructionV2::CallIndirectVariadic { .. } => {
            return Err(variadic_call_unsupported());
        }
        InstructionV2::CallExtern { .. } => {
            unreachable!("unlinked CallExtern is rejected by verify_ir_v2")
        }
        InstructionV2::CallIndirectAt { func_ty, source } => {
            let TypeKind::Func { params, .. } =
                table.get(table.unwrap_named(*func_ty)).expect("func ty")
            else {
                unreachable!()
            };
            let argc = params.len();
            let arg_split = stack.len() - argc;
            let args = stack.split_off(arg_split);
            let (function, env) = match stack.pop().expect("stack") {
                VmValue::FuncPtr { function } => (function, None),
                VmValue::Closure { function, env } => (function, env),
                _ => unreachable!(),
            };
            let Some(callee) = function else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-NULL-CALL",
                    "attempted indirect call through NULL/nil function pointer",
                    "check function pointer before calling",
                    Some(source),
                ));
            };
            if frames.len() == limits.max_frames {
                return Err(Diagnostic::project_config(
                    "E-VM-FRAME-BUDGET",
                    "execution call depth budget is exhausted",
                    "increase max_frames or inspect recursive calls",
                ));
            }
            let mut called = FrameV2::new(verified, callee);
            let mut slot_idx = 0;
            if let Some(handle) = env {
                called.locals[0] = Some(VmValue::Pointer { handle });
                slot_idx = 1;
            }
            for (slot, arg) in called.locals[slot_idx..slot_idx + argc]
                .iter_mut()
                .zip(args)
            {
                *slot = Some(arg);
            }
            called.is_defer_frame = frames.last().is_some_and(|f| f.is_defer_wrapper);
            called.stack_base = stack.len();
            frames.push(called);
        }
        _ => unreachable!("call dispatch"),
    }
    Ok(())
}
