//! The unevaluated pointer operand: it is never lowered, so the checks the
//! lowering would make are made here — every identifier must be declared and
//! counts as a use (clang reports no unused variable for it), and the value
//! must be a pointer or a null pointer constant.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(in crate::c11::body) fn check_object_size_operand(&mut self, expr: &Expr) -> C11Result<()> {
        if let Some(ty) = self.operand_ty(expr) {
            let null_pointer_constant = expr.const_int_value(self.env) == Some(0);
            if !is_pointer_like(&ty) && !null_pointer_constant {
                let name = self.env.display_name(&ty);
                return Err(c11_error(
                    self.file,
                    expr.span(),
                    "E-TYPE-ASSIGN",
                    "type_check",
                    format!(
                        "incompatible types: cannot convert {name} to const void * (the pointer argument of `__builtin_object_size`)"
                    ),
                ));
            }
        }
        self.visit_object_size_operand(expr)
    }

    fn visit_object_size_operand(&mut self, expr: &Expr) -> C11Result<()> {
        let children: Vec<&Expr> = match expr {
            Expr::Var(name, span) => {
                if let Some(local) = self.find_local_mut(name) {
                    local.read_count += 1;
                } else if self.operand_ty(expr).is_none()
                    && !self.visible.contains_key(name.as_str())
                {
                    let mut err = c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-DECLARATION",
                        "type_check",
                        format!("unknown identifier {name}"),
                    );
                    err.anchor = Some(format!("fn:{}/ident:{name}", self.function));
                    self.attach_ident_typo_help(name, &mut err);
                    return Err(err);
                }
                Vec::new()
            }
            Expr::Unary(_, a, _)
            | Expr::Cast(_, a, _)
            | Expr::AddrOf(a, _)
            | Expr::Deref(a, _)
            | Expr::SizeofValue(a, _)
            | Expr::AlignofValue(a, _)
            | Expr::PostIncDec(a, _, _)
            | Expr::Field(a, _, _)
            | Expr::Arrow(a, _, _) => vec![a.as_ref()],
            Expr::Index(a, b, _)
            | Expr::Binary(_, a, b, _)
            | Expr::Comma(a, b, _)
            | Expr::CondOmitted(a, b, _) => vec![a.as_ref(), b.as_ref()],
            Expr::Assign(a, _, b, _) => vec![a.as_ref(), b.as_ref()],
            Expr::Ternary(a, b, c, _) => vec![a.as_ref(), b.as_ref(), c.as_ref()],
            Expr::Call(callee, args, _) => std::iter::once(callee.as_ref())
                .chain(args.iter())
                .collect(),
            Expr::Generic { ctrl, assocs, .. } => std::iter::once(ctrl.as_ref())
                .chain(assocs.iter().map(|(_, e)| e))
                .collect(),
            Expr::CompoundLiteral(_, item, _) => return self.visit_object_size_init(item),
            _ => Vec::new(),
        };
        children
            .into_iter()
            .try_for_each(|child| self.visit_object_size_operand(child))
    }

    fn visit_object_size_init(&mut self, item: &InitItem) -> C11Result<()> {
        match item {
            InitItem::Expr(e) => self.visit_object_size_operand(e),
            InitItem::List(items, _) => items
                .iter()
                .try_for_each(|(_, item)| self.visit_object_size_init(item)),
        }
    }
}

/// Types that are (or decay to) a pointer: what the builtin accepts.
fn is_pointer_like(ty: &C11Type) -> bool {
    matches!(
        ty,
        C11Type::Pointer { .. }
            | C11Type::FuncPtr { .. }
            | C11Type::Nullptr
            | C11Type::Array(..)
            | C11Type::IncompleteArray(_)
            | C11Type::Vla(_)
            | C11Type::Error
    )
}
