use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Built-in virtual-std method families
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_builtin_method(
        &mut self,
        rt: &Ty,
        base: &Ty,
        _receiver: &Expr,
        method: &str,
        turbofish: &[GenericArg],
        args: &[Expr],
        method_span: &SourceSpan,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        let _ = (method_span, turbofish);
        // Vec<T> methods.
        if let Ty::Vec(elem) = base {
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
                    return Some(Ty::Option(elem.clone()));
                }
                "get" => {
                    let it = args.first().map(|a| self.check_expr(a, None));
                    let _ = it;
                    self.record_call(span, Callee::Builtin(VecGet));
                    return Some(Ty::Option(Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: elem.clone(),
                    })));
                }
                "as_slice" => {
                    self.record_call(span, Callee::Builtin(VecAsSlice));
                    return Some(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(Ty::Slice(elem.clone())),
                    });
                }
                "iter" => {
                    self.record_call(span, Callee::Builtin(VecIter));
                    return Some(Ty::Iter {
                        item: Box::new(Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: elem.clone(),
                        }),
                        kind: super::super::types::IterKind::SliceRef,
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
        }
        // String / &str methods.
        let is_str_like = matches!(base, Ty::String)
            || matches!(rt, Ty::Ref { inner, .. } if matches!(inner.as_ref(), Ty::Str));
        if is_str_like {
            match method {
                "len" => {
                    self.record_call(span, Callee::Builtin(StrLen));
                    return Some(Ty::Int(IntKind::Usize));
                }
                "is_empty" => {
                    self.record_call(span, Callee::Builtin(StrIsEmpty));
                    return Some(Ty::Bool);
                }
                "push" if matches!(base, Ty::String) => {
                    let t = args
                        .first()
                        .map(|a| self.check_expr(a, None))
                        .unwrap_or(Ty::Error);
                    self.unify_or_report(
                        &Ty::Char,
                        &t,
                        args.first().map(|a| &a.span).unwrap_or(span),
                    );
                    self.record_call(span, Callee::Builtin(StrPush));
                    return Some(Ty::Unit);
                }
                "push_str" if matches!(base, Ty::String) => {
                    let str_ref = Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(Ty::Str),
                    };
                    if let Some(a) = args.first() {
                        let t = self.check_expr(a, Some(&str_ref));
                        if !t.is_str_ref() && t != Ty::String && !matches!(t, Ty::Error | Ty::Infer)
                        {
                            self.unify_or_report(&str_ref, &t, &a.span);
                        }
                    }
                    self.record_call(span, Callee::Builtin(StrPushStr));
                    return Some(Ty::Unit);
                }
                "chars" => {
                    self.record_call(span, Callee::Builtin(StrChars));
                    return Some(Ty::Iter {
                        item: Box::new(Ty::Char),
                        kind: super::super::types::IterKind::StrChars,
                    });
                }
                "bytes" => {
                    self.record_call(span, Callee::Builtin(StrBytes));
                    return Some(Ty::Iter {
                        item: Box::new(Ty::Int(IntKind::U8)),
                        kind: super::super::types::IterKind::StrBytes,
                    });
                }
                "split" => {
                    let d = args
                        .first()
                        .map(|a| self.check_expr(a, None))
                        .unwrap_or(Ty::Error);
                    if !d.is_str_ref() && d != Ty::String && !matches!(d, Ty::Error | Ty::Infer) {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!(
                                "expected `&str` delimiter, found `{}`",
                                d.display_in(self.prog)
                            ),
                            args.first().map(|a| &a.span).unwrap_or(span),
                            "pass a string slice delimiter",
                        ));
                    }
                    self.record_call(span, Callee::Builtin(StrSplit));
                    return Some(Ty::Iter {
                        item: Box::new(Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new(Ty::Str),
                        }),
                        kind: super::super::types::IterKind::StrSplit,
                    });
                }
                "parse" => {
                    self.record_call(span, Callee::Builtin(StrParse));
                    return Some(Ty::Result(Box::new(Ty::Infer), Box::new(Ty::String)));
                }
                "as_str" if matches!(base, Ty::String) => {
                    self.record_call(span, Callee::Builtin(StrAsStr));
                    return Some(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(Ty::Str),
                    });
                }
                "to_string" => {
                    self.record_call(span, Callee::Builtin(ToStringMethod));
                    return Some(Ty::String);
                }
                _ => {}
            }
            let prelude = match method {
                "trim" => Some("__std_str_trim"),
                "starts_with" => Some("__std_str_starts_with"),
                "ends_with" => Some("__std_str_ends_with"),
                "contains" => Some("__std_str_contains"),
                "replace" => Some("__std_str_replace"),
                _ => None,
            };
            if let Some(pname) = prelude {
                if let Some(fid) = self.prelude_fn(pname) {
                    return Some(self.check_prelude_method_call(fid, _receiver, args, span));
                }
            }
        }
        // Slices.
        if let Ty::Slice(elem) = base {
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
                        inner: elem.clone(),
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
                            inner: elem.clone(),
                        }),
                        kind: super::super::types::IterKind::SliceRef,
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
        }
        // Maps.
        if let Ty::BTreeMap(k, v) | Ty::HashMap(k, v) = base {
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
                        Ty::BTreeMap(_, _) => {
                            Ty::BTreeMap(Box::new(ku.clone()), Box::new(vu.clone()))
                        }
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
                        inner: k.clone(),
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
                        inner: v.clone(),
                    })));
                }
                "remove" => {
                    if let Some(a) = args.first() {
                        self.check_expr(a, None);
                    }
                    self.record_call(span, Callee::Builtin(MapRemove));
                    return Some(Ty::Option(v.clone()));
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
                                inner: k.clone(),
                            },
                            Ty::Ref {
                                mutable: false,
                                lifetime: None,
                                inner: v.clone(),
                            },
                        ])),
                        kind: super::super::types::IterKind::MapEntries,
                    });
                }
                "keys" => {
                    self.record_call(span, Callee::Builtin(MapKeys));
                    return Some(Ty::Iter {
                        item: Box::new(Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: k.clone(),
                        }),
                        kind: super::super::types::IterKind::MapKeys,
                    });
                }
                "values" => {
                    self.record_call(span, Callee::Builtin(MapValues));
                    return Some(Ty::Iter {
                        item: Box::new(Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: v.clone(),
                        }),
                        kind: super::super::types::IterKind::MapValues,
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
                        key: k.clone(),
                        val: v.clone(),
                    });
                }
                _ => {}
            }
        }
        // Map Entry.
        if let Ty::MapEntry { val, .. } = base {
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
                    inner: val.clone(),
                });
            }
        }
        // Option<T>.
        if let Ty::Option(inner) = base {
            let opt_of = |t: Ty| Ty::Option(Box::new(t));
            match method {
                "unwrap" => {
                    self.record_call(span, Callee::Builtin(OptionUnwrap));
                    return Some((**inner).clone());
                }
                "expect" => {
                    if let Some(a) = args.first() {
                        self.check_expr(a, None);
                    }
                    self.record_call(span, Callee::Builtin(OptionExpect));
                    return Some((**inner).clone());
                }
                "unwrap_or" => {
                    let t = args
                        .first()
                        .map(|a| self.check_expr(a, Some(inner)))
                        .unwrap_or(Ty::Error);
                    self.unify_or_report(inner, &t, args.first().map(|a| &a.span).unwrap_or(span));
                    self.record_call(span, Callee::Builtin(OptionUnwrapOr));
                    return Some((**inner).clone());
                }
                "unwrap_or_else" => {
                    let ft = Ty::Closure {
                        params: Vec::new(),
                        ret: Box::new((**inner).clone()),
                        is_move: false,
                    };
                    if let Some(a) = args.first() {
                        self.check_expr(a, Some(&ft));
                    }
                    self.record_call(span, Callee::Builtin(OptionUnwrapOrElse));
                    return Some((**inner).clone());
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
                        params: vec![(**inner).clone()],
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
                        params: vec![(**inner).clone()],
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
                    return Some(Ty::Result(inner.clone(), Box::new(et)));
                }
                "as_ref" => {
                    self.record_call(span, Callee::Builtin(OptionAsRef));
                    return Some(opt_of(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: inner.clone(),
                    }));
                }
                _ => {}
            }
        }
        // Result<T, E>.
        if let Ty::Result(ok, err) = base {
            match method {
                "unwrap" => {
                    self.record_call(span, Callee::Builtin(ResultUnwrap));
                    return Some((**ok).clone());
                }
                "expect" => {
                    if let Some(a) = args.first() {
                        self.check_expr(a, None);
                    }
                    self.record_call(span, Callee::Builtin(ResultExpect));
                    return Some((**ok).clone());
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
                        params: vec![(**ok).clone()],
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
                    return Some(Ty::Result(Box::new(mapped), err.clone()));
                }
                "map_err" => {
                    let ft = Ty::Closure {
                        params: vec![(**err).clone()],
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
                    return Some(Ty::Result(ok.clone(), Box::new(mapped)));
                }
                "and_then" => {
                    let ft = Ty::Closure {
                        params: vec![(**ok).clone()],
                        ret: Box::new(Ty::Result(Box::new(Ty::Infer), err.clone())),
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
                    return Some(Ty::Result(Box::new(mapped), err.clone()));
                }
                _ => {}
            }
        }
        // Rc<T> (and auto-deref into `RefCell<T>` for `borrow`/`borrow_mut`).
        if let Ty::Rc(inner) = base {
            if method == "clone" {
                self.record_call(span, Callee::Builtin(CloneMethod));
                return Some(Ty::Rc(inner.clone()));
            }
            if let Ty::RefCell(cell_inner) = inner.as_ref() {
                match method {
                    "borrow" => {
                        self.record_call(span, Callee::Builtin(RefCellBorrow));
                        return Some(Ty::RefGuard {
                            mutable: false,
                            elem: cell_inner.clone(),
                        });
                    }
                    "borrow_mut" => {
                        self.record_call(span, Callee::Builtin(RefCellBorrowMut));
                        return Some(Ty::RefGuard {
                            mutable: true,
                            elem: cell_inner.clone(),
                        });
                    }
                    _ => {}
                }
            }
        }
        // RefCell<T>.
        if let Ty::RefCell(inner) = base {
            match method {
                "borrow" => {
                    self.record_call(span, Callee::Builtin(RefCellBorrow));
                    return Some(Ty::RefGuard {
                        mutable: false,
                        elem: inner.clone(),
                    });
                }
                "borrow_mut" => {
                    self.record_call(span, Callee::Builtin(RefCellBorrowMut));
                    return Some(Ty::RefGuard {
                        mutable: true,
                        elem: inner.clone(),
                    });
                }
                _ => {}
            }
        }
        // Iterators.
        if let Ty::Iter { item, kind } = base {
            return self.try_iterator_method(item, kind, method, args, span, expected);
        }
        // Generic `.clone()` on cloneable types (incl. type params with a Clone bound).
        if method == "clone" && args.is_empty() && self.ty_has_trait(base, "Clone") {
            self.record_call(span, Callee::Builtin(CloneMethod));
            return Some(base.clone());
        }
        None
    }
}
