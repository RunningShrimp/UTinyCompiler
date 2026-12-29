//! Wave 6 Track 6B (`TEST-V2-W6-ARM64-01`, `TEST-V2-W6-ARM64-02`):
//! direct `aarch64-unknown-linux-gnu` `--emit exe` / `--emit cdylib` cross-link
//! verification and external C corpus (`cJSON`, `lz4`, `xxHash`) differential
//! execution under `qemu-aarch64-static` against `aarch64-linux-gnu-gcc`.
//!
//! Never modifies files inside `UTINY_CORPUS_DIR` (defaults to
//! `/tmp/utiny-corpus`); always copies required sources into temp staging dirs.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const AARCH64_TRIPLE: &str = "aarch64-unknown-linux-gnu";
const AARCH64_LINKER: &str = "aarch64-linux-gnu-gcc";
const AARCH64_SYSROOT: &str = "/usr/aarch64-linux-gnu";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w6b-arm64-{tag}-{}-{}",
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

    fn copy_from(&self, src: &Path, rel: &str) -> PathBuf {
        let dst = self.path(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::copy(src, &dst)
            .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", src.display(), dst.display()));
        dst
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

fn cross_tools_ready(test_id: &str) -> bool {
    if !tool_exists("qemu-aarch64-static")
        || !tool_exists(AARCH64_LINKER)
        || !Path::new(AARCH64_SYSROOT).is_dir()
    {
        eprintln!(
            "SKIP {test_id}: missing qemu-aarch64-static, {AARCH64_LINKER}, or {AARCH64_SYSROOT}"
        );
        return false;
    }
    true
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

fn check_elf64_aarch64(path: &Path) {
    let bytes = fs::read(path).expect("read ELF artifact");
    assert!(bytes.len() > 20, "binary {} too short", path.display());
    assert_eq!(&bytes[0..4], b"\x7fELF", "not ELF: {}", path.display());
    assert_eq!(bytes[4], 2, "not ELF64: {}", path.display());
    let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    assert_eq!(e_machine, 183, "not EM_AARCH64 (183): {}", path.display());
}

fn utiny_cross_build(dir: &Path, emit: &str, out_path: &Path) -> (Output, std::time::Duration) {
    let start = Instant::now();
    let mut cmd = Command::new(utiny_bin());
    cmd.current_dir(dir).args([
        "build",
        "--manifest",
        "project.json",
        "--target",
        "native",
        "--target-triple",
        AARCH64_TRIPLE,
        "--linker",
        AARCH64_LINKER,
        "--sysroot",
        AARCH64_SYSROOT,
        "--emit",
        emit,
        "--opt-level",
        "2",
        "--out",
        out_path.to_str().expect("utf8 out path"),
    ]);
    let out = run_cmd(cmd, &format!("utiny cross build --emit {emit}"));
    (out, start.elapsed())
}

fn gcc_cross_build_exe(
    dir: &Path,
    sources: &[&str],
    include_dirs: &[&str],
    defines: &[&str],
    out_exe: &Path,
) -> (Output, std::time::Duration) {
    let start = Instant::now();
    let mut cmd = Command::new(AARCH64_LINKER);
    cmd.current_dir(dir).args(["-std=gnu11", "-O2"]);
    for inc in include_dirs {
        cmd.arg(format!("-I{inc}"));
    }
    for def in defines {
        cmd.arg(format!("-D{def}"));
    }
    for src in sources {
        cmd.arg(src);
    }
    cmd.arg("-o").arg(out_exe).arg("-lm");
    let out = run_cmd(cmd, "aarch64-linux-gnu-gcc build exe");
    (out, start.elapsed())
}

fn run_qemu(exe: &Path, ld_library_path: Option<&Path>) -> Output {
    let mut cmd = Command::new("qemu-aarch64-static");
    cmd.args(["-L", AARCH64_SYSROOT]);
    if let Some(dir) = ld_library_path {
        cmd.args(["-E", &format!("LD_LIBRARY_PATH={}", dir.display())]);
    }
    cmd.arg(exe);
    run_cmd(cmd, "qemu-aarch64-static")
}

#[test]
fn test_v2_w6_arm64_01_direct_cross_exe_and_cdylib() {
    if !cross_tools_ready("TEST-V2-W6-ARM64-01") {
        return;
    }

    // 1. Direct --emit exe using <stdio.h>, <math.h> (-lm), HFA structs, and varargs.
    let exe_dir = TempDir::new("exe");
    let exe_src = r#"#include <math.h>
#include <stdarg.h>
#include <stdio.h>

struct Vec2 {
    float x;
    float y;
};

static struct Vec2 scale_vec(struct Vec2 v, float s) {
    struct Vec2 r = { v.x * s + 0.5f, v.y * s - 0.25f };
    return r;
}

static double sum_mixed(int count, ...) {
    va_list ap;
    va_start(ap, count);
    double total = 0.0;
    for (int i = 0; i < count; i++) {
        if ((i & 1) == 0) {
            total += (double)va_arg(ap, int);
        } else {
            total += va_arg(ap, double);
        }
    }
    va_end(ap);
    return total;
}

int main(void) {
    struct Vec2 v = { 1.5f, -2.5f };
    struct Vec2 rv = scale_vec(v, 3.0f);
    double angle = 0.75;
    double m = sin(angle) * sin(angle) + cos(angle) * cos(angle) + sqrt(16.0);
    double va = sum_mixed(6, 10, 1.5, 20, 2.25, 30, 3.75);
    printf("hfa=%.2f,%.2f math=%.10f va=%.2f\n", rv.x, rv.y, m, va);
    return 0;
}
"#;
    exe_dir.write("main.c", exe_src);
    exe_dir.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["main.c"],"stdlib":true}"#,
    );

    let utiny_exe = exe_dir.path("w6b_utiny");
    let (u_build, u_dur) = utiny_cross_build(&exe_dir.0, "exe", &utiny_exe);
    assert!(
        u_build.status.success(),
        "direct utiny --emit exe failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_build.stdout),
        String::from_utf8_lossy(&u_build.stderr)
    );
    check_elf64_aarch64(&utiny_exe);

    let gcc_exe = exe_dir.path("w6b_gcc");
    let (g_build, g_dur) = gcc_cross_build_exe(&exe_dir.0, &["main.c"], &[], &[], &gcc_exe);
    assert!(
        g_build.status.success(),
        "gcc cross build failed:\n{}",
        String::from_utf8_lossy(&g_build.stderr)
    );
    check_elf64_aarch64(&gcc_exe);

    let u_run = run_qemu(&utiny_exe, None);
    let g_run = run_qemu(&gcc_exe, None);
    assert_eq!(
        u_run.status.code(),
        Some(0),
        "utiny exe qemu failed:\n{}",
        String::from_utf8_lossy(&u_run.stderr)
    );
    assert_eq!(g_run.status.code(), Some(0));
    assert!(!u_run.stdout.is_empty());
    assert_eq!(
        u_run.stdout,
        g_run.stdout,
        "direct exe stdout mismatch:\ngcc:   {}\nutiny: {}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&u_run.stdout)
    );
    eprintln!(
        "PASS TEST-V2-W6-ARM64-01 exe BYTE_IDENTICAL utiny={:.3}s gcc={:.3}s out={:?}",
        u_dur.as_secs_f64(),
        g_dur.as_secs_f64(),
        String::from_utf8_lossy(&u_run.stdout)
    );

    // 2. Direct --emit cdylib (libw6b.so) linked by aarch64-linux-gnu-gcc caller.
    let lib_dir = TempDir::new("cdylib");
    lib_dir.write(
        "libw6b.c",
        r#"#include <math.h>
struct Pair { double a; double b; };
struct Pair w6b_compute(struct Pair p, double k) {
    struct Pair r;
    r.a = sqrt(p.a * p.a + p.b * p.b);
    r.b = cos(k) + sin(k);
    return r;
}
"#,
    );
    lib_dir.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["libw6b.c"],"stdlib":true}"#,
    );
    let so_path = lib_dir.path("libw6b.so");
    let (so_build, so_dur) = utiny_cross_build(&lib_dir.0, "cdylib", &so_path);
    assert!(
        so_build.status.success(),
        "direct utiny --emit cdylib failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&so_build.stdout),
        String::from_utf8_lossy(&so_build.stderr)
    );
    check_elf64_aarch64(&so_path);

    let caller_c = lib_dir.write(
        "caller.c",
        r#"#include <stdio.h>
struct Pair { double a; double b; };
extern struct Pair w6b_compute(struct Pair p, double k);
int main(void) {
    struct Pair r = w6b_compute((struct Pair){ 3.0, 4.0 }, 0.5);
    printf("cdylib=%.6f,%.6f\n", r.a, r.b);
    return 0;
}
"#,
    );
    let caller_exe = lib_dir.path("caller");
    let mut link = Command::new(AARCH64_LINKER);
    link.args(["-std=gnu11", "-O2"])
        .arg(&caller_c)
        .arg("-L")
        .arg(&lib_dir.0)
        .arg("-lw6b")
        .arg("-lm")
        .arg("-o")
        .arg(&caller_exe);
    let link_out = run_cmd(link, "link caller against libw6b.so");
    assert!(
        link_out.status.success(),
        "linking caller against libw6b.so failed:\n{}",
        String::from_utf8_lossy(&link_out.stderr)
    );
    check_elf64_aarch64(&caller_exe);

    let caller_run = run_qemu(&caller_exe, Some(&lib_dir.0));
    assert_eq!(
        caller_run.status.code(),
        Some(0),
        "cdylib caller qemu failed:\n{}",
        String::from_utf8_lossy(&caller_run.stderr)
    );
    let expected_b = 0.5_f64.cos() + 0.5_f64.sin();
    let expected = format!("cdylib=5.000000,{expected_b:.6}\n");
    assert_eq!(String::from_utf8_lossy(&caller_run.stdout), expected);
    eprintln!(
        "PASS TEST-V2-W6-ARM64-01 cdylib utiny={:.3}s out={:?}",
        so_dur.as_secs_f64(),
        String::from_utf8_lossy(&caller_run.stdout)
    );
}

const LZ4_DRIVER_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "lz4.h"
#include "lz4hc.h"

static uint64_t fnv1a_64(const unsigned char *data, size_t len) {
    uint64_t h = 14695981039346656037ull;
    for (size_t i = 0; i < len; i++) {
        h ^= (uint64_t)data[i];
        h *= 1099511628211ull;
    }
    return h;
}

static int run_case(const char *label, const unsigned char *src, int src_len, int hc_level) {
    int bound = LZ4_compressBound(src_len);
    char *cmp_fast = (char *)malloc((size_t)(bound > 0 ? bound : 1));
    char *cmp_hc = (char *)malloc((size_t)(bound > 0 ? bound : 1));
    unsigned char *dec_fast = (unsigned char *)malloc((size_t)(src_len > 0 ? src_len : 1));
    unsigned char *dec_hc = (unsigned char *)malloc((size_t)(src_len > 0 ? src_len : 1));
    if (!cmp_fast || !cmp_hc || !dec_fast || !dec_hc) {
        fprintf(stderr, "alloc failed for %s\n", label);
        return 1;
    }
    int n_fast = LZ4_compress_default((const char *)src, cmp_fast, src_len, bound);
    int n_hc = LZ4_compress_HC((const char *)src, cmp_hc, src_len, bound, hc_level);
    if (n_fast <= 0 || n_hc <= 0) {
        fprintf(stderr, "compress failed for %s: fast=%d hc=%d\n", label, n_fast, n_hc);
        return 2;
    }
    int r_fast = LZ4_decompress_safe(cmp_fast, (char *)dec_fast, n_fast, src_len);
    int r_hc = LZ4_decompress_safe(cmp_hc, (char *)dec_hc, n_hc, src_len);
    if (r_fast != src_len || r_hc != src_len) {
        fprintf(stderr, "decompress len mismatch for %s: fast=%d hc=%d want=%d\n", label, r_fast, r_hc, src_len);
        return 3;
    }
    if (src_len > 0 && (memcmp(src, dec_fast, (size_t)src_len) != 0 || memcmp(src, dec_hc, (size_t)src_len) != 0)) {
        fprintf(stderr, "roundtrip byte mismatch for %s\n", label);
        return 4;
    }
    uint64_t h_src = fnv1a_64(src, (size_t)src_len);
    uint64_t h_fast = fnv1a_64(dec_fast, (size_t)r_fast);
    uint64_t h_hc = fnv1a_64(dec_hc, (size_t)r_hc);
    printf("%s len=%d fast=%d hc=%d src=%016llx fast_h=%016llx hc_h=%016llx\n",
           label, src_len, n_fast, n_hc,
           (unsigned long long)h_src,
           (unsigned long long)h_fast,
           (unsigned long long)h_hc);
    free(cmp_fast);
    free(cmp_hc);
    free(dec_fast);
    free(dec_hc);
    return 0;
}

int main(void) {
    unsigned char empty[1] = {0};
    if (run_case("empty", empty, 0, 9) != 0) return 1;

    unsigned char rep[4096];
    for (int i = 0; i < 4096; i++) {
        rep[i] = (unsigned char)('A' + (i % 13));
    }
    if (run_case("repetitive", rep, 4096, 9) != 0) return 1;

    unsigned char structured[8192];
    const char *pat = "{\"id\":1234,\"name\":\"utiny-arm64\",\"ok\":true,\"vals\":[1,2,3,4]}\n";
    size_t plen = strlen(pat);
    for (int i = 0; i < 8192; i++) {
        structured[i] = (unsigned char)pat[(size_t)i % plen];
    }
    if (run_case("structured", structured, 8192, 9) != 0) return 1;

    unsigned char rnd[65536];
    uint32_t state = 0x12345678u;
    for (int i = 0; i < 65536; i++) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        rnd[i] = (unsigned char)(state & 0xFFu);
    }
    if (run_case("random64k", rnd, 65536, 9) != 0) return 1;
    return 0;
}
"#;

const XXHASH_DRIVER_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "xxhash.h"

static int hash_case(const char *label, const unsigned char *buf, size_t len, uint32_t seed32, uint64_t seed64) {
    XXH32_hash_t h32 = XXH32(buf, len, seed32);
    XXH64_hash_t h64 = XXH64(buf, len, seed64);
    XXH64_hash_t h3_64 = XXH3_64bits(buf, len);
    XXH128_hash_t h3_128 = XXH3_128bits(buf, len);

    XXH64_state_t *st = XXH64_createState();
    if (!st) return 1;
    if (XXH64_reset(st, seed64) != XXH_OK) return 2;
    size_t off = 0;
    size_t step = 17;
    while (off < len) {
        size_t chunk = len - off;
        if (chunk > step) chunk = step;
        if (XXH64_update(st, buf + off, chunk) != XXH_OK) return 3;
        off += chunk;
        step = (step * 3) % 97 + 1;
    }
    XXH64_hash_t h64_stream = XXH64_digest(st);
    XXH64_freeState(st);
    if (h64_stream != h64) {
        fprintf(stderr, "stream mismatch for %s\n", label);
        return 4;
    }

    printf("%s len=%zu xxh32=%08x xxh64=%016llx xxh3_64=%016llx xxh3_128=%016llx:%016llx stream=%016llx\n",
           label, len,
           (unsigned)h32,
           (unsigned long long)h64,
           (unsigned long long)h3_64,
           (unsigned long long)h3_128.high64,
           (unsigned long long)h3_128.low64,
           (unsigned long long)h64_stream);
    return 0;
}

int main(void) {
    unsigned char buf[16384];
    uint64_t s = 0x9E3779B97F4A7C15ull;
    for (size_t i = 0; i < sizeof(buf); i++) {
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        buf[i] = (unsigned char)((s * 0x2545F4914F6CDD1Dull) >> 56);
    }

    if (hash_case("empty", buf, 0, 0u, 0ull) != 0) return 1;
    if (hash_case("small_s0", buf, 13, 0u, 0ull) != 0) return 1;
    if (hash_case("small_s42", buf, 13, 42u, 0xCAFEBABE12345678ull) != 0) return 1;
    if (hash_case("medium", buf, 513, 0x13579BDFu, 0x0102030405060708ull) != 0) return 1;
    if (hash_case("large", buf, sizeof(buf), 0xDEADBEEFu, 0xFEDCBA9876543210ull) != 0) return 1;
    return 0;
}
"#;

fn assert_corpus_differential(
    label: &str,
    dir: &Path,
    sources: &[&str],
    include_dirs: &[&str],
    defines: &[&str],
) {
    let utiny_exe = dir.join(format!("{label}_utiny"));
    let (u_build, u_dur) = utiny_cross_build(dir, "exe", &utiny_exe);
    assert!(
        u_build.status.success(),
        "{label}: utiny direct aarch64 exe build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_build.stdout),
        String::from_utf8_lossy(&u_build.stderr)
    );
    check_elf64_aarch64(&utiny_exe);

    let gcc_exe = dir.join(format!("{label}_gcc"));
    let (g_build, g_dur) = gcc_cross_build_exe(dir, sources, include_dirs, defines, &gcc_exe);
    assert!(
        g_build.status.success(),
        "{label}: gcc aarch64 build failed:\n{}",
        String::from_utf8_lossy(&g_build.stderr)
    );
    check_elf64_aarch64(&gcc_exe);

    let u_run = run_qemu(&utiny_exe, None);
    let g_run = run_qemu(&gcc_exe, None);
    assert_eq!(
        u_run.status.code(),
        Some(0),
        "{label}: utiny qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_run.stdout),
        String::from_utf8_lossy(&u_run.stderr)
    );
    assert_eq!(
        g_run.status.code(),
        Some(0),
        "{label}: gcc qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&g_run.stderr)
    );
    assert!(
        !u_run.stdout.is_empty(),
        "{label}: utiny produced empty stdout"
    );
    assert_eq!(
        u_run.stdout,
        g_run.stdout,
        "{label}: BYTE_IDENTICAL mismatch vs {AARCH64_LINKER}:\n--- gcc ---\n{}\n--- utiny ---\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&u_run.stdout)
    );
    eprintln!(
        "PASS TEST-V2-W6-ARM64-02 {label} BYTE_IDENTICAL bytes={} utiny={:.3}s gcc={:.3}s",
        u_run.stdout.len(),
        u_dur.as_secs_f64(),
        g_dur.as_secs_f64()
    );
}

#[test]
fn test_v2_w6_arm64_02_external_cjson_lz4_xxhash_qemu_differential() {
    if !cross_tools_ready("TEST-V2-W6-ARM64-02") {
        return;
    }
    let root = corpus_dir();
    let cjson_root = root.join("cjson");
    let lz4_root = root.join("lz4");
    let xxhash_root = root.join("xxhash");
    if !cjson_root.join("cJSON.c").is_file()
        || !lz4_root.join("lib/lz4.c").is_file()
        || !xxhash_root.join("xxhash.c").is_file()
    {
        eprintln!(
            "SKIP TEST-V2-W6-ARM64-02: missing external corpus under {}",
            root.display()
        );
        return;
    }

    // 1. cJSON (upstream cJSON.c + cJSON.h + test.c verbatim).
    let cjson_tmp = TempDir::new("cjson");
    cjson_tmp.copy_from(&cjson_root.join("cJSON.c"), "cJSON.c");
    cjson_tmp.copy_from(&cjson_root.join("cJSON.h"), "cJSON.h");
    cjson_tmp.copy_from(&cjson_root.join("test.c"), "test.c");
    cjson_tmp.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["cJSON.c","test.c"],"stdlib":true}"#,
    );
    assert_corpus_differential("cjson", &cjson_tmp.0, &["cJSON.c", "test.c"], &[], &[]);

    // 2. lz4 (lib/lz4.c + lib/lz4hc.c + headers + deterministic driver).
    let lz4_tmp = TempDir::new("lz4");
    lz4_tmp.copy_from(&lz4_root.join("lib/lz4.c"), "lib/lz4.c");
    lz4_tmp.copy_from(&lz4_root.join("lib/lz4hc.c"), "lib/lz4hc.c");
    lz4_tmp.copy_from(&lz4_root.join("lib/lz4.h"), "lib/lz4.h");
    lz4_tmp.copy_from(&lz4_root.join("lib/lz4hc.h"), "lib/lz4hc.h");
    lz4_tmp.write("driver.c", LZ4_DRIVER_C);
    lz4_tmp.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","include_dirs":["lib"],"files":["lib/lz4.c","lib/lz4hc.c","driver.c"],"stdlib":true}"#,
    );
    assert_corpus_differential(
        "lz4",
        &lz4_tmp.0,
        &["lib/lz4.c", "lib/lz4hc.c", "driver.c"],
        &["lib"],
        &[],
    );

    // 3. xxHash (xxhash.c + xxhash.h + xxh3.h with XXH_VECTOR=0 + deterministic driver).
    let xxh_tmp = TempDir::new("xxhash");
    xxh_tmp.copy_from(&xxhash_root.join("xxhash.c"), "xxhash.c");
    xxh_tmp.copy_from(&xxhash_root.join("xxhash.h"), "xxhash.h");
    xxh_tmp.copy_from(&xxhash_root.join("xxh3.h"), "xxh3.h");
    xxh_tmp.write("driver.c", XXHASH_DRIVER_C);
    xxh_tmp.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","defines":{"XXH_VECTOR":"0"},"files":["xxhash.c","driver.c"],"stdlib":true}"#,
    );
    assert_corpus_differential(
        "xxhash",
        &xxh_tmp.0,
        &["xxhash.c", "driver.c"],
        &[],
        &["XXH_VECTOR=0"],
    );
}
