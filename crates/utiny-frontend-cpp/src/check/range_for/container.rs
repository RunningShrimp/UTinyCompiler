use super::*;

/// The end iterator operation that pairs with the begin operation a range-for
/// classified the container with.
pub(super) fn range_end_op(begin: &StlCallOp) -> StlCallOp {
    match begin {
        StlCallOp::VecBegin(e) => StlCallOp::VecEnd(e.clone()),
        StlCallOp::ArrBegin(e, n) => StlCallOp::ArrEnd(e.clone(), *n),
        StlCallOp::MapBegin(k, v) => StlCallOp::MapEnd(k.clone(), v.clone()),
        StlCallOp::StrBegin => StlCallOp::StrEnd,
        _ => unreachable!(),
    }
}

impl<'s, 'a> Ck<'s, 'a> {
    /// Element type and begin operation of the container a range-for iterates,
    /// or `None` after reporting that the type is not iterable.
    pub(super) fn range_container(
        &mut self,
        base: &CppType,
        range: &Expr,
    ) -> Option<(CppType, StlCallOp)> {
        match base {
            CppType::Class(cn) => {
                let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                match stl {
                    Some(StlKind::Vector(e)) => Some((e.clone(), StlCallOp::VecBegin(e.clone()))),
                    Some(StlKind::Array(e, n)) => {
                        Some((e.clone(), StlCallOp::ArrBegin(e.clone(), n)))
                    }
                    Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => Some((
                        CppType::Class(format!("std::pair<{}, {}>", k.display(), v.display())),
                        StlCallOp::MapBegin(k.clone(), v.clone()),
                    )),
                    Some(StlKind::String) | Some(StlKind::StringView) => {
                        Some((CppType::Char, StlCallOp::StrBegin))
                    }
                    _ => {
                        self.err(
                            "E-CPP-BIND",
                            &range.span,
                            format!(
                                "type '{}' is not iterable in a range-for loop",
                                base.display()
                            ),
                            "range-for requires an array, std::vector, std::map, or std::string",
                        );
                        None
                    }
                }
            }
            CppType::Array { elem, .. } => {
                Some(((*elem.clone()), StlCallOp::ArrBegin(*elem.clone(), 0)))
            }
            _ => {
                self.err(
                    "E-CPP-BIND",
                    &range.span,
                    format!(
                        "type '{}' is not iterable in a range-for loop",
                        base.display()
                    ),
                    "range-for requires an array, std::vector, std::map, or std::string",
                );
                None
            }
        }
    }

    /// Register the iterator class of `op` so the lowerer has a layout, then
    /// return the iterator type.
    pub(super) fn range_iterator_type(&mut self, op: &StlCallOp) -> CppType {
        match op {
            StlCallOp::VecBegin(e) => {
                let n = format!("std::vector<{}>::iterator", e.display());
                self.s.ensure_stl_class(&n, StlKind::VectorIter(e.clone()));
                CppType::Class(n)
            }
            StlCallOp::ArrBegin(e, n) => {
                let nm = format!("std::array<{}, {}>::iterator", e.display(), n);
                self.s
                    .ensure_stl_class(&nm, StlKind::ArrayIter(e.clone(), *n));
                CppType::Class(nm)
            }
            StlCallOp::MapBegin(k, v) => {
                let n = format!("std::map<{}, {}>::iterator", k.display(), v.display());
                self.s
                    .ensure_stl_class(&n, StlKind::MapIter(k.clone(), v.clone()));
                CppType::Class(n)
            }
            StlCallOp::StrBegin => {
                self.s
                    .ensure_stl_class("std::string::iterator", StlKind::StringIter);
                CppType::Class("std::string::iterator".to_owned())
            }
            _ => CppType::Class("std::string::iterator".to_owned()),
        }
    }
}
