//! Comprehensive Acceptance & Strict TDD Suite for Rust 2024 Frontend (`rust2024/0.1`, `SPEC-RUST-001`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_compiler::{CacheMode, CompiledProgram, ProjectInput, Session};
use utiny_core::project::{Manifest, RUST2024_PROFILE, TARGET_VM64_V2};
use utiny_ir::v2::RunLimitsV2;

const ALL_RUST_DIAG_CODES: &[&str] = &[
    "E-RUST-SYNTAX",
    "E-RUST-MACRO-EXPAND",
    "E-RUST-MACRO-DEPTH",
    "E-RUST-BIND",
    "E-RUST-TYPE",
    "E-RUST-USE-AFTER-MOVE",
    "E-RUST-BORROW-CONFLICT",
    "E-RUST-BORROW-MUT-REQUIRED",
    "E-RUST-DANGLING-BORROW",
    "E-RUST-LIFETIME",
    "E-RUST-NON-EXHAUSTIVE-MATCH",
    "E-RUST-TRAIT-BOUND",
    "E-RUST-TRAIT-MISSING-METHOD",
    "E-RUST-VISIBILITY",
    "E-RUST-TRY-TYPE",
    "E-RUST-MISSING-RETURN",
    "E-RUST-CONST-DIV-ZERO",
    "E-RUST-CONST-BOUNDS",
    "E-RUST-EXTERNAL-CRATE-UNSUPPORTED",
    "E-RUST-UNSUPPORTED",
    "W-RUST-UNUSED-VAR",
    "W-RUST-UNUSED-MUT",
    "W-RUST-DEAD-CODE",
    "W-RUST-UNREACHABLE",
    "W-RUST-UNREACHABLE-PATTERN",
    "W-RUST-UNUSED-IMPORT",
];

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-rust2024-test-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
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

    fn single_file(tag: &str, src: &str) -> (Self, ProjectInput) {
        let p = Self::new(tag);
        p.write("src/main.rs", src);
        let manifest = Manifest {
            language_profile: RUST2024_PROFILE.to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            files: vec!["src/main.rs".to_owned()],
        };
        let input = ProjectInput::from_manifest(p.0.clone(), manifest);
        (p, input)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = profile_dir.join(bin_name);
        let status = Command::new("cargo")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
            .status()
            .expect("build utiny");
        assert!(status.success(), "cargo build --bin utiny failed");
        candidate
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn build_and_run(tag: &str, src: &str) -> (String, String) {
    let (_p, input) = TempProject::single_file(tag, src);
    let session = Session::new();
    let built = session
        .build(&input)
        .unwrap_or_else(|e| panic!("build failed for {tag}: {:#?}", e.diagnostics));
    let out = built
        .program
        .execute_entry(RunLimitsV2::default())
        .unwrap_or_else(|e| panic!("runtime fault for {tag}: {e:#?}"));
    match out {
        utiny_compiler::RunOutput::V2(res) => (
            String::from_utf8(res.stdout).expect("utf8 stdout"),
            String::from_utf8(res.stderr).expect("utf8 stderr"),
        ),
        _ => panic!("expected V2 output"),
    }
}

fn run_with_rustc_oracle(tag: &str, src: &str) -> Option<String> {
    let tmp = TempProject::new(&format!("rustc-oracle-{tag}"));
    let rs = tmp.write("main.rs", src);
    let bin = tmp.path("main_bin");
    let compile = Command::new("rustc")
        .args([
            "--edition",
            "2024",
            rs.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
        ])
        .output()
        .ok()?;
    if !compile.status.success() {
        panic!(
            "rustc oracle failed to compile {tag}:\n{}",
            String::from_utf8_lossy(&compile.stderr)
        );
    }
    let exec = Command::new(&bin).output().ok()?;
    assert!(exec.status.success(), "rustc binary failed for {tag}");
    Some(String::from_utf8(exec.stdout).expect("utf8"))
}

// ============================================================================
// TEST-RUST-OWN-01: Ownership, Move Semantics (3-Label Diagnostic) & Copy Types
// ============================================================================
#[test]
fn test_rust_own_01_use_after_move_three_labels_and_copy_vs_non_copy() {
    // 1. Direct use-after-move of Vec<i32>: must carry ALL 3 precise labels + clone help
    let (_p, input) = TempProject::single_file(
        "own-uam",
        r#"
fn main() {
    let v = vec![1, 2, 3];
    let w = v;
    let n = v.len();
    println!("{} {}", w.len(), n);
}
"#,
    );
    let out = Session::new().check(&input);
    assert!(!out.ok, "use after move must fail check");
    let uam = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-USE-AFTER-MOVE")
        .unwrap_or_else(|| {
            panic!(
                "expected E-RUST-USE-AFTER-MOVE, got: {:#?}",
                out.diagnostics
            )
        });
    assert_eq!(uam.stage, "borrow_check");
    assert!(
        uam.primary.is_some(),
        "must have primary span on post-move use"
    );
    assert!(
        uam.related.len() >= 2,
        "must have at least 2 related spans (decl non-Copy + move site), got: {:#?}",
        uam.related
    );
    assert!(
        uam.related.iter().any(|r| r.label.contains("Copy")),
        "expected declaration label explaining non-Copy type: {:#?}",
        uam.related
    );
    assert!(
        uam.related.iter().any(|r| r.label.contains("moved here")),
        "expected move-site label: {:#?}",
        uam.related
    );
    assert!(
        uam.help.iter().any(|h| h.contains("clone")),
        "expected restrained clone help: {:#?}",
        uam.help
    );

    // 2. Conditional branch move + loop move
    let (_p2, input2) = TempProject::single_file(
        "own-branch-loop",
        r#"
fn consume(s: String) {
    println!("{}", s);
}

fn check_branch(cond: bool) {
    let s = String::from("hello");
    if cond {
        consume(s);
    }
    println!("{}", s);
}

fn check_loop() {
    let s = String::from("repeat");
    for _ in 0..2 {
        consume(s);
    }
}

fn main() {
    check_branch(true);
    check_loop();
}
"#,
    );
    let out2 = Session::new().check(&input2);
    assert!(!out2.ok);
    let uam_count = out2
        .diagnostics
        .iter()
        .filter(|d| d.code == "E-RUST-USE-AFTER-MOVE")
        .count();
    assert!(
        uam_count >= 2,
        "expected use-after-move in both branch and loop, got: {:#?}",
        out2.diagnostics
    );

    // 3. Partial field move: moved field cannot be used, unmoved field can!
    let (_p3, input3) = TempProject::single_file(
        "own-partial-move",
        r#"
struct User {
    name: String,
    age: i32,
}

fn main() {
    let u = User { name: String::from("Alice"), age: 30 };
    let n = u.name;
    println!("{} {}", n, u.age);
    println!("{}", u.name);
}
"#,
    );
    let out3 = Session::new().check(&input3);
    assert!(!out3.ok);
    assert!(
        out3.diagnostics
            .iter()
            .any(|d| d.code == "E-RUST-USE-AFTER-MOVE"),
        "expected partial move error, got: {:#?}",
        out3.diagnostics
    );

    // 4. Positive: Copy types & re-initialization after move succeed and run cleanly
    let (stdout, _) = build_and_run(
        "own-copy-ok",
        r#"
#[derive(Copy, Clone)]
struct Point {
    x: i32,
    y: i32,
}

fn main() {
    let p = Point { x: 3, y: 4 };
    let q = p;
    let sum = p.x + p.y + q.x + q.y;
    let mut s = String::from("old");
    let old = s;
    s = String::from("new");
    println!("{}:{}:{}", sum, old, s);
}
"#,
    );
    assert_eq!(stdout, "14:old:new\n");
}

// ============================================================================
// TEST-RUST-BORROW-01: Borrow Conflicts (3-Label), NLL, Mutability, Dangling, Lifetimes
// ============================================================================
#[test]
fn test_rust_borrow_01_conflicts_nll_mutability_dangling_and_lifetimes() {
    // 1. Overlapping &v and &mut v -> E-RUST-BORROW-CONFLICT with 3 labels
    let (_p, input) = TempProject::single_file(
        "borrow-conflict",
        r#"
fn main() {
    let mut v = vec![1, 2, 3];
    let r = &v;
    v.push(4);
    println!("{}", r.len());
}
"#,
    );
    let out = Session::new().check(&input);
    assert!(!out.ok);
    let bc = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-BORROW-CONFLICT")
        .unwrap_or_else(|| {
            panic!(
                "expected E-RUST-BORROW-CONFLICT, got: {:#?}",
                out.diagnostics
            )
        });
    assert_eq!(bc.stage, "borrow_check");
    assert!(bc.primary.is_some());
    assert!(
        bc.related.len() >= 2,
        "expected 2 related spans (first borrow + later use), got: {:#?}",
        bc.related
    );

    // 2. Overlapping &mut x and &mut x -> E-RUST-BORROW-CONFLICT
    let (_p2, input2) = TempProject::single_file(
        "borrow-dbl-mut",
        r#"
fn main() {
    let mut x = 10;
    let a = &mut x;
    let b = &mut x;
    *a = 20;
    *b = 30;
    println!("{}", x);
}
"#,
    );
    let out2 = Session::new().check(&input2);
    assert!(!out2.ok);
    assert!(
        out2.diagnostics
            .iter()
            .any(|d| d.code == "E-RUST-BORROW-CONFLICT"),
        "expected double &mut conflict: {:#?}",
        out2.diagnostics
    );

    // 3. Immutable binding mutation -> E-RUST-BORROW-MUT-REQUIRED
    let (_p3, input3) = TempProject::single_file(
        "borrow-mut-req",
        r#"
fn main() {
    let x = 5;
    x = 6;
    println!("{}", x);
}
"#,
    );
    let out3 = Session::new().check(&input3);
    assert!(!out3.ok);
    let mr = out3
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-BORROW-MUT-REQUIRED")
        .unwrap_or_else(|| {
            panic!(
                "expected E-RUST-BORROW-MUT-REQUIRED, got: {:#?}",
                out3.diagnostics
            )
        });
    assert!(
        !mr.related.is_empty(),
        "expected related span on immutable let"
    );

    // 4. Dangling return reference to local -> E-RUST-DANGLING-BORROW
    let (_p4, input4) = TempProject::single_file(
        "borrow-dangling",
        r#"
fn dangle() -> &i32 {
    let local = 42;
    &local
}

fn main() {
    let r = dangle();
    println!("{}", *r);
}
"#,
    );
    let out4 = Session::new().check(&input4);
    assert!(!out4.ok);
    assert!(
        out4.diagnostics
            .iter()
            .any(|d| d.code == "E-RUST-DANGLING-BORROW"),
        "expected E-RUST-DANGLING-BORROW, got: {:#?}",
        out4.diagnostics
    );

    // 5. Explicit lifetime violation -> E-RUST-LIFETIME
    let (_p5, input5) = TempProject::single_file(
        "borrow-lifetime-err",
        r#"
fn pick_first<'a, 'b>(x: &'a str, y: &'b str) -> &'a str {
    let _ = x;
    y
}

fn main() {
    let s = pick_first("hello", "world");
    println!("{}", s);
}
"#,
    );
    let out5 = Session::new().check(&input5);
    assert!(!out5.ok);
    assert!(
        out5.diagnostics.iter().any(|d| d.code == "E-RUST-LIFETIME"),
        "expected E-RUST-LIFETIME, got: {:#?}",
        out5.diagnostics
    );

    // 6. Positive: Valid NLL + Disjoint field borrows + Explicit lifetimes compile & execute cleanly!
    let (stdout, _) = build_and_run(
        "borrow-nll-ok",
        r#"
struct Pair {
    a: i32,
    b: i32,
}

fn longer<'a>(x: &'a str, y: &'a str) -> &'a str {
    if x.len() >= y.len() { x } else { y }
}

fn main() {
    let mut v = vec![1, 2, 3];
    let r = &v;
    let n1 = r.len();
    // `r` is dead here under NLL, so mutating `v` is valid!
    v.push(4);
    let mut p = Pair { a: 10, b: 20 };
    let pa = &mut p.a;
    let pb = &mut p.b;
    *pa += 5;
    *pb += 7;
    let w = longer("rust2024", "go");
    println!("{}:{}:{}:{}:{}", n1, v.len(), p.a, p.b, w);
}
"#,
    );
    assert_eq!(stdout, "3:4:15:27:rust2024\n");
}

// ============================================================================
// TEST-RUST-ENUM-MATCH-01: Algebraic Enum, Exhaustiveness Matrix & Pattern Forms
// ============================================================================
#[test]
fn test_rust_enum_match_01_algebraic_enum_exhaustiveness_and_patterns() {
    // 1. Missing variant in match -> E-RUST-NON-EXHAUSTIVE-MATCH explicitly naming `Expr::Neg(_)`
    let (_p, input) = TempProject::single_file(
        "enum-non-exhaustive",
        r#"
enum Expr {
    Lit(i32),
    Add(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
}

fn eval(e: &Expr) -> i32 {
    match e {
        Expr::Lit(n) => *n,
        Expr::Add(a, b) => eval(a) + eval(b),
    }
}

fn main() {
    let e = Expr::Lit(1);
    println!("{}", eval(&e));
}
"#,
    );
    let out = Session::new().check(&input);
    assert!(!out.ok);
    let ne = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-NON-EXHAUSTIVE-MATCH")
        .unwrap_or_else(|| {
            panic!(
                "expected E-RUST-NON-EXHAUSTIVE-MATCH, got: {:#?}",
                out.diagnostics
            )
        });
    assert!(
        ne.message.contains("Expr::Neg"),
        "missing pattern must name `Expr::Neg(_)`, got: {}",
        ne.message
    );

    // 2. Full algebraic enum + range/OR/guard/if-let/while-let/let-else/struct patterns
    let src = r#"
enum Expr {
    Lit(i32),
    Add(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Scale { factor: i32, inner: Box<Expr> },
}

fn eval(e: &Expr) -> i32 {
    match e {
        Expr::Lit(n) => *n,
        Expr::Add(a, b) => eval(a) + eval(b),
        Expr::Neg(x) => -eval(x),
        Expr::Scale { factor, inner } => *factor * eval(inner),
    }
}

fn classify(n: i32) -> &'static str {
    match n {
        0 => "zero",
        1 | 2 | 3 => "small",
        4..=10 => "medium",
        x if x < 0 => "neg",
        _ => "large",
    }
}

fn main() {
    let e = Expr::Scale {
        factor: 3,
        inner: Box::new(Expr::Add(
            Box::new(Expr::Lit(10)),
            Box::new(Expr::Neg(Box::new(Expr::Lit(4)))),
        )),
    };
    let val = eval(&e);
    let mut stack = vec![1, 2, 3];
    let mut total = 0;
    while let Some(top) = stack.pop() {
        total += top;
    }
    let maybe = Some(val);
    let Some(unwrapped) = maybe else {
        return;
    };
    let tag = if let Some(x) = Some(5) { classify(x) } else { "none" };
    println!("{}:{}:{}:{}:{}", unwrapped, total, classify(-2), classify(2), tag);
}
"#;
    let (stdout, _) = build_and_run("enum-eval-ok", src);
    assert_eq!(stdout, "18:6:neg:small:medium\n");
    if let Some(expected) = run_with_rustc_oracle("enum-eval-ok", src) {
        assert_eq!(stdout, expected);
    }
}

// ============================================================================
// TEST-RUST-TRAIT-DYN-01: Traits, Associated Types, Generics, Derive & dyn Trait
// ============================================================================
#[test]
fn test_rust_trait_dyn_01_traits_assoc_types_generics_derive_and_dyn_dispatch() {
    // 1. Missing trait bound -> E-RUST-TRAIT-BOUND
    let (_p, input) = TempProject::single_file(
        "trait-bound-err",
        r#"
trait Summarize {
    fn summary(&self) -> String;
}

struct Plain {
    id: i32,
}

fn print_summary<T: Summarize>(item: &T) {
    println!("{}", item.summary());
}

fn main() {
    let p = Plain { id: 1 };
    print_summary(&p);
}
"#,
    );
    let out = Session::new().check(&input);
    assert!(!out.ok);
    let tb = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-TRAIT-BOUND")
        .unwrap_or_else(|| panic!("expected E-RUST-TRAIT-BOUND, got: {:#?}", out.diagnostics));
    assert!(
        !tb.related.is_empty(),
        "expected related spans on bound/trait"
    );

    // 2. Missing trait method -> E-RUST-TRAIT-MISSING-METHOD
    let (_p2, input2) = TempProject::single_file(
        "trait-missing-method",
        r#"
trait Greeter {
    fn hello(&self) -> String;
    fn goodbye(&self) -> String;
}

struct Bot;

impl Greeter for Bot {
    fn hello(&self) -> String {
        String::from("hi")
    }
}

fn main() {
    let b = Bot;
    println!("{}", b.hello());
}
"#,
    );
    let out2 = Session::new().check(&input2);
    assert!(!out2.ok);
    let tm = out2
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-TRAIT-MISSING-METHOD")
        .unwrap_or_else(|| {
            panic!(
                "expected E-RUST-TRAIT-MISSING-METHOD, got: {:#?}",
                out2.diagnostics
            )
        });
    assert!(
        tm.message.contains("goodbye"),
        "expected missing method name `goodbye`: {}",
        tm.message
    );

    // 3. Positive: default methods, associated types, supertraits, where bounds, #[derive], &dyn / Box<dyn>
    let src = r#"
trait Named {
    fn name(&self) -> String;
}

trait Shape: Named {
    fn area(&self) -> i32;
    fn describe(&self) -> String {
        format!("{}:{}", self.name(), self.area())
    }
}

trait Producer {
    type Output;
    fn produce(&self) -> Self::Output;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
struct Rect {
    w: i32,
    h: i32,
}

impl Named for Rect {
    fn name(&self) -> String { String::from("rect") }
}

impl Shape for Rect {
    fn area(&self) -> i32 { self.w * self.h }
}

struct Square {
    s: i32,
}

impl Named for Square {
    fn name(&self) -> String { String::from("sq") }
}

impl Shape for Square {
    fn area(&self) -> i32 { self.s * self.s }
}

impl Producer for Square {
    type Output = i32;
    fn produce(&self) -> i32 { self.s * 10 }
}

fn total_area<T>(item: &T) -> i32
where
    T: Shape,
{
    item.area()
}

fn show_dyn(s: &dyn Shape) -> String {
    s.describe()
}

fn main() {
    let r = Rect { w: 3, h: 4 };
    let r2 = Rect::default();
    let sq = Square { s: 5 };
    let boxes: Vec<Box<dyn Shape>> = vec![
        Box::new(Rect { w: 2, h: 6 }),
        Box::new(Square { s: 4 }),
    ];
    let mut dyn_sum = 0;
    for b in &boxes {
        dyn_sum += b.area();
    }
    println!(
        "{}:{}:{}:{}:{}:{}",
        total_area(&r),
        r > r2,
        sq.produce(),
        show_dyn(&r),
        show_dyn(&sq),
        dyn_sum
    );
}
"#;
    let (stdout, _) = build_and_run("trait-dyn-ok", src);
    assert_eq!(stdout, "12:true:50:rect:12:sq:25:28\n");
    if let Some(expected) = run_with_rustc_oracle("trait-dyn-ok", src) {
        assert_eq!(stdout, expected);
    }
}

// ============================================================================
// TEST-RUST-DROP-RC-01: Reverse Drop RAII, Box, Rc, RefCell, Option/Result/?, Closures
// ============================================================================
#[test]
fn test_rust_drop_rc_01_raii_reverse_drop_box_rc_refcell_and_option_result_try() {
    // 1. Reverse Drop order across block exit, early `?`, move-skip, Rc strong_count, RefCell borrow/release, closures
    let src = r#"
use std::cell::RefCell;
use std::rc::Rc;

struct Guard {
    tag: &'static str,
}

impl Drop for Guard {
    fn drop(&mut self) {
        println!("drop:{}", self.tag);
    }
}

fn fallible(fail: bool) -> Result<i32, &'static str> {
    let _g1 = Guard { tag: "f1" };
    let _g2 = Guard { tag: "f2" };
    if fail {
        return Err("bad");
    }
    Ok(7)
}

fn caller() -> Result<i32, &'static str> {
    let _outer = Guard { tag: "outer" };
    let v = fallible(true)?;
    Ok(v + 1)
}

fn main() {
    {
        let a = Guard { tag: "a" };
        let _b = Guard { tag: "b" };
        let _moved_a = a;
    }
    let res = caller();
    println!("res_err={}", res.is_err());

    let shared = Rc::new(RefCell::new(10));
    let c1 = Rc::clone(&shared);
    println!("rc={}", Rc::strong_count(&shared));
    {
        let mut m = c1.borrow_mut();
        *m += 32;
    }
    let val = *shared.borrow();
    drop(c1);
    println!("val={} rc_after={}", val, Rc::strong_count(&shared));

    let offset = 5;
    let add = move |x: i32| x + offset;
    println!("closure={}", add(37));
}
"#;
    let (stdout, _) = build_and_run("drop-rc-ok", src);
    if let Some(expected) = run_with_rustc_oracle("drop-rc-ok", src) {
        assert_eq!(stdout, expected);
    } else {
        assert!(stdout.contains("drop:f2\ndrop:f1\ndrop:outer\nres_err=true\n"));
        assert!(stdout.contains("rc=2\nval=42 rc_after=1\nclosure=42\n"));
    }

    // 2. Runtime RefCell overlapping borrow() + borrow_mut() -> E-VM-REFCELL-BORROW (zero Rust panic!)
    let (_p, input_rc_conflict) = TempProject::single_file(
        "refcell-conflict",
        r#"
use std::cell::RefCell;
use std::rc::Rc;

fn main() {
    let cell = Rc::new(RefCell::new(10));
    let r = cell.borrow();
    let mut w = cell.borrow_mut();
    *w = *r + 1;
    println!("{}", *w);
}
"#,
    );
    let built = Session::new()
        .build(&input_rc_conflict)
        .expect("RefCell conflict is statically valid");
    let err = built
        .program
        .execute_entry(RunLimitsV2::default())
        .unwrap_err();
    assert_eq!(
        err.code, "E-VM-REFCELL-BORROW",
        "expected deterministic E-VM-REFCELL-BORROW, got: {err:#?}"
    );
    assert!(
        err.primary.is_some(),
        "runtime RefCell fault must carry SourceSpan"
    );

    // 3. Incompatible `?` return type -> E-RUST-TRY-TYPE
    let (_p_try, input_try) = TempProject::single_file(
        "try-type-err",
        r#"
fn bad() -> i32 {
    let x: Option<i32> = Some(1);
    let v = x?;
    v
}

fn main() {
    println!("{}", bad());
}
"#,
    );
    let out_try = Session::new().check(&input_try);
    assert!(!out_try.ok);
    assert!(
        out_try
            .diagnostics
            .iter()
            .any(|d| d.code == "E-RUST-TRY-TYPE"),
        "expected E-RUST-TRY-TYPE, got: {:#?}",
        out_try.diagnostics
    );
}

// ============================================================================
// TEST-RUST-MACRO-01: macro_rules! Repetitions, Depth Limit & Span Provenance
// ============================================================================
#[test]
fn test_rust_macro_01_declarative_macro_rules_repetitions_depth_and_provenance() {
    // 1. Positive macro_rules! with repetitions, expr/ident/ty/pat/block/literal & built-in macros
    let src = r#"
macro_rules! sum_all {
    () => { 0 };
    ($x:expr) => { $x };
    ($($x:expr),+ $(,)?) => {{
        let mut acc = 0;
        $( acc += $x; )+
        acc
    }};
}

macro_rules! make_adder {
    ($name:ident, $ty:ty, $delta:literal) => {
        fn $name(v: $ty) -> $ty {
            v + $delta
        }
    };
}

make_adder!(add_ten, i32, 10);

fn main() {
    let s = sum_all!(1, 2, 3, 4, 5);
    assert_eq!(s, 15);
    assert_ne!(s, 0);
    assert!(matches!(Some(s), Some(15)));
    let msg = format!("sum={} plus10={}", s, add_ten(s));
    println!("{}", msg);
}
"#;
    let (stdout, _) = build_and_run("macro-ok", src);
    assert_eq!(stdout, "sum=15 plus10=25\n");
    if let Some(expected) = run_with_rustc_oracle("macro-ok", src) {
        assert_eq!(stdout, expected);
    }

    // 2. Macro recursion depth > 64 -> E-RUST-MACRO-DEPTH
    let (_p_depth, input_depth) = TempProject::single_file(
        "macro-depth",
        r#"
macro_rules! loop_mac {
    ($x:expr) => { loop_mac!($x) };
}

fn main() {
    let _ = loop_mac!(1);
}
"#,
    );
    let out_depth = Session::new().check(&input_depth);
    assert!(!out_depth.ok);
    assert!(
        out_depth
            .diagnostics
            .iter()
            .any(|d| d.code == "E-RUST-MACRO-DEPTH"),
        "expected E-RUST-MACRO-DEPTH, got: {:#?}",
        out_depth.diagnostics
    );

    // 3. Macro expansion failure -> E-RUST-MACRO-EXPAND with call-site primary & def related
    let (_p_exp, input_exp) = TempProject::single_file(
        "macro-expand-err",
        r#"
macro_rules! only_two {
    ($a:expr, $b:expr) => { $a + $b };
}

fn main() {
    let _x = only_two!(1);
}
"#,
    );
    let out_exp = Session::new().check(&input_exp);
    assert!(!out_exp.ok);
    let me = out_exp
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-MACRO-EXPAND")
        .unwrap_or_else(|| {
            panic!(
                "expected E-RUST-MACRO-EXPAND, got: {:#?}",
                out_exp.diagnostics
            )
        });
    assert!(me.primary.is_some());
    assert!(
        !me.related.is_empty(),
        "expected macro definition related span"
    );

    // 4. Type error INSIDE macro expansion preserves both call-site primary AND macro-def related span
    let (_p_prov, input_prov) = TempProject::single_file(
        "macro-provenance",
        r#"
macro_rules! bad_add {
    ($a:expr, $b:expr) => { $a + $b };
}

fn main() {
    let _x: i32 = bad_add!(1_i32, true);
}
"#,
    );
    let out_prov = Session::new().check(&input_prov);
    assert!(!out_prov.ok);
    let te = out_prov
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-TYPE")
        .unwrap_or_else(|| panic!("expected E-RUST-TYPE, got: {:#?}", out_prov.diagnostics));
    assert!(
        te.related
            .iter()
            .any(|r| r.kind.as_deref() == Some("macro_expansion") || r.label.contains("macro")),
        "expected macro expansion related provenance on type error: {te:#?}"
    );
}

// ============================================================================
// TEST-RUST-STD-ITER-01: Vec, String, &str, BTreeMap, HashMap & Iterator Chains
// ============================================================================
#[test]
fn test_rust_std_iter_01_vec_string_btreemap_hashmap_and_iterator_adapters() {
    let src = r#"
use std::collections::{BTreeMap, HashMap};

fn main() {
    let mut v = vec![5, 2, 8, 1, 9, 3];
    v.sort();
    v.reverse();
    let top3_sum: i32 = v.iter().take(3).map(|x| *x * 2).sum();
    let evens: Vec<i32> = v.iter().copied().filter(|x| *x % 2 == 0).collect();
    let folded = evens.iter().enumerate().fold(0, |acc, (i, x)| acc + (i as i32) * 10 + *x);
    let has_eight = v.iter().any(|x| *x == 8);
    let all_pos = v.iter().all(|x| *x > 0);
    let found = v.iter().copied().find(|x| *x < 4).unwrap_or(-1);
    let count_gt2 = v.iter().skip(1).filter(|x| **x > 2).count();

    let a = vec![1, 2, 3];
    let b = vec![10, 20, 30];
    let dot: i32 = a.iter().zip(b.iter()).map(|(x, y)| *x * *y).sum();

    let s = String::from("  alpha,beta,gamma  ");
    let parts: Vec<&str> = s.trim().split(",").collect();
    let replaced = parts[1].replace("ta", "TA");
    let parsed: i32 = "42".parse().unwrap();

    let mut bm = BTreeMap::new();
    bm.insert("c", 3);
    bm.insert("a", 1);
    bm.insert("b", 2);
    *bm.entry("a").or_insert(0) += 10;
    let mut keys = String::new();
    for (k, val) in bm.iter() {
        if !keys.is_empty() {
            keys.push(',');
        }
        keys.push_str(&format!("{}={}", k, val));
    }

    let mut hm = HashMap::new();
    hm.insert(String::from("k1"), 100);
    hm.insert(String::from("k2"), 200);
    let hm_sum = *hm.get(&String::from("k1")).unwrap() + *hm.get(&String::from("k2")).unwrap();

    println!(
        "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        top3_sum, folded, has_eight, all_pos, found, count_gt2, dot, replaced, parsed, keys, hm_sum
    );
}
"#;
    let (stdout, _) = build_and_run("std-iter-ok", src);
    assert_eq!(stdout, "44:20:true:true:3:3:140:beTA:42:a=11,b=2,c=3:300\n");
    if let Some(expected) = run_with_rustc_oracle("std-iter-ok", src) {
        assert_eq!(stdout, expected);
    }
}

// ============================================================================
// TEST-RUST-MOD-VIS-01: Cargo.toml Multi-Module, Visibility, Graph & External Crate
// ============================================================================
#[test]
fn test_rust_mod_vis_01_cargo_toml_modules_visibility_graph_and_external_crate() {
    // 1. Multi-file Cargo.toml project with src/lib.rs, src/ops.rs, src/main.rs, inline mod
    let p = TempProject::new("cargo-multi-mod");
    p.write(
        "Cargo.toml",
        r#"[package]
name = "demo_calc"
version = "0.1.0"
edition = "2024"
"#,
    );
    p.write(
        "src/ops.rs",
        r#"
fn secret(x: i32) -> i32 {
    x + 1
}

pub(crate) fn crate_helper(x: i32) -> i32 {
    secret(x) * 2
}

pub fn compute(x: i32) -> i32 {
    crate_helper(x)
}
"#,
    );
    p.write(
        "src/lib.rs",
        r#"
pub mod ops;

pub mod inner {
    pub fn triple(x: i32) -> i32 {
        x * 3
    }
}
"#,
    );
    p.write(
        "src/main.rs",
        r#"
use demo_calc::ops::compute;
use demo_calc::inner::triple as times3;

fn main() {
    println!("{}", times3(compute(6)));
}
"#,
    );

    let input = ProjectInput::from_auto_root(p.0.clone()).expect("discover Cargo.toml");
    let session = Session::new();
    let built = session
        .build(&input)
        .unwrap_or_else(|e| panic!("multi-mod build failed: {:#?}", e.diagnostics));
    let out = built
        .program
        .execute_entry(RunLimitsV2::default())
        .expect("run ok");
    let utiny_compiler::RunOutput::V2(res) = out else {
        panic!("expected v2");
    };
    assert_eq!(String::from_utf8(res.stdout).unwrap(), "42\n");

    // Verify `utiny graph` emits module/file/stdlib edges
    let graph_out = run_cli(&p.0, &["graph", "--root", ".", "--format", "json"]);
    assert_eq!(
        graph_out.status.code(),
        Some(0),
        "graph stderr: {}",
        String::from_utf8_lossy(&graph_out.stderr)
    );
    let gv: Value = serde_json::from_slice(&graph_out.stdout).expect("valid graph JSON");
    assert_eq!(gv["language_profile"], RUST2024_PROFILE);
    assert!(!gv["edges"].as_array().unwrap().is_empty());

    // 2. Private item & private struct field visibility violation -> E-RUST-VISIBILITY
    let (_pv, input_vis) = TempProject::single_file(
        "vis-err",
        r#"
mod hidden {
    fn private_fn() -> i32 { 1 }
    pub struct Boxed {
        secret: i32,
    }
    impl Boxed {
        pub fn new(v: i32) -> Self { Self { secret: v } }
    }
}

fn main() {
    let a = hidden::private_fn();
    let b = hidden::Boxed::new(2);
    println!("{} {}", a, b.secret);
}
"#,
    );
    let out_vis = Session::new().check(&input_vis);
    assert!(!out_vis.ok);
    let vis_errs: Vec<_> = out_vis
        .diagnostics
        .iter()
        .filter(|d| d.code == "E-RUST-VISIBILITY")
        .collect();
    assert!(
        vis_errs.len() >= 2,
        "expected E-RUST-VISIBILITY for private fn and private field, got: {:#?}",
        out_vis.diagnostics
    );

    // 3. Unbundled external crates.io reference -> E-RUST-EXTERNAL-CRATE-UNSUPPORTED
    let (_pe, input_ext) = TempProject::single_file(
        "ext-crate-err",
        r#"
use serde::Deserialize;

fn main() {
    println!("offline");
}
"#,
    );
    let out_ext = Session::new().check(&input_ext);
    assert!(!out_ext.ok);
    assert!(
        out_ext
            .diagnostics
            .iter()
            .any(|d| d.code == "E-RUST-EXTERNAL-CRATE-UNSUPPORTED"),
        "expected E-RUST-EXTERNAL-CRATE-UNSUPPORTED, got: {:#?}",
        out_ext.diagnostics
    );
}

// ============================================================================
// TEST-RUST-DIAG-01: Warnings, --deny-warnings, --explain 100%, Unsupported Boundary
// ============================================================================
#[test]
fn test_rust_warnings_explain_and_recognized_unsupported() {
    // 1. All 6 warnings + --deny-warnings
    let p = TempProject::new("rust-warnings");
    p.write(
        "src/main.rs",
        r#"
use std::collections::BTreeMap;

fn never_called() -> i32 {
    1
}

fn demo(x: i32) -> i32 {
    let unused_local = 10;
    let _ok_unused = 20;
    let mut not_mutated = x;
    let r = match not_mutated {
        0 => 1,
        _ => 2,
        3 => 4,
    };
    return r;
    let dead = 99;
    dead
}

fn main() {
    println!("{}", demo(5));
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"rust2024/0.1","target":"utiny-vm64-v2","files":["src/main.rs"]}"#,
    );
    let input = ProjectInput::from_manifest_file(p.path("project.json")).unwrap();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "warnings alone must pass without --deny-warnings: {:#?}",
        out.diagnostics
    );
    for expected_w in [
        "W-RUST-UNUSED-VAR",
        "W-RUST-UNUSED-MUT",
        "W-RUST-DEAD-CODE",
        "W-RUST-UNREACHABLE",
        "W-RUST-UNREACHABLE-PATTERN",
        "W-RUST-UNUSED-IMPORT",
    ] {
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == expected_w && d.is_warning()),
            "missing expected warning {expected_w} in: {:#?}",
            out.diagnostics
        );
    }

    // With --deny-warnings, build must fail and must NOT publish .utir
    let art = p.path("blocked.utir");
    let deny_out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--deny-warnings",
            "--out",
            art.to_str().unwrap(),
        ],
    );
    assert_eq!(deny_out.status.code(), Some(1));
    assert!(
        !art.exists(),
        "--deny-warnings must block .utir publication"
    );

    // 2. Bind typo, missing return, const div zero, const array bounds
    let (_ps, input_static) = TempProject::single_file(
        "rust-static-errs",
        r#"
fn missing_ret(c: bool) -> i32 {
    if c {
        return 1;
    }
}

fn main() {
    let count = 10;
    let _a = cont;
    let _b = 10 / 0;
    let arr = [1, 2, 3];
    let _c = arr[5];
    println!("{} {}", count, missing_ret(true));
}
"#,
    );
    let out_static = Session::new().check(&input_static);
    assert!(!out_static.ok);
    for code in [
        "E-RUST-BIND",
        "E-RUST-MISSING-RETURN",
        "E-RUST-CONST-DIV-ZERO",
        "E-RUST-CONST-BOUNDS",
    ] {
        assert!(
            out_static.diagnostics.iter().any(|d| d.code == code),
            "missing {code} in {:#?}",
            out_static.diagnostics
        );
    }
    let bind = out_static
        .diagnostics
        .iter()
        .find(|d| d.code == "E-RUST-BIND")
        .unwrap();
    assert!(
        bind.help.iter().any(|h| h.contains("count")),
        "expected Levenshtein suggestion `count`: {:#?}",
        bind.help
    );

    // 3. recognized_unsupported boundaries -> E-RUST-UNSUPPORTED
    for (tag, bad_src) in [
        (
            "unsafe-block",
            "fn main() { unsafe { let x = 1; println!(\"{}\", x); } }",
        ),
        ("async-fn", "async fn work() -> i32 { 1 }\nfn main() {}"),
        ("std-thread", "use std::thread;\nfn main() {}"),
        ("std-fs", "use std::fs;\nfn main() {}"),
        (
            "hrtb",
            "fn apply<F: for<'a> Fn(&'a i32)>(_f: F) {}\nfn main() {}",
        ),
        (
            "proc-macro",
            "#[proc_macro]\npub fn my_mac() {}\nfn main() {}",
        ),
    ] {
        let (_pu, inp) = TempProject::single_file(tag, bad_src);
        let res = Session::new().check(&inp);
        assert!(!res.ok, "{tag} must be rejected");
        let unsup = res
            .diagnostics
            .iter()
            .find(|d| d.code == "E-RUST-UNSUPPORTED")
            .unwrap_or_else(|| {
                panic!(
                    "{tag}: expected E-RUST-UNSUPPORTED, got {:#?}",
                    res.diagnostics
                )
            });
        assert_eq!(unsup.category, "unsupported_feature", "{tag}");
    }

    // 4. 100% --explain coverage for all 26 E-RUST-* / W-RUST-* codes
    let session = Session::new();
    for code in ALL_RUST_DIAG_CODES {
        let rule = session
            .explain(code, Some(RUST2024_PROFILE))
            .unwrap_or_else(|| panic!("missing explain_rules() entry for {code}"));
        assert!(!rule.summary.trim().is_empty(), "empty summary for {code}");
        assert!(!rule.rule.trim().is_empty(), "empty rule for {code}");
        assert!(!rule.examples.is_empty(), "missing examples for {code}");
        assert!(
            !rule.examples[0].bad.trim().is_empty(),
            "empty bad example for {code}"
        );
        assert!(
            !rule.examples[0].good.trim().is_empty(),
            "empty good example for {code}"
        );
        assert!(
            rule.examples[0].note.is_some(),
            "missing example note for {code}"
        );
    }
}

// ============================================================================
// TEST-RUST-PARITY-01: Parallel Jobs (1/2/4/8) & Incremental Parity + Adversarial Fuzz
// ============================================================================
#[test]
fn test_rust_parity_01_parallel_jobs_incremental_and_adversarial_fuzz() {
    let p = TempProject::new("rust-parity");
    p.write(
        "Cargo.toml",
        "[package]\nname = \"parity_app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    p.write(
        "src/math.rs",
        r#"
pub fn fib(n: i32) -> i32 {
    if n <= 1 {
        return n;
    }
    fib(n - 1) + fib(n - 2)
}
"#,
    );
    p.write("src/lib.rs", "pub mod math;\n");
    p.write(
        "src/main.rs",
        r#"
use parity_app::math::fib;

fn main() {
    println!("fib10={}", fib(10));
}
"#,
    );

    let cache_dir = p.path(".utiny-cache");
    let mut base_digest: Option<String> = None;
    let mut base_stdout: Option<Vec<u8>> = None;

    for jobs in [1, 2, 4, 8] {
        let art = p.path(&format!("app_j{jobs}.utir"));
        let b = run_cli(
            &p.0,
            &[
                "build",
                "--root",
                ".",
                "--full",
                "--jobs",
                &jobs.to_string(),
                "--out",
                art.to_str().unwrap(),
            ],
        );
        assert_eq!(
            b.status.code(),
            Some(0),
            "build --jobs {jobs} failed: {}",
            String::from_utf8_lossy(&b.stderr)
        );
        let bytes = fs::read(&art).expect("read artifact");
        let digest = utiny_core::source::digest_bytes(&bytes);
        let r = run_cli(&p.0, &["run", "--artifact", art.to_str().unwrap()]);
        assert_eq!(r.status.code(), Some(0));
        if let Some(ref d0) = base_digest {
            assert_eq!(&digest, d0, "artifact mismatch at --jobs {jobs}");
            assert_eq!(&r.stdout, base_stdout.as_ref().unwrap());
        } else {
            base_digest = Some(digest);
            base_stdout = Some(r.stdout);
        }
    }

    // Warm incremental parity
    let input = ProjectInput::from_auto_root(p.0.clone()).unwrap();
    let cold_session = Session::with_cache_dir(cache_dir.clone())
        .with_cache_mode(CacheMode::Default)
        .with_jobs(4);
    let art_cold = p.path("cold.utir");
    let cold_res = cold_session
        .build_project_artifact(&input, &art_cold)
        .expect("cold build");

    let warm_session = Session::with_cache_dir(cache_dir)
        .with_cache_mode(CacheMode::Default)
        .with_jobs(4);
    let art_warm = p.path("warm.utir");
    let warm_res = warm_session
        .build_project_artifact(&input, &art_warm)
        .expect("warm build");
    assert_eq!(cold_res.identity.artifact_digest, base_digest.unwrap());
    assert_eq!(
        cold_res.identity.artifact_digest,
        warm_res.identity.artifact_digest
    );

    // Adversarial malformed inputs must NEVER panic!
    let malformed = [
        "",
        "fn main(",
        "fn main() { let x = ; match { => } }",
        "struct S { a: , b: [i32; } enum E { A( ",
        "macro_rules! m { ($($($($x:tt)*)*)*) => {} } fn main() { m!( } }",
        "fn main() { \"unterminated string",
        "fn main() { /* nested /* unclosed comment",
        "fn main() { '",
        "fn main() { ((((((((((((((((((((((((((((((((1)))))))))))))))))))))))))))))))) }",
        "impl Trait for { fn f(&mut self -> { 1 + * / % } }",
        "use a::{b::{c::{",
        "fn f<'a, 'b: >(x: &'a ) -> &' { & }",
    ];
    for (i, bad) in malformed.iter().enumerate() {
        let (_pf, inp) = TempProject::single_file(&format!("fuzz-{i}"), bad);
        let _ = Session::new().check(&inp);
    }
}

// ============================================================================
// TEST-RUST-REAL-GITHUB-01: Real-World Safe Rust Idioms (Algorithms / TinyJSON / Demangle)
// ============================================================================
#[test]
fn test_rust_real_github_01_real_world_idioms_smoke() {
    let src = r#"
use std::collections::HashMap;

// 1. Generic sorting + binary search (TheAlgorithms/Rust idiom)
fn quicksort<T: Ord>(arr: &mut [T]) {
    if arr.len() <= 1 {
        return;
    }
    let pivot = partition(arr);
    quicksort(&mut arr[0..pivot]);
    quicksort(&mut arr[pivot + 1..]);
}

fn partition<T: Ord>(arr: &mut [T]) -> usize {
    let len = arr.len();
    let pivot_index = len - 1;
    let mut i = 0;
    for j in 0..pivot_index {
        if arr[j] <= arr[pivot_index] {
            arr.swap(i, j);
            i += 1;
        }
    }
    arr.swap(i, pivot_index);
    i
}

// 2. Algebraic JSON AST & Result/? parsing (tinyjson idiom)
#[derive(Debug, Clone, PartialEq)]
enum JsonVal {
    Null,
    Bool(bool),
    Num(i64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(HashMap<String, JsonVal>),
}

fn parse_simple_num(s: &str) -> Result<JsonVal, String> {
    let n: i64 = s.parse().map_err(|_| String::from("bad int"))?;
    Ok(JsonVal::Num(n))
}

// 3. Legacy Rust symbol demangling (rustc-demangle idiom)
fn demangle_legacy(s: &str) -> Result<String, ()> {
    if !s.starts_with("_ZN") {
        return Err(());
    }
    let mut rest = &s[3..];
    let mut out = String::new();
    let mut first = true;
    while !rest.is_empty() && !rest.starts_with("E") {
        let mut num_len = 0;
        for b in rest.bytes() {
            if b >= b'0' && b <= b'9' {
                num_len += 1;
            } else {
                break;
            }
        }
        if num_len == 0 {
            return Err(());
        }
        let seg_len: usize = rest[..num_len].parse().map_err(|_| ())?;
        rest = &rest[num_len..];
        if rest.len() < seg_len {
            return Err(());
        }
        let seg = &rest[..seg_len];
        rest = &rest[seg_len..];
        if !first {
            out.push_str("::");
        }
        first = false;
        out.push_str(seg);
    }
    Ok(out)
}

fn main() {
    let mut nums = vec![9, 1, 5, 3, 7, 2];
    quicksort(&mut nums);
    let mut map = HashMap::new();
    map.insert(String::from("ans"), parse_simple_num("42").unwrap());
    let obj = JsonVal::Obj(map);
    let ans = match &obj {
        JsonVal::Obj(m) => match m.get(&String::from("ans")) {
            Some(JsonVal::Num(n)) => *n,
            _ => -1,
        },
        _ => -2,
    };
    let dem = demangle_legacy("_ZN3foo3barE").unwrap();
    println!("{:?}:{}:{}", nums, ans, dem);
}
"#;
    let (stdout, _) = build_and_run("real-github-idioms", src);
    assert_eq!(stdout, "[1, 2, 3, 5, 7, 9]:42:foo::bar\n");
    if let Some(expected) = run_with_rustc_oracle("real-github-idioms", src) {
        assert_eq!(stdout, expected);
    }
}

// ============================================================================
// TEST-RUST-OPTION-COMBINE-01: `Option::map` / `Option::and_then` with a
// `Some` receiver (the payload goes to the closure, and `map` wraps the
// closure result as `Some`).
// ============================================================================
#[test]
fn test_rust_option_combine_01a_map_and_then_some_arm() {
    let src = r#"
fn main() {
    let some: Option<i32> = Some(1);
    let none: Option<i32> = None;
    let a = some.map(|v| v + 1);
    let b = none.map(|v| v + 1);
    println!("map {} {}", a.unwrap(), b.is_none());
    let c = some.and_then(|v| Some(v * 10));
    let d = none.and_then(|v| Some(v * 10));
    println!("and_then {} {}", c.unwrap(), d.is_none());
}
"#;
    let (stdout, _) = build_and_run("option-combine-some-arm", src);
    assert_eq!(stdout, "map 2 true\nand_then 10 true\n");
    if let Some(expected) = run_with_rustc_oracle("option-combine-some-arm", src) {
        assert_eq!(stdout, expected);
    }
}

#[test]
fn test_rust_option_combine_01b_capturing_and_unit_closures() {
    let src = r#"
fn main() {
    let name: Option<String> = Some(String::from("hello"));
    let bump = 3;
    let n = name.map(|s| s.len() + bump);
    println!("{}", n.unwrap());
    let some: Option<i32> = Some(1);
    let none: Option<i32> = None;
    let short = some.and_then(|v| if v > 5 { Some(v) } else { none });
    let kept = none.and_then(|v| Some(v));
    println!("{} {}", short.is_none(), kept.is_none());
    let noted = some.map(|v| { let _ = v; });
    println!("{}", noted.is_some());
}
"#;
    let (stdout, _) = build_and_run("option-combine-closures", src);
    assert_eq!(stdout, "8\ntrue true\ntrue\n");
    if let Some(expected) = run_with_rustc_oracle("option-combine-closures", src) {
        assert_eq!(stdout, expected);
    }
}

// ============================================================================
// TEST-RUST-OPTION-COMBINE-02: the other `Option` combinators keep their
// behaviour (`unwrap_or_else`, `ok_or`, `as_ref`).
// ============================================================================
#[test]
fn test_rust_option_combine_02_other_combinators() {
    let src = r#"
fn main() {
    let some: Option<i32> = Some(3);
    let none: Option<i32> = None;
    let k = 5;
    println!("{} {}", none.unwrap_or_else(|| k + 2), some.unwrap_or_else(|| k + 2));
    let f = some.ok_or("boom");
    let g = none.ok_or("boom");
    match f {
        Ok(v) => println!("ok {}", v),
        Err(s) => println!("err {}", s),
    }
    match g {
        Ok(v) => println!("ok {}", v),
        Err(s) => println!("err {}", s),
    }
    let r = some.as_ref();
    let s = none.as_ref();
    println!("{} {}", *r.unwrap(), s.is_none());
}
"#;
    let (stdout, _) = build_and_run("option-combine-other", src);
    assert_eq!(stdout, "7 3\nok 3\nerr boom\n3 true\n");
    if let Some(expected) = run_with_rustc_oracle("option-combine-other", src) {
        assert_eq!(stdout, expected);
    }
}

// ============================================================================
// TEST-RUST-RESULT-MAP-01: `Result::map` wraps the closure result as `Ok`;
// `and_then` and `map_err` keep their behaviour.
// ============================================================================
#[test]
fn test_rust_result_map_01_wrap_and_regression() {
    let src = r#"
fn main() {
    let ok: Result<i32, &str> = Ok(1);
    let err: Result<i32, &str> = Err("e");
    let a = ok.map(|v| v + 1);
    let b = err.map(|v| v + 1);
    println!("map {} {}", a.unwrap(), b.is_err());
    let c = ok.map(|v| { let _ = v; });
    println!("unit {}", c.is_ok());
    let d = ok.and_then(|v| Ok(v * 10));
    let e = err.and_then(|v| Ok(v * 10));
    println!("and_then {} {}", d.unwrap(), e.is_err());
    let f = ok.map_err(|s| s.len());
    let g = err.map_err(|s| s.len());
    println!("map_err {} {}", f.is_ok(), g.is_err());
}
"#;
    let (stdout, _) = build_and_run("result-map-wrap", src);
    assert_eq!(
        stdout,
        "map 2 true\nunit true\nand_then 10 true\nmap_err true true\n"
    );
    if let Some(expected) = run_with_rustc_oracle("result-map-wrap", src) {
        assert_eq!(stdout, expected);
    }
}

// ============================================================================
// TEST-RUST-PRELUDE-REACH-01: the Rust 2024 prelude is injected into sema so
// std method resolution works, but only functions the program actually calls
// may reach IR. A minimal scalar `main` must therefore produce an IR whose
// every function lowers to verified SSA LIR (P2.2-a of
// docs/acceptance/evidence/phase2-lowering-matrix.md).
// ============================================================================
#[test]
fn test_rust_prelude_reach_01_minimal_program_lowers_all_emitted_ir() {
    let src = r#"
fn main() {
    let a: i32 = 1;
    let b: i32 = 2;
    let c: i32 = a + b;
    let _ = c;
}
"#;
    let (_p, input) = TempProject::single_file("prelude-reachability", src);
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("build failed: {:#?}", e.diagnostics));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!(
            "rust2024/0.1 must emit IR v2, got {}",
            outcome.artifact_format
        ),
    };
    let llvm = utiny_backend::registry::BackendRegistry::builtin()
        .get("llvm-ir")
        .expect("llvm-ir backend must be registered");
    let emitted = llvm
        .compile_program_ir(
            verified,
            utiny_backend::spi::EmitKind::LlvmIr,
            &utiny_backend::spi::CodegenOptions::default(),
        )
        .unwrap_or_else(|e| panic!("every emitted IR function must lower to LLVM IR: {e:?}"));
    let names: Vec<&str> = verified
        .program()
        .functions
        .iter()
        .map(|f| f.name.as_str())
        .collect();
    assert!(
        names.iter().all(|n| !n.starts_with("__rust_prelude__::")),
        "unreferenced prelude functions must not be emitted into IR: {names:?}"
    );
    assert!(names.contains(&"main"), "IR must contain main: {names:?}");
    assert!(
        emitted.text.contains("define ") && emitted.text.contains("@main("),
        "LLVM IR must define main:\n{}",
        emitted.text
    );
}
