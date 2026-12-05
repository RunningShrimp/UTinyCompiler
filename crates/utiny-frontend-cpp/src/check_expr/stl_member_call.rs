use super::*;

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
            StlKind::String | StlKind::StringView => {
                let strty = CppType::Class("std::string".to_owned());
                match name {
                    "size" | "length" => {
                        Some(stl_op(StlCallOp::StrSize, CppType::Long, with_recv(vec![])))
                    }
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
            StlKind::Vector(elem) => match name {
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
            },
            StlKind::Array(elem, len) => match name {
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
            },
            StlKind::Map(k, v) | StlKind::UnorderedMap(k, v) => {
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
