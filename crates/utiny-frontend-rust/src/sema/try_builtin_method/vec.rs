use super::*;

impl<'a> FnChecker<'a> {
    /// Built-in methods on a `Vec<T>` receiver.
    pub(super) fn builtin_vec_method(
        &mut self,
        elem: &Ty,
        _receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        let res: Option<(BuiltinMethod, Ty)> = match method {
            "len" => Some((VecLen, Ty::Int(IntKind::Usize))),
            "is_empty" => Some((VecLen, Ty::Bool)),
            "push" => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, Some(elem)))
                    .unwrap_or(Ty::Error);
                self.unify_or_report(elem, &t, args.first().map(|a| &a.span).unwrap_or(span));
                self.record_call(span, Callee::Builtin(VecPush));
                return Some(Ty::Unit);
            }
            "pop" => {
                self.record_call(span, Callee::Builtin(VecPop));
                return Some(Ty::Option(Box::new(elem.clone())));
            }
            "get" => {
                let it = args.first().map(|a| self.check_expr(a, None));
                let _ = it;
                self.record_call(span, Callee::Builtin(VecGet));
                return Some(Ty::Option(Box::new(Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(elem.clone()),
                })));
            }
            "as_slice" => {
                self.record_call(span, Callee::Builtin(VecAsSlice));
                return Some(Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Slice(Box::new(elem.clone()))),
                });
            }
            "iter" => {
                self.record_call(span, Callee::Builtin(VecIter));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(elem.clone()),
                    }),
                    kind: crate::types::IterKind::SliceRef,
                });
            }
            "swap" => {
                for a in args {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(SliceSwap));
                return Some(Ty::Unit);
            }
            _ => None,
        };
        if let Some((b, t)) = res {
            self.record_call(span, Callee::Builtin(b));
            return Some(t);
        }
        // Prelude-delegated Vec methods.
        let prelude = match method {
            "sort" => Some("__std_vec_sort"),
            "reverse" => Some("__std_vec_reverse"),
            "contains" => Some("__std_vec_contains"),
            "is_empty" => Some("__std_vec_is_empty"),
            "clear" => Some("__std_vec_clear"),
            "extend" => Some("__std_vec_extend"),
            _ => None,
        };
        if let Some(pname) = prelude {
            if let Some(fid) = self.prelude_fn(pname) {
                return Some(self.check_prelude_method_call(fid, _receiver, args, span));
            }
        }
        None
    }
}
