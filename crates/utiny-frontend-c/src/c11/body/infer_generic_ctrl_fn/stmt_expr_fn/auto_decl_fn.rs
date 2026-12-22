//! Static mirroring of inferred declarations (`__auto_type` / C23 `auto`)
//! inside a GNU statement expression. Split out of `stmt_expr_fn.rs` to stay
//! within the 300-line file budget. The kernel's `max()` expands to a
//! statement expression with `auto ux`/`auto uy` locals; `ilog2(n)` wraps
//! that expression in `sizeof(n)`, so the static typer must infer the local
//! types from their initializers without evaluating them.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Index of the deducing specifier (`__auto_type`, or C23 `auto`)
    /// leading the declaration at `start`, after optional cv qualifiers.
    /// `None` for every other declaration form.
    pub(super) fn stmt_expr_auto_type_at(&self, start: usize) -> Option<usize> {
        let mut i = start;
        while matches!(self.kw_at(i), Some("const" | "volatile" | "restrict")) {
            i += 1;
        }
        match self.kw_at(i) {
            Some("auto_type") => Some(i),
            Some("auto") if self.env.mode.is_c23() => Some(i),
            _ => None,
        }
    }

    /// Mirrors `auto name = expr;` declarators into `declared`. The type is
    /// the statically known initializer type after array/VLA decay (GNU
    /// `__auto_type` semantics); an initializer without a static type leaves
    /// the block untyped (`None`), never a guessed `int`.
    pub(super) fn mirror_stmt_expr_auto_decls(
        &mut self,
        auto_at: usize,
        stop: usize,
        declared: &mut Vec<(String, C11Type)>,
    ) -> Option<()> {
        let mut i = auto_at + 1;
        loop {
            let name = match self.tokens.get(i).map(|t| &t.kind) {
                Some(TokenKind::Ident(name)) => name.clone(),
                _ => return None,
            };
            i += 1;
            if self.sym_at(i) != Some("=") {
                return None;
            }
            let init_start = i + 1;
            let init_end = self.skip_stmt_expr_initializer(init_start, stop)?;
            let ty = self.stmt_expr_init_static_ty(init_start, init_end, declared)?;
            declared.push((name, ty));
            i = init_end;
            if self.sym_at(i) == Some(",") {
                i += 1;
                continue;
            }
            return (i == stop).then_some(());
        }
    }

    /// Static type of an `auto` initializer in `[start, end)`, with earlier
    /// declarations of the same block visible for `auto b = a;` chains.
    fn stmt_expr_init_static_ty(
        &mut self,
        start: usize,
        end: usize,
        declared: &[(String, C11Type)],
    ) -> Option<C11Type> {
        let seeded = !declared.is_empty();
        if seeded {
            self.scopes.push(BTreeMap::new());
            self.shadow_saves.push(BTreeMap::new());
            self.env.local_type_scopes.push(BTreeMap::new());
            self.env.push_local_enum_scope();
            self.env.push_local_tag_scope();
            for (name, ty) in declared {
                if let Some(types) = self.env.local_type_scopes.last_mut() {
                    types.insert(name.clone(), ty.clone());
                }
                let loc = Local::new(
                    usize::MAX,
                    ty.clone(),
                    Qualifiers::default(),
                    false,
                    false,
                    false,
                    0..0,
                    InitState::Initialized,
                );
                self.note_shadow_declaration(name);
                self.scopes
                    .last_mut()
                    .expect("scope")
                    .insert(name.clone(), loc);
            }
        }
        let (saved_index, saved_expr_depth) = (self.index, self.expr_depth);
        self.index = start;
        let parsed = self.parse_expr_no_comma();
        let is_whole = self.index == end;
        self.index = saved_index;
        self.expr_depth = saved_expr_depth;
        let ty = match parsed {
            Ok(expr) if is_whole => self.expr_static_ty(&expr),
            _ => None,
        };
        if seeded {
            let popped = self.scopes.pop();
            self.env.pop_local_tag_scope();
            self.env.local_type_scopes.pop();
            self.env.pop_local_enum_scope();
            self.pop_shadow_scope_state(popped);
        }
        Some(deduced_auto_ty(ty?))
    }
}

/// `__auto_type` / C23 `auto` deduction applies the lvalue conversion:
/// arrays and VLAs become pointers to their element type.
fn deduced_auto_ty(ty: C11Type) -> C11Type {
    match ty {
        C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) | C11Type::Vla(elem) => {
            C11Type::Pointer {
                target: elem,
                quals: Qualifiers::default(),
            }
        }
        other => other,
    }
}
