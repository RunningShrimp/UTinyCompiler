use super::*;
use crate::ast::Alias;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_import_from(
        &mut self,
        level: &usize,
        module: &Option<String>,
        names: &[Alias],
    ) {
        let is_future = *level == 0 && module.as_deref() == Some("__future__");
        let resolved_mod = resolve_relative_module(
            &self.pm.module_id,
            self.pm.is_pkg_init,
            *level,
            module.as_deref(),
        );
        for a in names {
            if a.name == "*" {
                if let Some(ref target) = resolved_mod {
                    if let Some(exps) = self.proj.mod_exports.get(target).cloned() {
                        for sym in exps {
                            if !sym.starts_with('_') {
                                self.bind_var(
                                    &sym,
                                    PyType::Any,
                                    false,
                                    a.span.clone(),
                                    None,
                                    false,
                                    false,
                                    None,
                                );
                            }
                        }
                    }
                }
                continue;
            }
            let bound = a.asname.clone().unwrap_or_else(|| a.name.clone());
            let is_exempt = is_future || self.pm.is_pkg_init || self.all_exports.contains(&bound);
            let mut sym_ty = PyType::Any;
            if let Some(ref target) = resolved_mod {
                if let Some(sig) = self
                    .proj
                    .mod_funcs
                    .get(target)
                    .and_then(|m| m.get(&a.name))
                    .cloned()
                {
                    self.imported_funcs.insert(bound.clone(), sig);
                    sym_ty = PyType::Callable;
                }
            }
            self.bind_var(
                &bound,
                sym_ty,
                false,
                a.span.clone(),
                None,
                false,
                !is_exempt,
                None,
            );
        }
    }
}
