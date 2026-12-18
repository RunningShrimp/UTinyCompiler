use super::*;

impl DeclParser {
    /// Parses a file-scope GNU `__auto_type name = expr;` declaration
    /// (AC-STD-NATIVE-14). clang gnu11 measured semantics (2026-12-18):
    /// every declarator deduces from its own initializer, requires the
    /// initializer, and array initializers decay to pointers. The type is
    /// synthesized at parse time through the `typeof(expr)` machinery
    /// because the global init lowering replays the raw initializer
    /// tokens later (`build_global_init_function`).
    pub(super) fn parse_file_scope_auto_type(
        &mut self,
        is_static: bool,
        env: &mut C11TypeEnv,
    ) -> C11Result<Option<FunctionDecl>> {
        self.index += 1; // consume `auto_type`
        loop {
            let (name, name_span) = self.expect_ident()?;
            if !self.consume_sym("=") {
                return Err(c11_error(
                    &self.file,
                    name_span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!(
                        "declaration of variable '{name}' with deduced type '__auto_type' requires an initializer"
                    ),
                ));
            }
            let start = self.index;
            let mut depth = 0usize;
            while let Some(t) = self.tokens.get(self.index) {
                match &t.kind {
                    TokenKind::Symbol(s) if matches!(s.as_str(), "{" | "(" | "[") => depth += 1,
                    TokenKind::Symbol(s) if matches!(s.as_str(), "}" | ")" | "]") => {
                        depth = depth.saturating_sub(1)
                    }
                    TokenKind::Symbol(s) if depth == 0 && matches!(s.as_str(), ";" | ",") => break,
                    _ => {}
                }
                self.index += 1;
            }
            let init_tokens: Vec<Token> = self.tokens[start..self.index].to_vec();
            let mut idx = 0usize;
            let derived =
                typeof_expr_type(&init_tokens, &mut idx, &self.file, self.source_len, env, 0)?;
            let mut ty = derived;
            if let C11Type::Array(elem, _) = ty {
                // GNU decay: `__auto_type p = arr;` binds a pointer to the
                // first element (clang: sizeof 8, _Generic int*).
                ty = C11Type::Pointer {
                    target: elem,
                    quals: Qualifiers::default(),
                };
            }
            env.intern_ir(&ty);
            self.globals.push(GlobalVarDecl {
                name: name.clone(),
                ty: ty.clone(),
                quals: Qualifiers::default(),
                init_tokens: Some(init_tokens),
                is_extern_interface: false,
                is_static,
                span: name_span,
            });
            env.global_var_types.insert(name, ty);
            if !self.consume_sym(",") {
                break;
            }
        }
        self.expect_sym(";")?;
        Ok(None)
    }
}
