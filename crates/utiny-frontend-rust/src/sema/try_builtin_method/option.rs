use super::*;

impl<'a> FnChecker<'a> {
    /// Built-in methods on an `Option<T>` receiver.
    pub(super) fn builtin_option_method(
        &mut self,
        inner: &Ty,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        let opt_of = |t: Ty| Ty::Option(Box::new(t));
        match method {
            "unwrap" => {
                self.record_call(span, Callee::Builtin(OptionUnwrap));
                return Some(inner.clone());
            }
            "expect" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(OptionExpect));
                return Some(inner.clone());
            }
            "unwrap_or" => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, Some(inner)))
                    .unwrap_or(Ty::Error);
                self.unify_or_report(inner, &t, args.first().map(|a| &a.span).unwrap_or(span));
                self.record_call(span, Callee::Builtin(OptionUnwrapOr));
                return Some(inner.clone());
            }
            "unwrap_or_else" => {
                let ft = Ty::Closure {
                    params: Vec::new(),
                    ret: Box::new(inner.clone()),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(OptionUnwrapOrElse));
                return Some(inner.clone());
            }
            "is_some" => {
                self.record_call(span, Callee::Builtin(OptionIsSome));
                return Some(Ty::Bool);
            }
            "is_none" => {
                self.record_call(span, Callee::Builtin(OptionIsNone));
                return Some(Ty::Bool);
            }
            "map" => {
                let ft = Ty::Closure {
                    params: vec![inner.clone()],
                    ret: Box::new(Ty::Infer),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        mapped = *ret;
                    }
                }
                self.record_call(span, Callee::Builtin(OptionMap));
                return Some(opt_of(mapped));
            }
            "and_then" => {
                let ft = Ty::Closure {
                    params: vec![inner.clone()],
                    ret: Box::new(Ty::Option(Box::new(Ty::Infer))),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        if let Ty::Option(t) = *ret {
                            mapped = *t;
                        }
                    }
                }
                self.record_call(span, Callee::Builtin(OptionAndThen));
                return Some(opt_of(mapped));
            }
            "ok_or" => {
                let et = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                self.record_call(span, Callee::Builtin(OptionOkOr));
                return Some(Ty::Result(Box::new(inner.clone()), Box::new(et)));
            }
            "as_ref" => {
                self.record_call(span, Callee::Builtin(OptionAsRef));
                return Some(opt_of(Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(inner.clone()),
                }));
            }
            _ => {}
        }
        None
    }
}
