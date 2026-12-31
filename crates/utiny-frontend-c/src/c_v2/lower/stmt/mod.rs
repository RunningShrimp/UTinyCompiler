//! Statement lowering, cleanup scopes, local declarations, and submodules for labels, init, and inline asm.

mod inline_asm;
mod labels;
mod local_init;

pub(super) use labels::expr_has_target_label;

use std::collections::{BTreeMap, BTreeSet};

use crate::c_v2::span::CSpan;
use utiny_ir::ssa::{
    GlobalData, GlobalInit, ICmpPred, Inst, Linkage, SsaTypeTable, SymbolRef, Term, TrapCode,
    ValueId,
};

use crate::c_v2::sema::{SymbolId, SymbolKind, SymbolStorage};
use crate::c_v2::types::{CTypeArena, CTypeKind};
use crate::c_v2::{BlockItem, Declaration, ForInit, Stmt};

use labels::{block_item_has_target_label, stmt_has_target_label};

use super::{
    CleanupScope, FuncLower, LocalVar, LoopTargets, SwitchCtx, TypedefVlaInfo, mask_to_bits,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    fn emit_cleanup_call(&mut self, var_ptr: ValueId, fn_name: &str, span: Option<&CSpan>) {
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

    pub(super) fn emit_stack_save_into(&mut self, slot: ValueId, span: Option<&CSpan>) {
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

    pub(super) fn emit_stack_restore(&mut self, slot: ValueId, span: Option<&CSpan>) {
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

    pub(super) fn emit_cleanup_scope(&mut self, scope: &CleanupScope, span: Option<&CSpan>) {
        // Execute `__attribute__((cleanup))` callbacks FIRST in LIFO order, then restore VLAs LIFO.
        for (ptr, fn_name) in scope.items.iter().rev() {
            self.emit_cleanup_call(*ptr, fn_name, span);
        }
        for &slot in scope.vla_save_slots.iter().rev() {
            self.emit_stack_restore(slot, span);
        }
    }

    fn emit_all_cleanups(&mut self, span: Option<&CSpan>) {
        let scopes = self.cleanup_stack.clone();
        for scope in scopes.iter().rev() {
            self.emit_cleanup_scope(scope, span);
        }
    }

    fn emit_cleanups_down_to(&mut self, target_depth: usize, span: Option<&CSpan>) {
        if self.cleanup_stack.len() <= target_depth {
            return;
        }
        let scopes: Vec<CleanupScope> = self.cleanup_stack[target_depth..].to_vec();
        for scope in scopes.iter().rev() {
            self.emit_cleanup_scope(scope, span);
        }
    }

    fn emit_cleanups_for_break(&mut self, span: Option<&CSpan>) {
        let scopes = self.cleanup_stack.clone();
        for scope in scopes.iter().rev() {
            self.emit_cleanup_scope(scope, span);
            if scope.is_loop || scope.is_switch {
                break;
            }
        }
    }

    fn emit_cleanups_for_continue(&mut self, span: Option<&CSpan>) {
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
            span: Some(self.ml.unit.files.to_source_span(init_decl.span)),
        });
        self.ml.global_types.insert(gid, ssa_ty);
        self.ml.sym_globals.insert(sym_id, gid);
        if sym.is_used {
            self.ml.mb.mark_used(SymbolRef::Global(gid));
        }
        if let Some(init) = &init_decl.init {
            let label_tags = self.collect_static_init_label_tags(init);
            self.ml.active_label_tags = if label_tags.is_empty() {
                None
            } else {
                Some(label_tags)
            };
            let (eff_ty, ginit) = self.ml.lower_global_init(sym.ty, ssa_ty, init);
            self.ml.active_label_tags = None;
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
}
