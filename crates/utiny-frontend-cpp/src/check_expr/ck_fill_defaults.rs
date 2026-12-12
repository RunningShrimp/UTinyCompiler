use super::*;
use crate::ast::FuncDecl;

impl<'s, 'a> Ck<'s, 'a> {
    /// N-33 [dcl.fct.default]: check parameter default expressions with the
    /// full function environment and publish them on the MethodInfo —
    /// in-class registration runs before any expression environment exists,
    /// so `MethodInfo.default_args` starts empty and member calls cannot
    /// fill omitted trailing arguments.
    pub(crate) fn fill_param_defaults(&mut self, decl: &FuncDecl, method: Option<(&str, usize)>) {
        let Some((cname, midx)) = method else {
            return;
        };
        let defaults: Vec<Option<CheckedExpr>> = decl
            .params
            .iter()
            .map(|p| p.default.as_ref().map(|d| self.expr(d)))
            .collect();
        let Some(ci) = self.s.classes.get_mut(cname) else {
            return;
        };
        let Some(mi) = ci.methods.get_mut(midx) else {
            return;
        };
        if mi.default_args.is_empty() {
            mi.default_args = defaults;
        }
    }
}
