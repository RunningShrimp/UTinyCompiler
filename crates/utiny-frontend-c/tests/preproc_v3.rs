//! Industrial C11/C23/GNU11 PP-token stream preprocessor tests (`Task 3A.1`).
//!
//! Covers `TEST-V2-PP-01..14`:
//! - 01: signed/unsigned 64-bit `#if` arithmetic, radices, C23 digit separators, char escapes
//! - 02: true short-circuit `#if` (`&&`, `||`, `?:`, `defined`)
//! - 03: `__has_builtin`, `__has_attribute`, `__has_include`, `__has_include_next`, `#elifdef`/`#elifndef`
//! - 04: macro-expanded `#include`, `#include_next`, `#pragma once`, forced `-include`, closure tracking, depth guard
//! - 05: line splicing `__LINE__`, `#line`, `_Pragma` inside macro, `#pragma pack`/`visibility`, `__COUNTER__`
//! - 06: Prosser hide-set non-recursion, indirect mutual recursion, Kconfig comma rescan, `#`/`##`, GNU named variadic, `, ## __VA_ARGS__`, C23 `__VA_OPT__`, and `expansion_from` provenance on body AND normal arg tokens
//! - 07: `TargetSpec`-driven predefined macros for 4 targets + real host `<stdint.h>`/`<stdio.h>`/`<stdlib.h>` smoke check
//! - 08..14: adversarial review regressions (P0 #1–#6, P1 #7–#17)

use std::collections::BTreeMap;
use std::process::Command;

use utiny_base::diagnostic::DiagnosticLimits;
use utiny_frontend_c::preproc::{
    CStandard, FsHeaderProvider, MemoryHeaderProvider, PackAction, PpToken, PpTokenKind,
    PreprocConfig, PreprocOutput, VisibilityKind, default_sysroot_include_dirs, preprocess,
};
use utiny_frontend_kit::TargetSpec;

fn cfg(triple: &str, standard: CStandard) -> PreprocConfig {
    PreprocConfig {
        target: TargetSpec::from_triple(triple).expect("known target triple"),
        standard,
        freestanding: false,
        unsigned_char: false,
        short_wchar: false,
        include_dirs: Vec::new(),
        quote_include_dirs: Vec::new(),
        system_include_dirs: Vec::new(),
        after_include_dirs: Vec::new(),
        sysroot: None,
        forced_includes: Vec::new(),
        defines: Vec::new(),
        undefs: Vec::new(),
        opt_level: 0,
        max_include_depth: 64,
        limits: DiagnosticLimits::default(),
    }
}

fn pp_mem(src: &str, headers: &[(&str, &str)], config: &PreprocConfig) -> PreprocOutput {
    let mut map = BTreeMap::new();
    for (k, v) in headers {
        map.insert((*k).to_owned(), (*v).to_owned());
    }
    let provider = MemoryHeaderProvider::new(map);
    preprocess("main.c", src, config, &provider)
}

fn texts(tokens: &[PpToken]) -> Vec<&str> {
    tokens.iter().map(|t| t.text.as_ref()).collect()
}

fn joined(tokens: &[PpToken]) -> String {
    let mut out = String::new();
    for (i, tok) in tokens.iter().enumerate() {
        if i > 0 && tok.leading_space {
            out.push(' ');
        }
        out.push_str(&tok.text);
    }
    out
}

#[test]
fn test_v2_pp_01_if_signed_unsigned_radix_and_char_escapes() {
    let src = r#"
#if -1 < 0
OK_NEG_SIGNED
#endif
#if -1U > 0
OK_NEG_UNSIGNED
#endif
#if (1ULL << 40) > 0
OK_SHIFT64
#endif
#if 0x10 == 16 && 010 == 8 && 0b10100101 == 165
OK_RADIX
#endif
#if '\n' == 10 && '\x41' == 65 && '\101' == 65 && 'A' == 65
OK_CHAR
#endif
#if UNDEFINED_SYM == 0
OK_UNDEF
#endif
#if 1'000 == 1000 && true && !false
OK_C23
#endif
"#;
    let out = pp_mem(src, &[], &cfg("x86_64-unknown-linux-gnu", CStandard::C23));
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    let toks = texts(&out.tokens);
    assert_eq!(
        toks,
        vec![
            "OK_NEG_SIGNED",
            "OK_NEG_UNSIGNED",
            "OK_SHIFT64",
            "OK_RADIX",
            "OK_CHAR",
            "OK_UNDEF",
            "OK_C23",
        ]
    );
}

#[test]
fn test_v2_pp_02_if_true_short_circuit() {
    let src = r#"
#if 0 && (1 / 0)
BAD_AND
#else
OK_AND
#endif
#if 1 || (1 / 0)
OK_OR
#endif
#if 1 ? 42 : (1 / 0)
OK_TERNARY_TRUE
#endif
#if 0 ? (1 / 0) : 7
OK_TERNARY_FALSE
#endif
#if defined(FOO) && FOO > 0
BAD_DEF
#else
OK_DEF
#endif
#define BAR 1
#if defined BAR && BAR == 1
OK_DEF_NO_PAREN
#endif
"#;
    let out = pp_mem(src, &[], &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11));
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    assert_eq!(
        texts(&out.tokens),
        vec![
            "OK_AND",
            "OK_OR",
            "OK_TERNARY_TRUE",
            "OK_TERNARY_FALSE",
            "OK_DEF",
            "OK_DEF_NO_PAREN",
        ]
    );
}

#[test]
fn test_v2_pp_03_feature_queries_and_c23_elifdef() {
    let mut config = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu23);
    config.include_dirs = vec!["dir1".to_owned(), "dir2".to_owned()];
    let headers = [
        ("dir1/a.h", "int from_a;\n"),
        (
            "dir1/dup.h",
            "#if __has_include_next(\"dup.h\")\n#include_next \"dup.h\"\n#endif\nint dup1;\n",
        ),
        ("dir2/dup.h", "int dup2;\n"),
    ];
    let src = r#"
#if __has_builtin(__builtin_clz)
OK_BUILTIN
#endif
#if !__has_builtin(__nonexistent_xyz)
OK_NO_BUILTIN
#endif
#if __has_attribute(packed) && __has_attribute(__packed__)
OK_ATTR
#endif
#if __has_include("a.h")
OK_HAS_INC
#endif
#include "dup.h"
#ifdef MISSING_A
BAD1
#elifdef MISSING_B
BAD2
#elifndef MISSING_C
OK_ELIFNDEF
#endif
#define PRESENT 1
#ifdef MISSING_A
BAD3
#elifdef PRESENT
OK_ELIFDEF
#endif
"#;
    let out = pp_mem(src, &headers, &config);
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    assert_eq!(
        texts(&out.tokens),
        vec![
            "OK_BUILTIN",
            "OK_NO_BUILTIN",
            "OK_ATTR",
            "OK_HAS_INC",
            "int",
            "dup2",
            ";",
            "int",
            "dup1",
            ";",
            "OK_ELIFNDEF",
            "OK_ELIFDEF",
        ]
    );
}

#[test]
fn test_v2_pp_04_macro_include_next_once_forced_and_depth_guard() {
    let mut config = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    config.include_dirs = vec!["inc1".to_owned(), "inc2".to_owned()];
    config.forced_includes = vec!["inc1/forced.h".to_owned()];
    let headers = [
        ("inc1/forced.h", "#define FORCED_VAL 99\n"),
        ("inc1/sub.h", "#pragma once\nint once_var;\n"),
        (
            "inc1/chain.h",
            "#include_next <chain.h>\nint chain_outer;\n",
        ),
        ("inc2/chain.h", "int chain_inner;\n"),
        ("inc1/cyc_a.h", "#include \"cyc_b.h\"\n"),
        ("inc1/cyc_b.h", "#include \"cyc_a.h\"\n"),
    ];
    let src = r#"
#define HDR "sub.h"
#include HDR
#include "sub.h"
#include <chain.h>
int x = FORCED_VAL;
"#;
    let out = pp_mem(src, &headers, &config);
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    assert_eq!(
        texts(&out.tokens),
        vec![
            "int",
            "once_var",
            ";",
            "int",
            "chain_inner",
            ";",
            "int",
            "chain_outer",
            ";",
            "int",
            "x",
            "=",
            "99",
            ";",
        ]
    );
    assert!(out.included_files.contains("inc1/forced.h"));
    assert!(out.included_files.contains("inc1/sub.h"));
    assert!(out.included_files.contains("inc1/chain.h"));
    assert!(out.included_files.contains("inc2/chain.h"));

    // Circular include hits depth guard without stack overflow
    let mut cyc_cfg = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    cyc_cfg.include_dirs = vec!["inc1".to_owned()];
    cyc_cfg.max_include_depth = 12;
    let cyc_out = pp_mem("#include \"cyc_a.h\"\n", &headers, &cyc_cfg);
    assert!(
        cyc_out.diagnostics.has_errors(),
        "circular include must emit error diagnostic"
    );
}

#[test]
fn test_v2_pp_05_line_splice_pragma_events_and_counter() {
    let src = "int a = \\\n  1;\nint ln = __LINE__;\n#line 200 \"virtual.c\"\nint vln = __LINE__;\nconst char *vf = __FILE__;\n#define PACK1 _Pragma(\"pack(push, 1)\")\nPACK1\n#pragma GCC visibility push(hidden)\nint c0 = __COUNTER__;\nint c1 = __COUNTER__;\n#pragma GCC visibility pop\n#pragma pack(pop)\n";
    let out = pp_mem(src, &[], &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11));
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    let toks = texts(&out.tokens);
    let pos_ln = toks.iter().position(|t| *t == "ln").unwrap();
    assert_eq!(toks[pos_ln + 2], "3", "logical line after splice must be 3");
    let pos_vln = toks.iter().position(|t| *t == "vln").unwrap();
    assert_eq!(toks[pos_vln + 2], "200");
    let pos_vf = toks.iter().position(|t| *t == "vf").unwrap();
    assert_eq!(toks[pos_vf + 2], "\"virtual.c\"");
    let pos_c0 = toks.iter().position(|t| *t == "c0").unwrap();
    let pos_c1 = toks.iter().position(|t| *t == "c1").unwrap();
    assert_eq!(toks[pos_c0 + 2], "0");
    assert_eq!(toks[pos_c1 + 2], "1");

    assert_eq!(out.pragma_packs.len(), 2);
    assert!(matches!(
        out.pragma_packs[0].action,
        PackAction::Push(None, Some(1))
    ));
    assert!(matches!(out.pragma_packs[1].action, PackAction::Pop(None)));

    assert_eq!(out.pragma_visibilities.len(), 2);
    assert_eq!(
        out.pragma_visibilities[0].visibility,
        Some(VisibilityKind::Hidden)
    );
    assert_eq!(out.pragma_visibilities[1].visibility, None);
}

#[test]
fn test_v2_pp_06_prosser_hideset_variadic_paste_stringify_and_provenance() {
    let src = r#"
#define X (1 + X)
#define A B
#define B A
#define ARG_PLACEHOLDER_1 0,
#define TAKE_SECOND(a, b, ...) b
#define IS_SET_IMPL(arg1) TAKE_SECOND(arg1 1, 0)
#define IS_SET(x) IS_SET_IMPL(ARG_PLACEHOLDER_##x)
#define STR(x) #x
#define GSTR(args...) #args
#define CAT(a, b) a##b
#define CALL_VA(fmt, ...) printf(fmt, ##__VA_ARGS__)
#define CALL_GVA(fmt, args...) printf(fmt, ##args)
#define CALL_OPT(fmt, ...) printf(fmt __VA_OPT__(,) __VA_ARGS__)
#define WRAP_BAD(v) (1 + (v))
#define NAME raw
X
A
IS_SET(1)
STR(NAME)
GSTR(a, b)
CAT(foo_, bar)
CALL_VA("hi")
CALL_VA("hi %d", 7)
CALL_GVA("lo")
CALL_OPT("z")
CALL_OPT("z %d", 9)
WRAP_BAD(missing_sym)
"#;
    let out = pp_mem(src, &[], &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu23));
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    let lines: Vec<String> = {
        let mut by_line: BTreeMap<usize, Vec<&PpToken>> = BTreeMap::new();
        for t in &out.tokens {
            by_line.entry(t.loc.line as usize).or_default().push(t);
        }
        by_line
            .into_values()
            .map(|ts| joined(&ts.into_iter().cloned().collect::<Vec<_>>()))
            .collect()
    };
    assert_eq!(lines[0], "(1 + X)");
    assert_eq!(lines[1], "A");
    assert_eq!(lines[2], "1");
    assert_eq!(lines[3], "\"NAME\"");
    assert_eq!(lines[4], "\"a, b\"");
    assert_eq!(lines[5], "foo_bar");
    assert_eq!(lines[6], "printf(\"hi\")");
    assert_eq!(lines[7], "printf(\"hi %d\", 7)");
    assert_eq!(lines[8], "printf(\"lo\")");
    assert_eq!(lines[9], "printf(\"z\")");
    assert_eq!(lines[10], "printf(\"z %d\", 9)");

    // Provenance check: both macro body tokens AND substituted normal argument `missing_sym`
    // must carry `expansion_from` pointing to the macro callsite line.
    let missing_tok = out
        .tokens
        .iter()
        .find(|t| t.kind == PpTokenKind::Ident && t.text.as_ref() == "missing_sym")
        .expect("missing_sym token");
    assert!(
        missing_tok.loc.expansion_from.is_some(),
        "substituted macro parameter token must carry expansion_from provenance: {:?}",
        missing_tok.loc
    );
    let body_plus = out
        .tokens
        .iter()
        .rev()
        .find(|t| t.text.as_ref() == "+")
        .expect("+ token from WRAP_BAD body");
    assert!(
        body_plus.loc.expansion_from.is_some(),
        "macro body token must carry expansion_from provenance: {:?}",
        body_plus.loc
    );
}

#[test]
fn test_v2_pp_07_target_predefined_macros_and_host_system_headers() {
    let linux_x64 = r#"
#if defined(__x86_64__) && defined(__LP64__) && defined(__linux__) && defined(__ELF__) && __SIZEOF_LONG__ == 8
OK_LINUX_X64
#endif
"#;
    let out = pp_mem(
        linux_x64,
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(
        !out.diagnostics.has_errors(),
        "{:?}",
        out.diagnostics.items()
    );
    assert_eq!(texts(&out.tokens), vec!["OK_LINUX_X64"]);

    let darwin_arm = r#"
#if defined(__aarch64__) && defined(__APPLE__) && defined(__MACH__) && !defined(__linux__)
OK_DARWIN_ARM64
#endif
"#;
    let out = pp_mem(
        darwin_arm,
        &[],
        &cfg("aarch64-apple-darwin", CStandard::Gnu11),
    );
    assert!(
        !out.diagnostics.has_errors(),
        "{:?}",
        out.diagnostics.items()
    );
    assert_eq!(texts(&out.tokens), vec!["OK_DARWIN_ARM64"]);

    let linux_arm = r#"
#if defined(__aarch64__) && defined(__linux__) && defined(__ELF__) && !defined(__APPLE__)
OK_LINUX_ARM64
#endif
"#;
    let out = pp_mem(
        linux_arm,
        &[],
        &cfg("aarch64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(
        !out.diagnostics.has_errors(),
        "{:?}",
        out.diagnostics.items()
    );
    assert_eq!(texts(&out.tokens), vec!["OK_LINUX_ARM64"]);

    let wasm = r#"
#if defined(__wasm32__) && defined(__ILP32__) && __SIZEOF_POINTER__ == 4 && __SIZEOF_LONG__ == 4 && !defined(__linux__)
OK_WASM32
#endif
"#;
    let out = pp_mem(wasm, &[], &cfg("wasm32-unknown-unknown", CStandard::C11));
    assert!(
        !out.diagnostics.has_errors(),
        "{:?}",
        out.diagnostics.items()
    );
    assert_eq!(texts(&out.tokens), vec!["OK_WASM32"]);

    // Host system headers smoke check (only when /usr/include/stdio.h exists)
    if std::path::Path::new("/usr/include/stdio.h").is_file() {
        let mut hcfg = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
        hcfg.system_include_dirs = default_sysroot_include_dirs(&hcfg.target, None);
        let src = "#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\nint utiny_marker_fn(int32_t x);\n";
        let hout = preprocess("host_smoke.c", src, &hcfg, &FsHeaderProvider);
        assert!(
            !hout.diagnostics.has_errors(),
            "preprocessing host <stdint.h>/<stdio.h>/<stdlib.h> failed: {:?}",
            hout.diagnostics.items()
        );
        let toks = texts(&hout.tokens);
        assert!(
            toks.contains(&"printf"),
            "expected printf declaration from <stdio.h>"
        );
        assert!(
            toks.contains(&"malloc"),
            "expected malloc declaration from <stdlib.h>"
        );
        assert!(toks.contains(&"utiny_marker_fn"));

        // Differential check against host clang -E when available
        if let Ok(clang_out) = Command::new("clang")
            .args(["-std=gnu11", "-E", "-P", "-x", "c", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                if let Some(stdin) = child.stdin.as_mut() {
                    stdin.write_all(b"#include <stdint.h>\nint utiny_diff_probe(uint64_t v);\n")?;
                }
                child.wait_with_output()
            })
        {
            if clang_out.status.success() {
                let clang_txt = String::from_utf8_lossy(&clang_out.stdout);
                assert!(clang_txt.contains("utiny_diff_probe"));
                let diff_out = preprocess(
                    "diff.c",
                    "#include <stdint.h>\nint utiny_diff_probe(uint64_t v);\n",
                    &hcfg,
                    &FsHeaderProvider,
                );
                assert!(
                    !diff_out.diagnostics.has_errors(),
                    "{:?}",
                    diff_out.diagnostics.items()
                );
                assert!(texts(&diff_out.tokens).contains(&"utiny_diff_probe"));
            }
        }
    }
}

#[test]
fn test_v2_pp_08_paste_hideset_termination() {
    // P0 #1: mutual recursion through token pasting must terminate and match clang -E (`A_1`).
    let src = r#"
#define A A_1
#define A_1 B(A, _1)
#define B(x, y) x ## y
A
"#;
    let out = pp_mem(src, &[], &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11));
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    assert_eq!(texts(&out.tokens), vec!["A_1"]);
}

#[test]
fn test_v2_pp_09_chained_paste_placemarkers_and_va_opt() {
    // P0 #2: chained empty pastes and `a ## __VA_OPT__(b) ## c` must preserve placemarkers.
    let src = r#"
#define F(a, b, c) int a ## b ## c;
F(, , x)
#define G(a, ...) int a ## __VA_OPT__(b) ## c;
G(x)
"#;
    let out = pp_mem(src, &[], &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu23));
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    let lines: Vec<String> = {
        let mut by_line: BTreeMap<usize, Vec<&PpToken>> = BTreeMap::new();
        for t in &out.tokens {
            by_line.entry(t.loc.line as usize).or_default().push(t);
        }
        by_line
            .into_values()
            .map(|ts| joined(&ts.into_iter().cloned().collect::<Vec<_>>()))
            .collect()
    };
    assert_eq!(lines, vec!["int x;", "int xc;"]);
}

#[test]
fn test_v2_pp_10_pragma_op_token_index_pack_macro_and_once() {
    // P0 #3: _Pragma token_index must sit accurately between structs A/B and B/C.
    // P1 #13: #pragma pack(push, ALIGN) expands macros, and _Pragma("once") prevents double include.
    let mut config = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    config.include_dirs = vec!["inc".to_owned()];
    let headers = [(
        "inc/once_macro.h",
        "#define ONCE _Pragma(\"once\")\nONCE\nextern int once_only;\n",
    )];
    let src = r#"
#define ALIGN 4
struct A { int a; };
_Pragma("pack(push, 1)")
struct B { int b; };
_Pragma("pack(pop)")
struct C { int c; };
#pragma pack(push, ALIGN)
#pragma pack(pop)
#include "once_macro.h"
#include "once_macro.h"
"#;
    let out = pp_mem(src, &headers, &config);
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    let toks = texts(&out.tokens);
    let pos_b = toks.iter().position(|t| *t == "B").expect("struct B") - 1;
    let pos_c = toks.iter().position(|t| *t == "C").expect("struct C") - 1;
    assert_eq!(out.pragma_packs.len(), 4);
    assert_eq!(out.pragma_packs[0].action, PackAction::Push(None, Some(1)));
    assert_eq!(
        out.pragma_packs[0].token_index, pos_b,
        "_Pragma(pack(push, 1)) must sit right before struct B, toks={toks:?}"
    );
    assert_eq!(out.pragma_packs[1].action, PackAction::Pop(None));
    assert_eq!(
        out.pragma_packs[1].token_index, pos_c,
        "_Pragma(pack(pop)) must sit right before struct C, toks={toks:?}"
    );
    assert_eq!(
        out.pragma_packs[2].action,
        PackAction::Push(None, Some(4)),
        "#pragma pack(push, ALIGN) must expand macro ALIGN to 4"
    );
    assert_eq!(out.pragma_packs[3].action, PackAction::Pop(None));
    assert_eq!(
        toks.iter().filter(|t| **t == "once_only").count(),
        1,
        "_Pragma(\"once\") via macro must prevent double inclusion"
    );
}

#[test]
fn test_v2_pp_11_include_next_mixed_quote_and_angle() {
    // P0 #4: mixing quote and angle includes with #include_next must use a unified directory index.
    let mut config = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    config.quote_include_dirs = vec!["q1".to_owned(), "q2".to_owned()];
    config.include_dirs = vec!["i1".to_owned(), "i2".to_owned()];
    config.system_include_dirs = vec!["s1".to_owned()];
    let headers = [
        ("q1/foo.h", "#include_next <foo.h>\nint from_q1;\n"),
        ("q2/foo.h", "#include_next <foo.h>\nint from_q2;\n"),
        ("i1/foo.h", "#include_next \"foo.h\"\nint from_i1;\n"),
        ("i2/foo.h", "#include_next \"foo.h\"\nint from_i2;\n"),
        ("s1/foo.h", "int from_s1;\n"),
    ];
    let out1 = pp_mem("#include \"foo.h\"\n", &headers, &config);
    assert!(
        !out1.diagnostics.has_errors(),
        "quote->next angle failed: {:?}",
        out1.diagnostics.items()
    );
    assert_eq!(
        texts(&out1.tokens),
        vec![
            "int", "from_s1", ";", "int", "from_i2", ";", "int", "from_i1", ";", "int", "from_q2",
            ";", "int", "from_q1", ";",
        ]
    );

    let out2 = pp_mem("#include <foo.h>\n", &headers, &config);
    assert!(
        !out2.diagnostics.has_errors(),
        "angle->next quote failed: {:?}",
        out2.diagnostics.items()
    );
    assert_eq!(
        texts(&out2.tokens),
        vec![
            "int", "from_s1", ";", "int", "from_i2", ";", "int", "from_i1", ";"
        ]
    );
}

#[test]
fn test_v2_pp_12_conditional_pragma_once_not_blindly_applied() {
    // P0 #5: #pragma once inside an inactive #ifdef branch must NOT prevent double include.
    let mut config = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    config.include_dirs = vec!["inc".to_owned()];
    let headers = [(
        "inc/cond_once.h",
        "#ifdef USE_PRAGMA_ONCE\n#pragma once\n#endif\nextern int x;\n",
    )];
    let src = "#include \"cond_once.h\"\n#include \"cond_once.h\"\n";
    let out = pp_mem(src, &headers, &config);
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    assert_eq!(
        texts(&out.tokens),
        vec!["extern", "int", "x", ";", "extern", "int", "x", ";"]
    );
}

#[test]
fn test_v2_pp_13_linear_macro_expansion_stress() {
    // P0 #6: 2,000 macro invocations in a single directive-free chunk must finish quickly.
    let mut src = String::from("#define ID(x) ((x) + 1)\n");
    for i in 0..2000 {
        src.push_str(&format!("ID({i}); "));
    }
    let start = std::time::Instant::now();
    let out = pp_mem(
        &src,
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    let elapsed = start.elapsed();
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    assert_eq!(
        out.tokens.iter().filter(|t| t.text.as_ref() == "+").count(),
        2000
    );
    assert!(
        elapsed.as_secs() < 2,
        "2,000 macro invocations took too long ({elapsed:?}), likely O(N^2)"
    );
}

#[test]
fn test_v2_pp_14_p1_regressions() {
    // P1 #7: __VA_OPT__ checks emptiness on expanded __VA_ARGS__.
    let va_src = r#"
#define EMPTY
#define F(fmt, ...) printf(fmt __VA_OPT__(,) __VA_ARGS__)
F("hi", EMPTY)
"#;
    let va_out = pp_mem(
        va_src,
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu23),
    );
    assert!(
        !va_out.diagnostics.has_errors(),
        "va_opt errors: {:?}",
        va_out.diagnostics.items()
    );
    assert_eq!(joined(&va_out.tokens), "printf(\"hi\")");

    // P1 #8: `true` in C11 is 0; in C23 is 1.
    let c11_true = pp_mem(
        "#if true\nT\n#else\nF\n#endif\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::C11),
    );
    assert!(!c11_true.diagnostics.has_errors());
    assert_eq!(texts(&c11_true.tokens), vec!["F"]);
    let c23_true = pp_mem(
        "#if true\nT\n#else\nF\n#endif\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::C23),
    );
    assert!(!c23_true.diagnostics.has_errors());
    assert_eq!(texts(&c23_true.tokens), vec!["T"]);

    // P1 #9: __is_identifier(foo) == 1, __is_identifier(int) == 0.
    let is_id = pp_mem(
        "#if __is_identifier(foo) && !__is_identifier(int)\nOK_ID\n#endif\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(!is_id.diagnostics.has_errors());
    assert_eq!(texts(&is_id.tokens), vec!["OK_ID"]);

    // P1 #10: large decimal literal promotes to unsigned; '\xff' sign-extends on signed-char target; float errors.
    let num_ok = pp_mem(
        "#if 9223372036854775808 > 0\nBIG_OK\n#endif\n#if '\\xff' < 0\nCHAR_NEG\n#endif\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(
        !num_ok.diagnostics.has_errors(),
        "{:?}",
        num_ok.diagnostics.items()
    );
    assert_eq!(texts(&num_ok.tokens), vec!["BIG_OK", "CHAR_NEG"]);

    let float_err = pp_mem(
        "#if 1.0\nBAD\n#endif\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(
        float_err.diagnostics.has_errors(),
        "expected error for floating-point literal in #if"
    );

    // P1 #11: macro-expanded `defined` (matches clang -E: `#define IS_DEF(x) defined(x)` with FOO undefined, and object macro HAS_DEF).
    let mdef = pp_mem(
        "#define IS_DEF(x) defined(x)\n#if IS_DEF(FOO)\nBAD\n#else\nOK_IS_DEF\n#endif\n#define BAR 1\n#define HAS_BAR defined(BAR)\n#if HAS_BAR\nOK_HAS_BAR\n#endif\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(
        !mdef.diagnostics.has_errors(),
        "macro-expanded defined errors: {:?}",
        mdef.diagnostics.items()
    );
    assert_eq!(texts(&mdef.tokens), vec!["OK_IS_DEF", "OK_HAS_BAR"]);

    // P1 #12: Target-specific predefined macros.
    let arm_linux = pp_mem(
        "#if __SIZEOF_LONG_DOUBLE__ == 16 && defined(__WCHAR_UNSIGNED__) && __WCHAR_MIN__ == 0U && __WCHAR_MAX__ == 4294967295U\nOK_ARM_LINUX\n#endif\n",
        &[],
        &cfg("aarch64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(!arm_linux.diagnostics.has_errors());
    assert_eq!(texts(&arm_linux.tokens), vec!["OK_ARM_LINUX"]);

    let arm_darwin = pp_mem(
        "#define CHK_EQ(a, b) CHK_EQ_I(a, b)\n#define CHK_EQ_I(a, b) #a #b\nCHK_EQ(__INT64_C_SUFFIX__, __UINT64_C_SUFFIX__)\n",
        &[],
        &cfg("aarch64-apple-darwin", CStandard::Gnu11),
    );
    assert!(!arm_darwin.diagnostics.has_errors());
    assert_eq!(texts(&arm_darwin.tokens), vec!["\"LL\"", "\"ULL\""]);

    let wasm_ld = pp_mem(
        "#if __SIZEOF_LONG_DOUBLE__ == 16 && defined(__STRICT_ANSI__) && __ATOMIC_INT_LOCK_FREE == 2\nOK_WASM_STRICT\n#endif\n",
        &[],
        &cfg("wasm32-unknown-unknown", CStandard::C11),
    );
    assert!(!wasm_ld.diagnostics.has_errors());
    assert_eq!(texts(&wasm_ld.tokens), vec!["OK_WASM_STRICT"]);

    let c23_strict = pp_mem(
        "#if defined(__STRICT_ANSI__)\nOK_C23_STRICT\n#endif\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::C23),
    );
    assert!(!c23_strict.diagnostics.has_errors());
    assert_eq!(texts(&c23_strict.tokens), vec!["OK_C23_STRICT"]);

    // P1 #14: header lexer error propagated to out.diagnostics.
    let mut hcfg = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    hcfg.include_dirs = vec!["inc".to_owned()];
    let bad_hdr = pp_mem(
        "#include \"bad.h\"\n",
        &[("inc/bad.h", "const char *s = \"unterminated;\n")],
        &hcfg,
    );
    assert!(
        bad_hdr.diagnostics.has_errors(),
        "header lexer error must be propagated into out.diagnostics"
    );

    // P1 #15: unterminated function-like macro invocation emits error.
    let unterm_macro = pp_mem(
        "#define FOO(a, b) ((a) + (b))\nFOO(1, 2\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(
        unterm_macro.diagnostics.has_errors(),
        "unterminated macro invocation must emit error"
    );

    // P1 #16: _Pragma(P) where P expands to a string literal.
    let pragma_macro = pp_mem(
        "#define P \"pack(1)\"\n_Pragma(P)\n",
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(
        !pragma_macro.diagnostics.has_errors(),
        "{:?}",
        pragma_macro.diagnostics.items()
    );
    assert_eq!(pragma_macro.pragma_packs.len(), 1);
    assert_eq!(
        pragma_macro.pragma_packs[0].action,
        PackAction::Set(Some(1))
    );

    // P1 #17: malformed #define param lists and #elifdef without identifier emit errors.
    for bad in [
        "#define F(a b) a\n",
        "#define F(a, a) a\n",
        "#if 0\n#elifdef\n#endif\n",
    ] {
        let out = pp_mem(bad, &[], &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu23));
        assert!(
            out.diagnostics.has_errors(),
            "expected diagnostic error for malformed directive: {bad:?}"
        );
    }
}

#[test]
fn test_v2_m3d_float_predefined_macros() {
    // x86_64: 80-bit extended long double
    let src_x64 = "\
__FLT_RADIX__ __FLT_MANT_DIG__ __FLT_DIG__ __FLT_DECIMAL_DIG__ __FLT_MIN_EXP__ __FLT_MAX_EXP__ __FLT_MIN_10_EXP__ __FLT_MAX_10_EXP__ __FLT_EPSILON__ __FLT_MIN__ __FLT_MAX__ __FLT_TRUE_MIN__
__DBL_MANT_DIG__ __DBL_DIG__ __DBL_DECIMAL_DIG__ __DBL_MIN_EXP__ __DBL_MAX_EXP__ __DBL_MIN_10_EXP__ __DBL_MAX_10_EXP__ __DBL_EPSILON__ __DBL_MIN__ __DBL_MAX__ __DBL_TRUE_MIN__
__LDBL_MANT_DIG__ __LDBL_DIG__ __LDBL_DECIMAL_DIG__ __DECIMAL_DIG__ __LDBL_EPSILON__ __LDBL_TRUE_MIN__";
    let out_x64 = pp_mem(
        src_x64,
        &[],
        &cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11),
    );
    assert!(!out_x64.diagnostics.has_errors());
    let text_x64 = joined(&out_x64.tokens);
    for needle in [
        "2",
        "24",
        "1.19209290e-7F",
        "1.40129846e-45F",
        "53",
        "2.2204460492503131e-16",
        "1.7976931348623157e+308",
        "4.9406564584124654e-324",
        "64",
        "21",
        "1.08420217248550443401e-19L",
        "3.64519953188247460253e-4951L",
    ] {
        assert!(
            text_x64.contains(needle),
            "x86_64 float macros missing `{needle}`, got:\n{text_x64}"
        );
    }

    // aarch64-unknown-linux-gnu & wasm32-unknown-unknown: IEEE-754 binary128 long double
    for triple in ["aarch64-unknown-linux-gnu", "wasm32-unknown-unknown"] {
        let out = pp_mem(
            "__LDBL_MANT_DIG__ __LDBL_DIG__ __LDBL_DECIMAL_DIG__ __DECIMAL_DIG__ __LDBL_EPSILON__ __LDBL_TRUE_MIN__",
            &[],
            &cfg(triple, CStandard::Gnu11),
        );
        assert!(!out.diagnostics.has_errors());
        let text = joined(&out.tokens);
        for needle in [
            "113",
            "33",
            "36",
            "1.92592994438723585305597794258492732e-34L",
            "6.47517511943802511092443895822764655e-4966L",
        ] {
            assert!(
                text.contains(needle),
                "{triple} LDBL macros missing `{needle}`, got:\n{text}"
            );
        }
    }

    // aarch64-apple-darwin: 64-bit long double
    let out_mac = pp_mem(
        "__LDBL_MANT_DIG__ __LDBL_DIG__ __LDBL_DECIMAL_DIG__ __DECIMAL_DIG__ __LDBL_EPSILON__",
        &[],
        &cfg("aarch64-apple-darwin", CStandard::Gnu11),
    );
    assert!(!out_mac.diagnostics.has_errors());
    let text_mac = joined(&out_mac.tokens);
    for needle in ["53", "15", "17", "2.2204460492503131e-16L"] {
        assert!(
            text_mac.contains(needle),
            "darwin LDBL macros missing `{needle}`, got:\n{text_mac}"
        );
    }
}

#[test]
fn test_v2_3a2_01_atomic_predefined_macros_and_stdatomic() {
    // TEST-V2-3A2-01: RC1 — __ATOMIC_* memory order macros (0..=5) and
    // __GCC_ATOMIC_*_LOCK_FREE macros across all 4 targets + <stdatomic.h>.
    let targets = [
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "aarch64-apple-darwin",
        "wasm32-unknown-unknown",
    ];
    let probe = "\
__ATOMIC_RELAXED __ATOMIC_CONSUME __ATOMIC_ACQUIRE __ATOMIC_RELEASE __ATOMIC_ACQ_REL __ATOMIC_SEQ_CST \
__GCC_ATOMIC_BOOL_LOCK_FREE __GCC_ATOMIC_CHAR_LOCK_FREE __GCC_ATOMIC_CHAR16_T_LOCK_FREE \
__GCC_ATOMIC_CHAR32_T_LOCK_FREE __GCC_ATOMIC_WCHAR_T_LOCK_FREE __GCC_ATOMIC_SHORT_LOCK_FREE \
__GCC_ATOMIC_INT_LOCK_FREE __GCC_ATOMIC_LONG_LOCK_FREE __GCC_ATOMIC_LLONG_LOCK_FREE \
__GCC_ATOMIC_POINTER_LOCK_FREE";
    let expected = "0 1 2 3 4 5 2 2 2 2 2 2 2 2 2 2";
    for triple in targets {
        for std in [CStandard::C11, CStandard::Gnu11] {
            let out = pp_mem(probe, &[], &cfg(triple, std));
            assert!(
                !out.diagnostics.has_errors(),
                "preproc errors on {triple} {std:?}: {:#?}",
                out.diagnostics.items()
            );
            assert_eq!(
                joined(&out.tokens),
                expected,
                "unexpected atomic predefined macros on {triple} {std:?}"
            );
        }
    }

    // Verify real host <stdatomic.h> enum memory_order compiles cleanly through sema.
    let target = TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap();
    let mut pp_cfg = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    pp_cfg.system_include_dirs = default_sysroot_include_dirs(&target, None);
    let src =
        "#include <stdatomic.h>\nmemory_order mo_check(void) { return memory_order_acq_rel; }\n";
    let pp = preprocess("stdatomic_check.c", src, &pp_cfg, &FsHeaderProvider);
    assert!(
        !pp.diagnostics.has_errors(),
        "stdatomic.h preproc errors: {:#?}",
        pp.diagnostics.items()
    );
    let parsed = utiny_frontend_c::c_v2::parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        target,
        CStandard::Gnu11,
    );
    assert!(
        !parsed.diagnostics.has_errors(),
        "stdatomic.h parse errors: {:#?}",
        parsed.diagnostics.items()
    );
    let mut sema_cfg = utiny_frontend_c::c_v2::CSemaConfig::new(target, CStandard::Gnu11);
    sema_cfg.pragma_packs = pp.pragma_packs;
    sema_cfg.macro_origins = utiny_frontend_c::c_v2::extract_macro_origins(&pp.tokens);
    let checked = utiny_frontend_c::c_v2::check_parsed(&parsed, &sema_cfg);
    assert!(
        !checked.diagnostics.has_errors(),
        "stdatomic.h sema errors: {:#?}",
        checked.diagnostics.items()
    );
}

#[test]
fn test_v2_3a4_09_optimize_macro_preproc() {
    let src = r#"
#ifdef __OPTIMIZE__
OPT=__OPTIMIZE__
#else
NO_OPT
#endif
"#;
    let c0 = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    let out0 = pp_mem(src, &[], &c0);
    assert!(
        !out0.diagnostics.has_errors(),
        "{:?}",
        out0.diagnostics.items()
    );
    assert_eq!(texts(&out0.tokens), vec!["NO_OPT"]);

    let mut c2 = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    c2.opt_level = 2;
    let out2 = pp_mem(src, &[], &c2);
    assert!(
        !out2.diagnostics.has_errors(),
        "{:?}",
        out2.diagnostics.items()
    );
    assert_eq!(texts(&out2.tokens), vec!["OPT", "=", "1"]);

    let mut cu = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    cu.opt_level = 2;
    cu.undefs.push("__OPTIMIZE__".to_owned());
    let outu = pp_mem(src, &[], &cu);
    assert!(
        !outu.diagnostics.has_errors(),
        "{:?}",
        outu.diagnostics.items()
    );
    assert_eq!(texts(&outu.tokens), vec!["NO_OPT"]);
}

#[test]
fn test_v2_w5_perf_02_arc_provenance_cow_body_and_hashmap_macro_determinism() {
    use std::sync::Arc;
    use utiny_frontend_c::preproc::{PpLocation, set_expansion_from};

    // 1. Arc<PpLocation> copy-on-write mutation must not alias sibling chains.
    let base = PpLocation {
        file: Arc::from("a.c"),
        line: 1,
        col: 1,
        byte_start: 0,
        byte_end: 1,
        expansion_from: None,
    };
    let origin1 = PpLocation {
        file: Arc::from("h1.h"),
        line: 10,
        col: 1,
        byte_start: 10,
        byte_end: 11,
        expansion_from: None,
    };
    let origin2 = PpLocation {
        file: Arc::from("h2.h"),
        line: 20,
        col: 1,
        byte_start: 20,
        byte_end: 21,
        expansion_from: None,
    };
    let origin3 = PpLocation {
        file: Arc::from("h3.h"),
        line: 30,
        col: 1,
        byte_start: 30,
        byte_end: 31,
        expansion_from: None,
    };
    let mut loc_a = base.clone();
    set_expansion_from(&mut loc_a, &origin1);
    let mut loc_b = loc_a.clone();
    set_expansion_from(&mut loc_a, &origin2);
    set_expansion_from(&mut loc_b, &origin3);
    assert_eq!(
        loc_a
            .expansion_from
            .as_deref()
            .and_then(|n| n.expansion_from.as_deref())
            .map(|n| n.line),
        Some(20)
    );
    assert_eq!(
        loc_b
            .expansion_from
            .as_deref()
            .and_then(|n| n.expansion_from.as_deref())
            .map(|n| n.line),
        Some(30),
        "sibling Arc<PpLocation> chain must remain isolated under Arc::make_mut"
    );

    // 2. HashMap MacroTable + Cow body borrow stay strictly deterministic across repeated runs
    //    (object macros, function macros, variadic __VA_OPT__, and repeated rescans).
    let src = r#"
#define A 1
#define B(x) (x + A)
#define V(fmt, ...) fmt __VA_OPT__(, __VA_ARGS__)
int r1 = B(B(2));
int r2 = V(10);
int r3 = V(10, 20, 30);
"#;
    let c23 = cfg("x86_64-unknown-linux-gnu", CStandard::C23);
    let first = pp_mem(src, &[], &c23);
    let second = pp_mem(src, &[], &c23);
    assert!(!first.diagnostics.has_errors());
    assert_eq!(texts(&first.tokens), texts(&second.tokens));
    assert_eq!(
        first
            .tokens
            .iter()
            .map(|t| (t.loc.file.clone(), t.loc.line, t.loc.byte_start))
            .collect::<Vec<_>>(),
        second
            .tokens
            .iter()
            .map(|t| (t.loc.file.clone(), t.loc.line, t.loc.byte_start))
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_v2_w5_5c_default_sysroot_include_dirs_cross() {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use utiny_frontend_c::preproc::compiler_builtin_include_dir;

    struct TempSysroot(PathBuf);
    impl TempSysroot {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let dir = std::env::temp_dir().join(format!(
                "utiny-pp-sysroot-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp sysroot");
            Self(dir)
        }
    }
    impl Drop for TempSysroot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let full = TempSysroot::new("full");
    let base = full.0.to_string_lossy().replace('\\', "/");
    let base_trimmed = base.trim_end_matches('/');
    for rel in [
        "include",
        "usr/include",
        "usr/include/aarch64-linux-gnu",
        "usr/include/x86_64-linux-gnu",
    ] {
        std::fs::create_dir_all(full.0.join(rel)).expect("create synthetic include dir");
    }

    let no_top_inc = TempSysroot::new("no-inc");
    let no_inc_base = no_top_inc.0.to_string_lossy().replace('\\', "/");
    let no_inc_trimmed = no_inc_base.trim_end_matches('/');
    std::fs::create_dir_all(no_top_inc.0.join("usr/include")).expect("create usr/include");

    let builtin = compiler_builtin_include_dir();
    let with_slash = format!("{base_trimmed}/");

    for (triple, multiarch) in [
        ("aarch64-unknown-linux-gnu", "aarch64-linux-gnu"),
        ("x86_64-unknown-linux-gnu", "x86_64-linux-gnu"),
    ] {
        let target = TargetSpec::from_triple(triple).expect("linux target");
        let dirs = default_sysroot_include_dirs(&target, Some(&with_slash));
        let mut expected = Vec::new();
        if let Some(ref b) = builtin {
            expected.push(b.clone());
            assert_eq!(
                dirs.first(),
                Some(b),
                "builtin must precede sysroot dirs on {triple}"
            );
        }
        expected.push(format!("{base_trimmed}/usr/include/{multiarch}"));
        expected.push(format!("{base_trimmed}/usr/include"));
        expected.push(format!("{base_trimmed}/include"));
        assert_eq!(dirs, expected, "unexpected cross-sysroot dirs for {triple}");

        // Without {base}/include, it must be omitted cleanly.
        let dirs_no_inc = default_sysroot_include_dirs(&target, Some(no_inc_trimmed));
        assert!(
            !dirs_no_inc.contains(&format!("{no_inc_trimmed}/include")),
            "absent {{base}}/include must not be added for {triple}: {dirs_no_inc:?}"
        );
        assert!(
            dirs_no_inc.contains(&format!("{no_inc_trimmed}/usr/include")),
            "usr/include must be present for {triple}: {dirs_no_inc:?}"
        );

        // Host default (None) must include /usr/include and lead with clang builtin when present.
        let host_dirs = default_sysroot_include_dirs(&target, None);
        if let Some(ref b) = builtin {
            assert_eq!(host_dirs.first(), Some(b));
        }
        assert!(
            host_dirs.contains(&"/usr/include".to_owned()),
            "expected /usr/include in host dirs for {triple}: {host_dirs:?}"
        );
    }

    let darwin = TargetSpec::from_triple("aarch64-apple-darwin").expect("darwin target");
    let darwin_cross = default_sysroot_include_dirs(&darwin, Some(&with_slash));
    let mut darwin_expected = Vec::new();
    if let Some(ref b) = builtin {
        darwin_expected.push(b.clone());
        assert_eq!(darwin_cross.first(), Some(b));
    }
    darwin_expected.push(format!("{base_trimmed}/usr/include"));
    assert_eq!(darwin_cross, darwin_expected);
    assert!(!darwin_cross.contains(&format!("{base_trimmed}/include")));

    let darwin_host = default_sysroot_include_dirs(&darwin, None);
    if let Some(ref b) = builtin {
        assert_eq!(darwin_host.first(), Some(b));
    }
    assert!(darwin_host.contains(&"/usr/include".to_owned()));

    let wasm = TargetSpec::from_triple("wasm32-unknown-unknown").expect("wasm32 target");
    assert!(
        default_sysroot_include_dirs(&wasm, Some(&with_slash)).is_empty(),
        "wasm32 must omit host and sysroot system dirs"
    );
    assert!(
        default_sysroot_include_dirs(&wasm, None).is_empty(),
        "wasm32 must omit host system dirs when sysroot is None"
    );
}

#[test]
fn test_v2_w5_p2_preproc_if_eval_and_helpers() {
    use utiny_frontend_c::preproc::if_eval::{PpVal, parse_pp_char, parse_pp_int};
    use utiny_frontend_c::preproc::{
        CachedHeaderProvider, HeaderProvider, normalize_path, parent_dir,
    };

    // CachedHeaderProvider read_header + read_lexed_header cache hit/miss.
    let mut hmap = BTreeMap::new();
    hmap.insert("inc/sub.h".to_owned(), "#define SUB_VAL 42\n".to_owned());
    let cached = CachedHeaderProvider::new(MemoryHeaderProvider::new(hmap));
    assert_eq!(
        cached.read_header("inc/./sub.h").as_deref(),
        Some("#define SUB_VAL 42\n")
    );
    assert!(cached.read_header("inc/missing.h").is_none());
    let first_lex = cached.read_lexed_header("inc/sub.h").expect("first load");
    let second_lex = cached.read_lexed_header("inc/./sub.h").expect("cache hit");
    assert!(std::sync::Arc::ptr_eq(&first_lex, &second_lex));
    assert!(cached.read_lexed_header("inc/absent.h").is_none());

    // Path normalization & parent_dir edge cases.
    assert_eq!(normalize_path("a/b/../c"), "a/c");
    assert_eq!(normalize_path("../a/../../b"), "../../b");
    assert_eq!(normalize_path("/../a/./b/"), "/a/b");
    assert_eq!(parent_dir("/top"), "/");
    assert_eq!(parent_dir("a/b/c.h"), "a/b");
    assert_eq!(parent_dir("bare.h"), "");

    // Direct PpVal / parse_pp_int / parse_pp_char edge cases.
    assert_eq!(
        PpVal::unsigned(7),
        PpVal {
            bits: 7,
            signed: false
        }
    );
    assert_eq!(parse_pp_int("0x1fULL"), PpVal::unsigned(0x1f));
    assert_eq!(parse_pp_int("0b1010"), PpVal::signed(10));
    assert_eq!(parse_pp_int("077"), PpVal::signed(63));
    assert_eq!(parse_pp_int("12g"), PpVal::signed(12));
    assert_eq!(parse_pp_int("0'1'0"), PpVal::signed(8));
    assert_eq!(parse_pp_char("''", false), PpVal::signed(0));
    assert_eq!(parse_pp_char("L'A'", false), PpVal::signed(65));
    assert_eq!(parse_pp_char("u8'B'", false), PpVal::signed(66));
    assert_eq!(parse_pp_char("u'C'", false), PpVal::signed(67));
    assert_eq!(parse_pp_char("U'D'", false), PpVal::signed(68));
    assert_eq!(parse_pp_char("'\\a'", false), PpVal::signed(0x07));
    assert_eq!(parse_pp_char("'\\b'", false), PpVal::signed(0x08));
    assert_eq!(parse_pp_char("'\\f'", false), PpVal::signed(0x0c));
    assert_eq!(parse_pp_char("'\\n'", false), PpVal::signed(0x0a));
    assert_eq!(parse_pp_char("'\\r'", false), PpVal::signed(0x0d));
    assert_eq!(parse_pp_char("'\\t'", false), PpVal::signed(0x09));
    assert_eq!(parse_pp_char("'\\v'", false), PpVal::signed(0x0b));
    assert_eq!(parse_pp_char("'\\\\'", false), PpVal::signed(b'\\' as i64));
    assert_eq!(parse_pp_char("'\\''", false), PpVal::signed(b'\'' as i64));
    assert_eq!(parse_pp_char("'\\\"'", false), PpVal::signed(b'"' as i64));
    assert_eq!(parse_pp_char("'\\?'", false), PpVal::signed(b'?' as i64));
    assert_eq!(parse_pp_char("'\\0'", false), PpVal::signed(0));
    assert_eq!(parse_pp_char("'\\x41'", false), PpVal::signed(0x41));
    assert_eq!(parse_pp_char("'\\u0042'", false), PpVal::signed(0x42));
    assert_eq!(parse_pp_char("'\\U00000043'", false), PpVal::signed(0x43));
    assert_eq!(parse_pp_char("'\\q'", false), PpVal::signed(b'q' as i64));
    assert_eq!(parse_pp_char("'\\'", false), PpVal::signed(0));
    assert_eq!(parse_pp_char("'\\xff'", false), PpVal::signed(-1));
    assert_eq!(parse_pp_char("'\\xff'", true), PpVal::signed(255));

    // Arithmetic, shifts, unsigned/signed promotion, bitwise, unary, comma, ternary,
    // __has_c_attribute, __has_feature, __has_include (angle, macro quote/angle, nested parens),
    // and C23 keyword checks via __is_identifier.
    let mut c23_cfg = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu23);
    c23_cfg.include_dirs = vec!["inc".to_owned()];
    let headers = [("inc/a.h", "int a;\n"), ("inc/sub/b.h", "int b;\n")];
    let ok_src = r#"
#define HDR_Q "a.h"
#define HDR_A <sub/b.h>
#define ONE 1
#define EXP_DEF defined(ONE)
#if (1, 2) == 2 && (+5 == 5) && (-(-3) == 3) && (~0 == -1) && (!0 == 1)
OK_UNARY_COMMA
#endif
#if (1U < 2U) && (2U <= 2U) && (3U > 2U) && (2U >= 2U) && ((-1U) > 1)
OK_UNSIGNED_REL
#endif
#if (-8 >> 1) == -4 && (16U >> 2) == 4 && (6U * 7U) == 42U
OK_SHIFT_MUL
#endif
#if (10U / 3U) == 3U && (10U % 3U) == 1U && (-7 % 3) == -1 && (7 / -2) == -3
OK_DIV_MOD
#endif
#if ((3 & 6) == 2) && ((3 | 4) == 7) && ((3 ^ 5) == 6)
OK_BITWISE
#endif
#if (0 ? 1 : 2 ? 3 : 4) == 3
OK_TERNARY_CHAIN
#endif
#if 1 && EXP_DEF
OK_EXPANDED_DEF
#endif
#if __has_c_attribute(deprecated) == 202311 && __has_c_attribute(no_such_attr) == 0
OK_C_ATTR
#endif
#if __has_feature(c_atomic) && !__has_feature(no_such_feature)
OK_FEATURE
#endif
#if __has_builtin((__builtin_clz)) && !__has_builtin
OK_BUILTIN_NESTED
#endif
#if __has_include(<a.h>) && __has_include(<sub/b.h>) && __has_include(HDR_Q) && __has_include(HDR_A)
OK_HAS_INCLUDE_FORMS
#endif
#if !__is_identifier(nullptr) && !__is_identifier(constexpr) && __is_identifier(user_sym)
OK_C23_IDENT
#endif
#if '\x41' == 65 && '\101' == 65 && '\0' == 0 && L'A' == 65 && u'B' == 66 && U'C' == 67 && u8'D' == 68
OK_CHAR_VARIANTS
#endif
#if 0x10 == 16 && 010 == 8 && 0b1100 == 12 && 0x2A == 42
OK_RADIX_VARIANTS
#endif
"#;
    let out = pp_mem(ok_src, &headers, &c23_cfg);
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected preproc errors: {:?}",
        out.diagnostics.items()
    );
    assert_eq!(
        texts(&out.tokens),
        vec![
            "OK_UNARY_COMMA",
            "OK_UNSIGNED_REL",
            "OK_SHIFT_MUL",
            "OK_DIV_MOD",
            "OK_BITWISE",
            "OK_TERNARY_CHAIN",
            "OK_EXPANDED_DEF",
            "OK_C_ATTR",
            "OK_FEATURE",
            "OK_BUILTIN_NESTED",
            "OK_HAS_INCLUDE_FORMS",
            "OK_C23_IDENT",
            "OK_CHAR_VARIANTS",
            "OK_RADIX_VARIANTS",
        ]
    );

    // Truncated `defined(` and non-ident `defined 123` currently evaluate to false.
    for falsy in [
        "#if defined(\nBAD\n#else\nOK\n#endif\n",
        "#if defined 123\nBAD\n#else\nOK\n#endif\n",
    ] {
        let res = pp_mem(falsy, &[], &c23_cfg);
        assert_eq!(texts(&res.tokens), vec!["OK"], "for {falsy:?}");
    }

    // Malformed #if expressions & arithmetic errors must all emit diagnostics.
    let bad_cases = [
        "#if\n#endif\n",
        "#define EMPTY\n#if EMPTY\n#endif\n",
        "#if 1 2\n#endif\n",
        "#if defined\n#endif\n",
        "#if defined(FOO\n#endif\n",
        "#if 1 ? 2\n#endif\n",
        "#if 1 / 0\n#endif\n",
        "#if 1 % 0\n#endif\n",
        "#if 1 +\n#endif\n",
        "#if (1 + 2\n#endif\n",
        "#if 1e5\n#endif\n",
        "#if 0x1.0p2\n#endif\n",
        "#if \"str\"\n#endif\n",
        "#if __has_include()\n#endif\n",
        "#define HDR_BAD 123\n#if __has_include(HDR_BAD)\n#endif\n",
    ];
    for src in bad_cases {
        let bad = pp_mem(src, &[], &c23_cfg);
        assert!(
            bad.diagnostics.has_errors(),
            "expected E-C-PREPROC diagnostic for malformed #if: {src:?}"
        );
    }
}

#[test]
fn test_v2_w6_6c_01_interner_and_cow_hide_set() {
    use std::sync::Arc;

    let src =
        "static inline int foo(int my_custom_var) { return my_custom_var + my_custom_var; }\n";
    let c = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    let out1 = pp_mem(src, &[], &c);
    let out2 = pp_mem(src, &[], &c);
    assert!(!out1.diagnostics.has_errors());
    assert!(!out2.diagnostics.has_errors());

    // Exact spelling and repeated-run determinism.
    assert_eq!(texts(&out1.tokens), texts(&out2.tokens));

    // Repeated common keywords, punctuators, and custom identifiers share the same Arc<str> allocation.
    let ints: Vec<&PpToken> = out1
        .tokens
        .iter()
        .filter(|t| t.kind == PpTokenKind::Ident && t.text.as_ref() == "int")
        .collect();
    assert_eq!(ints.len(), 2);
    assert!(Arc::ptr_eq(&ints[0].text, &ints[1].text));

    let customs: Vec<&PpToken> = out1
        .tokens
        .iter()
        .filter(|t| t.kind == PpTokenKind::Ident && t.text.as_ref() == "my_custom_var")
        .collect();
    assert_eq!(customs.len(), 3);
    assert!(Arc::ptr_eq(&customs[0].text, &customs[1].text));
    assert!(Arc::ptr_eq(&customs[1].text, &customs[2].text));

    let int_across_runs = out2
        .tokens
        .iter()
        .find(|t| t.kind == PpTokenKind::Ident && t.text.as_ref() == "int")
        .expect("int token");
    assert!(Arc::ptr_eq(&ints[0].text, &int_across_runs.text));

    // CoW hide_set isolates sibling tokens from the same macro body and stays empty on normal tokens.
    let plain_tok = &out1.tokens[0];
    assert!(plain_tok.hide_set.is_none());

    let mut sib_a = plain_tok.clone();
    sib_a.add_hide(Arc::from("M1"));
    let mut sib_b = sib_a.clone();
    assert!(sib_a.has_hide("M1"));
    assert!(sib_b.has_hide("M1"));
    assert!(Arc::ptr_eq(
        sib_a.hide_set.as_ref().expect("hide_set"),
        sib_b.hide_set.as_ref().expect("hide_set")
    ));

    sib_a.add_hide(Arc::from("M2"));
    assert!(sib_a.has_hide("M2"));
    assert!(
        !sib_b.has_hide("M2"),
        "mutating sibling hide_set must CoW-clone and never mutate sib_b"
    );
    sib_b.union_hide(&[Arc::from("M3"), Arc::from("M1")]);
    assert!(sib_b.has_hide("M3"));
    assert!(!sib_a.has_hide("M3"));

    // Nested macro self-recursion still terminates properly with CoW hide_set.
    let rec_src = r#"
#define A (1 + B)
#define B (2 + A)
A
#define SELF(x) SELF(x) + 1
SELF(9)
"#;
    let rec = pp_mem(rec_src, &[], &c);
    assert!(!rec.diagnostics.has_errors());
    assert_eq!(joined(&rec.tokens), "(1 + (2 + A))SELF(9) + 1");
}

#[test]
fn test_v2_w6_6c_02_pragma_index_after_prior_flush_and_empty_depth() {
    // P1-1: tokens flushed BEFORE `#define FOO 3` make `base_len > 0` for the next chunk.
    // `_Pragma` token indices must land strictly before `struct B` / `struct C` / `struct E`
    // / `struct G` rather than being shifted by `+base_len` past `tokens.len()`.
    let src = r#"
int prior_tokens = 1; int x = 2;
#define FOO 3
struct A { char a; int b; };
_Pragma("pack(push, 1)")
struct B { char a; int b; };
_Pragma("pack(pop)")
struct C { char a; int b; };
#define APPLY(a, b) a b
APPLY(struct D { char a; };, _Pragma("pack(push, 2)"))
struct E { char a; int b; };
_Pragma("pack(pop)")
struct F { char a; int b; };
#define PACK_PUSH_4 _Pragma("pack(push, 4)")
PACK_PUSH_4
struct G { char a; int b; };
_Pragma("pack(pop)")
struct H { char a; int b; };
"#;
    let c = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    let out = pp_mem(src, &[], &c);
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    let toks = texts(&out.tokens);
    let pos_struct = |name: &str| {
        toks.iter()
            .position(|t| *t == name)
            .unwrap_or_else(|| panic!("missing struct {name}"))
            - 1
    };
    let pos_b = pos_struct("B");
    let pos_c = pos_struct("C");
    let pos_e = pos_struct("E");
    let pos_f = pos_struct("F");
    let pos_g = pos_struct("G");
    let pos_h = pos_struct("H");
    assert_eq!(out.pragma_packs.len(), 6);
    assert_eq!(out.pragma_packs[0].action, PackAction::Push(None, Some(1)));
    assert_eq!(
        out.pragma_packs[0].token_index,
        pos_b,
        "_Pragma(pack(push, 1)) after prior flush must sit at struct B (got {}, expected {pos_b}, len={})",
        out.pragma_packs[0].token_index,
        out.tokens.len()
    );
    assert_eq!(out.pragma_packs[1].action, PackAction::Pop(None));
    assert_eq!(
        out.pragma_packs[1].token_index,
        pos_c,
        "_Pragma(pack(pop)) after prior flush must sit at struct C (got {}, expected {pos_c}, len={})",
        out.pragma_packs[1].token_index,
        out.tokens.len()
    );
    assert_eq!(out.pragma_packs[2].action, PackAction::Push(None, Some(2)));
    assert_eq!(
        out.pragma_packs[2].token_index,
        pos_e,
        "_Pragma(pack(push, 2)) inside macro arg after prior flush must sit at struct E (got {}, expected {pos_e}, len={})",
        out.pragma_packs[2].token_index,
        out.tokens.len()
    );
    assert_eq!(out.pragma_packs[3].action, PackAction::Pop(None));
    assert_eq!(out.pragma_packs[3].token_index, pos_f);
    assert_eq!(out.pragma_packs[4].action, PackAction::Push(None, Some(4)));
    assert_eq!(out.pragma_packs[4].token_index, pos_g);
    assert_eq!(out.pragma_packs[5].action, PackAction::Pop(None));
    assert_eq!(out.pragma_packs[5].token_index, pos_h);

    // P2-4 (end-to-end): mutating tokens originating from a single-token object macro
    // sharing MacroTable's `single_hide` Arc must not pollute subsequent expansions.
    let cow_src = r#"
#define SH_A SH_B
#define SH_B SH_C
#define SH_C 42
int v1 = SH_A;
int v2 = SH_A;
"#;
    let cow = pp_mem(cow_src, &[], &c);
    assert!(!cow.diagnostics.has_errors());
    assert_eq!(
        texts(&cow.tokens),
        vec!["int", "v1", "=", "42", ";", "int", "v2", "=", "42", ";"]
    );

    // P2-1: empty-body object macro at MAX_EXPAND_DEPTH (256) must emit depth-limit diagnostic.
    let mut depth_src = String::from("#define W(x) x\n#define EMPTY\n");
    for _ in 0..256 {
        depth_src.push_str("W(");
    }
    depth_src.push_str("EMPTY");
    for _ in 0..256 {
        depth_src.push(')');
    }
    depth_src.push('\n');
    let depth_out = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || pp_mem(&depth_src, &[], &c))
        .expect("spawn depth test thread")
        .join()
        .expect("join depth test thread");
    assert!(
        depth_out.diagnostics.has_errors()
            && depth_out
                .diagnostics
                .items()
                .iter()
                .any(|d| d.message.contains("depth limit") && d.message.contains("EMPTY")),
        "expected macro expansion depth limit diagnostic for EMPTY at depth 256, got: {:?}",
        depth_out.diagnostics.items()
    );
}

#[test]
fn test_v2_w6_arm64_02_no_false_arm_neon_predefined_macro() {
    let c = cfg("aarch64-unknown-linux-gnu", CStandard::Gnu11);
    let src = r#"
#if defined(__ARM_NEON) || defined(__ARM_NEON__)
HAS_NEON
#else
NO_NEON
#endif
"#;
    let out = pp_mem(src, &[], &c);
    assert!(!out.diagnostics.has_errors());
    assert_eq!(texts(&out.tokens), vec!["NO_NEON"]);
}

#[test]
fn test_v2_w10_10c_no_false_x86_sse_predefined_macros() {
    let c = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    let src = r#"
#if defined(__SSE__) || defined(__SSE2__) || defined(__MMX__)
HAS_X86_SIMD
#else
NO_X86_SIMD
#endif
"#;
    let out = pp_mem(src, &[], &c);
    assert!(!out.diagnostics.has_errors());
    assert_eq!(texts(&out.tokens), vec!["NO_X86_SIMD"]);
}

#[test]
fn test_v2_w8_perf_01_preproc_fast_path_and_include_cache_parity() {
    use std::mem::size_of;
    use utiny_frontend_c::preproc::{PpLocation, PpToken};

    assert_eq!(
        size_of::<PpLocation>(),
        40,
        "PpLocation must shrink to 40B, got {}",
        size_of::<PpLocation>()
    );
    assert!(
        size_of::<PpToken>() <= 72,
        "PpToken must shrink to <= 72B, got {}",
        size_of::<PpToken>()
    );

    let mut c = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);
    c.include_dirs = vec!["inc1".to_owned(), "inc2".to_owned()];

    let files = [
        (
            "inc1/dup.h",
            "int from_inc1(void);\n#include_next \"dup.h\"\n",
        ),
        ("inc2/dup.h", "int from_inc2(void);\n"),
        ("inc1/rep.h", "#define REP_VAL 42\nint rep_decl(void);\n"),
    ];

    // Macro-free chunk, mixed non-macro prefix + macro suffix, function-like macro spanning #if,
    // _Pragma(...), dynamic __LINE__/__FILE__, repeated #include, and #include_next.
    let src = r#"
int plain_a = 1; int plain_b = 2;
#define ADD(a, b) ((a) + (b))
#define M_TAIL 99
int prefix_plain = 3; int suffix_mac = M_TAIL;
int spanned = ADD(
#if 1
10,
#else
20,
#endif
30);
_Pragma("pack(push, 1)")
int dyn_line = __LINE__;
const char *dyn_file = __FILE__;
#include "rep.h"
#include "rep.h"
int rep_use = REP_VAL;
#include "dup.h"
"#;
    let out = pp_mem(src, &files, &c);
    assert!(
        !out.diagnostics.has_errors(),
        "unexpected errors: {:?}",
        out.diagnostics.items()
    );
    let ts = texts(&out.tokens);
    assert!(ts.starts_with(&[
        "int", "plain_a", "=", "1", ";", "int", "plain_b", "=", "2", ";"
    ]));
    assert!(ts.windows(4).any(|w| w == ["suffix_mac", "=", "99", ";"]));
    assert!(
        ts.windows(9)
            .any(|w| w == ["(", "(", "10", ")", "+", "(", "30", ")", ")"])
    );
    assert_eq!(out.pragma_packs.len(), 1);
    assert!(ts.windows(4).any(|w| w == ["dyn_line", "=", "14", ";"]));
    assert!(ts.windows(3).any(|w| w == ["dyn_file", "=", "\"main.c\""]));
    assert_eq!(
        ts.iter().filter(|s| **s == "rep_decl").count(),
        2,
        "repeated unguarded #include must emit twice"
    );
    assert!(ts.contains(&"from_inc1"));
    assert!(ts.contains(&"from_inc2"));
    assert!(ts.windows(4).any(|w| w == ["rep_use", "=", "42", ";"]));

    // Nested inactive #if 0 with unterminated outer #if must report E-C-PREPROC cleanly.
    let unterm_src = "#if 0\n#if 1\nint dead;\n#endif\n";
    let unterm = pp_mem(unterm_src, &[], &c);
    assert!(unterm.diagnostics.has_errors());
    assert!(
        unterm
            .diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-C-PREPROC" && d.message.contains("unterminated")),
        "expected unterminated #if error, got: {:?}",
        unterm.diagnostics.items()
    );
}

#[test]
fn test_v2_w8_8b_fix_fast_path_paren_depth_across_directives() {
    let c = cfg("x86_64-unknown-linux-gnu", CStandard::Gnu11);

    // Case A (`first_exp == slice.len()`): opening `(` precedes `#if`, macro name starts next chunk.
    let src_a = r#"
#define M(x) ((x) + 1)
#define AFTER(v) ((v) * 2)
int y = f(
#if 1
M
#endif
(1));
int z = AFTER(3);
#undef AFTER
#define AFTER(v) ((v) + 100)
int w = AFTER(3);
"#;
    let out_a = pp_mem(src_a, &[], &c);
    assert!(
        !out_a.diagnostics.has_errors(),
        "Case A unexpected errors: {:?}",
        out_a.diagnostics.items()
    );
    let ts_a = texts(&out_a.tokens);
    assert!(
        !ts_a.contains(&"M"),
        "Case A must expand M(1) instead of leaving raw M: {ts_a:?}"
    );
    assert!(
        ts_a.windows(12)
            .any(|w| { w == ["f", "(", "(", "(", "1", ")", "+", "1", ")", ")", ";", "int",] }),
        "Case A expected f(((1) + 1));, got: {ts_a:?}"
    );
    assert!(
        ts_a.windows(10)
            .any(|w| w == ["z", "=", "(", "(", "3", ")", "*", "2", ")", ";"]),
        "Case A AFTER(3) must flush before #undef (paren_depth must return to 0): {ts_a:?}"
    );
    assert!(
        ts_a.windows(10)
            .any(|w| w == ["w", "=", "(", "(", "3", ")", "+", "100", ")", ";"]),
        "Case A redefined AFTER(3) failed: {ts_a:?}"
    );

    // Case B (`0 < first_exp < slice.len()`): opening `(` and macro name share a chunk before `#if`.
    let src_b = r#"
#define M(x) ((x) + 1)
#define AFTER(v) ((v) * 2)
int y = f(M
#if 1
(1)
#endif
);
int z = AFTER(4);
#undef AFTER
#define AFTER(v) ((v) + 100)
int w = AFTER(4);
"#;
    let out_b = pp_mem(src_b, &[], &c);
    assert!(
        !out_b.diagnostics.has_errors(),
        "Case B unexpected errors: {:?}",
        out_b.diagnostics.items()
    );
    let ts_b = texts(&out_b.tokens);
    assert!(
        !ts_b.contains(&"M"),
        "Case B must expand M(1) instead of leaving raw M: {ts_b:?}"
    );
    assert!(
        ts_b.windows(12)
            .any(|w| { w == ["f", "(", "(", "(", "1", ")", "+", "1", ")", ")", ";", "int",] }),
        "Case B expected f(((1) + 1));, got: {ts_b:?}"
    );
    assert!(
        ts_b.windows(10)
            .any(|w| w == ["z", "=", "(", "(", "4", ")", "*", "2", ")", ";"]),
        "Case B AFTER(4) must flush before #undef (paren_depth must return to 0): {ts_b:?}"
    );
    assert!(
        ts_b.windows(10)
            .any(|w| w == ["w", "=", "(", "(", "4", ")", "+", "100", ")", ";"]),
        "Case B redefined AFTER(4) failed: {ts_b:?}"
    );

    // Unbalanced `(` before EOF with no macro must not panic or corrupt output.
    let unbal = pp_mem("int a = f(\n#if 1\n1\n#endif\n", &[], &c);
    assert!(!unbal.diagnostics.has_errors());
    assert_eq!(texts(&unbal.tokens), vec!["int", "a", "=", "f", "(", "1"]);
}
