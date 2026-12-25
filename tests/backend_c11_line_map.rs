//! T34: `c11-emit` `#line` mapping (adjudication item 2, second half).
//!
//! Blocks that carry a `SourceSpan` must surface as `#line N "file"` anchors in
//! the emitted C text (line numbers resolved against `CodegenOptions.sources`),
//! so host-compiler diagnostics point back at the original source line.
//! Unspanned blocks (optimizer-rebuilt, traps) stay clean; emission stays
//! byte-deterministic.

mod common;

use common::native_testkit::C11_BACKEND;
use utiny_backend::registry::BackendRegistry;
use utiny_backend::spi::{CodegenOptions, EmitKind};
use utiny_core::diagnostic::SourceSpan;
use utiny_lir::{LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg};

/// The fixture "source file": three lines, so offset 30 lands on line 3.
const FIXTURE: &str = "int kept() { return 1; }\n\nint main() { return 0; }\n";

/// One-block function returning constant 7; the block carries `source`.
fn spanned_main() -> LirFunction {
    LirFunction {
        name: "main".to_owned(),
        params: vec![],
        results: vec![LirType::I32],
        entry: 0,
        blocks: vec![LirBlock {
            id: 0,
            insts: vec![LirInst::ConstInt {
                dst: Reg(0),
                ty: LirType::I32,
                bits: 7,
            }],
            terminator: LirTerminator::Return(vec![Reg(0)]),
            source: Some(SourceSpan {
                file: "src/main.c".to_owned(),
                start: 30,
                end: 38,
            }),
        }],
    }
}

/// Same shape, but the block carries no span (optimizer-rebuilt).
fn unspanned_main() -> LirFunction {
    let mut f = spanned_main();
    f.blocks[0].source = None;
    f
}

fn opts(safety_checks: bool) -> CodegenOptions {
    CodegenOptions {
        debug: false,
        safety_checks,
        opt_level: 0,
        sources: [("src/main.c".to_owned(), FIXTURE.to_owned())]
            .into_iter()
            .collect(),
        target_triple: None,
        freestanding: false,
    }
}

fn emit(module: &[LirFunction], safety_checks: bool) -> String {
    match BackendRegistry::builtin()
        .get(C11_BACKEND)
        .unwrap()
        .compile_lir(module, EmitKind::C11, &opts(safety_checks))
    {
        Ok(out) => out.text,
        Err(diagnostic) => panic!(
            "c11-emit failed: {} {}",
            diagnostic.code, diagnostic.message
        ),
    }
}

#[test]
fn t01_spanned_block_emits_line_directive() {
    let text = emit(&[spanned_main()], true);
    assert!(
        text.contains("#line 3 \"src/main.c\""),
        "expected a `#line 3` anchor for the spanned block, got:\n{text}"
    );
}

#[test]
fn t02_unspanned_blocks_stay_clean() {
    let text = emit(&[unspanned_main()], true);
    assert!(
        !text.contains("#line"),
        "unspanned blocks must not gain #line noise, got:\n{text}"
    );
}

#[test]
fn t03_emission_is_byte_deterministic() {
    let a = emit(&[spanned_main(), unspanned_main()], true);
    let b = emit(&[spanned_main(), unspanned_main()], true);
    assert_eq!(a, b, "repeated emission must be byte-identical");
}
