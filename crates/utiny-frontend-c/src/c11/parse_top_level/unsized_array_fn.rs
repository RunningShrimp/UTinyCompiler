//! Completion of an unsized leading array dimension from the initializer
//! (W9-J4, 2026-12-19; split out of variable_decl.rs to keep that file
//! within the 300-line module layout gate).
use super::*;

impl DeclParser {
    /// `T name[] = { ... }` takes one element per top-level initializer
    /// item — positioned by designators — and at least one; `extern T
    /// name[];` keeps a one-element placeholder instead.
    pub(super) fn complete_unsized_array(
        &self,
        name: &str,
        elem_ty: C11Type,
        init_tokens: Option<&[Token]>,
        is_extern: bool,
        env: &mut C11TypeEnv,
    ) -> C11Result<C11Type> {
        let count = init_tokens
            .map(|itoks| {
                count_unsized_array_items(&elem_ty, itoks, &self.file, self.source_len, env)
            })
            .unwrap_or(1)
            .max(1);
        let ty = C11Type::Array(Box::new(elem_ty), count as u64);
        env.intern_ir(&ty);
        // W5-H2 (C11 6.9.2): unsized `extern` without an initializer is
        // tracked for constant `sizeof` rejection.
        if init_tokens.is_none() && is_extern {
            env.global_unsized_externs.insert(name.to_owned());
        }
        Ok(ty)
    }
}
