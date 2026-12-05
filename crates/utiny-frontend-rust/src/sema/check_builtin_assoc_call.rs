use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    /// Built-in associated fn calls (`String::from`, `Vec::new`, ...).
    pub(super) fn check_builtin_assoc_call(
        &mut self,
        b: BuiltinMethod,
        args: &[Expr],
        span: &SourceSpan,
        expected: Option<&Ty>,
        callee_span: &SourceSpan,
    ) -> Ty {
        use BuiltinMethod::*;
        match b {
            StrNew => {
                self.record_call(span, Callee::Builtin(StrNew));
                Ty::String
            }
            StrFrom => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let _ = t;
                self.record_call(span, Callee::Builtin(StrFrom));
                Ty::String
            }
            VecNew | VecWithCapacity => {
                if matches!(b, VecWithCapacity) {
                    if let Some(a) = args.first() {
                        self.check_expr(a, None);
                    }
                }
                let elem = match expected {
                    Some(Ty::Vec(e)) => (**e).clone(),
                    _ => Ty::Infer,
                };
                self.record_call(span, Callee::Builtin(b));
                Ty::Vec(Box::new(elem))
            }
            MapNew => {
                let recorded = self
                    .out
                    .default_ctor_tys
                    .get(&span_key(callee_span))
                    .cloned();
                let (k, v) = match expected {
                    Some(Ty::BTreeMap(k, v)) => ((**k).clone(), (**v).clone()),
                    Some(Ty::HashMap(k, v)) => ((**k).clone(), (**v).clone()),
                    _ => (Ty::Infer, Ty::Infer),
                };
                self.record_call(span, Callee::Builtin(MapNew));
                let want_hash = matches!(expected, Some(Ty::HashMap(_, _)))
                    || (expected.is_none() && matches!(recorded, Some(Ty::HashMap(_, _))));
                if want_hash {
                    Ty::HashMap(Box::new(k), Box::new(v))
                } else {
                    Ty::BTreeMap(Box::new(k), Box::new(v))
                }
            }
            RcNew => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                self.record_call(span, Callee::Builtin(RcNew));
                Ty::Rc(Box::new(t))
            }
            RcClone => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let t = peel_refs_ty(&t);
                let inner = match &t {
                    Ty::Rc(i) => (**i).clone(),
                    _ => Ty::Infer,
                };
                self.record_call(span, Callee::Builtin(RcClone));
                Ty::Rc(Box::new(inner))
            }
            RcStrongCount => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(RcStrongCount));
                Ty::Int(IntKind::Usize)
            }
            RefCellNew => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                self.record_call(span, Callee::Builtin(RefCellNew));
                Ty::RefCell(Box::new(t))
            }
            BoxNew => {
                // `dyn Trait` expectations apply to the Box result, not the wrapped value.
                let inner_expected = match expected {
                    Some(Ty::Box(e)) if !matches!(e.as_ref(), Ty::DynTrait { .. }) => {
                        Some((**e).clone())
                    }
                    _ => None,
                };
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, inner_expected.as_ref()))
                    .unwrap_or(Ty::Error);
                self.record_call(span, Callee::Builtin(BoxNew));
                Ty::Box(Box::new(t))
            }
            DefaultCtor => {
                let t = expected
                    .cloned()
                    .or_else(|| {
                        self.out
                            .default_ctor_tys
                            .get(&span_key(callee_span))
                            .cloned()
                    })
                    .unwrap_or(Ty::Infer);
                self.record_call(span, Callee::Builtin(DefaultCtor));
                t
            }
            MemDrop => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(MemDrop));
                Ty::Unit
            }
            _ => Ty::Error,
        }
    }
}
