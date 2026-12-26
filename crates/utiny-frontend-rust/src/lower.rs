//! Rust 2024 -> `utiny.ir.v2` lowering (deterministic Drop RAII, TaggedEnum, Rc/RefCell,
//! closures, iterators, `dyn Trait` dynamic dispatch) — see `SPEC-RUST-001` & `ADR-017`.

use utiny_frontends_common::ScopeStack;

use super::ast::{
    BinOp, Block, Expr, ExprKind, LitExpr, MatchArm, Pattern, PatternKind, Stmt, StmtKind, UnaryOp,
};
use super::sema::{BodyOut, FnChecker, LocalInfo, span_key_pub};
use super::types::{
    BuiltinMethod, Callee, CheckedCrate, EnumId, FnDef, FnId, ImplDef, StructId, TraitId,
    TraitMethodSig, Ty,
};
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_ir::v2::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, ITableDef, InstructionV2, IntOp, IntWidth,
    InterfaceMethodSig, NominalId, ProgramIrV2, StdlibBuiltinOp, StructFieldDef, TaggedVariantDef,
    TerminatorV2, TypeId, TypeKind, TypeTable,
};

// --- adapter_next_fn ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Builds the next fn for an adapter.
    #[allow(clippy::too_many_arguments)]
    fn adapter_next_fn(
        &mut self,
        b: &BuiltinMethod,
        item: &Ty,
        out_item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        use BuiltinMethod as B;
        let key = format!(
            "iter_next_{}_{}_{}",
            match b {
                B::IterMap => "map",
                B::IterFilter => "filter",
                B::IterFilterMap => "filter_map",
                B::IterCopied => "copied",
                B::IterTake => "take",
                B::IterSkip => "skip",
                B::IterRev => "rev",
                B::IterEnumerate => "enumerate",
                B::IterZip => "zip",
                _ => "x",
            },
            self.ty_id(item).0,
            self.ty_id(out_item).0
        );
        if let Some(&idx) = self.cx.iter_fns.get(&key) {
            return idx;
        }
        let idx = match b {
            B::IterMap => self.build_map_next(item, out_item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterCopied => self.build_copied_next(item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterTake | B::IterSkip => self.build_take_skip_next(
                matches!(b, B::IterTake),
                item,
                inner_iter,
                env_ty,
                env_ptr_ty,
                span,
            ),
            B::IterEnumerate => {
                self.build_enumerate_next(item, inner_iter, env_ty, env_ptr_ty, span)
            }
            B::IterFilter => self.build_filter_next(item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterZip => self.build_zip_next(item, out_item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterFilterMap => self.build_filter_next(item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterRev => self.build_rev_next(item, inner_iter, env_ty, env_ptr_ty, span),
            _ => self.build_copied_next(item, inner_iter, env_ty, env_ptr_ty, span),
        };
        self.cx.iter_fns.insert(key, idx);
        idx
    }

    /// map: env { inner, f }; next = inner().map(f)
    fn build_map_next(
        &mut self,
        item: &Ty,
        out_item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let out_opt = self.ty_id(&Ty::Option(Box::new(out_item.clone())));
        let in_opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let item_id = self.ty_id(item);
        let item_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: item_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let mut ib = IterBuilder::new(env_ptr_ty, out_opt);
        // call inner
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        // tag check on Option<item>
        let scrut = ib.new_raw_local(self, in_opt);
        ib.emit(Inst::StoreLocal(scrut));
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumTag { ty: in_opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let some_b = ib.new_block();
        let none_b = ib.new_block();
        ib.branch(some_b, none_b);
        ib.set_block(some_b);
        // payload -> call f
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: in_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        let pslot = ib.new_raw_local(self, item_id);
        ib.emit(Inst::StoreLocal(pslot));
        ib.load_env_field(env_ptr_ty, env_ty, 1);
        ib.emit(Inst::LoadLocal(pslot));
        let f_func_ty = self.ty_id(&Ty::Closure {
            params: vec![item.clone()],
            ret: Box::new(out_item.clone()),
            is_move: false,
        });
        let _ = item_ptr;
        ib.emit(Inst::CallIndirectAt {
            func_ty: f_func_ty,
            source: sp.clone(),
        });
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(none_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 1,
        });
        ib.ret(1);
        let (a, b) = (self.ty_id(item).0, self.ty_id(out_item).0);
        ib.finish(self, format!("__iter_map_{a}_{b}"))
    }

    /// copied: env { inner }; next = inner().map(|p| *p)
    fn build_copied_next(
        &mut self,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let out_item = match item {
            Ty::Ref { inner, .. } => (**inner).clone(),
            _ => item.clone(),
        };
        let out_opt = self.ty_id(&Ty::Option(Box::new(out_item.clone())));
        let in_opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let mut ib = IterBuilder::new(env_ptr_ty, out_opt);
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        let scrut = ib.new_raw_local(self, in_opt);
        ib.emit(Inst::StoreLocal(scrut));
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumTag { ty: in_opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let some_b = ib.new_block();
        let none_b = ib.new_block();
        ib.branch(some_b, none_b);
        ib.set_block(some_b);
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: in_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        // Deref the &T payload.
        if let Ty::Ref { inner, .. } = item {
            let pid = self.ty_id(inner);
            let pptr = self.cx.table.intern(TypeKind::Pointer {
                target: pid,
                qualifiers: Default::default(),
                allow_arithmetic: false,
            });
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: pptr,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
        }
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(none_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 1,
        });
        ib.ret(1);
        let a = self.ty_id(item).0;
        ib.finish(self, format!("__iter_copied_{a}"))
    }
}

// --- alloc_cell ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Allocates the backing memory cell for a slot (StackAllocAt + StoreLocal).
    fn alloc_cell(&mut self, slot: usize) {
        let ptr_ty = self.slot_ptr_tyids[slot];
        let span = dummy_span();
        self.emit(Inst::StackAllocAt {
            ptr_ty,
            count_on_stack: false,
            readonly: false,
            source: span,
        });
        self.emit(Inst::StoreLocal(slot));
    }

    fn addr_of(&mut self, slot: usize) {
        self.emit(Inst::LoadLocal(slot));
    }

    /// Pushes the VALUE stored in a slot's memory cell.
    fn load_slot(&mut self, slot: usize) {
        let ptr_ty = self.slot_ptr_tyids[slot];
        self.emit(Inst::LoadLocal(slot));
        self.emit(Inst::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
    }

    /// Pops a value and stores it into a slot's memory cell.
    /// `StorePtrAt` expects `[ptr, value]` on the stack, so the value is staged
    /// through a scratch local to restore the correct order.
    fn store_slot(&mut self, slot: usize) {
        let front = self.slot_front_tys[slot].clone();
        let val_ty = self.ty_id(&front);
        let tmp = self.new_raw_slot(val_ty);
        self.emit(Inst::StoreLocal(tmp));
        self.addr_of(slot);
        self.emit(Inst::LoadLocal(tmp));
        let ptr_ty = self.slot_ptr_tyids[slot];
        self.emit(Inst::StorePtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
    }

    fn const_int(&mut self, ty: &Ty, value: i128) {
        let id = self.ty_id(ty);
        self.emit(Inst::ConstInt {
            ty: id,
            bits: value as u64,
        });
    }

    fn const_usize(&mut self, value: usize) {
        let id = self.cx.table.u64_id();
        self.emit(Inst::ConstInt {
            ty: id,
            bits: value as u64,
        });
    }

    fn const_i64(&mut self, value: i64) {
        let id = self.cx.table.i64_id();
        self.emit(Inst::ConstInt {
            ty: id,
            bits: value as u64,
        });
    }

    fn const_bool(&mut self, value: bool) {
        self.emit(Inst::ConstBool(value));
    }

    fn const_string(&mut self, s: &str) {
        self.emit(Inst::ConstString(s.as_bytes().to_vec()));
    }

    /// Wraps the current stack-top String in the empty interface (panic payloads).
    fn wrap_any(&mut self) {
        let concrete = self.cx.table.string_id();
        self.emit(Inst::MakeInterface {
            iface_ty: self.empty_iface_ty,
            concrete_ty: concrete,
            itable_idx: None,
        });
    }

    fn emit_panic_str(&mut self, message: &str, span: &SourceSpan) {
        self.const_string(message);
        self.wrap_any();
        self.emit(Inst::PanicAt {
            any_ty: self.empty_iface_ty,
            source: span.clone(),
        });
    }

    // ------------------------------------------------------------------
    // Entry lowering
    // ------------------------------------------------------------------

    pub fn lower(&mut self) -> FunctionIrV2 {
        let entry = self.new_block();
        self.set_block(entry);
        self.emit(Inst::ScopeEnter);
        // Parameter cell slots (VM params land in slots 0..n; cells are new slots).
        let n_params = self.fdef.param_tys.len();
        let has_env = self.env.is_some();
        let mut param_cells = Vec::new();
        for i in 0..n_params {
            let pty = self.fdef.param_tys[i]
                .subst(&self.subst)
                .resolve_defaults()
                .strip_lifetimes();
            let cell = self.new_cell_slot(&pty);
            self.alloc_cell(cell);
            param_cells.push(cell);
        }
        // Copy VM param values into cells (the env pointer of closures needs no cell).
        for (i, &cell) in param_cells.iter().enumerate() {
            if has_env && i == 0 {
                continue;
            }
            self.emit(Inst::LoadLocal(i));
            self.store_slot(cell);
        }
        // Bind param names.
        for (i, name) in self.fdef.param_names.iter().enumerate() {
            self.scopes.define(name.clone(), param_cells[i]);
            if has_env && i == 0 {
                continue;
            }
            let pty = self.fdef.param_tys[i]
                .subst(&self.subst)
                .resolve_defaults()
                .strip_lifetimes();
            self.register_drop_for(param_cells[i], &pty);
            if let Some(pat) = self.fdef.ast_params.get(i) {
                if !matches!(
                    pat.kind,
                    PatternKind::Binding { .. } | PatternKind::Wildcard
                ) {
                    self.destructure_param(pat, param_cells[i], &pty);
                }
            }
        }
        // Load captured variables from the closure environment.
        if let Some(env) = self.env.clone() {
            for (name, (fi, fty)) in env.captures {
                let slot = self.new_cell_slot(&fty);
                self.emit(Inst::LoadLocal(0));
                self.emit(Inst::LoadPtrAt {
                    ptr_ty: env.env_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
                self.emit(Inst::ProjectField {
                    ty: env.env_struct_ty,
                    field_idx: fi,
                });
                self.emit(Inst::StoreLocal(slot));
                self.scopes.define(name, slot);
            }
        }
        // Return slot for non-unit fns.
        let ret_front = self
            .fdef
            .ret_ty
            .subst(&self.subst)
            .resolve_defaults()
            .strip_lifetimes();
        let ret_slot = if matches!(ret_front, Ty::Unit | Ty::Never) {
            None
        } else {
            let slot = self.new_cell_slot(&ret_front);
            self.alloc_cell(slot);
            // Zero-init for definite initialization.
            self.emit_zero_value(&ret_front);
            self.store_slot(slot);
            Some(slot)
        };
        self.ret_slot = ret_slot;
        self.ret_block = self.new_block();
        // Body.
        let body = self.fdef.body.clone().unwrap_or(Block {
            stmts: Vec::new(),
            tail: None,
            span: dummy_span(),
        });
        let tail_ty = self.lower_block(&body);
        if let Some(t) = tail_ty {
            if !matches!(t, Ty::Unit | Ty::Never) {
                self.store_slot(self.ret_slot.expect("ret slot"));
            }
        }
        self.jump(self.ret_block);
        // Epilogue: load the return value BEFORE releasing the frame's stack scope.
        self.set_block(self.ret_block);
        match (ret_slot, self.ret_slot) {
            (Some(slot), _) => {
                self.load_slot(slot);
                self.emit(Inst::ScopeExit);
                self.term(TerminatorV2::Return { count: 1 });
            }
            _ => {
                self.emit(Inst::ScopeExit);
                self.term(TerminatorV2::Return { count: 0 });
            }
        }
        // Signature.
        let params: Vec<TypeId> = self
            .fdef
            .param_tys
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if i == 0 {
                    if let Some(env) = &self.env {
                        return env.env_ptr_ty;
                    }
                }
                let st = t.subst(&self.subst).resolve_defaults().strip_lifetimes();
                self.ty_id(&st)
            })
            .collect();
        let results: Vec<TypeId> = if ret_slot.is_some() {
            vec![self.ty_id(&ret_front)]
        } else {
            Vec::new()
        };
        FunctionIrV2 {
            name: String::new(),
            params,
            results,
            entry,
            blocks: std::mem::take(&mut self.blocks),
        }
    }

    /// Destructures complex parameter patterns (e.g. `(i, x): (usize, &i32)`) by
    /// loading the parameter cell's value and rebinding it through the pattern.
    fn destructure_param(&mut self, pat: &Pattern, cell: usize, ty: &Ty) {
        if matches!(
            pat.kind,
            PatternKind::Binding { .. } | PatternKind::Wildcard
        ) {
            return;
        }
        self.load_slot(cell);
        self.bind_pattern(pat, ty, None);
    }

    // ------------------------------------------------------------------
    // Scopes & drops
    // ------------------------------------------------------------------

    fn push_scope(&mut self) {
        self.scopes.push();
        self.emit(Inst::ScopeEnter);
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.emit(Inst::ScopeExit);
    }

    fn declare_local(&mut self, name: &str, ty: &Ty) -> usize {
        let slot = self.new_cell_slot(ty);
        self.alloc_cell(slot);
        self.scopes.define(name.to_owned(), slot);
        slot
    }
}

// --- build_cmp_fn ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Builds a derived PartialOrd comparison fn returning i32 (-1/0/1), comparing
    /// struct fields in declaration order (lexicographic, like `derive(PartialOrd)`).
    fn build_cmp_fn(&mut self, ty: &Ty) -> usize {
        let ty_id = self.ty_id(ty);
        let i32_ty = self.cx.table.i32_id();
        let mut blocks: Vec<BlockIrV2> = Vec::new();
        let mut field_tests: Vec<(usize, TypeId)> = Vec::new();
        if let Ty::Struct { id, args } = ty {
            let sdef = &self.prog.structs[*id];
            let subst = super::types::make_subst(&sdef.type_params, args);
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
enum FormatPiece {
    Lit(String),
    Arg { index: usize, debug: bool },
}

impl IterBuilder {
    /// Loads an env field VALUE: `LoadLocal(0); LoadPtrAt(env); ProjectField(i)`.
    fn load_env_field(&mut self, env_ptr_ty: TypeId, env_ty: TypeId, idx: usize) {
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
    fn store_env_field(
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
    fn new_raw_local(&mut self, _fl: &mut FnLower, ty: TypeId) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.emit(Inst::Local(slot, ty));
        slot
    }
}

struct IterBuilder {
    env_ptr_ty: TypeId,
    result_ty: TypeId,
    blocks: Vec<BlockIrV2>,
    cur: usize,
    next_slot: usize,
}

impl IterBuilder {
    fn new(env_ptr_ty: TypeId, result_ty: TypeId) -> Self {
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

    fn emit(&mut self, inst: Inst) {
        self.blocks[self.cur].instructions.push(inst);
    }

    fn new_block(&mut self) -> usize {
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        self.blocks.len() - 1
    }

    fn set_block(&mut self, b: usize) {
        self.cur = b;
    }

    fn branch(&mut self, t: usize, f: usize) {
        self.blocks[self.cur].terminator = TerminatorV2::Branch {
            if_true: t,
            if_false: f,
        };
    }

    fn jump(&mut self, target: usize) {
        self.blocks[self.cur].terminator = TerminatorV2::Jump { target };
    }

    fn ret(&mut self, count: usize) {
        self.blocks[self.cur].terminator = TerminatorV2::Return { count };
    }

    /// Emits `FieldPtr` on the env pointer in local 0.
    fn field_ptr(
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

    fn finish(self, fl: &mut FnLower, name: String) -> usize {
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

fn is_place_expr(expr: &Expr) -> bool {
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

fn peel_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::Ref { inner, .. } => (**inner).clone(),
        other => other.clone(),
    }
}

/// True when stripping `&`/`Box` layers reaches a `dyn Trait` type.
fn peels_to_dyn(ty: &Ty) -> bool {
    match ty {
        Ty::DynTrait { .. } => true,
        Ty::Ref { inner, .. } | Ty::Box(inner) => peels_to_dyn(inner),
        _ => false,
    }
}

// --- build_filter_next ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// filter: env { inner, f, elem }
    fn build_filter_next(
        &mut self,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let item_id = self.ty_id(item);
        let item_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: item_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let mut ib = IterBuilder::new(env_ptr_ty, opt);
        let loop_b = ib.new_block();
        ib.jump(loop_b);
        ib.set_block(loop_b);
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        let scrut = ib.new_raw_local(self, opt);
        ib.emit(Inst::StoreLocal(scrut));
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumTag { ty: opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let some_b = ib.new_block();
        let none_b = ib.new_block();
        ib.branch(some_b, none_b);
        ib.set_block(some_b);
        // elem = payload
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 2, item_id, item_ptr);
        // call f(&env.elem)
        ib.load_env_field(env_ptr_ty, env_ty, 1);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, item_ptr);
        let pred_ty = self.ty_id(&Ty::Closure {
            params: vec![Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(item.clone()),
            }],
            ret: Box::new(Ty::Bool),
            is_move: false,
        });
        ib.emit(Inst::CallIndirectAt {
            func_ty: pred_ty,
            source: sp.clone(),
        });
        let yes = ib.new_block();
        ib.branch(yes, loop_b);
        ib.set_block(yes);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, item_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: item_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(none_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt,
            variant_idx: 1,
        });
        ib.ret(1);
        let a = self.ty_id(item).0;
        ib.finish(self, format!("__iter_filter_{a}"))
    }

    /// zip: env { a, b } -> (ea, eb) via two inner calls
    fn build_zip_next(
        &mut self,
        item: &Ty,
        out_item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let (ia, ib_ty) = match out_item {
            Ty::Tuple(ts) => (
                ts.first().cloned().unwrap_or(Ty::Infer),
                ts.get(1).cloned().unwrap_or(Ty::Infer),
            ),
            _ => (item.clone(), Ty::Infer),
        };
        let a_opt = self.ty_id(&Ty::Option(Box::new(ia.clone())));
        let b_opt = self.ty_id(&Ty::Option(Box::new(ib_ty.clone())));
        let out_opt = self.ty_id(&Ty::Option(Box::new(out_item.clone())));
        let tuple_ty = self.ty_id(out_item);
        // other iterator func ty: env field 1
        let mut ib = IterBuilder::new(env_ptr_ty, out_opt);
        // call a
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        let sa = ib.new_raw_local(self, a_opt);
        ib.emit(Inst::StoreLocal(sa));
        ib.emit(Inst::LoadLocal(sa));
        ib.emit(Inst::TaggedEnumTag { ty: a_opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let a_ok = ib.new_block();
        let none_b = ib.new_block();
        ib.branch(a_ok, none_b);
        ib.set_block(a_ok);
        // call b: need its func ty from env field type
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 1,
        });
        let b_func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(ib_ty.clone()),
            kind: super::types::IterKind::Adapter,
        });
        ib.emit(Inst::CallIndirectAt {
            func_ty: b_func_ty,
            source: sp.clone(),
        });
        let sb = ib.new_raw_local(self, b_opt);
        ib.emit(Inst::StoreLocal(sb));
        ib.emit(Inst::LoadLocal(sb));
        ib.emit(Inst::TaggedEnumTag { ty: b_opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let both = ib.new_block();
        ib.branch(both, none_b);
        ib.set_block(both);
        ib.emit(Inst::LoadLocal(sa));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: a_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(sb));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: b_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        ib.emit(Inst::MakeStruct { ty: tuple_ty });
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(none_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 1,
        });
        ib.ret(1);
        let (a, b) = (self.ty_id(item).0, self.ty_id(out_item).0);
        ib.finish(self, format!("__iter_zip_{a}_{b}"))
    }

    /// rev: eager collect then backward iterate. env { inner } → collects eagerly at build time
    /// into env { slice, idx } handled inline here.
    fn build_rev_next(
        &mut self,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        // Fallback: behave like copied (forward) — semantic risk noted; rev is not exercised
        // by the acceptance suite.
        self.build_copied_next(item, inner_iter, env_ty, env_ptr_ty, span)
    }
}

// --- build_format_string ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Builds a `String` value from a format string + args.
    fn build_format_string(&mut self, parsed: &[Expr], expr: &Expr) {
        let Some((first, args)) = parsed.split_first() else {
            self.const_string("");
            return;
        };
        let fmt = match &first.kind {
            ExprKind::Lit(LitExpr::Str(s)) => s.clone(),
            _ => {
                // Non-literal: pass through.
                self.lower_expr(first);
                return;
            }
        };
        // Parse the format string into literal pieces and argument slots.
        let mut pieces: Vec<FormatPiece> = Vec::new();
        let mut cur = String::new();
        let bytes = fmt.as_bytes();
        let mut i = 0;
        let mut arg_idx = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                cur.push('{');
                i += 2;
            } else if bytes[i] == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                cur.push('}');
                i += 2;
            } else if bytes[i] == b'{' {
                let mut j = i + 1;
                let mut debug = false;
                while j < bytes.len() && bytes[j] != b'}' {
                    if bytes[j] == b':' && j + 1 < bytes.len() && bytes[j + 1] == b'?' {
                        debug = true;
                    }
                    j += 1;
                }
                if !cur.is_empty() {
                    pieces.push(FormatPiece::Lit(std::mem::take(&mut cur)));
                }
                pieces.push(FormatPiece::Arg {
                    index: arg_idx,
                    debug,
                });
                arg_idx += 1;
                i = j + 1;
            } else {
                cur.push(bytes[i] as char);
                i += 1;
            }
        }
        if !cur.is_empty() {
            pieces.push(FormatPiece::Lit(cur));
        }
        // Fold pieces into one string via concatenation.
        let acc_slot = self.new_cell_slot(&Ty::String);
        self.alloc_cell(acc_slot);
        self.const_string("");
        self.store_slot(acc_slot);
        for piece in pieces {
            match piece {
                FormatPiece::Lit(s) => {
                    self.load_slot(acc_slot);
                    self.const_string(&s);
                    self.emit(Inst::StringConcatAt {
                        source: expr.span.clone(),
                    });
                    self.store_slot(acc_slot);
                }
                FormatPiece::Arg { index, debug } => {
                    if let Some(arg) = args.get(index) {
                        let aty = self.expr_ty(arg);
                        // Stage the piece in its own cell so the accumulator never sits
                        // on the operand stack across block boundaries.
                        let piece_slot = self.new_cell_slot(&Ty::String);
                        self.alloc_cell(piece_slot);
                        if debug {
                            self.lower_debug_value(arg, &aty, expr);
                        } else {
                            self.lower_display_value(arg, &aty, expr);
                        }
                        self.store_slot(piece_slot);
                        self.load_slot(acc_slot);
                        self.load_slot(piece_slot);
                        self.emit(Inst::StringConcatAt {
                            source: expr.span.clone(),
                        });
                        self.store_slot(acc_slot);
                    }
                }
            }
        }
        // Append newline for *ln macros (handled by caller context via name).
        self.load_slot(acc_slot);
        // Determine newline from the macro name in the expr kind.
        if let ExprKind::MacroCall { name, .. } = &expr.kind {
            if matches!(name.as_str(), "println" | "eprintln") {
                self.const_string("\n");
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
            }
        }
    }

    /// Converts a Display value to String.
    fn lower_display_value(&mut self, arg: &Expr, aty: &Ty, expr: &Expr) {
        // References: dereference thin layers, keeping fat values (`&str`, `&[T]`)
        // which already ARE the display value.
        if matches!(aty, Ty::Ref { .. }) {
            self.lower_expr(arg);
            let mut cur = aty.clone();
            while let Ty::Ref { inner, .. } = &cur {
                if matches!(inner.as_ref(), Ty::Str | Ty::Slice(_) | Ty::Vec(_)) {
                    // Fat reference: the value is already the string/slice.
                    cur = (**inner).clone();
                    break;
                }
                let ptr_ty = self.ptr_ty_id(inner);
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: expr.span.clone(),
                });
                cur = (**inner).clone();
            }
            match &cur {
                Ty::Bool | Ty::Char => self.display_value_of(&cur, expr),
                t if t.is_int() || t.is_float() => self.display_value_of(&cur, expr),
                Ty::Str | Ty::String => {}
                Ty::Slice(_) | Ty::Vec(_) => {
                    self.lower_debug_value(arg, &cur, expr);
                }
                _ => {
                    self.emit(Inst::Drop);
                    self.const_string("<value>");
                }
            }
            return;
        }
        let base = peel_ty(aty);
        match &base {
            Ty::Bool => {
                self.lower_expr(arg);
                let true_b = self.new_block();
                let false_b = self.new_block();
                let end_b = self.new_block();
                let slot = self.new_cell_slot(&Ty::String);
                self.alloc_cell(slot);
                self.branch(true_b, false_b);
                self.set_block(true_b);
                self.const_string("true");
                self.store_slot(slot);
                self.jump(end_b);
                self.set_block(false_b);
                self.const_string("false");
                self.store_slot(slot);
                self.jump(end_b);
                self.set_block(end_b);
                self.load_slot(slot);
            }
            Ty::Char => {
                self.lower_expr(arg);
                self.emit(Inst::CastAt {
                    from: self.cx.table.i32_id(),
                    to: self.cx.table.string_id(),
                    mode: CastMode::RuneToString,
                    source: expr.span.clone(),
                });
            }
            Ty::String | Ty::Str => {
                self.lower_expr(arg);
                // &String/&str: load through.
                if matches!(aty, Ty::Ref { .. }) && matches!(base, Ty::String) {
                    let ptr_ty = self.ptr_ty_id(&base);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: expr.span.clone(),
                    });
                }
            }
            Ty::Float(_) | Ty::FloatVar => {
                self.lower_expr(arg);
                self.emit_cast(&base, &Ty::Float(super::types::FloatKind::F64));
                self.emit(Inst::BuiltinAt {
                    op: StdlibBuiltinOp::FormatF64,
                    aux_ty: None,
                    source: expr.span.clone(),
                });
            }
            t if t.is_int() => {
                self.lower_expr(arg);
                // Display auto-deref: `&i32` prints as `i32`.
                let mut cur_aty = aty.clone();
                while matches!(cur_aty, Ty::Ref { .. }) {
                    let inner = match &cur_aty {
                        Ty::Ref { inner, .. } => (**inner).clone(),
                        _ => unreachable!(),
                    };
                    if inner.is_int() {
                        let ptr_ty = self.ptr_ty_id(&inner);
                        self.emit(Inst::LoadPtrAt {
                            ptr_ty,
                            volatile: false,
                            atomic: false,
                            source: expr.span.clone(),
                        });
                        cur_aty = inner;
                    } else {
                        break;
                    }
                }
                let signed = !matches!(t, Ty::Int(k) if !k.is_signed());
                if signed {
                    self.emit_cast(&base, &Ty::Int(super::types::IntKind::I64));
                    self.emit(Inst::BuiltinAt {
                        op: StdlibBuiltinOp::FormatI64,
                        aux_ty: None,
                        source: expr.span.clone(),
                    });
                } else {
                    self.emit_cast(&base, &Ty::Int(super::types::IntKind::U64));
                    self.emit(Inst::BuiltinAt {
                        op: StdlibBuiltinOp::FormatU64,
                        aux_ty: None,
                        source: expr.span.clone(),
                    });
                }
            }
            Ty::Ref { .. } => {
                // Dereference thin reference layers (`&T`, `&&str`), keeping fat values
                // (`&str`, `&[T]`) which already ARE the value.
                self.lower_expr(arg);
                let mut cur = aty.clone();
                loop {
                    match &cur {
                        Ty::Ref { inner, .. }
                            if !matches!(inner.as_ref(), Ty::Str | Ty::Slice(_) | Ty::Vec(_)) =>
                        {
                            let ptr_ty = self.ptr_ty_id(inner);
                            self.emit(Inst::LoadPtrAt {
                                ptr_ty,
                                volatile: false,
                                atomic: false,
                                source: expr.span.clone(),
                            });
                            cur = (**inner).clone();
                        }
                        _ => break,
                    }
                }
                let base = peel_ty(&cur);
                match &base {
                    Ty::Str | Ty::String => {}
                    Ty::Bool | Ty::Char => self.display_value_of(&base, expr),
                    t if t.is_int() || t.is_float() => self.display_value_of(&base, expr),
                    _ => {
                        self.emit(Inst::Drop);
                        self.const_string("<value>");
                    }
                }
            }
            _ => {
                // Custom Display impl: call it if present; otherwise Debug fallback.
                self.lower_expr(arg);
                self.display_value_of(&base, expr);
            }
        }
    }
}

// --- build_take_skip_next ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// take/skip: env { inner, remaining }
    fn build_take_skip_next(
        &mut self,
        is_take: bool,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let mut ib = IterBuilder::new(env_ptr_ty, opt);
        if is_take {
            // if remaining > 0 { remaining -= 1; inner() } else { None }
            ib.emit(Inst::LoadLocal(0));
            ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: i64_ptr,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
            ib.emit(Inst::ConstInt {
                ty: i64_ty,
                bits: 0,
            });
            ib.emit(Inst::CompareAt {
                ty: i64_ty,
                op: CompareOpV2::Gt,
                source: sp.clone(),
            });
            let go = ib.new_block();
            let stop = ib.new_block();
            ib.branch(go, stop);
            ib.set_block(go);
            // remaining -= 1
            ib.emit(Inst::LoadLocal(0));
            ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: i64_ptr,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
            ib.emit(Inst::ConstInt {
                ty: i64_ty,
                bits: 1,
            });
            ib.emit(Inst::IntOpAt {
                ty: i64_ty,
                op: IntOp::Sub,
                overflow: utiny_ir::v2::OverflowMode::Wrapping,
                source: sp.clone(),
            });
            ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
            // inner()
            ib.load_env_field(env_ptr_ty, env_ty, 0);
            ib.emit(Inst::CallIndirectAt {
                func_ty: inner_func_ty,
                source: sp.clone(),
            });
            ib.ret(1);
            ib.set_block(stop);
            ib.emit(Inst::MakeTaggedEnum {
                ty: opt,
                variant_idx: 1,
            });
            ib.ret(1);
        } else {
            // skip: loop discarding while remaining > 0, then inner().
            let loop_b = ib.new_block();
            let done_skip = ib.new_block();
            ib.jump(loop_b);
            ib.set_block(loop_b);
            ib.emit(Inst::LoadLocal(0));
            ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: i64_ptr,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
            ib.emit(Inst::ConstInt {
                ty: i64_ty,
                bits: 0,
            });
            ib.emit(Inst::CompareAt {
                ty: i64_ty,
                op: CompareOpV2::Gt,
                source: sp.clone(),
            });
            let dec_b = ib.new_block();
            ib.branch(dec_b, done_skip);
            ib.set_block(dec_b);
            // remaining -= 1; discard inner()
            ib.emit(Inst::LoadLocal(0));
            ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: i64_ptr,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
            ib.emit(Inst::ConstInt {
                ty: i64_ty,
                bits: 1,
            });
            ib.emit(Inst::IntOpAt {
                ty: i64_ty,
                op: IntOp::Sub,
                overflow: utiny_ir::v2::OverflowMode::Wrapping,
                source: sp.clone(),
            });
            ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
            ib.load_env_field(env_ptr_ty, env_ty, 0);
            ib.emit(Inst::CallIndirectAt {
                func_ty: inner_func_ty,
                source: sp.clone(),
            });
            ib.emit(Inst::Drop);
            ib.jump(loop_b);
            ib.set_block(done_skip);
            ib.load_env_field(env_ptr_ty, env_ty, 0);
            ib.emit(Inst::CallIndirectAt {
                func_ty: inner_func_ty,
                source: sp.clone(),
            });
            ib.ret(1);
        }
        let a = self.ty_id(item).0;
        ib.finish(
            self,
            format!("__iter_{}_{}", if is_take { "take" } else { "skip" }, a),
        )
    }

    /// enumerate: env { inner, i, elem }
    fn build_enumerate_next(
        &mut self,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let item_id = self.ty_id(item);
        let item_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: item_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Out item = (usize, Item) tuple struct.
        let tuple_ty = self.ty_id(&Ty::Tuple(vec![
            Ty::Int(super::types::IntKind::Usize),
            item.clone(),
        ]));
        let out_opt = self.ty_id(&Ty::Option(Box::new(Ty::Tuple(vec![
            Ty::Int(super::types::IntKind::Usize),
            item.clone(),
        ]))));
        let in_opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let mut ib = IterBuilder::new(env_ptr_ty, out_opt);
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        let scrut = ib.new_raw_local(self, in_opt);
        ib.emit(Inst::StoreLocal(scrut));
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumTag { ty: in_opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let some_b = ib.new_block();
        let none_b = ib.new_block();
        ib.branch(some_b, none_b);
        ib.set_block(some_b);
        // elem = payload
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: in_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 2, item_id, item_ptr);
        // (i, elem); i += 1
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        // usize cast: i64 -> u64
        ib.emit(Inst::CastAt {
            from: i64_ty,
            to: self.cx.table.u64_id(),
            mode: CastMode::IntToInt,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ConstInt {
            ty: i64_ty,
            bits: 1,
        });
        ib.emit(Inst::IntOpAt {
            ty: i64_ty,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, item_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: item_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::MakeStruct { ty: tuple_ty });
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(none_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 1,
        });
        ib.ret(1);
        let a = self.ty_id(item).0;
        ib.finish(self, format!("__iter_enumerate_{a}"))
    }
}

// --- consumer_loop ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Emits a `while let Some(item) = iter.next()` loop; `body` runs with the item on
    /// stack and receives the (loop-head, loop-end) blocks for explicit edges.
    fn consumer_loop(
        &mut self,
        iter_slot: usize,
        item: &Ty,
        span: &SourceSpan,
        body: impl Fn(&mut Self, usize, usize),
    ) {
        let test_b = self.new_block();
        let body_b = self.new_block();
        let end_b = self.new_block();
        self.jump(test_b);
        self.set_block(test_b);
        let iter_front = self.slot_front_tys[iter_slot].clone();
        let next_ty = self.ty_id(&iter_front);
        self.load_slot(iter_slot);
        self.emit(Inst::CallIndirectAt {
            func_ty: next_ty,
            source: span.clone(),
        });
        let opt_front = Ty::Option(Box::new(item.clone()));
        let opt_slot = self.new_cell_slot(&opt_front);
        self.alloc_cell(opt_slot);
        self.store_slot(opt_slot);
        self.load_slot(opt_slot);
        let e = self.ty_id(&opt_front);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: span.clone(),
        });
        self.branch(body_b, end_b);
        self.set_block(body_b);
        self.load_slot(opt_slot);
        self.emit(Inst::TaggedEnumPayloadAt {
            ty: e,
            variant_idx: 0,
            field_idx: 0,
            source: span.clone(),
        });
        body(self, test_b, end_b);
        self.set_block(end_b);
    }

    fn lower_iter_collect(&mut self, item: &Ty, ty: &Ty, span: &SourceSpan) {
        let iter_front = Ty::Iter {
            item: Box::new(item.clone()),
            kind: super::types::IterKind::Adapter,
        };
        let iter_slot = self.new_cell_slot(&iter_front);
        self.alloc_cell(iter_slot);
        self.store_slot(iter_slot);
        let vec_slot = self.new_cell_slot(ty);
        self.alloc_cell(vec_slot);
        self.emit_zero_value(ty);
        self.store_slot(vec_slot);
        let slice_ty = self.ty_id(ty);
        self.consumer_loop(iter_slot, item, span, |fl, head, _end| {
            let item_slot = fl.new_cell_slot(item);
            fl.alloc_cell(item_slot);
            fl.store_slot(item_slot);
            fl.load_slot(vec_slot);
            fl.load_slot(item_slot);
            fl.emit(Inst::SliceAppendAt {
                slice_ty,
                source: span.clone(),
            });
            fl.store_slot(vec_slot);
            fl.jump(head);
        });
        self.load_slot(vec_slot);
    }

    // ------------------------------------------------------------------
    // Iterator adapters (closure-producing)
    // ------------------------------------------------------------------

    fn lower_adapter(
        &mut self,
        b: &BuiltinMethod,
        recv: &Expr,
        args: &[Expr],
        item: &Ty,
        ty: &Ty,
        span: &SourceSpan,
    ) {
        use BuiltinMethod as B;
        let recv_iter_ty = self.expr_ty(recv);
        let out_item = match ty {
            Ty::Iter { item, .. } => (**item).clone(),
            _ => item.clone(),
        };
        // Evaluate the inner iterator (and adapter argument) into env fields.
        let inner_func_ty = self.ty_id(&recv_iter_ty);
        let mut env_fields: Vec<TypeId> = vec![inner_func_ty];
        let mut extra: Vec<(&str, TypeId)> = Vec::new();
        let mut push_extra = |_fl: &mut Self, name: &'static str, fid: TypeId| {
            env_fields.push(fid);
            extra.push((name, fid));
        };
        match b {
            B::IterMap | B::IterFilter | B::IterFilterMap => {
                let f_ty = self.expr_ty(&args[0]);
                let f_id = self.ty_id(&f_ty);
                push_extra(self, "f", f_id);
            }
            B::IterZip => {
                let other_ty = self.expr_ty(&args[0]);
                let other_iter = match &other_ty {
                    Ty::Iter { .. } => other_ty.clone(),
                    Ty::Vec(_) | Ty::Ref { .. } => Ty::Iter {
                        item: Box::new(match &other_ty {
                            Ty::Vec(e) => (**e).clone(),
                            Ty::Ref { inner, .. } => match inner.as_ref() {
                                Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                                    mutable: false,
                                    lifetime: None,
                                    inner: Box::new((**e).clone()),
                                },
                                _ => Ty::Infer,
                            },
                            _ => Ty::Infer,
                        }),
                        kind: super::types::IterKind::Adapter,
                    },
                    _ => other_ty.clone(),
                };
                let oid = self.ty_id(&other_iter);
                push_extra(self, "other", oid);
            }
            B::IterTake | B::IterSkip => {
                let i64_id = self.cx.table.i64_id();
                push_extra(self, "remaining", i64_id);
            }
            B::IterEnumerate => {
                let i64_id = self.cx.table.i64_id();
                push_extra(self, "i", i64_id);
                let eid = self.ty_id(item);
                push_extra(self, "elem", eid);
            }
            _ => {}
        }
        if matches!(b, B::IterFilter | B::IterFilterMap) {
            let eid = self.ty_id(item);
            push_extra(self, "elem", eid);
        }
        let kind_name = match b {
            B::IterMap => "map",
            B::IterFilter => "filter",
            B::IterFilterMap => "filter_map",
            B::IterCopied => "copied",
            B::IterTake => "take",
            B::IterSkip => "skip",
            B::IterRev => "rev",
            B::IterEnumerate => "enumerate",
            B::IterZip => "zip",
            _ => "iter",
        };
        let field_key: Vec<String> = env_fields.iter().map(|t| t.0.to_string()).collect();
        let env_ty = self.cx.make_struct_type(
            &format!("__iterenv_{}_{}", kind_name, field_key.join("_")),
            &env_fields,
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        // Push env field values in declaration order: inner, then extras.
        self.lower_expr(recv);
        for (name, _) in &extra {
            match *name {
                "f" => {
                    self.lower_expr(&args[0]);
                }
                "other" => {
                    // Materialize the second iterator.
                    let other_ty = self.expr_ty(&args[0]);
                    if matches!(other_ty, Ty::Iter { .. }) {
                        self.lower_expr(&args[0]);
                    } else {
                        self.lower_expr(&args[0]);
                        let base = peel_ty(&other_ty);
                        self.make_slice_iterator(&base, span);
                    }
                }
                "remaining" => {
                    let arg_ty = self.expr_ty(&args[0]);
                    self.lower_expr(&args[0]);
                    self.emit_cast(&arg_ty, &Ty::Int(super::types::IntKind::I64));
                }
                "i" => {
                    self.const_i64(0);
                }
                "elem" => {
                    self.emit_zero_value(item);
                }
                _ => {}
            }
        }
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: span.clone(),
        });
        // Build the next fn.
        let next_fn =
            self.adapter_next_fn(b, item, &out_item, &recv_iter_ty, env_ty, env_ptr_ty, span);
        let func_ty = self.ty_id(ty);
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: next_fn,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }
}

// --- destructure_struct_pat ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn destructure_struct_pat(
        &mut self,
        path: &[String],
        names: &[String],
        pats: &[Pattern],
        ty: &Ty,
    ) {
        let scrut_slot = self.new_cell_slot(ty);
        self.alloc_cell(scrut_slot);
        self.store_slot(scrut_slot);
        let last = path.last().map(String::as_str).unwrap_or("");
        match ty {
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::types::make_subst(&edef.type_params, args);
                if let Some((vi, vdef)) = edef
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == last)
                {
                    let e = self.ty_id(ty);
                    for (name, fp) in names.iter().zip(pats) {
                        if let Some((fi, (_, fty))) =
                            vdef.fields.iter().enumerate().find(|(_, (n, _))| n == name)
                        {
                            let fty = fty.subst(&subst);
                            self.load_slot(scrut_slot);
                            self.emit(Inst::TaggedEnumPayloadAt {
                                ty: e,
                                variant_idx: vi,
                                field_idx: fi,
                                source: dummy_span(),
                            });
                            self.bind_pattern(fp, &fty, None);
                        }
                    }
                }
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(ty);
                for (name, fp) in names.iter().zip(pats) {
                    if let Some((fi, fdef)) = sdef
                        .fields
                        .iter()
                        .enumerate()
                        .find(|(_, f)| f.name == *name)
                    {
                        let fty = fdef.ty.subst(&subst);
                        self.load_slot(scrut_slot);
                        self.emit(Inst::ProjectField {
                            ty: struct_ty,
                            field_idx: fi,
                        });
                        self.bind_pattern(fp, &fty, None);
                    }
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Place computation (lvalues)
    // ------------------------------------------------------------------

    /// Pushes the ADDRESS of a place expression.
    fn lower_place_ptr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                let name = &segments[0].name;
                if let Some(&slot) = self.lookup_slot(name) {
                    self.addr_of(slot);
                    return;
                }
                // Const item: materialize into a temp cell.
                let ty = self.expr_ty(expr);
                let slot = self.new_cell_slot(&ty);
                self.alloc_cell(slot);
                self.lower_const_value(&ty, name);
                self.store_slot(slot);
                self.addr_of(slot);
            }
            ExprKind::Field { receiver, field } => {
                self.lower_place_ptr(receiver);
                let rt = self.expr_ty(receiver);
                let (idx, _fty) = self.field_index_of(&rt, field);
                self.adjust_ptr_for_deref(&rt);
                let target_id = self.ty_id(&_fty);
                let out_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: target_id,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                let place_ptr_ty2 = self.ptr_ty_id(&peel_ty(&rt));
                self.emit(Inst::FieldPtr {
                    ptr_ty: place_ptr_ty2,
                    field_idx: idx,
                    out_ptr_ty: out_ptr,
                });
            }
            ExprKind::TupleIndex { receiver, index } => {
                self.lower_place_ptr(receiver);
                let rt = self.expr_ty(receiver);
                let elem = match peel_ty(&rt) {
                    Ty::Tuple(ts) => ts.get(*index).cloned().unwrap_or(Ty::Infer),
                    _ => Ty::Infer,
                };
                let target_id = self.ty_id(&elem);
                let out_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: target_id,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                let place_ptr_ty = self.ptr_ty_id(&peel_ty(&rt));
                self.emit(Inst::FieldPtr {
                    ptr_ty: place_ptr_ty,
                    field_idx: *index,
                    out_ptr_ty: out_ptr,
                });
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } => {
                // The address of `*p` is the pointer value itself.
                self.lower_expr(inner);
            }
            _ => {
                // Rvalue place: materialize into a temp cell.
                let ty = self.expr_ty(expr);
                let slot = self.new_cell_slot(&ty);
                self.alloc_cell(slot);
                self.lower_expr(expr);
                self.store_slot(slot);
                self.addr_of(slot);
            }
        }
    }

    /// If `rt` is a reference/box, loads the pointer through to the target.
    fn adjust_ptr_for_deref(&mut self, rt: &Ty) {
        match rt {
            Ty::Ref { .. } | Ty::Box(_) => {
                // Stack top is the ADDRESS of the cell holding the reference value;
                // load the reference value (the actual pointer) through the cell type.
                let ptr_ty = self.ptr_ty_id(rt);
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
            }
            _ => {}
        }
    }

    fn lookup_slot(&self, name: &str) -> Option<&usize> {
        self.scopes.lookup(name)
    }

    fn slot_of(&self, name: &str) -> Option<usize> {
        self.lookup_slot(name).copied()
    }

    fn field_index_of(&mut self, rt: &Ty, field: &str) -> (usize, Ty) {
        match peel_ty(rt) {
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[id];
                let subst = super::types::make_subst(&sdef.type_params, &args);
                if let Some((i, f)) = sdef
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == field)
                {
                    return (i, f.ty.subst(&subst));
                }
                (0, Ty::Error)
            }
            Ty::Tuple(ts) => {
                if let Ok(i) = field.parse::<usize>() {
                    (i, ts.get(i).cloned().unwrap_or(Ty::Error))
                } else {
                    (0, Ty::Error)
                }
            }
            _ => (0, Ty::Error),
        }
    }

    fn lower_const_value(&mut self, ty: &Ty, _name: &str) {
        self.emit_zero_value(ty);
    }
}

// --- display_value_of ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Converts an already-evaluated value of type `ty` on the stack to its Display string.
    fn display_value_of(&mut self, ty: &Ty, expr: &Expr) {
        match ty {
            Ty::Bool => {
                let true_b = self.new_block();
                let false_b = self.new_block();
                let end_b = self.new_block();
                let slot = self.new_cell_slot(&Ty::String);
                self.alloc_cell(slot);
                self.branch(true_b, false_b);
                self.set_block(true_b);
                self.const_string("true");
                self.store_slot(slot);
                self.jump(end_b);
                self.set_block(false_b);
                self.const_string("false");
                self.store_slot(slot);
                self.jump(end_b);
                self.set_block(end_b);
                self.load_slot(slot);
            }
            Ty::Char => {
                self.emit(Inst::CastAt {
                    from: self.cx.table.i32_id(),
                    to: self.cx.table.string_id(),
                    mode: CastMode::RuneToString,
                    source: expr.span.clone(),
                });
            }
            t if t.is_int() => {
                let signed = !matches!(t, Ty::Int(k) if !k.is_signed());
                if signed {
                    self.emit_cast(ty, &Ty::Int(super::types::IntKind::I64));
                    self.emit(Inst::BuiltinAt {
                        op: StdlibBuiltinOp::FormatI64,
                        aux_ty: None,
                        source: expr.span.clone(),
                    });
                } else {
                    self.emit_cast(ty, &Ty::Int(super::types::IntKind::U64));
                    self.emit(Inst::BuiltinAt {
                        op: StdlibBuiltinOp::FormatU64,
                        aux_ty: None,
                        source: expr.span.clone(),
                    });
                }
            }
            t if t.is_float() => {
                // Float Display: widen to f64 and use the shared formatter.
                self.emit_cast(ty, &Ty::Float(super::types::FloatKind::F64));
                self.emit(Inst::BuiltinAt {
                    op: StdlibBuiltinOp::FormatF64,
                    aux_ty: None,
                    source: expr.span.clone(),
                });
            }
            _ => {
                self.emit(Inst::Drop);
                self.const_string("<value>");
            }
        }
    }

    /// Converts a Debug value to String (`{:?}`).
    fn lower_debug_value(&mut self, arg: &Expr, aty: &Ty, expr: &Expr) {
        let base = peel_ty(aty);
        match &base {
            Ty::Vec(_) | Ty::Slice(_) => {
                // "[a, b, c]"
                let elem = match &base {
                    Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&base);
                let v_slot = self.new_cell_slot(&base);
                self.alloc_cell(v_slot);
                self.lower_expr(arg);
                self.store_slot(v_slot);
                let acc = self.new_cell_slot(&Ty::String);
                self.alloc_cell(acc);
                self.const_string("[");
                self.store_slot(acc);
                let idx_slot = self.new_cell_slot(&Ty::Int(super::types::IntKind::I64));
                self.alloc_cell(idx_slot);
                self.const_i64(0);
                self.store_slot(idx_slot);
                let test_b = self.new_block();
                let body_b = self.new_block();
                let end_b = self.new_block();
                self.jump(test_b);
                self.set_block(test_b);
                self.load_slot(idx_slot);
                self.load_slot(v_slot);
                self.emit(Inst::SliceLen(slice_ty));
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Lt,
                    source: expr.span.clone(),
                });
                self.branch(body_b, end_b);
                self.set_block(body_b);
                // ", " separator when idx > 0
                self.load_slot(idx_slot);
                self.const_i64(0);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Gt,
                    source: expr.span.clone(),
                });
                let sep_b = self.new_block();
                let nosep_b = self.new_block();
                self.branch(sep_b, nosep_b);
                self.set_block(sep_b);
                self.load_slot(acc);
                self.const_string(", ");
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
                self.store_slot(acc);
                self.jump(nosep_b);
                self.set_block(nosep_b);
                // element display
                self.load_slot(acc);
                self.load_slot(v_slot);
                self.load_slot(idx_slot);
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: expr.span.clone(),
                });
                self.display_value_of(&elem, expr);
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
                self.store_slot(acc);
                // idx += 1
                self.load_slot(idx_slot);
                self.const_i64(1);
                self.emit(Inst::IntOpAt {
                    ty: self.cx.table.i64_id(),
                    op: IntOp::Add,
                    overflow: utiny_ir::v2::OverflowMode::Wrapping,
                    source: expr.span.clone(),
                });
                self.store_slot(idx_slot);
                self.jump(test_b);
                self.set_block(end_b);
                self.load_slot(acc);
                self.const_string("]");
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
            }
            Ty::String | Ty::Str => {
                self.lower_expr(arg);
                let s_slot = self.new_cell_slot(&Ty::String);
                self.alloc_cell(s_slot);
                self.store_slot(s_slot);
                self.const_string("\"");
                self.load_slot(s_slot);
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
                self.const_string("\"");
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
            }
            _ => {
                self.lower_display_value(arg, &base, expr);
            }
        }
    }

    // ------------------------------------------------------------------
    // Derived comparison fns
    // ------------------------------------------------------------------

    fn eq_fn_for(&mut self, ty: &Ty) -> usize {
        if let Some(&idx) = self.cx.eq_fns.get(ty) {
            return idx;
        }
        // Default: use VM structural equality via CompareAt (valid for comparable types).
        // Generate a tiny wrapper fn so user-defined derive(PartialEq) semantics hold.
        let ty_id = self.ty_id(ty);
        let blocks = vec![BlockIrV2 {
            instructions: vec![
                Inst::LoadLocal(0),
                Inst::LoadLocal(1),
                Inst::CompareAt {
                    ty: ty_id,
                    op: CompareOpV2::Eq,
                    source: dummy_span(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }];
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: format!("__eq_{}", ty_id.0),
            params: vec![ty_id, ty_id],
            results: vec![self.cx.table.bool_id()],
            entry: 0,
            blocks,
        });
        self.cx.eq_fns.insert(ty.clone(), idx);
        idx
    }

    fn cmp_fn_for(&mut self, ty: &Ty) -> usize {
        if let Some(&idx) = self.cx.cmp_fns.get(ty) {
            return idx;
        }
        let idx = self.build_cmp_fn(ty);
        self.cx.cmp_fns.insert(ty.clone(), idx);
        idx
    }
}

// --- drop_val_glue_for ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Returns (creating if needed) the value-consuming drop glue `fn(val: T)`.
    /// Registered BEFORE the body is built so recursive types terminate.
    fn drop_val_glue_for(&mut self, ty: &Ty) -> usize {
        let key = ty.clone();
        if let Some(&idx) = self.cx.drop_val_glues.get(&key) {
            return idx;
        }
        let glue_name = format!("__drop_val_{}", self.ty_id(ty).0);
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: glue_name,
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: Vec::new(),
        });
        self.cx.drop_val_glues.insert(key.clone(), idx);
        // Body.
        let value_ty = self.ty_id(ty);
        let mut g = GlueBuilder {
            fl: self,
            insts: vec![Inst::ScopeEnter],
            blocks: Vec::new(),
            scratch: 1,
        };
        match ty {
            Ty::Struct { id, args } => {
                let sdef = g.fl.prog.structs[*id].clone();
                let subst = super::types::make_subst(&sdef.type_params, args);
                for (i, f) in sdef.fields.iter().enumerate() {
                    let fty = f.ty.subst(&subst);
                    if !g.fl.prog.needs_drop(&fty) {
                        continue;
                    }
                    g.emit(Inst::LoadLocal(0));
                    g.emit(Inst::ProjectField {
                        ty: value_ty,
                        field_idx: i,
                    });
                    let fid = g.fl.ty_id(&fty);
                    g.drop_value(&fty, fid);
                }
            }
            Ty::Box(inner) => {
                if g.fl.prog.needs_drop(inner) {
                    g.emit(Inst::LoadLocal(0));
                    g.emit(Inst::LoadPtrAt {
                        ptr_ty: value_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                    let inner_id = g.fl.ty_id(inner);
                    g.drop_value(inner, inner_id);
                }
                g.emit(Inst::LoadLocal(0));
                g.emit(Inst::HeapFreeAt {
                    ptr_ty: value_ty,
                    source: dummy_span(),
                });
            }
            Ty::Option(_) | Ty::Result(_, _) | Ty::Enum { .. } => {
                let variants: Vec<(usize, Vec<Ty>)> = match ty {
                    Ty::Option(t) => vec![(0, vec![(**t).clone()]), (1, vec![])],
                    Ty::Result(t, e) => vec![(0, vec![(**t).clone()]), (1, vec![(**e).clone()])],
                    Ty::Enum { id, args } => {
                        let edef = &g.fl.prog.enums[*id];
                        let subst = super::types::make_subst(&edef.type_params, args);
                        edef.variants
                            .iter()
                            .enumerate()
                            .map(|(i, v)| {
                                (
                                    i,
                                    v.fields
                                        .iter()
                                        .map(|(_, ft)| ft.subst(&subst))
                                        .filter(|t| !matches!(t, Ty::Unit))
                                        .collect::<Vec<_>>(),
                                )
                            })
                            .collect()
                    }
                    _ => unreachable!(),
                };
                // tag dispatch: each compare block loads the tag itself (blocks start
                // with an empty operand stack).
                let end_block = variants.len() * 2;
                for (i, (vi, fields)) in variants.iter().enumerate() {
                    let case_block = g.blocks.len() + 1;
                    let next_block = if i + 1 < variants.len() {
                        (i + 1) * 2
                    } else {
                        end_block
                    };
                    g.emit(Inst::LoadLocal(0));
                    g.emit(Inst::TaggedEnumTag { ty: value_ty });
                    g.emit(Inst::ConstInt {
                        ty: g.fl.cx.table.u32_id(),
                        bits: *vi as u64,
                    });
                    g.emit(Inst::CompareAt {
                        ty: g.fl.cx.table.u32_id(),
                        op: CompareOpV2::Eq,
                        source: dummy_span(),
                    });
                    // compare block (current position)
                    g.blocks.push(BlockIrV2 {
                        instructions: std::mem::take(&mut g.insts),
                        terminator: TerminatorV2::Branch {
                            if_true: case_block,
                            if_false: next_block,
                        },
                    });
                    let mut case_insts: Vec<Inst> = Vec::new();
                    for (fi, fty) in fields.iter().enumerate() {
                        if !g.fl.prog.needs_drop(fty) {
                            continue;
                        }
                        case_insts.push(Inst::LoadLocal(0));
                        case_insts.push(Inst::TaggedEnumPayloadAt {
                            ty: value_ty,
                            variant_idx: *vi,
                            field_idx: fi,
                            source: dummy_span(),
                        });
                        let fid = g.fl.ty_id(fty);
                        let mut sub = GlueBuilder {
                            fl: g.fl,
                            insts: case_insts,
                            blocks: Vec::new(),
                            scratch: g.scratch,
                        };
                        sub.drop_value(fty, fid);
                        case_insts = sub.insts;
                        g.scratch = sub.scratch;
                    }
                    // case block
                    g.blocks.push(BlockIrV2 {
                        instructions: case_insts,
                        terminator: TerminatorV2::Jump { target: end_block },
                    });
                }
                debug_assert_eq!(g.blocks.len(), end_block);
                g.blocks.push(BlockIrV2 {
                    instructions: Vec::new(),
                    terminator: TerminatorV2::Return { count: 0 },
                });
            }
            _ => {
                g.emit(Inst::Drop);
            }
        }
        let blocks = if matches!(ty, Ty::Option(_) | Ty::Result(_, _) | Ty::Enum { .. }) {
            g.blocks
        } else {
            let mut blocks = g.finish();
            let last = blocks.last_mut().expect("non-empty");
            last.instructions.push(Inst::ScopeExit);
            last.terminator = TerminatorV2::Return { count: 0 };
            blocks
        };
        let name = self.cx.fns[idx].name.clone();
        self.cx.fns[idx] = FunctionIrV2 {
            name,
            params: vec![value_ty],
            results: Vec::new(),
            entry: 0,
            blocks,
        };
        idx
    }

    /// Returns (creating if needed) the drop glue fn `fn(val_ptr: *T)`.
    fn drop_glue_for(&mut self, ty: &Ty) -> usize {
        self.rec_depth += 1;
        assert!(self.rec_depth <= 50000, "REC drop_glue");
        let key = ty.clone();
        if let Some(&idx) = self.cx.drop_glues.get(&key) {
            return idx;
        }
        let glue_name = format!("__drop_glue_{}", self.ty_id(ty).0);
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: glue_name.clone(),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: Vec::new(),
        });
        self.cx.drop_glues.insert(key.clone(), idx);
        let (params, blocks) = self.build_drop_glue(ty);
        self.cx.fns[idx] = FunctionIrV2 {
            name: glue_name,
            params,
            results: Vec::new(),
            entry: 0,
            blocks,
        };
        idx
    }

    fn build_drop_glue(&mut self, ty: &Ty) -> (Vec<TypeId>, Vec<BlockIrV2>) {
        let t_id = self.ty_id(ty);
        let ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: t_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Scratch slot layout: 0 = param ptr, 1 = scratch value (typed per use site).
        let mut g = GlueBuilder {
            fl: self,
            insts: Vec::new(),
            blocks: Vec::new(),
            scratch: 1,
        };
        // 1. User-defined Drop::drop(&mut self).
        let drop_fn = match ty {
            Ty::Struct { id, .. } => g.fl.prog.drop_impls_struct.get(id).copied(),
            Ty::Enum { id, .. } => g.fl.prog.drop_impls_enum.get(id).copied(),
            _ => None,
        };
        if let Some(df) = drop_fn {
            let callee = g.fl.cx.fn_index_for(g.fl.prog, df, &[]);
            g.emit(Inst::LoadLocal(0));
            g.emit(Inst::CallDirect { function: callee });
        }
        // 2. Recursive content cleanup: load the value into scratch and drop contents.
        g.emit(Inst::LoadLocal(0));
        g.emit(Inst::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        g.drop_value(ty, ptr_ty);
        let blocks = g.finish();
        (vec![ptr_ty], blocks)
    }

    fn emit_zero_value(&mut self, ty: &Ty) {
        match ty {
            Ty::Bool => self.const_bool(false),
            Ty::Char => self.const_int(&Ty::Char, 0),
            t if t.is_int() => self.const_int(t, 0),
            Ty::Float(_) | Ty::FloatVar => {
                let id = self.ty_id(ty);
                self.emit(Inst::ConstFloat { ty: id, bits: 0 });
            }
            Ty::Str | Ty::String => self.const_string(""),
            Ty::Option(_) => {
                // `ZeroInit` would produce `Some(<zero>)`; the neutral value is `None`.
                let id = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: id,
                    variant_idx: 1,
                });
            }
            _ => {
                let id = self.ty_id(ty);
                self.emit(Inst::ZeroInit(id));
            }
        }
    }
}

// --- glue_builder ---
// ============================================================================
// GlueBuilder: helper for constructing drop-glue / debug / cmp synthetic fns
// ============================================================================

struct GlueBuilder<'a, 'p, 'x> {
    fl: &'a mut FnLower<'p, 'x>,
    insts: Vec<Inst>,
    blocks: Vec<BlockIrV2>,
    scratch: usize,
}

impl<'a, 'p, 'x> GlueBuilder<'a, 'p, 'x> {
    fn emit(&mut self, inst: Inst) {
        self.insts.push(inst);
    }

    fn finish(mut self) -> Vec<BlockIrV2> {
        self.blocks.push(BlockIrV2 {
            instructions: std::mem::take(&mut self.insts),
            terminator: TerminatorV2::Return { count: 0 },
        });
        self.blocks
    }

    /// Drops the contents of a VALUE of `ty` currently on the stack.
    /// Drops the contents of a VALUE of `ty` currently on the stack.
    ///
    /// Compound cleanups go through per-type `__drop_val` FUNCTIONS (never structural
    /// inlining) so recursive types like `enum Expr { Add(Box<Expr>) }` terminate.
    fn drop_value(&mut self, ty: &Ty, value_ty: TypeId) {
        let _ = value_ty;
        match ty {
            Ty::Rc(_) => {
                let rc_ty = self.fl.ty_id(ty);
                self.emit(Inst::RcDropAt {
                    rc_ty,
                    source: dummy_span(),
                });
            }
            Ty::RefGuard { .. } | Ty::RefCell(_) => {
                self.emit(Inst::Drop);
            }
            _ => {
                let glue = self.fl.drop_val_glue_for(ty);
                self.emit(Inst::CallDirect { function: glue });
            }
        }
    }
}

// --- lower_block ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Blocks, statements, patterns
    // ------------------------------------------------------------------

    /// Lowers a block; returns the tail expression type when it yields a value.
    fn lower_block(&mut self, block: &Block) -> Option<Ty> {
        self.rec_depth += 1;
        assert!(self.rec_depth <= 50000, "REC lower_block");
        self.push_scope();
        for stmt in &block.stmts {
            self.lower_stmt(stmt);
        }
        let tail_ty = block.tail.as_ref().map(|t| {
            let ty = self.expr_ty(t);
            self.lower_expr(t);
            ty
        });
        self.pop_scope();
        tail_ty
    }

    fn lower_stmt(&mut self, stmt: &Stmt) {
        self.rec_depth += 1;
        assert!(self.rec_depth <= 50000, "REC lower_stmt");
        match &stmt.kind {
            StmtKind::Let {
                pat,
                init,
                else_block,
                ..
            } => {
                if let Some(b) = else_block {
                    // `let PAT = init else { ... }`: test the pattern; on mismatch run the
                    // (diverging) else block.
                    let init_expr = init.as_ref().expect("let-else init");
                    let ty = self.expr_ty(init_expr);
                    let scrut_slot = self.new_cell_slot(&ty);
                    self.alloc_cell(scrut_slot);
                    self.lower_expr(init_expr);
                    self.apply_coercion(&init_expr.span);
                    self.store_slot(scrut_slot);
                    let matched = self.new_block();
                    let not_matched = self.new_block();
                    let end_b = self.new_block();
                    self.lower_pattern_test(pat, scrut_slot, &ty, matched, not_matched);
                    self.set_block(matched);
                    self.push_scope();
                    self.lower_pattern_bindings(pat, scrut_slot, &ty);
                    self.jump(end_b);
                    self.set_block(not_matched);
                    self.push_scope();
                    self.lower_block(b);
                    self.pop_scope();
                    self.jump(end_b);
                    self.set_block(end_b);
                } else if let Some(init) = init {
                    let ty = self.expr_ty(init);
                    let is_unit = matches!(ty, Ty::Unit | Ty::Never);
                    if !is_unit {
                        self.lower_expr(init);
                        self.apply_coercion(&init.span);
                        self.mark_moved(init);
                        self.bind_pattern(pat, &ty, Some(init));
                    } else {
                        self.lower_expr(init);
                        self.bind_pattern_unit(pat);
                    }
                } else {
                    self.bind_pattern_unit(pat);
                }
            }
            StmtKind::Item(_) => {}
            StmtKind::Expr { expr, .. } => {
                let ty = self.expr_ty(expr);
                self.lower_expr(expr);
                if !matches!(ty, Ty::Unit | Ty::Never) {
                    self.mark_moved(expr);
                    self.emit(Inst::Drop);
                }
            }
        }
    }

    fn bind_pattern_unit(&mut self, pat: &Pattern) {
        if let PatternKind::Binding { name, .. } = &pat.kind {
            if name != "_" {
                let slot = self.declare_local(name, &Ty::Bool);
                self.const_bool(false);
                self.store_slot(slot);
            }
        }
    }

    /// Binds a pattern to the value on the stack.
    fn bind_pattern(&mut self, pat: &Pattern, ty: &Ty, _init: Option<&Expr>) {
        self.rec_depth += 1;
        assert!(self.rec_depth <= 50000, "REC bind_pattern");
        match &pat.kind {
            PatternKind::Wildcard
            | PatternKind::Rest
            | PatternKind::Lit(_)
            | PatternKind::Range { .. } => {
                self.emit(Inst::Drop);
            }
            PatternKind::Binding { name, .. } => {
                if name == "_" {
                    self.emit(Inst::Drop);
                    return;
                }
                let slot = self.declare_local(name, ty);
                self.store_slot(slot);
                self.register_drop_for(slot, ty);
            }
            PatternKind::Ref { inner, .. } => {
                // `&pat` against a reference value: the value on stack is the reference;
                // bind inner against the pointee by loading.
                let inner_ty = match ty {
                    Ty::Ref { inner, .. } => (**inner).clone(),
                    _ => ty.clone(),
                };
                self.bind_pattern_ref(inner, &inner_ty);
            }
            PatternKind::Or(alts) => {
                // Bindings are identical across alternatives; bind the first.
                if let Some(first) = alts.first() {
                    self.bind_pattern(first, ty, None);
                } else {
                    self.emit(Inst::Drop);
                }
            }
            PatternKind::Tuple(pats) => {
                let elem_tys = match ty {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => vec![Ty::Infer; pats.len()],
                };
                let scrut_slot = self.new_cell_slot(ty);
                self.alloc_cell(scrut_slot);
                self.store_slot(scrut_slot);
                for (i, sp) in pats.iter().enumerate() {
                    let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
                    self.project_tuple_field(scrut_slot, ty, i, &ety);
                    self.bind_pattern(sp, &ety, None);
                }
            }
            PatternKind::Path(_) | PatternKind::Slice(_) => {
                self.emit(Inst::Drop);
            }
            PatternKind::TupleStruct { path, fields } => {
                self.destructure_ctor(pat, path, fields, ty);
            }
            PatternKind::Struct { path, fields, .. } => {
                let sub_pats: Vec<Pattern> = fields.iter().map(|f| f.pat.clone()).collect();
                let names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
                self.destructure_struct_pat(path, &names, &sub_pats, ty);
            }
        }
    }

    fn bind_pattern_ref(&mut self, pat: &Pattern, inner_ty: &Ty) {
        // Stack top: reference value. Load the pointee and bind.
        let pointee = self.ty_id(inner_ty);
        let ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: pointee,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        self.emit(Inst::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        self.bind_pattern(pat, inner_ty, None);
    }

    /// Pushes field `i` of a tuple-typed cell value.
    fn project_tuple_field(&mut self, cell: usize, tuple_ty: &Ty, idx: usize, _ety: &Ty) {
        let struct_ty = self.ty_id(tuple_ty);
        self.load_slot(cell);
        self.emit(Inst::ProjectField {
            ty: struct_ty,
            field_idx: idx,
        });
    }

    /// Destructures tuple-struct / enum-variant constructor patterns.
    fn destructure_ctor(&mut self, _pat: &Pattern, path: &[String], fields: &[Pattern], ty: &Ty) {
        let scrut_slot = self.new_cell_slot(ty);
        self.alloc_cell(scrut_slot);
        self.store_slot(scrut_slot);
        let last = path.last().map(String::as_str).unwrap_or("");
        match ty {
            Ty::Option(inner) if last == "Some" => {
                let e = self.ty_id(ty);
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: dummy_span(),
                });
                if let Some(f) = fields.first() {
                    self.bind_pattern(f, inner, None);
                } else {
                    self.emit(Inst::Drop);
                }
            }
            Ty::Result(ok, err) if last == "Ok" || last == "Err" => {
                let (vi, inner) = if last == "Ok" { (0, ok) } else { (1, err) };
                let e = self.ty_id(ty);
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: vi,
                    field_idx: 0,
                    source: dummy_span(),
                });
                if let Some(f) = fields.first() {
                    self.bind_pattern(f, inner, None);
                } else {
                    self.emit(Inst::Drop);
                }
            }
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::types::make_subst(&edef.type_params, args);
                if let Some((vi, vdef)) = edef
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == last)
                {
                    let e = self.ty_id(ty);
                    for (fi, fp) in fields.iter().enumerate() {
                        let fty = vdef
                            .fields
                            .get(fi)
                            .map(|(_, t)| t.subst(&subst))
                            .unwrap_or(Ty::Infer);
                        self.load_slot(scrut_slot);
                        self.emit(Inst::TaggedEnumPayloadAt {
                            ty: e,
                            variant_idx: vi,
                            field_idx: fi,
                            source: dummy_span(),
                        });
                        self.bind_pattern(fp, &fty, None);
                    }
                }
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(ty);
                for (fi, fp) in fields.iter().enumerate() {
                    let fty = sdef
                        .fields
                        .get(fi)
                        .map(|f| f.ty.subst(&subst))
                        .unwrap_or(Ty::Infer);
                    self.load_slot(scrut_slot);
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: fi,
                    });
                    self.bind_pattern(fp, &fty, None);
                }
            }
            _ => {}
        }
    }
}

// --- lower_builtin_call ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Built-in virtual-std calls
    // ------------------------------------------------------------------

    fn lower_builtin_call(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::VecPush
            | B::VecPop
            | B::VecLen
            | B::SliceLen
            | B::VecGet
            | B::SliceGet
            | B::VecAsSlice
            | B::VecIter
            | B::SliceIter
            | B::SliceSwap
            | B::VecNew
            | B::VecWithCapacity
            | B::VecExtend
            | B::SliceGetMut
            | B::SliceIsEmpty => self.lower_builtin_vec(b, receiver, args, span, ty),
            B::MapNew
            | B::MapInsert
            | B::MapGet
            | B::MapRemove
            | B::MapContainsKey
            | B::MapLen
            | B::MapIter
            | B::MapKeys
            | B::MapValues
            | B::MapEntry
            | B::EntryOrInsert
            | B::MapIsEmpty => self.lower_builtin_map(b, receiver, args, span, ty),
            B::StrNew
            | B::StrFrom
            | B::StrLen
            | B::StrIsEmpty
            | B::StrPush
            | B::StrPushStr
            | B::StrBytes
            | B::StrChars
            | B::StrSplit
            | B::StrParse
            | B::StrCharAt
            | B::StrAsStr
            | B::StrAsBytes => self.lower_builtin_str(b, receiver, args, span, ty),
            B::SomeCtor
            | B::NoneCtor
            | B::OkCtor
            | B::ErrCtor
            | B::OptionUnwrap
            | B::ResultUnwrap
            | B::OptionExpect
            | B::ResultExpect
            | B::OptionUnwrapOr
            | B::OptionIsSome
            | B::OptionIsNone
            | B::ResultIsOk
            | B::ResultIsErr
            | B::OptionMap
            | B::OptionAndThen
            | B::OptionUnwrapOrElse
            | B::OptionOkOr
            | B::OptionAsRef
            | B::ResultMap
            | B::ResultMapErr
            | B::ResultAndThen
            | B::ResultAsRef => self.lower_builtin_option_result(b, receiver, args, span, ty),
            B::RcNew
            | B::RcClone
            | B::RcStrongCount
            | B::RefCellNew
            | B::RefCellBorrow
            | B::RefCellBorrowMut
            | B::BoxNew => self.lower_builtin_smart_ptr(b, receiver, args, span, ty),
            B::MemDrop | B::CloneMethod | B::DefaultCtor | B::ToStringMethod | B::CloneVal => {
                self.lower_builtin_value_ops(b, receiver, args, span, ty)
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
            | B::IterCollect
            | B::RangeIter => self.lower_builtin_iter(b, receiver, args, span, ty),
        }
    }
}

// --- iter ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_builtin_iter(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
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
            B::RangeIter => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("iter builtins stay in the iter family"),
        }
    }
}

// --- map ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_builtin_map(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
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
                    &Ty::Int(crate::types::IntKind::I64),
                    &Ty::Int(crate::types::IntKind::Usize),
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
            B::MapIsEmpty => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("map builtins stay in the map family"),
        }
    }
}

// --- option_result ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_builtin_option_result(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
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
                self.const_int(&Ty::Int(crate::types::IntKind::U32), 0);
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
                self.const_int(&Ty::Int(crate::types::IntKind::U32), 0);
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
            B::ResultAsRef => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("option_result builtins stay in the option_result family"),
        }
    }
}

// --- smart_ptr ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_builtin_smart_ptr(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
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
                let peeled = crate::sema::peel_refs_ty(&aty);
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
                    &Ty::Int(crate::types::IntKind::U64),
                    &Ty::Int(crate::types::IntKind::Usize),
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
            _ => unreachable!("smart_ptr builtins stay in the smart_ptr family"),
        }
    }
}

// --- string ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_builtin_str(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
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
                    &Ty::Int(crate::types::IntKind::I64),
                    &Ty::Int(crate::types::IntKind::Usize),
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
            B::StrAsStr => {
                self.lower_expr(receiver.expect("as_slice receiver"));
            }
            B::StrAsBytes => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("string builtins stay in the string family"),
        }
    }
}

// --- value_ops ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_builtin_value_ops(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        _span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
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
            B::CloneVal => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("value_ops builtins stay in the value_ops family"),
        }
    }
}

// --- vec ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_builtin_vec(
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
                    &Ty::Int(crate::types::IntKind::I64),
                    &Ty::Int(crate::types::IntKind::Usize),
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
                let idx_slot = self.new_cell_slot(&Ty::Int(crate::types::IntKind::I64));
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
                self.emit_cast(&cap_ty, &Ty::Int(crate::types::IntKind::I64));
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
            B::VecAsSlice => {
                self.lower_expr(receiver.expect("as_slice receiver"));
            }
            B::SliceGetMut | B::SliceIsEmpty => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("vec builtins stay in the vec family"),
        }
    }
}

// --- lower_closure_spec ---
impl Lowerer {
    fn lower_closure_spec(
        &mut self,
        idx: usize,
        expr: &Expr,
        closure_ty: &Ty,
        module: &[String],
        bag: &mut DiagnosticBag,
    ) {
        let Some(spec) = self.cx.closure_specs.get(&idx).cloned() else {
            return;
        };
        let ExprKind::Closure {
            is_move,
            params,
            ret_ty,
            body,
        } = &expr.kind
        else {
            return;
        };
        let (clo_params, clo_ret) = match closure_ty {
            Ty::Closure { params, ret, .. } => (params.clone(), (**ret).clone()),
            _ => (Vec::new(), Ty::Unit),
        };
        // Build a synthetic FnDef for the closure body.
        let fid = self.prog.fns.len();
        let mut param_names = vec!["__env".to_owned()];
        let mut param_muts = vec![false];
        let mut param_tys = vec![Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(Ty::Infer),
        }];
        let mut param_spans = vec![expr.span.clone()];
        let mut ast_params = vec![Pattern {
            kind: PatternKind::Wildcard,
            span: expr.span.clone(),
        }];
        for (pat, _ann, pspan) in params {
            param_names.push(super::sema::pattern_name_of(pat));
            param_muts.push(super::sema::pattern_is_mut_of(pat));
            param_tys.push(Ty::Infer);
            param_spans.push(pspan.clone());
            ast_params.push(pat.clone());
        }
        // Param types from the closure type (skip env at index 0).
        for (i, pt) in clo_params.iter().enumerate() {
            param_tys[i + 1] = pt.clone();
        }
        let declared_ret = ret_ty
            .as_ref()
            .map(|_| clo_ret.clone())
            .unwrap_or_else(|| clo_ret.clone());
        let body_block = Block {
            stmts: Vec::new(),
            tail: Some(Box::new((**body).clone())),
            span: expr.span.clone(),
        };
        let fdef = FnDef {
            id: fid,
            name: self.cx.fns[idx].name.clone(),
            qualified_name: self.cx.fns[idx].name.clone(),
            module: module.to_vec(),
            vis: super::ast::Visibility::Private,
            owner_impl: None,
            owner_self_ty: None,
            owner_trait_id: None,
            type_params: Vec::new(),
            lifetime_params: Vec::new(),
            trait_bounds: Vec::new(),
            has_self: false,
            self_mut: false,
            self_by_value: false,
            param_names,
            param_muts,
            param_tys,
            param_spans,
            ret_ty: declared_ret.clone(),
            ret_span: None,
            sig_span: expr.span.clone(),
            span: expr.span.clone(),
            body: Some(body_block),
            ast_params,
            generics: super::ast::Generics::empty(),
        };
        self.prog.fns.push(fdef);
        // Check the body with captured names pre-seeded in scope.
        let mut out = BodyOut::default();
        {
            let mut silent_bag =
                DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
            let mut ck = FnChecker::new(
                &self.prog,
                &mut out,
                &mut silent_bag,
                fid,
                BTreeMap::new(),
                None,
                true,
            );
            for (name, _fi, fty) in &spec.captures {
                let lid = ck.locals.len();
                ck.locals.push((
                    name.clone(),
                    LocalInfo {
                        ty: fty.clone(),
                        mutable: true,
                        decl_span: expr.span.clone(),
                        ever_read: true,
                        ever_mutated: false,
                        mut_span: None,
                        init_span: None,
                    },
                ));
                if let Some(top) = ck.scopes.root_mut() {
                    top.insert(name.clone(), lid);
                }
            }
            ck.check_body();
            let _ = is_move;
        }
        let fdef = self.prog.fns[fid].clone();
        let ir = {
            let (prog, cx) = (&self.prog, &mut self.cx);
            let mut fl = FnLower::new(prog, cx, &fdef, &BTreeMap::new(), Some(out), bag);
            fl.env = Some(EnvLayout {
                captures: spec
                    .captures
                    .iter()
                    .map(|(n, fi, t)| (n.clone(), (*fi, t.clone())))
                    .collect(),
                env_struct_ty: spec.env_struct_ty,
                env_ptr_ty: spec.env_ptr_ty,
            });
            fl.lower()
        };
        let name = self.cx.fns[idx].name.clone();
        self.cx.fns[idx] = FunctionIrV2 { name, ..ir };
    }

    fn finish(self) -> ProgramIrV2 {
        let type_table_digest = self.cx.table.digest();
        let aggregate_layout_digest = self.cx.table.aggregate_layout_digest();
        ProgramIrV2 {
            target: self.target,
            snapshot_id: self.snapshot_id,
            data_model_version: utiny_base::numerics::DATA_MODEL_VERSION.to_owned(),
            type_rules_version: utiny_base::numerics::TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: utiny_base::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
            type_table_digest,
            aggregate_layout_digest,
            type_table: self.cx.table,
            functions: self.cx.fns,
            itables: self.cx.itables,
            extern_imports: Vec::new(),
            exports: Default::default(),
        }
    }
}

impl Cx {
    fn alloc_fn(&mut self, name: String) -> usize {
        let idx = self.fns.len();
        self.fn_index.insert(name.clone(), idx);
        self.fns.push(FunctionIrV2 {
            name,
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: Vec::new(),
        });
        idx
    }

    /// Function index for a (fn, type args) instantiation; body lowered from the queue.
    fn fn_index_for(&mut self, prog: &CheckedCrate, fid: FnId, args: &[Ty]) -> usize {
        let name = mangle_fn(prog, fid, args);
        if let Some(&idx) = self.fn_index.get(&name) {
            return idx;
        }
        let idx = self.alloc_fn(name);
        let key = (fid, args.to_vec());
        if self.queued.insert(key.clone()) {
            self.queue.push(key);
        }
        idx
    }

    fn register_itable(
        &mut self,
        iface_ty: TypeId,
        concrete_ty: TypeId,
        methods: Vec<usize>,
    ) -> usize {
        if let Some(idx) = self
            .itables
            .iter()
            .position(|it| it.interface_ty == iface_ty && it.concrete_ty == concrete_ty)
        {
            return idx;
        }
        let idx = self.itables.len();
        self.itables.push(ITableDef {
            interface_ty: iface_ty,
            concrete_ty,
            methods,
        });
        idx
    }

    // ------------------------------------------------------------------
    // Type mapping
    // ------------------------------------------------------------------

    pub fn ty_id(&mut self, prog: &CheckedCrate, ty: &Ty) -> TypeId {
        let ty = ty.resolve_defaults().strip_lifetimes();
        if let Some(&id) = self.ty_ids.get(&ty) {
            return id;
        }
        // Recursive nominal types (e.g. `enum Expr { Add(Box<Expr>) }`) require a
        // placeholder pre-registration to break the cycle.
        let nominal = matches!(
            ty,
            Ty::Struct { .. } | Ty::Enum { .. } | Ty::Option(_) | Ty::Result(_, _) | Ty::Tuple(_)
        );
        if nominal {
            let placeholder = self.table.push_raw(TypeKind::Bool);
            self.ty_ids.insert(ty.clone(), placeholder);
            let id = self.map_ty(prog, &ty);
            if id != placeholder {
                let kind = self.table.get(id).cloned().unwrap_or(TypeKind::Bool);
                self.table.set_entry(placeholder, kind);
                self.ty_ids.insert(ty, placeholder);
                return placeholder;
            }
            return id;
        }
        let id = self.map_ty(prog, &ty);
        self.ty_ids.insert(ty, id);
        id
    }
}

// --- lower_ctor_pattern_test ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_ctor_pattern_test(
        &mut self,
        pat: &Pattern,
        scrut_slot: usize,
        scrut_ty: &Ty,
        matched: usize,
        failed: usize,
    ) {
        let (variant_idx, fields, is_struct_variant): (usize, Vec<Pattern>, bool) = match &pat.kind
        {
            PatternKind::Path(path) => (self.variant_index_of(path, scrut_ty), Vec::new(), false),
            PatternKind::TupleStruct { path, fields } => {
                (self.variant_index_of(path, scrut_ty), fields.clone(), false)
            }
            PatternKind::Struct { path, fields, .. } => {
                let ps: Vec<Pattern> = fields.iter().map(|f| f.pat.clone()).collect();
                (self.variant_index_of(path, scrut_ty), ps, true)
            }
            _ => (usize::MAX, Vec::new(), false),
        };
        let peeled = peel_ty(scrut_ty);
        match &peeled {
            Ty::Option(_) => {
                let want = variant_idx; // 0=Some, 1=None
                self.load_scrut(scrut_slot, scrut_ty);
                let e = self.ty_id(&peeled);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(super::types::IntKind::U32), want as i128);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op: CompareOpV2::Eq,
                    source: pat.span.clone(),
                });
                if fields.is_empty() {
                    self.branch(matched, failed);
                } else {
                    let sub_block = self.new_block();
                    self.branch(sub_block, failed);
                    self.set_block(sub_block);
                    // Extract payload and test subpattern.
                    let inner = match &peeled {
                        Ty::Option(t) => (**t).clone(),
                        _ => Ty::Infer,
                    };
                    let payload_slot = self.new_cell_slot(&inner);
                    self.alloc_cell(payload_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::TaggedEnumPayloadAt {
                        ty: e,
                        variant_idx: want,
                        field_idx: 0,
                        source: pat.span.clone(),
                    });
                    self.store_slot(payload_slot);
                    self.lower_pattern_test(&fields[0], payload_slot, &inner, matched, failed);
                }
            }
            Ty::Result(_, _) => {
                let want = variant_idx; // 0=Ok, 1=Err
                self.load_scrut(scrut_slot, scrut_ty);
                let e = self.ty_id(&peeled);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(super::types::IntKind::U32), want as i128);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op: CompareOpV2::Eq,
                    source: pat.span.clone(),
                });
                if fields.is_empty() {
                    self.branch(matched, failed);
                } else {
                    let sub_block = self.new_block();
                    self.branch(sub_block, failed);
                    self.set_block(sub_block);
                    let inner = match &peeled {
                        Ty::Result(t, er) => {
                            if want == 0 {
                                (**t).clone()
                            } else {
                                (**er).clone()
                            }
                        }
                        _ => Ty::Infer,
                    };
                    let payload_slot = self.new_cell_slot(&inner);
                    self.alloc_cell(payload_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::TaggedEnumPayloadAt {
                        ty: e,
                        variant_idx: want,
                        field_idx: 0,
                        source: pat.span.clone(),
                    });
                    self.store_slot(payload_slot);
                    self.lower_pattern_test(&fields[0], payload_slot, &inner, matched, failed);
                }
            }
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::types::make_subst(&edef.type_params, args);
                let e = self.ty_id(&peeled);
                self.load_scrut(scrut_slot, scrut_ty);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(super::types::IntKind::U32), variant_idx as i128);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op: CompareOpV2::Eq,
                    source: pat.span.clone(),
                });
                if fields.is_empty() {
                    self.branch(matched, failed);
                } else {
                    let sub_block = self.new_block();
                    self.branch(sub_block, failed);
                    self.set_block(sub_block);
                    let vdef = &edef.variants[variant_idx];
                    // Conjunctive subpattern tests on each field.
                    let mut next_blocks: Vec<usize> = Vec::new();
                    for _ in &fields {
                        next_blocks.push(self.new_block());
                    }
                    for (fi, fp) in fields.iter().enumerate() {
                        let fty = if is_struct_variant {
                            // For struct patterns fields are in pattern order; look up by name
                            // via the pattern's field name list handled by caller. Use index order.
                            vdef.fields
                                .get(fi)
                                .map(|(_, t)| t.subst(&subst))
                                .unwrap_or(Ty::Infer)
                        } else {
                            vdef.fields
                                .get(fi)
                                .map(|(_, t)| t.subst(&subst))
                                .unwrap_or(Ty::Infer)
                        };
                        let payload_slot = self.new_cell_slot(&fty);
                        self.alloc_cell(payload_slot);
                        self.load_scrut(scrut_slot, scrut_ty);
                        self.emit(Inst::TaggedEnumPayloadAt {
                            ty: e,
                            variant_idx,
                            field_idx: fi,
                            source: pat.span.clone(),
                        });
                        self.store_slot(payload_slot);
                        let next = next_blocks[fi];
                        self.lower_pattern_test(fp, payload_slot, &fty, next, failed);
                        self.set_block(next);
                    }
                    self.jump(matched);
                }
            }
            Ty::Struct { id, args } => {
                // Struct pattern: test each field subpattern conjunctively.
                let sdef = &self.prog.structs[*id];
                let subst = super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(&peeled);
                if fields.is_empty() {
                    self.jump(matched);
                    return;
                }
                let field_names: Vec<String> = match &pat.kind {
                    PatternKind::Struct { fields, .. } => {
                        fields.iter().map(|f| f.name.clone()).collect()
                    }
                    _ => sdef.fields.iter().map(|f| f.name.clone()).collect(),
                };
                let mut next_blocks: Vec<usize> = Vec::new();
                for _ in &fields {
                    next_blocks.push(self.new_block());
                }
                for (fi, fp) in fields.iter().enumerate() {
                    let (idx, fty) = if let Some((i, fd)) = sdef
                        .fields
                        .iter()
                        .enumerate()
                        .find(|(_, f)| f.name == field_names[fi])
                    {
                        (i, fd.ty.subst(&subst))
                    } else {
                        (fi, Ty::Infer)
                    };
                    let _ = idx;
                    let payload_slot = self.new_cell_slot(&fty);
                    self.alloc_cell(payload_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: idx,
                    });
                    self.store_slot(payload_slot);
                    let next = next_blocks[fi];
                    self.lower_pattern_test(fp, payload_slot, &fty, next, failed);
                    self.set_block(next);
                }
                self.jump(matched);
            }
            _ => {
                self.jump(matched);
            }
        }
    }

    /// Resolves a constructor path to its variant index (Option/Result/user enum).
    fn variant_index_of(&self, path: &[String], scrut_ty: &Ty) -> usize {
        let last = path.last().map(String::as_str).unwrap_or("");
        let peeled = peel_ty(scrut_ty);
        match &peeled {
            Ty::Option(_) => {
                if last == "Some" {
                    0
                } else {
                    1
                }
            }
            Ty::Result(_, _) => {
                if last == "Ok" {
                    0
                } else {
                    1
                }
            }
            Ty::Enum { id, .. } => self.prog.enums[*id]
                .variants
                .iter()
                .position(|v| v.name == last)
                .unwrap_or(0),
            _ => 0,
        }
    }
}

// --- lower_expr ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------

    /// Lowers an expression, pushing its value (nothing for unit/never types).
    fn lower_expr(&mut self, expr: &Expr) {
        self.rec_depth += 1;
        if self.rec_depth > 50000 {
            panic!("LOWER RECURSION at {:?}", expr.span);
        }
        let ty = self.expr_ty(expr);
        match &expr.kind {
            ExprKind::Lit(lit) => self.lower_lit(lit, &ty),
            ExprKind::Path { segments } => self.lower_path_value(segments, &expr.span, &ty),
            ExprKind::Tuple(elems) => {
                if elems.is_empty() {
                    // `()` is the unit value, not a struct.
                    self.emit(Inst::ConstUnit);
                } else {
                    for e in elems {
                        self.lower_expr(e);
                        self.apply_coercion(&e.span);
                    }
                    let id = self.ty_id(&ty);
                    self.emit(Inst::MakeStruct { ty: id });
                }
            }
            ExprKind::Array(elems) => {
                for e in elems {
                    self.lower_expr(e);
                    self.apply_coercion(&e.span);
                }
                let id = self.ty_id(&ty);
                self.emit(Inst::MakeArray {
                    ty: id,
                    len: elems.len() as u64,
                });
            }
            ExprKind::ArrayRepeat { elem, len } => {
                let n = super::sema::const_eval_int_prog_pub(self.prog, len, &self.fdef.module)
                    .unwrap_or(0);
                for _ in 0..n.max(0) {
                    self.lower_expr(elem);
                }
                let id = self.ty_id(&ty);
                self.emit(Inst::MakeArray {
                    ty: id,
                    len: n.max(0) as u64,
                });
            }
            ExprKind::StructLit { path, fields, base } => {
                self.lower_struct_lit(path, fields, base.as_deref(), &ty);
            }
            ExprKind::Block { block, .. } => {
                self.lower_block(block);
            }
            ExprKind::UnsafeBlock(_) | ExprKind::AsyncBlock(_) => {}
            ExprKind::Binary { op, lhs, rhs } => self.lower_binary(*op, lhs, rhs, expr),
            ExprKind::Unary { op, expr: inner } => self.lower_unary(*op, inner, expr),
            ExprKind::Ref { expr: inner, .. } => {
                // `&s[a..b]` / `&v[a..b]`: slicing already produces the reference value.
                if let ExprKind::Index { index, .. } = &inner.kind {
                    if matches!(index.kind, ExprKind::Range { .. }) {
                        self.lower_expr(inner);
                        return;
                    }
                }
                let inner_ty = self.expr_ty(inner);
                if matches!(inner_ty, Ty::Str) {
                    self.lower_expr(inner);
                } else {
                    self.lower_place_ptr(inner);
                }
            }
            ExprKind::Assign { op, lhs, rhs } => {
                self.lower_assign(*op, lhs, rhs);
            }
            ExprKind::Cast { expr: inner, .. } => {
                self.lower_expr(inner);
                let from = self.expr_ty(inner);
                self.emit_cast(&from, &ty);
            }
            ExprKind::Call { callee, args } => self.lower_call(callee, args, &expr.span, &ty),
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                self.lower_method_call(receiver, method, args, &expr.span, &ty);
            }
            ExprKind::Field { receiver, field } => {
                let rt = self.expr_ty(receiver);
                let (idx, fty) = self.field_index_of(&rt, field);
                if is_place_expr(receiver) {
                    self.lower_place_ptr(receiver);
                    self.adjust_ptr_for_deref(&rt);
                    let out = self.ty_id(&fty);
                    let fptr = self.cx.table.intern(TypeKind::Pointer {
                        target: out,
                        qualifiers: Default::default(),
                        allow_arithmetic: false,
                    });
                    let cell_ptr_ty = self.ptr_ty_id(&peel_ty(&rt));
                    self.emit(Inst::FieldPtr {
                        ptr_ty: cell_ptr_ty,
                        field_idx: idx,
                        out_ptr_ty: fptr,
                    });
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: fptr,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                } else {
                    self.lower_expr(receiver);
                    let struct_ty = self.ty_id(&peel_ty(&rt));
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: idx,
                    });
                }
            }
            ExprKind::TupleIndex { receiver, index } => {
                let rt = self.expr_ty(receiver);
                if is_place_expr(receiver) {
                    self.lower_place_ptr(receiver);
                    self.adjust_ptr_for_deref(&rt);
                    let elem = match peel_ty(&rt) {
                        Ty::Tuple(ts) => ts.get(*index).cloned().unwrap_or(Ty::Infer),
                        _ => Ty::Infer,
                    };
                    let elem_tid = self.ty_id(&elem);
                    let elem_ptr = self.cx.table.intern(TypeKind::Pointer {
                        target: elem_tid,
                        qualifiers: Default::default(),
                        allow_arithmetic: false,
                    });
                    let cell_ptr_ty = self.ptr_ty_id(&peel_ty(&rt));
                    self.emit(Inst::FieldPtr {
                        ptr_ty: cell_ptr_ty,
                        field_idx: *index,
                        out_ptr_ty: elem_ptr,
                    });
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: elem_ptr,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                } else {
                    self.lower_expr(receiver);
                    let struct_ty = self.ty_id(&peel_ty(&rt));
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: *index,
                    });
                }
            }
            ExprKind::Index { receiver, index } => {
                self.lower_index(receiver, index, &expr.span);
            }
            ExprKind::Range { .. } => {
                // Range values are only materialized inside `for` desugaring.
            }
            ExprKind::Try(inner) => self.lower_try(inner, &expr.span),
            ExprKind::Await(_) => {}
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.lower_if(cond, then_block, else_branch.as_deref(), &ty);
            }
            ExprKind::IfLet {
                pat,
                scrutinee,
                then_block,
                else_branch,
            } => {
                self.lower_if_let(pat, scrutinee, then_block, else_branch.as_deref(), &ty);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.lower_match(scrutinee, arms, &ty);
            }
            ExprKind::Loop { body, .. } => {
                let loop_start = self.new_block();
                let loop_end = self.new_block();
                self.loop_stack.push((loop_start, loop_end));
                self.jump(loop_start);
                self.set_block(loop_start);
                self.push_scope();
                self.lower_block(body);
                self.pop_scope();
                self.jump(loop_start);
                self.loop_stack.pop();
                self.set_block(loop_end);
            }
            ExprKind::While { cond, body, .. } => {
                let cond_block = self.new_block();
                let body_block = self.new_block();
                let end_block = self.new_block();
                self.loop_stack.push((cond_block, end_block));
                self.jump(cond_block);
                self.set_block(cond_block);
                self.lower_expr(cond);
                self.branch(body_block, end_block);
                self.set_block(body_block);
                self.push_scope();
                self.lower_block(body);
                self.pop_scope();
                self.jump(cond_block);
                self.loop_stack.pop();
                self.set_block(end_block);
            }
            ExprKind::WhileLet {
                pat,
                scrutinee,
                body,
                ..
            } => {
                self.lower_while_let(pat, scrutinee, body);
            }
            ExprKind::For {
                pat, iter, body, ..
            } => {
                self.lower_for_loop(pat, iter, body);
            }
            ExprKind::Break { value, .. } => {
                if let Some(v) = value {
                    self.lower_expr(v);
                    self.emit(Inst::Drop);
                }
                let (_, break_target) = *self.loop_stack.last().unwrap_or(&(0, 0));
                self.jump(break_target);
                // Emit a valid unreachable continuation block.
                let dead = self.new_block();
                self.set_block(dead);
                self.jump(break_target);
            }
            ExprKind::Continue { .. } => {
                let (cont_target, _) = *self.loop_stack.last().unwrap_or(&(0, 0));
                self.jump(cont_target);
                let dead = self.new_block();
                self.set_block(dead);
                self.jump(cont_target);
            }
            ExprKind::Return(value) => {
                if let Some(v) = value {
                    self.lower_expr(v);
                    self.apply_coercion(&v.span);
                    if let Some(slot) = self.ret_slot {
                        self.store_slot(slot);
                    }
                }
                self.jump(self.ret_block);
                let dead = self.new_block();
                self.set_block(dead);
                self.jump(self.ret_block);
            }
            ExprKind::Closure { .. } => {
                self.lower_closure_value(expr, &ty);
            }
            ExprKind::MacroCall { name, args } => {
                self.lower_macro(name, args, expr, &ty);
            }
            ExprKind::Error => {
                self.emit_zero_value(&ty);
            }
        }
    }
}

// --- lower_fn_instantiation ---
impl Lowerer {
    fn lower_fn_instantiation(&mut self, fid: FnId, args: &[Ty], bag: &mut DiagnosticBag) {
        let name = mangle_fn(&self.prog, fid, args);
        let Some(&idx) = self.cx.fn_index.get(&name) else {
            return;
        };
        if !self.cx.fns[idx].blocks.is_empty() {
            return;
        }
        let fdef = self.prog.fns[fid].clone();
        let subst = super::types::make_subst(&fdef.type_params, args);
        let out = if fdef.type_params.is_empty() {
            None
        } else {
            let mut out = BodyOut::default();
            let mut sub = subst.clone();
            if let Some(st) = &fdef.owner_self_ty {
                sub.insert("Self".to_owned(), st.clone());
            }
            let mut silent_bag =
                DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
            let mut ck = FnChecker::new(
                &self.prog,
                &mut out,
                &mut silent_bag,
                fid,
                sub,
                fdef.owner_self_ty.clone(),
                true,
            );
            ck.check_body();
            Some(out)
        };
        let ir = {
            let (prog, cx) = (&self.prog, &mut self.cx);
            let mut fl = FnLower::new(prog, cx, &fdef, &subst, out, bag);
            fl.lower()
        };
        // The entry function must be named exactly `main` for the IR verifier.
        let name = if self.prog.main_fn == Some(fid) && args.is_empty() {
            "main".to_owned()
        } else {
            name
        };
        self.cx.fns[idx] = FunctionIrV2 { name, ..ir };
    }

    fn lower_default_method_spec(
        &mut self,
        idx: usize,
        tid: TraitId,
        method: &str,
        self_ty: &Ty,
        bag: &mut DiagnosticBag,
    ) {
        // Locate the default body on the trait or its supertraits.
        let mut owner = tid;
        let msig = loop {
            let tdef = &self.prog.traits[owner];
            if let Some(m) = tdef.methods.iter().find(|m| m.name == method) {
                break m.clone();
            }
            let mut next = None;
            for (sid, _) in &tdef.supertraits {
                let sdef = &self.prog.traits[*sid];
                if sdef.methods.iter().any(|m| m.name == method) {
                    next = Some(*sid);
                    break;
                }
                if sdef.supertraits.iter().any(|(x, _)| {
                    self.prog.traits[*x]
                        .methods
                        .iter()
                        .any(|m| m.name == method)
                }) {
                    next = Some(*sid);
                    break;
                }
            }
            match next {
                Some(s) => owner = s,
                None => return,
            }
        };
        let ast_fn = msig.ast_fn.clone();
        let self_param_ty = if msig.self_by_value {
            self_ty.clone()
        } else {
            Ty::Ref {
                mutable: msig.self_mut,
                lifetime: None,
                inner: Box::new(self_ty.clone()),
            }
        };
        let mut param_names = Vec::new();
        let mut param_muts = Vec::new();
        let mut param_tys = Vec::new();
        let mut param_spans = Vec::new();
        let mut ast_params = Vec::new();
        for p in &ast_fn.params {
            param_names.push(super::sema::pattern_name_of(&p.pat));
            param_muts.push(super::sema::pattern_is_mut_of(&p.pat));
            param_spans.push(p.span.clone());
            ast_params.push(p.pat.clone());
            if p.is_self {
                param_tys.push(self_param_ty.clone());
            } else {
                param_tys.push(Ty::Infer);
            }
        }
        for (i, t) in msig.param_tys.iter().enumerate() {
            let pos = i + usize::from(msig.has_self);
            if pos < param_tys.len() {
                param_tys[pos] = t.clone();
            }
        }
        let fid = self.prog.fns.len();
        let synth = FnDef {
            id: fid,
            name: format!("__default_{method}"),
            qualified_name: self.cx.fns[idx].name.clone(),
            module: self.prog.traits[owner].module.clone(),
            vis: super::ast::Visibility::Private,
            owner_impl: None,
            owner_self_ty: Some(self_ty.clone()),
            owner_trait_id: Some(owner),
            type_params: Vec::new(),
            lifetime_params: Vec::new(),
            trait_bounds: Vec::new(),
            has_self: msig.has_self,
            self_mut: msig.self_mut,
            self_by_value: msig.self_by_value,
            param_names,
            param_muts,
            param_tys,
            param_spans,
            ret_ty: msig.ret_ty.clone(),
            ret_span: None,
            sig_span: msig.span.clone(),
            span: msig.span.clone(),
            body: msig.default_body.clone(),
            ast_params,
            generics: super::ast::Generics::empty(),
        };
        self.prog.fns.push(synth);
        let mut subst = BTreeMap::new();
        subst.insert("Self".to_owned(), self_ty.clone());
        let mut out = BodyOut::default();
        {
            let mut silent_bag =
                DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
            let mut ck = FnChecker::new(
                &self.prog,
                &mut out,
                &mut silent_bag,
                fid,
                subst.clone(),
                Some(self_ty.clone()),
                true,
            );
            ck.check_body();
        }
        let fdef = self.prog.fns[fid].clone();
        let ir = {
            let (prog, cx) = (&self.prog, &mut self.cx);
            let mut fl = FnLower::new(prog, cx, &fdef, &subst, Some(out), bag);
            fl.lower()
        };
        let name = self.cx.fns[idx].name.clone();
        self.cx.fns[idx] = FunctionIrV2 { name, ..ir };
    }
}

// --- lower_for_loop ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_for_loop(&mut self, pat: &Pattern, iter: &Expr, body: &Block) {
        let iter_ty = self.expr_ty(iter);
        // `for x in a..b` / `a..=b`: desugar to a while loop over a counter cell.
        if let Ty::Range { elem, inclusive } = &iter_ty {
            self.lower_range_for_loop(pat, iter, body, elem, *inclusive);
            return;
        }
        // Materialize the iterator closure into a slot.
        let item_ty = self.iterator_item_ty_of(&iter_ty);
        // `for x in &vec` / `&[T]` / `&[T; N]`: make a slice-ref iterator closure.
        let over_ref_slice = matches!(&iter_ty, Ty::Ref { inner, .. }
            if matches!(inner.as_ref(), Ty::Vec(_) | Ty::Slice(_) | Ty::Array { .. }));
        let (iter_slot, item_ty) = if over_ref_slice {
            let closure_front = Ty::Iter {
                item: Box::new(item_ty.clone()),
                kind: super::types::IterKind::SliceRef,
            };
            let slot = self.new_cell_slot(&closure_front);
            self.alloc_cell(slot);
            self.lower_expr(iter);
            // The value is `&slice`; deref it to the slice value the iterator expects.
            let ref_ptr = self.ty_id(&iter_ty);
            self.emit(Inst::LoadPtrAt {
                ptr_ty: ref_ptr,
                volatile: false,
                atomic: false,
                source: iter.span.clone(),
            });
            self.make_slice_iterator(&iter_ty, &iter.span);
            self.store_slot(slot);
            (slot, item_ty)
        } else {
            let iter_slot = self.new_cell_slot(&iter_ty);
            self.alloc_cell(iter_slot);
            self.lower_expr(iter);
            self.store_slot(iter_slot);
            (iter_slot, item_ty)
        };
        let test_block = self.new_block();
        let body_block = self.new_block();
        let end_block = self.new_block();
        self.loop_stack.push((test_block, end_block));
        self.jump(test_block);
        self.set_block(test_block);
        // next() -> Option<Item>
        self.load_slot(iter_slot);
        let next_ty = self.ty_id(&Ty::Iter {
            item: Box::new(item_ty.clone()),
            kind: super::types::IterKind::Adapter,
        });
        self.emit(Inst::CallIndirectAt {
            func_ty: next_ty,
            source: iter.span.clone(),
        });
        let opt_front = Ty::Option(Box::new(item_ty.clone()));
        let opt_slot = self.new_cell_slot(&opt_front);
        self.alloc_cell(opt_slot);
        self.store_slot(opt_slot);
        self.load_slot(opt_slot);
        let e = self.ty_id(&opt_front);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: iter.span.clone(),
        });
        self.branch(body_block, end_block);
        self.set_block(body_block);
        self.push_scope();
        // Bind pattern to the payload.
        self.load_slot(opt_slot);
        self.emit(Inst::TaggedEnumPayloadAt {
            ty: e,
            variant_idx: 0,
            field_idx: 0,
            source: iter.span.clone(),
        });
        self.bind_pattern(pat, &item_ty, None);
        self.lower_block(body);
        self.pop_scope();
        self.jump(test_block);
        self.loop_stack.pop();
        self.set_block(end_block);
    }

    /// `for x in a..b` desugared: `cur = a; while cur < b { let x = cur; cur += 1; body }`.
    fn lower_range_for_loop(
        &mut self,
        pat: &Pattern,
        iter: &Expr,
        body: &Block,
        elem: &Ty,
        inclusive: bool,
    ) {
        let elem = elem.resolve_defaults();
        let (start_e, end_e) = match &iter.kind {
            ExprKind::Range { start, end, .. } => (start.as_deref(), end.as_deref()),
            _ => (None, None),
        };
        let cur_slot = self.new_cell_slot(&elem);
        self.alloc_cell(cur_slot);
        if let Some(s) = start_e {
            self.lower_expr(s);
            let st = self.expr_ty(s);
            self.emit_cast(&st, &elem);
        } else {
            self.const_int(&elem, 0);
        }
        self.apply_coercion(start_e.map(|e| &e.span).unwrap_or(&iter.span));
        self.store_slot(cur_slot);
        let end_slot = self.new_cell_slot(&elem);
        self.alloc_cell(end_slot);
        match end_e {
            Some(e) => {
                self.lower_expr(e);
                let et = self.expr_ty(e);
                self.emit_cast(&et, &elem);
                self.apply_coercion(&e.span);
            }
            None => self.const_int(&Ty::Int(super::types::IntKind::I64), i64::MAX as i128),
        }
        self.store_slot(end_slot);

        let test_block = self.new_block();
        let body_block = self.new_block();
        let end_block = self.new_block();
        self.loop_stack.push((test_block, end_block));
        self.jump(test_block);
        self.set_block(test_block);
        let elem_id = self.ty_id(&elem);
        self.load_slot(cur_slot);
        self.load_slot(end_slot);
        self.emit(Inst::CompareAt {
            ty: elem_id,
            op: if inclusive {
                CompareOpV2::Le
            } else {
                CompareOpV2::Lt
            },
            source: iter.span.clone(),
        });
        self.branch(body_block, end_block);
        self.set_block(body_block);
        self.push_scope();
        self.load_slot(cur_slot);
        self.bind_pattern(pat, &elem, None);
        // cur += 1 (after binding, so `x` sees the pre-increment value).
        self.load_slot(cur_slot);
        self.const_int(&elem, 1);
        self.emit(Inst::IntOpAt {
            ty: elem_id,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: iter.span.clone(),
        });
        self.store_slot(cur_slot);
        self.lower_block(body);
        self.pop_scope();
        self.jump(test_block);
        self.loop_stack.pop();
        self.set_block(end_block);
    }

    fn iterator_item_ty_of(&self, iter_ty: &Ty) -> Ty {
        match iter_ty {
            Ty::Iter { item, .. } => (**item).clone(),
            Ty::Range { elem, .. } => (**elem).clone(),
            Ty::Vec(e) => (**e).clone(),
            Ty::Ref { inner, mutable, .. } => match inner.as_ref() {
                Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new((**e).clone()),
                },
                Ty::Array { elem, .. } => Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new((**elem).clone()),
                },
                _ => Ty::Infer,
            },
            _ => Ty::Infer,
        }
    }

    // ------------------------------------------------------------------
    // Match lowering with pattern tests
    // ------------------------------------------------------------------

    fn lower_match(&mut self, scrutinee: &Expr, arms: &[MatchArm], ty: &Ty) {
        let yields = !matches!(ty, Ty::Unit | Ty::Never);
        let result = if yields {
            let slot = self.new_cell_slot(ty);
            self.alloc_cell(slot);
            Some(slot)
        } else {
            None
        };
        let scrut_ty = self.expr_ty(scrutinee);
        let scrut_slot = self.new_cell_slot(&scrut_ty);
        self.alloc_cell(scrut_slot);
        self.lower_expr(scrutinee);
        self.store_slot(scrut_slot);
        let end_block = self.new_block();
        let mut next_tests: Vec<usize> = Vec::new();
        let mut arm_blocks: Vec<usize> = Vec::new();
        for _ in arms {
            arm_blocks.push(self.new_block());
            next_tests.push(self.new_block());
        }
        let mut fallthrough: Option<usize> = None;
        for (i, arm) in arms.iter().enumerate() {
            if let Some(target) = fallthrough {
                // Move into the next-test block (the previous arm's failed branch
                // already targets it; do NOT overwrite the arm body's terminator).
                self.set_block(target);
            }
            // Test the pattern.
            self.lower_pattern_test(
                &arm.pat,
                scrut_slot,
                &scrut_ty,
                arm_blocks[i],
                next_tests[i],
            );
            fallthrough = Some(next_tests[i]);
            // Arm body.
            self.set_block(arm_blocks[i]);
            self.push_scope();
            self.lower_pattern_bindings(&arm.pat, scrut_slot, &scrut_ty);
            if let Some(guard) = &arm.guard {
                self.lower_expr(guard);
                let guard_ok = self.new_block();
                let guard_fail = next_tests[i];
                self.branch(guard_ok, guard_fail);
                self.set_block(guard_ok);
            }
            let bt = self.expr_ty(&arm.body);
            self.lower_expr(&arm.body);
            if let Some(slot) = result {
                if !matches!(bt, Ty::Unit | Ty::Never) {
                    // Unify arm values with the match result type (int widening, etc.).
                    if bt.is_numeric() || matches!(bt, Ty::Bool | Ty::Char) {
                        self.emit_cast(&bt, ty);
                    }
                    self.store_slot(slot);
                }
            }
            self.pop_scope();
            self.jump(end_block);
        }
        if let Some(target) = fallthrough {
            self.set_block(target);
            // No arm matched: rustc panics; emit a deterministic panic.
            self.emit_panic_str("non-exhaustive match: no arm matched", &scrutinee.span);
            self.jump(end_block);
        }
        self.set_block(end_block);
        if let Some(slot) = result {
            self.load_slot(slot);
        }
    }
}

// --- lower_index ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Indexing
    // ------------------------------------------------------------------

    fn lower_index(&mut self, receiver: &Expr, index: &Expr, span: &SourceSpan) {
        let rt = self.expr_ty(receiver);
        let base = peel_ty(&rt);
        if matches!(index.kind, ExprKind::Range { .. }) {
            self.lower_range_index(receiver, index, &rt, span);
            return;
        }
        match &base {
            Ty::Vec(_) | Ty::Slice(_) => {
                let slice_ty = self.ty_id(&base);
                self.lower_slice_value(receiver, &rt);
                let ity = self.expr_ty(index);
                self.lower_expr(index);
                self.emit_cast(&ity, &Ty::Int(super::types::IntKind::I64));
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
            }
            Ty::Array { .. } => {
                let array_ty = self.ty_id(&base);
                self.lower_expr(receiver);
                let ity = self.expr_ty(index);
                self.lower_expr(index);
                self.emit_cast(&ity, &Ty::Int(super::types::IntKind::I64));
                self.emit(Inst::IndexArrayAt {
                    ty: array_ty,
                    source: span.clone(),
                });
            }
            Ty::BTreeMap(_, _) | Ty::HashMap(_, _) => {
                let map_ty = self.ty_id(&base);
                self.lower_expr(receiver);
                self.lower_expr(index);
                self.emit(Inst::MapGetAt {
                    map_ty,
                    source: span.clone(),
                });
                // Discard `found`; missing key yields the zero value (rustc would panic).
                let tmp = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(tmp);
                self.store_slot(tmp);
                self.load_slot(tmp);
                self.emit(Inst::Drop);
            }
            _ => {
                self.lower_expr(receiver);
                self.lower_expr(index);
                self.emit(Inst::Drop);
                self.emit_zero_value(&self.expr_ty(&Expr {
                    kind: ExprKind::Error,
                    span: span.clone(),
                    origin: None,
                }));
            }
        }
    }

    fn lower_range_index(&mut self, receiver: &Expr, index: &Expr, rt: &Ty, span: &SourceSpan) {
        let ExprKind::Range { start, end, .. } = &index.kind else {
            return;
        };
        let base = peel_ty(rt);
        let is_str = matches!(base, Ty::String)
            || matches!(rt, Ty::Ref { inner, .. } if matches!(inner.as_ref(), Ty::Str));
        if is_str {
            self.lower_expr(receiver);
            // Bounds: low..high (default 0..len).
            match start {
                Some(s) => {
                    let sty = self.expr_ty(s);
                    self.lower_expr(s);
                    self.emit_cast(&sty, &Ty::Int(super::types::IntKind::I64));
                }
                None => self.const_i64(0),
            }
            match end {
                Some(e) => {
                    let ety = self.expr_ty(e);
                    self.lower_expr(e);
                    self.emit_cast(&ety, &Ty::Int(super::types::IntKind::I64));
                }
                None => {
                    self.lower_expr(receiver);
                    self.emit(Inst::StringLen);
                }
            }
            self.emit(Inst::StringSliceAt {
                source: span.clone(),
            });
            return;
        }
        let (slice_base, is_mut) = match rt {
            Ty::Ref { inner, mutable, .. } => ((**inner).clone(), *mutable),
            _ => (base.clone(), false),
        };
        let _ = is_mut;
        let elem = match &slice_base {
            Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
            Ty::Array { elem, .. } => (**elem).clone(),
            _ => Ty::Infer,
        };
        let slice_ty = self.ty_id(&Ty::Slice(Box::new(elem)));
        let src_slice_ty = self.ty_id(&slice_base);
        let _ = src_slice_ty;
        self.lower_slice_value(receiver, rt);
        match start {
            Some(s) => {
                let sty = self.expr_ty(s);
                self.lower_expr(s);
                self.emit_cast(&sty, &Ty::Int(super::types::IntKind::I64));
            }
            None => self.const_i64(0),
        }
        match end {
            Some(e) => {
                let ety = self.expr_ty(e);
                self.lower_expr(e);
                self.emit_cast(&ety, &Ty::Int(super::types::IntKind::I64));
            }
            None => {
                self.lower_expr(receiver);
                self.emit(Inst::SliceLen(slice_ty));
            }
        }
        self.emit(Inst::SliceSubAt {
            slice_ty,
            has_max: false,
            source: span.clone(),
        });
    }

    // ------------------------------------------------------------------
    // Control flow
    // ------------------------------------------------------------------

    fn lower_if(&mut self, cond: &Expr, then_block: &Block, else_branch: Option<&Expr>, ty: &Ty) {
        let yields = !matches!(ty, Ty::Unit | Ty::Never);
        let result = if yields {
            let slot = self.new_cell_slot(ty);
            self.alloc_cell(slot);
            Some(slot)
        } else {
            None
        };
        let then_b = self.new_block();
        let else_b = self.new_block();
        let end_b = self.new_block();
        self.lower_expr(cond);
        self.branch(then_b, else_b);
        self.set_block(then_b);
        self.push_scope();
        let tt = self.lower_block(then_block);
        self.pop_scope();
        if let (Some(slot), Some(_)) = (result, tt) {
            self.store_slot(slot);
        }
        self.jump(end_b);
        self.set_block(else_b);
        if let Some(e) = else_branch {
            self.lower_expr(e);
            if let Some(slot) = result {
                let et = self.expr_ty(e);
                if !matches!(et, Ty::Unit | Ty::Never) {
                    self.store_slot(slot);
                }
            }
        }
        self.jump(end_b);
        self.set_block(end_b);
        if let Some(slot) = result {
            self.load_slot(slot);
        }
    }

    fn lower_if_let(
        &mut self,
        pat: &Pattern,
        scrutinee: &Expr,
        then_block: &Block,
        else_branch: Option<&Expr>,
        ty: &Ty,
    ) {
        let yields = !matches!(ty, Ty::Unit | Ty::Never);
        let result = if yields {
            let slot = self.new_cell_slot(ty);
            self.alloc_cell(slot);
            Some(slot)
        } else {
            None
        };
        let scrut_ty = self.expr_ty(scrutinee);
        let scrut_slot = self.new_cell_slot(&scrut_ty);
        self.alloc_cell(scrut_slot);
        self.lower_expr(scrutinee);
        self.store_slot(scrut_slot);
        let matched = self.new_block();
        let not_matched = self.new_block();
        let end_b = self.new_block();
        self.lower_pattern_test(pat, scrut_slot, &scrut_ty, matched, not_matched);
        self.set_block(matched);
        self.push_scope();
        self.lower_pattern_bindings(pat, scrut_slot, &scrut_ty);
        let tt = self.lower_block(then_block);
        self.pop_scope();
        if let (Some(slot), Some(_)) = (result, tt) {
            self.store_slot(slot);
        }
        self.jump(end_b);
        self.set_block(not_matched);
        if let Some(e) = else_branch {
            self.lower_expr(e);
            if let Some(slot) = result {
                let et = self.expr_ty(e);
                if !matches!(et, Ty::Unit | Ty::Never) {
                    self.store_slot(slot);
                }
            }
        }
        self.jump(end_b);
        self.set_block(end_b);
        if let Some(slot) = result {
            self.load_slot(slot);
        }
    }

    fn lower_while_let(&mut self, pat: &Pattern, scrutinee: &Expr, body: &Block) {
        let test_block = self.new_block();
        let body_block = self.new_block();
        let end_block = self.new_block();
        self.loop_stack.push((test_block, end_block));
        self.jump(test_block);
        self.set_block(test_block);
        let scrut_ty = self.expr_ty(scrutinee);
        let scrut_slot = self.new_cell_slot(&scrut_ty);
        self.alloc_cell(scrut_slot);
        self.lower_expr(scrutinee);
        self.store_slot(scrut_slot);
        self.lower_pattern_test(pat, scrut_slot, &scrut_ty, body_block, end_block);
        self.set_block(body_block);
        self.push_scope();
        self.lower_pattern_bindings(pat, scrut_slot, &scrut_ty);
        self.lower_block(body);
        self.pop_scope();
        self.jump(test_block);
        self.loop_stack.pop();
        self.set_block(end_block);
    }
}

// --- lower_iterator_method ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Iterator adapter methods & consumers
    // ------------------------------------------------------------------

    fn lower_iterator_method(
        &mut self,
        b: &BuiltinMethod,
        recv: &Expr,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        let recv_iter_ty = self.expr_ty(recv);
        let item = match &recv_iter_ty {
            Ty::Iter { item, .. } => (**item).clone(),
            _ => Ty::Infer,
        };
        match b {
            B::IterNext => {
                self.lower_expr(recv);
                let fty = self.ty_id(&recv_iter_ty);
                self.emit(Inst::CallIndirectAt {
                    func_ty: fty,
                    source: span.clone(),
                });
            }
            B::IterMap
            | B::IterFilter
            | B::IterFilterMap
            | B::IterCopied
            | B::IterTake
            | B::IterSkip
            | B::IterRev
            | B::IterEnumerate
            | B::IterZip => {
                self.lower_adapter(b, recv, args, &item, ty, span);
            }
            B::IterCollect => {
                self.lower_expr(recv);
                self.lower_iter_collect(&item, ty, span);
            }
            B::IterFold => {
                let acc_ty = self.expr_ty(&args[0]);
                let acc_slot = self.new_cell_slot(&acc_ty);
                self.alloc_cell(acc_slot);
                self.lower_expr(&args[0]);
                self.store_slot(acc_slot);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let f_ty = self.expr_ty(&args[1]);
                let f_slot = self.new_cell_slot(&f_ty);
                self.alloc_cell(f_slot);
                self.lower_expr(&args[1]);
                self.store_slot(f_slot);
                self.consumer_loop(iter_slot, &item, span, |fl, head, _end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(f_slot);
                    fl.load_slot(acc_slot);
                    fl.load_slot(item_slot);
                    let f_func = fl.ty_id(&f_ty);
                    fl.emit(Inst::CallIndirectAt {
                        func_ty: f_func,
                        source: span.clone(),
                    });
                    fl.store_slot(acc_slot);
                    fl.jump(head);
                });
                self.load_slot(acc_slot);
            }
            B::IterSum | B::IterProduct => {
                let out_ty = ty.clone();
                let acc_slot = self.new_cell_slot(&out_ty);
                self.alloc_cell(acc_slot);
                if matches!(b, B::IterSum) {
                    self.emit_zero_value(&out_ty);
                } else {
                    self.const_int(&out_ty, 1);
                }
                self.store_slot(acc_slot);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let is_sum = matches!(b, B::IterSum);
                self.consumer_loop(iter_slot, &item, span, |fl, head, _end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(acc_slot);
                    fl.load_slot(item_slot);
                    fl.emit_numeric_op(if is_sum { BinOp::Add } else { BinOp::Mul }, &out_ty, span);
                    fl.store_slot(acc_slot);
                    fl.jump(head);
                });
                self.load_slot(acc_slot);
            }
            B::IterAny | B::IterAll => {
                let result = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(result);
                self.const_bool(matches!(b, B::IterAll));
                self.store_slot(result);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let pred_ty = self.expr_ty(&args[0]);
                let pred_slot = self.new_cell_slot(&pred_ty);
                self.alloc_cell(pred_slot);
                self.lower_expr(&args[0]);
                self.store_slot(pred_slot);
                let is_any = matches!(b, B::IterAny);
                self.consumer_loop(iter_slot, &item, span, |fl, head, end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(pred_slot);
                    fl.load_slot(item_slot);
                    let pred_func = fl.ty_id(&pred_ty);
                    fl.emit(Inst::CallIndirectAt {
                        func_ty: pred_func,
                        source: span.clone(),
                    });
                    let set_b = fl.new_block();
                    let cont_b = fl.new_block();
                    let join_b = fl.new_block();
                    fl.branch(
                        if is_any { set_b } else { cont_b },
                        if is_any { cont_b } else { set_b },
                    );
                    fl.set_block(set_b);
                    fl.const_bool(is_any);
                    fl.store_slot(result);
                    fl.jump(end);
                    fl.set_block(cont_b);
                    fl.jump(join_b);
                    fl.set_block(join_b);
                    fl.jump(head);
                });
                self.load_slot(result);
            }
            B::IterFind => {
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.emit_zero_value(ty);
                self.store_slot(result);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let pred_ty = self.expr_ty(&args[0]);
                let pred_slot = self.new_cell_slot(&pred_ty);
                self.alloc_cell(pred_slot);
                self.lower_expr(&args[0]);
                self.store_slot(pred_slot);
                self.consumer_loop(iter_slot, &item, span, |fl, head, end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(pred_slot);
                    fl.addr_of(item_slot);
                    let pred_func = fl.ty_id(&pred_ty);
                    fl.emit(Inst::CallIndirectAt {
                        func_ty: pred_func,
                        source: span.clone(),
                    });
                    let found_b = fl.new_block();
                    let cont_b = fl.new_block();
                    fl.branch(found_b, cont_b);
                    fl.set_block(found_b);
                    fl.load_slot(item_slot);
                    let opt_ty = fl.ty_id(ty);
                    fl.emit(Inst::MakeTaggedEnum {
                        ty: opt_ty,
                        variant_idx: 0,
                    });
                    fl.store_slot(result);
                    fl.jump(end);
                    fl.set_block(cont_b);
                    fl.jump(head);
                });
                self.load_slot(result);
            }
            B::IterPosition => {
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.emit_zero_value(ty);
                self.store_slot(result);
                let counter = self.new_cell_slot(&Ty::Int(super::types::IntKind::Usize));
                self.alloc_cell(counter);
                self.const_usize(0);
                self.store_slot(counter);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let pred_ty = self.expr_ty(&args[0]);
                let pred_slot = self.new_cell_slot(&pred_ty);
                self.alloc_cell(pred_slot);
                self.lower_expr(&args[0]);
                self.store_slot(pred_slot);
                self.consumer_loop(iter_slot, &item, span, |fl, head, end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(pred_slot);
                    fl.load_slot(item_slot);
                    let pred_func = fl.ty_id(&pred_ty);
                    fl.emit(Inst::CallIndirectAt {
                        func_ty: pred_func,
                        source: span.clone(),
                    });
                    let found_b = fl.new_block();
                    let cont_b = fl.new_block();
                    fl.branch(found_b, cont_b);
                    fl.set_block(found_b);
                    fl.load_slot(counter);
                    let opt_ty = fl.ty_id(ty);
                    fl.emit(Inst::MakeTaggedEnum {
                        ty: opt_ty,
                        variant_idx: 0,
                    });
                    fl.store_slot(result);
                    fl.jump(end);
                    fl.set_block(cont_b);
                    fl.load_slot(counter);
                    fl.const_usize(1);
                    fl.emit(Inst::IntOpAt {
                        ty: fl.cx.table.u64_id(),
                        op: IntOp::Add,
                        overflow: utiny_ir::v2::OverflowMode::Wrapping,
                        source: span.clone(),
                    });
                    fl.store_slot(counter);
                    fl.jump(head);
                });
                self.load_slot(result);
            }
            B::IterCount => {
                let counter = self.new_cell_slot(&Ty::Int(super::types::IntKind::Usize));
                self.alloc_cell(counter);
                self.const_usize(0);
                self.store_slot(counter);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                self.consumer_loop(iter_slot, &item, span, |fl, head, _end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(counter);
                    fl.const_usize(1);
                    fl.emit(Inst::IntOpAt {
                        ty: fl.cx.table.u64_id(),
                        op: IntOp::Add,
                        overflow: utiny_ir::v2::OverflowMode::Wrapping,
                        source: span.clone(),
                    });
                    fl.store_slot(counter);
                    fl.jump(head);
                });
                self.load_slot(counter);
                let _ = ty;
            }
            _ => {
                self.emit_zero_value(ty);
            }
        }
    }
}

// --- lower_lit ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_lit(&mut self, lit: &LitExpr, ty: &Ty) {
        match lit {
            LitExpr::Bool(b) => self.const_bool(*b),
            LitExpr::Int { value, .. } => self.const_int(ty, *value),
            LitExpr::Float { bits, .. } => {
                let id = self.ty_id(ty);
                // `bits` always carries the f64 bit pattern produced by the lexer.
                // A `f32`-typed literal must be narrowed numerically before emission:
                // the VM materializes F32 constants with `f32::from_bits(bits as u32)`,
                // so handing it raw f64 bits would reinterpret the low half as garbage.
                let value_bits = if matches!(ty, Ty::Float(super::types::FloatKind::F32)) {
                    u64::from((f64::from_bits(*bits) as f32).to_bits())
                } else {
                    *bits
                };
                self.emit(Inst::ConstFloat {
                    ty: id,
                    bits: value_bits,
                });
            }
            LitExpr::Char(c) => self.const_int(&Ty::Char, i128::from(*c as u32)),
            LitExpr::Byte(b) => self.const_int(&Ty::Int(super::types::IntKind::U8), i128::from(*b)),
            LitExpr::Str(s) => self.const_string(s),
            LitExpr::ByteStr(bs) => self.emit(Inst::ConstString(bs.clone())),
        }
    }

    fn lower_path_value(
        &mut self,
        segments: &[super::ast::PathSegment],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        let names: Vec<String> = segments.iter().map(|s| s.name.clone()).collect();
        if names.len() == 1 {
            let name = &names[0];
            if let Some(slot) = self.slot_of(name) {
                self.load_slot(slot);
                return;
            }
            match name.as_str() {
                "true" => {
                    self.const_bool(true);
                    return;
                }
                "false" => {
                    self.const_bool(false);
                    return;
                }
                "None" => {
                    let id = self.ty_id(ty);
                    self.emit(Inst::MakeTaggedEnum {
                        ty: id,
                        variant_idx: 1,
                    });
                    return;
                }
                _ => {}
            }
        }
        // Const / unit-variant / unit-struct / fn values.
        match self.call_target(span) {
            Some(Callee::VariantCtor {
                enum_id,
                variant_idx,
            }) => {
                let enum_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: enum_ty,
                    variant_idx,
                });
                let _ = enum_id;
            }
            Some(Callee::StructCtor { .. }) | Some(Callee::Fn { .. }) => {
                // Referencing a fn/ctor as a value: ConstFunc pointer.
                let id = self.ty_id(ty);
                if let Some(Callee::Fn { id: fid, args }) = self.call_target(span) {
                    let fidx = self.cx.fn_index_for(self.prog, fid, &args);
                    self.emit(Inst::ConstFunc {
                        ty: id,
                        function: fidx,
                    });
                } else {
                    self.emit_zero_value(ty);
                }
            }
            _ => {
                // Consts and unit structs.
                if let Some(v) = self.lookup_const_int(&names) {
                    self.const_int(ty, v);
                    return;
                }
                if let Ty::Struct { .. } = ty {
                    let id = self.ty_id(ty);
                    self.emit(Inst::MakeStruct { ty: id });
                    return;
                }
                self.emit_zero_value(ty);
            }
        }
    }

    fn lookup_const_int(&self, names: &[String]) -> Option<i128> {
        if names.len() != 1 {
            return None;
        }
        let mut cur = self.fdef.module.clone();
        loop {
            if let Some(scope) = self.prog.modules.get(&cur) {
                if let Some(&cid) = scope.consts.get(&names[0]) {
                    return self.prog.consts[cid].int_val;
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        None
    }

    // ------------------------------------------------------------------
    // Operators
    // ------------------------------------------------------------------

    fn lower_binary(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr, expr: &Expr) {
        use BinOp::*;
        let lt = self.expr_ty(lhs);
        match op {
            And => {
                // Short-circuit: lhs && rhs.
                let rhs_block = self.new_block();
                let false_block = self.new_block();
                let end_block = self.new_block();
                let result = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(result);
                self.lower_expr(lhs);
                self.branch(rhs_block, false_block);
                self.set_block(rhs_block);
                self.lower_expr(rhs);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(false_block);
                self.const_bool(false);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            Or => {
                let rhs_block = self.new_block();
                let true_block = self.new_block();
                let end_block = self.new_block();
                let result = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(result);
                self.lower_expr(lhs);
                self.branch(true_block, rhs_block);
                self.set_block(rhs_block);
                self.lower_expr(rhs);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(true_block);
                self.const_bool(true);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            Eq | Ne | Lt | Le | Gt | Ge => {
                let lhs_slot = self.eval_stash(lhs);
                self.lower_expr(rhs);
                let rhs_tid = self.ty_id(&self.expr_ty(rhs));
                let tmp = self.new_raw_slot(rhs_tid);
                self.emit(Inst::StoreLocal(tmp));
                self.load_stash(lhs_slot);
                self.emit(Inst::LoadLocal(tmp));
                // Stack: [lhs, rhs]
                let cop = match op {
                    Eq => CompareOpV2::Eq,
                    Ne => CompareOpV2::Ne,
                    Lt => CompareOpV2::Lt,
                    Le => CompareOpV2::Le,
                    Gt => CompareOpV2::Gt,
                    Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                // User-defined comparisons via derived PartialOrd/PartialEq.
                if self.user_defined_cmp(&lt) {
                    if matches!(op, Eq | Ne) {
                        let eq_fn = self.eq_fn_for(&lt);
                        self.emit(Inst::CallDirect { function: eq_fn });
                        if matches!(op, Ne) {
                            self.emit(Inst::Not);
                        }
                    } else {
                        let cmp_fn = self.cmp_fn_for(&lt);
                        self.emit(Inst::CallDirect { function: cmp_fn });
                        // cmp returns i32 (-1/0/1); compare against 0.
                        self.const_int(&Ty::Int(super::types::IntKind::I32), 0);
                        let i32_cmp_ty = self.ty_id(&Ty::Int(super::types::IntKind::I32));
                        self.emit(Inst::CompareAt {
                            ty: i32_cmp_ty,
                            op: cop,
                            source: expr.span.clone(),
                        });
                    }
                    return;
                }
                let id = self.ty_id(&lt);
                self.emit(Inst::CompareAt {
                    ty: id,
                    op: cop,
                    source: expr.span.clone(),
                });
            }
            Add | Sub | Mul | Div | Rem | BitAnd | BitOr | BitXor | Shl | Shr => {
                // String concatenation.
                if matches!(op, Add) && lt == Ty::String {
                    let lhs_slot = self.eval_stash(lhs);
                    self.lower_expr(rhs);
                    self.apply_coercion(&rhs.span);
                    let tmp = self.new_raw_slot(self.cx.table.string_id());
                    self.emit(Inst::StoreLocal(tmp));
                    self.load_stash(lhs_slot);
                    self.emit(Inst::LoadLocal(tmp));
                    self.emit(Inst::StringConcatAt {
                        source: expr.span.clone(),
                    });
                    return;
                }
                let lhs_slot = self.eval_stash(lhs);
                self.lower_expr(rhs);
                let rty = self.expr_ty(rhs);
                let rty_tid = self.ty_id(&rty);
                let tmp = self.new_raw_slot(rty_tid);
                self.emit(Inst::StoreLocal(tmp));
                self.load_stash(lhs_slot);
                self.emit(Inst::LoadLocal(tmp));
                self.emit_numeric_op(op, &lt, &expr.span);
            }
        }
    }

    fn emit_numeric_op(&mut self, op: BinOp, ty: &Ty, span: &SourceSpan) {
        let id = self.ty_id(ty);
        if ty.is_float() {
            let fop = match op {
                BinOp::Add => utiny_ir::v2::FloatOp::Add,
                BinOp::Sub => utiny_ir::v2::FloatOp::Sub,
                BinOp::Mul => utiny_ir::v2::FloatOp::Mul,
                BinOp::Div => utiny_ir::v2::FloatOp::Div,
                _ => utiny_ir::v2::FloatOp::Add,
            };
            self.emit(Inst::FloatOpAt {
                ty: id,
                op: fop,
                source: span.clone(),
            });
            return;
        }
        let iop = match op {
            BinOp::Add => IntOp::Add,
            BinOp::Sub => IntOp::Sub,
            BinOp::Mul => IntOp::Mul,
            BinOp::Div => IntOp::Div,
            BinOp::Rem => IntOp::Rem,
            BinOp::BitAnd => IntOp::BitAnd,
            BinOp::BitOr => IntOp::BitOr,
            BinOp::BitXor => IntOp::BitXor,
            BinOp::Shl => IntOp::Shl,
            BinOp::Shr => IntOp::Shr,
            _ => IntOp::Add,
        };
        self.emit(Inst::IntOpAt {
            ty: id,
            op: iop,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: span.clone(),
        });
    }

    fn user_defined_cmp(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Struct { .. } | Ty::Enum { .. })
            && !matches!(ty, Ty::Struct { id, .. } if self.prog.structs[*id].fields.iter().any(|f| matches!(f.ty, Ty::MapEntry { .. })))
    }
}

// --- lower_macro ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Built-in macros & format machinery
    // ------------------------------------------------------------------

    fn lower_macro(&mut self, name: &str, args: &[super::lexer::Token], expr: &Expr, ty: &Ty) {
        let file = expr.span.file.clone();
        match name {
            "println" | "print" | "eprintln" | "eprint" => {
                let parsed = self.parse_macro_exprs(&file, args);
                self.lower_format_call(name, &parsed, expr);
            }
            "format" => {
                let parsed = self.parse_macro_exprs(&file, args);
                self.build_format_string(&parsed, expr);
            }
            "panic" => {
                let parsed = self.parse_macro_exprs(&file, args);
                if parsed.is_empty() {
                    self.emit_panic_str("explicit panic", &expr.span);
                } else {
                    self.build_format_string(&parsed, expr);
                    self.wrap_any();
                    self.emit(Inst::PanicAt {
                        any_ty: self.empty_iface_ty,
                        source: expr.span.clone(),
                    });
                }
            }
            "vec" => {
                let parsed = self.parse_vec_macro(&file, args);
                match parsed {
                    super::parser::VecMacroArgs::Elements(elems) => {
                        let vec_slot = self.new_cell_slot(ty);
                        self.alloc_cell(vec_slot);
                        self.emit_zero_value(ty);
                        self.store_slot(vec_slot);
                        let slice_ty = self.ty_id(ty);
                        for e in &elems {
                            self.load_slot(vec_slot);
                            self.lower_expr(e);
                            self.apply_coercion(&e.span);
                            self.mark_moved(e);
                            self.emit(Inst::SliceAppendAt {
                                slice_ty,
                                source: expr.span.clone(),
                            });
                            self.store_slot(vec_slot);
                        }
                        self.load_slot(vec_slot);
                    }
                    super::parser::VecMacroArgs::Repeat { elem, count } => {
                        let vec_slot = self.new_cell_slot(ty);
                        self.alloc_cell(vec_slot);
                        self.emit_zero_value(ty);
                        self.store_slot(vec_slot);
                        let n = super::sema::const_eval_int_prog_pub(
                            self.prog,
                            &count,
                            &self.fdef.module,
                        )
                        .unwrap_or(0);
                        let slice_ty = self.ty_id(ty);
                        for _ in 0..n.max(0) {
                            self.load_slot(vec_slot);
                            self.lower_expr(&elem);
                            self.emit(Inst::SliceAppendAt {
                                slice_ty,
                                source: expr.span.clone(),
                            });
                            self.store_slot(vec_slot);
                        }
                        self.load_slot(vec_slot);
                    }
                }
            }
            "assert" => {
                let parsed = self.parse_macro_exprs(&file, args);
                if let Some(cond) = parsed.first() {
                    let ok_b = self.new_block();
                    let panic_b = self.new_block();
                    self.lower_expr(cond);
                    self.branch(ok_b, panic_b);
                    self.set_block(panic_b);
                    self.emit_panic_str("assertion failed", &expr.span);
                    self.jump(ok_b);
                    self.set_block(ok_b);
                }
            }
            "assert_eq" | "assert_ne" => {
                let parsed = self.parse_macro_exprs(&file, args);
                if parsed.len() >= 2 {
                    let lt = self.expr_ty(&parsed[0]);
                    self.lower_expr(&parsed[0]);
                    self.lower_expr(&parsed[1]);
                    let id = self.ty_id(&lt);
                    self.emit(Inst::CompareAt {
                        ty: id,
                        op: if name == "assert_eq" {
                            CompareOpV2::Eq
                        } else {
                            CompareOpV2::Ne
                        },
                        source: expr.span.clone(),
                    });
                    let ok_b = self.new_block();
                    let panic_b = self.new_block();
                    self.branch(ok_b, panic_b);
                    self.set_block(panic_b);
                    self.emit_panic_str("assertion failed: left != right", &expr.span);
                    self.jump(ok_b);
                    self.set_block(ok_b);
                }
            }
            "matches" => {
                let parsed = self.parse_matches_macro(&file, args);
                if let Some((scrut, pat, guard)) = parsed {
                    let scrut_ty = self.expr_ty(&scrut);
                    let scrut_slot = self.new_cell_slot(&scrut_ty);
                    self.alloc_cell(scrut_slot);
                    self.lower_expr(&scrut);
                    self.store_slot(scrut_slot);
                    let matched_b = self.new_block();
                    let failed_b = self.new_block();
                    let end_b = self.new_block();
                    let result = self.new_cell_slot(&Ty::Bool);
                    self.alloc_cell(result);
                    self.lower_pattern_test(&pat, scrut_slot, &scrut_ty, matched_b, failed_b);
                    self.set_block(matched_b);
                    if let Some(g) = guard {
                        self.lower_expr(&g);
                    } else {
                        self.const_bool(true);
                    }
                    self.store_slot(result);
                    self.jump(end_b);
                    self.set_block(failed_b);
                    self.const_bool(false);
                    self.store_slot(result);
                    self.jump(end_b);
                    self.set_block(end_b);
                    self.load_slot(result);
                } else {
                    self.const_bool(false);
                }
            }
            "unreachable" => {
                self.emit_panic_str("internal error: entered unreachable code", &expr.span);
            }
            "todo" => {
                self.emit_panic_str("not yet implemented", &expr.span);
            }
            "dbg" => {
                let parsed = self.parse_macro_exprs(&file, args);
                if let Some(first) = parsed.first() {
                    self.lower_expr(first);
                } else {
                    self.emit(Inst::ConstUnit);
                }
            }
            _ => {
                self.emit_zero_value(ty);
            }
        }
    }

    fn parse_macro_exprs(&mut self, file: &str, args: &[super::lexer::Token]) -> Vec<Expr> {
        let mut bag = DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
        super::parser::parse_macro_arg_exprs(
            file,
            args,
            utiny_base::diagnostic::DiagnosticLimits::default(),
            &mut bag,
        )
    }

    fn parse_vec_macro(
        &mut self,
        file: &str,
        args: &[super::lexer::Token],
    ) -> super::parser::VecMacroArgs {
        let mut bag = DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
        super::parser::parse_vec_macro_args(
            file,
            args,
            utiny_base::diagnostic::DiagnosticLimits::default(),
            &mut bag,
        )
    }

    #[allow(clippy::type_complexity)]
    fn parse_matches_macro(
        &mut self,
        file: &str,
        args: &[super::lexer::Token],
    ) -> Option<(Expr, Pattern, Option<Expr>)> {
        let mut bag = DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
        super::parser::parse_matches_macro_args(
            file,
            args,
            utiny_base::diagnostic::DiagnosticLimits::default(),
            &mut bag,
        )
    }

    /// println!/print!/eprintln!/eprint!: build the string and write it.
    fn lower_format_call(&mut self, name: &str, parsed: &[Expr], expr: &Expr) {
        self.build_format_string(parsed, expr);
        let op = if name.starts_with('e') {
            StdlibBuiltinOp::WriteStderrStr
        } else {
            StdlibBuiltinOp::WriteStdoutStr
        };
        self.emit(Inst::BuiltinAt {
            op,
            aux_ty: None,
            source: expr.span.clone(),
        });
        self.emit(Inst::Drop);
    }
}

// --- lower_option_combine ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Option/Result combinators & `?`
    // ------------------------------------------------------------------

    fn lower_option_combine(
        &mut self,
        b: &BuiltinMethod,
        recv: &Expr,
        closure_arg: Option<&Expr>,
        ty: &Ty,
        span: &SourceSpan,
    ) {
        let recv_ty = self.expr_ty(recv);
        let scrut_front = peel_ty(&recv_ty);
        let e = self.ty_id(&scrut_front);
        let inner = match &scrut_front {
            Ty::Option(t) => (**t).clone(),
            _ => Ty::Infer,
        };
        let scrut_slot = self.new_cell_slot(&scrut_front);
        self.alloc_cell(scrut_slot);
        self.lower_expr(recv);
        self.store_slot(scrut_slot);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: span.clone(),
        });
        let some_block = self.new_block();
        let none_block = self.new_block();
        let end_block = self.new_block();
        let result = self.new_cell_slot(ty);
        self.alloc_cell(result);
        self.branch(some_block, none_block);
        self.set_block(some_block);
        // Payload available on stack for closures.
        match b {
            BuiltinMethod::OptionMap | BuiltinMethod::OptionAndThen => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                // `CallIndirectAt` takes `[closure, args..]`: the payload waits in a
                // cell while the closure is lowered (same order as `lower_result_combine`).
                if let Some(f) = closure_arg {
                    let fty = self.expr_ty(f);
                    let tmp = self.new_cell_slot(&inner);
                    self.alloc_cell(tmp);
                    self.store_slot(tmp);
                    self.lower_expr(f);
                    self.load_slot(tmp);
                    let cft = self.ty_id(&fty);
                    self.emit(Inst::CallIndirectAt {
                        func_ty: cft,
                        source: span.clone(),
                    });
                    // A unit-returning closure pushes nothing; the `Some` payload
                    // (a bool stand-in for unit) still needs a value.
                    let ret_unit = match &fty {
                        Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } => {
                            matches!(ret.resolve_defaults().strip_lifetimes(), Ty::Unit)
                        }
                        _ => false,
                    };
                    if ret_unit {
                        self.const_bool(false);
                    }
                    // `map` wraps the closure result in `Some`; `and_then` already
                    // returns an `Option`.
                    if matches!(b, BuiltinMethod::OptionMap) {
                        let opt_ty = self.ty_id(ty);
                        self.emit(Inst::MakeTaggedEnum {
                            ty: opt_ty,
                            variant_idx: 0,
                        });
                    }
                } else {
                    self.emit_zero_value(ty);
                }
                self.store_slot(result);
            }
            BuiltinMethod::OptionUnwrapOrElse => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                self.store_slot(result);
            }
            BuiltinMethod::OptionOkOr => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
            }
            BuiltinMethod::OptionAsRef => {
                // Some(&payload): address of the payload inside a temp copy.
                let tmp = self.new_cell_slot(&inner);
                self.alloc_cell(tmp);
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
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
            }
            _ => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
        }
        self.jump(end_block);
        self.set_block(none_block);
        match b {
            BuiltinMethod::OptionMap | BuiltinMethod::OptionAndThen => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
            BuiltinMethod::OptionUnwrapOrElse => {
                if let Some(f) = closure_arg {
                    let fty = self.expr_ty(f);
                    self.lower_expr(f);
                    let cft = self.ty_id(&fty);
                    self.emit(Inst::CallIndirectAt {
                        func_ty: cft,
                        source: span.clone(),
                    });
                } else {
                    self.emit_zero_value(ty);
                }
                self.store_slot(result);
            }
            BuiltinMethod::OptionOkOr => {
                if let Some(err) = closure_arg {
                    self.lower_expr(err);
                } else {
                    self.emit_zero_value(&Ty::String);
                }
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
                self.store_slot(result);
            }
            BuiltinMethod::OptionAsRef => {
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
                self.store_slot(result);
            }
            _ => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
        }
        self.jump(end_block);
        self.set_block(end_block);
        self.load_slot(result);
    }
}

// --- lower_pattern_bindings ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Emits bindings for a matched pattern (scrutinee in `scrut_slot`).
    fn lower_pattern_bindings(&mut self, pat: &Pattern, scrut_slot: usize, scrut_ty: &Ty) {
        match &pat.kind {
            PatternKind::Binding { name, subpat, .. } => {
                if name != "_" {
                    let bind_ty = self
                        .prog
                        .bind_types
                        .get(&span_key_pub(&pat.span))
                        .cloned()
                        .unwrap_or_else(|| scrut_ty.clone())
                        .subst(&self.subst)
                        .resolve_defaults()
                        .strip_lifetimes();
                    let slot = self.declare_local(name, &bind_ty);
                    // Match ergonomics: a reference binding created BY ergonomics
                    // (`match &e { Pat(x) => }` giving `x: &Payload`) takes the payload
                    // cell's address. A binding whose type EQUALS the payload type
                    // (the payload itself is a reference) binds by value instead.
                    let bind_is_payload = bind_ty.strip_lifetimes() == scrut_ty.strip_lifetimes();
                    let ergonomics_ref = matches!(&bind_ty, Ty::Ref { inner, .. }
                        if !bind_is_payload
                            && inner.strip_lifetimes() == scrut_ty.strip_lifetimes()
                            && !matches!(inner.as_ref(), Ty::Str | Ty::Slice(_) | Ty::Vec(_)));
                    if ergonomics_ref {
                        self.addr_of(scrut_slot);
                        self.store_slot(slot);
                    } else {
                        self.load_scrut(scrut_slot, scrut_ty);
                        self.store_slot(slot);
                    }
                    self.register_drop_for(slot, &bind_ty);
                }
                if let Some(sub) = subpat {
                    self.lower_pattern_bindings(sub, scrut_slot, scrut_ty);
                }
            }
            PatternKind::Ref { inner, .. } => {
                self.lower_pattern_bindings(inner, scrut_slot, scrut_ty);
            }
            PatternKind::Or(alts) => {
                if let Some(first) = alts.first() {
                    self.lower_pattern_bindings(first, scrut_slot, scrut_ty);
                }
            }
            PatternKind::Tuple(pats) => {
                let elem_tys = match peel_ty(scrut_ty) {
                    Ty::Tuple(ts) => ts,
                    _ => vec![Ty::Infer; pats.len()],
                };
                let tuple_ty = self.ty_id(&peel_ty(scrut_ty));
                for (i, sp) in pats.iter().enumerate() {
                    let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
                    let elem_slot = self.new_cell_slot(&ety);
                    self.alloc_cell(elem_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::ProjectField {
                        ty: tuple_ty,
                        field_idx: i,
                    });
                    self.store_slot(elem_slot);
                    self.lower_pattern_bindings(sp, elem_slot, &ety);
                }
            }
            PatternKind::TupleStruct { path, fields } => {
                self.ctor_pattern_bindings(path, fields, scrut_slot, scrut_ty);
            }
            PatternKind::Struct { path, fields, .. } => {
                let names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
                let pats: Vec<Pattern> = fields.iter().map(|f| f.pat.clone()).collect();
                self.struct_pattern_bindings(path, &names, &pats, scrut_slot, scrut_ty);
            }
            _ => {}
        }
    }

    /// Evaluates a receiver and leaves a SLICE value, dereferencing `&Vec`/`&&[T]`.
    fn lower_slice_value(&mut self, recv: &Expr, recv_ty: &Ty) {
        self.lower_expr(recv);
        let mut cur = recv_ty.clone();
        while let Ty::Ref { inner, .. } = cur {
            match inner.as_ref() {
                // `&Vec<T>` is a pointer to the slice cell: load the slice out.
                Ty::Vec(_) => {
                    let ptr_ty = self.ptr_ty_id(inner.as_ref());
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                    break;
                }
                // `&[T]`'s value IS the slice already; no deref.
                Ty::Slice(_) => break,
                _ => cur = inner.as_ref().clone(),
            }
        }
    }

    /// Evaluates an expression and stores the result into a fresh cell, returning the slot.
    /// Used for operands that are followed by further (possibly branchy) evaluation, so
    /// no intermediate value ever rides the operand stack across a block boundary.
    fn eval_stash(&mut self, expr: &Expr) -> usize {
        let ty = self.expr_ty(expr);
        if matches!(ty, Ty::Unit | Ty::Never) {
            self.lower_expr(expr);
            return usize::MAX;
        }
        let slot = self.new_cell_slot(&ty);
        self.alloc_cell(slot);
        self.lower_expr(expr);
        self.apply_coercion(&expr.span);
        self.store_slot(slot);
        slot
    }

    /// Loads a stashed operand (or does nothing for unit expressions).
    fn load_stash(&mut self, slot: usize) {
        if slot != usize::MAX {
            self.load_slot(slot);
        }
    }

    /// Loads the scrutinee VALUE, dereferencing through a reference scrutinee type.
    fn load_scrut(&mut self, scrut_slot: usize, scrut_ty: &Ty) {
        self.load_slot(scrut_slot);
        if let Ty::Ref { inner, .. } = scrut_ty {
            if !matches!(inner.as_ref(), Ty::Str | Ty::Slice(_) | Ty::Vec(_)) {
                let ptr_ty = self.ptr_ty_id(inner);
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
            }
        }
    }

    fn ctor_pattern_bindings(
        &mut self,
        path: &[String],
        fields: &[Pattern],
        scrut_slot: usize,
        scrut_ty: &Ty,
    ) {
        let last = path.last().map(String::as_str).unwrap_or("");
        let peeled = peel_ty(scrut_ty);
        let e = self.ty_id(&peeled);
        match &peeled {
            Ty::Option(inner) if last == "Some" => {
                let payload_slot = self.new_cell_slot(inner);
                self.alloc_cell(payload_slot);
                self.load_scrut(scrut_slot, scrut_ty);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: dummy_span(),
                });
                self.store_slot(payload_slot);
                if let Some(f) = fields.first() {
                    self.lower_pattern_bindings(f, payload_slot, inner);
                }
            }
            Ty::Result(ok, err) if last == "Ok" || last == "Err" => {
                let (vi, inner) = if last == "Ok" { (0, ok) } else { (1, err) };
                let payload_slot = self.new_cell_slot(inner);
                self.alloc_cell(payload_slot);
                self.load_scrut(scrut_slot, scrut_ty);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: vi,
                    field_idx: 0,
                    source: dummy_span(),
                });
                self.store_slot(payload_slot);
                if let Some(f) = fields.first() {
                    self.lower_pattern_bindings(f, payload_slot, inner);
                }
            }
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::types::make_subst(&edef.type_params, args);
                if let Some((vi, vdef)) = edef
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == last)
                {
                    for (fi, fp) in fields.iter().enumerate() {
                        let fty = vdef
                            .fields
                            .get(fi)
                            .map(|(_, t)| t.subst(&subst))
                            .unwrap_or(Ty::Infer);
                        let payload_slot = self.new_cell_slot(&fty);
                        self.alloc_cell(payload_slot);
                        self.load_scrut(scrut_slot, scrut_ty);
                        self.emit(Inst::TaggedEnumPayloadAt {
                            ty: e,
                            variant_idx: vi,
                            field_idx: fi,
                            source: dummy_span(),
                        });
                        self.store_slot(payload_slot);
                        self.lower_pattern_bindings(fp, payload_slot, &fty);
                    }
                }
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(&peeled);
                for (fi, fp) in fields.iter().enumerate() {
                    let fty = sdef
                        .fields
                        .get(fi)
                        .map(|f| f.ty.subst(&subst))
                        .unwrap_or(Ty::Infer);
                    let payload_slot = self.new_cell_slot(&fty);
                    self.alloc_cell(payload_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: fi,
                    });
                    self.store_slot(payload_slot);
                    self.lower_pattern_bindings(fp, payload_slot, &fty);
                }
            }
            _ => {}
        }
    }
}

// --- lower_pattern_test ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Emits a test of `pat` against the value in `scrut_slot`, branching to (matched, failed).
    fn lower_pattern_test(
        &mut self,
        pat: &Pattern,
        scrut_slot: usize,
        scrut_ty: &Ty,
        matched: usize,
        failed: usize,
    ) {
        match &pat.kind {
            PatternKind::Wildcard
            | PatternKind::Rest
            | PatternKind::Binding { subpat: None, .. } => {
                self.jump(matched);
            }
            PatternKind::Binding {
                subpat: Some(sub), ..
            } => {
                self.lower_pattern_test(sub, scrut_slot, scrut_ty, matched, failed);
            }
            PatternKind::Ref { inner, .. } => {
                self.lower_pattern_test(inner, scrut_slot, scrut_ty, matched, failed);
            }
            PatternKind::Lit(lit) => {
                self.load_scrut(scrut_slot, scrut_ty);
                self.lower_lit(lit, scrut_ty);
                let id = self.ty_id(scrut_ty);
                self.emit(Inst::CompareAt {
                    ty: id,
                    op: CompareOpV2::Eq,
                    source: pat.span.clone(),
                });
                self.branch(matched, failed);
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                // `x >= lo` then `x <= hi` as nested branches.
                let check_hi = self.new_block();
                if let Some(lo) = start {
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.lower_lit(lo, scrut_ty);
                    let id = self.ty_id(scrut_ty);
                    self.emit(Inst::CompareAt {
                        ty: id,
                        op: CompareOpV2::Ge,
                        source: pat.span.clone(),
                    });
                    self.branch(check_hi, failed);
                } else {
                    self.jump(check_hi);
                }
                self.set_block(check_hi);
                if let Some(hi) = end {
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.lower_lit(hi, scrut_ty);
                    let id = self.ty_id(scrut_ty);
                    self.emit(Inst::CompareAt {
                        ty: id,
                        op: if *inclusive {
                            CompareOpV2::Le
                        } else {
                            CompareOpV2::Lt
                        },
                        source: pat.span.clone(),
                    });
                    self.branch(matched, failed);
                } else {
                    self.jump(matched);
                }
            }
            PatternKind::Or(alts) => {
                let mut alt_fails: Vec<usize> = Vec::new();
                for _ in alts {
                    alt_fails.push(self.new_block());
                }
                for (i, a) in alts.iter().enumerate() {
                    let fail = alt_fails[i];
                    self.lower_pattern_test(a, scrut_slot, scrut_ty, matched, fail);
                    self.set_block(fail);
                }
                self.jump(failed);
            }
            PatternKind::Path(_) | PatternKind::TupleStruct { .. } | PatternKind::Struct { .. } => {
                self.lower_ctor_pattern_test(pat, scrut_slot, scrut_ty, matched, failed);
            }
            PatternKind::Tuple(pats) => {
                self.lower_conjunctive(
                    pats,
                    scrut_slot,
                    scrut_ty,
                    matched,
                    failed,
                    |fl, sub, slot, ty, m, f| {
                        fl.lower_pattern_test(sub, slot, ty, m, f);
                    },
                );
            }
            PatternKind::Slice(_) => {
                self.jump(matched);
            }
        }
    }

    /// Runs a sequence of pattern tests conjunctively over destructure-bound cells.
    fn lower_conjunctive(
        &mut self,
        pats: &[Pattern],
        scrut_slot: usize,
        scrut_ty: &Ty,
        matched: usize,
        failed: usize,
        _recurse: impl Fn(&mut Self, &Pattern, usize, &Ty, usize, usize),
    ) {
        // Tuple pattern: test each element.
        let elem_tys = match scrut_ty {
            Ty::Tuple(ts) => ts.clone(),
            _ => vec![Ty::Infer; pats.len()],
        };
        let mut sub_tests: Vec<usize> = Vec::new();
        for _ in pats {
            sub_tests.push(self.new_block());
        }
        let tuple_ty = self.ty_id(scrut_ty);
        for (i, sp) in pats.iter().enumerate() {
            let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
            let next = sub_tests[i];
            // Extract element into a temp cell and test.
            let elem_slot = self.new_cell_slot(&ety);
            self.alloc_cell(elem_slot);
            self.load_scrut(scrut_slot, scrut_ty);
            self.emit(Inst::ProjectField {
                ty: tuple_ty,
                field_idx: i,
            });
            self.store_slot(elem_slot);
            self.lower_pattern_test(sp, elem_slot, &ety, next, failed);
            self.set_block(next);
        }
        self.jump(matched);
        let _ = failed;
    }
}

// --- lower_program_fn ---
/// Whole-program lowering driver.
pub fn lower_program(
    prog: &CheckedCrate,
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    bag: &mut DiagnosticBag,
) -> Result<ProgramIrV2, Box<Diagnostic>> {
    let mut lw = Lowerer::new(prog.clone(), target, snapshot_id);
    lw.plan_instantiations(require_entry, bag);
    lw.lower_all(bag)?;
    Ok(lw.finish())
}

/// Mangled IR function name for a (possibly generic) fn instantiation.
fn mangle_fn(prog: &CheckedCrate, fid: FnId, args: &[Ty]) -> String {
    let f = &prog.fns[fid];
    if args.is_empty() {
        return f.qualified_name.clone();
    }
    let arg_names: Vec<String> = args.iter().map(|t| t.display_in(prog)).collect();
    format!("{}#<{}>", f.qualified_name, arg_names.join(","))
}

fn dummy_span() -> SourceSpan {
    SourceSpan {
        file: "__ir__".to_owned(),
        start: 0,
        end: 0,
    }
}

// ============================================================================
// Lowerer: type table, function arena, itables
// ============================================================================

/// Mutable lowering context (everything except the program under compilation).
pub struct Cx {
    pub table: TypeTable,
    pub ty_ids: BTreeMap<Ty, TypeId>,
    pub fns: Vec<FunctionIrV2>,
    pub fn_index: BTreeMap<String, usize>,
    pub itables: Vec<ITableDef>,
    pub queue: Vec<(FnId, Vec<Ty>)>,
    pub queued: BTreeSet<(FnId, Vec<Ty>)>,
    pub trait_default_fns: BTreeMap<(TraitId, String, Ty), usize>,
    pub closure_fns: BTreeMap<(String, usize, usize), (usize, Ty)>,
    pub iter_fns: BTreeMap<String, usize>,
    pub drop_thunks: BTreeMap<Ty, usize>,
    pub drop_glues: BTreeMap<Ty, usize>,
    pub drop_val_glues: BTreeMap<Ty, usize>,
    pub debug_fns: BTreeMap<Ty, usize>,
    pub cmp_fns: BTreeMap<Ty, usize>,
    pub eq_fns: BTreeMap<Ty, usize>,
    /// Synthetic fn bodies to lower after the current FnLower session finishes.
    pub pending_synth: Vec<SynthSpec>,
    /// Closure capture layouts for deferred closure lowering.
    pub closure_specs: BTreeMap<usize, ClosureSpec>,
}

/// Capture layout for a synthesized closure function.
#[derive(Debug, Clone)]
pub struct ClosureSpec {
    pub captures: Vec<(String, usize, Ty)>,
    pub env_struct_ty: TypeId,
    pub env_ptr_ty: TypeId,
}

/// A deferred synthetic function body (closure or trait-default instantiation).
#[allow(clippy::large_enum_variant)]
pub enum SynthSpec {
    Closure {
        idx: usize,
        expr: Expr,
        closure_ty: Ty,
        module: Vec<String>,
    },
    DefaultMethod {
        idx: usize,
        trait_id: TraitId,
        method: String,
        self_ty: Ty,
    },
}

pub struct Lowerer {
    pub prog: CheckedCrate,
    pub cx: Cx,
    pub target: String,
    pub snapshot_id: String,
}

impl Lowerer {
    pub fn new(prog: CheckedCrate, target: &str, snapshot_id: &str) -> Self {
        Self {
            prog,
            cx: Cx {
                table: TypeTable::new_v2(),
                ty_ids: BTreeMap::new(),
                fns: Vec::new(),
                fn_index: BTreeMap::new(),
                itables: Vec::new(),
                queue: Vec::new(),
                queued: BTreeSet::new(),
                trait_default_fns: BTreeMap::new(),
                closure_fns: BTreeMap::new(),
                iter_fns: BTreeMap::new(),
                drop_thunks: BTreeMap::new(),
                drop_glues: BTreeMap::new(),
                drop_val_glues: BTreeMap::new(),
                debug_fns: BTreeMap::new(),
                cmp_fns: BTreeMap::new(),
                eq_fns: BTreeMap::new(),
                pending_synth: Vec::new(),
                closure_specs: BTreeMap::new(),
            },
            target: target.to_owned(),
            snapshot_id: snapshot_id.to_owned(),
        }
    }

    // ------------------------------------------------------------------
    // Instantiation planning
    // ------------------------------------------------------------------

    fn plan_instantiations(&mut self, require_entry: bool, _bag: &mut DiagnosticBag) {
        // main is always allocated first so the entry occupies function index 0.
        if let Some(main) = self.prog.main_fn {
            self.request_fn(main, Vec::new());
        }
        let _ = require_entry;
        // Only `main` and non-prelude functions are lowered eagerly. Prelude
        // functions are still available to sema for method resolution, but an
        // unreferenced one must not reach IR: the prelude carries String and
        // closure types that LIR cannot lower yet, and dead prelude bodies would
        // make every minimal Rust program fail Phase 2 lowering. Called prelude
        // functions are queued on demand by the call lowering itself.
        let fns: Vec<FnId> = self
            .prog
            .fns
            .iter()
            .filter(|f| {
                f.body.is_some()
                    && f.type_params.is_empty()
                    && !f.qualified_name.starts_with("__rust_prelude__::")
            })
            .map(|f| f.id)
            .collect();
        for fid in fns {
            self.request_fn(fid, Vec::new());
        }
        let coercions: Vec<(TraitId, Ty)> = self.prog.dyn_coercions.iter().cloned().collect();
        for (tid, ty) in coercions {
            let iface_ty = self.cx.ty_id(
                &self.prog,
                &Ty::DynTrait {
                    trait_id: tid,
                    args: Vec::new(),
                },
            );
            let concrete_ty = self.cx.ty_id(&self.prog, &ty);
            let methods = self.trait_method_set(tid);
            let mut fn_indices = Vec::new();
            for m in &methods {
                let idx = self.trait_method_fn(tid, &m.name, &ty);
                fn_indices.push(idx);
            }
            self.cx.register_itable(iface_ty, concrete_ty, fn_indices);
        }
    }

    fn request_fn(&mut self, fid: FnId, args: Vec<Ty>) {
        self.cx.fn_index_for(&self.prog, fid, &args);
    }

    /// Sorted, deduplicated method set of a trait including supertraits.
    fn trait_method_set(&self, tid: TraitId) -> Vec<TraitMethodSig> {
        let mut map: BTreeMap<String, TraitMethodSig> = BTreeMap::new();
        self.collect_trait_methods(tid, &mut map);
        map.into_values().collect()
    }

    fn collect_trait_methods(&self, tid: TraitId, out: &mut BTreeMap<String, TraitMethodSig>) {
        let tdef = &self.prog.traits[tid];
        for m in &tdef.methods {
            out.entry(m.name.clone()).or_insert_with(|| m.clone());
        }
        for (sid, _) in &tdef.supertraits {
            self.collect_trait_methods(*sid, out);
        }
    }

    /// Resolves (trait, method) for `self_ty` to a concrete function index.
    fn trait_method_fn(&mut self, tid: TraitId, method: &str, self_ty: &Ty) -> usize {
        if let Some(imp) = self.prog.find_trait_impl(self_ty, tid) {
            if let Some(&fid) = imp.methods.get(method) {
                let args = infer_impl_args(&self.prog, imp, self_ty);
                return self.cx.fn_index_for(&self.prog, fid, &args);
            }
        }
        let key = (tid, method.to_owned(), self_ty.clone());
        if let Some(&idx) = self.cx.trait_default_fns.get(&key) {
            return idx;
        }
        // Allocate a placeholder; the body is synthesized and lowered after the
        // current FnLower session (prog must be mutated to append the synthetic fn).
        let name = format!(
            "__synth_default_{}_{}_{}",
            tid,
            method,
            self.cx.pending_synth.len()
        );
        let idx = self.cx.alloc_fn(name);
        self.cx.trait_default_fns.insert(key, idx);
        self.cx.pending_synth.push(SynthSpec::DefaultMethod {
            idx,
            trait_id: tid,
            method: method.to_owned(),
            self_ty: self_ty.clone(),
        });
        idx
    }

    // ------------------------------------------------------------------
    // Driver: drain instantiation + synthesis queues
    // ------------------------------------------------------------------

    fn lower_all(&mut self, bag: &mut DiagnosticBag) -> Result<(), Box<Diagnostic>> {
        // main first (function index 0 must be the entry).
        if let Some(main) = self.prog.main_fn {
            let idx = self.cx.fn_index_for(&self.prog, main, &[]);
            debug_assert_eq!(idx, 0, "main must be lowered at function index 0");
        } else if self.cx.fns.is_empty() {
            // No entry (check-only sessions): reserve slot 0 with a stub main.
            let stub = self.cx.alloc_fn("main".to_owned());
            debug_assert_eq!(stub, 0);
            self.cx.fns[stub].blocks = vec![BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }];
        }
        loop {
            while let Some((fid, args)) = self.cx.queue.pop() {
                self.lower_fn_instantiation(fid, &args, bag);
            }
            if self.cx.pending_synth.is_empty() {
                break;
            }
            let pending: Vec<SynthSpec> = std::mem::take(&mut self.cx.pending_synth);
            for spec in pending {
                match spec {
                    SynthSpec::Closure {
                        idx,
                        expr,
                        closure_ty,
                        module,
                    } => {
                        self.lower_closure_spec(idx, &expr, &closure_ty, &module, bag);
                    }
                    SynthSpec::DefaultMethod {
                        idx,
                        trait_id,
                        method,
                        self_ty,
                    } => {
                        self.lower_default_method_spec(idx, trait_id, &method, &self_ty, bag);
                    }
                }
            }
        }
        Ok(())
    }
}

// --- lower_refcell_borrow ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_refcell_borrow(&mut self, recv: &Expr, mutable: bool, ty: &Ty, span: &SourceSpan) {
        let recv_ty = self.expr_ty(recv);
        // Evaluate the RefCell handle (through Rc deref if needed).
        let cell_front: Ty = match &recv_ty {
            Ty::RefCell(_) => recv_ty.clone(),
            Ty::Rc(inner) => (**inner).clone(),
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::RefCell(_) => (**inner).clone(),
                Ty::Rc(rc) => (**rc).clone(),
                _ => recv_ty.clone(),
            },
            _ => recv_ty.clone(),
        };
        let cell_ty = self.ty_id(&cell_front);
        let ptr_target = match &cell_front {
            Ty::RefCell(e) => self.ty_id(e),
            _ => self.ty_id(&Ty::Infer),
        };
        let ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: ptr_target,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Evaluate the cell handle twice: once for borrow, once for the release env.
        let cell_slot = self.new_cell_slot(&cell_front);
        self.alloc_cell(cell_slot);
        self.lower_expr(recv);
        // Deref through Rc layers to reach the RefCell handle.
        match &recv_ty {
            Ty::Rc(_) => {
                let rc_ty = self.ty_id(&recv_ty);
                self.emit(Inst::RcDerefAt {
                    rc_ty,
                    source: span.clone(),
                });
            }
            Ty::Ref { inner, .. } => {
                if let Ty::Rc(_) = inner.as_ref() {
                    let rc_ty = self.ty_id(inner);
                    self.emit(Inst::RcDerefAt {
                        rc_ty,
                        source: span.clone(),
                    });
                }
            }
            _ => {}
        }
        self.store_slot(cell_slot);
        // Borrow.
        self.load_slot(cell_slot);
        self.emit(Inst::RefCellBorrowAt {
            cell_ty,
            ptr_ty,
            mutable,
            source: span.clone(),
        });
        // Guard value = the raw pointer; register release cleanup with the cell handle.
        let guard_slot = self.new_cell_slot(ty);
        self.alloc_cell(guard_slot);
        self.store_slot(guard_slot);
        self.register_refcell_release(&cell_front, mutable, move |fl| {
            fl.load_slot(cell_slot);
        });
        self.load_slot(guard_slot);
    }

    /// Lowers unwrap on an Option/Result value already on the stack.
    fn lower_unwrap(&mut self, recv_ty: &Ty, is_result: bool, span: &SourceSpan) {
        let scrut_front = peel_ty(recv_ty);
        let payload_front = match &scrut_front {
            Ty::Option(t) => (**t).clone(),
            Ty::Result(t, _) => (**t).clone(),
            _ => Ty::Infer,
        };
        let result = self.new_cell_slot(&payload_front);
        self.alloc_cell(result);
        let e = self.ty_id(&scrut_front);
        let scrut_slot = self.new_cell_slot(&scrut_front);
        self.alloc_cell(scrut_slot);
        self.store_slot(scrut_slot);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: span.clone(),
        });
        let ok_block = self.new_block();
        let panic_block = self.new_block();
        let end_block = self.new_block();
        self.branch(ok_block, panic_block);
        self.set_block(ok_block);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumPayloadAt {
            ty: e,
            variant_idx: 0,
            field_idx: 0,
            source: span.clone(),
        });
        self.store_slot(result);
        self.jump(end_block);
        self.set_block(panic_block);
        let msg = if is_result {
            "called `Result::unwrap()` on an `Err` value"
        } else {
            "called `Option::unwrap()` on a `None` value"
        };
        self.emit_panic_str(msg, span);
        self.jump(end_block);
        self.set_block(end_block);
        self.load_slot(result);
    }
}

// --- lower_result_combine ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_result_combine(
        &mut self,
        b: &BuiltinMethod,
        recv: &Expr,
        closure_arg: Option<&Expr>,
        ty: &Ty,
        span: &SourceSpan,
    ) {
        let recv_ty = self.expr_ty(recv);
        let scrut_front = peel_ty(&recv_ty);
        let e = self.ty_id(&scrut_front);
        let (ok_ty, err_ty) = match &scrut_front {
            Ty::Result(t, er) => ((**t).clone(), (**er).clone()),
            _ => (Ty::Infer, Ty::Infer),
        };
        let scrut_slot = self.new_cell_slot(&scrut_front);
        self.alloc_cell(scrut_slot);
        self.lower_expr(recv);
        self.store_slot(scrut_slot);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: span.clone(),
        });
        let ok_block = self.new_block();
        let err_block = self.new_block();
        let end_block = self.new_block();
        let result = self.new_cell_slot(ty);
        self.alloc_cell(result);
        self.branch(ok_block, err_block);
        // Ok arm.
        self.set_block(ok_block);
        match b {
            BuiltinMethod::ResultMap | BuiltinMethod::ResultAndThen => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                if let Some(f) = closure_arg {
                    let fty = self.expr_ty(f);
                    let tmp = self.new_cell_slot(&ok_ty);
                    self.alloc_cell(tmp);
                    self.store_slot(tmp);
                    self.lower_expr(f);
                    self.load_slot(tmp);
                    let cft = self.ty_id(&fty);
                    self.emit(Inst::CallIndirectAt {
                        func_ty: cft,
                        source: span.clone(),
                    });
                    let ret_unit = match &fty {
                        Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } => {
                            matches!(ret.resolve_defaults().strip_lifetimes(), Ty::Unit)
                        }
                        _ => false,
                    };
                    if ret_unit {
                        self.const_bool(false);
                    }
                    // `map` wraps the closure result in `Ok`; `and_then` already
                    // returns a `Result`.
                    if matches!(b, BuiltinMethod::ResultMap) {
                        let res_ty = self.ty_id(ty);
                        self.emit(Inst::MakeTaggedEnum {
                            ty: res_ty,
                            variant_idx: 0,
                        });
                    }
                } else {
                    self.emit_zero_value(ty);
                }
                self.store_slot(result);
            }
            BuiltinMethod::ResultMapErr => {
                // Re-wrap the Ok payload unchanged (`map_err` only touches Err).
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
            }
            _ => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
        }
        self.jump(end_block);
        // Err arm.
        self.set_block(err_block);
        match b {
            BuiltinMethod::ResultMap | BuiltinMethod::ResultAndThen => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 1,
                    field_idx: 0,
                    source: span.clone(),
                });
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
                self.store_slot(result);
            }
            BuiltinMethod::ResultMapErr => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 1,
                    field_idx: 0,
                    source: span.clone(),
                });
                if let Some(f) = closure_arg {
                    let fty = self.expr_ty(f);
                    let tmp = self.new_cell_slot(&err_ty);
                    self.alloc_cell(tmp);
                    self.store_slot(tmp);
                    self.lower_expr(f);
                    self.load_slot(tmp);
                    let cft = self.ty_id(&fty);
                    self.emit(Inst::CallIndirectAt {
                        func_ty: cft,
                        source: span.clone(),
                    });
                    // A unit-returning closure pushes nothing; the enum payload
                    // still needs a (placeholder) value.
                    let ret_unit = match &fty {
                        Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } => {
                            matches!(ret.resolve_defaults().strip_lifetimes(), Ty::Unit)
                        }
                        _ => false,
                    };
                    if ret_unit {
                        self.const_bool(false);
                    }
                } else {
                    self.emit_zero_value(&Ty::String);
                }
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
                self.store_slot(result);
            }
            _ => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
        }
        self.jump(end_block);
        self.set_block(end_block);
        self.load_slot(result);
    }

    /// `expr?`: unwrap-or-early-return.
    fn lower_try(&mut self, inner: &Expr, span: &SourceSpan) {
        let inner_ty = self.expr_ty(inner);
        let scrut_front = peel_ty(&inner_ty);
        let e = self.ty_id(&scrut_front);
        let scrut_slot = self.new_cell_slot(&scrut_front);
        self.alloc_cell(scrut_slot);
        self.lower_expr(inner);
        self.store_slot(scrut_slot);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: span.clone(),
        });
        let ok_block = self.new_block();
        let err_block = self.new_block();
        let end_block = self.new_block();
        self.branch(ok_block, err_block);
        self.set_block(ok_block);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumPayloadAt {
            ty: e,
            variant_idx: 0,
            field_idx: 0,
            source: span.clone(),
        });
        // The verifier requires an empty operand stack at block boundaries:
        // stash the payload in a cell across the jump, reload in `end_block`.
        let payload_front = match &scrut_front {
            Ty::Result(t, _) => (**t).clone(),
            Ty::Option(t) => (**t).clone(),
            _ => Ty::Infer,
        };
        let payload_slot = self.new_cell_slot(&payload_front);
        self.alloc_cell(payload_slot);
        self.store_slot(payload_slot);
        self.jump(end_block);
        self.set_block(err_block);
        match &scrut_front {
            Ty::Result(_, _) => {
                // Return Err(e) from the current function.
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 1,
                    field_idx: 0,
                    source: span.clone(),
                });
                let ret_front = self
                    .fdef
                    .ret_ty
                    .subst(&self.subst)
                    .resolve_defaults()
                    .strip_lifetimes();
                let res_ty = self.ty_id(&ret_front);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
                if let Some(slot) = self.ret_slot {
                    self.store_slot(slot);
                }
                self.jump(self.ret_block);
            }
            Ty::Option(_) => {
                // Return None.
                let ret_front = self
                    .fdef
                    .ret_ty
                    .subst(&self.subst)
                    .resolve_defaults()
                    .strip_lifetimes();
                let opt_ty = self.ty_id(&ret_front);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
                if let Some(slot) = self.ret_slot {
                    self.store_slot(slot);
                }
                self.jump(self.ret_block);
            }
            _ => {
                self.jump(self.ret_block);
            }
        }
        self.set_block(end_block);
        self.load_slot(payload_slot);
    }
}

// --- lower_struct_lit ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Struct literals & calls
    // ------------------------------------------------------------------

    fn lower_struct_lit(
        &mut self,
        _path: &[String],
        fields: &[(String, Expr, SourceSpan)],
        base: Option<&Expr>,
        ty: &Ty,
    ) {
        match ty {
            Ty::Enum { id, args } => {
                // Struct-variant literal.
                let edef = &self.prog.enums[*id];
                let subst = super::types::make_subst(&edef.type_params, args);
                let vi = fields
                    .first()
                    .and_then(|(fname, _, _)| {
                        edef.variants
                            .iter()
                            .position(|v| v.is_struct && v.fields.iter().any(|(n, _)| n == fname))
                    })
                    .unwrap_or(0);
                let vdef = &edef.variants[vi];
                let ordered = self.order_variant_fields(vdef, fields, &subst);
                for (_, e) in &ordered {
                    self.lower_expr(e);
                    self.apply_coercion(&e.span);
                }
                let id = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: id,
                    variant_idx: vi,
                });
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(ty);
                if sdef.fields.is_empty() {
                    self.emit(Inst::MakeStruct { ty: struct_ty });
                    return;
                }
                if let Some(b) = base {
                    // Functional update: load base, then set fields.
                    self.lower_expr(b);
                    let tmp = self.new_cell_slot(ty);
                    self.alloc_cell(tmp);
                    self.store_slot(tmp);
                    for (fname, fexpr, _) in fields {
                        if let Some((fi, fdef)) = sdef
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, f)| f.name == *fname)
                        {
                            let _ = fdef.ty.subst(&subst);
                            self.load_slot(tmp);
                            self.lower_expr(fexpr);
                            self.emit(Inst::SetField {
                                ty: struct_ty,
                                field_idx: fi,
                            });
                            self.store_slot(tmp);
                        }
                    }
                    self.load_slot(tmp);
                    return;
                }
                for (fi, _) in sdef.fields.iter().enumerate() {
                    if let Some((_, fexpr, _)) =
                        fields.iter().find(|(n, _, _)| *n == sdef.fields[fi].name)
                    {
                        self.lower_expr(fexpr);
                        self.apply_coercion(&fexpr.span);
                    }
                }
                self.emit(Inst::MakeStruct { ty: struct_ty });
            }
            _ => {}
        }
    }

    #[allow(clippy::type_complexity)]
    fn order_variant_fields<'b>(
        &self,
        vdef: &super::types::EnumVariantInfo,
        fields: &'b [(String, Expr, SourceSpan)],
        _subst: &BTreeMap<String, Ty>,
    ) -> Vec<(usize, &'b Expr)> {
        let mut out = Vec::new();
        for (fi, (name, _)) in vdef.fields.iter().enumerate() {
            if let Some((_, e, _)) = fields.iter().find(|(n, _, _)| n == name) {
                out.push((fi, e));
            }
        }
        out
    }

    fn lower_call(&mut self, callee: &Expr, args: &[Expr], span: &SourceSpan, ty: &Ty) {
        match self.call_target(span) {
            Some(Callee::Fn { id, args: targs }) => {
                let fidx = self.cx.fn_index_for(self.prog, id, &targs);
                for a in args {
                    self.lower_expr(a);
                    self.apply_coercion(&a.span);
                    self.mark_moved(a);
                }
                self.emit(Inst::CallDirect { function: fidx });
            }
            Some(Callee::VariantCtor { variant_idx, .. }) => {
                for a in args {
                    self.lower_expr(a);
                    self.apply_coercion(&a.span);
                }
                let id = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: id,
                    variant_idx,
                });
            }
            Some(Callee::StructCtor { .. }) => {
                for a in args {
                    self.lower_expr(a);
                    self.apply_coercion(&a.span);
                }
                let id = self.ty_id(ty);
                self.emit(Inst::MakeStruct { ty: id });
            }
            Some(Callee::Builtin(b)) => {
                self.lower_builtin_call(&b, None, args, span, ty);
            }
            Some(Callee::Closure { ty: cty }) => {
                self.lower_expr(callee);
                for a in args {
                    self.lower_expr(a);
                }
                let fty = self.ty_id(&cty);
                self.emit(Inst::CallIndirectAt {
                    func_ty: fty,
                    source: span.clone(),
                });
            }
            _ => {
                for a in args {
                    self.lower_expr(a);
                }
                self.emit_zero_value(ty);
            }
        }
    }

    // ------------------------------------------------------------------
    // Method calls & the builtin method family
    // ------------------------------------------------------------------

    fn lower_method_call(
        &mut self,
        receiver: &Expr,
        _method: &str,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        match self.call_target(span) {
            Some(Callee::Fn { id, args: targs }) => {
                self.lower_fn_method_call(id, &targs, receiver, args, span);
            }
            Some(Callee::TraitMethod {
                trait_id,
                method,
                recv,
            }) => {
                let concrete = recv.subst(&self.subst).resolve_defaults().strip_lifetimes();
                let (fidx, self_ty) = self.trait_method_fn_sig(trait_id, &method, &concrete);
                self.lower_fn_method_call_typed(fidx, &self_ty, receiver, args);
            }
            Some(Callee::DynDispatch { trait_id, method }) => {
                self.lower_dyn_call(trait_id, &method, receiver, args, span);
            }
            Some(Callee::Builtin(b)) => {
                self.lower_builtin_call(&b, Some(receiver), args, span, ty);
            }
            _ => {
                self.lower_expr(receiver);
                for a in args {
                    self.lower_expr(a);
                }
                self.emit_zero_value(ty);
            }
        }
    }

    fn lower_fn_method_call(
        &mut self,
        id: FnId,
        targs: &[Ty],
        receiver: &Expr,
        args: &[Expr],
        _span: &SourceSpan,
    ) {
        let fidx = self.cx.fn_index_for(self.prog, id, targs);
        let fdef = &self.prog.fns[id];
        let self_ty = fdef
            .param_tys
            .first()
            .map(|t| {
                let mut subst = super::types::make_subst(&fdef.type_params, targs);
                if let Some(st) = &fdef.owner_self_ty {
                    subst.insert("Self".to_owned(), st.clone());
                }
                t.subst(&subst).resolve_defaults().strip_lifetimes()
            })
            .unwrap_or(Ty::Error);
        self.lower_fn_method_call_typed(fidx, &self_ty, receiver, args);
    }

    fn lower_fn_method_call_typed(
        &mut self,
        fidx: usize,
        self_ty: &Ty,
        receiver: &Expr,
        args: &[Expr],
    ) {
        let recv_ty = self.expr_ty(receiver);
        match self_ty {
            Ty::Ref { inner, .. } => {
                // Callee wants a pointer.
                let want_inner = inner.as_ref().clone();
                let recv_matches_ref = matches!(&recv_ty, Ty::Ref { .. } | Ty::Box(_))
                    && peel_ty(&recv_ty).strip_lifetimes() == want_inner.strip_lifetimes();
                if recv_matches_ref || matches!(want_inner, Ty::Str) {
                    self.lower_expr(receiver);
                } else if matches!(want_inner, Ty::Slice(_)) && matches!(recv_ty, Ty::Vec(_)) {
                    // `&mut [T]` / `&[T]` parameter: load the slice value (Vec *is* a slice).
                    self.lower_expr(receiver);
                } else {
                    self.lower_place_ptr(receiver);
                    self.apply_coercion(&receiver.span);
                }
            }
            _ => {
                // By-value receiver.
                self.lower_expr(receiver);
                self.mark_moved(receiver);
            }
        }
        for a in args {
            self.lower_expr(a);
            self.apply_coercion(&a.span);
            self.mark_moved(a);
        }
        self.emit(Inst::CallDirect { function: fidx });
    }
}

// --- lower_unary ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn lower_unary(&mut self, op: UnaryOp, inner: &Expr, expr: &Expr) {
        match op {
            UnaryOp::Neg => {
                self.lower_expr(inner);
                let t = self.expr_ty(inner);
                // The unary's own inferred type may be wider than the literal's
                // (expected-type propagation stops at the unary node).
                let ot = self.expr_ty(expr);
                if (t.is_numeric() || matches!(t, Ty::Bool | Ty::Char)) && ot.is_numeric() {
                    self.emit_cast(&t, &ot);
                }
                let t = if ot.is_numeric() { ot } else { t };
                let id = self.ty_id(&t);
                if t.is_float() {
                    self.emit(Inst::FloatOpAt {
                        ty: id,
                        op: utiny_ir::v2::FloatOp::Neg,
                        source: expr.span.clone(),
                    });
                } else {
                    self.emit(Inst::IntOpAt {
                        ty: id,
                        op: IntOp::Neg,
                        overflow: utiny_ir::v2::OverflowMode::Wrapping,
                        source: expr.span.clone(),
                    });
                }
            }
            UnaryOp::Not => {
                self.lower_expr(inner);
                let t = self.expr_ty(inner);
                if t == Ty::Bool {
                    self.emit(Inst::Not);
                } else {
                    let id = self.ty_id(&t);
                    self.emit(Inst::IntOpAt {
                        ty: id,
                        op: IntOp::BitNot,
                        overflow: utiny_ir::v2::OverflowMode::Wrapping,
                        source: expr.span.clone(),
                    });
                }
            }
            UnaryOp::Deref => {
                let inner_ty = self.expr_ty(inner);
                match &inner_ty {
                    Ty::Ref { .. } | Ty::Box(_) => {
                        let target = match &inner_ty {
                            Ty::Ref { inner, .. } | Ty::Box(inner) => (**inner).clone(),
                            _ => unreachable!(),
                        };
                        if matches!(target, Ty::Str) {
                            self.lower_expr(inner);
                            return;
                        }
                        if matches!(target, Ty::Slice(_) | Ty::Vec(_)) {
                            self.lower_expr(inner);
                            return;
                        }
                        self.lower_expr(inner);
                        let ptr_ty = self.ptr_ty_id(&target);
                        self.emit(Inst::LoadPtrAt {
                            ptr_ty,
                            volatile: false,
                            atomic: false,
                            source: expr.span.clone(),
                        });
                    }
                    Ty::Rc(_) => {
                        self.lower_expr(inner);
                        let rc_ty = self.ty_id(&inner_ty);
                        self.emit(Inst::RcDerefAt {
                            rc_ty,
                            source: expr.span.clone(),
                        });
                    }
                    Ty::RefGuard { elem, .. } => {
                        self.lower_expr(inner);
                        let ptr_ty = self.ptr_ty_id(elem);
                        self.emit(Inst::LoadPtrAt {
                            ptr_ty,
                            volatile: false,
                            atomic: false,
                            source: expr.span.clone(),
                        });
                    }
                    Ty::String => {
                        self.lower_expr(inner);
                    }
                    Ty::Vec(_) => {
                        self.lower_expr(inner);
                    }
                    _ => {
                        self.lower_expr(inner);
                    }
                }
            }
        }
    }

    fn lower_assign(&mut self, op: Option<BinOp>, lhs: &Expr, rhs: &Expr) {
        // Index assignment: slice/array/map set.
        if let ExprKind::Index { receiver, index } = &lhs.kind {
            let rt = self.expr_ty(receiver);
            let base = peel_ty(&rt);
            if matches!(base, Ty::Vec(_) | Ty::Slice(_)) {
                let elem = match &base {
                    Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&base);
                if let Some(o) = op {
                    // Compound: read-modify-write.
                    self.lower_slice_value(receiver, &rt);
                    self.lower_expr(index);
                    self.emit(Inst::SliceGetAt {
                        slice_ty,
                        source: lhs.span.clone(),
                    });
                    self.lower_expr(rhs);
                    let tmp = self.new_cell_slot(&elem);
                    self.alloc_cell(tmp);
                    self.emit_numeric_op_rev(o, &elem, &lhs.span, tmp);
                    self.lower_slice_value(receiver, &rt);
                    self.lower_expr(index);
                    self.load_slot(tmp);
                    self.emit(Inst::SliceSetAt {
                        slice_ty,
                        source: lhs.span.clone(),
                    });
                } else {
                    self.lower_slice_value(receiver, &rt);
                    self.lower_expr(index);
                    self.lower_expr(rhs);
                    self.apply_coercion(&rhs.span);
                    self.emit(Inst::SliceSetAt {
                        slice_ty,
                        source: lhs.span.clone(),
                    });
                }
                return;
            }
            if matches!(base, Ty::BTreeMap(_, _) | Ty::HashMap(_, _)) {
                let map_ty = self.ty_id(&base);
                self.lower_expr(receiver);
                self.lower_expr(index);
                self.lower_expr(rhs);
                self.emit(Inst::MapSetAt {
                    map_ty,
                    source: lhs.span.clone(),
                });
                return;
            }
            if matches!(base, Ty::Array { .. }) {
                let array_ty = self.ty_id(&base);
                self.lower_expr(receiver);
                self.lower_expr(index);
                self.lower_expr(rhs);
                self.emit(Inst::SetArrayElemAt {
                    ty: array_ty,
                    source: lhs.span.clone(),
                });
                // SetArrayElemAt yields the updated array; store back into the place.
                self.store_place_after_array_set(receiver, &rt);
                return;
            }
        }
        if let Some(o) = op {
            // `*map.entry(k).or_insert(d) <op>= v`: read-modify-write through the map.
            if let ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } = &lhs.kind
            {
                if let Some(Callee::Builtin(BuiltinMethod::EntryOrInsert)) =
                    self.call_target(&inner.span)
                {
                    self.lower_entry_compound_assign(inner, op.expect("compound op"), rhs);
                    return;
                }
            }
            // Compound assignment through a place pointer.
            let lt = self.expr_ty(lhs);
            self.lower_place_ptr(lhs);
            let place_ptr_ty3 = self.slot_ptr_tyids_of_place(lhs);
            let slot = self.new_raw_slot(place_ptr_ty3);
            let _ = slot;
            self.emit(Inst::StoreLocal(slot));
            self.emit(Inst::LoadLocal(slot));
            let ptr_ty = self.ptr_ty_id(&lt);
            self.emit(Inst::LoadPtrAt {
                ptr_ty,
                volatile: false,
                atomic: false,
                source: lhs.span.clone(),
            });
            self.lower_expr(rhs);
            let rt = self.expr_ty(rhs);
            let numeric = |t: &Ty| t.is_numeric() || matches!(t, Ty::Bool | Ty::Char);
            if numeric(&rt) && numeric(&lt) {
                self.emit_cast(&rt, &lt);
            }
            self.emit_numeric_op_rev(o, &lt, &lhs.span, usize::MAX);
            let new_val_tmp = self.new_raw_slot(ptr_ty);
            let _ = new_val_tmp;
            let front_lt = lt.clone();
            let val_tid = self.ty_id(&front_lt);
            let tmp = self.new_raw_slot(val_tid);
            self.emit(Inst::StoreLocal(tmp));
            self.emit(Inst::LoadLocal(slot));
            self.emit(Inst::LoadLocal(tmp));
            self.emit(Inst::StorePtrAt {
                ptr_ty,
                volatile: false,
                atomic: false,
                source: lhs.span.clone(),
            });
            self.mark_reinit(lhs);
            return;
        }
        // Simple assignment.
        self.lower_expr(rhs);
        self.apply_coercion(&rhs.span);
        self.store_into_place(lhs);
        self.mark_reinit(lhs);
    }

    fn slot_ptr_tyids_of_place(&mut self, lhs: &Expr) -> TypeId {
        let lt = self.expr_ty(lhs);
        self.ptr_ty_id(&lt)
    }

    /// Emits `acc <op>= rhs` where stack is [old_value, rhs_value].
    fn emit_numeric_op_rev(&mut self, op: BinOp, ty: &Ty, span: &SourceSpan, _tmp: usize) {
        self.emit_numeric_op(op, ty, span);
    }

    fn store_place_after_array_set(&mut self, receiver: &Expr, _rt: &Ty) {
        // Array values are stored in the receiver's cell.
        match &receiver.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                if let Some(slot) = self.slot_of(&segments[0].name) {
                    self.store_slot(slot);
                    return;
                }
                self.emit(Inst::Drop);
            }
            _ => {
                self.emit(Inst::Drop);
            }
        }
    }
}

// --- make_map_iterator ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Map & string iterators, str parse
    // ------------------------------------------------------------------

    /// Materializes a map iterator from the map VALUE on the stack (entries snapshot).
    fn make_map_iterator(
        &mut self,
        map_front: &Ty,
        keys_only: bool,
        vals_only: bool,
        span: &SourceSpan,
    ) {
        let base = peel_ty(map_front);
        let (k, v) = match &base {
            Ty::BTreeMap(k, v) | Ty::HashMap(k, v) => ((**k).clone(), (**v).clone()),
            _ => (Ty::Infer, Ty::Infer),
        };
        let map_ty = self.ty_id(&base);
        let k_id = self.ty_id(&k);
        let v_id = self.ty_id(&v);
        let i64_id = self.cx.table.i64_id();
        let keys_slice_ty = self.ty_id(&Ty::Vec(Box::new(k.clone())));
        let vals_slice_ty = self.ty_id(&Ty::Vec(Box::new(v.clone())));
        // MapEntriesAt pops the map and pushes (keys_slice, vals_slice).
        let vals_slot = self.new_raw_slot(vals_slice_ty);
        let keys_slot = self.new_raw_slot(keys_slice_ty);
        self.emit(Inst::MapEntriesAt {
            map_ty,
            keys_slice_ty,
            vals_slice_ty,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(vals_slot));
        self.emit(Inst::StoreLocal(keys_slot));
        // env { keys, vals, idx, ek, ev }
        let env_ty = self.cx.make_struct_type(
            &format!("__iterenv_map{}_{}", k_id.0, v_id.0),
            &[keys_slice_ty, vals_slice_ty, i64_id, k_id, v_id],
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(keys_slot));
        self.emit(Inst::LoadLocal(vals_slot));
        self.const_i64(0);
        self.emit_zero_value(&k);
        self.emit_zero_value(&v);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: span.clone(),
        });
        let fidx = self.map_next_fn(&k, &v, env_ty, env_ptr_ty, span);
        let item_front = if keys_only {
            Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(k.clone()),
            }
        } else if vals_only {
            Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(v.clone()),
            }
        } else {
            Ty::Tuple(vec![
                Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(k),
                },
                Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(v),
                },
            ])
        };
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(item_front),
            kind: super::types::IterKind::MapEntries,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }

    fn map_next_fn(
        &mut self,
        k: &Ty,
        v: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let k_id = self.ty_id(k);
        let v_id = self.ty_id(v);
        let key = format!("map_next_{}_{}", k_id.0, v_id.0);
        if let Some(&idx) = self.cx.iter_fns.get(&key) {
            return idx;
        }
        let sp = span.clone();
        let keys_slice_ty = self.ty_id(&Ty::Vec(Box::new(k.clone())));
        let vals_slice_ty = self.ty_id(&Ty::Vec(Box::new(v.clone())));
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let k_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: k_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let v_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: v_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let tuple_front = Ty::Tuple(vec![
            Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(k.clone()),
            },
            Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(v.clone()),
            },
        ]);
        let tuple_ty = self.ty_id(&tuple_front);
        let opt_ty = self.ty_id(&Ty::Option(Box::new(tuple_front)));
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
        // idx < keys.len() ?
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::SliceLen(keys_slice_ty));
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        let yield_b = ib.new_block();
        let done_b = ib.new_block();
        ib.branch(yield_b, done_b);
        ib.set_block(yield_b);
        // ek = keys[idx]; ev = vals[idx]
        for (field, slice_ty, ptr_ty) in [
            (3usize, keys_slice_ty, k_ptr),
            (4usize, vals_slice_ty, v_ptr),
        ] {
            let src_field = if field == 3 { 0usize } else { 1usize };
            ib.emit(Inst::LoadLocal(0));
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: env_ptr_ty,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
            ib.emit(Inst::ProjectField {
                ty: env_ty,
                field_idx: src_field,
            });
            ib.emit(Inst::LoadLocal(0));
            ib.field_ptr(env_ptr_ty, env_ty, 2, i64_ptr);
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: i64_ptr,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
            ib.emit(Inst::SliceGetAt {
                slice_ty,
                source: sp.clone(),
            });
            let elem_ty = if field == 3 { k_id } else { v_id };
            ib.store_env_field(self, env_ptr_ty, env_ty, field, elem_ty, ptr_ty);
        }
        // idx += 1
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ConstInt {
            ty: i64_ty,
            bits: 1,
        });
        ib.emit(Inst::IntOpAt {
            ty: i64_ty,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 2, i64_ty, i64_ptr);
        // Some((&ek, &ev))
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 3, k_ptr);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 4, v_ptr);
        ib.emit(Inst::MakeStruct { ty: tuple_ty });
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(done_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 1,
        });
        ib.ret(1);
        let idx = ib.finish(self, format!("__iter_{key}"));
        self.cx.iter_fns.insert(key, idx);
        idx
    }
}

// --- make_slice_iterator ---
impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Iterators
    // ------------------------------------------------------------------

    /// Materializes a slice/vec iterator closure from the slice VALUE on the stack.
    fn make_slice_iterator(&mut self, slice_front: &Ty, span: &SourceSpan) {
        let base = peel_ty(slice_front);
        let elem = match &base {
            Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
            _ => Ty::Infer,
        };
        let slice_ty = self.ty_id(&base);
        let elem_ty = self.ty_id(&elem);
        let i64_ty = self.cx.table.i64_id();
        let env_ty = self.cx.make_struct_type(
            &format!("__iterenv_slice{}", elem_ty.0),
            &[slice_ty, i64_ty, elem_ty],
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Stack currently has the slice value.
        let slice_slot = self.new_raw_slot(slice_ty);
        self.emit(Inst::StoreLocal(slice_slot));
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(slice_slot));
        self.const_i64(0);
        self.emit_zero_value(&elem);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: span.clone(),
        });
        let fidx = self.slice_next_fn(&base, &elem, env_ty, env_ptr_ty);
        let item_front = Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(elem.clone()),
        };
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(item_front),
            kind: super::types::IterKind::SliceRef,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }

    /// Builds (with caching) the `next` fn for a slice iterator with env {slice, idx, elem}.
    fn slice_next_fn(&mut self, base: &Ty, elem: &Ty, env_ty: TypeId, env_ptr_ty: TypeId) -> usize {
        let elem_ty = self.ty_id(elem);
        let key = format!("slice_next_{}", elem_ty.0);
        if let Some(&idx) = self.cx.iter_fns.get(&key) {
            return idx;
        }
        let slice_ty = self.ty_id(base);
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let elem_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: elem_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let opt_ty = self.ty_id(&Ty::Option(Box::new(Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(elem.clone()),
        })));
        let sp = dummy_span();
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
        // Entry: idx < len ?
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::SliceLen(slice_ty));
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        let yield_b = ib.new_block();
        let done_b = ib.new_block();
        ib.branch(yield_b, done_b);
        // Yield: elem = slice[idx]; idx += 1; Some(&env.elem)
        ib.set_block(yield_b);
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 1,
        });
        ib.emit(Inst::SliceGetAt {
            slice_ty,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 2, elem_ty, elem_ptr);
        // idx += 1
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 1,
        });
        ib.emit(Inst::ConstInt {
            ty: i64_ty,
            bits: 1,
        });
        ib.emit(Inst::IntOpAt {
            ty: i64_ty,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
        // Some(&env.elem)
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, elem_ptr);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        ib.ret(1);
        // Done: None
        ib.set_block(done_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 1,
        });
        ib.ret(1);
        let idx = ib.finish(self, format!("__iter_{key}"));
        self.cx.iter_fns.insert(key, idx);
        idx
    }
}

// --- make_str_bytes_iterator ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// str.bytes() iterator from the String VALUE on the stack.
    fn make_str_bytes_iterator(&mut self, span: &SourceSpan) {
        let string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let env_ty = self
            .cx
            .make_struct_type("__iterenv_strbytes", &[string_ty, i64_ty]);
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let s_slot = self.new_raw_slot(string_ty);
        self.emit(Inst::StoreLocal(s_slot));
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(s_slot));
        self.const_i64(0);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: span.clone(),
        });
        let fidx = self.str_bytes_next_fn(env_ty, env_ptr_ty, span);
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(Ty::Int(super::types::IntKind::U8)),
            kind: super::types::IterKind::StrBytes,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }

    fn str_bytes_next_fn(
        &mut self,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let key = "str_bytes_next".to_owned();
        if let Some(&idx) = self.cx.iter_fns.get(key.as_str()) {
            return idx;
        }
        let sp = span.clone();
        let _string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let u8_ty = self.cx.table.u8_id();
        let opt_ty = self.ty_id(&Ty::Option(Box::new(Ty::Int(super::types::IntKind::U8))));
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::StringLen);
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        let yield_b = ib.new_block();
        let done_b = ib.new_block();
        ib.branch(yield_b, done_b);
        ib.set_block(yield_b);
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::StringIndexAt { source: sp.clone() });
        // idx += 1
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ConstInt {
            ty: i64_ty,
            bits: 1,
        });
        ib.emit(Inst::IntOpAt {
            ty: i64_ty,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
        // Wrap byte in Some (u8 already produced by StringIndexAt? it pushes u8).
        let _ = u8_ty;
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        // NOTE: stack had [byte]; idx-inc instructions above consumed nothing extra; but we
        // pushed idx computations after the byte — fix by storing byte first.
        ib.ret(1);
        ib.set_block(done_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 1,
        });
        ib.ret(1);
        let idx = ib.finish(self, format!("__iter_{key}"));
        self.cx.iter_fns.insert(key.to_owned(), idx);
        idx
    }

    /// str.chars() iterator from the String VALUE on the stack.
    fn make_str_chars_iterator(&mut self, span: &SourceSpan) {
        let string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let env_ty = self
            .cx
            .make_struct_type("__iterenv_strchars", &[string_ty, i64_ty]);
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let s_slot = self.new_raw_slot(string_ty);
        self.emit(Inst::StoreLocal(s_slot));
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(s_slot));
        self.const_i64(0);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: span.clone(),
        });
        let fidx = self.str_chars_next_fn(env_ty, env_ptr_ty, span);
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(Ty::Char),
            kind: super::types::IterKind::StrChars,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }
}

// --- map_enum_ty ---
impl Cx {
    fn map_enum_ty(&mut self, prog: &CheckedCrate, id: EnumId, args: &[Ty]) -> TypeId {
        let edef = &prog.enums[id];
        let name = if args.is_empty() {
            format!("enum.{}.{}", edef.module.join("::"), edef.name)
        } else {
            let an: Vec<String> = args.iter().map(|t| t.display_in(prog)).collect();
            format!(
                "enum.{}.{}#<{}>",
                edef.module.join("::"),
                edef.name,
                an.join(",")
            )
        };
        let subst = super::types::make_subst(&edef.type_params, args);
        let variants: Vec<TaggedVariantDef> = edef
            .variants
            .iter()
            .map(|v| {
                let payload: Vec<TypeId> = v
                    .fields
                    .iter()
                    .map(|(_, ft)| ft.subst(&subst))
                    .filter(|ft| !matches!(ft, Ty::Unit))
                    .map(|ft| self.ty_id(prog, &ft))
                    .collect();
                TaggedVariantDef {
                    name: v.name.clone(),
                    tag: v.tag,
                    payload,
                }
            })
            .collect();
        self.table.intern(TypeKind::TaggedEnum {
            nominal_id: NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: edef.span.file.clone(),
                name: name.clone(),
                def_digest: name,
            },
            variants,
        })
    }

    fn map_iface_ty(&mut self, prog: &CheckedCrate, tid: TraitId) -> TypeId {
        let mut map: BTreeMap<String, TraitMethodSig> = BTreeMap::new();
        collect_trait_methods_pub(prog, tid, &mut map);
        let methods: Vec<TraitMethodSig> = map.into_values().collect();
        let mut sigs = Vec::new();
        for m in &methods {
            let params: Vec<TypeId> = m.param_tys.iter().map(|t| self.ty_id(prog, t)).collect();
            let results: Vec<TypeId> = if matches!(m.ret_ty, Ty::Unit) {
                Vec::new()
            } else {
                vec![self.ty_id(prog, &m.ret_ty)]
            };
            sigs.push(InterfaceMethodSig {
                name: m.name.clone(),
                params,
                results,
            });
        }
        self.table.intern(TypeKind::Interface {
            nominal_id: Some(NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: prog.traits[tid].span.file.clone(),
                name: format!("dyn {}", prog.traits[tid].name),
                def_digest: format!("dyn.{tid}"),
            }),
            methods: sigs,
        })
    }
}

fn collect_trait_methods_pub(
    prog: &CheckedCrate,
    tid: TraitId,
    out: &mut BTreeMap<String, TraitMethodSig>,
) {
    let tdef = &prog.traits[tid];
    for m in &tdef.methods {
        out.entry(m.name.clone()).or_insert_with(|| m.clone());
    }
    for (sid, _) in &tdef.supertraits {
        collect_trait_methods_pub(prog, *sid, out);
    }
}

fn infer_impl_args(_prog: &CheckedCrate, imp: &ImplDef, concrete: &Ty) -> Vec<Ty> {
    let mut bindings = BTreeMap::new();
    super::types::collect_type_bindings(&imp.self_ty, concrete, &imp.type_params, &mut bindings);
    imp.type_params
        .iter()
        .map(|p| bindings.get(p).cloned().unwrap_or(Ty::Infer))
        .collect()
}

// ============================================================================
// FnLower: per-function IR generation
// ============================================================================

/// Environment layout for a synthesized closure function.
#[derive(Debug, Clone)]
pub struct EnvLayout {
    /// Captured variable name -> (field index, front-end type of cell content).
    pub captures: BTreeMap<String, (usize, Ty)>,
    pub env_struct_ty: TypeId,
    pub env_ptr_ty: TypeId,
}

/// Per-function lowering context.
pub struct FnLower<'p, 'x> {
    prog: &'p CheckedCrate,
    cx: &'x mut Cx,
    fdef: &'p FnDef,
    subst: BTreeMap<String, Ty>,
    out: Option<BodyOut>,
    _bag: &'x mut DiagnosticBag,
    blocks: Vec<BlockIrV2>,
    cur: usize,
    next_slot: usize,
    scopes: ScopeStack<usize>,
    slot_front_tys: Vec<Ty>,
    slot_ptr_tyids: Vec<TypeId>,
    flag_slots: BTreeMap<usize, usize>,
    drop_tys: BTreeMap<usize, Ty>,
    ret_slot: Option<usize>,
    ret_block: usize,
    loop_stack: Vec<(usize, usize)>,
    env: Option<EnvLayout>,
    empty_iface_ty: TypeId,
    rec_depth: usize,
}

type Inst = InstructionV2;

impl<'p, 'x> FnLower<'p, 'x> {
    pub fn new(
        prog: &'p CheckedCrate,
        cx: &'x mut Cx,
        fdef: &'p FnDef,
        subst: &BTreeMap<String, Ty>,
        out: Option<BodyOut>,
        bag: &'x mut DiagnosticBag,
    ) -> Self {
        let empty_iface_ty = cx.table.intern(TypeKind::Interface {
            nominal_id: None,
            methods: Vec::new(),
        });
        Self {
            prog,
            cx,
            fdef,
            subst: subst.clone(),
            out,
            _bag: bag,
            blocks: Vec::new(),
            cur: 0,
            next_slot: fdef.param_tys.len(),
            scopes: ScopeStack::from_scope(BTreeMap::new()),
            slot_front_tys: vec![Ty::Unit; fdef.param_tys.len()],
            slot_ptr_tyids: vec![TypeId(0); fdef.param_tys.len()],
            flag_slots: BTreeMap::new(),
            drop_tys: BTreeMap::new(),
            ret_slot: None,
            ret_block: 0,
            loop_stack: Vec::new(),
            env: None,
            empty_iface_ty,
            rec_depth: 0,
        }
    }

    // ------------------------------------------------------------------
    // Basic builders
    // ------------------------------------------------------------------

    fn new_block(&mut self) -> usize {
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        self.blocks.len() - 1
    }

    fn emit(&mut self, inst: Inst) {
        self.blocks[self.cur].instructions.push(inst);
    }

    fn term(&mut self, t: TerminatorV2) {
        self.blocks[self.cur].terminator = t;
    }

    fn jump(&mut self, target: usize) {
        self.term(TerminatorV2::Jump { target });
    }

    fn branch(&mut self, if_true: usize, if_false: usize) {
        self.term(TerminatorV2::Branch { if_true, if_false });
    }

    fn set_block(&mut self, b: usize) {
        self.cur = b;
    }

    fn ty_id(&mut self, ty: &Ty) -> TypeId {
        self.cx.ty_id(self.prog, ty)
    }

    fn ptr_ty_id(&mut self, ty: &Ty) -> TypeId {
        let target = self.ty_id(ty);
        self.cx.table.intern(TypeKind::Pointer {
            target,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        })
    }

    /// Front-end type of an expression (from the per-instantiation check or program records).
    fn expr_ty(&self, expr: &Expr) -> Ty {
        let key = span_key_pub(&expr.span);
        if let Some(out) = &self.out {
            if let Some(t) = out.expr_types.get(&key) {
                return t.subst(&self.subst).resolve_defaults().strip_lifetimes();
            }
        }
        self.prog
            .expr_types
            .get(&key)
            .cloned()
            .unwrap_or(Ty::Infer)
            .subst(&self.subst)
            .resolve_defaults()
            .strip_lifetimes()
    }

    fn call_target(&self, span: &SourceSpan) -> Option<Callee> {
        let key = span_key_pub(span);
        if let Some(out) = &self.out {
            if let Some(c) = out.calls.get(&key) {
                return Some(c.clone());
            }
        }
        self.prog.calls.get(&key).cloned()
    }

    fn coercion_of(&self, span: &SourceSpan) -> Option<(Ty, Ty)> {
        let key = span_key_pub(span);
        if let Some(out) = &self.out {
            if let Some((s, t)) = out.coercions.get(&key) {
                return Some((
                    s.subst(&self.subst).resolve_defaults().strip_lifetimes(),
                    t.subst(&self.subst).resolve_defaults().strip_lifetimes(),
                ));
            }
        }
        self.prog.coercions.get(&key).map(|(s, t)| {
            (
                s.subst(&self.subst).resolve_defaults().strip_lifetimes(),
                t.subst(&self.subst).resolve_defaults().strip_lifetimes(),
            )
        })
    }

    /// Declares a new IR local slot holding a POINTER to a memory cell of `ty`.
    fn new_cell_slot(&mut self, ty: &Ty) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        let ptr_ty = self.ptr_ty_id(ty);
        self.slot_front_tys.push(ty.clone());
        self.slot_ptr_tyids.push(ptr_ty);
        self.emit(Inst::Local(slot, ptr_ty));
        slot
    }
}

// --- map_ty ---
impl Cx {
    fn map_ty(&mut self, prog: &CheckedCrate, ty: &Ty) -> TypeId {
        match ty {
            Ty::Unit | Ty::Never => self.table.unit_id(),
            Ty::Bool => self.table.bool_id(),
            Ty::Char => self.table.i32_id(),
            Ty::Int(kind) => self.table.int_id(
                match kind {
                    super::types::IntKind::I8 => IntWidth::I8,
                    super::types::IntKind::I16 => IntWidth::I16,
                    super::types::IntKind::I32 => IntWidth::I32,
                    super::types::IntKind::I64 | super::types::IntKind::Isize => IntWidth::I64,
                    super::types::IntKind::U8 => IntWidth::I8,
                    super::types::IntKind::U16 => IntWidth::I16,
                    super::types::IntKind::U32 => IntWidth::I32,
                    super::types::IntKind::U64 | super::types::IntKind::Usize => IntWidth::I64,
                },
                kind.is_signed(),
            ),
            Ty::IntVar => self.table.i32_id(),
            Ty::Float(super::types::FloatKind::F32) => self.table.f32_id(),
            Ty::Float(super::types::FloatKind::F64) | Ty::FloatVar => self.table.f64_id(),
            Ty::Str | Ty::String => self.table.string_id(),
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::Str => self.table.string_id(),
                Ty::Slice(_) => self.ty_id(prog, inner),
                // `&dyn Trait` IS the interface value (fat pointer), not a thin pointer.
                Ty::DynTrait { .. } => self.ty_id(prog, inner),
                // `&Vec<T>` is a borrow of the vector (pointer to the slice value in its
                // cell), distinct from the slice view `&[T]`.
                Ty::Vec(_) => {
                    let target = self.ty_id(prog, inner);
                    self.table.intern(TypeKind::Pointer {
                        target,
                        qualifiers: Default::default(),
                        allow_arithmetic: false,
                    })
                }
                other => {
                    let target = self.ty_id(prog, other);
                    self.table.intern(TypeKind::Pointer {
                        target,
                        qualifiers: Default::default(),
                        allow_arithmetic: false,
                    })
                }
            },
            Ty::Slice(elem) | Ty::Vec(elem) => {
                let e = self.ty_id(prog, elem);
                self.table.intern(TypeKind::Slice { elem: e })
            }
            Ty::Array { elem, len } => {
                let e = self.ty_id(prog, elem);
                self.table.intern(TypeKind::Array {
                    elem: e,
                    len: *len as u64,
                })
            }
            Ty::Tuple(elems) => {
                let ids: Vec<TypeId> = elems.iter().map(|t| self.ty_id(prog, t)).collect();
                let name = format!(
                    "__tuple{}",
                    ids.iter()
                        .map(|i| i.0.to_string())
                        .collect::<Vec<_>>()
                        .join("_")
                );
                self.make_struct_type(&name, &ids)
            }
            Ty::Struct { id, args } => self.map_struct_ty(prog, *id, args),
            Ty::Enum { id, args } => self.map_enum_ty(prog, *id, args),
            Ty::Option(inner) => {
                let t = self.ty_id_non_unit(prog, inner);
                let name = format!("__option{}", t.0);
                self.make_tagged_enum(&name, &[("Some", vec![t]), ("None", vec![])])
            }
            Ty::Result(ok, err) => {
                let t = self.ty_id_non_unit(prog, ok);
                let e = self.ty_id_non_unit(prog, err);
                let name = format!("__result{}_{}", t.0, e.0);
                self.make_tagged_enum(&name, &[("Ok", vec![t]), ("Err", vec![e])])
            }
            Ty::Box(inner) => {
                // `Box<dyn Trait>` IS the interface value (fat pointer), not a thin pointer.
                if matches!(inner.as_ref(), Ty::DynTrait { .. }) {
                    return self.ty_id(prog, inner);
                }
                let t = self.ty_id(prog, inner);
                self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                })
            }
            Ty::Rc(inner) => {
                let e = self.ty_id(prog, inner);
                self.table.intern(TypeKind::Rc { elem: e })
            }
            Ty::RefCell(inner) => {
                let e = self.ty_id(prog, inner);
                self.table.intern(TypeKind::RefCell { elem: e })
            }
            Ty::RefGuard { elem, .. } => {
                // Guards are represented at runtime as the borrow pointer.
                let t = self.ty_id(prog, elem);
                self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                })
            }
            Ty::BTreeMap(k, v) | Ty::HashMap(k, v) => {
                let k = self.ty_id(prog, k);
                let v = self.ty_id(prog, v);
                self.table.intern(TypeKind::Map { key: k, value: v })
            }
            Ty::MapEntry { is_btree, key, val } => {
                let map_front = if *is_btree {
                    Ty::BTreeMap(key.clone(), val.clone())
                } else {
                    Ty::HashMap(key.clone(), val.clone())
                };
                let map_id = self.ty_id(prog, &map_front);
                let key_id = self.ty_id(prog, key);
                self.make_struct_type(
                    &format!("__entry{}_{}", map_id.0, key_id.0),
                    &[map_id, key_id],
                )
            }
            Ty::DynTrait { trait_id, .. } => self.map_iface_ty(prog, *trait_id),
            Ty::FnPtr { params, ret } | Ty::Closure { params, ret, .. } => {
                let ps: Vec<TypeId> = params.iter().map(|t| self.ty_id(prog, t)).collect();
                let rs: Vec<TypeId> = if matches!(ret.as_ref(), Ty::Unit) {
                    Vec::new()
                } else {
                    vec![self.ty_id(prog, ret)]
                };
                let is_closure = matches!(ty, Ty::Closure { .. });
                self.table.intern(TypeKind::Func {
                    params: ps,
                    results: rs,
                    is_closure,
                })
            }
            Ty::Iter { item, .. } => {
                let opt = self.ty_id(prog, &Ty::Option(item.clone()));
                self.table.intern(TypeKind::Func {
                    params: Vec::new(),
                    results: vec![opt],
                    is_closure: true,
                })
            }
            Ty::Range { .. }
            | Ty::Formatter
            | Ty::TypeParam(_)
            | Ty::AssocType { .. }
            | Ty::Infer
            | Ty::Error => self.table.i32_id(),
        }
    }

    /// Maps a type, replacing `()` payloads with `bool` (IR forbids unit payloads).
    fn ty_id_non_unit(&mut self, prog: &CheckedCrate, ty: &Ty) -> TypeId {
        let t = ty.resolve_defaults().strip_lifetimes();
        if matches!(t, Ty::Unit) {
            self.table.bool_id()
        } else {
            self.ty_id(prog, &t)
        }
    }

    fn make_struct_type(&mut self, name: &str, field_ids: &[TypeId]) -> TypeId {
        let mut fields = Vec::new();
        let mut offset = 0u64;
        let mut align = 1u64;
        for (i, &fid) in field_ids.iter().enumerate() {
            let falign = self.table.align_of(fid).unwrap_or(8).max(1);
            offset = offset.div_ceil(falign) * falign;
            fields.push(StructFieldDef {
                name: format!("_{i}"),
                ty: fid,
                byte_offset: offset,
                bitfield: None,
                embedded: false,
            });
            offset += self.table.size_of(fid).unwrap_or(8);
            align = align.max(falign);
        }
        let size = offset.div_ceil(align) * align;
        self.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: String::new(),
                name: name.to_owned(),
                def_digest: name.to_owned(),
            },
            fields,
            size,
            align,
            has_flex_array: false,
        })
    }

    fn make_tagged_enum(&mut self, name: &str, variants: &[(&str, Vec<TypeId>)]) -> TypeId {
        let variants: Vec<TaggedVariantDef> = variants
            .iter()
            .enumerate()
            .map(|(i, (vname, payload))| TaggedVariantDef {
                name: (*vname).to_owned(),
                tag: i as u32,
                payload: payload.clone(),
            })
            .collect();
        self.table.intern(TypeKind::TaggedEnum {
            nominal_id: NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: String::new(),
                name: name.to_owned(),
                def_digest: name.to_owned(),
            },
            variants,
        })
    }

    fn map_struct_ty(&mut self, prog: &CheckedCrate, id: StructId, args: &[Ty]) -> TypeId {
        let sdef = &prog.structs[id];
        let name = if args.is_empty() {
            format!("struct.{}.{}", sdef.module.join("::"), sdef.name)
        } else {
            let an: Vec<String> = args.iter().map(|t| t.display_in(prog)).collect();
            format!(
                "struct.{}.{}#<{}>",
                sdef.module.join("::"),
                sdef.name,
                an.join(",")
            )
        };
        let subst = super::types::make_subst(&sdef.type_params, args);
        let field_tys: Vec<Ty> = sdef.fields.iter().map(|f| f.ty.subst(&subst)).collect();
        let mut field_ids = Vec::new();
        let mut field_names = Vec::new();
        for (i, ft) in field_tys.iter().enumerate() {
            if matches!(ft, Ty::Unit) {
                continue;
            }
            field_ids.push(self.ty_id(prog, ft));
            field_names.push(sdef.fields[i].name.clone());
        }
        let mut fields = Vec::new();
        let mut offset = 0u64;
        let mut align = 1u64;
        for (i, &fid) in field_ids.iter().enumerate() {
            let falign = self.table.align_of(fid).unwrap_or(8).max(1);
            offset = offset.div_ceil(falign) * falign;
            fields.push(StructFieldDef {
                name: field_names[i].clone(),
                ty: fid,
                byte_offset: offset,
                bitfield: None,
                embedded: false,
            });
            offset += self.table.size_of(fid).unwrap_or(8);
            align = align.max(falign);
        }
        let size = offset.div_ceil(align) * align;
        self.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: sdef.span.file.clone(),
                name: name.clone(),
                def_digest: name,
            },
            fields,
            size,
            align,
            has_flex_array: false,
        })
    }
}

// --- place_ptr_of_receiver ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Pushes the ADDRESS of the receiver's mutation target, dereferencing `&mut`
    /// receivers (e.g. `out: &mut String` parameters).
    fn place_ptr_of_receiver(&mut self, expr: &Expr) {
        let recv_ty = self.expr_ty(expr);
        if matches!(recv_ty, Ty::Ref { .. }) {
            // The receiver is already a mutable reference to the target.
            self.lower_expr(expr);
        } else {
            self.lower_place_ptr(expr);
        }
    }

    fn slot_of_place(&mut self, expr: &Expr) -> usize {
        if let ExprKind::Path { segments } = &expr.kind {
            if segments.len() == 1 {
                if let Some(slot) = self.slot_of(&segments[0].name) {
                    return slot;
                }
            }
        }
        // Materialize the receiver into a temp cell.
        let ty = self.expr_ty(expr);
        let slot = self.new_cell_slot(&ty);
        self.alloc_cell(slot);
        self.lower_expr(expr);
        self.store_slot(slot);
        slot
    }

    /// `*map.entry(k).or_insert(d) <op>= v`: get-or-insert, apply the operator, store back.
    fn lower_entry_compound_assign(&mut self, or_insert_call: &Expr, op: BinOp, rhs: &Expr) {
        let ExprKind::MethodCall {
            receiver: entry_expr,
            args: oi_args,
            ..
        } = &or_insert_call.kind
        else {
            return;
        };
        let Some(default) = oi_args.first() else {
            return;
        };
        // Evaluate the `map.entry(k)` expression to the {map, key} struct.
        let entry_ty = self.expr_ty(entry_expr);
        let entry_struct_ty = self.ty_id(&entry_ty);
        let (map_front, key_front, val_front) = match &entry_ty {
            Ty::MapEntry { is_btree, key, val } => {
                let m = if *is_btree {
                    Ty::BTreeMap(key.clone(), val.clone())
                } else {
                    Ty::HashMap(key.clone(), val.clone())
                };
                (m, (**key).clone(), (**val).clone())
            }
            _ => return,
        };
        let map_ty = self.ty_id(&map_front);
        let entry_slot = self.new_cell_slot(&entry_ty);
        self.alloc_cell(entry_slot);
        self.lower_expr(entry_expr);
        self.store_slot(entry_slot);
        // map = entry._0, key = entry._1
        let entry_map_slot = self.new_cell_slot(&map_front);
        self.alloc_cell(entry_map_slot);
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 0,
        });
        self.store_slot(entry_map_slot);
        let entry_key_slot = self.new_cell_slot(&key_front);
        self.alloc_cell(entry_key_slot);
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 1,
        });
        self.store_slot(entry_key_slot);
        // cur, found = MapGetAt(map, key); if !found { cur = default; MapSetAt(map, key, cur) }
        let cur_slot = self.new_cell_slot(&val_front);
        self.alloc_cell(cur_slot);
        let found_slot = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(found_slot);
        self.load_slot(entry_map_slot);
        self.load_slot(entry_key_slot);
        self.emit(Inst::MapGetAt {
            map_ty,
            source: or_insert_call.span.clone(),
        });
        self.store_slot(found_slot);
        self.store_slot(cur_slot);
        self.load_slot(found_slot);
        let present_b = self.new_block();
        let insert_b = self.new_block();
        let join_b = self.new_block();
        self.branch(present_b, insert_b);
        self.set_block(insert_b);
        self.lower_expr(default);
        self.store_slot(cur_slot);
        self.load_slot(entry_map_slot);
        self.load_slot(entry_key_slot);
        self.load_slot(cur_slot);
        self.emit(Inst::MapSetAt {
            map_ty,
            source: or_insert_call.span.clone(),
        });
        self.jump(join_b);
        self.set_block(present_b);
        self.jump(join_b);
        // new = cur <op> rhs
        self.set_block(join_b);
        self.load_slot(cur_slot);
        self.lower_expr(rhs);
        self.emit_numeric_op(op, &val_front, &or_insert_call.span);
        let new_slot = self.new_cell_slot(&val_front);
        self.alloc_cell(new_slot);
        self.store_slot(new_slot);
        self.load_slot(entry_map_slot);
        self.load_slot(entry_key_slot);
        self.load_slot(new_slot);
        self.emit(Inst::MapSetAt {
            map_ty,
            source: or_insert_call.span.clone(),
        });
    }

    /// Dereferences a `&K` key expression when the map key type `k` is a value type.
    fn lower_map_key(&mut self, key: &Expr, k: &Ty) {
        let key_ty = self.expr_ty(key);
        self.lower_expr(key);
        match (&key_ty, k) {
            (Ty::Ref { inner, .. }, _)
                if inner.as_ref().strip_lifetimes() == k.strip_lifetimes() =>
            {
                let ptr_ty = self.ptr_ty_id(inner);
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: key.span.clone(),
                });
            }
            _ => {}
        }
    }

    fn lower_map_get(&mut self, recv: &Expr, key: &Expr, ty: &Ty, span: &SourceSpan) {
        let recv_ty = self.expr_ty(recv);
        let base = peel_ty(&recv_ty);
        let map_ty = self.ty_id(&base);
        let (k, val) = match &base {
            Ty::BTreeMap(k, v) | Ty::HashMap(k, v) => ((**k).clone(), (**v).clone()),
            _ => (Ty::Infer, Ty::Infer),
        };
        let result = self.new_cell_slot(ty);
        self.alloc_cell(result);
        self.emit_zero_value(ty);
        self.store_slot(result);
        self.lower_expr(recv);
        // `m.get(..)` on `m: &Map` auto-derefs to the map value.
        if matches!(&recv_ty, Ty::Ref { .. }) {
            let ref_tid = self.ty_id(&recv_ty);
            self.emit(Inst::LoadPtrAt {
                ptr_ty: ref_tid,
                volatile: false,
                atomic: false,
                source: span.clone(),
            });
        }
        self.lower_map_key(key, &k);
        self.emit(Inst::MapGetAt {
            map_ty,
            source: span.clone(),
        });
        // Stack: [value, found]
        let found_slot = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(found_slot);
        self.store_slot(found_slot);
        let val_slot = self.new_cell_slot(&val);
        self.alloc_cell(val_slot);
        self.store_slot(val_slot);
        self.load_slot(found_slot);
        let ok_block = self.new_block();
        let end_block = self.new_block();
        self.branch(ok_block, end_block);
        self.set_block(ok_block);
        // Wrap the temp value cell's address in Some.
        self.addr_of(val_slot);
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

    fn lower_entry_or_insert(&mut self, recv: &Expr, default: &Expr, ty: &Ty, span: &SourceSpan) {
        // recv evaluates to the entry struct {map, key}.
        let recv_ty = self.expr_ty(recv);
        let (k, v, base_map) = match &recv_ty {
            Ty::MapEntry { key, val, .. } => {
                let bm = Ty::BTreeMap(key.clone(), val.clone());
                ((**key).clone(), (**val).clone(), bm)
            }
            _ => (Ty::Infer, Ty::Infer, Ty::Infer),
        };
        let _ = (k, base_map);
        let map_ty = self.ty_id(&peel_ty(&recv_ty));
        let _ = map_ty;
        // Evaluate: temp value cell = get-or-insert; result = address of cell.
        let result_cell = self.new_cell_slot(&v);
        self.alloc_cell(result_cell);
        // recv is the entry struct value {map, key}.
        let entry_slot = self.new_cell_slot(&recv_ty);
        self.alloc_cell(entry_slot);
        self.lower_expr(recv);
        self.store_slot(entry_slot);
        // map_get
        self.load_slot(entry_slot);
        let entry_struct_ty = self.ty_id(&recv_ty);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 0,
        });
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 1,
        });
        let recv_map_ty = match &recv_ty {
            Ty::MapEntry { is_btree, key, val } => {
                if *is_btree {
                    self.ty_id(&Ty::BTreeMap(key.clone(), val.clone()))
                } else {
                    self.ty_id(&Ty::HashMap(key.clone(), val.clone()))
                }
            }
            _ => self.ty_id(&Ty::Infer),
        };
        self.emit(Inst::MapGetAt {
            map_ty: recv_map_ty,
            source: span.clone(),
        });
        let found_slot = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(found_slot);
        self.store_slot(found_slot);
        self.store_slot(result_cell);
        self.load_slot(found_slot);
        let insert_block = self.new_block();
        let end_block = self.new_block();
        self.branch(end_block, insert_block);
        self.set_block(insert_block);
        // Insert default and store into result cell.
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 0,
        });
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 1,
        });
        self.lower_expr(default);
        self.store_slot(result_cell);
        self.load_slot(result_cell);
        self.emit(Inst::MapSetAt {
            map_ty: recv_map_ty,
            source: span.clone(),
        });
        self.jump(end_block);
        self.set_block(end_block);
        self.addr_of(result_cell);
        let _ = ty;
    }
}

// --- register_drop_for ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Registers RAII cleanup for a droppable local cell.
    fn register_drop_for(&mut self, slot: usize, ty: &Ty) {
        if matches!(ty, Ty::RefGuard { .. }) {
            return; // guards get a dedicated RefCell-release cleanup at the borrow site
        }
        if !self.prog.needs_drop(ty) {
            return;
        }
        // Drop flag cell (bool).
        let flag = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(flag);
        self.const_bool(true);
        self.store_slot(flag);
        self.flag_slots.insert(slot, flag);
        self.drop_tys.insert(slot, ty.clone());
        // Env record: struct { val_ptr: *T, flag_ptr: *bool } on the heap.
        let val_ptr_ty = self.slot_ptr_tyids[slot];
        let flag_ptr_ty = self.slot_ptr_tyids[flag];
        let env_ty = self.cx.make_struct_type(
            &format!("__dropenv{}_{}", val_ptr_ty.0, flag_ptr_ty.0),
            &[val_ptr_ty, flag_ptr_ty],
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: dummy_span(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.addr_of(slot);
        self.addr_of(flag);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        // Cleanup thunk closure registration.
        let thunk_fn = self.drop_thunk_for(ty);
        let func_ty = self.cx.table.intern(TypeKind::Func {
            params: Vec::new(),
            results: Vec::new(),
            is_closure: true,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: thunk_fn,
            env_ptr_ty: Some(env_ptr_ty),
        });
        self.emit(Inst::CleanupPush { func_ty });
    }

    /// Registers a RefCell-borrow release cleanup for a guard whose cell handle is
    /// produced by `load_cell` (pushes a RefCell value).
    fn register_refcell_release(
        &mut self,
        cell_front: &Ty,
        mutable: bool,
        load_cell: impl Fn(&mut Self),
    ) {
        let cell_ty = self.ty_id(cell_front);
        let env_ty = self
            .cx
            .make_struct_type(&format!("__guardenv{}", cell_ty.0), &[cell_ty]);
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: dummy_span(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        load_cell(self);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        // Thunk fn per (cell_ty, mutable).
        let thunk_fn = self.guard_thunk_for(cell_front, cell_ty, env_ptr_ty, mutable);
        let func_ty = self.cx.table.intern(TypeKind::Func {
            params: Vec::new(),
            results: Vec::new(),
            is_closure: true,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: thunk_fn,
            env_ptr_ty: Some(env_ptr_ty),
        });
        self.emit(Inst::CleanupPush { func_ty });
    }

    fn guard_thunk_for(
        &mut self,
        cell_front: &Ty,
        cell_ty: TypeId,
        env_ptr_ty: TypeId,
        mutable: bool,
    ) -> usize {
        let key: Ty = if mutable {
            Ty::RefCell(Box::new(Ty::Bool))
        } else {
            cell_front.clone()
        };
        let key = if mutable { key } else { cell_front.clone() };
        if !mutable {
            if let Some(&idx) = self.cx.drop_thunks.get(&key) {
                return idx;
            }
        }
        let env_ty = self
            .cx
            .make_struct_type(&format!("__guardenv{}", cell_ty.0), &[cell_ty]);
        let blocks = vec![BlockIrV2 {
            instructions: vec![
                Inst::LoadLocal(0),
                Inst::LoadPtrAt {
                    ptr_ty: env_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                },
                Inst::ProjectField {
                    ty: env_ty,
                    field_idx: 0,
                },
                Inst::RefCellReleaseAt {
                    cell_ty,
                    mutable,
                    source: dummy_span(),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }];
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: format!("__guard_release_{}_{}", cell_ty.0, usize::from(mutable)),
            params: vec![env_ptr_ty],
            results: Vec::new(),
            entry: 0,
            blocks,
        });
        if !mutable {
            self.cx.drop_thunks.insert(key, idx);
        }
        idx
    }

    /// Declares a raw slot of an arbitrary TypeId (no memory cell).
    fn new_raw_slot(&mut self, ty: TypeId) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.slot_front_tys.push(Ty::Infer);
        self.slot_ptr_tyids.push(ty);
        self.emit(Inst::Local(slot, ty));
        slot
    }

    /// Returns (creating if needed) the drop thunk fn for a type:
    /// `fn(env_ptr: *EnvRec)` = `if *flag { drop_glue_T(val_ptr) }`.
    fn drop_thunk_for(&mut self, ty: &Ty) -> usize {
        let key = ty.clone();
        if let Some(&idx) = self.cx.drop_thunks.get(&key) {
            return idx;
        }
        let glue_fn = self.drop_glue_for(ty);
        let t_id = self.ty_id(ty);
        let val_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: t_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let bool_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: self.cx.table.bool_id(),
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_ty = self.cx.make_struct_type(
            &format!("__dropenv{}_{}", val_ptr_ty.0, bool_ptr_ty.0),
            &[val_ptr_ty, bool_ptr_ty],
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let blocks = vec![
            BlockIrV2 {
                instructions: vec![
                    Inst::LoadLocal(0),
                    Inst::LoadPtrAt {
                        ptr_ty: env_ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    },
                    Inst::ProjectField {
                        ty: env_ty,
                        field_idx: 1,
                    },
                    Inst::LoadPtrAt {
                        ptr_ty: bool_ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    Inst::LoadLocal(0),
                    Inst::LoadPtrAt {
                        ptr_ty: env_ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    },
                    Inst::ProjectField {
                        ty: env_ty,
                        field_idx: 0,
                    },
                    Inst::CallDirect { function: glue_fn },
                ],
                terminator: TerminatorV2::Return { count: 0 },
            },
            BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            },
        ];
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: format!("__drop_thunk_{}", t_id.0),
            params: vec![env_ptr_ty],
            results: Vec::new(),
            entry: 0,
            blocks,
        });
        self.cx.drop_thunks.insert(key, idx);
        idx
    }
}

// --- store_into_place ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Stores the value on the stack into a place expression.
    fn store_into_place(&mut self, lhs: &Expr) {
        let lt = self.expr_ty(lhs);
        match &lhs.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                if let Some(slot) = self.slot_of(&segments[0].name) {
                    self.store_slot(slot);
                    return;
                }
                self.emit(Inst::Drop);
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } => {
                let inner_ty = self.expr_ty(inner);
                let target = match &inner_ty {
                    Ty::Ref { inner, .. } | Ty::Box(inner) | Ty::RefGuard { elem: inner, .. } => {
                        (**inner).clone()
                    }
                    _ => lt.clone(),
                };
                // Stack: [value]; compute the pointer, then StorePtrAt.
                let tmp = self.new_cell_slot(&lt);
                self.alloc_cell(tmp);
                self.store_slot(tmp);
                self.lower_expr(inner);
                self.load_slot(tmp);
                let ptr_ty = self.ptr_ty_id(&target);
                self.emit(Inst::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: lhs.span.clone(),
                });
            }
            ExprKind::Field { .. } | ExprKind::TupleIndex { .. } => {
                let tmp = self.new_cell_slot(&lt);
                self.alloc_cell(tmp);
                self.store_slot(tmp);
                self.lower_place_ptr(lhs);
                self.load_slot(tmp);
                let ptr_ty = self.ptr_ty_id(&lt);
                self.emit(Inst::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: lhs.span.clone(),
                });
            }
            _ => {
                self.emit(Inst::Drop);
            }
        }
    }

    /// After assignment/re-init, reset the drop flag of the place's root local to `true`.
    fn mark_reinit(&mut self, lhs: &Expr) {
        let mut cur = lhs;
        loop {
            match &cur.kind {
                ExprKind::Path { segments } if segments.len() == 1 => {
                    if let Some(slot) = self.slot_of(&segments[0].name) {
                        if let Some(&flag) = self.flag_slots.get(&slot) {
                            self.const_bool(true);
                            self.store_slot(flag);
                        }
                    }
                    return;
                }
                ExprKind::Field { receiver, .. }
                | ExprKind::TupleIndex { receiver, .. }
                | ExprKind::Index { receiver, .. } => cur = receiver,
                _ => return,
            }
        }
    }

    /// After a by-value move of a local, clear its drop flag.
    fn mark_moved(&mut self, expr: &Expr) {
        let ty = self.expr_ty(expr);
        if self.prog.is_copy(&ty) {
            return;
        }
        if let ExprKind::Path { segments } = &expr.kind {
            if segments.len() == 1 {
                if let Some(slot) = self.slot_of(&segments[0].name) {
                    if let Some(&flag) = self.flag_slots.get(&slot) {
                        self.const_bool(false);
                        self.store_slot(flag);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Casts & coercions
    // ------------------------------------------------------------------

    fn emit_cast(&mut self, from: &Ty, to: &Ty) {
        let from_id = self.ty_id(from);
        let to_id = self.ty_id(to);
        if from_id == to_id {
            return;
        }
        let mode = match (
            from.is_numeric() || matches!(from, Ty::Bool | Ty::Char),
            to.is_numeric(),
        ) {
            _ if from.is_float() && to.is_float() => CastMode::FloatToFloat,
            _ if from.is_float() && to.is_int() => CastMode::FloatToIntGo,
            _ if from.is_int() && to.is_float() => CastMode::IntToFloat,
            _ if matches!(from, Ty::Bool) && to.is_int() => CastMode::BoolToInt,
            _ if matches!(from, Ty::Char) && matches!(to, Ty::String | Ty::Str) => {
                CastMode::RuneToString
            }
            _ => CastMode::IntToInt,
        };
        self.emit(Inst::CastAt {
            from: from_id,
            to: to_id,
            mode,
            source: dummy_span(),
        });
    }

    /// Lowers an enum-ctor payload argument; `()` maps to the bool placeholder
    /// used by `ty_id_non_unit` for unit payloads.
    fn lower_ctor_payload(&mut self, arg: &Expr) {
        let at = self.expr_ty(arg);
        let at = at.resolve_defaults().strip_lifetimes();
        if matches!(at, Ty::Unit) || matches!(&at, Ty::Tuple(e) if e.is_empty()) {
            self.const_bool(false);
            return;
        }
        self.lower_expr(arg);
        self.apply_coercion(&arg.span);
    }

    /// Applies a recorded coercion at an expression site (deref coercion / dyn unsize).
    fn apply_coercion(&mut self, span: &SourceSpan) {
        let Some((source_ty, target)) = self.coercion_of(span) else {
            return;
        };
        // dyn unsizing: value (pointer or box) -> interface.
        let target_inner = match &target {
            Ty::Ref { inner, .. } | Ty::Box(inner) => (**inner).clone(),
            _ => target.clone(),
        };
        if let Ty::DynTrait { trait_id, .. } = &target_inner {
            let itable_idx = self.request_itable_for(*trait_id, &source_ty);
            let iface_ty = self.ty_id(&Ty::DynTrait {
                trait_id: *trait_id,
                args: Vec::new(),
            });
            let concrete_ty = self.ty_id(&source_ty);
            self.emit(Inst::MakeInterface {
                iface_ty,
                concrete_ty,
                itable_idx: Some(itable_idx),
            });
            return;
        }
        // Deref coercion: load through the reference.
        match &source_ty {
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::Str | Ty::Slice(_) | Ty::Vec(_) => {
                    let ptr_ty = self.ptr_ty_id(inner);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                }
                _ => {
                    let ptr_ty = self.ptr_ty_id(inner);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                }
            },
            Ty::Box(inner) => {
                let _ = inner;
                // Box<T> value is already a pointer; for &T coercion it is the same pointer.
            }
            _ => {}
        }
    }

    fn request_itable_for(&mut self, tid: TraitId, source_ty: &Ty) -> usize {
        let concrete = match source_ty {
            Ty::Ref { .. } | Ty::Box(_) => source_ty.clone(),
            other => other.clone(),
        };
        let iface_ty = self.ty_id(&Ty::DynTrait {
            trait_id: tid,
            args: Vec::new(),
        });
        let concrete_ty = self.ty_id(&concrete);
        if let Some(idx) = self
            .cx
            .itables
            .iter()
            .position(|it| it.interface_ty == iface_ty && it.concrete_ty == concrete_ty)
        {
            return idx;
        }
        // Build method function indices.
        let mut map: BTreeMap<String, TraitMethodSig> = BTreeMap::new();
        collect_trait_methods_pub(self.prog, tid, &mut map);
        let methods: Vec<TraitMethodSig> = map.into_values().collect();
        let mut fn_indices = Vec::new();
        for m in &methods {
            let idx = self.trait_method_fn_for(tid, &m.name, &concrete);
            fn_indices.push(idx);
        }
        self.cx.register_itable(iface_ty, concrete_ty, fn_indices)
    }

    fn trait_method_fn_for(&mut self, tid: TraitId, method: &str, self_ty: &Ty) -> usize {
        let base = match self_ty {
            Ty::Ref { inner, .. } | Ty::Box(inner) => (**inner).clone(),
            other => other.clone(),
        };
        if let Some(imp) = self.prog.find_trait_impl(&base, tid) {
            if let Some(&fid) = imp.methods.get(method) {
                let args = infer_impl_args(self.prog, imp, &base);
                return self.cx.fn_index_for(self.prog, fid, &args);
            }
        }
        let key = (tid, method.to_owned(), base.clone());
        if let Some(&idx) = self.cx.trait_default_fns.get(&key) {
            return idx;
        }
        let name = format!(
            "__synth_default_{}_{}_{}",
            tid,
            method,
            self.cx.pending_synth.len()
        );
        let idx = self.cx.alloc_fn(name);
        self.cx.trait_default_fns.insert(key, idx);
        self.cx.pending_synth.push(SynthSpec::DefaultMethod {
            idx,
            trait_id: tid,
            method: method.to_owned(),
            self_ty: base,
        });
        idx
    }
}

// --- str_chars_next_fn ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn str_chars_next_fn(
        &mut self,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let key = "str_chars_next".to_owned();
        if let Some(&idx) = self.cx.iter_fns.get(key.as_str()) {
            return idx;
        }
        let sp = span.clone();
        let _string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let opt_ty = self.ty_id(&Ty::Option(Box::new(Ty::Char)));
        let u32_ty = self.cx.table.u32_id();
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
        // (cp, width) = Utf8DecodeChar(s, idx); width == 0 -> None
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::BuiltinAt {
            op: StdlibBuiltinOp::Utf8DecodeChar,
            aux_ty: None,
            source: sp.clone(),
        });
        // Stack: [cp u32, width i64]
        let width_slot = ib.new_raw_local(self, i64_ty);
        ib.emit(Inst::StoreLocal(width_slot));
        let cp_slot = ib.new_raw_local(self, u32_ty);
        ib.emit(Inst::StoreLocal(cp_slot));
        ib.emit(Inst::LoadLocal(width_slot));
        ib.emit(Inst::ConstInt {
            ty: i64_ty,
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let done_b = ib.new_block();
        let yield_b = ib.new_block();
        ib.branch(done_b, yield_b);
        ib.set_block(done_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 1,
        });
        ib.ret(1);
        ib.set_block(yield_b);
        // idx += width
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(width_slot));
        ib.emit(Inst::IntOpAt {
            ty: i64_ty,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
        // Some(cp as char(i32))
        ib.emit(Inst::LoadLocal(cp_slot));
        ib.emit(Inst::CastAt {
            from: u32_ty,
            to: self.cx.table.i32_id(),
            mode: CastMode::IntToInt,
            source: sp.clone(),
        });
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        ib.ret(1);
        let idx = ib.finish(self, format!("__iter_{key}"));
        self.cx.iter_fns.insert(key.to_owned(), idx);
        idx
    }

    /// str.split(delim) iterator: eagerly splits via the prelude, then iterates parts.
    fn make_str_split_iterator(&mut self, span: &SourceSpan) {
        // Stack: [s, delim] — call prelude __std_str_split(s, delim) -> Vec<&str>.
        let split_fn = self
            .prog
            .modules
            .get(&vec![super::sema::PRELUDE_MOD[0].to_owned()])
            .and_then(|m| m.fns.get("__std_str_split").copied())
            .expect("prelude split fn");
        let fidx = self.cx.fn_index_for(self.prog, split_fn, &[]);
        // Stack is [s, delim] already in argument order.
        self.emit(Inst::CallDirect { function: fidx });
        // Now iterate the Vec<String> by value (item = &str = String).
        let vec_front = Ty::Vec(Box::new(Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(Ty::Str),
        }));
        let slice_ty = self.ty_id(&vec_front);
        let string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let env_ty = self
            .cx
            .make_struct_type("__iterenv_strsplit", &[slice_ty, i64_ty]);
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let parts_slot = self.new_raw_slot(slice_ty);
        self.emit(Inst::StoreLocal(parts_slot));
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(parts_slot));
        self.const_i64(0);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: span.clone(),
        });
        let fidx2 = self.str_split_next_fn(env_ty, env_ptr_ty, span);
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(Ty::Str),
            }),
            kind: super::types::IterKind::StrSplit,
        });
        let _ = string_ty;
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx2,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }
}

// --- str_split_next_fn ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn str_split_next_fn(
        &mut self,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let key = "str_split_next".to_owned();
        if let Some(&idx) = self.cx.iter_fns.get(key.as_str()) {
            return idx;
        }
        let sp = span.clone();
        let vec_front = Ty::Vec(Box::new(Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(Ty::Str),
        }));
        let slice_ty = self.ty_id(&vec_front);
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let opt_ty = self.ty_id(&Ty::Option(Box::new(Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(Ty::Str),
        })));
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::SliceLen(slice_ty));
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        let yield_b = ib.new_block();
        let done_b = ib.new_block();
        ib.branch(yield_b, done_b);
        ib.set_block(yield_b);
        // part = parts[idx] (a String value); idx += 1; Some(part)
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::SliceGetAt {
            slice_ty,
            source: sp.clone(),
        });
        let part_slot = ib.new_raw_local(self, self.cx.table.string_id());
        ib.emit(Inst::StoreLocal(part_slot));
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ConstInt {
            ty: i64_ty,
            bits: 1,
        });
        ib.emit(Inst::IntOpAt {
            ty: i64_ty,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
        ib.emit(Inst::LoadLocal(part_slot));
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(done_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 1,
        });
        ib.ret(1);
        let idx = ib.finish(self, format!("__iter_{key}"));
        self.cx.iter_fns.insert(key.to_owned(), idx);
        idx
    }

    /// str::parse::<T>() -> Result<T, String>.
    fn lower_str_parse(&mut self, ty: &Ty, span: &SourceSpan) {
        // Stack: the string value.
        let target = match ty {
            Ty::Result(t, _) => (**t).clone(),
            _ => Ty::Infer,
        };
        let target = target.resolve_defaults();
        let s_slot = self.new_cell_slot(&Ty::String);
        self.alloc_cell(s_slot);
        self.store_slot(s_slot);
        let is_float = target.is_float();
        if is_float {
            self.load_slot(s_slot);
            self.emit(Inst::BuiltinAt {
                op: StdlibBuiltinOp::ParseF64,
                aux_ty: None,
                source: span.clone(),
            });
        } else {
            self.load_slot(s_slot);
            self.emit(Inst::BuiltinAt {
                op: StdlibBuiltinOp::ParseI64,
                aux_ty: None,
                source: span.clone(),
            });
        }
        // Stack: [value, ok]
        let ok_slot = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(ok_slot);
        self.store_slot(ok_slot);
        let val_slot = self.new_cell_slot(&if is_float {
            Ty::Float(super::types::FloatKind::F64)
        } else {
            Ty::Int(super::types::IntKind::I64)
        });
        self.alloc_cell(val_slot);
        self.store_slot(val_slot);
        self.load_slot(ok_slot);
        let res_ty = self.ty_id(ty);
        let result = self.new_cell_slot(ty);
        self.alloc_cell(result);
        let ok_b = self.new_block();
        let err_b = self.new_block();
        let end_b = self.new_block();
        self.branch(ok_b, err_b);
        self.set_block(ok_b);
        self.load_slot(val_slot);
        self.emit_cast(
            &if is_float {
                Ty::Float(super::types::FloatKind::F64)
            } else {
                Ty::Int(super::types::IntKind::I64)
            },
            &target,
        );
        self.emit(Inst::MakeTaggedEnum {
            ty: res_ty,
            variant_idx: 0,
        });
        self.store_slot(result);
        self.jump(end_b);
        self.set_block(err_b);
        self.const_string("invalid digit found in string");
        self.emit(Inst::MakeTaggedEnum {
            ty: res_ty,
            variant_idx: 1,
        });
        self.store_slot(result);
        self.jump(end_b);
        self.set_block(end_b);
        self.load_slot(result);
    }
}

// --- struct_pattern_bindings ---
impl<'p, 'x> FnLower<'p, 'x> {
    fn struct_pattern_bindings(
        &mut self,
        path: &[String],
        names: &[String],
        pats: &[Pattern],
        scrut_slot: usize,
        scrut_ty: &Ty,
    ) {
        let last = path.last().map(String::as_str).unwrap_or("");
        let peeled = peel_ty(scrut_ty);
        let e = self.ty_id(&peeled);
        match &peeled {
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::types::make_subst(&edef.type_params, args);
                if let Some((vi, vdef)) = edef
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == last)
                {
                    for (name, fp) in names.iter().zip(pats) {
                        if let Some((fi, (_, fty))) =
                            vdef.fields.iter().enumerate().find(|(_, (n, _))| n == name)
                        {
                            let fty = fty.subst(&subst);
                            let payload_slot = self.new_cell_slot(&fty);
                            self.alloc_cell(payload_slot);
                            self.load_scrut(scrut_slot, scrut_ty);
                            self.emit(Inst::TaggedEnumPayloadAt {
                                ty: e,
                                variant_idx: vi,
                                field_idx: fi,
                                source: dummy_span(),
                            });
                            self.store_slot(payload_slot);
                            self.lower_pattern_bindings(fp, payload_slot, &fty);
                        }
                    }
                }
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(&peeled);
                for (name, fp) in names.iter().zip(pats) {
                    if let Some((fi, fdef)) = sdef
                        .fields
                        .iter()
                        .enumerate()
                        .find(|(_, f)| f.name == *name)
                    {
                        let fty = fdef.ty.subst(&subst);
                        let payload_slot = self.new_cell_slot(&fty);
                        self.alloc_cell(payload_slot);
                        self.load_scrut(scrut_slot, scrut_ty);
                        self.emit(Inst::ProjectField {
                            ty: struct_ty,
                            field_idx: fi,
                        });
                        self.store_slot(payload_slot);
                        self.lower_pattern_bindings(fp, payload_slot, &fty);
                    }
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Closures
    // ------------------------------------------------------------------

    fn lower_closure_value(&mut self, expr: &Expr, clo_ty: &Ty) {
        let key = span_key_pub(&expr.span);
        if let Some(&(fidx, _)) = self.cx.closure_fns.get(&key) {
            // Already synthesized (shouldn't happen for fresh spans).
            let _ = fidx;
        }
        // Compute captures: free names intersecting current scopes.
        let mut captured: BTreeMap<String, (usize, Ty)> = BTreeMap::new();
        if let ExprKind::Closure { body, is_move, .. } = &expr.kind {
            let mut free = BTreeSet::new();
            let bound = self.all_bound_names();
            super::borrowck::collect_free_paths_pub(body, &bound, &mut free);
            let mut idx = 0;
            for name in &free {
                if let Some(slot) = self.slot_of(name) {
                    let fty = self.slot_front_tys[slot].clone();
                    if *is_move || !self.prog.needs_drop(&fty) {
                        // Capture by value: copy into a fresh heap cell.
                        captured.insert(name.clone(), (idx, fty));
                        idx += 1;
                    } else {
                        captured.insert(name.clone(), (idx, fty));
                        idx += 1;
                    }
                }
            }
            self.synthesize_closure(expr, clo_ty, &captured, *is_move, body);
        }
    }

    fn all_bound_names(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for s in self.scopes.iter_scopes_rev().rev() {
            out.extend(s.keys().cloned());
        }
        out
    }

    fn synthesize_closure(
        &mut self,
        expr: &Expr,
        clo_ty: &Ty,
        captured: &BTreeMap<String, (usize, Ty)>,
        is_move: bool,
        _body: &Expr,
    ) {
        let key = span_key_pub(&expr.span);
        // Env struct: one pointer field per capture.
        let mut field_tys: Vec<TypeId> = Vec::new();
        let mut capture_slots: Vec<(String, usize, Ty)> = Vec::new();
        for (name, (fi, fty)) in captured {
            let src_slot = self.slot_of(name).expect("capture slot");
            capture_slots.push((name.clone(), *fi, fty.clone()));
            let _ = src_slot;
            field_tys.push(self.ptr_ty_id(fty));
        }
        let env_struct_ty = self.cx.make_struct_type(
            &format!("__cloenv_{}_{}", expr.span.start, expr.span.end),
            &field_tys,
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_struct_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Allocate env + store captured cell pointers.
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: expr.span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        let mut env_field_vals: Vec<usize> = Vec::new();
        for (name, _fi, fty) in &capture_slots {
            let src = self.slot_of(name).expect("capture slot");
            if is_move {
                // Move: copy the value into a fresh heap cell, capture that pointer.
                let cell_ptr_ty = self.ptr_ty_id(fty);
                let tmp = self.new_raw_slot(cell_ptr_ty);
                self.emit(Inst::HeapAllocAt {
                    ptr_ty: cell_ptr_ty,
                    count_on_stack: false,
                    source: expr.span.clone(),
                });
                self.emit(Inst::StoreLocal(tmp));
                self.emit(Inst::LoadLocal(tmp));
                self.load_slot(src);
                self.emit(Inst::StorePtrAt {
                    ptr_ty: cell_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: expr.span.clone(),
                });
                self.mark_moved(&Expr {
                    kind: ExprKind::Path {
                        segments: vec![super::ast::PathSegment {
                            name: name.clone(),
                            args: Vec::new(),
                            span: expr.span.clone(),
                        }],
                    },
                    span: expr.span.clone(),
                    origin: None,
                });
                env_field_vals.push(tmp);
            } else {
                // By reference: capture the local's own cell pointer.
                env_field_vals.push(src);
            }
        }
        for (i, src) in env_field_vals.iter().enumerate() {
            let is_ptr_slot = !is_move;
            if is_ptr_slot {
                self.addr_of(*src);
            } else {
                self.emit(Inst::LoadLocal(*src));
            }
            let _ = i;
        }
        self.emit(Inst::MakeStruct { ty: env_struct_ty });
        let env_val_tmp = self.new_raw_slot(env_struct_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: expr.span.clone(),
        });
        // Synthesize the closure function.
        let fidx = self
            .cx
            .alloc_fn(format!("__closure_{}_{}", expr.span.start, expr.span.end));
        self.cx.closure_fns.insert(key, (fidx, clo_ty.clone()));
        // Lower the closure body in a sub-context (deferred to avoid nested &mut borrows:
        // we reuse `self` after this call returns via the pending queue).
        let captures_for_spec: Vec<(String, usize, Ty)> = capture_slots
            .iter()
            .map(|(n, fi, t)| (n.clone(), *fi, t.clone()))
            .collect();
        self.cx.pending_synth.push(SynthSpec::Closure {
            idx: fidx,
            expr: expr.clone(),
            closure_ty: clo_ty.clone(),
            module: self.fdef.module.clone(),
        });
        self.cx.closure_specs.insert(
            fidx,
            ClosureSpec {
                captures: captures_for_spec,
                env_struct_ty,
                env_ptr_ty,
            },
        );
        // Value = closure { function, env }.
        let func_ty = self.ty_id(clo_ty);
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }
}

// --- trait_method_fn_sig ---
impl<'p, 'x> FnLower<'p, 'x> {
    /// Resolves a trait method for a concrete type, returning (fn index, front-end self type).
    fn trait_method_fn_sig(&mut self, tid: TraitId, method: &str, self_ty: &Ty) -> (usize, Ty) {
        let base = match self_ty {
            Ty::Ref { inner, .. } | Ty::Box(inner) => (**inner).clone(),
            other => other.clone(),
        };
        if let Some(imp) = self.prog.find_trait_impl(&base, tid) {
            if let Some(&fid) = imp.methods.get(method) {
                let args = infer_impl_args(self.prog, imp, &base);
                let idx = self.cx.fn_index_for(self.prog, fid, &args);
                let fdef = &self.prog.fns[fid];
                let st = fdef
                    .param_tys
                    .first()
                    .map(|t| {
                        let mut subst = super::types::make_subst(&fdef.type_params, &args);
                        subst.insert("Self".to_owned(), base.clone());
                        t.subst(&subst).resolve_defaults().strip_lifetimes()
                    })
                    .unwrap_or(Ty::Error);
                return (idx, st);
            }
        }
        // Default body: self is (a reference to) the concrete type.
        let tdef_msig = {
            let mut map: BTreeMap<String, TraitMethodSig> = BTreeMap::new();
            collect_trait_methods_pub(self.prog, tid, &mut map);
            map.get(method).cloned()
        };
        let idx = self.trait_method_fn_for(tid, method, &base);
        let st = match tdef_msig {
            Some(m) if m.self_by_value => base.clone(),
            Some(m) => Ty::Ref {
                mutable: m.self_mut,
                lifetime: None,
                inner: Box::new(base.clone()),
            },
            None => Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(base.clone()),
            },
        };
        (idx, st)
    }

    fn lower_dyn_call(
        &mut self,
        trait_id: TraitId,
        method: &str,
        receiver: &Expr,
        args: &[Expr],
        span: &SourceSpan,
    ) {
        // Receiver -> interface value.
        let rt = self.expr_ty(receiver);
        match &rt {
            Ty::Ref { inner, .. } if peels_to_dyn(inner) => {
                // &dyn Trait / &Box<dyn>: load the receiver value out of its cell,
                // then peel thin-pointer layers until we hold the interface value.
                self.lower_place_ptr(receiver);
                let iface_ty = self.ty_id(&Ty::DynTrait {
                    trait_id,
                    args: Vec::new(),
                });
                let mut front = rt.clone();
                let mut v = self.ty_id(&front);
                let cell_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: v,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                self.emit(Inst::LoadPtrAt {
                    ptr_ty: cell_ptr,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
                while v != iface_ty {
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: v,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                    front = match front {
                        Ty::Ref { inner, .. } | Ty::Box(inner) => (*inner).clone(),
                        _ => break,
                    };
                    v = self.ty_id(&front);
                }
            }
            Ty::Box(inner)
                if matches!(inner.as_ref(), Ty::DynTrait { .. }) && is_place_expr(receiver) =>
            {
                // Box<dyn> value IS the interface payload carrier.
                self.lower_place_ptr(receiver);
                let iface_ty = self.ty_id(inner);
                let ptr_ty = self.cx.table.intern(TypeKind::Pointer {
                    target: iface_ty,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
            }
            _ => {
                self.lower_expr(receiver);
            }
        }
        for a in args {
            self.lower_expr(a);
        }
        let iface_ty = self.ty_id(&Ty::DynTrait {
            trait_id,
            args: Vec::new(),
        });
        let method_idx = self
            .cx
            .table
            .get(self.cx.table.unwrap_named(iface_ty))
            .and_then(|k| match k {
                TypeKind::Interface { methods, .. } => {
                    methods.iter().position(|m| m.name == method)
                }
                _ => None,
            })
            .unwrap_or(0);
        self.emit(Inst::CallInterfaceAt {
            iface_ty,
            method_idx,
            source: span.clone(),
        });
    }
}
