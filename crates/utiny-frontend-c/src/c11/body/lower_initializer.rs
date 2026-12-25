use super::*;

impl InitItem {
    pub(super) fn can_branch(&self) -> bool {
        match self {
            Self::Expr(e) => e.can_branch(),
            Self::List(items, _) => items.iter().any(|(_, it)| it.can_branch()),
        }
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_initializer(
        &mut self,
        init: &InitItem,
        expected: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if let C11Type::Array(elem_ty, len) = expected.strip_aligned() {
            if matches!(
                elem_ty.strip_aligned(),
                C11Type::Char | C11Type::SChar | C11Type::UChar
            ) {
                let str_bytes = match init {
                    InitItem::Expr(Expr::StringLit(bytes, _)) => Some(bytes.as_slice()),
                    InitItem::List(items, _) => match items.as_slice() {
                        [(None, InitItem::Expr(Expr::StringLit(bytes, _)))] => {
                            Some(bytes.as_slice())
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(bytes) = str_bytes {
                    let arr_ir = self.env.intern_ir(expected);
                    let elem_ir = self.env.intern_ir(elem_ty);
                    let total = *len as usize;
                    for i in 0..total {
                        let b = bytes.get(i).copied().unwrap_or(0);
                        self.emit(InstructionV2::ConstInt {
                            ty: elem_ir,
                            bits: u64::from(b),
                        });
                    }
                    self.emit(InstructionV2::MakeArray {
                        ty: arr_ir,
                        len: *len,
                    });
                    return Ok(());
                }
            }
        }
        match init {
            InitItem::Expr(expr) => {
                if self.try_fold_global_init_pointer(expr, expected).is_some() {
                    return Ok(());
                }
                if self.try_fold_global_init_const(expr, expected).is_some() {
                    return Ok(());
                }
                self.lower_expr_converted(expr, expected)
            }
            InitItem::List(..) => self.lower_initializer_list(init, expected, span),
        }
    }

    pub(super) fn declare_local_label(&mut self, name: &str) {
        if let Some(scope) = self.label_scopes.last_mut() {
            scope.insert(name.to_owned(), None);
        }
    }

    pub(super) fn get_or_create_label(&mut self, name: &str) -> Option<usize> {
        // r18-c54: label merge bookkeeping runs in diagnostic-only passes too
        // (an earlier TU error turns `emit_ir` off); block ids stay unique
        // because `new_block` is independent of instruction emission.
        let mut local_scope = None;
        for (idx, scope) in self.label_scopes.iter().enumerate().rev() {
            if scope.contains_key(name) {
                local_scope = Some(idx);
                break;
            }
        }
        if let Some(idx) = local_scope {
            if let Some(Some(blk)) = self.label_scopes[idx].get(name) {
                return Some(*blk);
            }
            let blk = self.new_block();
            self.label_scopes[idx].insert(name.to_owned(), Some(blk));
            return Some(blk);
        }
        if let Some(&blk) = self.labels.get(name) {
            Some(blk)
        } else {
            let blk = self.new_block();
            self.labels.insert(name.to_owned(), blk);
            Some(blk)
        }
    }
}
