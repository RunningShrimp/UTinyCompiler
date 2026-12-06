use super::*;

impl<'a> FnChecker<'a> {
    /// Built-in methods on `BTreeMap`/`HashMap` receivers.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn builtin_map_method(
        &mut self,
        base: &Ty,
        k: &Ty,
        v: &Ty,
        _receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "insert" => {
                let kt = args
                    .first()
                    .map(|a| self.check_expr(a, Some(k)))
                    .unwrap_or(Ty::Error);
                let ku = self.unify(k, &kt).unwrap_or_else(|| kt.clone());
                self.refine_expr(&args[0], &ku);
                let vt = args
                    .get(1)
                    .map(|a| self.check_expr(a, Some(v)))
                    .unwrap_or(Ty::Error);
                let vu = self.unify(v, &vt).unwrap_or_else(|| vt.clone());
                self.refine_expr(&args[1], &vu);
                // Refine the map's own type from the inserted pair (inference).
                let refined_map = match base {
                    Ty::BTreeMap(_, _) => Ty::BTreeMap(Box::new(ku.clone()), Box::new(vu.clone())),
                    _ => Ty::HashMap(Box::new(ku.clone()), Box::new(vu.clone())),
                };
                self.refine_expr(_receiver, &refined_map);
                self.record_call(span, Callee::Builtin(MapInsert));
                return Some(Ty::Option(Box::new(vu)));
            }
            "get" | "get_mut" => {
                let kt = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let want_k = Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(k.clone()),
                };
                if self.unify(&kt, &want_k).is_none()
                    && self.unify(&kt, k).is_none()
                    && !matches!(kt, Ty::Error)
                {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "expected `&{}`, found `{}`",
                            k.display_in(self.prog),
                            kt.display_in(self.prog)
                        ),
                        args.first().map(|a| &a.span).unwrap_or(span),
                        "map keys are looked up by reference",
                    ));
                }
                let mutable = method == "get_mut";
                self.record_call(span, Callee::Builtin(MapGet));
                return Some(Ty::Option(Box::new(Ty::Ref {
                    mutable,
                    lifetime: None,
                    inner: Box::new(v.clone()),
                })));
            }
            "remove" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(MapRemove));
                return Some(Ty::Option(Box::new(v.clone())));
            }
            "contains_key" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(MapContainsKey));
                return Some(Ty::Bool);
            }
            "len" => {
                self.record_call(span, Callee::Builtin(MapLen));
                return Some(Ty::Int(IntKind::Usize));
            }
            "is_empty" => {
                self.record_call(span, Callee::Builtin(MapLen));
                return Some(Ty::Bool);
            }
            "iter" => {
                self.record_call(span, Callee::Builtin(MapIter));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Tuple(vec![
                        Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new(k.clone()),
                        },
                        Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new(v.clone()),
                        },
                    ])),
                    kind: crate::types::IterKind::MapEntries,
                });
            }
            "keys" => {
                self.record_call(span, Callee::Builtin(MapKeys));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(k.clone()),
                    }),
                    kind: crate::types::IterKind::MapKeys,
                });
            }
            "values" => {
                self.record_call(span, Callee::Builtin(MapValues));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(v.clone()),
                    }),
                    kind: crate::types::IterKind::MapValues,
                });
            }
            "entry" => {
                let kt = args
                    .first()
                    .map(|a| self.check_expr(a, Some(k)))
                    .unwrap_or(Ty::Error);
                self.unify_or_report(k, &kt, args.first().map(|a| &a.span).unwrap_or(span));
                self.record_call(span, Callee::Builtin(MapEntry));
                return Some(Ty::MapEntry {
                    is_btree: matches!(base, Ty::BTreeMap(_, _)),
                    key: Box::new(k.clone()),
                    val: Box::new(v.clone()),
                });
            }
            _ => {}
        }
        None
    }

    /// Built-in methods on a `MapEntry` receiver (`or_insert`).
    pub(super) fn builtin_map_entry_method(
        &mut self,
        val: &Ty,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        if method == "or_insert" {
            let t = args
                .first()
                .map(|a| self.check_expr(a, Some(val)))
                .unwrap_or(Ty::Error);
            self.unify_or_report(val, &t, args.first().map(|a| &a.span).unwrap_or(span));
            self.record_call(span, Callee::Builtin(EntryOrInsert));
            return Some(Ty::Ref {
                mutable: true,
                lifetime: None,
                inner: Box::new(val.clone()),
            });
        }
        None
    }
}
