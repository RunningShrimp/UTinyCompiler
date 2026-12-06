use super::*;

/// Create every built-in class object in dependency order and register it in the
/// class registries, the name-to-class map, and the builtins module.
pub(super) fn emit_builtin_classes(
    fb: &mut FnBuilder,
    prog: &ProgView,
    sp: &SourceSpan,
    creg: usize,
    n2c: usize,
    bmod: usize,
) {
    let d = fb.dyn_ty;
    let mut cls_locals: BTreeMap<u32, usize> = BTreeMap::new();
    let mut mro_map: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &(cid, _name, bases) in BUILTIN_CLASSES {
        let mut mro = vec![cid];
        if let Some(b0) = bases.first() {
            if let Some(parent_mro) = mro_map.get(b0) {
                mro.extend(parent_mro.iter().copied());
            }
        }
        mro_map.insert(cid, mro);
    }
    for &(cid, name, bases) in BUILTIN_CLASSES {
        let cls_l = fb.alloc_local(d);
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeObject { class_id: CID_TYPE },
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cls_l));
        // __name__
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__name__".to_vec()),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // __cid__
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__cid__".to_vec()),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(cid.to_string()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // __alloc__
        let alloc_idx = prog.intrinsics.class_allocs[&cid];
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__alloc__".to_vec()),
        });
        fb.emit(InstructionV2::ConstFunc {
            ty: prog.types.fn_plain_ty,
            function: alloc_idx,
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: prog.types.fn_plain_ty,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // __bases__ = tuple of base class objects
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__bases__".to_vec()),
        });
        for b in bases {
            fb.emit(InstructionV2::LoadLocal(cls_locals[b]));
        }
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: bases.len(),
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // __mro__ = list of class objects
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__mro__".to_vec()),
        });
        let mro_cids = mro_map[&cid].clone();
        for mcid in &mro_cids {
            if *mcid == cid {
                fb.emit(InstructionV2::LoadLocal(cls_l));
            } else {
                fb.emit(InstructionV2::LoadLocal(cls_locals[mcid]));
            }
        }
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: mro_cids.len(),
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        // registries + builtins module binding
        fb.emit(InstructionV2::LoadLocal(creg));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(cid.to_string()),
        });
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(n2c));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(bmod));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::LoadLocal(cls_l));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        cls_locals.insert(cid, cls_l);
    }
}
