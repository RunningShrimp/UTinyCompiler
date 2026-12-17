//! K-31a GNU 属性保真（`__packed` / `__aligned` 等）布局语义红绿用例。
//!
//! 规则（编排者确认）：每个用例的 C 片段先由 `clang -std=gnu11` 语法检查（合法
//! C 才算 utiny 缺陷），并且布局常量的期望值由 clang 在本机实测（clang 当裁
//! 判）：先运行 clang 编译出的探针取得 sizeof/offsetof/alignof，再要求 utiny
//! 折叠出相同值（`_Static_assert` 编译期断言 + VM 运行期 printf 比对）。
//!
//! 范围（按代码事实收缩，见 docs：c11-emit 的 LIR 只有标量类型，再生成 C 里
//! 没有用户 record/typedef 声明，因此不再要求向再生成 C 透传属性文本；本卡验
//! 证的是 utiny 自己的布局计算与 clang 对原程序的取值一致）。

use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, path::PathBuf};

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "k31-{tag}-{}",
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn clang_available() -> bool {
    Command::new("clang")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// clang 语法门槛：片段必须是合法 C（GNU 方言），否则不算 utiny 缺陷。
fn clang_accepts(src: &str) -> bool {
    if !clang_available() {
        return true;
    }
    let s = Scratch::new("gate");
    let f = s.0.join("probe.c");
    fs::write(&f, src).expect("write probe");
    Command::new("clang")
        .args(["-std=gnu11", "-fsyntax-only"])
        .arg(&f)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(true)
}

/// clang 裁判：编译并运行探针，返回 stdout（布局常量实测值）。
fn clang_values(src: &str) -> String {
    assert!(clang_available(), "clang referee required for K-31a tests");
    let s = Scratch::new("ref");
    let c = s.0.join("probe.c");
    let b = s.0.join("probe.bin");
    fs::write(&c, src).expect("write referee probe");
    let cc = Command::new("clang")
        .arg(&c)
        .arg("-o")
        .arg(&b)
        .output()
        .expect("run clang");
    assert!(
        cc.status.success(),
        "clang referee failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = Command::new(&b).output().expect("run referee binary");
    String::from_utf8(run.stdout).expect("referee stdout utf-8")
}

fn utiny_build(src: &str) -> Result<String, String> {
    let s = Scratch::new("ut");
    fs::write(s.0.join("main.c"), src).expect("write main.c");
    fs::write(
        s.0.join("project.json"),
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    )
    .expect("write manifest");
    let input = ProjectInput::from_manifest_file(s.0.join("project.json")).expect("load manifest");
    match Session::new().build(&input) {
        Ok(outcome) => {
            let verified = match &outcome.program {
                CompiledProgram::V2(v) => v,
                other => panic!("expected V2 program, got {other:?}"),
            };
            let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM run");
            Ok(String::from_utf8(exec.stdout).expect("stdout utf-8"))
        }
        Err(e) => Err(format!("{e:?}")),
    }
}

/// 端到端：同一段 C，clang 实测的每行输出必须与 utiny VM 输出一致。
fn assert_layout_parity(tag: &str, body: &str) {
    let body = format!("#include <stdio.h>\n{body}");
    assert!(
        clang_accepts(&body),
        "{tag}: snippet must be valid C for clang first"
    );
    let expected = clang_values(&body);
    match utiny_build(&body) {
        Ok(got) => assert_eq!(
            got, expected,
            "{tag}: utiny layout constants diverge from clang"
        ),
        Err(e) => panic!("{tag}: utiny must accept clang-valid C: {e}"),
    }
}

/// 编译期形态：把 clang 实测值写进 `_Static_assert`，utiny 必须能折叠验证通过。
fn assert_static_asserts_match_clang(tag: &str, asserts_src: &str) {
    assert!(
        clang_accepts(asserts_src),
        "{tag}: snippet must be valid C for clang first"
    );
    // clang 端先证明这组断言为真。
    let probe = format!("{asserts_src}\nint main(void) {{ return 0; }}\n");
    let s = Scratch::new("sa");
    let c = s.0.join("probe.c");
    fs::write(&c, &probe).expect("write static-assert probe");
    let cc = Command::new("clang")
        .args(["-std=gnu11", "-fsyntax-only"])
        .arg(&c)
        .output()
        .expect("clang");
    assert!(
        cc.status.success(),
        "{tag}: static asserts must hold under clang: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    if let Err(e) = utiny_build(&probe) {
        panic!("{tag}: utiny must fold the same layout constants as clang: {e}");
    }
}

const PACKED_PREFIX: &str =
    "struct __attribute__((packed)) S { unsigned a; unsigned short b; unsigned char c; };\n";
const UNPACKED: &str = "struct N { unsigned a; unsigned short b; unsigned char c; };\n";

/// 前缀位置 packed（编译器基线曾把 `__attribute__` 当 tag 解析）。
#[test]
fn packed_prefix_struct_matches_clang() {
    let body = format!(
        "{PACKED_PREFIX}int main(void) {{ printf(\"%d\\n\", (int)sizeof(struct S)); return 0; }}\n"
    );
    assert_layout_parity("packed-prefix", &body);
}

/// 对照组：不带 packed 的同一结构体（基线本就应通过）。
#[test]
fn unpacked_control_matches_clang() {
    let body = format!(
        "{UNPACKED}int main(void) {{ printf(\"%d\\n\", (int)sizeof(struct N)); return 0; }}\n"
    );
    assert_layout_parity("unpacked-control", &body);
}

/// 尾随位置 packed（基线 scan_trailing_packed 已支持，回归保护）。
#[test]
fn packed_trailing_struct_matches_clang() {
    let body = "struct P { unsigned a; unsigned short b; unsigned char c; } __attribute__((packed));\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(struct P)); return 0; }\n";
    assert_layout_parity("packed-trailing", body);
}

/// 字段级 aligned(8)：偏移与大小（clang 实测 off=8 size=16）。
#[test]
fn field_aligned8_matches_clang() {
    let body = "struct F8 { char a; int b __attribute__((aligned(8))); };\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(struct F8)); printf(\"%d\\n\", (int)__builtin_offsetof(struct F8, b)); return 0; }\n";
    assert_layout_parity("field-aligned8", body);
}

/// 字段级 aligned 写在类型与名字之间（linux/types.h atomic_t 风格）。
#[test]
fn field_aligned_between_type_and_name_matches_clang() {
    let body = "struct FA { char a; int __attribute__((aligned(8))) b; };\n\
                int main(void) { printf(\"%d\\n\", (int)__builtin_offsetof(struct FA, b)); return 0; }\n";
    assert_layout_parity("field-aligned-mid", body);
}

/// 类型级 aligned(16)：大小与对齐（clang 实测 16/16）。
#[test]
fn record_aligned16_matches_clang() {
    let body = "struct A16 { int a; } __attribute__((aligned(16)));\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(struct A16)); printf(\"%d\\n\", (int)_Alignof(struct A16)); return 0; }\n";
    assert_layout_parity("record-aligned16", body);
}

/// typedef 尾随 aligned 传导进成员布局（clang 实测：sz=8 al=32；T sz=64 off=32）。
#[test]
fn typedef_trailing_aligned_placement_matches_clang() {
    let body = "typedef unsigned long u64a __attribute__((aligned(32)));\n\
                struct T { char c; u64a v; };\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(struct T)); printf(\"%d\\n\", (int)__builtin_offsetof(struct T, v)); return 0; }\n";
    assert_layout_parity("typedef-aligned32", body);
}

/// 内核 include/uapi/linux/types.h:17 原句形态（`__signed__ __int128` + 尾随属性）。
#[test]
fn kernel_types_h_s128_typedef_matches_clang() {
    let body = "typedef __signed__ __int128 __s128 __attribute__((aligned(16)));\n\
                typedef __s128 s128;\n\
                struct S128 { char c; s128 v; };\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(struct S128)); printf(\"%d\\n\", (int)__builtin_offsetof(struct S128, v)); return 0; }\n";
    assert_layout_parity("types-h-s128", body);
}

/// 内核宏展开路径：`#define __aligned(x) __attribute__((aligned(x)))` 后使用。
#[test]
fn kernel_aligned_macro_expansion_matches_clang() {
    let body = "#define __aligned(x) __attribute__((aligned(x)))\n\
                typedef unsigned short __u16m __aligned(8);\n\
                struct M { char c; __u16m v; };\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(struct M)); printf(\"%d\\n\", (int)__builtin_offsetof(struct M, v)); return 0; }\n";
    assert_layout_parity("aligned-macro", body);
}

/// packed union：对齐降为 1 并传导进外层结构体布局。
#[test]
fn packed_union_matches_clang() {
    let body = "union UP { int a; char b[3]; } __attribute__((packed));\n\
                struct W { char c; union UP u; };\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(struct W)); printf(\"%d\\n\", (int)__builtin_offsetof(struct W, u)); return 0; }\n";
    assert_layout_parity("packed-union", body);
}

/// 真实内核结构体（uapi/mtd/nftl-user.h NFTLMediaHeader，`} __attribute__((packed))`）。
#[test]
fn kernel_nftl_media_header_matches_clang() {
    let body = "typedef unsigned short __u16;\ntypedef unsigned int __u32;\n\
                struct NFTLMediaHeader {\n\tchar DataOrgID[6];\n\t__u16 NumEraseUnits;\n\t__u16 FirstPhysicalEUN;\n\t__u32 FormattedSize;\n\tunsigned char UnitSizeFactor;\n\
                } __attribute__((packed));\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(struct NFTLMediaHeader)); printf(\"%d\\n\", (int)__builtin_offsetof(struct NFTLMediaHeader, FormattedSize)); return 0; }\n";
    assert_layout_parity("nftl", body);
}

/// 编译期断言形态：clang 验证为真的 `_Static_assert`，utiny 必须同样接受。
#[test]
fn static_assert_layout_matches_clang() {
    let asserts = format!(
        "{PACKED_PREFIX}{UNPACKED}\
         struct F8 {{ char a; int b __attribute__((aligned(8))); }};\n\
         struct A16 {{ int a; }} __attribute__((aligned(16)));\n\
         typedef unsigned long u64a __attribute__((aligned(32)));\n\
         struct T {{ char c; u64a v; }};\n\
         _Static_assert(sizeof(struct S) == 7, \"packed\");\n\
         _Static_assert(sizeof(struct N) == 8, \"control\");\n\
         _Static_assert(_Alignof(struct S) == 1, \"packed align\");\n\
         _Static_assert(sizeof(struct F8) == 16 && __builtin_offsetof(struct F8, b) == 8, \"field align\");\n\
         _Static_assert(sizeof(struct A16) == 16 && _Alignof(struct A16) == 16, \"record align\");\n\
         _Static_assert(sizeof(struct T) == 64 && __builtin_offsetof(struct T, v) == 32, \"typedef align\");\n"
    );
    assert_static_asserts_match_clang("static-asserts", &asserts);
}

/// 影响类型而本卡不实现的属性必须发明确诊断（不再静默丢弃）。形态用内核
/// compiler_types.h 的 typedef 前缀位（`struct __attribute__((mode(DI))) S`
/// 会被 clang 自身拒绝，不是合法 C，改用 clang 接受的 typedef 形态）。
#[test]
fn unsupported_type_attr_gets_explicit_diagnostic() {
    let src = "typedef int __attribute__((mode(DI))) T;\nint main(void) { return 0; }\n";
    assert!(clang_accepts(src), "mode attr must be clang-valid first");
    match utiny_build(src) {
        Ok(_) => panic!("mode attribute on a type declaration must be diagnosed, not dropped"),
        Err(e) => assert!(
            e.contains("E-C11-ATTR-UNSUPPORTED"),
            "expected E-C11-ATTR-UNSUPPORTED, got {e}"
        ),
    }
}

/// include/uapi/linux/types.h:17 原句单独成行：`__signed__ __int128` 别名 +
/// 尾随 aligned(16) 必须解析、别名可再用。`__signed__` 是内核对 `signed`
/// 的保留字拼写，本分支既已支持；完整的 `__int128` 转换/类型检查归 K-15，
/// 这里只断言接受（无布局常量断言）。
#[test]
fn kernel_s128_typedef_with_trailing_attr_parses() {
    let src = "typedef __signed__ __int128 __s128 __attribute__((aligned(16)));\n\
               typedef __s128 s128;\n\
               int main(void) { return 0; }\n";
    assert!(
        clang_accepts(src),
        "kernel __s128 typedef must be clang-valid first"
    );
    if let Err(e) = utiny_build(src) {
        panic!("kernel __s128 typedef with trailing aligned must parse: {e}");
    }
}

/// packed 枚举（基线已实现尾向形态，回归保护；asm/cpuid/types.h 风格）。
#[test]
fn packed_enum_size_regression() {
    let body = "enum PE { A = 0, B = 1 } __attribute__((packed));\n\
                int main(void) { printf(\"%d\\n\", (int)sizeof(enum PE)); return 0; }\n";
    assert_layout_parity("packed-enum", body);
}
