use super::*;

mod assign;
mod builtins;
mod calls;
mod chan;
mod clear;
mod decl;
mod incdec;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_named_statement(&mut self) -> Go1Result<()> {
        let first = self.cursor.expect_identifier()?;
        if first.text == "close" && self.cursor.consume("(") {
            return self.parse_close_stmt(first);
        }
        if first.text == "clear" && self.cursor.consume("(") {
            return self.parse_clear_stmt(first);
        }
        if first.text == "panic" && self.cursor.consume("(") {
            return self.parse_panic_stmt(first);
        }
        if first.text == "copy" && self.cursor.consume("(") {
            return self.parse_copy_stmt(first);
        }
        if first.text == "delete" && self.cursor.consume("(") {
            return self.parse_delete_stmt(first);
        }
        if self.templates.funcs.contains_key(first.text)
            && self
                .cursor
                .peek()
                .is_some_and(|t| matches!(t.text, "(" | "["))
        {
            return self.parse_generic_call_stmt(first);
        }
        if self.cursor.consume("(") {
            return self.parse_indirect_call_stmt(first);
        }
        if self.cursor.consume(",") {
            return self.parse_multi_assign_rest(vec![Some(first)]);
        }
        if self.cursor.consume(":=") {
            return self.parse_short_var_decl_stmt(first);
        }
        // Optional postfix selector/index/call chain on a package-level variable.
        if self.parse_pkgvar_call_stmt(first)? {
            return Ok(());
        }

        let loc = self.lookup_local(first)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.local(self.cursor.file, &first.span, &loc.declaration);
        }
        let mut lhs = if loc.ty.is_poisoned() {
            Expr::error_expr(first.span.clone(), loc.poison_root.clone(), false)
        } else {
            Expr {
                span: first.span.clone(),
                ty: Some(loc.ty.clone()),
                multi: Vec::new(),
                kind: if loc.is_heap_cell {
                    ExprKind::LoadCell {
                        slot: loc.slot,
                        ty: loc.ty.clone(),
                    }
                } else {
                    ExprKind::Load(loc.slot)
                },
            }
        };
        lhs = self.parse_postfix(lhs)?;

        if self.cursor.consume(",") {
            return self.parse_multi_lvalue_assign(lhs, loc);
        }
        if self.cursor.consume("<-") {
            return self.parse_channel_send_stmt(lhs);
        }
        if matches!(
            lhs.kind,
            ExprKind::CallMethod { .. }
                | ExprKind::CallInterface { .. }
                | ExprKind::CallIndirect { .. }
        ) {
            return self.parse_discarded_call_stmt(first, &lhs);
        }
        if self.parse_incdec_stmt(first, &lhs, &loc)?.is_some() {
            return Ok(());
        }
        if self
            .parse_compound_assign_stmt(first, &lhs, &loc)?
            .is_some()
        {
            return Ok(());
        }
        self.parse_plain_assign_stmt(first, &lhs, &loc)
    }
}
