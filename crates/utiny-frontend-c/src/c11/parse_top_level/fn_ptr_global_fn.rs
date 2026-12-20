//! File-scope function-pointer variable declarations (N-04 split,
//! 2026-12-18): `static void *(*__malloc)(size_t) = NULL;` materializes a
//! GlobalCell like every file-scope variable, and the declaration's own
//! storage class flows through (`is_static`) so the entry-less object keeps
//! `static` function pointers local (N-04).

use super::*;

impl DeclParser {
    /// Parses one function-pointer global after the `( *` declarator prefix
    /// was recognized by `parse_top_level`.
    pub(super) fn parse_fn_ptr_global(
        &mut self,
        return_type: C11Type,
        base_quals: Qualifiers,
        is_static: bool,
        env: &mut C11TypeEnv,
    ) -> C11Result<()> {
        let (fp_name, fp_ty, fp_quals, fp_span) = parse_declarator(
            return_type,
            base_quals,
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        // GNU attributes may trail the declarator before `=`/`;`.
        while is_declaration_attribute_start(&self.tokens, self.index) {
            consume_declaration_attribute(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
            )?;
        }
        let init_tokens = if self.consume_sym("=") {
            let start = self.index;
            let mut depth = 0usize;
            while let Some(t) = self.tokens.get(self.index) {
                match &t.kind {
                    TokenKind::Symbol(s) if matches!(s.as_str(), "{" | "(" | "[") => depth += 1,
                    TokenKind::Symbol(s) if matches!(s.as_str(), "}" | ")" | "]") => {
                        depth = depth.saturating_sub(1)
                    }
                    TokenKind::Symbol(s) if depth == 0 && s == ";" => break,
                    _ => {}
                }
                self.index += 1;
            }
            Some(self.tokens[start..self.index].to_vec())
        } else {
            None
        };
        self.expect_sym(";")?;
        let fp_ty = match (fp_ty, init_tokens.as_ref()) {
            (C11Type::IncompleteArray(elem), Some(toks)) => {
                let count = count_unsized_array_items(&elem, toks, &self.file, self.source_len, env)
                    .max(1) as u64;
                let ty = C11Type::Array(elem, count);
                env.intern_ir(&ty);
                ty
            }
            (ty, _) => ty,
        };
        // Registered so `typeof(*name)` (static_call) resolves, not `int`.
        // (I-04 G8 conflict resolution: the N-04 extraction dropped this
        // registration that the pre-existing inline path carried; restoring
        // it keeps `typeof(*fnptr)` resolvable — c_typeof_chain red.)
        env.global_var_types.insert(fp_name.clone(), fp_ty.clone());
        self.globals.push(GlobalVarDecl {
            name: fp_name,
            ty: fp_ty,
            quals: fp_quals,
            init_tokens,
            is_extern_interface: false,
            is_static,
            span: fp_span,
        });
        Ok(())
    }
}
