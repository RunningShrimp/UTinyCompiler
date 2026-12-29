//! Function-level SSA IR v3 lowering for Tier-1 AOT Python functions.

use std::collections::BTreeMap;

use serde_json::Value;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_ir::ssa::{
    BinOp, BlockId, CallingConv, FCmpPred, FpCastOp, FuncBuilder, ICmpPred, Inst, Linkage,
    SsaModuleBuilder, SsaTypeTable, Term, TypeId, UnaryOp, ValueId,
};

use crate::ast_bridge::node_tag;

use super::{
    AotLowerer, ERR_OVERFLOW, ERR_VALUE, ERR_ZERO_DIV, FnDef, ScalarTy, const_i64,
    is_nonneg_numeric_lit, is_nonzero_numeric_lit, is_safe_floor_ceil_lit, is_safe_int_divisor_lit,
};

pub(super) struct FuncEmitCtx<'a, 'b> {
    data: &'a mut utiny_ir::ssa::SsaModuleData,
    lowerer: &'a mut AotLowerer,
    fdef: &'a FnDef<'b>,
    err_out: Option<ValueId>,
    fb: FuncBuilder,
    entry: BlockId,
    body_bb: BlockId,
    cur: BlockId,
    terminated: bool,
    vars: BTreeMap<String, (ValueId, ScalarTy)>,
    loops: Vec<(BlockId, BlockId, bool)>,
    bag: &'a mut DiagnosticBag,
    had_error: bool,
}

impl<'a, 'b> FuncEmitCtx<'a, 'b> {
    pub(super) fn new(
        data: &'a mut utiny_ir::ssa::SsaModuleData,
        lowerer: &'a mut AotLowerer,
        fdef: &'a FnDef<'b>,
        is_fallible: bool,
        bag: &'a mut DiagnosticBag,
    ) -> Self {
        let mut params: Vec<(&str, TypeId)> = fdef
            .params
            .iter()
            .map(|(n, t)| (n.as_str(), t.to_ssa()))
            .collect();
        let (fn_name, linkage) = if is_fallible {
            params.push(("__err_out", SsaTypeTable::PTR));
            (format!("__utiny_py_impl_{}", fdef.name), Linkage::Internal)
        } else {
            let link = data
                .functions
                .get(lowerer.impl_ids[&fdef.name].0)
                .map(|f| f.linkage)
                .unwrap_or(Linkage::Internal);
            (fdef.name.clone(), link)
        };
        let mut tmp_b = SsaModuleBuilder::new("", "");
        let mut fb = tmp_b.begin_function(
            fn_name,
            linkage,
            CallingConv::C,
            params,
            fdef.ret.to_ssa(),
            false,
        );
        let entry = fb.new_block("entry");
        let body_bb = fb.new_block("body");
        fb.set_entry(entry);
        let err_out = if is_fallible {
            Some(fb.param_value(fdef.params.len()))
        } else {
            None
        };
        let mut vars = BTreeMap::new();
        for (i, (pname, pty)) in fdef.params.iter().enumerate() {
            let slot = fb.alloca(entry, pty.to_ssa(), pty.align());
            let pv = fb.param_value(i);
            fb.emit(
                entry,
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: slot,
                    val: pv,
                    align: pty.align(),
                    volatile: false,
                    atomic: None,
                },
            );
            vars.insert(pname.clone(), (slot, *pty));
        }
        Self {
            data,
            lowerer,
            fdef,
            err_out,
            fb,
            entry,
            body_bb,
            cur: body_bb,
            terminated: false,
            vars,
            loops: Vec::new(),
            bag,
            had_error: false,
        }
    }

    pub(super) fn emit_body(mut self) -> Option<utiny_ir::ssa::SsaFunction> {
        let mut iter = self.fdef.body.iter().peekable();
        if let Some(first) = iter.peek() {
            if node_tag(first) == "Expr"
                && first.get("value").is_some_and(|v| {
                    node_tag(v) == "Constant"
                        && v.pointer("/value/_c").and_then(Value::as_str) == Some("str")
                })
            {
                iter.next();
            }
        }
        let body_stmts: Vec<&Value> = iter.collect();
        self.preallocate_locals(&body_stmts);
        for s in body_stmts {
            if self.terminated || self.had_error {
                break;
            }
            self.lower_stmt(s);
        }
        if !self.terminated && !self.had_error {
            let ret = self.default_ret_val(self.fdef.ret);
            self.fb.terminate(self.cur, Term::Ret(ret));
        }
        self.fb.terminate(self.entry, Term::Br(self.body_bb));
        if self.had_error {
            return None;
        }
        let mut tmp_b = SsaModuleBuilder::new("", "");
        tmp_b.finish_function(self.fb);
        let mut built = tmp_b
            .finish()
            .into_data()
            .functions
            .iter()
            .next()
            .unwrap()
            .1
            .clone();
        built.span = Some(self.fdef.span.clone());
        Some(built)
    }

    fn preallocate_locals(&mut self, stmts: &[&Value]) {
        for s in stmts {
            self.prealloc_stmt(s);
        }
    }

    fn prealloc_stmt(&mut self, stmt: &Value) {
        match node_tag(stmt) {
            "AnnAssign" => {
                if let (Some(nm), Some(ann)) = (
                    stmt.get("target")
                        .filter(|t| node_tag(t) == "Name")
                        .and_then(|t| t.get("id"))
                        .and_then(Value::as_str),
                    stmt.get("annotation"),
                ) {
                    if let Some(ty) = ScalarTy::parse_ann(ann).filter(|t| *t != ScalarTy::Void) {
                        self.ensure_var(nm, ty);
                    }
                }
            }
            "Assign" => {
                if let (Some(ts), Some(val)) = (
                    stmt.get("targets").and_then(Value::as_array),
                    stmt.get("value"),
                ) {
                    if ts.len() == 1 && node_tag(&ts[0]) == "Name" {
                        if let Some(nm) = ts[0].get("id").and_then(Value::as_str) {
                            if !self.vars.contains_key(nm) {
                                if let Some(ty) = self.infer_scalar_ty(val) {
                                    if ty != ScalarTy::Void {
                                        self.ensure_var(nm, ty);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "For" => {
                if let Some(nm) = stmt
                    .get("target")
                    .filter(|t| node_tag(t) == "Name")
                    .and_then(|t| t.get("id"))
                    .and_then(Value::as_str)
                {
                    if nm != "_" && !self.vars.contains_key(nm) {
                        self.ensure_var(nm, ScalarTy::Int);
                    }
                }
                for key in ["body", "orelse"] {
                    if let Some(arr) = stmt.get(key).and_then(Value::as_array) {
                        for s in arr {
                            self.prealloc_stmt(s);
                        }
                    }
                }
            }
            "If" | "While" => {
                for key in ["body", "orelse"] {
                    if let Some(arr) = stmt.get(key).and_then(Value::as_array) {
                        for s in arr {
                            self.prealloc_stmt(s);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn ensure_var(&mut self, name: &str, ty: ScalarTy) -> (ValueId, ScalarTy) {
        if let Some(&existing) = self.vars.get(name) {
            return existing;
        }
        let slot = self.fb.alloca(self.entry, ty.to_ssa(), ty.align());
        let zero = self.zero_val(self.entry, ty);
        self.fb.emit(
            self.entry,
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: zero,
                align: ty.align(),
                volatile: false,
                atomic: None,
            },
        );
        self.vars.insert(name.to_owned(), (slot, ty));
        (slot, ty)
    }

    fn fail_aot(&mut self, msg: impl Into<String>) {
        if !self.had_error {
            self.bag.push_boxed(Diagnostic::user_source_with_span(
                "E-PY-AOT-UNSUPPORTED",
                "lower",
                msg.into(),
                self.fdef.span.clone(),
                "restrict AOT functions to typed scalar (`int`, `float`, `bool`, `None`) operations",
            ));
            self.had_error = true;
        }
    }

    fn zero_val(&mut self, bb: BlockId, ty: ScalarTy) -> ValueId {
        match ty {
            ScalarTy::Int => self.fb.emit(
                bb,
                SsaTypeTable::I64,
                Inst::ConstInt {
                    ty: SsaTypeTable::I64,
                    value: 0,
                },
            ),
            ScalarTy::Float => self.fb.emit(
                bb,
                SsaTypeTable::F64,
                Inst::ConstFloat {
                    ty: SsaTypeTable::F64,
                    bits: 0.0_f64.to_bits() as u128,
                },
            ),
            ScalarTy::Bool => self.fb.emit(
                bb,
                SsaTypeTable::I1,
                Inst::ConstInt {
                    ty: SsaTypeTable::I1,
                    value: 0,
                },
            ),
            ScalarTy::Void => self.fb.emit(
                bb,
                SsaTypeTable::I64,
                Inst::ConstInt {
                    ty: SsaTypeTable::I64,
                    value: 0,
                },
            ),
        }
    }

    fn default_ret_val(&mut self, ty: ScalarTy) -> Option<ValueId> {
        if ty == ScalarTy::Void {
            None
        } else {
            Some(self.zero_val(self.cur, ty))
        }
    }

    fn emit_err_return(&mut self, bb: BlockId, code: u128) {
        if let Some(ep) = self.err_out {
            let cv = self.fb.emit(
                bb,
                SsaTypeTable::I32,
                Inst::ConstInt {
                    ty: SsaTypeTable::I32,
                    value: code,
                },
            );
            self.fb.emit(
                bb,
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: ep,
                    val: cv,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
        }
        let ret = if self.fdef.ret == ScalarTy::Void {
            None
        } else {
            Some(self.zero_val(bb, self.fdef.ret))
        };
        self.fb.terminate(bb, Term::Ret(ret));
    }

    fn emit_guard_err(&mut self, cond_is_bad: ValueId, code: u128) {
        let err_bb = self.fb.new_block("err_trap");
        let ok_bb = self.fb.new_block("ok_cont");
        self.fb.terminate(
            self.cur,
            Term::CondBr {
                cond: cond_is_bad,
                then_bb: err_bb,
                else_bb: ok_bb,
            },
        );
        self.emit_err_return(err_bb, code);
        self.cur = ok_bb;
    }

    fn infer_scalar_ty(&self, expr: &Value) -> Option<ScalarTy> {
        match node_tag(expr) {
            "Constant" => match expr.pointer("/value/_c").and_then(Value::as_str)? {
                "int" => Some(ScalarTy::Int),
                "float" => Some(ScalarTy::Float),
                "bool" => Some(ScalarTy::Bool),
                "none" => Some(ScalarTy::Void),
                _ => None,
            },
            "Name" => {
                let id = expr.get("id").and_then(Value::as_str)?;
                self.vars.get(id).map(|(_, t)| *t)
            }
            "UnaryOp" => {
                if expr.get("op").map(node_tag) == Some("Not") {
                    Some(ScalarTy::Bool)
                } else {
                    self.infer_scalar_ty(expr.get("operand")?)
                }
            }
            "BinOp" => {
                let op = expr.get("op").map(node_tag)?;
                let l = self.infer_scalar_ty(expr.get("left")?)?;
                let r = self.infer_scalar_ty(expr.get("right")?)?;
                if op == "Div"
                    || (op == "Pow" && const_i64(expr.get("right")?).is_some_and(|n| n < 0))
                    || l == ScalarTy::Float
                    || r == ScalarTy::Float
                {
                    Some(ScalarTy::Float)
                } else {
                    Some(ScalarTy::Int)
                }
            }
            "Compare" => Some(ScalarTy::Bool),
            "BoolOp" => {
                let vs = expr.get("values").and_then(Value::as_array)?;
                let mut acc = self.infer_scalar_ty(vs.first()?)?;
                for v in vs.iter().skip(1) {
                    acc = promote_pair(acc, self.infer_scalar_ty(v)?);
                }
                Some(acc)
            }
            "IfExp" => {
                let t = self.infer_scalar_ty(expr.get("body")?)?;
                let e = self.infer_scalar_ty(expr.get("orelse")?)?;
                Some(promote_pair(t, e))
            }
            "Call" => {
                let func = expr.get("func")?;
                if node_tag(func) == "Attribute" {
                    if self.is_unshadowed_math()
                        && func.get("value").is_some_and(|b| {
                            node_tag(b) == "Name"
                                && b.get("id").and_then(Value::as_str) == Some("math")
                        })
                    {
                        return match func.get("attr").and_then(Value::as_str)? {
                            "sqrt" | "fabs" | "sin" | "cos" => Some(ScalarTy::Float),
                            "floor" | "ceil" => Some(ScalarTy::Int),
                            _ => None,
                        };
                    }
                    return None;
                }
                let nm = func.get("id")?.as_str()?;
                match nm {
                    "int" => Some(ScalarTy::Int),
                    "float" => Some(ScalarTy::Float),
                    "bool" => Some(ScalarTy::Bool),
                    "abs" => self.infer_scalar_ty(expr.get("args")?.as_array()?.first()?),
                    "pow"
                        if !self.lowerer.fn_sigs.contains_key("pow")
                            && !self.vars.contains_key("pow") =>
                    {
                        let args = expr.get("args")?.as_array()?;
                        if args.len() != 2 {
                            return None;
                        }
                        let l = self.infer_scalar_ty(&args[0])?;
                        let r = self.infer_scalar_ty(&args[1])?;
                        if const_i64(&args[1]).is_some_and(|n| n < 0)
                            || l == ScalarTy::Float
                            || r == ScalarTy::Float
                        {
                            Some(ScalarTy::Float)
                        } else {
                            Some(ScalarTy::Int)
                        }
                    }
                    "min" | "max" => {
                        let args = expr.get("args")?.as_array()?;
                        let mut acc = self.infer_scalar_ty(args.first()?)?;
                        for a in args.iter().skip(1) {
                            acc = promote_pair(acc, self.infer_scalar_ty(a)?);
                        }
                        Some(acc)
                    }
                    other => self.lowerer.fn_sigs.get(other).map(|(_, r)| *r),
                }
            }
            _ => None,
        }
    }

    fn require_int_like(&mut self, val: ValueId, ty: ScalarTy, ctx: &str) -> Option<ValueId> {
        match ty {
            ScalarTy::Int => Some(val),
            ScalarTy::Bool => self.coerce(val, ty, ScalarTy::Int),
            other => {
                self.fail_aot(format!("{ctx} requires `int` operand, got `{other:?}`"));
                None
            }
        }
    }

    fn coerce(&mut self, val: ValueId, from: ScalarTy, to: ScalarTy) -> Option<ValueId> {
        if from == to {
            return Some(val);
        }
        match (from, to) {
            (ScalarTy::Bool, ScalarTy::Int) => Some(self.fb.emit(
                self.cur,
                SsaTypeTable::I64,
                Inst::ZExt {
                    val,
                    to: SsaTypeTable::I64,
                },
            )),
            (ScalarTy::Int, ScalarTy::Float) => Some(self.fb.emit(
                self.cur,
                SsaTypeTable::F64,
                Inst::FpCast {
                    op: FpCastOp::SIToFp,
                    val,
                    to: SsaTypeTable::F64,
                },
            )),
            (ScalarTy::Bool, ScalarTy::Float) => {
                let i = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I64,
                    Inst::ZExt {
                        val,
                        to: SsaTypeTable::I64,
                    },
                );
                Some(self.fb.emit(
                    self.cur,
                    SsaTypeTable::F64,
                    Inst::FpCast {
                        op: FpCastOp::SIToFp,
                        val: i,
                        to: SsaTypeTable::F64,
                    },
                ))
            }
            (ScalarTy::Float, ScalarTy::Int) => Some(self.fb.emit(
                self.cur,
                SsaTypeTable::I64,
                Inst::FpCast {
                    op: FpCastOp::FpToSI,
                    val,
                    to: SsaTypeTable::I64,
                },
            )),
            (ScalarTy::Int, ScalarTy::Bool) => {
                let z = self.zero_val(self.cur, ScalarTy::Int);
                Some(self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: val,
                        rhs: z,
                    },
                ))
            }
            (ScalarTy::Float, ScalarTy::Bool) => {
                let z = self.zero_val(self.cur, ScalarTy::Float);
                Some(self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Une,
                        lhs: val,
                        rhs: z,
                    },
                ))
            }
            _ => {
                self.fail_aot(format!("cannot coerce `{from:?}` to `{to:?}`"));
                None
            }
        }
    }

    fn lower_stmt(&mut self, stmt: &Value) {
        match node_tag(stmt) {
            "Pass" => {}
            "Expr" => {
                if let Some(v) = stmt.get("value") {
                    if !(node_tag(v) == "Constant"
                        && matches!(
                            v.pointer("/value/_c").and_then(Value::as_str),
                            Some("str" | "ellipsis" | "none")
                        ))
                    {
                        let _ = self.lower_expr(v);
                    }
                }
            }
            "AnnAssign" => {
                let Some(t) = stmt.get("target") else {
                    return;
                };
                let Some(nm) = t.get("id").and_then(Value::as_str) else {
                    self.fail_aot("only simple variable annotated assignment is supported");
                    return;
                };
                let Some(ty) = stmt.get("annotation").and_then(ScalarTy::parse_ann) else {
                    self.fail_aot(format!("variable `{nm}` must have scalar annotation"));
                    return;
                };
                if ty == ScalarTy::Void {
                    if let Some(val_node) = stmt.get("value").filter(|v| !v.is_null()) {
                        if let Some((_, vty)) = self.lower_expr(val_node) {
                            if vty != ScalarTy::Void {
                                self.fail_aot(format!(
                                    "cannot assign non-`None` value of type `{vty:?}` to `{nm}: None`"
                                ));
                            }
                        }
                    }
                    return;
                }
                let (slot, slot_ty) = self.ensure_var(nm, ty);
                if let Some(val_node) = stmt.get("value").filter(|v| !v.is_null()) {
                    if let Some((v, vty)) = self.lower_expr(val_node) {
                        if let Some(cv) = self.coerce(v, vty, slot_ty) {
                            self.store_var(slot, cv, slot_ty);
                        }
                    }
                }
            }
            "Assign" => {
                let Some(targets) = stmt.get("targets").and_then(Value::as_array) else {
                    return;
                };
                let Some(val_node) = stmt.get("value") else {
                    return;
                };
                if targets.len() != 1 || node_tag(&targets[0]) != "Name" {
                    self.fail_aot("only single simple variable assignment is supported in AOT");
                    return;
                }
                let nm = targets[0].get("id").and_then(Value::as_str).unwrap_or("_");
                let Some((v, vty)) = self.lower_expr(val_node) else {
                    return;
                };
                if nm == "_" {
                    return;
                }
                if vty == ScalarTy::Void {
                    self.fail_aot("cannot assign `None` to scalar variable in AOT");
                    return;
                }
                let (slot, slot_ty) = self.ensure_var(nm, vty);
                if let Some(cv) = self.coerce(v, vty, slot_ty) {
                    self.store_var(slot, cv, slot_ty);
                }
            }
            "AugAssign" => {
                let Some(t) = stmt.get("target") else {
                    return;
                };
                let Some(nm) = t.get("id").and_then(Value::as_str) else {
                    self.fail_aot("augmented assignment requires simple local name");
                    return;
                };
                let Some(&(slot, lty)) = self.vars.get(nm) else {
                    self.fail_aot(format!("undefined variable `{nm}` in augmented assignment"));
                    return;
                };
                let lhs = self.load_var(slot, lty);
                let Some((rhs, rty)) = stmt.get("value").and_then(|v| self.lower_expr(v)) else {
                    return;
                };
                let op = stmt.get("op").map(node_tag).unwrap_or("");
                if let Some((res, res_ty)) =
                    self.lower_binop_vals(op, (lhs, lty), (rhs, rty), stmt.get("value"))
                {
                    if let Some(cv) = self.coerce(res, res_ty, lty) {
                        self.store_var(slot, cv, lty);
                    }
                }
            }
            "Return" => {
                if self.fdef.ret == ScalarTy::Void {
                    if let Some(val_node) = stmt.get("value").filter(|v| !v.is_null()) {
                        if let Some((_, vty)) = self.lower_expr(val_node) {
                            if vty != ScalarTy::Void {
                                self.fail_aot("non-`None` return value in `-> None` AOT function");
                                return;
                            }
                        } else {
                            return;
                        }
                    }
                    self.fb.terminate(self.cur, Term::Ret(None));
                } else if let Some(val_node) = stmt.get("value").filter(|v| !v.is_null()) {
                    if let Some((v, vty)) = self.lower_expr(val_node) {
                        if let Some(cv) = self.coerce(v, vty, self.fdef.ret) {
                            self.fb.terminate(self.cur, Term::Ret(Some(cv)));
                        }
                    }
                } else {
                    self.fail_aot("missing return value in non-void AOT function");
                    return;
                }
                self.terminated = true;
            }
            "If" => {
                let Some((tv, tty)) = stmt.get("test").and_then(|t| self.lower_expr(t)) else {
                    return;
                };
                let Some(cond) = self.coerce(tv, tty, ScalarTy::Bool) else {
                    return;
                };
                let then_bb = self.fb.new_block("if_then");
                let else_bb = self.fb.new_block("if_else");
                let join_bb = self.fb.new_block("if_join");
                self.fb.terminate(
                    self.cur,
                    Term::CondBr {
                        cond,
                        then_bb,
                        else_bb,
                    },
                );
                let mut any_cont = false;

                self.cur = then_bb;
                self.terminated = false;
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    for s in body {
                        if self.terminated || self.had_error {
                            break;
                        }
                        self.lower_stmt(s);
                    }
                }
                if !self.terminated {
                    self.fb.terminate(self.cur, Term::Br(join_bb));
                    any_cont = true;
                }

                self.cur = else_bb;
                self.terminated = false;
                if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
                    for s in orelse {
                        if self.terminated || self.had_error {
                            break;
                        }
                        self.lower_stmt(s);
                    }
                }
                if !self.terminated {
                    self.fb.terminate(self.cur, Term::Br(join_bb));
                    any_cont = true;
                }

                if any_cont {
                    self.cur = join_bb;
                    self.terminated = false;
                } else {
                    self.fb.terminate(join_bb, Term::Unreachable);
                    self.terminated = true;
                }
            }
            "While" => {
                let cond_bb = self.fb.new_block("while_cond");
                let body_bb = self.fb.new_block("while_body");
                let orelse_bb = self.fb.new_block("while_else");
                let after_bb = self.fb.new_block("while_exit");
                self.fb.terminate(self.cur, Term::Br(cond_bb));

                self.cur = cond_bb;
                self.terminated = false;
                let Some((tv, tty)) = stmt.get("test").and_then(|t| self.lower_expr(t)) else {
                    return;
                };
                let Some(cond) = self.coerce(tv, tty, ScalarTy::Bool) else {
                    return;
                };
                self.fb.terminate(
                    self.cur,
                    Term::CondBr {
                        cond,
                        then_bb: body_bb,
                        else_bb: orelse_bb,
                    },
                );

                self.loops.push((cond_bb, after_bb, false));
                self.cur = body_bb;
                self.terminated = false;
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    for s in body {
                        if self.terminated || self.had_error {
                            break;
                        }
                        self.lower_stmt(s);
                    }
                }
                if !self.terminated {
                    self.fb.terminate(self.cur, Term::Br(cond_bb));
                }
                let saw_break = self.loops.pop().is_some_and(|(_, _, b)| b);

                self.cur = orelse_bb;
                self.terminated = false;
                if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
                    for s in orelse {
                        if self.terminated || self.had_error {
                            break;
                        }
                        self.lower_stmt(s);
                    }
                }
                let mut orelse_cont = false;
                if !self.terminated {
                    self.fb.terminate(self.cur, Term::Br(after_bb));
                    orelse_cont = true;
                }
                if orelse_cont || saw_break {
                    self.cur = after_bb;
                    self.terminated = false;
                } else {
                    self.fb.terminate(after_bb, Term::Unreachable);
                    self.terminated = true;
                }
            }
            "For" => self.lower_for_range(stmt),
            "Break" => {
                let Some(&mut (_, exit_bb, ref mut saw_break)) = self.loops.last_mut() else {
                    self.fail_aot("`break` outside loop");
                    return;
                };
                *saw_break = true;
                self.fb.terminate(self.cur, Term::Br(exit_bb));
                self.terminated = true;
            }
            "Continue" => {
                let Some(&(cont_bb, _, _)) = self.loops.last() else {
                    self.fail_aot("`continue` outside loop");
                    return;
                };
                self.fb.terminate(self.cur, Term::Br(cont_bb));
                self.terminated = true;
            }
            other => {
                self.fail_aot(format!(
                    "statement `{other}` is not supported in Tier-1 AOT"
                ));
            }
        }
    }

    fn lower_for_range(&mut self, stmt: &Value) {
        let Some(target_nm) = stmt
            .get("target")
            .filter(|t| node_tag(t) == "Name")
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
        else {
            self.fail_aot("AOT `for` loop requires a single loop variable name");
            return;
        };
        let Some(iter) = stmt.get("iter") else {
            return;
        };
        if node_tag(iter) != "Call"
            || iter
                .get("func")
                .and_then(|f| f.get("id"))
                .and_then(Value::as_str)
                != Some("range")
        {
            self.fail_aot("AOT `for` loop supports only `range(...)`");
            return;
        }
        let user_slot = if target_nm == "_" {
            None
        } else if let Some(&(slot, slot_ty)) = self.vars.get(target_nm) {
            if slot_ty != ScalarTy::Int {
                self.fail_aot(format!(
                    "loop variable `{target_nm}` conflicts with existing non-int variable type `{slot_ty:?}`"
                ));
                return;
            }
            Some(slot)
        } else {
            Some(self.ensure_var(target_nm, ScalarTy::Int).0)
        };
        let args = iter
            .get("args")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let (start_v, stop_v, step_v, step_node) = match args.len() {
            1 => {
                let z = self.zero_val(self.cur, ScalarTy::Int);
                let Some((sv, st)) = self.lower_expr(&args[0]) else {
                    return;
                };
                let Some(stop) = self.require_int_like(sv, st, "`range()`") else {
                    return;
                };
                let one = self.const_i64_val(1);
                (z, stop, one, None)
            }
            2 => {
                let Some((av, at)) = self.lower_expr(&args[0]) else {
                    return;
                };
                let Some(start) = self.require_int_like(av, at, "`range()`") else {
                    return;
                };
                let Some((bv, bt)) = self.lower_expr(&args[1]) else {
                    return;
                };
                let Some(stop) = self.require_int_like(bv, bt, "`range()`") else {
                    return;
                };
                let one = self.const_i64_val(1);
                (start, stop, one, None)
            }
            3 => {
                let Some((av, at)) = self.lower_expr(&args[0]) else {
                    return;
                };
                let Some(start) = self.require_int_like(av, at, "`range()`") else {
                    return;
                };
                let Some((bv, bt)) = self.lower_expr(&args[1]) else {
                    return;
                };
                let Some(stop) = self.require_int_like(bv, bt, "`range()`") else {
                    return;
                };
                let Some((cv, ct)) = self.lower_expr(&args[2]) else {
                    return;
                };
                let Some(step) = self.require_int_like(cv, ct, "`range()`") else {
                    return;
                };
                (start, stop, step, Some(&args[2]))
            }
            _ => {
                self.fail_aot("`range()` requires 1, 2, or 3 arguments");
                return;
            }
        };

        if let Some(sn) = step_node {
            if !is_nonzero_numeric_lit(sn) {
                let z = self.const_i64_val(0);
                let is_zero = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: step_v,
                        rhs: z,
                    },
                );
                self.emit_guard_err(is_zero, ERR_VALUE);
            }
        }

        // Compute exact unsigned 64-bit remaining iteration count so signed
        // wrap-around and `step == i64::MIN` can never overflow or loop forever.
        let z = self.const_i64_val(0);
        let one = self.const_i64_val(1);
        let step_pos = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Sgt,
                lhs: step_v,
                rhs: z,
            },
        );
        let has_pos = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Slt,
                lhs: start_v,
                rhs: stop_v,
            },
        );
        let has_neg = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Sgt,
                lhs: start_v,
                rhs: stop_v,
            },
        );
        let has_iter = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::Select {
                cond: step_pos,
                then_val: has_pos,
                else_val: has_neg,
            },
        );
        let span_pos = self.emit_ibin(BinOp::Sub, stop_v, start_v);
        let span_neg = self.emit_ibin(BinOp::Sub, start_v, stop_v);
        let span = self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::Select {
                cond: step_pos,
                then_val: span_pos,
                else_val: span_neg,
            },
        );
        let neg_step = self.emit_ibin(BinOp::Sub, z, step_v);
        let abs_step = self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::Select {
                cond: step_pos,
                then_val: step_v,
                else_val: neg_step,
            },
        );
        let span_m1 = self.emit_ibin(BinOp::Sub, span, one);
        let q = self.emit_ibin(BinOp::UDiv, span_m1, abs_step);
        let count = self.emit_ibin(BinOp::Add, q, one);
        let rem_init = self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::Select {
                cond: has_iter,
                then_val: count,
                else_val: z,
            },
        );

        let cur_slot = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let rem_slot = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let step_slot = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        self.store_var(cur_slot, start_v, ScalarTy::Int);
        self.store_var(rem_slot, rem_init, ScalarTy::Int);
        self.store_var(step_slot, step_v, ScalarTy::Int);

        let cond_bb = self.fb.new_block("for_cond");
        let body_bb = self.fb.new_block("for_body");
        let step_bb = self.fb.new_block("for_step");
        let orelse_bb = self.fb.new_block("for_else");
        let after_bb = self.fb.new_block("for_exit");
        self.fb.terminate(self.cur, Term::Br(cond_bb));

        self.cur = cond_bb;
        let rem_v = self.load_var(rem_slot, ScalarTy::Int);
        let z_cond = self.const_i64_val(0);
        let cont_cond = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: rem_v,
                rhs: z_cond,
            },
        );
        self.fb.terminate(
            self.cur,
            Term::CondBr {
                cond: cont_cond,
                then_bb: body_bb,
                else_bb: orelse_bb,
            },
        );

        self.loops.push((step_bb, after_bb, false));
        self.cur = body_bb;
        self.terminated = false;
        if let Some(uslot) = user_slot {
            let cur_i = self.load_var(cur_slot, ScalarTy::Int);
            self.store_var(uslot, cur_i, ScalarTy::Int);
        }
        if let Some(body) = stmt.get("body").and_then(Value::as_array) {
            for s in body {
                if self.terminated || self.had_error {
                    break;
                }
                self.lower_stmt(s);
            }
        }
        if !self.terminated {
            self.fb.terminate(self.cur, Term::Br(step_bb));
        }
        let saw_break = self.loops.pop().is_some_and(|(_, _, b)| b);

        self.cur = step_bb;
        let cur_rem = self.load_var(rem_slot, ScalarTy::Int);
        let c1 = self.const_i64_val(1);
        let next_rem = self.emit_ibin(BinOp::Sub, cur_rem, c1);
        self.store_var(rem_slot, next_rem, ScalarTy::Int);
        let cur_i = self.load_var(cur_slot, ScalarTy::Int);
        let cur_step = self.load_var(step_slot, ScalarTy::Int);
        let next_i = self.emit_ibin(BinOp::Add, cur_i, cur_step);
        self.store_var(cur_slot, next_i, ScalarTy::Int);
        self.fb.terminate(self.cur, Term::Br(cond_bb));

        self.cur = orelse_bb;
        self.terminated = false;
        if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
            for s in orelse {
                if self.terminated || self.had_error {
                    break;
                }
                self.lower_stmt(s);
            }
        }
        let mut orelse_cont = false;
        if !self.terminated {
            self.fb.terminate(self.cur, Term::Br(after_bb));
            orelse_cont = true;
        }
        if orelse_cont || saw_break {
            self.cur = after_bb;
            self.terminated = false;
        } else {
            self.fb.terminate(after_bb, Term::Unreachable);
            self.terminated = true;
        }
    }

    fn lower_expr(&mut self, expr: &Value) -> Option<(ValueId, ScalarTy)> {
        match node_tag(expr) {
            "Constant" => match expr.pointer("/value/_c").and_then(Value::as_str)? {
                "int" => {
                    let s = expr.pointer("/value/v")?.as_str()?;
                    let Ok(val) = s.parse::<i64>() else {
                        self.fail_aot(format!("integer literal `{s}` overflows 64-bit AOT int"));
                        return None;
                    };
                    Some((self.const_i64_val(val), ScalarTy::Int))
                }
                "float" => {
                    let s = expr.pointer("/value/v")?.as_str()?;
                    let Ok(val) = s.parse::<f64>() else {
                        self.fail_aot(format!("invalid float literal `{s}`"));
                        return None;
                    };
                    let v = self.fb.emit(
                        self.cur,
                        SsaTypeTable::F64,
                        Inst::ConstFloat {
                            ty: SsaTypeTable::F64,
                            bits: val.to_bits() as u128,
                        },
                    );
                    Some((v, ScalarTy::Float))
                }
                "bool" => {
                    let b = expr.pointer("/value/v")?.as_bool()?;
                    let v = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ConstInt {
                            ty: SsaTypeTable::I1,
                            value: u128::from(b),
                        },
                    );
                    Some((v, ScalarTy::Bool))
                }
                "none" => {
                    let z = self.zero_val(self.cur, ScalarTy::Int);
                    Some((z, ScalarTy::Void))
                }
                other => {
                    self.fail_aot(format!("constant `{other}` is not supported in AOT"));
                    None
                }
            },
            "Name" => {
                let nm = expr.get("id")?.as_str()?;
                let Some(&(slot, ty)) = self.vars.get(nm) else {
                    self.fail_aot(format!("unsupported or undefined name `{nm}` in AOT"));
                    return None;
                };
                Some((self.load_var(slot, ty), ty))
            }
            "UnaryOp" => {
                let op = expr.get("op").map(node_tag)?;
                if op == "USub" {
                    if let Some(operand) = expr.get("operand") {
                        if node_tag(operand) == "Constant"
                            && operand.pointer("/value/_c").and_then(Value::as_str) == Some("int")
                            && operand.pointer("/value/v").and_then(Value::as_str)
                                == Some("9223372036854775808")
                        {
                            return Some((self.const_i64_val(i64::MIN), ScalarTy::Int));
                        }
                    }
                }
                let (v, ty) = self.lower_expr(expr.get("operand")?)?;
                match op {
                    "Not" => {
                        let b = self.coerce(v, ty, ScalarTy::Bool)?;
                        let one = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::ConstInt {
                                ty: SsaTypeTable::I1,
                                value: 1,
                            },
                        );
                        let res = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::BinOp {
                                op: BinOp::Xor,
                                lhs: b,
                                rhs: one,
                            },
                        );
                        Some((res, ScalarTy::Bool))
                    }
                    "USub" => {
                        if ty == ScalarTy::Float {
                            let res = self.fb.emit(
                                self.cur,
                                SsaTypeTable::F64,
                                Inst::UnaryOp {
                                    op: UnaryOp::FNeg,
                                    operand: v,
                                },
                            );
                            Some((res, ScalarTy::Float))
                        } else {
                            let iv = self.coerce(v, ty, ScalarTy::Int)?;
                            let z = self.const_i64_val(0);
                            let res = self.fb.emit(
                                self.cur,
                                SsaTypeTable::I64,
                                Inst::BinOp {
                                    op: BinOp::Sub,
                                    lhs: z,
                                    rhs: iv,
                                },
                            );
                            Some((res, ScalarTy::Int))
                        }
                    }
                    "UAdd" => {
                        if ty == ScalarTy::Float {
                            Some((v, ScalarTy::Float))
                        } else {
                            Some((self.coerce(v, ty, ScalarTy::Int)?, ScalarTy::Int))
                        }
                    }
                    "Invert" => {
                        let iv = self.require_int_like(v, ty, "bitwise `~`")?;
                        let res = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I64,
                            Inst::UnaryOp {
                                op: UnaryOp::BitNot,
                                operand: iv,
                            },
                        );
                        Some((res, ScalarTy::Int))
                    }
                    _ => {
                        self.fail_aot(format!("unsupported unary op `{op}`"));
                        None
                    }
                }
            }
            "BinOp" => {
                let op = expr.get("op").map(node_tag)?;
                let l = self.lower_expr(expr.get("left")?)?;
                let r_node = expr.get("right")?;
                let r = self.lower_expr(r_node)?;
                self.lower_binop_vals(op, l, r, Some(r_node))
            }
            "BoolOp" => self.lower_boolop(expr),
            "Compare" => self.lower_compare(expr),
            "IfExp" => {
                let (tv, tty) = self.lower_expr(expr.get("test")?)?;
                let cond = self.coerce(tv, tty, ScalarTy::Bool)?;
                let then_ty = self
                    .infer_scalar_ty(expr.get("body")?)
                    .unwrap_or(ScalarTy::Int);
                let else_ty = self
                    .infer_scalar_ty(expr.get("orelse")?)
                    .unwrap_or(ScalarTy::Int);
                let res_ty = promote_pair(then_ty, else_ty);
                let slot = self.fb.alloca(self.entry, res_ty.to_ssa(), res_ty.align());
                let then_bb = self.fb.new_block("tern_then");
                let else_bb = self.fb.new_block("tern_else");
                let join_bb = self.fb.new_block("tern_join");
                self.fb.terminate(
                    self.cur,
                    Term::CondBr {
                        cond,
                        then_bb,
                        else_bb,
                    },
                );
                self.cur = then_bb;
                let (bv, bt) = self.lower_expr(expr.get("body")?)?;
                let bc = self.coerce(bv, bt, res_ty)?;
                self.store_var(slot, bc, res_ty);
                self.fb.terminate(self.cur, Term::Br(join_bb));

                self.cur = else_bb;
                let (ev, et) = self.lower_expr(expr.get("orelse")?)?;
                let ec = self.coerce(ev, et, res_ty)?;
                self.store_var(slot, ec, res_ty);
                self.fb.terminate(self.cur, Term::Br(join_bb));

                self.cur = join_bb;
                Some((self.load_var(slot, res_ty), res_ty))
            }
            "Call" => self.lower_call(expr),
            other => {
                self.fail_aot(format!(
                    "expression `{other}` is not supported in Tier-1 AOT"
                ));
                None
            }
        }
    }

    fn lower_binop_vals(
        &mut self,
        op: &str,
        (lv, lt): (ValueId, ScalarTy),
        (rv, rt): (ValueId, ScalarTy),
        r_node: Option<&Value>,
    ) -> Option<(ValueId, ScalarTy)> {
        if op == "Div" {
            let lf = self.coerce(lv, lt, ScalarTy::Float)?;
            let rf = self.coerce(rv, rt, ScalarTy::Float)?;
            if !r_node.is_some_and(is_nonzero_numeric_lit) {
                let z = self.zero_val(self.cur, ScalarTy::Float);
                let is_z = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Oeq,
                        lhs: rf,
                        rhs: z,
                    },
                );
                self.emit_guard_err(is_z, ERR_ZERO_DIV);
            }
            let q = self.fb.emit(
                self.cur,
                SsaTypeTable::F64,
                Inst::BinOp {
                    op: BinOp::FDiv,
                    lhs: lf,
                    rhs: rf,
                },
            );
            return Some((q, ScalarTy::Float));
        }

        if op == "Pow" {
            let neg_int_lit = r_node.and_then(const_i64).is_some_and(|n| n < 0);
            if lt == ScalarTy::Float || rt == ScalarTy::Float || neg_int_lit {
                let lf = self.coerce(lv, lt, ScalarTy::Float)?;
                let rf = self.coerce(rv, rt, ScalarTy::Float)?;
                if !r_node.is_some_and(|n| const_i64(n).is_some_and(|k| k >= 0)) {
                    let z = self.zero_val(self.cur, ScalarTy::Float);
                    let base_z = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Oeq,
                            lhs: lf,
                            rhs: z,
                        },
                    );
                    let exp_neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: rf,
                            rhs: z,
                        },
                    );
                    let is_bad = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: base_z,
                            rhs: exp_neg,
                        },
                    );
                    self.emit_guard_err(is_bad, ERR_ZERO_DIV);
                }
                let pow_fn = self.lowerer.ensure_pow(self.data);
                let res = self.fb.emit(
                    self.cur,
                    SsaTypeTable::F64,
                    Inst::Call {
                        callee: pow_fn,
                        args: vec![lf, rf],
                    },
                );
                return Some((res, ScalarTy::Float));
            }
            let base = self.coerce(lv, lt, ScalarTy::Int)?;
            let exp = self.coerce(rv, rt, ScalarTy::Int)?;
            if !r_node.is_some_and(|n| const_i64(n).is_some_and(|k| k >= 0)) {
                let z = self.const_i64_val(0);
                let is_neg = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: exp,
                        rhs: z,
                    },
                );
                self.emit_guard_err(is_neg, ERR_VALUE);
            }
            return Some((self.emit_int_pow_loop(base, exp), ScalarTy::Int));
        }

        if matches!(op, "BitAnd" | "BitOr" | "BitXor" | "LShift" | "RShift") {
            let li = self.require_int_like(lv, lt, &format!("operator `{op}`"))?;
            let ri = self.require_int_like(rv, rt, &format!("operator `{op}`"))?;
            return match op {
                "BitAnd" => Some((self.emit_ibin(BinOp::And, li, ri), ScalarTy::Int)),
                "BitOr" => Some((self.emit_ibin(BinOp::Or, li, ri), ScalarTy::Int)),
                "BitXor" => Some((self.emit_ibin(BinOp::Xor, li, ri), ScalarTy::Int)),
                "LShift" | "RShift" => {
                    if !r_node.is_some_and(|n| const_i64(n).is_some_and(|k| k >= 0)) {
                        let z = self.const_i64_val(0);
                        let neg = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Slt,
                                lhs: ri,
                                rhs: z,
                            },
                        );
                        self.emit_guard_err(neg, ERR_VALUE);
                    }
                    let c64 = self.const_i64_val(64);
                    let huge = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Sge,
                            lhs: ri,
                            rhs: c64,
                        },
                    );
                    let c0 = self.const_i64_val(0);
                    let safe_shift = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: huge,
                            then_val: c0,
                            else_val: ri,
                        },
                    );
                    let bin = if op == "LShift" {
                        BinOp::Shl
                    } else {
                        BinOp::AShr
                    };
                    let shifted = self.emit_ibin(bin, li, safe_shift);
                    let ovf_val = if op == "LShift" {
                        c0
                    } else {
                        let neg1 = self.const_i64_val(-1);
                        let neg_lhs = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Slt,
                                lhs: li,
                                rhs: c0,
                            },
                        );
                        self.fb.emit(
                            self.cur,
                            SsaTypeTable::I64,
                            Inst::Select {
                                cond: neg_lhs,
                                then_val: neg1,
                                else_val: c0,
                            },
                        )
                    };
                    let out = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: huge,
                            then_val: ovf_val,
                            else_val: shifted,
                        },
                    );
                    Some((out, ScalarTy::Int))
                }
                _ => unreachable!(),
            };
        }

        if lt == ScalarTy::Float || rt == ScalarTy::Float {
            let lf = self.coerce(lv, lt, ScalarTy::Float)?;
            let rf = self.coerce(rv, rt, ScalarTy::Float)?;
            return match op {
                "Add" => Some((self.emit_fbin(BinOp::FAdd, lf, rf), ScalarTy::Float)),
                "Sub" => Some((self.emit_fbin(BinOp::FSub, lf, rf), ScalarTy::Float)),
                "Mult" => Some((self.emit_fbin(BinOp::FMul, lf, rf), ScalarTy::Float)),
                "FloorDiv" | "Mod" => {
                    if !r_node.is_some_and(is_nonzero_numeric_lit) {
                        let z = self.zero_val(self.cur, ScalarTy::Float);
                        let is_z = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::FCmp {
                                pred: FCmpPred::Oeq,
                                lhs: rf,
                                rhs: z,
                            },
                        );
                        self.emit_guard_err(is_z, ERR_ZERO_DIV);
                    }
                    let rem = self.emit_fbin(BinOp::FRem, lf, rf);
                    let z = self.zero_val(self.cur, ScalarTy::Float);
                    let rem_nz = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::One,
                            lhs: rem,
                            rhs: z,
                        },
                    );
                    let r_neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: rem,
                            rhs: z,
                        },
                    );
                    let rhs_neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: rf,
                            rhs: z,
                        },
                    );
                    let diff_sign = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: r_neg,
                            rhs: rhs_neg,
                        },
                    );
                    let adj = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: rem_nz,
                            rhs: diff_sign,
                        },
                    );
                    let rem_plus = self.emit_fbin(BinOp::FAdd, rem, rf);
                    let py_rem = self.fb.emit(
                        self.cur,
                        SsaTypeTable::F64,
                        Inst::Select {
                            cond: adj,
                            then_val: rem_plus,
                            else_val: rem,
                        },
                    );
                    if op == "Mod" {
                        Some((py_rem, ScalarTy::Float))
                    } else {
                        let diff = self.emit_fbin(BinOp::FSub, lf, py_rem);
                        let q = self.emit_fbin(BinOp::FDiv, diff, rf);
                        Some((q, ScalarTy::Float))
                    }
                }
                _ => {
                    self.fail_aot(format!("unsupported float binop `{op}`"));
                    None
                }
            };
        }

        let li = self.coerce(lv, lt, ScalarTy::Int)?;
        let ri = self.coerce(rv, rt, ScalarTy::Int)?;
        match op {
            "Add" => Some((self.emit_ibin(BinOp::Add, li, ri), ScalarTy::Int)),
            "Sub" => Some((self.emit_ibin(BinOp::Sub, li, ri), ScalarTy::Int)),
            "Mult" => Some((self.emit_ibin(BinOp::Mul, li, ri), ScalarTy::Int)),
            "FloorDiv" | "Mod" => {
                if !r_node.is_some_and(is_safe_int_divisor_lit) {
                    let z = self.const_i64_val(0);
                    let is_z = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: ri,
                            rhs: z,
                        },
                    );
                    self.emit_guard_err(is_z, ERR_ZERO_DIV);

                    let min_v = self.const_i64_val(i64::MIN);
                    let neg1 = self.const_i64_val(-1);
                    let l_min = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: li,
                            rhs: min_v,
                        },
                    );
                    let r_m1 = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: ri,
                            rhs: neg1,
                        },
                    );
                    let is_ovf = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: l_min,
                            rhs: r_m1,
                        },
                    );
                    self.emit_guard_err(is_ovf, ERR_OVERFLOW);
                }
                let q = self.emit_ibin(BinOp::SDiv, li, ri);
                let r = self.emit_ibin(BinOp::SRem, li, ri);
                let z = self.const_i64_val(0);
                let r_nz = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: r,
                        rhs: z,
                    },
                );
                let rx = self.emit_ibin(BinOp::Xor, r, ri);
                let diff_sign = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: rx,
                        rhs: z,
                    },
                );
                let adj = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: r_nz,
                        rhs: diff_sign,
                    },
                );
                if op == "FloorDiv" {
                    let c1 = self.const_i64_val(1);
                    let qm1 = self.emit_ibin(BinOp::Sub, q, c1);
                    let out = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: adj,
                            then_val: qm1,
                            else_val: q,
                        },
                    );
                    Some((out, ScalarTy::Int))
                } else {
                    let rp = self.emit_ibin(BinOp::Add, r, ri);
                    let out = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: adj,
                            then_val: rp,
                            else_val: r,
                        },
                    );
                    Some((out, ScalarTy::Int))
                }
            }
            _ => {
                self.fail_aot(format!("unsupported int binop `{op}`"));
                None
            }
        }
    }

    fn emit_int_pow_loop(&mut self, base_init: ValueId, exp_init: ValueId) -> ValueId {
        let acc_s = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let b_s = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let e_s = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let one = self.const_i64_val(1);
        self.store_var(acc_s, one, ScalarTy::Int);
        self.store_var(b_s, base_init, ScalarTy::Int);
        self.store_var(e_s, exp_init, ScalarTy::Int);

        let cond_bb = self.fb.new_block("pow_cond");
        let body_bb = self.fb.new_block("pow_body");
        let done_bb = self.fb.new_block("pow_done");
        self.fb.terminate(self.cur, Term::Br(cond_bb));

        self.cur = cond_bb;
        let ev = self.load_var(e_s, ScalarTy::Int);
        let z = self.const_i64_val(0);
        let gt0 = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Sgt,
                lhs: ev,
                rhs: z,
            },
        );
        self.fb.terminate(
            self.cur,
            Term::CondBr {
                cond: gt0,
                then_bb: body_bb,
                else_bb: done_bb,
            },
        );

        self.cur = body_bb;
        let e_cur = self.load_var(e_s, ScalarTy::Int);
        let b_cur = self.load_var(b_s, ScalarTy::Int);
        let a_cur = self.load_var(acc_s, ScalarTy::Int);
        let c1 = self.const_i64_val(1);
        let c0 = self.const_i64_val(0);
        let odd_bit = self.emit_ibin(BinOp::And, e_cur, c1);
        let is_odd = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: odd_bit,
                rhs: c0,
            },
        );
        let a_mul = self.emit_ibin(BinOp::Mul, a_cur, b_cur);
        let a_next = self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::Select {
                cond: is_odd,
                then_val: a_mul,
                else_val: a_cur,
            },
        );
        self.store_var(acc_s, a_next, ScalarTy::Int);
        let e_next = self.emit_ibin(BinOp::AShr, e_cur, c1);
        self.store_var(e_s, e_next, ScalarTy::Int);
        let b_next = self.emit_ibin(BinOp::Mul, b_cur, b_cur);
        self.store_var(b_s, b_next, ScalarTy::Int);
        self.fb.terminate(self.cur, Term::Br(cond_bb));

        self.cur = done_bb;
        self.load_var(acc_s, ScalarTy::Int)
    }

    fn lower_boolop(&mut self, expr: &Value) -> Option<(ValueId, ScalarTy)> {
        let is_and = expr.get("op").map(node_tag) == Some("And");
        let vals = expr.get("values").and_then(Value::as_array)?;
        if vals.is_empty() {
            return None;
        }
        let mut res_ty = self.infer_scalar_ty(&vals[0]).unwrap_or(ScalarTy::Bool);
        for v in &vals[1..] {
            if let Some(vt) = self.infer_scalar_ty(v) {
                res_ty = promote_pair(res_ty, vt);
            }
        }
        let res_slot = self.fb.alloca(self.entry, res_ty.to_ssa(), res_ty.align());
        let done_bb = self.fb.new_block("boolop_done");

        let (v0, t0) = self.lower_expr(&vals[0])?;
        let c0 = self.coerce(v0, t0, res_ty)?;
        self.store_var(res_slot, c0, res_ty);

        let mut cur_raw = (v0, t0);
        for rhs in &vals[1..] {
            let bval = self.coerce(cur_raw.0, cur_raw.1, ScalarTy::Bool)?;
            let next_bb = self.fb.new_block("boolop_rhs");
            let (then_bb, else_bb) = if is_and {
                (next_bb, done_bb)
            } else {
                (done_bb, next_bb)
            };
            self.fb.terminate(
                self.cur,
                Term::CondBr {
                    cond: bval,
                    then_bb,
                    else_bb,
                },
            );
            self.cur = next_bb;
            let (rv, rt) = self.lower_expr(rhs)?;
            let rc = self.coerce(rv, rt, res_ty)?;
            self.store_var(res_slot, rc, res_ty);
            cur_raw = (rv, rt);
        }
        self.fb.terminate(self.cur, Term::Br(done_bb));
        self.cur = done_bb;
        Some((self.load_var(res_slot, res_ty), res_ty))
    }

    fn lower_compare(&mut self, expr: &Value) -> Option<(ValueId, ScalarTy)> {
        let ops = expr.get("ops").and_then(Value::as_array)?;
        let comps = expr.get("comparators").and_then(Value::as_array)?;
        let mut lhs = self.lower_expr(expr.get("left")?)?;
        if ops.len() == 1 {
            let rhs = self.lower_expr(&comps[0])?;
            return Some((self.emit_cmp(node_tag(&ops[0]), lhs, rhs)?, ScalarTy::Bool));
        }
        let res_slot = self.fb.alloca(self.entry, SsaTypeTable::I1, 1);
        let f_val = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ConstInt {
                ty: SsaTypeTable::I1,
                value: 0,
            },
        );
        self.store_var(res_slot, f_val, ScalarTy::Bool);
        let done_bb = self.fb.new_block("cmp_done");
        for (i, (op, cnode)) in ops.iter().zip(comps.iter()).enumerate() {
            let rhs = self.lower_expr(cnode)?;
            let ok = self.emit_cmp(node_tag(op), lhs, rhs)?;
            if i + 1 == ops.len() {
                self.store_var(res_slot, ok, ScalarTy::Bool);
                self.fb.terminate(self.cur, Term::Br(done_bb));
            } else {
                let next_bb = self.fb.new_block("cmp_next");
                self.fb.terminate(
                    self.cur,
                    Term::CondBr {
                        cond: ok,
                        then_bb: next_bb,
                        else_bb: done_bb,
                    },
                );
                self.cur = next_bb;
                lhs = rhs;
            }
        }
        self.cur = done_bb;
        Some((self.load_var(res_slot, ScalarTy::Bool), ScalarTy::Bool))
    }

    fn emit_cmp(
        &mut self,
        op: &str,
        (lv, lt): (ValueId, ScalarTy),
        (rv, rt): (ValueId, ScalarTy),
    ) -> Option<ValueId> {
        if lt == ScalarTy::Float || rt == ScalarTy::Float {
            let lf = self.coerce(lv, lt, ScalarTy::Float)?;
            let rf = self.coerce(rv, rt, ScalarTy::Float)?;
            let pred = match op {
                "Eq" => FCmpPred::Oeq,
                "NotEq" => FCmpPred::Une,
                "Lt" => FCmpPred::Olt,
                "LtE" => FCmpPred::Ole,
                "Gt" => FCmpPred::Ogt,
                "GtE" => FCmpPred::Oge,
                _ => {
                    self.fail_aot(format!("unsupported float comparison `{op}`"));
                    return None;
                }
            };
            Some(self.fb.emit(
                self.cur,
                SsaTypeTable::I1,
                Inst::FCmp {
                    pred,
                    lhs: lf,
                    rhs: rf,
                },
            ))
        } else {
            let li = self.coerce(lv, lt, ScalarTy::Int)?;
            let ri = self.coerce(rv, rt, ScalarTy::Int)?;
            let pred = match op {
                "Eq" => ICmpPred::Eq,
                "NotEq" => ICmpPred::Ne,
                "Lt" => ICmpPred::Slt,
                "LtE" => ICmpPred::Sle,
                "Gt" => ICmpPred::Sgt,
                "GtE" => ICmpPred::Sge,
                _ => {
                    self.fail_aot(format!("unsupported int comparison `{op}`"));
                    return None;
                }
            };
            Some(self.fb.emit(
                self.cur,
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred,
                    lhs: li,
                    rhs: ri,
                },
            ))
        }
    }

    fn is_unshadowed_math(&self) -> bool {
        self.fdef.math_imported && !self.vars.contains_key("math")
    }

    fn lower_math_call(&mut self, attr: &str, args: &[Value]) -> Option<(ValueId, ScalarTy)> {
        if args.len() != 1 {
            self.fail_aot(format!("`math.{attr}()` requires exactly 1 argument"));
            return None;
        }
        let (v, ty) = self.lower_expr(&args[0])?;
        match attr {
            "sqrt" => {
                let fv = self.coerce(v, ty, ScalarTy::Float)?;
                if !is_nonneg_numeric_lit(&args[0]) {
                    let z = self.zero_val(self.cur, ScalarTy::Float);
                    let is_neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: fv,
                            rhs: z,
                        },
                    );
                    self.emit_guard_err(is_neg, ERR_VALUE);
                }
                let callee = self.lowerer.ensure_libm_unary(self.data, "sqrt");
                let res = self.fb.emit(
                    self.cur,
                    SsaTypeTable::F64,
                    Inst::Call {
                        callee,
                        args: vec![fv],
                    },
                );
                Some((res, ScalarTy::Float))
            }
            "fabs" | "sin" | "cos" => {
                let fv = self.coerce(v, ty, ScalarTy::Float)?;
                let libm_name = match attr {
                    "fabs" => "fabs",
                    "sin" => "sin",
                    _ => "cos",
                };
                let callee = self.lowerer.ensure_libm_unary(self.data, libm_name);
                let res = self.fb.emit(
                    self.cur,
                    SsaTypeTable::F64,
                    Inst::Call {
                        callee,
                        args: vec![fv],
                    },
                );
                Some((res, ScalarTy::Float))
            }
            "floor" | "ceil" => {
                if matches!(ty, ScalarTy::Int | ScalarTy::Bool) {
                    return Some((self.coerce(v, ty, ScalarTy::Int)?, ScalarTy::Int));
                }
                let fv = self.coerce(v, ty, ScalarTy::Float)?;
                let libm_name = if attr == "floor" { "floor" } else { "ceil" };
                let callee = self.lowerer.ensure_libm_unary(self.data, libm_name);
                let rounded = self.fb.emit(
                    self.cur,
                    SsaTypeTable::F64,
                    Inst::Call {
                        callee,
                        args: vec![fv],
                    },
                );
                if !is_safe_floor_ceil_lit(&args[0]) {
                    let is_nan = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Uno,
                            lhs: rounded,
                            rhs: rounded,
                        },
                    );
                    self.emit_guard_err(is_nan, ERR_VALUE);
                    let min_i64 = self.fb.emit(
                        self.cur,
                        SsaTypeTable::F64,
                        Inst::ConstFloat {
                            ty: SsaTypeTable::F64,
                            bits: (-9223372036854775808.0_f64).to_bits() as u128,
                        },
                    );
                    let max_excl = self.fb.emit(
                        self.cur,
                        SsaTypeTable::F64,
                        Inst::ConstFloat {
                            ty: SsaTypeTable::F64,
                            bits: (9223372036854775808.0_f64).to_bits() as u128,
                        },
                    );
                    let below = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: rounded,
                            rhs: min_i64,
                        },
                    );
                    let above_eq = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Oge,
                            lhs: rounded,
                            rhs: max_excl,
                        },
                    );
                    let out_of_range = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::Or,
                            lhs: below,
                            rhs: above_eq,
                        },
                    );
                    self.emit_guard_err(out_of_range, ERR_OVERFLOW);
                }
                let iv = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I64,
                    Inst::FpCast {
                        op: FpCastOp::FpToSI,
                        val: rounded,
                        to: SsaTypeTable::I64,
                    },
                );
                Some((iv, ScalarTy::Int))
            }
            _ => {
                self.fail_aot(format!("unsupported `math.{attr}` call in AOT"));
                None
            }
        }
    }

    fn lower_call(&mut self, call: &Value) -> Option<(ValueId, ScalarTy)> {
        if call
            .get("keywords")
            .and_then(Value::as_array)
            .is_some_and(|k| !k.is_empty())
        {
            self.fail_aot("keyword arguments are not supported in AOT calls");
            return None;
        }
        let args = call
            .get("args")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let Some(func) = call.get("func") else {
            self.fail_aot("only direct named function calls are supported in AOT");
            return None;
        };
        if node_tag(func) == "Attribute" {
            let is_math_base = self.is_unshadowed_math()
                && func.get("value").is_some_and(|b| {
                    node_tag(b) == "Name" && b.get("id").and_then(Value::as_str) == Some("math")
                });
            if is_math_base {
                if let Some(attr) = func.get("attr").and_then(Value::as_str) {
                    return self.lower_math_call(attr, args);
                }
            }
            self.fail_aot("only direct named function calls are supported in AOT");
            return None;
        }
        let Some(fname) = func
            .get("id")
            .filter(|_| node_tag(func) == "Name")
            .and_then(Value::as_str)
        else {
            self.fail_aot("only direct named function calls are supported in AOT");
            return None;
        };

        match fname {
            "abs" if args.len() == 1 => {
                let (v, ty) = self.lower_expr(&args[0])?;
                if ty == ScalarTy::Float {
                    let z = self.zero_val(self.cur, ScalarTy::Float);
                    let neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::F64,
                        Inst::UnaryOp {
                            op: UnaryOp::FNeg,
                            operand: v,
                        },
                    );
                    let lt = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: v,
                            rhs: z,
                        },
                    );
                    return Some((
                        self.fb.emit(
                            self.cur,
                            SsaTypeTable::F64,
                            Inst::Select {
                                cond: lt,
                                then_val: neg,
                                else_val: v,
                            },
                        ),
                        ScalarTy::Float,
                    ));
                }
                let iv = self.coerce(v, ty, ScalarTy::Int)?;
                let z = self.const_i64_val(0);
                let neg = self.emit_ibin(BinOp::Sub, z, iv);
                let lt = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: iv,
                        rhs: z,
                    },
                );
                return Some((
                    self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: lt,
                            then_val: neg,
                            else_val: iv,
                        },
                    ),
                    ScalarTy::Int,
                ));
            }
            "min" | "max" if args.len() >= 2 => {
                let is_min = fname == "min";
                let mut acc = self.lower_expr(&args[0])?;
                for a in &args[1..] {
                    let nxt = self.lower_expr(a)?;
                    let ty = promote_pair(acc.1, nxt.1);
                    let lv = self.coerce(acc.0, acc.1, ty)?;
                    let rv = self.coerce(nxt.0, nxt.1, ty)?;
                    let cond = if ty == ScalarTy::Float {
                        self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::FCmp {
                                pred: if is_min { FCmpPred::Olt } else { FCmpPred::Ogt },
                                lhs: rv,
                                rhs: lv,
                            },
                        )
                    } else {
                        self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: if is_min { ICmpPred::Slt } else { ICmpPred::Sgt },
                                lhs: rv,
                                rhs: lv,
                            },
                        )
                    };
                    let sel = self.fb.emit(
                        self.cur,
                        ty.to_ssa(),
                        Inst::Select {
                            cond,
                            then_val: rv,
                            else_val: lv,
                        },
                    );
                    acc = (sel, ty);
                }
                return Some(acc);
            }
            "pow"
                if args.len() == 2
                    && !self.lowerer.fn_sigs.contains_key("pow")
                    && !self.vars.contains_key("pow") =>
            {
                let l = self.lower_expr(&args[0])?;
                let r = self.lower_expr(&args[1])?;
                return self.lower_binop_vals("Pow", l, r, Some(&args[1]));
            }
            "int" if args.len() == 1 => {
                let (v, ty) = self.lower_expr(&args[0])?;
                return Some((self.coerce(v, ty, ScalarTy::Int)?, ScalarTy::Int));
            }
            "float" if args.len() == 1 => {
                let (v, ty) = self.lower_expr(&args[0])?;
                return Some((self.coerce(v, ty, ScalarTy::Float)?, ScalarTy::Float));
            }
            "bool" if args.len() == 1 => {
                let (v, ty) = self.lower_expr(&args[0])?;
                return Some((self.coerce(v, ty, ScalarTy::Bool)?, ScalarTy::Bool));
            }
            _ => {}
        }

        let Some((param_tys, ret_ty)) = self.lowerer.fn_sigs.get(fname).cloned() else {
            self.fail_aot(format!("call to unsupported function `{fname}` in AOT"));
            return None;
        };
        if args.len() != param_tys.len() {
            self.fail_aot(format!("arity mismatch calling `{fname}`"));
            return None;
        }
        let mut call_args = Vec::with_capacity(args.len() + 1);
        for (a, pty) in args.iter().zip(param_tys.iter()) {
            let (av, at) = self.lower_expr(a)?;
            call_args.push(self.coerce(av, at, *pty)?);
        }
        let callee = self.lowerer.impl_ids[fname];
        let callee_fallible = self.lowerer.fallible.contains(fname);
        if callee_fallible {
            let sub_err = self.fb.alloca(self.entry, SsaTypeTable::I32, 4);
            let z32 = self.fb.emit(
                self.cur,
                SsaTypeTable::I32,
                Inst::ConstInt {
                    ty: SsaTypeTable::I32,
                    value: 0,
                },
            );
            self.fb.emit(
                self.cur,
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: sub_err,
                    val: z32,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            call_args.push(sub_err);
            let res = self.fb.emit(
                self.cur,
                ret_ty.to_ssa(),
                Inst::Call {
                    callee,
                    args: call_args,
                },
            );
            let code = self.fb.emit(
                self.cur,
                SsaTypeTable::I32,
                Inst::Load {
                    ptr: sub_err,
                    ty: SsaTypeTable::I32,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let has_err = self.fb.emit(
                self.cur,
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: code,
                    rhs: z32,
                },
            );
            let prop_bb = self.fb.new_block("prop_err");
            let ok_bb = self.fb.new_block("call_ok");
            self.fb.terminate(
                self.cur,
                Term::CondBr {
                    cond: has_err,
                    then_bb: prop_bb,
                    else_bb: ok_bb,
                },
            );
            if let Some(ep) = self.err_out {
                self.fb.emit(
                    prop_bb,
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: ep,
                        val: code,
                        align: 4,
                        volatile: false,
                        atomic: None,
                    },
                );
            }
            let dret = if self.fdef.ret == ScalarTy::Void {
                None
            } else {
                Some(self.zero_val(prop_bb, self.fdef.ret))
            };
            self.fb.terminate(prop_bb, Term::Ret(dret));
            self.cur = ok_bb;
            Some((res, ret_ty))
        } else {
            let res = self.fb.emit(
                self.cur,
                ret_ty.to_ssa(),
                Inst::Call {
                    callee,
                    args: call_args,
                },
            );
            Some((res, ret_ty))
        }
    }

    fn emit_ibin(&mut self, op: BinOp, lhs: ValueId, rhs: ValueId) -> ValueId {
        self.fb
            .emit(self.cur, SsaTypeTable::I64, Inst::BinOp { op, lhs, rhs })
    }

    fn emit_fbin(&mut self, op: BinOp, lhs: ValueId, rhs: ValueId) -> ValueId {
        self.fb
            .emit(self.cur, SsaTypeTable::F64, Inst::BinOp { op, lhs, rhs })
    }

    fn const_i64_val(&mut self, v: i64) -> ValueId {
        self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::ConstInt {
                ty: SsaTypeTable::I64,
                value: v as u64 as u128,
            },
        )
    }

    fn store_var(&mut self, slot: ValueId, val: ValueId, ty: ScalarTy) {
        self.fb.emit(
            self.cur,
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val,
                align: ty.align(),
                volatile: false,
                atomic: None,
            },
        );
    }

    fn load_var(&mut self, slot: ValueId, ty: ScalarTy) -> ValueId {
        self.fb.emit(
            self.cur,
            ty.to_ssa(),
            Inst::Load {
                ptr: slot,
                ty: ty.to_ssa(),
                align: ty.align(),
                volatile: false,
                atomic: None,
            },
        )
    }
}

fn promote_pair(a: ScalarTy, b: ScalarTy) -> ScalarTy {
    if a == ScalarTy::Float || b == ScalarTy::Float {
        ScalarTy::Float
    } else if a == ScalarTy::Int || b == ScalarTy::Int {
        ScalarTy::Int
    } else {
        a
    }
}
