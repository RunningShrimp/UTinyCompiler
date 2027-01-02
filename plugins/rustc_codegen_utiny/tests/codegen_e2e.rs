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
const NIGHTLY_TOOLCHAIN: &str = "+nightly-2026-12-28";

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
        .args([NIGHTLY_TOOLCHAIN, "--edition=2024", "-C", "panic=abort"])
        .args(extra_args)
        .arg(src)
        .arg("-o")
        .arg(out)
        .output()
        .expect("spawn stock rustc +nightly-2026-12-28")
}

fn run_rustc_utiny(
    src: &Path,
    out: &Path,
    extra_args: &[&str],
    dump_ir_dir: Option<&Path>,
) -> Output {
    let so = plugin_so_path();
    let mut cmd = Command::new("rustc");
    cmd.args([NIGHTLY_TOOLCHAIN, "--edition=2024", "-C", "panic=abort"])
        .arg(format!("-Zcodegen-backend={}", so.display()))
        .args(extra_args)
        .arg(src)
        .arg("-o")
        .arg(out);
    if let Some(dir) = dump_ir_dir {
        cmd.env("UTINY_CG_DUMP_IR_DIR", dir);
    }
    cmd.output()
        .expect("spawn rustc +nightly-2026-12-28 with utiny backend")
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
        &[
            "--crate-type=lib",
            "--emit=obj",
            "-C",
            "codegen-units=1",
            "-C",
            "overflow-checks=off",
        ],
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

fn run_with_timeout(bin: &Path, timeout_secs: u64) -> Result<Output, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let mut child = Command::new(bin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {}: {e}", bin.display()))?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let status = loop {
        match child
            .try_wait()
            .map_err(|e| format!("try_wait {}: {e}", bin.display()))?
        {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "binary {} timed out after {timeout_secs}s (possible infinite loop)",
                    bin.display()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_end(&mut stdout);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_end(&mut stderr);
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn run_rustc_utiny_raw(src: &Path, out: &Path, args: &[&str]) -> Output {
    let so = plugin_so_path();
    Command::new("rustc")
        .args([NIGHTLY_TOOLCHAIN, "--edition=2024"])
        .arg(format!("-Zcodegen-backend={}", so.display()))
        .args(args)
        .arg(src)
        .arg("-o")
        .arg(out)
        .output()
        .expect("spawn rustc +nightly-2026-12-28 with utiny backend")
}

#[test]
fn test_cg_p0_known_bools_loop_and_diamond() {
    let tmp = TempDir::new("p0-known-bools");
    let src = tmp.write(
        "p0_bools.rs",
        r#"use std::hint::black_box;

#[inline(never)]
fn loop_test() -> i32 {
    let mut done = false;
    let mut n = 0;
    while !done {
        n += 1;
        if n == black_box(5) {
            done = true;
        }
        if n > 1000 {
            return -1;
        }
    }
    n
}

#[inline(never)]
fn pick(flag: bool) -> i32 {
    let x;
    if flag {
        x = false;
    } else {
        x = true;
    }
    if x { 10 } else { 20 }
}

#[inline(never)]
fn indirect_write() -> bool {
    let mut b = false;
    let p: *mut bool = &mut b;
    unsafe {
        *black_box(p) = true;
    }
    b
}

fn main() {
    let n = loop_test();
    let p1 = pick(black_box(true));
    let p2 = pick(black_box(false));
    let iw = indirect_write();
    assert!(iw, "indirect write to bool lost");
    println!("n={n} p1={p1} p2={p2} iw={iw}");
}
"#,
    );

    let stock_bin = tmp.path("p0_bools_stock");
    let utiny_bin = tmp.path("p0_bools_utiny");

    let stock_build = run_rustc_stock(&src, &stock_bin, &[]);
    assert!(
        stock_build.status.success(),
        "stock rustc failed:\n{}",
        String::from_utf8_lossy(&stock_build.stderr)
    );
    let utiny_build = run_rustc_utiny(&src, &utiny_bin, &[], None);
    assert!(
        utiny_build.status.success(),
        "utiny build failed:\n{}",
        String::from_utf8_lossy(&utiny_build.stderr)
    );

    let stock_run = run_with_timeout(&stock_bin, 5).expect("run stock");
    let utiny_run = run_with_timeout(&utiny_bin, 5).expect("run utiny");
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
fn test_cg_p0_panic_unwind_rejected() {
    let tmp = TempDir::new("p0-panic-unwind");
    let src = tmp.write("p0_unwind.rs", "fn main() {}\n");
    let out = tmp.path("p0_unwind_bin");

    // Deliberately omit `-C panic=abort` so rustc uses default `panic=unwind`.
    let build = run_rustc_utiny_raw(&src, &out, &[]);
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(
        !build.status.success(),
        "expected non-zero exit when compiling with default panic=unwind, stdout:\n{}\nstderr:\n{stderr}",
        String::from_utf8_lossy(&build.stdout)
    );
    assert!(
        stderr.contains("-C panic=abort"),
        "expected diagnostic mentioning `-C panic=abort`, got:\n{stderr}"
    );
    assert!(
        !out.exists(),
        "expected ZERO output binary when panic=unwind is rejected, found {}",
        out.display()
    );
}

#[test]
fn test_cg_p1_simd_external_boundary_rejected() {
    let tmp = TempDir::new("p1-simd-boundary");
    let extern_src = tmp.write(
        "simd_extern.rs",
        r#"#![feature(repr_simd)]
#[repr(simd)]
#[derive(Copy, Clone)]
pub struct U32x4([u32; 4]);

unsafe extern "C" {
    fn ext_simd(x: U32x4) -> U32x4;
}

pub fn call_ext(x: U32x4) -> U32x4 {
    unsafe { ext_simd(x) }
}
"#,
    );
    let extern_out = tmp.path("libsimd_extern.rlib");
    let extern_build = run_rustc_utiny(&extern_src, &extern_out, &["--crate-type=lib"], None);
    assert!(
        !extern_build.status.success(),
        "expected extern \"C\" SIMD boundary to be rejected, stderr:\n{}",
        String::from_utf8_lossy(&extern_build.stderr)
    );

    let fnptr_src = tmp.write(
        "simd_fnptr.rs",
        r#"#![feature(repr_simd)]
#[repr(simd)]
#[derive(Copy, Clone)]
pub struct U32x4([u32; 4]);

pub fn call_fnptr(f: fn(U32x4) -> U32x4, x: U32x4) -> U32x4 {
    f(x)
}
"#,
    );
    let fnptr_out = tmp.path("libsimd_fnptr.rlib");
    let fnptr_build = run_rustc_utiny(&fnptr_src, &fnptr_out, &["--crate-type=lib"], None);
    assert!(
        !fnptr_build.status.success(),
        "expected fn-ptr SIMD boundary to be rejected, stderr:\n{}",
        String::from_utf8_lossy(&fnptr_build.stderr)
    );
}

#[test]
fn test_cg_p1_simd_rlib_export_and_reify_fn_ptr_rejected() {
    let tmp = TempDir::new("p1-simd-rlib-reify");

    // Case A: --crate-type=rlib exporting a pub fn with SimdVector ABI must fail closed.
    let rlib_src = tmp.write(
        "simd_rlib_export.rs",
        r#"#![feature(repr_simd)]
#[repr(simd)]
#[derive(Copy, Clone)]
pub struct U32x4([u32; 4]);

pub fn exported_simd(x: U32x4) -> U32x4 {
    x
}
"#,
    );
    let rlib_out = tmp.path("libsimd_rlib_export.rlib");
    let rlib_build = run_rustc_utiny(&rlib_src, &rlib_out, &["--crate-type=rlib"], None);
    let rlib_stderr = String::from_utf8_lossy(&rlib_build.stderr);
    assert!(
        !rlib_build.status.success(),
        "expected --crate-type=rlib exported SIMD fn to be rejected, stderr:\n{rlib_stderr}"
    );
    assert!(
        rlib_stderr.contains("SimdVector") || rlib_stderr.contains("SIMD"),
        "expected fatal diagnostic mentioning SimdVector/SIMD for rlib export, got:\n{rlib_stderr}"
    );

    // Case B: PointerCoercion::ReifyFnPointer on an internal SIMD fn must fail even without calling it.
    let reify_src = tmp.write(
        "simd_reify.rs",
        r#"#![feature(repr_simd)]
#[repr(simd)]
#[derive(Copy, Clone)]
struct U32x4([u32; 4]);

#[inline(never)]
fn internal_simd(x: U32x4) -> U32x4 {
    x
}

fn main() {
    let fp: fn(U32x4) -> U32x4 = internal_simd;
    let addr = std::hint::black_box(fp) as usize;
    println!("addr_nonzero={}", addr != 0);
}
"#,
    );
    let reify_out = tmp.path("simd_reify_bin");
    let reify_build = run_rustc_utiny(&reify_src, &reify_out, &[], None);
    let reify_stderr = String::from_utf8_lossy(&reify_build.stderr);
    assert!(
        !reify_build.status.success(),
        "expected ReifyFnPointer on internal SIMD fn to be rejected, stderr:\n{reify_stderr}"
    );
    assert!(
        reify_stderr.contains("reify") || reify_stderr.contains("SIMD"),
        "expected fatal diagnostic mentioning reify/SIMD, got:\n{reify_stderr}"
    );

    // Case C: PointerCoercion::ClosureFnPointer on a non-capturing SIMD closure must fail closed.
    let closure_src = tmp.write(
        "simd_closure_fnptr.rs",
        r#"#![feature(repr_simd)]
#[repr(simd)]
#[derive(Copy, Clone)]
struct U32x4([u32; 4]);

fn main() {
    let fp: fn(U32x4) -> U32x4 = |x: U32x4| x;
    let addr = std::hint::black_box(fp) as usize;
    println!("addr_nonzero={}", addr != 0);
}
"#,
    );
    let closure_out = tmp.path("simd_closure_fnptr_bin");
    let closure_build = run_rustc_utiny(&closure_src, &closure_out, &[], None);
    let closure_stderr = String::from_utf8_lossy(&closure_build.stderr);
    assert!(
        !closure_build.status.success(),
        "expected ClosureFnPointer on SIMD closure to be rejected, stderr:\n{closure_stderr}"
    );
    assert!(
        closure_stderr.contains("SIMD-vector ABI"),
        "expected fatal diagnostic mentioning SIMD-vector ABI, got:\n{closure_stderr}"
    );
}

#[test]
fn test_cg_p1_byval_sse_float_class_and_overaligned() {
    let tmp = TempDir::new("p1-byval-abi");
    let c_src = tmp.write(
        "abi_helper.c",
        r#"#include <stdint.h>
#include <stddef.h>

typedef struct {
    double a;
    double b;
} PairF64;

typedef struct __attribute__((aligned(32))) {
    uint64_t vals[4];
} Aligned32;

extern double rs_take_pair_after_7_f64(
    double x0, double x1, double x2, double x3,
    double x4, double x5, double x6,
    PairF64 p
);

extern uint64_t rs_check_aligned32(Aligned32 arg);

double c_take_pair_after_7_f64(
    double x0, double x1, double x2, double x3,
    double x4, double x5, double x6,
    PairF64 p
) {
    return x0 + x1 + x2 + x3 + x4 + x5 + x6 + p.a * 100.0 + p.b * 1000.0;
}

uint64_t c_check_aligned32(Aligned32 arg) {
    uintptr_t addr = (uintptr_t)&arg;
    uint64_t aligned_ok = (addr % 32u == 0u) ? 1u : 0u;
    uint64_t sum = arg.vals[0] + arg.vals[1] * 2u + arg.vals[2] * 3u + arg.vals[3] * 4u;
    return aligned_ok * 1000000u + sum;
}

double c_call_rs_pair(
    double x0, double x1, double x2, double x3,
    double x4, double x5, double x6,
    PairF64 p
) {
    return rs_take_pair_after_7_f64(x0, x1, x2, x3, x4, x5, x6, p);
}

uint64_t c_call_rs_aligned32(Aligned32 arg) {
    return rs_check_aligned32(arg);
}
"#,
    );
    let c_obj = tmp.path("abi_helper.o");
    let cc_build = Command::new("cc")
        .args(["-c", "-O2", "-fPIC"])
        .arg(&c_src)
        .arg("-o")
        .arg(&c_obj)
        .output()
        .expect("compile C ABI helper");
    assert!(
        cc_build.status.success(),
        "cc failed:\n{}",
        String::from_utf8_lossy(&cc_build.stderr)
    );

    let rs_src = tmp.write(
        "p1_byval.rs",
        r#"use std::hint::black_box;

#[repr(C)]
#[derive(Copy, Clone)]
struct PairF64 {
    a: f64,
    b: f64,
}

#[repr(C, align(32))]
#[derive(Copy, Clone)]
struct Aligned32 {
    vals: [u64; 4],
}

unsafe extern "C" {
    fn c_take_pair_after_7_f64(
        x0: f64,
        x1: f64,
        x2: f64,
        x3: f64,
        x4: f64,
        x5: f64,
        x6: f64,
        p: PairF64,
    ) -> f64;
    fn c_check_aligned32(arg: Aligned32) -> u64;
    fn c_call_rs_pair(
        x0: f64,
        x1: f64,
        x2: f64,
        x3: f64,
        x4: f64,
        x5: f64,
        x6: f64,
        p: PairF64,
    ) -> f64;
    fn c_call_rs_aligned32(arg: Aligned32) -> u64;
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_take_pair_after_7_f64(
    x0: f64,
    x1: f64,
    x2: f64,
    x3: f64,
    x4: f64,
    x5: f64,
    x6: f64,
    p: PairF64,
) -> f64 {
    x0 + x1 + x2 + x3 + x4 + x5 + x6 + p.a * 100.0 + p.b * 1000.0
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_check_aligned32(arg: Aligned32) -> u64 {
    let addr = (&arg as *const Aligned32) as usize;
    let aligned_ok = if addr % 32 == 0 { 1u64 } else { 0u64 };
    let sum = arg.vals[0] + arg.vals[1] * 2 + arg.vals[2] * 3 + arg.vals[3] * 4;
    aligned_ok * 1_000_000 + sum
}

fn main() {
    let p = black_box(PairF64 { a: 3.5, b: 7.25 });
    let r_c = unsafe { c_take_pair_after_7_f64(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, p) };
    let r_rs = rs_take_pair_after_7_f64(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, p);
    let r_c2rs = unsafe { c_call_rs_pair(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, p) };
    let a = black_box(Aligned32 {
        vals: [11, 22, 33, 44],
    });
    let a_c = unsafe { c_check_aligned32(a) };
    let a_rs = rs_check_aligned32(a);
    let a_c2rs = unsafe { c_call_rs_aligned32(a) };
    println!("r_c={r_c} r_rs={r_rs} r_c2rs={r_c2rs} a_c={a_c} a_rs={a_rs} a_c2rs={a_c2rs}");
}
"#,
    );

    let link_arg = format!("link-arg={}", c_obj.display());
    let stock_bin = tmp.path("p1_byval_stock");
    let utiny_bin = tmp.path("p1_byval_utiny");
    let ir_dir = tmp.path("byval_ir");
    fs::create_dir_all(&ir_dir).expect("create ir dir");

    let stock_build = run_rustc_stock(&rs_src, &stock_bin, &["-C", &link_arg]);
    assert!(
        stock_build.status.success(),
        "stock build failed:\n{}",
        String::from_utf8_lossy(&stock_build.stderr)
    );
    let utiny_build = run_rustc_utiny(&rs_src, &utiny_bin, &["-C", &link_arg], Some(&ir_dir));
    assert!(
        utiny_build.status.success(),
        "utiny build failed:\n{}",
        String::from_utf8_lossy(&utiny_build.stderr)
    );

    let mut all_ll = String::new();
    for entry in fs::read_dir(&ir_dir).expect("read ir dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|s| s.to_str()) == Some("ll") {
            all_ll.push_str(&fs::read_to_string(&path).expect("read ll"));
        }
    }
    assert!(
        all_ll.contains("byval({ double, double })"),
        "expected PairF64 byval IR with double fields, got:\n{all_ll}"
    );
    assert!(
        all_ll
            .lines()
            .any(|l| l.contains("byval(") && l.contains("align 32")),
        "expected Aligned32 byval IR with align 32, got:\n{all_ll}"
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
fn test_cg_p1_overaligned_byval_indirect_call_rejected() {
    let tmp = TempDir::new("p1-overaligned-indirect");
    let src = tmp.write(
        "p1_overaligned_indirect.rs",
        r#"use std::hint::black_box;

#[repr(C, align(32))]
#[derive(Copy, Clone)]
struct Aligned32 {
    vals: [u64; 4],
}

extern "C" fn sink(arg: Aligned32) -> u64 {
    arg.vals[0]
}

fn main() {
    let f: extern "C" fn(Aligned32) -> u64 = black_box(sink);
    let a = black_box(Aligned32 {
        vals: [1, 2, 3, 4],
    });
    println!("{}", f(a));
}
"#,
    );
    let out = tmp.path("p1_overaligned_indirect_bin");
    let build = run_rustc_utiny(&src, &out, &[], None);
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(
        !build.status.success(),
        "expected over-aligned byval indirect call to be rejected, stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("over-aligned byval") && stderr.contains("indirect"),
        "expected fatal diagnostic mentioning over-aligned byval and indirect call, got:\n{stderr}"
    );
}

#[test]
fn test_cg_p1_float_to_int_saturating() {
    let tmp = TempDir::new("p1-float-to-int");
    let src = tmp.write(
        "p1_f2i.rs",
        r#"use std::hint::black_box;

macro_rules! dump_all {
    ($label:expr, $x:expr) => {{
        let v = black_box($x);
        println!(
            "{}: i8={} u8={} i32={} u32={} i64={} u64={} i128={} u128={}",
            $label,
            v as i8,
            v as u8,
            v as i32,
            v as u32,
            v as i64,
            v as u64,
            v as i128,
            v as u128
        );
    }};
}

fn main() {
    let f32_cases: [(&str, f32); 14] = [
        ("f32_nan", f32::NAN),
        ("f32_inf", f32::INFINITY),
        ("f32_ninf", f32::NEG_INFINITY),
        ("f32_neg_huge", -1e30f32),
        ("f32_pos_huge", 1e30f32),
        ("f32_neg_zero", -0.0f32),
        ("f32_127_9", 127.9f32),
        ("f32_n128_0", -128.0f32),
        ("f32_n128_9", -128.9f32),
        ("f32_255_9", 255.9f32),
        ("f32_u128_max_m", f32::from_bits(0x7eff_ffff)),
        ("f32_max", f32::MAX),
        ("f32_2p127", 170141183460469231731687303715884105728.0f32),
        ("f32_n2p127", -170141183460469231731687303715884105728.0f32),
    ];
    for (name, val) in f32_cases {
        dump_all!(name, val);
    }

    let f64_cases: [(&str, f64); 14] = [
        ("f64_nan", f64::NAN),
        ("f64_inf", f64::INFINITY),
        ("f64_ninf", f64::NEG_INFINITY),
        ("f64_neg_huge", -1e30f64),
        ("f64_pos_huge", 1e30f64),
        ("f64_neg_zero", -0.0f64),
        ("f64_127_9", 127.9f64),
        ("f64_n128_0", -128.0f64),
        ("f64_n128_9", -128.9f64),
        ("f64_255_9", 255.9f64),
        ("f64_u128_hi", f64::from_bits(0x47ef_ffff_ffff_ffff)),
        ("f64_max", f64::MAX),
        ("f64_2p127", 170141183460469231731687303715884105728.0f64),
        ("f64_n2p127", -170141183460469231731687303715884105728.0f64),
    ];
    for (name, val) in f64_cases {
        dump_all!(name, val);
    }
}
"#,
    );

    let stock_bin = tmp.path("p1_f2i_stock");
    let utiny_bin = tmp.path("p1_f2i_utiny");

    let stock_build = run_rustc_stock(&src, &stock_bin, &[]);
    assert!(
        stock_build.status.success(),
        "stock build failed:\n{}",
        String::from_utf8_lossy(&stock_build.stderr)
    );
    let utiny_build = run_rustc_utiny(&src, &utiny_bin, &[], None);
    assert!(
        utiny_build.status.success(),
        "utiny build failed:\n{}",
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
fn test_cg_p1_int_to_f16_rejected_not_corrupted() {
    let tmp = TempDir::new("p1-int-to-f16");
    let src = tmp.write(
        "p1_f16.rs",
        r#"#![feature(f16)]
#[unsafe(no_mangle)]
pub fn bad(x: i32) -> f16 {
    x as f16
}
"#,
    );
    let out = tmp.path("libp1_f16.rlib");
    let build = run_rustc_utiny(&src, &out, &["--crate-type=lib"], None);
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(
        !build.status.success(),
        "expected int -> f16 cast to be rejected with fatal diagnostic, stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("F16") || stderr.contains("f16"),
        "expected fatal diagnostic mentioning f16/F16, got:\n{stderr}"
    );
}

#[test]
fn test_cg_p1_assert_invokes_panic_handler() {
    let tmp = TempDir::new("p1-assert-panic");
    let src = tmp.write(
        "p1_panic.rs",
        r#"use std::hint::black_box;

fn main() {
    std::panic::set_hook(Box::new(|info| {
        println!("UTINY_PANIC_HOOK_FIRED: {info}");
    }));
    let arr = [10i32, 20, 30];
    let v = arr[black_box(5)];
    println!("unreachable={v}");
}
"#,
    );
    let utiny_bin = tmp.path("p1_panic_utiny");
    let build = run_rustc_utiny(&src, &utiny_bin, &[], None);
    assert!(
        build.status.success(),
        "utiny build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = run_with_timeout(&utiny_bin, 5).expect("run utiny");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        !run.status.success(),
        "expected non-zero exit on OOB panic, got {:?}, output:\n{combined}",
        run.status
    );
    assert!(
        combined.contains("UTINY_PANIC_HOOK_FIRED"),
        "expected panic hook output `UTINY_PANIC_HOOK_FIRED`, got:\n{combined}"
    );
    assert!(
        combined.contains("index out of bounds"),
        "expected `index out of bounds` panic message, got:\n{combined}"
    );
}

#[test]
fn test_cg_p2_typeid_any_and_arith_intrinsics() {
    let tmp = TempDir::new("p2-typeid-arith");
    let src = tmp.write(
        "p2_misc.rs",
        r#"#![feature(core_intrinsics, signed_bigint_helpers)]
use std::any::{Any, TypeId};
use std::hint::black_box;

fn main() {
    let t_i32 = TypeId::of::<i32>();
    let t_str = TypeId::of::<String>();
    println!("same_i32={} diff={}", t_i32 == TypeId::of::<i32>(), t_i32 != t_str);

    let boxed: Box<dyn Any> = Box::new(String::from("utiny-any"));
    let down = boxed.downcast_ref::<String>().map(|s| s.as_str());
    let miss = boxed.downcast_ref::<i32>();
    println!("down={down:?} miss={miss:?}");

    let u64_c = black_box(u64::MAX).carrying_mul_add(black_box(u64::MAX), black_box(u64::MAX), black_box(u64::MAX));
    let i64_c = black_box(i64::MIN).carrying_mul_add(black_box(-3i64), black_box(7i64), black_box(-5i64));
    let u128_c = black_box(u128::MAX).carrying_mul_add(black_box(u128::MAX), black_box(u128::MAX), black_box(u128::MAX));
    let i128_c = black_box(i128::MIN).carrying_mul_add(black_box(-3i128), black_box(7i128), black_box(-5i128));
    println!("u64_c={u64_c:?} i64_c={i64_c:?} u128_c={u128_c:?} i128_c={i128_c:?}");

    unsafe {
        let a = black_box(0x1234_5678_9abc_def0u64);
        let b = black_box(0xfedc_ba98_7654_3210u64);
        let fl0 = core::intrinsics::unchecked_funnel_shl(a, b, black_box(0));
        let fl12 = core::intrinsics::unchecked_funnel_shl(a, b, black_box(12));
        let fr0 = core::intrinsics::unchecked_funnel_shr(a, b, black_box(0));
        let fr12 = core::intrinsics::unchecked_funnel_shr(a, b, black_box(12));
        println!("funnel={fl0:#x},{fl12:#x},{fr0:#x},{fr12:#x}");

        let fa = core::intrinsics::fabs(black_box(-3.25f64));
        let pf = core::intrinsics::powf(black_box(2.5f32), black_box(3.0f32));
        println!("fabs={fa} powf={pf}");
    }
}
"#,
    );

    let stock_bin = tmp.path("p2_misc_stock");
    let utiny_bin = tmp.path("p2_misc_utiny");

    let stock_build = run_rustc_stock(&src, &stock_bin, &[]);
    assert!(
        stock_build.status.success(),
        "stock build failed:\n{}",
        String::from_utf8_lossy(&stock_build.stderr)
    );
    let utiny_build = run_rustc_utiny(&src, &utiny_bin, &[], None);
    assert!(
        utiny_build.status.success(),
        "utiny build failed:\n{}",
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
fn test_cg_w4c_01_reborrow_dst_adt_size_align_and_float_intrinsics() {
    let tmp = TempDir::new("w4c-01-reborrow-dst-float");
    let src = tmp.write(
        "w4c_01.rs",
        r#"#![feature(ptr_metadata)]
use std::hint::black_box;
use std::mem::{align_of_val, size_of_val};
use std::pin::Pin;

struct Packet<T: ?Sized = [u8]> {
    header: u32,
    payload: T,
}

#[repr(C)]
struct CPacket<T: ?Sized = [u8]> {
    header: u32,
    payload: T,
}

#[repr(C)]
struct CByteU32<T: ?Sized = [u32]> {
    tag: u8,
    elems: T,
}

struct RustByteU32<T: ?Sized = [u32]> {
    tag: u8,
    elems: T,
}

struct RustReorder<T: ?Sized = [u8]> {
    a: u8,
    b: u64,
    c: u16,
    tail: T,
}

#[repr(packed)]
struct PackedDst {
    tag: u8,
    payload: [u8],
}

#[repr(packed(2))]
struct Packed2Dst {
    tag: u8,
    elems: [u32],
}

#[repr(C, packed(2))]
struct CPacked2Dst {
    tag: u8,
    elems: [u32],
}

trait Metric {
    fn score(&self) -> i64;
}

struct Align8(u64);
impl Metric for Align8 {
    fn score(&self) -> i64 {
        self.0 as i64
    }
}

#[repr(align(16))]
struct Align16 {
    lo: u64,
    hi: u64,
    extra: u8,
}
impl Metric for Align16 {
    fn score(&self) -> i64 {
        (self.lo + self.hi + self.extra as u64) as i64
    }
}

struct DynWrap<T: ?Sized> {
    tag: u8,
    inner: T,
}

#[repr(C)]
struct CDynWrap<T: ?Sized> {
    tag: u8,
    inner: T,
}

struct NestedWrap<T: ?Sized> {
    flag: u8,
    inner: DynWrap<T>,
}

#[inline(never)]
fn reborrow_thin(r: &mut i32) -> i32 {
    let sub: &mut i32 = &mut *r;
    *sub += 10;
    let ro: &i32 = &*sub;
    let v = *ro;
    let mut pinned = Pin::new(r);
    let mut p2 = pinned.as_mut();
    *p2 += v;
    *p2
}

#[inline(never)]
fn reborrow_fat(s: &mut [u8]) -> usize {
    let sub: &mut [u8] = &mut *s;
    sub[0] = sub[0].wrapping_add(1);
    let ro: &[u8] = &*sub;
    ro.len() + ro[0] as usize
}

#[inline(never)]
fn reborrow_dyn(d: &mut dyn Metric) -> i64 {
    let d2: &mut dyn Metric = &mut *d;
    let d3: &dyn Metric = &*d2;
    d3.score()
}

#[inline(never)]
fn inspect_dst_packet(p: &Packet) {
    println!("pkt: sz={} al={} hdr={} len={}", size_of_val(p), align_of_val(p), p.header, p.payload.len());
}

#[inline(never)]
fn inspect_dst_cpacket(p: &CPacket) {
    println!("cpkt: sz={} al={} hdr={} len={}", size_of_val(p), align_of_val(p), p.header, p.payload.len());
}

#[inline(never)]
fn inspect_dst_c_bu32(p: &CByteU32) {
    println!("cbu32: sz={} al={} tag={} len={}", size_of_val(p), align_of_val(p), p.tag, p.elems.len());
}

#[inline(never)]
fn inspect_dst_r_bu32(p: &RustByteU32) {
    println!("rbu32: sz={} al={} tag={} len={}", size_of_val(p), align_of_val(p), p.tag, p.elems.len());
}

#[inline(never)]
fn inspect_dst_reorder(p: &RustReorder) {
    println!(
        "reord: sz={} al={} a={} b={} c={} len={}",
        size_of_val(p),
        align_of_val(p),
        p.a,
        p.b,
        p.c,
        p.tail.len()
    );
}

#[inline(never)]
fn inspect_dst_packed(p: &PackedDst) {
    println!("pkd: sz={} al={} tag={} len={}", size_of_val(p), align_of_val(p), p.tag, p.payload.len());
}

#[inline(never)]
fn inspect_dst_packed2(p: &Packed2Dst) {
    let len = (&raw const p.elems).len();
    println!("pkd2: sz={} al={} tag={} len={}", size_of_val(p), align_of_val(p), p.tag, len);
}

#[inline(never)]
fn inspect_dst_cpacked2(p: &CPacked2Dst) {
    let len = (&raw const p.elems).len();
    println!("cpkd2: sz={} al={} tag={} len={}", size_of_val(p), align_of_val(p), p.tag, len);
}

#[inline(never)]
fn inspect_dst_tuple(t: &(u16, Packet)) {
    println!(
        "tup: sz={} al={} t0={} hdr={} len={}",
        size_of_val(t),
        align_of_val(t),
        t.0,
        t.1.header,
        t.1.payload.len()
    );
}

#[inline(never)]
fn inspect_dyn_wrap(label: &str, w: &DynWrap<dyn Metric>) {
    println!(
        "dw_{label}: sz={} al={} tag={} score={}",
        size_of_val(w),
        align_of_val(w),
        w.tag,
        w.inner.score()
    );
}

#[inline(never)]
fn inspect_cdyn_wrap(label: &str, w: &CDynWrap<dyn Metric>) {
    println!(
        "cdw_{label}: sz={} al={} tag={} score={}",
        size_of_val(w),
        align_of_val(w),
        w.tag,
        w.inner.score()
    );
}

#[inline(never)]
fn inspect_nested_wrap(label: &str, w: &NestedWrap<dyn Metric>) {
    println!(
        "nw_{label}: sz={} al={} flag={} tag={} score={}",
        size_of_val(w),
        align_of_val(w),
        w.flag,
        w.inner.tag,
        w.inner.inner.score()
    );
}

#[inline(never)]
fn inspect_dst_tuple_dyn(label: &str, t: &(u16, DynWrap<dyn Metric>)) {
    println!(
        "tdw_{label}: sz={} al={} t0={} tag={} score={}",
        size_of_val(t),
        align_of_val(t),
        t.0,
        t.1.tag,
        t.1.inner.score()
    );
}

fn check_f32_math(x: f32, y: f32, z: f32) {
    let x = black_box(x);
    let y = black_box(y);
    let z = black_box(z);
    println!(
        "f32: sqrt={:08x} fl={:08x} ce={:08x} tr={:08x} rd={:08x} abs={:08x} cs={:08x} fma={:08x} min={:08x} max={:08x} powi={:08x}",
        x.abs().sqrt().to_bits(),
        x.floor().to_bits(),
        x.ceil().to_bits(),
        x.trunc().to_bits(),
        x.round().to_bits(),
        x.abs().to_bits(),
        x.copysign(y).to_bits(),
        x.mul_add(y, z).to_bits(),
        x.min(y).to_bits(),
        x.max(y).to_bits(),
        x.powi(-3).to_bits(),
    );
}

fn check_f64_math(x: f64, y: f64, z: f64) {
    let x = black_box(x);
    let y = black_box(y);
    let z = black_box(z);
    println!(
        "f64: sqrt={:016x} fl={:016x} ce={:016x} tr={:016x} rd={:016x} abs={:016x} cs={:016x} fma={:016x} min={:016x} max={:016x} powi={:016x}",
        x.abs().sqrt().to_bits(),
        x.floor().to_bits(),
        x.ceil().to_bits(),
        x.trunc().to_bits(),
        x.round().to_bits(),
        x.abs().to_bits(),
        x.copysign(y).to_bits(),
        x.mul_add(y, z).to_bits(),
        x.min(y).to_bits(),
        x.max(y).to_bits(),
        x.powi(5).to_bits(),
    );
}

fn check_f32_minmax(label: &str, x: f32, y: f32) {
    let x = black_box(x);
    let y = black_box(y);
    println!(
        "f32_mm_{label}: min={:08x} max={:08x}",
        x.min(y).to_bits(),
        x.max(y).to_bits(),
    );
}

fn check_f64_minmax(label: &str, x: f64, y: f64) {
    let x = black_box(x);
    let y = black_box(y);
    println!(
        "f64_mm_{label}: min={:016x} max={:016x}",
        x.min(y).to_bits(),
        x.max(y).to_bits(),
    );
}

fn main() {
    let mut num = black_box(7i32);
    let mut buf = black_box([10u8, 20, 30]);
    let mut a8 = black_box(Align8(99));
    println!(
        "reborrow: thin={} fat={} dyn={}",
        reborrow_thin(&mut num),
        reborrow_fat(&mut buf),
        reborrow_dyn(&mut a8)
    );

    let p3: Packet<[u8; 3]> = black_box(Packet { header: 42, payload: [1, 2, 3] });
    inspect_dst_packet(&p3);
    let p0: Packet<[u8; 0]> = black_box(Packet { header: 7, payload: [] });
    inspect_dst_packet(&p0);

    let cp3: CPacket<[u8; 3]> = black_box(CPacket { header: 11, payload: [4, 5, 6] });
    inspect_dst_cpacket(&cp3);

    let cbu: CByteU32<[u32; 2]> = black_box(CByteU32 { tag: 5, elems: [10, 20] });
    inspect_dst_c_bu32(&cbu);
    let rbu: RustByteU32<[u32; 3]> = black_box(RustByteU32 { tag: 6, elems: [1, 2, 3] });
    inspect_dst_r_bu32(&rbu);

    let rr: RustReorder<[u8; 5]> = black_box(RustReorder {
        a: 1,
        b: 200,
        c: 30,
        tail: [1, 2, 3, 4, 5],
    });
    inspect_dst_reorder(&rr);

    let pkd_buf = black_box([9u8, 7, 8, 9]);
    let pkd: &PackedDst = unsafe { &*core::ptr::from_raw_parts(pkd_buf.as_ptr(), 3usize) };
    inspect_dst_packed(pkd);
    let pkd2_buf = black_box([3u8; 16]);
    let pkd2: &Packed2Dst = unsafe { &*core::ptr::from_raw_parts(pkd2_buf.as_ptr(), 2usize) };
    inspect_dst_packed2(pkd2);
    let cpkd2_buf = black_box([4u8; 16]);
    let cpkd2: &CPacked2Dst = unsafe { &*core::ptr::from_raw_parts(cpkd2_buf.as_ptr(), 3usize) };
    inspect_dst_cpacked2(cpkd2);

    #[repr(align(16))]
    struct AlignedBuf([u8; 64]);
    let tup_buf = black_box(AlignedBuf([0u8; 64]));
    let tup: &(u16, Packet) = unsafe { &*core::ptr::from_raw_parts(tup_buf.0.as_ptr(), 2usize) };
    inspect_dst_tuple(tup);

    let dw8: DynWrap<Align8> = black_box(DynWrap { tag: 1, inner: Align8(77) });
    let dw16: DynWrap<Align16> = black_box(DynWrap {
        tag: 2,
        inner: Align16 { lo: 10, hi: 20, extra: 3 },
    });
    inspect_dyn_wrap("a8", &dw8);
    inspect_dyn_wrap("a16", &dw16);

    let cdw16: CDynWrap<Align16> = black_box(CDynWrap {
        tag: 4,
        inner: Align16 { lo: 5, hi: 6, extra: 7 },
    });
    inspect_cdyn_wrap("a16", &cdw16);

    let nw16: NestedWrap<Align16> = black_box(NestedWrap {
        flag: 8,
        inner: DynWrap {
            tag: 9,
            inner: Align16 { lo: 1, hi: 2, extra: 3 },
        },
    });
    inspect_nested_wrap("a16", &nw16);

    let dw16_ref: &DynWrap<dyn Metric> = &dw16;
    let dw16_meta = core::ptr::metadata(dw16_ref);
    let tdw_buf = black_box(AlignedBuf([0u8; 64]));
    let tdw16: &(u16, DynWrap<dyn Metric>) =
        unsafe { &*core::ptr::from_raw_parts(tdw_buf.0.as_ptr(), dw16_meta) };
    inspect_dst_tuple_dyn("a16", tdw16);

    check_f32_math(-3.5, 2.25, -0.75);
    check_f32_math(2.5, -0.0, 1.0);
    check_f32_math(1.5, f32::NAN, 0.25);
    check_f64_math(-3.75, 2.5, 1.125);
    check_f64_math(0.0, -5.0, -0.0);
    check_f64_math(f64::NAN, 4.0, 2.0);

    let snan32 = f32::from_bits(0x7f80_0001);
    let qnan32 = f32::NAN;
    check_f32_minmax("snan_one", snan32, 1.0);
    check_f32_minmax("one_snan", 1.0, snan32);
    check_f32_minmax("qnan_qnan", qnan32, qnan32);
    check_f32_minmax("qnan_one", qnan32, 1.0);

    let snan64 = f64::from_bits(0x7ff0_0000_0000_0001);
    let qnan64 = f64::NAN;
    check_f64_minmax("snan_one", snan64, 1.0);
    check_f64_minmax("one_snan", 1.0, snan64);
    check_f64_minmax("qnan_qnan", qnan64, qnan64);
    check_f64_minmax("qnan_one", qnan64, 1.0);
}
"#,
    );

    let stock_bin = tmp.path("w4c_01_stock");
    let utiny_bin = tmp.path("w4c_01_utiny");
    let ir_dir = tmp.path("ir");

    let stock_build = run_rustc_stock(&src, &stock_bin, &[]);
    assert!(
        stock_build.status.success(),
        "stock build failed:\n{}",
        String::from_utf8_lossy(&stock_build.stderr)
    );
    let utiny_build = run_rustc_utiny(&src, &utiny_bin, &[], Some(&ir_dir));
    assert!(
        utiny_build.status.success(),
        "utiny build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&utiny_build.stdout),
        String::from_utf8_lossy(&utiny_build.stderr)
    );

    let mut ir = String::new();
    for entry in fs::read_dir(&ir_dir).expect("read ir dir") {
        let path = entry.expect("ir dir entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("ll") {
            ir.push_str(&fs::read_to_string(&path).expect("read dumped llvm ir"));
        }
    }
    assert!(
        ir.contains("declare float @llvm.minnum.f32(float, float)")
            && ir.contains("declare float @llvm.maxnum.f32(float, float)")
            && ir.contains("declare double @llvm.minnum.f64(double, double)")
            && ir.contains("declare double @llvm.maxnum.f64(double, double)"),
        "expected llvm.minnum/maxnum intrinsic declarations without dso_local in dumped IR"
    );
    assert!(
        !ir.contains("@fminf(")
            && !ir.contains("@fmaxf(")
            && !ir.contains("@fmin(")
            && !ir.contains("@fmax("),
        "unexpected libm fmin/fmax call in dumped IR"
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
fn test_cg_w4c_02_multi_crate_cargo_workspace_differential() {
    let tmp = TempDir::new("w4c-02-workspace");
    tmp.write(
        "Cargo.toml",
        r#"[workspace]
resolver = "2"
members = ["lib_core", "lib_codec", "bin_app"]
"#,
    );
    tmp.write(
        "lib_core/Cargo.toml",
        r#"[package]
name = "lib_core"
version = "0.1.0"
edition = "2024"
"#,
    );
    tmp.write(
        "lib_core/src/lib.rs",
        r#"use std::mem::{align_of_val, size_of_val};

pub struct Frame<T: ?Sized = [u8]> {
    pub seq: u32,
    pub body: T,
}

pub trait Summary {
    fn tag(&self) -> &'static str;
    fn checksum(&self) -> i64;
}

pub struct DynFrame<T: ?Sized> {
    pub kind: u8,
    pub payload: T,
}

pub fn describe_frame(f: &Frame) -> String {
    format!(
        "frame(sz={},al={},seq={},len={})",
        size_of_val(f),
        align_of_val(f),
        f.seq,
        f.body.len()
    )
}

pub fn describe_dyn_frame(df: &DynFrame<dyn Summary>) -> String {
    format!(
        "dframe(sz={},al={},kind={},tag={},sum={})",
        size_of_val(df),
        align_of_val(df),
        df.kind,
        df.payload.tag(),
        df.payload.checksum()
    )
}

pub fn fold_metric<T: Summary + ?Sized, F: Fn(i64) -> i64>(item: &T, f: F) -> i64 {
    f(item.checksum())
}

pub fn math_digest(a: f64, b: f64, c: f64) -> u64 {
    let r = a.mul_add(b, c).abs().sqrt().floor() + b.copysign(a).trunc().max(c.min(a));
    let p = r.round() + a.ceil() + b.powi(2);
    p.to_bits()
}
"#,
    );
    tmp.write(
        "lib_codec/Cargo.toml",
        r#"[package]
name = "lib_codec"
version = "0.1.0"
edition = "2024"

[dependencies]
lib_core = { path = "../lib_core" }
"#,
    );
    tmp.write(
        "lib_codec/src/lib.rs",
        r#"use std::collections::BTreeMap;
use lib_core::{DynFrame, Frame, Summary, describe_dyn_frame, describe_frame, fold_metric, math_digest};

#[repr(align(16))]
pub struct BlockRecord {
    pub id: u64,
    pub weight: u64,
    pub flags: u8,
}

impl Summary for BlockRecord {
    fn tag(&self) -> &'static str {
        "blk"
    }

    fn checksum(&self) -> i64 {
        (self.id * 31 + self.weight * 7 + self.flags as u64) as i64
    }
}

pub fn encode_batch(items: &[(String, BlockRecord)]) -> Vec<String> {
    let mut out = Vec::new();
    let mut table: BTreeMap<String, i64> = BTreeMap::new();
    for (k, rec) in items {
        let score = fold_metric(rec, |v| v + 3);
        table.insert(k.clone(), score);
    }
    for (k, v) in &table {
        out.push(format!("{k}:{v}"));
    }
    let f: Frame<[u8; 5]> = Frame {
        seq: 101,
        body: [1, 2, 3, 4, 5],
    };
    out.push(describe_frame(&f));
    let df: DynFrame<BlockRecord> = DynFrame {
        kind: 9,
        payload: BlockRecord {
            id: 7,
            weight: 11,
            flags: 3,
        },
    };
    out.push(describe_dyn_frame(&df));
    let digest = math_digest(-2.25, 3.5, 9.75);
    out.push(format!("digest={digest:016x}"));
    out
}

pub fn call_dyn_generic(s: &dyn Summary) -> i64 {
    fold_metric(s, |x| x * 2)
}
"#,
    );
    tmp.write(
        "bin_app/Cargo.toml",
        r#"[package]
name = "bin_app"
version = "0.1.0"
edition = "2024"

[dependencies]
lib_core = { path = "../lib_core" }
lib_codec = { path = "../lib_codec" }
"#,
    );
    tmp.write(
        "bin_app/src/main.rs",
        r#"use std::hint::black_box;
use lib_codec::{BlockRecord, call_dyn_generic, encode_batch};
use lib_core::Summary;

fn main() {
    let items = vec![
        (
            String::from("gamma"),
            BlockRecord { id: 3, weight: 4, flags: 1 },
        ),
        (
            String::from("alpha"),
            BlockRecord { id: 1, weight: 9, flags: 2 },
        ),
        (
            String::from("beta"),
            BlockRecord { id: 5, weight: 2, flags: 0 },
        ),
    ];
    for line in encode_batch(black_box(&items)) {
        println!("{line}");
    }
    let s: &dyn Summary = &items[0].1;
    println!("dyn_generic={}", call_dyn_generic(black_box(s)));
}
"#,
    );

    let ws_root = &tmp.0;
    let stock_target = tmp.path("target_stock");
    let utiny_target = tmp.path("target_utiny");
    let ir_dir = tmp.path("utiny_ir");
    fs::create_dir_all(&ir_dir).expect("create ir dir");
    let so = plugin_so_path();

    let stock_build = Command::new("cargo")
        .current_dir(ws_root)
        .args([NIGHTLY_TOOLCHAIN, "build", "--target-dir"])
        .arg(&stock_target)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("CARGO_INCREMENTAL", "0")
        .env(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
            "-Cpanic=abort",
        )
        .output()
        .expect("spawn stock cargo build");
    assert!(
        stock_build.status.success(),
        "stock cargo build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&stock_build.stdout),
        String::from_utf8_lossy(&stock_build.stderr)
    );

    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());
    let utiny_build = Command::new("cargo")
        .current_dir(ws_root)
        .args([NIGHTLY_TOOLCHAIN, "build", "--target-dir"])
        .arg(&utiny_target)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("CARGO_INCREMENTAL", "0")
        .env(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
            utiny_rustflags,
        )
        .env("UTINY_CG_DUMP_IR_DIR", &ir_dir)
        .output()
        .expect("spawn utiny cargo build");
    assert!(
        utiny_build.status.success(),
        "utiny cargo build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&utiny_build.stdout),
        String::from_utf8_lossy(&utiny_build.stderr)
    );
    let dumped_ll: Vec<String> = fs::read_dir(&ir_dir)
        .expect("read ir dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".ll"))
        .collect();
    for krate in ["lib_core", "lib_codec", "bin_app"] {
        assert!(
            dumped_ll.iter().any(|n| n.contains(krate)),
            "expected rustc_codegen_utiny IR dump for `{krate}`, got {dumped_ll:?}"
        );
    }

    let stock_bin = stock_target.join("debug/bin_app");
    let utiny_bin = utiny_target.join("debug/bin_app");
    let stock_run = Command::new(&stock_bin)
        .output()
        .expect("run stock bin_app");
    let utiny_run = Command::new(&utiny_bin)
        .output()
        .expect("run utiny bin_app");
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
fn test_cg_w5c_01_external_crate_anyhow_serde_core_differential() {
    let corpus_dir = std::env::var_os("UTINY_CORPUS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/utiny-corpus"));
    let anyhow_dir = corpus_dir.join("rust/anyhow");
    let serde_core_dir = corpus_dir.join("rust/serde/serde_core");
    if !anyhow_dir.join("Cargo.toml").is_file() || !serde_core_dir.join("Cargo.toml").is_file() {
        eprintln!(
            "SKIP TEST-V2-W5-RUSTCG-01: missing external corpus crates under {}",
            corpus_dir.display()
        );
        return;
    }

    let tmp = TempDir::new("w5c-ext-crates");
    let cargo_toml = format!(
        r#"[package]
name = "w5c_ext_app"
version = "0.1.0"
edition = "2024"

[dependencies]
anyhow = {{ path = "{}" }}
serde_core = {{ path = "{}", features = ["std"] }}
"#,
        anyhow_dir.display(),
        serde_core_dir.display()
    );
    tmp.write("Cargo.toml", &cargo_toml);
    tmp.write(
        "src/main.rs",
        r#"use anyhow::{Context, Result, anyhow, bail};
use core::fmt;
use serde_core::ser::{self, Serialize, SerializeMap, SerializeSeq, Serializer};
use std::collections::BTreeMap;

#[derive(Debug)]
struct DomainErr {
    code: i32,
}

impl fmt::Display for DomainErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "domain:{}", self.code)
    }
}

impl std::error::Error for DomainErr {}

fn compute_anyhow(v: i32) -> Result<i32> {
    if v == 0 {
        bail!("zero");
    }
    if v < 0 {
        return Err(anyhow!(DomainErr { code: v })).with_context(|| format!("neg_input:{v}"));
    }
    Ok(v * 2)
}

struct MiniErr(String);
impl fmt::Display for MiniErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl fmt::Debug for MiniErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for MiniErr {}
impl ser::Error for MiniErr {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        MiniErr(msg.to_string())
    }
}

struct JsonSer {
    out: String,
}

impl<'a> Serializer for &'a mut JsonSer {
    type Ok = ();
    type Error = MiniErr;
    type SerializeSeq = SeqSer<'a>;
    type SerializeTuple = SeqSer<'a>;
    type SerializeTupleStruct = SeqSer<'a>;
    type SerializeTupleVariant = SeqSer<'a>;
    type SerializeMap = MapSer<'a>;
    type SerializeStruct = MapSer<'a>;
    type SerializeStructVariant = MapSer<'a>;

    fn serialize_bool(self, v: bool) -> core::result::Result<(), MiniErr> {
        self.out.push_str(if v { "true" } else { "false" });
        Ok(())
    }
    fn serialize_i8(self, v: i8) -> core::result::Result<(), MiniErr> { self.serialize_i64(v as i64) }
    fn serialize_i16(self, v: i16) -> core::result::Result<(), MiniErr> { self.serialize_i64(v as i64) }
    fn serialize_i32(self, v: i32) -> core::result::Result<(), MiniErr> { self.serialize_i64(v as i64) }
    fn serialize_i64(self, v: i64) -> core::result::Result<(), MiniErr> {
        self.out.push_str(&v.to_string());
        Ok(())
    }
    fn serialize_u8(self, v: u8) -> core::result::Result<(), MiniErr> { self.serialize_u64(v as u64) }
    fn serialize_u16(self, v: u16) -> core::result::Result<(), MiniErr> { self.serialize_u64(v as u64) }
    fn serialize_u32(self, v: u32) -> core::result::Result<(), MiniErr> { self.serialize_u64(v as u64) }
    fn serialize_u64(self, v: u64) -> core::result::Result<(), MiniErr> {
        self.out.push_str(&v.to_string());
        Ok(())
    }
    fn serialize_f32(self, v: f32) -> core::result::Result<(), MiniErr> { self.serialize_f64(v as f64) }
    fn serialize_f64(self, v: f64) -> core::result::Result<(), MiniErr> {
        self.out.push_str(&format!("{v:.2}"));
        Ok(())
    }
    fn serialize_char(self, v: char) -> core::result::Result<(), MiniErr> {
        self.out.push(v);
        Ok(())
    }
    fn serialize_str(self, v: &str) -> core::result::Result<(), MiniErr> {
        self.out.push('"');
        self.out.push_str(v);
        self.out.push('"');
        Ok(())
    }
    fn serialize_bytes(self, v: &[u8]) -> core::result::Result<(), MiniErr> {
        let mut s = self.serialize_seq(Some(v.len()))?;
        for b in v {
            s.serialize_element(b)?;
        }
        s.end()
    }
    fn serialize_none(self) -> core::result::Result<(), MiniErr> {
        self.out.push_str("null");
        Ok(())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, v: &T) -> core::result::Result<(), MiniErr> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> core::result::Result<(), MiniErr> {
        self.out.push_str("null");
        Ok(())
    }
    fn serialize_unit_struct(self, _n: &'static str) -> core::result::Result<(), MiniErr> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _n: &'static str,
        _i: u32,
        v: &'static str,
    ) -> core::result::Result<(), MiniErr> {
        self.serialize_str(v)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _n: &'static str,
        v: &T,
    ) -> core::result::Result<(), MiniErr> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _n: &'static str,
        _i: u32,
        _v: &'static str,
        val: &T,
    ) -> core::result::Result<(), MiniErr> {
        val.serialize(self)
    }
    fn serialize_seq(self, _len: Option<usize>) -> core::result::Result<SeqSer<'a>, MiniErr> {
        self.out.push('[');
        Ok(SeqSer { s: self, first: true })
    }
    fn serialize_tuple(self, len: usize) -> core::result::Result<SeqSer<'a>, MiniErr> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(
        self,
        _n: &'static str,
        len: usize,
    ) -> core::result::Result<SeqSer<'a>, MiniErr> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _n: &'static str,
        _i: u32,
        _v: &'static str,
        len: usize,
    ) -> core::result::Result<SeqSer<'a>, MiniErr> {
        self.serialize_seq(Some(len))
    }
    fn serialize_map(self, _len: Option<usize>) -> core::result::Result<MapSer<'a>, MiniErr> {
        self.out.push('{');
        Ok(MapSer { s: self, first: true })
    }
    fn serialize_struct(
        self,
        _n: &'static str,
        len: usize,
    ) -> core::result::Result<MapSer<'a>, MiniErr> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _n: &'static str,
        _i: u32,
        _v: &'static str,
        len: usize,
    ) -> core::result::Result<MapSer<'a>, MiniErr> {
        self.serialize_map(Some(len))
    }
}

struct SeqSer<'a> { s: &'a mut JsonSer, first: bool }
impl<'a> SerializeSeq for SeqSer<'a> {
    type Ok = ();
    type Error = MiniErr;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> core::result::Result<(), MiniErr> {
        if !self.first { self.s.out.push(','); }
        self.first = false;
        v.serialize(&mut *self.s)
    }
    fn end(self) -> core::result::Result<(), MiniErr> { self.s.out.push(']'); Ok(()) }
}
impl<'a> ser::SerializeTuple for SeqSer<'a> {
    type Ok = ();
    type Error = MiniErr;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> core::result::Result<(), MiniErr> {
        SerializeSeq::serialize_element(self, v)
    }
    fn end(self) -> core::result::Result<(), MiniErr> { SerializeSeq::end(self) }
}
impl<'a> ser::SerializeTupleStruct for SeqSer<'a> {
    type Ok = ();
    type Error = MiniErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> core::result::Result<(), MiniErr> {
        SerializeSeq::serialize_element(self, v)
    }
    fn end(self) -> core::result::Result<(), MiniErr> { SerializeSeq::end(self) }
}
impl<'a> ser::SerializeTupleVariant for SeqSer<'a> {
    type Ok = ();
    type Error = MiniErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> core::result::Result<(), MiniErr> {
        SerializeSeq::serialize_element(self, v)
    }
    fn end(self) -> core::result::Result<(), MiniErr> { SerializeSeq::end(self) }
}

struct MapSer<'a> { s: &'a mut JsonSer, first: bool }
impl<'a> SerializeMap for MapSer<'a> {
    type Ok = ();
    type Error = MiniErr;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, k: &T) -> core::result::Result<(), MiniErr> {
        if !self.first { self.s.out.push(','); }
        self.first = false;
        k.serialize(&mut *self.s)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, v: &T) -> core::result::Result<(), MiniErr> {
        self.s.out.push(':');
        v.serialize(&mut *self.s)
    }
    fn end(self) -> core::result::Result<(), MiniErr> { self.s.out.push('}'); Ok(()) }
}
impl<'a> ser::SerializeStruct for MapSer<'a> {
    type Ok = ();
    type Error = MiniErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, k: &'static str, v: &T) -> core::result::Result<(), MiniErr> {
        SerializeMap::serialize_key(self, k)?;
        SerializeMap::serialize_value(self, v)
    }
    fn end(self) -> core::result::Result<(), MiniErr> { SerializeMap::end(self) }
}
impl<'a> ser::SerializeStructVariant for MapSer<'a> {
    type Ok = ();
    type Error = MiniErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, k: &'static str, v: &T) -> core::result::Result<(), MiniErr> {
        SerializeMap::serialize_key(self, k)?;
        SerializeMap::serialize_value(self, v)
    }
    fn end(self) -> core::result::Result<(), MiniErr> { SerializeMap::end(self) }
}

struct Record<'a> {
    name: &'a str,
    score: Option<u32>,
    ok: bool,
    vals: &'a [i32],
}

impl Serialize for Record<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> core::result::Result<S::Ok, S::Error> {
        use serde_core::ser::SerializeStruct;
        let mut st = serializer.serialize_struct("Record", 4)?;
        st.serialize_field("name", self.name)?;
        st.serialize_field("score", &self.score)?;
        st.serialize_field("ok", &self.ok)?;
        st.serialize_field("vals", self.vals)?;
        st.end()
    }
}

fn main() {
    println!("anyhow_ok={}", compute_anyhow(21).unwrap());
    let z = compute_anyhow(0).unwrap_err();
    println!("anyhow_zero={z}");
    let err = compute_anyhow(-7).unwrap_err();
    let chain = err
        .chain()
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join(" | ");
    let code = err.downcast_ref::<DomainErr>().map(|d| d.code);
    println!("anyhow_disp={err}");
    println!("anyhow_dbg={err:?}");
    println!("anyhow_chain={chain}");
    println!("anyhow_downcast={code:?}");

    let mut map: BTreeMap<&str, Record<'_>> = BTreeMap::new();
    map.insert(
        "first",
        Record { name: "utiny", score: Some(99), ok: true, vals: &[1, 2, 3] },
    );
    map.insert(
        "second",
        Record { name: "w5c", score: None, ok: false, vals: &[4, 5] },
    );
    let mut ser = JsonSer { out: String::new() };
    (map, 3.25f64).serialize(&mut ser).unwrap();
    println!("serde_json={}", ser.out);
}
"#,
    );

    let ws_root = &tmp.0;
    let stock_target = tmp.path("target_stock");
    let utiny_target = tmp.path("target_utiny");
    let ir_dir = tmp.path("utiny_ir");
    fs::create_dir_all(&ir_dir).expect("create ir dir");
    let so = plugin_so_path();

    let stock_build = Command::new("cargo")
        .current_dir(ws_root)
        .args([
            NIGHTLY_TOOLCHAIN,
            "build",
            "--target",
            HOST_TRIPLE,
            "--target-dir",
        ])
        .arg(&stock_target)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("CARGO_INCREMENTAL", "0")
        .env(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
            "-Cpanic=abort",
        )
        .output()
        .expect("spawn stock cargo build");
    assert!(
        stock_build.status.success(),
        "stock cargo build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&stock_build.stdout),
        String::from_utf8_lossy(&stock_build.stderr)
    );

    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());
    let utiny_build = Command::new("cargo")
        .current_dir(ws_root)
        .args([
            NIGHTLY_TOOLCHAIN,
            "build",
            "--target",
            HOST_TRIPLE,
            "--target-dir",
        ])
        .arg(&utiny_target)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("CARGO_INCREMENTAL", "0")
        .env(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
            utiny_rustflags,
        )
        .env("UTINY_CG_DUMP_IR_DIR", &ir_dir)
        .output()
        .expect("spawn utiny cargo build");
    assert!(
        utiny_build.status.success(),
        "utiny cargo build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&utiny_build.stdout),
        String::from_utf8_lossy(&utiny_build.stderr)
    );

    let dumped_ll: Vec<String> = fs::read_dir(&ir_dir)
        .expect("read ir dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".ll"))
        .collect();
    for krate in ["anyhow", "serde_core", "w5c_ext_app"] {
        assert!(
            dumped_ll.iter().any(|n| n.contains(krate)),
            "expected rustc_codegen_utiny IR dump for `{krate}`, got {dumped_ll:?}"
        );
    }

    let stock_bin = stock_target.join(HOST_TRIPLE).join("debug/w5c_ext_app");
    let utiny_bin = utiny_target.join(HOST_TRIPLE).join("debug/w5c_ext_app");
    let stock_run = Command::new(&stock_bin).output().expect("run stock bin");
    let utiny_run = Command::new(&utiny_bin).output().expect("run utiny bin");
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
fn test_cg_w5c_02_c11_rust_utiny_llvm18_cross_lto() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("plugin should live at plugins/rustc_codegen_utiny");
    let utiny_cli = repo_root.join("target/debug/utiny");
    let build = Command::new("cargo")
        .current_dir(repo_root)
        .args([
            "+stable",
            "build",
            "--locked",
            "-p",
            "utiny-cli",
            "--bin",
            "utiny",
        ])
        .env("CARGO_INCREMENTAL", "0")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .output()
        .expect("build utiny-cli");
    assert!(
        build.status.success(),
        "failed to build utiny-cli:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let tmp = TempDir::new("w5c-c11-rust-lto");
    tmp.write(
        "c_side.c",
        r#"#include <stdio.h>

extern int rust_compute(int x, int y);

int c_offset(int z) {
    return z * 2 + 1;
}

int main(void) {
    int v = rust_compute(10, 4);
    printf("cross_lto=%d\n", v);
    return 0;
}
"#,
    );
    tmp.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"c11","files":["c_side.c"],"stdlib":true}"#,
    );
    let c_ll_path = tmp.path("c_side.ll");
    let c_build = Command::new(&utiny_cli)
        .current_dir(&tmp.0)
        .args([
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--emit",
            "llvm-ir",
            "--opt-level",
            "2",
            "--out",
            c_ll_path.to_str().expect("utf8"),
        ])
        .output()
        .expect("run utiny build --emit llvm-ir");
    assert!(
        c_build.status.success(),
        "utiny C11 llvm-ir build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&c_build.stdout),
        String::from_utf8_lossy(&c_build.stderr)
    );
    let c_ll = fs::read_to_string(&c_ll_path).expect("read c_side.ll");

    let rust_src = tmp.write(
        "rust_side.rs",
        r#"#![no_std]

unsafe extern "C" {
    fn c_offset(z: i32) -> i32;
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_compute(x: i32, y: i32) -> i32 {
    x * y + unsafe { c_offset(1) }
}
"#,
    );
    let ir_dir = tmp.path("rust_ir");
    fs::create_dir_all(&ir_dir).expect("create rust ir dir");
    let rust_obj = tmp.path("rust_side.o");
    let rust_build = run_rustc_utiny(
        &rust_src,
        &rust_obj,
        &["--crate-type=lib", "--emit=obj", "-O"],
        Some(&ir_dir),
    );
    assert!(
        rust_build.status.success(),
        "rustc_codegen_utiny build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rust_build.stdout),
        String::from_utf8_lossy(&rust_build.stderr)
    );
    let rust_ll_path = fs::read_dir(&ir_dir)
        .expect("read rust ir dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("ll"))
        .expect("expected dumped Rust .ll file");
    let rust_ll = fs::read_to_string(&rust_ll_path).expect("read rust .ll");

    let tc = HostToolchain::discover(
        ToolchainConfig {
            target_triple: Some(HOST_TRIPLE.to_owned()),
            ..ToolchainConfig::default()
        },
        Arc::new(ProcessToolchainPort),
    )
    .expect("discover LLVM 18 toolchain");

    let opt_ir = tc
        .link_and_optimize_llvm_ir(&[&c_ll, &rust_ll], 2)
        .expect("LLVM-18 C11+Rust cross-language LTO");
    let main_slice = opt_ir
        .split("define ")
        .find(|chunk| chunk.contains("@main("))
        .expect("optimized IR must contain @main");
    let main_body = main_slice.split('}').next().unwrap_or(main_slice);
    assert!(
        !main_body.contains("call i32 @rust_compute"),
        "expected @rust_compute to be inlined into @main:\n{main_body}"
    );
    assert!(
        !main_body.contains("call i32 @c_offset"),
        "expected @c_offset to be inlined into @main:\n{main_body}"
    );
    assert!(
        main_body.contains("43"),
        "expected folded constant 43 in @main:\n{main_body}"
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
        .expect("compile post-LTO IR to object");
    let exe = tmp.path("c11_rust_cross_lto");
    tc.link_executable(&[obj], &exe, &LinkOpts::default())
        .expect("link post-LTO executable");
    let run = Command::new(&exe).output().expect("run post-LTO binary");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "cross_lto=43\n");
}

fn setup_serde_anyhow_app(tag: &str, test_id: &str) -> Option<TempDir> {
    let corpus_dir = std::env::var_os("UTINY_CORPUS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/utiny-corpus"));
    let serde_dir = corpus_dir.join("rust/serde/serde");
    let anyhow_dir = corpus_dir.join("rust/anyhow");
    if !serde_dir.join("Cargo.toml").is_file() || !anyhow_dir.join("Cargo.toml").is_file() {
        eprintln!(
            "SKIP {test_id}: missing external corpus crates under {}",
            corpus_dir.display()
        );
        return None;
    }

    let tmp = TempDir::new(tag);
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "w6d_ext_app"
version = "0.1.0"
edition = "2024"

[dependencies]
anyhow = {{ path = "{}" }}
serde = {{ path = "{}", features = ["std", "derive"] }}
"#,
        anyhow_dir.display(),
        serde_dir.display()
    );
    tmp.write("Cargo.toml", &cargo_toml);
    tmp.write(
        "src/main.rs",
        r##"use anyhow::{Context, Result, anyhow, bail, ensure};
use core::fmt;
use serde::de::{
    self, DeserializeOwned, DeserializeSeed, EnumAccess, MapAccess, SeqAccess, VariantAccess,
    Visitor,
};
use serde::ser::{self, SerializeMap, SerializeSeq, Serializer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug)]
struct CustomErr {
    code: i32,
    tag: &'static str,
}

impl fmt::Display for CustomErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "custom({}:{})", self.tag, self.code)
    }
}

impl std::error::Error for CustomErr {}

fn run_anyhow_flow(v: i32) -> Result<i32> {
    ensure!(v != 99, "forbidden value 99");
    if v == 0 {
        bail!("zero not allowed");
    }
    if v < 0 {
        return Err(anyhow!(CustomErr { code: v, tag: "neg" }))
            .context("inner validation failed")
            .with_context(|| format!("outer_input={v}"));
    }
    Ok(v * 3 + 1)
}

#[derive(Debug)]
struct JsonErr(String);

impl fmt::Display for JsonErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for JsonErr {}
impl ser::Error for JsonErr {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        JsonErr(msg.to_string())
    }
}
impl de::Error for JsonErr {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        JsonErr(msg.to_string())
    }
}

type JRes<T> = core::result::Result<T, JsonErr>;

struct JsonSer {
    out: String,
}

impl JsonSer {
    fn push_escaped(&mut self, s: &str) {
        self.out.push('"');
        for ch in s.chars() {
            match ch {
                '"' => self.out.push_str("\\\""),
                '\\' => self.out.push_str("\\\\"),
                '\n' => self.out.push_str("\\n"),
                '\r' => self.out.push_str("\\r"),
                '\t' => self.out.push_str("\\t"),
                c => self.out.push(c),
            }
        }
        self.out.push('"');
    }
}

impl<'a> Serializer for &'a mut JsonSer {
    type Ok = ();
    type Error = JsonErr;
    type SerializeSeq = SeqSer<'a>;
    type SerializeTuple = SeqSer<'a>;
    type SerializeTupleStruct = SeqSer<'a>;
    type SerializeTupleVariant = TupleVarSer<'a>;
    type SerializeMap = MapSer<'a>;
    type SerializeStruct = MapSer<'a>;
    type SerializeStructVariant = StructVarSer<'a>;

    fn serialize_bool(self, v: bool) -> JRes<()> {
        self.out.push_str(if v { "true" } else { "false" });
        Ok(())
    }
    fn serialize_i8(self, v: i8) -> JRes<()> { self.serialize_i64(v as i64) }
    fn serialize_i16(self, v: i16) -> JRes<()> { self.serialize_i64(v as i64) }
    fn serialize_i32(self, v: i32) -> JRes<()> { self.serialize_i64(v as i64) }
    fn serialize_i64(self, v: i64) -> JRes<()> {
        self.out.push_str(&v.to_string());
        Ok(())
    }
    fn serialize_u8(self, v: u8) -> JRes<()> { self.serialize_u64(v as u64) }
    fn serialize_u16(self, v: u16) -> JRes<()> { self.serialize_u64(v as u64) }
    fn serialize_u32(self, v: u32) -> JRes<()> { self.serialize_u64(v as u64) }
    fn serialize_u64(self, v: u64) -> JRes<()> {
        self.out.push_str(&v.to_string());
        Ok(())
    }
    fn serialize_f32(self, v: f32) -> JRes<()> {
        self.out.push_str(&format!("{v}"));
        Ok(())
    }
    fn serialize_f64(self, v: f64) -> JRes<()> {
        self.out.push_str(&format!("{v}"));
        Ok(())
    }
    fn serialize_char(self, v: char) -> JRes<()> {
        let mut buf = [0u8; 4];
        self.serialize_str(v.encode_utf8(&mut buf))
    }
    fn serialize_str(self, v: &str) -> JRes<()> {
        self.push_escaped(v);
        Ok(())
    }
    fn serialize_bytes(self, v: &[u8]) -> JRes<()> {
        let mut seq = self.serialize_seq(Some(v.len()))?;
        for b in v {
            seq.serialize_element(b)?;
        }
        seq.end()
    }
    fn serialize_none(self) -> JRes<()> {
        self.out.push_str("null");
        Ok(())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, v: &T) -> JRes<()> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> JRes<()> {
        self.out.push_str("null");
        Ok(())
    }
    fn serialize_unit_struct(self, _n: &'static str) -> JRes<()> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(self, _n: &'static str, _i: u32, variant: &'static str) -> JRes<()> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _n: &'static str, v: &T) -> JRes<()> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _n: &'static str,
        _i: u32,
        variant: &'static str,
        v: &T,
    ) -> JRes<()> {
        self.out.push('{');
        self.push_escaped(variant);
        self.out.push(':');
        v.serialize(&mut *self)?;
        self.out.push('}');
        Ok(())
    }
    fn serialize_seq(self, _len: Option<usize>) -> JRes<SeqSer<'a>> {
        self.out.push('[');
        Ok(SeqSer { s: self, first: true })
    }
    fn serialize_tuple(self, len: usize) -> JRes<SeqSer<'a>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _n: &'static str, len: usize) -> JRes<SeqSer<'a>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _n: &'static str,
        _i: u32,
        variant: &'static str,
        _len: usize,
    ) -> JRes<TupleVarSer<'a>> {
        self.out.push('{');
        self.push_escaped(variant);
        self.out.push_str(":[");
        Ok(TupleVarSer { s: self, first: true })
    }
    fn serialize_map(self, _len: Option<usize>) -> JRes<MapSer<'a>> {
        self.out.push('{');
        Ok(MapSer { s: self, first: true })
    }
    fn serialize_struct(self, _n: &'static str, len: usize) -> JRes<MapSer<'a>> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _n: &'static str,
        _i: u32,
        variant: &'static str,
        _len: usize,
    ) -> JRes<StructVarSer<'a>> {
        self.out.push('{');
        self.push_escaped(variant);
        self.out.push_str(":{");
        Ok(StructVarSer { s: self, first: true })
    }
}

struct SeqSer<'a> {
    s: &'a mut JsonSer,
    first: bool,
}
impl<'a> SerializeSeq for SeqSer<'a> {
    type Ok = ();
    type Error = JsonErr;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> JRes<()> {
        if !self.first { self.s.out.push(','); }
        self.first = false;
        v.serialize(&mut *self.s)
    }
    fn end(self) -> JRes<()> { self.s.out.push(']'); Ok(()) }
}
impl<'a> ser::SerializeTuple for SeqSer<'a> {
    type Ok = ();
    type Error = JsonErr;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> JRes<()> {
        SerializeSeq::serialize_element(self, v)
    }
    fn end(self) -> JRes<()> { SerializeSeq::end(self) }
}
impl<'a> ser::SerializeTupleStruct for SeqSer<'a> {
    type Ok = ();
    type Error = JsonErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> JRes<()> {
        SerializeSeq::serialize_element(self, v)
    }
    fn end(self) -> JRes<()> { SerializeSeq::end(self) }
}

struct TupleVarSer<'a> {
    s: &'a mut JsonSer,
    first: bool,
}
impl<'a> ser::SerializeTupleVariant for TupleVarSer<'a> {
    type Ok = ();
    type Error = JsonErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> JRes<()> {
        if !self.first { self.s.out.push(','); }
        self.first = false;
        v.serialize(&mut *self.s)
    }
    fn end(self) -> JRes<()> { self.s.out.push_str("]}"); Ok(()) }
}

struct MapSer<'a> {
    s: &'a mut JsonSer,
    first: bool,
}
impl<'a> SerializeMap for MapSer<'a> {
    type Ok = ();
    type Error = JsonErr;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, k: &T) -> JRes<()> {
        if !self.first { self.s.out.push(','); }
        self.first = false;
        k.serialize(&mut *self.s)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, v: &T) -> JRes<()> {
        self.s.out.push(':');
        v.serialize(&mut *self.s)
    }
    fn end(self) -> JRes<()> { self.s.out.push('}'); Ok(()) }
}
impl<'a> ser::SerializeStruct for MapSer<'a> {
    type Ok = ();
    type Error = JsonErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, k: &'static str, v: &T) -> JRes<()> {
        SerializeMap::serialize_key(self, k)?;
        SerializeMap::serialize_value(self, v)
    }
    fn end(self) -> JRes<()> { SerializeMap::end(self) }
}

struct StructVarSer<'a> {
    s: &'a mut JsonSer,
    first: bool,
}
impl<'a> ser::SerializeStructVariant for StructVarSer<'a> {
    type Ok = ();
    type Error = JsonErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, k: &'static str, v: &T) -> JRes<()> {
        if !self.first { self.s.out.push(','); }
        self.first = false;
        self.s.push_escaped(k);
        self.s.out.push(':');
        v.serialize(&mut *self.s)
    }
    fn end(self) -> JRes<()> { self.s.out.push_str("}}"); Ok(()) }
}

struct JsonDe<'de> {
    input: &'de str,
}

impl<'de> JsonDe<'de> {
    fn new(input: &'de str) -> Self {
        Self { input }
    }
    fn skip_ws(&mut self) {
        self.input = self.input.trim_start_matches(|c: char| c.is_ascii_whitespace());
    }
    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.input.chars().next()
    }
    fn expect_char(&mut self, ch: char) -> JRes<()> {
        self.skip_ws();
        if let Some(rest) = self.input.strip_prefix(ch) {
            self.input = rest;
            Ok(())
        } else {
            Err(JsonErr(format!("expected '{ch}' near `{}`", &self.input[..self.input.len().min(16)])))
        }
    }
    fn parse_string(&mut self) -> JRes<String> {
        self.expect_char('"')?;
        let mut out = String::new();
        let mut chars = self.input.char_indices();
        while let Some((idx, ch)) = chars.next() {
            match ch {
                '"' => {
                    self.input = &self.input[idx + 1..];
                    return Ok(out);
                }
                '\\' => {
                    let (_, esc) = chars.next().ok_or_else(|| JsonErr("unterminated escape".into()))?;
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        other => return Err(JsonErr(format!("bad escape \\{other}"))),
                    }
                }
                c => out.push(c),
            }
        }
        Err(JsonErr("unterminated string".into()))
    }
    fn parse_number_str(&mut self) -> JRes<&'de str> {
        self.skip_ws();
        let bytes = self.input.as_bytes();
        let mut end = 0;
        while end < bytes.len()
            && (bytes[end].is_ascii_digit()
                || matches!(bytes[end], b'-' | b'+' | b'.' | b'e' | b'E'))
        {
            end += 1;
        }
        if end == 0 {
            return Err(JsonErr("expected number".into()));
        }
        let s = &self.input[..end];
        self.input = &self.input[end..];
        Ok(s)
    }
    fn parse_bool(&mut self) -> JRes<bool> {
        self.skip_ws();
        if let Some(rest) = self.input.strip_prefix("true") {
            self.input = rest;
            Ok(true)
        } else if let Some(rest) = self.input.strip_prefix("false") {
            self.input = rest;
            Ok(false)
        } else {
            Err(JsonErr("expected bool".into()))
        }
    }
    fn parse_null(&mut self) -> JRes<()> {
        self.skip_ws();
        if let Some(rest) = self.input.strip_prefix("null") {
            self.input = rest;
            Ok(())
        } else {
            Err(JsonErr("expected null".into()))
        }
    }
}

impl<'de, 'a> de::Deserializer<'de> for &'a mut JsonDe<'de> {
    type Error = JsonErr;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        match self.peek() {
            Some('n') => self.deserialize_unit(visitor),
            Some('t') | Some('f') => self.deserialize_bool(visitor),
            Some('"') => self.deserialize_string(visitor),
            Some('[') => self.deserialize_seq(visitor),
            Some('{') => self.deserialize_map(visitor),
            Some(c) if c == '-' || c.is_ascii_digit() => {
                let num = self.parse_number_str()?;
                if num.contains(['.', 'e', 'E']) {
                    let v: f64 = num.parse().map_err(|_| JsonErr(format!("bad f64 `{num}`")))?;
                    visitor.visit_f64(v)
                } else if num.starts_with('-') {
                    let v: i64 = num.parse().map_err(|_| JsonErr(format!("bad i64 `{num}`")))?;
                    visitor.visit_i64(v)
                } else {
                    let v: u64 = num.parse().map_err(|_| JsonErr(format!("bad u64 `{num}`")))?;
                    visitor.visit_u64(v)
                }
            }
            other => Err(JsonErr(format!("unexpected token {other:?}"))),
        }
    }
    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        visitor.visit_bool(self.parse_bool()?)
    }
    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_i8(s.parse().map_err(|_| JsonErr(format!("bad i8 `{s}`")))?)
    }
    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_i16(s.parse().map_err(|_| JsonErr(format!("bad i16 `{s}`")))?)
    }
    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_i32(s.parse().map_err(|_| JsonErr(format!("bad i32 `{s}`")))?)
    }
    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_i64(s.parse().map_err(|_| JsonErr(format!("bad i64 `{s}`")))?)
    }
    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_u8(s.parse().map_err(|_| JsonErr(format!("bad u8 `{s}`")))?)
    }
    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_u16(s.parse().map_err(|_| JsonErr(format!("bad u16 `{s}`")))?)
    }
    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_u32(s.parse().map_err(|_| JsonErr(format!("bad u32 `{s}`")))?)
    }
    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_u64(s.parse().map_err(|_| JsonErr(format!("bad u64 `{s}`")))?)
    }
    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_f32(s.parse().map_err(|_| JsonErr(format!("bad f32 `{s}`")))?)
    }
    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_number_str()?;
        visitor.visit_f64(s.parse().map_err(|_| JsonErr(format!("bad f64 `{s}`")))?)
    }
    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        let s = self.parse_string()?;
        let mut chars = s.chars();
        let ch = chars.next().ok_or_else(|| JsonErr("empty char".into()))?;
        if chars.next().is_some() {
            return Err(JsonErr("multi-char string".into()));
        }
        visitor.visit_char(ch)
    }
    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        visitor.visit_string(self.parse_string()?)
    }
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        visitor.visit_string(self.parse_string()?)
    }
    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        self.deserialize_seq(visitor)
    }
    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        self.deserialize_seq(visitor)
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        if self.peek() == Some('n') {
            self.parse_null()?;
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        self.parse_null()?;
        visitor.visit_unit()
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(self, _n: &'static str, visitor: V) -> JRes<V::Value> {
        self.deserialize_unit(visitor)
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _n: &'static str, visitor: V) -> JRes<V::Value> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        self.expect_char('[')?;
        let val = visitor.visit_seq(CommaSeq { de: self, first: true })?;
        self.expect_char(']')?;
        Ok(val)
    }
    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> JRes<V::Value> {
        self.deserialize_seq(visitor)
    }
    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _n: &'static str,
        _len: usize,
        visitor: V,
    ) -> JRes<V::Value> {
        self.deserialize_seq(visitor)
    }
    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        self.expect_char('{')?;
        let val = visitor.visit_map(CommaMap { de: self, first: true })?;
        self.expect_char('}')?;
        Ok(val)
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _n: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> JRes<V::Value> {
        self.deserialize_map(visitor)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _n: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> JRes<V::Value> {
        match self.peek() {
            Some('"') => visitor.visit_enum(UnitEnum { de: self }),
            Some('{') => {
                self.expect_char('{')?;
                let val = visitor.visit_enum(ObjEnum { de: self })?;
                self.expect_char('}')?;
                Ok(val)
            }
            other => Err(JsonErr(format!("expected enum, got {other:?}"))),
        }
    }
    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        self.deserialize_string(visitor)
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> JRes<V::Value> {
        struct SkipVisitor;
        impl<'de> Visitor<'de> for SkipVisitor {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_bool<E>(self, _: bool) -> core::result::Result<(), E> { Ok(()) }
            fn visit_i64<E>(self, _: i64) -> core::result::Result<(), E> { Ok(()) }
            fn visit_u64<E>(self, _: u64) -> core::result::Result<(), E> { Ok(()) }
            fn visit_f64<E>(self, _: f64) -> core::result::Result<(), E> { Ok(()) }
            fn visit_str<E>(self, _: &str) -> core::result::Result<(), E> { Ok(()) }
            fn visit_string<E>(self, _: String) -> core::result::Result<(), E> { Ok(()) }
            fn visit_unit<E>(self) -> core::result::Result<(), E> { Ok(()) }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> core::result::Result<(), A::Error> {
                while let Some(()) = seq.next_element()? {}
                Ok(())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> core::result::Result<(), A::Error> {
                while let Some(((), ())) = map.next_entry()? {}
                Ok(())
            }
        }
        self.deserialize_any(SkipVisitor)?;
        visitor.visit_unit()
    }
}

struct CommaSeq<'a, 'de> {
    de: &'a mut JsonDe<'de>,
    first: bool,
}
impl<'de, 'a> SeqAccess<'de> for CommaSeq<'a, 'de> {
    type Error = JsonErr;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> JRes<Option<T::Value>> {
        if self.de.peek() == Some(']') {
            return Ok(None);
        }
        if !self.first {
            self.de.expect_char(',')?;
        }
        self.first = false;
        seed.deserialize(&mut *self.de).map(Some)
    }
}

struct CommaMap<'a, 'de> {
    de: &'a mut JsonDe<'de>,
    first: bool,
}
impl<'de, 'a> MapAccess<'de> for CommaMap<'a, 'de> {
    type Error = JsonErr;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> JRes<Option<K::Value>> {
        if self.de.peek() == Some('}') {
            return Ok(None);
        }
        if !self.first {
            self.de.expect_char(',')?;
        }
        self.first = false;
        seed.deserialize(&mut *self.de).map(Some)
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> JRes<V::Value> {
        self.de.expect_char(':')?;
        seed.deserialize(&mut *self.de)
    }
}

struct UnitEnum<'a, 'de> {
    de: &'a mut JsonDe<'de>,
}
impl<'de, 'a> EnumAccess<'de> for UnitEnum<'a, 'de> {
    type Error = JsonErr;
    type Variant = UnitOnly;
    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> JRes<(V::Value, Self::Variant)> {
        let v = seed.deserialize(self.de)?;
        Ok((v, UnitOnly))
    }
}
struct UnitOnly;
impl<'de> VariantAccess<'de> for UnitOnly {
    type Error = JsonErr;
    fn unit_variant(self) -> JRes<()> { Ok(()) }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _: T) -> JRes<T::Value> {
        Err(JsonErr("expected unit variant".into()))
    }
    fn tuple_variant<V: Visitor<'de>>(self, _: usize, _: V) -> JRes<V::Value> {
        Err(JsonErr("expected unit variant".into()))
    }
    fn struct_variant<V: Visitor<'de>>(self, _: &'static [&'static str], _: V) -> JRes<V::Value> {
        Err(JsonErr("expected unit variant".into()))
    }
}

struct ObjEnum<'a, 'de> {
    de: &'a mut JsonDe<'de>,
}
impl<'de, 'a> EnumAccess<'de> for ObjEnum<'a, 'de> {
    type Error = JsonErr;
    type Variant = Self;
    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> JRes<(V::Value, Self::Variant)> {
        let v = seed.deserialize(&mut *self.de)?;
        self.de.expect_char(':')?;
        Ok((v, self))
    }
}
impl<'de, 'a> VariantAccess<'de> for ObjEnum<'a, 'de> {
    type Error = JsonErr;
    fn unit_variant(self) -> JRes<()> {
        Err(JsonErr("expected non-unit variant".into()))
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> JRes<T::Value> {
        seed.deserialize(self.de)
    }
    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> JRes<V::Value> {
        de::Deserializer::deserialize_seq(self.de, visitor)
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> JRes<V::Value> {
        de::Deserializer::deserialize_map(self.de, visitor)
    }
}

fn to_json<T: Serialize>(value: &T) -> JRes<String> {
    let mut s = JsonSer { out: String::new() };
    value.serialize(&mut s)?;
    Ok(s.out)
}

fn from_json<T: DeserializeOwned>(raw: &str) -> JRes<T> {
    let mut d = JsonDe::new(raw);
    let val = T::deserialize(&mut d)?;
    d.skip_ws();
    if !d.input.is_empty() {
        return Err(JsonErr(format!("trailing bytes: `{}`", d.input)));
    }
    Ok(val)
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Meta {
    #[serde(rename = "display_name")]
    name: String,
    active: bool,
    ratio_f32: f32,
    ratio_f64: f64,
    #[serde(default)]
    revision: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum Event {
    Ping,
    Code(i32),
    Pair(u8, i64),
    Detail { label: String, count: u64 },
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "kind")]
enum Action {
    Noop,
    Scale { factor: i32, bias: i64 },
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Envelope {
    #[serde(rename = "id_i8")]
    small_neg: i8,
    big_u64: u64,
    meta: Meta,
    tags: Vec<String>,
    events: Vec<Event>,
    action: Action,
    scores: BTreeMap<String, i32>,
    #[serde(default)]
    fallback: bool,
}

fn main() {
    println!("anyhow_ok={}", run_anyhow_flow(7).unwrap());
    println!("anyhow_bail={}", run_anyhow_flow(0).unwrap_err());
    println!("anyhow_ensure={}", run_anyhow_flow(99).unwrap_err());
    let err = run_anyhow_flow(-13).unwrap_err();
    let chain = err
        .chain()
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join(" -> ");
    let downcast = err
        .downcast_ref::<CustomErr>()
        .map(|c| format!("{}:{}", c.tag, c.code));
    println!("anyhow_disp={err}");
    println!("anyhow_dbg={err:?}");
    println!("anyhow_chain={chain}");
    println!("anyhow_downcast={downcast:?}");

    let mut scores = BTreeMap::new();
    scores.insert("alpha".to_owned(), 10);
    scores.insert("beta".to_owned(), -25);
    scores.insert("gamma".to_owned(), 42);

    let env = Envelope {
        small_neg: -7,
        big_u64: 9_007_199_254_740_993,
        meta: Meta {
            name: "wave6\n\"serde\"".to_owned(),
            active: true,
            ratio_f32: 1.5,
            ratio_f64: 3.25,
            revision: 6,
            note: None,
        },
        tags: vec!["rust".to_owned(), "ssa".to_owned(), "derive".to_owned()],
        events: vec![
            Event::Ping,
            Event::Code(-404),
            Event::Pair(250, -123_456_789),
            Event::Detail {
                label: "ok".to_owned(),
                count: 77,
            },
        ],
        action: Action::Scale {
            factor: 4,
            bias: -11,
        },
        scores,
        fallback: true,
    };

    let json = to_json(&env).expect("serialize envelope");
    assert!(json.contains("\"display_name\""), "rename missing: {json}");
    assert!(!json.contains("\"note\""), "skip_serializing_if failed: {json}");
    println!("json={json}");

    let roundtrip: Envelope = from_json(&json).expect("deserialize envelope");
    assert_eq!(roundtrip, env, "roundtrip mismatch");
    println!("roundtrip_eq=true");

    let partial = r#"{"display_name":"def","active":false,"ratio_f32":0.5,"ratio_f64":2.5,"note":"present"}"#;
    let m: Meta = from_json(partial).expect("deserialize partial meta");
    assert_eq!(m.revision, 0);
    assert_eq!(m.note.as_deref(), Some("present"));
    println!("partial_meta={} rev={} note={:?}", m.name, m.revision, m.note);

    let noop_json = to_json(&Action::Noop).expect("serialize Action::Noop");
    let roundtrip_noop: Action = from_json(&noop_json).expect("deserialize Action::Noop");
    assert_eq!(roundtrip_noop, Action::Noop, "Action::Noop roundtrip mismatch");
    println!("noop_json={noop_json}");
}
"##,
    );
    Some(tmp)
}

fn count_allocas_in_dir(dir: &Path) -> usize {
    fs::read_dir(dir)
        .expect("read ir dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("ll"))
        .map(|p| {
            fs::read_to_string(p)
                .expect("read ll")
                .lines()
                .filter(|l| l.contains(" = alloca "))
                .count()
        })
        .sum()
}

fn run_serde_anyhow_cargo(
    ws_root: &Path,
    label: &str,
    target_dir: &Path,
    release: bool,
    rustflags: &str,
    ir_dir: Option<&Path>,
    disable_ssa_opt: Option<&str>,
) {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(ws_root)
        .args([NIGHTLY_TOOLCHAIN, "build", "--offline"]);
    if release {
        cmd.arg("--release");
    }
    cmd.args(["--target", HOST_TRIPLE, "--target-dir"])
        .arg(target_dir)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS", rustflags);
    if let Some(dir) = ir_dir {
        cmd.env("UTINY_CG_DUMP_IR_DIR", dir);
    } else {
        cmd.env_remove("UTINY_CG_DUMP_IR_DIR");
    }
    if let Some(val) = disable_ssa_opt {
        cmd.env("UTINY_CG_DISABLE_SSA_OPT", val);
    } else {
        cmd.env_remove("UTINY_CG_DISABLE_SSA_OPT");
    }
    let out = cmd.output().expect("spawn cargo build");
    assert!(
        out.status.success(),
        "{label} cargo build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn test_v2_w6_rustcg_01_external_serde_derive_and_anyhow_debug_release() {
    let Some(tmp) = setup_serde_anyhow_app("w6d-serde-anyhow", "TEST-V2-W6-RUSTCG-01") else {
        return;
    };
    let ws_root = &tmp.0;
    let ir_debug_dir = tmp.path("utiny_ir_debug");
    let ir_release_dir = tmp.path("utiny_ir_release");
    fs::create_dir_all(&ir_debug_dir).expect("create debug ir dir");
    fs::create_dir_all(&ir_release_dir).expect("create release ir dir");
    let so = plugin_so_path();
    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());

    let stock_dbg_dir = tmp.path("target_stock_debug");
    let utiny_dbg_dir = tmp.path("target_utiny_debug");
    let stock_rel_dir = tmp.path("target_stock_release");
    let utiny_rel_dir = tmp.path("target_utiny_release");

    run_serde_anyhow_cargo(
        ws_root,
        "stock_debug",
        &stock_dbg_dir,
        false,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_debug",
        &utiny_dbg_dir,
        false,
        &utiny_rustflags,
        Some(&ir_debug_dir),
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "stock_release",
        &stock_rel_dir,
        true,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_release",
        &utiny_rel_dir,
        true,
        &utiny_rustflags,
        Some(&ir_release_dir),
        None,
    );

    // Note: total_allocas reflects combined `rustc --release` MIR optimizations
    // and `utiny-ir` `optimize_ssa(..., 3)`; see `test_v2_w7_opt_rust_01` for isolation.
    for (mode, ir_dir) in [("debug", &ir_debug_dir), ("release", &ir_release_dir)] {
        let dumped_ll: Vec<String> = fs::read_dir(ir_dir)
            .expect("read ir dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".ll"))
            .collect();
        for krate in ["anyhow.", "serde_core.", "serde.", "w6d_ext_app."] {
            assert!(
                dumped_ll.iter().any(|n| n.starts_with(krate)),
                "expected {mode} rustc_codegen_utiny IR dump for `{krate}`, got {dumped_ll:?}"
            );
        }
        println!(
            "dumped_{mode}_ll_count={} total_allocas={}",
            dumped_ll.len(),
            count_allocas_in_dir(ir_dir)
        );
    }

    let stock_dbg_bin = stock_dbg_dir.join(HOST_TRIPLE).join("debug/w6d_ext_app");
    let utiny_dbg_bin = utiny_dbg_dir.join(HOST_TRIPLE).join("debug/w6d_ext_app");
    let stock_rel_bin = stock_rel_dir.join(HOST_TRIPLE).join("release/w6d_ext_app");
    let utiny_rel_bin = utiny_rel_dir.join(HOST_TRIPLE).join("release/w6d_ext_app");

    let run_bin = |label: &str, bin: &Path| -> Vec<u8> {
        let out = run_with_timeout(bin, 15).expect("run binary");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{label} failed: status={:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stdout.is_empty(), "{label} produced empty stdout");
        out.stdout
    };

    let s_dbg = run_bin("stock_debug", &stock_dbg_bin);
    let u_dbg = run_bin("utiny_debug", &utiny_dbg_bin);
    let s_rel = run_bin("stock_release", &stock_rel_bin);
    let u_rel = run_bin("utiny_release", &utiny_rel_bin);

    assert_eq!(
        u_dbg,
        s_dbg,
        "debug BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_dbg),
        String::from_utf8_lossy(&u_dbg)
    );
    assert_eq!(
        u_rel,
        s_rel,
        "release BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_rel),
        String::from_utf8_lossy(&u_rel)
    );
    assert_eq!(
        u_dbg,
        u_rel,
        "debug vs release BYTE_IDENTICAL mismatch!\ndebug:\n{}\nrelease:\n{}",
        String::from_utf8_lossy(&u_dbg),
        String::from_utf8_lossy(&u_rel)
    );
    println!("w6d_rustcg_stdout_bytes={}", u_rel.len());
}

// TEST-V2-W7-OPT-ATTR-01
#[test]
fn test_v2_w7_opt_rust_01_isolated_utiny_ir_sroa_mem2reg_attribution() {
    let Some(tmp) = setup_serde_anyhow_app("w7b-rust-iso-attr", "TEST-V2-W7-OPT-ATTR-01") else {
        return;
    };
    let ws_root = &tmp.0;
    let ir_no_opt_dir = tmp.path("utiny_ir_no_ssa_opt");
    let ir_opt_dir = tmp.path("utiny_ir_ssa_opt");
    fs::create_dir_all(&ir_no_opt_dir).expect("create no-opt ir dir");
    fs::create_dir_all(&ir_opt_dir).expect("create opt ir dir");

    let so = plugin_so_path();
    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());
    let no_opt_dir = tmp.path("target_utiny_no_ssa_opt");
    let opt_dir = tmp.path("target_utiny_ssa_opt");

    run_serde_anyhow_cargo(
        ws_root,
        "utiny_release_no_ssa_opt",
        &no_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_no_opt_dir),
        Some("1"),
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_release_ssa_opt",
        &opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_opt_dir),
        Some("0"),
    );

    let no_opt_allocas = count_allocas_in_dir(&ir_no_opt_dir);
    let opt_allocas = count_allocas_in_dir(&ir_opt_dir);
    let delta = no_opt_allocas as isize - opt_allocas as isize;
    println!(
        "w7b_rust_iso_no_opt_allocas={no_opt_allocas} w7b_rust_iso_opt_allocas={opt_allocas} delta={delta}"
    );
    assert!(
        opt_allocas < no_opt_allocas,
        "expected isolated utiny-ir optimization to reduce allocas on identical rustc --release MIR (opt={opt_allocas}, no_opt={no_opt_allocas})"
    );

    let no_opt_bin = no_opt_dir.join(HOST_TRIPLE).join("release/w6d_ext_app");
    let opt_bin = opt_dir.join(HOST_TRIPLE).join("release/w6d_ext_app");
    let r_no_opt = run_with_timeout(&no_opt_bin, 15).expect("run no-ssa-opt binary");
    let r_opt = run_with_timeout(&opt_bin, 15).expect("run ssa-opt binary");
    assert_eq!(r_no_opt.status.code(), Some(0));
    assert_eq!(r_opt.status.code(), Some(0));
    assert!(!r_opt.stdout.is_empty());
    assert_eq!(
        r_opt.stdout,
        r_no_opt.stdout,
        "isolated SSA opt BYTE_IDENTICAL mismatch!\nno_opt:\n{}\nopt:\n{}",
        String::from_utf8_lossy(&r_no_opt.stdout),
        String::from_utf8_lossy(&r_opt.stdout)
    );
}

fn find_registry_crate(name_ver: &str) -> Option<PathBuf> {
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/opt/cargo"));
    let src_root = cargo_home.join("registry/src");
    let entries = fs::read_dir(src_root).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join(name_ver);
        if candidate.join("Cargo.toml").is_file() {
            return Some(candidate);
        }
    }
    None
}

fn setup_serde_json_app(tag: &str, test_id: &str) -> Option<TempDir> {
    let corpus_dir = std::env::var_os("UTINY_CORPUS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/utiny-corpus"));
    let serde_dir = corpus_dir.join("rust/serde/serde");
    let serde_core_dir = corpus_dir.join("rust/serde/serde_core");
    let serde_derive_dir = corpus_dir.join("rust/serde/serde_derive");
    let Some(serde_json_dir) = find_registry_crate("serde_json-1.0.157") else {
        eprintln!("SKIP {test_id}: missing cached serde_json-1.0.157");
        return None;
    };
    let Some(itoa_dir) = find_registry_crate("itoa-1.0.19") else {
        eprintln!("SKIP {test_id}: missing cached itoa-1.0.19");
        return None;
    };
    let Some(zmij_dir) = find_registry_crate("zmij-1.0.23") else {
        eprintln!("SKIP {test_id}: missing cached zmij-1.0.23");
        return None;
    };
    let Some(memchr_dir) = find_registry_crate("memchr-2.8.4") else {
        eprintln!("SKIP {test_id}: missing cached memchr-2.8.4");
        return None;
    };
    if !serde_dir.join("Cargo.toml").is_file()
        || !serde_core_dir.join("Cargo.toml").is_file()
        || !serde_derive_dir.join("Cargo.toml").is_file()
    {
        eprintln!(
            "SKIP {test_id}: missing external serde corpus crates under {}",
            corpus_dir.display()
        );
        return None;
    }

    let tmp = TempDir::new(tag);
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "w8d_serde_json_app"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = {{ path = "{}", features = ["std", "derive"] }}
serde_json = {{ path = "{}", features = ["std"] }}

[patch.crates-io]
serde_core = {{ path = "{}" }}
serde_derive = {{ path = "{}" }}
itoa = {{ path = "{}" }}
zmij = {{ path = "{}" }}
memchr = {{ path = "{}" }}
"#,
        serde_dir.display(),
        serde_json_dir.display(),
        serde_core_dir.display(),
        serde_derive_dir.display(),
        itoa_dir.display(),
        zmij_dir.display(),
        memchr_dir.display(),
    );
    tmp.write("Cargo.toml", &cargo_toml);
    tmp.write(
        "src/main.rs",
        r##"use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "kind")]
enum Op {
    Ping,
    Scale { factor: i64, offset: f64 },
    Label { text: String },
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Record {
    name: String,
    min_i64: i64,
    max_u64: u64,
    neg_int: i64,
    floats: Vec<f64>,
    note: Option<String>,
    ops: Vec<Op>,
    meta: BTreeMap<String, i32>,
}

fn main() {
    let mut meta = BTreeMap::new();
    meta.insert("alpha".to_owned(), 10);
    meta.insert("beta".to_owned(), -25);
    meta.insert("gamma".to_owned(), 42);

    let rec = Record {
        name: "quote:\" slash:\\ nl:\n tab:\t utf8:中文🦀".to_owned(),
        min_i64: i64::MIN,
        max_u64: u64::MAX,
        neg_int: -123_456_789,
        floats: vec![3.25, -0.125, 1e12, 0.0],
        note: Some("present".to_owned()),
        ops: vec![
            Op::Ping,
            Op::Scale {
                factor: 7,
                offset: -0.125,
            },
            Op::Label {
                text: "escaped\n\"ok\"\\中文🦀".to_owned(),
            },
        ],
        meta,
    };

    let compact = serde_json::to_string(&rec).expect("to_string");
    let pretty = serde_json::to_string_pretty(&rec).expect("to_string_pretty");
    let from_s: Record = serde_json::from_str(&compact).expect("from_str");
    let from_b: Record = serde_json::from_slice(pretty.as_bytes()).expect("from_slice");
    assert_eq!(from_s, rec);
    assert_eq!(from_b, rec);
    println!("compact={compact}");
    println!("pretty_len={}", pretty.len());
    println!("roundtrip_eq=true");

    let mut dyn_val: Value = json!({
        "title": "utiny",
        "nums": [1, 2, 3],
        "nested": { "flag": true, "empty": null }
    });
    dyn_val["nums"].as_array_mut().unwrap().push(json!(4));
    dyn_val["nested"]["added"] = json!("中文🦀");
    dyn_val["extreme"] = json!([i64::MIN, u64::MAX, 3.25, -0.125, 1e12]);
    let dyn_s = serde_json::to_string(&dyn_val).expect("dyn to_string");
    let dyn_back: Value = serde_json::from_slice(dyn_s.as_bytes()).expect("dyn from_slice");
    assert_eq!(dyn_back, dyn_val);
    println!("dyn={dyn_s}");

    let mut padded = Vec::from(br#"                                        "#.as_slice());
    padded.extend_from_slice(r#"{"needle":"found\t\"ok\"\\中文🦀","val":99}"#.as_bytes());
    let hit: Value = serde_json::from_slice(&padded).expect("from_slice memchr");
    println!("needle={} val={}", hit["needle"], hit["val"]);

    let err_syntax = serde_json::from_str::<Value>("{\"a\": [1, 2,]}").unwrap_err();
    let err_eof = serde_json::from_str::<Value>("{\"a\": [1, 2").unwrap_err();
    println!(
        "err_syntax=syn:{}:eof:{}:l{}:c{}",
        err_syntax.is_syntax(),
        err_syntax.is_eof(),
        err_syntax.line(),
        err_syntax.column()
    );
    println!(
        "err_eof=syn:{}:eof:{}:l{}:c{}",
        err_eof.is_syntax(),
        err_eof.is_eof(),
        err_eof.line(),
        err_eof.column()
    );
}
"##,
    );
    Some(tmp)
}

// TEST-V2-W8-RUST-01
#[test]
fn test_v2_w8_rust_01_external_serde_json_debug_release_differential() {
    let Some(tmp) = setup_serde_json_app("w8d-serde-json", "TEST-V2-W8-RUST-01") else {
        return;
    };
    let ws_root = &tmp.0;
    let ir_debug_dir = tmp.path("utiny_ir_debug");
    let ir_release_dir = tmp.path("utiny_ir_release");
    let ir_iso_no_opt_dir = tmp.path("utiny_ir_iso_no_opt");
    let ir_iso_opt_dir = tmp.path("utiny_ir_iso_opt");
    for d in [
        &ir_debug_dir,
        &ir_release_dir,
        &ir_iso_no_opt_dir,
        &ir_iso_opt_dir,
    ] {
        fs::create_dir_all(d).expect("create ir dir");
    }

    let so = plugin_so_path();
    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());

    let stock_dbg_dir = tmp.path("target_stock_debug");
    let utiny_dbg_dir = tmp.path("target_utiny_debug");
    let stock_rel_dir = tmp.path("target_stock_release");
    let utiny_rel_dir = tmp.path("target_utiny_release");
    let iso_no_opt_dir = tmp.path("target_iso_no_opt");
    let iso_opt_dir = tmp.path("target_iso_opt");

    run_serde_anyhow_cargo(
        ws_root,
        "stock_debug",
        &stock_dbg_dir,
        false,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_debug",
        &utiny_dbg_dir,
        false,
        &utiny_rustflags,
        Some(&ir_debug_dir),
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "stock_release",
        &stock_rel_dir,
        true,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_release",
        &utiny_rel_dir,
        true,
        &utiny_rustflags,
        Some(&ir_release_dir),
        None,
    );

    let mut debug_allocas = 0usize;
    let mut release_allocas = 0usize;
    for (mode, ir_dir) in [("debug", &ir_debug_dir), ("release", &ir_release_dir)] {
        let dumped_ll: Vec<String> = fs::read_dir(ir_dir)
            .expect("read ir dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".ll"))
            .collect();
        for krate in [
            "serde_json.",
            "itoa.",
            "zmij.",
            "memchr.",
            "serde.",
            "serde_core.",
            "w8d_serde_json_app.",
        ] {
            assert!(
                dumped_ll.iter().any(|n| n.starts_with(krate)),
                "expected {mode} rustc_codegen_utiny IR dump for `{krate}`, got {dumped_ll:?}"
            );
        }
        let allocas = count_allocas_in_dir(ir_dir);
        if mode == "debug" {
            debug_allocas = allocas;
        } else {
            release_allocas = allocas;
        }
    }

    let run_bin = |label: &str, bin: &Path| -> Vec<u8> {
        let out = run_with_timeout(bin, 15).expect("run binary");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{label} failed: status={:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stdout.is_empty(), "{label} produced empty stdout");
        out.stdout
    };

    let s_dbg = run_bin(
        "stock_debug",
        &stock_dbg_dir
            .join(HOST_TRIPLE)
            .join("debug/w8d_serde_json_app"),
    );
    let u_dbg = run_bin(
        "utiny_debug",
        &utiny_dbg_dir
            .join(HOST_TRIPLE)
            .join("debug/w8d_serde_json_app"),
    );
    let s_rel = run_bin(
        "stock_release",
        &stock_rel_dir
            .join(HOST_TRIPLE)
            .join("release/w8d_serde_json_app"),
    );
    let u_rel = run_bin(
        "utiny_release",
        &utiny_rel_dir
            .join(HOST_TRIPLE)
            .join("release/w8d_serde_json_app"),
    );

    assert_eq!(
        u_dbg,
        s_dbg,
        "serde_json debug BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_dbg),
        String::from_utf8_lossy(&u_dbg)
    );
    assert_eq!(
        u_rel,
        s_rel,
        "serde_json release BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_rel),
        String::from_utf8_lossy(&u_rel)
    );
    assert_eq!(
        u_dbg,
        u_rel,
        "serde_json debug vs release BYTE_IDENTICAL mismatch!\ndebug:\n{}\nrelease:\n{}",
        String::from_utf8_lossy(&u_dbg),
        String::from_utf8_lossy(&u_rel)
    );
    println!(
        "debug_allocas={debug_allocas} release_allocas={release_allocas} stdout_bytes={}",
        u_rel.len()
    );

    // Isolated utiny-ir SSA optimization attribution on identical rustc --release MIR.
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_iso_no_opt",
        &iso_no_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_no_opt_dir),
        Some("1"),
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_iso_opt",
        &iso_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_opt_dir),
        Some("0"),
    );
    let no_opt_allocas = count_allocas_in_dir(&ir_iso_no_opt_dir);
    let opt_allocas = count_allocas_in_dir(&ir_iso_opt_dir);
    let delta = no_opt_allocas as isize - opt_allocas as isize;
    println!(
        "serde_json_iso_no_opt_allocas={no_opt_allocas} serde_json_iso_opt_allocas={opt_allocas} delta={delta}"
    );
    assert!(
        opt_allocas < no_opt_allocas,
        "expected isolated utiny-ir optimization to reduce allocas on serde_json --release (opt={opt_allocas}, no_opt={no_opt_allocas})"
    );
    let r_no_opt = run_bin(
        "iso_no_opt",
        &iso_no_opt_dir
            .join(HOST_TRIPLE)
            .join("release/w8d_serde_json_app"),
    );
    let r_opt = run_bin(
        "iso_opt",
        &iso_opt_dir
            .join(HOST_TRIPLE)
            .join("release/w8d_serde_json_app"),
    );
    assert_eq!(
        r_opt,
        r_no_opt,
        "serde_json isolated SSA opt BYTE_IDENTICAL mismatch!\nno_opt:\n{}\nopt:\n{}",
        String::from_utf8_lossy(&r_no_opt),
        String::from_utf8_lossy(&r_opt)
    );
}

// TEST-V2-W8-8D-FIX-ASM-01
#[test]
fn test_v2_w8_8d_fix_inline_asm_flags_clobber_and_fail_closed() {
    let tmp = TempDir::new("w8d-fix-asm");
    let read_dumped_ir = |dir: &Path| -> String {
        let mut ir = String::new();
        for entry in fs::read_dir(dir).expect("read ir dir") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|s| s.to_str()) == Some("ll") {
                ir.push_str(&fs::read_to_string(&path).expect("read dumped ll"));
            }
        }
        assert!(
            !ir.is_empty(),
            "expected non-empty dumped .ll in {}",
            dir.display()
        );
        ir
    };

    // 1a. Default inline asm must emit ~{dirflag},~{fpsr},~{flags}.
    let default_src = tmp.write(
        "asm_default.rs",
        r#"use std::arch::asm;
#[unsafe(no_mangle)]
pub extern "C" fn barrier_default(mut x: u64) -> u64 {
    unsafe { asm!("/* barrier {0} */", inout(reg) x); }
    x
}
fn main() {
    println!("{}", barrier_default(42));
}
"#,
    );
    let default_ir_dir = tmp.path("ir_default");
    fs::create_dir_all(&default_ir_dir).expect("mkdir ir_default");
    let default_out = tmp.path("asm_default");
    let default_build = run_rustc_utiny(&default_src, &default_out, &[], Some(&default_ir_dir));
    assert!(
        default_build.status.success(),
        "default inline asm build failed:\n{}",
        String::from_utf8_lossy(&default_build.stderr)
    );
    let default_ir = read_dumped_ir(&default_ir_dir);
    assert!(
        default_ir.contains("~{dirflag},~{fpsr},~{flags}"),
        "expected default inline asm to emit ~{{dirflag}},~{{fpsr}},~{{flags}}, got IR:\n{default_ir}"
    );

    // 1b. options(preserves_flags) must omit ~{dirflag},~{fpsr},~{flags}.
    let pf_src = tmp.write(
        "asm_preserves_flags.rs",
        r#"use std::arch::asm;
#[unsafe(no_mangle)]
pub extern "C" fn barrier_pf(mut x: u64) -> u64 {
    unsafe { asm!("/* barrier {0} */", inout(reg) x, options(preserves_flags)); }
    x
}
fn main() {
    println!("{}", barrier_pf(42));
}
"#,
    );
    let pf_ir_dir = tmp.path("ir_pf");
    fs::create_dir_all(&pf_ir_dir).expect("mkdir ir_pf");
    let pf_out = tmp.path("asm_pf");
    let pf_build = run_rustc_utiny(&pf_src, &pf_out, &[], Some(&pf_ir_dir));
    assert!(
        pf_build.status.success(),
        "preserves_flags inline asm build failed:\n{}",
        String::from_utf8_lossy(&pf_build.stderr)
    );
    let pf_ir = read_dumped_ir(&pf_ir_dir);
    assert!(
        !pf_ir.contains("~{dirflag}") && !pf_ir.contains("~{fpsr}") && !pf_ir.contains("~{flags}"),
        "expected preserves_flags inline asm to omit flag clobbers, got IR:\n{pf_ir}"
    );

    // 2. options(raw) must fail closed.
    let raw_src = tmp.write(
        "asm_raw.rs",
        r#"use std::arch::asm;
fn main() {
    unsafe { asm!("/* raw */", options(raw)); }
}
"#,
    );
    let raw_build = run_rustc_utiny(&raw_src, &tmp.path("asm_raw"), &[], None);
    let raw_stderr = String::from_utf8_lossy(&raw_build.stderr);
    assert!(
        !raw_build.status.success() && raw_stderr.contains("InlineAsmOptions::RAW"),
        "expected options(raw) to fail closed mentioning InlineAsmOptions::RAW, status={:?}, stderr:\n{raw_stderr}",
        raw_build.status
    );

    // 3. options(may_unwind) must fail closed.
    let unwind_src = tmp.write(
        "asm_may_unwind.rs",
        r#"#![feature(asm_unwind)]
use std::arch::asm;
fn main() {
    unsafe { asm!("/* unwind */", options(may_unwind)); }
}
"#,
    );
    let unwind_build = run_rustc_utiny(&unwind_src, &tmp.path("asm_may_unwind"), &[], None);
    let unwind_stderr = String::from_utf8_lossy(&unwind_build.stderr);
    assert!(
        !unwind_build.status.success() && unwind_stderr.contains("InlineAsmOptions::MAY_UNWIND"),
        "expected options(may_unwind) to fail closed mentioning InlineAsmOptions::MAY_UNWIND, status={:?}, stderr:\n{unwind_stderr}",
        unwind_build.status
    );

    // 4. Mismatched inout(reg) x_u64 => y_u32 must fail closed.
    let mismatch_src = tmp.write(
        "asm_inout_mismatch.rs",
        r#"use std::arch::asm;
#[unsafe(no_mangle)]
pub extern "C" fn mismatch(x_u64: u64) -> u32 {
    let y_u32: u32;
    unsafe { asm!("/* mismatch {0} */", inout(reg) x_u64 => y_u32); }
    y_u32
}
fn main() {
    println!("{}", mismatch(7));
}
"#,
    );
    let mismatch_build = run_rustc_utiny(&mismatch_src, &tmp.path("asm_mismatch"), &[], None);
    let mismatch_stderr = String::from_utf8_lossy(&mismatch_build.stderr);
    assert!(
        !mismatch_build.status.success()
            && (mismatch_stderr.contains("incompatible types for asm inout argument")
                || mismatch_stderr.contains("mismatched InlineAsm InOut widths")),
        "expected mismatched inout widths to fail closed, status={:?}, stderr:\n{mismatch_stderr}",
        mismatch_build.status
    );

    // 5. Unknown template modifier must fail closed.
    let mod_src = tmp.write(
        "asm_bad_mod.rs",
        r#"use std::arch::asm;
#[unsafe(no_mangle)]
pub extern "C" fn bad_mod(mut x: u64) -> u64 {
    unsafe { asm!("/* {0:z} */", inout(reg) x); }
    x
}
fn main() {
    println!("{}", bad_mod(7));
}
"#,
    );
    let mod_build = run_rustc_utiny(&mod_src, &tmp.path("asm_bad_mod"), &[], None);
    let mod_stderr = String::from_utf8_lossy(&mod_build.stderr);
    assert!(
        !mod_build.status.success()
            && (mod_stderr.contains("invalid asm template modifier")
                || mod_stderr.contains("unsupported InlineAsm template modifier")),
        "expected unknown template modifier to fail closed, status={:?}, stderr:\n{mod_stderr}",
        mod_build.status
    );

    // 6. Discarded explicit x86 byte register out("al") _ must lower as i8.
    let byte_out_src = tmp.write(
        "asm_byte_out.rs",
        r#"use std::arch::asm;
#[unsafe(no_mangle)]
pub extern "C" fn clobber_al() {
    unsafe { asm!("mov al, 0", out("al") _, options(nostack, nomem, preserves_flags)); }
}
fn main() {
    clobber_al();
}
"#,
    );
    let byte_ir_dir = tmp.path("ir_byte_out");
    fs::create_dir_all(&byte_ir_dir).expect("mkdir ir_byte_out");
    let byte_build = run_rustc_utiny(
        &byte_out_src,
        &tmp.path("asm_byte_out"),
        &[],
        Some(&byte_ir_dir),
    );
    assert!(
        byte_build.status.success(),
        "explicit byte reg discarded out build failed:\n{}",
        String::from_utf8_lossy(&byte_build.stderr)
    );
    let byte_ir = read_dumped_ir(&byte_ir_dir);
    assert!(
        byte_ir.contains("call i8 asm") && byte_ir.contains("=&{al}"),
        "expected discarded out(\"al\") _ to emit call i8 asm with =&{{al}}, got IR:\n{byte_ir}"
    );
}

// TEST-V2-W8-8D-FIX-SIMD-DYLIB-01
#[test]
fn test_v2_w8_8d_fix_foreign_dylib_rejects_reachable_simd_helper() {
    let tmp = TempDir::new("w8d-fix-simd-dylib");
    let src = tmp.write(
        "simd_dylib_helper.rs",
        r#"#![feature(repr_simd)]
#[repr(simd)]
#[derive(Copy, Clone)]
pub struct U32x4([u32; 4]);

#[inline(never)]
fn private_simd_helper(x: U32x4) -> U32x4 {
    x
}

#[inline]
pub fn call_helper(a: [u32; 4]) -> [u32; 4] {
    let v = U32x4(a);
    let r = private_simd_helper(v);
    let mut out = [0u32; 4];
    unsafe {
        core::ptr::copy_nonoverlapping(
            (&r as *const U32x4).cast::<u32>(),
            out.as_mut_ptr(),
            4,
        );
    }
    out
}
"#,
    );
    let dylib_out = tmp.path("libsimd_dylib_helper.so");
    let dylib_build = run_rustc_utiny(&src, &dylib_out, &["--crate-type=dylib"], None);
    let dylib_stderr = String::from_utf8_lossy(&dylib_build.stderr);
    assert!(
        !dylib_build.status.success(),
        "expected --crate-type=dylib with reachable private SimdVector helper to be rejected, stderr:\n{dylib_stderr}"
    );
    assert!(
        dylib_stderr.contains("SimdVector"),
        "expected fatal diagnostic mentioning SimdVector for dylib reachable helper, got:\n{dylib_stderr}"
    );
    let rlib_out = tmp.path("libsimd_dylib_helper.rlib");
    let rlib_build = run_rustc_utiny(&src, &rlib_out, &["--crate-type=rlib"], None);
    assert!(
        rlib_build.status.success(),
        "expected homogeneous --crate-type=rlib with private !is_exported SIMD helper to succeed, stderr:\n{}",
        String::from_utf8_lossy(&rlib_build.stderr)
    );
}

fn require_registry_crate(name_ver: &str) -> PathBuf {
    find_registry_crate(name_ver).unwrap_or_else(|| {
        panic!("TEST-V2-W9-9C-RUST-01 requires cached offline crate `{name_ver}`")
    })
}

fn setup_blake3_crc32fast_app(tag: &str) -> TempDir {
    let blake3_dir = require_registry_crate("blake3-1.8.9");
    let crc32fast_dir = require_registry_crate("crc32fast-1.5.6");
    let arrayvec_dir = require_registry_crate("arrayvec-0.7.9");
    let cfg_if_dir = require_registry_crate("cfg-if-1.0.5");
    let cteq_dir = require_registry_crate("constant_time_eq-0.6.2");
    let cpufeatures_dir = require_registry_crate("cpufeatures-0.3.2");
    let cc_dir = require_registry_crate("cc-1.16.0");
    let find_msvc_dir = require_registry_crate("find-msvc-tools-0.1.18");
    let shlex_dir = require_registry_crate("shlex-2.0.1");
    let rustversion_dir = require_registry_crate("rustversion-1.0.23");
    let libc_dir = require_registry_crate("libc-0.2.191");

    let tmp = TempDir::new(tag);
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "w9c_hash_app"
version = "0.1.0"
edition = "2024"

[dependencies]
blake3 = {{ path = "{}", default-features = false, features = ["pure", "std"] }}
crc32fast = {{ path = "{}", default-features = true }}

[patch.crates-io]
arrayvec = {{ path = "{}" }}
cfg-if = {{ path = "{}" }}
constant_time_eq = {{ path = "{}" }}
cpufeatures = {{ path = "{}" }}
cc = {{ path = "{}" }}
find-msvc-tools = {{ path = "{}" }}
shlex = {{ path = "{}" }}
rustversion = {{ path = "{}" }}
libc = {{ path = "{}" }}
"#,
        blake3_dir.display(),
        crc32fast_dir.display(),
        arrayvec_dir.display(),
        cfg_if_dir.display(),
        cteq_dir.display(),
        cpufeatures_dir.display(),
        cc_dir.display(),
        find_msvc_dir.display(),
        shlex_dir.display(),
        rustversion_dir.display(),
        libc_dir.display(),
    );
    tmp.write("Cargo.toml", &cargo_toml);
    tmp.write(
        "src/main.rs",
        r#"fn make_payload(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15 ^ (len as u64);
    for _ in 0..len {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        out.push((state >> 32) as u8);
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn main() {
    let sizes = [0usize, 1, 63, 64, 1024, 4096, 16384];
    for &sz in &sizes {
        let data = make_payload(sz);
        let one_shot = blake3::hash(&data);

        let mut inc = blake3::Hasher::new();
        let mut pos = 0usize;
        let mut step = 1usize;
        while pos < data.len() {
            let end = (pos + step).min(data.len());
            inc.update(&data[pos..end]);
            pos = end;
            step = (step * 7 + 3) % 257 + 1;
        }
        let inc_hash = inc.finalize();
        assert_eq!(one_shot, inc_hash, "blake3 incremental mismatch for len={sz}");

        let crc_one = crc32fast::hash(&data);
        let mid = data.len() / 3;
        let mut c1 = crc32fast::Hasher::new();
        c1.update(&data[..mid]);
        let mut c2 = crc32fast::Hasher::new();
        c2.update(&data[mid..]);
        c1.combine(&c2);
        let crc_inc = c1.finalize();
        assert_eq!(crc_one, crc_inc, "crc32fast combine mismatch for len={sz}");

        println!("sz={sz} b3={} crc={crc_one:08x}", one_shot.to_hex());
    }

    let key_vec = make_payload(32);
    let key: [u8; 32] = key_vec.try_into().expect("32-byte key");
    let big = make_payload(16384);
    let mut keyed = blake3::Hasher::new_keyed(&key);
    keyed.update(&big);
    println!("keyed={}", keyed.finalize().to_hex());

    let mut derived = blake3::Hasher::new_derive_key("utiny-w9c-context");
    derived.update(&big[..4096]);
    let mut xof_64 = [0u8; 64];
    derived.finalize_xof().fill(&mut xof_64);
    println!("xof64={}", hex(&xof_64));
}
"#,
    );
    tmp
}

// TEST-V2-W9-9C-RUST-01
#[test]
fn test_v2_w9_9c_rust_01_blake3_crc32fast_debug_release_differential() {
    let tmp = setup_blake3_crc32fast_app("w9c-blake3-crc32fast");
    let ws_root = &tmp.0;
    let ir_debug_dir = tmp.path("utiny_ir_debug");
    let ir_release_dir = tmp.path("utiny_ir_release");
    let ir_iso_no_opt_dir = tmp.path("utiny_ir_iso_no_opt");
    let ir_iso_opt_dir = tmp.path("utiny_ir_iso_opt");
    for d in [
        &ir_debug_dir,
        &ir_release_dir,
        &ir_iso_no_opt_dir,
        &ir_iso_opt_dir,
    ] {
        fs::create_dir_all(d).expect("create ir dir");
    }

    let so = plugin_so_path();
    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());

    let stock_dbg_dir = tmp.path("target_stock_debug");
    let utiny_dbg_dir = tmp.path("target_utiny_debug");
    let stock_rel_dir = tmp.path("target_stock_release");
    let utiny_rel_dir = tmp.path("target_utiny_release");
    let iso_no_opt_dir = tmp.path("target_iso_no_opt");
    let iso_opt_dir = tmp.path("target_iso_opt");

    run_serde_anyhow_cargo(
        ws_root,
        "stock_debug",
        &stock_dbg_dir,
        false,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_debug",
        &utiny_dbg_dir,
        false,
        &utiny_rustflags,
        Some(&ir_debug_dir),
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "stock_release",
        &stock_rel_dir,
        true,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_release",
        &utiny_rel_dir,
        true,
        &utiny_rustflags,
        Some(&ir_release_dir),
        None,
    );

    let mut debug_allocas = 0usize;
    let mut release_allocas = 0usize;
    for (mode, ir_dir) in [("debug", &ir_debug_dir), ("release", &ir_release_dir)] {
        let dumped_ll: Vec<String> = fs::read_dir(ir_dir)
            .expect("read ir dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".ll"))
            .collect();
        for krate in ["blake3.", "crc32fast.", "w9c_hash_app."] {
            assert!(
                dumped_ll.iter().any(|n| n.starts_with(krate)),
                "expected {mode} rustc_codegen_utiny IR dump for `{krate}`, got {dumped_ll:?}"
            );
        }
        let allocas = count_allocas_in_dir(ir_dir);
        if mode == "debug" {
            debug_allocas = allocas;
        } else {
            release_allocas = allocas;
        }
    }

    let run_bin = |label: &str, bin: &Path| -> Vec<u8> {
        let out = run_with_timeout(bin, 15).expect("run binary");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{label} failed: status={:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stdout.is_empty(), "{label} produced empty stdout");
        out.stdout
    };

    let s_dbg = run_bin(
        "stock_debug",
        &stock_dbg_dir.join(HOST_TRIPLE).join("debug/w9c_hash_app"),
    );
    let u_dbg = run_bin(
        "utiny_debug",
        &utiny_dbg_dir.join(HOST_TRIPLE).join("debug/w9c_hash_app"),
    );
    let s_rel = run_bin(
        "stock_release",
        &stock_rel_dir.join(HOST_TRIPLE).join("release/w9c_hash_app"),
    );
    let u_rel = run_bin(
        "utiny_release",
        &utiny_rel_dir.join(HOST_TRIPLE).join("release/w9c_hash_app"),
    );

    assert_eq!(
        u_dbg,
        s_dbg,
        "blake3/crc32fast debug BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_dbg),
        String::from_utf8_lossy(&u_dbg)
    );
    assert_eq!(
        u_rel,
        s_rel,
        "blake3/crc32fast release BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_rel),
        String::from_utf8_lossy(&u_rel)
    );
    assert_eq!(
        u_dbg,
        u_rel,
        "blake3/crc32fast debug vs release BYTE_IDENTICAL mismatch!\ndebug:\n{}\nrelease:\n{}",
        String::from_utf8_lossy(&u_dbg),
        String::from_utf8_lossy(&u_rel)
    );

    // Isolated utiny-ir SSA optimization attribution on identical rustc --release MIR.
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_iso_no_opt",
        &iso_no_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_no_opt_dir),
        Some("1"),
    );
    run_serde_anyhow_cargo(
        ws_root,
        "utiny_iso_opt",
        &iso_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_opt_dir),
        Some("0"),
    );
    let no_opt_allocas = count_allocas_in_dir(&ir_iso_no_opt_dir);
    let opt_allocas = count_allocas_in_dir(&ir_iso_opt_dir);
    let delta = no_opt_allocas as isize - opt_allocas as isize;
    println!(
        "TEST-V2-W9-9C-RUST-01: debug_allocas={debug_allocas} release_allocas={release_allocas} iso_no_opt_allocas={no_opt_allocas} iso_opt_allocas={opt_allocas} delta={delta} stdout_bytes={}",
        u_rel.len()
    );
    assert!(
        opt_allocas < no_opt_allocas,
        "expected isolated utiny-ir optimization to reduce allocas on blake3/crc32fast --release (opt={opt_allocas}, no_opt={no_opt_allocas})"
    );
    let r_no_opt = run_bin(
        "iso_no_opt",
        &iso_no_opt_dir
            .join(HOST_TRIPLE)
            .join("release/w9c_hash_app"),
    );
    let r_opt = run_bin(
        "iso_opt",
        &iso_opt_dir.join(HOST_TRIPLE).join("release/w9c_hash_app"),
    );
    assert_eq!(
        r_opt,
        r_no_opt,
        "blake3/crc32fast isolated SSA opt BYTE_IDENTICAL mismatch!\nno_opt:\n{}\nopt:\n{}",
        String::from_utf8_lossy(&r_no_opt),
        String::from_utf8_lossy(&r_opt)
    );
}

fn setup_object_memchr_maps_app(tag: &str) -> TempDir {
    let object_dir = require_registry_crate("object-0.41.1");
    let memchr_dir = require_registry_crate("memchr-2.8.4");
    let hashbrown_dir = require_registry_crate("hashbrown-0.17.2");
    let indexmap_dir = require_registry_crate("indexmap-2.15.0");
    let crc32fast_dir = require_registry_crate("crc32fast-1.5.6");
    let cfg_if_dir = require_registry_crate("cfg-if-1.0.5");
    let foldhash_dir = require_registry_crate("foldhash-0.2.0");
    let allocator_api2_dir = require_registry_crate("allocator-api2-0.2.22");
    let equivalent_dir = require_registry_crate("equivalent-1.0.3");

    let tmp = TempDir::new(tag);
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "w10c_obj_app"
version = "0.1.0"
edition = "2024"

[dependencies]
object = {{ path = "{}", default-features = false, features = ["read_core", "write_std", "archive", "elf", "macho"] }}
memchr = "2.8.4"
hashbrown = "0.17.2"
indexmap = "2.15.0"

[patch.crates-io]
memchr = {{ path = "{}" }}
hashbrown = {{ path = "{}" }}
indexmap = {{ path = "{}" }}
crc32fast = {{ path = "{}" }}
cfg-if = {{ path = "{}" }}
foldhash = {{ path = "{}" }}
allocator-api2 = {{ path = "{}" }}
equivalent = {{ path = "{}" }}
"#,
        object_dir.display(),
        memchr_dir.display(),
        hashbrown_dir.display(),
        indexmap_dir.display(),
        crc32fast_dir.display(),
        cfg_if_dir.display(),
        foldhash_dir.display(),
        allocator_api2_dir.display(),
        equivalent_dir.display(),
    );
    tmp.write("Cargo.toml", &cargo_toml);
    tmp.write(
        "src/main.rs",
        r#"use hashbrown::HashMap as HbMap;
use indexmap::IndexMap;
use object::write::{Object as WriteObject, Relocation, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, Object, ObjectSection, ObjectSymbol,
    RelocationEncoding, RelocationFlags, RelocationKind, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
};

fn main() {
    let mut obj = WriteObject::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let text = obj.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    let rodata = obj.add_section(Vec::new(), b".rodata".to_vec(), SectionKind::ReadOnlyData);

    // mov eax, [rip + disp32]; ret
    let code = [0x8b, 0x05, 0x00, 0x00, 0x00, 0x00, 0xc3];
    let text_off = obj.append_section_data(text, &code, 16);
    let msg = b"utiny-obj-marker:alpha;utiny-obj-marker:beta;end\0";
    let ro_off = obj.append_section_data(rodata, msg, 8);

    let sym_fn = obj.add_symbol(Symbol {
        name: b"get_marker".to_vec(),
        value: text_off,
        size: code.len() as u64,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    let sym_msg = obj.add_symbol(Symbol {
        name: b"marker_data".to_vec(),
        value: ro_off,
        size: msg.len() as u64,
        kind: SymbolKind::Data,
        scope: SymbolScope::Compilation,
        weak: false,
        section: SymbolSection::Section(rodata),
        flags: SymbolFlags::None,
    });
    let _ = sym_fn;
    obj.add_relocation(
        text,
        Relocation {
            offset: text_off + 2,
            symbol: sym_msg,
            addend: -4,
            flags: RelocationFlags::Generic {
                kind: RelocationKind::Relative,
                encoding: RelocationEncoding::Generic,
                size: 32,
            },
        },
    )
    .expect("add relocation");

    let bytes = obj.write().expect("write elf object");
    println!("elf_len={}", bytes.len());

    let parsed = object::File::parse(bytes.as_slice()).expect("parse elf object");
    println!("fmt={:?} arch={:?}", parsed.format(), parsed.architecture());

    let mut sec_sizes: IndexMap<String, u64> = IndexMap::new();
    let mut ro_bytes: Vec<u8> = Vec::new();
    for sec in parsed.sections() {
        let name = sec.name().unwrap_or("<non-utf8>").to_owned();
        if !name.is_empty() {
            sec_sizes.insert(name.clone(), sec.size());
        }
        if name == ".rodata" {
            ro_bytes = sec.data().expect("rodata bytes").to_vec();
        }
    }
    for (name, sz) in &sec_sizes {
        println!("sec={name}:{sz}");
    }

    let mut sym_map: HbMap<String, (u64, u64)> = HbMap::new();
    for sym in parsed.symbols() {
        if let Ok(name) = sym.name()
            && !name.is_empty()
        {
            sym_map.insert(name.to_owned(), (sym.address(), sym.size()));
        }
    }
    let mut sym_keys: Vec<&String> = sym_map.keys().collect();
    sym_keys.sort();
    for k in sym_keys {
        let (addr, sz) = sym_map[k];
        println!("sym={k}:{addr}:{sz}");
    }

    let hits: Vec<usize> = memchr::memmem::find_iter(&ro_bytes, b"utiny-obj-marker").collect();
    let semi = memchr::memchr(b';', &ro_bytes).unwrap_or(usize::MAX);
    println!("memmem={hits:?} first_semi={semi}");

    let reloc_count: usize = parsed
        .sections()
        .map(|s| s.relocations().count())
        .sum();
    println!("relocs={reloc_count}");
}
"#,
    );
    tmp
}

// TEST-V2-W10-10C-RUST-OBJ-01
#[test]
fn test_v2_w10_10c_rust_01_object_memchr_hashbrown_indexmap_differential() {
    let tmp = setup_object_memchr_maps_app("w10c-obj-maps");
    let ws_root = &tmp.0;
    let ir_debug_dir = tmp.path("utiny_ir_debug");
    let ir_release_dir = tmp.path("utiny_ir_release");
    let ir_iso_no_opt_dir = tmp.path("utiny_ir_iso_no_opt");
    let ir_iso_opt_dir = tmp.path("utiny_ir_iso_opt");
    for d in [
        &ir_debug_dir,
        &ir_release_dir,
        &ir_iso_no_opt_dir,
        &ir_iso_opt_dir,
    ] {
        fs::create_dir_all(d).expect("create ir dir");
    }

    let so = plugin_so_path();
    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());

    let stock_dbg_dir = tmp.path("target_stock_debug");
    let utiny_dbg_dir = tmp.path("target_utiny_debug");
    let stock_rel_dir = tmp.path("target_stock_release");
    let utiny_rel_dir = tmp.path("target_utiny_release");
    let iso_no_opt_dir = tmp.path("target_iso_no_opt");
    let iso_opt_dir = tmp.path("target_iso_opt");

    run_serde_anyhow_cargo(
        ws_root,
        "obj_stock_debug",
        &stock_dbg_dir,
        false,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "obj_utiny_debug",
        &utiny_dbg_dir,
        false,
        &utiny_rustflags,
        Some(&ir_debug_dir),
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "obj_stock_release",
        &stock_rel_dir,
        true,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "obj_utiny_release",
        &utiny_rel_dir,
        true,
        &utiny_rustflags,
        Some(&ir_release_dir),
        None,
    );

    let mut debug_allocas = 0usize;
    let mut release_allocas = 0usize;
    for (mode, ir_dir) in [("debug", &ir_debug_dir), ("release", &ir_release_dir)] {
        let dumped_ll: Vec<String> = fs::read_dir(ir_dir)
            .expect("read ir dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".ll"))
            .collect();
        for krate in [
            "object.",
            "memchr.",
            "hashbrown.",
            "indexmap.",
            "w10c_obj_app.",
        ] {
            assert!(
                dumped_ll.iter().any(|n| n.starts_with(krate)),
                "expected {mode} rustc_codegen_utiny IR dump for `{krate}`, got {dumped_ll:?}"
            );
        }
        let allocas = count_allocas_in_dir(ir_dir);
        if mode == "debug" {
            debug_allocas = allocas;
        } else {
            release_allocas = allocas;
        }
    }

    let run_bin = |label: &str, bin: &Path| -> Vec<u8> {
        let out = run_with_timeout(bin, 15).expect("run binary");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{label} failed: status={:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stdout.is_empty(), "{label} produced empty stdout");
        out.stdout
    };

    let s_dbg = run_bin(
        "obj_stock_debug",
        &stock_dbg_dir.join(HOST_TRIPLE).join("debug/w10c_obj_app"),
    );
    let u_dbg = run_bin(
        "obj_utiny_debug",
        &utiny_dbg_dir.join(HOST_TRIPLE).join("debug/w10c_obj_app"),
    );
    let s_rel = run_bin(
        "obj_stock_release",
        &stock_rel_dir.join(HOST_TRIPLE).join("release/w10c_obj_app"),
    );
    let u_rel = run_bin(
        "obj_utiny_release",
        &utiny_rel_dir.join(HOST_TRIPLE).join("release/w10c_obj_app"),
    );

    assert_eq!(
        u_dbg,
        s_dbg,
        "object/memchr/maps debug BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_dbg),
        String::from_utf8_lossy(&u_dbg)
    );
    assert_eq!(
        u_rel,
        s_rel,
        "object/memchr/maps release BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_rel),
        String::from_utf8_lossy(&u_rel)
    );
    assert_eq!(
        u_dbg,
        u_rel,
        "object/memchr/maps debug vs release BYTE_IDENTICAL mismatch!\ndebug:\n{}\nrelease:\n{}",
        String::from_utf8_lossy(&u_dbg),
        String::from_utf8_lossy(&u_rel)
    );

    run_serde_anyhow_cargo(
        ws_root,
        "obj_iso_no_opt",
        &iso_no_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_no_opt_dir),
        Some("1"),
    );
    run_serde_anyhow_cargo(
        ws_root,
        "obj_iso_opt",
        &iso_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_opt_dir),
        Some("0"),
    );
    let no_opt_allocas = count_allocas_in_dir(&ir_iso_no_opt_dir);
    let opt_allocas = count_allocas_in_dir(&ir_iso_opt_dir);
    let delta = no_opt_allocas as isize - opt_allocas as isize;
    println!(
        "TEST-V2-W10-10C-RUST-OBJ-01: debug_allocas={debug_allocas} release_allocas={release_allocas} iso_no_opt_allocas={no_opt_allocas} iso_opt_allocas={opt_allocas} delta={delta} stdout_bytes={}",
        u_rel.len()
    );
    assert!(
        opt_allocas < no_opt_allocas,
        "expected isolated utiny-ir optimization to reduce allocas on object/memchr/maps --release (opt={opt_allocas}, no_opt={no_opt_allocas})"
    );
    let r_no_opt = run_bin(
        "obj_iso_no_opt",
        &iso_no_opt_dir
            .join(HOST_TRIPLE)
            .join("release/w10c_obj_app"),
    );
    let r_opt = run_bin(
        "obj_iso_opt",
        &iso_opt_dir.join(HOST_TRIPLE).join("release/w10c_obj_app"),
    );
    assert_eq!(
        r_opt,
        r_no_opt,
        "object/memchr/maps isolated SSA opt BYTE_IDENTICAL mismatch!\nno_opt:\n{}\nopt:\n{}",
        String::from_utf8_lossy(&r_no_opt),
        String::from_utf8_lossy(&r_opt)
    );
}

fn setup_rayon_clap_app(tag: &str) -> TempDir {
    let rayon_dir = require_registry_crate("rayon-1.12.0");
    let rayon_core_dir = require_registry_crate("rayon-core-1.13.0");
    let cb_deque_dir = require_registry_crate("crossbeam-deque-0.8.8");
    let cb_epoch_dir = require_registry_crate("crossbeam-epoch-0.9.21");
    let cb_utils_dir = require_registry_crate("crossbeam-utils-0.8.23");
    let either_dir = require_registry_crate("either-1.19.0");
    let clap_dir = require_registry_crate("clap-4.6.10");
    let clap_builder_dir = require_registry_crate("clap_builder-4.6.10");
    let clap_derive_dir = require_registry_crate("clap_derive-4.6.9");
    let clap_lex_dir = require_registry_crate("clap_lex-1.1.2");
    let anstyle_dir = require_registry_crate("anstyle-1.0.15");
    let heck_dir = require_registry_crate("heck-0.5.0");
    let proc_macro2_dir = require_registry_crate("proc-macro2-1.0.107");
    let quote_dir = require_registry_crate("quote-1.0.47");
    let syn_dir = require_registry_crate("syn-3.0.10");
    let unicode_ident_dir = require_registry_crate("unicode-ident-1.0.27");

    let tmp = TempDir::new(tag);
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "w10c_rayon_clap_app"
version = "0.1.0"
edition = "2024"

[dependencies]
rayon = {{ path = "{}" }}
clap = {{ path = "{}", default-features = false, features = ["std", "derive", "help", "usage", "error-context"] }}

[patch.crates-io]
rayon-core = {{ path = "{}" }}
crossbeam-deque = {{ path = "{}" }}
crossbeam-epoch = {{ path = "{}" }}
crossbeam-utils = {{ path = "{}" }}
either = {{ path = "{}" }}
clap_builder = {{ path = "{}" }}
clap_derive = {{ path = "{}" }}
clap_lex = {{ path = "{}" }}
anstyle = {{ path = "{}" }}
heck = {{ path = "{}" }}
proc-macro2 = {{ path = "{}" }}
quote = {{ path = "{}" }}
syn = {{ path = "{}" }}
unicode-ident = {{ path = "{}" }}
"#,
        rayon_dir.display(),
        clap_dir.display(),
        rayon_core_dir.display(),
        cb_deque_dir.display(),
        cb_epoch_dir.display(),
        cb_utils_dir.display(),
        either_dir.display(),
        clap_builder_dir.display(),
        clap_derive_dir.display(),
        clap_lex_dir.display(),
        anstyle_dir.display(),
        heck_dir.display(),
        proc_macro2_dir.display(),
        quote_dir.display(),
        syn_dir.display(),
        unicode_ident_dir.display(),
    );
    tmp.write("Cargo.toml", &cargo_toml);
    tmp.write(
        "src/main.rs",
        r#"use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use rayon::prelude::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum Mode {
    Fast,
    Full,
}

#[derive(Subcommand, Debug)]
enum Action {
    Compute {
        #[arg(long, default_value_t = 64)]
        count: usize,
        #[arg(long, value_enum, default_value_t = Mode::Fast)]
        mode: Mode,
    },
    Info {
        #[arg(short, long)]
        verbose: bool,
    },
}

#[derive(Parser, Debug)]
#[command(name = "utiny-rc", version = "1.0", about = "Wave 10C rayon+clap driver")]
struct Cli {
    #[arg(long, default_value_t = 7)]
    seed: u64,
    #[command(subcommand)]
    action: Action,
}

fn main() {
    let cases: [&[&str]; 4] = [
        &["utiny-rc", "compute"],
        &["utiny-rc", "--seed", "19", "compute", "--count", "48", "--mode", "full"],
        &["utiny-rc", "info", "-v"],
        &["utiny-rc", "bogus"],
    ];
    for (idx, argv) in cases.iter().enumerate() {
        match Cli::try_parse_from(*argv) {
            Ok(cli) => println!("case{idx}=ok:{cli:?}"),
            Err(err) => println!("case{idx}=err:{:?}", err.kind()),
        }
    }

    let mut help_cmd = Cli::command();
    let help = help_cmd.render_help().to_string();
    println!("help_len={} has_compute={}", help.len(), help.contains("compute"));

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .expect("build rayon pool");
    pool.install(|| {
        let mut vals: Vec<u64> = (1u64..=256)
            .into_par_iter()
            .map(|x| x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407) >> 40)
            .collect();
        vals.par_sort_unstable();
        let sum: u64 = vals.par_iter().copied().sum();
        let xor_acc: u64 = vals
            .par_iter()
            .copied()
            .enumerate()
            .fold(|| 0u64, |acc, (i, v)| acc ^ v.rotate_left((i % 13) as u32))
            .reduce(|| 0u64, |a, b| a ^ b);
        println!(
            "rayon_len={} first={} last={} sum={sum} xor={xor_acc:016x}",
            vals.len(),
            vals[0],
            vals[vals.len() - 1]
        );
    });
}
"#,
    );
    tmp
}

// TEST-V2-W10-10C-RUST-RAYON-CLAP-01
#[test]
fn test_v2_w10_10c_rust_02_rayon_clap_differential() {
    let tmp = setup_rayon_clap_app("w10c-rayon-clap");
    let ws_root = &tmp.0;
    let ir_debug_dir = tmp.path("utiny_ir_debug");
    let ir_release_dir = tmp.path("utiny_ir_release");
    let ir_iso_no_opt_dir = tmp.path("utiny_ir_iso_no_opt");
    let ir_iso_opt_dir = tmp.path("utiny_ir_iso_opt");
    for d in [
        &ir_debug_dir,
        &ir_release_dir,
        &ir_iso_no_opt_dir,
        &ir_iso_opt_dir,
    ] {
        fs::create_dir_all(d).expect("create ir dir");
    }

    let so = plugin_so_path();
    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());

    let stock_dbg_dir = tmp.path("target_stock_debug");
    let utiny_dbg_dir = tmp.path("target_utiny_debug");
    let stock_rel_dir = tmp.path("target_stock_release");
    let utiny_rel_dir = tmp.path("target_utiny_release");
    let iso_no_opt_dir = tmp.path("target_iso_no_opt");
    let iso_opt_dir = tmp.path("target_iso_opt");

    run_serde_anyhow_cargo(
        ws_root,
        "rc_stock_debug",
        &stock_dbg_dir,
        false,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "rc_utiny_debug",
        &utiny_dbg_dir,
        false,
        &utiny_rustflags,
        Some(&ir_debug_dir),
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "rc_stock_release",
        &stock_rel_dir,
        true,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        "rc_utiny_release",
        &utiny_rel_dir,
        true,
        &utiny_rustflags,
        Some(&ir_release_dir),
        None,
    );

    let mut debug_allocas = 0usize;
    let mut release_allocas = 0usize;
    for (mode, ir_dir) in [("debug", &ir_debug_dir), ("release", &ir_release_dir)] {
        let dumped_ll: Vec<String> = fs::read_dir(ir_dir)
            .expect("read ir dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".ll"))
            .collect();
        for krate in [
            "rayon.",
            "rayon_core.",
            "clap_builder.",
            "w10c_rayon_clap_app.",
        ] {
            assert!(
                dumped_ll.iter().any(|n| n.starts_with(krate)),
                "expected {mode} rustc_codegen_utiny IR dump for `{krate}`, got {dumped_ll:?}"
            );
        }
        let allocas = count_allocas_in_dir(ir_dir);
        if mode == "debug" {
            debug_allocas = allocas;
        } else {
            release_allocas = allocas;
        }
    }

    let run_bin = |label: &str, bin: &Path| -> Vec<u8> {
        let out = run_with_timeout(bin, 20).expect("run binary");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{label} failed: status={:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stdout.is_empty(), "{label} produced empty stdout");
        out.stdout
    };

    let s_dbg = run_bin(
        "rc_stock_debug",
        &stock_dbg_dir
            .join(HOST_TRIPLE)
            .join("debug/w10c_rayon_clap_app"),
    );
    let u_dbg = run_bin(
        "rc_utiny_debug",
        &utiny_dbg_dir
            .join(HOST_TRIPLE)
            .join("debug/w10c_rayon_clap_app"),
    );
    let s_rel = run_bin(
        "rc_stock_release",
        &stock_rel_dir
            .join(HOST_TRIPLE)
            .join("release/w10c_rayon_clap_app"),
    );
    let u_rel = run_bin(
        "rc_utiny_release",
        &utiny_rel_dir
            .join(HOST_TRIPLE)
            .join("release/w10c_rayon_clap_app"),
    );

    assert_eq!(
        u_dbg,
        s_dbg,
        "rayon/clap debug BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_dbg),
        String::from_utf8_lossy(&u_dbg)
    );
    assert_eq!(
        u_rel,
        s_rel,
        "rayon/clap release BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_rel),
        String::from_utf8_lossy(&u_rel)
    );
    assert_eq!(
        u_dbg,
        u_rel,
        "rayon/clap debug vs release BYTE_IDENTICAL mismatch!\ndebug:\n{}\nrelease:\n{}",
        String::from_utf8_lossy(&u_dbg),
        String::from_utf8_lossy(&u_rel)
    );

    run_serde_anyhow_cargo(
        ws_root,
        "rc_iso_no_opt",
        &iso_no_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_no_opt_dir),
        Some("1"),
    );
    run_serde_anyhow_cargo(
        ws_root,
        "rc_iso_opt",
        &iso_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_opt_dir),
        Some("0"),
    );
    let no_opt_allocas = count_allocas_in_dir(&ir_iso_no_opt_dir);
    let opt_allocas = count_allocas_in_dir(&ir_iso_opt_dir);
    let delta = no_opt_allocas as isize - opt_allocas as isize;
    println!(
        "TEST-V2-W10-10C-RUST-RAYON-CLAP-01: debug_allocas={debug_allocas} release_allocas={release_allocas} iso_no_opt_allocas={no_opt_allocas} iso_opt_allocas={opt_allocas} delta={delta} stdout_bytes={}",
        u_rel.len()
    );
    assert!(
        opt_allocas < no_opt_allocas,
        "expected isolated utiny-ir optimization to reduce allocas on rayon/clap --release (opt={opt_allocas}, no_opt={no_opt_allocas})"
    );
    let r_no_opt = run_bin(
        "rc_iso_no_opt",
        &iso_no_opt_dir
            .join(HOST_TRIPLE)
            .join("release/w10c_rayon_clap_app"),
    );
    let r_opt = run_bin(
        "rc_iso_opt",
        &iso_opt_dir
            .join(HOST_TRIPLE)
            .join("release/w10c_rayon_clap_app"),
    );
    assert_eq!(
        r_opt,
        r_no_opt,
        "rayon/clap isolated SSA opt BYTE_IDENTICAL mismatch!\nno_opt:\n{}\nopt:\n{}",
        String::from_utf8_lossy(&r_no_opt),
        String::from_utf8_lossy(&r_opt)
    );
}

// TEST-V2-W11-11A-BUG-07
#[test]
fn test_v2_w11_11a_bug_07_unsize_phantom_data_tail() {
    let tmp = TempDir::new("w11a-unsize-phantom");
    let src = tmp.write(
        "unsize_phantom.rs",
        r#"#![feature(coerce_unsized, unsize)]
use core::marker::{PhantomData, Unsize};
use core::ops::CoerceUnsized;

trait Speak {
    fn val(&self) -> u32;
}

struct Impl(u32);
impl Speak for Impl {
    fn val(&self) -> u32 {
        self.0 * 7
    }
}

struct UnitImpl;
impl Speak for UnitImpl {
    fn val(&self) -> u32 {
        99
    }
}

struct MyPtr<T: ?Sized> {
    _m: PhantomData<T>,
    _z: (),
    ptr: *const T,
}
impl<T: ?Sized + Unsize<U>, U: ?Sized> CoerceUnsized<MyPtr<U>> for MyPtr<T> {}

struct MySlicePtr<T: ?Sized> {
    _m: PhantomData<fn() -> *const T>,
    _z: (),
    ptr: *const T,
}
impl<T: ?Sized + Unsize<U>, U: ?Sized> CoerceUnsized<MySlicePtr<U>> for MySlicePtr<T> {}

fn main() {
    let x = Impl(6);
    let u = UnitImpl;
    let p: MyPtr<Impl> = MyPtr {
        _m: PhantomData,
        _z: (),
        ptr: &x,
    };
    let q: MyPtr<dyn Speak> = p;
    let pu: MyPtr<UnitImpl> = MyPtr {
        _m: PhantomData,
        _z: (),
        ptr: &u,
    };
    let qu: MyPtr<dyn Speak> = pu;
    let a = [10u8, 20, 30, 40];
    let sp: MySlicePtr<[u8; 4]> = MySlicePtr {
        _m: PhantomData,
        _z: (),
        ptr: &a,
    };
    let sq: MySlicePtr<[u8]> = sp;
    unsafe {
        let s = (&*sq.ptr).iter().fold(0u32, |acc, &b| acc + u32::from(b));
        println!("{} {} {} {}", (&*q.ptr).val(), (&*qu.ptr).val(), (&*sq.ptr).len(), s);
    }
}
"#,
    );
    let stock_bin = tmp.path("stock");
    let utiny_bin = tmp.path("utiny");
    let s_compile = run_rustc_stock(&src, &stock_bin, &[]);
    assert!(
        s_compile.status.success(),
        "stock rustc failed: {}",
        String::from_utf8_lossy(&s_compile.stderr)
    );
    let u_compile = run_rustc_utiny(&src, &utiny_bin, &[], None);
    assert!(
        u_compile.status.success(),
        "utiny rustc failed: {}",
        String::from_utf8_lossy(&u_compile.stderr)
    );
    let s_out = Command::new(&stock_bin).output().expect("run stock");
    let u_out = Command::new(&utiny_bin).output().expect("run utiny");
    assert!(s_out.status.success() && u_out.status.success());
    assert_eq!(
        u_out.stdout,
        s_out.stdout,
        "BYTE_IDENTICAL mismatch!\nstock: {}\nutiny: {}",
        String::from_utf8_lossy(&s_out.stdout),
        String::from_utf8_lossy(&u_out.stdout)
    );
}

fn copy_dir_all(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap_or_else(|e| panic!("mkdir {}: {e}", dst.display()));
    for entry in fs::read_dir(src).unwrap_or_else(|e| panic!("readdir {}: {e}", src.display())) {
        let entry = entry.expect("dir entry");
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_all(&p, &target);
        } else if p.is_file() {
            fs::copy(&p, &target)
                .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", p.display(), target.display()));
        }
    }
}

fn run_w11c_plugin_diff_test(
    test_id: &str,
    pkg_name: &str,
    ws_root: &Path,
    tmp: &TempDir,
    expected_crates: &[&str],
    timeout_secs: u64,
) {
    let ir_debug_dir = tmp.path("utiny_ir_debug");
    let ir_release_dir = tmp.path("utiny_ir_release");
    let ir_iso_no_opt_dir = tmp.path("utiny_ir_iso_no_opt");
    let ir_iso_opt_dir = tmp.path("utiny_ir_iso_opt");
    for d in [
        &ir_debug_dir,
        &ir_release_dir,
        &ir_iso_no_opt_dir,
        &ir_iso_opt_dir,
    ] {
        fs::create_dir_all(d).expect("create ir dir");
    }

    let so = plugin_so_path();
    let utiny_rustflags = format!("-Zcodegen-backend={} -Cpanic=abort", so.display());

    let stock_dbg_dir = tmp.path("target_stock_debug");
    let utiny_dbg_dir = tmp.path("target_utiny_debug");
    let stock_rel_dir = tmp.path("target_stock_release");
    let utiny_rel_dir = tmp.path("target_utiny_release");
    let iso_no_opt_dir = tmp.path("target_iso_no_opt");
    let iso_opt_dir = tmp.path("target_iso_opt");

    run_serde_anyhow_cargo(
        ws_root,
        &format!("{pkg_name}_stock_debug"),
        &stock_dbg_dir,
        false,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        &format!("{pkg_name}_utiny_debug"),
        &utiny_dbg_dir,
        false,
        &utiny_rustflags,
        Some(&ir_debug_dir),
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        &format!("{pkg_name}_stock_release"),
        &stock_rel_dir,
        true,
        "-Cpanic=abort",
        None,
        None,
    );
    run_serde_anyhow_cargo(
        ws_root,
        &format!("{pkg_name}_utiny_release"),
        &utiny_rel_dir,
        true,
        &utiny_rustflags,
        Some(&ir_release_dir),
        None,
    );

    let mut debug_allocas = 0usize;
    let mut release_allocas = 0usize;
    for (mode, ir_dir) in [("debug", &ir_debug_dir), ("release", &ir_release_dir)] {
        let dumped_ll: Vec<String> = fs::read_dir(ir_dir)
            .expect("read ir dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".ll"))
            .collect();
        for krate in expected_crates {
            assert!(
                dumped_ll.iter().any(|n| n.starts_with(krate)),
                "expected {mode} rustc_codegen_utiny IR dump for `{krate}`, got {dumped_ll:?}"
            );
        }
        let allocas = count_allocas_in_dir(ir_dir);
        if mode == "debug" {
            debug_allocas = allocas;
        } else {
            release_allocas = allocas;
        }
    }

    let run_bin = |label: &str, bin: &Path| -> Vec<u8> {
        let out = run_with_timeout(bin, timeout_secs).expect("run binary");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{label} failed: status={:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stdout.is_empty(), "{label} produced empty stdout");
        out.stdout
    };

    let s_dbg = run_bin(
        &format!("{pkg_name}_stock_debug"),
        &stock_dbg_dir
            .join(HOST_TRIPLE)
            .join(format!("debug/{pkg_name}")),
    );
    let u_dbg = run_bin(
        &format!("{pkg_name}_utiny_debug"),
        &utiny_dbg_dir
            .join(HOST_TRIPLE)
            .join(format!("debug/{pkg_name}")),
    );
    let s_rel = run_bin(
        &format!("{pkg_name}_stock_release"),
        &stock_rel_dir
            .join(HOST_TRIPLE)
            .join(format!("release/{pkg_name}")),
    );
    let u_rel = run_bin(
        &format!("{pkg_name}_utiny_release"),
        &utiny_rel_dir
            .join(HOST_TRIPLE)
            .join(format!("release/{pkg_name}")),
    );

    assert_eq!(
        u_dbg,
        s_dbg,
        "{test_id} debug BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_dbg),
        String::from_utf8_lossy(&u_dbg)
    );
    assert_eq!(
        u_rel,
        s_rel,
        "{test_id} release BYTE_IDENTICAL mismatch!\nstock:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&s_rel),
        String::from_utf8_lossy(&u_rel)
    );
    assert_eq!(
        u_dbg,
        u_rel,
        "{test_id} debug vs release BYTE_IDENTICAL mismatch!\ndebug:\n{}\nrelease:\n{}",
        String::from_utf8_lossy(&u_dbg),
        String::from_utf8_lossy(&u_rel)
    );

    run_serde_anyhow_cargo(
        ws_root,
        &format!("{pkg_name}_iso_no_opt"),
        &iso_no_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_no_opt_dir),
        Some("1"),
    );
    run_serde_anyhow_cargo(
        ws_root,
        &format!("{pkg_name}_iso_opt"),
        &iso_opt_dir,
        true,
        &utiny_rustflags,
        Some(&ir_iso_opt_dir),
        Some("0"),
    );
    let no_opt_allocas = count_allocas_in_dir(&ir_iso_no_opt_dir);
    let opt_allocas = count_allocas_in_dir(&ir_iso_opt_dir);
    let delta = no_opt_allocas as isize - opt_allocas as isize;
    println!(
        "{test_id}: debug_allocas={debug_allocas} release_allocas={release_allocas} iso_no_opt_allocas={no_opt_allocas} iso_opt_allocas={opt_allocas} delta={delta} stdout_bytes={}",
        u_rel.len()
    );
    assert!(
        opt_allocas < no_opt_allocas,
        "expected isolated utiny-ir optimization to reduce allocas on {test_id} --release (opt={opt_allocas}, no_opt={no_opt_allocas})"
    );
    let r_no_opt = run_bin(
        &format!("{pkg_name}_iso_no_opt"),
        &iso_no_opt_dir
            .join(HOST_TRIPLE)
            .join(format!("release/{pkg_name}")),
    );
    let r_opt = run_bin(
        &format!("{pkg_name}_iso_opt"),
        &iso_opt_dir
            .join(HOST_TRIPLE)
            .join(format!("release/{pkg_name}")),
    );
    assert_eq!(
        r_opt,
        r_no_opt,
        "{test_id} isolated SSA opt BYTE_IDENTICAL mismatch!\nno_opt:\n{}\nopt:\n{}",
        String::from_utf8_lossy(&r_no_opt),
        String::from_utf8_lossy(&r_opt)
    );
}

fn setup_selfhost_utiny_ir_app(tag: &str) -> TempDir {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root")
        .to_path_buf();

    let tmp = TempDir::new(tag);
    for krate in ["utiny-abi", "utiny-base", "utiny-ir"] {
        copy_dir_all(
            &repo_root.join("crates").join(krate).join("src"),
            &tmp.path(&format!("crates/{krate}/src")),
        );
    }

    let serde_dir = require_registry_crate("serde-1.0.229");
    let serde_core_dir = require_registry_crate("serde_core-1.0.229");
    let serde_derive_dir = require_registry_crate("serde_derive-1.0.229");
    let proc_macro2_dir = require_registry_crate("proc-macro2-1.0.107");
    let unicode_ident_dir = require_registry_crate("unicode-ident-1.0.27");
    let quote_dir = require_registry_crate("quote-1.0.47");
    let syn_dir = require_registry_crate("syn-3.0.10");
    let blake3_dir = require_registry_crate("blake3-1.8.9");
    let arrayvec_dir = require_registry_crate("arrayvec-0.7.9");
    let cc_dir = require_registry_crate("cc-1.16.0");
    let find_msvc_dir = require_registry_crate("find-msvc-tools-0.1.18");
    let shlex_dir = require_registry_crate("shlex-2.0.1");
    let cfg_if_dir = require_registry_crate("cfg-if-1.0.5");
    let cteq_dir = require_registry_crate("constant_time_eq-0.6.2");
    let rustversion_dir = require_registry_crate("rustversion-1.0.23");
    let cpufeatures03_dir = require_registry_crate("cpufeatures-0.3.2");
    let cpufeatures02_dir = require_registry_crate("cpufeatures-0.2.17");
    let libc_dir = require_registry_crate("libc-0.2.191");
    let serde_json_dir = require_registry_crate("serde_json-1.0.154");
    let itoa_dir = require_registry_crate("itoa-1.0.19");
    let memchr_dir = require_registry_crate("memchr-2.8.3");
    let zmij_dir = require_registry_crate("zmij-1.0.23");
    let sha2_dir = require_registry_crate("sha2-0.10.9");
    let digest_dir = require_registry_crate("digest-0.10.7");
    let block_buf_dir = require_registry_crate("block-buffer-0.10.4");
    let generic_arr_dir = require_registry_crate("generic-array-0.14.7");
    let typenum_dir = require_registry_crate("typenum-1.20.1");
    let ver_check_dir = require_registry_crate("version_check-0.9.5");
    let crypto_common_dir = require_registry_crate("crypto-common-0.1.7");

    tmp.write(
        "crates/utiny-abi/Cargo.toml",
        r#"[package]
name = "utiny-abi"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = { version = "=1.0.229", features = ["derive"] }
"#,
    );
    tmp.write(
        "crates/utiny-base/Cargo.toml",
        r#"[package]
name = "utiny-base"
version = "0.1.0"
edition = "2024"

[dependencies]
blake3 = { version = "=1.8.9", default-features = false, features = ["std", "pure"] }
serde = { version = "=1.0.229", features = ["derive"] }
serde_json = "=1.0.154"
sha2 = "=0.10.9"
"#,
    );
    tmp.write(
        "crates/utiny-ir/Cargo.toml",
        r#"[package]
name = "utiny-ir"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = { version = "=1.0.229", features = ["derive"] }
serde_json = "=1.0.154"
sha2 = "=0.10.9"
utiny-abi = { path = "../utiny-abi" }
utiny-base = { path = "../utiny-base" }
"#,
    );

    let root_toml = format!(
        r#"[workspace]
members = [".", "crates/utiny-abi", "crates/utiny-base", "crates/utiny-ir"]

[package]
name = "w11c_selfhost_app"
version = "0.1.0"
edition = "2024"

[dependencies]
utiny-abi = {{ path = "crates/utiny-abi" }}
utiny-base = {{ path = "crates/utiny-base" }}
utiny-ir = {{ path = "crates/utiny-ir" }}
serde_json = "=1.0.154"

[patch.crates-io]
serde = {{ path = "{}" }}
serde_core = {{ path = "{}" }}
serde_derive = {{ path = "{}" }}
proc-macro2 = {{ path = "{}" }}
unicode-ident = {{ path = "{}" }}
quote = {{ path = "{}" }}
syn = {{ path = "{}" }}
blake3 = {{ path = "{}" }}
arrayvec = {{ path = "{}" }}
cc = {{ path = "{}" }}
find-msvc-tools = {{ path = "{}" }}
shlex = {{ path = "{}" }}
cfg-if = {{ path = "{}" }}
constant_time_eq = {{ path = "{}" }}
rustversion = {{ path = "{}" }}
cpufeatures = {{ path = "{}" }}
libc = {{ path = "{}" }}
serde_json = {{ path = "{}" }}
itoa = {{ path = "{}" }}
memchr = {{ path = "{}" }}
zmij = {{ path = "{}" }}
sha2 = {{ path = "{}" }}
digest = {{ path = "{}" }}
block-buffer = {{ path = "{}" }}
generic-array = {{ path = "{}" }}
typenum = {{ path = "{}" }}
version_check = {{ path = "{}" }}
crypto-common = {{ path = "{}" }}
"#,
        serde_dir.display(),
        serde_core_dir.display(),
        serde_derive_dir.display(),
        proc_macro2_dir.display(),
        unicode_ident_dir.display(),
        quote_dir.display(),
        syn_dir.display(),
        blake3_dir.display(),
        arrayvec_dir.display(),
        cc_dir.display(),
        find_msvc_dir.display(),
        shlex_dir.display(),
        cfg_if_dir.display(),
        cteq_dir.display(),
        rustversion_dir.display(),
        cpufeatures03_dir.display(),
        libc_dir.display(),
        serde_json_dir.display(),
        itoa_dir.display(),
        memchr_dir.display(),
        zmij_dir.display(),
        sha2_dir.display(),
        digest_dir.display(),
        block_buf_dir.display(),
        generic_arr_dir.display(),
        typenum_dir.display(),
        ver_check_dir.display(),
        crypto_common_dir.display(),
    );
    let _ = cpufeatures02_dir;
    tmp.write("Cargo.toml", &root_toml);
    tmp.write(
        "src/main.rs",
        r#"use utiny_abi::ABI_ID;
use utiny_base::hash::{blake3_hex, sha256_hex};
use utiny_ir::ssa::{
    BinOp, CallingConv, GepIndex, GlobalData, GlobalInit, ICmpPred, Inst, Linkage, PassManager,
    SsaModuleBuilder, SsaType, SsaTypeTable, SymbolRef, Term, dump_ssa_module, link_ssa_modules,
    verify_ssa,
};

fn build_mod_a() -> utiny_ir::ssa::SsaModule<utiny_ir::ssa::Unverified> {
    let mut b = SsaModuleBuilder::new("mod_a", "x86_64-unknown-linux-gnu");
    let pair_ty = b.intern_type(SsaType::Struct {
        name: Some("Pair".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::I64],
        packed: false,
    });
    let tls_gid = b.add_global(GlobalData {
        name: "tls_counter".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::External,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I64,
            value: 17,
        },
        span: None,
    });

    let ext_fn = b.declare_function(
        "mod_b_fold",
        CallingConv::C,
        vec![SsaTypeTable::I64],
        SsaTypeTable::I64,
        false,
    );

    // Internal callee with entry static alloca (tests Wave 11B InlinePass hoisting).
    let mut hfb = b.begin_function(
        "helper_leaf",
        Linkage::Internal,
        CallingConv::C,
        vec![("v", SsaTypeTable::I64)],
        SsaTypeTable::I64,
        false,
    );
    let h_entry = hfb.new_block("entry");
    hfb.set_entry(h_entry);
    let hv = hfb.param_value(0);
    let hslot = hfb.alloca(h_entry, SsaTypeTable::I64, 8);
    let h_seven = hfb.emit(
        h_entry,
        SsaTypeTable::I64,
        Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 7,
        },
    );
    let h_sum = hfb.emit(
        h_entry,
        SsaTypeTable::I64,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: hv,
            rhs: h_seven,
        },
    );
    hfb.emit(
        h_entry,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: hslot,
            val: h_sum,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let h_res = hfb.emit(
        h_entry,
        SsaTypeTable::I64,
        Inst::Load {
            ptr: hslot,
            ty: SsaTypeTable::I64,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    hfb.terminate(h_entry, Term::Ret(Some(h_res)));
    let helper_id = b.finish_function(hfb);

    // Main kernel with struct Memset/Memcpy, cross-block diamond, loop, TLS load, and calls.
    let mut fb = b.begin_function(
        "kernel_a",
        Linkage::External,
        CallingConv::C,
        vec![("n", SsaTypeTable::I64)],
        SsaTypeTable::I64,
        false,
    );
    let entry = fb.new_block("entry");
    let then_bb = fb.new_block("then");
    let else_bb = fb.new_block("else");
    let loop_hdr = fb.new_block("loop_hdr");
    let loop_body = fb.new_block("loop_body");
    let exit_bb = fb.new_block("exit");
    fb.set_entry(entry);

    let n = fb.param_value(0);
    let s1 = fb.alloca(entry, pair_ty, 8);
    let s2 = fb.alloca(entry, pair_ty, 8);
    let c0_i8 = fb.emit(
        entry,
        SsaTypeTable::I8,
        Inst::ConstInt {
            ty: SsaTypeTable::I8,
            value: 0,
        },
    );
    let c16 = fb.emit(
        entry,
        SsaTypeTable::I64,
        Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 16,
        },
    );
    let c0 = fb.emit(
        entry,
        SsaTypeTable::I64,
        Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 0,
        },
    );
    let c1 = fb.emit(
        entry,
        SsaTypeTable::I64,
        Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 1,
        },
    );
    let c3 = fb.emit(
        entry,
        SsaTypeTable::I64,
        Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 3,
        },
    );
    fb.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Memset {
            dst: s1,
            val: c0_i8,
            len: c16,
            volatile: false,
        },
    );
    let s1_f0 = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: s1,
            base_ty: pair_ty,
            indices: vec![GepIndex::Elem(c0), GepIndex::Field(0)],
        },
    );
    fb.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: s1_f0,
            val: n,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    fb.memcpy(entry, s2, s1, c16, false);
    let tls_ptr = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(tls_gid),
        },
    );
    let tls_val = fb.emit(
        entry,
        SsaTypeTable::I64,
        Inst::Load {
            ptr: tls_ptr,
            ty: SsaTypeTable::I64,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let cond = fb.emit(
        entry,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Sgt,
            lhs: n,
            rhs: c0,
        },
    );
    fb.terminate(
        entry,
        Term::CondBr {
            cond,
            then_bb,
            else_bb,
        },
    );

    let s2_f0 = fb.emit(
        then_bb,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: s2,
            base_ty: pair_ty,
            indices: vec![GepIndex::Elem(c0), GepIndex::Field(0)],
        },
    );
    let from_s2 = fb.emit(
        then_bb,
        SsaTypeTable::I64,
        Inst::Load {
            ptr: s2_f0,
            ty: SsaTypeTable::I64,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let hcall = fb.emit(
        then_bb,
        SsaTypeTable::I64,
        Inst::Call {
            callee: helper_id,
            args: vec![from_s2],
        },
    );
    let then_val = fb.emit(
        then_bb,
        SsaTypeTable::I64,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: hcall,
            rhs: tls_val,
        },
    );
    fb.terminate(then_bb, Term::Br(loop_hdr));

    let else_val = fb.emit(
        else_bb,
        SsaTypeTable::I64,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: tls_val,
            rhs: c3,
        },
    );
    fb.terminate(else_bb, Term::Br(loop_hdr));

    let init_acc = fb.emit(
        loop_hdr,
        SsaTypeTable::I64,
        Inst::Phi {
            incoming: vec![(then_bb, then_val), (else_bb, else_val)],
        },
    );
    let idx_val = fb.emit(
        loop_hdr,
        SsaTypeTable::I64,
        Inst::Phi {
            incoming: vec![(then_bb, c0), (else_bb, c0)],
        },
    );
    let cont = fb.emit(
        loop_hdr,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Slt,
            lhs: idx_val,
            rhs: c3,
        },
    );
    fb.terminate(
        loop_hdr,
        Term::CondBr {
            cond: cont,
            then_bb: loop_body,
            else_bb: exit_bb,
        },
    );

    let next_acc = fb.emit(
        loop_body,
        SsaTypeTable::I64,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: init_acc,
            rhs: idx_val,
        },
    );
    let next_idx = fb.emit(
        loop_body,
        SsaTypeTable::I64,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: idx_val,
            rhs: c1,
        },
    );
    fb.terminate(loop_body, Term::Br(loop_hdr));

    let final_val = fb.emit(
        exit_bb,
        SsaTypeTable::I64,
        Inst::Call {
            callee: ext_fn,
            args: vec![init_acc],
        },
    );
    fb.terminate(exit_bb, Term::Ret(Some(final_val)));

    let kernel_id = b.finish_function(fb);
    let mut mod_a = b.finish();
    mod_a.data_mut().set_global_thread_local(tls_gid, true);
    let f = mod_a.data_mut().functions.get_mut(kernel_id.0).expect("kernel_a");
    let hdr = f.blocks.get_mut(loop_hdr.0).expect("loop_hdr");
    if let Inst::Phi { incoming } = &mut hdr.insts[0].inst {
        incoming.push((loop_body, next_acc));
    }
    if let Inst::Phi { incoming } = &mut hdr.insts[1].inst {
        incoming.push((loop_body, next_idx));
    }
    mod_a
}

fn build_mod_b() -> utiny_ir::ssa::SsaModule<utiny_ir::ssa::Unverified> {
    let mut b = SsaModuleBuilder::new("mod_b", "x86_64-unknown-linux-gnu");
    let mut fb = b.begin_function(
        "mod_b_fold",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I64)],
        SsaTypeTable::I64,
        false,
    );
    let entry = fb.new_block("entry");
    fb.set_entry(entry);
    let x = fb.param_value(0);
    let c5 = fb.emit(
        entry,
        SsaTypeTable::I64,
        Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 5,
        },
    );
    let prod = fb.emit(
        entry,
        SsaTypeTable::I64,
        Inst::BinOp {
            op: BinOp::Mul,
            lhs: x,
            rhs: c5,
        },
    );
    fb.terminate(entry, Term::Ret(Some(prod)));
    b.finish_function(fb);
    b.finish()
}

fn main() {
    let va = verify_ssa(build_mod_a()).expect("verify mod_a");
    let vb = verify_ssa(build_mod_b()).expect("verify mod_b");
    let linked = link_ssa_modules("selfhost_linked", &[va, vb]).expect("link modules");
    let before_txt = dump_ssa_module(linked.data());
    let pm = PassManager::for_opt_level(2);
    let (opted, stats) = pm.run(linked).expect("run -O2 pass manager");
    let after_txt = dump_ssa_module(opted.data());
    let json = serde_json::to_string(opted.data()).expect("serialize ssa json");
    let b3 = blake3_hex(after_txt.as_bytes());
    let s2 = sha256_hex(json.as_bytes());
    println!("abi={ABI_ID}");
    println!(
        "stats rounds={} changed={} total={}",
        stats.rounds, stats.changed_passes, stats.total_runs
    );
    println!(
        "before_lines={} after_lines={} json_len={} tls_globals={}",
        before_txt.lines().count(),
        after_txt.lines().count(),
        json.len(),
        opted.data().thread_local_globals().len()
    );
    println!("blake3={b3}");
    println!("sha256={s2}");
    println!("ir_preview:\n{}", after_txt);
}
"#,
    );
    tmp
}

// TEST-V2-W11-11C-SELFHOST-01
#[test]
fn test_v2_w11_11c_selfhost_utiny_ir() {
    let tmp = setup_selfhost_utiny_ir_app("w11c-selfhost");
    let ws_root = tmp.0.clone();
    run_w11c_plugin_diff_test(
        "TEST-V2-W11-11C-SELFHOST-01",
        "w11c_selfhost_app",
        &ws_root,
        &tmp,
        &[
            "utiny_abi.",
            "utiny_base.",
            "utiny_ir.",
            "w11c_selfhost_app.",
        ],
        20,
    );
}

fn setup_syn_quote_app(tag: &str) -> TempDir {
    let syn_dir = require_registry_crate("syn-3.0.12");
    let quote_dir = require_registry_crate("quote-1.0.47");
    let proc_macro2_dir = require_registry_crate("proc-macro2-1.0.113");
    let unicode_ident_dir = require_registry_crate("unicode-ident-1.0.27");

    let tmp = TempDir::new(tag);
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "w11c_syn_app"
version = "0.1.0"
edition = "2024"

[dependencies]
syn = {{ path = "{}", default-features = false, features = ["parsing", "printing", "full", "clone-impls", "visit-mut"] }}
quote = {{ path = "{}", default-features = false }}
proc-macro2 = {{ path = "{}", default-features = false, features = ["span-locations"] }}
unicode-ident = {{ path = "{}" }}

[patch.crates-io]
quote = {{ path = "{}" }}
proc-macro2 = {{ path = "{}" }}
unicode-ident = {{ path = "{}" }}
"#,
        syn_dir.display(),
        quote_dir.display(),
        proc_macro2_dir.display(),
        unicode_ident_dir.display(),
        quote_dir.display(),
        proc_macro2_dir.display(),
        unicode_ident_dir.display(),
    );
    tmp.write("Cargo.toml", &cargo_toml);
    tmp.write(
        "src/main.rs",
        r##"use quote::quote;
use syn::visit_mut::{self, VisitMut};
use syn::{Expr, File, Ident, Item};

struct RenameVisitor {
    renamed: usize,
    closures: usize,
    matches: usize,
}

impl VisitMut for RenameVisitor {
    fn visit_ident_mut(&mut self, i: &mut Ident) {
        if i == "compute" {
            *i = Ident::new("utiny_compute", i.span());
            self.renamed += 1;
        }
        visit_mut::visit_ident_mut(self, i);
    }

    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Closure(_) => self.closures += 1,
            Expr::Match(_) => self.matches += 1,
            _ => {}
        }
        visit_mut::visit_expr_mut(self, expr);
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 14695981039346656037;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(1099511628211);
    }
    h
}

fn main() {
    let sample = r#"
        pub struct Boxed<T: Clone> {
            pub value: T,
            pub tag: u32,
        }

        pub enum Op<T> {
            Keep(T),
            Scale(i64),
            Zero,
        }

        impl<T: Clone> Boxed<T> {
            pub fn compute(&self, op: Op<T>) -> i64 {
                let mapper = |k: i64| k.wrapping_mul(3) + 1;
                match op {
                    Op::Keep(_) => mapper(self.tag as i64),
                    Op::Scale(s) => mapper(s + self.tag as i64),
                    Op::Zero => 0,
                }
            }
        }
    "#;
    let mut file: File = syn::parse_str(sample).expect("parse rust sample");
    let mut structs = 0usize;
    let mut enums = 0usize;
    let mut impls = 0usize;
    for item in &file.items {
        match item {
            Item::Struct(_) => structs += 1,
            Item::Enum(_) => enums += 1,
            Item::Impl(_) => impls += 1,
            _ => {}
        }
    }
    let mut visitor = RenameVisitor {
        renamed: 0,
        closures: 0,
        matches: 0,
    };
    visitor.visit_file_mut(&mut file);
    let emitted = quote!(#file).to_string();
    let hash = fnv1a(emitted.as_bytes());
    println!(
        "items={} structs={} enums={} impls={} renamed={} closures={} matches={} out_len={} fnv={hash:016x}",
        file.items.len(),
        structs,
        enums,
        impls,
        visitor.renamed,
        visitor.closures,
        visitor.matches,
        emitted.len()
    );
    println!("has_renamed={}", emitted.contains("utiny_compute"));
    println!("snippet={}", &emitted[..emitted.len().min(120)]);
}
"##,
    );
    tmp
}

// TEST-V2-W11-11C-RUST-SYN-01
#[test]
fn test_v2_w11_11c_rust_syn_quote_proc_macro2() {
    let tmp = setup_syn_quote_app("w11c-syn-quote");
    let ws_root = tmp.0.clone();
    run_w11c_plugin_diff_test(
        "TEST-V2-W11-11C-RUST-SYN-01",
        "w11c_syn_app",
        &ws_root,
        &tmp,
        &["syn.", "quote.", "proc_macro2.", "w11c_syn_app."],
        20,
    );
}

fn setup_conc_sha2_app(tag: &str) -> TempDir {
    let parking_lot_dir = require_registry_crate("parking_lot-0.12.5");
    let parking_lot_core_dir = require_registry_crate("parking_lot_core-0.9.12");
    let lock_api_dir = require_registry_crate("lock_api-0.4.14");
    let scopeguard_dir = require_registry_crate("scopeguard-1.2.0");
    let cfg_if_dir = require_registry_crate("cfg-if-1.0.5");
    let cb_deque_dir = require_registry_crate("crossbeam-deque-0.8.8");
    let cb_queue_dir = require_registry_crate("crossbeam-queue-0.3.14");
    let cb_epoch_dir = require_registry_crate("crossbeam-epoch-0.9.21");
    let cb_utils_dir = require_registry_crate("crossbeam-utils-0.8.23");
    let smallvec_dir = require_registry_crate("smallvec-1.16.7");
    let sha2_dir = require_registry_crate("sha2-0.10.9");
    let digest_dir = require_registry_crate("digest-0.10.7");
    let block_buf_dir = require_registry_crate("block-buffer-0.10.4");
    let crypto_common_dir = require_registry_crate("crypto-common-0.1.7");
    let generic_arr_dir = require_registry_crate("generic-array-0.14.7");
    let typenum_dir = require_registry_crate("typenum-1.20.1");
    let ver_check_dir = require_registry_crate("version_check-0.9.5");
    let cpufeatures02_dir = require_registry_crate("cpufeatures-0.2.17");
    let libc_dir = require_registry_crate("libc-0.2.191");

    let tmp = TempDir::new(tag);
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "w11c_conc_app"
version = "0.1.0"
edition = "2024"

[dependencies]
parking_lot = {{ path = "{}" }}
crossbeam-deque = {{ path = "{}" }}
crossbeam-queue = {{ path = "{}" }}
crossbeam-epoch = {{ path = "{}" }}
crossbeam-utils = {{ path = "{}" }}
smallvec = {{ path = "{}" }}
sha2 = {{ path = "{}", default-features = false, features = ["std"] }}

[patch.crates-io]
parking_lot_core = {{ path = "{}" }}
lock_api = {{ path = "{}" }}
scopeguard = {{ path = "{}" }}
cfg-if = {{ path = "{}" }}
crossbeam-epoch = {{ path = "{}" }}
crossbeam-utils = {{ path = "{}" }}
smallvec = {{ path = "{}" }}
digest = {{ path = "{}" }}
block-buffer = {{ path = "{}" }}
crypto-common = {{ path = "{}" }}
generic-array = {{ path = "{}" }}
typenum = {{ path = "{}" }}
version_check = {{ path = "{}" }}
cpufeatures = {{ path = "{}" }}
libc = {{ path = "{}" }}
"#,
        parking_lot_dir.display(),
        cb_deque_dir.display(),
        cb_queue_dir.display(),
        cb_epoch_dir.display(),
        cb_utils_dir.display(),
        smallvec_dir.display(),
        sha2_dir.display(),
        parking_lot_core_dir.display(),
        lock_api_dir.display(),
        scopeguard_dir.display(),
        cfg_if_dir.display(),
        cb_epoch_dir.display(),
        cb_utils_dir.display(),
        smallvec_dir.display(),
        digest_dir.display(),
        block_buf_dir.display(),
        crypto_common_dir.display(),
        generic_arr_dir.display(),
        typenum_dir.display(),
        ver_check_dir.display(),
        cpufeatures02_dir.display(),
        libc_dir.display(),
    );
    tmp.write("Cargo.toml", &cargo_toml);
    tmp.write(
        "src/main.rs",
        r#"use std::sync::Arc;
use std::thread;

use crossbeam_deque::{Injector, Steal, Worker};
use crossbeam_queue::ArrayQueue;
use parking_lot::{Mutex, RwLock};
use sha2::{Digest, Sha256};
use smallvec::{SmallVec, smallvec};

const N_TASKS: usize = 64;

fn work_task(idx: usize) -> [u8; 32] {
    let mut sv: SmallVec<[u64; 8]> = smallvec![idx as u64, (idx as u64).wrapping_mul(31) + 7];
    let mut x = (idx as u64).wrapping_add(11);
    for _ in 0..10 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        sv.push(x >> 32);
    }
    let mut hasher = Sha256::new();
    for v in &sv {
        hasher.update(v.to_le_bytes());
    }
    hasher.finalize().into()
}

fn main() {
    let injector = Arc::new(Injector::<usize>::new());
    let done_q = Arc::new(ArrayQueue::<usize>::new(N_TASKS));
    let results = Arc::new(Mutex::new(vec![[0u8; 32]; N_TASKS]));
    let weights = Arc::new(RwLock::new(vec![0u64; N_TASKS]));

    for i in 0..N_TASKS {
        injector.push(i);
    }

    let workers: Vec<Worker<usize>> = (0..4).map(|_| Worker::new_fifo()).collect();
    let stealers: Vec<_> = workers.iter().map(|w| w.stealer()).collect();

    thread::scope(|s| {
        for (tid, local) in workers.into_iter().enumerate() {
            let inj = Arc::clone(&injector);
            let st = stealers.clone();
            let res = Arc::clone(&results);
            let wt = Arc::clone(&weights);
            let dq = Arc::clone(&done_q);
            s.spawn(move || {
                loop {
                    let task = local.pop().or_else(|| {
                        std::iter::repeat_with(|| {
                            inj.steal_batch_and_pop(&local)
                                .or_else(|| st.iter().map(|s| s.steal()).collect())
                        })
                        .find(|s| !s.is_retry())
                        .and_then(Steal::success)
                    });
                    let Some(idx) = task else {
                        break;
                    };
                    let digest = work_task(idx);
                    let w = u64::from_le_bytes(digest[0..8].try_into().unwrap()) ^ (idx as u64);
                    let _ = tid;
                    res.lock()[idx] = digest;
                    wt.write()[idx] = w;
                    let _ = dq.push(idx);
                }
            });
        }
    });

    let done_count = done_q.len();
    let res_guard = results.lock();
    let wt_guard = weights.read();
    let mut final_hash = Sha256::new();
    let mut total_xor = 0u64;
    for i in 0..N_TASKS {
        final_hash.update(res_guard[i]);
        total_xor ^= wt_guard[i].rotate_left((i % 17) as u32);
    }
    let out = final_hash.finalize();
    let mut hex = String::with_capacity(64);
    for b in out {
        hex.push_str(&format!("{b:02x}"));
    }
    println!("tasks={N_TASKS} done={done_count} xor={total_xor:016x} sha256={hex}");
}
"#,
    );
    tmp
}

// TEST-V2-W11-11C-RUST-CONC-01
#[test]
fn test_v2_w11_11c_rust_parking_lot_crossbeam_sha2() {
    let tmp = setup_conc_sha2_app("w11c-conc-sha2");
    let ws_root = tmp.0.clone();
    run_w11c_plugin_diff_test(
        "TEST-V2-W11-11C-RUST-CONC-01",
        "w11c_conc_app",
        &ws_root,
        &tmp,
        &[
            "parking_lot.",
            "crossbeam_deque.",
            "crossbeam_queue.",
            "sha2.",
            "w11c_conc_app.",
        ],
        20,
    );
}

// TEST-V2-W12-12A-LLVM-USED-01
#[test]
fn test_v2_w12_12a_used_linker_emits_llvm_used_and_survives_gc() {
    let tmp = TempDir::new("w12a-llvm-used");
    let src = tmp.write(
        "used_linker.rs",
        r#"#![feature(used_with_arg)]

#[used(linker)]
#[unsafe(no_mangle)]
static KEEP_LINKER_SYM: u32 = 0x12345678;

#[used(compiler)]
#[unsafe(no_mangle)]
static KEEP_COMPILER_SYM: u32 = 0xCAFEBABE;

fn main() {
    println!("ok");
}
"#,
    );
    let out_bin = tmp.path("used_linker_bin");
    let ir_dir = tmp.path("ir");
    fs::create_dir_all(&ir_dir).expect("mkdir ir");
    let res = run_rustc_utiny(
        &src,
        &out_bin,
        &["-C", "link-arg=-Wl,--gc-sections"],
        Some(&ir_dir),
    );
    assert!(
        res.status.success(),
        "rustc_codegen_utiny failed:\n{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let mut saw_llvm_used = false;
    let mut saw_compiler_used = false;
    for entry in fs::read_dir(&ir_dir).expect("read ir dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|s| s.to_str()) == Some("ll") {
            let ir = fs::read_to_string(&path).expect("read ll");
            for line in ir.lines() {
                if line.starts_with("@llvm.used = appending global")
                    && line.contains("@KEEP_LINKER_SYM")
                {
                    assert!(
                        !line.contains("@KEEP_COMPILER_SYM"),
                        "KEEP_COMPILER_SYM must not be in @llvm.used: {line}"
                    );
                    saw_llvm_used = true;
                }
                if line.starts_with("@llvm.compiler.used = appending global")
                    && line.contains("@KEEP_COMPILER_SYM")
                {
                    assert!(
                        !line.contains("@KEEP_LINKER_SYM"),
                        "KEEP_LINKER_SYM must not be in @llvm.compiler.used: {line}"
                    );
                    saw_compiler_used = true;
                }
            }
        }
    }
    assert!(
        saw_llvm_used,
        "expected @llvm.used containing @KEEP_LINKER_SYM"
    );
    assert!(
        saw_compiler_used,
        "expected @llvm.compiler.used containing @KEEP_COMPILER_SYM"
    );

    let nm = Command::new("nm").arg(&out_bin).output().expect("run nm");
    assert!(nm.status.success());
    let nm_out = String::from_utf8_lossy(&nm.stdout);
    assert!(
        nm_out.contains("KEEP_LINKER_SYM"),
        "KEEP_LINKER_SYM must survive --gc-sections:\n{nm_out}"
    );
}

fn setup_selfhost_stage2_c_compiler_app(tag: &str) -> TempDir {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root")
        .to_path_buf();

    let tmp = TempDir::new(tag);
    for krate in [
        "utiny-abi",
        "utiny-base",
        "utiny-ir",
        "utiny-frontend-kit",
        "utiny-frontend-spi",
        "utiny-frontend-c",
        "utiny-backend-llvm",
    ] {
        copy_dir_all(
            &repo_root.join("crates").join(krate).join("src"),
            &tmp.path(&format!("crates/{krate}/src")),
        );
    }

    let serde_dir = require_registry_crate("serde-1.0.229");
    let serde_core_dir = require_registry_crate("serde_core-1.0.229");
    let serde_derive_dir = require_registry_crate("serde_derive-1.0.229");
    let proc_macro2_dir = require_registry_crate("proc-macro2-1.0.107");
    let unicode_ident_dir = require_registry_crate("unicode-ident-1.0.27");
    let quote_dir = require_registry_crate("quote-1.0.47");
    let syn_dir = require_registry_crate("syn-3.0.10");
    let blake3_dir = require_registry_crate("blake3-1.8.9");
    let arrayvec_dir = require_registry_crate("arrayvec-0.7.9");
    let cc_dir = require_registry_crate("cc-1.16.0");
    let find_msvc_dir = require_registry_crate("find-msvc-tools-0.1.18");
    let shlex_dir = require_registry_crate("shlex-2.0.1");
    let cfg_if_dir = require_registry_crate("cfg-if-1.0.5");
    let cteq_dir = require_registry_crate("constant_time_eq-0.6.2");
    let rustversion_dir = require_registry_crate("rustversion-1.0.23");
    let cpufeatures03_dir = require_registry_crate("cpufeatures-0.3.2");
    let libc_dir = require_registry_crate("libc-0.2.191");
    let serde_json_dir = require_registry_crate("serde_json-1.0.154");
    let itoa_dir = require_registry_crate("itoa-1.0.19");
    let memchr_dir = require_registry_crate("memchr-2.8.3");
    let zmij_dir = require_registry_crate("zmij-1.0.23");
    let sha2_dir = require_registry_crate("sha2-0.10.9");
    let digest_dir = require_registry_crate("digest-0.10.7");
    let block_buf_dir = require_registry_crate("block-buffer-0.10.4");
    let generic_arr_dir = require_registry_crate("generic-array-0.14.7");
    let typenum_dir = require_registry_crate("typenum-1.20.1");
    let ver_check_dir = require_registry_crate("version_check-0.9.5");
    let crypto_common_dir = require_registry_crate("crypto-common-0.1.7");
    let object_dir = require_registry_crate("object-0.41.1");
    let crc32fast_dir = require_registry_crate("crc32fast-1.5.6");
    let hashbrown_dir = require_registry_crate("hashbrown-0.17.2");
    let indexmap_dir = require_registry_crate("indexmap-2.15.0");
    let alloc_api2_dir = require_registry_crate("allocator-api2-0.2.22");
    let equivalent_dir = require_registry_crate("equivalent-1.0.3");
    let foldhash_dir = require_registry_crate("foldhash-0.2.0");

    tmp.write(
        "crates/utiny-abi/Cargo.toml",
        r#"[package]
name = "utiny-abi"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = { version = "=1.0.229", features = ["derive"] }
"#,
    );
    tmp.write(
        "crates/utiny-base/Cargo.toml",
        r#"[package]
name = "utiny-base"
version = "0.1.0"
edition = "2024"

[dependencies]
blake3 = { version = "=1.8.9", default-features = false, features = ["std", "pure"] }
serde = { version = "=1.0.229", features = ["derive"] }
serde_json = "=1.0.154"
sha2 = "=0.10.9"
"#,
    );
    tmp.write(
        "crates/utiny-ir/Cargo.toml",
        r#"[package]
name = "utiny-ir"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = { version = "=1.0.229", features = ["derive"] }
serde_json = "=1.0.154"
sha2 = "=0.10.9"
utiny-abi = { path = "../utiny-abi" }
utiny-base = { path = "../utiny-base" }
"#,
    );
    tmp.write(
        "crates/utiny-frontend-kit/Cargo.toml",
        r#"[package]
name = "utiny-frontend-kit"
version = "0.1.0"
edition = "2024"

[dependencies]
utiny-abi = { path = "../utiny-abi" }
utiny-base = { path = "../utiny-base" }
"#,
    );
    tmp.write(
        "crates/utiny-frontend-spi/Cargo.toml",
        r#"[package]
name = "utiny-frontend-spi"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = { version = "=1.0.229", features = ["derive"] }
utiny-base = { path = "../utiny-base" }
utiny-ir = { path = "../utiny-ir" }
"#,
    );
    tmp.write(
        "crates/utiny-frontend-c/Cargo.toml",
        r#"[package]
name = "utiny-frontend-c"
version = "0.1.0"
edition = "2024"

[dependencies]
utiny-base = { path = "../utiny-base" }
utiny-frontend-kit = { path = "../utiny-frontend-kit" }
utiny-frontend-spi = { path = "../utiny-frontend-spi" }
utiny-ir = { path = "../utiny-ir" }
"#,
    );
    tmp.write(
        "crates/utiny-backend-llvm/Cargo.toml",
        r#"[package]
name = "utiny-backend-llvm"
version = "0.1.0"
edition = "2024"

[dependencies]
object = { version = "=0.41.1", default-features = false, features = ["read_core", "write_std", "archive", "elf", "macho"] }
utiny-abi = { path = "../utiny-abi" }
utiny-base = { path = "../utiny-base" }
utiny-ir = { path = "../utiny-ir" }
"#,
    );

    let root_toml = format!(
        r#"[workspace]
members = [
    ".",
    "crates/utiny-abi",
    "crates/utiny-base",
    "crates/utiny-ir",
    "crates/utiny-frontend-kit",
    "crates/utiny-frontend-spi",
    "crates/utiny-frontend-c",
    "crates/utiny-backend-llvm",
]

[package]
name = "w12c_stage2_app"
version = "0.1.0"
edition = "2024"

[dependencies]
utiny-abi = {{ path = "crates/utiny-abi" }}
utiny-base = {{ path = "crates/utiny-base" }}
utiny-ir = {{ path = "crates/utiny-ir" }}
utiny-frontend-kit = {{ path = "crates/utiny-frontend-kit" }}
utiny-frontend-spi = {{ path = "crates/utiny-frontend-spi" }}
utiny-frontend-c = {{ path = "crates/utiny-frontend-c" }}
utiny-backend-llvm = {{ path = "crates/utiny-backend-llvm" }}

[patch.crates-io]
serde = {{ path = "{}" }}
serde_core = {{ path = "{}" }}
serde_derive = {{ path = "{}" }}
proc-macro2 = {{ path = "{}" }}
unicode-ident = {{ path = "{}" }}
quote = {{ path = "{}" }}
syn = {{ path = "{}" }}
blake3 = {{ path = "{}" }}
arrayvec = {{ path = "{}" }}
cc = {{ path = "{}" }}
find-msvc-tools = {{ path = "{}" }}
shlex = {{ path = "{}" }}
cfg-if = {{ path = "{}" }}
constant_time_eq = {{ path = "{}" }}
rustversion = {{ path = "{}" }}
cpufeatures = {{ path = "{}" }}
libc = {{ path = "{}" }}
serde_json = {{ path = "{}" }}
itoa = {{ path = "{}" }}
memchr = {{ path = "{}" }}
zmij = {{ path = "{}" }}
sha2 = {{ path = "{}" }}
digest = {{ path = "{}" }}
block-buffer = {{ path = "{}" }}
generic-array = {{ path = "{}" }}
typenum = {{ path = "{}" }}
version_check = {{ path = "{}" }}
crypto-common = {{ path = "{}" }}
object = {{ path = "{}" }}
crc32fast = {{ path = "{}" }}
hashbrown = {{ path = "{}" }}
indexmap = {{ path = "{}" }}
allocator-api2 = {{ path = "{}" }}
equivalent = {{ path = "{}" }}
foldhash = {{ path = "{}" }}
"#,
        serde_dir.display(),
        serde_core_dir.display(),
        serde_derive_dir.display(),
        proc_macro2_dir.display(),
        unicode_ident_dir.display(),
        quote_dir.display(),
        syn_dir.display(),
        blake3_dir.display(),
        arrayvec_dir.display(),
        cc_dir.display(),
        find_msvc_dir.display(),
        shlex_dir.display(),
        cfg_if_dir.display(),
        cteq_dir.display(),
        rustversion_dir.display(),
        cpufeatures03_dir.display(),
        libc_dir.display(),
        serde_json_dir.display(),
        itoa_dir.display(),
        memchr_dir.display(),
        zmij_dir.display(),
        sha2_dir.display(),
        digest_dir.display(),
        block_buf_dir.display(),
        generic_arr_dir.display(),
        typenum_dir.display(),
        ver_check_dir.display(),
        crypto_common_dir.display(),
        object_dir.display(),
        crc32fast_dir.display(),
        hashbrown_dir.display(),
        indexmap_dir.display(),
        alloc_api2_dir.display(),
        equivalent_dir.display(),
        foldhash_dir.display(),
    );
    tmp.write("Cargo.toml", &root_toml);
    tmp.write(
        "src/main.rs",
        r##"use std::fs;
use std::process::Command;
use std::sync::Arc;

use utiny_abi::TargetSpec;
use utiny_backend_llvm::{
    CompileObjectOpts, EmitOpts, HostToolchain, ProcessToolchainPort, ToolchainConfig,
    emit_ssa_module,
};
use utiny_base::diagnostic::DiagnosticLimits;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::sha256_hex;
use utiny_frontend_c::c_v2::{
    CLowerConfig, CSemaConfig, check_parsed, lower_checked_unit,
    parse_translation_unit_with_pragmas,
};
use utiny_frontend_c::preproc::{CStandard, MemoryHeaderProvider, PreprocConfig, preprocess};
use utiny_ir::ssa::PassManager;

const C_SRC: &str = r#"
extern int printf(const char *fmt, ...);

#define MAKE_TAG(a, b) (((a) << 4) | (b))
#define PASTE(x, y) x##y
#define STR_INNER(x) #x
#define STR(x) STR_INNER(x)
#define MIX_ACC(acc, v) do { (acc) = (acc) * 31 + (v); } while (0)

typedef struct Bits {
    unsigned int tag : 4;
    unsigned int mode : 3;
    unsigned int value : 9;
    int signed_bias : 8;
} Bits;

typedef union Payload {
    Bits bits;
    unsigned int raw;
    double dval;
} Payload;

typedef struct Node {
    int id;
    Payload p;
    struct Node *next;
} Node;

static int PASTE(fib_, rec)(int n) {
    if (n <= 1) return n;
    return fib_rec(n - 1) + fib_rec(n - 2);
}

static int dispatch_vm(const int *ops, int len, int init) {
    static const void *const table[4] = { &&op_add, &&op_mul, &&op_xor, &&op_done };
    int idx = 0;
    int acc = init;
    if (len <= 0) return acc;
    goto *table[ops[idx] & 3];
op_add:
    acc += (idx + 3) * 2;
    idx++;
    if (idx < len) goto *table[ops[idx] & 3];
    goto *table[3];
op_mul:
    acc = acc * 3 - idx;
    idx++;
    if (idx < len) goto *table[ops[idx] & 3];
    goto *table[3];
op_xor:
    acc ^= (idx * 17 + 9);
    idx++;
    if (idx < len) goto *table[ops[idx] & 3];
    goto *table[3];
op_done:
    return acc;
}

static int sum_list(const Node *head) {
    int acc = 0;
    for (const Node *cur = head; cur != 0; cur = cur->next) {
        MIX_ACC(acc, cur->id + (int)cur->p.bits.value + cur->p.bits.signed_bias);
    }
    return acc;
}

int main(void) {
    Node n3 = { 3, { .bits = { .tag = MAKE_TAG(0, 5), .mode = 2, .value = 301, .signed_bias = -12 } }, 0 };
    Node n2 = { 2, { .bits = { .tag = 7, .mode = 5, .value = 123, .signed_bias = 19 } }, &n3 };
    Node n1 = { 1, { .bits = { .tag = 3, .mode = 1, .value = 77, .signed_bias = -5 } }, &n2 };
    int ops[7] = { 0, 1, 2, 0, 2, 1, 0 };
    int vm = dispatch_vm(ops, 7, 11);
    int fb = fib_rec(12);
    int ls = sum_list(&n1);
    Payload fp;
    fp.dval = 3.25 * (double)fb + (double)(vm % 97) * 0.5;
    int fp_int = (int)(fp.dval * 100.0);
    printf("stage2=%s vm=%d fib=%d list=%d fp=%d raw_tag=%u\n",
           STR(UTINY_C11), vm, fb, ls, fp_int, (unsigned int)(n1.p.raw & 0xFu));
    return 0;
}
"#;

fn main() {
    let target = TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("target spec");
    let standard = CStandard::Gnu11;
    let pp_cfg = PreprocConfig::new(target, standard);
    let pp = preprocess("stage2_sample.c", C_SRC, &pp_cfg, &MemoryHeaderProvider::default());
    assert!(!pp.diagnostics.has_errors(), "pp errors: {:?}", pp.diagnostics.items());

    let parsed = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        target,
        standard,
    );
    assert!(!parsed.diagnostics.has_errors(), "parse errors: {:?}", parsed.diagnostics.items());

    let sema_cfg = CSemaConfig {
        target,
        standard,
        pragma_packs: pp.pragma_packs.clone(),
        ..CSemaConfig::new(target, standard)
    };
    let checked = check_parsed(&parsed, &sema_cfg);
    assert!(!checked.diagnostics.has_errors(), "sema errors: {:?}", checked.diagnostics.items());

    let mut lower_diags = DiagnosticBag::new(DiagnosticLimits::default());
    let lower_cfg = CLowerConfig {
        module_id: "stage2_sample".to_owned(),
        source_file: Some("stage2_sample.c".to_owned()),
        target,
        standard,
        freestanding: false,
        ubsan: false,
    };
    let verified = lower_checked_unit(&parsed.tu, &checked, &lower_cfg, &mut lower_diags)
        .expect("lower_checked_unit");
    assert!(!lower_diags.has_errors(), "lower errors: {:?}", lower_diags.items());

    let (opted, stats) = PassManager::for_opt_level(2).run(verified).expect("opt -O2");
    let emit_opts = EmitOpts {
        debug: false,
        opt_level: 0,
        pic: false,
        target_triple: Some("x86_64-unknown-linux-gnu".to_owned()),
        sanitizers: Vec::new(),
        codegen_flags: Vec::new(),
    };
    let emitted = emit_ssa_module(&opted, &emit_opts).expect("emit_ssa_module");
    let ir_sha = sha256_hex(emitted.llvm_ir.as_bytes());

    let toolchain = HostToolchain::discover(
        ToolchainConfig {
            target_triple: Some("x86_64-unknown-linux-gnu".to_owned()),
            ..ToolchainConfig::default()
        },
        Arc::new(ProcessToolchainPort),
    )
    .expect("discover toolchain");
    let obj_bytes = toolchain
        .compile_ir_to_object(
            &emitted.llvm_ir,
            &CompileObjectOpts {
                opt_level: 2,
                debug: false,
                pic: false,
                ..CompileObjectOpts::default()
            },
        )
        .expect("compile_ir_to_object");
    let obj_sha = sha256_hex(&obj_bytes);

    let out_dir = std::env::temp_dir().join(format!("utiny-w12c-stage2-run-{}", std::process::id()));
    let _ = fs::remove_dir_all(&out_dir);
    fs::create_dir_all(&out_dir).expect("mkdir out_dir");
    let obj_path = out_dir.join("stage2_sample.o");
    let exe_path = out_dir.join("stage2_sample.bin");
    fs::write(&obj_path, &obj_bytes).expect("write .o");
    let link = Command::new("clang-18")
        .arg(&obj_path)
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("link with clang-18");
    assert!(
        link.status.success(),
        "clang-18 link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&exe_path).output().expect("run compiled C binary");
    assert!(
        run.status.success(),
        "compiled C binary failed: status={:?} stderr={}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = fs::remove_dir_all(&out_dir);

    println!(
        "stats rounds={} changed={} total={}",
        stats.rounds, stats.changed_passes, stats.total_runs
    );
    println!(
        "ir_len={} ir_lines={} ir_sha256={ir_sha}",
        emitted.llvm_ir.len(),
        emitted.llvm_ir.lines().count()
    );
    println!("obj_len={} obj_sha256={obj_sha}", obj_bytes.len());
    print!("c_stdout={}", String::from_utf8_lossy(&run.stdout));
}
"##,
    );
    tmp
}

// TEST-V2-W12-12C-SELFHOST-STAGE2-01
#[test]
fn test_v2_w12_12c_selfhost_stage2_c_compiler() {
    let tmp = setup_selfhost_stage2_c_compiler_app("w12c-stage2");
    let ws_root = tmp.0.clone();
    run_w11c_plugin_diff_test(
        "TEST-V2-W12-12C-SELFHOST-STAGE2-01",
        "w12c_stage2_app",
        &ws_root,
        &tmp,
        &[
            "utiny_abi.",
            "utiny_base.",
            "utiny_ir.",
            "utiny_frontend_kit.",
            "utiny_frontend_spi.",
            "utiny_frontend_c.",
            "utiny_backend_llvm.",
            "w12c_stage2_app.",
        ],
        60,
    );
}

fn setup_selfhost_salsa_app(tag: &str) -> TempDir {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root")
        .to_path_buf();

    let tmp = TempDir::new(tag);
    for krate in ["utiny-base", "utiny-db"] {
        copy_dir_all(
            &repo_root.join("crates").join(krate).join("src"),
            &tmp.path(&format!("crates/{krate}/src")),
        );
    }

    let crates = [
        ("allocator-api2", "allocator-api2-0.2.22"),
        ("arrayvec", "arrayvec-0.7.9"),
        ("blake3", "blake3-1.8.9"),
        ("block-buffer", "block-buffer-0.10.4"),
        ("boxcar", "boxcar-0.2.14"),
        ("cc", "cc-1.16.0"),
        ("cfg-if", "cfg-if-1.0.5"),
        ("constant_time_eq", "constant_time_eq-0.6.2"),
        ("cpufeatures", "cpufeatures-0.3.2"),
        ("crossbeam-deque", "crossbeam-deque-0.8.8"),
        ("crossbeam-epoch", "crossbeam-epoch-0.9.21"),
        ("crossbeam-queue", "crossbeam-queue-0.3.14"),
        ("crossbeam-utils", "crossbeam-utils-0.8.23"),
        ("crypto-common", "crypto-common-0.1.7"),
        ("digest", "digest-0.10.7"),
        ("either", "either-1.19.0"),
        ("equivalent", "equivalent-1.0.3"),
        ("find-msvc-tools", "find-msvc-tools-0.1.18"),
        ("foldhash", "foldhash-0.2.0"),
        ("generic-array", "generic-array-0.14.7"),
        ("hashbrown", "hashbrown-0.17.2"),
        ("hashlink", "hashlink-0.12.3"),
        ("indexmap", "indexmap-2.15.0"),
        ("intrusive-collections", "intrusive-collections-0.10.3"),
        ("inventory", "inventory-0.3.29"),
        ("itoa", "itoa-1.0.19"),
        ("libc", "libc-0.2.191"),
        ("lock_api", "lock_api-0.4.14"),
        ("memchr", "memchr-2.8.3"),
        ("parking_lot", "parking_lot-0.12.5"),
        ("parking_lot_core", "parking_lot_core-0.9.12"),
        ("pin-project-lite", "pin-project-lite-0.2.19"),
        ("portable-atomic", "portable-atomic-1.15.0"),
        ("proc-macro2", "proc-macro2-1.0.107"),
        ("quote", "quote-1.0.47"),
        ("rayon", "rayon-1.12.0"),
        ("rayon-core", "rayon-core-1.13.0"),
        ("rustc-hash", "rustc-hash-2.1.5"),
        ("rustversion", "rustversion-1.0.23"),
        ("salsa", "salsa-0.28.2"),
        ("salsa-macro-rules", "salsa-macro-rules-0.28.2"),
        ("salsa-macros", "salsa-macros-0.28.2"),
        ("scopeguard", "scopeguard-1.2.0"),
        ("serde", "serde-1.0.229"),
        ("serde_core", "serde_core-1.0.229"),
        ("serde_derive", "serde_derive-1.0.229"),
        ("serde_json", "serde_json-1.0.154"),
        ("sha2", "sha2-0.10.9"),
        ("shlex", "shlex-2.0.1"),
        ("smallvec", "smallvec-1.16.7"),
        ("syn", "syn-3.0.10"),
        ("thin-vec", "thin-vec-0.2.21"),
        ("tracing", "tracing-0.1.45"),
        ("tracing-core", "tracing-core-0.1.37"),
        ("typeid", "typeid-1.0.3"),
        ("typenum", "typenum-1.20.1"),
        ("unicode-ident", "unicode-ident-1.0.27"),
        ("version_check", "version_check-0.9.5"),
        ("zmij", "zmij-1.0.23"),
    ];
    let mut patch_lines = String::new();
    for (name, dir_name) in crates {
        let dir = require_registry_crate(dir_name);
        patch_lines.push_str(&format!("{name} = {{ path = \"{}\" }}\n", dir.display()));
    }

    tmp.write(
        "crates/utiny-base/Cargo.toml",
        r#"[package]
name = "utiny-base"
version = "0.1.0"
edition = "2024"

[dependencies]
blake3 = { version = "=1.8.9", default-features = false, features = ["std", "pure"] }
serde = { version = "=1.0.229", features = ["derive"] }
serde_json = "=1.0.154"
sha2 = "=0.10.9"
"#,
    );
    tmp.write(
        "crates/utiny-db/Cargo.toml",
        r#"[package]
name = "utiny-db"
version = "0.1.0"
edition = "2024"

[dependencies]
blake3 = { version = "=1.8.9", default-features = false, features = ["std", "pure"] }
salsa = "=0.28.2"
serde = { version = "=1.0.229", features = ["derive"] }
serde_json = "=1.0.154"
utiny-base = { path = "../utiny-base" }
"#,
    );
    let root_toml = format!(
        r#"[workspace]
members = [".", "crates/utiny-base", "crates/utiny-db"]

[package]
name = "w12c_salsa_app"
version = "0.1.0"
edition = "2024"

[dependencies]
utiny-base = {{ path = "crates/utiny-base" }}
utiny-db = {{ path = "crates/utiny-db" }}

[patch.crates-io]
{patch_lines}"#
    );
    tmp.write("Cargo.toml", &root_toml);
    tmp.write(
        "src/main.rs",
        r##"use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use utiny_base::hash::blake3_digest;
use utiny_db::{
    CompilationDb, CompilerHooks, FlagsInput, HeaderInput, Setter, SourceInput, TrackedOutput,
    UnitHeaderDepsInput, WorkspaceInput, emit_object_scoped, parse_unit_scoped,
};

struct CountingHooks {
    parse_calls: AtomicUsize,
    ir_calls: AtomicUsize,
    obj_calls: AtomicUsize,
}

impl CountingHooks {
    fn new() -> Self {
        Self {
            parse_calls: AtomicUsize::new(0),
            ir_calls: AtomicUsize::new(0),
            obj_calls: AtomicUsize::new(0),
        }
    }

    fn counts(&self) -> (usize, usize, usize) {
        (
            self.parse_calls.load(Ordering::SeqCst),
            self.ir_calls.load(Ordering::SeqCst),
            self.obj_calls.load(Ordering::SeqCst),
        )
    }
}

impl CompilerHooks for CountingHooks {
    fn parse_unit(&self, source: &[u8], closure_digest: [u8; 32]) -> TrackedOutput<Vec<u8>> {
        self.parse_calls.fetch_add(1, Ordering::SeqCst);
        let text = String::from_utf8_lossy(source);
        let sig_line = text
            .lines()
            .find(|l| !l.trim().starts_with("//") && !l.trim().is_empty())
            .unwrap_or("");
        let mut iface_buf = Vec::new();
        iface_buf.extend_from_slice(sig_line.as_bytes());
        iface_buf.extend_from_slice(&closure_digest);
        let iface = blake3_digest(&iface_buf);
        let mut payload = Vec::from(sig_line.as_bytes());
        payload.extend_from_slice(&closure_digest);
        TrackedOutput {
            value: Some(payload),
            diagnostics: Vec::new(),
            interface_digest: iface,
        }
    }

    fn compile_unit_ir(
        &self,
        parsed: &[u8],
        interface_digest: [u8; 32],
        flags_digest: [u8; 32],
    ) -> TrackedOutput<Vec<u8>> {
        self.ir_calls.fetch_add(1, Ordering::SeqCst);
        let mut buf = Vec::with_capacity(parsed.len() + 64);
        buf.extend_from_slice(parsed);
        buf.extend_from_slice(&interface_digest);
        buf.extend_from_slice(&flags_digest);
        let dig = blake3_digest(&buf);
        TrackedOutput {
            value: Some(dig.to_vec()),
            diagnostics: Vec::new(),
            interface_digest,
        }
    }

    fn emit_object(
        &self,
        ir: &[u8],
        interface_digest: [u8; 32],
        target_triple: &str,
    ) -> TrackedOutput<Vec<u8>> {
        self.obj_calls.fetch_add(1, Ordering::SeqCst);
        let mut buf = Vec::with_capacity(ir.len() + target_triple.len());
        buf.extend_from_slice(ir);
        buf.extend_from_slice(target_triple.as_bytes());
        TrackedOutput {
            value: Some(blake3_digest(&buf).to_vec()),
            diagnostics: Vec::new(),
            interface_digest,
        }
    }
}

fn hex_short(bytes: &[u8]) -> String {
    bytes.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

fn main() {
    let hooks = Arc::new(CountingHooks::new());
    let mut db = CompilationDb::new(hooks.clone());

    let src_a = SourceInput::new(&db, "a.c".to_owned(), b"int a(void) { return 1; }\n".to_vec());
    let src_b = SourceInput::new(&db, "b.c".to_owned(), b"int b(void) { return 2; }\n".to_vec());
    let hdr_a = HeaderInput::new(&db, "a.h".to_owned(), b"#define A 1\n".to_vec());
    let hdr_b = HeaderInput::new(&db, "b.h".to_owned(), b"#define B 2\n".to_vec());
    let flags = FlagsInput::new(
        &db,
        "c11/0.3".to_owned(),
        "x86_64-unknown-linux-gnu".to_owned(),
        vec![("MODE".to_owned(), Some("1".to_owned()))],
        vec!["include".to_owned()],
        vec![],
        2,
        false,
        vec![],
        "utiny-stage2".to_owned(),
    );
    let paths_dig = blake3_digest(b"a.h\0b.h");
    let deps_a = UnitHeaderDepsInput::new(&db, Some(vec![hdr_a]), paths_dig);
    let deps_b = UnitHeaderDepsInput::new(&db, Some(vec![hdr_b]), paths_dig);
    let ws = WorkspaceInput::new(&db, vec![src_a, src_b], vec![hdr_a, hdr_b], flags);

    // Rev 1: cold build
    let oa1 = emit_object_scoped(&db, src_a, deps_a, ws).value.unwrap();
    let ob1 = emit_object_scoped(&db, src_b, deps_b, ws).value.unwrap();
    println!("rev1_cold counts={:?} a={} b={}", hooks.counts(), hex_short(&oa1), hex_short(&ob1));

    // Rev 2: warm reuse hit (zero recomputation)
    let oa2 = emit_object_scoped(&db, src_a, deps_a, ws).value.unwrap();
    let ob2 = emit_object_scoped(&db, src_b, deps_b, ws).value.unwrap();
    assert_eq!(oa1, oa2);
    assert_eq!(ob1, ob2);
    println!("rev2_warm counts={:?} a={} b={}", hooks.counts(), hex_short(&oa2), hex_short(&ob2));

    // Rev 3: single-header invalidation (only a.c recomputes, sibling b.c reuses)
    hdr_a.set_bytes(&mut db).to(b"#define A 99\n".to_vec());
    let oa3 = emit_object_scoped(&db, src_a, deps_a, ws).value.unwrap();
    let ob3 = emit_object_scoped(&db, src_b, deps_b, ws).value.unwrap();
    assert_ne!(oa1, oa3);
    assert_eq!(ob1, ob3);
    println!("rev3_hdr_a counts={:?} a={} b={}", hooks.counts(), hex_short(&oa3), hex_short(&ob3));

    // Rev 4: comment-only change on b.c (early cutoff skips IR/obj!)
    src_b.set_bytes(&mut db).to(b"// comment\nint b(void) { return 2; }\n".to_vec());
    let _pb4 = parse_unit_scoped(&db, src_b, deps_b, ws);
    let ob4 = emit_object_scoped(&db, src_b, deps_b, ws).value.unwrap();
    assert_eq!(ob1, ob4);
    println!("rev4_cutoff counts={:?} b={}", hooks.counts(), hex_short(&ob4));

    // Rev 5: opt-level flag change invalidates IR/obj for both without reparsing
    flags.set_opt_level(&mut db).to(0);
    let oa5 = emit_object_scoped(&db, src_a, deps_a, ws).value.unwrap();
    let ob5 = emit_object_scoped(&db, src_b, deps_b, ws).value.unwrap();
    assert_ne!(oa3, oa5);
    assert_ne!(ob4, ob5);
    println!("rev5_flags counts={:?} a={} b={}", hooks.counts(), hex_short(&oa5), hex_short(&ob5));
}
"##,
    );
    tmp
}

// TEST-V2-W12-12C-SELFHOST-SALSA-01
#[test]
fn test_v2_w12_12c_selfhost_utiny_db_salsa() {
    let tmp = setup_selfhost_salsa_app("w12c-salsa");
    let ws_root = tmp.0.clone();
    run_w11c_plugin_diff_test(
        "TEST-V2-W12-12C-SELFHOST-SALSA-01",
        "w12c_salsa_app",
        &ws_root,
        &tmp,
        &["utiny_base.", "utiny_db.", "salsa.", "w12c_salsa_app."],
        30,
    );
}
