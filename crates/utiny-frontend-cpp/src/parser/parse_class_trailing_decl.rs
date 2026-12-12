use super::*;

impl<'a> Parser<'a> {
    /// Trailing declarator(s) after a class body:
    /// `struct { ... } name{args};` — the class definition doubles as the
    /// decl-specifier of a variable list (C++ anonymous aggregates, local
    /// function-state structs). Returns `None` when no declarator follows.
    pub(super) fn parse_class_trailing_vars(
        &mut self,
        class_name: &str,
        class_name_span: Span,
    ) -> Result<Option<Vec<VarDecl>>, ()> {
        // A NAMED class's own name in the following statement is a TYPE
        // usage (`struct Named {...}; Named n;`), never a trailing declarator
        // of the class itself (`struct Named {} Named;` is invalid C++).
        if !self.peek_ident_like_var_name() || self.peek_ident(class_name) {
            return Ok(None);
        }
        let ty = TypeExpr {
            kind: TypeExprKind::Named(QualifiedName::simple(
                class_name.to_string(),
                class_name_span.clone(),
            )),
            is_const: false,
            is_volatile: false,
            span: class_name_span,
        };
        let mut vars = Vec::new();
        loop {
            let Some((name, nspan)) = self.consume_any_ident() else {
                self.err_at(self.cur_span(), "expected variable name");
                return Err(());
            };
            // Array declarator suffix: `name[]` / `name[N]` (anonymous struct
            // arrays: `constexpr struct {...} infos[] = {{...}, {...}};`).
            while self.consume_sym("[") {
                if !self.peek_sym("]") {
                    let _ = self.parse_expr()?;
                }
                self.expect_sym("]")?;
            }
            let init = self.parse_var_init_opt()?;
            vars.push(VarDecl {
                ty: ty.clone(),
                name,
                init,
                is_static: false,
                is_extern: false,
                is_constexpr: false,
                is_mutable: false,
                is_maybe_unused: false,
                span: nspan.start..self.prev_span().end,
                name_span: nspan,
            });
            if !self.consume_sym(",") {
                break;
            }
        }
        let _ = self.expect_sym(";");
        Ok(Some(vars))
    }

    /// A declarator position identifier: any identifier-ish token that is not
    /// a statement terminator (`;`).
    fn peek_ident_like_var_name(&mut self) -> bool {
        if self.peek_sym(";") || self.peek_sym("}") || self.at_end() {
            return false;
        }
        let save = self.pos;
        let hit = self.consume_any_ident().is_some();
        self.pos = save;
        // A qualified name start (`Ns::Class::Class(...)` out-of-line member
        // definition) is NOT a trailing variable declarator of the class.
        if hit
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::Sym("::"),
                    ..
                })
            )
        {
            return false;
        }
        hit
    }
}
