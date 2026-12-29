//! Acceptance & Strict TDD Suite for `utiny-bridge-go` (`TEST-V2-BRIDGE-GO-01..08`).

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::{ProjectInput, Session};
use utiny_driver::artifact_io::NativeBuildRequest;

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "aarch64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (true, false) => "x86_64-apple-darwin",
    (false, false) => "x86_64-unknown-linux-gnu",
};

const FORBIDDEN_AGENT_KEYS: &[&str] = &[
    "request_id",
    "coverage",
    "action_plan",
    "loop_delta",
    "stop_signal",
    "next_actions",
    "overlay_result",
    "preconditions",
    "hypothetical_snapshot_id",
];

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-bridge-go-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write file");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn parse_ndjson_stderr(out: &Output) -> Vec<Value> {
    let raw = String::from_utf8_lossy(&out.stderr);
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let v: Value =
                serde_json::from_str(l).unwrap_or_else(|e| panic!("invalid NDJSON ({e}):\n{l}"));
            let obj = v.as_object().expect("json object");
            for key in FORBIDDEN_AGENT_KEYS {
                assert!(!obj.contains_key(*key), "forbidden key `{key}` in {v}");
            }
            v
        })
        .collect()
}

fn host_cc() -> &'static str {
    if Command::new("clang")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        "clang"
    } else {
        "cc"
    }
}

fn go_shared_ext() -> &'static str {
    if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    }
}

fn check_single_go(tag: &str, src: &str, deny_warnings: bool) -> utiny_compiler::CheckOutcome {
    let p = TempProject::new(tag);
    p.write("main.go", src);
    p.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["main.go"]}"#,
    );
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    Session::new()
        .with_deny_warnings(deny_warnings)
        .check(&input)
}

// TEST-V2-BRIDGE-GO-01: Full Go 1.24 differential parity vs `go run`
#[test]
fn test_v2_bridge_go_01_full_go124_parity_vs_go_run() {
    let src = r#"package main

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"maps"
	"net/http"
	"net/http/httptest"
	"slices"
)

type Greeter interface {
	Greet() string
}

type Named struct {
	Name string `json:"name"`
	Nums []int  `json:"nums"`
}

func (n Named) Greet() string {
	return "hi:" + n.Name
}

func sumSlice[T ~int | ~float64](xs []T) T {
	var total T
	for _, v := range xs {
		total += v
	}
	return total
}

func safeCall(fn func()) (panicked string) {
	defer func() {
		if r := recover(); r != nil {
			panicked = fmt.Sprintf("%v", r)
		}
	}()
	fn()
	return "ok"
}

func main() {
	var g Greeter = Named{Name: "utiny", Nums: []int{3, 1, 4, 1, 5}}
	nums := slices.Clone(g.(Named).Nums)
	slices.Sort(nums)
	total := sumSlice(nums)

	m := map[string]int{"b": 2, "a": 1}
	keys := slices.Sorted(maps.Keys(m))

	ch := make(chan int, 2)
	done := make(chan int, 1)
	go func() {
		ch <- 10
		ch <- 20
		close(ch)
	}()
	acc := 0
	for v := range ch {
		acc += v
	}
	select {
	case done <- acc:
	default:
	}
	selVal := <-done

	pMsg := safeCall(func() { panic("boom") })

	payload, _ := json.Marshal(Named{Name: "go124", Nums: nums})
	digest := sha256.Sum256(payload)

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = fmt.Fprintf(w, "srv:%s", r.URL.Path)
	}))
	defer srv.Close()
	resp, err := http.Get(srv.URL + "/ping")
	if err != nil {
		panic(err)
	}
	defer resp.Body.Close()
	body, _ := io.ReadAll(resp.Body)

	fmt.Printf("%s|%d|%v|%d|%s|%s|%s|%s\n",
		g.Greet(), total, keys, selVal, pMsg, string(payload), hex.EncodeToString(digest[:8]), string(body))
}
"#;
    let p = TempProject::new("01-parity");
    p.write("go.mod", "module example.com/parity\n\ngo 1.24\n");
    p.write("main.go", src);
    p.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","discovery":"go_mod","std":"go1.24"}"#,
    );

    let out_bin = p.path("parity.bin");
    let build = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            out_bin.to_str().unwrap(),
        ],
    );
    assert_eq!(
        build.status.code(),
        Some(0),
        "utiny build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let utiny_run = Command::new(&out_bin).output().expect("run utiny Go bin");
    let go_run = Command::new("go")
        .current_dir(&p.0)
        .args(["run", "."])
        .output()
        .expect("run go run .");
    assert_eq!(utiny_run.status.code(), go_run.status.code());
    assert_eq!(utiny_run.stdout, go_run.stdout);
    let stdout = String::from_utf8_lossy(&utiny_run.stdout);
    assert!(
        stdout.starts_with("hi:utiny|14|[a b]|30|boom|{\"name\":\"go124\",\"nums\":[1,1,3,4,5]}|")
    );
    assert!(stdout.trim_end().ends_with("|srv:/ping"));
}

// TEST-V2-BRIDGE-GO-02: Real go/types diagnostics & --explain parity + --deny-warnings
#[test]
fn test_v2_bridge_go_02_diagnostics_explain_and_deny_warnings() {
    let assign_res = check_single_go(
        "02-assign",
        "package main\nfunc take(x int32) {}\nfunc main() {\n\tvar a int32 = 1\n\tvar x float32 = a\n\t_ = x\n\ttake(true)\n}\n",
        false,
    );
    assert!(!assign_res.ok);
    let d_assign = assign_res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-TYPE-ASSIGN")
        .expect("expected E-TYPE-ASSIGN");
    assert!(
        d_assign
            .help
            .iter()
            .any(|h| h.contains("convert explicitly with float32(a)")),
        "expected float32(a) help, got {d_assign:#?}"
    );
    assert_eq!(
        d_assign.suggestion.as_ref().map(|s| s.replacement.as_str()),
        Some("float32(a)")
    );
    assert!(
        assign_res
            .diagnostics
            .iter()
            .any(|d| d.code == "E-TYPE-ARGUMENT")
    );

    let iface_res = check_single_go(
        "02-iface",
        concat!(
            "package main\n",
            "type Speaker interface {\n\tSpeak() string\n\tName() string\n}\n",
            "type Dog struct{}\n",
            "func (Dog) Speak() int { return 1 }\n",
            "func main() { var s Speaker = Dog{}; _ = s }\n",
        ),
        false,
    );
    let d_iface = iface_res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-TYPE-INTERFACE-IMPL")
        .expect("expected E-TYPE-INTERFACE-IMPL");
    assert!(d_iface.message.contains("Speak") && d_iface.message.contains("Name"));
    assert!(d_iface.related.len() >= 2);

    let flow_res = check_single_go(
        "02-flow",
        concat!(
            "package main\n",
            "import \"math\"\n",
            "func sign(x int) int {\n\tif x > 0 { return 1 }\n}\n",
            "func dead(x int) int {\n\tif true { return x }\n\treturn 0\n\ty := 1\n\treturn y\n}\n",
            "func bad() {\n\tu := 1\n\tvar p *int = nil\n\t*p = 2\n\tch := make(chan int, 1)\n\tclose(ch)\n\tch <- 3\n\tcount := 10\n\t_ = count\n\t_ = cont\n\t_ = zzzzzz\n}\n",
            "func main() { _ = sign(1) + dead(2); bad() }\n",
        ),
        false,
    );
    let codes: Vec<&str> = flow_res
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    for code in [
        "E-GO1-UNUSED-IMPORT",
        "E-GO1-UNUSED-LOCAL",
        "E-CHECK-MISSING-RETURN",
        "W-CONST-CONDITION",
        "W-UNREACHABLE-CODE",
        "E-CHECK-NULL-DEREF",
        "E-CHECK-CHAN-CLOSED-SEND",
        "E-GO1-BIND",
    ] {
        assert!(codes.contains(&code), "missing {code}; got {codes:?}");
    }
    let d_cont = flow_res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-GO1-BIND" && d.message.contains("cont"))
        .expect("cont diagnostic");
    assert!(
        d_cont
            .help
            .iter()
            .any(|h| h.contains("similar name exists") && h.contains("count"))
    );
    assert!(!d_cont.related.is_empty());
    let d_far = flow_res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-GO1-BIND" && d.message.contains("zzzzzz"))
        .expect("zzzzzz diagnostic");
    assert!(d_far.help.iter().all(|h| !h.contains("similar name")));

    let warn_only = check_single_go(
        "02-warn-only",
        "package main\nfunc main() {\n\tif false {}\n\tfor true { break }\n}\n",
        false,
    );
    assert!(
        warn_only.ok,
        "warnings alone pass: {:#?}",
        warn_only.diagnostics
    );
    assert_eq!(
        warn_only
            .diagnostics
            .iter()
            .filter(|d| d.code == "W-CONST-CONDITION")
            .count(),
        1,
        "for true must be exempt from W-CONST-CONDITION"
    );
    let deny_warn = check_single_go(
        "02-deny-warn",
        "package main\nfunc main() { if false {} }\n",
        true,
    );
    assert!(
        !deny_warn.ok,
        "--deny-warnings must fail on W-CONST-CONDITION"
    );

    for code in [
        "E-GO-COMPILE",
        "E-GO-TOOLCHAIN",
        "W-GO-VET",
        "E-GO1-UNUSED-LOCAL",
    ] {
        let out = run_cli(&std::env::temp_dir(), &["--explain", code]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "--explain {code} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

// TEST-V2-BRIDGE-GO-03: Bidirectional Go <-> C utiny.abi.v1 (cgo //export + pure package auto-bridge)
#[test]
fn test_v2_bridge_go_03_bidirectional_abi_and_mismatch() {
    // 1. Pure Go package auto-cgo-bridged into C main()
    let p_pure = TempProject::new("03-pure-abi");
    p_pure.write(
        "src/calc.go",
        "package calc\n\nfunc GoAdd(a int64, b int64) int64 { return a + b }\nfunc hiddenHelper(a int64) int64 { return a }\n",
    );
    p_pure.write(
        "src/main.c",
        "#include <stdint.h>\n#include <stdio.h>\nextern int64_t GoAdd(int64_t a, int64_t b);\nint main(void) { printf(\"%lld\\n\", (long long)GoAdd(19, 23)); return 0; }\n",
    );
    p_pure.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","modules":[{{"id":"app","language_profile":"c","files":["src/main.c"]}},{{"id":"calc","language_profile":"go","files":["src/calc.go"]}}]}}"#
        ),
    );
    let exe = p_pure.path("pure_abi.bin");
    let build = run_cli(
        &p_pure.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            exe.to_str().unwrap(),
        ],
    );
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).output().expect("run mixed exe");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");

    let hdr = run_cli(&p_pure.0, &["abi", "header", "--manifest", "project.json"]);
    assert_eq!(
        hdr.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&hdr.stderr)
    );
    let hdr_text = String::from_utf8_lossy(&hdr.stdout);
    assert!(
        hdr_text.contains("GoAdd"),
        "header missing GoAdd:\n{hdr_text}"
    );
    assert!(
        !hdr_text.contains("hiddenHelper"),
        "private func leaked into header:\n{hdr_text}"
    );

    let dump = run_cli(&p_pure.0, &["abi", "dump", "--manifest", "project.json"]);
    assert_eq!(
        dump.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&dump.stderr)
    );
    let dump_json: Value = serde_json::from_slice(&dump.stdout).expect("abi dump JSON");
    assert_eq!(dump_json["abi"], "utiny.abi.v1");
    let syms = dump_json["symbols"].as_array().expect("symbols");
    assert!(syms.iter().any(|s| s["symbol"] == "GoAdd"));
    assert!(!syms.iter().any(|s| s["symbol"] == "hiddenHelper"));

    // 2. Explicit import "C" + //export
    let p_cgo = TempProject::new("03-cgo-abi");
    p_cgo.write(
        "src/bridge.go",
        "package main\n/*\n#include <stdint.h>\n*/\nimport \"C\"\n\n//export GoMul\nfunc GoMul(a C.int64_t, b C.int64_t) C.int64_t { return a * b }\n\nfunc main() {}\n",
    );
    p_cgo.write(
        "src/main.c",
        "#include <stdint.h>\n#include <stdio.h>\nextern int64_t GoMul(int64_t a, int64_t b);\nint main(void) { printf(\"%lld\\n\", (long long)GoMul(6, 7)); return 0; }\n",
    );
    p_cgo.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","modules":[{{"id":"app","language_profile":"c","files":["src/main.c"]}},{{"id":"bridge","language_profile":"go","files":["src/bridge.go"]}}]}}"#
        ),
    );
    let exe_cgo = p_cgo.path("cgo_abi.bin");
    let build_cgo = run_cli(
        &p_cgo.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            exe_cgo.to_str().unwrap(),
        ],
    );
    assert_eq!(
        build_cgo.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build_cgo.stderr)
    );
    let run_cgo = Command::new(&exe_cgo).output().expect("run cgo exe");
    assert_eq!(String::from_utf8_lossy(&run_cgo.stdout), "42\n");

    // 3. Signature mismatch reports E-ABI-SIGNATURE-MISMATCH with Go related span
    let p_bad = TempProject::new("03-mismatch");
    p_bad.write(
        "src/calc.go",
        "package calc\n\nfunc GoAdd(a int64, b int64) int64 { return a + b }\n",
    );
    p_bad.write(
        "src/main.c",
        "extern int GoAdd(int a);\nint main(void) { return GoAdd(1); }\n",
    );
    p_bad.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","modules":[{{"id":"app","language_profile":"c","files":["src/main.c"]}},{{"id":"calc","language_profile":"go","files":["src/calc.go"]}}]}}"#
        ),
    );
    let input_bad = ProjectInput::from_manifest_file(p_bad.path("project.json")).expect("load");
    let res_bad = Session::new().check(&input_bad);
    assert!(!res_bad.ok);
    let d_mm = res_bad
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-SIGNATURE-MISMATCH")
        .expect("expected E-ABI-SIGNATURE-MISMATCH");
    assert!(
        d_mm.related.iter().any(|r| r.file.ends_with("calc.go")),
        "expected Go related span: {d_mm:#?}"
    );
}

// TEST-V2-BRIDGE-GO-04: Multi-package go.mod discovery + offline graph + --jobs 1 vs 4 parity
#[test]
fn test_v2_bridge_go_04_multipkg_graph_and_parallel_parity() {
    let p = TempProject::new("04-multipkg");
    p.write("go.mod", "module example.com/multi\n\ngo 1.24\n");
    p.write(
        "internal/mathx/mathx.go",
        "package mathx\n\nfunc Double(x int) int { return x * 2 }\n",
    );
    p.write(
        "main.go",
        "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/multi/internal/mathx\"\n)\n\nfunc main() {\n\tfmt.Println(mathx.Double(21))\n}\n",
    );
    p.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"language_profile":"go","target":"native","target_triple":"{HOST_TRIPLE}","discovery":"go_mod"}}"#
        ),
    );

    let g1 = run_cli(
        &p.0,
        &["graph", "--manifest", "project.json", "--jobs", "1"],
    );
    let g4 = run_cli(
        &p.0,
        &["graph", "--manifest", "project.json", "--jobs", "4"],
    );
    assert_eq!(
        g1.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&g1.stderr)
    );
    assert_eq!(
        g1.stdout, g4.stdout,
        "graph must be deterministic across --jobs"
    );
    let g_text = String::from_utf8_lossy(&g1.stdout);
    assert!(
        g_text.contains("mathx"),
        "graph missing local package edge:\n{g_text}"
    );
    assert!(
        g_text.contains("go_pkg:fmt"),
        "graph missing stdlib node:\n{g_text}"
    );

    let c1 = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--jobs",
            "1",
        ],
    );
    let c4 = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--jobs",
            "4",
        ],
    );
    assert_eq!(
        c1.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&c1.stderr)
    );
    assert_eq!(c1.stderr, c4.stderr);

    let exe = p.path("multi.bin");
    let b = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            exe.to_str().unwrap(),
        ],
    );
    assert_eq!(
        b.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&b.stderr)
    );
    let r = Command::new(&exe).output().expect("run multi.bin");
    assert_eq!(String::from_utf8_lossy(&r.stdout), "42\n");
}

// TEST-V2-BRIDGE-GO-05: --emit exe/staticlib/cdylib + C link + honest llvm-ir/obj rejection
#[test]
fn test_v2_bridge_go_05_emit_kinds_and_honest_rejections() {
    let p = TempProject::new("05-emits");
    p.write(
        "calc.go",
        "package calc\n\nfunc GoTriple(v int64) int64 { return v * 3 }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["calc.go"]}"#,
    );

    let static_path = p.path("libcalc.a");
    let b_static = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--emit",
            "staticlib",
            "--out",
            static_path.to_str().unwrap(),
        ],
    );
    assert_eq!(
        b_static.status.code(),
        Some(0),
        "staticlib failed:\n{}",
        String::from_utf8_lossy(&b_static.stderr)
    );
    let c_harness = p.write(
        "harness.c",
        "#include <stdint.h>\n#include <stdio.h>\nextern int64_t GoTriple(int64_t v);\nint main(void) { printf(\"%lld\\n\", (long long)GoTriple(14)); return 0; }\n",
    );
    let linked_static = p.path("harness_static");
    let cc_st = Command::new(host_cc())
        .args([
            c_harness.to_str().unwrap(),
            static_path.to_str().unwrap(),
            "-lpthread",
            "-lm",
            "-ldl",
            "-lresolv",
            "-o",
            linked_static.to_str().unwrap(),
        ])
        .output()
        .expect("link staticlib");
    assert!(
        cc_st.status.success(),
        "{}",
        String::from_utf8_lossy(&cc_st.stderr)
    );
    let r_st = Command::new(&linked_static)
        .output()
        .expect("run harness_static");
    assert_eq!(String::from_utf8_lossy(&r_st.stdout), "42\n");

    let shared_path = p.path(&format!("libcalc.{}", go_shared_ext()));
    let b_shared = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--emit",
            "cdylib",
            "--out",
            shared_path.to_str().unwrap(),
        ],
    );
    assert_eq!(
        b_shared.status.code(),
        Some(0),
        "cdylib failed:\n{}",
        String::from_utf8_lossy(&b_shared.stderr)
    );
    let linked_shared = p.path("harness_shared");
    let cc_sh = Command::new(host_cc())
        .args([
            c_harness.to_str().unwrap(),
            shared_path.to_str().unwrap(),
            &format!("-Wl,-rpath,{}", p.0.display()),
            "-o",
            linked_shared.to_str().unwrap(),
        ])
        .output()
        .expect("link cdylib");
    assert!(
        cc_sh.status.success(),
        "{}",
        String::from_utf8_lossy(&cc_sh.stderr)
    );
    let r_sh = Command::new(&linked_shared)
        .output()
        .expect("run harness_shared");
    assert_eq!(String::from_utf8_lossy(&r_sh.stdout), "42\n");

    for emit in ["llvm-ir", "obj"] {
        let out_p = p.path(&format!("bad.{emit}"));
        let res = run_cli(
            &p.0,
            &[
                "build",
                "--manifest",
                "project.json",
                "--emit",
                emit,
                "--out",
                out_p.to_str().unwrap(),
            ],
        );
        assert_ne!(res.status.code(), Some(0));
        assert!(
            String::from_utf8_lossy(&res.stderr).contains("E-NATIVE-EMIT-UNSUPPORTED"),
            "expected E-NATIVE-EMIT-UNSUPPORTED for {emit}, got:\n{}",
            String::from_utf8_lossy(&res.stderr)
        );
        assert!(!out_p.exists());
    }
}

// TEST-V2-BRIDGE-GO-06: Fail-closed guarantees
#[test]
fn test_v2_bridge_go_06_fail_closed_guarantees() {
    let p_err = TempProject::new("06-err");
    p_err.write("main.go", "package main\nfunc main() { x := 1 }\n");
    p_err.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["main.go"]}"#,
    );
    let out_err = p_err.path("should_not_exist");
    let res_err = run_cli(
        &p_err.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            out_err.to_str().unwrap(),
        ],
    );
    assert_eq!(res_err.status.code(), Some(1));
    assert!(!out_err.exists());

    let p_warn = TempProject::new("06-warn");
    p_warn.write("main.go", "package main\nfunc main() { if true {} }\n");
    p_warn.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["main.go"]}"#,
    );
    let out_warn = p_warn.path("warn_blocked");
    let res_warn = run_cli(
        &p_warn.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--deny-warnings",
            "--out",
            out_warn.to_str().unwrap(),
        ],
    );
    assert_eq!(res_warn.status.code(), Some(1));
    assert!(!out_warn.exists());

    let p_trav = TempProject::new("06-trav");
    p_trav.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["../escape.go"]}"#,
    );
    let res_trav = run_cli(&p_trav.0, &["check", "--manifest", "project.json"]);
    assert_ne!(res_trav.status.code(), Some(0));

    let p_std = TempProject::new("06-std");
    p_std.write("main.go", "package main\nfunc main() {}\n");
    p_std.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","std":"go1.99","files":["main.go"]}"#,
    );
    let res_std = run_cli(&p_std.0, &["check", "--manifest", "project.json"]);
    assert_ne!(res_std.status.code(), Some(0));

    let p_wasm = TempProject::new("06-wasm");
    p_wasm.write("main.go", "package main\nfunc main() {}\n");
    p_wasm.write(
        "project.json",
        r#"{"schema_version":2,"language_profile":"go","target":"native","target_triple":"wasm32-unknown-unknown","modules":[{"id":"app","language_profile":"go","files":["main.go"]}]}"#,
    );
    let inp_wasm = ProjectInput::from_manifest_file(p_wasm.path("project.json")).expect("load");
    let wasm_out = p_wasm.path("wasm.bin");
    let wasm_err = Session::new()
        .build_native_artifact(
            &inp_wasm,
            &wasm_out,
            &NativeBuildRequest {
                emit: EmitKind::Executable,
                target_triple: Some("wasm32-unknown-unknown".to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("wasm32 must be rejected for Go bridge");
    assert!(
        wasm_err
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-TARGET-UNSUPPORTED"),
        "expected E-ABI-TARGET-UNSUPPORTED, got {wasm_err:?}"
    );
    assert!(!wasm_out.exists());
}

// TEST-V2-BRIDGE-GO-07: Legacy go1/0.2 compatibility
#[test]
fn test_v2_bridge_go_07_legacy_go1_02_rejected_for_abi_and_std() {
    let p = TempProject::new("07-legacy");
    p.write("main.go", "package main\nfunc main() {}\n");
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.2","target":"native","files":["main.go"]}"#,
    );

    let hdr = run_cli(&p.0, &["abi", "header", "--manifest", "project.json"]);
    assert_eq!(hdr.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&hdr.stderr).contains("E-ABI-HEADER-UNSUPPORTED"));

    let dump = run_cli(&p.0, &["abi", "dump", "--manifest", "project.json"]);
    assert_eq!(dump.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&dump.stderr).contains("E-ABI-MANIFEST-UNSUPPORTED"));

    p.write(
        "bad_std.json",
        r#"{"language_profile":"go1/0.2","target":"native","std":"go1.24","files":["main.go"]}"#,
    );
    let std_res = run_cli(&p.0, &["check", "--manifest", "bad_std.json"]);
    assert_ne!(std_res.status.code(), Some(0));
}

// TEST-V2-BRIDGE-GO-08: Pure compiler CLI contract
#[test]
fn test_v2_bridge_go_08_pure_compiler_cli_contract() {
    let p = TempProject::new("08-cli");
    p.write("main.go", "package main\nfunc main() { unused := 1 }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["main.go"]}"#,
    );

    let j = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json",
        ],
    );
    assert_eq!(j.status.code(), Some(1));
    let items = parse_ndjson_stderr(&j);
    assert!(items.iter().any(|v| v["code"] == "E-GO1-UNUSED-LOCAL"));

    let s = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "short",
        ],
    );
    assert_eq!(s.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&s.stderr).contains("error[E-GO1-UNUSED-LOCAL]:"));

    let h = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "human",
        ],
    );
    assert_eq!(h.status.code(), Some(1));
    let h_err = String::from_utf8_lossy(&h.stderr);
    assert!(h_err.contains("error[E-GO1-UNUSED-LOCAL]:"));
    assert!(h_err.contains("utiny --explain E-GO1-UNUSED-LOCAL"));

    let g = run_cli(&p.0, &["graph", "--manifest", "project.json"]);
    assert_eq!(g.status.code(), Some(0));

    let ex = run_cli(&p.0, &["--explain", "E-GO1-UNUSED-LOCAL"]);
    assert_eq!(ex.status.code(), Some(0));
}

// TEST-V2-BRIDGE-GO-09: P0-1 flag injection in `go list` must never execute commands
#[test]
fn test_v2_bridge_go_09_import_flag_injection_blocked() {
    let p = TempProject::new("09-p0-flag-inj");
    let marker = p.path("p0_marker");
    let src = format!(
        "package main\n\nimport (\n\t\"-a\"\n\t\"-toolexec=/bin/touch -- {}\"\n\t\"errors\"\n)\n\nfunc main() {{ _ = errors.New(\"x\") }}\n",
        marker.display()
    );
    p.write("main.go", &src);
    p.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["main.go"]}"#,
    );

    let out = run_cli(&p.0, &["check", "--manifest", "project.json"]);
    assert!(
        !marker.exists(),
        "P0-1: go list flag injection executed arbitrary command and created {}",
        marker.display()
    );
    assert_ne!(
        out.status.code(),
        Some(0),
        "malformed import path must fail utiny check cleanly"
    );
}

// TEST-V2-BRIDGE-GO-10: P1-1 poisoned ambient GOOS/GOARCH/GOFLAGS ignored & P1-2 private cache dir
#[test]
fn test_v2_bridge_go_10_sanitized_env_and_private_cache() {
    let p = TempProject::new("10-env-cache");
    let fake_cache = p.path("xdg_cache");
    fs::create_dir_all(&fake_cache).expect("create fake xdg cache");
    p.write("main.go", "package main\nfunc main() {}\n");
    p.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["main.go"]}"#,
    );

    let out = Command::new(utiny_bin())
        .current_dir(&p.0)
        .env("XDG_CACHE_HOME", &fake_cache)
        .env("GOOS", "darwin")
        .env("GOARCH", "arm64")
        .env("GOFLAGS", "-bogus-utiny-flag")
        .env("GOEXPERIMENT", "bogusexp")
        .args(["check", "--manifest", "project.json"])
        .output()
        .expect("spawn utiny");
    assert_eq!(
        out.status.code(),
        Some(0),
        "poisoned ambient Go env must be ignored:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tools_dir = fake_cache.join("utiny").join("go-tools");
        let meta = fs::symlink_metadata(&tools_dir)
            .expect("analyzer tools dir must live under XDG_CACHE_HOME/utiny/go-tools");
        assert!(meta.is_dir() && !meta.file_type().is_symlink());
        assert_eq!(
            meta.permissions().mode() & 0o077,
            0,
            "tools_dir must be private (0700), got mode {:o}",
            meta.permissions().mode() & 0o777
        );
    }
}

// TEST-V2-BRIDGE-GO-11: P1-4 multi-package pure Go workspace supports --emit staticlib and cdylib
#[test]
fn test_v2_bridge_go_11_multipkg_pure_go_staticlib_and_cdylib() {
    let p = TempProject::new("11-multipkg-lib");
    p.write("go.mod", "module example.com/multilib\n\ngo 1.24\n");
    p.write(
        "lib/lib.go",
        "package lib\n\nfunc Helper(x int64) int64 { return x * 2 }\n",
    );
    p.write(
        "main.go",
        "package main\n\nimport \"example.com/multilib/lib\"\n\nfunc main() { _ = lib.Helper(21) }\n",
    );
    p.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"language_profile":"go","target":"native","target_triple":"{HOST_TRIPLE}","discovery":"go_mod"}}"#
        ),
    );

    let static_out = p.path("libmulti.a");
    let st = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--emit",
            "staticlib",
            "--out",
            static_out.to_str().unwrap(),
        ],
    );
    assert_eq!(
        st.status.code(),
        Some(0),
        "multi-pkg pure Go staticlib failed:\n{}",
        String::from_utf8_lossy(&st.stderr)
    );
    assert!(static_out.is_file());

    let shared_out = p.path(&format!("libmulti.{}", go_shared_ext()));
    let sh = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--emit",
            "cdylib",
            "--out",
            shared_out.to_str().unwrap(),
        ],
    );
    assert_eq!(
        sh.status.code(),
        Some(0),
        "multi-pkg pure Go cdylib failed:\n{}",
        String::from_utf8_lossy(&sh.stderr)
    );
    assert!(shared_out.is_file());

    // Multi-module pure Go workspace with NO main and NO entry_module must fail closed with E-GO1-PACKAGE
    let p_nomain = TempProject::new("11-multipkg-nomain");
    p_nomain.write("go.mod", "module example.com/nomain\n\ngo 1.24\n");
    p_nomain.write("a/a.go", "package a\nfunc Fa() int64 { return 1 }\n");
    p_nomain.write("b/b.go", "package b\nfunc Fb() int64 { return 2 }\n");
    p_nomain.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"language_profile":"go","target":"native","target_triple":"{HOST_TRIPLE}","discovery":"go_mod"}}"#
        ),
    );
    let nm_out = p_nomain.path("nomain.a");
    let nm = run_cli(
        &p_nomain.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--emit",
            "staticlib",
            "--out",
            nm_out.to_str().unwrap(),
        ],
    );
    assert_ne!(nm.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&nm.stderr).contains("E-GO1-PACKAGE"),
        "expected E-GO1-PACKAGE, got:\n{}",
        String::from_utf8_lossy(&nm.stderr)
    );
    assert!(!nm_out.exists());
}

// TEST-V2-BRIDGE-GO-12: P2 flow precision, //export requires import "C", and stub non-collision
#[test]
fn test_v2_bridge_go_12_flow_precision_and_export_guards() {
    let flow_ok = check_single_go(
        "12-flow-precision",
        concat!(
            "package main\n",
            "func guard1(p *int) int {\n\tif p != nil { return *p }\n\treturn 0\n}\n",
            "func guard2(p *int) int {\n\tif p == nil { return 0 }\n\treturn *p\n}\n",
            "func initScope() int {\n\tx := 7\n\tp := &x\n\tif p := (*int)(nil); p != nil { return 1 }\n\treturn *p\n}\n",
            "func varRebind() int {\n\tvar p *int = nil\n\t_ = p\n\t{\n\t\tx := 5\n\t\tvar p = &x\n\t\treturn *p\n\t}\n}\n",
            "func shadowedClose() {\n\tclose := func(int) {}\n\tclose(1)\n\tch := make(chan int, 1)\n\tch <- 2\n}\n",
            "func main() { _ = guard1(nil) + guard2(nil) + initScope() + varRebind(); shadowedClose() }\n",
        ),
        false,
    );
    assert!(
        flow_ok.ok,
        "expected zero false positives, got:\n{:#?}",
        flow_ok.diagnostics
    );

    let flow_case = check_single_go(
        "12-flow-case",
        concat!(
            "package main\n",
            "func main() {\n\tch := make(chan int, 1)\n\tswitch 1 {\n\tcase 1:\n\t\tclose(ch)\n\t\tch <- 1\n\t}\n}\n",
        ),
        false,
    );
    assert!(
        flow_case
            .diagnostics
            .iter()
            .any(|d| d.code == "E-CHECK-CHAN-CLOSED-SEND"),
        "expected E-CHECK-CHAN-CLOSED-SEND inside switch case, got:\n{:#?}",
        flow_case.diagnostics
    );

    let flow_shadow_close_var = check_single_go(
        "12-shadow-close-var",
        concat!(
            "package main\n",
            "func main() {\n\tch := make(chan int, 1)\n\tclose := func(c chan int) { _ = c }\n\tclose(ch)\n\tch <- 1\n}\n",
        ),
        false,
    );
    assert!(
        flow_shadow_close_var.ok,
        "shadowed close(ch) must not emit E-CHECK-CHAN-CLOSED-SEND:\n{:#?}",
        flow_shadow_close_var.diagnostics
    );

    let flow_if_nil_branch = check_single_go(
        "12-if-nil-assign",
        concat!(
            "package main\n",
            "func main() {\n\tvar p *int = nil\n\tif p != nil {\n\t\t_ = *p\n\t}\n\t_ = p\n}\n",
        ),
        false,
    );
    assert!(
        flow_if_nil_branch.ok,
        "if p != nil must narrow p to non-nil:\n{:#?}",
        flow_if_nil_branch.diagnostics
    );

    let flow_early_ret = check_single_go(
        "12-early-ret",
        concat!(
            "package main\n",
            "func f() int {\n\tvar p *int = nil\n\tif p == nil {\n\t\treturn 0\n\t}\n\treturn *p\n}\n",
            "func main() { _ = f() }\n",
        ),
        false,
    );
    assert!(
        flow_early_ret.ok,
        "if p == nil {{ return }} must narrow p after if:\n{:#?}",
        flow_early_ret.diagnostics
    );

    // //export without import "C" must NOT expose FakeNoCgo in ABI dump
    let p_exp = TempProject::new("12-no-cgo-export");
    p_exp.write(
        "src/fake.go",
        "package main\n\n//export FakeNoCgo\nfunc FakeNoCgo() int64 { return 1 }\n\nfunc main() {}\n",
    );
    p_exp.write("src/main.c", "int main(void) { return 0; }\n");
    p_exp.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","modules":[{{"id":"app","language_profile":"c","files":["src/main.c"]}},{{"id":"fake","language_profile":"go","files":["src/fake.go"]}}]}}"#
        ),
    );
    let dump = run_cli(&p_exp.0, &["abi", "dump", "--manifest", "project.json"]);
    assert_eq!(
        dump.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&dump.stderr)
    );
    let dump_json: Value = serde_json::from_slice(&dump.stdout).expect("dump json");
    let syms = dump_json["symbols"].as_array().expect("symbols");
    assert!(
        !syms.iter().any(|s| s["symbol"] == "FakeNoCgo"),
        "//export without import \"C\" must be ignored, got symbols: {syms:?}"
    );

    // User-owned _utiny_cgo_stub.go must not be overwritten during pure Go staticlib build
    let p_stub = TempProject::new("12-stub-non-collision");
    p_stub.write("main.go", "package main\nfunc main() {}\n");
    p_stub.write(
        "_utiny_cgo_stub.go",
        "package main\n\nfunc UserOwnedStubSentinel() int { return 7 }\n",
    );
    p_stub.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["main.go","_utiny_cgo_stub.go"]}"#,
    );
    let stub_out = p_stub.path("stub.a");
    let stub_build = run_cli(
        &p_stub.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--emit",
            "staticlib",
            "--out",
            stub_out.to_str().unwrap(),
        ],
    );
    assert_eq!(
        stub_build.status.code(),
        Some(0),
        "stub non-collision staticlib failed:\n{}",
        String::from_utf8_lossy(&stub_build.stderr)
    );
    let user_stub = fs::read_to_string(p_stub.path("_utiny_cgo_stub.go")).expect("read user stub");
    assert!(user_stub.contains("UserOwnedStubSentinel"));
}

// TEST-V2-W5-GO-LTO-01: Go bridge must fail closed with E-NATIVE-TOOLCHAIN-FAILED under --lto
// without publishing an artifact, while `check --lto` and non-LTO builds continue to succeed.
#[test]
fn test_v2_w5_go_lto_01_fail_closed() {
    let p = TempProject::new("w5-go-lto");
    p.write("main.go", "package main\nfunc main() {}\n");
    p.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","files":["main.go"]}"#,
    );
    let out_bin = p.path("app_lto");
    let build_lto = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--lto",
            "--out",
            out_bin.to_str().unwrap(),
        ],
    );
    assert!(
        !build_lto.status.success(),
        "Go build with --lto must fail closed"
    );
    let stderr = String::from_utf8_lossy(&build_lto.stderr);
    assert!(
        stderr.contains("E-NATIVE-TOOLCHAIN-FAILED"),
        "expected E-NATIVE-TOOLCHAIN-FAILED, got:\n{stderr}"
    );
    assert!(
        !out_bin.exists(),
        "failed Go --lto build must not publish an artifact"
    );

    let out_ok = p.path("app_ok");
    let build_ok = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            out_ok.to_str().unwrap(),
        ],
    );
    assert!(
        build_ok.status.success() && out_ok.exists(),
        "non-LTO Go build must still succeed:\n{}",
        String::from_utf8_lossy(&build_ok.stderr)
    );

    let check_ok = run_cli(&p.0, &["check", "--manifest", "project.json"]);
    assert!(
        check_ok.status.success(),
        "Go check must still succeed:\n{}",
        String::from_utf8_lossy(&check_ok.stderr)
    );
}
