use super::*;

impl<'a> FnChecker<'a> {
    /// Structural unification with integer/float inference variables.
    pub fn unify(&self, found: &Ty, expected: &Ty) -> Option<Ty> {
        let f = found.clone();
        let e = expected.clone();
        match (&f, &e) {
            (Ty::Error, _) | (_, Ty::Error) => Some(Ty::Error),
            (Ty::Infer, x) | (x, Ty::Infer) => Some(x.clone()),
            (Ty::Never, x) => Some(x.clone()),
            (Ty::IntVar, x) if x.is_int() => Some(x.clone()),
            (x, Ty::IntVar) if x.is_int() => Some(x.clone()),
            (Ty::FloatVar, x) if x.is_float() => Some(x.clone()),
            (x, Ty::FloatVar) if x.is_float() => Some(x.clone()),
            (Ty::TypeParam(a), Ty::TypeParam(b)) if a == b => Some(f.clone()),
            (Ty::Vec(a), Ty::Vec(b))
            | (Ty::Box(a), Ty::Box(b))
            | (Ty::Rc(a), Ty::Rc(b))
            | (Ty::RefCell(a), Ty::RefCell(b))
            | (Ty::Option(a), Ty::Option(b))
            | (Ty::Slice(a), Ty::Slice(b)) => {
                let u = self.unify(a, b)?;
                Some(match &f {
                    Ty::Vec(_) => Ty::Vec(Box::new(u)),
                    Ty::Box(_) => Ty::Box(Box::new(u)),
                    Ty::Rc(_) => Ty::Rc(Box::new(u)),
                    Ty::RefCell(_) => Ty::RefCell(Box::new(u)),
                    Ty::Option(_) => Ty::Option(Box::new(u)),
                    _ => Ty::Slice(Box::new(u)),
                })
            }
            (Ty::Result(a1, a2), Ty::Result(b1, b2))
            | (Ty::BTreeMap(a1, a2), Ty::BTreeMap(b1, b2))
            | (Ty::HashMap(a1, a2), Ty::HashMap(b1, b2)) => {
                let u1 = self.unify(a1, b1)?;
                let u2 = self.unify(a2, b2)?;
                Some(match &f {
                    Ty::Result(_, _) => Ty::Result(Box::new(u1), Box::new(u2)),
                    Ty::BTreeMap(_, _) => Ty::BTreeMap(Box::new(u1), Box::new(u2)),
                    _ => Ty::HashMap(Box::new(u1), Box::new(u2)),
                })
            }
            (
                Ty::Ref {
                    mutable: m1,
                    inner: i1,
                    ..
                },
                Ty::Ref {
                    mutable: m2,
                    inner: i2,
                    ..
                },
            ) if m1 == m2 => {
                let u = self.unify(i1, i2)?;
                Some(Ty::Ref {
                    mutable: *m1,
                    lifetime: None,
                    inner: Box::new(u),
                })
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                if a.len() != b.len() {
                    return None;
                }
                let mut parts = Vec::new();
                for (x, y) in a.iter().zip(b.iter()) {
                    parts.push(self.unify(x, y)?);
                }
                Some(Ty::Tuple(parts))
            }
            (
                Ty::Struct {
                    id: a1,
                    args: aargs,
                },
                Ty::Struct {
                    id: b1,
                    args: bargs,
                },
            ) if a1 == b1 => {
                if aargs.len() != bargs.len() {
                    return None;
                }
                let mut parts = Vec::new();
                for (x, y) in aargs.iter().zip(bargs.iter()) {
                    parts.push(self.unify(x, y)?);
                }
                Some(Ty::Struct {
                    id: *a1,
                    args: parts,
                })
            }
            (
                Ty::Enum {
                    id: a1,
                    args: aargs,
                },
                Ty::Enum {
                    id: b1,
                    args: bargs,
                },
            ) if a1 == b1 => {
                if aargs.len() != bargs.len() {
                    return None;
                }
                let mut parts = Vec::new();
                for (x, y) in aargs.iter().zip(bargs.iter()) {
                    parts.push(self.unify(x, y)?);
                }
                Some(Ty::Enum {
                    id: *a1,
                    args: parts,
                })
            }
            (
                Ty::Closure {
                    params: p1,
                    ret: r1,
                    is_move: m1,
                },
                Ty::Closure {
                    params: p2,
                    ret: r2,
                    ..
                },
            ) => {
                if p1.len() == p2.len()
                    && p1
                        .iter()
                        .zip(p2.iter())
                        .all(|(a, b)| self.unify(a, b).is_some())
                {
                    let r = self.unify(r1, r2)?;
                    Some(Ty::Closure {
                        params: p2.clone(),
                        ret: Box::new(r),
                        is_move: *m1,
                    })
                } else {
                    None
                }
            }
            (
                Ty::FnPtr {
                    params: p1,
                    ret: r1,
                },
                Ty::Closure {
                    params: p2,
                    ret: r2,
                    is_move,
                },
            )
            | (
                Ty::Closure {
                    params: p1,
                    ret: r1,
                    is_move,
                },
                Ty::FnPtr {
                    params: p2,
                    ret: r2,
                },
            ) => {
                if p1.len() == p2.len()
                    && p1
                        .iter()
                        .zip(p2.iter())
                        .all(|(a, b)| self.unify(a, b).is_some())
                {
                    let r = self.unify(r1, r2)?;
                    Some(Ty::Closure {
                        params: p2.clone(),
                        ret: Box::new(r),
                        is_move: *is_move,
                    })
                } else {
                    None
                }
            }
            _ => {
                if f.strip_lifetimes() == e.strip_lifetimes() {
                    Some(e.clone())
                } else {
                    None
                }
            }
        }
    }

    pub fn unify_or_report(&mut self, expected: &Ty, found: &Ty, span: &SourceSpan) -> Ty {
        self.unify_or_report_origin(expected, found, span, &None)
    }

    /// Unification with macro-expansion provenance attached to mismatch diagnostics.
    pub fn unify_or_report_origin(
        &mut self,
        expected: &Ty,
        found: &Ty,
        span: &SourceSpan,
        origin: &Option<Arc<MacroOrigin>>,
    ) -> Ty {
        if let Some(t) = self.unify(found, expected) {
            return t;
        }
        // Deref coercion attempts (e.g. `&String` -> `&str`).
        if let Some(t) = self.try_coercion(found, expected, span) {
            return t;
        }
        let mut d = err_span(
            "E-RUST-TYPE",
            "type_check",
            format!(
                "mismatched types: expected `{}`, found `{}`",
                expected.display_in(self.prog),
                found.display_in(self.prog)
            ),
            span,
            "use matching concrete types or an explicit conversion",
        );
        d.expected = Some(Box::new(expected.display_in(self.prog).into()));
        d.actual = Some(Box::new(found.display_in(self.prog).into()));
        attach_macro_origin(&mut d, origin);
        self.error(d);
        expected.clone()
    }

    /// Attempts an implicit coercion, recording it for lowering.
    fn try_coercion(&mut self, found: &Ty, expected: &Ty, span: &SourceSpan) -> Option<Ty> {
        if can_coerce(self.prog, found, expected) {
            self.out
                .coercions
                .insert(span_key(span), (found.clone(), expected.clone()));
            return Some(expected.clone());
        }
        None
    }

    pub(super) fn bind_err_here(&mut self, span: &SourceSpan, name: &str) {
        let mut d = bind_err_prog(span, name, self.prog);
        // Also suggest locals from the current function's scopes (Levenshtein <= 2).
        let mut best: Option<(&str, usize)> = d.help.first().and_then(|h| {
            h.strip_prefix("a similar name exists: `")
                .and_then(|s| s.strip_suffix('`'))
                .map(|s| (s, usize::MAX))
        });
        for (lname, _) in &self.locals {
            let dist = edit_distance(name, lname);
            if dist <= 2 && best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((lname, dist));
            }
        }
        if let Some((c, _)) = best {
            d.help = Box::new(vec![format!("a similar name exists: `{c}`")]);
        }
        self.error(d);
    }
}
