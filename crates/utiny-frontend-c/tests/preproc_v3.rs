//! Industrial C11/C23/GNU11 PP-token stream preprocessor tests (`Task 3A.1`).
//!
//! Covers `TEST-V2-PP-01..07`:
//! - 01: signed/unsigned 64-bit `#if` arithmetic, radices, C23 digit separators, char escapes
//! - 02: true short-circuit `#if` (`&&`, `||`, `?:`, `defined`)
//! - 03: `__has_builtin`, `__has_attribute`, `__has_include`, `__has_include_next`, `#elifdef`/`#elifndef`
//! - 04: macro-expanded `#include`, `#include_next`, `#pragma once`, forced `-include`, closure tracking, depth guard
//! - 05: line splicing `__LINE__`, `#line`, `_Pragma` inside macro, `#pragma pack`/`visibility`, `__COUNTER__`
//! - 06: Prosser hide-set non-recursion, indirect mutual recursion, Kconfig comma rescan, `#`/`##`, GNU named variadic, `, ## __VA_ARGS__`, C23 `__VA_OPT__`, and `expansion_from` provenance on body AND normal arg tokens
//! - 07: `TargetSpec`-driven predefined macros for 4 targets + real host `<stdint.h>`/`<stdio.h>`/`<stdlib.h>` smoke check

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
    tokens.iter().map(|t| t.text.as_str()).collect()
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
            by_line.entry(t.loc.line).or_default().push(t);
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
        .find(|t| t.kind == PpTokenKind::Ident && t.text == "missing_sym")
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
        .find(|t| t.text == "+")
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
