use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::{
    CompileObjectOpts, EmitOpts, HostToolchain, LinkOpts, LlvmSsaEmitter, NativeEmitter,
    ProcessToolchainPort, ToolchainConfig,
};
use utiny_ir::ssa::{CallingConv, Inst, Linkage, SsaModuleBuilder, SsaTypeTable, Term, verify_ssa};

const HOST_TRIPLE: &str = "x86_64-unknown-linux-gnu";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-cg-test-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let p = self.path(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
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

fn plugin_so_path() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let release = manifest.join("target/release/librustc_codegen_utiny.so");
    if release.is_file() {
        return release;
    }
    let debug = manifest.join("target/debug/librustc_codegen_utiny.so");
    assert!(
        debug.is_file(),
        "expected plugin dylib at {} (build the library first)",
        debug.display()
    );
    debug
}

fn run_rustc_stock(src: &Path, out: &Path, extra_args: &[&str]) -> Output {
    Command::new("rustc")
        .args(["+nightly", "--edition=2024", "-C", "panic=abort"])
        .args(extra_args)
        .arg(src)
        .arg("-o")
        .arg(out)
        .output()
        .expect("spawn stock rustc +nightly")
}

fn run_rustc_utiny(
    src: &Path,
    out: &Path,
    extra_args: &[&str],
    dump_ir_dir: Option<&Path>,
) -> Output {
    let so = plugin_so_path();
    let mut cmd = Command::new("rustc");
    cmd.args(["+nightly", "--edition=2024", "-C", "panic=abort"])
        .arg(format!("-Zcodegen-backend={}", so.display()))
        .args(extra_args)
        .arg(src)
        .arg("-o")
        .arg(out);
    if let Some(dir) = dump_ir_dir {
        cmd.env("UTINY_CG_DUMP_IR_DIR", dir);
    }
    cmd.output()
        .expect("spawn rustc +nightly with utiny backend")
}

#[test]
fn test_cg_stage1_nostd_arithmetic_adt_generics_dyn_trait() {
    let tmp = TempDir::new("stage1-nostd");
    let src = tmp.write(
        "stage1.rs",
        r#"#![no_std]
#![no_main]

use core::num::NonZeroU32;
use core::panic::PanicInfo;

unsafe extern "C" {
    fn putchar(c: i32) -> i32;
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_eh_personality() {}

fn emit_byte(b: u8) {
    unsafe {
        putchar(b as i32);
    }
}

fn emit_u64(mut v: u64) {
    if v == 0 {
        emit_byte(b'0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = 0usize;
    while v > 0 {
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        i += 1;
    }
    while i > 0 {
        i -= 1;
        emit_byte(buf[i]);
    }
}

fn emit_i64(v: i64) {
    if v < 0 {
        emit_byte(b'-');
        emit_u64(v.wrapping_neg() as u64);
    } else {
        emit_u64(v as u64);
    }
}

fn emit_str(s: &str) {
    for &b in s.as_bytes() {
        emit_byte(b);
    }
}

fn emit_kv(k: &str, v: i64) {
    emit_str(k);
    emit_byte(b'=');
    emit_i64(v);
    emit_byte(b'\n');
}

fn fib(n: u32) -> u64 {
    if n <= 1 {
        n as u64
    } else {
        fib(n - 1) + fib(n - 2)
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
struct Pair {
    a: i32,
    b: i64,
}

#[repr(packed)]
struct PackedRec {
    tag: u8,
    val: u64,
}

struct Marker;

enum Expr {
    Lit(i64),
    Add(i64, i64),
    Neg(i64),
}

fn eval(e: Expr) -> i64 {
    match e {
        Expr::Lit(x) => x,
        Expr::Add(a, b) => a + b,
        Expr::Neg(x) => -x,
    }
}

fn niche_check(opt_nz: Option<NonZeroU32>, opt_ref: Option<&i32>, res: Result<u64, u8>) -> i64 {
    let a = match opt_nz {
        Some(v) => v.get() as i64,
        None => -1,
    };
    let b = match opt_ref {
        Some(r) => *r as i64,
        None => -2,
    };
    let c = match res {
        Ok(x) => x as i64,
        Err(e) => -(e as i64),
    };
    a * 100 + b * 10 + c
}

fn pick<T: Copy>(flag: bool, a: T, b: T) -> T {
    if flag { a } else { b }
}

trait Scorer {
    fn score(&self, x: i64) -> i64;
}

struct Linear {
    m: i64,
    c: i64,
}

impl Scorer for Linear {
    fn score(&self, x: i64) -> i64 {
        self.m * x + self.c
    }
}

struct Quad(i64);

impl Scorer for Quad {
    fn score(&self, x: i64) -> i64 {
        self.0 * x * x
    }
}

fn run_scorer(s: &dyn Scorer, x: i64) -> i64 {
    s.score(x)
}

fn apply_fn<F: FnMut(i64) -> i64>(mut f: F, xs: &[i64]) -> i64 {
    let mut acc = 0;
    let mut i = 0;
    while i < xs.len() {
        acc += f(xs[i]);
        i += 1;
    }
    acc
}

struct StaticDesc {
    name: &'static str,
    seed: &'static i32,
    weights: &'static [i32],
}

static SEED_VAL: i32 = 17;
static WEIGHTS: [i32; 4] = [2, 3, 5, 7];
static DESC: StaticDesc = StaticDesc {
    name: "utiny",
    seed: &SEED_VAL,
    weights: &WEIGHTS,
};

#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    let arith = ((100i64 * 3 - 45) / 5) + ((-17i64) % 4) + ((0x55u64 << 2) ^ 0x33) as i64;
    emit_kv("arith", arith);
    emit_kv("fib10", fib(10) as i64);

    let p1 = Pair { a: 7, b: 19 };
    let p2 = Pair { a: -3, b: 42 };
    let chosen = pick(true, p1, p2);
    let _z = Marker;
    let pr = PackedRec { tag: 9, val: 0x0102_0304_0506_0708 };
    let pv = unsafe { core::ptr::addr_of!(pr.val).read_unaligned() };
    emit_kv("pair", chosen.a as i64 + chosen.b + pick(false, 1i64, 99i64));
    emit_kv("packed", pr.tag as i64 + (pv & 0xFFFF) as i64);

    emit_kv("adt", eval(Expr::Lit(5)) + eval(Expr::Add(10, 20)) + eval(Expr::Neg(7)));
    let nval = 33i32;
    let nz = NonZeroU32::new(4);
    emit_kv("niche1", niche_check(nz, Some(&nval), Ok(6)));
    emit_kv("niche2", niche_check(None, None, Err(9)));

    let lin = Linear { m: 3, c: 5 };
    let qd = Quad(2);
    emit_kv("dyn", run_scorer(&lin, 7) + run_scorer(&qd, 4));

    let mut bias = 10i64;
    let xs = [1i64, 2, 3, 4];
    let closed = apply_fn(
        |x| {
            bias += 1;
            x * bias
        },
        &xs[1..],
    );
    emit_kv("closure", closed + bias);

    let mut wsum = 0i64;
    let mut i = 0;
    while i < DESC.weights.len() {
        wsum += DESC.weights[i] as i64;
        i += 1;
    }
    emit_str("name=");
    emit_str(DESC.name);
    emit_byte(b'\n');
    emit_kv("static", (*DESC.seed as i64) * wsum);
    0
}
"#,
    );

    let stock_bin = tmp.path("stage1_stock");
    let utiny_bin = tmp.path("stage1_utiny");

    let stock_build = run_rustc_stock(&src, &stock_bin, &["-C", "link-arg=-lc"]);
    assert!(
        stock_build.status.success(),
        "stock rustc failed:\n{}",
        String::from_utf8_lossy(&stock_build.stderr)
    );
    let utiny_build = run_rustc_utiny(&src, &utiny_bin, &["-C", "link-arg=-lc"], None);
    assert!(
        utiny_build.status.success(),
        "utiny rustc backend failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&utiny_build.stdout),
        String::from_utf8_lossy(&utiny_build.stderr)
    );

    let stock_run = Command::new(&stock_bin).output().expect("run stock");
    let utiny_run = Command::new(&utiny_bin).output().expect("run utiny");
    assert_eq!(stock_run.status.code(), Some(0));
    assert_eq!(utiny_run.status.code(), Some(0));
    assert_eq!(
        utiny_run.stdout,
        stock_run.stdout,
        "BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&stock_run.stdout),
        String::from_utf8_lossy(&utiny_run.stdout)
    );
}

#[test]
fn test_cg_stage1_c_rust_llvm18_cross_lto() {
    let tmp = TempDir::new("stage1-cross-lto");
    let rust_src = tmp.write(
        "quad.rs",
        r#"#![no_std]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_quad(x: i32) -> i32 {
    x * 4 + 2
}
"#,
    );
    let ir_dir = tmp.path("rust_ir");
    fs::create_dir_all(&ir_dir).expect("create ir dir");
    let rust_obj = tmp.path("quad.o");
    let rust_build = run_rustc_utiny(
        &rust_src,
        &rust_obj,
        &["--crate-type=lib", "--emit=obj", "-C", "codegen-units=1"],
        Some(&ir_dir),
    );
    assert!(
        rust_build.status.success(),
        "utiny rustc cross-LTO compile failed:\n{}",
        String::from_utf8_lossy(&rust_build.stderr)
    );

    let mut rust_ll = String::new();
    for entry in fs::read_dir(&ir_dir).expect("read ir dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|s| s.to_str()) == Some("ll") {
            rust_ll = fs::read_to_string(&path).expect("read dumped ll");
            break;
        }
    }
    assert!(
        !rust_ll.is_empty() && rust_ll.contains("@rust_quad"),
        "expected dumped LLVM 18 IR containing @rust_quad, got:\n{rust_ll}"
    );

    // UTiny-C equivalent SsaModule<Verified>: extern int rust_quad(int); int main(void) { return rust_quad(10); }
    let mut mb = SsaModuleBuilder::new("c_caller", HOST_TRIPLE);
    let rust_quad_fn = mb.declare_function(
        "rust_quad",
        CallingConv::C,
        vec![SsaTypeTable::I32],
        SsaTypeTable::I32,
        false,
    );
    let mut fb = mb.begin_function(
        "main",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let entry = fb.new_block("entry");
    fb.set_entry(entry);
    let ten = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 10,
        },
    );
    let call_res = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::Call {
            callee: rust_quad_fn,
            args: vec![ten],
        },
    );
    fb.terminate(entry, Term::Ret(Some(call_res)));
    mb.finish_function(fb);

    let c_verified = verify_ssa(mb.finish()).expect("verify C caller SSA");
    let c_unit = LlvmSsaEmitter
        .emit(
            &c_verified,
            &EmitOpts {
                target_triple: Some(HOST_TRIPLE.to_owned()),
                ..EmitOpts::default()
            },
        )
        .expect("emit C caller LLVM 18 IR");

    let tc = HostToolchain::discover(
        ToolchainConfig {
            target_triple: Some(HOST_TRIPLE.to_owned()),
            ..ToolchainConfig::default()
        },
        Arc::new(ProcessToolchainPort),
    )
    .expect("discover LLVM 18 host toolchain");

    let opt_ir = tc
        .link_and_optimize_llvm_ir(&[&rust_ll, &c_unit.llvm_ir], 2)
        .expect("LLVM-18 cross-language LTO");

    let main_slice = opt_ir
        .split("define ")
        .find(|chunk| chunk.contains("@main("))
        .expect("optimized IR must contain @main");
    let main_body = main_slice.split('}').next().unwrap_or(main_slice);
    assert!(
        !main_body.contains("call i32 @rust_quad"),
        "expected @rust_quad call to be eliminated in @main:\n{main_body}"
    );
    assert!(
        main_body.contains("ret i32 42"),
        "expected @main to fold to `ret i32 42`:\n{main_body}"
    );

    let obj = tc
        .compile_ir_to_object(
            &opt_ir,
            &CompileObjectOpts {
                opt_level: 2,
                pic: true,
                ..CompileObjectOpts::default()
            },
        )
        .expect("compile LTO IR to object");
    let exe = tmp.path("cross_lto_exe");
    tc.link_executable(&[obj], &exe, &LinkOpts::default())
        .expect("link LTO executable");
    let run = Command::new(&exe).output().expect("exec LTO binary");
    assert_eq!(run.status.code(), Some(42));
}

#[test]
fn test_cg_stage2_std_vec_string_iter_fmt_differential() {
    let tmp = TempDir::new("stage2-std");
    let src = tmp.write(
        "stage2.rs",
        r##"use std::collections::BTreeMap;

trait Describe {
    fn describe(&self) -> String;
}

struct Item {
    id: u32,
    label: String,
}

impl Describe for Item {
    fn describe(&self) -> String {
        format!("#{}:{}", self.id, self.label)
    }
}

fn parse_positive(s: &str) -> Result<i64, String> {
    let n: i64 = s.parse().map_err(|_| format!("bad:{s}"))?;
    if n <= 0 {
        Err(format!("nonpos:{n}"))
    } else {
        Ok(n)
    }
}

fn main() {
    let nums: Vec<i64> = (1..=8).map(|x| x * x).filter(|x| x % 2 == 0).collect();
    let sum: i64 = nums.iter().copied().sum();
    println!("nums={nums:?} sum={sum}");

    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    for k in ["beta", "alpha", "gamma"] {
        let len = k.len() as i64;
        map.insert(k.to_owned(), len * 10);
    }
    for (k, v) in &map {
        println!("{k}={v}");
    }

    let opt: Option<&i64> = map.get("beta");
    println!("opt={:?} none={:?}", opt, map.get("missing"));
    println!("ok={:?} err={:?}", parse_positive("42"), parse_positive("xyz"));

    let item = Item {
        id: 7,
        label: String::from("utiny"),
    };
    let d: &dyn Describe = &item;
    println!("dyn={}", d.describe());
}
"##,
    );

    let stock_bin = tmp.path("stage2_stock");
    let utiny_bin = tmp.path("stage2_utiny");

    let stock_build = run_rustc_stock(&src, &stock_bin, &[]);
    assert!(
        stock_build.status.success(),
        "stock rustc failed:\n{}",
        String::from_utf8_lossy(&stock_build.stderr)
    );
    let utiny_build = run_rustc_utiny(&src, &utiny_bin, &[], None);
    assert!(
        utiny_build.status.success(),
        "utiny rustc backend failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&utiny_build.stdout),
        String::from_utf8_lossy(&utiny_build.stderr)
    );

    let stock_run = Command::new(&stock_bin).output().expect("run stock");
    let utiny_run = Command::new(&utiny_bin).output().expect("run utiny");
    assert_eq!(stock_run.status.code(), Some(0));
    assert_eq!(utiny_run.status.code(), Some(0));
    assert_eq!(
        utiny_run.stdout,
        stock_run.stdout,
        "BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&stock_run.stdout),
        String::from_utf8_lossy(&utiny_run.stdout)
    );
}
