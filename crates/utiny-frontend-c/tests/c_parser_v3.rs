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
    assert!(matches!(gnu_kinds[0], CTokenKind::Ident(s) if s.as_ref() == "bool"));
    assert!(matches!(gnu_kinds[9], CTokenKind::Kw(Keyword::Typeof)));
    assert!(matches!(gnu_kinds[10], CTokenKind::Ident(s) if s.as_ref() == "typeof_unqual"));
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
    assert!(matches!(c23_kws[11], CTokenKind::Ident(s) if s.as_ref() == "asm"));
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
    assert_eq!(d.declarators[0].declarator.span.start, x_pos as u32);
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

#[test]
fn test_v2_c_parse_12_p0_paren_peeling_and_depth_guard() {
    let cases = [
        "int f(int a, int b) { return ((a) + b); }",
        "int foo(void); int g(void) { int ret; if ((ret = foo()) < 0) return -1; return ret; }",
        "struct P { int x; }; int h(struct P *p, int *a) { return ((p)->x) + ((a)[0]); }",
        "int k(int x, int y, int z) { return ((x) ? (y) : (z)); }",
        "int m(int a, int b, int c) { return (((a) + (b)) * c); }",
        "int n(int x) { return ((int)x + 1); }",
    ];
    for src in cases {
        let _ = parse_ok(src, CStandard::C11);
    }

    // 300-level deep parens must still fail cleanly with E-C-DEPTH-01.
    let deep = "(".repeat(300) + "1" + &")".repeat(300);
    let src = format!("int f(void) {{ return {deep}; }}\n");
    let unit = parse_c_source(
        "deep_paren.c",
        &src,
        target("x86_64-unknown-linux-gnu"),
        CStandard::C11,
    );
    assert!(
        unit.diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-C-DEPTH-01"),
        "expected E-C-DEPTH-01, got: {:?}",
        unit.diagnostics.items()
    );
}

#[test]
fn test_v2_c_parse_13_p0_enum_bitfield_and_ret_fn_ptr_param_scope() {
    // P0 #2: `enum E : 3;` inside a struct is an anonymous bitfield in all standards.
    let enum_bf = "enum E { A, B }; struct S { enum E : 3; };";
    for std_mode in [
        CStandard::C11,
        CStandard::Gnu11,
        CStandard::C23,
        CStandard::Gnu23,
    ] {
        let unit = parse_ok(enum_bf, std_mode);
        let ExternalDecl::Decl(s_decl) = &unit.tu.decls[1] else {
            panic!("expected struct decl in {std_mode:?}");
        };
        let TypeSpec::Record(rec) = &s_decl.specs.type_specs[0] else {
            panic!("expected record spec in {std_mode:?}");
        };
        let items = rec.items.as_ref().expect("struct body");
        assert_eq!(items.len(), 1);
        let utiny_frontend_c::c_v2::RecordItem::Field(field) = &items[0] else {
            panic!("expected field item");
        };
        assert_eq!(field.declarators.len(), 1);
        assert!(field.declarators[0].declarator.is_none());
        assert!(field.declarators[0].bit_width.is_some());
    }

    // P0 #3: return-type function-pointer parameter `T` must NOT shadow typedef `T` in body.
    let ret_fp = "typedef int T; void (*make_cb(int a))(int T) { T local = a; return 0; }";
    let _ = parse_ok(ret_fp, CStandard::C11);
}

#[test]
fn test_v2_c_type_06_p0_va_list_bitfields_and_complex_usual_arith() {
    // P0 #4: __builtin_va_list ABI across targets.
    let x64 = CTypeArena::new(target("x86_64-unknown-linux-gnu"), false, false);
    let a64_linux = CTypeArena::new(target("aarch64-unknown-linux-gnu"), true, false);
    let a64_darwin = CTypeArena::new(target("aarch64-apple-darwin"), false, false);
    assert_eq!(x64.sizeof(CTypeArena::VA_LIST), Some(24));
    assert_eq!(x64.alignof(CTypeArena::VA_LIST), Some(8));
    assert_eq!(a64_linux.sizeof(CTypeArena::VA_LIST), Some(32));
    assert_eq!(a64_linux.alignof(CTypeArena::VA_LIST), Some(8));
    assert_eq!(a64_darwin.sizeof(CTypeArena::VA_LIST), Some(8));
    assert_eq!(a64_darwin.alignof(CTypeArena::VA_LIST), Some(8));

    // P0 #5: bitfield ABI cases across targets.
    for (triple, char_u, exp_bf1, exp_u1, exp_bf3) in [
        ("x86_64-unknown-linux-gnu", false, (2, 1), (1, 1), (5, 1)),
        ("aarch64-unknown-linux-gnu", true, (4, 4), (4, 4), (8, 4)),
        ("aarch64-apple-darwin", false, (2, 1), (1, 1), (5, 1)),
        ("wasm32-unknown-unknown", false, (2, 1), (1, 1), (5, 1)),
    ] {
        let mut a = CTypeArena::new(target(triple), char_u, false);
        let bf1 = a.define_record(Some("BF1".to_owned()), RecordKind::Struct);
        a.set_record_body(
            bf1,
            vec![
                FieldLayoutInput::named("a", CTypeArena::CHAR),
                FieldLayoutInput::bitfield(None, CTypeArena::UINT, 1),
            ],
            false,
            0,
            false,
        );
        let bf1_ty = a.record_type(bf1);
        assert_eq!(
            (a.sizeof(bf1_ty).unwrap(), a.alignof(bf1_ty).unwrap()),
            exp_bf1,
            "BF1 mismatch on {triple}"
        );

        let u1 = a.define_record(Some("U1".to_owned()), RecordKind::Union);
        a.set_record_body(
            u1,
            vec![FieldLayoutInput::bitfield(None, CTypeArena::UINT, 1)],
            false,
            0,
            false,
        );
        let u1_ty = a.record_type(u1);
        assert_eq!(
            (a.sizeof(u1_ty).unwrap(), a.alignof(u1_ty).unwrap()),
            exp_u1,
            "U1 mismatch on {triple}"
        );

        let bf3 = a.define_record(Some("BF3".to_owned()), RecordKind::Struct);
        a.set_record_body(
            bf3,
            vec![
                FieldLayoutInput::bitfield(Some("a"), CTypeArena::UINT, 3),
                FieldLayoutInput::bitfield(None, CTypeArena::UINT, 0),
                FieldLayoutInput::bitfield(Some("b"), CTypeArena::UINT, 3),
            ],
            true,
            0,
            false,
        );
        let bf3_ty = a.record_type(bf3);
        assert_eq!(
            (a.sizeof(bf3_ty).unwrap(), a.alignof(bf3_ty).unwrap()),
            exp_bf3,
            "BF3 mismatch on {triple}"
        );
    }

    // Aligned bitfield: struct { int a : 3; int b : 5 __attribute__((aligned(8))); } -> (16, 8)
    let mut x64_mut = x64.clone();
    let bf4 = x64_mut.define_record(Some("BF4".to_owned()), RecordKind::Struct);
    x64_mut.set_record_body(
        bf4,
        vec![
            FieldLayoutInput::bitfield(Some("a"), CTypeArena::INT, 3),
            FieldLayoutInput {
                name: Some("b".to_owned()),
                ty: CTypeArena::INT,
                bit_width: Some(5),
                min_align: 8,
                packed: false,
            },
        ],
        false,
        0,
        false,
    );
    let bf4_ty = x64_mut.record_type(bf4);
    assert_eq!(x64_mut.sizeof(bf4_ty), Some(16));
    assert_eq!(x64_mut.alignof(bf4_ty), Some(8));
    assert_eq!(
        x64_mut.lookup_field(bf4, "b").map(|f| f.byte_offset),
        Some(8)
    );

    // Packed straddling bitfield: struct __attribute__((packed)) { unsigned a : 3; unsigned b : 32; }
    let bf5 = x64_mut.define_record(Some("BF5".to_owned()), RecordKind::Struct);
    x64_mut.set_record_body(
        bf5,
        vec![
            FieldLayoutInput::bitfield(Some("a"), CTypeArena::UINT, 3),
            FieldLayoutInput::bitfield(Some("b"), CTypeArena::UINT, 32),
        ],
        true,
        0,
        false,
    );
    let fb = x64_mut.lookup_field(bf5, "b").unwrap();
    assert!(
        fb.storage_unit_bytes.unwrap_or(0) >= 5,
        "expected storage_unit_bytes >= 5 for packed 32-bit field at bit offset 3, got {:?}",
        fb.storage_unit_bytes
    );

    // P0 #6: _Complex usual arithmetic conversions.
    assert_eq!(
        x64.usual_arith(CTypeArena::COMPLEX_FLOAT, CTypeArena::DOUBLE),
        CTypeArena::COMPLEX_DOUBLE
    );
    assert_eq!(
        x64.usual_arith(CTypeArena::COMPLEX_DOUBLE, CTypeArena::LONG_DOUBLE),
        CTypeArena::COMPLEX_LONG_DOUBLE
    );
    assert_eq!(
        x64.usual_arith(CTypeArena::FLOAT, CTypeArena::COMPLEX_DOUBLE),
        CTypeArena::COMPLEX_DOUBLE
    );
}

#[test]
fn test_v2_c_parse_14_p1_unguarded_expr_depth() {
    let cases = [
        format!("int f(int a) {{ return {}a; }}", "a = ".repeat(300)),
        format!(
            "int f(int a, int b) {{ return {}b; }}",
            "a ? b : ".repeat(300)
        ),
        format!("int f(int x) {{ return {}x; }}", "++ ".repeat(300)),
        format!(
            "unsigned long f(int x) {{ return {}x; }}",
            "sizeof ".repeat(300)
        ),
    ];
    for src in cases {
        let unit = parse_c_source(
            "deep_expr.c",
            &src,
            target("x86_64-unknown-linux-gnu"),
            CStandard::C11,
        );
        assert!(
            unit.diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-C-DEPTH-01"),
            "expected E-C-DEPTH-01 for {src:.40}..., got: {:?}",
            unit.diagnostics.items()
        );
    }
}

#[test]
fn test_v2_c_parse_15_p1_sizeof_compound_literal_and_labeled_decl_and_attrs() {
    // P1 #8: sizeof compound literal parses as SizeofExpr(CompoundLiteral(...)).
    let cl_src = "struct S { int a; }; unsigned long f(void) { return sizeof (int[]){ 1, 2, 3 } + sizeof (struct S){0}; }";
    let unit = parse_ok(cl_src, CStandard::C11);
    let ExternalDecl::FuncDef(f) = &unit.tu.decls[1] else {
        panic!("expected FuncDef");
    };
    let Stmt::Compound(items, _) = &f.body else {
        panic!("expected Compound");
    };
    let utiny_frontend_c::c_v2::BlockItem::Stmt(Stmt::Return(Some(ret), _)) = &items[0] else {
        panic!("expected Return");
    };
    let ExprKind::Binary(_, lhs, rhs) = &ret.kind else {
        panic!("expected Binary, got {:?}", ret.kind);
    };
    assert!(
        matches!(&lhs.kind, ExprKind::SizeofExpr(inner) if matches!(inner.kind, ExprKind::CompoundLiteral(_, _))),
        "expected SizeofExpr(CompoundLiteral) on lhs, got {:?}",
        lhs.kind
    );
    assert!(
        matches!(&rhs.kind, ExprKind::SizeofExpr(inner) if matches!(inner.kind, ExprKind::CompoundLiteral(_, _))),
        "expected SizeofExpr(CompoundLiteral) on rhs, got {:?}",
        rhs.kind
    );

    // P1 #9: labeled declaration (including after case / default).
    let lbl_decl = r#"
void f(int k) {
    goto L;
L:
    int x = 1;
    switch (k) {
    case 0:
        int y = x;
        break;
    default:
        int z = 2;
        break;
    }
    return;
}
"#;
    let _ = parse_ok(lbl_decl, CStandard::C23);

    // P1 #10: C23 statement attribute [[likely]].
    let c23_stmt_attr = "int f(int x) { [[likely]] if (x > 0) return 1; return 0; }";
    let _ = parse_ok(c23_stmt_attr, CStandard::C23);

    // P1 #11: abstract param attributes & __extension__ in casts / sizeof.
    let p11_src = r#"
void f(void (*)(__attribute__((unused)) int));
void g(void (*)([[maybe_unused]] int));
long long h(int x) { return (__extension__ long long)x + sizeof(__extension__ int); }
"#;
    let _ = parse_ok(p11_src, CStandard::Gnu23);

    // P1 #12: typedef shadowed by earlier param inside prototype.
    let p12_src = "typedef int T; int f(int T, char a[(T) * 2]);";
    let unit12 = parse_ok(p12_src, CStandard::C11);
    let ExternalDecl::Decl(decl12) = &unit12.tu.decls[1] else {
        panic!("expected Decl");
    };
    let utiny_frontend_c::c_v2::DerivedDecl::Func(pl) =
        &decl12.declarators[0].declarator.derived[0]
    else {
        panic!("expected Func");
    };
    let arr_d = pl.params[1].declarator.as_ref().expect("param a");
    let utiny_frontend_c::c_v2::DerivedDecl::Array(arr) = &arr_d.derived[0] else {
        panic!("expected Array");
    };
    let sz_expr = arr.size.as_ref().expect("array size expr");
    assert!(
        matches!(
            sz_expr.kind,
            ExprKind::Binary(utiny_frontend_c::c_v2::BinaryOp::Mul, _, _)
        ),
        "expected (T) * 2 to parse as Binary(Mul), got {:?}",
        sz_expr.kind
    );

    // P1 #13: `s.;` and `s->;` must emit parse errors instead of eating `;`.
    for bad in [
        "struct S { int x; }; int f(struct S s) { return s.; }",
        "struct S { int x; }; int f(struct S *s) { return s->; }",
    ] {
        let u = parse_c_source(
            "bad_member.c",
            bad,
            target("x86_64-unknown-linux-gnu"),
            CStandard::C11,
        );
        assert!(
            u.diagnostics.has_errors(),
            "expected parse error for `{bad}`"
        );
    }
}

#[test]
fn test_v2_c_lex_05_p1_literals_and_hex_float_and_p2_imag_suffix() {
    // Rejected malformed literals.
    for (bad, std_mode) in [
        ("0x1.8f", CStandard::C11),
        ("1uu", CStandard::C11),
        ("1lll", CStandard::C11),
        ("1lul", CStandard::C11),
        ("1''0", CStandard::C23),
        ("1'u", CStandard::C23),
        ("1e'2", CStandard::C23),
        ("1'000", CStandard::C11),
    ] {
        let (_, diags) = lex_c_source("bad_num.c", bad, std_mode);
        assert!(
            diags.has_errors(),
            "expected error for `{bad}` under {std_mode:?}"
        );
    }

    // Subnormal & near-overflow hex floats (no premature powi overflow/underflow).
    let (toks, diags) = lex_c_source(
        "hex.c",
        "0x10p-1075 0x0.0000000000001p+1070 1.0if 1.0jl",
        CStandard::Gnu11,
    );
    assert!(!diags.has_errors(), "{:?}", diags.items());

    match &toks[0].kind {
        CTokenKind::Float(f) => {
            assert_eq!(
                f.value.to_bits(),
                8u64,
                "0x10p-1075 expected subnormal 2^-1071 (bits=8), got {} (bits={})",
                f.value,
                f.value.to_bits()
            );
        }
        other => panic!("expected Float, got {other:?}"),
    }
    match &toks[1].kind {
        CTokenKind::Float(f) => {
            let expected = 2.0f64.powi(1018);
            assert!(
                f.value.is_finite() && f.value == expected,
                "0x0.0000000000001p+1070 expected {expected}, got {}",
                f.value
            );
        }
        other => panic!("expected Float, got {other:?}"),
    }
    // P2 #21: 1.0if and 1.0jl imaginary suffix stripping.
    match &toks[2].kind {
        CTokenKind::Float(f) => assert_eq!(f.suffix, FloatSuffix::Float),
        other => panic!("expected Float for 1.0if, got {other:?}"),
    }
    match &toks[3].kind {
        CTokenKind::Float(f) => assert_eq!(f.suffix, FloatSuffix::LongDouble),
        other => panic!("expected Float for 1.0jl, got {other:?}"),
    }

    // Narrow multi-char literal masks escape to 0xff per byte.
    let (ctoks, cdiags) = lex_c_source("ch.c", r#"'a\x201'"#, CStandard::C11);
    assert!(!cdiags.has_errors(), "{:?}", cdiags.items());
    match &ctoks[0].kind {
        CTokenKind::Char(c) => assert_eq!(c.value, 0x6101),
        other => panic!("expected Char, got {other:?}"),
    }
}

#[test]
fn test_v2_c_type_07_p1_wchar_mode_bitint_qualify_compat_and_p2_intern() {
    let mut a64 = CTypeArena::new(target("aarch64-unknown-linux-gnu"), true, false);
    assert_eq!(a64.wchar_type(), CTypeArena::UINT);

    let mut x64 = CTypeArena::new(target("x86_64-unknown-linux-gnu"), false, false);
    assert_eq!(
        x64.apply_mode_attr(CTypeArena::DOUBLE, "TF"),
        Some(CTypeArena::FLOAT128)
    );

    let bi129 = x64.bit_int(129, true);
    assert_eq!(x64.sizeof(bi129), Some(24));
    assert_eq!(x64.alignof(bi129), Some(8));

    let bi72 = x64.bit_int(72, true);
    assert_eq!(x64.sizeof(bi72), Some(16));
    assert_eq!(x64.alignof(bi72), Some(8));

    let bi8 = x64.bit_int(8, true);
    assert_eq!(x64.int_promote(bi8), bi8);

    // int_promote strips top-level qualifiers.
    let const_char = x64.qualify(CTypeArena::CHAR, true, false, false);
    assert_eq!(x64.int_promote(const_char), CTypeArena::INT);
    let const_bi8 = x64.qualify(bi8, true, false, false);
    assert_eq!(x64.int_promote(const_bi8), bi8);

    // qualify(array, quals) pushes qualifiers onto element type (ISO C11 §6.7.3p9).
    let arr = x64.array_of(CTypeArena::INT, Some(4));
    let const_arr = x64.qualify(arr, true, false, false);
    let const_int = x64.qualify(CTypeArena::INT, true, false, false);
    let const_int_ptr = x64.ptr_to(const_int);
    assert_eq!(x64.decay(const_arr), const_int_ptr);

    // types_compatible ignores top-level function parameter qualifiers (ISO C11 §6.7.6.3p15).
    let fn1 = x64.func_type(CTypeArena::VOID, vec![CTypeArena::INT], false);
    let fn2 = x64.func_type(CTypeArena::VOID, vec![const_int], false);
    assert!(x64.types_compatible(fn1, fn2));

    // Sanity check P2 #18 interning identity.
    let arr_again = a64.array_of(CTypeArena::INT, Some(4));
    assert_eq!(a64.array_of(CTypeArena::INT, Some(4)), arr_again);
}

#[test]
fn test_v2_c_lex_06_p1_adjacent_spans_and_p2_macro_origins() {
    // P1 #16: adjacent half-open spans [0, 3) and [3, 4) do NOT overlap.
    let mut bag = DiagnosticBag::default();
    bag.push_boxed(Diagnostic::user_source_with_span(
        "E-ADJ",
        "parse",
        "adjacent",
        SourceSpan {
            file: "a.c".to_owned(),
            start: 0,
            end: 3,
        },
        "fix",
    ));
    let origins = vec![MacroOriginEntry {
        call_file: "a.c".to_owned(),
        call_start: 3,
        call_end: 4,
        def_file: "m.h".to_owned(),
        def_start: 0,
        def_end: 1,
        def_line: Some(1),
        def_col: Some(1),
        macro_name: "M".to_owned(),
    }];
    attach_macro_origins(&mut bag, &origins);
    assert!(
        bag.items()[0].related.is_empty(),
        "adjacent half-open spans [0,3) and [3,4) must not overlap"
    );

    // P2 #20: non-macro_definition related span on same (file, line) must NOT suppress macro_definition.
    let mut bag2 = DiagnosticBag::default();
    bag2.push_boxed(Diagnostic::user_source_with_span(
        "E-KIND",
        "parse",
        "kind check",
        SourceSpan {
            file: "a.c".to_owned(),
            start: 0,
            end: 5,
        },
        "fix",
    ));
    bag2.map_diagnostics(|d| {
        let mut r = utiny_base::diagnostic::RelatedSpan::new("m.h", 0, 4, "note");
        r.location = Some(DiagnosticLocation {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 5,
        });
        r.kind = Some("note".to_owned());
        d.related.push(r);
    });
    attach_macro_origins(
        &mut bag2,
        &[MacroOriginEntry {
            call_file: "a.c".to_owned(),
            call_start: 0,
            call_end: 5,
            def_file: "m.h".to_owned(),
            def_start: 0,
            def_end: 4,
            def_line: Some(1),
            def_col: Some(1),
            macro_name: "M".to_owned(),
        }],
    );
    assert_eq!(bag2.items()[0].related.len(), 2);

    // P2 #20: extract_macro_origins records macro_name from hide_set.
    let cfg = pp_cfg("x86_64-unknown-linux-gnu", CStandard::C11);
    let pp = preprocess(
        "m.c",
        "#define BOOM 123\nint x = BOOM;\n",
        &cfg,
        &MemoryHeaderProvider::default(),
    );
    let extracted = utiny_frontend_c::c_v2::extract_macro_origins(&pp.tokens);
    assert!(
        extracted.iter().any(|e| e.macro_name == "BOOM"),
        "expected macro_name == BOOM in {extracted:#?}"
    );
}

#[test]
fn test_v2_c_parse_16_p2_init_list_recovery_and_designator_span() {
    // Malformed `{ .b = };` should not eat `}` before expect_punct(RBrace).
    let bad = "struct S { int b; }; struct S s = { .b = };";
    let u = parse_c_source(
        "init_bad.c",
        bad,
        target("x86_64-unknown-linux-gnu"),
        CStandard::C11,
    );
    assert!(u.diagnostics.has_errors());
    assert!(
        !u.diagnostics
            .items()
            .iter()
            .any(|d| d.message.contains("expected `}`")),
        "unexpected spurious missing `}}` error: {:?}",
        u.diagnostics.items()
    );

    // Designator::Index start span starts at `[`, not at `.a`.
    let src = "struct Inner { int b; }; struct Outer { struct Inner a[4]; }; struct Outer o = { .a[2].b = 7 };";
    let unit = parse_ok(src, CStandard::Gnu11);
    let ExternalDecl::Decl(d) = &unit.tu.decls[2] else {
        panic!("expected Decl");
    };
    let utiny_frontend_c::c_v2::Initializer::List(items, _) =
        d.declarators[0].init.as_ref().expect("init")
    else {
        panic!("expected init list");
    };
    let utiny_frontend_c::c_v2::Designator::Index(_, sp) = &items[0].designators[1] else {
        panic!("expected Index designator");
    };
    let bracket_pos = src.find("[2]").unwrap();
    assert_eq!(
        sp.start, bracket_pos as u32,
        "Index designator should start at `[`"
    );
}

#[test]
fn test_v2_m3d_builtin_types_bf16_and_int128_typedefs() {
    let src = r#"
typedef __bf16 __v8bf __attribute__((__vector_size__(16), __aligned__(16)));
typedef __bf16 __m128bh __attribute__((__vector_size__(16), __aligned__(16)));
typedef _Float16 __v8hf __attribute__((__vector_size__(16), __aligned__(16)));
unsigned long long mul_hi(unsigned long long lhs, unsigned long long rhs) {
    __uint128_t const product = (__uint128_t)lhs * (__uint128_t)rhs;
    __int128_t signed_p = (__int128_t)product;
    (void)signed_p;
    return (unsigned long long)(product >> 64);
}
"#;
    let _ = parse_ok(src, CStandard::Gnu11);
}

#[test]
fn test_v2_3a2_05_asm_multi_colon_separators() {
    // TEST-V2-3A2-05: RC5 — GNU extended inline asm `::`, `:::`, `::::` separators.
    let src = r#"
void test_asm_seps(int x) {
    int y = 0;
    __asm__ __volatile__("rep; nop" ::: "memory");
    asm("nop" :: "r"(x));
    asm volatile("" ::: "memory");
    asm goto("jmp %l0" :::: target);
    asm("nop" : "=r"(y) :: "memory");
    asm goto("jmp %l0" ::: "memory" : target);
target:
    return;
}
"#;
    let unit = parse_ok(src, CStandard::Gnu11);
    let ExternalDecl::FuncDef(fdef) = &unit.tu.decls[0] else {
        panic!("expected FuncDef");
    };
    let Stmt::Compound(items, _) = &fdef.body else {
        panic!("expected Compound");
    };
    let utiny_frontend_c::c_v2::BlockItem::Stmt(Stmt::Asm(a0)) = &items[1] else {
        panic!("expected asm 0");
    };
    assert!(a0.is_volatile);
    assert!(a0.outputs.is_empty());
    assert!(a0.inputs.is_empty());
    assert_eq!(a0.clobbers, vec!["memory".to_owned()]);

    let utiny_frontend_c::c_v2::BlockItem::Stmt(Stmt::Asm(a1)) = &items[2] else {
        panic!("expected asm 1");
    };
    assert!(a1.outputs.is_empty());
    assert_eq!(a1.inputs.len(), 1);
    assert_eq!(a1.inputs[0].constraint, "r");

    let utiny_frontend_c::c_v2::BlockItem::Stmt(Stmt::Asm(a2)) = &items[3] else {
        panic!("expected asm 2");
    };
    assert!(a2.is_volatile);
    assert_eq!(a2.clobbers, vec!["memory".to_owned()]);

    let utiny_frontend_c::c_v2::BlockItem::Stmt(Stmt::Asm(a3)) = &items[4] else {
        panic!("expected asm 3");
    };
    assert!(a3.is_goto);
    assert!(a3.outputs.is_empty());
    assert!(a3.inputs.is_empty());
    assert!(a3.clobbers.is_empty());
    assert_eq!(a3.goto_labels, vec!["target".to_owned()]);

    let utiny_frontend_c::c_v2::BlockItem::Stmt(Stmt::Asm(a4)) = &items[5] else {
        panic!("expected asm 4");
    };
    assert_eq!(a4.outputs.len(), 1);
    assert_eq!(a4.outputs[0].constraint, "=r");
    assert!(a4.inputs.is_empty());
    assert_eq!(a4.clobbers, vec!["memory".to_owned()]);

    let utiny_frontend_c::c_v2::BlockItem::Stmt(Stmt::Asm(a5)) = &items[6] else {
        panic!("expected asm 5");
    };
    assert!(a5.is_goto);
    assert!(a5.outputs.is_empty());
    assert!(a5.inputs.is_empty());
    assert_eq!(a5.clobbers, vec!["memory".to_owned()]);
    assert_eq!(a5.goto_labels, vec!["target".to_owned()]);
}

#[test]
fn test_v2_3a4_02_gnu_local_label_parse() {
    let src = r#"
int f(int x) {
    return ({
        __label__ __out;
        __label__ l1, l2;
        if (x > 0) goto __out;
        if (x < 0) goto l1;
        goto l2;
    l1:
        x = 1;
        goto __out;
    l2:
        x = 2;
    __out:
        x;
    });
}
"#;
    let _ = parse_ok(src, CStandard::Gnu11);
}

#[test]
fn test_v2_w6_arm64_02_aarch64_math_vector_builtin_typedefs() {
    let src = r#"
typedef __Float32x4_t __f32x4_t;
typedef __Float64x2_t __f64x2_t;
typedef __SVFloat32_t __sv_f32_t;
typedef __SVFloat64_t __sv_f64_t;
typedef __SVBool_t __sv_bool_t;
__attribute__((__aarch64_vector_pcs__)) __f32x4_t _ZGVnN4v_sinf(__f32x4_t);
__sv_f64_t _ZGVsMxv_cos(__sv_f64_t, __sv_bool_t);
int main(void) { return 0; }
"#;
    let aarch64 = target("aarch64-unknown-linux-gnu");
    let parsed = parse_c_source("math_vec.c", src, aarch64, CStandard::Gnu11);
    assert!(
        !parsed.diagnostics.has_errors(),
        "aarch64 math-vector builtin typedefs failed to parse: {:?}",
        parsed.diagnostics.items()
    );
    let sema_cfg = utiny_frontend_c::c_v2::CSemaConfig::new(aarch64, CStandard::Gnu11);
    let checked = utiny_frontend_c::c_v2::check_parsed(&parsed, &sema_cfg);
    assert!(
        !checked.diagnostics.has_errors(),
        "aarch64 math-vector builtin typedefs failed sema: {:?}",
        checked.diagnostics.items()
    );
    let lower_cfg = utiny_frontend_c::c_v2::CLowerConfig {
        module_id: "math_vec".to_owned(),
        source_file: Some("math_vec.c".to_owned()),
        target: aarch64,
        standard: CStandard::Gnu11,
        freestanding: false,
        ubsan: false,
    };
    let mut lower_diags = DiagnosticBag::default();
    let module = utiny_frontend_c::c_v2::lower_checked_unit(
        &parsed.tu,
        &checked,
        &lower_cfg,
        &mut lower_diags,
    );
    assert!(
        module.is_some() && !lower_diags.has_errors(),
        "aarch64 math-vector typedefs/unused prototypes failed lowering: {:?}",
        lower_diags.items()
    );
    let verified = module.unwrap();
    let has_i128 = verified.data().functions.iter().any(|(_, f)| {
        f.name.starts_with("_ZGV")
            || f.params.iter().any(|p| {
                matches!(
                    verified.data().types.get(p.ty),
                    Some(utiny_ir::ssa::SsaType::Int { bits: 128 })
                )
            })
            || matches!(
                verified.data().types.get(f.ret_ty),
                Some(utiny_ir::ssa::SsaType::Int { bits: 128 })
            )
    });
    assert!(
        !has_i128,
        "unused AArch64 vector prototypes must not lower as i128: {:?}",
        verified
            .data()
            .functions
            .iter()
            .map(|(_, f)| &f.name)
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_v2_w6_arm64_03_opaque_builtins_fail_closed() {
    let aarch64 = target("aarch64-unknown-linux-gnu");
    let sema_cfg = utiny_frontend_c::c_v2::CSemaConfig::new(aarch64, CStandard::Gnu11);

    // Verify type arena predicates directly for all 5 AArch64 builtin types.
    let probe_src = r#"
typedef __Float32x4_t t_f32x4;
typedef __Float64x2_t t_f64x2;
typedef __SVFloat32_t t_svf32;
typedef __SVFloat64_t t_svf64;
typedef __SVBool_t t_svbool;
"#;
    let probe_parsed = parse_c_source("probe.c", probe_src, aarch64, CStandard::Gnu11);
    assert!(!probe_parsed.diagnostics.has_errors());
    let probe_checked = utiny_frontend_c::c_v2::check_parsed(&probe_parsed, &sema_cfg);
    assert!(!probe_checked.diagnostics.has_errors());
    let mut seen_ids = Vec::new();
    for td_name in ["t_f32x4", "t_f64x2", "t_svf32", "t_svf64", "t_svbool"] {
        let sym = probe_checked
            .symbols
            .iter()
            .find(|s| s.name == td_name)
            .unwrap_or_else(|| panic!("missing typedef {td_name}"));
        let ty = sym.ty;
        assert_ne!(ty, CTypeArena::INT128, "{td_name} must not alias INT128");
        assert!(
            !seen_ids.contains(&ty),
            "{td_name} must have distinct TypeId"
        );
        seen_ids.push(ty);
        assert!(
            !probe_checked.types.is_complete(ty),
            "{td_name} must be incomplete"
        );
        assert_eq!(
            probe_checked.types.sizeof(ty),
            None,
            "sizeof({td_name}) must be None"
        );
        assert_eq!(
            probe_checked.types.alignof(ty),
            None,
            "alignof({td_name}) must be None"
        );
        assert!(!probe_checked.types.is_int(ty), "{td_name} must not be int");
        assert!(
            !probe_checked.types.is_signed_int(ty),
            "{td_name} must not be signed int"
        );
        assert!(
            !probe_checked.types.is_float(ty),
            "{td_name} must not be float"
        );
        assert!(
            !probe_checked.types.is_arithmetic(ty),
            "{td_name} must not be arithmetic"
        );
        assert!(!probe_checked.types.is_ptr(ty), "{td_name} must not be ptr");
        assert!(
            !probe_checked.types.is_scalar(ty),
            "{td_name} must not be scalar"
        );
        assert_eq!(
            probe_checked.types.int_rank(ty),
            0,
            "{td_name} int_rank must be 0"
        );
    }

    // All illegal value, layout, definition, call, cast, comparison, and arithmetic uses must fail cleanly.
    let cases = [
        (
            "sizeof_svf32",
            "unsigned long f(void) { return sizeof(__SVFloat32_t); }",
        ),
        (
            "sizeof_f32x4",
            "unsigned long f(void) { return sizeof(__Float32x4_t); }",
        ),
        (
            "alignof_svbool",
            "unsigned long f(void) { return _Alignof(__SVBool_t); }",
        ),
        ("local_var", "void g(void) { __Float32x4_t v; }"),
        ("global_var", "__SVFloat32_t g;"),
        ("static_global", "static __Float64x2_t sg;"),
        ("struct_field", "struct S { __SVFloat64_t v; };"),
        ("union_field", "union U { __Float32x4_t v; int x; };"),
        ("array_typedef", "typedef __Float32x4_t v_arr[2];"),
        (
            "func_def_id",
            "__Float32x4_t id(__Float32x4_t x) { return x; }",
        ),
        ("func_def_param", "void take(__SVBool_t p) { (void)0; }"),
        (
            "call_with_cast",
            "extern __Float32x4_t ext(__Float32x4_t); void c(void) { ext((__Float32x4_t)0); }",
        ),
        (
            "call_ret",
            "extern __Float32x4_t make(void); void c(void) { (void)make(); }",
        ),
        (
            "cast_to_int",
            "extern __Float32x4_t x; int f(void) { return (int)x; }",
        ),
        (
            "arith_add",
            "extern __Float32x4_t a, b; void f(void) { a + b; }",
        ),
        (
            "cmp_eq",
            "extern __Float32x4_t a, b; int f(void) { return a == b; }",
        ),
        (
            "lower_ref_fn",
            "extern __Float32x4_t ext(__Float32x4_t); void *f(void) { return (void *)&ext; }",
        ),
        (
            "ptr_sub",
            "long sub(__Float32x4_t *p, __Float32x4_t *q) { return p - q; }",
        ),
        (
            "ptr_add",
            "__Float32x4_t *add(__Float32x4_t *p) { return p + 1; }",
        ),
        ("ptr_index", "void idx(__Float32x4_t *p) { (void)p[0]; }"),
        (
            "const_sizeof",
            "int f(void) { typedef const __Float32x4_t C; return (int)sizeof(C); }",
        ),
        (
            "typeof_sizeof",
            "int g(void) { typedef __typeof__(__SVFloat32_t) T; return (int)sizeof(T); }",
        ),
    ];
    for (label, src) in cases {
        let parsed = parse_c_source("neg.c", src, aarch64, CStandard::Gnu11);
        assert!(
            !parsed.diagnostics.has_errors(),
            "case `{label}` unexpectedly failed parse: {:?}",
            parsed.diagnostics.items()
        );
        let checked = utiny_frontend_c::c_v2::check_parsed(&parsed, &sema_cfg);
        if checked.diagnostics.has_errors() {
            continue;
        }
        let lower_cfg = utiny_frontend_c::c_v2::CLowerConfig {
            module_id: label.to_owned(),
            source_file: Some("neg.c".to_owned()),
            target: aarch64,
            standard: CStandard::Gnu11,
            freestanding: false,
            ubsan: false,
        };
        let mut lower_diags = DiagnosticBag::default();
        let lowered = utiny_frontend_c::c_v2::lower_checked_unit(
            &parsed.tu,
            &checked,
            &lower_cfg,
            &mut lower_diags,
        );
        assert!(
            lowered.is_none() && lower_diags.has_errors(),
            "case `{label}` unexpectedly succeeded sema and lowering:\n{src}"
        );
    }
}

#[test]
fn test_v2_w7_7a_01_opaque_builtin_pointee_complete_guard() {
    let aarch64 = target("aarch64-unknown-linux-gnu");
    let sema_cfg = utiny_frontend_c::c_v2::CSemaConfig::new(aarch64, CStandard::Gnu11);

    let cases = [
        (
            "addr_of_index",
            "void f(__Float32x4_t *p) { __Float32x4_t *q = &p[1]; (void)q; }",
        ),
        ("bare_index", "void f(__Float32x4_t *p) { p[1]; }"),
        ("commuted_index", "void f(__Float32x4_t *p) { 1[p]; }"),
        ("pre_inc", "void f(__Float32x4_t *p) { ++p; }"),
        ("post_inc", "void f(__Float32x4_t *p) { p++; }"),
        ("pre_dec", "void f(__Float32x4_t *p) { --p; }"),
        ("post_dec", "void f(__Float32x4_t *p) { p--; }"),
        ("add_assign", "void f(__Float32x4_t *p) { p += 1; }"),
        ("sub_assign", "void f(__Float32x4_t *p) { p -= 1; }"),
        (
            "int_plus_ptr",
            "void f(__Float32x4_t *p) { (void)(1 + p); }",
        ),
        (
            "ptr_minus_int",
            "void f(__Float32x4_t *p) { (void)(p - 1); }",
        ),
        (
            "const_ptr_sub",
            "long f(const __Float32x4_t *p, const __Float32x4_t *q) { return p - q; }",
        ),
    ];

    for (label, src) in cases {
        let parsed = parse_c_source("neg_w7a.c", src, aarch64, CStandard::Gnu11);
        assert!(
            !parsed.diagnostics.has_errors(),
            "case `{label}` unexpectedly failed parse: {:?}",
            parsed.diagnostics.items()
        );
        let checked = utiny_frontend_c::c_v2::check_parsed(&parsed, &sema_cfg);
        assert!(
            checked.diagnostics.has_errors(),
            "case `{label}` unexpectedly passed sema without error:\n{src}"
        );
        assert!(
            checked
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-C-TYPE"),
            "case `{label}` expected E-C-TYPE from sema, got: {:?}",
            checked.diagnostics.items()
        );
    }
}
