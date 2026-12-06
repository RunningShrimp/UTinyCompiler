use super::*;

impl<'a> FnChecker<'a> {
    /// Built-in methods on a slice receiver.
    pub(super) fn builtin_slice_method(
        &mut self,
        elem: &Ty,
        rt: &Ty,
        _receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "len" => {
                self.record_call(span, Callee::Builtin(SliceLen));
                return Some(Ty::Int(IntKind::Usize));
            }
            "is_empty" => {
                self.record_call(span, Callee::Builtin(SliceLen));
                return Some(Ty::Bool);
            }
            "get" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                let mutable = matches!(rt, Ty::Ref { mutable: true, .. });
                self.record_call(span, Callee::Builtin(SliceGet));
                return Some(Ty::Option(Box::new(Ty::Ref {
                    mutable,
                    lifetime: None,
                    inner: Box::new(elem.clone()),
                })));
            }
            "swap" => {
                for a in args {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(SliceSwap));
                return Some(Ty::Unit);
            }
            "iter" => {
                self.record_call(span, Callee::Builtin(SliceIter));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(elem.clone()),
                    }),
                    kind: crate::types::IterKind::SliceRef,
                });
            }
            _ => {}
        }
        let prelude = match method {
            "contains" => Some("__std_slice_contains"),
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
