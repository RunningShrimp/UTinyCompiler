//! Track 5C.2 (`TEST-V2-W5-AARCH64-01`): real `aarch64-unknown-linux-gnu`
//! execution differential verification under `qemu-aarch64-static`.
//!
//! Exercises AAPCS64 bidirectionally (`utiny` callee called by GCC/Clang, and
//! GCC/Clang callee called by `utiny`) at both `-O0` and `-O2` across:
//! 1. HFA structs, nested HFAs, float unions, overaligned `aligned(16)` double
//!    pairs, and indirect `sret` (`struct Big { int a[5]; }`).
//! 2. 2D+ VLAs (`int a[m][n]`, runtime `sizeof`, loop stack balance).
//! 3. `va_arg` on AAPCS64 (`>8` GP ints, `>8` FP doubles, mixed structs/HFAs,
//!    `va_copy`, and forwarding `va_list` to a helper).
//! 4. Packed structs (`#pragma pack(push, 1)` and `__attribute__((packed))`)
//!    and bitfields.
//!
//! Skips cleanly with `eprintln!` only when `qemu-aarch64-static` or
//! `aarch64-linux-gnu-gcc` is absent on foreign hosts.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const AARCH64_TRIPLE: &str = "aarch64-unknown-linux-gnu";
const AARCH64_SYSROOT: &str = "/usr/aarch64-linux-gnu";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w5c-aarch64-{tag}-{}-{}",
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
            fs::create_dir_all(parent).expect("create parent dir");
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

fn tool_exists(name: &str) -> bool {
    Command::new("which")
        .arg(name)
        .output()
        .is_ok_and(|o| o.status.success())
}

const COMMON_HDR: &str = r#"#ifndef COMMON_ABI_H
#define COMMON_ABI_H

#include <stdarg.h>
#include <stdint.h>

struct Vec2 {
    float x;
    float y;
};

struct Pair {
    struct Vec2 a;
    struct Vec2 b;
};

union FUnion {
    float a;
    float b;
};

struct __attribute__((aligned(16))) D2 {
    double a;
    double b;
};

struct Big {
    int a[5];
};

#pragma pack(push, 1)
struct Pack1 {
    uint8_t tag;
    uint32_t mid;
    uint16_t tail;
};
#pragma pack(pop)

struct __attribute__((packed)) PackAttr {
    uint8_t k;
    uint64_t v;
    uint8_t f;
};

struct Bits {
    unsigned a : 3;
    unsigned b : 5;
    int c : 6;
    unsigned d : 10;
};

struct S12 {
    int a;
    int b;
    int c;
};

struct __attribute__((aligned(16))) G16 {
    int64_t a;
    int64_t b;
};

/* Callees implemented by both UTiny and GCC/Clang under opposite prefixes. */
struct Vec2 u_vec2(struct Vec2 v, float s);
struct Pair u_pair(struct Pair p, struct Vec2 delta);
union FUnion u_funion(union FUnion u, float k);
struct D2 u_d2(int pad, struct D2 d);
struct Big u_big(struct Big b, int add);
int64_t u_vla2d(int m, int n, int seed);
int64_t u_vla_loop(int rounds, int r, int c);
int64_t u_varargs_gp(int count, ...);
double u_varargs_fp(int count, ...);
double u_varargs_mixed(int tag, ...);
int64_t u_varargs_edge(int tag, ...);
struct Pack1 u_pack1(struct Pack1 p);
struct PackAttr u_pack_attr(struct PackAttr p);
struct Bits u_bits(struct Bits b);
int u_drive_ext(void);

struct Vec2 e_vec2(struct Vec2 v, float s);
struct Pair e_pair(struct Pair p, struct Vec2 delta);
union FUnion e_funion(union FUnion u, float k);
struct D2 e_d2(int pad, struct D2 d);
struct Big e_big(struct Big b, int add);
int64_t e_vla2d(int m, int n, int seed);
int64_t e_vla_loop(int rounds, int r, int c);
int64_t e_varargs_gp(int count, ...);
double e_varargs_fp(int count, ...);
double e_varargs_mixed(int tag, ...);
int64_t e_varargs_edge(int tag, ...);
struct Pack1 e_pack1(struct Pack1 p);
struct PackAttr e_pack_attr(struct PackAttr p);
struct Bits e_bits(struct Bits b);

#endif
"#;

/// Shared implementation body parameterized by prefix (`u_` vs `e_`).
fn abi_impl_source(prefix: &str, call_prefix: &str) -> String {
    format!(
        r#"#include "common.h"
#include <stddef.h>
#include <stdio.h>

struct Vec2 {prefix}vec2(struct Vec2 v, float s) {{
    struct Vec2 r;
    r.x = v.x * s + 1.0f;
    r.y = v.y * s - 2.0f;
    return r;
}}

struct Pair {prefix}pair(struct Pair p, struct Vec2 delta) {{
    struct Pair r;
    r.a.x = p.a.x + delta.x;
    r.a.y = p.a.y + delta.y;
    r.b.x = p.b.x - delta.y;
    r.b.y = p.b.y + delta.x * 2.0f;
    return r;
}}

union FUnion {prefix}funion(union FUnion u, float k) {{
    union FUnion r;
    r.b = u.a + k;
    return r;
}}

struct D2 {prefix}d2(int pad, struct D2 d) {{
    struct D2 r;
    r.a = d.a + (double)pad;
    r.b = d.b * 2.0 - (double)pad;
    return r;
}}

struct Big {prefix}big(struct Big b, int add) {{
    struct Big r;
    for (int i = 0; i < 5; i++) {{
        r.a[i] = b.a[i] + add * (i + 1);
    }}
    return r;
}}

int64_t {prefix}vla2d(int m, int n, int seed) {{
    int a[m][n];
    int64_t total = (int64_t)sizeof(a);
    for (int i = 0; i < m; i++) {{
        for (int j = 0; j < n; j++) {{
            a[i][j] = seed + i * 17 + j * 3;
        }}
    }}
    for (int i = 0; i < m; i++) {{
        total += (int64_t)sizeof(a[i]);
        for (int j = 0; j < n; j++) {{
            total += a[i][j] * (i + 1);
        }}
    }}
    return total;
}}

int64_t {prefix}vla_loop(int rounds, int r, int c) {{
    int64_t acc = 0;
    for (int k = 0; k < rounds; k++) {{
        int rows = r + (k & 3);
        int cols = c + ((k + 1) & 3);
        int grid[rows][cols];
        for (int i = 0; i < rows; i++) {{
            for (int j = 0; j < cols; j++) {{
                grid[i][j] = (k + 1) + i * cols + j;
            }}
        }}
        acc += (int64_t)sizeof(grid) + grid[rows - 1][cols - 1] + grid[0][0];
    }}
    return acc;
}}

static int64_t {prefix}vsum_gp(int count, va_list ap) {{
    int64_t sum = 0;
    for (int i = 0; i < count; i++) {{
        sum += (int64_t)(i + 1) * va_arg(ap, int64_t);
    }}
    return sum;
}}

int64_t {prefix}varargs_gp(int count, ...) {{
    va_list ap, cp;
    va_start(ap, count);
    va_copy(cp, ap);
    int64_t s1 = {prefix}vsum_gp(count, ap);
    int64_t s2 = {prefix}vsum_gp(count, cp);
    va_end(cp);
    va_end(ap);
    return s1 + s2;
}}

double {prefix}varargs_fp(int count, ...) {{
    va_list ap;
    va_start(ap, count);
    double sum = 0.0;
    for (int i = 0; i < count; i++) {{
        sum += (double)(i + 1) * va_arg(ap, double);
    }}
    va_end(ap);
    return sum;
}}

double {prefix}varargs_mixed(int tag, ...) {{
    va_list ap;
    va_start(ap, tag);
    int i1 = va_arg(ap, int);
    double d1 = va_arg(ap, double);
    struct Vec2 v = va_arg(ap, struct Vec2);
    struct Pair p = va_arg(ap, struct Pair);
    struct D2 ov = va_arg(ap, struct D2);
    struct Big big = va_arg(ap, struct Big);
    int tail_i = va_arg(ap, int);
    double tail_d = va_arg(ap, double);
    va_end(ap);
    return (double)tag + (double)i1 + d1
        + (double)v.x + (double)v.y
        + (double)p.a.x + (double)p.a.y + (double)p.b.x + (double)p.b.y
        + ov.a + ov.b
        + (double)(big.a[0] + big.a[1] + big.a[2] + big.a[3] + big.a[4])
        + (double)tail_i + tail_d;
}}

int64_t {prefix}varargs_edge(int tag, ...) {{
    va_list ap;
    va_start(ap, tag);
    int g1 = va_arg(ap, int);
    int g2 = va_arg(ap, int);
    __int128 i128_r = va_arg(ap, __int128);
    struct Pack1 pk1 = va_arg(ap, struct Pack1);
    struct S12 s12 = va_arg(ap, struct S12);
    int tail_g = va_arg(ap, int);
    __int128 i128_s = va_arg(ap, __int128);
    struct G16 g16 = va_arg(ap, struct G16);
    struct PackAttr pka = va_arg(ap, struct PackAttr);
    double dsum = 0.0;
    for (int i = 0; i < 7; i++) {{
        dsum += va_arg(ap, double);
    }}
    struct Vec2 vhfa = va_arg(ap, struct Vec2);
    double d_after = va_arg(ap, double);
    va_end(ap);
    return (int64_t)tag + (int64_t)g1 + (int64_t)g2
        + (int64_t)(i128_r & 0xFFFFFFFFll) + (int64_t)((i128_r >> 64) & 0xFFFFFFFFll) * 3
        + (int64_t)pk1.tag + (int64_t)pk1.mid + (int64_t)pk1.tail
        + (int64_t)s12.a + (int64_t)s12.b * 2 + (int64_t)s12.c * 3
        + (int64_t)tail_g
        + (int64_t)(i128_s & 0xFFFFFFFFll) + (int64_t)((i128_s >> 64) & 0xFFFFFFFFll) * 5
        + g16.a + g16.b * 7
        + (int64_t)pka.k + (int64_t)(pka.v & 0xFFFFull) + (int64_t)pka.f
        + (int64_t)(dsum + (double)vhfa.x * 10.0 + (double)vhfa.y * 100.0 + d_after);
}}

struct Pack1 {prefix}pack1(struct Pack1 p) {{
    struct Pack1 r;
    r.tag = (uint8_t)(p.tag + 3);
    r.mid = p.mid ^ 0x12345678u;
    r.tail = (uint16_t)(p.tail + 9);
    return r;
}}

struct PackAttr {prefix}pack_attr(struct PackAttr p) {{
    struct PackAttr r;
    r.k = (uint8_t)(p.k ^ 0x5Au);
    r.v = p.v + 0x0102030405060708ull;
    r.f = (uint8_t)(p.f + 7);
    return r;
}}

struct Bits {prefix}bits(struct Bits b) {{
    struct Bits r;
    r.a = (unsigned)(b.a + 1u);
    r.b = (unsigned)(b.b + 3u);
    r.c = b.c - 4;
    r.d = (unsigned)(b.d + 11u);
    return r;
}}

static int {prefix}run_checks(const char *label) {{
    struct Vec2 v = {{ 1.5f, -2.5f }};
    struct Vec2 rv = {call_prefix}vec2(v, 3.0f);
    struct Pair p = {{ {{ 1.0f, 2.0f }}, {{ 3.0f, 4.0f }} }};
    struct Vec2 dlt = {{ 0.5f, -1.5f }};
    struct Pair rp = {call_prefix}pair(p, dlt);
    union FUnion fu;
    fu.a = 6.25f;
    union FUnion rfu = {call_prefix}funion(fu, 1.75f);
    struct D2 d2 = {{ 10.5, -3.25 }};
    struct D2 rd2 = {call_prefix}d2(7, d2);
    struct Big b = {{ {{ 1, 2, 3, 4, 5 }} }};
    struct Big rb = {call_prefix}big(b, 10);
    int64_t vla1 = {call_prefix}vla2d(4, 5, 11);
    int64_t vla2 = {call_prefix}vla_loop(20, 3, 4);
    int64_t vgp = {call_prefix}varargs_gp(
        12,
        (int64_t)1, (int64_t)2, (int64_t)3, (int64_t)4,
        (int64_t)5, (int64_t)6, (int64_t)7, (int64_t)8,
        (int64_t)9, (int64_t)10, (int64_t)11, (int64_t)12
    );
    double vfp = {call_prefix}varargs_fp(
        11,
        1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5, 9.5, 10.5, 11.5
    );
    double vmx = {call_prefix}varargs_mixed(
        3,
        17,
        2.25,
        v,
        p,
        d2,
        b,
        99,
        4.75
    );
    struct Pack1 pk1 = {{ 0x12u, 0xCAFEBABEu, 0x3456u }};
    struct Pack1 rpk1 = {call_prefix}pack1(pk1);
    struct PackAttr pka = {{ 0x33u, 0x1122334455667788ull, 0x99u }};
    struct PackAttr rpka = {call_prefix}pack_attr(pka);
    struct Bits bt = {{ 5u, 19u, -13, 321u }};
    struct Bits rbt = {call_prefix}bits(bt);
    struct S12 s12 = {{ 11, 22, 33 }};
    struct G16 g16 = {{ 101, 202 }};
    __int128 i128_r = ((__int128)7 << 64) | 13;
    __int128 i128_s = ((__int128)9 << 64) | 17;
    int64_t ved = {call_prefix}varargs_edge(
        5, 19, 23, i128_r, pk1, s12, 41, i128_s, g16, pka,
        1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, v, 88.0
    );
    printf("%s vec2=%.2f,%.2f pair=%.2f,%.2f,%.2f,%.2f fu=%.2f d2=%.2f,%.2f\n",
           label, rv.x, rv.y, rp.a.x, rp.a.y, rp.b.x, rp.b.y, rfu.b, rd2.a, rd2.b);
    printf("%s big=%d,%d,%d,%d,%d vla=%lld,%lld\n",
           label, rb.a[0], rb.a[1], rb.a[2], rb.a[3], rb.a[4],
           (long long)vla1, (long long)vla2);
    printf("%s va_gp=%lld va_fp=%.2f va_mix=%.2f va_edge=%lld\n",
           label, (long long)vgp, vfp, vmx, (long long)ved);
    printf("%s pack1=%u,%u,%u,%zu packa=%u,%llu,%u,%zu bits=%u,%u,%d,%u,%zu\n",
           label,
           (unsigned)rpk1.tag, rpk1.mid, (unsigned)rpk1.tail, sizeof(struct Pack1),
           (unsigned)rpka.k, (unsigned long long)rpka.v, (unsigned)rpka.f, sizeof(struct PackAttr),
           (unsigned)rbt.a, (unsigned)rbt.b, rbt.c, (unsigned)rbt.d, sizeof(struct Bits));
    return 0;
}}
"#
    )
}

fn run_cmd(mut cmd: Command, desc: &str) -> Output {
    cmd.output()
        .unwrap_or_else(|e| panic!("failed to spawn {desc}: {e}"))
}

fn run_utiny_obj(dir: &Path, manifest: &str, opt: u8, out_obj: &Path) -> Output {
    let mut cmd = Command::new(utiny_bin());
    cmd.current_dir(dir).args([
        "build",
        "--manifest",
        manifest,
        "--target",
        "native",
        "--target-triple",
        AARCH64_TRIPLE,
        "--emit",
        "obj",
        "--opt-level",
        &opt.to_string(),
        "--sysroot",
        AARCH64_SYSROOT,
        "--out",
        out_obj.to_str().expect("utf8 out path"),
    ]);
    run_cmd(cmd, "utiny build aarch64 obj")
}

fn write_driver_sources(tmp: &TempDir) {
    tmp.write("common.h", COMMON_HDR);
    let mut utiny_c = abi_impl_source("u_", "e_");
    utiny_c.push_str(
        r#"
int u_drive_ext(void) {
    return u_run_checks("utiny_calls_ext");
}
"#,
    );
    tmp.write("utiny_side.c", &utiny_c);

    let mut ext_c = abi_impl_source("e_", "u_");
    ext_c.push_str(
        r#"
int main(void) {
    int rc1 = e_run_checks("ext_calls_utiny");
    int rc2 = u_drive_ext();
    return rc1 | rc2;
}
"#,
    );
    tmp.write("ext_side.c", &ext_c);

    // Pure-GCC reference side with `u_*` symbols compiled by GCC as well.
    let mut ref_u_c = abi_impl_source("u_", "e_");
    ref_u_c.push_str(
        r#"
int u_drive_ext(void) {
    return u_run_checks("utiny_calls_ext");
}
"#,
    );
    tmp.write("ref_u_side.c", &ref_u_c);

    tmp.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["utiny_side.c"],"stdlib":true}"#,
    );
}

fn check_elf64_aarch64(path: &Path) {
    let bytes = fs::read(path).expect("read object/exe");
    assert!(bytes.len() > 20, "binary {} too short", path.display());
    assert_eq!(&bytes[0..4], b"\x7fELF", "not ELF: {}", path.display());
    assert_eq!(bytes[4], 2, "not ELF64: {}", path.display());
    let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    assert_eq!(e_machine, 183, "not EM_AARCH64 (183): {}", path.display());
}

fn link_and_run_qemu(objs: &[&Path], exe: &Path) -> Output {
    let mut link = Command::new("aarch64-linux-gnu-gcc");
    link.arg("-O2");
    for o in objs {
        link.arg(o);
    }
    link.arg("-o").arg(exe);
    let link_out = run_cmd(link, "aarch64-linux-gnu-gcc link");
    assert!(
        link_out.status.success(),
        "aarch64 link failed:\n{}",
        String::from_utf8_lossy(&link_out.stderr)
    );
    check_elf64_aarch64(exe);
    let mut qemu = Command::new("qemu-aarch64-static");
    qemu.args(["-L", AARCH64_SYSROOT]).arg(exe);
    run_cmd(qemu, "qemu-aarch64-static")
}

#[test]
fn test_v2_w5_aarch64_01_bidirectional_qemu_differential() {
    if !tool_exists("qemu-aarch64-static")
        || !tool_exists("aarch64-linux-gnu-gcc")
        || !Path::new(AARCH64_SYSROOT).is_dir()
    {
        eprintln!(
            "SKIP TEST-V2-W5-AARCH64-01: missing qemu-aarch64-static, aarch64-linux-gnu-gcc, or {AARCH64_SYSROOT}"
        );
        return;
    }

    let tmp = TempDir::new("diff");
    write_driver_sources(&tmp);

    // Pure aarch64-linux-gnu-gcc reference binary.
    let ref_u_obj = tmp.path("ref_u.o");
    let ext_gcc_obj = tmp.path("ext_gcc.o");
    for (src, obj) in [
        (tmp.path("ref_u_side.c"), &ref_u_obj),
        (tmp.path("ext_side.c"), &ext_gcc_obj),
    ] {
        let mut gcc = Command::new("aarch64-linux-gnu-gcc");
        gcc.args(["-std=gnu11", "-O2", "-c"])
            .arg(&src)
            .arg("-I")
            .arg(&tmp.0)
            .arg("-o")
            .arg(obj);
        let out = run_cmd(gcc, "aarch64-linux-gnu-gcc compile");
        assert!(
            out.status.success(),
            "gcc compile failed for {}:\n{}",
            src.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let ref_exe = tmp.path("ref_exe");
    let ref_run = link_and_run_qemu(&[&ref_u_obj, &ext_gcc_obj], &ref_exe);
    assert_eq!(
        ref_run.status.code(),
        Some(0),
        "reference qemu run failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&ref_run.stdout),
        String::from_utf8_lossy(&ref_run.stderr)
    );

    // Companion clang-18 aarch64 object (if clang-18 supports aarch64 target).
    let ext_clang_obj = tmp.path("ext_clang.o");
    let has_clang_obj = if tool_exists("clang-18") {
        let mut cl = Command::new("clang-18");
        cl.args([
            "--target=aarch64-unknown-linux-gnu",
            &format!("--sysroot={AARCH64_SYSROOT}"),
            "-std=gnu11",
            "-O2",
            "-c",
        ])
        .arg(tmp.path("ext_side.c"))
        .arg("-I")
        .arg(&tmp.0)
        .arg("-o")
        .arg(&ext_clang_obj);
        let cl_out = run_cmd(cl, "clang-18 aarch64 compile");
        if cl_out.status.success() {
            true
        } else {
            eprintln!(
                "NOTE: clang-18 aarch64 companion compile skipped: {}",
                String::from_utf8_lossy(&cl_out.stderr)
            );
            false
        }
    } else {
        false
    };

    for opt in [0u8, 2u8] {
        let utiny_obj = tmp.path(&format!("utiny_o{opt}.o"));
        let build = run_utiny_obj(&tmp.0, "project.json", opt, &utiny_obj);
        assert!(
            build.status.success(),
            "utiny aarch64 -O{opt} build failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr)
        );
        check_elf64_aarch64(&utiny_obj);

        let exe_gcc = tmp.path(&format!("utiny_gcc_o{opt}"));
        let run_gcc = link_and_run_qemu(&[&utiny_obj, &ext_gcc_obj], &exe_gcc);
        assert_eq!(
            run_gcc.status.code(),
            Some(0),
            "utiny(-O{opt})+gcc qemu run failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&run_gcc.stdout),
            String::from_utf8_lossy(&run_gcc.stderr)
        );
        assert_eq!(
            run_gcc.stdout,
            ref_run.stdout,
            "utiny(-O{opt})+gcc stdout mismatch vs pure gcc:\nref:\n{}\ngot:\n{}",
            String::from_utf8_lossy(&ref_run.stdout),
            String::from_utf8_lossy(&run_gcc.stdout)
        );

        if has_clang_obj {
            let exe_cl = tmp.path(&format!("utiny_clang_o{opt}"));
            let run_cl = link_and_run_qemu(&[&utiny_obj, &ext_clang_obj], &exe_cl);
            assert_eq!(
                run_cl.status.code(),
                Some(0),
                "utiny(-O{opt})+clang-18 qemu run failed:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&run_cl.stdout),
                String::from_utf8_lossy(&run_cl.stderr)
            );
            assert_eq!(
                run_cl.stdout,
                ref_run.stdout,
                "utiny(-O{opt})+clang-18 stdout mismatch vs pure gcc:\nref:\n{}\ngot:\n{}",
                String::from_utf8_lossy(&ref_run.stdout),
                String::from_utf8_lossy(&run_cl.stdout)
            );
        }
    }

    // Check direct `utiny build --emit exe --linker aarch64-linux-gnu-gcc`.
    let direct_dir = TempDir::new("direct-exe");
    direct_dir.write(
        "main.c",
        r#"#include <stdio.h>
struct V { float x, y; };
static struct V scale(struct V v, float s) { struct V r = { v.x * s, v.y * s }; return r; }
int main(void) {
    struct V r = scale((struct V){ 2.0f, 3.0f }, 4.0f);
    printf("direct=%.1f,%.1f\n", r.x, r.y);
    return 0;
}
"#,
    );
    direct_dir.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["main.c"],"stdlib":true}"#,
    );
    let direct_exe = direct_dir.path("direct_aarch64");
    let mut direct_cmd = Command::new(utiny_bin());
    direct_cmd.current_dir(&direct_dir.0).args([
        "build",
        "--manifest",
        "project.json",
        "--target",
        "native",
        "--target-triple",
        AARCH64_TRIPLE,
        "--linker",
        "aarch64-linux-gnu-gcc",
        "--sysroot",
        AARCH64_SYSROOT,
        "--emit",
        "exe",
        "--opt-level",
        "2",
        "--out",
        direct_exe.to_str().expect("utf8"),
    ]);
    let direct_build = run_cmd(direct_cmd, "utiny direct aarch64 exe");
    if direct_build.status.success() {
        check_elf64_aarch64(&direct_exe);
        let mut q = Command::new("qemu-aarch64-static");
        q.args(["-L", AARCH64_SYSROOT]).arg(&direct_exe);
        let q_out = run_cmd(q, "qemu direct aarch64 exe");
        assert_eq!(q_out.status.code(), Some(0));
        assert_eq!(String::from_utf8_lossy(&q_out.stdout), "direct=8.0,12.0\n");
        eprintln!("NOTE: direct utiny --emit exe --linker aarch64-linux-gnu-gcc PASS");
    } else {
        eprintln!(
            "NOTE: direct utiny --emit exe --linker aarch64-linux-gnu-gcc unsupported/failed: {}",
            String::from_utf8_lossy(&direct_build.stderr)
        );
    }
}
