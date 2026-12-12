use super::*;

impl<'a> Parser<'a> {
    /// Speculative parse of a C++ condition-position declaration
    /// (`if (T x = expr)` without a separating `;`).
    /// On success returns `(condition = x, hoisted declaration)`.
    pub(super) fn try_parse_condition_decl(&mut self) -> Option<(Expr, Stmt)> {
        // Cheap pre-checks that cannot dirty the diagnostic bag: the token
        // must be able to start a declaration and a top-level `=` initializer
        // must appear before the closing `)` (condition declarations always
        // carry an initializer in practice).
        let starts_type = matches!(
            self.peek().map(|t| &t.kind),
            Some(TokenKind::Kw(
                "void"
                    | "bool"
                    | "char"
                    | "char8_t"
                    | "char16_t"
                    | "char32_t"
                    | "wchar_t"
                    | "short"
                    | "int"
                    | "long"
                    | "signed"
                    | "unsigned"
                    | "float"
                    | "double"
                    | "const"
                    | "volatile"
                    | "auto"
                    | "decltype"
                    | "struct"
                    | "class"
                    | "enum"
                    | "typename"
                    | "static"
                    | "constexpr"
                    | "constinit"
                    | "extern"
                    | "mutable",
            )) | Some(TokenKind::Sym("::")),
        );
        // A bare identifier could be a user-defined type name (`string s = f()`)
        // or the LHS of a plain assignment (`x = f()`). A declaration requires a
        // declarator name right before the top-level `=` preceded by type-ish
        // tokens; an assignment has `(` or an operator before the name.
        let mut starts_decl_ident = false;
        if matches!(self.peek().map(|t| &t.kind), Some(TokenKind::Ident(_))) {
            let mut j = self.pos;
            let mut depth = 0_usize;
            let mut eq = None;
            while j < self.tokens.len() {
                match &self.tokens[j].kind {
                    TokenKind::Sym("(") | TokenKind::Sym("[") => depth += 1,
                    TokenKind::Sym(")") if depth == 0 => break,
                    TokenKind::Sym(")") | TokenKind::Sym("]") => depth = depth.saturating_sub(1),
                    TokenKind::Sym("=") if depth == 0 => {
                        eq = Some(j);
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            if let Some(eq) = eq {
                let before = eq.checked_sub(1).map(|k| &self.tokens[k].kind);
                let before2 = eq.checked_sub(2).map(|k| &self.tokens[k].kind);
                starts_decl_ident = matches!(before, Some(TokenKind::Ident(_)))
                    && matches!(
                        before2,
                        Some(TokenKind::Ident(_))
                            | Some(TokenKind::Sym("*"))
                            | Some(TokenKind::Sym("&"))
                    );
            }
        }
        if !starts_type && !starts_decl_ident {
            return None;
        }
        let mut j = self.pos;
        let mut depth = 0_usize;
        let mut has_init = false;
        while j < self.tokens.len() {
            match &self.tokens[j].kind {
                TokenKind::Sym("(") | TokenKind::Sym("[") => depth += 1,
                TokenKind::Sym(")") if depth == 0 => break,
                TokenKind::Sym(")") | TokenKind::Sym("]") => depth = depth.saturating_sub(1),
                TokenKind::Sym("=") if depth == 0 => {
                    has_init = true;
                    break;
                }
                _ => {}
            }
            j += 1;
        }
        if !has_init {
            return None;
        }
        let save = self.pos;
        let probe_saved = self.enter_probe();
        let result = self.parse_condition_decl_inner();
        let clean = !self.bag.has_errors();
        self.leave_probe(probe_saved);
        if clean {
            result
        } else {
            self.pos = save;
            None
        }
    }

    /// Speculative body of the condition-position declaration parse; may
    /// consume tokens and emit diagnostics freely (caller isolates both).
    pub(super) fn parse_condition_decl_inner(&mut self) -> Option<(Expr, Stmt)> {
        let start = self.cur_span().start;
        let specs = self.parse_decl_specs();
        let base_ty = self.parse_type_expr().ok()?;
        let ty = self.parse_ptr_ref_suffixes(base_ty).ok()?;
        let (name, nsp) = self.consume_any_ident()?;
        let init = self.parse_var_init_opt().ok()?;
        if !self.peek_sym(")") {
            return None;
        }
        let end = self.prev_span().end;
        let vd = VarDecl {
            ty,
            name: name.clone(),
            init,
            is_static: specs.is_static,
            is_extern: specs.is_extern,
            is_constexpr: specs.is_constexpr,
            is_mutable: specs.is_mutable,
            is_maybe_unused: specs.is_maybe_unused,
            span: start..end,
            name_span: nsp.clone(),
        };
        let cond = Expr {
            kind: ExprKind::Ident(QualifiedName {
                global: false,
                segments: vec![QualifiedSeg {
                    name,
                    template_args: Vec::new(),
                    span: nsp.clone(),
                }],
                span: nsp.clone(),
            }),
            span: nsp,
        };
        Some((cond, Stmt::VarDecl(vec![vd], start..end)))
    }
}
