use super::*;

// ============================================================================
// std:: free function recognition (move, swap, make_*, algorithms, string utils)
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn call_std(
        &mut self,
        name: &str,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let short = name.strip_prefix("std::").unwrap_or(name);
        match short {
            "move" => {
                let inner = args.into_iter().next()?;
                let ty = inner.ty.strip_ref().clone();
                // Mark source variable as moved-from
                if let CheckedExprKind::Var(n) = &inner.kind {
                    if let Some(v) = self.lookup_mut(n) {
                        v.moved = true;
                    }
                }
                Some(CheckedExpr {
                    kind: CheckedExprKind::MoveExpr(Box::new(inner)),
                    ty,
                    cat: ValueCat::XValue,
                    span: span.clone(),
                })
            }
            "forward" => args.into_iter().next(),
            "swap" => {
                let mut it = args.into_iter();
                let a = it.next()?;
                let b = it.next()?;
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::AlgoSwap(a.ty.clone()),
                        args: vec![a, b],
                    },
                    ty: CppType::Void,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "make_pair" => {
                let mut it = args.into_iter();
                let a = it.next()?;
                let b = it.next()?;
                let ta = a.ty.strip_ref().clone();
                let tb = b.ty.strip_ref().clone();
                let pair_ty =
                    CppType::Class(format!("std::pair<{}, {}>", ta.display(), tb.display()));
                self.s
                    .ensure_stl_class(&pair_name(&ta, &tb), StlKind::Pair(ta.clone(), tb.clone()));
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::PairMake(ta, tb),
                        args: vec![a, b],
                    },
                    ty: pair_ty,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "make_unique" | "make_shared" => {
                // std::make_unique<T>(args...) / std::make_shared<T>(args...)
                // Template args are attached to the FuncRef callee name; handled in call().
                None
            }
            "to_string" => {
                let a = args.into_iter().next()?;
                let (op, target) = match a.ty {
                    CppType::Double | CppType::Float => (StlCallOp::ToStringF64, CppType::Double),
                    CppType::ULong | CppType::ULongLong => {
                        (StlCallOp::ToStringU64, CppType::ULongLong)
                    }
                    _ => (StlCallOp::ToStringI64, CppType::LongLong),
                };
                let a = self.convert(a, &target, span);
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp { op, args: vec![a] },
                    ty: CppType::Class("std::string".to_owned()),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "stoi" => {
                let a = args.into_iter().next()?;
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::Stoi,
                        args: vec![a],
                    },
                    ty: CppType::Int,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "stod" => {
                let a = args.into_iter().next()?;
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::Stod,
                        args: vec![a],
                    },
                    ty: CppType::Double,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "sqrt" | "floor" | "ceil" | "fabs" | "sin" | "cos" | "tan" | "log" | "exp"
            | "round" | "trunc" => {
                let a = args.into_iter().next()?;
                let op = match short {
                    "sqrt" => "Sqrt",
                    "floor" => "Floor",
                    "ceil" => "Ceil",
                    "fabs" => "Fabs",
                    "sin" => "Sin",
                    "cos" => "Cos",
                    "tan" => "Tan",
                    "log" => "Log",
                    "exp" => "Exp",
                    "round" => "Round",
                    "trunc" => "Trunc",
                    _ => unreachable!(),
                };
                Some(self.math_call1(op, a, span))
            }
            "pow" | "fmod" | "atan2" => {
                let mut it = args.into_iter();
                let a = it.next()?;
                let b = it.next()?;
                Some(self.math_call2(short, a, b, span))
            }
            "abs" => {
                let a = args.into_iter().next()?;
                Some(self.math_call1("Fabs", a, span))
            }
            "isnan" | "isinf" => {
                let a = args.into_iter().next()?;
                let sym = if short == "isnan" {
                    "__utiny_cpp_isnan"
                } else {
                    "__utiny_cpp_isinf"
                };
                Some(CheckedExpr {
                    kind: CheckedExprKind::CallDirect {
                        mangled: sym.to_owned(),
                        args: vec![a],
                    },
                    ty: CppType::Bool,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "min" | "max" | "clamp" => {
                let ty = args.first().map(|a| a.ty.clone())?;
                let op = match short {
                    "min" => StlCallOp::AlgoMin(ty.clone()),
                    "max" => StlCallOp::AlgoMax(ty.clone()),
                    _ => StlCallOp::AlgoClamp(ty.clone()),
                };
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp { op, args },
                    ty,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "sort" | "stable_sort" | "reverse" | "fill" | "copy" | "transform" | "find"
            | "find_if" | "count" | "count_if" | "lower_bound" | "upper_bound"
            | "binary_search" | "accumulate" => {
                let elem = args.first().and_then(|a| iter_elem_ty(&a.ty));
                let op = match short {
                    "sort" => StlCallOp::AlgoSort(elem.clone().unwrap_or(CppType::Int)),
                    "stable_sort" => {
                        StlCallOp::AlgoStableSort(elem.clone().unwrap_or(CppType::Int))
                    }
                    "reverse" => StlCallOp::AlgoReverse(elem.clone().unwrap_or(CppType::Int)),
                    "fill" => StlCallOp::AlgoFill(elem.clone().unwrap_or(CppType::Int)),
                    "copy" => StlCallOp::AlgoCopy(elem.clone().unwrap_or(CppType::Int)),
                    "transform" => StlCallOp::AlgoTransform(elem.clone().unwrap_or(CppType::Int)),
                    "find" => StlCallOp::AlgoFind(elem.clone().unwrap_or(CppType::Int)),
                    "find_if" => StlCallOp::AlgoFindIf(elem.clone().unwrap_or(CppType::Int)),
                    "count" => StlCallOp::AlgoCount(elem.clone().unwrap_or(CppType::Int)),
                    "count_if" => StlCallOp::AlgoCountIf(elem.clone().unwrap_or(CppType::Int)),
                    "lower_bound" => {
                        StlCallOp::AlgoLowerBound(elem.clone().unwrap_or(CppType::Int))
                    }
                    "upper_bound" => {
                        StlCallOp::AlgoUpperBound(elem.clone().unwrap_or(CppType::Int))
                    }
                    "binary_search" => {
                        StlCallOp::AlgoBinarySearch(elem.clone().unwrap_or(CppType::Int))
                    }
                    "accumulate" => StlCallOp::AlgoAccumulate(elem.clone().unwrap_or(CppType::Int)),
                    _ => unreachable!(),
                };
                let rt = match short {
                    "find" | "find_if" | "lower_bound" | "upper_bound" => {
                        args.first().map(|a| a.ty.clone())?
                    }
                    "count" | "count_if" => CppType::Long,
                    "binary_search" => CppType::Bool,
                    "accumulate" => args.get(2).map(|a| a.ty.clone())?,
                    _ => CppType::Void,
                };
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp { op, args },
                    ty: rt,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "back_inserter" => {
                let a = args.into_iter().next()?;
                let elem = match &a.ty {
                    CppType::Class(cn) => {
                        match self.s.classes.get(cn).and_then(|c| c.stl_kind.clone()) {
                            Some(StlKind::Vector(e)) => e,
                            _ => CppType::Error,
                        }
                    }
                    _ => CppType::Error,
                };
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::BackInserter(elem.clone()),
                        args: vec![a],
                    },
                    ty: CppType::Class(format!("std::back_insert_iterator<{}>", elem.display())),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            _ => None,
        }
    }

    pub(crate) fn math_call1(&mut self, op: &str, a: CheckedExpr, span: &Span) -> CheckedExpr {
        let sym = match op {
            "Sqrt" => "__utiny_cpp_sqrt",
            "Floor" => "__utiny_cpp_floor",
            "Ceil" => "__utiny_cpp_ceil",
            "Fabs" => "__utiny_cpp_fabs",
            "Sin" => "__utiny_cpp_sin",
            "Cos" => "__utiny_cpp_cos",
            "Tan" => "__utiny_cpp_tan",
            "Log" => "__utiny_cpp_log",
            "Exp" => "__utiny_cpp_exp",
            "Round" => "__utiny_cpp_round",
            "Trunc" => "__utiny_cpp_trunc",
            _ => "__utiny_cpp_fabs",
        };
        CheckedExpr {
            kind: CheckedExprKind::CallDirect {
                mangled: sym.to_owned(),
                args: vec![a],
            },
            ty: CppType::Double,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}
