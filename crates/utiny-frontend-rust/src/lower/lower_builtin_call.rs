use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Built-in virtual-std calls
    // ------------------------------------------------------------------

    pub(super) fn lower_builtin_call(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::VecPush => {
                let recv = receiver.expect("vec push receiver");
                let vec_ty = self.expr_ty(recv);
                let slice_ty = self.ty_id(&vec_ty);
                let slot = self.slot_of_place(recv);
                self.load_slot(slot);
                self.lower_expr(&args[0]);
                self.apply_coercion(&args[0].span);
                self.mark_moved(&args[0]);
                self.emit(Inst::SliceAppendAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.store_slot(slot);
            }
            B::VecPop => {
                let recv = receiver.expect("vec pop receiver");
                let vec_ty = self.expr_ty(recv);
                let slot = self.slot_of_place(recv);
                let elem = match &vec_ty {
                    Ty::Vec(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&vec_ty);
                // len == 0 -> None; else Some(v[len-1]) and shrink.
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.load_slot(slot);
                self.emit(Inst::SliceLen(slice_ty));
                self.const_i64(0);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Eq,
                    source: span.clone(),
                });
                let none_block = self.new_block();
                let some_block = self.new_block();
                let end_block = self.new_block();
                self.branch(none_block, some_block);
                self.set_block(none_block);
                self.emit_zero_value(ty);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(some_block);
                // elem = v[len-1]
                self.load_slot(slot);
                self.load_slot(slot);
                self.emit(Inst::SliceLen(slice_ty));
                self.const_i64(1);
                self.emit(Inst::IntOpAt {
                    ty: self.cx.table.i64_id(),
                    op: IntOp::Sub,
                    overflow: utiny_ir::v2::OverflowMode::Wrapping,
                    source: span.clone(),
                });
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
                // wrap Some
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
                // shrink: v = v[0..len-1]
                self.load_slot(slot);
                self.const_i64(0);
                self.load_slot(slot);
                self.emit(Inst::SliceLen(slice_ty));
                self.const_i64(1);
                self.emit(Inst::IntOpAt {
                    ty: self.cx.table.i64_id(),
                    op: IntOp::Sub,
                    overflow: utiny_ir::v2::OverflowMode::Wrapping,
                    source: span.clone(),
                });
                self.emit(Inst::SliceSubAt {
                    slice_ty,
                    has_max: false,
                    source: span.clone(),
                });
                self.store_slot(slot);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
                let _ = elem;
            }
            B::VecLen | B::SliceLen => {
                let recv = receiver.expect("len receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let slice_ty = self.ty_id(&base);
                self.lower_slice_value(recv, &recv_ty);
                self.emit(Inst::SliceLen(slice_ty));
                self.emit_cast(
                    &Ty::Int(super::super::types::IntKind::I64),
                    &Ty::Int(super::super::types::IntKind::Usize),
                );
                if matches!(ty, Ty::Bool) {
                    self.const_usize(0);
                    self.emit(Inst::CompareAt {
                        ty: self.cx.table.u64_id(),
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    });
                }
            }
            B::VecGet | B::SliceGet => {
                let recv = receiver.expect("get receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let elem = match &base {
                    Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&base);
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.emit_zero_value(ty);
                self.store_slot(result);
                // if idx < len: Some(temp ptr)
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[0]);
                let idx_slot = self.new_cell_slot(&Ty::Int(super::super::types::IntKind::I64));
                self.alloc_cell(idx_slot);
                self.store_slot(idx_slot);
                self.load_slot(idx_slot);
                let ok_block = self.new_block();
                let end_block = self.new_block();
                // bounds: idx < len (as i64)
                self.load_slot(idx_slot);
                self.lower_slice_value(recv, &recv_ty);
                self.emit(Inst::SliceLen(slice_ty));
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Lt,
                    source: span.clone(),
                });
                self.branch(ok_block, end_block);
                self.set_block(ok_block);
                // temp cell with the element
                let tmp = self.new_cell_slot(&elem);
                self.alloc_cell(tmp);
                self.lower_slice_value(recv, &recv_ty);
                self.load_slot(idx_slot);
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.store_slot(tmp);
                self.addr_of(tmp);
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            B::VecAsSlice | B::StrAsStr => {
                self.lower_expr(receiver.expect("as_slice receiver"));
            }
            B::VecIter | B::SliceIter => {
                let recv = receiver.expect("iter receiver");
                let recv_ty = self.expr_ty(recv);
                self.lower_slice_value(recv, &recv_ty);
                self.make_slice_iterator(&peel_ty(&recv_ty), span);
            }
            B::SliceSwap => {
                let recv = receiver.expect("swap receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let slice_ty = self.ty_id(&base);
                let elem = match &base {
                    Ty::Slice(e) | Ty::Vec(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                // tmp = s[i]; s[i] = s[j]; s[j] = tmp
                let tmp = self.new_cell_slot(&elem);
                self.alloc_cell(tmp);
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[0]);
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.store_slot(tmp);
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[0]);
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[1]);
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.emit(Inst::SliceSetAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[1]);
                self.load_slot(tmp);
                self.emit(Inst::SliceSetAt {
                    slice_ty,
                    source: span.clone(),
                });
            }
            B::MapNew => {
                let map_ty = self.ty_id(ty);
                self.emit(Inst::MapMake { map_ty });
            }
            B::MapInsert => {
                let recv = receiver.expect("insert receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let map_ty = self.ty_id(&base);
                let key_front = match &base {
                    Ty::BTreeMap(k, _) | Ty::HashMap(k, _) => (**k).clone(),
                    _ => Ty::Infer,
                };
                // Stash operands: an argument may open new blocks (e.g. `?`/`unwrap`),
                // and the IR stack may not carry values across block boundaries.
                self.lower_expr(recv);
                let map_slot = self.new_raw_slot(map_ty);
                self.emit(Inst::StoreLocal(map_slot));
                self.lower_map_key(&args[0], &key_front);
                self.apply_coercion(&args[0].span);
                let key_tid = self.ty_id(&key_front);
                let key_slot = self.new_raw_slot(key_tid);
                self.emit(Inst::StoreLocal(key_slot));
                self.lower_expr(&args[1]);
                self.apply_coercion(&args[1].span);
                let val_front = self
                    .coercion_of(&args[1].span)
                    .map(|(_, t)| t)
                    .unwrap_or_else(|| self.expr_ty(&args[1]));
                let val_tid = self.ty_id(&val_front);
                let val_slot = self.new_raw_slot(val_tid);
                self.emit(Inst::StoreLocal(val_slot));
                self.emit(Inst::LoadLocal(map_slot));
                self.emit(Inst::LoadLocal(key_slot));
                self.emit(Inst::LoadLocal(val_slot));
                self.emit(Inst::MapSetAt {
                    map_ty,
                    source: span.clone(),
                });
                // Return previous value (approximated as None) unless tracked.
                self.emit_zero_value(ty);
            }
            B::MapGet => {
                self.lower_map_get(receiver.expect("get receiver"), &args[0], ty, span);
            }
            B::MapRemove => {
                let recv = receiver.expect("remove receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let map_ty = self.ty_id(&base);
                let val = match &base {
                    Ty::BTreeMap(_, v) | Ty::HashMap(_, v) => (**v).clone(),
                    _ => Ty::Infer,
                };
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                let key_front2 = match &base {
                    Ty::BTreeMap(k, _) | Ty::HashMap(k, _) => (**k).clone(),
                    _ => Ty::Infer,
                };
                self.lower_expr(recv);
                self.lower_map_key(&args[0], &key_front2);
                self.emit(Inst::MapGetAt {
                    map_ty,
                    source: span.clone(),
                });
                let found_slot = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(found_slot);
                self.store_slot(found_slot);
                let val_slot = self.new_cell_slot(&val);
                self.alloc_cell(val_slot);
                self.store_slot(val_slot);
                self.lower_expr(recv);
                self.lower_map_key(&args[0], &key_front2);
                self.emit(Inst::MapDeleteAt {
                    map_ty,
                    source: span.clone(),
                });
                self.load_slot(found_slot);
                let ok_block = self.new_block();
                let end_block = self.new_block();
                self.branch(ok_block, end_block);
                self.set_block(ok_block);
                self.load_slot(val_slot);
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            B::MapContainsKey => {
                let recv = receiver.expect("contains_key receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let map_ty = self.ty_id(&base);
                let key_front3 = match &base {
                    Ty::BTreeMap(k, _) | Ty::HashMap(k, _) => (**k).clone(),
                    _ => Ty::Infer,
                };
                self.lower_expr(recv);
                self.lower_map_key(&args[0], &key_front3);
                self.emit(Inst::MapGetAt {
                    map_ty,
                    source: span.clone(),
                });
                // Stack: [value, found]; discard value.
                let tmp = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(tmp);
                self.store_slot(tmp);
                self.emit(Inst::Drop);
                self.load_slot(tmp);
            }
            B::MapLen => {
                let recv = receiver.expect("len receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let map_ty = self.ty_id(&base);
                self.lower_expr(recv);
                self.emit(Inst::MapLen(map_ty));
                self.emit_cast(
                    &Ty::Int(super::super::types::IntKind::I64),
                    &Ty::Int(super::super::types::IntKind::Usize),
                );
                if matches!(ty, Ty::Bool) {
                    self.const_usize(0);
                    self.emit(Inst::CompareAt {
                        ty: self.cx.table.u64_id(),
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    });
                }
            }
            B::MapIter | B::MapKeys | B::MapValues => {
                let recv = receiver.expect("map iter receiver");
                self.lower_expr(recv);
                self.make_map_iterator(
                    &self.expr_ty(recv).clone(),
                    matches!(b, B::MapKeys),
                    matches!(b, B::MapValues),
                    span,
                );
            }
            B::MapEntry => {
                // entry(k): evaluate to an entry handle {map, key} kept in two temp cells.
                let recv = receiver.expect("entry receiver");
                self.lower_expr(recv);
                self.lower_expr(&args[0]);
                // Entry value type comes from the MapEntry result type mapping (struct {map, key}).
                let entry_struct = self.ty_id(ty);
                self.emit(Inst::MakeStruct { ty: entry_struct });
            }
            B::EntryOrInsert => {
                // receiver is the entry struct value from MapEntry.
                self.lower_entry_or_insert(receiver.expect("entry receiver"), &args[0], ty, span);
            }
            B::StrNew => {
                self.const_string("");
            }
            B::StrFrom => {
                self.lower_expr(&args[0]);
            }
            B::StrLen => {
                self.lower_expr(receiver.expect("str len receiver"));
                self.emit(Inst::StringLen);
                self.emit_cast(
                    &Ty::Int(super::super::types::IntKind::I64),
                    &Ty::Int(super::super::types::IntKind::Usize),
                );
            }
            B::StrIsEmpty => {
                self.lower_expr(receiver.expect("str is_empty receiver"));
                self.emit(Inst::StringLen);
                self.const_i64(0);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Eq,
                    source: span.clone(),
                });
            }
            B::StrPush => {
                let recv = receiver.expect("push receiver");
                let recv_ty = self.expr_ty(recv);
                let str_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: self.cx.table.string_id(),
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                self.place_ptr_of_receiver(recv);
                let slot = self.new_raw_slot(str_ptr);
                self.emit(Inst::StoreLocal(slot));
                self.emit(Inst::LoadLocal(slot));
                self.emit(Inst::LoadPtrAt {
                    ptr_ty: str_ptr,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
                self.lower_expr(&args[0]);
                self.emit(Inst::CastAt {
                    from: self.cx.table.i32_id(),
                    to: self.cx.table.string_id(),
                    mode: CastMode::RuneToString,
                    source: span.clone(),
                });
                self.emit(Inst::StringConcatAt {
                    source: span.clone(),
                });
                let tmp = self.new_raw_slot(self.cx.table.string_id());
                self.emit(Inst::StoreLocal(tmp));
                self.emit(Inst::LoadLocal(slot));
                self.emit(Inst::LoadLocal(tmp));
                self.emit(Inst::StorePtrAt {
                    ptr_ty: str_ptr,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
                let _ = recv_ty;
            }
            B::StrPushStr => {
                let recv = receiver.expect("push_str receiver");
                let str_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: self.cx.table.string_id(),
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                self.place_ptr_of_receiver(recv);
                let slot = self.new_raw_slot(str_ptr);
                self.emit(Inst::StoreLocal(slot));
                self.emit(Inst::LoadLocal(slot));
                self.emit(Inst::LoadPtrAt {
                    ptr_ty: str_ptr,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
                self.lower_expr(&args[0]);
                self.apply_coercion(&args[0].span);
                self.emit(Inst::StringConcatAt {
                    source: span.clone(),
                });
                let tmp = self.new_raw_slot(self.cx.table.string_id());
                self.emit(Inst::StoreLocal(tmp));
                self.emit(Inst::LoadLocal(slot));
                self.emit(Inst::LoadLocal(tmp));
                self.emit(Inst::StorePtrAt {
                    ptr_ty: str_ptr,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
            }
            B::StrBytes => {
                self.lower_expr(receiver.expect("bytes receiver"));
                self.make_str_bytes_iterator(span);
            }
            B::StrChars => {
                self.lower_expr(receiver.expect("chars receiver"));
                self.make_str_chars_iterator(span);
            }
            B::StrSplit => {
                self.lower_expr(receiver.expect("split receiver"));
                self.lower_expr(&args[0]);
                self.make_str_split_iterator(span);
            }
            B::StrParse => {
                self.lower_expr(receiver.expect("parse receiver"));
                self.lower_str_parse(ty, span);
            }
            B::StrCharAt => {
                self.lower_expr(receiver.expect("char_at receiver"));
                self.lower_expr(&args[0]);
                self.emit(Inst::StringIndexAt {
                    source: span.clone(),
                });
            }
            B::SomeCtor => {
                self.lower_expr(&args[0]);
                self.apply_coercion(&args[0].span);
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
            }
            B::NoneCtor => {
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
            }
            B::OkCtor => {
                self.lower_ctor_payload(&args[0]);
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 0,
                });
            }
            B::ErrCtor => {
                self.lower_ctor_payload(&args[0]);
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
            }
            B::OptionUnwrap | B::ResultUnwrap | B::OptionExpect | B::ResultExpect => {
                let is_result = matches!(b, B::ResultUnwrap | B::ResultExpect);
                if matches!(b, B::OptionExpect | B::ResultExpect) {
                    self.lower_expr(&args[0]);
                    self.emit(Inst::Drop);
                }
                let recv = receiver.expect("unwrap receiver");
                let recv_ty = self.expr_ty(recv);
                self.lower_expr(recv);
                self.lower_unwrap(&recv_ty, is_result, span);
            }
            B::OptionUnwrapOr => {
                let recv = receiver.expect("unwrap_or receiver");
                let opt_ty = self.expr_ty(recv);
                let e = self.ty_id(&opt_ty);
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.lower_expr(recv);
                let scrut = self.new_cell_slot(&opt_ty);
                self.alloc_cell(scrut);
                self.store_slot(scrut);
                self.load_slot(scrut);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(super::super::types::IntKind::U32), 0);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op: CompareOpV2::Eq,
                    source: span.clone(),
                });
                let some_block = self.new_block();
                let none_block = self.new_block();
                let end_block = self.new_block();
                self.branch(some_block, none_block);
                self.set_block(some_block);
                self.load_slot(scrut);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(none_block);
                self.lower_expr(&args[0]);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            B::OptionIsSome | B::OptionIsNone | B::ResultIsOk | B::ResultIsErr => {
                let recv = receiver.expect("is_x receiver");
                let opt_ty = self.expr_ty(recv);
                let e = self.ty_id(&opt_ty);
                self.lower_expr(recv);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(super::super::types::IntKind::U32), 0);
                let (op, negate) = match b {
                    B::OptionIsSome | B::ResultIsOk => (CompareOpV2::Eq, false),
                    _ => (CompareOpV2::Ne, false),
                };
                let _ = negate;
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op,
                    source: span.clone(),
                });
            }
            B::OptionMap
            | B::OptionAndThen
            | B::OptionUnwrapOrElse
            | B::OptionOkOr
            | B::OptionAsRef => {
                self.lower_option_combine(
                    b,
                    receiver.expect("option receiver"),
                    args.first(),
                    ty,
                    span,
                );
            }
            B::ResultMap | B::ResultMapErr | B::ResultAndThen => {
                self.lower_result_combine(
                    b,
                    receiver.expect("result receiver"),
                    args.first(),
                    ty,
                    span,
                );
            }
            B::RcNew => {
                self.lower_expr(&args[0]);
                let rc_ty = self.ty_id(ty);
                self.emit(Inst::RcNewAt {
                    rc_ty,
                    mutable: false,
                    source: span.clone(),
                });
            }
            B::RcClone => {
                let rc_ty = self.ty_id(ty);
                let aty = self.expr_ty(&args[0]);
                self.lower_expr(&args[0]);
                if matches!(aty, Ty::Ref { .. }) {
                    let pty = self.ty_id(&aty);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: pty,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    });
                }
                self.emit(Inst::RcClone { rc_ty });
            }
            B::RcStrongCount => {
                let aty = self.expr_ty(&args[0]);
                self.lower_expr(&args[0]);
                let peeled = super::super::sema::peel_refs_ty(&aty);
                if matches!(aty, Ty::Ref { .. }) {
                    let pty = self.ty_id(&aty);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: pty,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    });
                }
                let rc_ty = self.ty_id(&peeled);
                self.emit(Inst::RcStrongCount { rc_ty });
                self.emit_cast(
                    &Ty::Int(super::super::types::IntKind::U64),
                    &Ty::Int(super::super::types::IntKind::Usize),
                );
            }
            B::RefCellNew => {
                self.lower_expr(&args[0]);
                let cell_ty = self.ty_id(ty);
                self.emit(Inst::RefCellNewAt {
                    cell_ty,
                    source: span.clone(),
                });
            }
            B::RefCellBorrow | B::RefCellBorrowMut => {
                self.lower_refcell_borrow(
                    receiver.expect("borrow receiver"),
                    matches!(b, B::RefCellBorrowMut),
                    ty,
                    span,
                );
            }
            B::BoxNew => {
                // Use the ARGUMENT's concrete type: the expr's own type may have
                // been unified to `Box<dyn Trait>` by an unsizing coercion.
                let arg_ty = self.expr_ty(&args[0]);
                let ptr_ty = self.ty_id(&Ty::Box(Box::new(arg_ty)));
                let heap_slot = self.new_raw_slot(ptr_ty);
                self.emit(Inst::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span.clone(),
                });
                self.emit(Inst::StoreLocal(heap_slot));
                self.emit(Inst::LoadLocal(heap_slot));
                self.lower_expr(&args[0]);
                self.apply_coercion(&args[0].span);
                // Stack: [heap_ptr, value]
                self.emit(Inst::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
                self.emit(Inst::LoadLocal(heap_slot));
            }
            B::MemDrop => {
                // `drop(x)`: run the value's drop glue immediately and clear its flag.
                if let Some(arg) = args.first() {
                    let aty = self.expr_ty(arg);
                    self.mark_moved(arg);
                    if self.prog.needs_drop(&aty) {
                        if is_place_expr(arg) {
                            self.lower_place_ptr(arg);
                            let glue = self.drop_glue_for(&aty);
                            self.emit(Inst::CallDirect { function: glue });
                        } else {
                            self.lower_expr(arg);
                            self.emit(Inst::Drop);
                        }
                    } else {
                        self.lower_expr(arg);
                        self.emit(Inst::Drop);
                    }
                }
            }
            B::CloneMethod => {
                let recv = receiver.expect("clone receiver");
                let rt = self.expr_ty(recv);
                if matches!(rt, Ty::Rc(_)) {
                    self.lower_expr(recv);
                    let rc_id2 = self.ty_id(&rt);
                    self.emit(Inst::RcClone { rc_ty: rc_id2 });
                } else {
                    self.lower_expr(recv);
                }
            }
            B::DefaultCtor => {
                self.emit_zero_value(ty);
            }
            B::ToStringMethod => {
                self.lower_expr(receiver.expect("to_string receiver"));
            }
            B::VecNew => {
                self.emit_zero_value(ty);
            }
            B::VecWithCapacity => {
                let elem = match ty {
                    Ty::Vec(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&Ty::Vec(Box::new(elem)));
                let cap_ty = self.expr_ty(&args[0]);
                self.lower_expr(&args[0]);
                self.emit_cast(&cap_ty, &Ty::Int(super::super::types::IntKind::I64));
                self.emit(Inst::SliceMakeAt {
                    slice_ty,
                    has_cap: false,
                    source: span.clone(),
                });
            }
            B::VecExtend => {
                // Fallback: prelude fn should have handled this; ignore.
                self.lower_expr(receiver.expect("extend receiver"));
                self.lower_expr(&args[0]);
                self.emit(Inst::Drop);
                self.emit(Inst::Drop);
            }
            B::IterNext
            | B::IterMap
            | B::IterFilter
            | B::IterFilterMap
            | B::IterEnumerate
            | B::IterZip
            | B::IterTake
            | B::IterSkip
            | B::IterRev
            | B::IterCopied
            | B::IterFold
            | B::IterSum
            | B::IterProduct
            | B::IterAny
            | B::IterAll
            | B::IterFind
            | B::IterPosition
            | B::IterCount
            | B::IterCollect => {
                self.lower_iterator_method(b, receiver.expect("iterator receiver"), args, span, ty);
            }
            B::RangeIter
            | B::SliceGetMut
            | B::StrAsBytes
            | B::ResultAsRef
            | B::CloneVal
            | B::MapIsEmpty
            | B::SliceIsEmpty => {
                self.emit_zero_value(ty);
            }
        }
    }
}
