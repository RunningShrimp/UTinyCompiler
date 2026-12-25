//! Which binding a name resolves to for the sizeless `extern T name[]`
//! placeholder checks (r19-c1h).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// True when `name`'s innermost visible binding is the file-scope
    /// declaration (not a parameter or block-scope local, including a
    /// `static` local) and that declaration is a sizeless `extern T name[]`.
    ///
    /// `scopes[0]` holds parameters, file-scope bindings and body-level
    /// locals alike, so the layer number alone does not identify the
    /// file-scope binding; the visible declaration start must match a
    /// file-scope `GlobalVarDecl`.
    pub(super) fn binding_is_file_scope_unsized_extern(&self, name: &str) -> bool {
        if !self.env.global_unsized_externs.contains(name) {
            return false;
        }
        let Some((_, declaration_start)) = self.local_binding_rank(name) else {
            return false;
        };
        self.symbols
            .globals
            .iter()
            .any(|gv| gv.name.as_str() == name && gv.span.start == declaration_start)
    }
}
