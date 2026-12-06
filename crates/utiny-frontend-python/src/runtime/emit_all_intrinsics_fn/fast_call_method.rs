use super::*;

mod mro;
mod prim;
mod slow;

pub(super) fn emit_fast_call_method(
    types: &PyIrTypes,
    functions: &mut Vec<FunctionIrV2>,
    tbl: &mut IntrinsicTable,
    d: TypeId,
    sp: &SourceSpan,
) {
    let mut reg = |name: &str, arity: usize, f: FunctionIrV2| {
        let idx = functions.len();
        functions.push(f);
        tbl.funcs.insert(name.to_owned(), (idx, arity));
    };

    // 41c. __ut_fast_call_method(obj, name, args, kwargs, bmod): method-call fast
    // path. Resolves the callee inline (instance-dict hit -> direct call; class
    // MRO walk -> plain function called with `obj` prepended; primitive-method
    // table -> same) so no bound-method object or Python-level getattr is needed.
    // Anything with descriptor semantics (property/static/class methods, super,
    // class objects, misses) delegates to `__utiny_call_method_slow`.
    {
        let mut fb = FnBuilder::new("__ut_fast_call_method", vec![d, d, d, d, d], vec![d], d);
        let slow = fb.new_block();
        let prim_blk = fb.new_block();
        // tag(obj) == 11 -> object path; else prim table path.
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 11,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let obj_blk = fb.new_block();
        fb.branch(obj_blk, prim_blk);
        // ---- object path ----
        fb.switch_to(obj_blk);
        let cid = fb.alloc_local(types.i64_ty);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cid));
        // cid in {1, 28, 29} (class/property/super) -> slow
        let cid_ok = fb.new_block();
        let c2 = fb.new_block();
        let c3 = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, c2);
        fb.switch_to(c2);
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 28,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, c3);
        fb.switch_to(c3);
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 29,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, cid_ok);
        fb.switch_to(cid_ok);
        // instance-dict probe: hit -> call value directly (no self)
        let probe = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjAttrsDict,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(probe));
        let mro_walk = fb.new_block();
        let call_probe = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(probe));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Is,
            source: sp.clone(),
        });
        fb.branch(mro_walk, call_probe);
        fb.switch_to(call_probe);
        // Only plain functions can be called directly; classes, partial objects,
        // and other callables need the full helper (e.g. `mod.Class(...)`).
        fb.emit(InstructionV2::LoadLocal(probe));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 12,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let probe_fn = fb.new_block();
        fb.branch(probe_fn, slow);
        fb.switch_to(probe_fn);
        fb.emit(InstructionV2::LoadLocal(probe));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::LoadLocal(3));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: sp.clone(),
        });
        fb.ret(1);
        mro::emit_fast_call_method_mro(&mut fb, types, d, sp, slow, mro_walk, cid);
        prim::emit_fast_call_method_prim(&mut fb, types, d, sp, slow, prim_blk);
        slow::emit_fast_call_method_slow(&mut fb, sp, slow);
        reg("__ut_fast_call_method", 5, fb.finish());
    }
}
