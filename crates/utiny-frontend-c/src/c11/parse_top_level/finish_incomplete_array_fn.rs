//! W5-B (2026-12-18): `typedef T name[]` object definitions (C11 6.7.7p17).
//!
//! A definition with a brace initializer completes THAT declaration's type
//! with its own length — each definition picks its own size and the
//! typedef itself stays incomplete (clang -std=gnu11 -O0: sizeof(x)==8,
//! sizeof(y)==12 for `{1,2}` / `{1,2,3}`). A definition without an
//! initializer keeps the object incomplete (rejected unless `extern`,
//! C11 6.9.2 interface declaration). clang accepts the GNU "tentative
//! array definition assumed to have one element" with a warning only
//! (probe 2026-12-18); utiny does not implement that compat behavior and
//! rejects with E-TYPE-INCOMPLETE instead of silently emitting a
//! wrong-sized object.
use super::*;

impl DeclParser {
    pub(super) fn finish_incomplete_array_def(
        &self,
        elem: Box<C11Type>,
        init_tokens: Option<&[Token]>,
        is_extern: bool,
        name: &str,
        span: Range<usize>,
        env: &mut C11TypeEnv,
    ) -> C11Result<C11Type> {
        let Some(tokens) = init_tokens else {
            if is_extern {
                // Interface declaration (C11 6.9.2): the incomplete type stays as
                // declared; a later complete definition owns the object.
                return Ok(C11Type::IncompleteArray(elem));
            }
            return Err(c11_error(
                &self.file,
                span,
                "E-TYPE-INCOMPLETE",
                "type_check",
                format!(
                    "`{name}` has an incomplete array type; a `typedef T name[]` object needs an initializer to complete the definition"
                ),
            ));
        };
        let count =
            count_unsized_array_items(&elem, tokens, &self.file, self.source_len, env).max(1);
        let ty = C11Type::Array(elem, count as u64);
        env.intern_ir(&ty);
        Ok(ty)
    }
}
