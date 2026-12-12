//! Variable-template constant folding shared by the `Ident` and `Call`
//! arms of the constexpr evaluator (N-64).
use super::*;

impl Sema<'_> {
    /// Probe `qn` with template arguments stripped: if the bare name is a
    /// registered constexpr variable template, lazily re-fold its init
    /// under the active substitutions.
    pub(super) fn fold_var_template(
        &mut self,
        qn: &QualifiedName,
        locals: &BTreeMap<String, ConstVal>,
        steps: &mut usize,
    ) -> Option<ConstVal> {
        let bare = QualifiedName {
            global: qn.global,
            segments: qn
                .segments
                .iter()
                .map(|seg| {
                    let mut seg2 = seg.clone();
                    seg2.template_args = Vec::new();
                    seg2
                })
                .collect(),
            span: qn.span.clone(),
        };
        for cand in self.candidate_qualified_names(&bare) {
            if let Some(gv) = self.global_vars.get(&cand).cloned() {
                if gv.is_constexpr {
                    if let Some(crate::ast::VarInit::Assign(ref ie)) = gv.raw_init {
                        if let Some(cv) =
                            self.eval_const_inner(ie, locals, steps, &mut BTreeMap::new())
                        {
                            return Some(cv);
                        }
                    }
                }
            }
        }
        None
    }
}
