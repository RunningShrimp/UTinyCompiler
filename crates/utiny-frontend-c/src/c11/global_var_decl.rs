use super::*;

#[derive(Debug, Clone)]
pub(crate) struct GlobalVarDecl {
    pub(crate) name: String,
    pub(crate) ty: C11Type,
    pub(crate) quals: Qualifiers,
    pub(crate) init_tokens: Option<Vec<Token>>,
    /// N-01d (2026-12-18): `extern` declaration without an initializer —
    /// an interface (C11 6.9.2), not storage. The name stays resolvable
    /// (every function binds the cell), but the synthetic init function
    /// keeps it out of the init-segment run, so emitters render an
    /// `extern` declaration instead of a definition the next TU owns.
    pub(crate) is_extern_interface: bool,
    /// N-04 (2026-12-18): the source storage class of the file-scope
    /// declaration — `true` = `static` (internal linkage), `false` =
    /// external linkage (tentative definitions included, C11 6.2.2/6.9.2).
    pub(crate) is_static: bool,
    pub(crate) span: Range<usize>,
}

impl GlobalVarDecl {
    /// N-04 (2026-12-18): the names of the file-scope variables this TU
    /// defines with EXTERNAL linkage — not `static`, and not an
    /// `extern`-only interface declaration (C11 6.9.2). Deduped and sorted;
    /// the module IR carries them as `data_exports` because the
    /// function-only `exports` surface cannot.
    pub(crate) fn external_linkage_names(globals: &[GlobalVarDecl]) -> Vec<String> {
        globals
            .iter()
            .filter(|gv| !gv.is_extern_interface && !gv.is_static)
            .map(|gv| gv.name.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

pub(super) struct DeclParser {
    pub(super) tokens: Vec<Token>,
    pub(super) index: usize,
    pub(super) file: String,
    pub(super) source_len: usize,
    pub(super) globals: Vec<GlobalVarDecl>,
    /// Tentative definitions of still-incomplete records (C11 6.9.2):
    /// checked at end of the file's parse loop, when the record bodies have
    /// all been seen (see `incomplete_record_guard_fn`).
    pub(super) deferred_incomplete: Vec<DeferredIncompleteRecord>,
    /// Function-typedef multi-declarators (`F a, b, c;`): all names but the
    /// first are returned on subsequent parse_top_level calls.
    pub(super) pending_decls: Vec<FunctionDecl>,
}

impl DeclParser {
    pub(super) fn new(tokens: Vec<Token>, file: &str, source_len: usize) -> Self {
        Self {
            tokens,
            index: 0,
            file: file.to_owned(),
            source_len,
            globals: Vec::new(),
            deferred_incomplete: Vec::new(),
            pending_decls: Vec::new(),
        }
    }

    pub(super) fn at_end(&self) -> bool {
        self.index >= self.tokens.len()
    }

    pub(super) fn current_span(&self) -> Range<usize> {
        self.tokens
            .get(self.index)
            .map(|t| t.span.clone())
            .unwrap_or(self.source_len..self.source_len)
    }

    pub(super) fn peek_kw(&self, kw: &str) -> bool {
        matches!(self.tokens.get(self.index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == kw)
    }

    pub(super) fn peek_sym(&self, sym: &str) -> bool {
        matches!(self.tokens.get(self.index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == sym)
    }

    pub(super) fn consume_sym(&mut self, sym: &str) -> bool {
        if matches!(self.tokens.get(self.index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == sym)
        {
            self.index += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn expect_sym(&mut self, sym: &str) -> C11Result<Range<usize>> {
        if let Some(Token {
            kind: TokenKind::Symbol(s),
            span,
        }) = self.tokens.get(self.index)
        {
            if s == sym {
                let sp = span.clone();
                self.index += 1;
                return Ok(sp);
            }
        }
        Err(self.error_at(
            self.current_span(),
            "E-C11-SYNTAX",
            format!("expected symbol {sym}"),
            "parse",
        ))
    }

    pub(super) fn expect_ident(&mut self) -> C11Result<(String, Range<usize>)> {
        if let Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) = self.tokens.get(self.index)
        {
            let res = (name.clone(), span.clone());
            self.index += 1;
            reject_reserved_init_name(&self.file, &res.0, res.1.clone())?;
            return Ok(res);
        }
        Err(self.error_at(
            self.current_span(),
            "E-C11-SYNTAX",
            "expected identifier",
            "parse",
        ))
    }

    pub(super) fn error_at(
        &self,
        span: Range<usize>,
        code: &str,
        message: impl Into<String>,
        stage: &str,
    ) -> Box<Diagnostic> {
        c11_error(&self.file, span, code, stage, message)
    }

    pub(super) fn parse_typedef(&mut self, env: &mut C11TypeEnv) -> C11Result<()> {
        self.index += 1;
        // Mark the typedef context so `struct Tag Alias;` forward forms
        // register an incomplete record instead of erroring; a variable
        // declaration of an incomplete type keeps its diagnostic.
        env.parsing_typedef = true;
        let result: C11Result<()> = (|| {
            let (base_ty, base_quals) = parse_type_specifier_with_quals(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            // W9M-4b: restored before the alias declarator (the attribute
            // capture in between may parse a constant expression).
            let base_fn_type = env.specifier_is_fn_type;
            // Typedef attributes appear between the specifier and the alias
            // name (`typedef struct {...} __attribute__((packed)) T;`);
            // capture their facts before declarator parsing.
            let pre_facts = capture_type_attr_facts(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            env.specifier_is_fn_type = base_fn_type;
            let (alias_name, mut final_ty, final_quals, _) = parse_declarator(
                base_ty,
                base_quals,
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            // GNU attributes may trail the alias declarator
            // (`typedef struct {...} T __attribute__((aligned(16)));`);
            // aligned(N) raises the alias alignment without changing sizeof
            // (clang-measured semantics), via the Aligned type wrapper.
            let post_facts = capture_type_attr_facts(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            let aligned = pre_facts.aligned.or(post_facts.aligned);
            // GNU transparent_union trailing a typedef alias
            // (`typedef union {...} T __attribute__((transparent_union));`,
            // mm.h:2265 release_pages_arg — the attribute sits after the
            // alias declarator, so parse_union_specifier never sees it):
            // mark the union so call sites accept member-type arguments.
            if pre_facts.transparent_union || post_facts.transparent_union {
                if let C11Type::Union(id) = final_ty.strip_aligned() {
                    env.unions[*id].transparent = true;
                }
            }
            self.expect_sym(";")?;
            if let Some(n) = aligned {
                final_ty = C11Type::Aligned(Box::new(final_ty), n);
            }
            env.typedefs.insert(
                alias_name,
                TypedefBinding {
                    ty: final_ty,
                    fn_type: env.declarator_fn_type,
                    quals: final_quals,
                },
            );
            Ok(())
        })();
        env.parsing_typedef = false;
        result
    }
}
