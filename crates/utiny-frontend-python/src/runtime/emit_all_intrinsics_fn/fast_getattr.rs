use super::*;

mod mro;
mod slow;

pub(super) fn emit_fast_getattr(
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

    // 41b. __ut_fast_getattr(obj, name, bmod): instance-dict hit with no class-level
    // descriptor conflict -> probe; everything else -> full helper. IR-level MRO walk.
    {
        let mut fb = FnBuilder::new("__ut_fast_getattr", vec![d, d, d], vec![d], d);
        let slow = fb.new_block();
        // tag(obj) == 11 else slow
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
        let obj_ok = fb.new_block();
        let prim_blk = fb.new_block();
        fb.branch(obj_ok, prim_blk);
        fb.switch_to(obj_ok);
        // cid = ObjClassId(obj); cid must NOT be 1/28/29 (class/property/super objects)
        let cid = fb.alloc_local(types.i64_ty);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cid));
        let cid_ok = fb.new_block();
        let chk2 = fb.new_block();
        let chk3 = fb.new_block();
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
        fb.branch(slow, chk2);
        fb.switch_to(chk2);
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
        fb.branch(slow, chk3);
        fb.switch_to(chk3);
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
        // probe = DictGetDefault(ObjAttrsDict(obj), name, Null)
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
        // if probe is Null: slow (no instance attr)
        let have_probe = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(probe));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Is,
            source: sp.clone(),
        });
        fb.branch(slow, have_probe);
        fb.switch_to(have_probe);
        mro::emit_fast_getattr_mro(&mut fb, types, d, sp, slow, have_probe, probe, cid);
        // Primitive path: tag in {5,6,7,8,9,10} -> _PRIM_METHODS method table lookup.
        fb.switch_to(prim_blk);
        let pt = fb.alloc_local(types.i32_ty);
        let tbl = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(pt));
        // tbl = bmod._PRIM_METHODS (dict tag->dict); entry = DictGetDefault(tbl, tag, Null)
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"_PRIM_METHODS".to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(tbl));
        let ent = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(tbl));
        fb.emit(InstructionV2::LoadLocal(pt));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i32_ty,
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(ent));
        // if ent is Null: slow; if ent not a dict: slow
        let ent_ok = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(ent));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Is,
            source: sp.clone(),
        });
        fb.branch(slow, ent_ok);
        fb.switch_to(ent_ok);
        fb.emit(InstructionV2::LoadLocal(ent));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 9,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let have_tbl = fb.new_block();
        fb.branch(have_tbl, slow);
        fb.switch_to(have_tbl);
        // fnv = DictGetDefault(ent, name, Null); Func -> bound method
        let fnv = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(ent));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(fnv));
        let is_fn = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(fnv));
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
        fb.branch(is_fn, slow);
        fb.switch_to(is_fn);
        let bm = fb.alloc_local(d);
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeObject {
                class_id: CID_BOUND_METHOD,
            },
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(bm));
        fb.emit(InstructionV2::LoadLocal(bm));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"im_func".to_vec()),
        });
        fb.emit(InstructionV2::LoadLocal(fnv));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(bm));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"im_self".to_vec()),
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(bm));
        fb.ret(1);
        slow::emit_fast_getattr_slow(&mut fb, sp, slow);
        reg("__ut_fast_getattr", 3, fb.finish());
    }
}
