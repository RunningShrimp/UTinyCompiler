use super::*;

// ============================================================================
// STL member calls
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn field_of(&mut self, e: CheckedExpr, field: &str, span: &Span) -> CheckedExpr {
        if let CppType::Class(cn) = e.ty.strip_ref() {
            if let Some((owner, fi, path)) = self.s.find_field_in_class(cn, field) {
                let fty = fi.ty.clone();
                let fidx = fi.field_idx;
                let base_path: Vec<usize> = path.clone();
                return CheckedExpr {
                    kind: CheckedExprKind::FieldAccess {
                        base: Box::new(e),
                        is_arrow: false,
                        owner_class: owner,
                        field_idx: fidx,
                        base_path,
                    },
                    ty: fty,
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
        }
        self.error_expr(span)
    }
}

// ============================================================================
// Operator overloading
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn try_operator_method(
        &mut self,
        recv: CheckedExpr,
        op: OpKindRef,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let CppType::Class(cname) = recv.ty.strip_ref().clone() else {
            return None;
        };
        let ok = match op {
            OpKindRef::Deref => super::super::ast::OpKind::Deref,
            OpKindRef::Inc => super::super::ast::OpKind::Inc,
            OpKindRef::Dec => super::super::ast::OpKind::Dec,
            OpKindRef::Call => super::super::ast::OpKind::Call,
        };
        let ci = self.s.classes.get(&cname)?;
        let found: Vec<MethodInfo> = ci
            .methods
            .iter()
            .filter(|m| m.op_kind == Some(ok))
            .cloned()
            .collect();
        if found.is_empty() {
            return None;
        }
        let mname = match op {
            OpKindRef::Deref => "operator*",
            OpKindRef::Inc => "operator++",
            OpKindRef::Dec => "operator--",
            OpKindRef::Call => "operator()",
        };
        Some(self.resolve_method_overload(recv, &cname, mname, found, args, span))
    }

    pub(crate) fn try_operator_binary(
        &mut self,
        op: BinOp,
        l: CheckedExpr,
        r: CheckedExpr,
        span: &Span,
    ) -> Option<CheckedExpr> {
        // Member operator on l (e.g. a + b, a == b, a << b)
        if let CppType::Class(cname) = l.ty.strip_ref().clone() {
            let ok = binop_opkind(op);
            let ci = self.s.classes.get(&cname)?;
            let found: Vec<MethodInfo> = ci
                .methods
                .iter()
                .filter(|m| m.op_kind == Some(ok))
                .cloned()
                .collect();
            if !found.is_empty() {
                let mname = format!("operator{}", binop_symbol(op));
                return Some(self.resolve_method_overload(l, &cname, &mname, found, vec![r], span));
            }
        }
        None
    }
}

pub(super) fn binop_symbol(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::BitAnd => "&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        _ => "?",
    }
}

pub(super) fn binop_opkind(op: BinOp) -> super::super::ast::OpKind {
    match op {
        BinOp::Add => super::super::ast::OpKind::Add,
        BinOp::Sub => super::super::ast::OpKind::Sub,
        BinOp::Mul => super::super::ast::OpKind::Mul,
        BinOp::Div => super::super::ast::OpKind::Div,
        BinOp::Mod => super::super::ast::OpKind::Mod,
        BinOp::Eq => super::super::ast::OpKind::Eq,
        BinOp::Ne => super::super::ast::OpKind::Ne,
        BinOp::Lt => super::super::ast::OpKind::Lt,
        BinOp::Le => super::super::ast::OpKind::Le,
        BinOp::Gt => super::super::ast::OpKind::Gt,
        BinOp::Ge => super::super::ast::OpKind::Ge,
        BinOp::Shl => super::super::ast::OpKind::Shl,
        BinOp::Shr => super::super::ast::OpKind::Shr,
        _ => super::super::ast::OpKind::Add,
    }
}
