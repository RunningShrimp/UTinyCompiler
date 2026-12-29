//! Wave 6 Track 6D Go multi-package `go/parser` + `go/types` tool & C11 mixed ABI tests.
//!
//! Covers:
//! - `TEST-V2-W6-GO-01`: Multi-package Go workspace (`discovery: "go_mod"`) with
//!   `internal/model`, `internal/inspector` (`go/token`, `go/parser`, `go/ast`, `go/types`),
//!   and `main.go` (`encoding/json`), verifying `graph`, `check --full`, and `BYTE_IDENTICAL`
//!   parity vs `go build -trimpath -buildvcs=false`.
//! - `TEST-V2-W6-GO-02`: Mixed `schema_version: 2`, `abi: "utiny.abi.v1"` C11 + multi-package
//!   Go library (`api/facade.go` + `internal/model` + `internal/inspector`), verifying
//!   `abi dump`, `abi header`, `check --full`, native build, and oracle-matched stdout.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "aarch64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (true, false) => "x86_64-apple-darwin",
    (false, false) => "x86_64-unknown-linux-gnu",
};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w6d-go-{tag}-{}-{}",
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

fn go_available() -> bool {
    Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn run_cmd(cwd: &Path, program: &Path, args: &[&str]) -> Output {
    Command::new(program)
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", program.display()))
}

fn run_go(cwd: &Path, args: &[&str]) -> Output {
    Command::new("go")
        .current_dir(cwd)
        .env("GOWORK", "off")
        .env("GOTOOLCHAIN", "local")
        .env("GOPROXY", "off")
        .env("CGO_ENABLED", "0")
        .args(args)
        .output()
        .expect("spawn go")
}

const MODEL_GO: &str = r#"package model

import "sort"

type SymbolSummary struct {
	Name   string `json:"name"`
	Kind   string `json:"kind"`
	Type   string `json:"type"`
	Export bool   `json:"export"`
}

type AnalysisReport struct {
	PackageName string          `json:"package_name"`
	FileCount   int             `json:"file_count"`
	DeclCount   int             `json:"decl_count"`
	Symbols     []SymbolSummary `json:"symbols"`
	TypeErrors  []string        `json:"type_errors"`
}

func SortReport(r *AnalysisReport) {
	sort.Slice(r.Symbols, func(i, j int) bool {
		if r.Symbols[i].Kind != r.Symbols[j].Kind {
			return r.Symbols[i].Kind < r.Symbols[j].Kind
		}
		if r.Symbols[i].Name != r.Symbols[j].Name {
			return r.Symbols[i].Name < r.Symbols[j].Name
		}
		return r.Symbols[i].Type < r.Symbols[j].Type
	})
	sort.Strings(r.TypeErrors)
}
"#;

fn inspector_go(module_path: &str) -> String {
    format!(
        r#"package inspector

import (
	"go/ast"
	"go/parser"
	"go/token"
	"go/types"
	"strings"

	"{module_path}/internal/model"
)

type SampleFile struct {{
	Name string
	Src  string
}}

func Inspect(pkgPath string, samples []SampleFile) model.AnalysisReport {{
	fset := token.NewFileSet()
	var files []*ast.File
	report := model.AnalysisReport{{
		FileCount:  len(samples),
		Symbols:    []model.SymbolSummary{{}},
		TypeErrors: []string{{}},
	}}

	for _, s := range samples {{
		f, err := parser.ParseFile(fset, s.Name, s.Src, parser.ParseComments)
		if err != nil {{
			report.TypeErrors = append(report.TypeErrors, err.Error())
			continue
		}}
		if report.PackageName == "" && f.Name != nil {{
			report.PackageName = f.Name.Name
		}}
		report.DeclCount += len(f.Decls)
		files = append(files, f)
	}}

	conf := types.Config{{
		Error: func(err error) {{
			msg := strings.TrimSpace(err.Error())
			report.TypeErrors = append(report.TypeErrors, msg)
		}},
	}}
	pkg, _ := conf.Check(pkgPath, fset, files, nil)
	if pkg != nil {{
		scope := pkg.Scope()
		for _, name := range scope.Names() {{
			obj := scope.Lookup(name)
			kind := "other"
			switch obj.(type) {{
			case *types.Const:
				kind = "const"
			case *types.TypeName:
				kind = "type"
			case *types.Func:
				kind = "func"
			case *types.Var:
				kind = "var"
			}}
			report.Symbols = append(report.Symbols, model.SymbolSummary{{
				Name:   obj.Name(),
				Kind:   kind,
				Type:   obj.Type().String(),
				Export: obj.Exported(),
			}})
		}}
	}}

	model.SortReport(&report)
	return report
}}

func ValidSamples() []SampleFile {{
	return []SampleFile{{
		{{
			Name: "types.go",
			Src: `package demo

const Version = 42

type Number interface {{
	~int | ~int64
}}

type Accum struct {{
	Total int64
}}

func (a *Accum) Add(v int64) int64 {{
	a.Total += v
	return a.Total
}}
`,
		}},
		{{
			Name: "ops.go",
			Src: `package demo

func Sum[T Number](xs []T) T {{
	var acc T
	for _, x := range xs {{
		acc += x
	}}
	return acc
}}

func Eval(n int64) int64 {{
	a := &Accum{{Total: Version}}
	return a.Add(n) + Sum([]int64{{1, 2, 3}})
}}
`,
		}},
	}}
}}

func IllTypedSamples() []SampleFile {{
	return []SampleFile{{
		{{
			Name: "bad.go",
			Src: `package bad

func Broken(x int) string {{
	var y int = "nope"
	return x + y
}}
`,
		}},
	}}
}}
"#
    )
}

#[test]
fn test_v2_w6_go_01_multipkg_go_parser_types_tool_parity() {
    if !go_available() {
        eprintln!("SKIP TEST-V2-W6-GO-01: host `go` toolchain not found");
        return;
    }

    let p = TempProject::new("tool");
    let mod_path = "example.com/utinygoanalyzer";
    p.write("go.mod", &format!("module {mod_path}\n\ngo 1.24\n"));
    p.write(
        "project.json",
        r#"{"language_profile":"go","target":"native","discovery":"go_mod"}"#,
    );
    p.write("internal/model/model.go", MODEL_GO);
    p.write("internal/inspector/inspector.go", &inspector_go(mod_path));
    p.write(
        "main.go",
        &format!(
            r#"package main

import (
	"encoding/json"
	"fmt"
	"os"

	"{mod_path}/internal/inspector"
	"{mod_path}/internal/model"
)

func main() {{
	out := struct {{
		Valid model.AnalysisReport `json:"valid"`
		Bad   model.AnalysisReport `json:"bad"`
	}}{{
		Valid: inspector.Inspect("example.com/demo", inspector.ValidSamples()),
		Bad:   inspector.Inspect("example.com/bad", inspector.IllTypedSamples()),
	}}
	enc, err := json.MarshalIndent(out, "", "  ")
	if err != nil {{
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}}
	fmt.Println(string(enc))
}}
"#
        ),
    );

    let bin = utiny_bin();
    let g1 = run_cmd(
        &p.0,
        bin,
        &["graph", "--manifest", "project.json", "--jobs", "1"],
    );
    let g4 = run_cmd(
        &p.0,
        bin,
        &["graph", "--manifest", "project.json", "--jobs", "4"],
    );
    assert!(
        g1.status.success(),
        "utiny graph --jobs 1 failed: {}",
        String::from_utf8_lossy(&g1.stderr)
    );
    assert!(
        g4.status.success(),
        "utiny graph --jobs 4 failed: {}",
        String::from_utf8_lossy(&g4.stderr)
    );
    assert_eq!(g1.stdout, g4.stdout, "graph --jobs 1 vs --jobs 4 mismatch");
    let graph_text = String::from_utf8_lossy(&g1.stdout);
    for expected in [
        "internal/model",
        "internal/inspector",
        "go_pkg:go/parser",
        "go_pkg:go/types",
    ] {
        assert!(
            graph_text.contains(expected),
            "expected `{expected}` in graph output:\n{graph_text}"
        );
    }

    let c1 = run_cmd(
        &p.0,
        bin,
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--jobs",
            "1",
        ],
    );
    let c4 = run_cmd(
        &p.0,
        bin,
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--jobs",
            "4",
        ],
    );
    assert!(
        c1.status.success(),
        "utiny check --full --jobs 1 failed:\n{}",
        String::from_utf8_lossy(&c1.stderr)
    );
    assert!(
        c4.status.success(),
        "utiny check --full --jobs 4 failed:\n{}",
        String::from_utf8_lossy(&c4.stderr)
    );
    assert_eq!(
        c1.stderr, c4.stderr,
        "check stderr mismatch between --jobs 1 and --jobs 4"
    );

    let utiny_exe = p.path("utiny_analyzer");
    let ref_exe = p.path("ref_analyzer");
    let b_utiny = run_cmd(
        &p.0,
        bin,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            utiny_exe.to_str().expect("utf8"),
        ],
    );
    assert!(
        b_utiny.status.success(),
        "utiny build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&b_utiny.stdout),
        String::from_utf8_lossy(&b_utiny.stderr)
    );

    let b_ref = run_go(
        &p.0,
        &[
            "build",
            "-trimpath",
            "-buildvcs=false",
            "-o",
            ref_exe.to_str().expect("utf8"),
            ".",
        ],
    );
    assert!(
        b_ref.status.success(),
        "go build failed:\n{}",
        String::from_utf8_lossy(&b_ref.stderr)
    );

    let r_utiny = run_cmd(&p.0, &utiny_exe, &[]);
    let r_ref = run_cmd(&p.0, &ref_exe, &[]);
    assert_eq!(r_utiny.status.code(), Some(0));
    assert_eq!(r_ref.status.code(), Some(0));
    assert!(!r_utiny.stdout.is_empty(), "empty JSON stdout");
    assert_eq!(
        r_utiny.stdout,
        r_ref.stdout,
        "BYTE_IDENTICAL mismatch!\nref:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&r_ref.stdout),
        String::from_utf8_lossy(&r_utiny.stdout)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&r_utiny.stdout).expect("stdout must be valid JSON");
    assert_eq!(parsed["valid"]["type_errors"].as_array().unwrap().len(), 0);
    assert!(!parsed["bad"]["type_errors"].as_array().unwrap().is_empty());
}

#[test]
fn test_v2_w6_go_02_multipkg_go_parser_types_mixed_c11_abi() {
    if !go_available() {
        eprintln!("SKIP TEST-V2-W6-GO-02: host `go` toolchain not found");
        return;
    }

    let p = TempProject::new("mixed");
    let mod_path = "example.com/utinygomixed";
    p.write("go.mod", &format!("module {mod_path}\n\ngo 1.24\n"));
    p.write("internal/model/model.go", MODEL_GO);
    p.write("internal/inspector/inspector.go", &inspector_go(mod_path));
    p.write(
        "api/facade.go",
        &format!(
            r#"package api

import "{mod_path}/internal/inspector"

func AnalyzeValidSample(seed int64) int64 {{
	rep := inspector.Inspect("example.com/demo", inspector.ValidSamples())
	return seed + int64(rep.FileCount*100+rep.DeclCount*10+len(rep.Symbols))
}}

func AnalyzeTypeErrors(kind int64) int64 {{
	if kind == 0 {{
		rep := inspector.Inspect("example.com/demo", inspector.ValidSamples())
		return int64(len(rep.TypeErrors))
	}}
	rep := inspector.Inspect("example.com/bad", inspector.IllTypedSamples())
	return int64(len(rep.TypeErrors))
}}
"#
        ),
    );
    p.write(
        "src/main.c",
        r#"#include <stdio.h>

extern long long AnalyzeValidSample(long long seed);
extern long long AnalyzeTypeErrors(long long kind);

int main(void) {
    long long valid_score = AnalyzeValidSample(7);
    long long valid_errs = AnalyzeTypeErrors(0);
    long long bad_errs = AnalyzeTypeErrors(1);
    printf("valid_score=%lld valid_errs=%lld bad_errs=%lld\n", valid_score, valid_errs, bad_errs);
    return 0;
}
"#,
    );
    p.write(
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
    {{"id": "c_app", "language_profile": "c11/0.3", "files": ["src/main.c"]}},
    {{"id": "go_analyzer", "language_profile": "go1/0.3", "files": ["internal/model/model.go", "internal/inspector/inspector.go", "api/facade.go"]}}
  ]
}}"#
        ),
    );

    // Compute ground-truth oracle via standalone `go run`.
    let oracle_dir = TempProject::new("oracle");
    oracle_dir.write("go.mod", &format!("module {mod_path}\n\ngo 1.24\n"));
    oracle_dir.write("internal/model/model.go", MODEL_GO);
    oracle_dir.write("internal/inspector/inspector.go", &inspector_go(mod_path));
    oracle_dir.write(
        "api/facade.go",
        &fs::read_to_string(p.path("api/facade.go")).expect("read facade"),
    );
    oracle_dir.write(
        "cmd/oracle/main.go",
        &format!(
            r#"package main

import (
	"fmt"
	"{mod_path}/api"
)

func main() {{
	fmt.Printf("valid_score=%d valid_errs=%d bad_errs=%d\n",
		api.AnalyzeValidSample(7),
		api.AnalyzeTypeErrors(0),
		api.AnalyzeTypeErrors(1))
}}
"#
        ),
    );
    let oracle_run = run_go(&oracle_dir.0, &["run", "./cmd/oracle"]);
    assert!(
        oracle_run.status.success(),
        "oracle go run failed:\n{}",
        String::from_utf8_lossy(&oracle_run.stderr)
    );
    let expected_stdout = String::from_utf8(oracle_run.stdout).expect("utf8 oracle stdout");

    let bin = utiny_bin();
    let d1 = run_cmd(&p.0, bin, &["abi", "dump", "--manifest", "project.json"]);
    let d2 = run_cmd(&p.0, bin, &["abi", "dump", "--manifest", "project.json"]);
    assert!(
        d1.status.success(),
        "utiny abi dump failed:\n{}",
        String::from_utf8_lossy(&d1.stderr)
    );
    assert_eq!(d1.stdout, d2.stdout, "abi dump must be deterministic");
    let dump_str = String::from_utf8_lossy(&d1.stdout);
    assert!(
        dump_str.contains("AnalyzeValidSample"),
        "missing AnalyzeValidSample in abi dump:\n{dump_str}"
    );
    assert!(
        dump_str.contains("AnalyzeTypeErrors"),
        "missing AnalyzeTypeErrors in abi dump:\n{dump_str}"
    );
    for leaked in ["Inspect", "ValidSamples", "IllTypedSamples", "SortReport"] {
        assert!(
            !dump_str.contains(leaked),
            "internal symbol `{leaked}` leaked into abi dump:\n{dump_str}"
        );
    }

    let h1 = run_cmd(&p.0, bin, &["abi", "header", "--manifest", "project.json"]);
    let h2 = run_cmd(&p.0, bin, &["abi", "header", "--manifest", "project.json"]);
    assert!(
        h1.status.success(),
        "utiny abi header failed:\n{}",
        String::from_utf8_lossy(&h1.stderr)
    );
    assert_eq!(h1.stdout, h2.stdout, "abi header must be deterministic");
    let header_str = String::from_utf8_lossy(&h1.stdout);
    assert!(header_str.contains("AnalyzeValidSample"));
    assert!(header_str.contains("AnalyzeTypeErrors"));
    assert!(!header_str.contains("Inspect"));
    assert!(!header_str.contains("ValidSamples"));
    assert!(!header_str.contains("IllTypedSamples"));
    assert!(!header_str.contains("SortReport"));

    let c1 = run_cmd(
        &p.0,
        bin,
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--jobs",
            "1",
        ],
    );
    let c4 = run_cmd(
        &p.0,
        bin,
        &[
            "check",
            "--manifest",
            "project.json",
            "--full",
            "--jobs",
            "4",
        ],
    );
    assert!(
        c1.status.success(),
        "mixed check --jobs 1 failed:\n{}",
        String::from_utf8_lossy(&c1.stderr)
    );
    assert!(
        c4.status.success(),
        "mixed check --jobs 4 failed:\n{}",
        String::from_utf8_lossy(&c4.stderr)
    );
    assert_eq!(c1.stderr, c4.stderr);

    let mixed_exe = p.path("mixed_analyzer");
    let build = run_cmd(
        &p.0,
        bin,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--emit",
            "exe",
            "--opt-level",
            "2",
            "--out",
            mixed_exe.to_str().expect("utf8"),
        ],
    );
    assert!(
        build.status.success(),
        "mixed build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let run = run_cmd(&p.0, &mixed_exe, &[]);
    assert_eq!(run.status.code(), Some(0));
    let actual_stdout = String::from_utf8(run.stdout).expect("utf8 stdout");
    assert_eq!(
        actual_stdout, expected_stdout,
        "mixed C11 + Go output mismatch"
    );
}
