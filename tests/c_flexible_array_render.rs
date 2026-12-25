//! r18-c52: entry-less C11/object rendering of file-scope structs with a
//! flexible array member (r18-c51 carries the frontend/IR metadata and the
//! tail `StorePtrAt`). The emitted C must keep the flex member and packed
//! alignment from IR metadata, initialize the fixed fields plus the
//! designated tail, and render a struct-base flex pointer as
//! `&<base>.<field>[0]` (byte offset 16 must not be scaled by `sizeof`).
//! LLVM-IR keeps a documented explicit refusal instead of emitting a wrong
//! GEP or silently dropping the tail.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const TRIPLE: &str = "x86_64-unknown-linux-gnu";

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe.parent().and_then(Path::parent).expect("profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        profile_dir.join(bin_name)
    })
}

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, src: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("utiny-c52-flex-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        let p = TempProject(dir);
        p.write("tu.c", src);
        p.write(
            "project.json",
            r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"#,
        );
        p
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.0.join(name), content).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn run_build(p: &TempProject, extra: &[&str], out: &str) -> Output {
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--target",
        "native",
        "--target-triple",
        TRIPLE,
        "--backend",
        "c11-emit",
    ];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--out", out]);
    Command::new(utiny_bin())
        .current_dir(&p.0)
        .args(&args)
        .output()
        .expect("spawn utiny build")
}

fn run_llvm(p: &TempProject, out: &str) -> Output {
    Command::new(utiny_bin())
        .current_dir(&p.0)
        .args([
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            "llvm-ir",
            "--emit",
            "llvm-ir",
            "--out",
            out,
        ])
        .output()
        .expect("spawn utiny llvm build")
}

fn run_clang(cwd: &Path, args: &[&str]) -> Output {
    Command::new("clang")
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn clang")
}

fn symbol_size(obj: &Path, name: &str) -> u64 {
    let out = Command::new("nm")
        .args(["-S", "--defined-only"])
        .arg(obj)
        .output()
        .expect("spawn nm");
    assert!(
        out.status.success(),
        "nm failed on {}: {}",
        obj.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.last() == Some(&name) && fields.len() >= 4 {
            for tok in &fields[1..fields.len() - 1] {
                if tok.len() > 1
                    && let Ok(size) = u64::from_str_radix(tok, 16)
                {
                    return size;
                }
            }
        }
    }
    panic!(
        "symbol {name} missing from nm output for {}: {}",
        obj.display(),
        String::from_utf8_lossy(&out.stdout)
    );
}

fn assert_emitted_c_compiles(p: &TempProject, out: &str) {
    let cc = run_clang(&p.0, &["-std=c11", "-O0", "-c", out, "-o", "gen.o"]);
    assert!(
        cc.status.success(),
        "emitted C must compile with clang: {}",
        combined(&cc)
    );
}

const FONT_TU: &str = r#"
#define __packed __attribute__((packed))
struct F {
    unsigned int extra[4];
    unsigned char data[];
} __packed;
const struct F fontdata_8x8 = { { 0, 0, 3, 0 }, { 1, 2, 3 } };
struct Desc { const unsigned char *data; int x; };
const struct Desc font_vga_8x8 = { .data = fontdata_8x8.data, .x = 2 };
const unsigned char *direct = fontdata_8x8.data;
"#;

const FONT_DRIVER: &str = r#"
struct F {
    unsigned int extra[4];
    unsigned char data[];
} __attribute__((packed));
struct Desc { const unsigned char *data; int x; };
extern const struct F fontdata_8x8;
extern const struct Desc font_vga_8x8;
extern const unsigned char *direct;
int main(void)
{
    const unsigned char *base = (const unsigned char *)&fontdata_8x8;
    if (sizeof(fontdata_8x8) != 16) return 2;
    if (font_vga_8x8.data != base + 16) return 3;
    if (direct != base + 16) return 4;
    if (font_vga_8x8.data[0] != 1 || font_vga_8x8.data[1] != 2
        || font_vga_8x8.data[2] != 3) return 5;
    if (font_vga_8x8.x != 2) return 6;
    return 0;
}
"#;

#[test]
fn font_shape_renders_packed_flex_tail_and_base_plus_16_pointer() {
    let p = TempProject::new("font", FONT_TU);
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11-emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.0.join("gen.c")).expect("read gen.c");
    assert!(
        text.contains("struct F {"),
        "type definition missing: {text}"
    );
    assert!(
        text.contains("uint8_t data[];"),
        "flex member must stay a trailing empty array: {text}"
    );
    assert!(
        text.contains("} __attribute__((packed));"),
        "packed struct must keep its IR alignment: {text}"
    );
    assert!(
        text.contains(".data = { 1, 2, 3 }"),
        "tail bytes must be a designated initializer: {text}"
    );
    assert!(
        text.contains("&fontdata_8x8.data[0]"),
        "struct-base flex pointer must use the member address: {text}"
    );
    assert!(
        !text.contains("&fontdata_8x8[16]"),
        "offset 16 must not be scaled by sizeof(struct): {text}"
    );
    assert_emitted_c_compiles(&p, "gen.c");

    let obj = run_build(&p, &["--emit", "obj", "--safety-checks", "off"], "u.o");
    assert!(
        obj.status.success(),
        "entry-less c11-emit --emit obj must succeed: {}",
        combined(&obj)
    );
    assert_eq!(
        symbol_size(&p.0.join("u.o"), "fontdata_8x8"),
        19,
        "object must carry 16 fixed bytes plus the 3 tail bytes"
    );
    p.write("driver.c", FONT_DRIVER);
    let link = run_clang(&p.0, &["-std=c11", "-O0", "driver.c", "u.o", "-o", "prog"]);
    assert!(
        link.status.success(),
        "driver must link against the utiny object: {}",
        combined(&link)
    );
    let run = Command::new(p.0.join("prog"))
        .current_dir(&p.0)
        .output()
        .expect("run driver");
    assert_eq!(
        run.status.code(),
        Some(0),
        "font pointer must be base+16 and tail bytes readable"
    );
}

const PID_TU: &str = r#"
struct NS { int id; };
static struct NS ns_global = { 5 };
struct U { int nr; struct NS *ns; };
struct P { int x; struct U numbers[]; };
static struct P p = { 1, .numbers = { { .nr = 0, .ns = &ns_global } } };
static struct P q = { .x = 2, .numbers = { [0] = { .nr = 1 }, [2] = { .nr = 2, .ns = &ns_global } } };
"#;

#[test]
fn pid_shape_orders_flex_element_definition_and_renders_nested_tail() {
    let p = TempProject::new("pid", PID_TU);
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11-emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.0.join("gen.c")).expect("read gen.c");
    assert!(
        text.contains("struct NS {"),
        "NS definition missing: {text}"
    );
    let u_pos = text
        .find("struct U {")
        .unwrap_or_else(|| panic!("struct U definition missing: {text}"));
    let p_pos = text
        .find("struct P {")
        .unwrap_or_else(|| panic!("struct P definition missing: {text}"));
    assert!(
        u_pos < p_pos,
        "flexible element struct U must be fully defined before struct P: {text}"
    );
    assert!(
        text.contains(".numbers = { { 0, &ns_global } }"),
        "pid tail must render nested struct with pointer field: {text}"
    );
    assert!(
        text.contains(".numbers = { { 1, 0 }, { 0 }, { 2, &ns_global } }"),
        "designated/zero-filled pid tail must preserve element slots: {text}"
    );
    assert_emitted_c_compiles(&p, "gen.c");
}

const MM_TU: &str = r#"
#define __aligned(x) __attribute__((__aligned__(x)))
struct M {
    int a;
    char flexible_array[] __aligned(__alignof__(unsigned long));
};
struct M m = { .a = 1, .flexible_array = { [0 ... 31] = 0 } };
const char *mp = &m.flexible_array[0];
"#;

#[test]
fn mm_shape_renders_aligned_flex_and_zero_tail() {
    let p = TempProject::new("mm", MM_TU);
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11-emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.0.join("gen.c")).expect("read gen.c");
    assert!(
        text.contains("flexible_array[] __attribute__((aligned(8)));"),
        "flex member must keep aligned(8): {text}"
    );
    assert!(
        text.contains(".flexible_array = { 0, 0, 0, 0, 0, 0, 0, 0"),
        "range-designated tail must expand to zeros: {text}"
    );
    assert!(
        text.contains("&m.flexible_array[0]"),
        "pointer to aligned flex member must use the member form: {text}"
    );
    assert_emitted_c_compiles(&p, "gen.c");
    assert_eq!(
        symbol_size(&p.0.join("gen.o"), "m"),
        40,
        "object must carry 8 fixed bytes plus 32 tail bytes"
    );
}

const PLAIN_TU: &str = "struct S { int a; int b; };\nstruct S s = { 1, 2 };\n";

#[test]
fn plain_struct_regression_keeps_positional_initializer_and_llvm_refusal() {
    let p = TempProject::new("plain", PLAIN_TU);
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "ordinary struct global must keep emitting: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.0.join("gen.c")).expect("read gen.c");
    assert!(text.contains("struct S {"), "struct S missing: {text}");
    assert!(
        text.contains("= { 1, 2 };"),
        "positional initializer missing: {text}"
    );
    assert!(
        !text.contains(".data"),
        "no flex designator expected: {text}"
    );
    assert!(
        !text.contains("__attribute__((packed))"),
        "naturally aligned struct must not be packed: {text}"
    );
    assert_emitted_c_compiles(&p, "gen.c");
    assert_eq!(symbol_size(&p.0.join("gen.o"), "s"), 8);

    let llvm = run_llvm(&p, "gen.ll");
    assert!(
        !llvm.status.success(),
        "llvm-ir must keep refusing struct aggregate initializers"
    );
    let msg = combined(&llvm);
    assert!(
        msg.contains("E-NATIVE-UNSUPPORTED-INST")
            && msg.contains("aggregate initializer over a non-array cell"),
        "struct Agg refusal must stay explicit: {msg}"
    );
}

const WRONG_OFFSET_TU: &str = r#"
#define __packed __attribute__((packed))
struct F { unsigned int extra[4]; unsigned char data[]; } __packed;
static const struct F f = { { 0, 0, 3, 0 } };
const unsigned char *p = &f.data[1];
"#;

#[test]
fn flex_struct_pointer_at_non_member_offset_is_rejected() {
    let p = TempProject::new("wrong-off", WRONG_OFFSET_TU);
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        !out.status.success(),
        "a byte offset not equal to the flexible member offset must be rejected"
    );
    let msg = combined(&out);
    assert!(
        msg.contains("E-NATIVE-UNSUPPORTED-INST")
            && msg.contains("flexible")
            && msg.contains("offset"),
        "expected an explicit flexible-offset diagnostic, got: {msg}"
    );
    assert!(
        !msg.contains("&f[17]") && !p.0.join("gen.c").exists(),
        "must not emit a scaled pointer: {msg}"
    );
}

const LLVM_FLEX_TU: &str = r#"
#define __packed __attribute__((packed))
struct F { unsigned int extra[4]; unsigned char data[]; } __packed;
static const struct F zfont = { { 0, 0, 3, 0 }, { 1, 2, 3 } };
"#;

#[test]
fn llvm_ir_refuses_flex_aggregate_static_initializer() {
    let p = TempProject::new("llvm-flex", LLVM_FLEX_TU);
    let out = run_llvm(&p, "gen.ll");
    assert!(
        !out.status.success(),
        "llvm-ir must not silently drop or mis-lower the flex tail"
    );
    let msg = combined(&out);
    assert!(
        msg.contains("E-NATIVE-UNSUPPORTED-INST") && msg.contains("flexible"),
        "expected the explicit flex-aggregate boundary, got: {msg}"
    );
}

const LLVM_PTR_TU: &str = r#"
#define __packed __attribute__((packed))
struct F { unsigned int extra[4]; unsigned char data[]; } __packed;
static struct F zfont;
const unsigned char *a_ptr = zfont.data;
"#;

#[test]
fn llvm_ir_refuses_struct_base_flex_pointer() {
    let p = TempProject::new("llvm-ptr", LLVM_PTR_TU);
    let out = run_llvm(&p, "gen.ll");
    assert!(
        !out.status.success(),
        "llvm-ir must not emit a struct-scaled GEP for a flex byte pointer"
    );
    let msg = combined(&out);
    assert!(
        msg.contains("E-NATIVE-UNSUPPORTED-INST") && msg.contains("byte-offset pointer"),
        "expected the explicit struct byte-pointer boundary, got: {msg}"
    );
}
