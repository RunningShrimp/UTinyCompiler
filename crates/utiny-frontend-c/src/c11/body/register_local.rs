use super::*;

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
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.declare(
                &name,
                self.file,
                &span,
                EntityKind::LocalV2(self.env.display_name(&ty)),
            );
        }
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

    pub(super) fn parse_initializer(&mut self) -> C11Result<InitItem> {
        if self.peek_sym("{") {
            let start = self.expect_sym("{")?.start;
            let mut items = Vec::new();
            while !self.peek_sym("}") {
                let designator = if self.consume_sym(".") {
                    let (fname, _) = self.expect_ident()?;
                    self.expect_sym("=")?;
                    Some(InitDesig::Field(fname))
                } else if self.consume_sym("[") {
                    let idx_val = parse_const_i128(
                        self.tokens,
                        &mut self.index,
                        self.file,
                        self.source_len,
                        self.env,
                    )?;
                    self.expect_sym("]")?;
                    self.expect_sym("=")?;
                    Some(InitDesig::Index(idx_val))
                } else {
                    None
                };
                let val = self.parse_initializer()?;
                items.push((designator, val));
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
