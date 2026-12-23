//! K-14: block-scope `extern` declarations (C11 6.7.1p5, 6.2.2p4-5).
//!
//! Objects: a block `extern` declaration re-declares the file-scope object
//! when one is visible, so references alias the function-prologue global
//! cell binding instead of allocating a fresh local; types must match
//! (conflicting types are a declaration error). Functions: the declaration
//! lives in `block_fn_scopes` and dies with its block; a call to a symbol
//! the TU does not define joins the file-scope external-import path (see
//! `append_block_extern_imports`).
use super::super::c11_result::BlockExternFn;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Nearest enclosing block-scope function declaration, innermost first
    /// (C11 6.2.1 block scoping). Cloned so the call path keeps lowering.
    pub(super) fn lookup_block_fn(&self, name: &str) -> Option<Signature> {
        self.block_fn_scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    /// Declares a block-scope `extern` function. A visible file-scope
    /// prototype must match exactly (C11 6.2.2p4) and then needs no extra
    /// registration; otherwise the signature becomes visible until the
    /// enclosing block ends and is recorded so its call sites can join the
    /// external-import path when the TU has no definition.
    pub(super) fn declare_block_extern_fn(
        &mut self,
        name: String,
        ty: C11Type,
        span: Range<usize>,
        noreturn: bool,
    ) -> C11Result<()> {
        if noreturn {
            self.env.fn_attrs.entry(name.clone()).or_default().noreturn = true;
        }
        let C11Type::FuncPtr {
            params,
            return_type: boxed_ret,
            is_variadic,
        } = ty
        else {
            unreachable!("a block function declaration must carry a function type");
        };
        let return_type = *boxed_ret;
        if let Some(sig) = self.visible.get(name.as_str()) {
            if sig.params != params
                || sig.return_type != return_type
                || sig.is_variadic != is_variadic
            {
                let mut err = c11_error(
                    self.file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("conflicting types for '{name}'"),
                );
                err.anchor = Some(format!("fn:{}/extern:{name}", self.function));
                return Err(err);
            }
            return Ok(());
        }
        if self.env.global_var_types.contains_key(&name) {
            let mut err = c11_error(
                self.file,
                span,
                "E-C11-DECLARATION",
                "type_check",
                format!("'{name}' redeclared as a function; it is a file-scope object"),
            );
            err.anchor = Some(format!("fn:{}/extern:{name}", self.function));
            return Err(err);
        }
        let conflicting_prev = self
            .env
            .block_extern_fns
            .get(&name)
            .is_some_and(|(_, prev)| {
                prev.params != params
                    || prev.return_type != return_type
                    || prev.is_variadic != is_variadic
            });
        if conflicting_prev {
            let mut err = c11_error(
                self.file,
                span,
                "E-C11-DECLARATION",
                "type_check",
                format!("conflicting types for '{name}'"),
            );
            err.anchor = Some(format!("fn:{}/extern:{name}", self.function));
            return Err(err);
        }
        let source = self.span(&span);
        let next_slot = self.env.block_extern_fns.len();
        self.env.block_extern_fns.entry(name.clone()).or_insert((
            next_slot,
            BlockExternFn {
                params: params.clone(),
                return_type: return_type.clone(),
                is_variadic,
                source,
            },
        ));
        let declared_sig = Signature {
            name: name.clone(),
            params,
            return_type,
            is_variadic,
        };
        if let Some(scope) = self.block_fn_scopes.last_mut() {
            scope.insert(name, declared_sig);
        }
        Ok(())
    }

    /// Declares a block-scope `extern` object. With a visible file-scope
    /// declaration the references must alias THAT object (C11 6.2.2p4), so
    /// the existing function-prologue cell binding is re-bound in this
    /// scope; without one, the declaration binds the program-level cell
    /// under its own name exactly like a file-scope `extern` object: no
    /// storage is defined here, so the native track resolves the symbol
    /// externally and the VM track shares one program-lifetime cell.
    pub(super) fn declare_block_extern_var(
        &mut self,
        name: String,
        ty: C11Type,
        quals: Qualifiers,
        span: Range<usize>,
    ) -> C11Result<()> {
        self.note_shadow_declaration(&name);
        self.clear_shadowed_name_facts(&name);
        if let Some(global_ty) = self.env.global_var_types.get(&name).cloned() {
            // C11 6.2.7: file scope keeps unsized arrays as the length-1
            // placeholder (`extern char a[];`), while block scope parses
            // `IncompleteArray`; both denote the same object as a completed
            // array too, so compare by compatibility instead of equality.
            if !c11_types_compatible(&global_ty, &ty, self.env) {
                let mut err = c11_error(
                    self.file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("conflicting types for '{name}'"),
                );
                err.anchor = Some(format!("fn:{}/extern:{name}", self.function));
                return Err(err);
            }
            if let Some(global_loc) = self.scopes.first().and_then(|s| s.get(&name)).cloned() {
                // Re-bind the existing prologue cell slot: this scope did not
                // allocate it, so the slot allocator keeps it persistent and
                // scope exit cannot recycle it.
                self.scopes
                    .last_mut()
                    .expect("scope")
                    .insert(name.clone(), global_loc);
                if let Some(type_scope) = self.env.local_type_scopes.last_mut() {
                    type_scope.insert(name, ty);
                }
                return Ok(());
            }
            return self.emit_block_extern_cell(name, ty, quals, span);
        }
        if self.visible.contains_key(name.as_str()) || self.env.fn_signatures.contains_key(&name) {
            let mut err = c11_error(
                self.file,
                span,
                "E-C11-DECLARATION",
                "type_check",
                format!("'{name}' redeclared as an object; it is a declared function"),
            );
            err.anchor = Some(format!("fn:{}/extern:{name}", self.function));
            return Err(err);
        }
        // No visible file-scope declaration: an external object defined in
        // another TU (C11 6.2.2p5). The single-module baseline gives it
        // program-lifetime zero-filled storage keyed by the declared name,
        // so every block that declares it observes the same object.
        self.emit_block_extern_cell(name, ty, quals, span)
    }

    /// Binds `name` to the program-level `GlobalCell` under its own name and
    /// registers the pointer binding exactly like the function-prologue
    /// global bindings do — the same representation a file-scope `extern`
    /// object gets; no data initializer is emitted for the declaration.
    fn emit_block_extern_cell(
        &mut self,
        name: String,
        ty: C11Type,
        quals: Qualifiers,
        span: Range<usize>,
    ) -> C11Result<()> {
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
        // The binding holds a program-lifetime GlobalCell pointer, so it
        // stays out of the recyclable local pool like prologue bindings.
        let slot = self.alloc_persistent_slot(&cell_ptr_ty, span.clone())?;
        self.emit(InstructionV2::GlobalCell {
            name: name.clone(),
            ptr_ty: cell_ptr_ir,
            source: self.span(&span),
        });
        self.emit(InstructionV2::StoreLocal(slot));
        let loc = Local::new(
            slot,
            ty.clone(),
            quals,
            true,
            false,
            true,
            span,
            InitState::Initialized,
        );
        if let Some(type_scope) = self.env.local_type_scopes.last_mut() {
            type_scope.insert(name.clone(), ty);
        }
        self.scopes.last_mut().expect("scope").insert(name, loc);
        Ok(())
    }

    /// C11 6.7.6.3p7 + 6.7.6: a function-typed declarator declares a
    /// FUNCTION only when the identifier is the direct declarator
    /// (`gf(void)`); a parenthesized pointer declarator (`(*fp)(int, int)`)
    /// or a bare function-type typedef object (`HANDLER h1`) adjusts to a
    /// pointer-to-function OBJECT (an ordinary local; see p_n10, P2-1f-01).
    pub(super) fn is_direct_fn_declarator(&self, start: usize, name: &str) -> bool {
        let decl = self.tokens.get(start..self.index).unwrap_or(&[]);
        decl.iter()
            .enumerate()
            .rev()
            .find(|(_, t)| matches!(&t.kind, TokenKind::Ident(n) if n.as_str() == name))
            .and_then(|(i, _)| decl.get(i + 1))
            .is_some_and(|t| matches!(&t.kind, TokenKind::Symbol(s) if s == "("))
    }
}
