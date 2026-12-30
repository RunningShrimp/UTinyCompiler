//! Wave 8 Track 8D (`TEST-V2-W8-ARM64-01`, `TEST-V2-W8-ARM64-02`, `AC-W8-05`):
//! direct `aarch64-unknown-linux-gnu` cross-build verification for:
//! - External `libuv` v1.49.2 event-loop library (all 35 Linux/Unix C TUs)
//! - External `zlib` v1.3.1 compression library (11 core C TUs)
//!
//! Differential execution runs under `qemu-aarch64-static -L /usr/aarch64-linux-gnu`
//! against `aarch64-linux-gnu-gcc -std=gnu11 -O2`, requiring `BYTE_IDENTICAL`
//! stdout. Never modifies `UTINY_CORPUS_DIR`.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const AARCH64_TRIPLE: &str = "aarch64-unknown-linux-gnu";
const AARCH64_GCC: &str = "aarch64-linux-gnu-gcc";
const AARCH64_SYSROOT: &str = "/usr/aarch64-linux-gnu";

const LIBUV_SOURCES: &[&str] = &[
    "src/fs-poll.c",
    "src/idna.c",
    "src/inet.c",
    "src/random.c",
    "src/strscpy.c",
    "src/strtok.c",
    "src/thread-common.c",
    "src/threadpool.c",
    "src/timer.c",
    "src/uv-common.c",
    "src/uv-data-getter-setters.c",
    "src/version.c",
    "src/unix/async.c",
    "src/unix/core.c",
    "src/unix/dl.c",
    "src/unix/fs.c",
    "src/unix/getaddrinfo.c",
    "src/unix/getnameinfo.c",
    "src/unix/loop-watcher.c",
    "src/unix/loop.c",
    "src/unix/pipe.c",
    "src/unix/poll.c",
    "src/unix/process.c",
    "src/unix/random-devurandom.c",
    "src/unix/signal.c",
    "src/unix/stream.c",
    "src/unix/tcp.c",
    "src/unix/thread.c",
    "src/unix/tty.c",
    "src/unix/udp.c",
    "src/unix/proctitle.c",
    "src/unix/linux.c",
    "src/unix/procfs-exepath.c",
    "src/unix/random-getrandom.c",
    "src/unix/random-sysctl-linux.c",
];

const ZLIB_SOURCES: &[&str] = &[
    "adler32.c",
    "compress.c",
    "crc32.c",
    "deflate.c",
    "infback.c",
    "inffast.c",
    "inflate.c",
    "inftrees.c",
    "trees.c",
    "uncompr.c",
    "zutil.c",
];

const ZLIB_HEADERS: &[&str] = &[
    "crc32.h",
    "deflate.h",
    "gzguts.h",
    "inffast.h",
    "inffixed.h",
    "inflate.h",
    "inftrees.h",
    "trees.h",
    "zconf.h",
    "zlib.h",
    "zutil.h",
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w8d-arm64-{tag}-{}-{}",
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

fn cross_c_tools_ready(test_id: &str) -> bool {
    if !tool_exists("qemu-aarch64-static")
        || !tool_exists(AARCH64_GCC)
        || !Path::new(AARCH64_SYSROOT).is_dir()
    {
        eprintln!(
            "SKIP {test_id}: missing qemu-aarch64-static, {AARCH64_GCC}, or {AARCH64_SYSROOT}"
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

fn utiny_cross_build(
    dir: &Path,
    emit: &str,
    out_path: &Path,
    link_libs: &[&str],
) -> (Output, Duration) {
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
        AARCH64_GCC,
        "--sysroot",
        AARCH64_SYSROOT,
        "--emit",
        emit,
        "--opt-level",
        "2",
        "--out",
        out_path.to_str().expect("utf8 out path"),
    ]);
    for lib in link_libs {
        cmd.args(["-l", lib]);
    }
    let out = run_cmd(cmd, &format!("utiny cross build --emit {emit}"));
    (out, start.elapsed())
}

fn run_qemu(exe: &Path) -> Output {
    let mut cmd = Command::new("qemu-aarch64-static");
    cmd.args(["-L", AARCH64_SYSROOT]).arg(exe);
    run_cmd(cmd, "qemu-aarch64-static")
}

fn copy_headers_in_dir(tmp: &TempDir, src_dir: &Path, dst_rel: &str) {
    for entry in fs::read_dir(src_dir).expect("read header dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_file()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.ends_with(".h")
        {
            tmp.copy_from(&path, &format!("{dst_rel}/{name}"));
        }
    }
}

const LIBUV_DRIVER_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <uv.h>

extern ssize_t uv__strscpy(char *d, const char *s, size_t n);

static void check_uv(int rc, const char *what) {
    if (rc < 0) {
        fprintf(stderr, "UV ERROR in %s: %d (%s)\n", what, rc, uv_strerror(rc));
        exit(1);
    }
}

/* ---- timers + idle/prepare/check sequencing ---- */
static int g_timer_seq[4];
static int g_timer_seq_len = 0;
static int g_repeat_count = 0;
static int g_phase_seq[12];
static int g_phase_len = 0;
static int g_idle_count = 0;
static int g_prepare_count = 0;
static int g_check_count = 0;

static void record_phase(int p) {
    if (g_phase_len < 12) {
        g_phase_seq[g_phase_len++] = p;
    }
}

static void timer_order_cb(uv_timer_t *h) {
    int id = *(int *)h->data;
    g_timer_seq[g_timer_seq_len++] = id;
    uv_close((uv_handle_t *)h, NULL);
}

static void timer_repeat_cb(uv_timer_t *h) {
    g_repeat_count++;
    if (g_repeat_count == 3) {
        check_uv(uv_timer_stop(h), "uv_timer_stop");
        uv_close((uv_handle_t *)h, NULL);
    }
}

static void idle_cb(uv_idle_t *h) {
    record_phase(1);
    g_idle_count++;
    if (g_idle_count == 2) {
        check_uv(uv_idle_stop(h), "uv_idle_stop");
        uv_close((uv_handle_t *)h, NULL);
    }
}

static void prepare_cb(uv_prepare_t *h) {
    record_phase(2);
    g_prepare_count++;
    if (g_prepare_count == 2) {
        check_uv(uv_prepare_stop(h), "uv_prepare_stop");
        uv_close((uv_handle_t *)h, NULL);
    }
}

static void check_cb(uv_check_t *h) {
    record_phase(3);
    g_check_count++;
    if (g_check_count == 2) {
        check_uv(uv_check_stop(h), "uv_check_stop");
        uv_close((uv_handle_t *)h, NULL);
    }
}

/* ---- async + thread + mutex/cond/rwlock ---- */
static uv_mutex_t g_mutex;
static uv_cond_t g_cond;
static uv_rwlock_t g_rwlock;
static int g_shared = 0;
static int g_ready = 0;
static int g_async_hits = 0;

static void worker_thread(void *arg) {
    uv_async_t *async = (uv_async_t *)arg;
    uv_mutex_lock(&g_mutex);
    g_shared = 42;
    g_ready = 1;
    uv_cond_signal(&g_cond);
    uv_mutex_unlock(&g_mutex);

    uv_rwlock_wrlock(&g_rwlock);
    g_shared += 8;
    uv_rwlock_wrunlock(&g_rwlock);

    check_uv(uv_async_send(async), "uv_async_send");
}

static void async_cb(uv_async_t *h) {
    g_async_hits++;
    uv_close((uv_handle_t *)h, NULL);
}

/* ---- queue_work ---- */
static int g_work_in = 17;
static int g_work_out = 0;
static int g_work_sum = 0;
static int g_after_work_status = -99;

static void work_cb(uv_work_t *req) {
    int *acc = (int *)req->data;
    int s = 0;
    for (int i = 1; i <= g_work_in; i++) {
        s += i * i;
    }
    *acc = s;
    g_work_out = g_work_in * g_work_in + 1;
}

static void after_work_cb(uv_work_t *req, int status) {
    g_work_sum = *(int *)req->data;
    g_after_work_status = status;
}

int main(void) {
    uv_loop_t loop;
    check_uv(uv_loop_init(&loop), "uv_loop_init");

    printf("version=%s\n", uv_version_string());
    printf("err_einval=%s:%s\n", uv_err_name(UV_EINVAL), uv_strerror(UV_EINVAL));
    printf("err_eof=%s:%s\n", uv_err_name(UV_EOF), uv_strerror(UV_EOF));

    char copied[8];
    ssize_t cn = uv__strscpy(copied, "libuv-arm64", sizeof(copied));
    printf("strscpy=%zd:%s\n", cn, copied);

    char exact[6];
    ssize_t en = uv__strscpy(exact, "utiny", sizeof(exact));
    printf("strscpy_ok=%zd:%s\n", en, exact);

    struct sockaddr_in addr;
    char ip_out[64];
    check_uv(uv_ip4_addr("127.0.0.1", 8080, &addr), "uv_ip4_addr");
    check_uv(uv_ip4_name(&addr, ip_out, sizeof(ip_out)), "uv_ip4_name");
    printf("ip4=%s port=%u\n", ip_out, (unsigned)ntohs(addr.sin_port));

    /* Timers: distinct timeouts ensure deterministic heap order regardless of host speed */
    int id1 = 1, id2 = 2, id3 = 3;
    uv_timer_t t1, t2, t3, trep;
    check_uv(uv_timer_init(&loop, &t1), "t1 init");
    check_uv(uv_timer_init(&loop, &t2), "t2 init");
    check_uv(uv_timer_init(&loop, &t3), "t3 init");
    check_uv(uv_timer_init(&loop, &trep), "trep init");
    t1.data = &id1;
    t2.data = &id2;
    t3.data = &id3;
    check_uv(uv_timer_start(&t3, timer_order_cb, 12, 0), "t3 start");
    check_uv(uv_timer_start(&t1, timer_order_cb, 1, 0), "t1 start");
    check_uv(uv_timer_start(&t2, timer_order_cb, 6, 0), "t2 start");
    check_uv(uv_timer_start(&trep, timer_repeat_cb, 1, 2), "trep start");

    /* Idle / prepare / check watchers (2 iterations each) */
    uv_idle_t idle;
    uv_prepare_t prep;
    uv_check_t chk;
    check_uv(uv_idle_init(&loop, &idle), "idle init");
    check_uv(uv_prepare_init(&loop, &prep), "prep init");
    check_uv(uv_check_init(&loop, &chk), "chk init");
    check_uv(uv_idle_start(&idle, idle_cb), "idle start");
    check_uv(uv_prepare_start(&prep, prepare_cb), "prep start");
    check_uv(uv_check_start(&chk, check_cb), "chk start");

    /* Async + thread + mutex/cond/rwlock */
    uv_async_t async;
    uv_thread_t thr;
    check_uv(uv_mutex_init(&g_mutex), "mutex init");
    check_uv(uv_cond_init(&g_cond), "cond init");
    check_uv(uv_rwlock_init(&g_rwlock), "rwlock init");
    check_uv(uv_async_init(&loop, &async, async_cb), "async init");
    check_uv(uv_thread_create(&thr, worker_thread, &async), "thread create");

    uv_mutex_lock(&g_mutex);
    while (!g_ready) {
        uv_cond_wait(&g_cond, &g_mutex);
    }
    int saw_ready = g_ready;
    uv_mutex_unlock(&g_mutex);
    check_uv(uv_thread_join(&thr), "thread join");

    /* Thread-pool queue_work */
    uv_work_t work_req;
    int work_acc = 0;
    work_req.data = &work_acc;
    check_uv(uv_queue_work(&loop, &work_req, work_cb, after_work_cb), "queue_work");

    check_uv(uv_run(&loop, UV_RUN_DEFAULT), "uv_run");

    uv_rwlock_rdlock(&g_rwlock);
    int final_shared = g_shared;
    uv_rwlock_rdunlock(&g_rwlock);
    uv_rwlock_destroy(&g_rwlock);
    uv_cond_destroy(&g_cond);
    uv_mutex_destroy(&g_mutex);

    check_uv(uv_loop_close(&loop), "uv_loop_close");

    printf("timer_seq=%d,%d,%d len=%d repeat=%d\n",
           g_timer_seq[0], g_timer_seq[1], g_timer_seq[2], g_timer_seq_len, g_repeat_count);
    printf("watchers=idle:%d prep:%d chk:%d phases=",
           g_idle_count, g_prepare_count, g_check_count);
    for (int i = 0; i < g_phase_len; i++) {
        printf("%s%d", i == 0 ? "" : ",", g_phase_seq[i]);
    }
    printf("\n");
    printf("async=%d ready=%d shared=%d work=%d sum=%d status=%d\n",
           g_async_hits, saw_ready, final_shared, g_work_out, g_work_sum, g_after_work_status);
    return 0;
}
"#;

const ZLIB_DRIVER_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "zlib.h"

static void check_z(int rc, int expected, const char *what) {
    if (rc != expected) {
        fprintf(stderr, "ZLIB ERROR in %s: got %d expected %d\n", what, rc, expected);
        exit(1);
    }
}

static void fill_prng(unsigned char *buf, size_t n) {
    uint32_t x = 0x12345678u;
    for (size_t i = 0; i < n; i++) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        buf[i] = (unsigned char)(x & 0xffu);
    }
}

static void fill_repetitive(unsigned char *buf, size_t n) {
    const char *pat = "UTinyCompiler zlib ARM64 differential test payload! ";
    size_t plen = strlen(pat);
    for (size_t i = 0; i < n; i++) {
        buf[i] = (unsigned char)pat[i % plen];
    }
}

static void test_compress2_levels(const char *name, const unsigned char *src, uLong src_len) {
    int levels[4] = { 0, 1, 6, 9 };
    for (int li = 0; li < 4; li++) {
        int lvl = levels[li];
        uLongf ccap = compressBound(src_len) + 32;
        unsigned char *cbuf = (unsigned char *)malloc(ccap);
        unsigned char *dbuf = (unsigned char *)malloc(src_len > 0 ? src_len : 1);
        if (!cbuf || !dbuf) {
            fprintf(stderr, "oom\n");
            exit(1);
        }
        uLongf clen = ccap;
        check_z(compress2(cbuf, &clen, src, src_len, lvl), Z_OK, "compress2");
        uLongf dlen = src_len;
        check_z(uncompress(dbuf, &dlen, cbuf, clen), Z_OK, "uncompress");
        int eq = (dlen == src_len) && (src_len == 0 || memcmp(src, dbuf, src_len) == 0);
        printf("c2:%s:lvl=%d:in=%lu:cmp=%lu:crc=%08lx:eq=%d\n",
               name,
               lvl,
               (unsigned long)src_len,
               (unsigned long)clen,
               (unsigned long)crc32(0L, cbuf, (uInt)clen),
               eq);
        free(cbuf);
        free(dbuf);
    }
}

static void test_streaming(
    const char *name,
    int window_bits,
    const unsigned char *src,
    size_t src_len,
    const unsigned char *dict,
    uInt dict_len
) {
    unsigned char cmp[8192];
    size_t cmp_len = 0;
    z_stream zs;
    memset(&zs, 0, sizeof(zs));
    check_z(deflateInit2(&zs, 6, Z_DEFLATED, window_bits, 8, Z_DEFAULT_STRATEGY), Z_OK, "deflateInit2");
    if (dict && dict_len > 0) {
        check_z(deflateSetDictionary(&zs, dict, dict_len), Z_OK, "deflateSetDictionary");
    }
    size_t in_off = 0;
    unsigned char out_chunk[17];
    int rc = Z_OK;
    while (rc != Z_STREAM_END) {
        if (zs.avail_in == 0 && in_off < src_len) {
            size_t step = src_len - in_off;
            if (step > 17) step = 17;
            zs.next_in = (Bytef *)(src + in_off);
            zs.avail_in = (uInt)step;
            in_off += step;
        }
        zs.next_out = out_chunk;
        zs.avail_out = sizeof(out_chunk);
        int flush = (in_off == src_len) ? Z_FINISH : Z_NO_FLUSH;
        rc = deflate(&zs, flush);
        if (rc != Z_OK && rc != Z_STREAM_END) {
            fprintf(stderr, "deflate %s failed: %d\n", name, rc);
            exit(1);
        }
        size_t produced = sizeof(out_chunk) - zs.avail_out;
        if (cmp_len + produced > sizeof(cmp)) {
            fprintf(stderr, "cmp overflow %s\n", name);
            exit(1);
        }
        memcpy(cmp + cmp_len, out_chunk, produced);
        cmp_len += produced;
    }
    check_z(deflateEnd(&zs), Z_OK, "deflateEnd");

    unsigned char out[8192];
    size_t out_len = 0;
    memset(&zs, 0, sizeof(zs));
    check_z(inflateInit2(&zs, window_bits), Z_OK, "inflateInit2");
    size_t cin_off = 0;
    rc = Z_OK;
    int dict_applied = 0;
    while (rc != Z_STREAM_END) {
        if (zs.avail_in == 0 && cin_off < cmp_len) {
            size_t step = cmp_len - cin_off;
            if (step > 17) step = 17;
            zs.next_in = cmp + cin_off;
            zs.avail_in = (uInt)step;
            cin_off += step;
        }
        zs.next_out = out_chunk;
        zs.avail_out = sizeof(out_chunk);
        rc = inflate(&zs, Z_NO_FLUSH);
        if (rc == Z_NEED_DICT && dict && dict_len > 0 && !dict_applied) {
            check_z(inflateSetDictionary(&zs, dict, dict_len), Z_OK, "inflateSetDictionary");
            dict_applied = 1;
            rc = Z_OK;
            continue;
        }
        if (rc != Z_OK && rc != Z_STREAM_END) {
            fprintf(stderr, "inflate %s failed: %d\n", name, rc);
            exit(1);
        }
        size_t produced = sizeof(out_chunk) - zs.avail_out;
        if (out_len + produced > sizeof(out)) {
            fprintf(stderr, "out overflow %s\n", name);
            exit(1);
        }
        memcpy(out + out_len, out_chunk, produced);
        out_len += produced;
    }
    check_z(inflateEnd(&zs), Z_OK, "inflateEnd");

    int eq = (out_len == src_len) && (src_len == 0 || memcmp(src, out, src_len) == 0);
    printf("stream:%s:wb=%d:cmp=%zu:out=%zu:dict=%d:crc=%08lx:eq=%d\n",
           name,
           window_bits,
           cmp_len,
           out_len,
           dict_applied,
           (unsigned long)crc32(0L, cmp, (uInt)cmp_len),
           eq);
}

int main(void) {
    printf("zlib_version=%s\n", zlibVersion());

    unsigned char rep[512];
    unsigned char prng[384];
    unsigned char bytes256[256];
    unsigned char empty[1] = { 0 };
    fill_repetitive(rep, sizeof(rep));
    fill_prng(prng, sizeof(prng));
    for (int i = 0; i < 256; i++) {
        bytes256[i] = (unsigned char)i;
    }

    uLong a1 = adler32(adler32(0L, Z_NULL, 0), rep, 200);
    uLong a2 = adler32(adler32(0L, Z_NULL, 0), rep + 200, 312);
    uLong a_full = adler32(adler32(0L, Z_NULL, 0), rep, sizeof(rep));
    uLong a_comb = adler32_combine(a1, a2, 312);

    uLong c1 = crc32(crc32(0L, Z_NULL, 0), rep, 200);
    uLong c2 = crc32(crc32(0L, Z_NULL, 0), rep + 200, 312);
    uLong c_full = crc32(crc32(0L, Z_NULL, 0), rep, sizeof(rep));
    uLong c_comb = crc32_combine(c1, c2, 312);
    printf("adler=%08lx:%08lx:%d crc=%08lx:%08lx:%d\n",
           (unsigned long)a_full, (unsigned long)a_comb, a_full == a_comb,
           (unsigned long)c_full, (unsigned long)c_comb, c_full == c_comb);

    test_compress2_levels("rep", rep, sizeof(rep));
    test_compress2_levels("prng", prng, sizeof(prng));
    test_compress2_levels("empty", empty, 0);
    test_compress2_levels("bytes256", bytes256, sizeof(bytes256));

    const unsigned char *dict = (const unsigned char *)"UTinyCompiler zlib ARM64 differential test payload! ";
    uInt dict_len = (uInt)strlen((const char *)dict);
    test_streaming("zlib", 15, rep, sizeof(rep), NULL, 0);
    test_streaming("raw", -15, rep, sizeof(rep), NULL, 0);
    test_streaming("gzip", 15 + 16, bytes256, sizeof(bytes256), NULL, 0);
    test_streaming("dict", 15, rep, sizeof(rep), dict, dict_len);

    /* Corrupted stream and short buffer error handling */
    unsigned char bad_src[32] = { 0x78, 0x9c, 0xde, 0xad, 0xbe, 0xef, 0x01, 0x02, 0x03, 0x04 };
    unsigned char out_small[4];
    uLongf out_len = sizeof(out_small);
    int data_rc = uncompress(out_small, &out_len, bad_src, 10);

    unsigned char ok_cmp[1024];
    uLongf ok_cmp_len = sizeof(ok_cmp);
    check_z(compress2(ok_cmp, &ok_cmp_len, rep, sizeof(rep), 6), Z_OK, "compress2 ok");
    uLongf tiny_len = sizeof(out_small);
    int buf_rc = uncompress(out_small, &tiny_len, ok_cmp, ok_cmp_len);
    printf("errors=data:%d(%d):buf:%d(%d)\n",
           data_rc, data_rc == Z_DATA_ERROR,
           buf_rc, buf_rc == Z_BUF_ERROR);
    return 0;
}
"#;

#[test]
fn test_v2_w8_arm64_01_external_libuv_event_loop_qemu_differential() {
    if !cross_c_tools_ready("TEST-V2-W8-ARM64-01") {
        return;
    }
    let libuv_dir = corpus_dir().join("libuv");
    if !libuv_dir.join("include/uv.h").is_file() || !libuv_dir.join("src/unix/loop.c").is_file() {
        eprintln!(
            "SKIP TEST-V2-W8-ARM64-01: missing external libuv corpus under {}",
            libuv_dir.display()
        );
        return;
    }

    let tmp = TempDir::new("libuv");
    copy_headers_in_dir(&tmp, &libuv_dir.join("include"), "include");
    copy_headers_in_dir(&tmp, &libuv_dir.join("include/uv"), "include/uv");
    copy_headers_in_dir(&tmp, &libuv_dir.join("src"), "src");
    copy_headers_in_dir(&tmp, &libuv_dir.join("src/unix"), "src/unix");
    for rel in LIBUV_SOURCES {
        tmp.copy_from(&libuv_dir.join(rel), rel);
    }
    tmp.write("driver.c", LIBUV_DRIVER_C);

    let mut files: Vec<&str> = LIBUV_SOURCES.to_vec();
    files.push("driver.c");
    let files_json = files
        .iter()
        .map(|f| format!(r#""{f}""#))
        .collect::<Vec<_>>()
        .join(",");
    let defines = [
        ("_GNU_SOURCE", "1"),
        ("_POSIX_C_SOURCE", "200112"),
        ("_FILE_OFFSET_BITS", "64"),
        ("_LARGEFILE_SOURCE", "1"),
    ];
    let defines_json = defines
        .iter()
        .map(|(k, v)| format!(r#""{k}":"{v}""#))
        .collect::<Vec<_>>()
        .join(",");
    tmp.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11/0.3","target":"native","std":"gnu11","include_dirs":["include","src"],"defines":{{{defines_json}}},"files":[{files_json}],"stdlib":true}}"#
        ),
    );

    let utiny_exe = tmp.path("libuv_utiny");
    let (u_build, u_dur) = utiny_cross_build(&tmp.0, "exe", &utiny_exe, &["pthread", "dl", "rt"]);
    assert!(
        u_build.status.success(),
        "utiny aarch64 libuv build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_build.stdout),
        String::from_utf8_lossy(&u_build.stderr)
    );
    check_elf64_aarch64(&utiny_exe);

    let gcc_exe = tmp.path("libuv_gcc");
    let g_start = Instant::now();
    let mut gcc = Command::new(AARCH64_GCC);
    gcc.current_dir(&tmp.0)
        .args(["-std=gnu11", "-O2", "-Iinclude", "-Isrc"]);
    for (k, v) in defines {
        gcc.arg(format!("-D{k}={v}"));
    }
    for f in &files {
        gcc.arg(f);
    }
    gcc.args(["-lpthread", "-ldl", "-lrt", "-lm", "-o"])
        .arg(&gcc_exe);
    let g_build = run_cmd(gcc, "aarch64-linux-gnu-gcc libuv");
    let g_dur = g_start.elapsed();
    assert!(
        g_build.status.success(),
        "gcc aarch64 libuv build failed:\n{}",
        String::from_utf8_lossy(&g_build.stderr)
    );
    check_elf64_aarch64(&gcc_exe);

    let u_run = run_qemu(&utiny_exe);
    let g_run = run_qemu(&gcc_exe);
    assert_eq!(
        u_run.status.code(),
        Some(0),
        "utiny libuv qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_run.stdout),
        String::from_utf8_lossy(&u_run.stderr)
    );
    assert_eq!(
        g_run.status.code(),
        Some(0),
        "gcc libuv qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&g_run.stderr)
    );
    assert!(!u_run.stdout.is_empty(), "utiny libuv stdout is empty");
    assert_eq!(
        u_run.stdout,
        g_run.stdout,
        "libuv BYTE_IDENTICAL mismatch:\n--- gcc ---\n{}\n--- utiny ---\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&u_run.stdout)
    );
    eprintln!(
        "PASS TEST-V2-W8-ARM64-01 libuv BYTE_IDENTICAL bytes={} utiny={:.3}s gcc={:.3}s",
        u_run.stdout.len(),
        u_dur.as_secs_f64(),
        g_dur.as_secs_f64()
    );
}

#[test]
fn test_v2_w8_arm64_02_external_zlib_deflate_inflate_qemu_differential() {
    if !cross_c_tools_ready("TEST-V2-W8-ARM64-02") {
        return;
    }
    let zlib_dir = corpus_dir().join("zlib");
    if !zlib_dir.join("zlib.h").is_file() || !zlib_dir.join("deflate.c").is_file() {
        eprintln!(
            "SKIP TEST-V2-W8-ARM64-02: missing external zlib corpus under {}",
            zlib_dir.display()
        );
        return;
    }

    let tmp = TempDir::new("zlib");
    for h in ZLIB_HEADERS {
        tmp.copy_from(&zlib_dir.join(h), h);
    }
    for c in ZLIB_SOURCES {
        tmp.copy_from(&zlib_dir.join(c), c);
    }
    tmp.write("driver.c", ZLIB_DRIVER_C);

    let mut files: Vec<&str> = ZLIB_SOURCES.to_vec();
    files.push("driver.c");
    let files_json = files
        .iter()
        .map(|f| format!(r#""{f}""#))
        .collect::<Vec<_>>()
        .join(",");
    tmp.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11/0.3","target":"native","std":"gnu11","include_dirs":[],"defines":{{}},"files":[{files_json}],"stdlib":true}}"#
        ),
    );

    let utiny_exe = tmp.path("zlib_utiny");
    let (u_build, u_dur) = utiny_cross_build(&tmp.0, "exe", &utiny_exe, &[]);
    assert!(
        u_build.status.success(),
        "utiny aarch64 zlib build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_build.stdout),
        String::from_utf8_lossy(&u_build.stderr)
    );
    check_elf64_aarch64(&utiny_exe);

    let gcc_exe = tmp.path("zlib_gcc");
    let g_start = Instant::now();
    let mut gcc = Command::new(AARCH64_GCC);
    gcc.current_dir(&tmp.0).args(["-std=gnu11", "-O2", "-I."]);
    for f in &files {
        gcc.arg(f);
    }
    gcc.args(["-lm", "-o"]).arg(&gcc_exe);
    let g_build = run_cmd(gcc, "aarch64-linux-gnu-gcc zlib");
    let g_dur = g_start.elapsed();
    assert!(
        g_build.status.success(),
        "gcc aarch64 zlib build failed:\n{}",
        String::from_utf8_lossy(&g_build.stderr)
    );
    check_elf64_aarch64(&gcc_exe);

    let u_run = run_qemu(&utiny_exe);
    let g_run = run_qemu(&gcc_exe);
    assert_eq!(
        u_run.status.code(),
        Some(0),
        "utiny zlib qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_run.stdout),
        String::from_utf8_lossy(&u_run.stderr)
    );
    assert_eq!(
        g_run.status.code(),
        Some(0),
        "gcc zlib qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&g_run.stderr)
    );
    assert!(!u_run.stdout.is_empty(), "utiny zlib stdout is empty");
    assert_eq!(
        u_run.stdout,
        g_run.stdout,
        "zlib BYTE_IDENTICAL mismatch:\n--- gcc ---\n{}\n--- utiny ---\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&u_run.stdout)
    );
    eprintln!(
        "PASS TEST-V2-W8-ARM64-02 zlib BYTE_IDENTICAL bytes={} utiny={:.3}s gcc={:.3}s",
        u_run.stdout.len(),
        u_dur.as_secs_f64(),
        g_dur.as_secs_f64()
    );
}
