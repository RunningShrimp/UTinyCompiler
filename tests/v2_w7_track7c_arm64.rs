//! Wave 7 Track 7C (`TEST-V2-W7-ARM64-01`, `TEST-V2-W7-ARM64-02`, `AC-W7-06`):
//! direct `aarch64-unknown-linux-gnu` cross-build verification for:
//! - External `expat` XML parser (`xmlparse.c`, `xmltok.c`, `xmlrole.c`)
//! - Mixed C11 + C++20 `schema_version: 2` / `utiny.abi.v1` workspace
//!   (templates, namespaces, `<vector>`, `<string>`, `<algorithm>`, `<stdexcept>`,
//!   HFA & struct ABI, C11 callback, caught `std::runtime_error`, and `ABI-CC-10`)
//!
//! Differential execution runs under `qemu-aarch64-static -L /usr/aarch64-linux-gnu`
//! against `aarch64-linux-gnu-gcc` / `aarch64-linux-gnu-g++`, requiring
//! `BYTE_IDENTICAL` stdout. Never modifies `UTINY_CORPUS_DIR`.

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
const AARCH64_GXX: &str = "aarch64-linux-gnu-g++";
const AARCH64_SYSROOT: &str = "/usr/aarch64-linux-gnu";
const AARCH64_CPP_INC: &str = "/usr/aarch64-linux-gnu/include/c++";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w7c-arm64-{tag}-{}-{}",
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

fn cross_cpp_tools_ready(test_id: &str) -> bool {
    if !cross_c_tools_ready(test_id) {
        return false;
    }
    if !tool_exists(AARCH64_GXX) || !Path::new(AARCH64_CPP_INC).is_dir() {
        eprintln!("SKIP {test_id}: missing {AARCH64_GXX} or {AARCH64_CPP_INC}");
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

fn utiny_cross_build(dir: &Path, linker: &str, emit: &str, out_path: &Path) -> (Output, Duration) {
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
        linker,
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

fn run_qemu(exe: &Path, extra_args: &[&str]) -> Output {
    let mut cmd = Command::new("qemu-aarch64-static");
    cmd.args(["-L", AARCH64_SYSROOT]).arg(exe).args(extra_args);
    run_cmd(cmd, "qemu-aarch64-static")
}

const EXPAT_DRIVER_C: &str = r#"#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "expat.h"

struct ParseState {
    int depth;
    int elem_count;
    int attr_count;
    int text_bytes;
    int cdata_depth;
};

static void print_indent(int depth) {
    for (int i = 0; i < depth; i++) {
        putchar(' ');
    }
}

static void XMLCALL on_start(void *user_data, const XML_Char *name, const XML_Char **atts) {
    struct ParseState *st = (struct ParseState *)user_data;
    st->elem_count++;
    print_indent(st->depth * 2);
    printf("<%s", name);
    for (int i = 0; atts[i]; i += 2) {
        st->attr_count++;
        printf(" %s='%s'", atts[i], atts[i + 1]);
    }
    printf(">\n");
    st->depth++;
}

static void XMLCALL on_end(void *user_data, const XML_Char *name) {
    struct ParseState *st = (struct ParseState *)user_data;
    st->depth--;
    print_indent(st->depth * 2);
    printf("</%s>\n", name);
}

static void XMLCALL on_char(void *user_data, const XML_Char *s, int len) {
    struct ParseState *st = (struct ParseState *)user_data;
    int has_non_ws = 0;
    for (int i = 0; i < len; i++) {
        if (s[i] != ' ' && s[i] != '\n' && s[i] != '\r' && s[i] != '\t') {
            has_non_ws = 1;
            break;
        }
    }
    if (!has_non_ws) {
        return;
    }
    st->text_bytes += len;
    print_indent(st->depth * 2);
    printf("TEXT(cdata=%d,len=%d):[", st->cdata_depth, len);
    fwrite(s, 1, (size_t)len, stdout);
    printf("]\n");
}

static void XMLCALL on_comment(void *user_data, const XML_Char *data) {
    struct ParseState *st = (struct ParseState *)user_data;
    print_indent(st->depth * 2);
    printf("COMMENT:[%s]\n", data);
}

static void XMLCALL on_start_cdata(void *user_data) {
    struct ParseState *st = (struct ParseState *)user_data;
    st->cdata_depth++;
}

static void XMLCALL on_end_cdata(void *user_data) {
    struct ParseState *st = (struct ParseState *)user_data;
    st->cdata_depth--;
}

static int parse_chunked(const char *label, const char *xml, size_t chunk_size, int expect_error) {
    struct ParseState st;
    memset(&st, 0, sizeof(st));
    XML_Parser parser = XML_ParserCreate("UTF-8");
    if (!parser) {
        fprintf(stderr, "%s: XML_ParserCreate failed\n", label);
        return 1;
    }
    XML_SetUserData(parser, &st);
    XML_SetElementHandler(parser, on_start, on_end);
    XML_SetCharacterDataHandler(parser, on_char);
    XML_SetCommentHandler(parser, on_comment);
    XML_SetCdataSectionHandler(parser, on_start_cdata, on_end_cdata);

    size_t total = strlen(xml);
    size_t offset = 0;
    enum XML_Status status = XML_STATUS_OK;
    while (offset < total) {
        size_t n = total - offset;
        if (n > chunk_size) {
            n = chunk_size;
        }
        int is_final = (offset + n == total) ? 1 : 0;
        status = XML_Parse(parser, xml + offset, (int)n, is_final);
        if (status == XML_STATUS_ERROR) {
            break;
        }
        offset += n;
    }
    if (status == XML_STATUS_ERROR) {
        enum XML_Error code = XML_GetErrorCode(parser);
        printf("%s: ERROR code=%d msg=%s line=%lu col=%lu\n",
               label,
               (int)code,
               XML_ErrorString(code),
               (unsigned long)XML_GetCurrentLineNumber(parser),
               (unsigned long)XML_GetCurrentColumnNumber(parser));
        XML_ParserFree(parser);
        return expect_error ? 0 : 2;
    }
    printf("%s: OK elems=%d attrs=%d text_bytes=%d\n",
           label, st.elem_count, st.attr_count, st.text_bytes);
    XML_ParserFree(parser);
    return expect_error ? 3 : 0;
}

int main(void) {
    const char *good_xml =
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
        "<!-- header comment -->\n"
        "<catalog id=\"42\" name=\"utiny &amp; arm64\">\n"
        "  <item code=\"A&lt;1&gt;\" quote=\"&quot;ok&quot;\">\n"
        "    <label>snow &#x2603; &amp; rain</label>\n"
        "    <raw><![CDATA[<tag> & \"raw\" values]]></raw>\n"
        "    <empty flag=\"yes\"/>\n"
        "  </item>\n"
        "  <nested><inner k=\"v\">alpha</inner></nested>\n"
        "</catalog>\n";
    if (parse_chunked("good_7", good_xml, 7, 0) != 0) {
        return 1;
    }
    if (parse_chunked("good_13", good_xml, 13, 0) != 0) {
        return 2;
    }

    const char *bad_xml = "<root><child id=\"1\">oops</root>";
    if (parse_chunked("bad_mismatch", bad_xml, 5, 1) != 0) {
        return 3;
    }

    const char *bad_ent = "<root>x &bogus; y</root>";
    if (parse_chunked("bad_entity", bad_ent, 4, 1) != 0) {
        return 4;
    }
    return 0;
}
"#;

#[test]
fn test_v2_w7_arm64_01_external_expat_xml_parser_qemu_differential() {
    if !cross_c_tools_ready("TEST-V2-W7-ARM64-01") {
        return;
    }
    let expat_lib = corpus_dir().join("expat/expat/lib");
    if !expat_lib.join("xmlparse.c").is_file()
        || !expat_lib.join("xmltok.c").is_file()
        || !expat_lib.join("xmlrole.c").is_file()
    {
        eprintln!(
            "SKIP TEST-V2-W7-ARM64-01: missing external expat corpus under {}",
            expat_lib.display()
        );
        return;
    }

    let tmp = TempDir::new("expat");
    for entry in fs::read_dir(&expat_lib).expect("read expat lib dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if matches!(
            name,
            "xmlparse.c" | "xmltok.c" | "xmlrole.c" | "xmltok_impl.c" | "xmltok_ns.c"
        ) || name.ends_with(".h")
        {
            tmp.copy_from(&path, &format!("lib/{name}"));
        }
    }
    tmp.write("driver.c", EXPAT_DRIVER_C);
    tmp.write(
        "lib/expat_config.h",
        r#"#ifndef EXPAT_CONFIG_H
#define EXPAT_CONFIG_H 1
#define BYTEORDER 1234
#define HAVE_FCNTL_H 1
#define HAVE_INTTYPES_H 1
#define HAVE_MEMMOVE 1
#define HAVE_STDINT_H 1
#define HAVE_STDLIB_H 1
#define HAVE_STRINGS_H 1
#define HAVE_STRING_H 1
#define HAVE_SYS_STAT_H 1
#define HAVE_SYS_TYPES_H 1
#define HAVE_UNISTD_H 1
#define STDC_HEADERS 1
#define XML_CONTEXT_BYTES 1024
#define XML_DEV_URANDOM 1
#define XML_GE 1
#define XML_NS 1
#endif
"#,
    );
    let defines = [
        ("HAVE_MEMMOVE", "1"),
        ("XML_GE", "1"),
        ("XML_CONTEXT_BYTES", "1024"),
        ("XML_DEV_URANDOM", "1"),
        ("BYTEORDER", "1234"),
    ];
    let defines_json = defines
        .iter()
        .map(|(k, v)| format!(r#""{k}":"{v}""#))
        .collect::<Vec<_>>()
        .join(",");
    tmp.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11/0.3","target":"native","std":"gnu11","include_dirs":["lib"],"defines":{{{defines_json}}},"files":["lib/xmlparse.c","lib/xmltok.c","lib/xmlrole.c","driver.c"],"stdlib":true}}"#
        ),
    );

    let utiny_exe = tmp.path("expat_utiny");
    let (u_build, u_dur) = utiny_cross_build(&tmp.0, AARCH64_GCC, "exe", &utiny_exe);
    assert!(
        u_build.status.success(),
        "utiny aarch64 expat build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_build.stdout),
        String::from_utf8_lossy(&u_build.stderr)
    );
    check_elf64_aarch64(&utiny_exe);

    let gcc_exe = tmp.path("expat_gcc");
    let g_start = Instant::now();
    let mut gcc = Command::new(AARCH64_GCC);
    gcc.current_dir(&tmp.0).args(["-std=gnu11", "-O2", "-Ilib"]);
    for (k, v) in defines {
        gcc.arg(format!("-D{k}={v}"));
    }
    gcc.args([
        "lib/xmlparse.c",
        "lib/xmltok.c",
        "lib/xmlrole.c",
        "driver.c",
        "-lm",
        "-o",
    ])
    .arg(&gcc_exe);
    let g_build = run_cmd(gcc, "aarch64-linux-gnu-gcc expat");
    let g_dur = g_start.elapsed();
    assert!(
        g_build.status.success(),
        "gcc aarch64 expat build failed:\n{}",
        String::from_utf8_lossy(&g_build.stderr)
    );
    check_elf64_aarch64(&gcc_exe);

    let u_run = run_qemu(&utiny_exe, &[]);
    let g_run = run_qemu(&gcc_exe, &[]);
    assert_eq!(
        u_run.status.code(),
        Some(0),
        "utiny expat qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_run.stdout),
        String::from_utf8_lossy(&u_run.stderr)
    );
    assert_eq!(
        g_run.status.code(),
        Some(0),
        "gcc expat qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&g_run.stderr)
    );
    assert!(!u_run.stdout.is_empty(), "utiny expat stdout is empty");
    assert_eq!(
        u_run.stdout,
        g_run.stdout,
        "expat BYTE_IDENTICAL mismatch:\n--- gcc ---\n{}\n--- utiny ---\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&u_run.stdout)
    );
    eprintln!(
        "PASS TEST-V2-W7-ARM64-01 expat BYTE_IDENTICAL bytes={} utiny={:.3}s gcc={:.3}s",
        u_run.stdout.len(),
        u_dur.as_secs_f64(),
        g_dur.as_secs_f64()
    );
}

#[test]
fn test_v2_w7_arm64_02_mixed_c11_cpp20_abi_qemu_differential() {
    if !cross_cpp_tools_ready("TEST-V2-W7-ARM64-02") {
        return;
    }

    let tmp = TempDir::new("mixed-c-cpp");
    tmp.write(
        "include/bridge_abi.h",
        r#"#ifndef BRIDGE_ABI_H
#define BRIDGE_ABI_H

#ifdef __cplusplus
extern "C" {
#endif

struct Vec2 {
    float x;
    float y;
};

struct Stats {
    int count;
    int sum;
    double avg;
};

int c_scale_callback(int v);

struct Vec2 cpp_add_scaled_vec2(struct Vec2 a, struct Vec2 b, float scale);
struct Stats cpp_process_values(const int *data, int len, int threshold);
int cpp_safe_divide(int num, int den);
int cpp_label_len(const char *prefix, int value);
int cpp_noexcept_mul(int a, int b)
#ifdef __cplusplus
    noexcept
#endif
;

#ifdef __cplusplus
}
#endif

#endif
"#,
    );
    tmp.write(
        "src/main.c",
        r#"#include <stdio.h>
#include "bridge_abi.h"

int c_scale_callback(int v) {
    return v * 3 - 1;
}

int main(void) {
    struct Vec2 a = { 1.25f, -2.5f };
    struct Vec2 b = { 0.75f, 4.0f };
    struct Vec2 r = cpp_add_scaled_vec2(a, b, 2.0f);

    int vals[7] = { 5, 1, 9, 2, 7, 4, 8 };
    struct Stats st = cpp_process_values(vals, 7, 4);

    int ok_div = cpp_safe_divide(84, 4);
    int bad_div = cpp_safe_divide(84, 0);
    int llen = cpp_label_len("arm64", st.sum);
    int nmul = cpp_noexcept_mul(6, 7);

    printf("vec2=%.2f,%.2f\n", r.x, r.y);
    printf("stats=count:%d,sum:%d,avg:%.4f\n", st.count, st.sum, st.avg);
    printf("div=%d,%d label_len=%d nmul=%d\n", ok_div, bad_div, llen, nmul);
    return 0;
}
"#,
    );
    tmp.write(
        "src/cpp_lib.cpp",
        r#"#include "bridge_abi.h"
#include <algorithm>
#include <numeric>
#include <stdexcept>
#include <string>
#include <vector>

namespace utiny_w7c {

template <typename T>
T clamp_add(T a, T b, T scale) {
    return (a + b) * scale;
}

int throwing_div(int num, int den) {
    if (den == 0) {
        throw std::runtime_error("division by zero");
    }
    return num / den;
}

std::string format_tag(const std::string &prefix, int value) {
    return prefix + ":" + std::to_string(value);
}

} // namespace utiny_w7c

extern "C" struct Vec2 cpp_add_scaled_vec2(struct Vec2 a, struct Vec2 b, float scale) {
    struct Vec2 out;
    out.x = utiny_w7c::clamp_add(a.x, b.x, scale);
    out.y = utiny_w7c::clamp_add(a.y, b.y, scale);
    return out;
}

extern "C" struct Stats cpp_process_values(const int *data, int len, int threshold) {
    std::vector<int> buf;
    buf.reserve(len > 0 ? static_cast<size_t>(len) : 0);
    for (int i = 0; i < len; ++i) {
        if (data[i] >= threshold) {
            buf.push_back(c_scale_callback(data[i]));
        }
    }
    std::sort(buf.begin(), buf.end());
    struct Stats st;
    st.count = static_cast<int>(buf.size());
    st.sum = std::accumulate(buf.begin(), buf.end(), 0);
    st.avg = buf.empty() ? 0.0 : static_cast<double>(st.sum) / static_cast<double>(st.count);
    return st;
}

extern "C" int cpp_safe_divide(int num, int den) {
    try {
        return utiny_w7c::throwing_div(num, den);
    } catch (const std::runtime_error &) {
        return -999;
    }
}

extern "C" int cpp_label_len(const char *prefix, int value) {
    std::string s = utiny_w7c::format_tag(prefix ? prefix : "", value);
    return static_cast<int>(s.size());
}

extern "C" int cpp_noexcept_mul(int a, int b) noexcept {
    return a * b;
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
  "target_triple": "{AARCH64_TRIPLE}",
  "entry_module": "c_app",
  "include_dirs": ["include"],
  "stdlib": true,
  "modules": [
    {{"id": "c_app", "language_profile": "c11/0.3", "files": ["src/main.c"]}},
    {{"id": "cpp_lib", "language_profile": "cpp", "std": "c++20", "files": ["src/cpp_lib.cpp"]}}
  ]
}}"#
        ),
    );

    let utiny_exe = tmp.path("mixed_utiny");
    let (u_build, u_dur) = utiny_cross_build(&tmp.0, AARCH64_GXX, "exe", &utiny_exe);
    assert!(
        u_build.status.success(),
        "utiny aarch64 mixed C11+C++20 build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_build.stdout),
        String::from_utf8_lossy(&u_build.stderr)
    );
    check_elf64_aarch64(&utiny_exe);

    // Reference build with aarch64-linux-gnu-gcc (-std=gnu11 -O2) + aarch64-linux-gnu-g++ (-std=c++20 -O2).
    let g_start = Instant::now();
    let main_o = tmp.path("main.o");
    let cpp_o = tmp.path("cpp_lib.o");
    let ref_exe = tmp.path("mixed_gcc");
    let gcc_obj = run_cmd(
        {
            let mut c = Command::new(AARCH64_GCC);
            c.current_dir(&tmp.0)
                .args(["-std=gnu11", "-O2", "-Iinclude", "-c", "src/main.c", "-o"])
                .arg(&main_o);
            c
        },
        "aarch64-linux-gnu-gcc main.c",
    );
    assert!(
        gcc_obj.status.success(),
        "ref gcc failed:\n{}",
        String::from_utf8_lossy(&gcc_obj.stderr)
    );
    let gxx_obj = run_cmd(
        {
            let mut c = Command::new(AARCH64_GXX);
            c.current_dir(&tmp.0)
                .args([
                    "-std=c++20",
                    "-O2",
                    "-Iinclude",
                    "-c",
                    "src/cpp_lib.cpp",
                    "-o",
                ])
                .arg(&cpp_o);
            c
        },
        "aarch64-linux-gnu-g++ cpp_lib.cpp",
    );
    assert!(
        gxx_obj.status.success(),
        "ref g++ failed:\n{}",
        String::from_utf8_lossy(&gxx_obj.stderr)
    );
    let ref_link = run_cmd(
        {
            let mut c = Command::new(AARCH64_GXX);
            c.arg(&main_o)
                .arg(&cpp_o)
                .arg("-lm")
                .arg("-o")
                .arg(&ref_exe);
            c
        },
        "aarch64-linux-gnu-g++ link",
    );
    let g_dur = g_start.elapsed();
    assert!(
        ref_link.status.success(),
        "ref link failed:\n{}",
        String::from_utf8_lossy(&ref_link.stderr)
    );
    check_elf64_aarch64(&ref_exe);

    let u_run = run_qemu(&utiny_exe, &[]);
    let g_run = run_qemu(&ref_exe, &[]);
    assert_eq!(
        u_run.status.code(),
        Some(0),
        "utiny mixed qemu exit != 0:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&u_run.stdout),
        String::from_utf8_lossy(&u_run.stderr)
    );
    assert_eq!(g_run.status.code(), Some(0));
    assert!(!u_run.stdout.is_empty(), "utiny mixed stdout is empty");
    assert_eq!(
        u_run.stdout,
        g_run.stdout,
        "mixed C11+C++20 BYTE_IDENTICAL mismatch:\n--- ref ---\n{}\n--- utiny ---\n{}",
        String::from_utf8_lossy(&g_run.stdout),
        String::from_utf8_lossy(&u_run.stdout)
    );

    // ABI-CC-10: verify escaping throw across extern "C" is statically rejected on ARM64 too.
    let bad = TempDir::new("mixed-abi-cc10");
    bad.write(
        "src/main.c",
        "extern int bad_export(void);\nint main(void) { return bad_export(); }\n",
    );
    bad.write(
        "src/bad.cpp",
        "extern \"C\" int bad_export() { throw 7; }\n",
    );
    bad.write(
        "project.json",
        &format!(
            r#"{{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11/0.3",
  "target": "native",
  "target_triple": "{AARCH64_TRIPLE}",
  "entry_module": "c_app",
  "stdlib": true,
  "modules": [
    {{"id": "c_app", "language_profile": "c11/0.3", "files": ["src/main.c"]}},
    {{"id": "cpp_lib", "language_profile": "cpp", "std": "c++20", "files": ["src/bad.cpp"]}}
  ]
}}"#
        ),
    );
    let chk = run_cmd(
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
        "utiny check ABI-CC-10",
    );
    assert!(!chk.status.success(), "ABI-CC-10 escaping throw must fail");
    let chk_out = format!(
        "{}{}",
        String::from_utf8_lossy(&chk.stdout),
        String::from_utf8_lossy(&chk.stderr)
    );
    assert!(
        chk_out.contains("E-ABI-UNWIND-UNSUPPORTED"),
        "expected E-ABI-UNWIND-UNSUPPORTED in output:\n{chk_out}"
    );

    eprintln!(
        "PASS TEST-V2-W7-ARM64-02 mixed C11+C++20 BYTE_IDENTICAL bytes={} utiny={:.3}s ref={:.3}s",
        u_run.stdout.len(),
        u_dur.as_secs_f64(),
        g_dur.as_secs_f64()
    );
}
