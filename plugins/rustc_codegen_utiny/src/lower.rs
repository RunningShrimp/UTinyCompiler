use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rustc_abi::{
    BackendRepr, FieldsShape, Primitive, Signedness, TagEncoding, TyAndLayout, Variants,
};
use rustc_attr_ir::LangItem;
use rustc_middle::mir::interpret::Scalar as InterpScalar;
use rustc_middle::mir::{
    AggregateKind, AssertKind, BasicBlock, BinOp as MirBinOp, Body, CastKind, Const, ConstValue,
    InlineAsmOperand, Local, Operand, Place, PlaceElem, Rvalue, StatementKind, TerminatorKind,
    UnOp,
};
use rustc_middle::ty::adjustment::PointerCoercion;
use rustc_middle::ty::{Instance, InstanceKind, ShimKind, Ty, TyCtxt, TyKind, TypingEnv};
use rustc_span::Span;
use utiny_ir::ssa::{
    Arena, BinOp, BlockId, FCmpPred, FpCastOp, FuncId, GepIndex, ICmpPred, Inst, InstNode,
    SsaBlock, SsaFunction, SsaParam, SsaType, SsaTypeTable, SymbolRef, Term, TrapCode, TypeId,
    UnaryOp, ValueDef, ValueId, ValueKind,
};

use crate::constant::ModuleCtx;
use crate::intrinsics::lower_intrinsic;
use crate::types::{
    AbiArgPlan, LoweredFnSig, discriminant_tag_info, fn_type, int_type, is_ty_packed,
    is_valid_mem_align, lower_fn_abi, mask_int, pair_second_offset, prim_is_signed,
    scalar_int_bits, scalar_ssa_type, slot_array_type, struct_type,
};

/// Address of a MIR `Place` inside the lowered SSA function.
#[derive(Clone, Copy)]
pub struct PlaceAddr<'tcx> {
    pub ptr: ValueId,
    pub layout: TyAndLayout<'tcx, Ty<'tcx>>,
    pub align: u32,
    pub meta: Option<ValueId>,
}

/// Lowers one monomorphized `Instance` into its pre-reserved `FuncId`.
pub fn lower_function<'tcx>(cx: &mut ModuleCtx<'tcx>, instance: Instance<'tcx>, fid: FuncId) {
    let tcx = cx.tcx;
    let body = tcx.instance_mir(instance.def);
    let fn_abi = tcx
        .fn_abi_of_instance(
            TypingEnv::fully_monomorphized()
                .as_query_input((instance, rustc_middle::ty::List::empty())),
        )
        .unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: failed to compute FnAbi for `{instance}`: {e:?}"
            ))
        });
    let allow_simd = cx.is_internal_simd_fn(instance);
    let sig = lower_fn_abi(tcx, &mut cx.module, fn_abi, allow_simd).unwrap_or_else(|e| {
        tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: unsupported FnAbi for `{instance}`: {e}"
        ))
    });

    let (linkage, vis_name) = match cx.module.functions().get(fid.0) {
        Some(f) => (f.linkage, f.name.clone()),
        None => unreachable!("reserved FuncId must exist"),
    };

    let mut values = Arena::new();
    let params: Vec<SsaParam> = sig
        .param_tys
        .iter()
        .enumerate()
        .map(|(i, &ty)| {
            let value = ValueId(values.alloc(ValueDef {
                ty,
                kind: ValueKind::Param { index: i as u32 },
            }));
            SsaParam {
                name: format!("p{i}"),
                ty,
                value,
                byval_align: sig.param_byval_aligns.get(i).copied().flatten(),
            }
        })
        .collect();

    let mut blocks = Arena::new();
    let entry_bb = BlockId(blocks.alloc(SsaBlock {
        name: "entry".to_owned(),
        insts: Vec::new(),
        term: Term::Unreachable,
    }));

    let func = SsaFunction {
        name: vis_name,
        linkage,
        calling_conv: utiny_ir::ssa::CallingConv::C,
        params,
        ret_ty: sig.ret_ty,
        variadic: sig.variadic,
        section: tcx
            .codegen_fn_attrs(instance.def_id())
            .link_section
            .map(|s| s.as_str().to_owned()),
        is_declaration: false,
        blocks,
        values,
        entry: Some(entry_bb),
        span: None,
        debug_subprogram: None,
        is_noreturn: false,
    };

    let reachable = compute_reachable_blocks(body);
    let const_bools = compute_const_bool_locals(tcx, body, instance);
    let mut bb_map = BTreeMap::new();
    let mut func = func;
    for bb in &reachable {
        let bid = BlockId(func.blocks.alloc(SsaBlock {
            name: format!("mir_bb{}", bb.as_u32()),
            insts: Vec::new(),
            term: Term::Unreachable,
        }));
        bb_map.insert(*bb, bid);
    }

    let mut fx = FnCtx {
        cx,
        instance,
        body,
        sig,
        func,
        entry_bb,
        cur_bb: entry_bb,
        bb_map,
        locals: BTreeMap::new(),
        const_bools,
        sret_ptr: None,
        caller_loc_param: None,
    };

    fx.setup_locals_and_params();

    let start_bid = fx.bb_map[&rustc_middle::mir::START_BLOCK];
    fx.terminate(Term::Br(start_bid));

    // Lower only blocks reachable after folding immutable const-bool locals / RuntimeChecks,
    // preventing dead precondition_check calls or orphan ValueDefs.
    let mut visited_mir = BTreeSet::new();
    let mut worklist = VecDeque::new();
    visited_mir.insert(rustc_middle::mir::START_BLOCK);
    worklist.push_back(rustc_middle::mir::START_BLOCK);
    while let Some(bb) = worklist.pop_front() {
        let bid = fx.bb_map[&bb];
        fx.cur_bb = bid;
        let data = &body.basic_blocks[bb];
        for stmt in &data.statements {
            fx.lower_statement(&stmt.kind);
        }
        fx.lower_terminator(&data.terminator.kind, data.terminator.source_info.span);
        // Enqueue MIR blocks targeted by the terminator we actually emitted!
        let mut live_bids = BTreeSet::new();
        let mut scan_q = VecDeque::new();
        live_bids.insert(bid);
        scan_q.push_back(bid);
        while let Some(b) = scan_q.pop_front() {
            let term = &fx.func.blocks.get(b.0).expect("block").term;
            let mut add = |t: BlockId| {
                if live_bids.insert(t) {
                    scan_q.push_back(t);
                }
            };
            match term {
                Term::Br(t) => add(*t),
                Term::CondBr {
                    then_bb, else_bb, ..
                } => {
                    add(*then_bb);
                    add(*else_bb);
                }
                Term::Switch {
                    default_bb, cases, ..
                } => {
                    add(*default_bb);
                    for (_, t) in cases {
                        add(*t);
                    }
                }
                Term::CallBr {
                    normal, indirect, ..
                } => {
                    add(*normal);
                    for t in indirect {
                        add(*t);
                    }
                }
                Term::Ret(_) | Term::Unreachable | Term::Trap(_) => {}
            }
        }
        for (&mbb, &mbid) in &fx.bb_map {
            if live_bids.contains(&mbid) && visited_mir.insert(mbb) {
                worklist.push_back(mbb);
            }
        }
    }

    let built = fx.func;
    if let Some(slot) = cx.module.functions_mut().get_mut(fid.0) {
        *slot = built;
    }
}

fn compute_reachable_blocks(body: &Body<'_>) -> Vec<BasicBlock> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    let mut order = Vec::new();
    let start = rustc_middle::mir::START_BLOCK;
    visited.insert(start);
    queue.push_back(start);
    while let Some(bb) = queue.pop_front() {
        order.push(bb);
        let term = &body.basic_blocks[bb].terminator;
        let mut push = |t: BasicBlock| {
            if visited.insert(t) {
                queue.push_back(t);
            }
        };
        match &term.kind {
            TerminatorKind::Goto { target, .. } => push(*target),
            TerminatorKind::SwitchInt { targets, .. } => {
                for (_, t) in targets.iter() {
                    push(t);
                }
                push(targets.otherwise());
            }
            TerminatorKind::Assert { target, .. } => push(*target),
            TerminatorKind::Call { target, .. } => {
                if let Some(t) = *target {
                    push(t);
                }
            }
            TerminatorKind::Drop { target, .. } => push(*target),
            TerminatorKind::FalseEdge { real_target, .. }
            | TerminatorKind::FalseUnwind { real_target, .. } => push(*real_target),
            TerminatorKind::InlineAsm { targets, .. } => {
                for &t in targets.iter() {
                    push(t);
                }
            }
            TerminatorKind::Return
            | TerminatorKind::Unreachable
            | TerminatorKind::UnwindResume
            | TerminatorKind::UnwindTerminate(_)
            | TerminatorKind::TailCall { .. }
            | TerminatorKind::CoroutineDrop
            | TerminatorKind::Yield { .. } => {}
        }
    }
    order
}

fn compute_const_bool_locals<'tcx>(
    tcx: TyCtxt<'tcx>,
    body: &Body<'tcx>,
    instance: Instance<'tcx>,
) -> BTreeMap<Local, bool> {
    let mut disqualified = BTreeSet::new();
    let mut write_count: BTreeMap<Local, usize> = BTreeMap::new();
    let mut candidate: BTreeMap<Local, bool> = BTreeMap::new();

    for bb_data in body.basic_blocks.iter() {
        for stmt in &bb_data.statements {
            match &stmt.kind {
                StatementKind::Assign(boxed) => {
                    let (place, rvalue) = &**boxed;
                    match rvalue {
                        Rvalue::Ref(_, _, p) | Rvalue::RawPtr(_, p) | Rvalue::Reborrow(_, _, p) => {
                            disqualified.insert(p.local);
                        }
                        _ => {}
                    }
                    let l = place.local;
                    if !place.projection.is_empty() {
                        disqualified.insert(l);
                        continue;
                    }
                    let count = write_count.entry(l).or_insert(0);
                    *count += 1;
                    if *count > 1 {
                        disqualified.insert(l);
                        continue;
                    }
                    let val = match rvalue {
                        Rvalue::Use(Operand::RuntimeChecks(rc), _) => Some(rc.value(tcx.sess)),
                        Rvalue::Use(Operand::Constant(c), _) if c.const_.ty().is_bool() => {
                            let inst_c = instance.instantiate_mir_and_normalize_erasing_regions(
                                tcx,
                                TypingEnv::fully_monomorphized(),
                                rustc_middle::ty::EarlyBinder::bind(tcx, c.const_),
                            );
                            inst_c
                                .eval(tcx, TypingEnv::fully_monomorphized(), body.span)
                                .ok()
                                .and_then(|cv| match cv {
                                    ConstValue::Scalar(InterpScalar::Int(si))
                                        if si.size().bytes() == 1 =>
                                    {
                                        Some(si.to_u8() != 0)
                                    }
                                    _ => None,
                                })
                        }
                        _ => None,
                    };
                    if let Some(b) = val {
                        candidate.insert(l, b);
                    } else {
                        disqualified.insert(l);
                    }
                }
                StatementKind::SetDiscriminant { place, .. } => {
                    disqualified.insert(place.local);
                }
                _ => {}
            }
        }
        match &bb_data.terminator.kind {
            TerminatorKind::Drop { place, .. } => {
                disqualified.insert(place.local);
            }
            TerminatorKind::InlineAsm { operands, .. } => {
                for op in operands {
                    match op {
                        InlineAsmOperand::Out { place: Some(p), .. }
                        | InlineAsmOperand::InOut {
                            out_place: Some(p), ..
                        } => {
                            disqualified.insert(p.local);
                        }
                        _ => {}
                    }
                }
            }
            TerminatorKind::Call {
                func, destination, ..
            } => {
                let l = destination.local;
                if !destination.projection.is_empty() {
                    disqualified.insert(l);
                    continue;
                }
                let count = write_count.entry(l).or_insert(0);
                *count += 1;
                if *count > 1 {
                    disqualified.insert(l);
                    continue;
                }
                let fn_ty = instance.instantiate_mir_and_normalize_erasing_regions(
                    tcx,
                    TypingEnv::fully_monomorphized(),
                    rustc_middle::ty::EarlyBinder::bind(tcx, func.ty(body, tcx)),
                );
                let mut val = None;
                if let TyKind::FnDef(def_id, generic_args) = fn_ty.kind() {
                    let erased_args = tcx.instantiate_bound_regions_with_erased(generic_args);
                    if let Ok(Some(inst)) = Instance::try_resolve(
                        tcx,
                        TypingEnv::fully_monomorphized(),
                        def_id,
                        erased_args,
                    ) {
                        match inst.def {
                            InstanceKind::Intrinsic(_) => {
                                match tcx.item_name(inst.def_id()).as_str() {
                                    "needs_drop" => {
                                        let ty = inst.args.type_at(0);
                                        val = Some(
                                            ty.needs_drop(tcx, TypingEnv::fully_monomorphized()),
                                        );
                                    }
                                    "ub_checks" => val = Some(tcx.sess.ub_checks()),
                                    "contract_checks" => val = Some(tcx.sess.contract_checks()),
                                    "is_val_statically_known" => val = Some(false),
                                    _ => {}
                                }
                            }
                            _ => {
                                if tcx.is_diagnostic_item(rustc_span::sym::needs_drop, def_id) {
                                    let ty = inst.args.type_at(0);
                                    val =
                                        Some(ty.needs_drop(tcx, TypingEnv::fully_monomorphized()));
                                }
                            }
                        }
                    }
                }
                if let Some(b) = val {
                    candidate.insert(l, b);
                } else {
                    disqualified.insert(l);
                }
            }
            TerminatorKind::Yield { resume_arg, .. } => {
                disqualified.insert(resume_arg.local);
            }
            _ => {}
        }
    }

    let mut out = BTreeMap::new();
    for (local, val) in candidate {
        if local.as_usize() <= body.arg_count || disqualified.contains(&local) {
            continue;
        }
        if write_count.get(&local) != Some(&1) {
            continue;
        }
        let decl_ty = instance.instantiate_mir_and_normalize_erasing_regions(
            tcx,
            TypingEnv::fully_monomorphized(),
            rustc_middle::ty::EarlyBinder::bind(tcx, body.local_decls[local].ty),
        );
        if decl_ty.is_bool() {
            out.insert(local, val);
        }
    }
    out
}

pub struct FnCtx<'a, 'tcx> {
    pub cx: &'a mut ModuleCtx<'tcx>,
    pub instance: Instance<'tcx>,
    pub body: &'tcx Body<'tcx>,
    pub sig: LoweredFnSig,
    pub func: SsaFunction,
    pub entry_bb: BlockId,
    pub cur_bb: BlockId,
    pub bb_map: BTreeMap<BasicBlock, BlockId>,
    pub locals: BTreeMap<Local, PlaceAddr<'tcx>>,
    pub const_bools: BTreeMap<Local, bool>,
    pub sret_ptr: Option<ValueId>,
    pub caller_loc_param: Option<ValueId>,
}

impl<'a, 'tcx> FnCtx<'a, 'tcx> {
    pub fn usize_ty(&self) -> TypeId {
        match self.cx.ptr_bits {
            32 => SsaTypeTable::I32,
            _ => SsaTypeTable::I64,
        }
    }

    pub fn layout_of(&self, ty: Ty<'tcx>) -> TyAndLayout<'tcx, Ty<'tcx>> {
        let subst_ty = self.instance.instantiate_mir_and_normalize_erasing_regions(
            self.cx.tcx,
            TypingEnv::fully_monomorphized(),
            rustc_middle::ty::EarlyBinder::bind(self.cx.tcx, ty),
        );
        self.cx
            .tcx
            .layout_of(TypingEnv::fully_monomorphized().as_query_input(subst_ty))
            .unwrap_or_else(|e| {
                self.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: layout_of failed for `{subst_ty}` in `{}`: {e:?}",
                    self.instance
                ))
            })
    }

    pub fn try_scalar_ssa_ty(&mut self, layout: TyAndLayout<'tcx, Ty<'tcx>>) -> Option<TypeId> {
        if layout.ty.is_bool() {
            return Some(SsaTypeTable::I1);
        }
        match layout.backend_repr {
            BackendRepr::Scalar(s) => {
                scalar_ssa_type(&mut self.cx.module, s, self.cx.ptr_bits).ok()
            }
            _ => None,
        }
    }

    pub fn emit(&mut self, result_ty: TypeId, inst: Inst) -> ValueId {
        let bb = self.cur_bb;
        self.emit_in(bb, result_ty, inst)
    }

    pub fn emit_void(&mut self, inst: Inst) {
        let bb = self.cur_bb;
        let _ = self.emit_in(bb, SsaTypeTable::VOID, inst);
    }

    pub fn emit_in(&mut self, block: BlockId, result_ty: TypeId, inst: Inst) -> ValueId {
        let index = self.func.blocks.get(block.0).expect("block").insts.len() as u32;
        let result = ValueId(self.func.values.alloc(ValueDef {
            ty: result_ty,
            kind: ValueKind::Inst { block, index },
        }));
        self.func
            .blocks
            .get_mut(block.0)
            .expect("block")
            .insts
            .push(InstNode {
                inst,
                result,
                result_ty,
                span: None,
                debug_loc: None,
            });
        result
    }

    pub fn terminate(&mut self, term: Term) {
        self.func.blocks.get_mut(self.cur_bb.0).expect("block").term = term;
    }

    pub fn terminate_trap(&mut self, code: TrapCode) {
        self.terminate(Term::Trap(code));
    }

    pub fn new_block(&mut self, name: &str) -> BlockId {
        BlockId(self.func.blocks.alloc(SsaBlock {
            name: name.to_owned(),
            insts: Vec::new(),
            term: Term::Unreachable,
        }))
    }

    pub fn const_int(&mut self, ty: TypeId, value: u128) -> ValueId {
        let bits = self.cx.module.types().int_bits(ty).unwrap_or(64);
        self.emit(
            ty,
            Inst::ConstInt {
                ty,
                value: mask_int(bits, value),
            },
        )
    }

    pub fn const_bool(&mut self, v: bool) -> ValueId {
        self.const_int(SsaTypeTable::I1, u128::from(v))
    }

    pub fn dangling_ptr(&mut self, align: u32) -> ValueId {
        let u_ty = self.usize_ty();
        let v = self.const_int(u_ty, align.max(1) as u128);
        self.emit(
            SsaTypeTable::PTR,
            Inst::IntToPtr {
                val: v,
                to: SsaTypeTable::PTR,
            },
        )
    }

    pub fn alloc_temp_bytes(&mut self, size: u64, align: u32) -> ValueId {
        let eff_align = is_valid_mem_align(u64::from(align));
        if size == 0 {
            return self.dangling_ptr(eff_align);
        }
        let arr_ty = slot_array_type(&mut self.cx.module, size);
        let entry = self.entry_bb;
        self.emit_in(
            entry,
            SsaTypeTable::PTR,
            Inst::Alloca {
                ty: arr_ty,
                align: eff_align,
                count: None,
            },
        )
    }

    pub fn temp_place(&mut self, layout: TyAndLayout<'tcx, Ty<'tcx>>) -> PlaceAddr<'tcx> {
        let align = is_valid_mem_align(layout.align.bytes());
        let ptr = self.alloc_temp_bytes(layout.size.bytes(), align);
        PlaceAddr {
            ptr,
            layout,
            align,
            meta: None,
        }
    }

    fn value_ty(&self, v: ValueId) -> TypeId {
        self.func.values.get(v.0).expect("value def").ty
    }

    pub fn coerce_to_i1(&mut self, v: ValueId) -> ValueId {
        let ty = self.value_ty(v);
        if ty == SsaTypeTable::I1 {
            return v;
        }
        let zero = self.const_int(ty, 0);
        self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: v,
                rhs: zero,
            },
        )
    }

    pub fn coerce_int(&mut self, v: ValueId, to_bits: u16, signed: bool) -> ValueId {
        let from_ty = self.value_ty(v);
        let to_ty = int_type(&mut self.cx.module, to_bits);
        if from_ty == to_ty {
            return v;
        }
        let Some(from_bits) = self.cx.module.types().int_bits(from_ty) else {
            if from_ty == SsaTypeTable::PTR {
                return self.emit(to_ty, Inst::PtrToInt { val: v, to: to_ty });
            }
            return v;
        };
        if to_bits < from_bits {
            self.emit(to_ty, Inst::Trunc { val: v, to: to_ty })
        } else if signed {
            self.emit(to_ty, Inst::SExt { val: v, to: to_ty })
        } else {
            self.emit(to_ty, Inst::ZExt { val: v, to: to_ty })
        }
    }

    pub fn mul_usize(&mut self, count: ValueId, elem_size: u64) -> ValueId {
        let u_ty = self.usize_ty();
        let c = self.coerce_int(count, self.cx.ptr_bits, false);
        if elem_size == 1 {
            return c;
        }
        let sz = self.const_int(u_ty, elem_size as u128);
        self.emit(
            u_ty,
            Inst::BinOp {
                op: BinOp::Mul,
                lhs: c,
                rhs: sz,
            },
        )
    }

    pub fn mul_isize(&mut self, count: ValueId, elem_size: i64) -> ValueId {
        let u_ty = self.usize_ty();
        let c = self.coerce_int(count, self.cx.ptr_bits, true);
        if elem_size == 1 {
            return c;
        }
        let sz = self.const_int(u_ty, elem_size as u128);
        self.emit(
            u_ty,
            Inst::BinOp {
                op: BinOp::Mul,
                lhs: c,
                rhs: sz,
            },
        )
    }

    pub fn gep_bytes(&mut self, base: ValueId, offset: u64) -> ValueId {
        if offset == 0 {
            return base;
        }
        let off = self.const_int(self.usize_ty(), offset as u128);
        self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base,
                base_ty: SsaTypeTable::I8,
                indices: vec![GepIndex::Elem(off)],
            },
        )
    }

    pub fn load_raw(
        &mut self,
        ptr: ValueId,
        ty: TypeId,
        align: u32,
        volatile: bool,
        atomic: Option<utiny_ir::ssa::AtomicOrdering>,
    ) -> ValueId {
        let eff_align = is_valid_mem_align(u64::from(align));
        if ty == SsaTypeTable::I1 {
            let b = self.emit(
                SsaTypeTable::I8,
                Inst::Load {
                    ptr,
                    ty: SsaTypeTable::I8,
                    align: eff_align,
                    volatile,
                    atomic,
                },
            );
            return self.emit(
                SsaTypeTable::I1,
                Inst::Trunc {
                    val: b,
                    to: SsaTypeTable::I1,
                },
            );
        }
        self.emit(
            ty,
            Inst::Load {
                ptr,
                ty,
                align: eff_align,
                volatile,
                atomic,
            },
        )
    }

    pub fn store_raw(
        &mut self,
        ptr: ValueId,
        val: ValueId,
        ty: TypeId,
        align: u32,
        volatile: bool,
        atomic: Option<utiny_ir::ssa::AtomicOrdering>,
    ) {
        let eff_align = is_valid_mem_align(u64::from(align));
        let stored_val = if ty == SsaTypeTable::I1 {
            self.emit(
                SsaTypeTable::I8,
                Inst::ZExt {
                    val,
                    to: SsaTypeTable::I8,
                },
            )
        } else {
            val
        };
        self.emit_void(Inst::Store {
            ptr,
            val: stored_val,
            align: eff_align,
            volatile,
            atomic,
        });
    }

    pub fn load_scalar(&mut self, place: PlaceAddr<'tcx>, ty: TypeId) -> ValueId {
        let v = self.load_raw(place.ptr, ty, place.align, false, None);
        if self.value_ty(v) != ty {
            self.emit(ty, Inst::BitCast { val: v, to: ty })
        } else {
            v
        }
    }

    pub fn store_scalar(&mut self, dest: PlaceAddr<'tcx>, val: ValueId) {
        if dest.layout.size.bytes() == 0 {
            return;
        }
        let val_ty = self.value_ty(val);
        self.store_raw(dest.ptr, val, val_ty, dest.align, false, None);
    }

    pub fn store_pair(
        &mut self,
        dest: PlaceAddr<'tcx>,
        v1: ValueId,
        t1: TypeId,
        v2: ValueId,
        t2: TypeId,
    ) {
        if dest.layout.size.bytes() == 0 {
            return;
        }
        let off2 = pair_second_offset(dest.layout);
        self.store_raw(dest.ptr, v1, t1, dest.align, false, None);
        let p2 = self.gep_bytes(dest.ptr, off2);
        self.store_raw(p2, v2, t2, 1, false, None);
    }

    pub fn load_fat_ptr(&mut self, place: PlaceAddr<'tcx>) -> (ValueId, ValueId) {
        let BackendRepr::ScalarPair { a, b, .. } = place.layout.backend_repr else {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: expected fat pointer ScalarPair, got `{}`",
                place.layout.ty
            ));
        };
        let t1 = scalar_ssa_type(&mut self.cx.module, a, self.cx.ptr_bits).unwrap();
        let t2 = scalar_ssa_type(&mut self.cx.module, b, self.cx.ptr_bits).unwrap();
        let off2 = pair_second_offset(place.layout);
        let v1 = self.load_raw(place.ptr, t1, place.align, false, None);
        let p2 = self.gep_bytes(place.ptr, off2);
        let v2 = self.load_raw(p2, t2, 1, false, None);
        (v1, v2)
    }

    pub fn copy_place(&mut self, dest: PlaceAddr<'tcx>, src: PlaceAddr<'tcx>) {
        let size = dest.layout.size.bytes();
        if size == 0 {
            return;
        }
        if let Some(ty) = self.try_scalar_ssa_ty(dest.layout) {
            if src.layout.size.bytes() == size {
                let v = self.load_scalar(src, ty);
                self.store_scalar(dest, v);
                return;
            }
        }
        let len = self.const_int(self.usize_ty(), size as u128);
        self.emit_void(Inst::Memcpy {
            dst: dest.ptr,
            src: src.ptr,
            len,
            volatile: false,
            allow_overlap: true,
        });
    }

    pub fn const_str_slice(&mut self, text: &str) -> (ValueId, ValueId) {
        let bytes = text.as_bytes();
        let seq = self.cx.alloc_seq;
        self.cx.alloc_seq += 1;
        let name = format!("__utiny_str_{seq}");
        let ty = slot_array_type(&mut self.cx.module, bytes.len() as u64);
        let gid = utiny_ir::ssa::GlobalId(self.cx.module.globals_mut().alloc(
            utiny_ir::ssa::GlobalData {
                name: name.clone(),
                ty,
                linkage: utiny_ir::ssa::Linkage::Internal,
                is_const: true,
                align: 1,
                section: None,
                init: utiny_ir::ssa::GlobalInit::Bytes(bytes.to_vec()),
                span: None,
            },
        ));
        self.cx.global_ids.insert(name, gid);
        let ptr = self.emit(
            SsaTypeTable::PTR,
            Inst::ConstAddr {
                sym: SymbolRef::Global(gid),
            },
        );
        let len = self.const_int(self.usize_ty(), bytes.len() as u128);
        (ptr, len)
    }

    pub fn caller_location(&mut self) -> ValueId {
        self.caller_location_at(self.body.span)
    }

    pub fn caller_location_at(&mut self, span: Span) -> ValueId {
        if let Some(p) = self.caller_loc_param {
            return p;
        }
        let cv = self.cx.tcx.span_as_caller_location(span);
        let layout = self.layout_of(self.cx.tcx.caller_location_ty());
        let tmp = self.temp_place(layout);
        self.write_const_value(tmp, cv, layout);
        self.load_scalar(tmp, SsaTypeTable::PTR)
    }

    fn setup_locals_and_params(&mut self) {
        let mut p_idx = 0usize;
        if self.sig.has_sret {
            self.sret_ptr = Some(self.func.params[p_idx].value);
            p_idx += 1;
        }
        // Allocate every MIR local in the entry block so slots dominate all uses.
        for (idx, decl) in self.body.local_decls.iter().enumerate() {
            let local = Local::from_usize(idx);
            let layout = self.layout_of(decl.ty);
            let place = self.temp_place(layout);
            self.locals.insert(local, place);
        }
        let arg_plans = self.sig.arg_plans.clone();
        let mut plan_idx = 0usize;
        for arg_i in 0..self.body.arg_count {
            let local = Local::from_usize(arg_i + 1);
            let place = self.locals[&local];
            if Some(local) == self.body.spread_arg {
                let TyKind::Tuple(tupled_tys) = place.layout.ty.kind() else {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: spread_arg is not a tuple (`{}`)",
                        place.layout.ty
                    ));
                };
                for (fi, fty) in tupled_tys.iter().enumerate() {
                    if plan_idx >= arg_plans.len() {
                        break;
                    }
                    let off = place.layout.fields.offset(fi).bytes();
                    let fl = self.layout_of(fty);
                    let f_place = PlaceAddr {
                        ptr: self.gep_bytes(place.ptr, off),
                        layout: fl,
                        align: is_valid_mem_align(fl.align.bytes()).min(place.align),
                        meta: None,
                    };
                    let plan = &arg_plans[plan_idx];
                    plan_idx += 1;
                    self.receive_abi_arg(None, plan, f_place, &mut p_idx);
                }
            } else if plan_idx < arg_plans.len() {
                let plan = &arg_plans[plan_idx];
                plan_idx += 1;
                self.receive_abi_arg(Some(local), plan, place, &mut p_idx);
            }
        }
        if self.instance.def.requires_caller_location(self.cx.tcx) && p_idx < self.func.params.len()
        {
            self.caller_loc_param = Some(self.func.params[p_idx].value);
        }
    }

    fn receive_abi_arg(
        &mut self,
        local_opt: Option<Local>,
        plan: &AbiArgPlan,
        place: PlaceAddr<'tcx>,
        p_idx: &mut usize,
    ) {
        match plan {
            AbiArgPlan::Ignore => {}
            AbiArgPlan::Direct(_) => {
                let pv = self.func.params[*p_idx].value;
                *p_idx += 1;
                self.store_scalar(place, pv);
            }
            AbiArgPlan::Pair(t1, t2) => {
                let v1 = self.func.params[*p_idx].value;
                let v2 = self.func.params[*p_idx + 1].value;
                *p_idx += 2;
                self.store_pair(place, v1, *t1, v2, *t2);
            }
            AbiArgPlan::Cast {
                fields,
                pad_i32_count,
            } => {
                *p_idx += *pad_i32_count;
                let mut off = 0u64;
                let total = place.layout.size.bytes();
                for &fty in fields {
                    let pv = self.func.params[*p_idx].value;
                    *p_idx += 1;
                    let fbytes = self.ssa_type_bytes(fty);
                    let chunk_ptr = self.gep_bytes(place.ptr, off);
                    if off + fbytes <= total {
                        self.store_raw(chunk_ptr, pv, fty, 1, false, None);
                    } else {
                        let tmp = self.alloc_temp_bytes(fbytes, 8);
                        self.store_raw(tmp, pv, fty, 1, false, None);
                        let rem = total.saturating_sub(off);
                        if rem > 0 {
                            let len = self.const_int(self.usize_ty(), rem as u128);
                            self.emit_void(Inst::Memcpy {
                                dst: chunk_ptr,
                                src: tmp,
                                len,
                                volatile: false,
                                allow_overlap: false,
                            });
                        }
                    }
                    off += fbytes;
                }
            }
            AbiArgPlan::IndirectPtr { meta_ty, .. } => {
                let ptr_val = self.func.params[*p_idx].value;
                *p_idx += 1;
                let meta = meta_ty.map(|_| {
                    let m = self.func.params[*p_idx].value;
                    *p_idx += 1;
                    m
                });
                if let Some(local) = local_opt {
                    self.locals.insert(
                        local,
                        PlaceAddr {
                            ptr: ptr_val,
                            layout: place.layout,
                            align: place.align,
                            meta,
                        },
                    );
                } else if place.layout.size.bytes() > 0 {
                    let len = self.const_int(self.usize_ty(), place.layout.size.bytes() as u128);
                    self.emit_void(Inst::Memcpy {
                        dst: place.ptr,
                        src: ptr_val,
                        len,
                        volatile: false,
                        allow_overlap: false,
                    });
                }
            }
            AbiArgPlan::IndirectByVal { size, align, .. } => {
                let agg_param = self.func.params[*p_idx].value;
                *p_idx += 1;
                let agg_ty = self.value_ty(agg_param);
                let tmp = self.emit_in(
                    self.entry_bb,
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: agg_ty,
                        align: is_valid_mem_align(u64::from(*align)),
                        count: None,
                    },
                );
                self.emit_void(Inst::Store {
                    ptr: tmp,
                    val: agg_param,
                    align: is_valid_mem_align(u64::from(*align)),
                    volatile: false,
                    atomic: None,
                });
                if *size > 0 {
                    let len = self.const_int(self.usize_ty(), *size as u128);
                    self.emit_void(Inst::Memcpy {
                        dst: place.ptr,
                        src: tmp,
                        len,
                        volatile: false,
                        allow_overlap: false,
                    });
                }
            }
        }
    }

    fn ssa_type_bytes(&self, ty: TypeId) -> u64 {
        let target = crate::types::target_spec_from_sess(self.cx.tcx.sess);
        self.cx.module.types().size_of(&target, ty).unwrap_or(8)
    }

    pub fn operand_layout(&self, op: &Operand<'tcx>) -> TyAndLayout<'tcx, Ty<'tcx>> {
        let ty = op.ty(self.body, self.cx.tcx);
        self.layout_of(ty)
    }

    pub fn lower_place(&mut self, place: &Place<'tcx>) -> PlaceAddr<'tcx> {
        let mut cur = self.locals[&place.local];
        for elem in place.projection.iter() {
            match elem {
                PlaceElem::Deref => {
                    let pointee_ty = cur.layout.ty.builtin_deref(true).unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: Deref on non-pointer `{}`",
                            cur.layout.ty
                        ))
                    });
                    let pointee_layout = self.layout_of(pointee_ty);
                    let align = is_valid_mem_align(pointee_layout.align.bytes());
                    if pointee_layout.is_unsized() {
                        let (data, meta) = self.load_fat_ptr(cur);
                        cur = PlaceAddr {
                            ptr: data,
                            layout: pointee_layout,
                            align,
                            meta: Some(meta),
                        };
                    } else {
                        let ptr = self.load_raw(cur.ptr, SsaTypeTable::PTR, cur.align, false, None);
                        cur = PlaceAddr {
                            ptr,
                            layout: pointee_layout,
                            align,
                            meta: None,
                        };
                    }
                }
                PlaceElem::Field(field_idx, field_ty) => {
                    let off = cur.layout.fields.offset(field_idx.as_usize()).bytes();
                    let f_layout = self.layout_of(field_ty);
                    let ptr = if off > 0 && cur.layout.is_unsized() && f_layout.is_unsized() {
                        let meta = cur.meta.unwrap_or_else(|| {
                            self.cx.tcx.dcx().fatal(
                                "rustc_codegen_utiny: unsized field projection without metadata",
                            )
                        });
                        let (_, mut tail_align) = crate::intrinsics::compute_unsized_size_and_align(
                            self,
                            f_layout.ty,
                            meta,
                        );
                        if let TyKind::Adt(def, _) = cur.layout.ty.kind()
                            && let Some(pack) = def.repr().pack
                        {
                            let pack_c = self.const_int(self.usize_ty(), pack.bytes() as u128);
                            tail_align = crate::intrinsics::emit_umin(self, tail_align, pack_c);
                        }
                        let off_c = self.const_int(self.usize_ty(), off as u128);
                        let dyn_off = crate::intrinsics::emit_align_up(self, off_c, tail_align);
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::Gep {
                                base: cur.ptr,
                                base_ty: SsaTypeTable::I8,
                                indices: vec![GepIndex::Elem(dyn_off)],
                            },
                        )
                    } else {
                        self.gep_bytes(cur.ptr, off)
                    };
                    let meta = if f_layout.is_unsized() {
                        cur.meta
                    } else {
                        None
                    };
                    let align = if is_ty_packed(cur.layout.ty) {
                        1
                    } else {
                        is_valid_mem_align(f_layout.align.bytes()).min(cur.align)
                    };
                    cur = PlaceAddr {
                        ptr,
                        layout: f_layout,
                        align,
                        meta,
                    };
                }
                PlaceElem::Index(local) => {
                    let idx_place = self.locals[&local];
                    let idx_val = self.load_scalar(idx_place, self.usize_ty());
                    let elem_layout = self.slice_or_array_elem(cur.layout);
                    let elem_size = elem_layout.size.bytes();
                    let off = self.mul_usize(idx_val, elem_size);
                    let ptr = if elem_size == 0 {
                        cur.ptr
                    } else {
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::Gep {
                                base: cur.ptr,
                                base_ty: SsaTypeTable::I8,
                                indices: vec![GepIndex::Elem(off)],
                            },
                        )
                    };
                    cur = PlaceAddr {
                        ptr,
                        layout: elem_layout,
                        align: is_valid_mem_align(elem_layout.align.bytes()),
                        meta: None,
                    };
                }
                PlaceElem::ConstantIndex {
                    offset,
                    min_length,
                    from_end,
                } => {
                    let elem_layout = self.slice_or_array_elem(cur.layout);
                    let elem_size = elem_layout.size.bytes();
                    let ptr = if from_end {
                        let len_val = if let TyKind::Array(_, n) = cur.layout.ty.kind() {
                            let c = n.try_to_target_usize(self.cx.tcx).unwrap_or(min_length);
                            self.const_int(self.usize_ty(), c as u128)
                        } else {
                            cur.meta.unwrap_or_else(|| {
                                self.cx.tcx.dcx().fatal(
                                    "rustc_codegen_utiny: ConstantIndex from_end without slice meta",
                                )
                            })
                        };
                        let off_c = self.const_int(self.usize_ty(), offset as u128);
                        let idx = self.emit(
                            self.usize_ty(),
                            Inst::BinOp {
                                op: BinOp::Sub,
                                lhs: len_val,
                                rhs: off_c,
                            },
                        );
                        let byte_off = self.mul_usize(idx, elem_size);
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::Gep {
                                base: cur.ptr,
                                base_ty: SsaTypeTable::I8,
                                indices: vec![GepIndex::Elem(byte_off)],
                            },
                        )
                    } else {
                        self.gep_bytes(cur.ptr, offset * elem_size)
                    };
                    cur = PlaceAddr {
                        ptr,
                        layout: elem_layout,
                        align: is_valid_mem_align(elem_layout.align.bytes()),
                        meta: None,
                    };
                }
                PlaceElem::Subslice { from, to, from_end } => {
                    let elem_layout = self.slice_or_array_elem(cur.layout);
                    let elem_size = elem_layout.size.bytes();
                    let ptr = self.gep_bytes(cur.ptr, from * elem_size);
                    let meta = if from_end {
                        let orig_len = if let TyKind::Array(_, n) = cur.layout.ty.kind() {
                            let c = n.try_to_target_usize(self.cx.tcx).unwrap_or(0);
                            self.const_int(self.usize_ty(), c as u128)
                        } else {
                            cur.meta.unwrap_or_else(|| {
                                self.cx.tcx.dcx().fatal(
                                    "rustc_codegen_utiny: Subslice from_end without slice meta",
                                )
                            })
                        };
                        let sub = self.const_int(self.usize_ty(), (from + to) as u128);
                        Some(self.emit(
                            self.usize_ty(),
                            Inst::BinOp {
                                op: BinOp::Sub,
                                lhs: orig_len,
                                rhs: sub,
                            },
                        ))
                    } else {
                        None
                    };
                    let sub_ty = place_elem_ty_after_subslice(
                        self.cx.tcx,
                        cur.layout.ty,
                        from,
                        to,
                        from_end,
                    );
                    let sub_layout = self.layout_of(sub_ty);
                    cur = PlaceAddr {
                        ptr,
                        layout: sub_layout,
                        align: is_valid_mem_align(elem_layout.align.bytes()),
                        meta,
                    };
                }
                PlaceElem::Downcast(_, variant_idx) => {
                    let layout_cx = rustc_middle::ty::layout::LayoutCx::new(
                        self.cx.tcx,
                        TypingEnv::fully_monomorphized(),
                    );
                    let var_layout = cur.layout.for_variant(&layout_cx, variant_idx);
                    cur = PlaceAddr {
                        ptr: cur.ptr,
                        layout: var_layout,
                        align: cur.align,
                        meta: cur.meta,
                    };
                }
                PlaceElem::OpaqueCast(ty) | PlaceElem::UnwrapUnsafeBinder(ty) => {
                    let new_layout = self.layout_of(ty);
                    cur = PlaceAddr {
                        ptr: cur.ptr,
                        layout: new_layout,
                        align: cur.align,
                        meta: cur.meta,
                    };
                }
                PlaceElem::PhantomDeref | PlaceElem::Wrap(_) | PlaceElem::View(_) => {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported PlaceElem `{elem:?}` in `{}`",
                        self.instance
                    ));
                }
            }
        }
        cur
    }

    fn slice_or_array_elem(
        &self,
        layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ) -> TyAndLayout<'tcx, Ty<'tcx>> {
        let elem_ty = match layout.ty.kind() {
            TyKind::Array(e, _) | TyKind::Slice(e) => e,
            _ => self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: expected array/slice, got `{}`",
                layout.ty
            )),
        };
        self.layout_of(elem_ty)
    }

    pub fn eval_operand_to_place(&mut self, op: &Operand<'tcx>) -> PlaceAddr<'tcx> {
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.lower_place(p),
            Operand::Constant(c) => {
                let layout = self.operand_layout(op);
                let val = self.eval_mir_const(c.const_, layout);
                let tmp = self.temp_place(layout);
                self.write_const_value(tmp, val, layout);
                tmp
            }
            Operand::RuntimeChecks(rc) => {
                let layout = self.layout_of(self.cx.tcx.types.bool);
                let tmp = self.temp_place(layout);
                let v = self.const_bool(rc.value(self.cx.tcx.sess));
                self.store_scalar(tmp, v);
                tmp
            }
        }
    }

    pub fn eval_operand_scalar(&mut self, op: &Operand<'tcx>) -> ValueId {
        let place = self.eval_operand_to_place(op);
        let ty = self.try_scalar_ssa_ty(place.layout).unwrap_or_else(|| {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: expected scalar operand in `{}` op=`{op:?}`, got `{}` ({:?})",
                self.instance, place.layout.ty, place.layout.backend_repr
            ))
        });
        self.load_scalar(place, ty)
    }

    fn eval_mir_const(
        &mut self,
        c: Const<'tcx>,
        layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ) -> ConstValue {
        let inst_c = self.instance.instantiate_mir_and_normalize_erasing_regions(
            self.cx.tcx,
            TypingEnv::fully_monomorphized(),
            rustc_middle::ty::EarlyBinder::bind(self.cx.tcx, c),
        );
        inst_c
            .eval(
                self.cx.tcx,
                TypingEnv::fully_monomorphized(),
                self.body.span,
            )
            .unwrap_or_else(|e| {
                self.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: failed to eval const `{inst_c}` (`{}`): {e:?}",
                    layout.ty
                ))
            })
    }

    fn write_const_value(
        &mut self,
        dest: PlaceAddr<'tcx>,
        val: ConstValue,
        layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ) {
        if layout.size.bytes() == 0 {
            return;
        }
        match val {
            ConstValue::ZeroSized => {}
            ConstValue::Scalar(scalar) => match scalar {
                InterpScalar::Int(si) => {
                    let bits = si.to_bits(si.size());
                    if let Some(ty) = self.try_scalar_ssa_ty(layout) {
                        let ssa_v = match self.cx.module.types().get(ty) {
                            Some(SsaType::Float(_)) => self.emit(ty, Inst::ConstFloat { ty, bits }),
                            Some(SsaType::Ptr) => {
                                let int_v = self.const_int(self.usize_ty(), bits);
                                self.emit(
                                    SsaTypeTable::PTR,
                                    Inst::IntToPtr {
                                        val: int_v,
                                        to: SsaTypeTable::PTR,
                                    },
                                )
                            }
                            Some(SsaType::Int { .. }) => self.const_int(ty, bits),
                            _ => unreachable!(),
                        };
                        self.store_scalar(dest, ssa_v);
                    } else {
                        let raw_bytes = bits.to_le_bytes();
                        let n = layout.size.bytes() as usize;
                        for (i, &b) in raw_bytes[..n.min(16)].iter().enumerate() {
                            let p = self.gep_bytes(dest.ptr, i as u64);
                            let bv = self.const_int(SsaTypeTable::I8, b as u128);
                            self.store_raw(p, bv, SsaTypeTable::I8, 1, false, None);
                        }
                    }
                }
                InterpScalar::Ptr(ptr, _size) => {
                    let (prov, offset) = ptr.prov_and_relative_offset();
                    let final_ptr = if matches!(
                        self.cx.tcx.global_alloc(prov.alloc_id()),
                        rustc_middle::mir::interpret::GlobalAlloc::TypeId { .. }
                    ) {
                        let int_v = self.const_int(self.usize_ty(), offset.bytes() as u128);
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::IntToPtr {
                                val: int_v,
                                to: SsaTypeTable::PTR,
                            },
                        )
                    } else {
                        let sym = self.cx.resolve_global_alloc(prov.alloc_id());
                        let base = self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym });
                        self.gep_bytes(base, offset.bytes())
                    };
                    self.store_scalar(dest, final_ptr);
                }
            },
            ConstValue::Slice { alloc_id, meta } => {
                let sym = self.cx.resolve_global_alloc(alloc_id);
                let ptr = self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym });
                let len = self.const_int(self.usize_ty(), meta as u128);
                self.store_pair(dest, ptr, SsaTypeTable::PTR, len, self.usize_ty());
            }
            ConstValue::Indirect { alloc_id, offset } => {
                let sym = self.cx.resolve_global_alloc(alloc_id);
                let base = self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym });
                let src = self.gep_bytes(base, offset.bytes());
                let len = self.const_int(self.usize_ty(), layout.size.bytes() as u128);
                self.emit_void(Inst::Memcpy {
                    dst: dest.ptr,
                    src,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
            }
        }
    }

    pub fn read_discriminant(
        &mut self,
        place: PlaceAddr<'tcx>,
        dest_layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ) -> ValueId {
        let dest_bits = dest_layout.size.bits() as u16;
        let dest_ty = int_type(&mut self.cx.module, dest_bits);
        let Some((tag_off, tag_prim, encoding)) = discriminant_tag_info(place.layout) else {
            let val = match place.layout.variants {
                Variants::Single { index } => place
                    .layout
                    .ty
                    .discriminant_for_variant(self.cx.tcx, index)
                    .map(|d| d.val)
                    .unwrap_or(0),
                _ => 0,
            };
            return self.const_int(dest_ty, val);
        };

        let tag_ptr = self.gep_bytes(place.ptr, tag_off);
        let tag_bits = scalar_int_bits(tag_prim, self.cx.ptr_bits);
        let tag_ssa = match tag_prim {
            Primitive::Pointer(_) => SsaTypeTable::PTR,
            _ => int_type(&mut self.cx.module, tag_bits),
        };
        let raw_tag = self.load_raw(tag_ptr, tag_ssa, 1, false, None);
        let tag_int_ty = int_type(&mut self.cx.module, tag_bits);
        let tag_val = if tag_ssa == SsaTypeTable::PTR {
            self.emit(
                tag_int_ty,
                Inst::PtrToInt {
                    val: raw_tag,
                    to: tag_int_ty,
                },
            )
        } else {
            raw_tag
        };

        match encoding {
            TagEncoding::Direct => {
                let signed = prim_is_signed(tag_prim);
                self.coerce_int(tag_val, dest_bits, signed)
            }
            TagEncoding::Niche {
                untagged_variant,
                niche_variants,
                niche_start,
            } => {
                let rel = if niche_start == 0 {
                    tag_val
                } else {
                    let ns = self.const_int(tag_int_ty, niche_start);
                    self.emit(
                        tag_int_ty,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: tag_val,
                            rhs: ns,
                        },
                    )
                };
                let max_rel = niche_variants
                    .last
                    .as_u32()
                    .saturating_sub(niche_variants.start.as_u32());
                let max_c = self.const_int(tag_int_ty, max_rel as u128);
                let in_niche = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ule,
                        lhs: rel,
                        rhs: max_c,
                    },
                );
                let untagged_val = untagged_variant.as_u32() as u128;
                let untagged_c = self.const_int(dest_ty, untagged_val);
                let start_c = self.const_int(dest_ty, niche_variants.start.as_u32() as u128);
                let rel_d = self.coerce_int(rel, dest_bits, false);
                let niche_d = self.emit(
                    dest_ty,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: rel_d,
                        rhs: start_c,
                    },
                );
                self.emit(
                    dest_ty,
                    Inst::Select {
                        cond: in_niche,
                        then_val: niche_d,
                        else_val: untagged_c,
                    },
                )
            }
        }
    }

    fn write_discriminant(&mut self, place: PlaceAddr<'tcx>, variant_idx: rustc_abi::VariantIdx) {
        let Some((tag_off, tag_prim, encoding)) = discriminant_tag_info(place.layout) else {
            return;
        };
        let tag_bits = scalar_int_bits(tag_prim, self.cx.ptr_bits);
        let tag_int_ty = int_type(&mut self.cx.module, tag_bits);
        let tag_ptr = self.gep_bytes(place.ptr, tag_off);
        match encoding {
            TagEncoding::Direct => {
                let d_val = place
                    .layout
                    .ty
                    .discriminant_for_variant(self.cx.tcx, variant_idx)
                    .map(|d| d.val)
                    .unwrap_or(variant_idx.as_u32() as u128);
                let c = self.const_int(tag_int_ty, d_val);
                self.store_raw(tag_ptr, c, tag_int_ty, 1, false, None);
            }
            TagEncoding::Niche {
                untagged_variant,
                niche_variants,
                niche_start,
            } => {
                if variant_idx != untagged_variant {
                    let rel = (variant_idx.as_u32() - niche_variants.start.as_u32()) as u128;
                    let raw = rel.wrapping_add(niche_start);
                    let c = self.const_int(tag_int_ty, raw);
                    self.store_raw(tag_ptr, c, tag_int_ty, 1, false, None);
                }
            }
        }
    }

    fn lower_statement(&mut self, stmt: &StatementKind<'tcx>) {
        match stmt {
            StatementKind::Assign(boxed) => {
                let (place, rvalue) = &**boxed;
                let dest = self.lower_place(place);
                self.lower_rvalue(dest, rvalue);
            }
            StatementKind::SetDiscriminant {
                place,
                variant_index,
            } => {
                let dest = self.lower_place(place);
                self.write_discriminant(dest, *variant_index);
            }
            StatementKind::Intrinsic(boxed) => match &**boxed {
                rustc_middle::mir::NonDivergingIntrinsic::Assume(_) => {}
                rustc_middle::mir::NonDivergingIntrinsic::CopyNonOverlapping(cno) => {
                    let src = self.eval_operand_scalar(&cno.src);
                    let dst = self.eval_operand_scalar(&cno.dst);
                    let count = self.eval_operand_scalar(&cno.count);
                    let ptr_ty = self.operand_layout(&cno.src).ty;
                    let elem_ty = ptr_ty.builtin_deref(true).unwrap_or(self.cx.tcx.types.u8);
                    let elem_size = self.layout_of(elem_ty).size.bytes();
                    if elem_size > 0 {
                        let bytes = self.mul_usize(count, elem_size);
                        self.emit_void(Inst::Memcpy {
                            dst,
                            src,
                            len: bytes,
                            volatile: false,
                            allow_overlap: false,
                        });
                    }
                }
            },
            _ => {}
        }
    }

    fn lower_rvalue(&mut self, dest: PlaceAddr<'tcx>, rvalue: &Rvalue<'tcx>) {
        match rvalue {
            Rvalue::Use(op, _) => {
                let src = self.eval_operand_to_place(op);
                self.copy_place(dest, src);
            }
            Rvalue::Repeat(op, count) => {
                if dest.layout.size.bytes() == 0 {
                    return;
                }
                let inst_count = self.instance.instantiate_mir_and_normalize_erasing_regions(
                    self.cx.tcx,
                    TypingEnv::fully_monomorphized(),
                    rustc_middle::ty::EarlyBinder::bind(self.cx.tcx, *count),
                );
                let n = inst_count
                    .try_to_target_usize(self.cx.tcx)
                    .unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: non-constant Rvalue::Repeat count `{inst_count}`"
                        ))
                    });
                let elem = self.eval_operand_to_place(op);
                let elem_size = elem.layout.size.bytes();
                if n == 0 || elem_size == 0 {
                    return;
                }
                if elem_size == 1 {
                    let byte = self.load_raw(elem.ptr, SsaTypeTable::I8, 1, false, None);
                    let len = self.const_int(self.usize_ty(), n as u128);
                    self.emit_void(Inst::Memset {
                        dst: dest.ptr,
                        val: byte,
                        len,
                        volatile: false,
                    });
                    return;
                }
                let idx_slot = self.alloc_temp_bytes(self.cx.ptr_bytes, self.cx.ptr_bytes as u32);
                let zero = self.const_int(self.usize_ty(), 0);
                self.store_raw(
                    idx_slot,
                    zero,
                    self.usize_ty(),
                    self.cx.ptr_bytes as u32,
                    false,
                    None,
                );
                let hdr = self.new_block("repeat_hdr");
                let body_bb = self.new_block("repeat_body");
                let done_bb = self.new_block("repeat_done");
                self.terminate(Term::Br(hdr));

                self.cur_bb = hdr;
                let cur_i = self.load_raw(
                    idx_slot,
                    self.usize_ty(),
                    self.cx.ptr_bytes as u32,
                    false,
                    None,
                );
                let limit = self.const_int(self.usize_ty(), n as u128);
                let cond = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: cur_i,
                        rhs: limit,
                    },
                );
                self.terminate(Term::CondBr {
                    cond,
                    then_bb: body_bb,
                    else_bb: done_bb,
                });

                self.cur_bb = body_bb;
                let off = self.mul_usize(cur_i, elem_size);
                let dst_i = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: dest.ptr,
                        base_ty: SsaTypeTable::I8,
                        indices: vec![GepIndex::Elem(off)],
                    },
                );
                let len = self.const_int(self.usize_ty(), elem_size as u128);
                self.emit_void(Inst::Memcpy {
                    dst: dst_i,
                    src: elem.ptr,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
                let one = self.const_int(self.usize_ty(), 1);
                let next_i = self.emit(
                    self.usize_ty(),
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: cur_i,
                        rhs: one,
                    },
                );
                self.store_raw(
                    idx_slot,
                    next_i,
                    self.usize_ty(),
                    self.cx.ptr_bytes as u32,
                    false,
                    None,
                );
                self.terminate(Term::Br(hdr));

                self.cur_bb = done_bb;
            }
            Rvalue::Ref(_, _, place) | Rvalue::RawPtr(_, place) | Rvalue::Reborrow(_, _, place) => {
                let target = self.lower_place(place);
                if target.layout.is_unsized() {
                    let meta = target.meta.unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: unsized ref without metadata for `{}`",
                            target.layout.ty
                        ))
                    });
                    let meta_ty = self.value_ty(meta);
                    self.store_pair(dest, target.ptr, SsaTypeTable::PTR, meta, meta_ty);
                } else {
                    self.store_scalar(dest, target.ptr);
                }
            }
            Rvalue::Cast(kind, op, target_ty) => {
                self.lower_cast(dest, *kind, op, *target_ty);
            }
            Rvalue::BinaryOp(op, operands) => {
                let (lhs_op, rhs_op) = &**operands;
                self.lower_binop(dest, *op, lhs_op, rhs_op);
            }
            Rvalue::UnaryOp(op, operand) => {
                if matches!(op, UnOp::PtrMetadata) {
                    let place = self.eval_operand_to_place(operand);
                    if dest.layout.size.bytes() == 0 {
                        return;
                    }
                    let (_, meta) = self.load_fat_ptr(place);
                    self.store_scalar(dest, meta);
                    return;
                }
                let v = self.eval_operand_scalar(operand);
                let ty = self.value_ty(v);
                let res = match op {
                    UnOp::Not => {
                        if ty == SsaTypeTable::I1 {
                            let one = self.const_bool(true);
                            self.emit(
                                SsaTypeTable::I1,
                                Inst::BinOp {
                                    op: BinOp::Xor,
                                    lhs: v,
                                    rhs: one,
                                },
                            )
                        } else {
                            self.emit(
                                ty,
                                Inst::UnaryOp {
                                    op: UnaryOp::BitNot,
                                    operand: v,
                                },
                            )
                        }
                    }
                    UnOp::Neg => {
                        if self.cx.module.types().is_float(ty) {
                            self.emit(
                                ty,
                                Inst::UnaryOp {
                                    op: UnaryOp::FNeg,
                                    operand: v,
                                },
                            )
                        } else {
                            let zero = self.const_int(ty, 0);
                            self.emit(
                                ty,
                                Inst::BinOp {
                                    op: BinOp::Sub,
                                    lhs: zero,
                                    rhs: v,
                                },
                            )
                        }
                    }
                    UnOp::PtrMetadata => unreachable!(),
                };
                self.store_scalar(dest, res);
            }
            Rvalue::Aggregate(kind, fields) => {
                self.lower_aggregate(dest, kind, fields);
            }
            Rvalue::Discriminant(place) => {
                let src = self.lower_place(place);
                let discr = self.read_discriminant(src, dest.layout);
                self.store_scalar(dest, discr);
            }
            Rvalue::CopyForDeref(place) => {
                let src = self.lower_place(place);
                self.copy_place(dest, src);
            }
            Rvalue::ThreadLocalRef(def_id) => {
                let gid = self.cx.get_or_declare_static(*def_id);
                let addr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Global(gid),
                    },
                );
                self.store_scalar(dest, addr);
            }
            Rvalue::WrapUnsafeBinder(op, _ty) => {
                let src = self.eval_operand_to_place(op);
                self.copy_place(dest, src);
            }
        }
    }

    fn lower_aggregate(
        &mut self,
        dest: PlaceAddr<'tcx>,
        kind: &AggregateKind<'tcx>,
        fields: &rustc_index::IndexVec<rustc_abi::FieldIdx, Operand<'tcx>>,
    ) {
        if let AggregateKind::Adt(adt_def_id, variant_idx, args, _, active_field) = kind {
            let adt_def = self.cx.tcx.adt_def(*adt_def_id);
            let adt_ty = Ty::new_adt(self.cx.tcx, adt_def, *args);
            let adt_layout = self.layout_of(adt_ty);
            if adt_def.is_union() {
                if let Some(fidx) = active_field {
                    let f_op = &fields[rustc_abi::FieldIdx::ZERO];
                    let src = self.eval_operand_to_place(f_op);
                    let off = adt_layout.fields.offset(fidx.as_usize()).bytes();
                    let f_ptr = self.gep_bytes(dest.ptr, off);
                    let f_place = PlaceAddr {
                        ptr: f_ptr,
                        layout: src.layout,
                        align: 1,
                        meta: None,
                    };
                    self.copy_place(f_place, src);
                }
                return;
            }
            let layout_cx = rustc_middle::ty::layout::LayoutCx::new(
                self.cx.tcx,
                TypingEnv::fully_monomorphized(),
            );
            let var_layout = adt_layout.for_variant(&layout_cx, *variant_idx);
            for (i, op) in fields.iter().enumerate() {
                let src = self.eval_operand_to_place(op);
                let off = var_layout.fields.offset(i).bytes();
                let f_ptr = self.gep_bytes(dest.ptr, off);
                let f_place = PlaceAddr {
                    ptr: f_ptr,
                    layout: src.layout,
                    align: if is_ty_packed(adt_layout.ty) {
                        1
                    } else {
                        is_valid_mem_align(src.layout.align.bytes()).min(dest.align)
                    },
                    meta: None,
                };
                self.copy_place(f_place, src);
            }
            // Write discriminant AFTER fields so niche variants don't get clobbered.
            self.write_discriminant(dest, *variant_idx);
            return;
        }
        if let AggregateKind::RawPtr(_pointee, _mut) = kind {
            let data = self.eval_operand_scalar(&fields[rustc_abi::FieldIdx::ZERO]);
            let meta_place = self.eval_operand_to_place(&fields[rustc_abi::FieldIdx::from_u32(1)]);
            if meta_place.layout.size.bytes() == 0 {
                self.store_scalar(dest, data);
            } else {
                let meta_ty = self
                    .try_scalar_ssa_ty(meta_place.layout)
                    .unwrap_or(self.usize_ty());
                let meta = self.load_scalar(meta_place, meta_ty);
                self.store_pair(dest, data, SsaTypeTable::PTR, meta, meta_ty);
            }
            return;
        }
        for (i, op) in fields.iter().enumerate() {
            let src = self.eval_operand_to_place(op);
            let off = match &dest.layout.fields {
                FieldsShape::Array { stride, .. } => stride.bytes() * (i as u64),
                FieldsShape::Arbitrary { .. } => dest.layout.fields.offset(i).bytes(),
                _ => 0,
            };
            let f_ptr = self.gep_bytes(dest.ptr, off);
            let f_place = PlaceAddr {
                ptr: f_ptr,
                layout: src.layout,
                align: is_valid_mem_align(src.layout.align.bytes()).min(dest.align),
                meta: None,
            };
            self.copy_place(f_place, src);
        }
    }

    fn lower_cast(
        &mut self,
        dest: PlaceAddr<'tcx>,
        kind: CastKind,
        op: &Operand<'tcx>,
        target_ty: Ty<'tcx>,
    ) {
        let src_layout = self.operand_layout(op);
        let dst_layout = self.layout_of(target_ty);
        match kind {
            CastKind::IntToInt => {
                let src = self.eval_operand_scalar(op);
                let signed = matches!(
                    src_layout.backend_repr,
                    BackendRepr::Scalar(s) if matches!(s.primitive(), Primitive::Int(_, Signedness::Signed))
                );
                let dst_bits = match dst_layout.backend_repr {
                    BackendRepr::Scalar(s) => scalar_int_bits(s.primitive(), self.cx.ptr_bits),
                    _ => dst_layout.size.bits() as u16,
                };
                let res = self.coerce_int(src, dst_bits, signed);
                self.store_scalar(dest, res);
            }
            CastKind::IntToFloat => {
                let src = self.eval_operand_scalar(op);
                let signed = matches!(
                    src_layout.backend_repr,
                    BackendRepr::Scalar(s) if matches!(s.primitive(), Primitive::Int(_, Signedness::Signed))
                );
                let to = self.try_scalar_ssa_ty(dst_layout).unwrap_or_else(|| {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported IntToFloat target type `{}` in `{}`",
                        dst_layout.ty, self.instance
                    ))
                });
                let fop = if signed {
                    FpCastOp::SIToFp
                } else {
                    FpCastOp::UIToFp
                };
                let res = self.emit(
                    to,
                    Inst::FpCast {
                        op: fop,
                        val: src,
                        to,
                    },
                );
                self.store_scalar(dest, res);
            }
            CastKind::FloatToInt => {
                let src = self.eval_operand_scalar(op);
                let src_ty = self.value_ty(src);
                let is_f32 = if src_ty == SsaTypeTable::F32 {
                    true
                } else if src_ty == SsaTypeTable::F64 {
                    false
                } else {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported FloatToInt source type `{}` in `{}`",
                        src_layout.ty, self.instance
                    ));
                };
                let signed = matches!(
                    dst_layout.backend_repr,
                    BackendRepr::Scalar(s) if matches!(s.primitive(), Primitive::Int(_, Signedness::Signed))
                );
                let dst_bits = match dst_layout.backend_repr {
                    BackendRepr::Scalar(s) => scalar_int_bits(s.primitive(), self.cx.ptr_bits),
                    _ => dst_layout.size.bits() as u16,
                };
                if dst_bits == 0 || dst_bits > 128 {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported FloatToInt target width {dst_bits} in `{}`",
                        self.instance
                    ));
                }
                let to = int_type(&mut self.cx.module, dst_bits);
                let (min_bits, upper_bits) = if is_f32 {
                    let pow2 = |exp: u32| -> u128 {
                        if exp <= 127 {
                            ((127 + exp) << 23) as u128
                        } else {
                            0x7f80_0000
                        }
                    };
                    if signed {
                        let p = pow2(u32::from(dst_bits - 1));
                        ((1u128 << 31) | p, p)
                    } else {
                        (0, pow2(u32::from(dst_bits)))
                    }
                } else {
                    let pow2 = |exp: u32| -> u128 {
                        if exp <= 1023 {
                            ((1023 + exp) as u128) << 52
                        } else {
                            0x7ff0_0000_0000_0000
                        }
                    };
                    if signed {
                        let p = pow2(u32::from(dst_bits - 1));
                        ((1u128 << 63) | p, p)
                    } else {
                        (0, pow2(u32::from(dst_bits)))
                    }
                };
                let (min_int_v, max_int_v) = if signed {
                    (1u128 << (dst_bits - 1), (1u128 << (dst_bits - 1)) - 1)
                } else {
                    (0u128, mask_int(dst_bits, u128::MAX))
                };
                let min_f = self.emit(
                    src_ty,
                    Inst::ConstFloat {
                        ty: src_ty,
                        bits: min_bits,
                    },
                );
                let upper_f = self.emit(
                    src_ty,
                    Inst::ConstFloat {
                        ty: src_ty,
                        bits: upper_bits,
                    },
                );
                let zero_f = self.emit(
                    src_ty,
                    Inst::ConstFloat {
                        ty: src_ty,
                        bits: 0,
                    },
                );
                let gt_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Ogt,
                        lhs: src,
                        rhs: min_f,
                    },
                );
                let lt_upper = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Olt,
                        lhs: src,
                        rhs: upper_f,
                    },
                );
                let in_range = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: gt_min,
                        rhs: lt_upper,
                    },
                );
                let safe_f = self.emit(
                    src_ty,
                    Inst::Select {
                        cond: in_range,
                        then_val: src,
                        else_val: zero_f,
                    },
                );
                let fop = if signed {
                    FpCastOp::FpToSI
                } else {
                    FpCastOp::FpToUI
                };
                let conv = self.emit(
                    to,
                    Inst::FpCast {
                        op: fop,
                        val: safe_f,
                        to,
                    },
                );
                let is_high = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Oge,
                        lhs: src,
                        rhs: upper_f,
                    },
                );
                let is_low = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Ole,
                        lhs: src,
                        rhs: min_f,
                    },
                );
                let zero_i = self.const_int(to, 0);
                let min_i = self.const_int(to, min_int_v);
                let max_i = self.const_int(to, max_int_v);
                let sat_low = self.emit(
                    to,
                    Inst::Select {
                        cond: is_low,
                        then_val: min_i,
                        else_val: zero_i,
                    },
                );
                let sat_val = self.emit(
                    to,
                    Inst::Select {
                        cond: is_high,
                        then_val: max_i,
                        else_val: sat_low,
                    },
                );
                let res = self.emit(
                    to,
                    Inst::Select {
                        cond: in_range,
                        then_val: conv,
                        else_val: sat_val,
                    },
                );
                self.store_scalar(dest, res);
            }
            CastKind::FloatToFloat => {
                let src = self.eval_operand_scalar(op);
                let from_bits = src_layout.size.bits();
                let to_bits = dst_layout.size.bits();
                let to = self.try_scalar_ssa_ty(dst_layout).unwrap_or_else(|| {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported FloatToFloat target type `{}` in `{}`",
                        dst_layout.ty, self.instance
                    ))
                });
                let res = if to_bits < from_bits {
                    self.emit(
                        to,
                        Inst::FpCast {
                            op: FpCastOp::FpTrunc,
                            val: src,
                            to,
                        },
                    )
                } else if to_bits > from_bits {
                    self.emit(
                        to,
                        Inst::FpCast {
                            op: FpCastOp::FpExt,
                            val: src,
                            to,
                        },
                    )
                } else {
                    src
                };
                self.store_scalar(dest, res);
            }
            CastKind::PtrToPtr | CastKind::FnPtrToPtr => {
                let src_place = self.eval_operand_to_place(op);
                if matches!(src_layout.backend_repr, BackendRepr::ScalarPair { .. })
                    && matches!(dst_layout.backend_repr, BackendRepr::Scalar(..))
                {
                    let (data, _) = self.load_fat_ptr(src_place);
                    self.store_scalar(dest, data);
                } else {
                    self.copy_place(dest, src_place);
                }
            }
            CastKind::PointerExposeProvenance => {
                let src_place = self.eval_operand_to_place(op);
                let ptr = if matches!(src_layout.backend_repr, BackendRepr::ScalarPair { .. }) {
                    self.load_fat_ptr(src_place).0
                } else {
                    self.load_raw(
                        src_place.ptr,
                        SsaTypeTable::PTR,
                        src_place.align,
                        false,
                        None,
                    )
                };
                let to = self.usize_ty();
                let res = self.emit(to, Inst::PtrToInt { val: ptr, to });
                self.store_scalar(dest, res);
            }
            CastKind::PointerWithExposedProvenance => {
                let src = self.eval_operand_scalar(op);
                let int_v = self.coerce_int(src, self.cx.ptr_bits, false);
                let res = self.emit(
                    SsaTypeTable::PTR,
                    Inst::IntToPtr {
                        val: int_v,
                        to: SsaTypeTable::PTR,
                    },
                );
                self.store_scalar(dest, res);
            }
            CastKind::Transmute | CastKind::BoxDerefTransmute | CastKind::Subtype => {
                let src = self.eval_operand_to_place(op);
                let copy_len = src.layout.size.bytes().min(dest.layout.size.bytes());
                if copy_len > 0 {
                    let len = self.const_int(self.usize_ty(), copy_len as u128);
                    self.emit_void(Inst::Memcpy {
                        dst: dest.ptr,
                        src: src.ptr,
                        len,
                        volatile: false,
                        allow_overlap: true,
                    });
                }
            }
            CastKind::PointerCoercion(coercion, _) => {
                self.lower_ptr_coercion(dest, op, src_layout, dst_layout, coercion);
            }
        }
    }

    fn lower_ptr_coercion(
        &mut self,
        dest: PlaceAddr<'tcx>,
        op: &Operand<'tcx>,
        src_layout: TyAndLayout<'tcx, Ty<'tcx>>,
        dst_layout: TyAndLayout<'tcx, Ty<'tcx>>,
        coercion: PointerCoercion,
    ) {
        let tcx = self.cx.tcx;
        match coercion {
            PointerCoercion::ReifyFnPointer(_) => {
                let TyKind::FnDef(def_id, args) = src_layout.ty.kind() else {
                    tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: ReifyFnPointer on non-FnDef `{}`",
                        src_layout.ty
                    ));
                };
                let inst = Instance::expect_resolve(
                    tcx,
                    TypingEnv::fully_monomorphized(),
                    def_id,
                    tcx.instantiate_bound_regions_with_erased(args),
                    self.body.span,
                );
                let fn_abi = tcx
                    .fn_abi_of_instance(
                        TypingEnv::fully_monomorphized()
                            .as_query_input((inst, rustc_middle::ty::List::empty())),
                    )
                    .unwrap_or_else(|e| {
                        tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: failed to compute FnAbi for reified fn `{inst}`: {e:?}"
                        ))
                    });
                if crate::constant::fn_abi_has_simd(fn_abi) {
                    tcx.dcx().fatal(
                        "rustc_codegen_utiny: cannot reify function pointer for SIMD-vector ABI function",
                    );
                }
                let fid = self.cx.get_or_declare_instance(inst);
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Func(fid),
                    },
                );
                self.store_scalar(dest, ptr);
            }
            PointerCoercion::ClosureFnPointer(_) => {
                let TyKind::Closure(def_id, args) = src_layout.ty.kind() else {
                    tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: ClosureFnPointer on non-Closure `{}`",
                        src_layout.ty
                    ));
                };
                let inst = Instance::resolve_closure(
                    tcx,
                    def_id,
                    args,
                    rustc_middle::ty::ClosureKind::FnOnce,
                );
                let fn_abi = tcx
                    .fn_abi_of_instance(
                        TypingEnv::fully_monomorphized()
                            .as_query_input((inst, rustc_middle::ty::List::empty())),
                    )
                    .unwrap_or_else(|e| {
                        tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: failed to compute FnAbi for closure fn ptr `{inst}`: {e:?}"
                        ))
                    });
                if crate::constant::fn_abi_has_simd(fn_abi) {
                    tcx.dcx().fatal(
                        "rustc_codegen_utiny: cannot coerce closure to function pointer for SIMD-vector ABI function",
                    );
                }
                let fid = self.cx.get_or_declare_instance(inst);
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Func(fid),
                    },
                );
                self.store_scalar(dest, ptr);
            }
            PointerCoercion::Unsize => {
                let src_place = self.eval_operand_to_place(op);
                let src_ptr_ty = src_layout.ty;
                let dst_ptr_ty = dst_layout.ty;
                let src_inner = src_ptr_ty.builtin_deref(true).unwrap_or(src_ptr_ty);
                let dst_inner = dst_ptr_ty.builtin_deref(true).unwrap_or(dst_ptr_ty);
                let data_ptr = if matches!(src_layout.backend_repr, BackendRepr::ScalarPair { .. })
                {
                    self.load_fat_ptr(src_place).0
                } else {
                    self.load_raw(
                        src_place.ptr,
                        SsaTypeTable::PTR,
                        src_place.align,
                        false,
                        None,
                    )
                };
                let meta = match (src_inner.kind(), dst_inner.kind()) {
                    (TyKind::Array(_, n), TyKind::Slice(_)) => {
                        let len = n.try_to_target_usize(tcx).unwrap_or(0);
                        self.const_int(self.usize_ty(), len as u128)
                    }
                    (TyKind::Dynamic(..), TyKind::Dynamic(..)) => {
                        let old_info = self.load_fat_ptr(src_place).1;
                        if let Some(entry_idx) = tcx.supertrait_vtable_slot((src_inner, dst_inner))
                        {
                            let slot_addr =
                                self.gep_bytes(old_info, (entry_idx as u64) * self.cx.ptr_bytes);
                            self.load_raw(
                                slot_addr,
                                SsaTypeTable::PTR,
                                self.cx.ptr_bytes as u32,
                                false,
                                None,
                            )
                        } else {
                            old_info
                        }
                    }
                    (_, TyKind::Dynamic(preds, _)) => {
                        let principal = preds
                            .principal()
                            .map(|p| tcx.instantiate_bound_regions_with_erased(p));
                        let vtable_id = tcx.vtable_allocation((src_inner, principal));
                        let sym = self.cx.resolve_global_alloc(vtable_id);
                        self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym })
                    }
                    _ => {
                        if let Some((s_tail, d_tail)) = find_unsize_tails(tcx, src_inner, dst_inner)
                        {
                            match (s_tail.kind(), d_tail.kind()) {
                                (TyKind::Array(_, n), TyKind::Slice(_)) => {
                                    let len = n.try_to_target_usize(tcx).unwrap_or(0);
                                    self.const_int(self.usize_ty(), len as u128)
                                }
                                (TyKind::Dynamic(..), TyKind::Dynamic(..)) => {
                                    let old_info = self.load_fat_ptr(src_place).1;
                                    if let Some(entry_idx) =
                                        tcx.supertrait_vtable_slot((s_tail, d_tail))
                                    {
                                        let slot_addr = self.gep_bytes(
                                            old_info,
                                            (entry_idx as u64) * self.cx.ptr_bytes,
                                        );
                                        self.load_raw(
                                            slot_addr,
                                            SsaTypeTable::PTR,
                                            self.cx.ptr_bytes as u32,
                                            false,
                                            None,
                                        )
                                    } else {
                                        old_info
                                    }
                                }
                                (_, TyKind::Dynamic(preds, _)) => {
                                    let principal = preds
                                        .principal()
                                        .map(|p| tcx.instantiate_bound_regions_with_erased(p));
                                    let vtable_id = tcx.vtable_allocation((s_tail, principal));
                                    let sym = self.cx.resolve_global_alloc(vtable_id);
                                    self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym })
                                }
                                _ if matches!(
                                    src_layout.backend_repr,
                                    BackendRepr::ScalarPair { .. }
                                ) =>
                                {
                                    self.load_fat_ptr(src_place).1
                                }
                                _ => tcx.dcx().fatal(format!(
                                    "rustc_codegen_utiny: unsupported Unsize `{src_ptr_ty}` -> `{dst_ptr_ty}`"
                                )),
                            }
                        } else if matches!(src_layout.backend_repr, BackendRepr::ScalarPair { .. })
                        {
                            self.load_fat_ptr(src_place).1
                        } else {
                            tcx.dcx().fatal(format!(
                                "rustc_codegen_utiny: unsupported Unsize `{src_ptr_ty}` -> `{dst_ptr_ty}`"
                            ))
                        }
                    }
                };
                let meta_ty = self.value_ty(meta);
                self.store_pair(dest, data_ptr, SsaTypeTable::PTR, meta, meta_ty);
            }
            PointerCoercion::MutToConstPointer
            | PointerCoercion::ArrayToPointer
            | PointerCoercion::UnsafeFnPointer => {
                let src = self.eval_operand_to_place(op);
                self.copy_place(dest, src);
            }
        }
    }

    fn lower_binop(
        &mut self,
        dest: PlaceAddr<'tcx>,
        op: MirBinOp,
        lhs_op: &Operand<'tcx>,
        rhs_op: &Operand<'tcx>,
    ) {
        let lhs_layout = self.operand_layout(lhs_op);
        let lhs = self.eval_operand_scalar(lhs_op);
        let rhs = self.eval_operand_scalar(rhs_op);
        let lhs_ty = self.value_ty(lhs);
        let is_float = self.cx.module.types().is_float(lhs_ty);
        let is_signed = matches!(
            lhs_layout.backend_repr,
            BackendRepr::Scalar(s) if matches!(s.primitive(), Primitive::Int(_, Signedness::Signed))
        );
        let bits = self
            .cx
            .module
            .types()
            .int_bits(lhs_ty)
            .unwrap_or(self.cx.ptr_bits);

        match op {
            MirBinOp::AddWithOverflow | MirBinOp::SubWithOverflow | MirBinOp::MulWithOverflow => {
                let bop = match op {
                    MirBinOp::AddWithOverflow => BinOp::Add,
                    MirBinOp::SubWithOverflow => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                let (val, ovf) = self.emit_binop_with_overflow(bop, lhs, rhs, bits, is_signed);
                self.store_pair(dest, val, lhs_ty, ovf, SsaTypeTable::I1);
            }
            MirBinOp::Offset => {
                let pointee = lhs_layout
                    .ty
                    .builtin_deref(true)
                    .unwrap_or(self.cx.tcx.types.u8);
                let elem_size = self.layout_of(pointee).size.bytes();
                let res = if elem_size == 0 {
                    lhs
                } else {
                    let off = self.mul_isize(rhs, elem_size as i64);
                    self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: lhs,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(off)],
                        },
                    )
                };
                self.store_scalar(dest, res);
            }
            MirBinOp::Cmp => {
                let res = self.emit_three_way_cmp(lhs, rhs, is_signed);
                self.store_scalar(dest, res);
            }
            MirBinOp::Eq
            | MirBinOp::Ne
            | MirBinOp::Lt
            | MirBinOp::Le
            | MirBinOp::Gt
            | MirBinOp::Ge => {
                let res = if is_float {
                    let pred = match op {
                        MirBinOp::Eq => FCmpPred::Oeq,
                        MirBinOp::Ne => FCmpPred::Une,
                        MirBinOp::Lt => FCmpPred::Olt,
                        MirBinOp::Le => FCmpPred::Ole,
                        MirBinOp::Gt => FCmpPred::Ogt,
                        MirBinOp::Ge => FCmpPred::Oge,
                        _ => unreachable!(),
                    };
                    self.emit(SsaTypeTable::I1, Inst::FCmp { pred, lhs, rhs })
                } else {
                    let (a, b) = if lhs_ty == SsaTypeTable::PTR {
                        let u_ty = self.usize_ty();
                        (
                            self.emit(u_ty, Inst::PtrToInt { val: lhs, to: u_ty }),
                            self.emit(u_ty, Inst::PtrToInt { val: rhs, to: u_ty }),
                        )
                    } else {
                        (lhs, rhs)
                    };
                    let pred = match (op, is_signed) {
                        (MirBinOp::Eq, _) => ICmpPred::Eq,
                        (MirBinOp::Ne, _) => ICmpPred::Ne,
                        (MirBinOp::Lt, true) => ICmpPred::Slt,
                        (MirBinOp::Lt, false) => ICmpPred::Ult,
                        (MirBinOp::Le, true) => ICmpPred::Sle,
                        (MirBinOp::Le, false) => ICmpPred::Ule,
                        (MirBinOp::Gt, true) => ICmpPred::Sgt,
                        (MirBinOp::Gt, false) => ICmpPred::Ugt,
                        (MirBinOp::Ge, true) => ICmpPred::Sge,
                        (MirBinOp::Ge, false) => ICmpPred::Uge,
                        _ => unreachable!(),
                    };
                    self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred,
                            lhs: a,
                            rhs: b,
                        },
                    )
                };
                self.store_scalar(dest, res);
            }
            MirBinOp::Shl | MirBinOp::ShlUnchecked | MirBinOp::Shr | MirBinOp::ShrUnchecked => {
                let s = self.coerce_int(rhs, bits, false);
                let mask = self.const_int(lhs_ty, (bits - 1) as u128);
                let sm = self.emit(
                    lhs_ty,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: s,
                        rhs: mask,
                    },
                );
                let bop = match op {
                    MirBinOp::Shl | MirBinOp::ShlUnchecked => BinOp::Shl,
                    _ if is_signed => BinOp::AShr,
                    _ => BinOp::LShr,
                };
                let res = self.emit(
                    lhs_ty,
                    Inst::BinOp {
                        op: bop,
                        lhs,
                        rhs: sm,
                    },
                );
                self.store_scalar(dest, res);
            }
            _ => {
                let bop = match op {
                    MirBinOp::Add | MirBinOp::AddUnchecked => {
                        if is_float {
                            BinOp::FAdd
                        } else {
                            BinOp::Add
                        }
                    }
                    MirBinOp::Sub | MirBinOp::SubUnchecked => {
                        if is_float {
                            BinOp::FSub
                        } else {
                            BinOp::Sub
                        }
                    }
                    MirBinOp::Mul | MirBinOp::MulUnchecked => {
                        if is_float {
                            BinOp::FMul
                        } else {
                            BinOp::Mul
                        }
                    }
                    MirBinOp::Div => {
                        if is_float {
                            BinOp::FDiv
                        } else if is_signed {
                            BinOp::SDiv
                        } else {
                            BinOp::UDiv
                        }
                    }
                    MirBinOp::Rem => {
                        if is_float {
                            BinOp::FRem
                        } else if is_signed {
                            BinOp::SRem
                        } else {
                            BinOp::URem
                        }
                    }
                    MirBinOp::BitXor => BinOp::Xor,
                    MirBinOp::BitAnd => BinOp::And,
                    MirBinOp::BitOr => BinOp::Or,
                    _ => unreachable!(),
                };
                let res = self.emit(lhs_ty, Inst::BinOp { op: bop, lhs, rhs });
                self.store_scalar(dest, res);
            }
        }
    }

    pub fn emit_binop_with_overflow(
        &mut self,
        op: BinOp,
        lhs: ValueId,
        rhs: ValueId,
        bits: u16,
        is_signed: bool,
    ) -> (ValueId, ValueId) {
        let ty = int_type(&mut self.cx.module, bits);
        let res = self.emit(ty, Inst::BinOp { op, lhs, rhs });
        let zero = self.const_int(ty, 0);
        let ovf = match op {
            BinOp::Add if !is_signed => self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ult,
                    lhs: res,
                    rhs: lhs,
                },
            ),
            BinOp::Sub if !is_signed => self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ult,
                    lhs,
                    rhs,
                },
            ),
            BinOp::Add => {
                let x1 = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs,
                        rhs: res,
                    },
                );
                let x2 = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: rhs,
                        rhs: res,
                    },
                );
                let both = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: x1,
                        rhs: x2,
                    },
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: both,
                        rhs: zero,
                    },
                )
            }
            BinOp::Sub => {
                let x1 = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs,
                        rhs,
                    },
                );
                let x2 = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs,
                        rhs: res,
                    },
                );
                let both = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: x1,
                        rhs: x2,
                    },
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: both,
                        rhs: zero,
                    },
                )
            }
            BinOp::Mul => {
                if bits <= 64 {
                    let wide_bits = bits * 2;
                    let wide_ty = int_type(&mut self.cx.module, wide_bits);
                    let wl = self.coerce_int(lhs, wide_bits, is_signed);
                    let wr = self.coerce_int(rhs, wide_bits, is_signed);
                    let wp = self.emit(
                        wide_ty,
                        Inst::BinOp {
                            op: BinOp::Mul,
                            lhs: wl,
                            rhs: wr,
                        },
                    );
                    let rt = self.emit(ty, Inst::Trunc { val: wp, to: ty });
                    let rw = self.coerce_int(rt, wide_bits, is_signed);
                    self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: wp,
                            rhs: rw,
                        },
                    )
                } else {
                    let rhs_nz = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: rhs,
                            rhs: zero,
                        },
                    );
                    let div_bb = self.new_block("mul128_div");
                    let ok_bb = self.new_block("mul128_no_ovf");
                    let join_bb = self.new_block("mul128_join");
                    let ovf_slot = self.alloc_temp_bytes(1, 1);
                    let f_val = self.const_bool(false);
                    self.store_raw(ovf_slot, f_val, SsaTypeTable::I1, 1, false, None);
                    self.terminate(Term::CondBr {
                        cond: rhs_nz,
                        then_bb: div_bb,
                        else_bb: ok_bb,
                    });
                    self.cur_bb = div_bb;
                    let o = if is_signed {
                        let neg_one = self.const_int(ty, mask_int(bits, (-1i128) as u128));
                        let min_v = self.const_int(ty, 1u128 << (bits - 1));
                        let l_min = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Eq,
                                lhs,
                                rhs: min_v,
                            },
                        );
                        let r_neg1 = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Eq,
                                lhs: rhs,
                                rhs: neg_one,
                            },
                        );
                        let bad = self.emit(
                            SsaTypeTable::I1,
                            Inst::BinOp {
                                op: BinOp::And,
                                lhs: l_min,
                                rhs: r_neg1,
                            },
                        );
                        let safe_div_bb = self.new_block("mul128_sdiv");
                        let set_ovf_bb = self.new_block("mul128_sovf");
                        self.terminate(Term::CondBr {
                            cond: bad,
                            then_bb: set_ovf_bb,
                            else_bb: safe_div_bb,
                        });
                        self.cur_bb = set_ovf_bb;
                        let t_val = self.const_bool(true);
                        self.store_raw(ovf_slot, t_val, SsaTypeTable::I1, 1, false, None);
                        self.terminate(Term::Br(join_bb));
                        self.cur_bb = safe_div_bb;
                        let q = self.emit(
                            ty,
                            Inst::BinOp {
                                op: BinOp::SDiv,
                                lhs: res,
                                rhs,
                            },
                        );
                        self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Ne,
                                lhs: q,
                                rhs: lhs,
                            },
                        )
                    } else {
                        let q = self.emit(
                            ty,
                            Inst::BinOp {
                                op: BinOp::UDiv,
                                lhs: res,
                                rhs,
                            },
                        );
                        self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Ne,
                                lhs: q,
                                rhs: lhs,
                            },
                        )
                    };
                    self.store_raw(ovf_slot, o, SsaTypeTable::I1, 1, false, None);
                    self.terminate(Term::Br(join_bb));
                    self.cur_bb = ok_bb;
                    self.terminate(Term::Br(join_bb));
                    self.cur_bb = join_bb;
                    self.load_raw(ovf_slot, SsaTypeTable::I1, 1, false, None)
                }
            }
            _ => unreachable!(),
        };
        (res, ovf)
    }

    pub fn emit_three_way_cmp(&mut self, lhs: ValueId, rhs: ValueId, is_signed: bool) -> ValueId {
        let gt_pred = if is_signed {
            ICmpPred::Sgt
        } else {
            ICmpPred::Ugt
        };
        let lt_pred = if is_signed {
            ICmpPred::Slt
        } else {
            ICmpPred::Ult
        };
        let gt = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: gt_pred,
                lhs,
                rhs,
            },
        );
        let lt = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: lt_pred,
                lhs,
                rhs,
            },
        );
        let gt_i8 = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: gt,
                to: SsaTypeTable::I8,
            },
        );
        let lt_i8 = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: lt,
                to: SsaTypeTable::I8,
            },
        );
        self.emit(
            SsaTypeTable::I8,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: gt_i8,
                rhs: lt_i8,
            },
        )
    }

    fn lower_terminator(&mut self, term: &TerminatorKind<'tcx>, span: Span) {
        match term {
            TerminatorKind::Goto { target, .. } => {
                let bid = self.bb_map[target];
                self.terminate(Term::Br(bid));
            }
            TerminatorKind::SwitchInt { discr, targets, .. } => {
                let known_val = match discr {
                    Operand::RuntimeChecks(rc) => Some(u128::from(rc.value(self.cx.tcx.sess))),
                    Operand::Copy(p) | Operand::Move(p) if p.projection.is_empty() => {
                        self.const_bools.get(&p.local).map(|&b| u128::from(b))
                    }
                    Operand::Constant(c) => {
                        let layout = self.operand_layout(discr);
                        match self.eval_mir_const(c.const_, layout) {
                            ConstValue::Scalar(InterpScalar::Int(si)) => {
                                Some(si.to_bits(si.size()))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(kv) = known_val {
                    let target_bb = targets.target_for_value(kv);
                    let bid = self.bb_map[&target_bb];
                    self.terminate(Term::Br(bid));
                    return;
                }
                let val = self.eval_operand_scalar(discr);
                let ty = self.value_ty(val);
                let bits = self.cx.module.types().int_bits(ty).unwrap_or(64);
                let otherwise = self.bb_map[&targets.otherwise()];
                let mut cases = Vec::new();
                let mut seen = BTreeSet::new();
                for (cval, target) in targets.iter() {
                    let masked = mask_int(bits, cval);
                    if seen.insert(masked) {
                        cases.push((masked, self.bb_map[&target]));
                    }
                }
                if cases.is_empty() {
                    self.terminate(Term::Br(otherwise));
                } else if cases.len() == 1 {
                    let (cv, tbb) = cases[0];
                    let rhs = self.const_int(ty, cv);
                    let cond = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: val,
                            rhs,
                        },
                    );
                    self.terminate(Term::CondBr {
                        cond,
                        then_bb: tbb,
                        else_bb: otherwise,
                    });
                } else {
                    self.terminate(Term::Switch {
                        scrutinee: val,
                        default_bb: otherwise,
                        cases,
                    });
                }
            }
            TerminatorKind::Return => {
                self.emit_return();
            }
            TerminatorKind::Unreachable | TerminatorKind::UnwindResume => {
                self.terminate(Term::Unreachable);
            }
            TerminatorKind::UnwindTerminate(_) => {
                self.terminate_trap(TrapCode::ExplicitTrap);
            }
            TerminatorKind::Assert {
                cond,
                expected,
                msg,
                target,
                ..
            } => {
                let cv = self.eval_operand_scalar(cond);
                let c_i1 = self.coerce_to_i1(cv);
                let pass_bb = self.bb_map[target];
                let fail_bb = self.new_block("assert_fail");
                if *expected {
                    self.terminate(Term::CondBr {
                        cond: c_i1,
                        then_bb: pass_bb,
                        else_bb: fail_bb,
                    });
                } else {
                    self.terminate(Term::CondBr {
                        cond: c_i1,
                        then_bb: fail_bb,
                        else_bb: pass_bb,
                    });
                }
                self.cur_bb = fail_bb;
                self.emit_assert_panic(msg, span);
            }
            TerminatorKind::Drop { place, target, .. } => {
                let p = self.lower_place(place);
                if matches!(p.layout.ty.kind(), TyKind::Dynamic(..)) {
                    let vtable_ptr = p.meta.unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: dropping dyn trait `{}` without vtable metadata in `{}`",
                            p.layout.ty, self.instance
                        ))
                    });
                    let drop_fn = self.load_raw(
                        vtable_ptr,
                        SsaTypeTable::PTR,
                        self.cx.ptr_bytes as u32,
                        false,
                        None,
                    );
                    let sig_ty = fn_type(
                        &mut self.cx.module,
                        vec![SsaTypeTable::PTR],
                        SsaTypeTable::VOID,
                        false,
                    );
                    self.emit_void(Inst::CallIndirect {
                        callee: drop_fn,
                        sig: sig_ty,
                        args: vec![p.ptr],
                    });
                } else if p
                    .layout
                    .ty
                    .needs_drop(self.cx.tcx, TypingEnv::fully_monomorphized())
                {
                    let drop_inst = Instance::resolve_drop_glue(self.cx.tcx, p.layout.ty);
                    if !matches!(
                        drop_inst.def,
                        InstanceKind::Shim(ShimKind::DropGlue(_, None))
                    ) {
                        let fid = self.cx.get_or_declare_instance(drop_inst);
                        let mut args = vec![p.ptr];
                        if p.layout.is_unsized() {
                            if let Some(meta) = p.meta {
                                args.push(meta);
                            }
                        }
                        self.emit_void(Inst::Call { callee: fid, args });
                    }
                }
                let bid = self.bb_map[target];
                self.terminate(Term::Br(bid));
            }
            TerminatorKind::FalseEdge { real_target, .. }
            | TerminatorKind::FalseUnwind { real_target, .. } => {
                let bid = self.bb_map[real_target];
                self.terminate(Term::Br(bid));
            }
            TerminatorKind::Call {
                func,
                args,
                destination,
                target,
                ..
            } => {
                let dest_place = self.lower_place(destination);
                let raw_args: Vec<Operand<'tcx>> = args.iter().map(|s| s.node.clone()).collect();
                let returns = self.lower_call(func, &raw_args, dest_place);
                if returns {
                    if let Some(t) = target {
                        let bid = self.bb_map[t];
                        self.terminate(Term::Br(bid));
                    } else {
                        self.terminate(Term::Unreachable);
                    }
                }
            }
            TerminatorKind::TailCall { func, args, .. } => {
                let ret_place = self.locals[&Local::ZERO];
                let raw_args: Vec<Operand<'tcx>> = args.iter().map(|s| s.node.clone()).collect();
                if self.lower_call(func, &raw_args, ret_place) {
                    self.emit_return();
                }
            }
            TerminatorKind::InlineAsm { .. } => {
                self.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: InlineAsm terminator is not yet supported in `{}`",
                    self.instance
                ));
            }
            TerminatorKind::CoroutineDrop | TerminatorKind::Yield { .. } => {
                self.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: coroutine terminator is not supported in `{}`",
                    self.instance
                ));
            }
        }
    }

    fn emit_return(&mut self) {
        let ret_place = self.locals[&Local::ZERO];
        let plan = self.sig.ret_plan.clone();
        match plan {
            AbiArgPlan::Ignore => self.terminate(Term::Ret(None)),
            AbiArgPlan::Direct(ty) => {
                let v = self.load_scalar(ret_place, ty);
                self.terminate(Term::Ret(Some(v)));
            }
            AbiArgPlan::Pair(t1, t2) => {
                let st_ty = struct_type(&mut self.cx.module, vec![t1, t2], false);
                let off2 = pair_second_offset(ret_place.layout);
                let v1 = self.load_raw(ret_place.ptr, t1, ret_place.align, false, None);
                let p2 = self.gep_bytes(ret_place.ptr, off2);
                let v2 = self.load_raw(p2, t2, 1, false, None);
                let zero_agg = self.emit_zero_struct(st_ty);
                let s1 = self.emit(
                    st_ty,
                    Inst::InsertValue {
                        agg: zero_agg,
                        agg_ty: st_ty,
                        val: v1,
                        indices: vec![0],
                    },
                );
                let s2 = self.emit(
                    st_ty,
                    Inst::InsertValue {
                        agg: s1,
                        agg_ty: st_ty,
                        val: v2,
                        indices: vec![1],
                    },
                );
                self.terminate(Term::Ret(Some(s2)));
            }
            AbiArgPlan::Cast { fields, .. } => {
                if fields.len() == 1 {
                    let fty = fields[0];
                    let fbytes = self.ssa_type_bytes(fty);
                    let total = ret_place.layout.size.bytes();
                    let val = if total >= fbytes {
                        self.load_raw(ret_place.ptr, fty, 1, false, None)
                    } else {
                        let tmp = self.alloc_temp_bytes(fbytes, 8);
                        let zero_b = self.const_int(SsaTypeTable::I8, 0);
                        let zero_l = self.const_int(self.usize_ty(), fbytes as u128);
                        self.emit_void(Inst::Memset {
                            dst: tmp,
                            val: zero_b,
                            len: zero_l,
                            volatile: false,
                        });
                        if total > 0 {
                            let len = self.const_int(self.usize_ty(), total as u128);
                            self.emit_void(Inst::Memcpy {
                                dst: tmp,
                                src: ret_place.ptr,
                                len,
                                volatile: false,
                                allow_overlap: false,
                            });
                        }
                        self.load_raw(tmp, fty, 1, false, None)
                    };
                    self.terminate(Term::Ret(Some(val)));
                } else {
                    let st_ty = struct_type(&mut self.cx.module, fields.clone(), false);
                    let mut agg = self.emit_zero_struct(st_ty);
                    let mut off = 0u64;
                    for (i, fty) in fields.into_iter().enumerate() {
                        let p = self.gep_bytes(ret_place.ptr, off);
                        let fbytes = self.ssa_type_bytes(fty);
                        let fv = self.load_raw(p, fty, 1, false, None);
                        agg = self.emit(
                            st_ty,
                            Inst::InsertValue {
                                agg,
                                agg_ty: st_ty,
                                val: fv,
                                indices: vec![i as u32],
                            },
                        );
                        off += fbytes;
                    }
                    self.terminate(Term::Ret(Some(agg)));
                }
            }
            AbiArgPlan::IndirectPtr { .. } => {
                if let Some(sret) = self.sret_ptr {
                    let sz = ret_place.layout.size.bytes();
                    if sz > 0 && sret != ret_place.ptr {
                        let len = self.const_int(self.usize_ty(), sz as u128);
                        self.emit_void(Inst::Memcpy {
                            dst: sret,
                            src: ret_place.ptr,
                            len,
                            volatile: false,
                            allow_overlap: true,
                        });
                    }
                }
                self.terminate(Term::Ret(None));
            }
            AbiArgPlan::IndirectByVal { .. } => unreachable!(),
        }
    }

    fn emit_zero_struct(&mut self, st_ty: TypeId) -> ValueId {
        let size = self.ssa_type_bytes(st_ty).max(1);
        let tmp = self.alloc_temp_bytes(size, 8);
        let len = self.const_int(self.usize_ty(), size as u128);
        let z = self.const_int(SsaTypeTable::I8, 0);
        self.emit_void(Inst::Memset {
            dst: tmp,
            val: z,
            len,
            volatile: false,
        });
        self.emit(
            st_ty,
            Inst::Load {
                ptr: tmp,
                ty: st_ty,
                align: 1,
                volatile: false,
                atomic: None,
            },
        )
    }

    fn emit_assert_panic(&mut self, msg: &AssertKind<Operand<'tcx>>, span: Span) {
        let tcx = self.cx.tcx;
        let (lang_item, extra_ops): (LangItem, Vec<&Operand<'tcx>>) = match msg {
            AssertKind::BoundsCheck { len, index } => {
                (LangItem::PanicBoundsCheck, vec![index, len])
            }
            AssertKind::MisalignedPointerDereference { required, found } => (
                LangItem::PanicMisalignedPointerDereference,
                vec![required, found],
            ),
            AssertKind::NullPointerDereference => (LangItem::PanicNullPointerDereference, vec![]),
            AssertKind::NullReferenceConstructed => {
                (LangItem::PanicNullReferenceConstructed, vec![])
            }
            AssertKind::InvalidEnumConstruction(source) => {
                (LangItem::PanicInvalidEnumConstruction, vec![source])
            }
            _ => (msg.panic_function(), vec![]),
        };
        let Some(def_id) = tcx.lang_items().get(lang_item) else {
            self.terminate_trap(TrapCode::ExplicitTrap);
            return;
        };
        let Ok(Some(inst)) = Instance::try_resolve(
            tcx,
            TypingEnv::fully_monomorphized(),
            def_id,
            rustc_middle::ty::GenericArgs::empty(),
        ) else {
            self.terminate_trap(TrapCode::ExplicitTrap);
            return;
        };
        let Ok(fn_abi) = tcx.fn_abi_of_instance(
            TypingEnv::fully_monomorphized()
                .as_query_input((inst, rustc_middle::ty::List::empty())),
        ) else {
            self.terminate_trap(TrapCode::ExplicitTrap);
            return;
        };
        let allow_simd = self.cx.is_internal_simd_fn(inst);
        let sig = lower_fn_abi(tcx, &mut self.cx.module, fn_abi, allow_simd).unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported panic lang item ABI `{inst}`: {e}"
            ))
        });
        let mut arg_places: Vec<PlaceAddr<'tcx>> = extra_ops
            .into_iter()
            .map(|op| self.eval_operand_to_place(op))
            .collect();
        if inst.def.requires_caller_location(tcx) && arg_places.len() + 1 == sig.arg_plans.len() {
            let loc_ptr = self.caller_location_at(span);
            let loc_layout = self.layout_of(tcx.caller_location_ty());
            let loc_place = self.temp_place(loc_layout);
            self.store_scalar(loc_place, loc_ptr);
            arg_places.push(loc_place);
        }
        let never_dest = self.temp_place(self.layout_of(tcx.types.never));
        let fid = self.cx.get_or_declare_instance(inst);
        self.emit_abi_call(Some(fid), None, &sig, &arg_places, never_dest);
        self.terminate(Term::Unreachable);
    }

    pub fn call_fn_value_with_tuple(
        &mut self,
        fn_place: PlaceAddr<'tcx>,
        tup: PlaceAddr<'tcx>,
        dest: PlaceAddr<'tcx>,
    ) {
        let tcx = self.cx.tcx;
        let TyKind::FnDef(def_id, args) = fn_place.layout.ty.kind() else {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: const_eval_select non-FnDef `{}`",
                fn_place.layout.ty
            ));
        };
        let inst = Instance::expect_resolve(
            tcx,
            TypingEnv::fully_monomorphized(),
            def_id,
            tcx.instantiate_bound_regions_with_erased(args),
            self.body.span,
        );
        let TyKind::Tuple(elems) = tup.layout.ty.kind() else {
            tcx.dcx()
                .fatal("rustc_codegen_utiny: const_eval_select expected tuple arg");
        };
        let mut arg_places = Vec::new();
        for (i, elem_ty) in elems.iter().enumerate() {
            let off = tup.layout.fields.offset(i).bytes();
            let el = self.layout_of(elem_ty);
            arg_places.push(PlaceAddr {
                ptr: self.gep_bytes(tup.ptr, off),
                layout: el,
                align: is_valid_mem_align(el.align.bytes()),
                meta: None,
            });
        }
        let fn_abi = tcx
            .fn_abi_of_instance(
                TypingEnv::fully_monomorphized()
                    .as_query_input((inst, rustc_middle::ty::List::empty())),
            )
            .unwrap_or_else(|e| {
                tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: const_eval_select fn_abi failed for `{inst}`: {e:?}"
                ))
            });
        let allow_simd = self.cx.is_internal_simd_fn(inst);
        let sig = lower_fn_abi(tcx, &mut self.cx.module, fn_abi, allow_simd).unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: const_eval_select unsupported call ABI for `{inst}`: {e}"
            ))
        });
        let fid = self.cx.get_or_declare_instance(inst);
        self.emit_abi_call(Some(fid), None, &sig, &arg_places, dest);
    }

    fn lower_call(
        &mut self,
        func: &Operand<'tcx>,
        args: &[Operand<'tcx>],
        dest: PlaceAddr<'tcx>,
    ) -> bool {
        let tcx = self.cx.tcx;
        let fn_ty = func.ty(self.body, tcx);
        let fn_ty = self.instance.instantiate_mir_and_normalize_erasing_regions(
            tcx,
            TypingEnv::fully_monomorphized(),
            rustc_middle::ty::EarlyBinder::bind(tcx, fn_ty),
        );

        let mut direct_inst = None;
        let mut vtable_slot = None;
        if let TyKind::FnDef(def_id, generic_args) = fn_ty.kind() {
            let inst = Instance::expect_resolve(
                tcx,
                TypingEnv::fully_monomorphized(),
                def_id,
                tcx.instantiate_bound_regions_with_erased(generic_args),
                self.body.span,
            );
            match inst.def {
                InstanceKind::Intrinsic(_) => {
                    let name = tcx.item_name(inst.def_id());
                    return lower_intrinsic(self, inst, name.as_str(), inst.args, args, dest);
                }
                InstanceKind::Virtual(_, idx) => {
                    vtable_slot = Some((inst, idx));
                }
                InstanceKind::Shim(ShimKind::DropGlue(_, None)) => {
                    return true;
                }
                InstanceKind::Shim(ShimKind::DropGlue(_, Some(dty)))
                    if !dty.needs_drop(tcx, TypingEnv::fully_monomorphized()) =>
                {
                    return true;
                }
                _ => {
                    direct_inst = Some(inst);
                }
            }
        }

        let (is_rust_call, c_variadic, sig_inputs_len) = match fn_ty.kind() {
            TyKind::FnPtr(sig_tys, hdr) => {
                let sig = tcx.instantiate_bound_regions_with_erased(sig_tys);
                (
                    hdr.abi() == rustc_abi::ExternAbi::RustCall,
                    hdr.c_variadic(),
                    sig.inputs().len(),
                )
            }
            TyKind::FnDef(def_id, _) => {
                let sig = tcx.fn_sig(def_id).instantiate_identity().skip_binder();
                (
                    sig.abi() == rustc_abi::ExternAbi::RustCall,
                    sig.c_variadic(),
                    sig.inputs().len(),
                )
            }
            _ => (false, false, args.len()),
        };

        let extra_args_ty = if c_variadic && args.len() > sig_inputs_len {
            let extras: Vec<_> = args[sig_inputs_len..]
                .iter()
                .map(|a| self.operand_layout(a).ty)
                .collect();
            tcx.mk_type_list(&extras)
        } else {
            rustc_middle::ty::List::empty()
        };

        let fn_abi = if let Some(inst) = direct_inst {
            tcx.fn_abi_of_instance(
                TypingEnv::fully_monomorphized().as_query_input((inst, extra_args_ty)),
            )
        } else if let Some((inst, _)) = vtable_slot {
            tcx.fn_abi_of_instance(
                TypingEnv::fully_monomorphized().as_query_input((inst, extra_args_ty)),
            )
        } else if let TyKind::FnPtr(sig_tys, hdr) = fn_ty.kind() {
            tcx.fn_abi_of_fn_ptr(
                TypingEnv::fully_monomorphized().as_query_input((sig_tys.with(hdr), extra_args_ty)),
            )
        } else {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported callee type `{fn_ty}` in `{}`",
                self.instance
            ));
        }
        .unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: fn_abi failed for `{fn_ty}`: {e:?}"
            ))
        });

        let allow_simd = direct_inst.is_some_and(|inst| self.cx.is_internal_simd_fn(inst));
        let sig = lower_fn_abi(tcx, &mut self.cx.module, fn_abi, allow_simd).unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported call ABI for `{fn_ty}`: {e}"
            ))
        });

        let is_indirect = direct_inst.is_none();
        let target = crate::types::target_spec_from_sess(tcx.sess);
        for (arg_idx, plan) in sig.arg_plans.iter().enumerate() {
            if !is_indirect && !(c_variadic && arg_idx >= sig_inputs_len) {
                continue;
            }
            if let AbiArgPlan::IndirectByVal { agg_ty, align, .. } = plan {
                let natural_align = self
                    .cx
                    .module
                    .types()
                    .align_of(&target, *agg_ty)
                    .unwrap_or(1);
                if u64::from(*align) > natural_align {
                    tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: over-aligned byval argument (align {align}) is unsupported in indirect or variadic calls"
                    ));
                }
            }
        }

        let mut arg_places: Vec<PlaceAddr<'tcx>> = Vec::with_capacity(sig.arg_plans.len());
        if is_rust_call {
            if let Some((tup_op, first)) = args.split_last() {
                for a in first {
                    arg_places.push(self.eval_operand_to_place(a));
                }
                let tup = self.eval_operand_to_place(tup_op);
                if let TyKind::Tuple(elems) = tup.layout.ty.kind() {
                    for (fi, fty) in elems.iter().enumerate() {
                        let off = tup.layout.fields.offset(fi).bytes();
                        let fl = self.layout_of(fty);
                        arg_places.push(PlaceAddr {
                            ptr: self.gep_bytes(tup.ptr, off),
                            layout: fl,
                            align: is_valid_mem_align(fl.align.bytes()).min(tup.align),
                            meta: None,
                        });
                    }
                } else {
                    arg_places.push(tup);
                }
            }
        } else {
            for a in args {
                arg_places.push(self.eval_operand_to_place(a));
            }
        }

        let callee_needs_loc = direct_inst
            .or(vtable_slot.map(|(i, _)| i))
            .is_some_and(|i| i.def.requires_caller_location(tcx));
        if callee_needs_loc && arg_places.len() + 1 == sig.arg_plans.len() {
            let loc_ptr = self.caller_location();
            let loc_layout = self.layout_of(tcx.caller_location_ty());
            let loc_place = self.temp_place(loc_layout);
            self.store_scalar(loc_place, loc_ptr);
            arg_places.push(loc_place);
        }

        if let Some(inst) = direct_inst {
            let fid = self.cx.get_or_declare_instance(inst);
            self.emit_abi_call(Some(fid), None, &sig, &arg_places, dest);
        } else if let Some((_, slot_idx)) = vtable_slot {
            let (self_data, vtable_ptr) = self.load_fat_ptr(arg_places[0]);
            let fn_ptr_slot = self.gep_bytes(vtable_ptr, (slot_idx as u64) * self.cx.ptr_bytes);
            let callee_ptr = self.load_raw(
                fn_ptr_slot,
                SsaTypeTable::PTR,
                self.cx.ptr_bytes as u32,
                false,
                None,
            );
            let mut virt_args = arg_places;
            let self_data_slot = self.alloc_temp_bytes(self.cx.ptr_bytes, self.cx.ptr_bytes as u32);
            self.store_raw(
                self_data_slot,
                self_data,
                SsaTypeTable::PTR,
                self.cx.ptr_bytes as u32,
                false,
                None,
            );
            virt_args[0] = PlaceAddr {
                ptr: self_data_slot,
                layout: self.layout_of(tcx.types.unit),
                align: self.cx.ptr_bytes as u32,
                meta: None,
            };
            let mut virt_sig = sig;
            let was_pair = matches!(virt_sig.arg_plans[0], AbiArgPlan::Pair(..));
            virt_sig.arg_plans[0] = AbiArgPlan::Direct(SsaTypeTable::PTR);
            let sret_off = usize::from(virt_sig.has_sret);
            if let Some(first) = virt_sig.param_tys.get_mut(sret_off) {
                *first = SsaTypeTable::PTR;
            }
            if was_pair && virt_sig.param_tys.len() > sret_off + 1 {
                virt_sig.param_tys.remove(sret_off + 1);
            }
            self.emit_abi_call_with_virtual_self(
                callee_ptr, &virt_sig, self_data, &virt_args, dest,
            );
        } else {
            let callee_ptr = self.eval_operand_scalar(func);
            self.emit_abi_call(None, Some(callee_ptr), &sig, &arg_places, dest);
        }
        true
    }

    fn emit_abi_call_with_virtual_self(
        &mut self,
        callee_ptr: ValueId,
        sig: &LoweredFnSig,
        self_data: ValueId,
        arg_places: &[PlaceAddr<'tcx>],
        dest: PlaceAddr<'tcx>,
    ) {
        let mut call_args = Vec::new();
        if sig.has_sret {
            call_args.push(dest.ptr);
        }
        call_args.push(self_data);
        for (i, plan) in sig.arg_plans.iter().enumerate().skip(1) {
            self.push_abi_call_arg(plan, arg_places[i], &mut call_args);
        }
        self.finish_call_emit(None, Some(callee_ptr), sig, call_args, dest);
    }

    fn emit_abi_call(
        &mut self,
        callee_fid: Option<FuncId>,
        callee_ptr: Option<ValueId>,
        sig: &LoweredFnSig,
        arg_places: &[PlaceAddr<'tcx>],
        dest: PlaceAddr<'tcx>,
    ) {
        let mut call_args = Vec::new();
        if sig.has_sret {
            call_args.push(dest.ptr);
        }
        if arg_places.len() != sig.arg_plans.len() {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: arg count mismatch in `{}` callee={} plans={} args={}",
                self.instance,
                callee_fid
                    .and_then(|f| self.cx.module.functions().get(f.0))
                    .map(|f| f.name.as_str())
                    .unwrap_or("<indirect>"),
                sig.arg_plans.len(),
                arg_places.len()
            ));
        }
        for (i, plan) in sig.arg_plans.iter().enumerate() {
            self.push_abi_call_arg(plan, arg_places[i], &mut call_args);
        }
        self.finish_call_emit(callee_fid, callee_ptr, sig, call_args, dest);
    }

    fn push_abi_call_arg(
        &mut self,
        plan: &AbiArgPlan,
        place: PlaceAddr<'tcx>,
        out: &mut Vec<ValueId>,
    ) {
        match plan {
            AbiArgPlan::Ignore => {}
            AbiArgPlan::Direct(ty) => {
                let v = self.load_scalar(place, *ty);
                out.push(v);
            }
            AbiArgPlan::Pair(t1, t2) => {
                let off2 = pair_second_offset(place.layout);
                let v1 = self.load_raw(place.ptr, *t1, place.align, false, None);
                let p2 = self.gep_bytes(place.ptr, off2);
                let v2 = self.load_raw(p2, *t2, 1, false, None);
                out.push(v1);
                out.push(v2);
            }
            AbiArgPlan::Cast {
                fields,
                pad_i32_count,
            } => {
                for _ in 0..*pad_i32_count {
                    out.push(self.const_int(SsaTypeTable::I32, 0));
                }
                let mut off = 0u64;
                let total = place.layout.size.bytes();
                for &fty in fields {
                    let fbytes = self.ssa_type_bytes(fty);
                    let chunk_ptr = self.gep_bytes(place.ptr, off);
                    let v = if off + fbytes <= total {
                        self.load_raw(chunk_ptr, fty, 1, false, None)
                    } else {
                        let tmp = self.alloc_temp_bytes(fbytes, 8);
                        let zval = self.const_int(SsaTypeTable::I8, 0);
                        let zlen = self.const_int(self.usize_ty(), fbytes as u128);
                        self.emit_void(Inst::Memset {
                            dst: tmp,
                            val: zval,
                            len: zlen,
                            volatile: false,
                        });
                        let rem = total.saturating_sub(off);
                        if rem > 0 {
                            let len = self.const_int(self.usize_ty(), rem as u128);
                            self.emit_void(Inst::Memcpy {
                                dst: tmp,
                                src: chunk_ptr,
                                len,
                                volatile: false,
                                allow_overlap: false,
                            });
                        }
                        self.load_raw(tmp, fty, 1, false, None)
                    };
                    out.push(v);
                    off += fbytes;
                }
            }
            AbiArgPlan::IndirectPtr { has_meta, .. } => {
                let copy = self.temp_place(place.layout);
                self.copy_place(copy, place);
                out.push(copy.ptr);
                if *has_meta {
                    if let Some(m) = place.meta {
                        out.push(m);
                    }
                }
            }
            AbiArgPlan::IndirectByVal {
                agg_ty,
                size,
                align,
            } => {
                let tmp = self.emit_in(
                    self.entry_bb,
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: *agg_ty,
                        align: is_valid_mem_align(u64::from(*align)),
                        count: None,
                    },
                );
                if *size > 0 {
                    let len = self.const_int(self.usize_ty(), *size as u128);
                    self.emit_void(Inst::Memcpy {
                        dst: tmp,
                        src: place.ptr,
                        len,
                        volatile: false,
                        allow_overlap: false,
                    });
                }
                let val = self.emit(
                    *agg_ty,
                    Inst::Load {
                        ptr: tmp,
                        ty: *agg_ty,
                        align: is_valid_mem_align(u64::from(*align)),
                        volatile: false,
                        atomic: None,
                    },
                );
                out.push(val);
            }
        }
    }

    fn finish_call_emit(
        &mut self,
        callee_fid: Option<FuncId>,
        callee_ptr: Option<ValueId>,
        sig: &LoweredFnSig,
        call_args: Vec<ValueId>,
        dest: PlaceAddr<'tcx>,
    ) {
        let ret_ty = sig.ret_ty;
        let res = if let Some(fid) = callee_fid {
            self.emit(
                ret_ty,
                Inst::Call {
                    callee: fid,
                    args: call_args,
                },
            )
        } else {
            let fn_sig_ty = fn_type(
                &mut self.cx.module,
                sig.param_tys.clone(),
                ret_ty,
                sig.variadic,
            );
            self.emit(
                ret_ty,
                Inst::CallIndirect {
                    callee: callee_ptr.expect("callee ptr"),
                    sig: fn_sig_ty,
                    args: call_args,
                },
            )
        };
        match &sig.ret_plan {
            AbiArgPlan::Ignore
            | AbiArgPlan::IndirectPtr { .. }
            | AbiArgPlan::IndirectByVal { .. } => {}
            AbiArgPlan::Direct(_) => self.store_scalar(dest, res),
            AbiArgPlan::Pair(t1, t2) => {
                let v1 = self.emit(
                    *t1,
                    Inst::ExtractValue {
                        agg: res,
                        agg_ty: ret_ty,
                        indices: vec![0],
                    },
                );
                let v2 = self.emit(
                    *t2,
                    Inst::ExtractValue {
                        agg: res,
                        agg_ty: ret_ty,
                        indices: vec![1],
                    },
                );
                self.store_pair(dest, v1, *t1, v2, *t2);
            }
            AbiArgPlan::Cast { fields, .. } => {
                if fields.len() == 1 {
                    let fty = fields[0];
                    let fbytes = self.ssa_type_bytes(fty);
                    let total = dest.layout.size.bytes();
                    if total >= fbytes {
                        self.store_raw(dest.ptr, res, fty, 1, false, None);
                    } else if total > 0 {
                        let tmp = self.alloc_temp_bytes(fbytes, 8);
                        self.store_raw(tmp, res, fty, 1, false, None);
                        let len = self.const_int(self.usize_ty(), total as u128);
                        self.emit_void(Inst::Memcpy {
                            dst: dest.ptr,
                            src: tmp,
                            len,
                            volatile: false,
                            allow_overlap: false,
                        });
                    }
                } else {
                    let mut off = 0u64;
                    let total = dest.layout.size.bytes();
                    for (i, &fty) in fields.iter().enumerate() {
                        let fv = self.emit(
                            fty,
                            Inst::ExtractValue {
                                agg: res,
                                agg_ty: ret_ty,
                                indices: vec![i as u32],
                            },
                        );
                        let fbytes = self.ssa_type_bytes(fty);
                        let p = self.gep_bytes(dest.ptr, off);
                        if off + fbytes <= total {
                            self.store_raw(p, fv, fty, 1, false, None);
                        } else {
                            let rem = total.saturating_sub(off);
                            if rem > 0 {
                                let tmp = self.alloc_temp_bytes(fbytes, 8);
                                self.store_raw(tmp, fv, fty, 1, false, None);
                                let len = self.const_int(self.usize_ty(), rem as u128);
                                self.emit_void(Inst::Memcpy {
                                    dst: p,
                                    src: tmp,
                                    len,
                                    volatile: false,
                                    allow_overlap: false,
                                });
                            }
                        }
                        off += fbytes;
                    }
                }
            }
        }
    }
}

fn find_unsize_tails<'tcx>(
    tcx: rustc_middle::ty::TyCtxt<'tcx>,
    src: Ty<'tcx>,
    dst: Ty<'tcx>,
) -> Option<(Ty<'tcx>, Ty<'tcx>)> {
    match (src.kind(), dst.kind()) {
        (TyKind::Adt(s_def, s_args), TyKind::Adt(d_def, d_args)) if s_def == d_def => {
            let var = s_def.non_enum_variant();
            let last = var.fields.iter().last()?;
            let s_f = tcx
                .normalize_erasing_regions(TypingEnv::fully_monomorphized(), last.ty(tcx, s_args));
            let d_f = tcx
                .normalize_erasing_regions(TypingEnv::fully_monomorphized(), last.ty(tcx, d_args));
            if s_f == d_f {
                None
            } else {
                find_unsize_tails(tcx, s_f, d_f).or(Some((s_f, d_f)))
            }
        }
        (TyKind::Tuple(s_elems), TyKind::Tuple(d_elems)) if s_elems.len() == d_elems.len() => {
            let s_f = *s_elems.last()?;
            let d_f = *d_elems.last()?;
            find_unsize_tails(tcx, s_f, d_f).or(Some((s_f, d_f)))
        }
        _ => Some((src, dst)),
    }
}

fn place_elem_ty_after_subslice<'tcx>(
    tcx: rustc_middle::ty::TyCtxt<'tcx>,
    parent_ty: Ty<'tcx>,
    from: u64,
    to: u64,
    from_end: bool,
) -> Ty<'tcx> {
    match parent_ty.kind() {
        TyKind::Array(elem, len) if from_end => {
            let total = len.try_to_target_usize(tcx).unwrap_or(0);
            Ty::new_array(tcx, elem, total.saturating_sub(from + to))
        }
        TyKind::Array(elem, _) => Ty::new_array(tcx, elem, to.saturating_sub(from)),
        TyKind::Slice(elem) => Ty::new_slice(tcx, elem),
        _ => parent_ty,
    }
}
