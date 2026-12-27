//! Contract tests for `utiny-frontend-kit` (`TEST-V2-KIT-01..06`).

use utiny_abi::TargetSpec;
use utiny_frontend_kit::{
    Assoc, ByteCursor, DepthGuard, FieldSpec, InfixOp, PrattDriver, RecoveryBudget, ScopeStack,
    SsaFrontendBuilder, TokenStream, align_up, compute_struct_layout, compute_union_layout,
    did_you_mean_message, edit_distance, parse_expr_bp, ptr_layout, scalar_int_layout,
    suggest_identifier,
};
use utiny_ir::ssa::{
    BinOp, CallingConv, ICmpPred, Inst, Linkage, SsaTypeTable, Term, TrapCode, dump_ssa_module,
};

#[test]
fn test_v2_kit_01_cursor_comments_idents_and_c_escapes() {
    let src = "  // line\n/* block */ foo_1$ \"\\n\\x41\\102\"";
    let mut c = ByteCursor::new(src);
    c.skip_horizontal_ws();
    assert!(c.skip_line_comment());
    assert!(c.eat('\n'));
    assert_eq!(c.skip_c_block_comment(), Ok(true));
    c.skip_horizontal_ws();
    let start = c.pos();
    assert_eq!(c.scan_c_ident(), Some("foo_1$"));
    let span = c.span_from("test.c", start);
    assert_eq!(&src[span.start..span.end], "foo_1$");
    c.skip_horizontal_ws();
    assert!(c.eat('"'));
    assert!(c.eat('\\'));
    assert_eq!(c.unescape_c_char(), Some('\n'));
    assert!(c.eat('\\'));
    assert_eq!(c.unescape_c_char(), Some('A'));
    assert!(c.eat('\\'));
    assert_eq!(c.unescape_c_char(), Some('B'));
    assert!(c.eat('"'));
    assert!(c.is_eof());

    let mut bad = ByteCursor::new("/* unterminated");
    assert_eq!(
        bad.skip_c_block_comment(),
        Err(utiny_frontend_kit::cursor::UnterminatedComment)
    );

    for invalid in ["400", "x110000", "xFFFFFFFFF", "x", "q"] {
        let mut esc = ByteCursor::new(invalid);
        assert_eq!(
            esc.unescape_c_char(),
            None,
            "expected None for escape `{invalid}`"
        );
        assert_eq!(esc.pos(), 0, "expected cursor pos restored for `{invalid}`");
    }
}

#[test]
fn test_v2_kit_02_token_stream_checkpoint_rewind_and_bounded_sync() {
    let toks = ["a", "+", "b", ";", "c", ";", "d"];
    let mut s = TokenStream::new(&toks);
    assert_eq!(s.peek(), Some(&"a"));
    assert_eq!(s.peek_nth(2), Some(&"b"));
    let cp = s.checkpoint();
    assert_eq!(s.bump(), Some(&"a"));
    assert_eq!(s.bump_if(|t| *t == "+"), Some(&"+"));
    s.rewind(cp);
    assert_eq!(s.pos(), 0);

    // Budget charges one step per skipped token ("a", "+", "b" = 3 steps) and matches ";".
    let mut budget = RecoveryBudget::new(3);
    assert!(s.sync_until(|t| *t == ";", &mut budget));
    assert_eq!(s.peek(), Some(&";"));
    assert_eq!(budget.steps(), 3);
    // Next non-matching token ("c") hits exhausted budget -> drains to EOF and returns false.
    assert!(s.bump().is_some());
    assert!(!s.sync_until(|t| *t == "d", &mut budget));
    assert!(s.is_eof(), "exhausted budget must drain stream to EOF");

    // Reaching EOF without matching returns false even with remaining budget.
    let mut s2 = TokenStream::new(&toks);
    let mut ample = RecoveryBudget::new(10);
    assert!(!s2.sync_until(|t| *t == "missing", &mut ample));
    assert!(s2.is_eof());
}

struct MiniPratt<'a> {
    tokens: &'a [&'a str],
    pos: usize,
    depth: DepthGuard,
}

impl<'a> PrattDriver for MiniPratt<'a> {
    type Expr = String;
    type Op = &'a str;
    type Error = &'static str;

    fn parse_prefix(&mut self) -> Result<Self::Expr, Self::Error> {
        let tok = *self.tokens.get(self.pos).ok_or("eof")?;
        self.pos += 1;
        Ok(tok.to_owned())
    }

    fn peek_infix(&self) -> Option<InfixOp<Self::Op>> {
        let op = *self.tokens.get(self.pos)?;
        match op {
            "+" | "-" => Some(InfixOp {
                op,
                prec: 1,
                assoc: Assoc::Left,
            }),
            "*" => Some(InfixOp {
                op,
                prec: 2,
                assoc: Assoc::Left,
            }),
            "^" => Some(InfixOp {
                op,
                prec: 3,
                assoc: Assoc::Right,
            }),
            "@" => Some(InfixOp {
                op,
                prec: 200,
                assoc: Assoc::Left,
            }),
            "#" => Some(InfixOp {
                op,
                prec: 201,
                assoc: Assoc::Left,
            }),
            _ => None,
        }
    }

    fn consume_infix(&mut self, _op: &Self::Op) {
        self.pos += 1;
    }

    fn combine_infix(
        &mut self,
        op: Self::Op,
        lhs: Self::Expr,
        rhs: Self::Expr,
    ) -> Result<Self::Expr, Self::Error> {
        Ok(format!("({lhs}{op}{rhs})"))
    }

    fn depth_guard(&mut self) -> &mut DepthGuard {
        &mut self.depth
    }

    fn depth_exceeded(&mut self) -> Self::Error {
        "depth"
    }
}

#[test]
fn test_v2_kit_03_pratt_precedence_associativity_and_depth_guard() {
    let toks = ["1", "+", "2", "*", "3", "^", "4", "^", "5"];
    let mut driver = MiniPratt {
        tokens: &toks,
        pos: 0,
        depth: DepthGuard::new(16),
    };
    let expr = parse_expr_bp(&mut driver, 0).expect("parse ok");
    assert_eq!(expr, "(1+(2*(3^(4^5))))");

    let hi_toks = ["1", "@", "2", "#", "3"];
    let mut hi_driver = MiniPratt {
        tokens: &hi_toks,
        pos: 0,
        depth: DepthGuard::new(16),
    };
    assert_eq!(parse_expr_bp(&mut hi_driver, 0), Ok("(1@(2#3))".to_owned()));

    let mut shallow = MiniPratt {
        tokens: &toks,
        pos: 0,
        depth: DepthGuard::new(2),
    };
    assert_eq!(parse_expr_bp(&mut shallow, 0), Err("depth"));
    assert_eq!(shallow.depth.depth(), 0);
}

#[test]
fn test_v2_kit_04_layout_struct_union_packed_aligned_and_overflow() {
    assert_eq!(align_up(0, 8), Some(0));
    assert_eq!(align_up(5, 8), Some(8));
    assert_eq!(align_up(5, 3), None);
    assert_eq!(align_up(u64::MAX, 8), None);

    let fields = [
        FieldSpec { size: 1, align: 1 },
        FieldSpec { size: 4, align: 4 },
        FieldSpec { size: 1, align: 1 },
    ];
    let normal = compute_struct_layout(&fields, false, 0).expect("normal");
    assert_eq!(normal.offsets, vec![0, 4, 8]);
    assert_eq!((normal.size, normal.align), (12, 4));

    let packed = compute_struct_layout(&fields, true, 0).expect("packed");
    assert_eq!(packed.offsets, vec![0, 1, 5]);
    assert_eq!((packed.size, packed.align), (6, 1));

    let over_aligned = compute_struct_layout(&fields, false, 16).expect("aligned");
    assert_eq!((over_aligned.size, over_aligned.align), (16, 16));

    let u = compute_union_layout(&fields, false, 8).expect("union");
    assert_eq!((u.size, u.align), (8, 8));

    let x86 = TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("x86");
    let wasm = TargetSpec::from_triple("wasm32-unknown-unknown").expect("wasm");
    assert_eq!(ptr_layout(&x86), FieldSpec { size: 8, align: 8 });
    assert_eq!(ptr_layout(&wasm), FieldSpec { size: 4, align: 4 });
    assert_eq!(
        scalar_int_layout(&x86, 128),
        Some(FieldSpec {
            size: 16,
            align: 16
        })
    );
    assert_eq!(
        scalar_int_layout(&wasm, 128),
        Some(FieldSpec {
            size: 16,
            align: 16
        })
    );
    assert_eq!(scalar_int_layout(&x86, 0), None);
    assert_eq!(scalar_int_layout(&x86, 256), None);
}

#[test]
fn test_v2_kit_05_diag_suggest_identifier_and_scope_suggestions() {
    assert_eq!(edit_distance("kitten", "sitting"), 3);
    assert_eq!(
        suggest_identifier("prnt", ["print", "format", "value"]),
        Some("print")
    );
    assert_eq!(did_you_mean_message(Some("count")), "did you mean `count`?");
    assert_eq!(did_you_mean_message(None), "");

    let mut scope = ScopeStack::new();
    scope.push();
    scope.define("total_sum", 1);
    scope.push();
    scope.define("item", 2);
    assert_eq!(scope.find_similar_name("itme"), Some("item"));
    assert_eq!(scope.find_similar_name("total_sm"), Some("total_sum"));
}

#[test]
fn test_v2_kit_06_ssa_frontend_builder_control_flow_verifies() {
    let mut b = SsaFrontendBuilder::new("kit_demo", "x86_64-unknown-linux-gnu");
    b.set_source_file("demo.c");
    b.begin_function(
        "demo",
        Linkage::External,
        CallingConv::C,
        vec![("a", SsaTypeTable::I32), ("b", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let a = b.param_value(0);
    let bv = b.param_value(1);
    b.bind_local("a", a, SsaTypeTable::I32);
    assert_eq!(b.lookup_local("a"), Some((a, SsaTypeTable::I32)));

    let zero = b.emit(
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    let a_pos = b.emit(
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Sgt,
            lhs: a,
            rhs: zero,
        },
    );
    let both = b.emit_short_circuit_and(a_pos, |s| {
        s.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Sgt,
                lhs: bv,
                rhs: zero,
            },
        )
    });
    let either = b.emit_short_circuit_or(both, |s| {
        s.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: a,
                rhs: bv,
            },
        )
    });
    let slot = b.emit(
        SsaTypeTable::PTR,
        Inst::Alloca {
            ty: SsaTypeTable::I32,
            align: 4,
            count: None,
        },
    );
    b.emit_if_else(
        either,
        |s| {
            let sum = s.emit(
                SsaTypeTable::I32,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: a,
                    rhs: bv,
                },
            );
            s.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: slot,
                    val: sum,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
        },
        |s| {
            s.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: slot,
                    val: zero,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
        },
    );
    let one = b.emit(
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    b.emit_while_loop(
        |s| {
            let cur = s.emit(
                SsaTypeTable::I32,
                Inst::Load {
                    ptr: slot,
                    ty: SsaTypeTable::I32,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            s.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Sgt,
                    lhs: cur,
                    rhs: zero,
                },
            )
        },
        |s| {
            let cur = s.emit(
                SsaTypeTable::I32,
                Inst::Load {
                    ptr: slot,
                    ty: SsaTypeTable::I32,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let next = s.emit(
                SsaTypeTable::I32,
                Inst::BinOp {
                    op: BinOp::Sub,
                    lhs: cur,
                    rhs: one,
                },
            );
            s.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: slot,
                    val: next,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
        },
    );
    let ret_val = b.emit(
        SsaTypeTable::I32,
        Inst::Load {
            ptr: slot,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    b.terminate(Term::Ret(Some(ret_val)));
    b.finish_function();

    // Short-circuit `rhs_fn` that terminates its block must not emit a bogus Phi edge.
    b.begin_function(
        "short_circuit_trap",
        Linkage::External,
        CallingConv::C,
        vec![("cond", SsaTypeTable::I1)],
        SsaTypeTable::I1,
        false,
    );
    let c = b.param_value(0);
    let sc_res = b.emit_short_circuit_and(c, |s| {
        s.terminate(Term::Trap(TrapCode::ExplicitTrap));
        c
    });
    b.terminate(Term::Ret(Some(sc_res)));
    b.finish_function();

    let verified = b
        .finish_verified()
        .expect("SsaFrontendBuilder output must pass verify_ssa");
    let dumped = dump_ssa_module(verified.data());
    assert!(dumped.contains("demo"), "{dumped}");
    assert!(dumped.contains("phi"), "{dumped}");
    assert!(dumped.contains("short_circuit_trap"), "{dumped}");
}
