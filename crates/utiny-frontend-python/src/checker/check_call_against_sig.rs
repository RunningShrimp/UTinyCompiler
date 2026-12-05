use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_call_against_sig(
        &mut self,
        sig: &FuncSig,
        call_span: &Span,
        pos_args: &[(PyType, Span)],
        kw_args: &[(Option<String>, PyType, Span)],
    ) {
        let mut bound: BTreeSet<String> = BTreeSet::new();
        let max_pos = sig.pos_params.len();

        if !sig.has_vararg && pos_args.len() > max_pos {
            self.emit_call_err(
                call_span,
                format!(
                    "`{}` takes at most {max_pos} positional argument(s), but {} were given",
                    sig.name,
                    pos_args.len()
                ),
                sig,
            );
        }

        for (idx, (aty, aspan)) in pos_args.iter().enumerate() {
            if let Some((pname, pty, _)) = sig.pos_params.get(idx) {
                bound.insert(pname.clone());
                if !self.proj.is_compatible(aty, pty) {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-PY-CALL-ARGS",
                        "type_check",
                        format!(
                            "argument `{pname}` to `{}` has incompatible type `{}`; expected `{}`",
                            sig.name,
                            aty.display(),
                            pty.display()
                        ),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: aspan.start,
                            end: aspan.end,
                        },
                        format!("pass a value compatible with `{}`", pty.display()),
                    );
                    diag.expected = Some(Box::new(pty.display().into()));
                    diag.actual = Some(Box::new(aty.display().into()));
                    diag.related.push(RelatedSpan::new(
                        sig.file.clone(),
                        sig.span.start,
                        sig.span.end,
                        format!("function `{}` defined here", sig.name),
                    ));
                    self.proj.bag.push_boxed(diag);
                }
            }
        }

        for (kname_opt, kty, kspan) in kw_args {
            let Some(kname) = kname_opt else {
                continue;
            };
            if bound.contains(kname) {
                self.emit_call_err(
                    kspan,
                    format!("`{}` got multiple values for argument `{kname}`", sig.name),
                    sig,
                );
                continue;
            }
            if let Some((pos_idx, (_, pty, _))) = sig
                .pos_params
                .iter()
                .enumerate()
                .find(|(_, (pn, _, _))| pn == kname)
            {
                if pos_idx < sig.posonly_count && !sig.has_kwarg {
                    self.emit_call_err(
                        kspan,
                        format!(
                            "`{}` parameter `{kname}` is positional-only and cannot be passed by keyword",
                            sig.name
                        ),
                        sig,
                    );
                    continue;
                }
                bound.insert(kname.clone());
                if !self.proj.is_compatible(kty, pty) {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-PY-CALL-ARGS",
                        "type_check",
                        format!(
                            "keyword argument `{kname}` to `{}` has incompatible type `{}`; expected `{}`",
                            sig.name,
                            kty.display(),
                            pty.display()
                        ),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: kspan.start,
                            end: kspan.end,
                        },
                        format!("pass a value compatible with `{}`", pty.display()),
                    );
                    diag.expected = Some(Box::new(pty.display().into()));
                    diag.actual = Some(Box::new(kty.display().into()));
                    diag.related.push(RelatedSpan::new(
                        sig.file.clone(),
                        sig.span.start,
                        sig.span.end,
                        format!("function `{}` defined here", sig.name),
                    ));
                    self.proj.bag.push_boxed(diag);
                }
            } else if let Some((_, pty, _)) =
                sig.kwonly_params.iter().find(|(pn, _, _)| pn == kname)
            {
                bound.insert(kname.clone());
                if !self.proj.is_compatible(kty, pty) {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-PY-CALL-ARGS",
                        "type_check",
                        format!(
                            "keyword-only argument `{kname}` to `{}` has incompatible type `{}`; expected `{}`",
                            sig.name,
                            kty.display(),
                            pty.display()
                        ),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: kspan.start,
                            end: kspan.end,
                        },
                        format!("pass a value compatible with `{}`", pty.display()),
                    );
                    diag.expected = Some(Box::new(pty.display().into()));
                    diag.actual = Some(Box::new(kty.display().into()));
                    diag.related.push(RelatedSpan::new(
                        sig.file.clone(),
                        sig.span.start,
                        sig.span.end,
                        format!("function `{}` defined here", sig.name),
                    ));
                    self.proj.bag.push_boxed(diag);
                }
            } else if !sig.has_kwarg {
                self.emit_call_err(
                    kspan,
                    format!(
                        "`{}` got an unexpected keyword argument `{kname}`",
                        sig.name
                    ),
                    sig,
                );
            }
        }

        // Check missing required positional or keyword-only parameters
        for (pname, _, has_def) in sig.pos_params.iter().chain(&sig.kwonly_params) {
            if !*has_def && !bound.contains(pname) {
                self.emit_call_err(
                    call_span,
                    format!("`{}` missing required argument `{pname}`", sig.name),
                    sig,
                );
            }
        }
    }

    fn emit_call_err(&mut self, span: &Span, msg: String, sig: &FuncSig) {
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-CALL-ARGS",
            "type_check",
            msg,
            SourceSpan {
                file: self.pm.file.clone(),
                start: span.start,
                end: span.end,
            },
            format!("match the parameter list of `{}`", sig.name),
        );
        diag.related.push(RelatedSpan::new(
            sig.file.clone(),
            sig.span.start,
            sig.span.end,
            format!("function `{}` defined here", sig.name),
        ));
        self.proj.bag.push_boxed(diag);
    }
}
