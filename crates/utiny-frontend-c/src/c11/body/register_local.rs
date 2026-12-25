use super::*;
use crate::c11::reject_reserved_init_name;

impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn register_local(
        &mut self,
        name: String,
        slot: usize,
        ty: C11Type,
        quals: Qualifiers,
        is_stack_cell: bool,
        is_static_local: bool,
        init: InitState,
        definitely_null: bool,
        null_assign_span: Option<Range<usize>>,
        span: Range<usize>,
    ) -> C11Result<()> {
        reject_reserved_init_name(self.file, &name, span.clone())?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.declare(
                &name,
                self.file,
                &span,
                EntityKind::LocalV2(self.env.display_name(&ty)),
            );
        }
        self.note_shadow_declaration(&name);
        self.clear_shadowed_name_facts(&name);
        let mut loc = Local::new(
            slot,
            ty.clone(),
            quals,
            is_stack_cell,
            false,
            is_static_local,
            span,
            init,
        );
        loc.definitely_null = definitely_null;
        loc.null_assign_span = null_assign_span;
        if let Some(type_scope) = self.env.local_type_scopes.last_mut() {
            type_scope.insert(name.clone(), ty.clone());
        }
        self.scopes.last_mut().expect("scope").insert(name, loc);
        Ok(())
    }

    /// C11 6.2.1p7: a declarator is in scope from the end of its own
    /// declarator, so an initializer may name the object it initializes in
    /// an unevaluated operand (`sizeof(*p)` in `p`'s own initializer,
    /// lz4hc.c). The local is registered only after its initializer has
    /// lowered; meanwhile its type is mirrored in the current type scope,
    /// where `expr_static_ty` lets it shadow enclosing declarations
    /// (it is registered in the local scope only afterwards). Returns
    /// false (and changes nothing) when the scope already mirrors the name.
    pub(super) fn mirror_pending_type(&mut self, name: &str, ty: &C11Type) -> bool {
        match self.env.local_type_scopes.last_mut() {
            Some(scope) if !scope.contains_key(name) => {
                scope.insert(name.to_string(), ty.clone());
                true
            }
            _ => false,
        }
    }

    /// Undoes `mirror_pending_type` once the initializer has lowered.
    pub(super) fn restore_pending_type(&mut self, name: &str, mirrored: bool) {
        if mirrored {
            if let Some(scope) = self.env.local_type_scopes.last_mut() {
                scope.remove(name);
            }
        }
    }

    pub(super) fn parse_initializer(&mut self) -> C11Result<InitItem> {
        if self.peek_sym("{") {
            let start = self.expect_sym("{")?.start;
            let mut items = Vec::new();
            while !self.peek_sym("}") {
                let mut steps = Vec::new();
                let mut range: Option<(i128, i128)> = None;
                loop {
                    if self.consume_sym(".") {
                        let (fname, _) = self.expect_ident()?;
                        steps.push(InitDesigStep::Field(fname));
                    } else if self.consume_sym("[") {
                        let lo = parse_const_i128(
                            self.tokens,
                            &mut self.index,
                            self.file,
                            self.source_len,
                            self.env,
                        )?;
                        if self.consume_sym("...") {
                            if !steps.is_empty() {
                                return Err(c11_error(
                                    self.file,
                                    self.current_span(),
                                    "E-C11-SYNTAX",
                                    "parse",
                                    "range designator must be the only designator",
                                ));
                            }
                            let hi = parse_const_i128(
                                self.tokens,
                                &mut self.index,
                                self.file,
                                self.source_len,
                                self.env,
                            )?;
                            self.expect_sym("]")?;
                            range = Some((lo, hi));
                            break;
                        }
                        self.expect_sym("]")?;
                        steps.push(InitDesigStep::Index(lo));
                    } else {
                        break;
                    }
                }
                if let Some((lo, hi)) = range {
                    self.expect_sym("=")?;
                    let val = self.parse_initializer()?;
                    if hi < lo {
                        return Err(c11_error(
                            self.file,
                            self.current_span(),
                            "E-C11-SYNTAX",
                            "parse",
                            "range designator upper bound precedes lower bound",
                        ));
                    }
                    if hi - lo > 1_000_000 {
                        return Err(c11_error(
                            self.file,
                            self.current_span(),
                            "E-C11-SYNTAX",
                            "parse",
                            "range designator is too large",
                        ));
                    }
                    for idx in lo..=hi {
                        items.push((
                            Some(InitDesig {
                                steps: vec![InitDesigStep::Index(idx)],
                            }),
                            val.clone(),
                        ));
                    }
                } else {
                    let designator = if steps.is_empty() {
                        None
                    } else {
                        self.expect_sym("=")?;
                        Some(InitDesig { steps })
                    };
                    let val = self.parse_initializer()?;
                    items.push((designator, val));
                }
                if !self.consume_sym(",") {
                    break;
                }
            }
            let end = self.expect_sym("}")?.end;
            Ok(InitItem::List(items, start..end))
        } else {
            Ok(InitItem::Expr(self.parse_expr_no_comma()?))
        }
    }
}
