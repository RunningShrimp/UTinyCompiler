use super::*;

impl<'a> FnChecker<'a> {
    /// Built-in methods on an `Rc<T>` receiver, including the `RefCell<T>` auto-deref.
    pub(super) fn builtin_rc_method(
        &mut self,
        inner: &Ty,
        method: &str,
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        if method == "clone" {
            self.record_call(span, Callee::Builtin(CloneMethod));
            return Some(Ty::Rc(Box::new(inner.clone())));
        }
        if let Ty::RefCell(cell_inner) = inner {
            match method {
                "borrow" => {
                    self.record_call(span, Callee::Builtin(RefCellBorrow));
                    return Some(Ty::RefGuard {
                        mutable: false,
                        elem: cell_inner.clone(),
                    });
                }
                "borrow_mut" => {
                    self.record_call(span, Callee::Builtin(RefCellBorrowMut));
                    return Some(Ty::RefGuard {
                        mutable: true,
                        elem: cell_inner.clone(),
                    });
                }
                _ => {}
            }
        }
        None
    }

    /// Built-in methods on a `RefCell<T>` receiver.
    pub(super) fn builtin_refcell_method(
        &mut self,
        inner: &Ty,
        method: &str,
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "borrow" => {
                self.record_call(span, Callee::Builtin(RefCellBorrow));
                return Some(Ty::RefGuard {
                    mutable: false,
                    elem: Box::new(inner.clone()),
                });
            }
            "borrow_mut" => {
                self.record_call(span, Callee::Builtin(RefCellBorrowMut));
                return Some(Ty::RefGuard {
                    mutable: true,
                    elem: Box::new(inner.clone()),
                });
            }
            _ => {}
        }
        None
    }
}
