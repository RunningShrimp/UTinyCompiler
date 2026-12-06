use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_subscript(&mut self, value: &Expr, slice: &Expr) -> PyType {
        let vty = self.check_expr(value);
        let _sty = self.check_expr(slice);
        // Check compile-time constant bounds on known fixed-length literal sequences
        if !self.try_catches_exception(&["IndexError", "LookupError", "Exception", "BaseException"])
        {
            if let Some(idx) = eval_const_i64(slice) {
                if let Some((seq_len, def_span)) = self.known_const_seq_len(value) {
                    let len_i = seq_len as i64;
                    let adj = if idx < 0 { len_i + idx } else { idx };
                    if adj < 0 || adj >= len_i {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-PY-CONST-BOUNDS",
                            "type_check",
                            format!(
                                "constant index {idx} is out of bounds for sequence of length {seq_len}"
                            ),
                            SourceSpan {
                                file: self.pm.file.clone(),
                                start: slice.span.start,
                                end: slice.span.end,
                            },
                            format!("use an index in range [-{seq_len}, {seq_len})"),
                        );
                        diag.related.push(RelatedSpan::new(
                            self.pm.file.clone(),
                            def_span.start,
                            def_span.end,
                            format!("fixed-length literal sequence (len={seq_len}) defined here"),
                        ));
                        self.proj.bag.push_boxed(diag);
                    }
                }
            }
        }
        if matches!(slice.kind, ExprKind::Slice { .. }) {
            return vty;
        }
        match vty {
            PyType::List(t) => *t,
            PyType::Dict(_, v) => *v,
            PyType::Str => PyType::Str,
            PyType::Bytes => PyType::Int,
            PyType::Tuple(ts, false) => {
                if let Some(idx) = eval_const_i64(slice) {
                    let l = ts.len() as i64;
                    let adj = if idx < 0 { l + idx } else { idx };
                    if adj >= 0 && adj < l {
                        return ts[adj as usize].clone();
                    }
                }
                PyType::Any
            }
            PyType::Tuple(ts, true) => ts.first().cloned().unwrap_or(PyType::Any),
            _ => PyType::Any,
        }
    }
}
