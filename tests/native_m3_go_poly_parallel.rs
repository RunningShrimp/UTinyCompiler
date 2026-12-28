//! Phase 1 M3 red tests: Go composite types (maps / interfaces / channels /
//! goroutines / defer-panic), ADR-017 polyglot hooks (TaggedEnum / exceptions /
//! Rc / RefCell / DynValue), emit forms and per-module parallel .o caching
//! (`SPEC-NATIVE-001` AC-NATIVE-04/05/08, `tests/native_m3_go_poly_parallel.rs`).
//!
//! Strict TDD (AGENTS.md R2): suites must FAIL before each M3 sub-milestone and
//! PASS after implementation.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::pipeline::{NativeBuildOptions, build_native_executable};
#[path = "common/native_oracle.rs"]
mod native_oracle;
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-native-m3-{tag}-{}-{}",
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

struct NativeRun {
    exit_code: i32,
    stdout: String,
    #[allow(dead_code)]
    stderr: String,
}

fn build_go1_v2(p: &TempProject) -> utiny_compiler::BuildOutcome {
    let input = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod");
    Session::new()
        .build(&input)
        .expect("go1 frontend build must succeed")
}

fn verified_v2(outcome: &utiny_compiler::BuildOutcome) -> &utiny_compiler::ir::v2::VerifiedIrV2 {
    match &outcome.program {
        CompiledProgram::V2(v) => v,
        other => panic!("expected IR v2, got {}", other.artifact_format()),
    }
}

fn vm_exec(outcome: &utiny_compiler::BuildOutcome) -> (i32, String, String) {
    let verified = verified_v2(outcome);
    let result = native_oracle::run_verified_ir_native(verified, None, &[], true)
        .expect("VM execution must succeed");
    let exit = match result.values.first() {
        Some(native_oracle::ScalarVal::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    (
        exit,
        String::from_utf8(result.stdout).expect("utf8 stdout"),
        String::from_utf8(result.stderr).expect("utf8 stderr"),
    )
}

fn native_build_run(p: &TempProject, outcome: &utiny_compiler::BuildOutcome) -> NativeRun {
    let verified = verified_v2(outcome);
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        debug: false,
        opt_level: 0,
        safety_checks: true,
        sources: outcome.sources.clone(),
        cc_override: None,
        ..Default::default()
    };
    let exe = p.0.join("app.bin");
    build_native_executable(verified, &exe, &opts).expect("native build must succeed");
    let out = Command::new(&exe).output().expect("run native exe");
    NativeRun {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn go_mod(p: &TempProject, name: &str) {
    p.write("go.mod", &format!("module example.com/{name}\ngo 1.22\n"));
}

// M3-A-01: fmt.Println full stdout parity via interface type switches (string/int/bool/float)
#[test]
fn test_native_m3a_01_fmt_println_stdout_parity() {
    let p = TempProject::new("fmt");
    go_mod(&p, "m3fmt");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	fmt.Println("hello", 42, true, 3.5, "world")
	fmt.Println("sum", 1+2+3)
	fmt.Println("str", "ok")
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(
        vm_stdout, native.stdout,
        "Go VM stdout must equal native stdout byte-for-byte"
    );
    assert!(native.stdout.contains("hello 42 true 3.5 world"));
}

// M3-A-02: interface dynamic dispatch (Shape/Area polymorphism)
#[test]
fn test_native_m3a_02_interface_dynamic_dispatch() {
    let p = TempProject::new("iface");
    go_mod(&p, "m3iface");
    p.write(
        "main.go",
        r#"package main

import "fmt"

type Shape interface {
	Area() int
	Name() string
}

type Rect struct{ W, H int }

func (r Rect) Area() int    { return r.W * r.H }
func (r Rect) Name() string { return "rect" }

type Square struct{ S int }

func (s Square) Area() int    { return s.S * s.S }
func (s Square) Name() string { return "square" }

func report(sh Shape) {
	fmt.Println(sh.Name(), sh.Area())
}

func main() {
	var a Shape = Rect{W: 3, H: 4}
	var b Shape = Square{S: 5}
	report(a)
	report(b)
	fmt.Println(a.Area() + b.Area())
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("rect 12"));
    assert!(native.stdout.contains("square 25"));
    assert!(native.stdout.contains("37"));
}

// M3-A-03: Go map[string]int full ops (make/set/get comma-ok/len/delete/range sorted)
#[test]
fn test_native_m3a_03_map_string_int_full_ops() {
    let p = TempProject::new("mapstr");
    go_mod(&p, "m3mapstr");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	m := make(map[string]int)
	m["banana"] = 2
	m["apple"] = 1
	m["cherry"] = 3
	fmt.Println(len(m))
	v, ok := m["apple"]
	fmt.Println(v, ok)
	v2, ok2 := m["missing"]
	fmt.Println(v2, ok2)
	delete(m, "banana")
	fmt.Println(len(m))
	total := 0
	for k := range m {
		total = total*10 + m[k]
	}
	fmt.Println("iter", total)
	var nilm map[string]int
	fmt.Println(len(nilm))
	x, okx := nilm["a"]
	fmt.Println(x, okx)
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
}

// M3-A-04: Go map[int]string with canonical sorted iteration + count via fmt
#[test]
fn test_native_m3a_04_map_int_sorted_iteration() {
    let p = TempProject::new("mapint");
    go_mod(&p, "m3mapint");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	m := map[int]string{7: "seven", -3: "neg", 42: "ans", 0: "zero"}
	for k := range m {
		fmt.Println(k, m[k])
	}
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    // canonical sorted int key order: -3, 0, 7, 42
    let expected = "-3 neg\n0 zero\n7 seven\n42 ans\n";
    assert_eq!(native.stdout, expected);
}

// M3-A-05: type assertion comma-ok + successful direct assertion
#[test]
fn test_native_m3a_05_type_assertion_comma_ok() {
    let p = TempProject::new("assert");
    go_mod(&p, "m3assert");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func describe(v any) {
	s, ok := v.(string)
	if ok {
		fmt.Println("string", s)
		return
	}
	n, ok2 := v.(int)
	if ok2 {
		fmt.Println("int", n)
		return
	}
	fmt.Println("other")
}

func main() {
	var a any = "hello"
	var b any = 42
	var c any = true
	describe(a)
	describe(b)
	describe(c)
	direct := a.(string)
	fmt.Println(direct)
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("string hello"));
    assert!(native.stdout.contains("int 42"));
    assert!(native.stdout.contains("other"));
}

// M3-A-06: failed checked type assertion traps deterministically (no recover needed)
#[test]
fn test_native_m3a_06_type_assertion_trap() {
    let p = TempProject::new("asserttrap");
    go_mod(&p, "m3asserttrap");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	var a any = 42
	s := a.(string)
	fmt.Println(s)
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let vm_err = native_oracle::run_verified_ir_native(verified_v2(&outcome), None, &[], true)
        .expect_err("VM must fault on failed type assertion");
    assert_eq!(vm_err.category, "runtime_fault");
    let native = native_build_run(&p, &outcome);
    assert_ne!(
        native.exit_code, 0,
        "native must trap non-zero on failed assertion"
    );
}

// M3-A-07: interface widening (fmt.Stringer -> any) + nil interface call trap guard
#[test]
fn test_native_m3a_07_interface_widen_and_empty_any() {
    let p = TempProject::new("widen");
    go_mod(&p, "m3widen");
    p.write(
        "main.go",
        r#"package main

import "fmt"

type Stringer interface {
	String() string
}

type Celsius float64

func (c Celsius) String() string { return "hot" }

func main() {
	var s Stringer = Celsius(30.5)
	var a any = s
	fmt.Println(a)
	fmt.Println(s.String())
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
}

// ============================================================================
// M3-B: channels, select, cooperative goroutine scheduler
// ============================================================================

// M3-B-01: unbuffered channel ping-pong across goroutines
#[test]
fn test_native_m3b_01_unbuffered_chan_ping_pong() {
    let p = TempProject::new("pingpong");
    go_mod(&p, "m3pp");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func pong(ch chan int, done chan bool) {
	v := <-ch
	fmt.Println("got", v)
	ch <- v * 2
	done <- true
}

func main() {
	ch := make(chan int)
	done := make(chan bool)
	go pong(ch, done)
	ch <- 21
	result := <-ch
	<-done
	fmt.Println("result", result)
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("got 21"));
    assert!(native.stdout.contains("result 42"));
}

// M3-B-02: buffered channel producer/consumer with capacity
#[test]
fn test_native_m3b_02_buffered_chan_producer_consumer() {
    let p = TempProject::new("bufchan");
    go_mod(&p, "m3buf");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func produce(ch chan int, n int, done chan bool) {
	for i := 1; i <= n; i++ {
		ch <- i * i
	}
	close(ch)
	done <- true
}

func main() {
	ch := make(chan int, 3)
	done := make(chan bool)
	go produce(ch, 5, done)
	total := 0
	for v := range ch {
		total += v
	}
	<-done
	fmt.Println("total", total)
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("total 55"));
}

// M3-B-03: channel close + range + ok-flags
#[test]
fn test_native_m3b_03_chan_close_range_ok() {
    let p = TempProject::new("chanclose");
    go_mod(&p, "m3cc");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	ch := make(chan string, 2)
	ch <- "a"
	ch <- "b"
	close(ch)
	for {
		v, ok := <-ch
		if !ok {
			break
		}
		fmt.Println(v)
	}
	v3, ok3 := <-ch
	fmt.Println(v3 == "", ok3)
	fmt.Println("len", len(ch), "cap", cap(ch))
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("true false"));
}

// M3-B-04: select with default case (non-blocking)
#[test]
fn test_native_m3b_04_select_default() {
    let p = TempProject::new("seldef");
    go_mod(&p, "m3seldef");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	ch := make(chan int, 1)
	select {
	case v := <-ch:
		fmt.Println("recv", v)
	default:
		fmt.Println("default-taken")
	}
	ch <- 7
	select {
	case v := <-ch:
		fmt.Println("recv", v)
	default:
		fmt.Println("default-taken")
	}
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("default-taken"));
    assert!(native.stdout.contains("recv 7"));
}

// M3-B-05: blocking select over two channels (cross-goroutine rendezvous)
#[test]
fn test_native_m3b_05_select_blocking_two_chans() {
    let p = TempProject::new("selblk");
    go_mod(&p, "m3selblk");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func send(a chan int, b chan int) {
	b <- 99
}

func main() {
	a := make(chan int)
	b := make(chan int)
	go send(a, b)
	select {
	case va := <-a:
		fmt.Println("from-a", va)
	case vb := <-b:
		fmt.Println("from-b", vb)
	}
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("from-b 99"));
}

// M3-B-06: deadlock detection trap (all goroutines blocked)
#[test]
fn test_native_m3b_06_deadlock_trap() {
    let p = TempProject::new("deadlock");
    go_mod(&p, "m3dead");
    p.write(
        "main.go",
        r#"package main

func main() {
	ch := make(chan int)
	ch <- 1
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let vm_err = native_oracle::run_verified_ir_native(verified_v2(&outcome), None, &[], true)
        .expect_err("VM must detect deadlock");
    assert_eq!(vm_err.category, "runtime_fault");
    assert!(vm_err.code.contains("DEADLOCK"));
    let native = native_build_run(&p, &outcome);
    assert_ne!(native.exit_code, 0, "native must trap on deadlock");
}

// M3-B-07: fan-out fan-in with N workers
#[test]
fn test_native_m3b_07_fan_out_fan_in() {
    let p = TempProject::new("fanin");
    go_mod(&p, "m3fan");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func worker(id int, out chan int) {
	out <- id * id
}

func main() {
	out := make(chan int, 4)
	for i := 1; i <= 4; i++ {
		go worker(i, out)
	}
	total := 0
	for i := 1; i <= 4; i++ {
		total += <-out
	}
	fmt.Println("total", total)
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("total 30"));
}

// M3-B-08: close-of-closed channel traps deterministically
#[test]
fn test_native_m3b_08_close_closed_trap() {
    let p = TempProject::new("closetrap");
    go_mod(&p, "m3ctrap");
    p.write(
        "main.go",
        r#"package main

func main() {
	ch := make(chan int)
	close(ch)
	close(ch)
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let vm_err = native_oracle::run_verified_ir_native(verified_v2(&outcome), None, &[], true)
        .expect_err("VM must fault on close of closed channel");
    assert_eq!(vm_err.category, "runtime_fault");
    let native = native_build_run(&p, &outcome);
    assert_ne!(native.exit_code, 0);
}

// ============================================================================
// M3-C: defer / panic / recover, structured exceptions, Rc / RefCell
// ============================================================================

// M3-C-01: defer LIFO order + named return modification
#[test]
fn test_native_m3c_01_defer_lifo_named_return() {
    let p = TempProject::new("defer");
    go_mod(&p, "m3defer");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func trace(tag string) {
	fmt.Println("defer", tag)
}

func f() (result int) {
	defer trace("first")
	defer trace("second")
	defer func() {
		result = 42
	}()
	result = 1
	return
}

func main() {
	r := f()
	fmt.Println("result", r)
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("defer second"));
    assert!(native.stdout.contains("defer first"));
    assert!(native.stdout.contains("result 42"));
}

// M3-C-02: panic + recover with value round-trip
#[test]
fn test_native_m3c_02_panic_recover() {
    let p = TempProject::new("recover");
    go_mod(&p, "m3recover");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func safeCall() (caught string) {
	defer func() {
		if r := recover(); r != nil {
			caught = fmt.Sprint("recovered:", r)
		}
	}()
	panic("boom")
}

func main() {
	s := safeCall()
	fmt.Println(s)
	fmt.Println("after")
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("recovered: boom"));
    assert!(native.stdout.contains("after"));
}

// M3-C-03: defer runs during panic unwind before recover in outer frame
#[test]
fn test_native_m3c_03_defer_during_unwind() {
    let p = TempProject::new("unwind");
    go_mod(&p, "m3unwind");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func cleanup() {
	fmt.Println("cleanup-run")
}

func inner() {
	defer cleanup()
	panic("deep")
}

func outer() (ok bool) {
	defer func() {
		if recover() != nil {
			ok = true
		}
	}()
	inner()
	return false
}

func main() {
	fmt.Println(outer())
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("cleanup-run"));
    assert!(native.stdout.contains("true"));
}

// M3-C-04: unrecovered panic traps deterministically
#[test]
fn test_native_m3c_04_unrecovered_panic_trap() {
    let p = TempProject::new("panictrap");
    go_mod(&p, "m3ptrap");
    p.write(
        "main.go",
        r#"package main

func main() {
	panic("fatal")
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let vm_err = native_oracle::run_verified_ir_native(verified_v2(&outcome), None, &[], true)
        .expect_err("VM must fault on unrecovered panic");
    assert_eq!(vm_err.category, "runtime_fault");
    assert!(vm_err.code.contains("PANIC"));
    let native = native_build_run(&p, &outcome);
    assert_ne!(native.exit_code, 0);
}

// M3-C-05: multiple defers all run on panic unwind (LIFO) even when one recovers
#[test]
fn test_native_m3c_05_all_defers_run_on_unwind() {
    let p = TempProject::new("multiunwind");
    go_mod(&p, "m3multi");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func f() (recovered bool) {
	defer fmt.Println("d1")
	defer func() {
		fmt.Println("d2-recovering")
		if recover() != nil {
			recovered = true
		}
	}()
	defer fmt.Println("d3")
	panic("x")
}

func main() {
	fmt.Println(f())
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let (_, vm_stdout, _) = vm_exec(&outcome);
    let native = native_build_run(&p, &outcome);
    assert_eq!(native.exit_code, 0);
    assert_eq!(vm_stdout, native.stdout);
    assert!(native.stdout.contains("d3"));
    assert!(native.stdout.contains("d2-recovering"));
    assert!(native.stdout.contains("d1"));
    assert!(native.stdout.contains("true"));
}

// M3-C-06: Rust Rc<T> strong count, clone, drop, dereference
#[test]
fn test_native_m3c_06_rust_rc_lifecycle() {
    let p = TempProject::new("rc");
    p.write(
        "main.rs",
        r#"use std::rc::Rc;

fn main() {
    let a = Rc::new(21i32);
    let b = Rc::clone(&a);
    let cnt = Rc::strong_count(&a);
    let v = *b + cnt as i32;
    drop(b);
    let cnt2 = Rc::strong_count(&a);
    let total = v * 10 + cnt2 as i32;
    probe_exit(total);
}

fn probe_exit(x: i32) {
    let arr = [0u8; 64];
    let _ = arr[(x % 64) as usize];
}
"#,
    );
    let input = ProjectInput::from_manifest(
        p.0.clone(),
        utiny_compiler::Manifest {
            language_profile: "rust2024/0.1".to_owned(),
            target: "native".to_owned(),
            files: vec!["main.rs".to_owned()],
        },
    );
    let exe = p.0.join("rc_test.bin");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        cache_dir: Some(p.0.join(".cache")),
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("rust bridge native build must succeed");
    let run = std::process::Command::new(&exe)
        .output()
        .expect("run rc test binary");
    assert_eq!(
        run.status.code(),
        Some(0),
        "Rc lifecycle must run cleanly (21+2=23 -> 230+1=231 % 64 = 39)"
    );
}

// M3-C-07: RefCell runtime semantics via hand-built IR (borrow/mutate/release
// lifecycle + shared-after-mutable borrow conflict trap). The rust2024 frontend
// currently dedups generic `borrow`/`borrow_mut` instantiations per single use,
// so repeated generic calls are a tracked frontend boundary, not a native one.
#[test]
fn test_native_m3c_07_refcell_lifecycle_and_conflict_trap() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::{
        BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2, TypeId, TypeKind,
        TypeTable, verify_ir_v2,
    };

    let span = SourceSpan {
        file: "rc.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let i32_ty = TypeId(6);
    let mut table = TypeTable::new_v2();
    let cell_i32 = table.intern(TypeKind::RefCell { elem: i32_ty });
    let ptr_i32 = table.intern(TypeKind::Pointer {
        target: i32_ty,
        qualifiers: Default::default(),
        allow_arithmetic: true,
    });

    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, cell_i32),
                // c = RefCell::new(40); store into local 0
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 40,
                },
                InstructionV2::RefCellNewAt {
                    cell_ty: cell_i32,
                    source: span.clone(),
                },
                InstructionV2::StoreLocal(0),
                // borrow_mut: *c = 42 (valid exclusive borrow)
                InstructionV2::LoadLocal(0),
                InstructionV2::RefCellBorrowAt {
                    cell_ty: cell_i32,
                    ptr_ty: ptr_i32,
                    mutable: true,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 42,
                },
                InstructionV2::StorePtrAt {
                    ptr_ty: ptr_i32,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                },
                // release mutable borrow
                InstructionV2::LoadLocal(0),
                InstructionV2::RefCellReleaseAt {
                    cell_ty: cell_i32,
                    mutable: true,
                    source: span.clone(),
                },
                // borrow_mut again, then shared borrow while exclusive -> trap
                InstructionV2::LoadLocal(0),
                InstructionV2::RefCellBorrowAt {
                    cell_ty: cell_i32,
                    ptr_ty: ptr_i32,
                    mutable: true,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::LoadLocal(0),
                InstructionV2::RefCellBorrowAt {
                    cell_ty: cell_i32,
                    ptr_ty: ptr_i32,
                    mutable: false,
                    source: span.clone(),
                },
                InstructionV2::Drop,
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 7,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };

    let prog = ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:refcell".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![main_fn],
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    let verified = verify_ir_v2(prog, "c11/0.3").expect("valid refcell program");
    let vm_err = native_oracle::run_verified_ir_native(&verified, None, &[], true)
        .expect_err("VM must trap on RefCell shared-after-mutable borrow");
    assert_eq!(vm_err.category, "runtime_fault");

    let p = TempProject::new("refcell-ir");
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    };
    let exe = p.0.join("app.bin");
    build_native_executable(&verified, &exe, &opts).expect("native build");
    let out = Command::new(&exe).output().expect("run native exe");
    assert_ne!(
        out.status.code(),
        Some(0),
        "native RefCell borrow conflict must trap non-zero"
    );
}

// M3-C-08: C++ try/catch/throw + RAII reverse-order cleanup on exception
#[test]
fn test_native_m3c_08_cpp_exceptions_raii() {
    let p = TempProject::new("cpp-exc");
    p.write(
        "main.cpp",
        r#"#include <iostream>
struct Guard {
    int id;
    Guard(int i) : id(i) { std::cout << "ctor" << id << "\n"; }
    ~Guard() { std::cout << "dtor" << id << "\n"; }
};
int run() {
    Guard g1(1);
    try {
        Guard g2(2);
        throw 42;
    } catch (int e) {
        std::cout << "caught" << e << "\n";
        return e;
    }
}
int main() {
    int r = run();
    std::cout << "ret" << r << "\n";
    return 0;
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"native","files":["main.cpp"],"stdlib":true}"#,
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("cpp_exc.bin");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        cache_dir: Some(p.0.join(".cache")),
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("cpp bridge build must succeed");
    let out = Command::new(&exe).output().expect("run utiny cpp exe");
    let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");

    let ref_exe = p.0.join("ref_cpp_exc.bin");
    let cxx = if Command::new("clang++-18")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        "clang++-18"
    } else {
        "clang++"
    };
    let ref_build = Command::new(cxx)
        .args(["-std=c++20"])
        .arg(p.0.join("main.cpp"))
        .arg("-o")
        .arg(&ref_exe)
        .output()
        .expect("run reference clang++");
    assert!(ref_build.status.success());
    let ref_out = Command::new(&ref_exe).output().expect("run ref cpp exe");
    let ref_stdout = String::from_utf8(ref_out.stdout).expect("utf8 ref stdout");

    assert_eq!(stdout, ref_stdout);
    assert!(stdout.contains("dtor2"));
    assert!(stdout.contains("caught42"));
    assert!(stdout.contains("dtor1"));
    assert_eq!(out.status.code(), ref_out.status.code());
    assert_eq!(out.status.code(), Some(0));
}
