use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn primary_new(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        // Go 1.26: `new` accepts either a type `new(T)` OR an arbitrary expression `new(expr)`.
        let saved = self.cursor.clone();
        let mut parsed_type_only: Option<GoType> = None;
        if let Ok(Some(ty)) = self.consume_type_with_generics() {
            if self.cursor.peek().is_some_and(|t| t.text == ")") {
                parsed_type_only = Some(ty);
            } else {
                self.cursor = saved;
            }
        } else {
            self.cursor = saved;
        }
        if let Some(ty) = parsed_type_only {
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
            self.env.intern_ir(&ptr_ty);
            Ok(Expr {
                span: span.start..end,
                ty: Some(ptr_ty),
                multi: Vec::new(),
                kind: ExprKind::BuiltinNew(ty),
            })
        } else {
            let init_expr = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let elem_ty = self.resolve_expr_type(&init_expr, None)?;
            let ptr_ty = GoType::Pointer(Box::new(elem_ty.clone()));
            self.env.intern_ir(&ptr_ty);
            Ok(Expr {
                span: span.start..end,
                ty: Some(ptr_ty),
                multi: Vec::new(),
                kind: ExprKind::BuiltinNewExpr {
                    elem_ty,
                    init: Box::new(init_expr),
                },
            })
        }
    }

    pub(super) fn primary_recover(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        Ok(Expr {
            span: span.start..end,
            ty: Some(GoType::Interface(0)),
            multi: Vec::new(),
            kind: ExprKind::BuiltinRecover,
        })
    }

    pub(super) fn primary_struct(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        // Inline anonymous empty struct composite literal: `struct{}{}`
        let ty = if self.cursor.consume("{") && self.cursor.consume("}") {
            let sname = "__empty_struct".to_owned();
            if let Some(existing) = self.env.by_name.get(&sname).cloned() {
                existing
            } else {
                let def_digest = digest_bytes(b"go1.struct:__empty_struct");
                let ir_id = self.env.table.intern(TypeKind::Struct {
                    nominal_id: NominalId {
                        profile: GO1_PROFILE.to_owned(),
                        file: self.cursor.file.to_owned(),
                        name: sname.clone(),
                        def_digest: def_digest.clone(),
                    },
                    fields: Vec::new(),
                    size: 0,
                    align: 1,
                    has_flex_array: false,
                    flex_member: None,
                });
                let sid = self.env.structs.len();
                self.env.structs.push(GoStructDef {
                    name: sname.clone(),
                    file: self.cursor.file.to_owned(),
                    span: span.clone(),
                    fields: Vec::new(),
                    size: 0,
                    align: 1,
                    ir_id,
                    def_digest,
                });
                let st = GoType::Struct(sid);
                self.env.by_name.insert(sname, st.clone());
                st
            }
        } else {
            return Err(self.cursor.error("expected '{}' after inline struct"));
        };
        self.cursor.expect("{")?;
        self.parse_struct_literal(ty, span)
    }

    pub(super) fn primary_make(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let ty = self.cursor.expect_type(self.env)?;
        match ty.clone() {
            GoType::Slice(_) => {
                self.cursor.expect(",")?;
                let len = self.parse_expr(1)?;
                let cap = if self.cursor.consume(",") {
                    Some(Box::new(self.parse_expr(1)?))
                } else {
                    None
                };
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::BuiltinMakeSlice {
                        slice_ty: ty,
                        len: Box::new(len),
                        cap,
                    },
                })
            }
            GoType::Map(_, _) => {
                if self.cursor.consume(",") {
                    // Optional size hint ignored deterministically
                    let _ = self.parse_expr(1)?;
                }
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::MapMake { map_ty: ty },
                })
            }
            GoType::Chan(_, dir) => {
                if dir != ChanDir::Both {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "make() requires a bidirectional channel type",
                    ));
                }
                let cap = if self.cursor.consume(",") {
                    Some(Box::new(self.parse_expr(1)?))
                } else {
                    None
                };
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::ChanMake { chan_ty: ty, cap },
                })
            }
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "make() requires a slice, map, or chan type",
            )),
        }
    }
}
