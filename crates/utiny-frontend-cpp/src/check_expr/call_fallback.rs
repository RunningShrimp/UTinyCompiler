//! [temp.deduct] implicit-instantiation fallback for `call_named`.
//!
//! When overload resolution misses but a function template of the same name
//! exists, the first resolve was speculative: deduce a fresh instance from
//! the call arguments and re-emit the NoMatch diagnostic only if deduction
//! also fails (C++ [over.match.funcs] / [temp.deduct]).

use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn deduce_fresh_instance(
        &mut self,
        name: &str,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        let Some(defs) = self.s.func_templates.get(name).cloned() else {
            return self.error_expr(span);
        };
        let tys = args
            .iter()
            .map(|a| a.ty.display())
            .collect::<Vec<_>>()
            .join(", ");
        let r2 = self.instantiate_func_template(name, &defs, args, span, &[]);
        if matches!(r2.ty, CppType::Error) {
            self.emit_no_match(name, span, &tys);
        }
        r2
    }
}
