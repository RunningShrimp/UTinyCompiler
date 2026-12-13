use super::*;

// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn member_on(
        &mut self,
        b: CheckedExpr,
        name: &str,
        args: Option<Vec<CheckedExpr>>,
        span: &Span,
    ) -> CheckedExpr {
        let base_ty = b.ty.strip_ref().clone();
        // Pointer member access (ptr->name)
        let (obj_ty, is_arrow) = match &base_ty {
            CppType::Pointer { pointee, .. } => ((**pointee).clone(), true),
            _ => (base_ty.clone(), false),
        };
        let CppType::Class(cname) = &obj_ty else {
            // Enum member access? Namespace via member? Not supported here.
            self.err(
                "E-CPP-BIND",
                span,
                format!("member access on non-class type '{}'", obj_ty.display()),
                "member access requires a class, struct, or pointer to one",
            );
            return self.error_expr(span);
        };
        let cname = cname.clone();
        let stl = self.s.classes.get(&cname).and_then(|c| c.stl_kind.clone());
        if let Some(sk) = stl {
            if let Some(res) =
                self.stl_member_call(b.clone(), &cname, sk.clone(), name, args.clone(), span)
            {
                return res;
            }
            // smart pointer operator-> : forward member access to the pointee
            let elem = match &sk {
                StlKind::UniquePtr(t) | StlKind::SharedPtr(t) => Some(t.clone()),
                _ => None,
            };
            if let Some(elem) = elem {
                let get_op = match &sk {
                    StlKind::UniquePtr(_) => StlCallOp::UniqueGet(elem.clone()),
                    _ => StlCallOp::SharedGet(elem.clone()),
                };
                let ptr_expr = CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: get_op,
                        args: vec![b],
                    },
                    ty: CppType::Pointer {
                        pointee: Box::new(elem),
                        is_const: false,
                    },
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
                return self.member_on(ptr_expr, name, args, span);
            }
        }
        // Field access
        if args.is_none() {
            if let Some((owner, fi, path)) = self.s.find_field_in_class(&cname, name) {
                let fty = fi.ty.clone();
                let fidx = fi.field_idx;
                let faccess = fi.access;
                let fspan = fi.span;
                let owner_c = owner.clone();
                self.s
                    .check_member_access(&owner, faccess, name, span.clone(), fspan);
                let base_path: Vec<usize> = path.clone();
                return CheckedExpr {
                    kind: CheckedExprKind::FieldAccess {
                        base: Box::new(b),
                        is_arrow,
                        owner_class: owner_c,
                        field_idx: fidx,
                        base_path,
                    },
                    // Reference members read transparently: the *value* of
                    // `r` is the value of its bound object (C++ [expr.ref]),
                    // so the checked type strips the reference. Lowering
                    // materializes the deref (lower_field_access Value path).
                    ty: fty.strip_ref().clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
        }
        // Method access
        let methods = self.s.find_methods_in_class(&cname, name);
        if !methods.is_empty() {
            let args = args.unwrap_or_default();
            return self.resolve_method_overload(b, &cname, name, methods, args, span);
        }
        self.err(
            "E-CPP-BIND",
            span,
            format!("no member named '{name}' in class '{cname}'"),
            "check the member name and class definition",
        );
        self.error_expr(span)
    }

    pub(crate) fn resolve_method_overload(
        &mut self,
        recv: CheckedExpr,
        cname: &str,
        mname: &str,
        methods: Vec<MethodInfo>,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        // Virtual dispatch when receiver is a polymorphic base and method is virtual
        let mut viable: Vec<(u8, MethodInfo)> = Vec::new();
        let mut rejected: Vec<(MethodInfo, String)> = Vec::new();
        for m in &methods {
            if m.is_static {
                rejected.push((
                    m.clone(),
                    "static method cannot be called on an object".to_owned(),
                ));
                continue;
            }
            if !m.is_const && self.this_const && matches!(recv.kind, CheckedExprKind::This) {
                rejected.push((m.clone(), "non-const method on const object".to_owned()));
                continue;
            }
            if args.len() < m.min_args || args.len() > m.params.len() {
                rejected.push((
                    m.clone(),
                    format!("expects {} argument(s), got {}", m.params.len(), args.len()),
                ));
                continue;
            }
            let mut worst = 0u8;
            let mut ok = true;
            for (i, a) in args.iter().enumerate() {
                // C++ [conv.array]/[lex.string]: string literal decays to a
                // pointer to its char element type — same rule the free-function
                // overload path applies in resolve_overload.rs.
                let rank = if crate::check_expr::resolve_overload::is_strlit_to_char_pointer(
                    a,
                    &m.params[i],
                ) || crate::check_expr::resolve_overload::is_array_to_pointer_param(
                    a,
                    &m.params[i],
                ) {
                    Some(2u8)
                } else if Self::udc_target_class(&m.params[i]).is_some()
                    && self.udc_ctor_viable(a, &m.params[i])
                {
                    Some(4u8)
                } else {
                    self.conv_rank_cat(&a.ty, &m.params[i], a.cat)
                };
                match rank {
                    Some(r) => worst = worst.max(r),
                    None => {
                        rejected.push((
                            m.clone(),
                            format!(
                                "argument {} ('{}') cannot convert to '{}'",
                                i + 1,
                                a.ty.display(),
                                m.params[i].display()
                            ),
                        ));
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                viable.push((worst, m.clone()));
            }
        }
        viable.sort_by_key(|(r, _)| *r);
        let best = viable.first().map(|(r, _)| *r);
        let mut top: Vec<MethodInfo> = viable
            .into_iter()
            .filter(|(r, _)| Some(*r) == best)
            .map(|(_, m)| m)
            .collect();
        // [over.match.funcs]: the implicit object parameter carries the
        // receiver's const qualification. Local-object constness lives in
        // the symbol table (VInfo.is_const); `this` mirrors this_const;
        // temporaries and call results are non-const values.
        let recv_is_const = match &recv.kind {
            CheckedExprKind::This => self.this_const,
            CheckedExprKind::Var(name) => self.lookup(name).map(|v| v.is_const).unwrap_or(false),
            _ => false,
        };
        super::overload_helpers::tie_break_by_recv_const(&mut top, recv.cat, recv_is_const);
        if top.len() > 1 {
            let related =
                super::overload_helpers::related_candidates(self.s.file, &top, "candidate: ");
            self.err_rel(
                "E-CPP-OVERLOAD-AMBIGUOUS",
                span,
                format!("call to overloaded member function '{cname}::{mname}' is ambiguous"),
                "cast an argument or add an exact overload to disambiguate",
                related,
            );
            return self.error_expr(span);
        }
        let Some(m) = top.into_iter().next() else {
            let related: Vec<utiny_core::diagnostic::RelatedSpan> = rejected
                .iter()
                .map(|(m, why)| {
                    utiny_core::diagnostic::RelatedSpan::new(
                        self.s.file.to_owned(),
                        m.span.start,
                        m.span.end,
                        format!("not viable: {} — {}", m.display_sig, why),
                    )
                })
                .collect();
            self.err_rel(
                "E-CPP-OVERLOAD-NO-MATCH",
                span,
                format!("no matching member function '{cname}::{mname}' for the given arguments"),
                "inspect the listed candidate signatures and mismatch reasons",
                related,
            );
            return self.error_expr(span);
        };
        // Access check
        let owner_for_access = m.owner_class.clone();
        let mac = m.access;
        let mspan = m.span.clone();
        self.s
            .check_member_access(&owner_for_access, mac, mname, span.clone(), mspan);
        if m.is_deleted {
            self.err_rel(
                "E-CPP-DELETED-FN",
                span,
                format!("call to deleted function '{}'", m.display_sig),
                "choose a non-deleted overload (e.g., move instead of copy)",
                vec![utiny_core::diagnostic::RelatedSpan::new(
                    self.s.file.to_owned(),
                    m.span.start,
                    m.span.end,
                    "marked `= delete` here".to_owned(),
                )],
            );
            return self.error_expr(span);
        }
        // Default args
        let mut args = args;
        for (_, d) in m.default_args.iter().enumerate().skip(args.len()) {
            if let Some(dx) = d {
                args.push(dx.clone());
            }
        }
        let mut conv: Vec<CheckedExpr> = args
            .into_iter()
            .enumerate()
            .map(|(i, a)| {
                if let Some(udc) = self.udc_convert_arg(&a, &m.params[i], span) {
                    return udc;
                }
                self.convert(a, &m.params[i], span)
            })
            .collect();
        let recv_conv = self.convert_recv_to_base(recv, &m.owner_class, span);
        // Virtual dispatch?
        let is_poly = self
            .s
            .classes
            .get(&m.owner_class)
            .is_some_and(|c| c.is_polymorphic);

        if m.is_virtual && is_poly {
            if let Some(slot) = m.vtable_slot {
                let mut vargs = vec![recv_conv];
                vargs.append(&mut conv);
                return CheckedExpr {
                    kind: CheckedExprKind::CallVirtual {
                        receiver: Box::new(vargs.remove(0)),
                        base_class: m.owner_class.clone(),
                        vtable_slot: slot,
                        args: vargs,
                    },
                    ty: m.ret_type.clone(),
                    cat: super::overload_helpers::call_result_cat(&m.ret_type),
                    span: span.clone(),
                };
            }
        }
        let mut all_args = vec![recv_conv];
        all_args.append(&mut conv);
        CheckedExpr {
            kind: CheckedExprKind::CallDirect {
                mangled: m.mangled.clone(),
                args: all_args,
            },
            ty: m.ret_type.clone(),
            cat: super::overload_helpers::call_result_cat(&m.ret_type),
            span: span.clone(),
        }
    }
}
