use super::*;

impl<'a> Sema<'a> {
    pub(super) fn eval_const_inner(
        &mut self,
        expr: &Expr,
        locals: &BTreeMap<String, ConstVal>,
        steps: &mut usize,
        _scratch: &mut BTreeMap<String, ConstVal>,
    ) -> Option<ConstVal> {
        if *steps == 0 {
            return None;
        }
        *steps -= 1;

        match &expr.kind {
            ExprKind::IntLit { value, suffix } => {
                if matches!(suffix, IntSuffix::U | IntSuffix::UL | IntSuffix::ULL) {
                    Some(ConstVal::UInt(*value as u64))
                } else {
                    Some(ConstVal::Int(*value as i64))
                }
            }
            ExprKind::FloatLit { value, .. } => Some(ConstVal::Float(*value)),
            ExprKind::BoolLit(b) => Some(ConstVal::Bool(*b)),
            ExprKind::CharLit(c) => Some(ConstVal::Int(i64::from(*c))),
            ExprKind::Ident(qn) => {
                if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                    let nm = &qn.segments[0].name;
                    if let Some(TemplateArgVal::Int(v)) = self.current_tsubst.get(nm) {
                        return Some(ConstVal::Int(*v));
                    }
                    if let Some(cv) = locals.get(nm) {
                        return Some(cv.clone());
                    }
                }
                if let Some(cv) = self.fold_var_template(qn, locals, steps) {
                    return Some(cv);
                }
                // Static class member constant e.g. `Recur<N - 1>::value` or
                // `std::numeric_limits<int>::max`.
                if qn.segments.len() >= 2 {
                    let member_name = qn.segments.last()?.name.clone();
                    let owner_qn = QualifiedName {
                        global: qn.global,
                        segments: qn.segments[..qn.segments.len() - 1].to_vec(),
                        span: qn.span.clone(),
                    };
                    let owner_ty = self.resolve_named_type(&owner_qn);
                    if let CppType::Class(cname) = owner_ty {
                        if let Some(cv) = self.static_class_consts.get(&(cname, member_name)) {
                            return Some(cv.clone());
                        }
                    }
                }
                for cand in self.candidate_qualified_names(qn) {
                    if let Some((_, val)) = self.enum_consts.get(&cand) {
                        return Some(ConstVal::Int(*val));
                    }
                    if let Some(gv) = self.global_vars.get(&cand).cloned() {
                        if let Some(ref cv) = gv.const_val {
                            return Some(cv.clone());
                        }
                        // Lazy re-fold: collect-time folding may have failed on
                        // packs; instantiation-time tsubst may be ready now.
                        if gv.is_constexpr {
                            if let Some(crate::ast::VarInit::Assign(ref ie)) = gv.raw_init {
                                if let Some(cv) =
                                    self.eval_const_inner(ie, locals, steps, &mut BTreeMap::new())
                                {
                                    return Some(cv);
                                }
                            }
                        }
                    }
                }
                None
            }
            ExprKind::Unary { op, expr: inner } => {
                let v = self.eval_const_inner(inner, locals, steps, &mut BTreeMap::new())?;
                match op {
                    UnaryOp::Neg => match v {
                        ConstVal::Int(n) => Some(ConstVal::Int(n.wrapping_neg())),
                        ConstVal::Float(f) => Some(ConstVal::Float(-f)),
                        ConstVal::UInt(u) => Some(ConstVal::UInt(u.wrapping_neg())),
                        ConstVal::Bool(b) => Some(ConstVal::Int(-i64::from(b))),
                    },
                    UnaryOp::Pos => Some(v),
                    UnaryOp::LogNot => Some(ConstVal::Bool(!v.as_bool())),
                    UnaryOp::BitNot => Some(ConstVal::Int(!v.as_i64()?)),
                    _ => None,
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let lv = self.eval_const_inner(lhs, locals, steps, &mut BTreeMap::new())?;
                if *op == BinOp::LogAnd {
                    if !lv.as_bool() {
                        return Some(ConstVal::Bool(false));
                    }
                    let rv = self.eval_const_inner(rhs, locals, steps, &mut BTreeMap::new())?;
                    return Some(ConstVal::Bool(rv.as_bool()));
                }
                if *op == BinOp::LogOr {
                    if lv.as_bool() {
                        return Some(ConstVal::Bool(true));
                    }
                    let rv = self.eval_const_inner(rhs, locals, steps, &mut BTreeMap::new())?;
                    return Some(ConstVal::Bool(rv.as_bool()));
                }
                let rv = self.eval_const_inner(rhs, locals, steps, &mut BTreeMap::new())?;
                if matches!(lv, ConstVal::Float(_)) || matches!(rv, ConstVal::Float(_)) {
                    let a = match lv {
                        ConstVal::Float(f) => f,
                        ConstVal::Int(i) => i as f64,
                        ConstVal::UInt(u) => u as f64,
                        ConstVal::Bool(b) => {
                            if b {
                                1.0
                            } else {
                                0.0
                            }
                        }
                    };
                    let b = match rv {
                        ConstVal::Float(f) => f,
                        ConstVal::Int(i) => i as f64,
                        ConstVal::UInt(u) => u as f64,
                        ConstVal::Bool(b) => {
                            if b {
                                1.0
                            } else {
                                0.0
                            }
                        }
                    };
                    return match op {
                        BinOp::Add => Some(ConstVal::Float(a + b)),
                        BinOp::Sub => Some(ConstVal::Float(a - b)),
                        BinOp::Mul => Some(ConstVal::Float(a * b)),
                        BinOp::Div => Some(ConstVal::Float(a / b)),
                        BinOp::Eq => Some(ConstVal::Bool(a == b)),
                        BinOp::Ne => Some(ConstVal::Bool(a != b)),
                        BinOp::Lt => Some(ConstVal::Bool(a < b)),
                        BinOp::Le => Some(ConstVal::Bool(a <= b)),
                        BinOp::Gt => Some(ConstVal::Bool(a > b)),
                        BinOp::Ge => Some(ConstVal::Bool(a >= b)),
                        _ => None,
                    };
                }
                let a = lv.as_i64()?;
                let b = rv.as_i64()?;
                match op {
                    BinOp::Add => Some(ConstVal::Int(a.wrapping_add(b))),
                    BinOp::Sub => Some(ConstVal::Int(a.wrapping_sub(b))),
                    BinOp::Mul => Some(ConstVal::Int(a.wrapping_mul(b))),
                    BinOp::Div => (b != 0).then(|| ConstVal::Int(a.wrapping_div(b))),
                    BinOp::Mod => (b != 0).then(|| ConstVal::Int(a.wrapping_rem(b))),
                    BinOp::Shl => Some(ConstVal::Int(a.wrapping_shl(b as u32))),
                    BinOp::Shr => Some(ConstVal::Int(a.wrapping_shr(b as u32))),
                    BinOp::BitAnd => Some(ConstVal::Int(a & b)),
                    BinOp::BitOr => Some(ConstVal::Int(a | b)),
                    BinOp::BitXor => Some(ConstVal::Int(a ^ b)),
                    BinOp::Eq => Some(ConstVal::Bool(a == b)),
                    BinOp::Ne => Some(ConstVal::Bool(a != b)),
                    BinOp::Lt => Some(ConstVal::Bool(a < b)),
                    BinOp::Le => Some(ConstVal::Bool(a <= b)),
                    BinOp::Gt => Some(ConstVal::Bool(a > b)),
                    BinOp::Ge => Some(ConstVal::Bool(a >= b)),
                    _ => None,
                }
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let cv = self.eval_const_inner(cond, locals, steps, &mut BTreeMap::new())?;
                if cv.as_bool() {
                    self.eval_const_inner(then_expr, locals, steps, &mut BTreeMap::new())
                } else {
                    self.eval_const_inner(else_expr, locals, steps, &mut BTreeMap::new())
                }
            }
            ExprKind::Cast {
                target,
                expr: inner,
                ..
            } => {
                let v = self.eval_const_inner(inner, locals, steps, &mut BTreeMap::new())?;
                let tty = self.resolve_type(target);
                match tty {
                    CppType::Bool => Some(ConstVal::Bool(v.as_bool())),
                    CppType::Double | CppType::Float => {
                        let f = match v {
                            ConstVal::Float(f) => f,
                            ConstVal::Int(i) => i as f64,
                            ConstVal::UInt(u) => u as f64,
                            ConstVal::Bool(b) => {
                                if b {
                                    1.0
                                } else {
                                    0.0
                                }
                            }
                        };
                        Some(ConstVal::Float(f))
                    }
                    _ if tty.is_unsigned_int() => Some(ConstVal::UInt(v.as_i64()? as u64)),
                    _ if tty.is_int() => Some(ConstVal::Int(v.as_i64()?)),
                    _ => Some(v),
                }
            }
            ExprKind::SizeofType(te) => {
                let ty = self.resolve_type(te);
                Some(ConstVal::UInt(self.approx_sizeof(&ty)))
            }
            ExprKind::SizeofExpr(inner) => {
                // `sizeof...(T)` erases to the first pack element downstream;
                // fold via the substituted type when tsubst carries it.
                let ExprKind::Ident(qn) = &inner.kind else {
                    return None;
                };
                if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                    let nm = &qn.segments[0].name;
                    if let Some(TemplateArgVal::Type(t)) = self.current_tsubst.get(nm) {
                        return Some(ConstVal::UInt(self.approx_sizeof(t)));
                    }
                }
                None
            }
            ExprKind::Call { callee, args } => {
                // Constexpr function call evaluation
                let ExprKind::Ident(qn) = &callee.kind else {
                    return None;
                };
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.eval_const_inner(
                        a,
                        locals,
                        steps,
                        &mut BTreeMap::new(),
                    )?);
                }
                for cand in self.candidate_qualified_names(qn) {
                    let Some(overloads) = self.free_funcs.get(&cand).cloned() else {
                        continue;
                    };
                    for ov in &overloads {
                        if ov.is_constexpr && ov.params.len() == eval_args.len() {
                            if let Some(ref fd) = ov.body_ast {
                                if let FuncBody::Block(ref stmts) = fd.body {
                                    let mut fn_env = BTreeMap::new();
                                    for (k, v) in &self.current_tsubst {
                                        if let TemplateArgVal::Int(n) = v {
                                            fn_env.entry(k.clone()).or_insert(ConstVal::Int(*n));
                                        }
                                    }
                                    for (pname_opt, val) in ov.param_names.iter().zip(eval_args) {
                                        if let Some(pn) = pname_opt {
                                            fn_env.insert(pn.clone(), val);
                                        }
                                    }
                                    return self.eval_const_block(stmts, &mut fn_env, steps);
                                }
                            }
                        }
                    }
                }
                if let Some(cv) = self.fold_var_template(qn, locals, steps) {
                    return Some(cv);
                }
                None
            }
            _ => None,
        }
    }
}
