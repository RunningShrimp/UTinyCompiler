use super::*;

impl<'a> FnChecker<'a> {
    /// Built-in methods on `String`/`&str` receivers.
    pub(super) fn builtin_str_method(
        &mut self,
        base: &Ty,
        _receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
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
                self.unify_or_report(&Ty::Char, &t, args.first().map(|a| &a.span).unwrap_or(span));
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
                    if !t.is_str_ref() && t != Ty::String && !matches!(t, Ty::Error | Ty::Infer) {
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
                    kind: crate::types::IterKind::StrChars,
                });
            }
            "bytes" => {
                self.record_call(span, Callee::Builtin(StrBytes));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Int(IntKind::U8)),
                    kind: crate::types::IterKind::StrBytes,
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
                    kind: crate::types::IterKind::StrSplit,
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
        None
    }
}
