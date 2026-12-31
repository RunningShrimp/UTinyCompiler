//! Wave 10 Track 10C (`TEST-V2-W10-10C-ZSTD-01`, `TEST-V2-W10-10C-LUA-01`,
//! `TEST-V2-W10-10C-ARM64-MUSL-BB-01`, `AC-W10-07`):
//! - External `zstd v1.5.7` (26 core C TUs): x86_64 + ARM64 4-way differential.
//! - External `lua v5.4.7` (32 core+aux+lib C TUs): x86_64 + ARM64 4-way differential.
//! - Zero-download ARM64 `musl 1.2.5` (25 pure-C string/stdlib/math TUs) +
//!   `busybox 1.36.1` (12 pure `libbb/*.c` TUs) differential under `qemu-aarch64-static`.
//!
//! Never modifies `UTINY_CORPUS_DIR`; all sources are staged into isolated temp dirs.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const AARCH64_TRIPLE: &str = "aarch64-unknown-linux-gnu";
const AARCH64_GCC: &str = "aarch64-linux-gnu-gcc";
const AARCH64_SYSROOT: &str = "/usr/aarch64-linux-gnu";

const ZSTD_SOURCES: &[&str] = &[
    "lib/common/debug.c",
    "lib/common/entropy_common.c",
    "lib/common/error_private.c",
    "lib/common/fse_decompress.c",
    "lib/common/pool.c",
    "lib/common/threading.c",
    "lib/common/xxhash.c",
    "lib/common/zstd_common.c",
    "lib/compress/fse_compress.c",
    "lib/compress/hist.c",
    "lib/compress/huf_compress.c",
    "lib/compress/zstd_compress.c",
    "lib/compress/zstd_compress_literals.c",
    "lib/compress/zstd_compress_sequences.c",
    "lib/compress/zstd_compress_superblock.c",
    "lib/compress/zstd_double_fast.c",
    "lib/compress/zstd_fast.c",
    "lib/compress/zstd_lazy.c",
    "lib/compress/zstd_ldm.c",
    "lib/compress/zstd_opt.c",
    "lib/compress/zstd_preSplit.c",
    "lib/compress/zstdmt_compress.c",
    "lib/decompress/huf_decompress.c",
    "lib/decompress/zstd_ddict.c",
    "lib/decompress/zstd_decompress.c",
    "lib/decompress/zstd_decompress_block.c",
];

const LUA_SOURCES: &[&str] = &[
    "lapi.c",
    "lcode.c",
    "lctype.c",
    "ldebug.c",
    "ldo.c",
    "ldump.c",
    "lfunc.c",
    "lgc.c",
    "llex.c",
    "lmem.c",
    "lobject.c",
    "lopcodes.c",
    "lparser.c",
    "lstate.c",
    "lstring.c",
    "ltable.c",
    "ltm.c",
    "lundump.c",
    "lvm.c",
    "lzio.c",
    "lauxlib.c",
    "lbaselib.c",
    "lcorolib.c",
    "ldblib.c",
    "liolib.c",
    "lmathlib.c",
    "loadlib.c",
    "loslib.c",
    "lstrlib.c",
    "ltablib.c",
    "lutf8lib.c",
    "linit.c",
];

const MUSL_SOURCES: &[&str] = &[
    "src/string/strlcpy.c",
    "src/string/strlcat.c",
    "src/string/memccpy.c",
    "src/string/memrchr.c",
    "src/string/strchrnul.c",
    "src/string/strchr.c",
    "src/string/strcspn.c",
    "src/string/strrchr.c",
    "src/string/stpcpy.c",
    "src/string/strcpy.c",
    "src/string/memmem.c",
    "src/string/strspn.c",
    "src/string/strpbrk.c",
    "src/string/strstr.c",
    "src/stdlib/bsearch.c",
    "src/stdlib/div.c",
    "src/stdlib/ldiv.c",
    "src/math/cbrt.c",
    "src/math/fmod.c",
    "src/math/fmodf.c",
    "src/math/frexp.c",
    "src/math/scalbn.c",
    "src/math/fdim.c",
    "src/math/copysignf.c",
    "src/math/__fpclassify.c",
];

const MUSL_RENAMES: &[(&str, &str)] = &[
    ("strlcpy", "utiny_musl_strlcpy"),
    ("strlcat", "utiny_musl_strlcat"),
    ("memccpy", "utiny_musl_memccpy"),
    ("memrchr", "utiny_musl_memrchr"),
    ("strchrnul", "utiny_musl_strchrnul"),
    ("strchr", "utiny_musl_strchr"),
    ("strcspn", "utiny_musl_strcspn"),
    ("strrchr", "utiny_musl_strrchr"),
    ("stpcpy", "utiny_musl_stpcpy"),
    ("strcpy", "utiny_musl_strcpy"),
    ("memmem", "utiny_musl_memmem"),
    ("strspn", "utiny_musl_strspn"),
    ("strpbrk", "utiny_musl_strpbrk"),
    ("strstr", "utiny_musl_strstr"),
    ("bsearch", "utiny_musl_bsearch"),
    ("div", "utiny_musl_div"),
    ("ldiv", "utiny_musl_ldiv"),
    ("cbrt", "utiny_musl_cbrt"),
    ("fmod", "utiny_musl_fmod"),
    ("fmodf", "utiny_musl_fmodf"),
    ("frexp", "utiny_musl_frexp"),
    ("scalbn", "utiny_musl_scalbn"),
    ("fdim", "utiny_musl_fdim"),
    ("copysignf", "utiny_musl_copysignf"),
    ("__fpclassify", "utiny_musl___fpclassify"),
];

const BUSYBOX_SOURCES: &[&str] = &[
    "libbb/skip_whitespace.c",
    "libbb/compare_string_array.c",
    "libbb/trim.c",
    "libbb/last_char_is.c",
    "libbb/chomp.c",
    "libbb/str_tolower.c",
    "libbb/safe_strncpy.c",
    "libbb/endofname.c",
    "libbb/inet_cksum.c",
    "libbb/strrstr.c",
    "libbb/isqrt.c",
    "libbb/percent_decode.c",
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w10c-{tag}-{}-{}",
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

fn copy_file(src: &Path, dst: &Path) {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).unwrap_or_else(|e| panic!("mkdir {}: {e}", parent.display()));
    }
    fs::copy(src, dst)
        .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", src.display(), dst.display()));
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap_or_else(|e| panic!("mkdir {}: {e}", dst.display()));
    for entry in fs::read_dir(src).unwrap_or_else(|e| panic!("readdir {}: {e}", src.display())) {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target);
        } else if path.is_file() {
            fs::copy(&path, &target)
                .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", path.display(), target.display()));
        }
    }
}

fn copy_headers_in_dir(src_dir: &Path, dst_dir: &Path) {
    fs::create_dir_all(dst_dir).unwrap_or_else(|e| panic!("mkdir {}: {e}", dst_dir.display()));
    for entry in
        fs::read_dir(src_dir).unwrap_or_else(|e| panic!("readdir {}: {e}", src_dir.display()))
    {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_file()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.ends_with(".h")
        {
            copy_file(&path, &dst_dir.join(name));
        }
    }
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

fn run_qemu(exe: &Path) -> Output {
    let mut cmd = Command::new("qemu-aarch64-static");
    cmd.args(["-L", AARCH64_SYSROOT]).arg(exe);
    run_cmd(cmd, "qemu-aarch64-static")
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
        "{label} reference exited {:?}\nstdout:\n{}\nstderr:\n{}",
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
    assert!(
        !got.stdout.is_empty(),
        "{label} produced unexpected empty stdout"
    );
    assert_eq!(
        got.stdout,
        expected.stdout,
        "{label} BYTE_IDENTICAL mismatch!\nref:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&expected.stdout),
        String::from_utf8_lossy(&got.stdout)
    );
}

fn json_string_array(items: &[&str]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        out.push('"');
        out.push_str(item);
        out.push('"');
    }
    out.push(']');
    out
}

const ZSTD_DRIVER_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "zstd.h"

static uint64_t fnv1a(const void *data, size_t len) {
    const unsigned char *p = (const unsigned char *)data;
    uint64_t h = 14695981039346656037ULL;
    for (size_t i = 0; i < len; i++) {
        h ^= (uint64_t)p[i];
        h *= 1099511628211ULL;
    }
    return h;
}

static unsigned char *make_payload(int kind, size_t *out_len) {
    size_t len = 0;
    if (kind == 0) {
        len = 0;
    } else if (kind == 1) {
        len = 2;
    } else if (kind == 2) {
        len = 4096;
    } else if (kind == 3) {
        len = 8192;
    } else {
        len = 32768;
    }
    unsigned char *buf = (unsigned char *)malloc(len > 0 ? len : 1);
    if (!buf) {
        fprintf(stderr, "oom\n");
        exit(1);
    }
    if (kind == 1) {
        buf[0] = 'h';
        buf[1] = 'i';
    } else if (kind == 2) {
        const char *pat = "UTINY-ZSTD-REPEAT-0123456789ABCDEF\n";
        size_t plen = strlen(pat);
        for (size_t i = 0; i < len; i++) {
            buf[i] = (unsigned char)pat[i % plen];
        }
    } else if (kind == 3) {
        uint64_t s = 0x123456789abcdef0ULL;
        for (size_t i = 0; i < len; i++) {
            s = s * 6364136223846793005ULL + 1442695040888963407ULL;
            buf[i] = (unsigned char)(s >> 32);
        }
    } else if (kind == 4) {
        size_t pos = 0;
        int row = 0;
        while (pos + 64 < len) {
            int n = snprintf((char *)buf + pos, len - pos,
                             "row=%04d bucket=%d key=item_%03d val=%u\n",
                             row, row % 17, row % 97, (unsigned)(row * 2654435761u));
            if (n <= 0) break;
            pos += (size_t)n;
            row++;
        }
        while (pos < len) {
            buf[pos++] = '.';
        }
    }
    *out_len = len;
    return buf;
}

static void roundtrip_oneshot(const char *tag, const unsigned char *src, size_t len, int level) {
    size_t bound = ZSTD_compressBound(len);
    unsigned char *comp = (unsigned char *)malloc(bound > 0 ? bound : 1);
    unsigned char *decomp = (unsigned char *)malloc(len > 0 ? len : 1);
    if (!comp || !decomp) exit(1);

    size_t csize = ZSTD_compress(comp, bound, src, len, level);
    if (ZSTD_isError(csize)) {
        fprintf(stderr, "compress error %s lvl=%d: %s\n", tag, level, ZSTD_getErrorName(csize));
        exit(1);
    }
    unsigned long long fcs = ZSTD_getFrameContentSize(comp, csize);
    if (fcs != (unsigned long long)len) {
        fprintf(stderr, "fcs mismatch %s lvl=%d: got=%llu want=%zu\n", tag, level, fcs, len);
        exit(1);
    }
    size_t dsize = ZSTD_decompress(decomp, len, comp, csize);
    if (ZSTD_isError(dsize) || dsize != len) {
        fprintf(stderr, "decompress error %s lvl=%d: %zu (%s)\n",
                tag, level, dsize, ZSTD_isError(dsize) ? ZSTD_getErrorName(dsize) : "len");
        exit(1);
    }
    if (len > 0 && memcmp(src, decomp, len) != 0) {
        fprintf(stderr, "content mismatch %s lvl=%d\n", tag, level);
        exit(1);
    }
    printf("oneshot=%s lvl=%d raw=%zu comp=%zu fcs=%llu fnv=%016llx\n",
           tag, level, len, csize, fcs, (unsigned long long)fnv1a(decomp, dsize));
    free(comp);
    free(decomp);
}

static void roundtrip_streaming(const unsigned char *src, size_t len, int level) {
    ZSTD_CStream *cs = ZSTD_createCStream();
    ZSTD_DStream *ds = ZSTD_createDStream();
    if (!cs || !ds) exit(1);
    size_t rc = ZSTD_initCStream(cs, level);
    if (ZSTD_isError(rc)) exit(1);

    size_t comp_cap = ZSTD_compressBound(len) + 256;
    unsigned char *comp = (unsigned char *)malloc(comp_cap);
    unsigned char *decomp = (unsigned char *)malloc(len + 64);
    if (!comp || !decomp) exit(1);

    size_t in_pos = 0;
    size_t comp_pos = 0;
    for (;;) {
        size_t chunk = len - in_pos;
        if (chunk > 137) chunk = 137;
        int last = (in_pos + chunk == len);
        ZSTD_inBuffer in_b = { src + in_pos, chunk, 0 };
        ZSTD_EndDirective mode = last ? ZSTD_e_end : ZSTD_e_continue;
        size_t rem = 0;
        do {
            size_t out_avail = comp_cap - comp_pos;
            if (out_avail > 61) out_avail = 61;
            ZSTD_outBuffer out_b = { comp + comp_pos, out_avail, 0 };
            rem = ZSTD_compressStream2(cs, &out_b, &in_b, mode);
            if (ZSTD_isError(rem)) {
                fprintf(stderr, "stream compress error: %s\n", ZSTD_getErrorName(rem));
                exit(1);
            }
            comp_pos += out_b.pos;
        } while ((last && rem != 0) || in_b.pos < in_b.size);
        in_pos += in_b.pos;
        if (last) break;
    }

    rc = ZSTD_initDStream(ds);
    if (ZSTD_isError(rc)) exit(1);
    size_t cin_pos = 0;
    size_t dec_pos = 0;
    size_t ret = 1;
    while (cin_pos < comp_pos || ret != 0) {
        size_t chunk = comp_pos - cin_pos;
        if (chunk > 53) chunk = 53;
        ZSTD_inBuffer in_b = { comp + cin_pos, chunk, 0 };
        while (in_b.pos < in_b.size || (cin_pos + in_b.pos == comp_pos && ret != 0)) {
            size_t out_avail = (len + 64) - dec_pos;
            if (out_avail > 79) out_avail = 79;
            ZSTD_outBuffer out_b = { decomp + dec_pos, out_avail, 0 };
            ret = ZSTD_decompressStream(ds, &out_b, &in_b);
            if (ZSTD_isError(ret)) {
                fprintf(stderr, "stream decompress error: %s\n", ZSTD_getErrorName(ret));
                exit(1);
            }
            dec_pos += out_b.pos;
            if (ret == 0) break;
        }
        cin_pos += in_b.pos;
        if (ret == 0) break;
    }
    if (dec_pos != len || memcmp(src, decomp, len) != 0) {
        fprintf(stderr, "stream roundtrip mismatch: got=%zu want=%zu\n", dec_pos, len);
        exit(1);
    }
    printf("stream lvl=%d raw=%zu comp=%zu fnv=%016llx\n",
           level, len, comp_pos, (unsigned long long)fnv1a(decomp, dec_pos));
    ZSTD_freeCStream(cs);
    ZSTD_freeDStream(ds);
    free(comp);
    free(decomp);
}

int main(void) {
    printf("version=%s\n", ZSTD_versionString());
    const char *names[5] = {"empty", "tiny", "repeat", "prng", "text32k"};
    int levels[4] = {1, 3, 9, 19};
    unsigned char *payloads[5];
    size_t lengths[5];
    for (int k = 0; k < 5; k++) {
        payloads[k] = make_payload(k, &lengths[k]);
        for (int l = 0; l < 4; l++) {
            roundtrip_oneshot(names[k], payloads[k], lengths[k], levels[l]);
        }
    }
    roundtrip_streaming(payloads[4], lengths[4], 3);
    roundtrip_streaming(payloads[3], lengths[3], 9);

    unsigned char corrupt[12] = {0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x58, 0xde, 0xad, 0xbe, 0xef, 0x01, 0x02};
    unsigned char out[64];
    size_t bad = ZSTD_decompress(out, sizeof(out), corrupt, sizeof(corrupt));
    printf("corrupt_is_err=%u name=%s\n", ZSTD_isError(bad), ZSTD_getErrorName(bad));

    unsigned char garbage[4] = {0xde, 0xad, 0xbe, 0xef};
    unsigned long long bad_fcs = ZSTD_getFrameContentSize(garbage, sizeof(garbage));
    printf("garbage_fcs_err=%d\n", bad_fcs == ZSTD_CONTENTSIZE_ERROR);

    for (int k = 0; k < 5; k++) free(payloads[k]);
    return 0;
}
"#;

// TEST-V2-W10-10C-ZSTD-01
#[test]
fn test_v2_w10_10c_zstd_01_x86_64_and_arm64_differential() {
    let zstd_dir = corpus_dir().join("zstd");
    assert!(
        zstd_dir.join("lib/zstd.h").is_file(),
        "missing external zstd corpus at {} (run `bash scripts/corpus/fetch-corpus.sh zstd`)",
        zstd_dir.display()
    );

    let tmp = TempDir::new("zstd");
    let mut files_with_driver: Vec<&str> = ZSTD_SOURCES.to_vec();
    files_with_driver.push("driver.c");
    let files_json = json_string_array(&files_with_driver);
    let project_json = format!(
        r#"{{
  "language_profile": "c11-native/0.5",
  "target": "native",
  "stdlib": true,
  "files": {files_json},
  "include_dirs": ["lib", "lib/common"],
  "defines": {{
    "ZSTD_DISABLE_ASM": "1",
    "ZSTD_LEGACY_SUPPORT": "0",
    "ZSTD_TRACE": "0"
  }}
}}
"#
    );

    let stage = |sub: &str, with_manifest: bool| {
        let dir = tmp.path(sub);
        fs::create_dir_all(&dir).expect("mkdir zstd stage");
        copy_headers_in_dir(&zstd_dir.join("lib"), &dir.join("lib"));
        copy_headers_in_dir(&zstd_dir.join("lib/common"), &dir.join("lib/common"));
        copy_headers_in_dir(&zstd_dir.join("lib/compress"), &dir.join("lib/compress"));
        copy_headers_in_dir(
            &zstd_dir.join("lib/decompress"),
            &dir.join("lib/decompress"),
        );
        for rel in ZSTD_SOURCES {
            copy_file(&zstd_dir.join(rel), &dir.join(rel));
        }
        fs::write(dir.join("driver.c"), ZSTD_DRIVER_C).expect("write zstd driver.c");
        if with_manifest {
            fs::write(dir.join("project.json"), &project_json).expect("write project.json");
        }
        dir
    };

    let x86_ref_dir = stage("x86_ref", false);
    let x86_utiny_dir = stage("x86_utiny", true);
    let arm64_ref_dir = stage("arm64_ref", false);
    let arm64_utiny_dir = stage("arm64_utiny", true);
    let utiny = utiny_bin();

    let ref_x86 = x86_ref_dir.join("zstd_ref_x86");
    let utiny_x86 = x86_utiny_dir.join("zstd_utiny_x86");
    let ref_arm64 = arm64_ref_dir.join("zstd_ref_arm64");
    let utiny_arm64 = arm64_utiny_dir.join("zstd_utiny_arm64");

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
                    "-DZSTD_DISABLE_ASM=1",
                    "-DZSTD_LEGACY_SUPPORT=0",
                    "-DZSTD_TRACE=0",
                    "-Ilib",
                    "-Ilib/common",
                ])
                .args(ZSTD_SOURCES)
                .args(["driver.c", "-o"])
                .arg(&ref_x86);
            (run_cmd(cmd, "clang-18 zstd x86_64"), t.elapsed())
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
            (run_cmd(cmd, "utiny zstd x86_64"), t.elapsed())
        });
        let h_ref_arm64 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(AARCH64_GCC);
            cmd.current_dir(&arm64_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DZSTD_DISABLE_ASM=1",
                    "-DZSTD_LEGACY_SUPPORT=0",
                    "-DZSTD_TRACE=0",
                    "-Ilib",
                    "-Ilib/common",
                ])
                .args(ZSTD_SOURCES)
                .args(["driver.c", "-o"])
                .arg(&ref_arm64);
            (
                run_cmd(cmd, "aarch64-linux-gnu-gcc zstd arm64"),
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
            (run_cmd(cmd, "utiny zstd arm64"), t.elapsed())
        });
        (
            h_ref_x86.join().expect("ref_x86 panicked"),
            h_utiny_x86.join().expect("utiny_x86 panicked"),
            h_ref_arm64.join().expect("ref_arm64 panicked"),
            h_utiny_arm64.join().expect("utiny_arm64 panicked"),
        )
    });
    let wall = wall_start.elapsed();

    assert_build_ok("zstd ref x86_64", &ref_x86_build);
    assert_build_ok("zstd utiny x86_64", &utiny_x86_build);
    assert_build_ok("zstd ref arm64", &ref_arm64_build);
    assert_build_ok("zstd utiny arm64", &utiny_arm64_build);
    check_elf64_aarch64(&utiny_arm64);

    let out_ref_x86 = run_cmd(Command::new(&ref_x86), "run zstd ref x86_64");
    let out_utiny_x86 = run_cmd(Command::new(&utiny_x86), "run zstd utiny x86_64");
    let out_ref_arm64 = run_qemu(&ref_arm64);
    let out_utiny_arm64 = run_qemu(&utiny_arm64);

    assert_stdout_byte_identical("zstd x86_64", &out_utiny_x86, &out_ref_x86);
    assert_stdout_byte_identical("zstd arm64", &out_utiny_arm64, &out_ref_arm64);
    assert_stdout_byte_identical("zstd x86_64 vs arm64", &out_utiny_arm64, &out_utiny_x86);

    println!(
        "TEST-V2-W10-10C-ZSTD-01: tus=26 stdout_bytes={} wall={:.2}s (ref_x86={:.2}s utiny_x86={:.2}s ref_arm64={:.2}s utiny_arm64={:.2}s)",
        out_utiny_x86.stdout.len(),
        wall.as_secs_f64(),
        d_ref_x86.as_secs_f64(),
        d_utiny_x86.as_secs_f64(),
        d_ref_arm64.as_secs_f64(),
        d_utiny_arm64.as_secs_f64(),
    );
}

const LUA_DRIVER_C: &str = r#"#include <stdio.h>
#include <stdlib.h>
#include "lua.h"
#include "lauxlib.h"
#include "lualib.h"

static const char *SCRIPT =
    "local function make_counter(start)\n"
    "  local n = start\n"
    "  return function(step)\n"
    "    n = n + (step or 1)\n"
    "    return n\n"
    "  end\n"
    "end\n"
    "local c1 = make_counter(10)\n"
    "local c2 = make_counter(100)\n"
    "print('closure=' .. c1() .. ',' .. c1(5) .. ',' .. c2(2))\n"
    "\n"
    "local function fib(n)\n"
    "  if n <= 1 then return n end\n"
    "  return fib(n - 1) + fib(n - 2)\n"
    "end\n"
    "local function tail_sum(n, acc)\n"
    "  if n == 0 then return acc end\n"
    "  return tail_sum(n - 1, acc + n)\n"
    "end\n"
    "print('rec=' .. fib(18) .. ',' .. tail_sum(50000, 0))\n"
    "\n"
    "local co = coroutine.create(function(limit)\n"
    "  for i = 1, limit do\n"
    "    coroutine.yield(i * i)\n"
    "  end\n"
    "  return 'done'\n"
    "end)\n"
    "local co_out = {}\n"
    "while coroutine.status(co) ~= 'dead' do\n"
    "  local ok, v = coroutine.resume(co, 5)\n"
    "  assert(ok)\n"
    "  co_out[#co_out + 1] = tostring(v)\n"
    "end\n"
    "print('coro=' .. table.concat(co_out, ','))\n"
    "\n"
    "local Vec = {}\n"
    "Vec.__index = Vec\n"
    "function Vec.new(x, y)\n"
    "  return setmetatable({x = x, y = y}, Vec)\n"
    "end\n"
    "function Vec.__add(a, b)\n"
    "  return Vec.new(a.x + b.x, a.y + b.y)\n"
    "end\n"
    "function Vec.__tostring(v)\n"
    "  return string.format('(%d,%d)', v.x, v.y)\n"
    "end\n"
    "function Vec:dot(other)\n"
    "  return self.x * other.x + self.y * other.y\n"
    "end\n"
    "local v1, v2 = Vec.new(3, 4), Vec.new(-1, 7)\n"
    "print('meta=' .. tostring(v1 + v2) .. ' dot=' .. v1:dot(v2))\n"
    "\n"
    "local ok1, res1 = pcall(function() return 100 // 4 end)\n"
    "local ok2, res2 = pcall(function() error('boom', 0) end)\n"
    "local ok3, res3 = xpcall(function() error('xboom', 0) end, function(e) return 'caught:' .. e end)\n"
    "print(string.format('err=%s:%s,%s:%s,%s:%s', tostring(ok1), tostring(res1), tostring(ok2), tostring(res2), tostring(ok3), tostring(res3)))\n"
    "\n"
    "local s, n = string.gsub('alpha=12 beta=34 gamma=56', '(%a+)=(%d+)', function(k, v)\n"
    "  return k .. ':' .. (tonumber(v) * 2)\n"
    "end)\n"
    "local mk, mv = string.match('ver=5.4.7', '(%a+)=(%d+%.%d+%.%d+)')\n"
    "print('str=' .. s .. ' n=' .. n .. ' m=' .. mk .. ':' .. mv)\n"
    "\n"
    "local words = {'delta', 'alpha', 'charlie', 'bravo'}\n"
    "table.sort(words, function(a, b) return a > b end)\n"
    "print('sort=' .. table.concat(words, '|'))\n"
    "\n"
    "print(string.format('math=%.6f,%.6f,%.6f,%d,%d,%d,%d',\n"
    "  math.sqrt(144), math.sin(0), math.cos(0),\n"
    "  math.floor(3.9), math.ceil(3.1), math.maxinteger, math.mininteger))\n"
    "\n"
    "local u = 'A\\xC3\\xA9\\xE2\\x82\\xAC'\n"
    "local cps = {}\n"
    "for _, cp in utf8.codes(u) do\n"
    "  cps[#cps + 1] = string.format('%x', cp)\n"
    "end\n"
    "print('utf8=' .. utf8.len(u) .. ':' .. table.concat(cps, ','))\n"
    "\n"
    "collectgarbage('collect')\n"
    "print('ver=' .. _VERSION)\n";

int main(void) {
    lua_State *L = luaL_newstate();
    if (!L) {
        fprintf(stderr, "luaL_newstate failed\n");
        return 1;
    }
    luaL_openlibs(L);
    if (luaL_dostring(L, SCRIPT) != LUA_OK) {
        fprintf(stderr, "lua error: %s\n", lua_tostring(L, -1));
        lua_close(L);
        return 1;
    }
    lua_close(L);
    return 0;
}
"#;

// TEST-V2-W10-10C-LUA-01
#[test]
fn test_v2_w10_10c_lua_01_x86_64_and_arm64_differential() {
    let lua_dir = corpus_dir().join("lua");
    assert!(
        lua_dir.join("lvm.c").is_file() && lua_dir.join("lua.h").is_file(),
        "missing external lua corpus at {} (run `bash scripts/corpus/fetch-corpus.sh lua`)",
        lua_dir.display()
    );

    let tmp = TempDir::new("lua");
    let mut files_with_driver: Vec<&str> = LUA_SOURCES.to_vec();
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
    "LUA_USE_LINUX": "1"
  }}
}}
"#
    );

    let stage = |sub: &str, with_manifest: bool| {
        let dir = tmp.path(sub);
        fs::create_dir_all(&dir).expect("mkdir lua stage");
        copy_headers_in_dir(&lua_dir, &dir);
        for rel in LUA_SOURCES {
            copy_file(&lua_dir.join(rel), &dir.join(rel));
        }
        fs::write(dir.join("driver.c"), LUA_DRIVER_C).expect("write lua driver.c");
        if with_manifest {
            fs::write(dir.join("project.json"), &project_json).expect("write project.json");
        }
        dir
    };

    let x86_ref_dir = stage("x86_ref", false);
    let x86_utiny_dir = stage("x86_utiny", true);
    let arm64_ref_dir = stage("arm64_ref", false);
    let arm64_utiny_dir = stage("arm64_utiny", true);
    let utiny = utiny_bin();

    let ref_x86 = x86_ref_dir.join("lua_ref_x86");
    let utiny_x86 = x86_utiny_dir.join("lua_utiny_x86");
    let ref_arm64 = arm64_ref_dir.join("lua_ref_arm64");
    let utiny_arm64 = arm64_utiny_dir.join("lua_utiny_arm64");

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
                .args(["-std=gnu11", "-O2", "-DLUA_USE_LINUX=1", "-I."])
                .args(LUA_SOURCES)
                .args(["driver.c", "-lm", "-ldl", "-o"])
                .arg(&ref_x86);
            (run_cmd(cmd, "clang-18 lua x86_64"), t.elapsed())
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
                .args(["-l", "m", "-l", "dl"]);
            (run_cmd(cmd, "utiny lua x86_64"), t.elapsed())
        });
        let h_ref_arm64 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(AARCH64_GCC);
            cmd.current_dir(&arm64_ref_dir)
                .args(["-std=gnu11", "-O2", "-DLUA_USE_LINUX=1", "-I."])
                .args(LUA_SOURCES)
                .args(["driver.c", "-lm", "-ldl", "-o"])
                .arg(&ref_arm64);
            (run_cmd(cmd, "aarch64-linux-gnu-gcc lua arm64"), t.elapsed())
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
                .args(["-l", "m", "-l", "dl"]);
            (run_cmd(cmd, "utiny lua arm64"), t.elapsed())
        });
        (
            h_ref_x86.join().expect("ref_x86 panicked"),
            h_utiny_x86.join().expect("utiny_x86 panicked"),
            h_ref_arm64.join().expect("ref_arm64 panicked"),
            h_utiny_arm64.join().expect("utiny_arm64 panicked"),
        )
    });
    let wall = wall_start.elapsed();

    assert_build_ok("lua ref x86_64", &ref_x86_build);
    assert_build_ok("lua utiny x86_64", &utiny_x86_build);
    assert_build_ok("lua ref arm64", &ref_arm64_build);
    assert_build_ok("lua utiny arm64", &utiny_arm64_build);
    check_elf64_aarch64(&utiny_arm64);

    let out_ref_x86 = run_cmd(Command::new(&ref_x86), "run lua ref x86_64");
    let out_utiny_x86 = run_cmd(Command::new(&utiny_x86), "run lua utiny x86_64");
    let out_ref_arm64 = run_qemu(&ref_arm64);
    let out_utiny_arm64 = run_qemu(&utiny_arm64);

    assert_stdout_byte_identical("lua x86_64", &out_utiny_x86, &out_ref_x86);
    assert_stdout_byte_identical("lua arm64", &out_utiny_arm64, &out_ref_arm64);
    assert_stdout_byte_identical("lua x86_64 vs arm64", &out_utiny_arm64, &out_utiny_x86);

    println!(
        "TEST-V2-W10-10C-LUA-01: tus=32 stdout_bytes={} wall={:.2}s (ref_x86={:.2}s utiny_x86={:.2}s ref_arm64={:.2}s utiny_arm64={:.2}s)",
        out_utiny_x86.stdout.len(),
        wall.as_secs_f64(),
        d_ref_x86.as_secs_f64(),
        d_utiny_x86.as_secs_f64(),
        d_ref_arm64.as_secs_f64(),
        d_utiny_arm64.as_secs_f64(),
    );
}

const MUSL_DRIVER_C: &str = r#"#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef struct { int quot; int rem; } utiny_div_t;
typedef struct { long quot; long rem; } utiny_ldiv_t;

size_t utiny_musl_strlcpy(char *d, const char *s, size_t n);
size_t utiny_musl_strlcat(char *d, const char *s, size_t n);
void *utiny_musl_memccpy(void *d, const void *s, int c, size_t n);
void *utiny_musl_memrchr(const void *m, int c, size_t n);
char *utiny_musl_strchrnul(const char *s, int c);
char *utiny_musl_strchr(const char *s, int c);
size_t utiny_musl_strcspn(const char *s, const char *c);
char *utiny_musl_strrchr(const char *s, int c);
char *utiny_musl_stpcpy(char *d, const char *s);
char *utiny_musl_strcpy(char *d, const char *s);
void *utiny_musl_memmem(const void *h0, size_t k, const void *n0, size_t l);
size_t utiny_musl_strspn(const char *s, const char *c);
char *utiny_musl_strpbrk(const char *s, const char *b);
char *utiny_musl_strstr(const char *h, const char *n);
void *utiny_musl_bsearch(const void *key, const void *base, size_t nel, size_t width,
                         int (*cmp)(const void *, const void *));
utiny_div_t utiny_musl_div(int num, int den);
utiny_ldiv_t utiny_musl_ldiv(long num, long den);
double utiny_musl_cbrt(double x);
double utiny_musl_fmod(double x, double y);
float utiny_musl_fmodf(float x, float y);
double utiny_musl_frexp(double x, int *e);
double utiny_musl_scalbn(double x, int n);
double utiny_musl_fdim(double x, double y);
float utiny_musl_copysignf(float x, float y);
int utiny_musl___fpclassify(double x);

static int cmp_int(const void *a, const void *b) {
    int va = *(const int *)a;
    int vb = *(const int *)b;
    return (va > vb) - (va < vb);
}

int main(void) {
    char buf[16];
    size_t r1 = utiny_musl_strlcpy(buf, "hello-musl-world", 10);
    printf("strlcpy=%zu:%s\n", r1, buf);
    size_t r2 = utiny_musl_strlcat(buf, "123456", sizeof(buf));
    printf("strlcat=%zu:%s\n", r2, buf);

    char cpy[16];
    memset(cpy, 'X', sizeof(cpy));
    cpy[15] = '\0';
    void *mc = utiny_musl_memccpy(cpy, "abc:def", ':', 10);
    printf("memccpy=%ld:%s\n", mc ? (long)((char *)mc - cpy) : -1L, cpy);

    const char *hay = "abracadabra";
    const char *mr = (const char *)utiny_musl_memrchr(hay, 'r', 11);
    printf("memrchr=%ld\n", mr ? (long)(mr - hay) : -1L);
    printf("strchrnul=%ld:%ld\n",
           (long)(utiny_musl_strchrnul(hay, 'c') - hay),
           (long)(utiny_musl_strchrnul(hay, 'z') - hay));
    const char *sc = utiny_musl_strchr(hay, 'd');
    printf("strchr=%ld:%d\n", sc ? (long)(sc - hay) : -1L, utiny_musl_strchr(hay, 'z') == NULL);
    printf("strcspn=%zu strspn=%zu\n",
           utiny_musl_strcspn("xyz123abc", "0123456789"),
           utiny_musl_strspn("1234abc", "0123456789"));
    const char *sr = utiny_musl_strrchr(hay, 'a');
    printf("strrchr=%ld\n", sr ? (long)(sr - hay) : -1L);

    char dst[32];
    char *endp = utiny_musl_stpcpy(dst, "utiny");
    utiny_musl_strcpy(endp, "-aarch64");
    printf("cpy=%s\n", dst);

    const char *mm = (const char *)utiny_musl_memmem("0123456789abcdef", 16, "9ab", 3);
    const char *sp = utiny_musl_strpbrk("hello, world!", " ,!");
    const char *ss = utiny_musl_strstr("compiler-infra-v2", "infra");
    printf("mm=%ld sp=%ld ss=%ld\n",
           mm ? (long)(mm - "0123456789abcdef") : -1L,
           sp ? (long)(sp - "hello, world!") : -1L,
           ss ? (long)(ss - "compiler-infra-v2") : -1L);

    int arr[7] = {-11, -3, 0, 7, 19, 42, 99};
    int k1 = 19, k2 = 8;
    int *f1 = (int *)utiny_musl_bsearch(&k1, arr, 7, sizeof(int), cmp_int);
    int *f2 = (int *)utiny_musl_bsearch(&k2, arr, 7, sizeof(int), cmp_int);
    printf("bsearch=%ld:%d\n", f1 ? (long)(f1 - arr) : -1L, f2 == NULL);

    utiny_div_t dv = utiny_musl_div(-29, 6);
    utiny_ldiv_t ldv = utiny_musl_ldiv(10000000007L, 12345L);
    printf("div=%d,%d ldiv=%ld,%ld\n", dv.quot, dv.rem, ldv.quot, ldv.rem);

    int exp = 0;
    double fr = utiny_musl_frexp(12.0, &exp);
    printf("math=%.9f,%.9f,%.6f,%.6f,%.6f,%.6f,%.6f\n",
           utiny_musl_cbrt(27.0),
           utiny_musl_cbrt(-125.0),
           utiny_musl_fmod(17.5, 4.0),
           (double)utiny_musl_fmodf(13.25f, 3.0f),
           fr,
           utiny_musl_scalbn(1.5, 4),
           utiny_musl_fdim(9.5, 3.25));
    printf("frexp_e=%d copysignf=%.2f fp=%d,%d,%d\n",
           exp,
           (double)utiny_musl_copysignf(3.5f, -1.0f),
           utiny_musl___fpclassify(0.0),
           utiny_musl___fpclassify(1.5),
           utiny_musl___fpclassify(1.0 / 0.0));
    return 0;
}
"#;

const BUSYBOX_DRIVER_C: &str = r#"#include "libbb.h"

int main(void) {
    char s1[] = "   \t  hello busybox   \r\n";
    char *ws = skip_whitespace("  \t abc def");
    char *nws = skip_non_whitespace("abc def");
    printf("ws=[%s] nws=[%s]\n", ws, nws);

    printf("idx=%d,%d\n",
           index_in_strings("one\0two\0three\0", "two"),
           index_in_strings("one\0two\0three\0", "four"));
    printf("pref=%s suff=%s nth=%s\n",
           is_prefixed_with("utiny-bb", "utiny-") ? "yes" : "no",
           is_suffixed_with("utiny-bb", "-bb") ? "yes" : "no",
           nth_string("one\0two\0three\0", 1));

    char t1[] = "  padded text  \t";
    char *trimmed = trim(t1);
    char *lc = last_char_is("path/to/dir/", '/');
    chomp(s1);
    char lower[] = "UtInY-BB-1.36.1";
    str_tolower(lower);
    printf("trim=[%s] lc=%d chomp=[%s] lower=[%s]\n",
           trimmed, lc != NULL, s1, lower);

    char dst[8];
    safe_strncpy(dst, "0123456789", sizeof(dst));
    const char *en = endofname("var_name42=value");
    printf("safe=[%s] endofname=[%s]\n", dst, en);

    const uint8_t pkt[7] = {0x45, 0x00, 0x00, 0x3c, 0x1c, 0x46, 0x40};
    printf("cksum=0x%04x\n", (unsigned)inet_cksum(pkt, (int)sizeof(pkt)));

    const char *rr = strrstr("foo-bar-foo-baz", "foo");
    printf("strrstr=%ld\n", rr ? (long)(rr - "foo-bar-foo-baz") : -1L);
    printf("isqrt=%lu,%lu,%lu\n",
           isqrt(0ULL),
           isqrt(144ULL),
           isqrt(123456789012345ULL));

    char url1[] = "hello+world%21%3F%41";
    char url2[] = "safe%2Fpath";
    char *pd1 = percent_decode_in_place(url1, 0);
    char *pd2 = percent_decode_in_place(url2, 1);
    printf("pd1=[%s] pd2_strict_slash=%d\n", pd1 ? pd1 : "NULL", pd2 != url2);
    return 0;
}
"#;

// TEST-V2-W10-10C-ARM64-MUSL-BB-01
#[test]
fn test_v2_w10_10c_arm64_musl_bb_01_differential() {
    let musl_dir = corpus_dir().join("musl");
    let bb_dir = corpus_dir().join("busybox");
    assert!(
        musl_dir.join("tools/mkalltypes.sed").is_file()
            && musl_dir.join("arch/aarch64/bits/alltypes.h.in").is_file(),
        "missing external musl corpus at {}",
        musl_dir.display()
    );
    assert!(
        bb_dir.join("include/autoconf.h").is_file() && bb_dir.join("libbb/isqrt.c").is_file(),
        "missing external busybox corpus at {}",
        bb_dir.display()
    );

    let tmp = TempDir::new("arm64-musl-bb");

    // ---- Stage musl 1.2.5 (never touch /tmp/utiny-corpus/musl) ----
    let musl_stage_base = |sub: &str| {
        let dir = tmp.path(sub);
        fs::create_dir_all(&dir).expect("mkdir musl stage");
        copy_dir_recursive(&musl_dir.join("arch/aarch64"), &dir.join("arch/aarch64"));
        copy_dir_recursive(&musl_dir.join("arch/generic"), &dir.join("arch/generic"));
        copy_dir_recursive(&musl_dir.join("include"), &dir.join("include"));
        copy_dir_recursive(&musl_dir.join("src/include"), &dir.join("src/include"));
        copy_dir_recursive(&musl_dir.join("src/internal"), &dir.join("src/internal"));
        let ver_h = musl_dir.join("obj/src/internal/version.h");
        if ver_h.is_file() {
            copy_file(&ver_h, &dir.join("obj/src/internal/version.h"));
        } else {
            fs::create_dir_all(dir.join("obj/src/internal")).expect("mkdir obj/src/internal");
            fs::write(
                dir.join("obj/src/internal/version.h"),
                "#define VERSION \"1.2.5\"\n",
            )
            .expect("write version.h");
        }
        for rel in MUSL_SOURCES {
            copy_file(&musl_dir.join(rel), &dir.join(rel));
        }
        let gen_bits = dir.join("gen_inc/bits");
        fs::create_dir_all(&gen_bits).expect("mkdir gen_inc/bits");
        let sed_out = run_cmd(
            {
                let mut cmd = Command::new("sed");
                cmd.arg("-f")
                    .arg(musl_dir.join("tools/mkalltypes.sed"))
                    .arg(musl_dir.join("arch/aarch64/bits/alltypes.h.in"))
                    .arg(musl_dir.join("include/alltypes.h.in"));
                cmd
            },
            "sed mkalltypes.sed",
        );
        assert!(
            sed_out.status.success(),
            "mkalltypes.sed failed: {}",
            String::from_utf8_lossy(&sed_out.stderr)
        );
        fs::write(gen_bits.join("alltypes.h"), sed_out.stdout).expect("write alltypes.h");
        dir
    };

    let musl_ref_dir = musl_stage_base("musl_ref");
    let musl_utiny_dir = musl_stage_base("musl_utiny");

    let mut musl_defines = String::from("    \"_XOPEN_SOURCE\": \"700\"");
    let mut musl_gcc_defs: Vec<String> = vec!["-D_XOPEN_SOURCE=700".to_owned()];
    for (from, to) in MUSL_RENAMES {
        musl_defines.push_str(&format!(",\n    \"{from}\": \"{to}\""));
        musl_gcc_defs.push(format!("-D{from}={to}"));
    }
    let musl_files_json = json_string_array(MUSL_SOURCES);
    let musl_manifest = format!(
        r#"{{
  "language_profile": "c11-native/0.5",
  "target": "native",
  "stdlib": false,
  "files": {musl_files_json},
  "include_dirs": [
    "arch/aarch64",
    "arch/generic",
    "obj/src/internal",
    "src/include",
    "src/internal",
    "gen_inc",
    "include"
  ],
  "defines": {{
{musl_defines}
  }}
}}
"#
    );
    fs::write(musl_utiny_dir.join("project.json"), musl_manifest).expect("write musl project.json");
    fs::write(musl_utiny_dir.join("driver.c"), MUSL_DRIVER_C).expect("write musl driver.c");
    fs::write(musl_ref_dir.join("driver.c"), MUSL_DRIVER_C).expect("write musl ref driver.c");

    // ---- Stage busybox 1.36.1 (never touch /tmp/utiny-corpus/busybox) ----
    let bb_stage_base = |sub: &str| {
        let dir = tmp.path(sub);
        fs::create_dir_all(&dir).expect("mkdir busybox stage");
        copy_dir_recursive(&bb_dir.join("include"), &dir.join("include"));
        copy_headers_in_dir(&bb_dir.join("libbb"), &dir.join("libbb"));
        for rel in BUSYBOX_SOURCES {
            copy_file(&bb_dir.join(rel), &dir.join(rel));
        }
        fs::write(dir.join("driver.c"), BUSYBOX_DRIVER_C).expect("write busybox driver.c");
        dir
    };

    let bb_ref_dir = bb_stage_base("bb_ref");
    let bb_utiny_dir = bb_stage_base("bb_utiny");
    let mut bb_files: Vec<&str> = BUSYBOX_SOURCES.to_vec();
    bb_files.push("driver.c");
    let bb_files_json = json_string_array(&bb_files);
    let bb_manifest = format!(
        r#"{{
  "language_profile": "c11-native/0.5",
  "target": "native",
  "stdlib": true,
  "files": {bb_files_json},
  "include_dirs": ["include", "libbb"],
  "forced_includes": ["include/autoconf.h"],
  "defines": {{
    "_GNU_SOURCE": "1",
    "BB_VER": "\"1.36.1\"",
    "BB_BT": "AUTOCONF_TIMESTAMP"
  }}
}}
"#
    );
    fs::write(bb_utiny_dir.join("project.json"), bb_manifest).expect("write bb project.json");

    let utiny = utiny_bin();
    let musl_utiny_obj = musl_utiny_dir.join("musl_sub.o");
    let musl_utiny_exe = musl_utiny_dir.join("musl_utiny_arm64");
    let musl_ref_exe = musl_ref_dir.join("musl_ref_arm64");
    let bb_utiny_exe = bb_utiny_dir.join("bb_utiny_arm64");
    let bb_ref_exe = bb_ref_dir.join("bb_ref_arm64");

    let wall_start = Instant::now();
    let (
        (musl_utiny_build, d_musl_utiny),
        (musl_ref_build, d_musl_ref),
        (bb_utiny_build, d_bb_utiny),
        (bb_ref_build, d_bb_ref),
    ) = std::thread::scope(|s| {
        let h_musl_utiny = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(utiny);
            cmd.current_dir(&musl_utiny_dir)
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
                    "--emit",
                    "obj",
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&musl_utiny_obj);
            let out = run_cmd(cmd, "utiny musl arm64 obj");
            if !out.status.success() {
                return (out, t.elapsed());
            }
            let mut link = Command::new(AARCH64_GCC);
            link.current_dir(&musl_utiny_dir)
                .args(["-std=gnu11", "-O2", "driver.c"])
                .arg(&musl_utiny_obj)
                .args(["-o"])
                .arg(&musl_utiny_exe);
            (run_cmd(link, "link musl utiny arm64"), t.elapsed())
        });
        let h_musl_ref = s.spawn(|| {
            let t = Instant::now();
            let mut objs = Vec::new();
            for (idx, rel) in MUSL_SOURCES.iter().enumerate() {
                let obj = musl_ref_dir.join(format!("m_{idx}.o"));
                let mut cmd = Command::new(AARCH64_GCC);
                cmd.current_dir(&musl_ref_dir)
                    .args([
                        "-std=gnu11",
                        "-O2",
                        "-ffreestanding",
                        "-nostdinc",
                        "-Iarch/aarch64",
                        "-Iarch/generic",
                        "-Iobj/src/internal",
                        "-Isrc/include",
                        "-Isrc/internal",
                        "-Igen_inc",
                        "-Iinclude",
                    ])
                    .args(&musl_gcc_defs)
                    .args(["-c", rel, "-o"])
                    .arg(&obj);
                let out = run_cmd(cmd, &format!("gcc musl {rel}"));
                if !out.status.success() {
                    return (out, t.elapsed());
                }
                objs.push(obj);
            }
            let mut link = Command::new(AARCH64_GCC);
            link.current_dir(&musl_ref_dir)
                .args(["-std=gnu11", "-O2", "driver.c"])
                .args(&objs)
                .args(["-o"])
                .arg(&musl_ref_exe);
            (run_cmd(link, "link musl ref arm64"), t.elapsed())
        });
        let h_bb_utiny = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(utiny);
            cmd.current_dir(&bb_utiny_dir)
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
                .arg(&bb_utiny_exe);
            (run_cmd(cmd, "utiny busybox arm64"), t.elapsed())
        });
        let h_bb_ref = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(AARCH64_GCC);
            cmd.current_dir(&bb_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-D_GNU_SOURCE=1",
                    "-DBB_VER=\"1.36.1\"",
                    "-DBB_BT=AUTOCONF_TIMESTAMP",
                    "-include",
                    "include/autoconf.h",
                    "-Iinclude",
                    "-Ilibbb",
                ])
                .args(BUSYBOX_SOURCES)
                .args(["driver.c", "-o"])
                .arg(&bb_ref_exe);
            (
                run_cmd(cmd, "aarch64-linux-gnu-gcc busybox arm64"),
                t.elapsed(),
            )
        });
        (
            h_musl_utiny.join().expect("musl_utiny panicked"),
            h_musl_ref.join().expect("musl_ref panicked"),
            h_bb_utiny.join().expect("bb_utiny panicked"),
            h_bb_ref.join().expect("bb_ref panicked"),
        )
    });
    let wall = wall_start.elapsed();

    assert_build_ok("musl ref arm64", &musl_ref_build);
    assert_build_ok("musl utiny arm64", &musl_utiny_build);
    assert_build_ok("busybox ref arm64", &bb_ref_build);
    assert_build_ok("busybox utiny arm64", &bb_utiny_build);
    check_elf64_aarch64(&musl_utiny_exe);
    check_elf64_aarch64(&bb_utiny_exe);

    let out_musl_ref = run_qemu(&musl_ref_exe);
    let out_musl_utiny = run_qemu(&musl_utiny_exe);
    let out_bb_ref = run_qemu(&bb_ref_exe);
    let out_bb_utiny = run_qemu(&bb_utiny_exe);

    assert_stdout_byte_identical("musl arm64", &out_musl_utiny, &out_musl_ref);
    assert_stdout_byte_identical("busybox arm64", &out_bb_utiny, &out_bb_ref);

    println!(
        "TEST-V2-W10-10C-ARM64-MUSL-BB-01: musl_tus=25 musl_stdout_bytes={} bb_tus=12 bb_stdout_bytes={} wall={:.2}s (musl_utiny={:.2}s musl_ref={:.2}s bb_utiny={:.2}s bb_ref={:.2}s)",
        out_musl_utiny.stdout.len(),
        out_bb_utiny.stdout.len(),
        wall.as_secs_f64(),
        d_musl_utiny.as_secs_f64(),
        d_musl_ref.as_secs_f64(),
        d_bb_utiny.as_secs_f64(),
        d_bb_ref.as_secs_f64(),
    );
}
