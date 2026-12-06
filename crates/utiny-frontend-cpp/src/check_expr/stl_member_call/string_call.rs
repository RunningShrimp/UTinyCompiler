use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stl_string_call(
        &mut self,
        recv: &CheckedExpr,
        name: &str,
        mut args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let strty = CppType::Class("std::string".to_owned());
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
            "size" | "length" => Some(stl_op(StlCallOp::StrSize, CppType::Long, with_recv(vec![]))),
            "empty" => Some(stl_op(
                StlCallOp::StrEmpty,
                CppType::Bool,
                with_recv(vec![]),
            )),
            "clear" => Some(stl_op(
                StlCallOp::StrClear,
                CppType::Void,
                with_recv(vec![]),
            )),
            "push_back" => Some(stl_op(
                StlCallOp::StrPushBack,
                CppType::Void,
                with_recv(vec![args.remove(0)]),
            )),
            "append" => {
                let a = self.to_string_type(args.remove(0), span);
                Some(stl_op(StlCallOp::StrAppend, strty, with_recv(vec![a])))
            }
            "substr" => {
                let pos = args.remove(0);
                let len = if args.is_empty() {
                    CheckedExpr {
                        kind: CheckedExprKind::UIntLit(u64::MAX),
                        ty: CppType::ULong,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    }
                } else {
                    args.remove(0)
                };
                let pos = self.convert(pos, &CppType::ULong, span);
                let len = self.convert(len, &CppType::ULong, span);
                Some(stl_op(
                    StlCallOp::StrSubstr,
                    strty,
                    with_recv(vec![pos, len]),
                ))
            }
            "find" => {
                let a = self.to_string_type(args.remove(0), span);
                Some(stl_op(
                    StlCallOp::StrFind,
                    CppType::ULong,
                    with_recv(vec![a]),
                ))
            }
            "rfind" => {
                let a = self.to_string_type(args.remove(0), span);
                Some(stl_op(
                    StlCallOp::StrRFind,
                    CppType::ULong,
                    with_recv(vec![a]),
                ))
            }
            "compare" => {
                let a = self.to_string_type(args.remove(0), span);
                Some(stl_op(
                    StlCallOp::StrCompare,
                    CppType::Int,
                    with_recv(vec![a]),
                ))
            }
            "c_str" => Some(stl_op(
                StlCallOp::StrCStr,
                CppType::const_char_ptr(),
                with_recv(vec![]),
            )),
            "at" => Some(stl_op(
                StlCallOp::StrIndex,
                CppType::Char,
                with_recv(vec![args.remove(0)]),
            )),
            "begin" => Some(stl_op(
                StlCallOp::StrBegin,
                CppType::Class("std::string::iterator".to_owned()),
                with_recv(vec![]),
            )),
            "end" => Some(stl_op(
                StlCallOp::StrEnd,
                CppType::Class("std::string::iterator".to_owned()),
                with_recv(vec![]),
            )),
            _ => None,
        }
    }
}
