//! K-14: block-scope `typedef` declarations (C11 6.7p1, 6.2.1).
//!
//! The alias joins a dedicated scope stack (`env.local_typedef_scopes`)
//! mirrored per block, so type-name resolution stays block-scoped instead of
//! leaking into `env.typedefs`, which is the file-scope namespace.
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Registers one declarator of a block-scope `typedef` in the innermost
    /// type-name scope. Initializers are rejected (C11 6.7p1 grammar).
    /// `fn_type` is whether the declarator declared a function type (W9M-4b).
    pub(super) fn declare_block_typedef(
        &mut self,
        name: String,
        ty: C11Type,
        fn_type: bool,
        quals: Qualifiers,
    ) -> C11Result<()> {
        if self.peek_sym("=") {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-DECLARATION",
                "type_check",
                format!("typedef '{name}' cannot have an initializer"),
            ));
        }
        if let Some(scope) = self.env.local_typedef_scopes.last_mut() {
            scope.insert(name, TypedefBinding { ty, fn_type, quals });
        }
        Ok(())
    }
}
