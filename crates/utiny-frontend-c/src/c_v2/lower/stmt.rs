//! Statement lowering, label prescan, cleanup scopes, local initializers, and inline assembly / `callbr`.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::SourceSpan;
use utiny_ir::ssa::{
    AsmDialect, AtomicOrdering, GepIndex, GlobalData, GlobalInit, ICmpPred, InlineAsmPayload, Inst,
    Linkage, SsaType, SsaTypeTable, SymbolRef, Term, TrapCode, TypeId as SsaTypeId, ValueId,
    ValueKind,
};

use crate::c_v2::sema::{SymbolId, SymbolKind, SymbolStorage};
use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId as CTypeId};
use crate::c_v2::{
    AsmStmt, BlockItem, Declaration, Designator, Expr, ExprKind, ForInit, InitItem, Initializer,
    Stmt,
};

use super::{
    BitfieldAccess, BlockIdAlias, CleanupScope, FuncLower, LValue, LocalVar, LoopTargets, RValue,
    SwitchCtx, TypedefVlaInfo, concat_string_lits, encode_c_string_bytes, mask_to_bits,
    unwrap_paren,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(super) fn prescan_labels(&mut self, stmt: &Stmt) {
        self.prescan_labels_at_depth(stmt, 0);
    }

    fn prescan_labels_at_depth(&mut self, stmt: &Stmt, depth: usize) {
        match stmt {
            Stmt::Label(name, _, inner, _) => {
                let is_local = self
                    .local_label_prescan_scopes
                    .iter()
                    .any(|s| s.contains(name));
                if !is_local {
                    if !self.labels.contains_key(name) {
                        let bb = self.fb.new_block(format!("lbl.{name}"));
                        self.labels.insert(name.clone(), bb);
                    }
                    self.label_scope_depths.entry(name.clone()).or_insert(depth);
                }
                self.prescan_labels_at_depth(inner, depth);
            }
            Stmt::Compound(items, _) => {
                let d = depth + 1;
                let mut locals = BTreeSet::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            locals.insert(n.clone());
                        }
                    }
                }
                let pushed = !locals.is_empty();
                if pushed {
                    self.local_label_prescan_scopes.push(locals);
                }
                for item in items {
                    match item {
                        BlockItem::Stmt(s) => self.prescan_labels_at_depth(s, d),
                        BlockItem::Decl(decl) => {
                            for id in &decl.declarators {
                                if let Some(init) = &id.init {
                                    self.prescan_labels_in_init(init, d);
                                }
                            }
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                if pushed {
                    self.local_label_prescan_scopes.pop();
                }
            }
            Stmt::Expr(Some(e), _) => self.prescan_labels_in_expr(e, depth),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(then_branch, depth);
                if let Some(el) = else_branch {
                    self.prescan_labels_at_depth(el, depth);
                }
            }
            Stmt::Switch { cond, body, .. } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(body, depth + 1);
            }
            Stmt::While { cond, body, .. } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(body, depth + 1);
            }
            Stmt::DoWhile { body, cond, .. } => {
                self.prescan_labels_at_depth(body, depth + 1);
                self.prescan_labels_in_expr(cond, depth);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                let init_d = depth + 1;
                if let Some(fi) = init {
                    match fi.as_ref() {
                        ForInit::Decl(decl) => {
                            for id in &decl.declarators {
                                if let Some(i) = &id.init {
                                    self.prescan_labels_in_init(i, init_d);
                                }
                            }
                        }
                        ForInit::Expr(e) => self.prescan_labels_in_expr(e, init_d),
                    }
                }
                if let Some(c) = cond {
                    self.prescan_labels_in_expr(c, init_d);
                }
                if let Some(st) = step {
                    self.prescan_labels_in_expr(st, init_d);
                }
                self.prescan_labels_at_depth(body, init_d + 1);
            }
            Stmt::Case { stmt: body, .. } | Stmt::Default(body, _) => {
                self.prescan_labels_at_depth(body, depth);
            }
            Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
                self.prescan_labels_in_expr(e, depth);
            }
            _ => {}
        }
    }

    fn prescan_labels_in_init(&mut self, init: &Initializer, depth: usize) {
        match init {
            Initializer::Expr(e) => self.prescan_labels_in_expr(e, depth),
            Initializer::List(items, _) => {
                for item in items {
                    self.prescan_labels_in_init(&item.init, depth);
                }
            }
        }
    }

    fn prescan_labels_in_expr(&mut self, expr: &Expr, depth: usize) {
        match &expr.kind {
            ExprKind::StmtExpr(items) => {
                let d = depth + 1;
                let mut locals = BTreeSet::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            locals.insert(n.clone());
                        }
                    }
                }
                let pushed = !locals.is_empty();
                if pushed {
                    self.local_label_prescan_scopes.push(locals);
                }
                for item in items {
                    if let BlockItem::Stmt(s) = item {
                        self.prescan_labels_at_depth(s, d);
                    }
                }
                if pushed {
                    self.local_label_prescan_scopes.pop();
                }
            }
            ExprKind::Paren(e)
            | ExprKind::Unary(_, e)
            | ExprKind::PostInc(e)
            | ExprKind::PostDec(e)
            | ExprKind::Cast(_, e)
            | ExprKind::VaArg(e, _) => self.prescan_labels_in_expr(e, depth),
            ExprKind::Binary(_, a, b)
            | ExprKind::Assign(_, a, b)
            | ExprKind::Comma(a, b)
            | ExprKind::Index(a, b) => {
                self.prescan_labels_in_expr(a, depth);
                self.prescan_labels_in_expr(b, depth);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.prescan_labels_in_expr(cond, depth);
                if let Some(t) = then_expr {
                    self.prescan_labels_in_expr(t, depth);
                }
                self.prescan_labels_in_expr(else_expr, depth);
            }
            ExprKind::Call(callee, args) => {
                self.prescan_labels_in_expr(callee, depth);
                for a in args {
                    self.prescan_labels_in_expr(a, depth);
                }
            }
            ExprKind::Member(e, _) | ExprKind::PtrMember(e, _) => {
                self.prescan_labels_in_expr(e, depth);
            }
            ExprKind::CompoundLiteral(_, init) => self.prescan_labels_in_init(init, depth),
            _ => {}
        }
    }

    pub(super) fn push_local_labels(&mut self, items: &[BlockItem]) -> bool {
        let mut scope = BTreeMap::new();
        let depth = self.cleanup_stack.len();
        for item in items {
            if let BlockItem::LocalLabels(names, _) = item {
                for name in names {
                    let id = self.next_local_label_id;
                    self.next_local_label_id += 1;
                    let bb = self.fb.new_block(format!("llbl.{name}.{id}"));
                    scope.insert(name.clone(), (bb, depth));
                }
            }
        }
        if scope.is_empty() {
            false
        } else {
            self.local_label_scopes.push(scope);
            true
        }
    }

    fn resolve_label_with_depth(&mut self, name: &str) -> (BlockIdAlias, usize) {
        for scope in self.local_label_scopes.iter().rev() {
            if let Some(&entry) = scope.get(name) {
                return entry;
            }
        }
        let bb = self.get_or_create_label(name);
        let depth = self.label_scope_depths.get(name).copied().unwrap_or(0);
        (bb, depth)
    }

    pub(super) fn lower_stmt_expr_tail(&mut self, stmt: &Stmt) -> Option<RValue> {
        match stmt {
            Stmt::Expr(Some(e), _) => Some(self.lower_expr_rvalue(e)),
            Stmt::Label(name, _, inner, _) => {
                let (lbl_bb, _) = self.resolve_label_with_depth(name);
                if !self.terminated {
                    self.terminate(Term::Br(lbl_bb));
                }
                self.switch_to_block(lbl_bb);
                self.lower_stmt_expr_tail(inner)
            }
            Stmt::Default(inner, _) => {
                let def_bb = self.new_block("switch.default");
                if !self.terminated {
                    self.terminate(Term::Br(def_bb));
                }
                if let Some(ctx) = self.switch_stack.last_mut() {
                    if ctx.default_bb.is_none() {
                        ctx.default_bb = Some(def_bb);
                    }
                }
                self.switch_to_block(def_bb);
                self.lower_stmt_expr_tail(inner)
            }
            other => {
                self.lower_stmt(other);
                None
            }
        }
    }

    fn get_or_create_label(&mut self, name: &str) -> BlockIdAlias {
        if let Some(&bb) = self.labels.get(name) {
            return bb;
        }
        let bb = self.fb.new_block(format!("lbl.{name}"));
        self.labels.insert(name.to_owned(), bb);
        bb
    }

    pub(super) fn get_or_create_label_tag(&mut self, name: &str) -> u64 {
        let (bb, _) = self.resolve_label_with_depth(name);
        if let Some(&tag) = self.label_tag_by_bb.get(&bb) {
            return tag;
        }
        let tag = self.next_label_tag;
        self.next_label_tag += 1;
        self.label_ids.entry(name.to_owned()).or_insert(tag);
        self.label_tag_by_bb.insert(bb, tag);
        self.addr_taken_labels.push((tag, bb));
        tag
    }

    fn emit_cleanup_call(&mut self, var_ptr: ValueId, fn_name: &str, span: Option<&SourceSpan>) {
        let fid = if let Some(f) = self.ml.ensure_func_id_by_name(fn_name) {
            f
        } else {
            self.ml
                .get_or_declare_func(fn_name, vec![SsaTypeTable::PTR], SsaTypeTable::VOID, false)
        };
        let (param_tys, _, ret_ty, _) = self.ml.func_sigs.get(&fid).cloned().unwrap_or_else(|| {
            (
                vec![SsaTypeTable::PTR],
                vec![CTypeArena::VOID_PTR],
                SsaTypeTable::VOID,
                false,
            )
        });
        let mut args = Vec::new();
        if !param_tys.is_empty() {
            args.push(var_ptr);
        }
        self.emit(ret_ty, Inst::Call { callee: fid, args }, span);
    }

    pub(super) fn emit_stack_save_into(&mut self, slot: ValueId, span: Option<&SourceSpan>) {
        if self.terminated {
            return;
        }
        let save_fid =
            self.ml
                .get_or_declare_func("llvm.stacksave.p0", vec![], SsaTypeTable::PTR, false);
        let sp = self.emit(
            SsaTypeTable::PTR,
            Inst::Call {
                callee: save_fid,
                args: Vec::new(),
            },
            span,
        );
        let ptr_align = self.ml.c_alignof(CTypeArena::VOID_PTR);
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: sp,
                align: ptr_align,
                volatile: false,
                atomic: None,
            },
            span,
        );
    }

    pub(super) fn emit_stack_restore(&mut self, slot: ValueId, span: Option<&SourceSpan>) {
        if self.terminated {
            return;
        }
        let ptr_align = self.ml.c_alignof(CTypeArena::VOID_PTR);
        let sp = self.emit(
            SsaTypeTable::PTR,
            Inst::Load {
                ptr: slot,
                ty: SsaTypeTable::PTR,
                align: ptr_align,
                volatile: false,
                atomic: None,
            },
            span,
        );
        let null_v = self.emit(SsaTypeTable::PTR, Inst::ConstNull, span);
        let has_sp = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: sp,
                rhs: null_v,
            },
            span,
        );
        let restore_bb = self.new_block("vla.restore");
        let after_bb = self.new_block("vla.after");
        self.terminate(Term::CondBr {
            cond: has_sp,
            then_bb: restore_bb,
            else_bb: after_bb,
        });
        self.switch_to_block(restore_bb);
        let restore_fid = self.ml.get_or_declare_func(
            "llvm.stackrestore.p0",
            vec![SsaTypeTable::PTR],
            SsaTypeTable::VOID,
            false,
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Call {
                callee: restore_fid,
                args: vec![sp],
            },
            span,
        );
        let null_reset = self.emit(SsaTypeTable::PTR, Inst::ConstNull, span);
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: null_reset,
                align: ptr_align,
                volatile: false,
                atomic: None,
            },
            span,
        );
        self.terminate(Term::Br(after_bb));
        self.switch_to_block(after_bb);
    }

    pub(super) fn emit_cleanup_scope(&mut self, scope: &CleanupScope, span: Option<&SourceSpan>) {
        // Execute `__attribute__((cleanup))` callbacks FIRST in LIFO order, then restore VLAs LIFO.
        for (ptr, fn_name) in scope.items.iter().rev() {
            self.emit_cleanup_call(*ptr, fn_name, span);
        }
        for &slot in scope.vla_save_slots.iter().rev() {
            self.emit_stack_restore(slot, span);
        }
    }

    fn emit_all_cleanups(&mut self, span: Option<&SourceSpan>) {
        let scopes = self.cleanup_stack.clone();
        for scope in scopes.iter().rev() {
            self.emit_cleanup_scope(scope, span);
        }
    }

    fn emit_cleanups_down_to(&mut self, target_depth: usize, span: Option<&SourceSpan>) {
        if self.cleanup_stack.len() <= target_depth {
            return;
        }
        let scopes: Vec<CleanupScope> = self.cleanup_stack[target_depth..].to_vec();
        for scope in scopes.iter().rev() {
            self.emit_cleanup_scope(scope, span);
        }
    }

    fn emit_cleanups_for_break(&mut self, span: Option<&SourceSpan>) {
        let scopes = self.cleanup_stack.clone();
        for scope in scopes.iter().rev() {
            self.emit_cleanup_scope(scope, span);
            if scope.is_loop || scope.is_switch {
                break;
            }
        }
    }

    fn emit_cleanups_for_continue(&mut self, span: Option<&SourceSpan>) {
        let scopes = self.cleanup_stack.clone();
        for scope in scopes.iter().rev() {
            self.emit_cleanup_scope(scope, span);
            if scope.is_loop {
                break;
            }
        }
    }

    fn lower_local_static_decl(
        &mut self,
        sym_id: SymbolId,
        sym: &crate::c_v2::SymbolInfo,
        init_decl: &crate::c_v2::InitDeclarator,
    ) {
        if self.ml.sym_globals.contains_key(&sym_id) {
            return;
        }
        let mangled = format!("{}.{}.{}", self.fn_name, sym.name, self.ml.next_static_id);
        self.ml.next_static_id += 1;
        let ssa_ty = self.ml.lower_value_type(sym.ty);
        let align = (sym.min_align as u32)
            .max(self.ml.c_alignof(sym.ty))
            .next_power_of_two();
        let is_const = self.ml.checked.types.get(sym.ty).is_const;
        let gid = self.ml.mb.add_global(GlobalData {
            name: mangled,
            ty: ssa_ty,
            linkage: Linkage::Internal,
            is_const,
            align,
            section: sym.section.clone(),
            init: GlobalInit::ZeroInit,
            span: Some(init_decl.span.clone()),
        });
        self.ml.global_types.insert(gid, ssa_ty);
        self.ml.sym_globals.insert(sym_id, gid);
        if sym.is_used {
            self.ml.mb.mark_used(SymbolRef::Global(gid));
        }
        if let Some(init) = &init_decl.init {
            let (eff_ty, ginit) = self.ml.lower_global_init(sym.ty, ssa_ty, init);
            self.ml.mb.set_global_init(gid, eff_ty, ginit);
            self.ml.global_types.insert(gid, eff_ty);
        }
    }

    pub(super) fn prescan_scope_vla_slots(
        &mut self,
        items: &[BlockItem],
    ) -> (Vec<ValueId>, BTreeMap<SymbolId, usize>) {
        fn collect_stmt_decls<'s>(stmt: &'s Stmt, out: &mut Vec<&'s Declaration>) {
            match stmt {
                Stmt::Decl(d) => out.push(d),
                Stmt::Label(_, _, inner, _)
                | Stmt::Case { stmt: inner, .. }
                | Stmt::Default(inner, _) => collect_stmt_decls(inner, out),
                _ => {}
            }
        }
        let mut decls = Vec::new();
        for item in items {
            match item {
                BlockItem::Decl(d) => decls.push(d),
                BlockItem::Stmt(s) => collect_stmt_decls(s, &mut decls),
                BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
            }
        }
        let mut slots = Vec::new();
        let mut sym_map = BTreeMap::new();
        for decl in decls {
            for (idx, init_decl) in decl.declarators.iter().enumerate() {
                let Some(sym_id) = self.ml.checked.init_decl_symbol(decl.decl_id as u32, idx)
                else {
                    continue;
                };
                let sym = &self.ml.checked.symbols[sym_id.0 as usize];
                if !matches!(sym.kind, SymbolKind::Var | SymbolKind::Param)
                    || matches!(sym.storage, SymbolStorage::Extern | SymbolStorage::Static)
                {
                    continue;
                }
                if init_decl.init.is_none()
                    && matches!(
                        self.ml.checked.types.get(sym.ty).kind,
                        CTypeKind::Array { .. }
                    )
                    && self.ml.array_has_runtime_dim(sym.ty)
                {
                    let slot_idx = slots.len();
                    let slot = self.alloc_vla_save_slot();
                    slots.push(slot);
                    sym_map.insert(sym_id, slot_idx);
                }
            }
        }
        (slots, sym_map)
    }

    fn alloc_dead_decl_slots(&mut self, decl: &Declaration) {
        for (idx, init_decl) in decl.declarators.iter().enumerate() {
            let Some(sym_id) = self.ml.checked.init_decl_symbol(decl.decl_id as u32, idx) else {
                continue;
            };
            let sym = self.ml.checked.symbols[sym_id.0 as usize].clone();
            match sym.kind {
                SymbolKind::Typedef | SymbolKind::EnumConst | SymbolKind::Func => continue,
                SymbolKind::Var | SymbolKind::Param => {}
            }
            if sym.storage == SymbolStorage::Extern {
                continue;
            }
            if sym.storage == SymbolStorage::Static {
                self.lower_local_static_decl(sym_id, &sym, init_decl);
                continue;
            }
            if matches!(
                self.ml.checked.types.get(sym.ty).kind,
                CTypeKind::Array { .. }
            ) && self.ml.array_has_runtime_dim(sym.ty)
            {
                continue;
            }
            let ssa_ty = self.ml.lower_value_type(sym.ty);
            let align = (sym.min_align as u32)
                .max(self.ml.c_alignof(sym.ty))
                .next_power_of_two();
            let slot = self.emit_entry_alloca(ssa_ty, align);
            self.locals.insert(
                sym_id,
                LocalVar {
                    ptr: slot,
                    c_ty: sym.ty,
                    align,
                    is_volatile: self.ml.checked.types.get(sym.ty).is_volatile,
                    is_atomic: self.ml.checked.types.get(sym.ty).is_atomic,
                },
            );
        }
    }

    pub(super) fn lower_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Compound(items, span) => {
                let (vla_save_slots, vla_slot_by_sym) = self.prescan_scope_vla_slots(items);
                let mut scope = CleanupScope::new(false, false);
                scope.vla_save_slots = vla_save_slots;
                scope.vla_slot_by_sym = vla_slot_by_sym;
                self.cleanup_stack.push(scope);
                let pushed_lbls = self.push_local_labels(items);
                for (idx, item) in items.iter().enumerate() {
                    if matches!(item, BlockItem::LocalLabels(..)) {
                        continue;
                    }
                    if self.terminated {
                        if !items[idx..].iter().any(block_item_has_target_label) {
                            break;
                        }
                        if !block_item_has_target_label(item) {
                            if let BlockItem::Decl(d) = item {
                                self.alloc_dead_decl_slots(d);
                            }
                            continue;
                        }
                    }
                    match item {
                        BlockItem::Decl(d) => self.lower_local_decl(d),
                        BlockItem::Stmt(s) => self.lower_stmt(s),
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                if pushed_lbls {
                    self.local_label_scopes.pop();
                }
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanup_scope(&scope, Some(span));
                    }
                }
            }
            Stmt::Decl(d) => self.lower_local_decl(d),
            Stmt::Expr(Some(e), _) => {
                let _ = self.lower_expr_rvalue(e);
            }
            Stmt::Expr(None, _) | Stmt::Error(_) => {}
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                span,
            } => {
                let _ = span;
                if let Some(cv) = self.ml.eval_const_bool(cond) {
                    let then_lbl = stmt_has_target_label(then_branch);
                    let else_lbl = else_branch.as_deref().is_some_and(stmt_has_target_label);
                    if cv {
                        if !else_lbl {
                            self.lower_stmt(then_branch);
                            return;
                        }
                        let end_bb = self.new_block("if.end");
                        self.lower_stmt(then_branch);
                        if !self.terminated {
                            self.terminate(Term::Br(end_bb));
                        }
                        self.terminated = true;
                        if let Some(el) = else_branch {
                            self.lower_stmt(el);
                            if !self.terminated {
                                self.terminate(Term::Br(end_bb));
                            }
                        }
                        self.switch_to_block(end_bb);
                        return;
                    } else {
                        if !then_lbl {
                            if let Some(el) = else_branch {
                                self.lower_stmt(el);
                            }
                            return;
                        }
                        let else_bb = if else_branch.is_some() {
                            self.new_block("if.else")
                        } else {
                            self.new_block("if.end")
                        };
                        let end_bb = if else_branch.is_some() {
                            self.new_block("if.end")
                        } else {
                            else_bb
                        };
                        if !self.terminated {
                            self.terminate(Term::Br(else_bb));
                        }
                        self.terminated = true;
                        self.lower_stmt(then_branch);
                        if !self.terminated {
                            self.terminate(Term::Br(end_bb));
                        }
                        if let Some(el) = else_branch {
                            self.switch_to_block(else_bb);
                            self.lower_stmt(el);
                            if !self.terminated {
                                self.terminate(Term::Br(end_bb));
                            }
                        }
                        self.switch_to_block(end_bb);
                        return;
                    }
                }
                let c = self.lower_cond_i1(cond);
                let then_bb = self.new_block("if.then");
                let else_bb = if else_branch.is_some() {
                    self.new_block("if.else")
                } else {
                    self.new_block("if.end")
                };
                let end_bb = if else_branch.is_some() {
                    self.new_block("if.end")
                } else {
                    else_bb
                };
                self.terminate(Term::CondBr {
                    cond: c,
                    then_bb,
                    else_bb,
                });
                self.switch_to_block(then_bb);
                self.lower_stmt(then_branch);
                if !self.terminated {
                    self.terminate(Term::Br(end_bb));
                }
                if let Some(el) = else_branch {
                    self.switch_to_block(else_bb);
                    self.lower_stmt(el);
                    if !self.terminated {
                        self.terminate(Term::Br(end_bb));
                    }
                }
                self.switch_to_block(end_bb);
            }
            Stmt::While { cond, body, .. } => {
                if self.ml.eval_const_bool(cond) == Some(false) && !stmt_has_target_label(body) {
                    return;
                }
                let cond_bb = self.new_block("while.cond");
                let body_bb = self.new_block("while.body");
                let end_bb = self.new_block("while.end");
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.switch_to_block(cond_bb);
                let c = self.lower_cond_i1(cond);
                self.terminate(Term::CondBr {
                    cond: c,
                    then_bb: body_bb,
                    else_bb: end_bb,
                });
                self.loop_stack.push(LoopTargets {
                    continue_bb: cond_bb,
                    break_bb: end_bb,
                });
                self.cleanup_stack.push(CleanupScope::new(true, false));
                self.switch_to_block(body_bb);
                self.lower_stmt(body);
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanup_scope(&scope, None);
                    }
                }
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.loop_stack.pop();
                self.switch_to_block(end_bb);
            }
            Stmt::DoWhile { body, cond, .. } => {
                let body_bb = self.new_block("do.body");
                let cond_bb = self.new_block("do.cond");
                let end_bb = self.new_block("do.end");
                if !self.terminated {
                    self.terminate(Term::Br(body_bb));
                }
                self.loop_stack.push(LoopTargets {
                    continue_bb: cond_bb,
                    break_bb: end_bb,
                });
                self.cleanup_stack.push(CleanupScope::new(true, false));
                self.switch_to_block(body_bb);
                self.lower_stmt(body);
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanup_scope(&scope, None);
                    }
                }
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.loop_stack.pop();
                self.switch_to_block(cond_bb);
                let c = self.lower_cond_i1(cond);
                self.terminate(Term::CondBr {
                    cond: c,
                    then_bb: body_bb,
                    else_bb: end_bb,
                });
                self.switch_to_block(end_bb);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                // Separate `for`-init scope (`is_loop: false`) from loop-body scope (`is_loop: true`)
                // so `continue` does NOT run cleanups on `for`-init variables (P1 #4).
                self.cleanup_stack.push(CleanupScope::new(false, false));
                if let Some(fi) = init {
                    match fi.as_ref() {
                        ForInit::Decl(d) => self.lower_local_decl(d),
                        ForInit::Expr(e) => {
                            let _ = self.lower_expr_rvalue(e);
                        }
                    }
                }
                if cond.as_ref().and_then(|c| self.ml.eval_const_bool(c)) == Some(false)
                    && !stmt_has_target_label(body)
                {
                    if let Some(init_scope) = self.cleanup_stack.pop() {
                        if !self.terminated {
                            self.emit_cleanup_scope(&init_scope, None);
                        }
                    }
                    return;
                }
                let cond_bb = self.new_block("for.cond");
                let body_bb = self.new_block("for.body");
                let step_bb = self.new_block("for.step");
                let end_bb = self.new_block("for.end");
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.switch_to_block(cond_bb);
                if let Some(c_expr) = cond {
                    let c = self.lower_cond_i1(c_expr);
                    self.terminate(Term::CondBr {
                        cond: c,
                        then_bb: body_bb,
                        else_bb: end_bb,
                    });
                } else {
                    self.terminate(Term::Br(body_bb));
                }
                self.loop_stack.push(LoopTargets {
                    continue_bb: step_bb,
                    break_bb: end_bb,
                });
                self.cleanup_stack.push(CleanupScope::new(true, false));
                self.switch_to_block(body_bb);
                self.lower_stmt(body);
                if let Some(body_scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanup_scope(&body_scope, None);
                    }
                }
                if !self.terminated {
                    self.terminate(Term::Br(step_bb));
                }
                self.loop_stack.pop();
                self.switch_to_block(step_bb);
                if let Some(st) = step {
                    let _ = self.lower_expr_rvalue(st);
                }
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.switch_to_block(end_bb);
                if let Some(init_scope) = self.cleanup_stack.pop() {
                    self.emit_cleanup_scope(&init_scope, None);
                }
            }
            Stmt::Switch { cond, body, span } => {
                let raw_rv = self.lower_expr_rvalue(cond);
                // P1 #14: promote switch scrutinee to `int` (or wider) per C integer promotions.
                let promoted_c = if self.ml.type_cache.is_int(raw_rv.ssa_ty) {
                    self.ml.checked.types.int_promote(raw_rv.c_ty)
                } else {
                    CTypeArena::INT
                };
                let promoted_ssa = self.ml.lower_value_type(promoted_c);
                let scrut_ty = if self.ml.type_cache.is_int(promoted_ssa) {
                    promoted_ssa
                } else {
                    SsaTypeTable::I32
                };
                let scrut = self.cast_to_ssa(raw_rv, promoted_c, scrut_ty, Some(&cond.span));
                let scrut_bits = self.ml.type_cache.int_bits(scrut_ty).unwrap_or(32);
                let scrut_signed = self.ml.c_is_signed(promoted_c);

                let switch_bb = self.cur_bb;
                let end_bb = self.new_block("switch.end");
                self.terminated = true;

                self.switch_stack.push(SwitchCtx {
                    break_bb: end_bb,
                    default_bb: None,
                    cases: Vec::new(),
                    seen_values: BTreeSet::new(),
                    scrutinee_bits: scrut_bits,
                    scrutinee_signed: scrut_signed,
                });
                self.cleanup_stack.push(CleanupScope::new(false, true));

                let body_dead = self.new_block("switch.body");
                self.switch_to_block(body_dead);
                self.lower_stmt(body);
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanup_scope(&scope, Some(span));
                    }
                }
                if !self.terminated {
                    self.terminate(Term::Br(end_bb));
                }
                let ctx = self.switch_stack.pop().expect("switch ctx");
                let default_bb = ctx.default_bb.unwrap_or(end_bb);
                self.fb.terminate(
                    switch_bb,
                    Term::Switch {
                        scrutinee: scrut,
                        default_bb,
                        cases: ctx.cases,
                    },
                );
                self.switch_to_block(end_bb);
            }
            Stmt::Case {
                low, high, stmt, ..
            } => {
                let case_bb = self.new_block("case");
                if !self.terminated {
                    self.terminate(Term::Br(case_bb));
                }
                if let Some(ctx) = self.switch_stack.last_mut() {
                    let lo_cv = self.ml.eval_const_expr(low);
                    let hi_cv = high.as_ref().and_then(|h| self.ml.eval_const_expr(h));
                    let valid_range = match (lo_cv, hi_cv) {
                        (Some(lo), Some(hi)) => {
                            if ctx.scrutinee_signed {
                                lo.as_i128().unwrap_or(0) <= hi.as_i128().unwrap_or(0)
                            } else {
                                lo.as_u128().unwrap_or(0) <= hi.as_u128().unwrap_or(0)
                            }
                        }
                        _ => true,
                    };
                    if valid_range {
                        let lo_val = lo_cv
                            .and_then(|v| {
                                if ctx.scrutinee_signed {
                                    v.as_i128().map(|x| x as u128)
                                } else {
                                    v.as_u128()
                                }
                            })
                            .unwrap_or(0);
                        let hi_val = hi_cv
                            .and_then(|v| {
                                if ctx.scrutinee_signed {
                                    v.as_i128().map(|x| x as u128)
                                } else {
                                    v.as_u128()
                                }
                            })
                            .unwrap_or(lo_val);
                        // Guard against huge GCC case ranges exhausting memory.
                        let count = hi_val.wrapping_sub(lo_val).min(4096);
                        for offset in 0..=count {
                            let raw = lo_val.wrapping_add(offset);
                            let masked = mask_to_bits(ctx.scrutinee_bits, raw);
                            if ctx.seen_values.insert(masked) {
                                ctx.cases.push((masked, case_bb));
                            }
                        }
                    }
                }
                self.switch_to_block(case_bb);
                self.lower_stmt(stmt);
            }
            Stmt::Default(inner, _) => {
                let def_bb = self.new_block("default");
                if !self.terminated {
                    self.terminate(Term::Br(def_bb));
                }
                if let Some(ctx) = self.switch_stack.last_mut() {
                    if ctx.default_bb.is_none() {
                        ctx.default_bb = Some(def_bb);
                    }
                }
                self.switch_to_block(def_bb);
                self.lower_stmt(inner);
            }
            Stmt::Label(name, _, inner, _) => {
                let (lbl_bb, _) = self.resolve_label_with_depth(name);
                if !self.terminated {
                    self.terminate(Term::Br(lbl_bb));
                }
                self.switch_to_block(lbl_bb);
                self.lower_stmt(inner);
            }
            Stmt::Goto(name, span) => {
                let (target, target_depth) = self.resolve_label_with_depth(name);
                self.emit_cleanups_down_to(target_depth, Some(span));
                self.terminate(Term::Br(target));
            }
            Stmt::GotoExpr(expr, span) => {
                let rv = self.lower_expr_rvalue(expr);
                let tag_val = if rv.ssa_ty == SsaTypeTable::PTR {
                    self.emit(
                        SsaTypeTable::I64,
                        Inst::PtrToInt {
                            val: rv.val,
                            to: SsaTypeTable::I64,
                        },
                        Some(span),
                    )
                } else {
                    self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I64, false, Some(span))
                };
                if let Some(min_depth) = self
                    .label_ids
                    .keys()
                    .filter_map(|k| self.label_scope_depths.get(k).copied())
                    .min()
                {
                    self.emit_cleanups_down_to(min_depth, Some(span));
                }
                let mut seen = BTreeSet::new();
                let mut cases = Vec::new();
                for &(tag, bb) in &self.addr_taken_labels {
                    if seen.insert(tag) {
                        cases.push((u128::from(tag), bb));
                    }
                }
                if cases.is_empty() {
                    self.terminate(Term::Trap(TrapCode::Unreachable));
                } else {
                    let default_bb = cases[0].1;
                    self.terminate(Term::Switch {
                        scrutinee: tag_val,
                        default_bb,
                        cases,
                    });
                }
            }
            Stmt::Break(span) => {
                self.emit_cleanups_for_break(Some(span));
                let target = self.cleanup_stack.iter().rev().find_map(|s| {
                    if s.is_loop {
                        self.loop_stack.last().map(|l| l.break_bb)
                    } else if s.is_switch {
                        self.switch_stack.last().map(|sw| sw.break_bb)
                    } else {
                        None
                    }
                });
                if let Some(bb) = target {
                    self.terminate(Term::Br(bb));
                }
            }
            Stmt::Continue(span) => {
                self.emit_cleanups_for_continue(Some(span));
                if let Some(l) = self.loop_stack.last() {
                    let bb = l.continue_bb;
                    self.terminate(Term::Br(bb));
                }
            }
            Stmt::Return(expr_opt, span) => {
                let ret_val = expr_opt.as_ref().map(|e| self.lower_expr_rvalue(e));
                self.emit_all_cleanups(Some(span));
                if self.ret_ty == SsaTypeTable::VOID {
                    self.terminate(Term::Ret(None));
                } else if let Some(rv) = ret_val {
                    let cast = self.cast_to_ssa(rv, self.ret_c_ty, self.ret_ty, Some(span));
                    self.terminate(Term::Ret(Some(cast)));
                } else {
                    let z = self.emit_zero_val(self.ret_ty, Some(span));
                    self.terminate(Term::Ret(Some(z)));
                }
            }
            Stmt::Asm(asm) => self.lower_asm_stmt(asm),
        }
    }

    pub(super) fn lower_local_decl(&mut self, decl: &Declaration) {
        for (idx, init_decl) in decl.declarators.iter().enumerate() {
            let Some(sym_id) = self.ml.checked.init_decl_symbol(decl.decl_id as u32, idx) else {
                continue;
            };
            let sym = self.ml.checked.symbols[sym_id.0 as usize].clone();
            let c_kind = self.ml.checked.types.get(sym.ty).kind.clone();
            match sym.kind {
                SymbolKind::Typedef => {
                    let info = if self.ml.array_has_runtime_dim(sym.ty) {
                        let dims = self.resolve_vla_decl_dims(
                            &decl.specs,
                            &init_decl.declarator.derived,
                            sym.ty,
                            &init_decl.span,
                        );
                        if !dims.is_empty() {
                            self.sym_vla_dims.insert(sym_id, dims.clone());
                            TypedefVlaInfo::ArrayDims(dims)
                        } else {
                            TypedefVlaInfo::NonVla
                        }
                    } else if self.ml.ptr_pointee_has_runtime_dim(sym.ty) {
                        let dims = self.resolve_vla_pointee_dims(
                            &decl.specs,
                            &init_decl.declarator.derived,
                            sym.ty,
                            false,
                            &init_decl.span,
                        );
                        if !dims.is_empty() {
                            self.sym_vla_pointee_dims.insert(sym_id, dims.clone());
                            TypedefVlaInfo::PointeeDims(dims)
                        } else {
                            TypedefVlaInfo::NonVla
                        }
                    } else {
                        TypedefVlaInfo::NonVla
                    };
                    if let Some(scope) = self.cleanup_stack.last_mut() {
                        scope.typedef_vla_dims.insert(sym.name.clone(), info);
                    }
                    continue;
                }
                SymbolKind::EnumConst | SymbolKind::Func => continue,
                SymbolKind::Var | SymbolKind::Param => {}
            }
            if sym.storage == SymbolStorage::Extern {
                continue;
            }
            if sym.storage == SymbolStorage::Static {
                self.lower_local_static_decl(sym_id, &sym, init_decl);
                continue;
            }

            // Check if this is a VLA (array with non-constant runtime size expression in ANY dimension,
            // without crossing a pointer).
            if init_decl.init.is_none()
                && matches!(c_kind, CTypeKind::Array { .. })
                && self.ml.array_has_runtime_dim(sym.ty)
            {
                let (slot, subsequent_slots) = match self
                    .cleanup_stack
                    .last()
                    .and_then(|s| s.vla_slot_by_sym.get(&sym_id).copied().map(|i| (i, s)))
                {
                    Some((slot_idx, scope)) => (
                        scope.vla_save_slots[slot_idx],
                        scope.vla_save_slots[slot_idx + 1..].to_vec(),
                    ),
                    None => {
                        let slot = self.alloc_vla_save_slot();
                        if let Some(scope) = self.cleanup_stack.last_mut() {
                            let slot_idx = scope.vla_save_slots.len();
                            scope.vla_save_slots.push(slot);
                            scope.vla_slot_by_sym.insert(sym_id, slot_idx);
                        }
                        (slot, Vec::new())
                    }
                };
                // 1) Reclaim prior iteration if reached via backward `goto`.
                self.emit_stack_restore(slot, Some(&init_decl.span));
                // 2) Unconditionally invalidate all subsequent sibling VLA save slots so a later
                //    sibling cannot restore a stale SP from an earlier iteration into this live VLA.
                if !subsequent_slots.is_empty() {
                    let ptr_align = self.ml.c_alignof(CTypeArena::VOID_PTR);
                    let null_v =
                        self.emit(SsaTypeTable::PTR, Inst::ConstNull, Some(&init_decl.span));
                    for sub_slot in subsequent_slots {
                        self.emit(
                            SsaTypeTable::VOID,
                            Inst::Store {
                                ptr: sub_slot,
                                val: null_v,
                                align: ptr_align,
                                volatile: false,
                                atomic: None,
                            },
                            Some(&init_decl.span),
                        );
                    }
                }
                // 3) Save SP right before evaluating dims and emitting dynamic Alloca.
                self.emit_stack_save_into(slot, Some(&init_decl.span));
                let dim_vals = self.resolve_vla_decl_dims(
                    &decl.specs,
                    &init_decl.declarator.derived,
                    sym.ty,
                    &init_decl.span,
                );
                let count_val = if dim_vals.is_empty() {
                    self.emit_const_int(SsaTypeTable::I64, 0, Some(&init_decl.span))
                } else {
                    self.emit_vla_product(&dim_vals, Some(&init_decl.span))
                };
                let alloc_elem = self.ml.innermost_array_elem_ty(sym.ty);
                let elem_ty = self.ml.lower_value_type(alloc_elem);
                let align = (sym.min_align as u32)
                    .max(self.ml.c_alignof(alloc_elem))
                    .next_power_of_two();
                let vla_ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: elem_ty,
                        align,
                        count: Some(count_val),
                    },
                    Some(&init_decl.span),
                );
                self.sym_vla_dims.insert(sym_id, dim_vals.clone());
                self.val_vla_dims.insert(vla_ptr, dim_vals);
                if self.ml.ptr_pointee_has_runtime_dim(sym.ty) {
                    let pdims = self.resolve_vla_pointee_dims(
                        &decl.specs,
                        &init_decl.declarator.derived,
                        sym.ty,
                        false,
                        &init_decl.span,
                    );
                    if !pdims.is_empty() {
                        self.sym_vla_pointee_dims.insert(sym_id, pdims.clone());
                        self.val_vla_pointee_dims.insert(vla_ptr, pdims);
                    }
                }
                self.locals.insert(
                    sym_id,
                    LocalVar {
                        ptr: vla_ptr,
                        c_ty: sym.ty,
                        align,
                        is_volatile: false,
                        is_atomic: false,
                    },
                );
                continue;
            }

            let ssa_ty = self.ml.lower_value_type(sym.ty);
            let align = (sym.min_align as u32)
                .max(self.ml.c_alignof(sym.ty))
                .next_power_of_two();
            let slot = self.emit_entry_alloca(ssa_ty, align);
            if self.ml.ptr_pointee_has_runtime_dim(sym.ty) {
                let pdims = self.resolve_vla_pointee_dims(
                    &decl.specs,
                    &init_decl.declarator.derived,
                    sym.ty,
                    false,
                    &init_decl.span,
                );
                if !pdims.is_empty() {
                    self.sym_vla_pointee_dims.insert(sym_id, pdims.clone());
                    self.val_vla_pointee_dims.insert(slot, pdims);
                }
            }
            let lv = LocalVar {
                ptr: slot,
                c_ty: sym.ty,
                align,
                is_volatile: self.ml.checked.types.get(sym.ty).is_volatile,
                is_atomic: self.ml.checked.types.get(sym.ty).is_atomic,
            };
            self.locals.insert(sym_id, lv);

            if let Some(init) = &init_decl.init {
                self.lower_local_init(slot, sym.ty, align, init);
            }

            if let Some(cleanup_fn) = sym.cleanup_fn {
                if let Some(scope) = self.cleanup_stack.last_mut() {
                    scope.items.push((slot, cleanup_fn));
                }
            }
        }
    }

    pub(super) fn lower_local_init(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        init: &Initializer,
    ) {
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        // Zero-fill top-level aggregates ONCE so nested designated initializers never wipe siblings.
        if let Initializer::List(_, span) = init {
            if matches!(kind, CTypeKind::Array { .. } | CTypeKind::Record(_)) {
                let total_sz = self.ml.c_sizeof(c_ty);
                if total_sz > 0 {
                    let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                    let len_v =
                        self.emit_const_int(SsaTypeTable::I64, u128::from(total_sz), Some(span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Memset {
                            dst: slot,
                            val: z8,
                            len: len_v,
                            volatile: false,
                        },
                        Some(span),
                    );
                }
            }
        }
        self.lower_local_init_inner(slot, c_ty, align, init);
    }

    fn try_unwrap_str_init(init: &Initializer) -> Option<&Expr> {
        match init {
            Initializer::Expr(e) => {
                let inner = unwrap_paren(e);
                matches!(inner.kind, ExprKind::Str(_)).then_some(inner)
            }
            Initializer::List(items, _) if items.len() == 1 && items[0].designators.is_empty() => {
                Self::try_unwrap_str_init(&items[0].init)
            }
            _ => None,
        }
    }

    fn emit_local_string_init(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        elem: CTypeId,
        len: Option<u64>,
        str_expr: &Expr,
    ) -> bool {
        let ExprKind::Str(parts) = &str_expr.kind else {
            return false;
        };
        let (bytes, prefix) = concat_string_lits(parts);
        let big_endian = self.ml.config.target.endianness == "big";
        let encoded = encode_c_string_bytes(&bytes, prefix, &self.ml.checked.types, big_endian);
        let elem_sz = self.ml.c_sizeof(elem).max(1);
        let unit_count = encoded.len() as u64 / elem_sz.max(1);
        let arr_len = len.unwrap_or(unit_count);
        let total_sz = self.ml.c_sizeof(c_ty).max(arr_len.saturating_mul(elem_sz));
        // Caller may have already zero-filled list inits, but for bare Expr string init zero tail.
        let gid = self.ml.intern_string_literal(&bytes, prefix);
        let src = self.emit(
            SsaTypeTable::PTR,
            Inst::ConstAddr {
                sym: SymbolRef::Global(gid),
            },
            Some(&str_expr.span),
        );
        let copy_n = (encoded.len() as u64).min(total_sz);
        if total_sz > copy_n {
            let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(&str_expr.span));
            let len_v = self.emit_const_int(
                SsaTypeTable::I64,
                u128::from(total_sz),
                Some(&str_expr.span),
            );
            self.emit(
                SsaTypeTable::VOID,
                Inst::Memset {
                    dst: slot,
                    val: z8,
                    len: len_v,
                    volatile: false,
                },
                Some(&str_expr.span),
            );
        }
        let cn_v = self.emit_const_int(SsaTypeTable::I64, u128::from(copy_n), Some(&str_expr.span));
        self.emit(
            SsaTypeTable::VOID,
            Inst::Memcpy {
                dst: slot,
                src,
                len: cn_v,
                volatile: false,
                allow_overlap: false,
            },
            Some(&str_expr.span),
        );
        true
    }

    fn lower_local_init_inner(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        init: &Initializer,
    ) {
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        // P0 #12 + P1 #13: string literal (bare or braced `{"hi"}`) initializing char/wide array.
        if let CTypeKind::Array { elem, len } = kind {
            let elem_kind = self.ml.checked.types.get(elem).kind.clone();
            if matches!(
                elem_kind,
                CTypeKind::Char
                    | CTypeKind::SChar
                    | CTypeKind::UChar
                    | CTypeKind::Short
                    | CTypeKind::UShort
                    | CTypeKind::Int
                    | CTypeKind::UInt
            ) {
                if let Some(str_e) = Self::try_unwrap_str_init(init) {
                    let _ = self.emit_local_string_init(slot, c_ty, elem, len, str_e);
                    return;
                }
            }
        }
        match (kind, init) {
            (CTypeKind::Array { elem, len }, Initializer::List(items, _)) => {
                let n = len.unwrap_or(items.len() as u64) as usize;
                let elem_sz = self.ml.c_sizeof(elem);
                let elem_align = self.ml.c_alignof(elem).min(align).max(1);
                let mut cursor = 0usize;
                let mut i = 0usize;
                while i < items.len() {
                    let item = &items[i];
                    if !item.designators.is_empty() {
                        let (start, end) = self.ml.eval_array_designator_range(item, cursor, n);
                        for idx in start..=end {
                            let off = (idx as u64).saturating_mul(elem_sz);
                            let elem_ptr = self.emit_byte_gep(slot, off, Some(&item.span));
                            self.apply_local_designators(
                                elem_ptr,
                                elem,
                                elem_align,
                                &item.designators[1..],
                                &item.init,
                                &item.span,
                            );
                        }
                        cursor = end.saturating_add(1);
                        i += 1;
                    } else if cursor < n {
                        let off = (cursor as u64).saturating_mul(elem_sz);
                        let elem_ptr = self.emit_byte_gep(slot, off, Some(&item.span));
                        let elem_is_agg = matches!(
                            self.ml.checked.types.get(elem).kind,
                            CTypeKind::Array { .. } | CTypeKind::Record(_)
                        );
                        if elem_is_agg && matches!(&item.init, Initializer::Expr(_)) {
                            self.lower_local_init_from_slice(
                                elem_ptr, elem, elem_align, items, &mut i,
                            );
                        } else {
                            self.lower_local_init_inner(elem_ptr, elem, elem_align, &item.init);
                            i += 1;
                        }
                        cursor += 1;
                    } else {
                        i += 1;
                    }
                }
            }
            (CTypeKind::Record(rid), Initializer::List(items, _)) => {
                let rec = self.ml.checked.types.record(rid).clone();
                let mut cursor = 0usize;
                let mut i = 0usize;
                while i < items.len() {
                    let item = &items[i];
                    if let Some(Designator::Field(fname, _)) = item.designators.first() {
                        if let Some(found) = self.ml.checked.types.lookup_field(rid, fname) {
                            let fptr =
                                self.emit_byte_gep(slot, found.byte_offset, Some(&item.span));
                            if let Some(bw) = found.bit_width {
                                if item.designators.len() == 1 {
                                    if let Initializer::Expr(e) = &item.init {
                                        let rv = self.lower_expr_rvalue(e);
                                        let bf = BitfieldAccess {
                                            bit_offset: found.bit_offset.unwrap_or(0),
                                            bit_width: bw,
                                            storage_unit_bytes: found
                                                .storage_unit_bytes
                                                .unwrap_or(4),
                                            signed: self.ml.c_is_signed(found.ty),
                                        };
                                        self.store_bitfield(
                                            fptr, bf, found.ty, false, rv, &item.span,
                                        );
                                    }
                                }
                            } else {
                                let fa = self.effective_member_align(
                                    rid,
                                    align,
                                    found.ty,
                                    found.byte_offset,
                                );
                                self.apply_local_designators(
                                    fptr,
                                    found.ty,
                                    fa,
                                    &item.designators[1..],
                                    &item.init,
                                    &item.span,
                                );
                            }
                            if let Some(p) = rec
                                .fields
                                .iter()
                                .position(|f| f.name.as_deref() == Some(fname.as_str()))
                            {
                                cursor = p + 1;
                            }
                            i += 1;
                            continue;
                        }
                    }
                    if let Some(f) = rec.fields.get(cursor) {
                        let fptr = self.emit_byte_gep(slot, f.byte_offset, Some(&item.span));
                        if let Some(bw) = f.bit_width {
                            if let Initializer::Expr(e) = &item.init {
                                let rv = self.lower_expr_rvalue(e);
                                let bf = BitfieldAccess {
                                    bit_offset: f.bit_offset.unwrap_or(0),
                                    bit_width: bw,
                                    storage_unit_bytes: f.storage_unit_bytes.unwrap_or(4),
                                    signed: self.ml.c_is_signed(f.ty),
                                };
                                self.store_bitfield(fptr, bf, f.ty, false, rv, &item.span);
                            }
                            i += 1;
                        } else {
                            let fa = self.effective_member_align(rid, align, f.ty, f.byte_offset);
                            let f_is_agg = matches!(
                                self.ml.checked.types.get(f.ty).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            if f_is_agg && matches!(&item.init, Initializer::Expr(_)) {
                                self.lower_local_init_from_slice(fptr, f.ty, fa, items, &mut i);
                            } else {
                                self.lower_local_init_inner(fptr, f.ty, fa, &item.init);
                                i += 1;
                            }
                        }
                    } else {
                        i += 1;
                    }
                    cursor += 1;
                }
            }
            (_, Initializer::Expr(e)) => {
                if self.ml.c_is_record(c_ty).is_some() {
                    if let Some(src_lv) = self.try_lower_lvalue(e) {
                        if self.ml.config.ubsan {
                            self.ubsan_check_lvalue_bases(&src_lv.member_bases, &e.span);
                            self.ubsan_check_type_mismatch(
                                src_lv.ptr,
                                src_lv.c_ty,
                                src_lv.align,
                                false,
                                &e.span,
                            );
                        }
                        let sz = self.ml.c_sizeof(c_ty);
                        if sz > 0 {
                            let len_v = self.emit_const_int(
                                SsaTypeTable::I64,
                                u128::from(sz),
                                Some(&e.span),
                            );
                            self.emit(
                                SsaTypeTable::VOID,
                                Inst::Memcpy {
                                    dst: slot,
                                    src: src_lv.ptr,
                                    len: len_v,
                                    volatile: src_lv.is_volatile,
                                    allow_overlap: false,
                                },
                                Some(&e.span),
                            );
                        }
                        return;
                    }
                }
                let rv = self.lower_expr_rvalue(e);
                self.store_to_ptr(slot, c_ty, align, false, false, rv, &e.span);
            }
            (_, Initializer::List(items, span)) => {
                if let Some(first) = items.first() {
                    self.lower_local_init_inner(slot, c_ty, align, &first.init);
                } else {
                    // C23 empty initializer on scalar: `int x = {};`.
                    let ssa_ty = self.ml.lower_value_type(c_ty);
                    let z = self.emit_zero_val(ssa_ty, Some(span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: z,
                            align,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                }
            }
        }
    }

    fn apply_local_designators(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        desigs: &[Designator],
        init: &Initializer,
        span: &SourceSpan,
    ) {
        let Some((first, rest)) = desigs.split_first() else {
            self.lower_local_init_inner(slot, c_ty, align, init);
            return;
        };
        match (self.ml.checked.types.get(c_ty).kind.clone(), first) {
            (CTypeKind::Array { elem, len }, Designator::Index(idx_e, _)) => {
                let idx = self
                    .ml
                    .eval_const_expr(idx_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let n = len.unwrap_or(idx as u64 + 1) as usize;
                if idx < n {
                    let off = (idx as u64).saturating_mul(self.ml.c_sizeof(elem));
                    let ep = self.emit_byte_gep(slot, off, Some(span));
                    self.apply_local_designators(
                        ep,
                        elem,
                        self.ml.c_alignof(elem).min(align).max(1),
                        rest,
                        init,
                        span,
                    );
                }
            }
            (CTypeKind::Array { elem, len }, Designator::IndexRange(lo_e, hi_e, _)) => {
                let lo = self
                    .ml
                    .eval_const_expr(lo_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let hi = self
                    .ml
                    .eval_const_expr(hi_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(lo as u64) as usize;
                let n = len.unwrap_or(hi as u64 + 1) as usize;
                if lo <= hi {
                    let esz = self.ml.c_sizeof(elem);
                    let ea = self.ml.c_alignof(elem).min(align).max(1);
                    for idx in lo..=hi.min(n.saturating_sub(1)) {
                        let ep =
                            self.emit_byte_gep(slot, (idx as u64).saturating_mul(esz), Some(span));
                        self.apply_local_designators(ep, elem, ea, rest, init, span);
                    }
                }
            }
            (CTypeKind::Record(rid), Designator::Field(fname, _)) => {
                if let Some(found) = self.ml.checked.types.lookup_field(rid, fname) {
                    let fptr = self.emit_byte_gep(slot, found.byte_offset, Some(span));
                    if let Some(bw) = found.bit_width {
                        if rest.is_empty() {
                            if let Initializer::Expr(e) = init {
                                let rv = self.lower_expr_rvalue(e);
                                let bf = BitfieldAccess {
                                    bit_offset: found.bit_offset.unwrap_or(0),
                                    bit_width: bw,
                                    storage_unit_bytes: found.storage_unit_bytes.unwrap_or(4),
                                    signed: self.ml.c_is_signed(found.ty),
                                };
                                self.store_bitfield(fptr, bf, found.ty, false, rv, span);
                            }
                        }
                    } else {
                        self.apply_local_designators(
                            fptr,
                            found.ty,
                            self.effective_member_align(rid, align, found.ty, found.byte_offset),
                            rest,
                            init,
                            span,
                        );
                    }
                }
            }
            _ => self.lower_local_init_inner(slot, c_ty, align, init),
        }
    }

    fn lower_local_init_from_slice(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        items: &[InitItem],
        idx: &mut usize,
    ) {
        if *idx >= items.len() {
            return;
        }
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Array { elem, len } => {
                if let Some(str_e) = Self::try_unwrap_str_init(&items[*idx].init) {
                    let elem_kind = self.ml.checked.types.get(elem).kind.clone();
                    if matches!(
                        elem_kind,
                        CTypeKind::Char
                            | CTypeKind::SChar
                            | CTypeKind::UChar
                            | CTypeKind::Short
                            | CTypeKind::UShort
                            | CTypeKind::Int
                            | CTypeKind::UInt
                    ) {
                        let _ = self.emit_local_string_init(slot, c_ty, elem, len, str_e);
                        *idx += 1;
                        return;
                    }
                }
                let n = len.unwrap_or(0) as usize;
                let esz = self.ml.c_sizeof(elem);
                let ea = self.ml.c_alignof(elem).min(align).max(1);
                let elem_is_agg = matches!(
                    self.ml.checked.types.get(elem).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                for k in 0..n {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let ep = self.emit_byte_gep(
                        slot,
                        (k as u64).saturating_mul(esz),
                        Some(&items[*idx].span),
                    );
                    if elem_is_agg && matches!(&items[*idx].init, Initializer::Expr(_)) {
                        self.lower_local_init_from_slice(ep, elem, ea, items, idx);
                    } else {
                        self.lower_local_init_inner(ep, elem, ea, &items[*idx].init);
                        *idx += 1;
                    }
                }
            }
            CTypeKind::Record(rid) => {
                let rec = self.ml.checked.types.record(rid).clone();
                for f in &rec.fields {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let fp = self.emit_byte_gep(slot, f.byte_offset, Some(&items[*idx].span));
                    if let Some(bw) = f.bit_width {
                        if let Initializer::Expr(e) = &items[*idx].init {
                            let rv = self.lower_expr_rvalue(e);
                            let bf = BitfieldAccess {
                                bit_offset: f.bit_offset.unwrap_or(0),
                                bit_width: bw,
                                storage_unit_bytes: f.storage_unit_bytes.unwrap_or(4),
                                signed: self.ml.c_is_signed(f.ty),
                            };
                            self.store_bitfield(fp, bf, f.ty, false, rv, &items[*idx].span);
                        }
                        *idx += 1;
                    } else {
                        let fa = self.effective_member_align(rid, align, f.ty, f.byte_offset);
                        let f_is_agg = matches!(
                            self.ml.checked.types.get(f.ty).kind,
                            CTypeKind::Array { .. } | CTypeKind::Record(_)
                        );
                        if f_is_agg && matches!(&items[*idx].init, Initializer::Expr(_)) {
                            self.lower_local_init_from_slice(fp, f.ty, fa, items, idx);
                        } else {
                            self.lower_local_init_inner(fp, f.ty, fa, &items[*idx].init);
                            *idx += 1;
                        }
                    }
                }
            }
            _ => {
                self.lower_local_init_inner(slot, c_ty, align, &items[*idx].init);
                *idx += 1;
            }
        }
    }

    pub(super) fn emit_byte_gep(
        &mut self,
        base: ValueId,
        byte_offset: u64,
        span: Option<&SourceSpan>,
    ) -> ValueId {
        if byte_offset == 0 {
            return base;
        }
        let off = self.emit_const_int(SsaTypeTable::I64, u128::from(byte_offset), span);
        self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base,
                base_ty: SsaTypeTable::I8,
                indices: vec![GepIndex::Elem(off)],
            },
            span,
        )
    }

    pub(super) fn lookup_global_reg(&self, expr: &Expr) -> Option<(String, CTypeId)> {
        let inner = unwrap_paren(expr);
        let ExprKind::Ident(name) = &inner.kind else {
            return None;
        };
        if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
            return self.ml.global_reg_vars.get(&sid).cloned();
        }
        self.ml.file_global_regs.get(name).cloned()
    }

    fn is_asm_int_or_ptr(&self, ty: SsaTypeId) -> bool {
        ty == SsaTypeTable::PTR || self.ml.type_cache.is_int(ty)
    }

    pub(super) fn lower_global_reg_read(
        &mut self,
        reg: &str,
        c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        let ssa_ty = self.ml.lower_value_type(c_ty);
        let payload = InlineAsmPayload {
            template: "/* empty */".to_owned(),
            constraints: format!("={{{reg}}}"),
            args: Vec::new(),
            arg_types: Vec::new(),
            arg_elem_types: Vec::new(),
            side_effects: false,
            align_stack: false,
            dialect: AsmDialect::Att,
        };
        let val = self.emit(ssa_ty, Inst::InlineAsm(payload), Some(span));
        RValue { val, c_ty, ssa_ty }
    }

    pub(super) fn lower_global_reg_write(
        &mut self,
        reg: &str,
        c_ty: CTypeId,
        val: RValue,
        span: &SourceSpan,
    ) -> RValue {
        let ssa_ty = self.ml.lower_value_type(c_ty);
        let cast_val = self.cast_to_ssa(val, c_ty, ssa_ty, Some(span));
        let payload = InlineAsmPayload {
            template: "/* empty */".to_owned(),
            constraints: format!("{{{reg}}}"),
            args: vec![cast_val],
            arg_types: vec![ssa_ty],
            arg_elem_types: vec![None],
            side_effects: true,
            align_stack: false,
            dialect: AsmDialect::Att,
        };
        self.emit(SsaTypeTable::VOID, Inst::InlineAsm(payload), Some(span));
        RValue {
            val: cast_val,
            c_ty,
            ssa_ty,
        }
    }

    fn local_asm_reg(&self, expr: &Expr) -> Option<&str> {
        let inner = unwrap_paren(expr);
        if !matches!(inner.kind, ExprKind::Ident(_)) {
            return None;
        }
        let sid = self.ml.checked.expr_symbol(inner.expr_id)?;
        let sym = self.ml.checked.symbols.get(sid.0 as usize)?;
        if sym.is_file_scope && sym.storage != SymbolStorage::Register {
            return None;
        }
        sym.asm_label
            .as_deref()
            .map(|r| r.trim_start_matches('%'))
            .filter(|r| !r.is_empty())
    }

    fn lower_asm_stmt(&mut self, asm: &AsmStmt) {
        enum TiedRwInput {
            LValue {
                target_llvm: usize,
                lv: LValue,
                span: SourceSpan,
            },
            GlobalReg {
                target_llvm: usize,
                reg: String,
                c_ty: CTypeId,
                span: SourceSpan,
            },
        }

        if asm.template.trim().is_empty()
            && !asm.is_goto
            && asm.outputs.is_empty()
            && asm.inputs.is_empty()
        {
            // Pure compiler barrier like `asm volatile("" ::: "memory")`.
            self.emit(
                SsaTypeTable::VOID,
                Inst::Fence {
                    ordering: AtomicOrdering::AcqRel,
                },
                Some(&asm.span),
            );
            return;
        }
        let raw_template = if asm.template.trim().is_empty() {
            "/* empty */"
        } else {
            asm.template.as_str()
        };

        let num_out = asm.outputs.len();
        let num_in = asm.inputs.len();
        let num_lbl = asm.goto_labels.len();
        let mut gcc_to_llvm: Vec<usize> = vec![0; num_out + num_in + num_lbl];
        let mut name_to_llvm: BTreeMap<String, usize> = BTreeMap::new();

        let mut ret_constraints: Vec<String> = Vec::new();
        let mut out_lvs: Vec<Option<LValue>> = Vec::new();
        let mut out_global_regs: Vec<Option<(String, CTypeId, bool)>> = Vec::new();
        let mut out_tys: Vec<SsaTypeId> = Vec::new();

        // Collect synthesized tied inputs from `+` read-write outputs.
        let mut tied_rw_inputs: Vec<TiedRwInput> = Vec::new();
        let mut out_value_tys: BTreeMap<usize, SsaTypeId> = BTreeMap::new();

        // Pass 1: register-only return outputs get LLVM indices 0..ret_out_count.
        // Bound register variables (local or file-scope global) also stay in Pass 1
        // unless the constraint is pure memory.
        let arch = self.ml.config.target.arch;
        let mut is_indirect_out = vec![false; num_out];
        let mut out_llvm_idx = vec![0usize; num_out];
        for (i, out) in asm.outputs.iter().enumerate() {
            let trimmed = out.constraint.trim();
            let bound_reg = self.local_asm_reg(&out.expr).map(str::to_owned);
            let route_indirect = output_allows_mem_constraint(trimmed)
                && (bound_reg.is_none() || is_pure_mem_constraint(trimmed));
            if route_indirect {
                is_indirect_out[i] = true;
            } else {
                let llvm_idx = ret_constraints.len();
                out_llvm_idx[i] = llvm_idx;
                gcc_to_llvm[i] = llvm_idx;
                if let Some(n) = &out.name {
                    name_to_llvm.insert(n.clone(), llvm_idx);
                }
                let is_rw = trimmed.starts_with('+');
                let rewritten = if let Some(rest) = trimmed.strip_prefix('+') {
                    format!("={rest}")
                } else if trimmed.starts_with('=') {
                    trimmed.to_owned()
                } else {
                    format!("={trimmed}")
                };
                let bound = apply_local_asm_reg(&rewritten, bound_reg.as_deref());
                let translated = translate_asm_constraint(&bound, arch);
                let global_reg = self.lookup_global_reg(&out.expr);
                let already_bound = global_reg
                    .as_ref()
                    .is_some_and(|(reg, _)| translated.contains(&format!("{{{reg}}}")));
                ret_constraints.push(translated);
                let lv = self.try_lower_lvalue(&out.expr);
                let c_ty = self.ml.checked.expr_type(out.expr.expr_id);
                let ty = self.ml.lower_value_type(c_ty);
                out_tys.push(ty);
                out_value_tys.insert(llvm_idx, ty);
                if is_rw {
                    if let Some(lv_ref) = lv.clone() {
                        tied_rw_inputs.push(TiedRwInput::LValue {
                            target_llvm: llvm_idx,
                            lv: lv_ref,
                            span: out.span.clone(),
                        });
                    } else if let Some((reg, g_c_ty)) = global_reg.clone() {
                        tied_rw_inputs.push(TiedRwInput::GlobalReg {
                            target_llvm: llvm_idx,
                            reg,
                            c_ty: g_c_ty,
                            span: out.span.clone(),
                        });
                    }
                }
                out_lvs.push(lv);
                out_global_regs.push(global_reg.map(|(reg, g_c_ty)| (reg, g_c_ty, already_bound)));
            }
        }

        let ret_out_count = ret_constraints.len();
        let mut arg_constraints: Vec<String> = Vec::new();
        let mut args: Vec<ValueId> = Vec::new();
        let mut arg_types: Vec<SsaTypeId> = Vec::new();
        let mut arg_elem_types: Vec<Option<SsaTypeId>> = Vec::new();

        // Pass 2: indirect memory and mixed register+memory outputs become leading pointer args (`=*...`).
        for (i, out) in asm.outputs.iter().enumerate() {
            if !is_indirect_out[i] {
                continue;
            }
            let trimmed = out.constraint.trim();
            let is_rw = trimmed.starts_with('+');
            let is_pure_mem = is_pure_mem_constraint(trimmed);
            let llvm_idx = ret_out_count + args.len();
            out_llvm_idx[i] = llvm_idx;
            gcc_to_llvm[i] = llvm_idx;
            if let Some(n) = &out.name {
                name_to_llvm.insert(n.clone(), llvm_idx);
            }
            let (ptr, elem_c_ty, lv_opt) = if let Some(lv) = self.try_lower_lvalue(&out.expr) {
                (lv.ptr, lv.c_ty, Some(lv))
            } else {
                let c_ty = self.ml.checked.expr_type(out.expr.expr_id);
                let ssa_ty = self.ml.lower_value_type(c_ty);
                (
                    self.emit_entry_alloca(ssa_ty, self.ml.c_alignof(c_ty)),
                    c_ty,
                    None,
                )
            };
            let elem_ssa_ty = self.ml.lower_value_type(elem_c_ty);
            let elem_opt = self
                .ml
                .type_cache
                .is_sized(elem_ssa_ty)
                .then_some(elem_ssa_ty);
            out_value_tys.insert(llvm_idx, elem_ssa_ty);
            let rewritten = if let Some(rest) = trimmed.strip_prefix('+') {
                format!("={rest}")
            } else if trimmed.starts_with('=') {
                trimmed.to_owned()
            } else {
                format!("={trimmed}")
            };
            let bound = if is_pure_mem {
                rewritten
            } else {
                apply_local_asm_reg(&rewritten, self.local_asm_reg(&out.expr))
            };
            let translated = translate_asm_constraint(&bound, arch);
            let llvm_constraint = if let Some(rest) = translated.strip_prefix('=') {
                if rest.starts_with('*') {
                    translated
                } else {
                    format!("=*{rest}")
                }
            } else {
                format!("=*{translated}")
            };
            arg_constraints.push(llvm_constraint);
            args.push(ptr);
            arg_types.push(SsaTypeTable::PTR);
            arg_elem_types.push(elem_opt);
            if is_rw && !is_pure_mem {
                if let Some(lv_ref) = lv_opt {
                    tied_rw_inputs.push(TiedRwInput::LValue {
                        target_llvm: llvm_idx,
                        lv: lv_ref,
                        span: out.span.clone(),
                    });
                }
            }
        }

        // Pre-scan explicit tied inputs so all tied operands (Pass 3 & Pass 4) and the
        // return slot share the widest integer/pointer type.
        for inp in &asm.inputs {
            let trimmed = inp.constraint.trim();
            if is_pure_mem_constraint(trimmed) {
                continue;
            }
            if let Some(tied) = parse_tied_constraint_ref(trimmed) {
                let target_llvm = match tied {
                    TiedRef::Index(gi) => out_llvm_idx.get(gi).copied().unwrap_or(gi),
                    TiedRef::Name(ref n) => match name_to_llvm.get(n).copied() {
                        Some(idx) => idx,
                        None => continue,
                    },
                };
                if target_llvm < ret_out_count {
                    let inp_ssa_ty = self
                        .ml
                        .lower_value_type(self.ml.checked.expr_type(inp.expr.expr_id));
                    let cur_out_ty = out_tys[target_llvm];
                    if self.is_asm_int_or_ptr(inp_ssa_ty) && self.is_asm_int_or_ptr(cur_out_ty) {
                        let inp_sz = self
                            .ml
                            .type_cache
                            .size_of(&self.ml.config.target, inp_ssa_ty);
                        let out_sz = self
                            .ml
                            .type_cache
                            .size_of(&self.ml.config.target, cur_out_ty);
                        if inp_sz.is_some() && out_sz.is_some() && inp_sz > out_sz {
                            out_tys[target_llvm] = inp_ssa_ty;
                            out_value_tys.insert(target_llvm, inp_ssa_ty);
                        }
                    }
                }
            }
        }

        // Pass 3: explicit inputs.
        for (i, inp) in asm.inputs.iter().enumerate() {
            let g_idx = num_out + i;
            let llvm_idx = ret_out_count + args.len();
            gcc_to_llvm[g_idx] = llvm_idx;
            if let Some(n) = &inp.name {
                name_to_llvm.insert(n.clone(), llvm_idx);
            }
            let trimmed = inp.constraint.trim();
            if is_pure_mem_constraint(trimmed) {
                let (ptr, elem_c_ty) = if let Some(lv) = self.try_lower_lvalue(&inp.expr) {
                    (lv.ptr, lv.c_ty)
                } else {
                    let rv = self.lower_expr_rvalue(&inp.expr);
                    let slot = self.emit_entry_alloca(rv.ssa_ty, self.ml.c_alignof(rv.c_ty));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: rv.val,
                            align: self.ml.c_alignof(rv.c_ty),
                            volatile: false,
                            atomic: None,
                        },
                        Some(&inp.span),
                    );
                    (slot, rv.c_ty)
                };
                let elem_ssa_ty = self.ml.lower_value_type(elem_c_ty);
                let elem_opt = self
                    .ml
                    .type_cache
                    .is_sized(elem_ssa_ty)
                    .then_some(elem_ssa_ty);
                arg_constraints.push("*m".to_owned());
                args.push(ptr);
                arg_types.push(SsaTypeTable::PTR);
                arg_elem_types.push(elem_opt);
            } else if let Some(tied) = parse_tied_constraint_ref(trimmed) {
                let target_llvm = match tied {
                    TiedRef::Index(gi) => out_llvm_idx
                        .get(gi)
                        .copied()
                        .or_else(|| gcc_to_llvm.get(gi).copied())
                        .unwrap_or(gi),
                    TiedRef::Name(ref n) => name_to_llvm.get(n).copied().unwrap_or(0),
                };
                let rv = self.lower_expr_rvalue(&inp.expr);
                let (val, val_ty) = if let Some(&target_ty) = out_value_tys.get(&target_llvm) {
                    let cast_val = self.cast_to_ssa(
                        rv,
                        self.ml.checked.expr_type(inp.expr.expr_id),
                        target_ty,
                        Some(&inp.span),
                    );
                    (cast_val, target_ty)
                } else {
                    (rv.val, rv.ssa_ty)
                };
                arg_constraints.push(target_llvm.to_string());
                args.push(val);
                arg_types.push(val_ty);
                arg_elem_types.push(None);
            } else {
                let rv = self.lower_expr_rvalue(&inp.expr);
                let bound = apply_local_asm_reg(trimmed, self.local_asm_reg(&inp.expr));
                arg_constraints.push(translate_asm_constraint(&bound, arch));
                args.push(rv.val);
                arg_types.push(rv.ssa_ty);
                arg_elem_types.push(None);
            }
        }

        // Pass 4: synthesized tied inputs for `+r` read-write outputs (appended after explicit inputs
        // so explicit GCC operand indices never shift).
        for tied in tied_rw_inputs {
            let (target_llvm, rv, span) = match tied {
                TiedRwInput::LValue {
                    target_llvm,
                    lv,
                    span,
                } => {
                    let rv = self.load_from_lvalue(&lv, &span);
                    (target_llvm, rv, span)
                }
                TiedRwInput::GlobalReg {
                    target_llvm,
                    reg,
                    c_ty,
                    span,
                } => {
                    let rv = self.lower_global_reg_read(&reg, c_ty, &span);
                    (target_llvm, rv, span)
                }
            };
            let (val, val_ty) = if target_llvm < ret_out_count
                && let Some(&target_ty) = out_value_tys.get(&target_llvm)
                && rv.ssa_ty != target_ty
            {
                let cast_val = self.cast_to_ssa(rv, rv.c_ty, target_ty, Some(&span));
                (cast_val, target_ty)
            } else {
                (rv.val, rv.ssa_ty)
            };
            arg_constraints.push(target_llvm.to_string());
            args.push(val);
            arg_types.push(val_ty);
            arg_elem_types.push(None);
        }

        // Pass 5: `asm goto` labels get indices right after outputs and all args.
        for (i, lbl) in asm.goto_labels.iter().enumerate() {
            let g_idx = num_out + num_in + i;
            let llvm_idx = ret_out_count + args.len() + i;
            gcc_to_llvm[g_idx] = llvm_idx;
            name_to_llvm.insert(lbl.clone(), llvm_idx);
        }

        let mut constraints: Vec<String> = ret_constraints;
        constraints.extend(arg_constraints);
        if asm.is_goto {
            for _ in &asm.goto_labels {
                constraints.push("!i".to_owned());
            }
        }
        for clob in &asm.clobbers {
            constraints.push(format!("~{{{clob}}}"));
        }

        let is_basic_asm = asm.outputs.is_empty()
            && asm.inputs.is_empty()
            && asm.clobbers.is_empty()
            && !asm.is_goto
            && asm.goto_labels.is_empty();
        let template = if is_basic_asm {
            raw_template.replace('$', "$$")
        } else {
            translate_gcc_asm_template(raw_template, &gcc_to_llvm, &name_to_llvm)
        };

        let payload = InlineAsmPayload {
            template,
            constraints: constraints.join(","),
            args,
            arg_types,
            arg_elem_types,
            side_effects: asm.is_volatile || asm.outputs.is_empty() || asm.is_goto,
            align_stack: false,
            dialect: AsmDialect::Att,
        };

        let ret_ty = match out_tys.len() {
            0 => SsaTypeTable::VOID,
            1 => out_tys[0],
            _ => self.ml.intern_type(SsaType::Struct {
                name: None,
                fields: out_tys.clone(),
                packed: false,
            }),
        };

        if asm.is_goto {
            let indirect: Vec<BlockIdAlias> = asm
                .goto_labels
                .iter()
                .map(|lbl| self.resolve_label_with_depth(lbl).0)
                .collect();
            let normal = self.new_block("asm.normal");
            self.ensure_open_block();
            let call_bb = self.cur_bb;
            let result = self
                .fb
                .alloc_value(ret_ty, ValueKind::CallBrResult { block: call_bb });
            self.terminate(Term::CallBr {
                asm: payload,
                ret_ty,
                result,
                normal,
                indirect,
            });
            self.switch_to_block(normal);
            self.store_asm_outputs(
                result,
                ret_ty,
                &out_lvs,
                &out_global_regs,
                &out_tys,
                &asm.span,
            );
            return;
        }

        let res = self.emit(ret_ty, Inst::InlineAsm(payload), Some(&asm.span));
        self.store_asm_outputs(res, ret_ty, &out_lvs, &out_global_regs, &out_tys, &asm.span);
    }

    fn convert_asm_output_val(
        &mut self,
        val: ValueId,
        src_ty: SsaTypeId,
        dst_ty: SsaTypeId,
        span: &SourceSpan,
    ) -> ValueId {
        if src_ty == dst_ty {
            return val;
        }
        if src_ty == SsaTypeTable::PTR && self.ml.type_cache.is_int(dst_ty) {
            let as_int = self.emit(
                self.ml.ptr_int_ty,
                Inst::PtrToInt {
                    val,
                    to: self.ml.ptr_int_ty,
                },
                Some(span),
            );
            return if dst_ty != self.ml.ptr_int_ty {
                self.cast_int(as_int, self.ml.ptr_int_ty, dst_ty, false, Some(span))
            } else {
                as_int
            };
        }
        if self.ml.type_cache.is_int(src_ty) && self.ml.type_cache.is_int(dst_ty) {
            return self.cast_int(val, src_ty, dst_ty, false, Some(span));
        }
        if self.ml.type_cache.is_int(src_ty) && dst_ty == SsaTypeTable::PTR {
            let as_ptr_int = if src_ty != self.ml.ptr_int_ty {
                self.cast_int(val, src_ty, self.ml.ptr_int_ty, false, Some(span))
            } else {
                val
            };
            return self.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: as_ptr_int,
                    to: SsaTypeTable::PTR,
                },
                Some(span),
            );
        }
        val
    }

    fn store_asm_outputs(
        &mut self,
        res: ValueId,
        ret_ty: SsaTypeId,
        out_lvs: &[Option<LValue>],
        out_global_regs: &[Option<(String, CTypeId, bool)>],
        out_tys: &[SsaTypeId],
        span: &SourceSpan,
    ) {
        if out_lvs.len() == 1 {
            if let Some(lv) = &out_lvs[0] {
                let dst_ssa_ty = self.ml.lower_value_type(lv.c_ty);
                let store_val = self.convert_asm_output_val(res, out_tys[0], dst_ssa_ty, span);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: lv.ptr,
                        val: store_val,
                        align: lv.align,
                        volatile: lv.is_volatile,
                        atomic: None,
                    },
                    Some(span),
                );
            } else if let Some((reg, g_c_ty, false)) = &out_global_regs[0] {
                let dst_ssa_ty = self.ml.lower_value_type(*g_c_ty);
                let store_val = self.convert_asm_output_val(res, out_tys[0], dst_ssa_ty, span);
                self.lower_global_reg_write(
                    reg,
                    *g_c_ty,
                    RValue {
                        val: store_val,
                        c_ty: *g_c_ty,
                        ssa_ty: dst_ssa_ty,
                    },
                    span,
                );
            }
        } else if out_lvs.len() > 1 {
            for (i, lv_opt) in out_lvs.iter().enumerate() {
                if let Some(lv) = lv_opt {
                    let ev = self.emit(
                        out_tys[i],
                        Inst::ExtractValue {
                            agg: res,
                            agg_ty: ret_ty,
                            indices: vec![i as u32],
                        },
                        Some(span),
                    );
                    let dst_ssa_ty = self.ml.lower_value_type(lv.c_ty);
                    let store_val = self.convert_asm_output_val(ev, out_tys[i], dst_ssa_ty, span);
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: lv.ptr,
                            val: store_val,
                            align: lv.align,
                            volatile: lv.is_volatile,
                            atomic: None,
                        },
                        Some(span),
                    );
                } else if let Some((reg, g_c_ty, false)) = &out_global_regs[i] {
                    let ev = self.emit(
                        out_tys[i],
                        Inst::ExtractValue {
                            agg: res,
                            agg_ty: ret_ty,
                            indices: vec![i as u32],
                        },
                        Some(span),
                    );
                    let dst_ssa_ty = self.ml.lower_value_type(*g_c_ty);
                    let store_val = self.convert_asm_output_val(ev, out_tys[i], dst_ssa_ty, span);
                    self.lower_global_reg_write(
                        reg,
                        *g_c_ty,
                        RValue {
                            val: store_val,
                            c_ty: *g_c_ty,
                            ssa_ty: dst_ssa_ty,
                        },
                        span,
                    );
                }
            }
        }
    }
}

/// Returns `true` when a GCC constraint string describes a pure indirect memory operand
/// (e.g. `"m"`, `"=m"`, `"+m"`, `"=o"`, `"Q"`, `"V"` without register alternatives).
fn is_pure_mem_constraint(constraint: &str) -> bool {
    let mut saw_mem = false;
    let mut saw_other = false;
    let mut chars = constraint.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '=' | '+' | '&' | '%' | '#' | '*' => {}
            '{' => {
                // Register name constraint like `{rax}`.
                saw_other = true;
                for ch in chars.by_ref() {
                    if ch == '}' {
                        break;
                    }
                }
            }
            'm' | 'o' | 'V' | 'Q' => saw_mem = true,
            ',' => {}
            _ => saw_other = true,
        }
    }
    saw_mem && !saw_other
}

/// Returns `true` when a GCC output constraint allows a memory operand (pure memory
/// constraints, mixed register+memory such as `"=rm"`/`"+rm"`/`"=qm"`/`"=&rm"`, or `"=g"`),
/// skipping `=@cc*` flag outputs, `{...}` register names, and 2-char `Y*`/`W*` specs.
fn output_allows_mem_constraint(constraint: &str) -> bool {
    if is_pure_mem_constraint(constraint) {
        return true;
    }
    for alt in constraint.split(',') {
        let trimmed = alt.trim();
        let prefix_len = trimmed
            .bytes()
            .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
            .count();
        let body = &trimmed[prefix_len..];
        if let Some(cc_cond) = body.strip_prefix("@cc")
            && !cc_cond.is_empty()
            && cc_cond.bytes().all(|b| b.is_ascii_alphabetic())
        {
            continue;
        }
        let mut chars = body.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    for inner in chars.by_ref() {
                        if inner == '}' {
                            break;
                        }
                    }
                }
                'Y' | 'W' => {
                    let _ = chars.next();
                }
                'm' | 'o' | 'V' | '<' | '>' | 'g' => return true,
                _ => {}
            }
        }
    }
    false
}

fn apply_local_asm_reg(constraint: &str, reg: Option<&str>) -> String {
    let Some(r) = reg else {
        return constraint.to_owned();
    };
    let trimmed = constraint.trim();
    let prefix_len = trimmed
        .bytes()
        .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
        .count();
    let (prefix, body) = trimmed.split_at(prefix_len);
    if body.is_empty()
        || body.starts_with('{')
        || body.starts_with("@cc")
        || is_pure_mem_constraint(body)
        || parse_tied_constraint_ref(body).is_some()
        || body.chars().all(|c| {
            matches!(
                c,
                'i' | 'I' | 'n' | 'N' | 'e' | 'E' | 's' | 'X' | 'p' | 'K' | 'M' | 'O' | 'J' | 'L'
            )
        })
        || !body
            .chars()
            .any(|c| matches!(c, 'r' | 'q' | 'Q' | 'R' | 'l' | 'g'))
    {
        return constraint.to_owned();
    }
    format!("{prefix}{{{r}}}")
}

/// Translates GCC constraints to LLVM syntax across all targets (`'g'` -> `"imr"`
/// uniformly for inputs and indirect outputs), joins comma-separated multi-alternative
/// constraints with `"|"`, and maps x86_64 fixed register constraints to `{reg}`,
/// while preserving prefix modifiers (`=`, `+`, `&`, `%`, `*`, `#`, `?`, `!`),
/// `{...}` register specs, `=@cc*` flag-output constraints, and 2-char `Y*`/`W*` x86 constraints.
fn translate_asm_constraint(constraint: &str, arch: &str) -> String {
    let is_x86 = arch == "x86_64";
    let is_output_first = {
        let t = constraint.trim_start();
        t.starts_with('=') || t.starts_with('+')
    };
    let mut parts = Vec::new();
    for (idx, alt) in constraint.split(',').enumerate() {
        let mut trimmed = alt.trim();
        if idx > 0 && is_output_first {
            trimmed = trimmed.trim_start_matches(['=', '+']);
        }
        let prefix_len = trimmed
            .bytes()
            .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
            .count();
        let (prefix, body) = trimmed.split_at(prefix_len);
        if is_x86
            && let Some(cc_cond) = body.strip_prefix("@cc")
            && !cc_cond.is_empty()
            && cc_cond.bytes().all(|b| b.is_ascii_alphabetic())
        {
            parts.push(format!("{prefix}{{{body}}}"));
            continue;
        }
        let mut out = String::with_capacity(trimmed.len() + 8);
        out.push_str(prefix);
        let mut chars = body.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    out.push('{');
                    for inner in chars.by_ref() {
                        out.push(inner);
                        if inner == '}' {
                            break;
                        }
                    }
                }
                'Y' | 'W' => {
                    out.push(ch);
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                'g' => out.push_str("imr"),
                'a' if is_x86 => out.push_str("{ax}"),
                'b' if is_x86 => out.push_str("{bx}"),
                'c' if is_x86 => out.push_str("{cx}"),
                'd' if is_x86 => out.push_str("{dx}"),
                'S' if is_x86 => out.push_str("{si}"),
                'D' if is_x86 => out.push_str("{di}"),
                't' if is_x86 => out.push_str("{st}"),
                'u' if is_x86 => out.push_str("{st(1)}"),
                other => out.push(other),
            }
        }
        parts.push(out);
    }
    parts.join("|")
}

/// Parses a pure numeric or `[name]` tied-operand constraint reference.
fn parse_tied_constraint_ref(constraint: &str) -> Option<TiedRef> {
    let s = constraint.trim();
    if let Some(inner) = s.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        if !inner.is_empty() {
            return Some(TiedRef::Name(inner.to_owned()));
        }
    }
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse::<usize>().ok().map(TiedRef::Index);
    }
    None
}

enum TiedRef {
    Index(usize),
    Name(String),
}

/// Translates GCC inline asm template escapes to LLVM inline asm syntax.
///
/// Escapes literal `$` -> `$$`, handles `%%reg` -> `%reg`, `%=` -> `${:uid}`,
/// `%{` / `%}` / `%|` -> literal `{` / `}` / `|`, dialect `{a|b}` -> `$(a$|b$)`,
/// `%[name]` -> `$<idx>`, `%lN` / `%l[name]` -> `${<idx>:l}`,
/// `%<mod>N` / `%<mod>[name]` -> `${<idx>:<mod>}`, and `%N` -> `$<idx>`.
fn translate_gcc_asm_template(
    template: &str,
    gcc_to_llvm: &[usize],
    name_to_llvm: &BTreeMap<String, usize>,
) -> String {
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 16);
    let mut dialect_depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            out.push_str("$$");
            i += 1;
            continue;
        }
        if bytes[i] == b'{' {
            dialect_depth += 1;
            out.push_str("$(");
            i += 1;
            continue;
        }
        if bytes[i] == b'|' && dialect_depth > 0 {
            out.push_str("$|");
            i += 1;
            continue;
        }
        if bytes[i] == b'}' && dialect_depth > 0 {
            dialect_depth -= 1;
            out.push_str("$)");
            i += 1;
            continue;
        }
        if bytes[i] != b'%' || i + 1 >= bytes.len() {
            out.push(bytes[i] as char);
            i += 1;
            continue;
        }
        let next = bytes[i + 1];
        if next == b'%' {
            out.push('%');
            i += 2;
            continue;
        }
        if next == b'=' {
            out.push_str("${:uid}");
            i += 2;
            continue;
        }
        if matches!(next, b'{' | b'}' | b'|') {
            out.push(next as char);
            i += 2;
            continue;
        }
        if next == b'[' {
            if let Some(end) = template[i + 2..].find(']') {
                let name = &template[i + 2..i + 2 + end];
                if let Some(&idx) = name_to_llvm.get(name) {
                    out.push('$');
                    out.push_str(&idx.to_string());
                    i += 2 + end + 1;
                    continue;
                }
            }
            out.push('%');
            i += 1;
            continue;
        }
        if next.is_ascii_digit() {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if let Ok(g_idx) = template[i + 1..j].parse::<usize>() {
                let l_idx = gcc_to_llvm.get(g_idx).copied().unwrap_or(g_idx);
                out.push('$');
                out.push_str(&l_idx.to_string());
                i = j;
                continue;
            }
        }
        // Modifier letter followed by `[name]` or digits (e.g. `%l1`, `%l[lbl]`, `%w0`, `%b0`, `%k0`, `%q0`, `%c0`).
        if next.is_ascii_alphabetic() && i + 2 < bytes.len() {
            let mod_ch = next as char;
            let after = bytes[i + 2];
            if after == b'[' {
                if let Some(end) = template[i + 3..].find(']') {
                    let name = &template[i + 3..i + 3 + end];
                    if let Some(&idx) = name_to_llvm.get(name) {
                        out.push_str(&format!("${{{idx}:{mod_ch}}}"));
                        i += 3 + end + 1;
                        continue;
                    }
                }
            } else if after.is_ascii_digit() {
                let mut j = i + 2;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if let Ok(g_idx) = template[i + 2..j].parse::<usize>() {
                    let l_idx = gcc_to_llvm.get(g_idx).copied().unwrap_or(g_idx);
                    out.push_str(&format!("${{{l_idx}:{mod_ch}}}"));
                    i = j;
                    continue;
                }
            }
        }
        out.push('%');
        i += 1;
    }
    out
}

const MAX_LABEL_SCAN_DEPTH: usize = 256;

fn stmt_has_target_label(stmt: &Stmt) -> bool {
    stmt_has_target_label_depth(stmt, 0)
}

fn stmt_has_target_label_depth(stmt: &Stmt, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match stmt {
        Stmt::Label(..) | Stmt::Case { .. } | Stmt::Default(..) => true,
        Stmt::Compound(items, _) => items
            .iter()
            .any(|it| block_item_has_target_label_depth(it, next)),
        Stmt::Decl(d) => d.declarators.iter().any(|id| {
            id.init
                .as_ref()
                .is_some_and(|i| init_has_target_label_depth(i, next))
        }),
        Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
            expr_has_target_label_depth(e, next)
        }
        Stmt::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            expr_has_target_label_depth(cond, next)
                || stmt_has_target_label_depth(then_branch, next)
                || else_branch
                    .as_deref()
                    .is_some_and(|el| stmt_has_target_label_depth(el, next))
        }
        Stmt::Switch { cond, body, .. }
        | Stmt::While { cond, body, .. }
        | Stmt::DoWhile { body, cond, .. } => {
            expr_has_target_label_depth(cond, next) || stmt_has_target_label_depth(body, next)
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
            ..
        } => {
            let init_has = init.as_deref().is_some_and(|fi| match fi {
                ForInit::Decl(d) => d.declarators.iter().any(|id| {
                    id.init
                        .as_ref()
                        .is_some_and(|i| init_has_target_label_depth(i, next))
                }),
                ForInit::Expr(e) => expr_has_target_label_depth(e, next),
            });
            init_has
                || cond
                    .as_ref()
                    .is_some_and(|c| expr_has_target_label_depth(c, next))
                || step
                    .as_ref()
                    .is_some_and(|s| expr_has_target_label_depth(s, next))
                || stmt_has_target_label_depth(body, next)
        }
        Stmt::Expr(None, _)
        | Stmt::Goto(..)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Return(None, _)
        | Stmt::Asm(_)
        | Stmt::Error(_) => false,
    }
}

fn block_item_has_target_label(item: &BlockItem) -> bool {
    block_item_has_target_label_depth(item, 0)
}

fn block_item_has_target_label_depth(item: &BlockItem, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match item {
        BlockItem::Stmt(s) => stmt_has_target_label_depth(s, next),
        BlockItem::Decl(d) => d.declarators.iter().any(|id| {
            id.init
                .as_ref()
                .is_some_and(|i| init_has_target_label_depth(i, next))
        }),
        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => false,
    }
}

fn init_has_target_label_depth(init: &Initializer, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match init {
        Initializer::Expr(e) => expr_has_target_label_depth(e, next),
        Initializer::List(items, _) => items
            .iter()
            .any(|it| init_has_target_label_depth(&it.init, next)),
    }
}

pub(super) fn expr_has_target_label(expr: &Expr) -> bool {
    expr_has_target_label_depth(expr, 0)
}

fn expr_has_target_label_depth(expr: &Expr, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match &expr.kind {
        ExprKind::StmtExpr(items) => items
            .iter()
            .any(|it| block_item_has_target_label_depth(it, next)),
        ExprKind::Paren(e)
        | ExprKind::Unary(_, e)
        | ExprKind::PostInc(e)
        | ExprKind::PostDec(e)
        | ExprKind::Cast(_, e)
        | ExprKind::VaArg(e, _)
        | ExprKind::Member(e, _)
        | ExprKind::PtrMember(e, _) => expr_has_target_label_depth(e, next),
        ExprKind::Binary(_, a, b)
        | ExprKind::Assign(_, a, b)
        | ExprKind::Comma(a, b)
        | ExprKind::Index(a, b) => {
            expr_has_target_label_depth(a, next) || expr_has_target_label_depth(b, next)
        }
        ExprKind::Conditional {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_has_target_label_depth(cond, next)
                || then_expr
                    .as_deref()
                    .is_some_and(|t| expr_has_target_label_depth(t, next))
                || expr_has_target_label_depth(else_expr, next)
        }
        ExprKind::Call(callee, args) => {
            expr_has_target_label_depth(callee, next)
                || args.iter().any(|a| expr_has_target_label_depth(a, next))
        }
        ExprKind::CompoundLiteral(_, init) => init_has_target_label_depth(init, next),
        ExprKind::Generic {
            controlling,
            assocs,
        } => {
            expr_has_target_label_depth(controlling, next)
                || assocs
                    .iter()
                    .any(|a| expr_has_target_label_depth(&a.expr, next))
        }
        ExprKind::ChooseExpr(cond, a, b) => {
            expr_has_target_label_depth(cond, next)
                || expr_has_target_label_depth(a, next)
                || expr_has_target_label_depth(b, next)
        }
        _ => false,
    }
}
