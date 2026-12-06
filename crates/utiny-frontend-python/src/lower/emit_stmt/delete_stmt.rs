use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_delete(&mut self, targets: &'a [Expr]) {
        for t in targets {
            match &t.kind {
                ExprKind::Name(n) => {
                    let v = self.null_const();
                    self.emit_name_store(n, v);
                    self.temp_free(v);
                }
                ExprKind::Attribute { value, attr, .. } => {
                    let obj = self.emit_expr(value);
                    let name = self.str_const(attr);
                    let r = self.emit_helper_call("__utiny_delattr", &[obj, name]);
                    self.temp_free(r);
                    self.temp_free(name);
                    self.temp_free(obj);
                }
                ExprKind::Subscript { value, slice } => {
                    let obj = self.emit_expr(value);
                    let key = self.emit_subscript_key(slice);
                    let r = self.emit_helper_call("__utiny_delitem", &[obj, key]);
                    self.temp_free(r);
                    self.temp_free(key);
                    self.temp_free(obj);
                }
                ExprKind::Tuple(elts) | ExprKind::List(elts) => {
                    for e in elts {
                        let v = self.emit_expr(e);
                        self.temp_free(v);
                    }
                }
                _ => {}
            }
        }
    }
}
