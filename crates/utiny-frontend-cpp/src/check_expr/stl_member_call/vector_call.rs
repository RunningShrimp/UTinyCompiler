use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stl_vector_call(
        &mut self,
        recv: &CheckedExpr,
        cname: &str,
        elem: CppType,
        name: &str,
        mut args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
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
        match name {
            "push_back" | "emplace_back" => {
                let a = self.convert(args.remove(0), &elem, span);
                Some(stl_op(
                    StlCallOp::VecPushBack(elem),
                    CppType::Void,
                    with_recv(vec![a]),
                ))
            }
            "pop_back" => Some(stl_op(
                StlCallOp::VecPopBack(elem),
                CppType::Void,
                with_recv(vec![]),
            )),
            "size" => Some(stl_op(
                StlCallOp::VecSize(elem),
                CppType::Long,
                with_recv(vec![]),
            )),
            "empty" => Some(stl_op(
                StlCallOp::VecEmpty(elem),
                CppType::Bool,
                with_recv(vec![]),
            )),
            "capacity" => Some(stl_op(
                StlCallOp::VecCapacity(elem),
                CppType::Long,
                with_recv(vec![]),
            )),
            "reserve" => Some(stl_op(
                StlCallOp::VecReserve(elem),
                CppType::Void,
                with_recv(vec![args.remove(0)]),
            )),
            "resize" => Some(stl_op(
                StlCallOp::VecResize(elem),
                CppType::Void,
                with_recv(vec![args.remove(0)]),
            )),
            "clear" => Some(stl_op(
                StlCallOp::VecClear(elem),
                CppType::Void,
                with_recv(vec![]),
            )),
            "front" => Some(stl_op(
                StlCallOp::VecFront(elem.clone()),
                elem,
                with_recv(vec![]),
            )),
            "back" => Some(stl_op(
                StlCallOp::VecBack(elem.clone()),
                elem,
                with_recv(vec![]),
            )),
            "at" => {
                let i = args.remove(0);
                Some(stl_op(
                    StlCallOp::VecIndex(elem.clone()),
                    elem,
                    with_recv(vec![i]),
                ))
            }
            "data" => Some(stl_op(
                StlCallOp::VecData(elem.clone()),
                CppType::Pointer {
                    pointee: Box::new(elem),
                    is_const: false,
                },
                with_recv(vec![]),
            )),
            "begin" => Some(stl_op(
                StlCallOp::VecBegin(elem.clone()),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            "end" => Some(stl_op(
                StlCallOp::VecEnd(elem.clone()),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            "insert" => {
                let pos = args.remove(0);
                let v = self.convert(args.remove(0), &elem, span);
                Some(stl_op(
                    StlCallOp::VecInsert(elem),
                    CppType::Void,
                    with_recv(vec![pos, v]),
                ))
            }
            "erase" => {
                let pos = args.remove(0);
                Some(stl_op(
                    StlCallOp::VecErase(elem),
                    CppType::Void,
                    with_recv(vec![pos]),
                ))
            }
            _ => None,
        }
    }
}
