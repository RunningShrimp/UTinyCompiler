use super::*;

/// Block-scope enumerator bindings and visible lookup (C11 6.2.1).
impl C11TypeEnv {
    pub(crate) fn push_local_enum_scope(&mut self) {
        self.local_enum_scopes.push(BTreeMap::new());
    }

    pub(crate) fn pop_local_enum_scope(&mut self) {
        self.local_enum_scopes.pop();
    }

    /// Visible enumerator lookup: block-scope declarations innermost first,
    /// then the file-scope table.
    pub(crate) fn lookup_enum_const(&self, name: &str) -> Option<(C11Type, i128)> {
        self.local_enum_scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).map(|(ty, val, _)| (ty.clone(), *val)))
            .or_else(|| {
                self.enum_consts
                    .get(name)
                    .map(|(ty, val)| (ty.clone(), *val))
            })
    }

    /// Innermost block-scope enumerator binding:
    /// `(scope layer, declaration span start, type, value)`.
    pub(crate) fn local_enum_binding(&self, name: &str) -> Option<(usize, usize, C11Type, i128)> {
        self.local_enum_scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(layer, scope)| {
                scope
                    .get(name)
                    .map(|(ty, val, span)| (layer, *span, ty.clone(), *val))
            })
    }

    pub(crate) fn local_enum_decl_start(&self, name: &str) -> Option<(usize, usize)> {
        self.local_enum_binding(name)
            .map(|(layer, span, _, _)| (layer, span))
    }
}
