//! W4-D 成员级 `packed`（GNU 扩展，内核写作 `compat_sigset_t sa_mask __packed;`，
//! include/linux/compat.h:151）布局语义红绿用例。
//!
//! 裁判方式与 K-31a 相同：每个用例先过 `clang -std=gnu11` 语法门槛，布局常量的
//! 期望值由 clang 在本机编译并运行探针实测（sizeof/offsetof/对齐/指针差），
//! 再要求 utiny 折叠值与 VM 运行期取值和 clang 输出逐行一致。
//!
//! 覆盖：`packed` / `__packed__` / 内核宏 `__packed` 三种拼写；声明器前与声明器后
//! 两个属性位；成员级 packed 改变后续成员偏移；成员为结构体类型；与记录级 packed
//! 叠加；与成员级 aligned 叠加（不同成员与同一成员）；union 成员；编译期
//! `_Static_assert`；不加 packed 的对照例；位域成员维持显式拒绝。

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
            "w4d-{tag}-{}",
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
    assert!(clang_available(), "clang referee required for W4-D tests");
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

/// 编译期形态：clang 验证为真的 `_Static_assert` 集合，utiny 必须同样折叠通过。
fn assert_static_asserts_match_clang(tag: &str, asserts_src: &str) {
    assert!(
        clang_accepts(asserts_src),
        "{tag}: snippet must be valid C for clang first"
    );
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

/// 三种拼写：`packed`、`__packed__`、内核宏 `__packed`（clang 实测 size 6、
/// 偏移 1/5、对齐 1）。
#[test]
fn member_packed_three_spellings_match_clang() {
    let body = "\
#define __packed __attribute__((__packed__))\n\
struct A1 { char c; int x __attribute__((packed)); char d; };\n\
struct A2 { char c; int x __attribute__((__packed__)); char d; };\n\
struct A3 { char c; int x __packed; char d; };\n\
int main(void) {\n\
  printf(\"%d\\n\", (int)sizeof(struct A1));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct A1, x));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct A1, d));\n\
  printf(\"%d\\n\", (int)_Alignof(struct A1));\n\
  printf(\"%d\\n\", (int)sizeof(struct A2));\n\
  printf(\"%d\\n\", (int)sizeof(struct A3));\n\
  return 0;\n\
}\n";
    assert_layout_parity("member-packed-spellings", body);
}

/// 属性写在成员声明器之前（`int __attribute__((packed)) x;`）。
#[test]
fn member_packed_before_declarator_matches_clang() {
    let body = "\
struct A4 { char c; int __attribute__((packed)) x; char d; };\n\
int main(void) {\n\
  printf(\"%d\\n\", (int)sizeof(struct A4));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct A4, x));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct A4, d));\n\
  return 0;\n\
}\n";
    assert_layout_parity("member-packed-before", body);
}

/// 成员级 packed 使后续成员偏移改变；对照例（不加 packed）布局与 clang 一致。
#[test]
fn member_packed_shifts_following_member_and_control() {
    let body = "\
struct B { char c; int x __attribute__((packed)); int y; };\n\
struct F { char c; int x; char d; };\n\
int main(void) {\n\
  printf(\"%d\\n\", (int)sizeof(struct B));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct B, y));\n\
  printf(\"%d\\n\", (int)_Alignof(struct B));\n\
  printf(\"%d\\n\", (int)sizeof(struct F));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct F, d));\n\
  return 0;\n\
}\n";
    assert_layout_parity("member-packed-shift", body);
}

/// VM 运行期地址：成员偏移与数组步长经指针差实测，clang 同程序对照。
#[test]
fn member_packed_runtime_address_offsets_match_clang() {
    let body = "\
struct B { char c; int x __attribute__((packed)); int y; };\n\
int main(void) {\n\
  struct B v;\n\
  struct B arr[2];\n\
  printf(\"%d\\n\", (int)((char *)&v.x - (char *)&v));\n\
  printf(\"%d\\n\", (int)((char *)&v.y - (char *)&v));\n\
  printf(\"%d\\n\", (int)((char *)&arr[1] - (char *)&arr[0]));\n\
  return 0;\n\
}\n";
    assert_layout_parity("member-packed-runtime", body);
}

/// 成员为结构体类型：整体按对齐 1 紧挨前一成员放置。
#[test]
fn member_packed_aggregate_member_matches_clang() {
    let body = "\
struct inner { char a; int b; };\n\
struct outer { char c; struct inner s __attribute__((packed)); char d; };\n\
int main(void) {\n\
  printf(\"%d\\n\", (int)sizeof(struct outer));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct outer, s));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct outer, d));\n\
  printf(\"%d\\n\", (int)_Alignof(struct outer));\n\
  return 0;\n\
}\n";
    assert_layout_parity("member-packed-aggregate", body);
}

/// 与记录级 packed 叠加；含任务卡最小复现例（struct cfg）与结构体大小对照。
#[test]
fn member_packed_with_record_packed_matches_clang() {
    let body = "\
struct big { int a; long b; };\n\
struct cfg { unsigned int x; unsigned int y __attribute__((packed)); };\n\
struct C2 { char c; int x __attribute__((packed)); } __attribute__((packed));\n\
int main(void) {\n\
  printf(\"%d\\n\", (int)sizeof(struct cfg));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct cfg, y));\n\
  printf(\"%d\\n\", (int)sizeof(struct C2));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct C2, x));\n\
  printf(\"%d\\n\", (int)sizeof(struct big));\n\
  return 0;\n\
}\n";
    assert_layout_parity("member-packed-record", body);
}

/// 与成员级 aligned 叠加：不同成员各持其一（struct D）；同一成员
/// `packed, aligned(2)`（struct E，clang 实测对齐取 2）。
#[test]
fn member_packed_with_member_aligned_matches_clang() {
    let body = "\
struct D { char c; char y __attribute__((aligned(8))); int x __attribute__((packed)); };\n\
struct E { char c; int x __attribute__((packed, aligned(2))); };\n\
int main(void) {\n\
  printf(\"%d\\n\", (int)sizeof(struct D));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct D, y));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct D, x));\n\
  printf(\"%d\\n\", (int)_Alignof(struct D));\n\
  printf(\"%d\\n\", (int)sizeof(struct E));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct E, x));\n\
  printf(\"%d\\n\", (int)_Alignof(struct E));\n\
  return 0;\n\
}\n";
    assert_layout_parity("member-packed-aligned", body);
}

/// union 成员级 packed：该成员对齐降 1，union 对齐由未 packed 成员决定。
#[test]
fn union_member_packed_matches_clang() {
    let body = "\
union U { int i; char b[6] __attribute__((packed)); };\n\
struct W { char c; union U u; };\n\
int main(void) {\n\
  printf(\"%d\\n\", (int)sizeof(union U));\n\
  printf(\"%d\\n\", (int)_Alignof(union U));\n\
  printf(\"%d\\n\", (int)sizeof(struct W));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct W, u));\n\
  return 0;\n\
}\n";
    assert_layout_parity("union-member-packed", body);
}

/// 内核 include/linux/compat.h:151 形态：成员名后 `__packed`（宏展开）。
#[test]
fn kernel_compat_sigaction_mask_shape_matches_clang() {
    let body = "\
#define __packed __attribute__((__packed__))\n\
typedef struct { unsigned long sig[2]; } compat_sigset_t;\n\
struct compat_sigaction {\n\
  unsigned int sa_flags;\n\
  compat_sigset_t sa_mask __packed;\n\
};\n\
int main(void) {\n\
  printf(\"%d\\n\", (int)sizeof(struct compat_sigaction));\n\
  printf(\"%d\\n\", (int)__builtin_offsetof(struct compat_sigaction, sa_mask));\n\
  return 0;\n\
}\n";
    assert_layout_parity("compat-sigaction", body);
}

/// 编译期断言形态：clang 验证为真的 `_Static_assert` 集，utiny 必须同样折叠通过。
#[test]
fn member_packed_static_asserts_match_clang() {
    let asserts = "\
#define __packed __attribute__((__packed__))\n\
struct A { char c; int x __attribute__((packed)); char d; };\n\
struct B { char c; int x __attribute__((packed)); int y; };\n\
struct cfg { unsigned int x; unsigned int y __attribute__((packed)); };\n\
struct E { char c; int x __attribute__((packed, aligned(2))); };\n\
union U { int i; char b[6] __attribute__((packed)); };\n\
_Static_assert(sizeof(struct A) == 6 && __builtin_offsetof(struct A, x) == 1, \"a\");\n\
_Static_assert(_Alignof(struct A) == 1, \"align a\");\n\
_Static_assert(sizeof(struct B) == 12 && __builtin_offsetof(struct B, y) == 8, \"b\");\n\
_Static_assert(sizeof(struct cfg) == 8 && __builtin_offsetof(struct cfg, y) == 4, \"cfg\");\n\
_Static_assert(sizeof(struct E) == 6 && __builtin_offsetof(struct E, x) == 2, \"e\");\n\
_Static_assert(sizeof(union U) == 8 && _Alignof(union U) == 4, \"u\");\n";
    assert_static_asserts_match_clang("member-packed-static-asserts", asserts);
}

/// 成员级 packed 在位域成员上维持显式拒绝（位域打包布局未实现，不静默丢弃）。
#[test]
fn member_packed_on_bitfield_still_rejected() {
    let src = "struct BF { int __attribute__((packed)) b : 3; };\nint main(void) { return 0; }\n";
    assert!(clang_accepts(src), "snippet must be clang-valid first");
    match utiny_build(src) {
        Ok(_) => panic!("member-level packed on a bit-field must stay diagnosed"),
        Err(e) => assert!(
            e.contains("E-C11-ATTR-UNSUPPORTED"),
            "expected E-C11-ATTR-UNSUPPORTED, got {e}"
        ),
    }
}
