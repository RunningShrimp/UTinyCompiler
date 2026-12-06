use super::*;
use crate::ast::Keyword;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_call(
        &mut self,
        expr: &Expr,
        func: &Expr,
        args: &[Expr],
        keywords: &[Keyword],
    ) -> PyType {
        // Check unsupported builtin calls (`eval`, `exec`, `compile`, `__import__`, `open`)
        if let ExprKind::Name(fname) = &func.kind {
            if UNSUPPORTED_BUILTINS.contains(&fname.as_str())
                && !self.is_bound_in_user_scopes(fname)
            {
                self.proj.push_unsupported(
                    &self.pm.file,
                    expr.span.clone(),
                    format!("builtin `{fname}()` is excluded from deterministic offline `py3/0.1`"),
                    "replace dynamic execution or host file IO with deterministic pure Python code",
                );
                for a in args {
                    self.check_expr(a);
                }
                for kw in keywords {
                    self.check_expr(&kw.value);
                }
                return PyType::Error;
            }
        }

        let _fty = self.check_expr(func);
        let mut arg_tys = Vec::with_capacity(args.len());
        let mut has_starred = false;
        for a in args {
            if matches!(a.kind, ExprKind::Starred(_)) {
                has_starred = true;
            }
            arg_tys.push((self.check_expr(a), a.span.clone()));
        }
        let mut kw_tys = Vec::with_capacity(keywords.len());
        let mut has_double_star = false;
        for kw in keywords {
            if kw.name.is_none() {
                has_double_star = true;
            }
            kw_tys.push((kw.name.clone(), self.check_expr(&kw.value), kw.span.clone()));
        }

        if let ExprKind::Name(fname) = &func.kind {
            // Check builtin return types for common constructors
            match fname.as_str() {
                "int" | "len" | "ord" | "hash" | "id" => return PyType::Int,
                "float" => return PyType::Float,
                "bool" | "isinstance" | "issubclass" | "callable" | "hasattr" | "any" | "all" => {
                    return PyType::Bool;
                }
                "str" | "repr" | "chr" | "hex" | "bin" | "oct" | "ascii" => {
                    return PyType::Str;
                }
                "bytes" => return PyType::Bytes,
                "list" => return PyType::List(Box::new(PyType::Any)),
                "dict" => {
                    return PyType::Dict(Box::new(PyType::Any), Box::new(PyType::Any));
                }
                "set" | "frozenset" => return PyType::Set(Box::new(PyType::Any)),
                "tuple" => return PyType::Tuple(vec![PyType::Any], true),
                _ => {}
            }
            // Look up known function signature in current module or imported funcs
            let sig_opt = self
                .proj
                .mod_funcs
                .get(&self.pm.module_id)
                .and_then(|m| m.get(fname))
                .cloned()
                .or_else(|| self.imported_funcs.get(fname).cloned());
            if let Some(sig) = sig_opt {
                if !sig.is_decorated && !has_starred && !has_double_star {
                    self.check_call_against_sig(&sig, &expr.span, &arg_tys, &kw_tys);
                }
                return if sig.is_generator {
                    PyType::Any
                } else {
                    sig.return_type
                };
            }
            if self.proj.classes.contains_key(fname) {
                return PyType::Class(fname.clone());
            }
        }
        PyType::Any
    }
}
