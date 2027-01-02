//! Wave 12 Track 12C heavy C corpora, ARM64 Linux v6.6.70 (54 TUs), and opt-in Rust Cross-LTO:
//! - `TEST-V2-W12-12C-TINYCC-01`: TinyCC (`release_0_9_27`) 4-way compiler-compiles-compiler
//!   (`clang-18`, `utiny` x86_64, `aarch64-linux-gnu-gcc`, `utiny` ARM64 under `qemu-aarch64-static`).
//! - `TEST-V2-W12-12C-LIBPNG-01`: `libpng v1.6.59` (15 core `.c`) + `zlib v1.3.1` (15 `.c`)
//!   4-way PNG encode -> decode -> filter/CRC/pixel round-trip (`BYTE_IDENTICAL` stdout & PNG SHA256).
//! - `TEST-V2-W12-12C-ARM64-LINUX-01`: 54 real ARM64 Linux v6.6.70 TUs (`arch/arm64/{lib,mm,kernel}`
//!   + `lib/` + `mm/` + `kernel/`) compiled to `ELF64 EM_AARCH64` with exact defined global symbol
//!     set parity vs `clang-18 -target aarch64-linux-gnu`.
//! - `TEST-V2-W12-12C-RUST-LTO-01`: `utiny build --lto` with opt-in `UTINY_RUST_CODEGEN_BACKEND`
//!   and `UTINY_RUST_TOOLCHAIN` linking C11 + Rust via genuine LLVM-18 Cross-LTO.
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

use utiny_base::hash::sha256_hex;

const HOST_TRIPLE: &str = "x86_64-unknown-linux-gnu";
const AARCH64_TRIPLE: &str = "aarch64-unknown-linux-gnu";
const AARCH64_GCC: &str = "aarch64-linux-gnu-gcc";
const AARCH64_SYSROOT: &str = "/usr/aarch64-linux-gnu";
const NIGHTLY_TOOLCHAIN: &str = "+nightly-2026-12-28";

const LIBPNG_SOURCES: &[&str] = &[
    "png.c",
    "pngerror.c",
    "pngget.c",
    "pngmem.c",
    "pngpread.c",
    "pngread.c",
    "pngrio.c",
    "pngrtran.c",
    "pngrutil.c",
    "pngset.c",
    "pngtrans.c",
    "pngwio.c",
    "pngwrite.c",
    "pngwtran.c",
    "pngwutil.c",
];

const ZLIB_SOURCES: &[&str] = &[
    "adler32.c",
    "compress.c",
    "crc32.c",
    "deflate.c",
    "gzclose.c",
    "gzlib.c",
    "gzread.c",
    "gzwrite.c",
    "infback.c",
    "inffast.c",
    "inflate.c",
    "inftrees.c",
    "trees.c",
    "uncompr.c",
    "zutil.c",
];

const ARM64_LINUX_54_TUS: &[&str] = &[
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
    "arch/arm64/mm/mteswap.c",
    "arch/arm64/mm/pageattr.c",
    "arch/arm64/mm/trans_pgd.c",
    "arch/arm64/kernel/jump_label.c",
    "arch/arm64/kernel/kaslr.c",
    "arch/arm64/kernel/crash_core.c",
    "arch/arm64/kernel/crash_dump.c",
    "arch/arm64/kernel/return_address.c",
    "arch/arm64/kernel/io.c",
    "arch/arm64/kernel/cpu_ops.c",
    "arch/arm64/kernel/smp_spin_table.c",
    "lib/argv_split.c",
    "lib/base64.c",
    "lib/bcd.c",
    "lib/bsearch.c",
    "lib/clz_ctz.c",
    "lib/clz_tab.c",
    "lib/cmdline.c",
    "lib/ctype.c",
    "lib/dec_and_lock.c",
    "lib/find_bit.c",
    "lib/hexdump.c",
    "lib/kasprintf.c",
    "lib/kstrtox.c",
    "lib/list_sort.c",
    "lib/llist.c",
    "lib/memweight.c",
    "lib/rbtree.c",
    "lib/refcount.c",
    "lib/sort.c",
    "lib/string.c",
    "lib/string_helpers.c",
    "lib/uuid.c",
    "mm/init-mm.c",
    "mm/early_ioremap.c",
    "mm/interval_tree.c",
    "mm/mmzone.c",
    "mm/util.c",
    "kernel/extable.c",
    "kernel/notifier.c",
    "kernel/range.c",
    "kernel/resource.c",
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
            "utiny-w12c-{tag}-{}-{}",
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

fn run_qemu(cmd_path: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new("qemu-aarch64-static");
    cmd.arg("-L").arg(AARCH64_SYSROOT).arg(cmd_path).args(args);
    run_cmd(cmd, &format!("qemu {}", cmd_path.display()))
}

fn json_string_array(items: &[&str]) -> String {
    let inner: Vec<String> = items.iter().map(|s| format!("\"{s}\"")).collect();
    format!("[{}]", inner.join(", "))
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

const TINYCC_WORKLOAD_C: &str = r#"#include <stdarg.h>
extern int printf(const char *fmt, ...);

#define MAKE_TAG(a, b) (((a) << 4) | (b))
#define PASTE(x, y) x##y
#define STR_INNER(x) #x
#define STR(x) STR_INNER(x)

typedef struct Bits {
    unsigned int tag : 4;
    unsigned int mode : 3;
    unsigned int val : 9;
    int bias : 8;
} Bits;

typedef union Data {
    Bits bits;
    unsigned int raw;
    double dval;
} Data;

typedef int (*bin_fn)(int, int);

static int op_add(int a, int b) { return a + b; }
static int op_mul(int a, int b) { return a * b - 3; }
static int op_xor(int a, int b) { return (a ^ b) + 7; }

static int PASTE(fib_, rec)(int n) {
    if (n <= 1) return n;
    return fib_rec(n - 1) + fib_rec(n - 2);
}

static int sum_varargs(int count, ...) {
    va_list ap;
    int acc = 0;
    int i;
    va_start(ap, count);
    for (i = 0; i < count; i++) {
        acc = acc * 3 + va_arg(ap, int);
    }
    va_end(ap);
    return acc;
}

int main(void) {
    bin_fn ops[3] = { op_add, op_mul, op_xor };
    int acc = 11;
    int i;
    Data d;
    d.bits.tag = MAKE_TAG(0, 6);
    d.bits.mode = 5;
    d.bits.val = 277;
    d.bits.bias = -14;
    for (i = 0; i < 6; i++) {
        acc = ops[i % 3](acc, i + 4);
    }
    int fb = fib_rec(11);
    int va = sum_varargs(5, 3, 7, 11, 13, 19);
    Data f;
    f.dval = (double)fb * 2.5 + (double)(acc % 41) * 0.25;
    int fp_scaled = (int)(f.dval * 100.0);
    printf("tcc=%s acc=%d fb=%d va=%d fp=%d bits=%u:%d raw=%u\n",
           STR(TCC_SELFHOST), acc, fb, va, fp_scaled,
           (unsigned int)d.bits.val, d.bits.bias, (unsigned int)(d.raw & 0x7Fu));
    return 0;
}
"#;

// TEST-V2-W12-12C-TINYCC-01
#[test]
fn test_v2_w12_12c_tinycc_4way_compiler_compiles_compiler() {
    let tcc_dir = corpus_dir().join("tinycc");
    assert!(
        tcc_dir.join("tcc.c").is_file(),
        "missing external tinycc corpus at {} (run `bash scripts/corpus/fetch-corpus.sh tinycc`)",
        tcc_dir.display()
    );
    let tmp = TempDir::new("tinycc");
    let manifest_x86 = format!(
        r#"{{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11-native/0.5",
  "std": "gnu11",
  "target": "native",
  "target_triple": "{HOST_TRIPLE}",
  "stdlib": true,
  "files": ["tcc.c"],
  "include_dirs": [],
  "defines": {{
    "ONE_SOURCE": "1",
    "_GNU_SOURCE": "1",
    "CONFIG_TCCDIR": "\"/tmp/tcc\""
  }}
}}
"#
    );
    let manifest_arm64 = format!(
        r#"{{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11-native/0.5",
  "std": "gnu11",
  "target": "native",
  "target_triple": "{AARCH64_TRIPLE}",
  "stdlib": true,
  "files": ["tcc.c"],
  "include_dirs": [],
  "defines": {{
    "ONE_SOURCE": "1",
    "_GNU_SOURCE": "1",
    "CONFIG_TCCDIR": "\"/tmp/tcc\""
  }}
}}
"#
    );

    let stage = |sub: &str, manifest: Option<&str>| {
        let dir = tmp.path(sub);
        copy_dir_recursive(&tcc_dir, &dir);
        fs::write(dir.join("config.h"), "#define TCC_VERSION \"0.9.27\"\n").expect("config.h");
        if let Some(m) = manifest {
            fs::write(dir.join("project.json"), m).expect("project.json");
        }
        dir
    };

    let x86_ref_dir = stage("x86_ref", None);
    let x86_utiny_dir = stage("x86_utiny", Some(&manifest_x86));
    let arm64_ref_dir = stage("arm64_ref", None);
    let arm64_utiny_dir = stage("arm64_utiny", Some(&manifest_arm64));
    let workload_c = tmp.write("workload.c", TINYCC_WORKLOAD_C);
    let utiny = utiny_bin();

    let ref_x86_tcc = x86_ref_dir.join("tcc_ref_x86");
    let utiny_x86_tcc = x86_utiny_dir.join("tcc_utiny_x86");
    let ref_arm64_tcc = arm64_ref_dir.join("tcc_ref_arm64");
    let utiny_arm64_tcc = arm64_utiny_dir.join("tcc_utiny_arm64");

    let wall_start = Instant::now();
    let ((b_rx, d_rx), (b_ux, d_ux), (b_ra, d_ra), (b_ua, d_ua)) = std::thread::scope(|s| {
        let h_rx = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new("clang-18");
            cmd.current_dir(&x86_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DONE_SOURCE=1",
                    "-D_GNU_SOURCE=1",
                    "-DCONFIG_TCCDIR=\"/tmp/tcc\"",
                    "tcc.c",
                    "-lm",
                    "-ldl",
                    "-o",
                ])
                .arg(&ref_x86_tcc);
            (run_cmd(cmd, "clang-18 tinycc x86_64"), t.elapsed())
        });
        let h_ux = s.spawn(|| {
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
                .arg(&utiny_x86_tcc)
                .args(["-l", "m", "-l", "dl"]);
            (run_cmd(cmd, "utiny tinycc x86_64"), t.elapsed())
        });
        let h_ra = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(AARCH64_GCC);
            cmd.current_dir(&arm64_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DONE_SOURCE=1",
                    "-D_GNU_SOURCE=1",
                    "-DCONFIG_TCCDIR=\"/tmp/tcc\"",
                    "tcc.c",
                    "-lm",
                    "-ldl",
                    "-o",
                ])
                .arg(&ref_arm64_tcc);
            (
                run_cmd(cmd, "aarch64-linux-gnu-gcc tinycc arm64"),
                t.elapsed(),
            )
        });
        let h_ua = s.spawn(|| {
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
                .arg(&utiny_arm64_tcc)
                .args(["-l", "m", "-l", "dl"]);
            (run_cmd(cmd, "utiny tinycc arm64"), t.elapsed())
        });
        (
            h_rx.join().expect("rx"),
            h_ux.join().expect("ux"),
            h_ra.join().expect("ra"),
            h_ua.join().expect("ua"),
        )
    });
    assert_build_ok("tinycc ref x86_64", &b_rx);
    assert_build_ok("tinycc utiny x86_64", &b_ux);
    assert_build_ok("tinycc ref arm64", &b_ra);
    assert_build_ok("tinycc utiny arm64", &b_ua);
    check_elf64_aarch64(&utiny_arm64_tcc);

    let tcc_inc = tcc_dir.join("include");
    let tcc_inc_flag = format!("-I{}", tcc_inc.display());
    let va_list_c = tcc_dir.join("lib/va_list.c");

    let run_x86_tcc = |label: &str, tcc: &Path, stem: &str| -> Output {
        let obj = tmp.path(&format!("{stem}.o"));
        let va_obj = tmp.path(&format!("{stem}_va.o"));
        let bin = tmp.path(stem);
        let c_out = run_cmd(
            {
                let mut c = Command::new(tcc);
                c.args([&tcc_inc_flag, "-c"])
                    .arg(&workload_c)
                    .arg("-o")
                    .arg(&obj);
                c
            },
            &format!("{label} compile workload"),
        );
        assert_build_ok(&format!("{label} compile workload"), &c_out);
        let va_out = run_cmd(
            {
                let mut c = Command::new(tcc);
                c.args([&tcc_inc_flag, "-c"])
                    .arg(&va_list_c)
                    .arg("-o")
                    .arg(&va_obj);
                c
            },
            &format!("{label} compile va_list.c"),
        );
        assert_build_ok(&format!("{label} compile va_list.c"), &va_out);
        let l_out = run_cmd(
            {
                let mut c = Command::new("clang-18");
                c.arg(&obj).arg(&va_obj).arg("-o").arg(&bin);
                c
            },
            &format!("{label} link workload"),
        );
        assert_build_ok(&format!("{label} link workload"), &l_out);
        run_cmd(Command::new(&bin), &format!("{label} run workload"))
    };

    let run_arm64_tcc = |label: &str, tcc: &Path, stem: &str| -> Output {
        let obj = tmp.path(&format!("{stem}.o"));
        let bin = tmp.path(stem);
        let c_out = run_qemu(
            tcc,
            &[
                &tcc_inc_flag,
                "-c",
                workload_c.to_str().unwrap(),
                "-o",
                obj.to_str().unwrap(),
            ],
        );
        assert_build_ok(&format!("{label} compile workload"), &c_out);
        check_elf64_aarch64(&obj);
        let l_out = run_cmd(
            {
                let mut c = Command::new(AARCH64_GCC);
                c.arg("-no-pie").arg(&obj).arg("-o").arg(&bin);
                c
            },
            &format!("{label} link workload"),
        );
        assert_build_ok(&format!("{label} link workload"), &l_out);
        run_qemu(&bin, &[])
    };

    let out_rx = run_x86_tcc("tcc ref x86_64", &ref_x86_tcc, "w_rx");
    let out_ux = run_x86_tcc("tcc utiny x86_64", &utiny_x86_tcc, "w_ux");
    let out_ra = run_arm64_tcc("tcc ref arm64", &ref_arm64_tcc, "w_ra");
    let out_ua = run_arm64_tcc("tcc utiny arm64", &utiny_arm64_tcc, "w_ua");

    assert_stdout_byte_identical("tinycc x86_64", &out_ux, &out_rx);
    assert_stdout_byte_identical("tinycc arm64", &out_ua, &out_ra);
    assert_stdout_byte_identical("tinycc x86_64 vs arm64", &out_ua, &out_ux);
    println!(
        "TEST-V2-W12-12C-TINYCC-01: wall={:.2}s ref_x86={:.2}s utiny_x86={:.2}s ref_arm64={:.2}s utiny_arm64={:.2}s stdout={}",
        wall_start.elapsed().as_secs_f64(),
        d_rx.as_secs_f64(),
        d_ux.as_secs_f64(),
        d_ra.as_secs_f64(),
        d_ua.as_secs_f64(),
        String::from_utf8_lossy(&out_ux.stdout).trim()
    );
}

const LIBPNG_DRIVER_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "png.h"

typedef struct MemBuf {
    uint8_t *data;
    size_t len;
    size_t cap;
    size_t read_pos;
} MemBuf;

static void mem_write_fn(png_structp png_ptr, png_bytep data, png_size_t length) {
    MemBuf *mb = (MemBuf *)png_get_io_ptr(png_ptr);
    if (mb->len + length > mb->cap) {
        size_t ncap = mb->cap ? mb->cap * 2 : 1024;
        while (ncap < mb->len + length) ncap *= 2;
        uint8_t *nd = (uint8_t *)realloc(mb->data, ncap);
        if (!nd) png_error(png_ptr, "oom");
        mb->data = nd;
        mb->cap = ncap;
    }
    memcpy(mb->data + mb->len, data, length);
    mb->len += length;
}

static void mem_flush_fn(png_structp png_ptr) { (void)png_ptr; }

static void mem_read_fn(png_structp png_ptr, png_bytep data, png_size_t length) {
    MemBuf *mb = (MemBuf *)png_get_io_ptr(png_ptr);
    if (mb->read_pos + length > mb->len) png_error(png_ptr, "eof");
    memcpy(data, mb->data + mb->read_pos, length);
    mb->read_pos += length;
}

static uint32_t fnv1a(const uint8_t *p, size_t n) {
    uint32_t h = 2166136261u;
    for (size_t i = 0; i < n; i++) {
        h ^= p[i];
        h *= 16777619u;
    }
    return h;
}

int main(int argc, char **argv) {
    const int W = 32, H = 24;
    uint8_t src[24][32 * 4];
    for (int y = 0; y < H; y++) {
        for (int x = 0; x < W; x++) {
            src[y][x * 4 + 0] = (uint8_t)((x * 7 + y * 3) & 255);
            src[y][x * 4 + 1] = (uint8_t)((x * 5 + y * 11 + 17) & 255);
            src[y][x * 4 + 2] = (uint8_t)(((x ^ y) * 13 + 9) & 255);
            src[y][x * 4 + 3] = (uint8_t)((x + y) % 2 == 0 ? 255 : 200);
        }
    }

    MemBuf mb = {0, 0, 0, 0};
    png_structp wp = png_create_write_struct(PNG_LIBPNG_VER_STRING, NULL, NULL, NULL);
    png_infop wi = png_create_info_struct(wp);
    if (setjmp(png_jmpbuf(wp))) return 2;
    png_set_write_fn(wp, &mb, mem_write_fn, mem_flush_fn);
    png_set_compression_level(wp, 6);
    png_set_filter(wp, 0, PNG_ALL_FILTERS);
    png_set_IHDR(wp, wi, (png_uint_32)W, (png_uint_32)H, 8,
                 PNG_COLOR_TYPE_RGBA, PNG_INTERLACE_NONE,
                 PNG_COMPRESSION_TYPE_DEFAULT, PNG_FILTER_TYPE_DEFAULT);
    png_bytep wrows[24];
    for (int y = 0; y < H; y++) wrows[y] = src[y];
    png_set_rows(wp, wi, wrows);
    png_write_png(wp, wi, PNG_TRANSFORM_IDENTITY, NULL);
    png_destroy_write_struct(&wp, &wi);

    if (argc > 1) {
        FILE *f = fopen(argv[1], "wb");
        if (!f) return 3;
        fwrite(mb.data, 1, mb.len, f);
        fclose(f);
    }

    png_structp rp = png_create_read_struct(PNG_LIBPNG_VER_STRING, NULL, NULL, NULL);
    png_infop ri = png_create_info_struct(rp);
    if (setjmp(png_jmpbuf(rp))) return 4;
    png_set_read_fn(rp, &mb, mem_read_fn);
    png_read_info(rp, ri);
    png_uint_32 rw = png_get_image_width(rp, ri);
    png_uint_32 rh = png_get_image_height(rp, ri);
    int rb = png_get_bit_depth(rp, ri);
    int rc = png_get_color_type(rp, ri);
    uint8_t dst[24][32 * 4];
    png_bytep rrows[24];
    for (int y = 0; y < H; y++) rrows[y] = dst[y];
    png_read_image(rp, rrows);
    png_read_end(rp, ri);
    png_destroy_read_struct(&rp, &ri, NULL);

    int match = (rw == (png_uint_32)W && rh == (png_uint_32)H &&
                 memcmp(src, dst, sizeof(src)) == 0);
    printf("png=%ux%u b=%d c=%d len=%zu png_fnv=%08x px_fnv=%08x match=%d\n",
           rw, rh, rb, rc, mb.len,
           fnv1a(mb.data, mb.len),
           fnv1a((const uint8_t *)dst, sizeof(dst)),
           match);
    free(mb.data);
    return match ? 0 : 5;
}
"#;

// TEST-V2-W12-12C-LIBPNG-01
#[test]
fn test_v2_w12_12c_libpng_zlib_4way_differential() {
    let png_dir = corpus_dir().join("libpng");
    let zlib_dir = corpus_dir().join("zlib");
    assert!(
        png_dir.join("png.c").is_file() && zlib_dir.join("deflate.c").is_file(),
        "missing external libpng/zlib corpus"
    );
    let tmp = TempDir::new("libpng");
    let mut all_files: Vec<&str> = Vec::with_capacity(31);
    all_files.extend_from_slice(LIBPNG_SOURCES);
    all_files.extend_from_slice(ZLIB_SOURCES);
    all_files.push("driver.c");
    let files_json = json_string_array(&all_files);

    let stage = |sub: &str, triple: Option<&str>| {
        let dir = tmp.path(sub);
        copy_dir_recursive(&png_dir, &dir);
        fs::copy(
            dir.join("scripts/pnglibconf.h.prebuilt"),
            dir.join("pnglibconf.h"),
        )
        .expect("pnglibconf.h");
        for f in ZLIB_SOURCES {
            fs::copy(zlib_dir.join(f), dir.join(f)).expect("copy zlib .c");
        }
        for h in [
            "zlib.h",
            "zconf.h",
            "zutil.h",
            "deflate.h",
            "inflate.h",
            "inftrees.h",
            "inffast.h",
            "inffixed.h",
            "trees.h",
            "crc32.h",
            "gzguts.h",
        ] {
            let hp = zlib_dir.join(h);
            if hp.is_file() {
                fs::copy(&hp, dir.join(h)).expect("copy zlib .h");
            }
        }
        fs::write(dir.join("driver.c"), LIBPNG_DRIVER_C).expect("driver.c");
        if let Some(t) = triple {
            let pj = format!(
                r#"{{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11-native/0.5",
  "std": "gnu11",
  "target": "native",
  "target_triple": "{t}",
  "stdlib": true,
  "files": {files_json},
  "include_dirs": [],
  "defines": {{
    "HAVE_UNISTD_H": "1",
    "PNG_ARM_NEON_OPT": "0"
  }}
}}
"#
            );
            fs::write(dir.join("project.json"), pj).expect("project.json");
        }
        dir
    };

    let x86_ref_dir = stage("x86_ref", None);
    let x86_utiny_dir = stage("x86_utiny", Some(HOST_TRIPLE));
    let arm64_ref_dir = stage("arm64_ref", None);
    let arm64_utiny_dir = stage("arm64_utiny", Some(AARCH64_TRIPLE));
    let utiny = utiny_bin();

    let ref_x86 = x86_ref_dir.join("png_ref_x86");
    let utiny_x86 = x86_utiny_dir.join("png_utiny_x86");
    let ref_arm64 = arm64_ref_dir.join("png_ref_arm64");
    let utiny_arm64 = arm64_utiny_dir.join("png_utiny_arm64");

    let wall_start = Instant::now();
    let ((b_rx, d_rx), (b_ux, d_ux), (b_ra, d_ra), (b_ua, d_ua)) = std::thread::scope(|s| {
        let h_rx = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new("clang-18");
            cmd.current_dir(&x86_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DHAVE_UNISTD_H=1",
                    "-DPNG_ARM_NEON_OPT=0",
                    "-I.",
                ])
                .args(&all_files)
                .args(["-lm", "-o"])
                .arg(&ref_x86);
            (run_cmd(cmd, "clang-18 libpng x86_64"), t.elapsed())
        });
        let h_ux = s.spawn(|| {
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
                .args(["-l", "m"]);
            (run_cmd(cmd, "utiny libpng x86_64"), t.elapsed())
        });
        let h_ra = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(AARCH64_GCC);
            cmd.current_dir(&arm64_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DHAVE_UNISTD_H=1",
                    "-DPNG_ARM_NEON_OPT=0",
                    "-I.",
                ])
                .args(&all_files)
                .args(["-lm", "-o"])
                .arg(&ref_arm64);
            (
                run_cmd(cmd, "aarch64-linux-gnu-gcc libpng arm64"),
                t.elapsed(),
            )
        });
        let h_ua = s.spawn(|| {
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
                .args(["-l", "m"]);
            (run_cmd(cmd, "utiny libpng arm64"), t.elapsed())
        });
        (
            h_rx.join().expect("rx"),
            h_ux.join().expect("ux"),
            h_ra.join().expect("ra"),
            h_ua.join().expect("ua"),
        )
    });
    assert_build_ok("libpng ref x86_64", &b_rx);
    assert_build_ok("libpng utiny x86_64", &b_ux);
    assert_build_ok("libpng ref arm64", &b_ra);
    assert_build_ok("libpng utiny arm64", &b_ua);
    check_elf64_aarch64(&utiny_arm64);

    let png_rx = tmp.path("out_rx.png");
    let png_ux = tmp.path("out_ux.png");
    let png_ra = tmp.path("out_ra.png");
    let png_ua = tmp.path("out_ua.png");

    let out_rx = run_cmd(
        {
            let mut c = Command::new(&ref_x86);
            c.arg(&png_rx);
            c
        },
        "run libpng ref x86_64",
    );
    let out_ux = run_cmd(
        {
            let mut c = Command::new(&utiny_x86);
            c.arg(&png_ux);
            c
        },
        "run libpng utiny x86_64",
    );
    let out_ra = run_qemu(&ref_arm64, &[png_ra.to_str().unwrap()]);
    let out_ua = run_qemu(&utiny_arm64, &[png_ua.to_str().unwrap()]);

    assert_stdout_byte_identical("libpng x86_64", &out_ux, &out_rx);
    assert_stdout_byte_identical("libpng arm64", &out_ua, &out_ra);
    assert_stdout_byte_identical("libpng x86_64 vs arm64", &out_ua, &out_ux);

    let h_rx = sha256_hex(&fs::read(&png_rx).expect("read png_rx"));
    let h_ux = sha256_hex(&fs::read(&png_ux).expect("read png_ux"));
    let h_ra = sha256_hex(&fs::read(&png_ra).expect("read png_ra"));
    let h_ua = sha256_hex(&fs::read(&png_ua).expect("read png_ua"));
    assert_eq!(h_ux, h_rx, "libpng x86_64 encoded PNG SHA256 mismatch");
    assert_eq!(h_ua, h_ra, "libpng arm64 encoded PNG SHA256 mismatch");
    assert_eq!(
        h_ua, h_ux,
        "libpng x86_64 vs arm64 encoded PNG SHA256 mismatch"
    );

    println!(
        "TEST-V2-W12-12C-LIBPNG-01: libpng={} zlib={} wall={:.2}s ref_x86={:.2}s utiny_x86={:.2}s ref_arm64={:.2}s utiny_arm64={:.2}s png_sha256={h_ux} stdout={}",
        LIBPNG_SOURCES.len(),
        ZLIB_SOURCES.len(),
        wall_start.elapsed().as_secs_f64(),
        d_rx.as_secs_f64(),
        d_ux.as_secs_f64(),
        d_ra.as_secs_f64(),
        d_ua.as_secs_f64(),
        String::from_utf8_lossy(&out_ux.stdout).trim()
    );
}

// TEST-V2-W12-12C-ARM64-LINUX-01
#[test]
fn test_v2_w12_12c_arm64_linux_54_tus() {
    let linux_dir = corpus_dir().join("linux");
    assert!(
        linux_dir.join("arch/arm64/tools/gen-cpucaps.awk").is_file(),
        "missing external linux corpus at {}",
        linux_dir.display()
    );
    assert!(ARM64_LINUX_54_TUS.len() >= 40);
    let tmp = TempDir::new("arm64-linux-54");
    let stage = tmp.path("stage");
    let gen_dir = stage.join("gen");
    fs::create_dir_all(stage.join("arch")).expect("mkdir arch");
    fs::create_dir_all(gen_dir.join("include/generated/uapi/linux")).expect("mkdir gen uapi");
    fs::create_dir_all(gen_dir.join("arch/arm64/include/generated/asm")).expect("mkdir gen asm");
    fs::create_dir_all(gen_dir.join("arch/arm64/include/generated/uapi/asm"))
        .expect("mkdir gen uapi asm");

    for d in ["include", "arch/arm64", "lib", "mm", "kernel"] {
        copy_dir_recursive(&linux_dir.join(d), &stage.join(d));
    }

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
    for (idx, tu) in ARM64_LINUX_54_TUS.iter().enumerate() {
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
        "TEST-V2-W12-12C-ARM64-LINUX-01: tus={}/{} total_bytes={} matched_global_syms={} wall={:.2}s",
        ARM64_LINUX_54_TUS.len(),
        ARM64_LINUX_54_TUS.len(),
        total_bytes,
        matched_syms,
        wall_start.elapsed().as_secs_f64()
    );
}

// TEST-V2-W12-12C-RUST-LTO-01
#[test]
fn test_v2_w12_12c_rust_bridge_opt_in_cross_lto() {
    let tmp = TempDir::new("rust-cross-lto");
    let so = plugin_so_path();
    let utiny = utiny_bin();

    tmp.write(
        "c_mod/main.c",
        r#"#include <stdint.h>
#include <stdio.h>

extern int32_t rs_lto_compute(int32_t x, int32_t y);

int32_t c_helper(int32_t v) {
    return v * 3 + 7;
}

int main(void) {
    int32_t r = rs_lto_compute(12, 5);
    printf("cross_lto_v1=%d\n", r);
    return 0;
}
"#,
    );
    tmp.write(
        "rs_mod/src/lib.rs",
        r#"unsafe extern "C" {
    fn c_helper(v: i32) -> i32;
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_lto_compute(x: i32, y: i32) -> i32 {
    let base = unsafe { c_helper(x + y) };
    base * 2 - (x ^ y)
}
"#,
    );
    tmp.write(
        "project.json",
        &format!(
            r#"{{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11/0.3",
  "target": "native",
  "target_triple": "{HOST_TRIPLE}",
  "entry_module": "c_app",
  "stdlib": true,
  "modules": [
    {{
      "id": "c_app",
      "language_profile": "c11/0.3",
      "files": ["c_mod/main.c"]
    }},
    {{
      "id": "rs_kern",
      "language_profile": "rust2024/0.1",
      "files": ["rs_mod/src/lib.rs"]
    }}
  ]
}}
"#
        ),
    );

    let lto_bin = tmp.path("app_lto");
    let stock_bin = tmp.path("app_stock");
    let cache_dir = tmp.path("shared_cache");

    // 1. Fail-closed when UTINY_RUST_CODEGEN_BACKEND points to a missing file.
    let bad_out = run_cmd(
        {
            let mut c = Command::new(utiny);
            c.current_dir(&tmp.0)
                .env("UTINY_RUST_CODEGEN_BACKEND", tmp.path("no-such-plugin.so"))
                .env("UTINY_RUST_TOOLCHAIN", NIGHTLY_TOOLCHAIN)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--lto",
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(tmp.path("bad_lto"));
            c
        },
        "missing UTINY_RUST_CODEGEN_BACKEND",
    );
    assert!(
        !bad_out.status.success(),
        "missing backend path must fail closed"
    );
    assert!(
        String::from_utf8_lossy(&bad_out.stderr).contains("E-NATIVE-TOOLCHAIN-FAILED"),
        "expected E-NATIVE-TOOLCHAIN-FAILED, got:\n{}",
        String::from_utf8_lossy(&bad_out.stderr)
    );

    // 2. Opt-in genuine LLVM-18 Cross-LTO via utiny build --lto.
    let lto_build = run_cmd(
        {
            let mut c = Command::new(utiny);
            c.current_dir(&tmp.0)
                .env("UTINY_RUST_CODEGEN_BACKEND", &so)
                .env("UTINY_RUST_TOOLCHAIN", NIGHTLY_TOOLCHAIN)
                .env("UTINY_CACHE_DIR", &cache_dir)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--lto",
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&lto_bin);
            c
        },
        "utiny build --lto with UTINY_RUST_CODEGEN_BACKEND",
    );
    assert_build_ok("utiny build --lto with plugin", &lto_build);

    // 3. Stock non-LTO build sharing the same cache dir must NOT mix cached artifacts.
    let stock_build = run_cmd(
        {
            let mut c = Command::new(utiny);
            c.current_dir(&tmp.0)
                .env_remove("UTINY_RUST_CODEGEN_BACKEND")
                .env_remove("UTINY_RUST_TOOLCHAIN")
                .env("UTINY_CACHE_DIR", &cache_dir)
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
                .arg(&stock_bin);
            c
        },
        "utiny build stock non-LTO",
    );
    assert_build_ok("utiny build stock non-LTO", &stock_build);

    // 4. Stock --lto (env unset) must still fail closed due to LLVM version skew.
    let skew_build = run_cmd(
        {
            let mut c = Command::new(utiny);
            c.current_dir(&tmp.0)
                .env_remove("UTINY_RUST_CODEGEN_BACKEND")
                .env_remove("UTINY_RUST_TOOLCHAIN")
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--lto",
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(tmp.path("skew_lto"));
            c
        },
        "utiny build --lto stock skew check",
    );
    let skew_stderr = String::from_utf8_lossy(&skew_build.stderr);
    assert!(
        !skew_build.status.success() && skew_stderr.contains("E-NATIVE-TOOLCHAIN-FAILED"),
        "stock --lto must fail closed with E-NATIVE-TOOLCHAIN-FAILED, status={:?}, stderr:\n{skew_stderr}",
        skew_build.status
    );

    let out_lto = run_cmd(Command::new(&lto_bin), "run app_lto");
    let out_stock = run_cmd(Command::new(&stock_bin), "run app_stock");
    assert_stdout_byte_identical("rust cross-lto vs stock", &out_lto, &out_stock);
    assert_eq!(
        String::from_utf8_lossy(&out_lto.stdout).trim(),
        "cross_lto_v1=107"
    );
    println!(
        "TEST-V2-W12-12C-RUST-LTO-01: stdout={} backend={}",
        String::from_utf8_lossy(&out_lto.stdout).trim(),
        so.display()
    );
}
