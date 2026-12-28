//! Shared native execution & upstream `clang` differential oracle helpers,
//! plus the single Cargo 1.100-safe `utiny_bin()` resolver for root tests.

#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use std::sync::Arc;
use utiny_backend::codegen::emit_program;
use utiny_backend::driver::{ToolchainDriver, ToolchainOptions};
use utiny_backend::runtime::required_components;
use utiny_backend::spi::CodegenOptions;
use utiny_backend_llvm::spi::{EmitOpts, LlvmSsaEmitter, NativeEmitter};
use utiny_backend_llvm::toolchain::{
    CompileObjectOpts, HostToolchain, LinkOpts, ProcessToolchainPort, ToolchainConfig,
};
use utiny_base::diagnostic::Diagnostic;
use utiny_compiler::{CompiledProgram, ProjectInput, Session};
use utiny_driver::artifact_io::NativeBuildRequest;
use utiny_ir::ssa::types::{FloatKind, SsaType};
use utiny_ir::ssa::{SsaModule, Verified};
use utiny_ir::v2::VerifiedIrV2;
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeKind};

static UNIQUE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeRunOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScalarVal {
    Bool(bool),
    Int {
        width: IntWidth,
        signed: bool,
        bits: u64,
    },
    Float32(u32),
    Float64(u64),
    Complex64 {
        re_bits: u32,
        im_bits: u32,
    },
    Complex128 {
        re_bits: u64,
        im_bits: u64,
    },
}

impl ScalarVal {
    pub fn to_json(&self) -> Value {
        match *self {
            Self::Bool(value) => json!({"kind": "bool", "value": value}),
            Self::Int {
                width,
                signed,
                bits,
            } => match (width, signed) {
                (IntWidth::I8, true) => json!({"kind": "i8", "value": bits as i8}),
                (IntWidth::I16, true) => json!({"kind": "i16", "value": bits as i16}),
                (IntWidth::I32, true) => json!({"kind": "i32", "value": bits as i32}),
                (IntWidth::I64, true) => json!({"kind": "i64", "value": bits as i64}),
                (IntWidth::I8, false) => json!({"kind": "u8", "value": bits as u8}),
                (IntWidth::I16, false) => json!({"kind": "u16", "value": bits as u16}),
                (IntWidth::I32, false) => json!({"kind": "u32", "value": bits as u32}),
                (IntWidth::I64, false) => json!({"kind": "u64", "value": bits}),
            },
            Self::Float32(bits) => json!({"kind": "f32", "bits": bits}),
            Self::Float64(bits) => json!({"kind": "f64", "bits": bits}),
            Self::Complex64 { re_bits, im_bits } => {
                json!({"kind": "complex64", "re_bits": re_bits, "im_bits": im_bits})
            }
            Self::Complex128 { re_bits, im_bits } => {
                json!({"kind": "complex128", "re_bits": re_bits, "im_bits": im_bits})
            }
        }
    }

    pub fn display_cli(&self) -> String {
        match *self {
            Self::Bool(b) => b.to_string(),
            Self::Int {
                width,
                signed,
                bits,
            } => match (width, signed) {
                (IntWidth::I8, true) => (bits as i8).to_string(),
                (IntWidth::I16, true) => (bits as i16).to_string(),
                (IntWidth::I32, true) => (bits as i32).to_string(),
                (IntWidth::I64, true) => (bits as i64).to_string(),
                (IntWidth::I8, false) => (bits as u8).to_string(),
                (IntWidth::I16, false) => (bits as u16).to_string(),
                (IntWidth::I32, false) => (bits as u32).to_string(),
                (IntWidth::I64, false) => bits.to_string(),
            },
            Self::Float32(bits) => f32::from_bits(bits).to_string(),
            Self::Float64(bits) => f64::from_bits(bits).to_string(),
            Self::Complex64 { re_bits, im_bits } => {
                format!("({}+{}i)", f32::from_bits(re_bits), f32::from_bits(im_bits))
            }
            Self::Complex128 { re_bits, im_bits } => {
                format!("({}+{}i)", f64::from_bits(re_bits), f64::from_bits(im_bits))
            }
        }
    }

    pub fn from_json(v: &Value) -> Self {
        match v["kind"].as_str().expect("scalar kind") {
            "bool" => Self::Bool(v["value"].as_bool().expect("bool value")),
            "i8" => Self::Int {
                width: IntWidth::I8,
                signed: true,
                bits: (v["value"].as_i64().expect("i8") as i8 as u8) as u64,
            },
            "i16" => Self::Int {
                width: IntWidth::I16,
                signed: true,
                bits: (v["value"].as_i64().expect("i16") as i16 as u16) as u64,
            },
            "i32" => Self::Int {
                width: IntWidth::I32,
                signed: true,
                bits: (v["value"].as_i64().expect("i32") as i32 as u32) as u64,
            },
            "i64" => Self::Int {
                width: IntWidth::I64,
                signed: true,
                bits: v["value"].as_i64().expect("i64") as u64,
            },
            "u8" => Self::Int {
                width: IntWidth::I8,
                signed: false,
                bits: v["value"].as_u64().expect("u8") & 0xff,
            },
            "u16" => Self::Int {
                width: IntWidth::I16,
                signed: false,
                bits: v["value"].as_u64().expect("u16") & 0xffff,
            },
            "u32" => Self::Int {
                width: IntWidth::I32,
                signed: false,
                bits: v["value"].as_u64().expect("u32") & 0xffff_ffff,
            },
            "u64" => Self::Int {
                width: IntWidth::I64,
                signed: false,
                bits: v["value"].as_u64().expect("u64"),
            },
            "f32" => Self::Float32(v["bits"].as_u64().expect("f32 bits") as u32),
            "f64" => Self::Float64(v["bits"].as_u64().expect("f64 bits")),
            "complex64" => Self::Complex64 {
                re_bits: v["re_bits"].as_u64().expect("re_bits") as u32,
                im_bits: v["im_bits"].as_u64().expect("im_bits") as u32,
            },
            "complex128" => Self::Complex128 {
                re_bits: v["re_bits"].as_u64().expect("re_bits"),
                im_bits: v["im_bits"].as_u64().expect("im_bits"),
            },
            other => panic!("unsupported scalar arg kind: {other}"),
        }
    }

    fn llvm_arg(&self) -> String {
        match *self {
            Self::Bool(b) => format!("i1 {}", u8::from(b)),
            Self::Int { width, bits, .. } => match width {
                IntWidth::I8 => format!("i8 {}", bits & 0xff),
                IntWidth::I16 => format!("i16 {}", bits & 0xffff),
                IntWidth::I32 => format!("i32 {}", bits & 0xffff_ffff),
                IntWidth::I64 => format!("i64 {bits}"),
            },
            Self::Float32(bits) => format!("float bitcast (i32 {bits} to float)"),
            Self::Float64(bits) => format!("double bitcast (i64 {bits} to double)"),
            Self::Complex64 { re_bits, im_bits } => format!(
                "{{ float, float }} {{ float bitcast (i32 {re_bits} to float), float bitcast (i32 {im_bits} to float) }}"
            ),
            Self::Complex128 { re_bits, im_bits } => format!(
                "{{ double, double }} {{ double bitcast (i64 {re_bits} to double), double bitcast (i64 {im_bits} to double) }}"
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeExecResult {
    pub values: Vec<ScalarVal>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: i32,
}

fn next_temp_dir(prefix: &str) -> PathBuf {
    let id = UNIQUE_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("utiny-oracle-{prefix}-{}-{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create oracle temp dir");
    dir
}

fn shared_rt_cache() -> &'static Path {
    static CACHE: OnceLock<PathBuf> = OnceLock::new();
    CACHE.get_or_init(|| {
        let dir = std::env::temp_dir().join("utiny-oracle-rt-cache-v1");
        fs::create_dir_all(&dir).expect("create shared oracle runtime cache");
        dir
    })
}

fn llvm_symbol_name(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$' | '-'))
        && !name.chars().next().is_some_and(|c| c.is_ascii_digit());
    if bare {
        format!("@{name}")
    } else {
        format!("@\"{}\"", name.replace('\\', "\\\\").replace('"', "\\22"))
    }
}

fn harness_c_source() -> &'static str {
    r#"#include <stdint.h>
#include <stdio.h>
static void write_u64_pair(const char *path, const char *tag, uint64_t a, uint64_t b) {
    FILE *f = fopen(path, "w");
    if (f) { fprintf(f, "%s %llu %llu\n", tag, (unsigned long long)a, (unsigned long long)b); fclose(f); }
}
void __utiny_rep_unit(const char *p) { write_u64_pair(p, "unit", 0, 0); }
void __utiny_rep_bool(const char *p, uint8_t v) { write_u64_pair(p, "bool", v ? 1 : 0, 0); }
void __utiny_rep_i64(const char *p, uint64_t v) { write_u64_pair(p, "int", v, 0); }
void __utiny_rep_f32(const char *p, uint32_t b) { write_u64_pair(p, "f32", b, 0); }
void __utiny_rep_f64(const char *p, uint64_t b) { write_u64_pair(p, "f64", b, 0); }
void __utiny_rep_c64(const char *p, uint32_t r, uint32_t i) { write_u64_pair(p, "c64", r, i); }
void __utiny_rep_c128(const char *p, uint64_t r, uint64_t i) { write_u64_pair(p, "c128", r, i); }
"#
}

fn cached_harness_obj(driver: &ToolchainDriver) -> PathBuf {
    let obj_path = shared_rt_cache().join("oracle_reporter_v1.o");
    if obj_path.is_file() {
        return obj_path;
    }
    let uniq = format!(
        "{}-{}",
        std::process::id(),
        UNIQUE_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let tmp = shared_rt_cache().join(format!(".oracle_reporter_{uniq}.o.tmp"));
    let mut child = Command::new(driver.cc_path())
        .args(["-x", "c", "-std=c11", "-O2", "-c", "-", "-o"])
        .arg(&tmp)
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn oracle reporter compiler");
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(harness_c_source().as_bytes())
            .expect("write oracle reporter source to stdin");
    }
    let status = child.wait().expect("wait for oracle reporter compiler");
    if !status.success() {
        let _ = fs::remove_file(&tmp);
        panic!("failed to compile oracle reporter: {status}");
    }
    if let Err(e) = fs::rename(&tmp, &obj_path) {
        let _ = fs::remove_file(&tmp);
        assert!(
            obj_path.is_file(),
            "failed to publish oracle reporter object: {e}"
        );
    }
    obj_path
}

fn extract_trap_diagnostic(stderr: &[u8], exit_code: i32) -> Box<Diagnostic> {
    let text = String::from_utf8_lossy(stderr);
    if let Some(line) = text.lines().find(|l| l.contains("utiny runtime trap: ")) {
        let code = line
            .rfind('(')
            .and_then(|s| {
                let rest = &line[s + 1..];
                let e = rest.find(')')?;
                Some(&rest[..e])
            })
            .unwrap_or("E-NATIVE-TRAP");
        let mut d = Diagnostic::project_config(code, line.trim().to_owned(), "");
        d.category = "runtime_fault".to_owned();
        d.stage = "execute".to_owned();
        return d;
    }
    let mut d = Diagnostic::project_config(
        "E-NATIVE-TRAP",
        format!(
            "native execution exited with code {exit_code}: {}",
            text.trim()
        ),
        "",
    );
    d.category = "runtime_fault".to_owned();
    d.stage = "execute".to_owned();
    d
}

/// Compiles `program` via `utiny-backend`'s LLVM IR codegen + host `clang`,
/// calls `entry` (or the program's entry function) directly in native code with
/// exact scalar bit patterns, and returns the native return value plus stdout/stderr.
pub fn run_verified_ir_native(
    program: &VerifiedIrV2,
    entry: Option<&str>,
    args: &[ScalarVal],
    safety_checks: bool,
) -> Result<NativeExecResult, Box<Diagnostic>> {
    run_verified_ir_native_inner(program, entry, args, safety_checks, &[])
}

/// Same as [`run_verified_ir_native`], compiling and linking with the requested
/// LLVM/GCC sanitizers (using `/usr/bin/gcc` as linker on Linux where `clang`
/// lacks `libclang_rt.asan`). Enables `detect_stack_use_after_return=1` with
/// `detect_leaks=0` (arena-allocated runtimes intentionally release at exit).
pub fn run_verified_ir_native_sanitized(
    program: &VerifiedIrV2,
    entry: Option<&str>,
    args: &[ScalarVal],
    safety_checks: bool,
    sanitizers: &[&str],
) -> Result<NativeExecResult, Box<Diagnostic>> {
    run_verified_ir_native_inner(program, entry, args, safety_checks, sanitizers)
}

/// Dispatches native execution across `CompiledProgram::{V2, V3, Mixed}`.
pub fn run_compiled_program_native(
    program: &CompiledProgram,
    entry: Option<&str>,
    args: &[ScalarVal],
    safety_checks: bool,
) -> Result<NativeExecResult, Box<Diagnostic>> {
    match program {
        CompiledProgram::V2(ir) => run_verified_ir_native(ir, entry, args, safety_checks),
        CompiledProgram::V3 { module, .. } => run_verified_ssa_native(module, entry, args),
        CompiledProgram::Mixed { v2, v3 } => {
            let target = entry.unwrap_or("main");
            let in_v3 = v3
                .functions()
                .iter()
                .any(|(_, f)| !f.is_declaration && f.name == target);
            if in_v3 {
                run_verified_ssa_native(v3, entry, args)
            } else {
                run_verified_ir_native(v2, entry, args, safety_checks)
            }
        }
        CompiledProgram::Bridge { .. } => Err(Diagnostic::project_config(
            "E-NATIVE-EMIT-UNSUPPORTED",
            "CompiledProgram::Bridge runs via build_native_artifact rather than in-memory oracle",
            "use Session::build_native_artifact for NativeBridge programs",
        )),
    }
}

/// Compiles an `SsaModule<Verified>` via `utiny-backend-llvm` + `HostToolchain`,
/// calls `entry` (default `"main"`) directly in native code with full return bit
/// patterns (avoiding POSIX 8-bit exit-code truncation), and returns stdout/stderr.
pub fn run_verified_ssa_native(
    module: &SsaModule<Verified>,
    entry: Option<&str>,
    args: &[ScalarVal],
) -> Result<NativeExecResult, Box<Diagnostic>> {
    run_verified_ssa_native_inner(module, entry, args, &[])
}

/// Same as [`run_verified_ssa_native`], linking with the requested sanitizers.
pub fn run_verified_ssa_native_sanitized(
    module: &SsaModule<Verified>,
    entry: Option<&str>,
    args: &[ScalarVal],
    sanitizers: &[&str],
) -> Result<NativeExecResult, Box<Diagnostic>> {
    run_verified_ssa_native_inner(module, entry, args, sanitizers)
}

fn ssa_rename_main_define(ll: &str) -> (String, bool) {
    let mut out = String::with_capacity(ll.len() + 32);
    let mut renamed = false;
    for line in ll.split_inclusive('\n') {
        if !renamed && line.starts_with("define ") && line.contains("@main(") {
            out.push_str(&line.replacen("@main(", "@__utiny_orig_main(", 1));
            renamed = true;
        } else {
            out.push_str(line);
        }
    }
    (out, renamed)
}

fn run_verified_ssa_native_inner(
    module: &SsaModule<Verified>,
    entry: Option<&str>,
    args: &[ScalarVal],
    sanitizers: &[&str],
) -> Result<NativeExecResult, Box<Diagnostic>> {
    let san_vec: Vec<String> = sanitizers.iter().map(|s| (*s).to_owned()).collect();
    let emit_opts = EmitOpts {
        debug: false,
        opt_level: 0,
        pic: false,
        target_triple: None,
        sanitizers: san_vec.clone(),
        codegen_flags: Vec::new(),
    };
    let emitted = LlvmSsaEmitter.emit(module, &emit_opts).map_err(|bag| {
        bag.items()
            .first()
            .cloned()
            .map(Box::new)
            .unwrap_or_else(|| {
                Diagnostic::project_config(
                    "E-NATIVE-EMIT",
                    "failed to emit LLVM IR for SSA module",
                    "",
                )
            })
    })?;

    let target_name = entry.unwrap_or("main");
    let fn_ir = module
        .functions()
        .iter()
        .map(|(_, f)| f)
        .find(|f| !f.is_declaration && f.name == target_name)
        .ok_or_else(|| {
            Diagnostic::project_config(
                "E-NATIVE-ENTRY-MISSING",
                format!("entry function `{target_name}` not found in SSA module"),
                "",
            )
        })?;

    let (mut ll, renamed_main) = ssa_rename_main_define(&emitted.llvm_ir);
    let sym = if target_name == "main" && renamed_main {
        "@__utiny_orig_main".to_owned()
    } else {
        llvm_symbol_name(target_name)
    };

    let call_args: Vec<String> = if !args.is_empty() {
        let expects_vec2f = ll.contains(&format!(" {sym}(<2 x float>"));
        args.iter()
            .map(|a| match (expects_vec2f, a) {
                (true, ScalarVal::Complex64 { re_bits, im_bits }) => format!(
                    "<2 x float> <float bitcast (i32 {re_bits} to float), float bitcast (i32 {im_bits} to float)>"
                ),
                _ => a.llvm_arg(),
            })
            .collect()
    } else if entry.is_none() && fn_ir.params.len() == 2 {
        vec!["i32 0".to_owned(), "ptr null".to_owned()]
    } else {
        Vec::new()
    };

    let mut wrap_san = String::new();
    for s in &san_vec {
        match s.as_str() {
            "address" => wrap_san.push_str(" sanitize_address"),
            "thread" => wrap_san.push_str(" sanitize_thread"),
            _ => {}
        }
    }
    let mut wrap = format!(
        "\ndeclare void @__utiny_rep_unit(ptr)\n\
         declare void @__utiny_rep_bool(ptr, i8)\n\
         declare void @__utiny_rep_i64(ptr, i64)\n\
         declare void @__utiny_rep_f32(ptr, i32)\n\
         declare void @__utiny_rep_f64(ptr, i64)\n\
         define i32 @main(i32 %__argc, ptr %__argv){wrap_san} {{\n\
         entry:\n\
           %__slot = getelementptr ptr, ptr %__argv, i64 1\n\
           %__path = load ptr, ptr %__slot\n"
    );

    let ret_ty = module.types().get(fn_ir.ret_ty).cloned();
    let arg_csv = call_args.join(", ");
    match &ret_ty {
        None | Some(SsaType::Void) => {
            wrap.push_str(&format!(
                "  call void {sym}({arg_csv})\n  call void @__utiny_rep_unit(ptr %__path)\n"
            ));
        }
        Some(SsaType::Int { bits: 1 }) => {
            wrap.push_str(&format!(
                "  %__r = call i1 {sym}({arg_csv})\n  %__rz = zext i1 %__r to i8\n  call void @__utiny_rep_bool(ptr %__path, i8 %__rz)\n"
            ));
        }
        Some(SsaType::Int { bits }) if matches!(*bits, 8 | 16 | 32 | 64) => {
            let bits = *bits;
            if bits == 64 {
                wrap.push_str(&format!(
                    "  %__r = call i64 {sym}({arg_csv})\n  call void @__utiny_rep_i64(ptr %__path, i64 %__r)\n"
                ));
            } else {
                wrap.push_str(&format!(
                    "  %__r = call i{bits} {sym}({arg_csv})\n  %__rx = zext i{bits} %__r to i64\n  call void @__utiny_rep_i64(ptr %__path, i64 %__rx)\n"
                ));
            }
        }
        Some(SsaType::Float(FloatKind::F32)) => {
            wrap.push_str(&format!(
                "  %__r = call float {sym}({arg_csv})\n  %__rb = bitcast float %__r to i32\n  call void @__utiny_rep_f32(ptr %__path, i32 %__rb)\n"
            ));
        }
        Some(SsaType::Float(FloatKind::F64)) => {
            wrap.push_str(&format!(
                "  %__r = call double {sym}({arg_csv})\n  %__rb = bitcast double %__r to i64\n  call void @__utiny_rep_f64(ptr %__path, i64 %__rb)\n"
            ));
        }
        Some(SsaType::Ptr) => {
            wrap.push_str(&format!(
                "  %__r = call ptr {sym}({arg_csv})\n  %__ri = ptrtoint ptr %__r to i64\n  call void @__utiny_rep_i64(ptr %__path, i64 %__ri)\n"
            ));
        }
        Some(other) => {
            return Err(Diagnostic::project_config(
                "E-NATIVE-ORACLE-RETURN",
                format!("unsupported SSA oracle return type: {other:?}"),
                "",
            ));
        }
    }
    wrap.push_str("  ret i32 0\n}\n");
    ll.push_str(&wrap);

    let dir = next_temp_dir("ssa");
    let tc_cfg = ToolchainConfig {
        linker_override: (!san_vec.is_empty()
            && cfg!(target_os = "linux")
            && Path::new("/usr/bin/gcc").is_file())
        .then(|| PathBuf::from("/usr/bin/gcc")),
        ..ToolchainConfig::default()
    };
    let tc = HostToolchain::discover(tc_cfg, Arc::new(ProcessToolchainPort))?;
    let obj_bytes = tc.compile_ir_to_object(
        &ll,
        &CompileObjectOpts {
            opt_level: 0,
            debug: false,
            pic: false,
            sanitizers: san_vec.clone(),
            codegen_flags: Vec::new(),
        },
    )?;

    let driver = ToolchainDriver::discover(ToolchainOptions::default())?;
    let harness_bytes = fs::read(cached_harness_obj(&driver)).map_err(|e| {
        Diagnostic::project_config("E-NATIVE-HARNESS", format!("read oracle harness: {e}"), "")
    })?;

    let exe = dir.join("oracle_ssa_prog");
    let link_opts = LinkOpts {
        link_libs: if !cfg!(target_os = "macos") {
            vec!["m".to_owned()]
        } else {
            Vec::new()
        },
        sanitizers: san_vec.clone(),
        ..LinkOpts::default()
    };
    tc.link_executable(&[obj_bytes, harness_bytes], &exe, &link_opts)?;

    let res_path = dir.join("result.txt");
    let mut cmd = Command::new(&exe);
    cmd.arg(&res_path);
    if !san_vec.is_empty() {
        cmd.env(
            "ASAN_OPTIONS",
            "detect_stack_use_after_return=1:abort_on_error=0:detect_leaks=0",
        );
        cmd.env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1");
    }
    let out = cmd
        .output()
        .map_err(|e| Diagnostic::project_config("E-NATIVE-SPAWN", e.to_string(), ""))?;
    let exit_code = out.status.code().unwrap_or(-1);
    if exit_code != 0 {
        let _ = fs::remove_dir_all(&dir);
        return Err(extract_trap_diagnostic(&out.stderr, exit_code));
    }

    let res_text = fs::read_to_string(&res_path).unwrap_or_default();
    let _ = fs::remove_dir_all(&dir);
    let mut parts = res_text.split_whitespace();
    let tag = parts.next().unwrap_or("unit");
    let a: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);

    let values = match (tag, &ret_ty) {
        ("unit", _) | (_, None | Some(SsaType::Void)) => Vec::new(),
        ("bool", _) => vec![ScalarVal::Bool(a != 0)],
        ("int", Some(SsaType::Int { bits })) => {
            let width = match *bits {
                8 => IntWidth::I8,
                16 => IntWidth::I16,
                32 => IntWidth::I32,
                _ => IntWidth::I64,
            };
            vec![ScalarVal::Int {
                width,
                signed: true,
                bits: a,
            }]
        }
        ("int", Some(SsaType::Ptr)) => vec![ScalarVal::Int {
            width: IntWidth::I64,
            signed: false,
            bits: a,
        }],
        ("f32", _) => vec![ScalarVal::Float32(a as u32)],
        ("f64", _) => vec![ScalarVal::Float64(a)],
        _ => Vec::new(),
    };

    Ok(NativeExecResult {
        values,
        stdout: out.stdout,
        stderr: out.stderr,
        exit_code,
    })
}

fn run_verified_ir_native_inner(
    program: &VerifiedIrV2,
    entry: Option<&str>,
    args: &[ScalarVal],
    safety_checks: bool,
    sanitizers: &[&str],
) -> Result<NativeExecResult, Box<Diagnostic>> {
    let ir = program.program();
    let san_vec: Vec<String> = sanitizers.iter().map(|s| (*s).to_owned()).collect();
    let opts = CodegenOptions {
        debug: false,
        safety_checks,
        opt_level: 0,
        sources: std::collections::BTreeMap::new(),
        target_triple: None,
        sanitizers: san_vec.clone(),
    };
    let mut ll = emit_program(program, &opts)?;

    // Determine target function IR entry and LLVM symbol.
    let target_name = entry.unwrap_or("main");
    let fn_ir = ir
        .functions
        .iter()
        .find(|f| f.name == target_name)
        .ok_or_else(|| {
            Diagnostic::project_config(
                "E-NATIVE-ENTRY-MISSING",
                format!("entry function `{target_name}` not found in program"),
                "",
            )
        })?;

    let mut renamed_main = false;
    if ll.contains("define i32 @main(") {
        ll = ll.replacen("define i32 @main(", "define i32 @__utiny_orig_main(", 1);
        renamed_main = true;
    } else if ll.contains("define void @main(") {
        ll = ll.replacen("define void @main(", "define void @__utiny_orig_main(", 1);
        renamed_main = true;
    }

    let sym = if target_name == "main" {
        if ll.contains("define void @utiny_user_main(") {
            "@utiny_user_main".to_owned()
        } else if renamed_main {
            "@__utiny_orig_main".to_owned()
        } else {
            llvm_symbol_name(target_name)
        }
    } else {
        llvm_symbol_name(target_name)
    };

    // Build LLVM IR call arguments (for C `main(int argc, char **argv)` pass defaults).
    let call_args: Vec<String> = if !args.is_empty() {
        args.iter().map(ScalarVal::llvm_arg).collect()
    } else if entry.is_none() && fn_ir.params.len() == 2 {
        vec!["i32 0".to_owned(), "ptr null".to_owned()]
    } else {
        Vec::new()
    };

    // Append tiny LLVM IR wrapper calling the target function and writing exact return bits.
    let mut wrap_san = String::new();
    for s in &san_vec {
        match s.as_str() {
            "address" => wrap_san.push_str(" sanitize_address"),
            "thread" => wrap_san.push_str(" sanitize_thread"),
            _ => {}
        }
    }
    let mut wrap = format!(
        "\ndeclare void @__utiny_rep_unit(ptr)\n\
         declare void @__utiny_rep_bool(ptr, i8)\n\
         declare void @__utiny_rep_i64(ptr, i64)\n\
         declare void @__utiny_rep_f32(ptr, i32)\n\
         declare void @__utiny_rep_f64(ptr, i64)\n\
         declare void @__utiny_rep_c64(ptr, i32, i32)\n\
         declare void @__utiny_rep_c128(ptr, i64, i64)\n\
         define i32 @main(i32 %__argc, ptr %__argv){wrap_san} {{\n\
         entry:\n\
           %__slot = getelementptr ptr, ptr %__argv, i64 1\n\
           %__path = load ptr, ptr %__slot\n"
    );

    let ret_ty_kind = fn_ir
        .results
        .first()
        .and_then(|&id| ir.type_table.get(ir.type_table.unwrap_named(id)))
        .cloned();
    let arg_csv = call_args.join(", ");

    match &ret_ty_kind {
        None | Some(TypeKind::Unit) => {
            wrap.push_str(&format!(
                "  call void {sym}({arg_csv})\n  call void @__utiny_rep_unit(ptr %__path)\n"
            ));
        }
        Some(TypeKind::Bool) => {
            wrap.push_str(&format!(
                "  %__r = call i1 {sym}({arg_csv})\n  %__rz = zext i1 %__r to i8\n  call void @__utiny_rep_bool(ptr %__path, i8 %__rz)\n"
            ));
        }
        Some(TypeKind::Int { width, signed }) => {
            let (lt, ext) = match width {
                IntWidth::I8 => ("i8", if *signed { "sext" } else { "zext" }),
                IntWidth::I16 => ("i16", if *signed { "sext" } else { "zext" }),
                IntWidth::I32 => ("i32", if *signed { "sext" } else { "zext" }),
                IntWidth::I64 => ("i64", ""),
            };
            if ext.is_empty() {
                wrap.push_str(&format!(
                    "  %__r = call i64 {sym}({arg_csv})\n  call void @__utiny_rep_i64(ptr %__path, i64 %__r)\n"
                ));
            } else {
                wrap.push_str(&format!(
                    "  %__r = call {lt} {sym}({arg_csv})\n  %__rx = {ext} {lt} %__r to i64\n  call void @__utiny_rep_i64(ptr %__path, i64 %__rx)\n"
                ));
            }
        }
        Some(TypeKind::Float {
            width: FloatWidth::F32,
        }) => {
            wrap.push_str(&format!(
                "  %__r = call float {sym}({arg_csv})\n  %__rb = bitcast float %__r to i32\n  call void @__utiny_rep_f32(ptr %__path, i32 %__rb)\n"
            ));
        }
        Some(TypeKind::Float {
            width: FloatWidth::F64,
        }) => {
            wrap.push_str(&format!(
                "  %__r = call double {sym}({arg_csv})\n  %__rb = bitcast double %__r to i64\n  call void @__utiny_rep_f64(ptr %__path, i64 %__rb)\n"
            ));
        }
        Some(TypeKind::Complex {
            elem: FloatWidth::F32,
        }) => {
            wrap.push_str(&format!(
                "  %__r = call {{ float, float }} {sym}({arg_csv})\n  %__re = extractvalue {{ float, float }} %__r, 0\n  %__im = extractvalue {{ float, float }} %__r, 1\n  %__reb = bitcast float %__re to i32\n  %__imb = bitcast float %__im to i32\n  call void @__utiny_rep_c64(ptr %__path, i32 %__reb, i32 %__imb)\n"
            ));
        }
        Some(TypeKind::Complex {
            elem: FloatWidth::F64,
        }) => {
            wrap.push_str(&format!(
                "  %__r = call {{ double, double }} {sym}({arg_csv})\n  %__re = extractvalue {{ double, double }} %__r, 0\n  %__im = extractvalue {{ double, double }} %__r, 1\n  %__reb = bitcast double %__re to i64\n  %__imb = bitcast double %__im to i64\n  call void @__utiny_rep_c128(ptr %__path, i64 %__reb, i64 %__imb)\n"
            ));
        }
        Some(other) => {
            return Err(Diagnostic::project_config(
                "E-NATIVE-ORACLE-RETURN",
                format!("unsupported oracle return type: {other:?}"),
                "",
            ));
        }
    }
    wrap.push_str("  ret i32 0\n}\n");
    ll.push_str(&wrap);

    let dir = next_temp_dir("ir");
    let tc_opts = ToolchainOptions {
        linker_override: (!san_vec.is_empty()
            && cfg!(target_os = "linux")
            && Path::new("/usr/bin/gcc").is_file())
        .then(|| PathBuf::from("/usr/bin/gcc")),
        ..ToolchainOptions::default()
    };
    let driver = ToolchainDriver::discover(tc_opts)?;
    let obj_bytes = driver.compile_ll_text_to_object(&ll, 0, false, &san_vec)?;
    let mut rt_objs = Vec::new();
    for comp in required_components(ir, safety_checks) {
        rt_objs.push(driver.ensure_runtime_object(
            comp,
            shared_rt_cache(),
            0,
            safety_checks,
            &san_vec,
        )?);
    }
    rt_objs.push(cached_harness_obj(&driver));

    let exe = dir.join("oracle_prog");
    driver.link_executable(
        &[obj_bytes],
        &rt_objs,
        &exe,
        &dir,
        false,
        &[],
        &[],
        &san_vec,
    )?;

    let res_path = dir.join("result.txt");
    let mut cmd = Command::new(&exe);
    cmd.arg(&res_path);
    if !san_vec.is_empty() {
        cmd.env(
            "ASAN_OPTIONS",
            "detect_stack_use_after_return=1:abort_on_error=0:detect_leaks=0",
        );
        cmd.env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1");
    }
    let out = cmd
        .output()
        .map_err(|e| Diagnostic::project_config("E-NATIVE-SPAWN", e.to_string(), ""))?;
    let exit_code = out.status.code().unwrap_or(-1);
    if exit_code != 0 {
        let _ = fs::remove_dir_all(&dir);
        return Err(extract_trap_diagnostic(&out.stderr, exit_code));
    }

    let res_text = fs::read_to_string(&res_path).unwrap_or_default();
    let _ = fs::remove_dir_all(&dir);
    let mut parts = res_text.split_whitespace();
    let tag = parts.next().unwrap_or("unit");
    let a: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let b: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);

    let values = match (tag, &ret_ty_kind) {
        ("unit", _) | (_, None | Some(TypeKind::Unit)) => Vec::new(),
        ("bool", _) => vec![ScalarVal::Bool(a != 0)],
        ("int", Some(TypeKind::Int { width, signed })) => vec![ScalarVal::Int {
            width: *width,
            signed: *signed,
            bits: a,
        }],
        ("f32", _) => vec![ScalarVal::Float32(a as u32)],
        ("f64", _) => vec![ScalarVal::Float64(a)],
        ("c64", _) => vec![ScalarVal::Complex64 {
            re_bits: a as u32,
            im_bits: b as u32,
        }],
        ("c128", _) => vec![ScalarVal::Complex128 {
            re_bits: a,
            im_bits: b,
        }],
        _ => Vec::new(),
    };

    Ok(NativeExecResult {
        values,
        stdout: out.stdout,
        stderr: out.stderr,
        exit_code,
    })
}

/// Resolves the workspace `utiny` binary across both classic
/// `target/<profile>/deps/<test>` and Cargo 1.100
/// `target/<profile>/build/<pkg>/<hash>/out/<test>` layouts, building it via
/// `cargo build --locked -p utiny-cli --bin utiny` if missing or stale.
pub fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return pb;
            }
        }
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|n| n == "deps" || n == "build"))
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| {
                std::env::var_os("CARGO_TARGET_DIR").map(|d| PathBuf::from(d).join("debug"))
            })
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug"));
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("/usr/bin/env")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args([
                    "cargo",
                    "build",
                    "--locked",
                    "-p",
                    "utiny-cli",
                    "--bin",
                    "utiny",
                ])
                .status()
                .expect("spawn cargo build --bin utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

/// Builds a native executable from a `project.json` manifest path using the
/// given `NativeBuildRequest` and returns the path to the linked executable.
pub fn build_native_exe(manifest: &Path, opts: &NativeBuildRequest) -> PathBuf {
    let dir = next_temp_dir("exe");
    let out = dir.join(if cfg!(windows) { "prog.exe" } else { "prog" });
    let mut req = opts.clone();
    if req.cache_dir.is_none() {
        req.cache_dir = Some(dir.join("cache"));
    }
    let input = ProjectInput::from_manifest_file(manifest)
        .unwrap_or_else(|e| panic!("load manifest {}: {e:?}", manifest.display()));
    Session::new()
        .build_native_artifact(&input, &out, &req)
        .unwrap_or_else(|report| {
            panic!(
                "native build failed for {}: {:?}",
                manifest.display(),
                report.diagnostics
            )
        });
    out
}

/// Executes a built native binary directly (no shell) and captures output.
pub fn run_native_exe(bin: &Path) -> NativeRunOutput {
    let canonical = fs::canonicalize(bin)
        .unwrap_or_else(|e| panic!("native binary {} missing: {e}", bin.display()));
    let out = Command::new(&canonical)
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", canonical.display()));
    NativeRunOutput {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        exit_code: out.status.code().unwrap_or(-1),
    }
}

/// Compiles C11 sources with the host `clang` reference compiler and runs the
/// resulting executable as the behavioral differential oracle.
pub fn compile_and_run_clang_c11(sources: &[(&str, &str)]) -> NativeRunOutput {
    let dir = next_temp_dir("clang");
    let mut c_files = Vec::new();
    for (rel, content) in sources {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create clang source parent");
        }
        fs::write(&path, content).expect("write clang source");
        if rel.ends_with(".c") {
            c_files.push(path);
        }
    }
    let exe = dir.join("clang_ref");
    let mut cmd = Command::new("clang");
    cmd.args(["-std=c11", "-O0"]);
    for c in &c_files {
        cmd.arg(c);
    }
    cmd.arg("-I").arg(&dir);
    if !cfg!(target_os = "macos") {
        cmd.arg("-lm");
    }
    cmd.arg("-o").arg(&exe);
    let output = cmd.output().expect("spawn clang");
    assert!(
        output.status.success(),
        "clang C11 compile failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let run = run_native_exe(&exe);
    let _ = fs::remove_dir_all(&dir);
    run
}

/// Asserts that `utiny`'s native executable matches host `clang -std=c11`
/// on exit code and stdout.
pub fn assert_native_matches_clang(
    manifest: &Path,
    clang_sources: &[(&str, &str)],
    opts: &NativeBuildRequest,
) -> NativeRunOutput {
    let exe = build_native_exe(manifest, opts);
    let got = run_native_exe(&exe);
    let expected = compile_and_run_clang_c11(clang_sources);
    assert_eq!(
        got.exit_code, expected.exit_code,
        "exit code mismatch vs clang:\n  utiny stderr: {}\n  clang stderr: {}",
        got.stderr, expected.stderr
    );
    assert_eq!(got.stdout, expected.stdout, "stdout mismatch vs clang");
    if let Some(parent) = exe.parent() {
        let _ = fs::remove_dir_all(parent);
    }
    got
}

/// Builds and runs `manifest` with the given `--sanitize` list. On Linux hosts
/// where `clang` lacks `libclang_rt.asan`, automatically selects `/usr/bin/gcc`
/// as the linker if available so sanitized objects link against GCC's runtime.
pub fn build_and_run_sanitized(manifest: &Path, sanitizers: &[&str]) -> NativeRunOutput {
    let opts = NativeBuildRequest {
        sanitizers: sanitizers.iter().map(|s| (*s).to_owned()).collect(),
        linker_override: (cfg!(target_os = "linux") && Path::new("/usr/bin/gcc").is_file())
            .then(|| PathBuf::from("/usr/bin/gcc")),
        ..NativeBuildRequest::default()
    };
    let exe = build_native_exe(manifest, &opts);
    let canonical = fs::canonicalize(&exe)
        .unwrap_or_else(|e| panic!("native binary {} missing: {e}", exe.display()));
    let raw = Command::new(&canonical)
        .env(
            "ASAN_OPTIONS",
            "detect_stack_use_after_return=1:abort_on_error=0:detect_leaks=0",
        )
        .env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1")
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", canonical.display()));
    let out = NativeRunOutput {
        stdout: String::from_utf8_lossy(&raw.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&raw.stderr).into_owned(),
        exit_code: raw.status.code().unwrap_or(-1),
    };
    if let Some(parent) = exe.parent() {
        let _ = fs::remove_dir_all(parent);
    }
    out
}
