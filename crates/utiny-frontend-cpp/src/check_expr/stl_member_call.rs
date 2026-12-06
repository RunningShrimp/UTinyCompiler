use super::*;

mod array_call;
mod map_call;
mod string_call;
mod vector_call;
// ============================================================================
// STL member calls
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stl_member_call(
        &mut self,
        recv: CheckedExpr,
        cname: &str,
        kind: StlKind,
        name: &str,
        args: Option<Vec<CheckedExpr>>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let mut args = args.unwrap_or_default();
        let stl_op = |op: StlCallOp, ty: CppType, a: Vec<CheckedExpr>| CheckedExpr {
            kind: CheckedExprKind::StlOp { op, args: a },
            ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        let with_recv = |extra: Vec<CheckedExpr>| {
            let mut v = vec![recv.clone()];
            v.extend(extra);
            v
        };
        match kind {
            StlKind::String | StlKind::StringView => self.stl_string_call(&recv, name, args, span),
            StlKind::Vector(elem) => self.stl_vector_call(&recv, cname, elem, name, args, span),
            StlKind::Array(elem, len) => {
                self.stl_array_call(&recv, cname, elem, len, name, args, span)
            }
            StlKind::Map(k, v) | StlKind::UnorderedMap(k, v) => {
                self.stl_map_call(&recv, cname, k, v, name, args, span)
            }
            StlKind::Optional(inner) => match name {
                "has_value" => Some(stl_op(
                    StlCallOp::OptHasValue(inner),
                    CppType::Bool,
                    with_recv(vec![]),
                )),
                "value" => Some(stl_op(
                    StlCallOp::OptValue(inner.clone()),
                    inner,
                    with_recv(vec![]),
                )),
                "value_or" => {
                    let d = self.convert(args.remove(0), &inner, span);
                    Some(stl_op(
                        StlCallOp::OptValueOr(inner.clone()),
                        inner,
                        with_recv(vec![d]),
                    ))
                }
                "reset" => Some(stl_op(
                    StlCallOp::OptReset(inner),
                    CppType::Void,
                    with_recv(vec![]),
                )),
                _ => None,
            },
            StlKind::UniquePtr(inner) => match name {
                "get" => Some(stl_op(
                    StlCallOp::UniqueGet(inner.clone()),
                    CppType::Pointer {
                        pointee: Box::new(inner),
                        is_const: false,
                    },
                    with_recv(vec![]),
                )),
                "release" => Some(stl_op(
                    StlCallOp::UniqueRelease(inner.clone()),
                    CppType::Pointer {
                        pointee: Box::new(inner),
                        is_const: false,
                    },
                    with_recv(vec![]),
                )),
                "reset" => Some(stl_op(
                    StlCallOp::UniqueReset(inner, None),
                    CppType::Void,
                    with_recv(vec![]),
                )),
                _ => None,
            },
            StlKind::SharedPtr(inner) => match name {
                "get" => Some(stl_op(
                    StlCallOp::SharedGet(inner.clone()),
                    CppType::Pointer {
                        pointee: Box::new(inner),
                        is_const: false,
                    },
                    with_recv(vec![]),
                )),
                "use_count" => Some(stl_op(
                    StlCallOp::SharedUseCount(inner),
                    CppType::Long,
                    with_recv(vec![]),
                )),
                "reset" => Some(stl_op(
                    StlCallOp::SharedReset(inner),
                    CppType::Void,
                    with_recv(vec![]),
                )),
                _ => None,
            },
            StlKind::OStringStream => match name {
                "str" => Some(stl_op(
                    StlCallOp::OStringStreamStr,
                    CppType::Class("std::string".to_owned()),
                    with_recv(vec![]),
                )),
                _ => None,
            },
            StlKind::VectorIter(_)
            | StlKind::ArrayIter(_, _)
            | StlKind::MapIter(_, _)
            | StlKind::StringIter
            | StlKind::BackInsertIter(_) => None,
            StlKind::OStream { .. }
            | StlKind::NulloptT
            | StlKind::InitializerList(_)
            | StlKind::Pair(_, _) => None,
        }
    }
}
