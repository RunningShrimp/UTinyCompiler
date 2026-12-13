mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, TestResp, build_resp, graph_resp, run_v2_test_plan};
use serde_json::{Value, json};
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v03-m4-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn verify_run(input: &ProjectInput, plan: Value) -> TestResp {
    run_v2_test_plan(input, plan)
}

#[test]
fn test_v03_m4_stdlib_capabilities_supported() {
    let registry = FrontendRegistry::builtin();
    for profile in ["c11/0.3", "go1/0.3"] {
        let frontend = registry.get(profile).expect("profile registered");
        assert!(frontend.descriptor().supports_workspace_manifest);
    }
    assert!(
        utiny_compiler::utiny_frontends::stdlib::c11_stdlib_archive()
            .archive_digest
            .starts_with("sha256:")
    );
    assert!(
        utiny_compiler::utiny_frontends::stdlib::go1_stdlib_archive_digest().starts_with("sha256:")
    );
}

// TEST-M4-STDLIB-C11: C11 virtual stdlib headers + .utlib linking + deterministic stdout buffer
#[test]
fn test_v03_m4_c11_virtual_stdlib_headers_link_and_stdout() {
    let p = TempProject::new();
    p.write(
        "main.c",
        r#"#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>
#include <limits.h>
#include <ctype.h>
#include <string.h>
#include <stdlib.h>
#include <math.h>
#include <stdio.h>

int main(void) {
    uint8_t *buf = (uint8_t *)malloc(16);
    memset(buf, 0, 16);
    buf[0] = 65;
    buf[1] = 66;
    buf[2] = 0;
    uint8_t copy[8];
    memcpy(copy, buf, 3);
    int cmp = memcmp(buf, copy, 3);
    int slen = (int)strlen((const char *)buf);
    int dig = isdigit(53) ? 1 : 0;
    int low = tolower(65);
    double r = sqrt(9.0) + floor(2.9) + ceil(1.1) + fabs(-4.0);
    // r = 3 + 2 + 2 + 4 = 11
    int a = abs(-7);
    putchar(72); // 'H'
    putchar(105); // 'i'
    putchar(10); // '\n'
    free(buf);
    bool ok = (cmp == 0 && slen == 2 && dig == 1 && low == 97 && INT_MAX > 0);
    return (int)r + a + (ok ? 1 : 0);
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.0.join("project.json")).unwrap();
    let b = build_resp(&Session::new(), &inp);
    assert_eq!(b.status, Status::Ok, "{:#?}", b);
    // r=11, a=7, ok=1 => 19
    assert_eq!(b.result["language_result"]["value"], 19);
    assert_eq!(b.result["stdout"], "Hi\n");

    // Repeated build/run is byte-identical
    let b2 = build_resp(&Session::new(), &inp);
    assert_eq!(b.result["stdout"], b2.result["stdout"]);
    assert_eq!(b.result["language_result"], b2.result["language_result"]);
}

// TEST-M4-STDLIB-GO1: Go virtual stdlib (strings, bytes, strconv, sort, math, errors, slices, unicode/utf8, fmt)
#[test]
fn test_v03_m4_go1_virtual_stdlib_and_deterministic_stdout() {
    let p = TempProject::new();
    p.write("go.mod", "module example.com/stdtest\n\ngo 1.22\n");
    p.write(
        "main.go",
        r#"package main

import (
    "bytes"
    "errors"
    "fmt"
    "math"
    "slices"
    "sort"
    "strconv"
    "strings"
    "unicode/utf8"
)

func std_ops() int {
    parts := strings.Split("b,a,c", ",")
    sort.Strings(parts)
    joined := strings.Join(parts, "-")
    fmt.Println(joined)

    nums := []int{30, 10, 20}
    sort.Ints(nums)
    has20 := slices.Contains(nums, 20)

    bs := bytes.TrimSpace([]byte("  ok  "))
    eqOk := bytes.Equal(bs, []byte("ok"))

    n, ok := strconv.Atoi("42")
    s := strconv.Itoa(n)
    r, sz := utf8.DecodeRuneInString("A")
    m := int(math.Sqrt(16.0) + math.Floor(3.7) + math.Abs(-2.0))
    // m = 4 + 3 + 2 = 9
    errMsg := errors.New("boom")

    score := nums[0] + n + m + sz + len(errMsg.Error())
    if joined == "a-b-c" && has20 && eqOk && ok && s == "42" && r == 65 {
        return score
    }
    return -1
}

func main() {
    _ = std_ops()
}
"#,
    );
    let inp = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover");
    // nums[0]=10, n=42, m=9, sz=1, len("boom")=4 => 66
    let resp = verify_run(
        &inp,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "std_ops", "required": true, "dependencies": ["check"], "kind": "run",
                 // superseded by P3.2d: go1/0.3 now compiles under ModularV2, so the
                 // linker prefixes module-local symbols __m{idx}_ (entry main stays plain).
                 "entry": "__m0_std_ops", "expected": {"kind": "i64", "value": 66}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    let b = build_resp(&Session::new(), &inp);
    assert_eq!(b.status, Status::Ok, "{:#?}", b);
    assert_eq!(b.result["stdout"], "a-b-c\n");

    let g = graph_resp(&Session::new(), &inp);
    assert_eq!(g.status, Status::Ok, "{:#?}", g);
    let nodes = g.result["nodes"].as_array().unwrap();
    assert!(
        nodes
            .iter()
            .any(|n| n["kind"] == "stdlib" && n["label"] == "bytes")
    );
    assert!(
        nodes
            .iter()
            .any(|n| n["kind"] == "stdlib" && n["label"] == "fmt")
    );
}

#[test]
fn test_v03_m4_c11_extended_stdlib_and_host_exclusion() {
    let p = TempProject::new();
    p.write(
        "main.c",
        r#"
#include <ctype.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(void) {
    char *buf = (char *)calloc(16, 1);
    strncpy(buf, "hello,world", 15);
    char *comma = strchr(buf, ',');
    if (comma == NULL) return 1;
    memmove(buf + 1, buf, 5);
    char *grown = (char *)realloc(buf, 32);
    int n = atoi("-42");
    int a = isdigit('7') + isalpha('Z') + isspace(' ') + isxdigit('f');
    int lo = tolower('Q');
    int hi = toupper('q');
    double pw = pow(2.0, 5.0);
    double md = fmod(10.5, 3.0);
    double sn = sin(0.0) + cos(0.0);
    int ni = utiny_isnan(pw) + utiny_isinf(pw);
    utiny_print_int(-123);
    putchar('\n');
    free(grown);
    return (-n) + a + (lo - 'q') + (hi - 'Q') + (int)pw + (int)(md * 2.0) + (int)sn + ni;
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load");
    let b = build_resp(&Session::new(), &inp);
    assert_eq!(b.status, Status::Ok, "{:#?}", b);
    // 42 + 4 + 0 + 0 + 32 + 3 + 1 + 0 = 82
    assert_eq!(b.result["language_result"]["value"], 82);
    assert_eq!(b.result["stdout"], "-123\n");

    // Graph records virtual stdlib headers as stdlib nodes
    let g = graph_resp(&Session::new(), &inp);
    assert_eq!(g.status, Status::Ok, "{:#?}", g);
    assert!(
        g.result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "stdlib")
    );

    // Host-dependent C header (<pthread.h>) rejected deterministically.
    // <unistd.h> moved to the virtual stdlib header set (FIX-01..11), so
    // the probe uses a header that is still host-excluded.
    let bad = TempProject::new();
    bad.write(
        "main.c",
        "#include <pthread.h>\nint main(void){return 0;}\n",
    );
    bad.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
    );
    let bad_inp = ProjectInput::from_manifest_file(bad.0.join("project.json")).expect("load");
    let bad_res = build_resp(&Session::new(), &bad_inp);
    assert_eq!(bad_res.status, Status::Failed);
    assert_eq!(bad_res.diagnostics[0].code, "E-UNSUPPORTED-FEATURE");
}

#[test]
fn test_v03_m4_go1_extended_stdlib_and_artifact_run_stdout() {
    let p = TempProject::new();
    p.write("go.mod", "module example.com/goext\ngo 1.22\n");
    p.write(
        "main.go",
        r#"package main

import (
    "fmt"
    "maps"
    "math"
    "slices"
    "sort"
    "strconv"
    "strings"
    "unicode/utf8"
)

func main() {
    xs := []int{5, 2, 9, 1}
    sort.Ints(xs)
    cloned := slices.Clone(xs)
    slices.Reverse(cloned)
    m := map[string]int{"a": 1, "b": 2}
    m2 := maps.Clone(m)
    mEq := maps.Equal(m, m2)
    f, ok := strconv.ParseFloat("3.5", 64)
    fs := strconv.FormatFloat(f)
    pw := math.Pow(2.0, 4.0) + math.Mod(7.5, 2.0) + math.Sin(0.0) + math.Cos(0.0) + math.Floor(2.9) + math.Ceil(2.1)
    rc := utf8.RuneCountInString("abc")
    has := strings.HasPrefix("utiny", "ut") && strings.HasSuffix("utiny", "ny")
    if mEq && ok && has && rc == 3 && cloned[0] == 9 && int(pw) == 23 {
        fmt.Println(fs)
    }
    fmt.Eprintln("err-line")
}
"#,
    );
    let inp = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover");
    let b = build_resp(&Session::new(), &inp);
    assert_eq!(b.status, Status::Ok, "{:#?}", b);
    assert_eq!(b.result["stdout"], "3.5\n");
    assert_eq!(b.result["stderr"], "err-line\n");

    // Verify artifact build + run_any_with_frame_limit preserves stdout/stderr + archive digests
    assert!(
        utiny_compiler::utiny_frontends::stdlib::c11_stdlib_archive()
            .archive_digest
            .starts_with("sha256:")
    );
    assert!(
        utiny_compiler::utiny_frontends::stdlib::go1_stdlib_archive_digest().starts_with("sha256:")
    );

    let art = p.0.join("app.utir");
    let manifest_p = p.0.join("project.json");
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["main.go"],"stdlib":true}"#,
    );
    utiny_compiler::driver::artifact_io::build(&manifest_p, &art).expect("build artifact");
    let (_, run_out) = utiny_compiler::driver::artifact_io::run_any_with_frame_limit(
        &art,
        None,
        None,
        utiny_compiler::driver::artifact_io::RunLimits::default(),
        utiny_compiler::driver::artifact_io::DEFAULT_MAX_FRAMES,
    )
    .expect("run artifact");
    match run_out {
        utiny_compiler::driver::artifact_io::RunOutput::V2(res) => {
            assert_eq!(String::from_utf8(res.stdout).unwrap(), "3.5\n");
            assert_eq!(String::from_utf8(res.stderr).unwrap(), "err-line\n");
        }
        other => panic!("expected V2 output, got {other:?}"),
    }

    // Verify VM output budget protection
    let tiny_limits = utiny_compiler::ir::v2::RunLimitsV2 {
        max_output_bytes: 2,
        ..utiny_compiler::ir::v2::RunLimitsV2::default()
    };
    let bytes = std::fs::read(&art).unwrap();
    let v_art =
        utiny_compiler::ir::v2::artifact::AnyVerifiedArtifact::decode_and_verify(&bytes).unwrap();
    let utiny_compiler::ir::v2::artifact::AnyVerifiedArtifact::V2(v2) = v_art else {
        panic!("expected v2");
    };
    let err =
        utiny_compiler::ir::v2::execute_v2_with_output(v2.verified(), tiny_limits).unwrap_err();
    assert_eq!(err.code, "E-VM-OUTPUT-BUDGET");

    // Host-excluded Go package ("net/http") returns E-UNSUPPORTED-FEATURE
    let bad = TempProject::new();
    bad.write("go.mod", "module example.com/badgo\ngo 1.22\n");
    bad.write(
        "main.go",
        "package main\nimport \"net/http\"\nfunc main() { _ = http.StatusOK }\n",
    );
    let bad_inp = ProjectInput::from_go_mod_root(bad.0.clone()).expect("discover");
    let bad_res = build_resp(&Session::new(), &bad_inp);
    assert_eq!(bad_res.status, Status::Failed);
    assert_eq!(bad_res.diagnostics[0].code, "E-UNSUPPORTED-FEATURE");
}
