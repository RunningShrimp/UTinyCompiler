use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Builds a derived PartialOrd comparison fn returning i32 (-1/0/1), comparing
    /// struct fields in declaration order (lexicographic, like `derive(PartialOrd)`).
    pub(super) fn build_cmp_fn(&mut self, ty: &Ty) -> usize {
        let ty_id = self.ty_id(ty);
        let i32_ty = self.cx.table.i32_id();
        let mut blocks: Vec<BlockIrV2> = Vec::new();
        let mut field_tests: Vec<(usize, TypeId)> = Vec::new();
        if let Ty::Struct { id, args } = ty {
            let sdef = &self.prog.structs[*id];
            let subst = super::super::types::make_subst(&sdef.type_params, args);
            for (i, f) in sdef.fields.iter().enumerate() {
                let fty = f.ty.subst(&subst);
                field_tests.push((i, self.ty_id(&fty)));
            }
        }
        // Structure: chain of per-field comparisons.
        let n = field_tests.len().max(1);
        let ret_m1 = n * 3;
        let ret_1 = n * 3 + 1;
        let ret_0 = n * 3 + 2;
        for (i, (fi, fid)) in field_tests.iter().enumerate() {
            let base = i * 3;
            // block base: eq test on field fi
            let lt_b = base + 1;
            let gt_b = base + 2;
            let next = if i + 1 < field_tests.len() {
                base + 3
            } else {
                ret_0
            };
            blocks.push(BlockIrV2 {
                instructions: vec![
                    Inst::LoadLocal(0),
                    Inst::ProjectField {
                        ty: ty_id,
                        field_idx: *fi,
                    },
                    Inst::LoadLocal(1),
                    Inst::ProjectField {
                        ty: ty_id,
                        field_idx: *fi,
                    },
                    Inst::CompareAt {
                        ty: *fid,
                        op: CompareOpV2::Lt,
                        source: dummy_span(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: ret_m1,
                    if_false: lt_b,
                },
            });
            blocks.push(BlockIrV2 {
                instructions: vec![
                    Inst::LoadLocal(0),
                    Inst::ProjectField {
                        ty: ty_id,
                        field_idx: *fi,
                    },
                    Inst::LoadLocal(1),
                    Inst::ProjectField {
                        ty: ty_id,
                        field_idx: *fi,
                    },
                    Inst::CompareAt {
                        ty: *fid,
                        op: CompareOpV2::Gt,
                        source: dummy_span(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: ret_1,
                    if_false: next,
                },
            });
            blocks.push(BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Jump { target: next },
            });
            let _ = gt_b;
        }
        blocks.push(BlockIrV2 {
            instructions: vec![Inst::ConstInt {
                ty: i32_ty,
                bits: (-1_i64) as u64,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        });
        blocks.push(BlockIrV2 {
            instructions: vec![Inst::ConstInt {
                ty: i32_ty,
                bits: 1,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        });
        blocks.push(BlockIrV2 {
            instructions: vec![Inst::ConstInt {
                ty: i32_ty,
                bits: 0,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        });
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: format!("__cmp_{}", ty_id.0),
            params: vec![ty_id, ty_id],
            results: vec![i32_ty],
            entry: 0,
            blocks,
        });
        idx
    }
}

/// Format string piece.
pub(super) enum FormatPiece {
    Lit(String),
    Arg { index: usize, debug: bool },
}

impl IterBuilder {
    /// Loads an env field VALUE: `LoadLocal(0); LoadPtrAt(env); ProjectField(i)`.
    pub(super) fn load_env_field(&mut self, env_ptr_ty: TypeId, env_ty: TypeId, idx: usize) {
        self.emit(Inst::LoadLocal(0));
        self.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        self.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: idx,
        });
    }

    /// Stores the stack-top value into an env field with correct `[ptr, value]` order.
    pub(super) fn store_env_field(
        &mut self,
        fl: &mut FnLower,
        env_ptr_ty: TypeId,
        env_ty: TypeId,
        field_idx: usize,
        field_ty: TypeId,
        out_ptr_ty: TypeId,
    ) {
        let tmp = self.new_raw_local(fl, field_ty);
        self.emit(Inst::StoreLocal(tmp));
        self.emit(Inst::LoadLocal(0));
        self.field_ptr(env_ptr_ty, env_ty, field_idx, out_ptr_ty);
        self.emit(Inst::LoadLocal(tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: out_ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
    }

    /// Declares a raw local slot inside the iterator next fn.
    pub(super) fn new_raw_local(&mut self, _fl: &mut FnLower, ty: TypeId) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.emit(Inst::Local(slot, ty));
        slot
    }
}

pub(super) struct IterBuilder {
    env_ptr_ty: TypeId,
    result_ty: TypeId,
    blocks: Vec<BlockIrV2>,
    cur: usize,
    next_slot: usize,
}

impl IterBuilder {
    pub(super) fn new(env_ptr_ty: TypeId, result_ty: TypeId) -> Self {
        Self {
            env_ptr_ty,
            result_ty,
            blocks: vec![BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }],
            cur: 0,
            next_slot: 1,
        }
    }

    pub(super) fn emit(&mut self, inst: Inst) {
        self.blocks[self.cur].instructions.push(inst);
    }

    pub(super) fn new_block(&mut self) -> usize {
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        self.blocks.len() - 1
    }

    pub(super) fn set_block(&mut self, b: usize) {
        self.cur = b;
    }

    pub(super) fn branch(&mut self, t: usize, f: usize) {
        self.blocks[self.cur].terminator = TerminatorV2::Branch {
            if_true: t,
            if_false: f,
        };
    }

    pub(super) fn jump(&mut self, target: usize) {
        self.blocks[self.cur].terminator = TerminatorV2::Jump { target };
    }

    pub(super) fn ret(&mut self, count: usize) {
        self.blocks[self.cur].terminator = TerminatorV2::Return { count };
    }

    /// Emits `FieldPtr` on the env pointer in local 0.
    pub(super) fn field_ptr(
        &mut self,
        env_ptr_ty: TypeId,
        env_ty: TypeId,
        field_idx: usize,
        out_ptr_ty: TypeId,
    ) {
        let _ = env_ptr_ty;
        self.emit(Inst::FieldPtr {
            ptr_ty: self.env_ptr_ty,
            field_idx,
            out_ptr_ty,
        });
        let _ = env_ty;
    }

    pub(super) fn finish(self, fl: &mut FnLower, name: String) -> usize {
        let idx = fl.cx.fns.len();
        fl.cx.fns.push(FunctionIrV2 {
            name,
            params: vec![self.env_ptr_ty],
            results: vec![self.result_ty],
            entry: 0,
            blocks: self.blocks,
        });
        idx
    }
}

pub(super) fn is_place_expr(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Path { .. }
            | ExprKind::Field { .. }
            | ExprKind::TupleIndex { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref,
                ..
            }
    )
}

pub(super) fn peel_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::Ref { inner, .. } => (**inner).clone(),
        other => other.clone(),
    }
}

/// True when stripping `&`/`Box` layers reaches a `dyn Trait` type.
pub(super) fn peels_to_dyn(ty: &Ty) -> bool {
    match ty {
        Ty::DynTrait { .. } => true,
        Ty::Ref { inner, .. } | Ty::Box(inner) => peels_to_dyn(inner),
        _ => false,
    }
}
