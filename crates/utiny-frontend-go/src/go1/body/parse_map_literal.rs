use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_map_literal(&mut self, open_span: Range<usize>) -> Go1Result<Expr> {
        self.cursor.expect("[")?;
        let key_ty = self.cursor.expect_type(self.env)?;
        self.cursor.expect("]")?;
        if !self.env.is_comparable(&key_ty) {
            return Err(go1_error(
                self.cursor.file,
                open_span,
                "E-TYPE-MAP-KEY",
                "type_check",
                format!(
                    "invalid map key type {} (not comparable)",
                    self.env.display_name(&key_ty)
                ),
            ));
        }
        let val_ty = self.cursor.expect_type(self.env)?;
        let map_ty = GoType::Map(Box::new(key_ty.clone()), Box::new(val_ty.clone()));
        self.env.intern_ir(&map_ty);
        self.cursor.expect("{")?;
        let mut entries = Vec::new();
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            let k = self.parse_expr(1)?;
            self.check_assignable(&k, &key_ty, None, "E-TYPE-ASSIGN")?;
            self.cursor.expect(":")?;
            let v = self.parse_expr(1)?;
            self.check_assignable(&v, &val_ty, None, "E-TYPE-ASSIGN")?;
            entries.push((k, v));
            if self.cursor.consume("}") {
                break;
            }
            self.cursor.expect(",")?;
            let _ = self.cursor.consume(";");
        }
        Ok(Expr {
            span: open_span,
            ty: Some(map_ty.clone()),
            multi: Vec::new(),
            kind: ExprKind::MapLit { map_ty, entries },
        })
    }
}
