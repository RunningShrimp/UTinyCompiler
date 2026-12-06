use super::*;

pub(super) fn emit_fast_call_method_slow(fb: &mut FnBuilder, sp: &SourceSpan, slow: usize) {
    // ---- slow: CallDyn(bmod.__utiny_call_method_slow, [obj,name,args,kwargs], {}) ----
    fb.switch_to(slow);
    fb.emit(InstructionV2::LoadLocal(4));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"__utiny_call_method_slow".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(0));
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::LoadLocal(3));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeList,
        arity: 4,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeDict,
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::CallDyn,
        arity: 2,
        source: sp.clone(),
    });
    fb.ret(1);
}
