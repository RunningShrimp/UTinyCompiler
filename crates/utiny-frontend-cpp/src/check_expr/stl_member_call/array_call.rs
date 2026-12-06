use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn stl_array_call(
        &mut self,
        recv: &CheckedExpr,
        cname: &str,
        elem: CppType,
        len: u64,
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
            "size" => Some(stl_op(
                StlCallOp::ArrSize(len),
                CppType::Long,
                with_recv(vec![]),
            )),
            "empty" => Some(stl_op(
                StlCallOp::ArrEmpty(len),
                CppType::Bool,
                with_recv(vec![]),
            )),
            "at" => {
                let i = args.remove(0);
                Some(stl_op(
                    StlCallOp::ArrIndex(elem.clone(), len),
                    elem,
                    with_recv(vec![i]),
                ))
            }
            "front" => Some(stl_op(
                StlCallOp::ArrFront(elem.clone(), len),
                elem,
                with_recv(vec![]),
            )),
            "back" => Some(stl_op(
                StlCallOp::ArrBack(elem.clone(), len),
                elem,
                with_recv(vec![]),
            )),
            "fill" => {
                let v = self.convert(args.remove(0), &elem, span);
                Some(stl_op(
                    StlCallOp::ArrFill(elem, len),
                    CppType::Void,
                    with_recv(vec![v]),
                ))
            }
            "begin" => Some(stl_op(
                StlCallOp::ArrBegin(elem.clone(), len),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            "end" => Some(stl_op(
                StlCallOp::ArrEnd(elem.clone(), len),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            _ => None,
        }
    }
}
