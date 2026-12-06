use super::*;

mod map;
mod option;
mod rc;
mod result;
mod slice;
mod string;
mod vec;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Built-in virtual-std method families
    // ------------------------------------------------------------------

    /// Tries the built-in virtual-std method families on `base`.
    ///
    /// Each receiver family lives in its own child module and returns
    /// `Some(ty)` when it handled the call; `None` falls through to the next
    /// family, preserving the original fall-through order.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_builtin_method(
        &mut self,
        rt: &Ty,
        base: &Ty,
        _receiver: &Expr,
        method: &str,
        turbofish: &[GenericArg],
        args: &[Expr],
        method_span: &SourceSpan,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        let _ = (method_span, turbofish);
        // Vec<T> methods.
        if let Ty::Vec(elem) = base {
            if let Some(t) = self.builtin_vec_method(elem, _receiver, method, args, span) {
                return Some(t);
            }
        }
        // String / &str methods.
        let is_str_like = matches!(base, Ty::String)
            || matches!(rt, Ty::Ref { inner, .. } if matches!(inner.as_ref(), Ty::Str));
        if is_str_like {
            if let Some(t) = self.builtin_str_method(base, _receiver, method, args, span) {
                return Some(t);
            }
        }
        // Slices.
        if let Ty::Slice(elem) = base {
            if let Some(t) = self.builtin_slice_method(elem, rt, _receiver, method, args, span) {
                return Some(t);
            }
        }
        // Maps.
        if let Ty::BTreeMap(k, v) | Ty::HashMap(k, v) = base {
            if let Some(t) = self.builtin_map_method(base, k, v, _receiver, method, args, span) {
                return Some(t);
            }
        }
        // Map Entry.
        if let Ty::MapEntry { val, .. } = base {
            if let Some(t) = self.builtin_map_entry_method(val, method, args, span) {
                return Some(t);
            }
        }
        // Option<T>.
        if let Ty::Option(inner) = base {
            if let Some(t) = self.builtin_option_method(inner, method, args, span) {
                return Some(t);
            }
        }
        // Result<T, E>.
        if let Ty::Result(ok, err) = base {
            if let Some(t) = self.builtin_result_method(ok, err, method, args, span) {
                return Some(t);
            }
        }
        // Rc<T> (and auto-deref into `RefCell<T>` for `borrow`/`borrow_mut`).
        if let Ty::Rc(inner) = base {
            if let Some(t) = self.builtin_rc_method(inner, method, span) {
                return Some(t);
            }
        }
        // RefCell<T>.
        if let Ty::RefCell(inner) = base {
            if let Some(t) = self.builtin_refcell_method(inner, method, span) {
                return Some(t);
            }
        }
        // Iterators.
        if let Ty::Iter { item, kind } = base {
            return self.try_iterator_method(item, kind, method, args, span, expected);
        }
        // Generic `.clone()` on cloneable types (incl. type params with a Clone bound).
        if method == "clone" && args.is_empty() && self.ty_has_trait(base, "Clone") {
            self.record_call(span, Callee::Builtin(CloneMethod));
            return Some(base.clone());
        }
        None
    }
}
