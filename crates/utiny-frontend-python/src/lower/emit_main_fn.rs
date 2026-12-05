use super::*;

pub(super) fn emit_main(
    prog: &ProgView,
    modules: &[LowerModule<'_>],
    modinit_indices: &BTreeMap<String, usize>,
    entry_idx: usize,
) -> FunctionIrV2 {
    let d = prog.types.dyn_ty;
    let sp = rt_span();
    let mut fb = FnBuilder::new("main", Vec::new(), Vec::new(), d);
    let reg = fb.alloc_local(d);
    let bmod = fb.alloc_local(d);
    let creg = fb.alloc_local(d);
    let n2c = fb.alloc_local(d);
    let tmp = fb.alloc_local(d);
    let tmp2 = fb.alloc_local(d);
    // Module registry.
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeDict,
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(reg));
    // Builtins module object.
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeObject {
            class_id: CID_MODULE,
        },
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(bmod));
    {
        let (obj, key, val_src) = (
            bmod,
            "__name__",
            DynLiteral::Str(BUILTINS_MODULE.as_bytes().to_vec()),
        );
        fb.emit(InstructionV2::LoadLocal(obj));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(key.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::DynConst { lit: val_src });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
    }
    // registry["builtins"] = builtins module
    fb.emit(InstructionV2::LoadLocal(reg));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(BUILTINS_MODULE.as_bytes().to_vec()),
    });
    fb.emit(InstructionV2::LoadLocal(bmod));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::SetItem,
        arity: 3,
        source: sp.clone(),
    });
    // Class registries.
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeDict,
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(creg));
    fb.emit(InstructionV2::LoadLocal(bmod));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_class_registry".to_vec()),
    });
    fb.emit(InstructionV2::LoadLocal(creg));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjSetAttr,
        arity: 3,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeDict,
        arity: 0,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(n2c));
    fb.emit(InstructionV2::LoadLocal(bmod));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_name2cls".to_vec()),
    });
    fb.emit(InstructionV2::LoadLocal(n2c));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjSetAttr,
        arity: 3,
        source: sp.clone(),
    });
    // Create all built-in class objects in dependency order.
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
    // NotImplemented / Ellipsis singletons as builtins attrs.
    for (attr, idx_name) in [
        ("NotImplemented", "__ut_new_not_impl"),
        ("Ellipsis", "__ut_new_ellipsis"),
    ] {
        let (idx, _) = prog.intrinsics.funcs[idx_name];
        fb.emit(InstructionV2::LoadLocal(bmod));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(attr.as_bytes().to_vec()),
        });
        fb.emit(InstructionV2::CallDirect { function: idx });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
    }
    // Phase 1: create and register every module object upfront so package linking and
    // `from parent import child` resolution never observe a missing package object.
    let mut module_obj_locals: Vec<usize> = Vec::new();
    for (i, m) in modules.iter().enumerate() {
        let obj_l = if m.id == BUILTINS_MODULE {
            bmod
        } else {
            let l = fb.alloc_local(d);
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeObject {
                    class_id: CID_MODULE,
                },
                arity: 0,
                source: sp.clone(),
            });
            fb.emit(InstructionV2::StoreLocal(l));
            let display = if i == entry_idx {
                "__main__"
            } else {
                m.id.as_str()
            };
            fb.emit(InstructionV2::LoadLocal(l));
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(b"__name__".to_vec()),
            });
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(display.as_bytes().to_vec()),
            });
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::ObjSetAttr,
                arity: 3,
                source: sp.clone(),
            });
            fb.emit(InstructionV2::LoadLocal(reg));
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(m.id.as_bytes().to_vec()),
            });
            fb.emit(InstructionV2::LoadLocal(l));
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::SetItem,
                arity: 3,
                source: sp.clone(),
            });
            l
        };
        module_obj_locals.push(obj_l);
    }
    // Phase 2: run module initializers in dependency order.
    for (i, m) in modules.iter().enumerate() {
        let init_idx = modinit_indices[&m.id];
        fb.emit(InstructionV2::LoadLocal(module_obj_locals[i]));
        fb.emit(InstructionV2::LoadLocal(reg));
        fb.emit(InstructionV2::CallDirect { function: init_idx });
        fb.emit(InstructionV2::Drop);
    }
    let _ = tmp;
    let _ = tmp2;
    fb.ret(0);
    fb.finish()
}
