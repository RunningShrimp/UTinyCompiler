//! Wave 11 Track 11C heavy corpora, ARM64 Linux v6.6.70 core TUs, and 5-language polyglot:
//! - `TEST-V2-W11-11C-FLOAT-DIV-ZERO-01`: IEEE 754 `1.0 / 0.0`, `-1.0 / 0.0`, `0.0 / 0.0`
//!   in floating-point global/struct initializers (while keeping float->int non-finite `E-C-INIT`).
//! - `TEST-V2-W11-11C-PCRE2-01`: PCRE2 10.50 (30 real core C TUs) 4-way x86_64/ARM64 differential.
//! - `TEST-V2-W11-11C-QUICKJS-01`: QuickJS 2026-06-04 (5 real C TUs) 4-way x86_64/ARM64 differential.
//! - `TEST-V2-W11-11C-ARM64-LINUX-01`: ARM64 Linux v6.6.70 (18 real `arch/arm64/{lib,mm,kernel}/*.c`
//!   TUs) compiled to `ELF64 EM_AARCH64` with global symbol verification against `clang`.
//! - `TEST-V2-W11-11C-POLYGLOT5-01`: C11 + C++20 + Rust (nightly `rustc_codegen_utiny` plugin)
//!   + Go `c-archive` + Python AOT linked into one native x86_64 binary over `utiny.abi.v1`.
//!
//! Never modifies `/tmp/utiny-corpus/`; all staging and generated headers live inside `TempDir`.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const HOST_TRIPLE: &str = "x86_64-unknown-linux-gnu";
const AARCH64_TRIPLE: &str = "aarch64-unknown-linux-gnu";
const AARCH64_GCC: &str = "aarch64-linux-gnu-gcc";
const AARCH64_SYSROOT: &str = "/usr/aarch64-linux-gnu";
const NIGHTLY_TOOLCHAIN: &str = "+nightly-2026-12-28";

const PCRE2_SOURCES: &[&str] = &[
    "src/pcre2_auto_possess.c",
    "src/pcre2_chartables.c",
    "src/pcre2_chkdint.c",
    "src/pcre2_compile.c",
    "src/pcre2_compile_cgroup.c",
    "src/pcre2_compile_class.c",
    "src/pcre2_config.c",
    "src/pcre2_context.c",
    "src/pcre2_convert.c",
    "src/pcre2_dfa_match.c",
    "src/pcre2_error.c",
    "src/pcre2_extuni.c",
    "src/pcre2_find_bracket.c",
    "src/pcre2_maketables.c",
    "src/pcre2_match.c",
    "src/pcre2_match_data.c",
    "src/pcre2_match_next.c",
    "src/pcre2_newline.c",
    "src/pcre2_ord2utf.c",
    "src/pcre2_pattern_info.c",
    "src/pcre2_script_run.c",
    "src/pcre2_serialize.c",
    "src/pcre2_string_utils.c",
    "src/pcre2_study.c",
    "src/pcre2_substitute.c",
    "src/pcre2_substring.c",
    "src/pcre2_tables.c",
    "src/pcre2_ucd.c",
    "src/pcre2_valid_utf.c",
    "src/pcre2_xclass.c",
];

const PCRE2_CONFIG_H: &str = r#"#define HAVE_INTTYPES_H 1
#define HAVE_STDINT_H 1
#define HAVE_STDLIB_H 1
#define HAVE_STRING_H 1
#define HAVE_MEMMOVE 1
#define HAVE_STRERROR 1
#define HAVE_UNISTD_H 1
#define LINK_SIZE 2
#define HEAP_LIMIT 20000000
#define MATCH_LIMIT 10000000
#define MATCH_LIMIT_DEPTH MATCH_LIMIT
#define NEWLINE_DEFAULT 2
#define PARENS_NEST_LIMIT 250
#define PCRE2_EXPORT
#define MAX_NAME_SIZE 128
#define MAX_NAME_COUNT 10000
#define MAX_VARLOOKBEHIND 255
#define SUPPORT_PCRE2_8 1
#define SUPPORT_UNICODE 1
"#;

const QUICKJS_SOURCES: &[&str] = &[
    "quickjs.c",
    "dtoa.c",
    "libregexp.c",
    "libunicode.c",
    "cutils.c",
];

const ARM64_LINUX_TUS: &[&str] = &[
    "arch/arm64/lib/csum.c",
    "arch/arm64/lib/delay.c",
    "arch/arm64/lib/error-inject.c",
    "arch/arm64/lib/uaccess_flushcache.c",
    "arch/arm64/lib/insn.c",
    "arch/arm64/mm/physaddr.c",
    "arch/arm64/mm/ioremap.c",
    "arch/arm64/mm/copypage.c",
    "arch/arm64/mm/pgd.c",
    "arch/arm64/mm/extable.c",
    "arch/arm64/mm/flush.c",
    "arch/arm64/mm/mmap.c",
    "arch/arm64/kernel/jump_label.c",
    "arch/arm64/kernel/kaslr.c",
    "arch/arm64/kernel/crash_core.c",
    "arch/arm64/kernel/crash_dump.c",
    "arch/arm64/kernel/return_address.c",
    "arch/arm64/kernel/io.c",
];

const ARM64_AUTOCONF_H: &str = r#"#define CONFIG_ARM64 1
#define CONFIG_64BIT 1
#define CONFIG_ARM64_PAGE_SHIFT 12
#define CONFIG_ARM64_CONT_PTE_SHIFT 4
#define CONFIG_ARM64_CONT_PMD_SHIFT 4
#define CONFIG_ARM64_PA_BITS 48
#define CONFIG_ARM64_PA_BITS_48 1
#define CONFIG_ARM64_VA_BITS 48
#define CONFIG_ARM64_VA_BITS_48 1
#define CONFIG_PGTABLE_LEVELS 4
#define CONFIG_ARM64_4K_PAGES 1
#define CONFIG_NR_CPUS 1
#define CONFIG_HZ 250
#define CONFIG_HZ_250 1
#define CONFIG_CC_IS_CLANG 1
#define CONFIG_CLANG_VERSION 180103
#define CONFIG_ILLEGAL_POINTER_VALUE 0xdead000000000000
#define CONFIG_ARCH_FLATMEM_ENABLE 1
#define CONFIG_ARCH_SPARSEMEM_ENABLE 1
#define CONFIG_FLATMEM 1
#define CONFIG_SPLIT_PTLOCK_CPUS 4
#define CONFIG_TINY_RCU 1
#define CONFIG_TINY_SRCU 1
#define CONFIG_PREEMPT_COUNT 1
#define CONFIG_PREEMPTION 1
#define CONFIG_HAVE_ARCH_JUMP_LABEL 1
#define CONFIG_HAVE_ARCH_JUMP_LABEL_RELATIVE 1
#define CONFIG_JUMP_LABEL 1
#define CONFIG_HAVE_ARCH_THREAD_STRUCT_WHITELIST 1
#define CONFIG_ARCH_USE_GNU_PROPERTY 1
#define CONFIG_ARCH_HAS_UACCESS_FLUSHCACHE 1
#define CONFIG_GENERIC_EARLY_IOREMAP 1
#define CONFIG_ARCH_HAS_PTE_SPECIAL 1
#define CONFIG_ARCH_HAS_PTE_DEVMAP 1
#define CONFIG_BASE_SMALL 1
#define CONFIG_SLUB 1
#define CONFIG_SLUB_TINY 1
#define CONFIG_MMU 1
#define CONFIG_HAVE_IOREMAP_PROT 1
#define CONFIG_GENERIC_IOREMAP 1
#define CONFIG_HAVE_MOD_ARCH_SPECIFIC 1
#define CONFIG_ARCH_STACKWALK 1
#define CONFIG_STACKTRACE_SUPPORT 1
#define CONFIG_CC_OPTIMIZE_FOR_SIZE 1
#define CONFIG_HAVE_EFFICIENT_UNALIGNED_ACCESS 1
#define CONFIG_FRAME_POINTER 1
#define CONFIG_LOG_BUF_SHIFT 17
#define CONFIG_ARCH_DMA_ADDR_T_64BIT 1
#define CONFIG_PHYS_ADDR_T_64BIT 1
#define CONFIG_ZONE_DMA32 1
#define CONFIG_THREAD_INFO_IN_TASK 1
#define CONFIG_GENERIC_TIME_VSYSCALL 1
#define CONFIG_GENERIC_CSUM 1
#define CONFIG_ARCH_HAS_DEBUG_VIRTUAL 1
#define CONFIG_ARCH_HAS_GCC_MACRO_UINT128 1
#define CONFIG_FUNCTION_ERROR_INJECTION 1
#define CONFIG_DEBUG_VIRTUAL 1
#define CONFIG_RANDOMIZE_BASE 1
#define CONFIG_CRASH_CORE 1
#define CONFIG_ARCH_MMAP_RND_BITS_MIN 18
#define CONFIG_ARCH_MMAP_RND_BITS_MAX 33
#define CONFIG_ARCH_MMAP_RND_BITS 18
"#;

const ARM64_ASM_OFFSETS_H: &str = r#"#ifndef __ASM_OFFSETS_H__
#define __ASM_OFFSETS_H__
#define TSK_ACTIVE_MM 0
#define TSK_TI_FLAGS 0
#define TSK_TI_PREEMPT 8
#define TSK_TI_CPU 16
#define TSK_TI_TTBR0 24
#define TSK_TI_SCS_BASE 32
#define TSK_TI_SCS_SP 40
#define TSK_STACK 48
#define TSK_STACK_CANARY 56
#define PAGE_SZ 4096
#endif
"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w11c-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let p = self.path(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, contents).expect("write file");
        p
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn corpus_dir() -> PathBuf {
    std::env::var_os("UTINY_CORPUS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/utiny-corpus"))
}

fn run_cmd(mut cmd: Command, desc: &str) -> Output {
    cmd.output()
        .unwrap_or_else(|e| panic!("failed to spawn {desc}: {e}"))
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap_or_else(|e| panic!("mkdir {}: {e}", dst.display()));
    for entry in fs::read_dir(src).unwrap_or_else(|e| panic!("readdir {}: {e}", src.display())) {
        let entry = entry.expect("dir entry");
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_recursive(&p, &target);
        } else if p.is_file() {
            fs::copy(&p, &target)
                .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", p.display(), target.display()));
        }
    }
}

fn assert_build_ok(label: &str, out: &Output) {
    assert!(
        out.status.success(),
        "{label} build failed (status={:?})\nstdout:\n{}\nstderr:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn assert_stdout_byte_identical(label: &str, got: &Output, expected: &Output) {
    assert_eq!(
        expected.status.code(),
        Some(0),
        "{label} ref exited {:?}\nstdout:\n{}\nstderr:\n{}",
        expected.status,
        String::from_utf8_lossy(&expected.stdout),
        String::from_utf8_lossy(&expected.stderr)
    );
    assert_eq!(
        got.status.code(),
        Some(0),
        "{label} utiny exited {:?}\nstdout:\n{}\nstderr:\n{}",
        got.status,
        String::from_utf8_lossy(&got.stdout),
        String::from_utf8_lossy(&got.stderr)
    );
    assert!(!got.stdout.is_empty(), "{label} produced empty stdout");
    assert_eq!(
        got.stdout,
        expected.stdout,
        "{label} BYTE_IDENTICAL mismatch!\nref:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&expected.stdout),
        String::from_utf8_lossy(&got.stdout)
    );
}

fn check_elf64_aarch64(path: &Path) {
    let bytes = fs::read(path).expect("read ELF");
    assert!(bytes.len() > 20, "ELF too short: {}", path.display());
    assert_eq!(&bytes[0..4], b"\x7fELF", "not ELF: {}", path.display());
    assert_eq!(bytes[4], 2, "not ELF64: {}", path.display());
    let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    assert_eq!(e_machine, 183, "not EM_AARCH64: {}", path.display());
}

fn run_qemu(exe: &Path) -> Output {
    let mut cmd = Command::new("qemu-aarch64-static");
    cmd.args(["-L", AARCH64_SYSROOT]).arg(exe);
    run_cmd(cmd, "qemu-aarch64-static")
}

fn json_string_array(items: &[&str]) -> String {
    let mut s = String::from("[");
    for (i, it) in items.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push('"');
        s.push_str(it);
        s.push('"');
    }
    s.push(']');
    s
}

fn plugin_so_path() -> PathBuf {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let release =
        repo_root.join("plugins/rustc_codegen_utiny/target/release/librustc_codegen_utiny.so");
    if release.is_file() {
        return release;
    }
    let debug =
        repo_root.join("plugins/rustc_codegen_utiny/target/debug/librustc_codegen_utiny.so");
    assert!(
        debug.is_file(),
        "missing built rustc_codegen_utiny plugin dylib at {}",
        debug.display()
    );
    debug
}

// TEST-V2-W11-11C-FLOAT-DIV-ZERO-01
#[test]
fn test_v2_w11_11c_float_div_zero_global_init() {
    let tmp = TempDir::new("float-div-zero");
    let src = tmp.write(
        "main.c",
        r#"#include <math.h>
#include <stdio.h>
#include <stdint.h>

struct Entry {
    const char *name;
    double val;
};

static const double g_pos_inf = 1.0 / 0.0;
static const double g_neg_inf = -1.0 / 0.0;
static const double g_nan = 0.0 / 0.0;
static const float g_f32_inf = 1.0f / 0.0f;
static const struct Entry g_entries[] = {
    { "pinf", 1.0 / 0.0 },
    { "ninf", -1.0 / 0.0 },
    { "nan", 0.0 / 0.0 },
};

int main(void) {
    printf("pinf=%d/%d ninf=%d/%d nan=%d f32=%d/%d tbl=%d,%d,%d\n",
           isinf(g_pos_inf) ? 1 : 0, g_pos_inf > 0.0 ? 1 : 0,
           isinf(g_neg_inf) ? 1 : 0, g_neg_inf < 0.0 ? 1 : 0,
           isnan(g_nan) ? 1 : 0,
           isinf(g_f32_inf) ? 1 : 0, g_f32_inf > 0.0f ? 1 : 0,
           isinf(g_entries[0].val) && g_entries[0].val > 0.0 ? 1 : 0,
           isinf(g_entries[1].val) && g_entries[1].val < 0.0 ? 1 : 0,
           isnan(g_entries[2].val) ? 1 : 0);
    return 0;
}
"#,
    );
    tmp.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","stdlib":true,"files":["main.c"]}"#,
    );
    let utiny_exe = tmp.path("utiny_bin");
    let clang_exe = tmp.path("clang_bin");
    let u_build = run_cmd(
        {
            let mut c = Command::new(utiny_bin());
            c.current_dir(&tmp.0)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&utiny_exe)
                .args(["-l", "m"]);
            c
        },
        "utiny float div zero",
    );
    assert_build_ok("float_div_zero utiny", &u_build);
    let c_build = run_cmd(
        {
            let mut c = Command::new("clang-18");
            c.args(["-std=c11", "-O2"])
                .arg(&src)
                .arg("-lm")
                .arg("-o")
                .arg(&clang_exe);
            c
        },
        "clang float div zero",
    );
    assert_build_ok("float_div_zero clang", &c_build);
    let u_out = run_cmd(Command::new(&utiny_exe), "run utiny float div zero");
    let c_out = run_cmd(Command::new(&clang_exe), "run clang float div zero");
    assert_stdout_byte_identical("float_div_zero", &u_out, &c_out);
    assert_eq!(
        String::from_utf8_lossy(&u_out.stdout),
        "pinf=1/1 ninf=1/1 nan=1 f32=1/1 tbl=1,1,1\n"
    );

    // Non-finite float -> int conversion in global initializer must still fail with E-C-INIT.
    let bad = TempDir::new("float-div-zero-int-bad");
    bad.write("bad.c", "int g = 1.0 / 0.0; int main(void) { return g; }\n");
    bad.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","stdlib":true,"files":["bad.c"]}"#,
    );
    let bad_out = run_cmd(
        {
            let mut c = Command::new(utiny_bin());
            c.current_dir(&bad.0).args([
                "check",
                "--manifest",
                "project.json",
                "--error-format",
                "json",
            ]);
            c
        },
        "utiny check bad float->int",
    );
    assert!(!bad_out.status.success(), "int g = 1.0 / 0.0 must fail");
    let stderr = String::from_utf8_lossy(&bad_out.stderr);
    let stdout = String::from_utf8_lossy(&bad_out.stdout);
    assert!(
        stderr.contains("E-C-INIT") || stdout.contains("E-C-INIT"),
        "expected E-C-INIT, stdout={stdout}\nstderr={stderr}"
    );
}

// TEST-V2-W11-11C-ENUM-BF-01
#[test]
fn test_v2_w11_11c_enum_underlying_signedness_and_bitfield() {
    let tmp = TempDir::new("enum-bf");
    let src = tmp.write(
        "main.c",
        r#"#include <stdio.h>
typedef enum { EA = 0, EB = 1, EC = 2, ED = 3, EE = 4, EF = 5, EG = 6, EH = 7 } NonNeg32;
typedef enum { EN = -1, EP = 1 } Neg32;
typedef enum { EZ = 0, EBIG = 0x100000000ULL } NonNeg64;
typedef enum { EN2 = -1, EBIG2 = 0x100000000LL } Neg64;
struct S {
    NonNeg32 u : 3;
    Neg32 s : 3;
};
int main(void) {
    struct S v1 = { EE, EP };
    struct S v2 = { EH, EN };
    int sw = -1;
    switch (v1.u) {
    case EE: sw = 4; break;
    default: sw = 99; break;
    }
    printf("u32=%d s32=%d u64=%d s64=%d v1=%d,%d v2=%d,%d sw=%d\n",
           ((NonNeg32)-1) < 0 ? 1 : 0,
           ((Neg32)-1) < 0 ? 1 : 0,
           ((NonNeg64)-1) < 0 ? 1 : 0,
           ((Neg64)-1) < 0 ? 1 : 0,
           (int)v1.u, (int)v1.s,
           (int)v2.u, (int)v2.s,
           sw);
    return 0;
}
"#,
    );
    tmp.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","stdlib":true,"files":["main.c"]}"#,
    );
    let utiny_exe = tmp.path("utiny_bin");
    let clang_exe = tmp.path("clang_bin");
    assert_build_ok(
        "enum_bf utiny",
        &run_cmd(
            {
                let mut c = Command::new(utiny_bin());
                c.current_dir(&tmp.0)
                    .args([
                        "build",
                        "--manifest",
                        "project.json",
                        "--target",
                        "native",
                        "--opt-level",
                        "2",
                        "--out",
                    ])
                    .arg(&utiny_exe);
                c
            },
            "utiny enum_bf",
        ),
    );
    assert_build_ok(
        "enum_bf clang",
        &run_cmd(
            {
                let mut c = Command::new("clang-18");
                c.args(["-std=gnu11", "-O2"])
                    .arg(&src)
                    .arg("-o")
                    .arg(&clang_exe);
                c
            },
            "clang enum_bf",
        ),
    );
    let u_out = run_cmd(Command::new(&utiny_exe), "run utiny enum_bf");
    let c_out = run_cmd(Command::new(&clang_exe), "run clang enum_bf");
    assert_stdout_byte_identical("enum_bf", &u_out, &c_out);
    assert_eq!(
        String::from_utf8_lossy(&u_out.stdout),
        "u32=0 s32=1 u64=0 s64=1 v1=4,1 v2=7,-1 sw=4\n"
    );
}

// TEST-V2-W11-11C-UNION-COMPLIT-01
#[test]
fn test_v2_w11_11c_local_struct_union_compound_literal_init() {
    let tmp = TempDir::new("union-complit");
    let src = tmp.write(
        "main.c",
        r#"#include <stdint.h>
#include <stdio.h>

typedef union UVal {
    uint64_t u64;
    double f64;
    void *ptr;
} UVal;

typedef struct Box {
    UVal u;
    int64_t tag;
} Box;

static Box mk_ptr(void *p, int64_t tag) {
    return (Box){ (UVal){ .ptr = p }, tag };
}

static Box mk_from_var(UVal u, int64_t tag) {
    Box b = { u, tag };
    return b;
}

int main(void) {
    int target = 42;
    Box b1 = mk_ptr(&target, -1);
    UVal uv = { .u64 = 0x1122334455667788ULL };
    Box b2 = mk_from_var(uv, -2);
    Box b3 = { 0x0102030405060708ULL, -3 };
    Box arr[2] = { { (UVal){ .u64 = 11 }, 1 }, { (UVal){ .u64 = 22 }, 2 } };
    printf("b1=%d,%lld b2=%llx,%lld b3=%llx,%lld a=%llu,%lld,%llu,%lld\n",
           b1.u.ptr == &target ? 1 : 0, (long long)b1.tag,
           (unsigned long long)b2.u.u64, (long long)b2.tag,
           (unsigned long long)b3.u.u64, (long long)b3.tag,
           (unsigned long long)arr[0].u.u64, (long long)arr[0].tag,
           (unsigned long long)arr[1].u.u64, (long long)arr[1].tag);
    return 0;
}
"#,
    );
    tmp.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","stdlib":true,"files":["main.c"]}"#,
    );
    let utiny_exe = tmp.path("utiny_bin");
    let clang_exe = tmp.path("clang_bin");
    assert_build_ok(
        "union_complit utiny",
        &run_cmd(
            {
                let mut c = Command::new(utiny_bin());
                c.current_dir(&tmp.0)
                    .args([
                        "build",
                        "--manifest",
                        "project.json",
                        "--target",
                        "native",
                        "--opt-level",
                        "2",
                        "--out",
                    ])
                    .arg(&utiny_exe);
                c
            },
            "utiny union_complit",
        ),
    );
    assert_build_ok(
        "union_complit clang",
        &run_cmd(
            {
                let mut c = Command::new("clang-18");
                c.args(["-std=gnu11", "-O2"])
                    .arg(&src)
                    .arg("-o")
                    .arg(&clang_exe);
                c
            },
            "clang union_complit",
        ),
    );
    let u_out = run_cmd(Command::new(&utiny_exe), "run utiny union_complit");
    let c_out = run_cmd(Command::new(&clang_exe), "run clang union_complit");
    assert_stdout_byte_identical("union_complit", &u_out, &c_out);
    assert_eq!(
        String::from_utf8_lossy(&u_out.stdout),
        "b1=1,-1 b2=1122334455667788,-2 b3=102030405060708,-3 a=11,1,22,2\n"
    );
}

// TEST-V2-W11-11C-COMPUTED-GOTO-01
#[test]
fn test_v2_w11_11c_computed_goto_shared_dispatch_hub() {
    let tmp = TempDir::new("computed-goto-hub");
    let src = tmp.write(
        "main.c",
        r#"#include <stdio.h>

static int vm_step(const unsigned char *ops, int n) {
    static const void *const tbl[6] = { &&L0, &&L1, &&L2, &&L3, &&L4, &&L5 };
    int i = 0;
    int acc = 1;
    goto *tbl[ops[i++]];
L0:
    acc += 3;
    if (i >= n) goto DONE;
    goto *tbl[ops[i++]];
L1:
    acc *= 2;
    if (i >= n) goto DONE;
    goto *tbl[ops[i++]];
L2:
    acc -= 1;
    if (i >= n) goto DONE;
    goto *tbl[ops[i++]];
L3:
    acc ^= 5;
    if (i >= n) goto DONE;
    goto *tbl[ops[i++]];
L4:
    acc += 7;
    if (i >= n) goto DONE;
    goto *tbl[ops[i++]];
L5:
    acc += i;
    if (i >= n) goto DONE;
    goto *tbl[ops[i++]];
DONE:
    return acc;
}

int main(void) {
    const unsigned char prog[] = { 0, 1, 2, 3, 4, 5, 1, 0, 4, 2 };
    printf("vm=%d\n", vm_step(prog, (int)sizeof(prog)));
    return 0;
}
"#,
    );
    tmp.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","stdlib":true,"files":["main.c"]}"#,
    );
    let ll_path = tmp.path("main.ll");
    let utiny_exe = tmp.path("utiny_bin");
    let clang_exe = tmp.path("clang_bin");
    assert_build_ok(
        "computed_goto llvm-ir",
        &run_cmd(
            {
                let mut c = Command::new(utiny_bin());
                c.current_dir(&tmp.0)
                    .args([
                        "build",
                        "--manifest",
                        "project.json",
                        "--target",
                        "native",
                        "--emit",
                        "llvm-ir",
                        "--opt-level",
                        "0",
                        "--out",
                    ])
                    .arg(&ll_path);
                c
            },
            "utiny computed_goto llvm-ir",
        ),
    );
    let ll_text = fs::read_to_string(&ll_path).expect("read main.ll");
    let vm_start = ll_text
        .find("@vm_step(")
        .expect("vm_step present in LLVM IR");
    let vm_slice = &ll_text[vm_start..];
    let vm_end = vm_slice.find("\n}").expect("vm_step end brace");
    let vm_body = &vm_slice[..vm_end];
    let switch_count = vm_body
        .lines()
        .filter(|l| l.trim_start().starts_with("switch "))
        .count();
    assert!(
        switch_count <= 1,
        "expected <= 1 shared dispatch switch in vm_step, got {switch_count}\n{vm_body}"
    );
    assert_build_ok(
        "computed_goto utiny",
        &run_cmd(
            {
                let mut c = Command::new(utiny_bin());
                c.current_dir(&tmp.0)
                    .args([
                        "build",
                        "--manifest",
                        "project.json",
                        "--target",
                        "native",
                        "--opt-level",
                        "2",
                        "--out",
                    ])
                    .arg(&utiny_exe);
                c
            },
            "utiny computed_goto",
        ),
    );
    assert_build_ok(
        "computed_goto clang",
        &run_cmd(
            {
                let mut c = Command::new("clang-18");
                c.args(["-std=gnu11", "-O2"])
                    .arg(&src)
                    .arg("-o")
                    .arg(&clang_exe);
                c
            },
            "clang computed_goto",
        ),
    );
    let u_out = run_cmd(Command::new(&utiny_exe), "run utiny computed_goto");
    let c_out = run_cmd(Command::new(&clang_exe), "run clang computed_goto");
    assert_stdout_byte_identical("computed_goto", &u_out, &c_out);
}

const PCRE2_DRIVER_C: &str = r#"#define PCRE2_CODE_UNIT_WIDTH 8
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "pcre2.h"

static void run_match(const char *label, const char *pat, const char *subj, uint32_t opts) {
    int errcode = 0;
    PCRE2_SIZE erroff = 0;
    pcre2_code *re = pcre2_compile((PCRE2_SPTR)pat, PCRE2_ZERO_TERMINATED, opts, &errcode, &erroff, NULL);
    if (!re) {
        PCRE2_UCHAR msg[128];
        pcre2_get_error_message(errcode, msg, sizeof(msg));
        printf("%s:compile_err=%d:%zu:%s\n", label, errcode, erroff, (const char *)msg);
        return;
    }
    pcre2_match_data *md = pcre2_match_data_create_from_pattern(re, NULL);
    int rc = pcre2_match(re, (PCRE2_SPTR)subj, strlen(subj), 0, 0, md, NULL);
    if (rc < 0) {
        printf("%s:nomatch=%d\n", label, rc);
    } else {
        PCRE2_SIZE *ov = pcre2_get_ovector_pointer(md);
        printf("%s:rc=%d", label, rc);
        for (int i = 0; i < rc; i++) {
            printf(" [%zu,%zu]", ov[2 * i], ov[2 * i + 1]);
        }
        printf("\n");
    }
    pcre2_match_data_free(md);
    pcre2_code_free(re);
}

int main(void) {
    char ver[64] = {0};
    pcre2_config(PCRE2_CONFIG_VERSION, ver);
    printf("ver=%s\n", ver);

    run_match("backref", "([a-z]+)-\\1-(\\d+)", "zz foo-foo-42 ok", 0);
    run_match("lookahead", "\\b\\w+(?==\\d+)", "a=1 b=x c=99", 0);
    run_match("lookbehind", "(?<=@)[a-z]+\\.[a-z]+", "mail: bob@utiny.dev!", 0);
    run_match("utf_class", "\\p{Lu}\\p{Ll}+", "123 \xC3\x89" "cole abc", PCRE2_UTF | PCRE2_UCP);
    run_match("bad_pat", "([unclosed", "abc", 0);

    // Named capture + pattern info
    int errcode = 0;
    PCRE2_SIZE erroff = 0;
    pcre2_code *re = pcre2_compile(
        (PCRE2_SPTR)"(?<key>[a-z]+)=(?<val>[0-9]+)",
        PCRE2_ZERO_TERMINATED,
        0,
        &errcode,
        &erroff,
        NULL
    );
    uint32_t cap_count = 0;
    pcre2_pattern_info(re, PCRE2_INFO_CAPTURECOUNT, &cap_count);
    pcre2_match_data *md = pcre2_match_data_create_from_pattern(re, NULL);
    int rc = pcre2_match(re, (PCRE2_SPTR)"port=8080", 9, 0, 0, md, NULL);
    PCRE2_UCHAR buf[64];
    PCRE2_SIZE blen = sizeof(buf);
    pcre2_substring_copy_byname(md, (PCRE2_SPTR)"val", buf, &blen);
    printf("named:caps=%u rc=%d val=%s\n", cap_count, rc, (const char *)buf);

    // Substitution
    PCRE2_UCHAR out[128];
    PCRE2_SIZE olen = sizeof(out);
    int src_rc = pcre2_substitute(
        re,
        (PCRE2_SPTR)"a=1 b=22 c=333",
        PCRE2_ZERO_TERMINATED,
        0,
        PCRE2_SUBSTITUTE_GLOBAL,
        md,
        NULL,
        (PCRE2_SPTR)"${key}:[${val}]",
        PCRE2_ZERO_TERMINATED,
        out,
        &olen
    );
    printf("sub:rc=%d out=%s\n", src_rc, (const char *)out);
    pcre2_match_data_free(md);
    pcre2_code_free(re);

    // DFA match
    pcre2_code *dre = pcre2_compile(
        (PCRE2_SPTR)"(ab|abc)(d|de)",
        PCRE2_ZERO_TERMINATED,
        0,
        &errcode,
        &erroff,
        NULL
    );
    pcre2_match_data *dmd = pcre2_match_data_create(16, NULL);
    int ws[32];
    int drc = pcre2_dfa_match(dre, (PCRE2_SPTR)"abcde", 5, 0, 0, dmd, NULL, ws, 32);
    PCRE2_SIZE *dov = pcre2_get_ovector_pointer(dmd);
    printf("dfa:rc=%d", drc);
    for (int i = 0; i < drc; i++) {
        printf(" [%zu,%zu]", dov[2 * i], dov[2 * i + 1]);
    }
    printf("\n");
    pcre2_match_data_free(dmd);
    pcre2_code_free(dre);
    return 0;
}
"#;

// TEST-V2-W11-11C-PCRE2-01
#[test]
fn test_v2_w11_11c_pcre2_4way_differential() {
    let pcre2_dir = corpus_dir().join("pcre2");
    assert!(
        pcre2_dir.join("src/pcre2_compile.c").is_file(),
        "missing external pcre2 corpus at {} (run `bash scripts/corpus/fetch-corpus.sh pcre2`)",
        pcre2_dir.display()
    );
    let tmp = TempDir::new("pcre2");
    let mut files_with_driver: Vec<&str> = PCRE2_SOURCES.to_vec();
    files_with_driver.push("driver.c");
    let files_json = json_string_array(&files_with_driver);
    let project_json = format!(
        r#"{{
  "language_profile": "c11-native/0.5",
  "target": "native",
  "stdlib": true,
  "files": {files_json},
  "include_dirs": ["src"],
  "defines": {{
    "HAVE_CONFIG_H": "1",
    "PCRE2_CODE_UNIT_WIDTH": "8"
  }}
}}
"#
    );

    let stage = |sub: &str, with_manifest: bool| {
        let dir = tmp.path(sub);
        fs::create_dir_all(dir.join("src")).expect("mkdir pcre2 src");
        copy_dir_recursive(&pcre2_dir.join("src"), &dir.join("src"));
        fs::copy(dir.join("src/pcre2.h.generic"), dir.join("src/pcre2.h")).expect("pcre2.h");
        fs::copy(
            dir.join("src/pcre2_chartables.c.dist"),
            dir.join("src/pcre2_chartables.c"),
        )
        .expect("chartables");
        fs::write(dir.join("src/config.h"), PCRE2_CONFIG_H).expect("config.h");
        fs::write(dir.join("driver.c"), PCRE2_DRIVER_C).expect("driver.c");
        if with_manifest {
            fs::write(dir.join("project.json"), &project_json).expect("project.json");
        }
        dir
    };

    let x86_ref_dir = stage("x86_ref", false);
    let x86_utiny_dir = stage("x86_utiny", true);
    let arm64_ref_dir = stage("arm64_ref", false);
    let arm64_utiny_dir = stage("arm64_utiny", true);
    let utiny = utiny_bin();

    let ref_x86 = x86_ref_dir.join("pcre2_ref_x86");
    let utiny_x86 = x86_utiny_dir.join("pcre2_utiny_x86");
    let ref_arm64 = arm64_ref_dir.join("pcre2_ref_arm64");
    let utiny_arm64 = arm64_utiny_dir.join("pcre2_utiny_arm64");

    let wall_start = Instant::now();
    let (
        (ref_x86_build, d_ref_x86),
        (utiny_x86_build, d_utiny_x86),
        (ref_arm64_build, d_ref_arm64),
        (utiny_arm64_build, d_utiny_arm64),
    ) = std::thread::scope(|s| {
        let h_ref_x86 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new("clang-18");
            cmd.current_dir(&x86_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DHAVE_CONFIG_H=1",
                    "-DPCRE2_CODE_UNIT_WIDTH=8",
                    "-Isrc",
                ])
                .args(PCRE2_SOURCES)
                .args(["driver.c", "-o"])
                .arg(&ref_x86);
            (run_cmd(cmd, "clang-18 pcre2 x86_64"), t.elapsed())
        });
        let h_utiny_x86 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(utiny);
            cmd.current_dir(&x86_utiny_dir)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&utiny_x86);
            (run_cmd(cmd, "utiny pcre2 x86_64"), t.elapsed())
        });
        let h_ref_arm64 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(AARCH64_GCC);
            cmd.current_dir(&arm64_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DHAVE_CONFIG_H=1",
                    "-DPCRE2_CODE_UNIT_WIDTH=8",
                    "-Isrc",
                ])
                .args(PCRE2_SOURCES)
                .args(["driver.c", "-o"])
                .arg(&ref_arm64);
            (
                run_cmd(cmd, "aarch64-linux-gnu-gcc pcre2 arm64"),
                t.elapsed(),
            )
        });
        let h_utiny_arm64 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(utiny);
            cmd.current_dir(&arm64_utiny_dir)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--target-triple",
                    AARCH64_TRIPLE,
                    "--linker",
                    AARCH64_GCC,
                    "--sysroot",
                    AARCH64_SYSROOT,
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&utiny_arm64);
            (run_cmd(cmd, "utiny pcre2 arm64"), t.elapsed())
        });
        (
            h_ref_x86.join().expect("ref_x86"),
            h_utiny_x86.join().expect("utiny_x86"),
            h_ref_arm64.join().expect("ref_arm64"),
            h_utiny_arm64.join().expect("utiny_arm64"),
        )
    });
    let wall = wall_start.elapsed();
    assert_build_ok("pcre2 ref x86_64", &ref_x86_build);
    assert_build_ok("pcre2 utiny x86_64", &utiny_x86_build);
    assert_build_ok("pcre2 ref arm64", &ref_arm64_build);
    assert_build_ok("pcre2 utiny arm64", &utiny_arm64_build);
    check_elf64_aarch64(&utiny_arm64);

    let out_ref_x86 = run_cmd(Command::new(&ref_x86), "run pcre2 ref x86_64");
    let out_utiny_x86 = run_cmd(Command::new(&utiny_x86), "run pcre2 utiny x86_64");
    let out_ref_arm64 = run_qemu(&ref_arm64);
    let out_utiny_arm64 = run_qemu(&utiny_arm64);
    assert_stdout_byte_identical("pcre2 x86_64", &out_utiny_x86, &out_ref_x86);
    assert_stdout_byte_identical("pcre2 arm64", &out_utiny_arm64, &out_ref_arm64);
    assert_stdout_byte_identical("pcre2 x86_64 vs arm64", &out_utiny_arm64, &out_utiny_x86);
    println!(
        "TEST-V2-W11-11C-PCRE2-01: tus={} bytes={} wall={:.2}s ref_x86={:.2}s utiny_x86={:.2}s ref_arm64={:.2}s utiny_arm64={:.2}s",
        PCRE2_SOURCES.len(),
        out_utiny_x86.stdout.len(),
        wall.as_secs_f64(),
        d_ref_x86.as_secs_f64(),
        d_utiny_x86.as_secs_f64(),
        d_ref_arm64.as_secs_f64(),
        d_utiny_arm64.as_secs_f64()
    );
}

const QUICKJS_DRIVER_C: &str = r#"#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "quickjs.h"

int main(void) {
    JSRuntime *rt = JS_NewRuntime();
    if (!rt) return 2;
    JSContext *ctx = JS_NewContext(rt);
    if (!ctx) return 3;

    const char *script =
        "function Counter(init) { this.n = init; }\n"
        "Counter.prototype.add = function(x) { this.n += x; return this.n; };\n"
        "const mkAdder = (base) => (k) => base + k;\n"
        "const add10 = mkAdder(10);\n"
        "const c = new Counter(5);\n"
        "c.add(add10(7));\n"
        "let caught = '';\n"
        "let fin = 0;\n"
        "try { throw new Error('boom-js'); } catch (e) { caught = e.message; } finally { fin = 1; }\n"
        "const m = new Map([['a', 3], ['b', 7]]);\n"
        "const s = new Set([1, 2, 2, 3]);\n"
        "const re = /([a-z]+)=(\\d+)/g;\n"
        "const hits = [];\n"
        "let match;\n"
        "while ((match = re.exec('k=12 v=34 z=56')) !== null) { hits.push(match[1] + ':' + match[2]); }\n"
        "const big = (123456789012345678901234567890n * 98765432109876543210n + 42n).toString();\n"
        "let acc = 0;\n"
        "for (let i = 1; i <= 100; i++) acc += i * (i % 7);\n"
        "const arr = [9, 3, 7, 1, 5].sort((a, b) => a - b);\n"
        "const obj = { c: c.n, caught, fin, mapSum: m.get('a') + m.get('b'), setSz: s.size, hits, big, acc, arr };\n"
        "const rt = JSON.parse(JSON.stringify(obj));\n"
        "JSON.stringify({ ...rt, ok: Number.isFinite(1.5) && !Number.isFinite(1.0 / 0.0) });\n";

    JSValue val = JS_Eval(ctx, script, strlen(script), "<w11c>", JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(val)) {
        JSValue exc = JS_GetException(ctx);
        const char *es = JS_ToCString(ctx, exc);
        fprintf(stderr, "js exception: %s\n", es ? es : "<unknown>");
        if (es) JS_FreeCString(ctx, es);
        JS_FreeValue(ctx, exc);
        return 4;
    }
    const char *str = JS_ToCString(ctx, val);
    if (!str) return 5;
    printf("qjs=%s\n", str);
    JS_FreeCString(ctx, str);
    JS_FreeValue(ctx, val);
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);
    return 0;
}
"#;

// TEST-V2-W11-11C-QUICKJS-01
#[test]
fn test_v2_w11_11c_quickjs_4way_differential() {
    let qjs_dir = corpus_dir().join("quickjs");
    assert!(
        qjs_dir.join("quickjs.c").is_file(),
        "missing external quickjs corpus at {} (run `bash scripts/corpus/fetch-corpus.sh quickjs`)",
        qjs_dir.display()
    );
    let qjs_ver = fs::read_to_string(qjs_dir.join("VERSION"))
        .expect("read quickjs VERSION")
        .trim()
        .to_owned();
    let tmp = TempDir::new("quickjs");
    let mut files_with_driver: Vec<&str> = QUICKJS_SOURCES.to_vec();
    files_with_driver.push("driver.c");
    let files_json = json_string_array(&files_with_driver);
    let project_json = format!(
        r#"{{
  "language_profile": "c11-native/0.5",
  "target": "native",
  "stdlib": true,
  "files": {files_json},
  "include_dirs": [],
  "defines": {{
    "_GNU_SOURCE": "1",
    "CONFIG_VERSION": "\"{qjs_ver}\""
  }}
}}
"#
    );

    let stage = |sub: &str, with_manifest: bool| {
        let dir = tmp.path(sub);
        copy_dir_recursive(&qjs_dir, &dir);
        fs::write(dir.join("driver.c"), QUICKJS_DRIVER_C).expect("driver.c");
        if with_manifest {
            fs::write(dir.join("project.json"), &project_json).expect("project.json");
        }
        dir
    };

    let x86_ref_dir = stage("x86_ref", false);
    let x86_utiny_dir = stage("x86_utiny", true);
    let arm64_ref_dir = stage("arm64_ref", false);
    let arm64_utiny_dir = stage("arm64_utiny", true);
    let utiny = utiny_bin();

    let ref_x86 = x86_ref_dir.join("qjs_ref_x86");
    let utiny_x86 = x86_utiny_dir.join("qjs_utiny_x86");
    let ref_arm64 = arm64_ref_dir.join("qjs_ref_arm64");
    let utiny_arm64 = arm64_utiny_dir.join("qjs_utiny_arm64");
    let cdef_ver = format!("-DCONFIG_VERSION=\"{qjs_ver}\"");

    let wall_start = Instant::now();
    let (
        (ref_x86_build, d_ref_x86),
        (utiny_x86_build, d_utiny_x86),
        (ref_arm64_build, d_ref_arm64),
        (utiny_arm64_build, d_utiny_arm64),
    ) = std::thread::scope(|s| {
        let h_ref_x86 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new("clang-18");
            cmd.current_dir(&x86_ref_dir)
                .args(["-std=gnu11", "-O2", "-D_GNU_SOURCE=1", &cdef_ver, "-I."])
                .args(QUICKJS_SOURCES)
                .args(["driver.c", "-lm", "-ldl", "-lpthread", "-o"])
                .arg(&ref_x86);
            (run_cmd(cmd, "clang-18 quickjs x86_64"), t.elapsed())
        });
        let h_utiny_x86 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(utiny);
            cmd.current_dir(&x86_utiny_dir)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&utiny_x86)
                .args(["-l", "m", "-l", "dl", "-l", "pthread"]);
            (run_cmd(cmd, "utiny quickjs x86_64"), t.elapsed())
        });
        let h_ref_arm64 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(AARCH64_GCC);
            cmd.current_dir(&arm64_ref_dir)
                .args(["-std=gnu11", "-O2", "-D_GNU_SOURCE=1", &cdef_ver, "-I."])
                .args(QUICKJS_SOURCES)
                .args(["driver.c", "-lm", "-ldl", "-lpthread", "-o"])
                .arg(&ref_arm64);
            (
                run_cmd(cmd, "aarch64-linux-gnu-gcc quickjs arm64"),
                t.elapsed(),
            )
        });
        let h_utiny_arm64 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(utiny);
            cmd.current_dir(&arm64_utiny_dir)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--target-triple",
                    AARCH64_TRIPLE,
                    "--linker",
                    AARCH64_GCC,
                    "--sysroot",
                    AARCH64_SYSROOT,
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&utiny_arm64)
                .args(["-l", "m", "-l", "dl", "-l", "pthread"]);
            (run_cmd(cmd, "utiny quickjs arm64"), t.elapsed())
        });
        (
            h_ref_x86.join().expect("ref_x86"),
            h_utiny_x86.join().expect("utiny_x86"),
            h_ref_arm64.join().expect("ref_arm64"),
            h_utiny_arm64.join().expect("utiny_arm64"),
        )
    });
    let wall = wall_start.elapsed();
    assert_build_ok("quickjs ref x86_64", &ref_x86_build);
    assert_build_ok("quickjs utiny x86_64", &utiny_x86_build);
    assert_build_ok("quickjs ref arm64", &ref_arm64_build);
    assert_build_ok("quickjs utiny arm64", &utiny_arm64_build);
    check_elf64_aarch64(&utiny_arm64);

    let out_ref_x86 = run_cmd(Command::new(&ref_x86), "run quickjs ref x86_64");
    let out_utiny_x86 = run_cmd(Command::new(&utiny_x86), "run quickjs utiny x86_64");
    let out_ref_arm64 = run_qemu(&ref_arm64);
    let out_utiny_arm64 = run_qemu(&utiny_arm64);
    assert_stdout_byte_identical("quickjs x86_64", &out_utiny_x86, &out_ref_x86);
    assert_stdout_byte_identical("quickjs arm64", &out_utiny_arm64, &out_ref_arm64);
    assert_stdout_byte_identical("quickjs x86_64 vs arm64", &out_utiny_arm64, &out_utiny_x86);
    println!(
        "TEST-V2-W11-11C-QUICKJS-01: tus={} bytes={} wall={:.2}s ref_x86={:.2}s utiny_x86={:.2}s ref_arm64={:.2}s utiny_arm64={:.2}s",
        QUICKJS_SOURCES.len(),
        out_utiny_x86.stdout.len(),
        wall.as_secs_f64(),
        d_ref_x86.as_secs_f64(),
        d_utiny_x86.as_secs_f64(),
        d_ref_arm64.as_secs_f64(),
        d_utiny_arm64.as_secs_f64()
    );
}

fn defined_global_symbols(obj: &Path) -> BTreeSet<String> {
    let out = run_cmd(
        {
            let mut c = Command::new("llvm-readelf");
            c.args(["--syms", "--wide"]).arg(obj);
            c
        },
        "llvm-readelf --syms",
    );
    assert_build_ok("llvm-readelf --syms", &out);
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut syms = BTreeSet::new();
    for line in txt.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // Num: Value Size Type Bind Vis Ndx Name
        if cols.len() >= 8
            && cols[0].ends_with(':')
            && matches!(cols[3], "FUNC" | "OBJECT")
            && cols[4] == "GLOBAL"
            && cols[6] != "UND"
        {
            syms.insert(cols[7].to_owned());
        }
    }
    syms
}

// TEST-V2-W11-11C-ARM64-LINUX-01
#[test]
fn test_v2_w11_11c_arm64_linux_18_tus() {
    let linux_dir = corpus_dir().join("linux");
    assert!(
        linux_dir.join("arch/arm64/tools/gen-cpucaps.awk").is_file(),
        "missing external linux corpus at {}",
        linux_dir.display()
    );
    let tmp = TempDir::new("arm64-linux");
    let stage = tmp.path("stage");
    let gen_dir = stage.join("gen");
    fs::create_dir_all(stage.join("arch")).expect("mkdir arch");
    fs::create_dir_all(gen_dir.join("include/generated/uapi/linux")).expect("mkdir gen uapi");
    fs::create_dir_all(gen_dir.join("arch/arm64/include/generated/asm")).expect("mkdir gen asm");
    fs::create_dir_all(gen_dir.join("arch/arm64/include/generated/uapi/asm"))
        .expect("mkdir gen uapi asm");

    copy_dir_recursive(&linux_dir.join("include"), &stage.join("include"));
    copy_dir_recursive(&linux_dir.join("arch/arm64"), &stage.join("arch/arm64"));

    let run_awk = |script: &str, input: &str, out_rel: &str| {
        let out = run_cmd(
            {
                let mut c = Command::new("awk");
                c.arg("-f")
                    .arg(linux_dir.join(script))
                    .arg(linux_dir.join(input));
                c
            },
            script,
        );
        assert_build_ok(script, &out);
        fs::write(gen_dir.join(out_rel), &out.stdout).expect("write generated header");
    };
    run_awk(
        "arch/arm64/tools/gen-cpucaps.awk",
        "arch/arm64/tools/cpucaps",
        "arch/arm64/include/generated/asm/cpucaps.h",
    );
    run_awk(
        "arch/arm64/tools/gen-sysreg.awk",
        "arch/arm64/tools/sysreg",
        "arch/arm64/include/generated/asm/sysreg-defs.h",
    );
    for (src_dir, arch_dir, dst_dir) in [
        (
            "include/uapi/asm-generic",
            "arch/arm64/include/uapi/asm",
            "arch/arm64/include/generated/uapi/asm",
        ),
        (
            "include/asm-generic",
            "arch/arm64/include/asm",
            "arch/arm64/include/generated/asm",
        ),
    ] {
        for entry in fs::read_dir(linux_dir.join(src_dir)).expect("readdir asm-generic") {
            let name = entry.expect("entry").file_name();
            if name.to_string_lossy().ends_with(".h")
                && !linux_dir.join(arch_dir).join(&name).is_file()
            {
                let wrapper = format!("#include <asm-generic/{}>\n", name.to_string_lossy());
                fs::write(gen_dir.join(dst_dir).join(&name), wrapper).expect("write wrapper");
            }
        }
    }
    for f in [
        "bounds.h",
        "timeconst.h",
        "compile.h",
        "utsrelease.h",
        "utsversion.h",
    ] {
        fs::copy(
            linux_dir.join("include/generated").join(f),
            gen_dir.join("include/generated").join(f),
        )
        .expect("copy generated header");
    }
    fs::copy(
        linux_dir.join("include/generated/uapi/linux/version.h"),
        gen_dir.join("include/generated/uapi/linux/version.h"),
    )
    .expect("copy version.h");
    fs::write(
        gen_dir.join("include/generated/autoconf.h"),
        ARM64_AUTOCONF_H,
    )
    .expect("autoconf.h");
    fs::write(
        gen_dir.join("include/generated/asm-offsets.h"),
        ARM64_ASM_OFFSETS_H,
    )
    .expect("asm-offsets.h");

    let utiny = utiny_bin();
    let mut total_bytes = 0u64;
    let mut matched_syms = 0usize;
    let wall_start = Instant::now();
    for (idx, tu) in ARM64_LINUX_TUS.iter().enumerate() {
        let stem = Path::new(tu).file_stem().unwrap().to_string_lossy();
        let manifest = format!(
            r#"{{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11-native/0.5",
  "std": "gnu11",
  "target": "native",
  "target_triple": "{AARCH64_TRIPLE}",
  "stdlib": false,
  "files": ["{tu}"],
  "include_dirs": [
    "gen/arch/arm64/include/generated",
    "gen/arch/arm64/include/generated/uapi",
    "gen/include",
    "arch/arm64/include",
    "arch/arm64/include/uapi",
    "include",
    "include/uapi"
  ],
  "forced_includes": [
    "include/linux/compiler-version.h",
    "include/linux/kconfig.h",
    "include/linux/compiler_types.h"
  ],
  "defines": {{
    "__KERNEL__": "1",
    "__aarch64__": "1",
    "KBUILD_MODNAME": "\"arm64_{stem}\"",
    "KBUILD_BASENAME": "\"arm64_{stem}\""
  }}
}}
"#
        );
        let manifest_path = stage.join(format!("p_{idx}.json"));
        fs::write(&manifest_path, manifest).expect("write manifest");
        let u_obj = tmp.path(&format!("u_{idx}_{stem}.o"));
        let c_obj = tmp.path(&format!("c_{idx}_{stem}.o"));

        let u_build = run_cmd(
            {
                let mut c = Command::new(utiny);
                c.current_dir(&stage)
                    .args(["build", "--manifest"])
                    .arg(&manifest_path)
                    .args([
                        "--target",
                        "native",
                        "--emit",
                        "obj",
                        "--opt-level",
                        "2",
                        "--out",
                    ])
                    .arg(&u_obj);
                c
            },
            &format!("utiny arm64 linux {tu}"),
        );
        assert_build_ok(&format!("utiny arm64 linux {tu}"), &u_build);
        check_elf64_aarch64(&u_obj);
        total_bytes += fs::metadata(&u_obj).expect("stat obj").len();

        let c_build = run_cmd(
            {
                let mut c = Command::new("clang-18");
                c.current_dir(&stage)
                    .args([
                        "-target",
                        "aarch64-linux-gnu",
                        "-std=gnu11",
                        "-O2",
                        "-ffreestanding",
                        "-nostdinc",
                        "-D__KERNEL__=1",
                        "-D__aarch64__=1",
                        &format!("-DKBUILD_MODNAME=\"arm64_{stem}\""),
                        &format!("-DKBUILD_BASENAME=\"arm64_{stem}\""),
                        "-Igen/arch/arm64/include/generated",
                        "-Igen/arch/arm64/include/generated/uapi",
                        "-Igen/include",
                        "-Iarch/arm64/include",
                        "-Iarch/arm64/include/uapi",
                        "-Iinclude",
                        "-Iinclude/uapi",
                        "-include",
                        "include/linux/compiler-version.h",
                        "-include",
                        "include/linux/kconfig.h",
                        "-include",
                        "include/linux/compiler_types.h",
                        "-c",
                        tu,
                        "-o",
                    ])
                    .arg(&c_obj);
                c
            },
            &format!("clang arm64 linux {tu}"),
        );
        assert_build_ok(&format!("clang arm64 linux {tu}"), &c_build);

        let u_syms = defined_global_symbols(&u_obj);
        let c_syms = defined_global_symbols(&c_obj);
        assert_eq!(
            u_syms, c_syms,
            "defined global symbols mismatch for {tu}\nutiny={u_syms:?}\nclang={c_syms:?}"
        );
        matched_syms += u_syms.len();
    }
    println!(
        "TEST-V2-W11-11C-ARM64-LINUX-01: tus={}/{} total_bytes={} matched_global_syms={} wall={:.2}s",
        ARM64_LINUX_TUS.len(),
        ARM64_LINUX_TUS.len(),
        total_bytes,
        matched_syms,
        wall_start.elapsed().as_secs_f64()
    );
}

// TEST-V2-W11-11C-POLYGLOT5-01
#[test]
fn test_v2_w11_11c_polyglot5_with_plugin_rust() {
    let tmp = TempDir::new("polyglot5");
    let so = plugin_so_path();
    let utiny = utiny_bin();

    let main_c = r#"#include <stdint.h>
#include <stdio.h>

extern int32_t cpp_transform(int32_t x);
extern int32_t rs_plugin_mix(int32_t x);
extern int32_t go_delta(int32_t x);
extern int64_t py_kernel(int64_t x);

int32_t c_leaf_bonus(int32_t a, int32_t b) {
    return a * 2 + b + 5;
}

int main(void) {
    int32_t v1 = cpp_transform(11);
    int32_t v2 = rs_plugin_mix(v1);
    int32_t v3 = go_delta(v2);
    int64_t v4 = py_kernel((int64_t)v3);
    printf("W11C_POLY5 v1=%d v2=%d v3=%d v4=%lld\n", v1, v2, v3, (long long)v4);
    return 0;
}
"#;
    let calc_cpp = r#"#include <stdint.h>
extern "C" int32_t c_leaf_bonus(int32_t a, int32_t b);
extern "C" int32_t cpp_transform(int32_t x) {
    int32_t acc = 0;
    for (int32_t i = 0; i < 3; ++i) {
        acc += c_leaf_bonus(x + i, i * 2);
    }
    return acc;
}
"#;
    let rs_lib = r#"#[unsafe(no_mangle)]
pub extern "C" fn rs_plugin_mix(x: i32) -> i32 {
    let arr = [3i32, 5, 7, 11];
    let mut acc = x;
    for (i, &w) in arr.iter().enumerate() {
        acc = acc.wrapping_add(w * (i as i32 + 1));
    }
    acc * 2 - 9
}
"#;
    let go_src = r#"package main

import "C"

//export go_delta
func go_delta(x C.int) C.int {
	return x + 17
}

func main() {}
"#;
    let py_src = r#"def py_kernel(x: int) -> int:
    return x * 3 + 13
"#;

    let c_path = tmp.write("main.c", main_c);
    let cpp_path = tmp.write("calc.cpp", calc_cpp);
    let rs_path = tmp.write("lib.rs", rs_lib);
    tmp.write("offset.go", go_src);
    tmp.write("go.mod", "module w11c_go_mod\n\ngo 1.22\n");
    let py_path = tmp.write("hot.py", py_src);

    tmp.write(
        "c.json",
        &format!(r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"{HOST_TRIPLE}","stdlib":true,"files":["main.c"]}}"#),
    );
    tmp.write(
        "cpp.json",
        &format!(r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"cpp20/0.1","target":"native","target_triple":"{HOST_TRIPLE}","stdlib":true,"files":["calc.cpp"]}}"#),
    );
    tmp.write(
        "go.json",
        &format!(r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"go1/0.3","target":"native","target_triple":"{HOST_TRIPLE}","stdlib":true,"files":["offset.go"]}}"#),
    );
    tmp.write(
        "py.json",
        &format!(r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"py3/0.1","target":"native","target_triple":"{HOST_TRIPLE}","stdlib":true,"files":["hot.py"]}}"#),
    );

    let c_obj = tmp.path("c_utiny.o");
    let cpp_obj = tmp.path("cpp_utiny.o");
    let rs_a = tmp.path("librs_utiny.a");
    let go_a = tmp.path("libgo_utiny.a");
    let py_obj = tmp.path("py_utiny.o");
    let utiny_exe = tmp.path("poly5_utiny");

    assert_build_ok(
        "poly5 c utiny",
        &run_cmd(
            {
                let mut c = Command::new(utiny);
                c.current_dir(&tmp.0)
                    .args([
                        "build",
                        "--manifest",
                        "c.json",
                        "--target",
                        "native",
                        "--emit",
                        "obj",
                        "--opt-level",
                        "2",
                        "--out",
                    ])
                    .arg(&c_obj);
                c
            },
            "utiny c obj",
        ),
    );
    assert_build_ok(
        "poly5 cpp utiny",
        &run_cmd(
            {
                let mut c = Command::new(utiny);
                c.current_dir(&tmp.0)
                    .args([
                        "build",
                        "--manifest",
                        "cpp.json",
                        "--target",
                        "native",
                        "--emit",
                        "obj",
                        "--opt-level",
                        "2",
                        "--out",
                    ])
                    .arg(&cpp_obj);
                c
            },
            "utiny cpp obj",
        ),
    );
    assert_build_ok(
        "poly5 rust plugin staticlib",
        &run_cmd(
            {
                let mut c = Command::new("rustc");
                c.args([
                    NIGHTLY_TOOLCHAIN,
                    "--edition=2024",
                    "-C",
                    "panic=abort",
                    "-C",
                    "opt-level=2",
                    &format!("-Zcodegen-backend={}", so.display()),
                    "--crate-type=staticlib",
                    "--crate-name=w11c_rs_mod",
                ])
                .arg(&rs_path)
                .arg("-o")
                .arg(&rs_a);
                c
            },
            "rustc plugin staticlib",
        ),
    );
    assert_build_ok(
        "poly5 go utiny",
        &run_cmd(
            {
                let mut c = Command::new(utiny);
                c.current_dir(&tmp.0)
                    .args([
                        "build",
                        "--manifest",
                        "go.json",
                        "--target",
                        "native",
                        "--emit",
                        "staticlib",
                        "--opt-level",
                        "2",
                        "--out",
                    ])
                    .arg(&go_a);
                c
            },
            "utiny go staticlib",
        ),
    );
    assert_build_ok(
        "poly5 py utiny",
        &run_cmd(
            {
                let mut c = Command::new(utiny);
                c.current_dir(&tmp.0)
                    .args([
                        "build",
                        "--manifest",
                        "py.json",
                        "--target",
                        "native",
                        "--emit",
                        "obj",
                        "--opt-level",
                        "2",
                        "--out",
                    ])
                    .arg(&py_obj);
                c
            },
            "utiny py obj",
        ),
    );
    assert_build_ok(
        "poly5 link utiny",
        &run_cmd(
            {
                let mut c = Command::new("clang++");
                c.arg(&c_obj)
                    .arg(&cpp_obj)
                    .arg(&py_obj)
                    .arg(&rs_a)
                    .arg(&go_a)
                    .args(["-lpthread", "-lm", "-ldl", "-o"])
                    .arg(&utiny_exe);
                c
            },
            "link poly5 utiny",
        ),
    );

    // Reference build with stock clang / clang++ / rustc / go + CPython oracle for py_kernel.
    let ref_c_obj = tmp.path("c_ref.o");
    let ref_cpp_obj = tmp.path("cpp_ref.o");
    let ref_rs_a = tmp.path("librs_ref.a");
    let ref_go_a = tmp.path("libgo_ref.a");
    let py_ref_c = tmp.write(
        "py_ref.c",
        "#include <stdint.h>\nint64_t py_kernel(int64_t x) { return x * 3 + 13; }\n",
    );
    let ref_py_obj = tmp.path("py_ref.o");
    let ref_exe = tmp.path("poly5_ref");

    assert_build_ok(
        "poly5 ref c",
        &run_cmd(
            {
                let mut c = Command::new("clang-18");
                c.args(["-std=c11", "-O2", "-c"])
                    .arg(&c_path)
                    .arg("-o")
                    .arg(&ref_c_obj);
                c
            },
            "clang ref c",
        ),
    );
    assert_build_ok(
        "poly5 ref cpp",
        &run_cmd(
            {
                let mut c = Command::new("clang++-18");
                c.args(["-std=c++20", "-O2", "-c"])
                    .arg(&cpp_path)
                    .arg("-o")
                    .arg(&ref_cpp_obj);
                c
            },
            "clang++ ref cpp",
        ),
    );
    assert_build_ok(
        "poly5 ref rust",
        &run_cmd(
            {
                let mut c = Command::new("rustc");
                c.args([
                    NIGHTLY_TOOLCHAIN,
                    "--edition=2024",
                    "-C",
                    "panic=abort",
                    "-C",
                    "opt-level=2",
                    "--crate-type=staticlib",
                    "--crate-name=w11c_rs_mod",
                ])
                .arg(&rs_path)
                .arg("-o")
                .arg(&ref_rs_a);
                c
            },
            "stock rustc staticlib",
        ),
    );
    assert_build_ok(
        "poly5 ref go",
        &run_cmd(
            {
                let mut c = Command::new("go");
                c.current_dir(&tmp.0)
                    .env("CGO_ENABLED", "1")
                    .args(["build", "-buildmode=c-archive", "-o"])
                    .arg(&ref_go_a)
                    .arg("offset.go");
                c
            },
            "go c-archive ref",
        ),
    );
    assert_build_ok(
        "poly5 ref py shim",
        &run_cmd(
            {
                let mut c = Command::new("clang-18");
                c.args(["-std=c11", "-O2", "-c"])
                    .arg(&py_ref_c)
                    .arg("-o")
                    .arg(&ref_py_obj);
                c
            },
            "clang py_ref",
        ),
    );
    assert_build_ok(
        "poly5 ref link",
        &run_cmd(
            {
                let mut c = Command::new("clang++");
                c.arg(&ref_c_obj)
                    .arg(&ref_cpp_obj)
                    .arg(&ref_py_obj)
                    .arg(&ref_rs_a)
                    .arg(&ref_go_a)
                    .args(["-lpthread", "-lm", "-ldl", "-o"])
                    .arg(&ref_exe);
                c
            },
            "link poly5 ref",
        ),
    );

    let out_utiny = run_cmd(Command::new(&utiny_exe), "run poly5 utiny");
    let out_ref = run_cmd(Command::new(&ref_exe), "run poly5 ref");
    assert_stdout_byte_identical("polyglot5", &out_utiny, &out_ref);

    let stdout_s = String::from_utf8_lossy(&out_utiny.stdout);
    let v3_str = stdout_s
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("v3="))
        .expect("v3 field in polyglot5 stdout");
    let v3_val: i64 = v3_str.parse().expect("parse v3");
    // Cross-check py_kernel against CPython directly.
    let py_check = run_cmd(
        {
            let mut c = Command::new("python3");
            c.args([
                "-c",
                &format!(
                    "ns={{}}; exec(open({:?}).read(), ns); print(ns['py_kernel']({v3_val}))",
                    py_path.to_string_lossy()
                ),
            ]);
            c
        },
        "python3 oracle",
    );
    assert_build_ok("python3 oracle", &py_check);
    let py_val = String::from_utf8_lossy(&py_check.stdout).trim().to_owned();
    assert!(
        stdout_s.contains(&format!("v4={py_val}")),
        "polyglot5 v4 mismatch vs CPython: stdout={stdout_s} py={py_val}"
    );
    println!("TEST-V2-W11-11C-POLYGLOT5-01: {}", stdout_s.trim());
}
