use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    /// Iterator adapter/consumer method typing.
    pub(super) fn try_iterator_method(
        &mut self,
        item: &Ty,
        _kind: &super::super::types::IterKind,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Option<Ty> {
        use super::super::types::IterKind as IK;
        let iter_of = |item: Ty| Ty::Iter {
            item: Box::new(item),
            kind: IK::Adapter,
        };
        let ref_item = || Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(item.clone()),
        };
        match method {
            "next" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterNext));
                Some(Ty::Option(Box::new(item.clone())))
            }
            "map" => {
                let ft = Ty::Closure {
                    params: vec![item.clone()],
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
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterMap));
                Some(iter_of(mapped))
            }
            "filter" => {
                let ft = Ty::Closure {
                    params: vec![ref_item()],
                    ret: Box::new(Ty::Bool),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterFilter));
                Some(iter_of(item.clone()))
            }
            "filter_map" => {
                let ft = Ty::Closure {
                    params: vec![item.clone()],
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
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterFilterMap));
                Some(iter_of(mapped))
            }
            "enumerate" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterEnumerate));
                Some(iter_of(Ty::Tuple(vec![
                    Ty::Int(IntKind::Usize),
                    item.clone(),
                ])))
            }
            "zip" => {
                let other = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let other_item = match &other {
                    Ty::Iter { item, .. } => (**item).clone(),
                    Ty::Vec(e) => Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: e.clone(),
                    },
                    Ty::Ref { inner, .. } => match inner.as_ref() {
                        Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new((**e).clone()),
                        },
                        _ => Ty::Infer,
                    },
                    Ty::Range { elem, .. } => (**elem).clone(),
                    _ => Ty::Infer,
                };
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterZip));
                Some(iter_of(Ty::Tuple(vec![item.clone(), other_item])))
            }
            "take" | "skip" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                let b = if method == "take" {
                    BuiltinMethod::IterTake
                } else {
                    BuiltinMethod::IterSkip
                };
                self.record_call(span, Callee::Builtin(b));
                Some(iter_of(item.clone()))
            }
            "rev" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterRev));
                Some(iter_of(item.clone()))
            }
            "copied" => {
                let inner = match item {
                    Ty::Ref { inner, .. } => (**inner).clone(),
                    _ => item.clone(),
                };
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterCopied));
                Some(iter_of(inner))
            }
            "fold" => {
                let acc_ty = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let ft = Ty::Closure {
                    params: vec![acc_ty.clone(), item.clone()],
                    ret: Box::new(acc_ty.clone()),
                    is_move: false,
                };
                if let Some(f) = args.get(1) {
                    self.check_expr(f, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterFold));
                Some(acc_ty)
            }
            "sum" | "product" => {
                let b = if method == "sum" {
                    BuiltinMethod::IterSum
                } else {
                    BuiltinMethod::IterProduct
                };
                self.record_call(span, Callee::Builtin(b));
                let out = match expected {
                    Some(t) => t.clone(),
                    _ => match item {
                        Ty::Ref { inner, .. } => (**inner).clone(),
                        _ => item.clone(),
                    },
                };
                Some(out)
            }
            "any" | "all" => {
                let ft = Ty::Closure {
                    params: vec![item.clone()],
                    ret: Box::new(Ty::Bool),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                let b = if method == "any" {
                    BuiltinMethod::IterAny
                } else {
                    BuiltinMethod::IterAll
                };
                self.record_call(span, Callee::Builtin(b));
                Some(Ty::Bool)
            }
            "find" => {
                let ft = Ty::Closure {
                    params: vec![ref_item()],
                    ret: Box::new(Ty::Bool),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterFind));
                Some(Ty::Option(Box::new(item.clone())))
            }
            "position" => {
                let ft = Ty::Closure {
                    params: vec![item.clone()],
                    ret: Box::new(Ty::Bool),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterPosition));
                Some(Ty::Option(Box::new(Ty::Int(IntKind::Usize))))
            }
            "count" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterCount));
                Some(Ty::Int(IntKind::Usize))
            }
            "collect" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterCollect));
                let out = match expected {
                    Some(t) => t.clone(),
                    _ => Ty::Vec(Box::new(item.clone())),
                };
                Some(out)
            }
            _ => None,
        }
    }

    /// Looks up a prelude helper fn by name.
    pub(super) fn prelude_fn(&self, name: &str) -> Option<FnId> {
        let module: ModPath = PRELUDE_MOD.iter().map(|s| (*s).to_owned()).collect();
        self.prog
            .modules
            .get(&module)
            .and_then(|s| s.fns.get(name))
            .copied()
    }
}
