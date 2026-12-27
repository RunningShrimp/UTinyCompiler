//! Milestone 2A tests for `utiny_frontend_c::c_v2`:
//! - Tokenization, standard-gated keywords, literals, and `attach_macro_origins`
//! - `TargetSpec`-driven `CTypeArena` & ABI layout engine (SysV64 / AAPCS64 / Wasm32)
//! - Complete C11/C23/GNU11 recursive-descent + precedence parser
//!
//! Test IDs: `TEST-V2-C-LEX-*`, `TEST-V2-C-TYPE-*`, `TEST-V2-C-PARSE-*`.

use std::io::Write;
use std::process::{Command, Stdio};

use utiny_base::diagnostic::{Diagnostic, DiagnosticLocation, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_c::c_v2::types::{CTypeArena, FieldLayoutInput, TypeId};
use utiny_frontend_c::c_v2::{
    CTokenKind, ExprKind, ExternalDecl, FloatSuffix, Keyword, MacroOriginEntry, RecordKind, Stmt,
    StringPrefix, TypeSpec, attach_macro_origins, lex_c_source, parse_c_source,
    parse_translation_unit_with_pragmas,
};
use utiny_frontend_c::preproc::{
    CStandard, FsHeaderProvider, MemoryHeaderProvider, PreprocConfig, default_sysroot_include_dirs,
    preprocess,
};
use utiny_frontend_kit::TargetSpec;

fn target(triple: &str) -> TargetSpec {
    TargetSpec::from_triple(triple).expect("supported target triple")
}

fn pp_cfg(triple: &str, standard: CStandard) -> PreprocConfig {
    PreprocConfig::new(target(triple), standard)
}

fn parse_ok(src: &str, standard: CStandard) -> utiny_frontend_c::c_v2::ParsedUnit {
    let unit = parse_c_source("test.c", src, target("x86_64-unknown-linux-gnu"), standard);
    assert!(
        !unit.diagnostics.has_errors(),
        "unexpected parse errors for:\n{src}\nerrors: {:#?}",
        unit.diagnostics.items()
    );
    unit
}

#[test]
fn test_v2_c_lex_01_standard_gated_keywords() {
    let src = "bool true false nullptr constexpr alignas alignof static_assert thread_local typeof typeof_unqual asm";

    // In C11 all of those are ordinary identifiers.
    let (c11_toks, c11_diags) = lex_c_source("kw.c", src, CStandard::C11);
    assert!(!c11_diags.has_errors(), "{:?}", c11_diags.items());
    for tok in c11_toks
        .iter()
        .filter(|t| !matches!(t.kind, CTokenKind::Eof))
    {
        assert!(
            matches!(tok.kind, CTokenKind::Ident(_)),
            "expected Ident in C11 for {:?}, got {:?}",
            tok.raw,
            tok.kind
        );
    }

    // In GNU11 `asm` and `typeof` are keywords, while C23 keywords remain Idents.
    let (gnu_toks, gnu_diags) = lex_c_source("kw.c", src, CStandard::Gnu11);
    assert!(!gnu_diags.has_errors(), "{:?}", gnu_diags.items());
    let gnu_kinds: Vec<_> = gnu_toks
        .iter()
        .filter(|t| !matches!(t.kind, CTokenKind::Eof))
        .map(|t| &t.kind)
        .collect();
    assert!(matches!(gnu_kinds[0], CTokenKind::Ident(s) if s == "bool"));
    assert!(matches!(gnu_kinds[9], CTokenKind::Kw(Keyword::Typeof)));
    assert!(matches!(gnu_kinds[10], CTokenKind::Ident(s) if s == "typeof_unqual"));
    assert!(matches!(gnu_kinds[11], CTokenKind::Kw(Keyword::Asm)));

    // In C23 the C23 keywords are keywords, while bare `asm` stays an Ident.
    let (c23_toks, c23_diags) = lex_c_source("kw.c", src, CStandard::C23);
    assert!(!c23_diags.has_errors(), "{:?}", c23_diags.items());
    let c23_kws: Vec<_> = c23_toks
        .iter()
        .filter(|t| !matches!(t.kind, CTokenKind::Eof))
        .map(|t| &t.kind)
        .collect();
    assert!(matches!(c23_kws[0], CTokenKind::Kw(Keyword::Bool)));
    assert!(matches!(c23_kws[1], CTokenKind::Kw(Keyword::True)));
    assert!(matches!(c23_kws[2], CTokenKind::Kw(Keyword::False)));
    assert!(matches!(c23_kws[3], CTokenKind::Kw(Keyword::Nullptr)));
    assert!(matches!(c23_kws[4], CTokenKind::Kw(Keyword::Constexpr)));
    assert!(matches!(c23_kws[5], CTokenKind::Kw(Keyword::Alignas)));
    assert!(matches!(c23_kws[6], CTokenKind::Kw(Keyword::Alignof)));
    assert!(matches!(c23_kws[7], CTokenKind::Kw(Keyword::StaticAssert)));
    assert!(matches!(c23_kws[8], CTokenKind::Kw(Keyword::ThreadLocal)));
    assert!(matches!(c23_kws[9], CTokenKind::Kw(Keyword::Typeof)));
    assert!(matches!(c23_kws[10], CTokenKind::Kw(Keyword::TypeofUnqual)));
    assert!(matches!(c23_kws[11], CTokenKind::Ident(s) if s == "asm"));
}

#[test]
fn test_v2_c_lex_02_integer_and_float_literals() {
    let src = "0x1fU 0755L 0b1010ULL 1'000'000 42wb 0x1p-3 3.5f 2.25l 1e4";
    let (toks, diags) = lex_c_source("num.c", src, CStandard::C23);
    assert!(!diags.has_errors(), "{:?}", diags.items());

    match &toks[0].kind {
        CTokenKind::Int(lit) => {
            assert_eq!(lit.value, 0x1f);
            assert!(lit.unsigned);
            assert_eq!(lit.long_count, 0);
        }
        other => panic!("expected Int, got {other:?}"),
    }
    match &toks[1].kind {
        CTokenKind::Int(lit) => {
            assert_eq!(lit.value, 0o755);
            assert!(!lit.unsigned);
            assert_eq!(lit.long_count, 1);
        }
        other => panic!("expected Int, got {other:?}"),
    }
    match &toks[2].kind {
        CTokenKind::Int(lit) => {
            assert_eq!(lit.value, 0b1010);
            assert!(lit.unsigned);
            assert_eq!(lit.long_count, 2);
        }
        other => panic!("expected Int, got {other:?}"),
    }
    match &toks[3].kind {
        CTokenKind::Int(lit) => assert_eq!(lit.value, 1_000_000),
        other => panic!("expected Int, got {other:?}"),
    }
    match &toks[4].kind {
        CTokenKind::Int(lit) => {
            assert_eq!(lit.value, 42);
            assert!(lit.bit_int);
        }
        other => panic!("expected Int, got {other:?}"),
    }
    match &toks[5].kind {
        CTokenKind::Float(lit) => {
            assert!((lit.value - 0.125).abs() < 1e-12);
            assert_eq!(lit.suffix, FloatSuffix::None);
        }
        other => panic!("expected Float, got {other:?}"),
    }
    match &toks[6].kind {
        CTokenKind::Float(lit) => {
            assert!((lit.value - 3.5).abs() < 1e-12);
            assert_eq!(lit.suffix, FloatSuffix::Float);
        }
        other => panic!("expected Float, got {other:?}"),
    }
    match &toks[7].kind {
        CTokenKind::Float(lit) => {
            assert!((lit.value - 2.25).abs() < 1e-12);
            assert_eq!(lit.suffix, FloatSuffix::LongDouble);
        }
        other => panic!("expected Float, got {other:?}"),
    }
    match &toks[8].kind {
        CTokenKind::Float(lit) => {
            assert!((lit.value - 10_000.0).abs() < 1e-12);
            assert_eq!(lit.suffix, FloatSuffix::None);
        }
        other => panic!("expected Float, got {other:?}"),
    }
}

#[test]
fn test_v2_c_lex_03_char_and_string_literals() {
    let src = r#"'\n' '\x41' '\101' u8"hi\n" L"A" u"B" U"\u00e9""#;
    let (toks, diags) = lex_c_source("str.c", src, CStandard::C23);
    assert!(!diags.has_errors(), "{:?}", diags.items());

    match &toks[0].kind {
        CTokenKind::Char(c) => assert_eq!(c.value, b'\n' as u32),
        other => panic!("expected Char, got {other:?}"),
    }
    match &toks[1].kind {
        CTokenKind::Char(c) => assert_eq!(c.value, 0x41),
        other => panic!("expected Char, got {other:?}"),
    }
    match &toks[2].kind {
        CTokenKind::Char(c) => assert_eq!(c.value, 0o101),
        other => panic!("expected Char, got {other:?}"),
    }
    match &toks[3].kind {
        CTokenKind::Str(s) => {
            assert_eq!(s.prefix, StringPrefix::U8);
            assert_eq!(s.bytes, b"hi\n");
        }
        other => panic!("expected Str, got {other:?}"),
    }
    match &toks[4].kind {
        CTokenKind::Str(s) => assert_eq!(s.prefix, StringPrefix::L),
        other => panic!("expected Str, got {other:?}"),
    }
    match &toks[5].kind {
        CTokenKind::Str(s) => assert_eq!(s.prefix, StringPrefix::U16),
        other => panic!("expected Str, got {other:?}"),
    }
    match &toks[6].kind {
        CTokenKind::Str(s) => {
            assert_eq!(s.prefix, StringPrefix::U32);
            assert_eq!(s.bytes, "\u{00e9}".as_bytes());
        }
        other => panic!("expected Str, got {other:?}"),
    }
}

#[test]
fn test_v2_c_lex_04_attach_macro_origins_dedup() {
    let mut bag = DiagnosticBag::default();
    let span = SourceSpan {
        file: "main.c".to_owned(),
        start: 10,
        end: 14,
    };
    bag.push_boxed(Diagnostic::user_source_with_span(
        "E-TEST", "parse", "boom", span, "fix",
    ));

    let origins = vec![
        // Two entries with the same (def_file, def_line) -> deduplicate to one!
        MacroOriginEntry {
            call_file: "main.c".to_owned(),
            call_start: 10,
            call_end: 14,
            def_file: "defs.h".to_owned(),
            def_start: 100,
            def_end: 104,
            def_line: Some(7),
            def_col: Some(9),
            macro_name: "FOO".to_owned(),
        },
        MacroOriginEntry {
            call_file: "main.c".to_owned(),
            call_start: 11,
            call_end: 13,
            def_file: "defs.h".to_owned(),
            def_start: 110,
            def_end: 114,
            def_line: Some(7),
            def_col: Some(19),
            macro_name: "FOO".to_owned(),
        },
        // Same (start, end) with location = None -> deduplicate to one!
        MacroOriginEntry {
            call_file: "main.c".to_owned(),
            call_start: 10,
            call_end: 14,
            def_file: "raw.h".to_owned(),
            def_start: 20,
            def_end: 25,
            def_line: None,
            def_col: None,
            macro_name: "BAR".to_owned(),
        },
        MacroOriginEntry {
            call_file: "main.c".to_owned(),
            call_start: 10,
            call_end: 14,
            def_file: "raw.h".to_owned(),
            def_start: 20,
            def_end: 25,
            def_line: None,
            def_col: None,
            macro_name: "BAR".to_owned(),
        },
        // Non-overlapping span -> must NOT attach.
        MacroOriginEntry {
            call_file: "main.c".to_owned(),
            call_start: 50,
            call_end: 60,
            def_file: "other.h".to_owned(),
            def_start: 0,
            def_end: 4,
            def_line: Some(1),
            def_col: Some(1),
            macro_name: "NOPE".to_owned(),
        },
    ];

    // Pre-populate a matching related span to test dedup against existing items too.
    bag.map_diagnostics(|d| {
        let mut r = utiny_base::diagnostic::RelatedSpan::new("defs.h", 99, 102, "existing");
        r.location = Some(DiagnosticLocation {
            line: 7,
            column: 1,
            end_line: 7,
            end_column: 4,
        });
        r.kind = Some("macro_definition".to_owned());
        d.related.push(r);
    });

    attach_macro_origins(&mut bag, &origins);
    let rel = &bag.items()[0].related;
    assert_eq!(
        rel.len(),
        2,
        "expected deduped related spans, got: {rel:#?}"
    );
    assert_eq!(rel[0].file, "defs.h");
    assert_eq!(rel[1].file, "raw.h");
    assert_eq!(rel[1].kind.as_deref(), Some("macro_definition"));
}

#[test]
fn test_v2_c_type_01_target_spec_sizes_and_structs() {
    let x64 = CTypeArena::new(target("x86_64-unknown-linux-gnu"), false, false);
    let darwin_a64 = CTypeArena::new(target("aarch64-apple-darwin"), false, false);
    let linux_a64 = CTypeArena::new(target("aarch64-unknown-linux-gnu"), true, false);
    let wasm = CTypeArena::new(target("wasm32-unknown-unknown"), false, false);

    assert_eq!(x64.sizeof(CTypeArena::LONG), Some(8));
    assert_eq!(x64.sizeof(CTypeArena::VOID_PTR), Some(8));
    assert!(x64.is_signed_int(CTypeArena::CHAR));

    assert_eq!(darwin_a64.sizeof(CTypeArena::LONG), Some(8));
    assert_eq!(darwin_a64.sizeof(CTypeArena::VOID_PTR), Some(8));
    assert!(darwin_a64.is_signed_int(CTypeArena::CHAR));

    assert_eq!(linux_a64.sizeof(CTypeArena::LONG), Some(8));
    assert!(!linux_a64.is_signed_int(CTypeArena::CHAR));

    assert_eq!(wasm.sizeof(CTypeArena::LONG), Some(4));
    assert_eq!(wasm.sizeof(CTypeArena::VOID_PTR), Some(4));
    assert_eq!(wasm.alignof(CTypeArena::LLONG), Some(8));

    // struct { char a; long b; char c; }
    for (arena, expected_size, expected_align, expected_b) in
        [(&x64, 24u64, 8u64, 8u64), (&wasm, 12u64, 4u64, 4u64)]
    {
        let mut a = arena.clone();
        let rid = a.define_record(Some("S".to_owned()), RecordKind::Struct);
        a.set_record_body(
            rid,
            vec![
                FieldLayoutInput::named("a", CTypeArena::CHAR),
                FieldLayoutInput::named("b", CTypeArena::LONG),
                FieldLayoutInput::named("c", CTypeArena::CHAR),
            ],
            false,
            0,
            false,
        );
        let ty = a.record_type(rid);
        assert_eq!(a.sizeof(ty), Some(expected_size));
        assert_eq!(a.alignof(ty), Some(expected_align));
        assert_eq!(
            a.lookup_field(rid, "b").map(|f| f.byte_offset),
            Some(expected_b)
        );
    }
}

#[test]
fn test_v2_c_type_02_bitfields_packed_and_anonymous_nested() {
    let mut arena = CTypeArena::new(target("x86_64-unknown-linux-gnu"), false, false);

    // struct BF { unsigned a:3; unsigned b:5; unsigned :0; unsigned c:4; };
    let bf = arena.define_record(Some("BF".to_owned()), RecordKind::Struct);
    arena.set_record_body(
        bf,
        vec![
            FieldLayoutInput::bitfield(Some("a"), CTypeArena::UINT, 3),
            FieldLayoutInput::bitfield(Some("b"), CTypeArena::UINT, 5),
            FieldLayoutInput::bitfield(None, CTypeArena::UINT, 0),
            FieldLayoutInput::bitfield(Some("c"), CTypeArena::UINT, 4),
        ],
        false,
        0,
        false,
    );
    let bf_ty = arena.record_type(bf);
    assert_eq!(arena.sizeof(bf_ty), Some(8));
    let fa = arena.lookup_field(bf, "a").unwrap();
    let fb = arena.lookup_field(bf, "b").unwrap();
    let fc = arena.lookup_field(bf, "c").unwrap();
    assert_eq!(
        (fa.byte_offset, fa.bit_offset, fa.bit_width),
        (0, Some(0), Some(3))
    );
    assert_eq!(
        (fb.byte_offset, fb.bit_offset, fb.bit_width),
        (0, Some(3), Some(5))
    );
    assert_eq!(
        (fc.byte_offset, fc.bit_offset, fc.bit_width),
        (4, Some(0), Some(4))
    );

    // Packed struct with min_align(4): { char x; int y; } -> packed size 5, rounded to min_align 4 -> 8
    let pk = arena.define_record(Some("PK".to_owned()), RecordKind::Struct);
    arena.set_record_body(
        pk,
        vec![
            FieldLayoutInput::named("x", CTypeArena::CHAR),
            FieldLayoutInput::named("y", CTypeArena::INT),
        ],
        true,
        4,
        false,
    );
    let pk_ty = arena.record_type(pk);
    assert_eq!(arena.sizeof(pk_ty), Some(8));
    assert_eq!(arena.alignof(pk_ty), Some(4));
    assert_eq!(arena.lookup_field(pk, "y").map(|f| f.byte_offset), Some(1));

    // Anonymous nested struct/union member lookup accumulates recursive byte offset
    let inner_u = arena.define_record(None, RecordKind::Union);
    arena.set_record_body(
        inner_u,
        vec![
            FieldLayoutInput::named("u32", CTypeArena::UINT),
            FieldLayoutInput::named("f32", CTypeArena::FLOAT),
        ],
        false,
        0,
        false,
    );
    let inner_u_ty = arena.record_type(inner_u);
    let inner_s = arena.define_record(None, RecordKind::Struct);
    arena.set_record_body(
        inner_s,
        vec![
            FieldLayoutInput::named("tag", CTypeArena::CHAR),
            FieldLayoutInput::anon(inner_u_ty),
        ],
        false,
        0,
        false,
    );
    let inner_s_ty = arena.record_type(inner_s);
    let outer = arena.define_record(Some("Outer".to_owned()), RecordKind::Struct);
    arena.set_record_body(
        outer,
        vec![
            FieldLayoutInput::named("head", CTypeArena::INT),
            FieldLayoutInput::anon(inner_s_ty),
        ],
        false,
        0,
        false,
    );
    let outer_ty = arena.record_type(outer);
    assert_eq!(
        arena.lookup_field(outer, "tag").map(|f| f.byte_offset),
        Some(4)
    );
    assert_eq!(
        arena.lookup_field(outer, "f32").map(|f| f.byte_offset),
        Some(8)
    );
    assert_eq!(arena.sizeof(outer_ty), Some(12));
}

#[test]
fn test_v2_c_type_03_transparent_union_and_mode_attr() {
    let mut arena = CTypeArena::new(target("x86_64-unknown-linux-gnu"), false, false);
    let tu = arena.define_record(Some("SockAddr".to_owned()), RecordKind::Union);
    arena.set_record_body(
        tu,
        vec![
            FieldLayoutInput::named("raw", CTypeArena::VOID_PTR),
            FieldLayoutInput::named("bytes", CTypeArena::CHAR_PTR),
        ],
        false,
        0,
        true,
    );
    let tu_ty = arena.record_type(tu);
    assert!(arena.is_transparent_union(tu));
    assert_eq!(arena.sizeof(tu_ty), Some(8));

    assert_eq!(
        arena.apply_mode_attr(CTypeArena::INT, "QI"),
        Some(CTypeArena::SCHAR)
    );
    assert_eq!(
        arena.apply_mode_attr(CTypeArena::UINT, "QI"),
        Some(CTypeArena::UCHAR)
    );
    assert_eq!(
        arena.apply_mode_attr(CTypeArena::INT, "HI"),
        Some(CTypeArena::SHORT)
    );
    assert_eq!(
        arena.apply_mode_attr(CTypeArena::INT, "SI"),
        Some(CTypeArena::INT)
    );
    assert_eq!(
        arena.apply_mode_attr(CTypeArena::INT, "DI"),
        Some(CTypeArena::LLONG)
    );
    assert_eq!(
        arena.apply_mode_attr(CTypeArena::INT, "TI"),
        Some(CTypeArena::INT128)
    );
    assert_eq!(
        arena.apply_mode_attr(CTypeArena::FLOAT, "SF"),
        Some(CTypeArena::FLOAT)
    );
    assert_eq!(
        arena.apply_mode_attr(CTypeArena::FLOAT, "DF"),
        Some(CTypeArena::DOUBLE)
    );
}

#[test]
fn test_v2_c_type_04_differential_clang_static_assert() {
    let has_clang = Command::new("clang")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !has_clang {
        return;
    }

    let mut arena = CTypeArena::new(target("x86_64-unknown-linux-gnu"), false, false);
    let s1 = arena.define_record(Some("S1".to_owned()), RecordKind::Struct);
    arena.set_record_body(
        s1,
        vec![
            FieldLayoutInput::named("a", CTypeArena::CHAR),
            FieldLayoutInput::named("b", CTypeArena::INT),
            FieldLayoutInput::named("c", CTypeArena::CHAR),
            FieldLayoutInput::named("d", CTypeArena::LONG),
        ],
        false,
        0,
        false,
    );
    let spk = arena.define_record(Some("SPK".to_owned()), RecordKind::Struct);
    arena.set_record_body(
        spk,
        vec![
            FieldLayoutInput::named("a", CTypeArena::CHAR),
            FieldLayoutInput::named("b", CTypeArena::LONG),
            FieldLayoutInput::named("c", CTypeArena::SHORT),
        ],
        true,
        0,
        false,
    );
    let sbf = arena.define_record(Some("SBF".to_owned()), RecordKind::Struct);
    arena.set_record_body(
        sbf,
        vec![
            FieldLayoutInput::bitfield(Some("x"), CTypeArena::UINT, 5),
            FieldLayoutInput::bitfield(Some("y"), CTypeArena::UINT, 12),
            FieldLayoutInput::bitfield(None, CTypeArena::UINT, 0),
            FieldLayoutInput::bitfield(Some("z"), CTypeArena::UINT, 3),
        ],
        false,
        0,
        false,
    );

    let s1_ty = arena.record_type(s1);
    let spk_ty = arena.record_type(spk);
    let sbf_ty = arena.record_type(sbf);
    let probe = format!(
        r#"
#include <stddef.h>
struct S1 {{ char a; int b; char c; long d; }};
struct __attribute__((packed)) SPK {{ char a; long b; short c; }};
struct SBF {{ unsigned x:5; unsigned y:12; unsigned :0; unsigned z:3; }};
_Static_assert(sizeof(struct S1) == {}, "S1 size");
_Static_assert(_Alignof(struct S1) == {}, "S1 align");
_Static_assert(offsetof(struct S1, b) == {}, "S1.b");
_Static_assert(offsetof(struct S1, d) == {}, "S1.d");
_Static_assert(sizeof(struct SPK) == {}, "SPK size");
_Static_assert(offsetof(struct SPK, b) == {}, "SPK.b");
_Static_assert(sizeof(struct SBF) == {}, "SBF size");
"#,
        arena.sizeof(s1_ty).unwrap(),
        arena.alignof(s1_ty).unwrap(),
        arena.lookup_field(s1, "b").unwrap().byte_offset,
        arena.lookup_field(s1, "d").unwrap().byte_offset,
        arena.sizeof(spk_ty).unwrap(),
        arena.lookup_field(spk, "b").unwrap().byte_offset,
        arena.sizeof(sbf_ty).unwrap(),
    );

    let mut child = Command::new("clang")
        .args(["-std=c11", "-fsyntax-only", "-x", "c", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn clang");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(probe.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "clang layout mismatch:\n{probe}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn test_v2_c_type_05_promotions_conversions_decay_compat() {
    let mut arena = CTypeArena::new(target("x86_64-unknown-linux-gnu"), false, false);
    assert_eq!(arena.int_promote(CTypeArena::CHAR), CTypeArena::INT);
    assert_eq!(arena.int_promote(CTypeArena::UCHAR), CTypeArena::INT);
    assert_eq!(arena.int_promote(CTypeArena::SHORT), CTypeArena::INT);
    assert_eq!(arena.int_promote(CTypeArena::UINT), CTypeArena::UINT);

    assert_eq!(
        arena.usual_arith(CTypeArena::INT, CTypeArena::DOUBLE),
        CTypeArena::DOUBLE
    );
    assert_eq!(
        arena.usual_arith(CTypeArena::INT, CTypeArena::UINT),
        CTypeArena::UINT
    );
    assert_eq!(
        arena.usual_arith(CTypeArena::LONG, CTypeArena::UINT),
        CTypeArena::LONG
    );
    assert_eq!(
        arena.usual_arith(CTypeArena::SHORT, CTypeArena::UCHAR),
        CTypeArena::INT
    );

    let c_int = arena.qualify(CTypeArena::INT, true, false, false);
    assert_eq!(arena.unqual(c_int), CTypeArena::INT);
    assert!(!arena.types_compatible(c_int, CTypeArena::INT));
    assert!(arena.types_compatible(CTypeArena::INT, CTypeArena::INT));

    let arr = arena.array_of(CTypeArena::INT, Some(10));
    let ptr_int = arena.ptr_to(CTypeArena::INT);
    assert_eq!(arena.decay(arr), ptr_int);
    assert!(arena.is_complete(arr));

    let inc_arr = arena.array_of(CTypeArena::INT, None);
    assert!(!arena.is_complete(inc_arr));
    assert!(!arena.is_complete(CTypeArena::VOID));

    let fn_ty = arena.func_type(CTypeArena::INT, vec![CTypeArena::CHAR], false);
    assert_eq!(arena.decay(fn_ty), arena.ptr_to(fn_ty));
    let _: TypeId = fn_ty;
}

#[test]
fn test_v2_c_parse_01_complex_spiral_declarators() {
    let src = r#"
typedef unsigned long size_t;
int (*(*fp)(int))[10];
void (*signal(int sig, void (*handler)(int)))(int);
int helper(size_t (n));
"#;
    let unit = parse_ok(src, CStandard::C11);
    assert_eq!(unit.tu.decls.len(), 4);

    // Verify true inside-out spiral order on `int (*(*fp)(int))[10];`
    let ExternalDecl::Decl(fp_decl) = &unit.tu.decls[1] else {
        panic!("expected Decl for fp");
    };
    let fp = &fp_decl.declarators[0].declarator;
    assert_eq!(fp.name.as_deref(), Some("fp"));
    assert!(
        matches!(
            fp.derived.as_slice(),
            [
                utiny_frontend_c::c_v2::DerivedDecl::Pointer(_, _),
                utiny_frontend_c::c_v2::DerivedDecl::Func(_),
                utiny_frontend_c::c_v2::DerivedDecl::Pointer(_, _),
                utiny_frontend_c::c_v2::DerivedDecl::Array(_),
            ]
        ),
        "unexpected fp derived order: {:#?}",
        fp.derived
    );

    // Verify `void (*signal(int sig, void (*handler)(int)))(int);`
    let ExternalDecl::Decl(sig_decl) = &unit.tu.decls[2] else {
        panic!("expected Decl for signal");
    };
    let sig = &sig_decl.declarators[0].declarator;
    assert_eq!(sig.name.as_deref(), Some("signal"));
    assert!(
        matches!(
            sig.derived.as_slice(),
            [
                utiny_frontend_c::c_v2::DerivedDecl::Func(_),
                utiny_frontend_c::c_v2::DerivedDecl::Pointer(_, _),
                utiny_frontend_c::c_v2::DerivedDecl::Func(_),
            ]
        ),
        "unexpected signal derived order: {:#?}",
        sig.derived
    );
}

#[test]
fn test_v2_c_parse_02_typedef_and_enum_shadowing() {
    let src = r#"
typedef int T;
int f(T x) {
    T a = x;
    {
        int T = 3;
        return T + a;
    }
}
enum E { T = 7 };
int g(void) { return T; }
struct S { int T; };
int h(struct S *s) { return s->T; }
"#;
    let unit = parse_ok(src, CStandard::C11);
    assert!(unit.tu.decls.len() >= 5);
}

#[test]
fn test_v2_c_parse_03_arrays_vlas_flexible_and_kr() {
    let src = r#"
struct Buf;
struct Buf { int len; char data[]; };
int vla_proto(int n, int a[n], int b[*]);
int arr_ext[];
int kr_add(a, b)
    int a;
    int b;
{
    return a + b;
}
"#;
    let unit = parse_ok(src, CStandard::C11);
    assert!(unit.tu.decls.len() >= 5);
}

#[test]
fn test_v2_c_parse_04_gnu_attributes_all_positions() {
    let src = r#"
__attribute__((unused)) static __attribute__((always_inline)) inline int * __attribute__((nonnull))
pick(int *p __attribute__((unused)), int items[] __attribute__((counted_by(len))), int len)
__attribute__((warn_unused_result)) {
    return p;
}
struct __attribute__((__packed__)) Padded {
    char a;
    struct {
        short b;
        int c;
    } __attribute__((packed));
    int flex[] __attribute__((aligned(4)));
} __attribute__((aligned(8)));
typedef int i32 __attribute__((mode(SI)));
enum Flag { F_A = 1 } __attribute__((packed));
int global_var __attribute__((section(".rodata"))) = 1;
"#;
    let unit = parse_ok(src, CStandard::Gnu11);
    let mut saw_normalized_packed = false;
    for item in &unit.tu.decls {
        if let ExternalDecl::Decl(d) = item {
            for ts in &d.specs.type_specs {
                if let TypeSpec::Record(r) = ts {
                    if r.attrs.iter().any(|a| a.name == "packed") {
                        saw_normalized_packed = true;
                    }
                }
            }
        }
    }
    assert!(
        saw_normalized_packed,
        "expected `__packed__` normalized to `packed`"
    );
}

#[test]
fn test_v2_c_parse_05_c23_attrs_static_assert_generic_typeof_builtins() {
    let src = r#"
[[nodiscard]] [[gnu::packed]] struct [[gnu::aligned(4)]] Box {
    _Alignas(4) int v;
    _Static_assert(sizeof(int) == 4, "int is 4");
    static_assert(1);
};
int test_exprs(void *p) {
    __auto_type x = 10;
    typeof(x) y = x;
    typeof_unqual(const int) z = y;
    int g = _Generic(x, int: 1, default: 0);
    int al = _Alignof(double) + __alignof__(int);
    unsigned long off = __builtin_offsetof(struct Box, v);
    int compat = __builtin_types_compatible_p(int, typeof(y));
    int chosen = __builtin_choose_expr(1, 42, 0);
    int va = __builtin_va_arg(p, int);
    return z + g + al + (int)off + compat + chosen + va;
}
"#;
    let unit = parse_ok(src, CStandard::Gnu23);
    assert!(unit.tu.expr_count > 0);
    assert!(unit.tu.type_name_count > 0);
}

#[test]
fn test_v2_c_parse_06_initializers_and_compound_literals() {
    let src = r#"
struct Inner { int b; };
struct Outer { struct Inner a[4]; };
int table[8] = { [0 ... 3] = 5, [4] = 9 };
struct Outer o = { .a[2].b = 7 };
int use_cl(void) {
    struct Outer *p = &(struct Outer){ .a[0].b = 1 };
    return p->a[0].b + table[2] + o.a[2].b;
}
"#;
    let unit = parse_ok(src, CStandard::Gnu11);
    assert_eq!(unit.tu.decls.len(), 5);
}

#[test]
fn test_v2_c_parse_07_gnu_stmt_expr_labels_as_values_ternary_case_range() {
    let src = r#"
int gnu_feats(int x) {
    int y = ({ int t = x + 1; t * 2; });
    int z = y ?: 99;
    void *lbl = &&done;
    switch (z) {
    case 1 ... 5:
        goto *lbl;
    default:
        break;
    }
done:
    return z;
}
"#;
    let unit = parse_ok(src, CStandard::Gnu11);
    let ExternalDecl::FuncDef(f) = &unit.tu.decls[0] else {
        panic!("expected FuncDef");
    };
    assert!(matches!(f.body, Stmt::Compound(_, _)));
    assert!(unit.tu.expr_count > 0);
}

#[test]
fn test_v2_c_parse_08_gnu_asm_and_asm_goto() {
    let src = r#"
__asm__(".globl foo");
int asm_test(int x) {
    int out = 0;
    asm volatile("mov %1, %0" : "=r"(out) : "r"(x) : "memory");
    asm inline("nop");
    asm goto("jmp %l0" : : "r"(out) : "cc" : target);
target:
    return out;
}
"#;
    let unit = parse_ok(src, CStandard::Gnu11);
    assert!(matches!(unit.tu.decls[0], ExternalDecl::Asm(_)));
    assert!(matches!(unit.tu.decls[1], ExternalDecl::FuncDef(_)));
}

#[test]
fn test_v2_c_parse_09_pragma_visibility_and_declarator_span() {
    let src = "#pragma GCC visibility push(hidden)\nstruct Foo x;\n#pragma GCC visibility pop\n";
    let cfg = pp_cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    let pp = preprocess("vis.c", src, &cfg, &MemoryHeaderProvider::default());
    assert!(!pp.diagnostics.has_errors(), "{:?}", pp.diagnostics.items());
    let unit = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        target("x86_64-unknown-linux-gnu"),
        CStandard::Gnu11,
    );
    assert!(
        !unit.diagnostics.has_errors(),
        "{:?}",
        unit.diagnostics.items()
    );
    assert_eq!(unit.tu.decls.len(), 3);
    assert!(matches!(
        unit.tu.decls[0],
        ExternalDecl::PragmaVisibility(Some(_))
    ));
    let ExternalDecl::Decl(d) = &unit.tu.decls[1] else {
        panic!("expected Decl");
    };
    let x_pos = src.find("x;").unwrap();
    assert_eq!(d.declarators[0].declarator.span.start, x_pos);
    assert!(matches!(
        unit.tu.decls[2],
        ExternalDecl::PragmaVisibility(None)
    ));
}

#[test]
fn test_v2_c_parse_10_host_system_headers_smoke() {
    if !std::path::Path::new("/usr/include/stdio.h").is_file() {
        return;
    }
    let mut cfg = pp_cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    cfg.system_include_dirs = default_sysroot_include_dirs(&cfg.target, None);
    let src = "#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\nint utiny_parse_marker(int32_t x) { return (int)x + 1; }\n";
    let pp = preprocess("host_parse.c", src, &cfg, &FsHeaderProvider);
    assert!(
        !pp.diagnostics.has_errors(),
        "preproc failed: {:?}",
        pp.diagnostics.items()
    );
    let unit = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        cfg.target,
        CStandard::Gnu11,
    );
    assert!(
        !unit.diagnostics.has_errors(),
        "parsing host <stdint.h>/<stdio.h>/<stdlib.h> failed ({} errors), first 10:\n{:#?}",
        unit.diagnostics.error_count(),
        unit.diagnostics
            .items()
            .iter()
            .filter(|d| d.is_error())
            .take(10)
            .collect::<Vec<_>>()
    );
    assert!(unit.tu.decls.iter().any(|d| matches!(
        d,
        ExternalDecl::FuncDef(f) if f.declarator.name.as_deref() == Some("utiny_parse_marker")
    )));
    assert!(
        unit.tu.decls.iter().any(|d| matches!(
            d,
            ExternalDecl::Decl(decl) if decl.declarators.iter().any(|id| id.declarator.name.as_deref() == Some("printf"))
        )),
        "expected parsed `printf` declaration from <stdio.h>"
    );
    assert!(
        unit.tu.decls.iter().any(|d| matches!(
            d,
            ExternalDecl::Decl(decl) if decl.declarators.iter().any(|id| id.declarator.name.as_deref() == Some("malloc"))
        )),
        "expected parsed `malloc` declaration from <stdlib.h>"
    );
}

#[test]
fn test_v2_c_parse_11_adversarial_error_recovery() {
    let deep = "(".repeat(300) + "1" + &")".repeat(300);
    let src = format!("int f(void) {{ return {deep}; }}\n");
    let unit = parse_c_source(
        "deep.c",
        &src,
        target("x86_64-unknown-linux-gnu"),
        CStandard::C11,
    );
    assert!(
        unit.diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-C-DEPTH-01"),
        "expected E-C-DEPTH-01 depth-guard error, got: {:?}",
        unit.diagnostics.items()
    );

    let malformed = "int a = ; struct { int x; ; void g(int { return 1 + ;";
    let unit2 = parse_c_source(
        "bad.c",
        malformed,
        target("x86_64-unknown-linux-gnu"),
        CStandard::C11,
    );
    assert!(unit2.diagnostics.has_errors(), "expected parse errors");
    let _: Option<ExprKind> = None;
}
