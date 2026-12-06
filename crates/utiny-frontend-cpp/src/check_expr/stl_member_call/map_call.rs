use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn stl_map_call(
        &mut self,
        recv: &CheckedExpr,
        cname: &str,
        k: CppType,
        v: CppType,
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
        let bool_t = CppType::Bool;
        match name {
            "at" => {
                let key = self.convert(args.remove(0), &k, span);
                Some(stl_op(
                    StlCallOp::MapAt(k.clone(), v.clone()),
                    v.clone(),
                    with_recv(vec![key]),
                ))
            }
            "insert" | "emplace" => {
                let (key, val) = if args.len() == 1 {
                    // insert(pair)
                    let p = args.remove(0);
                    let first = self.field_of(p.clone(), "first", span);
                    let second = self.field_of(p, "second", span);
                    (first, second)
                } else {
                    let key = self.convert(args.remove(0), &k, span);
                    let val = self.convert(args.remove(0), &v, span);
                    (key, val)
                };
                let op = if name == "insert" {
                    StlCallOp::MapInsert(k.clone(), v.clone())
                } else {
                    StlCallOp::MapEmplace(k.clone(), v.clone())
                };
                Some(stl_op(op, CppType::Void, with_recv(vec![key, val])))
            }
            "find" => {
                let key = self.convert(args.remove(0), &k, span);
                Some(stl_op(
                    StlCallOp::MapFind(k.clone(), v.clone()),
                    CppType::Class(format!("{cname}::iterator")),
                    with_recv(vec![key]),
                ))
            }
            "contains" | "count" => {
                let key = self.convert(args.remove(0), &k, span);
                let (op, ty) = if name == "contains" {
                    (StlCallOp::MapContains(k.clone(), v.clone()), bool_t)
                } else {
                    (StlCallOp::MapCount(k.clone(), v.clone()), CppType::Long)
                };
                Some(stl_op(op, ty, with_recv(vec![key])))
            }
            "erase" => {
                let key = self.convert(args.remove(0), &k, span);
                Some(stl_op(
                    StlCallOp::MapErase(k.clone(), v.clone()),
                    CppType::Long,
                    with_recv(vec![key]),
                ))
            }
            "size" => Some(stl_op(
                StlCallOp::MapSize(k.clone(), v.clone()),
                CppType::Long,
                with_recv(vec![]),
            )),
            "empty" => Some(stl_op(
                StlCallOp::MapEmpty(k.clone(), v.clone()),
                bool_t,
                with_recv(vec![]),
            )),
            "clear" => Some(stl_op(
                StlCallOp::MapClear(k.clone(), v.clone()),
                CppType::Void,
                with_recv(vec![]),
            )),
            "begin" => Some(stl_op(
                StlCallOp::MapBegin(k.clone(), v.clone()),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            "end" => Some(stl_op(
                StlCallOp::MapEnd(k.clone(), v.clone()),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            _ => None,
        }
    }
}
