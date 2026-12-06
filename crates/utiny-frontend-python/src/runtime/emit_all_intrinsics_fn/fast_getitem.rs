use super::*;

mod slow;

pub(super) fn emit_fast_getitem(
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

    // __ut_fast_getitem(obj, key, bmod): dict probe / sequence int index with inline
    // bounds and negative-index resolution; everything else falls back to the helper.
    {
        let mut fb = FnBuilder::new("__ut_fast_getitem", vec![d, d, d], vec![d], d);
        let slow = fb.new_block();
        // Dict fast path FIRST (hottest): tag(obj) == 9 and hashable key (tag < 8:
        // Null/Bool/Int/Float/Complex/Str/Bytes/Tuple) -> probe + raw GetItem.
        // Plain dicts have no `__missing__`, so a miss safely delegates to slow.
        let not_dict0 = fb.new_block();
        let dict0 = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(0));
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
        fb.branch(dict0, not_dict0);
        fb.switch_to(dict0);
        let probe = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 8,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        fb.branch(probe, slow);
        fb.switch_to(probe);
        let dict_hit0 = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Contains,
            source: sp.clone(),
        });
        fb.branch(dict_hit0, slow);
        fb.switch_to(dict_hit0);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.ret(1);
        fb.switch_to(not_dict0);
        // Slice key fast path: cid(key) == 33 (native slice) -> raw slice get.
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 33,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let not_slice = fb.new_block();
        let is_slice = fb.new_block();
        fb.branch(is_slice, not_slice);
        fb.switch_to(is_slice);
        for (i, attr) in ["start", "stop", "step"].iter().enumerate() {
            let _ = i;
            fb.emit(InstructionV2::LoadLocal(1));
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(attr.as_bytes().to_vec()),
            });
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::ObjGetAttr,
                arity: 2,
                source: sp.clone(),
            });
        }
        // stack: [start, stop, step]; need [obj, start, stop, step]
        let st = fb.alloc_local(d);
        let sp2 = fb.alloc_local(d);
        let stp = fb.alloc_local(d);
        fb.emit(InstructionV2::StoreLocal(stp));
        fb.emit(InstructionV2::StoreLocal(sp2));
        fb.emit(InstructionV2::StoreLocal(st));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(st));
        fb.emit(InstructionV2::LoadLocal(sp2));
        fb.emit(InstructionV2::LoadLocal(stp));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SliceGet,
            arity: 4,
            source: sp.clone(),
        });
        fb.ret(1);
        fb.switch_to(not_slice);
        // key tag must be 1 or 2 (bool/int)
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        let ktag = fb.alloc_local(types.i32_ty);
        fb.emit(InstructionV2::StoreLocal(ktag));
        let key_ok = fb.new_block();
        let key_bool = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(ktag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 2,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(key_ok, key_bool);
        fb.switch_to(key_bool);
        fb.emit(InstructionV2::LoadLocal(ktag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(key_ok, slow);
        fb.switch_to(key_ok);
        // obj tag dispatch
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        let otag = fb.alloc_local(types.i32_ty);
        fb.emit(InstructionV2::StoreLocal(otag));
        let dict_blk = fb.new_block();
        let not_dict = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(otag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 9,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(dict_blk, not_dict);
        // dict: key in obj ? raw getitem : slow
        fb.switch_to(dict_blk);
        let dict_hit = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Contains,
            source: sp.clone(),
        });
        fb.branch(dict_hit, slow);
        fb.switch_to(dict_hit);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.ret(1);
        // sequence: otag in {5,6,7,8}
        fb.switch_to(not_dict);
        let seq_ok = fb.new_block();
        let mut nxt = not_dict;
        for tag in [5_i64, 6, 7, 8] {
            let eq_blk = fb.new_block();
            fb.switch_to(nxt);
            nxt = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(otag));
            fb.emit(InstructionV2::ConstInt {
                ty: types.i32_ty,
                bits: tag as u64,
            });
            fb.emit(InstructionV2::CompareAt {
                ty: types.i32_ty,
                op: CompareOpV2::Eq,
                source: sp.clone(),
            });
            fb.branch(eq_blk, nxt);
            fb.switch_to(eq_blk);
            fb.jump(seq_ok);
        }
        fb.switch_to(nxt);
        fb.jump(slow);
        // bounds resolution
        fb.switch_to(seq_ok);
        let j = fb.alloc_local(d);
        let len_t = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::StoreLocal(len_t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::StoreLocal(j));
        let neg_blk = fb.new_block();
        let nonneg = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(neg_blk, nonneg);
        fb.switch_to(neg_blk);
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(len_t));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(j));
        fb.jump(nonneg);
        fb.switch_to(nonneg);
        let lo_ok = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(slow, lo_ok);
        fb.switch_to(lo_ok);
        let get_blk = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(len_t));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Ge,
            source: sp.clone(),
        });
        fb.branch(slow, get_blk);
        fb.switch_to(get_blk);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.ret(1);
        slow::emit_fast_getitem_slow(&mut fb, sp, slow);
        reg("__ut_fast_getitem", 3, fb.finish());
    }
}
