use super::*;

impl<'a> FnChecker<'a> {
    /// Built-in methods on a `Result<T, E>` receiver.
    pub(super) fn builtin_result_method(
        &mut self,
        ok: &Ty,
        err: &Ty,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "unwrap" => {
                self.record_call(span, Callee::Builtin(ResultUnwrap));
                return Some(ok.clone());
            }
            "expect" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(ResultExpect));
                return Some(ok.clone());
            }
            "is_ok" => {
                self.record_call(span, Callee::Builtin(ResultIsOk));
                return Some(Ty::Bool);
            }
            "is_err" => {
                self.record_call(span, Callee::Builtin(ResultIsErr));
                return Some(Ty::Bool);
            }
            "map" => {
                let ft = Ty::Closure {
                    params: vec![ok.clone()],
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
                self.record_call(span, Callee::Builtin(ResultMap));
                return Some(Ty::Result(Box::new(mapped), Box::new(err.clone())));
            }
            "map_err" => {
                let ft = Ty::Closure {
                    params: vec![err.clone()],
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
                self.record_call(span, Callee::Builtin(ResultMapErr));
                return Some(Ty::Result(Box::new(ok.clone()), Box::new(mapped)));
            }
            "and_then" => {
                let ft = Ty::Closure {
                    params: vec![ok.clone()],
                    ret: Box::new(Ty::Result(Box::new(Ty::Infer), Box::new(err.clone()))),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        if let Ty::Result(t, _) = *ret {
                            mapped = *t;
                        }
                    }
                }
                self.record_call(span, Callee::Builtin(ResultAndThen));
                return Some(Ty::Result(Box::new(mapped), Box::new(err.clone())));
            }
            _ => {}
        }
        None
    }
}
