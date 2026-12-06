use super::*;

// ============================================================================
// Identifier resolution
// ============================================================================
mod qualified;
mod unqualified;

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn ident(&mut self, qn: &QualifiedName, span: &Span) -> CheckedExpr {
        // Single unqualified name: locals, params, captures
        if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
            let name = &qn.segments[0].name;
            return self.ident_unqualified(name, qn, span);
        }
        self.ident_qualified(qn, span)
    }
}
