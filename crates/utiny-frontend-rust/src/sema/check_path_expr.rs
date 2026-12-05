use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Paths & calls
    // ------------------------------------------------------------------

    pub(super) fn check_path_expr(
        &mut self,
        segments: &[PathSegment],
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        let names: Vec<String> = segments.iter().map(|s| s.name.clone()).collect();
        // Local variable.
        if names.len() == 1 {
            let name = &names[0];
            if let Some(id) = self.lookup_local(name) {
                self.mark_read(id);
                self.path_refs.push((span_key(span), id));
                return self.locals[id].1.ty.clone();
            }
            match name.as_str() {
                "true" | "false" => return Ty::Bool,
                "None" => {
                    let inner = match expected {
                        Some(Ty::Option(t)) => (**t).clone(),
                        _ => Ty::Infer,
                    };
                    self.record_call(span, Callee::Builtin(BuiltinMethod::NoneCtor));
                    return Ty::Option(Box::new(inner));
                }
                _ => {}
            }
        }
        let res = self.lookup_value_path(&names, span);
        match res {
            ValueRes::Fn(fid, _) => {
                let fdef = &self.prog.fns[fid];
                let ty = Ty::FnPtr {
                    params: fdef
                        .param_tys
                        .iter()
                        .map(|t| t.subst(&self.subst))
                        .collect(),
                    ret: Box::new(fdef.ret_ty.subst(&self.subst)),
                };
                self.record_call(
                    span,
                    Callee::Fn {
                        id: fid,
                        args: Vec::new(),
                    },
                );
                ty
            }
            ValueRes::VariantCtor(eid, vi) => {
                let args = match expected {
                    Some(Ty::Enum { args, .. }) => args.clone(),
                    _ => vec![Ty::Infer; self.prog.enums[eid].type_params.len()],
                };
                self.record_call(
                    span,
                    Callee::VariantCtor {
                        enum_id: eid,
                        variant_idx: vi,
                    },
                );
                Ty::Enum { id: eid, args }
            }
            ValueRes::OptionSome => unreachable!("Some is a call, handled in check_call"),
            ValueRes::OptionNone => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::NoneCtor));
                Ty::Option(Box::new(Ty::Infer))
            }
            ValueRes::StructCtor(sid) => {
                let sdef = &self.prog.structs[sid];
                let args = match expected {
                    Some(Ty::Struct { args, .. }) => args.clone(),
                    _ => vec![Ty::Infer; sdef.type_params.len()],
                };
                self.record_call(span, Callee::StructCtor { struct_id: sid });
                Ty::Struct { id: sid, args }
            }
            ValueRes::UnitStruct(sid) => {
                let sdef = &self.prog.structs[sid];
                Ty::Struct {
                    id: sid,
                    args: vec![Ty::Infer; sdef.type_params.len()],
                }
            }
            ValueRes::Const(cid) => self.prog.consts[cid].ty.clone(),
            ValueRes::Builtin(_) => Ty::Error,
            ValueRes::Module(_) => {
                self.error(err_span(
                    "E-RUST-TYPE",
                    "type_check",
                    format!("expected value, found module `{}`", names.join("::")),
                    span,
                    "modules are not values",
                ));
                Ty::Error
            }
            ValueRes::ResultOk | ValueRes::ResultErr => unreachable!("handled in check_call"),
            ValueRes::NotFound => {
                self.bind_err_here(span, &names.join("::"));
                Ty::Error
            }
        }
    }

    pub(super) fn check_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        // Path callee: fns, variant ctors, struct ctors, assoc fns.
        if let ExprKind::Path { segments } = &callee.kind {
            let names: Vec<String> = segments.iter().map(|s| s.name.clone()).collect();
            if names.len() == 1 {
                if let Some(id) = self.lookup_local(&names[0]) {
                    self.mark_read(id);
                    let ty = self.locals[id].1.ty.clone();
                    return self.check_closure_call(callee, &ty, args, span);
                }
                match names[0].as_str() {
                    "Some" => {
                        let inner = match expected {
                            Some(Ty::Option(t)) => Some((**t).clone()),
                            _ => None,
                        };
                        let t = args
                            .first()
                            .map(|a| self.check_expr(a, inner.as_ref()))
                            .unwrap_or(Ty::Error);
                        self.record_call(span, Callee::Builtin(BuiltinMethod::SomeCtor));
                        return Ty::Option(Box::new(t));
                    }
                    "Ok" => {
                        let (wt, we) = match expected {
                            Some(Ty::Result(t, e)) => (Some((**t).clone()), Some((**e).clone())),
                            _ => (None, None),
                        };
                        let _ = we;
                        let t = args
                            .first()
                            .map(|a| self.check_expr(a, wt.as_ref()))
                            .unwrap_or(Ty::Error);
                        self.record_call(span, Callee::Builtin(BuiltinMethod::OkCtor));
                        return Ty::Result(Box::new(t), Box::new(we.unwrap_or(Ty::Infer)));
                    }
                    "Err" => {
                        let (wt, we) = match expected {
                            Some(Ty::Result(t, e)) => (Some((**t).clone()), Some((**e).clone())),
                            _ => (None, None),
                        };
                        let _ = wt;
                        let t = args
                            .first()
                            .map(|a| self.check_expr(a, we.as_ref()))
                            .unwrap_or(Ty::Error);
                        self.record_call(span, Callee::Builtin(BuiltinMethod::ErrCtor));
                        return Ty::Result(Box::new(wt.unwrap_or(Ty::Infer)), Box::new(t));
                    }
                    _ => {}
                }
            }
            let res = self.lookup_value_path(&names, &callee.span);
            match res {
                ValueRes::Fn(fid, _) => {
                    return self.check_fn_call(fid, args, span, &callee.span, expected);
                }
                ValueRes::VariantCtor(eid, vi) => {
                    let edef = &self.prog.enums[eid];
                    let n_params = edef.type_params.len();
                    let vdef = &edef.variants[vi];
                    let field_tys: Vec<Ty> = vdef.fields.iter().map(|(_, t)| t.clone()).collect();
                    let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
                    if let Some(Ty::Enum { args, .. }) = expected {
                        for (p, a) in edef.type_params.iter().zip(args) {
                            subst_map.insert(p.clone(), a.clone());
                        }
                    }
                    for (i, fty) in field_tys.iter().enumerate() {
                        let expected_f = fty.subst(&subst_map);
                        if let Some(arg) = args.get(i) {
                            let got = self.check_expr(arg, Some(&expected_f));
                            collect_infer_bindings(
                                &expected_f,
                                &got,
                                &edef.type_params,
                                &mut subst_map,
                            );
                        }
                    }
                    let final_args: Vec<Ty> = edef
                        .type_params
                        .iter()
                        .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
                        .collect();
                    let _ = n_params;
                    self.record_call(
                        span,
                        Callee::VariantCtor {
                            enum_id: eid,
                            variant_idx: vi,
                        },
                    );
                    return Ty::Enum {
                        id: eid,
                        args: final_args,
                    };
                }
                ValueRes::StructCtor(sid) => {
                    let sdef = &self.prog.structs[sid];
                    let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
                    if let Some(Ty::Struct { args, .. }) = expected {
                        for (p, a) in sdef.type_params.iter().zip(args) {
                            subst_map.insert(p.clone(), a.clone());
                        }
                    }
                    for (i, fi) in sdef.fields.iter().enumerate() {
                        let expected_f = fi.ty.subst(&subst_map);
                        if let Some(arg) = args.get(i) {
                            let got = self.check_expr(arg, Some(&expected_f));
                            collect_infer_bindings(
                                &expected_f,
                                &got,
                                &sdef.type_params,
                                &mut subst_map,
                            );
                        }
                    }
                    let final_args: Vec<Ty> = sdef
                        .type_params
                        .iter()
                        .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
                        .collect();
                    self.record_call(span, Callee::StructCtor { struct_id: sid });
                    return Ty::Struct {
                        id: sid,
                        args: final_args,
                    };
                }
                ValueRes::Builtin(b) => {
                    return self.check_builtin_assoc_call(b, args, span, expected, &callee.span);
                }
                ValueRes::OptionSome | ValueRes::ResultOk | ValueRes::ResultErr => {
                    // Qualified `Option::Some(..)` etc.
                    let t = args
                        .first()
                        .map(|a| self.check_expr(a, None))
                        .unwrap_or(Ty::Error);
                    match res {
                        ValueRes::OptionSome => {
                            self.record_call(span, Callee::Builtin(BuiltinMethod::SomeCtor));
                            return Ty::Option(Box::new(t));
                        }
                        ValueRes::ResultOk => {
                            self.record_call(span, Callee::Builtin(BuiltinMethod::OkCtor));
                            return Ty::Result(Box::new(t), Box::new(Ty::Infer));
                        }
                        _ => {
                            self.record_call(span, Callee::Builtin(BuiltinMethod::ErrCtor));
                            return Ty::Result(Box::new(Ty::Infer), Box::new(t));
                        }
                    }
                }
                _ => {}
            }
            // Fall through: unknown callee.
            self.bind_err_here(&callee.span, &names.join("::"));
            for a in args {
                self.check_expr(a, None);
            }
            return Ty::Error;
        }
        // Non-path callee: closure/fn-ptr value.
        let ct = self.check_expr(callee, None);
        self.check_closure_call(callee, &ct, args, span)
    }
}
