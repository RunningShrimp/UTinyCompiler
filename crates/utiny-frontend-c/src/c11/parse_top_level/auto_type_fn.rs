use super::*;

/// W5-G (clang gnu11, 2026-12-18): cv qualifiers may lead the deduced
/// specifier (`volatile __auto_type g = 1;` at file scope). Peeks past
/// them WITHOUT consuming anything and reports the token index after the
/// run plus the qualifiers it saw, so ordinary declarations keep their
/// qualifiers.
pub(super) fn peek_auto_type_lead_quals(tokens: &[Token], start: usize) -> (usize, Qualifiers) {
    let mut at = start;
    let mut quals = Qualifiers::default();
    loop {
        match tokens.get(at) {
            Some(Token {
                kind: TokenKind::Keyword(k),
                ..
            }) if k == "const" => {
                quals.is_const = true;
                at += 1;
            }
            Some(Token {
                kind: TokenKind::Keyword(k),
                ..
            }) if k == "volatile" => {
                quals.is_volatile = true;
                at += 1;
            }
            Some(Token {
                kind: TokenKind::Keyword(k),
                ..
            }) if k == "restrict" => {
                quals.is_restrict = true;
                at += 1;
            }
            _ => break,
        }
    }
    (at, quals)
}

/// Only the `__auto_type ident =` variable shape takes the file-scope
/// deduction branch; `__auto_type f(...)` return types fall through to
/// the specifier parser, which rejects them. cv qualifiers may also
/// trail the deduced specifier (`__auto_type volatile g = 1;`, clang
/// gnu11 accepts, W5-G 2026-12-18): peek past that run before checking
/// the `ident =` shape.
pub(super) fn is_auto_type_var_decl(tokens: &[Token], at: usize) -> bool {
    if !matches!(
        tokens.get(at),
        Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) if k == "auto_type"
    ) {
        return false;
    }
    let mut at = at + 1;
    while matches!(
        tokens.get(at),
        Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) if matches!(k.as_str(), "const" | "volatile" | "restrict")
    ) {
        at += 1;
    }
    matches!(
        (tokens.get(at), tokens.get(at + 1)),
        (
            Some(Token {
                kind: TokenKind::Ident(_),
                ..
            }),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            })
        ) if s == "="
    )
}

impl DeclParser {
    /// Parses a file-scope GNU `__auto_type name = expr;` declaration
    /// (AC-STD-NATIVE-14). clang gnu11 measured semantics (2026-12-18):
    /// every declarator deduces from its own initializer, requires the
    /// initializer, and array initializers decay to pointers. The type is
    /// synthesized at parse time through the `typeof(expr)` machinery
    /// because the global init lowering replays the raw initializer
    /// tokens later (`build_global_init_function`). Leading cv
    /// qualifiers (W5-G 2026-12-18) arrive through `quals`; trailing ones
    /// are consumed here; both ride the GlobalVarDecl qualifier slot —
    /// the same carrier the plain `volatile unsigned long g = 1;`
    /// spelling uses — and the deduced type stays verbatim.
    pub(super) fn parse_file_scope_auto_type(
        &mut self,
        is_static: bool,
        mut quals: Qualifiers,
        env: &mut C11TypeEnv,
    ) -> C11Result<Option<FunctionDecl>> {
        self.index += 1; // consume `auto_type`
        loop {
            if self.peek_kw("const") {
                quals.is_const = true;
                self.index += 1;
            } else if self.peek_kw("volatile") {
                quals.is_volatile = true;
                self.index += 1;
            } else if self.peek_kw("restrict") {
                quals.is_restrict = true;
                self.index += 1;
            } else {
                break;
            }
        }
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
            // W5-G (clang gnu11, 2026-12-18): the declaration qualifiers
            // live in the GlobalVarDecl qualifier slot (the same carrier
            // the plain `volatile unsigned long g = 1;` spelling uses);
            // the deduced type stays verbatim.
            env.intern_ir(&ty);
            self.globals.push(GlobalVarDecl {
                name: name.clone(),
                ty: ty.clone(),
                quals,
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
