//! Wave 2 Task 2.3 TDD integration tests for `utiny-backend-llvm` (SSA IR v3 -> LLVM 18 IR).
//!
//! - `TEST-V2-LINK-01`: two-TU `Linkage::Internal` global isolation compiled & run natively vs `clang`.
//! - `TEST-V2-ASM-GOTO-01`: `Inst::InlineAsm` + `Term::CallBr` (fallthrough value & indirect jump).
//! - `TEST-V2-LIB-01`: deterministic `staticlib` with symbol table (GNU ELF & BSD Mach-O) + PIC `cdylib`.
//! - `TEST-V2-DWARF-01`: DWARF5 `!DICompileUnit` / `!DISubprogram` / `!DILocalVariable` / `.debug_*`.
//! - `TEST-V2-TARGET-01`: cross-target isolation across all 4 triples + `ToolchainPort` DI.
//! - `TEST-V2-ABI-01`: SysV64 SSE/Mixed/sret/byval parity with `clang`, AAPCS64 HFA, C header syntax.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use object::read::archive::{ArchiveFile, ArchiveKind};
use object::write::{Object as ObjWriter, StandardSection, Symbol as ObjSymbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
};
use utiny_abi::{SUPPORTED_TARGET_TRIPLES, TargetSpec};
use utiny_backend_llvm::archive::{
    ArchiveMemberInput, build_static_archive, inspect_object, read_archive_symbols,
};
use utiny_backend_llvm::spi::{
    EmitKind, EmitOpts, LlvmSsaEmitter, NativeEmitter, emit_ssa_c_header,
};
use utiny_backend_llvm::toolchain::{
    CompileObjectOpts, HostToolchain, LinkOpts, ProcessToolchainPort, ToolchainCmd,
    ToolchainConfig, ToolchainOutput, ToolchainPort,
};
use utiny_base::diagnostic::DiagnosticResult;
use utiny_ir::ssa::{
    AsmDialect, BinOp, CallingConv, DebugLoc, DebugSubprogram, GepIndex, GlobalData, GlobalInit,
    ICmpPred, InlineAsmPayload, Linkage, SsaModuleBuilder, SsaType, SsaTypeTable, SymbolAlias,
    SymbolRef, SymbolVisibility, Term, ValueKind, link_ssa_modules, verify_ssa,
};

const X86_64: &str = "x86_64-unknown-linux-gnu";
const DARWIN: &str = "aarch64-apple-darwin";
const WASM32: &str = "wasm32-unknown-unknown";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-backend-llvm-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn host_toolchain(triple: &str) -> HostToolchain {
    HostToolchain::discover(
        ToolchainConfig {
            cc_override: None,
            linker_override: None,
            sysroot: None,
            target_triple: Some(triple.to_owned()),
            llvm_link_override: None,
            opt_override: None,
        },
        Arc::new(ProcessToolchainPort),
    )
    .expect("discover host clang toolchain")
}

#[derive(Clone)]
struct RecordingPort {
    cmds: Arc<Mutex<Vec<ToolchainCmd>>>,
    write_output: bool,
    stdout_bytes: Vec<u8>,
}

impl Default for RecordingPort {
    fn default() -> Self {
        Self {
            cmds: Arc::new(Mutex::new(Vec::new())),
            write_output: true,
            stdout_bytes: Vec::new(),
        }
    }
}

impl ToolchainPort for RecordingPort {
    fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
        self.cmds.lock().expect("lock cmds").push(cmd.clone());
        if self.write_output {
            let mut iter = cmd.args.iter();
            while let Some(arg) = iter.next() {
                if arg == "-o" {
                    if let Some(out) = iter.next() {
                        if out != "-" {
                            let _ = fs::write(out, b"mock-artifact");
                        }
                    }
                }
            }
        }
        Ok(ToolchainOutput {
            exit_code: 0,
            stdout: self.stdout_bytes.clone(),
            stderr: Vec::new(),
        })
    }
}

fn make_static_tu(
    mod_name: &str,
    initial: u128,
    fn_name: &str,
) -> utiny_ir::ssa::SsaModule<utiny_ir::ssa::Verified> {
    let mut b = SsaModuleBuilder::new(mod_name, X86_64);
    let g = b.add_global(GlobalData {
        name: "g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: initial,
        },
        span: None,
    });
    let mut f = b.begin_function(
        fn_name,
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let addr = f.emit(
        entry,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: SymbolRef::Global(g),
        },
    );
    let cur = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Load {
            ptr: addr,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let one = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let next = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: cur,
            rhs: one,
        },
    );
    f.emit(
        entry,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: addr,
            val: next,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    f.terminate(entry, Term::Ret(Some(next)));
    b.finish_function(f);
    verify_ssa(b.finish()).expect("TU verifies")
}

#[test]
fn test_v2_link_01_two_tu_static_global_isolation_runs_native() {
    let tmp = TempDir::new("link01");
    let tu_a = make_static_tu("mod_a", 1, "fa");
    let tu_b = make_static_tu("mod_b", 100, "fb");

    let mut mc = SsaModuleBuilder::new("mod_main", X86_64);
    let fa_id = mc.declare_function("fa", CallingConv::C, vec![], SsaTypeTable::I32, false);
    let fb_id = mc.declare_function("fb", CallingConv::C, vec![], SsaTypeTable::I32, false);
    let mut main_f = mc.begin_function(
        "main",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let entry = main_f.new_block("entry");
    main_f.set_entry(entry);
    let ra = main_f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: fa_id,
            args: vec![],
        },
    );
    let rb = main_f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: fb_id,
            args: vec![],
        },
    );
    let sum = main_f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: ra,
            rhs: rb,
        },
    );
    main_f.terminate(entry, Term::Ret(Some(sum)));
    mc.finish_function(main_f);
    let tu_main = verify_ssa(mc.finish()).expect("main TU verifies");

    let linked = link_ssa_modules("linked_static", &[tu_a, tu_b, tu_main]).expect("link succeeds");
    let tc = host_toolchain(X86_64);
    let exe = tmp.path("utiny_link01");
    tc.build_module(
        &LlvmSsaEmitter,
        &linked,
        EmitKind::Executable,
        &exe,
        &EmitOpts::default(),
        &LinkOpts::default(),
    )
    .expect("native link succeeds");

    let utiny_status = Command::new(&exe).status().expect("run utiny exe");
    assert_eq!(utiny_status.code(), Some(103));

    // Differential check against host clang compiling the equivalent C program.
    let ref_a = tmp.path("a.c");
    let ref_b = tmp.path("b.c");
    let ref_m = tmp.path("m.c");
    let ref_exe = tmp.path("clang_link01");
    fs::write(&ref_a, "static int g = 1; int fa(void) { return ++g; }\n").unwrap();
    fs::write(&ref_b, "static int g = 100; int fb(void) { return ++g; }\n").unwrap();
    fs::write(
        &ref_m,
        "int fa(void); int fb(void); int main(void) { return fa() + fb(); }\n",
    )
    .unwrap();
    let cc_ok = Command::new("clang")
        .args([
            ref_a.to_str().unwrap(),
            ref_b.to_str().unwrap(),
            ref_m.to_str().unwrap(),
            "-o",
            ref_exe.to_str().unwrap(),
        ])
        .status()
        .expect("clang compile");
    assert!(cc_ok.success());
    let ref_status = Command::new(&ref_exe).status().expect("run ref exe");
    assert_eq!(utiny_status.code(), ref_status.code());
}

#[test]
fn test_v2_asm_goto_01_inline_asm_and_callbr_jump_executes_native() {
    let tmp = TempDir::new("asm01");
    let mut b = SsaModuleBuilder::new("asm_goto_mod", X86_64);
    let mut f = b.begin_function(
        "main",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let entry = f.new_block("entry");
    let fall = f.new_block("fall");
    let alt = f.new_block("alt");
    let do_goto = f.new_block("do_goto");
    let bad_ret = f.new_block("bad_ret");
    let ret_normal = f.new_block("ret_normal");
    let target = f.new_block("target");
    f.set_entry(entry);

    let thirty_two = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 32,
        },
    );
    let ten = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 10,
        },
    );
    let sum = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::InlineAsm(InlineAsmPayload {
            template: "add $1, $0".to_owned(),
            constraints: "=r,r,0".to_owned(),
            args: vec![ten, thirty_two],
            arg_types: vec![SsaTypeTable::I32, SsaTypeTable::I32],
            arg_elem_types: Vec::new(),
            side_effects: true,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    let cb_val = f.alloc_value(SsaTypeTable::I32, ValueKind::CallBrResult { block: entry });
    f.terminate(
        entry,
        Term::CallBr {
            asm: InlineAsmPayload {
                template: "mov $1, $0".to_owned(),
                constraints: "=r,r,!i".to_owned(),
                args: vec![sum],
                arg_types: vec![SsaTypeTable::I32],
                arg_elem_types: Vec::new(),
                side_effects: true,
                align_stack: false,
                dialect: AsmDialect::Att,
            },
            ret_ty: SsaTypeTable::I32,
            result: cb_val,
            normal: fall,
            indirect: vec![alt],
        },
    );

    let forty_two = f.emit(
        fall,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 42,
        },
    );
    let ok = f.emit(
        fall,
        SsaTypeTable::I1,
        utiny_ir::ssa::Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: cb_val,
            rhs: forty_two,
        },
    );
    f.terminate(
        fall,
        Term::CondBr {
            cond: ok,
            then_bb: do_goto,
            else_bb: bad_ret,
        },
    );

    let unused_cb = f.alloc_value(
        SsaTypeTable::VOID,
        ValueKind::CallBrResult { block: do_goto },
    );
    f.terminate(
        do_goto,
        Term::CallBr {
            asm: InlineAsmPayload {
                template: "jmp ${0:l}".to_owned(),
                constraints: "!i".to_owned(),
                args: vec![],
                arg_types: vec![],
                arg_elem_types: Vec::new(),
                side_effects: true,
                align_stack: false,
                dialect: AsmDialect::Att,
            },
            ret_ty: SsaTypeTable::VOID,
            result: unused_cb,
            normal: ret_normal,
            indirect: vec![target],
        },
    );

    let r10 = f.emit(
        ret_normal,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 10,
        },
    );
    f.terminate(ret_normal, Term::Ret(Some(r10)));

    let r11 = f.emit(
        bad_ret,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 11,
        },
    );
    f.terminate(bad_ret, Term::Ret(Some(r11)));

    let r99 = f.emit(
        alt,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 99,
        },
    );
    f.terminate(alt, Term::Ret(Some(r99)));

    f.terminate(target, Term::Ret(Some(sum)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("asm goto module verifies");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit succeeds");
    assert!(
        emitted.llvm_ir.contains("call i32 asm sideeffect"),
        "expected inline asm call:\n{}",
        emitted.llvm_ir
    );
    assert!(
        emitted.llvm_ir.contains("callbr void asm sideeffect")
            && emitted.llvm_ir.contains("[label %b"),
        "expected callbr indirect label:\n{}",
        emitted.llvm_ir
    );

    let tc = host_toolchain(X86_64);
    let exe = tmp.path("asm_goto_exe");
    tc.build_module(
        &LlvmSsaEmitter,
        &verified,
        EmitKind::Executable,
        &exe,
        &EmitOpts::default(),
        &LinkOpts::default(),
    )
    .expect("build asm goto executable");
    let status = Command::new(&exe).status().expect("run asm goto exe");
    assert_eq!(status.code(), Some(42));
}

#[test]
fn test_v2_lib_01_staticlib_symbol_table_links_with_clang_and_cdylib_pic() {
    let tmp = TempDir::new("lib01");
    let mut b = SsaModuleBuilder::new("utiny_lib", X86_64);
    let bias = b.add_global(GlobalData {
        name: "utiny_bias".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 5,
        },
        span: None,
    });
    let mut f = b.begin_function(
        "utiny_add_mul",
        Linkage::External,
        CallingConv::C,
        vec![("a", SsaTypeTable::I32), ("b", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let a = f.param_value(0);
    let bb = f.param_value(1);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let prod = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Mul,
            lhs: a,
            rhs: bb,
        },
    );
    let gaddr = f.emit(
        entry,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: SymbolRef::Global(bias),
        },
    );
    let gval = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Load {
            ptr: gaddr,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let out = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: prod,
            rhs: gval,
        },
    );
    f.terminate(entry, Term::Ret(Some(out)));
    b.finish_function(f);
    let verified = verify_ssa(b.finish()).expect("library verifies");

    let tc = host_toolchain(X86_64);
    let ar1 = tmp.path("libutiny_v3.a");
    let ar2 = tmp.path("libutiny_v3_copy.a");
    tc.build_module(
        &LlvmSsaEmitter,
        &verified,
        EmitKind::StaticLib,
        &ar1,
        &EmitOpts::default(),
        &LinkOpts::default(),
    )
    .expect("build staticlib 1");
    tc.build_module(
        &LlvmSsaEmitter,
        &verified,
        EmitKind::StaticLib,
        &ar2,
        &EmitOpts::default(),
        &LinkOpts::default(),
    )
    .expect("build staticlib 2");
    let bytes1 = fs::read(&ar1).unwrap();
    let bytes2 = fs::read(&ar2).unwrap();
    assert_eq!(bytes1, bytes2, "staticlib archive must be byte-identical");

    let syms = read_archive_symbols(&bytes1).expect("read GNU archive symbols");
    let sym_names: Vec<&str> = syms.iter().map(|(s, _)| s.as_str()).collect();
    assert!(
        sym_names.contains(&"utiny_add_mul") && sym_names.contains(&"utiny_bias"),
        "missing expected archive symbols: {sym_names:?}"
    );

    let driver_c = tmp.path("driver.c");
    fs::write(
        &driver_c,
        "extern int utiny_add_mul(int a, int b);\nint main(void) { return utiny_add_mul(6, 7); }\n",
    )
    .unwrap();
    let static_exe = tmp.path("driver_static");
    let st_ok = Command::new("clang")
        .args([
            driver_c.to_str().unwrap(),
            "-L",
            tmp.0.to_str().unwrap(),
            "-lutiny_v3",
            "-o",
            static_exe.to_str().unwrap(),
        ])
        .status()
        .expect("link staticlib via clang");
    assert!(st_ok.success(), "clang must resolve archive symbol table");
    assert_eq!(Command::new(&static_exe).status().unwrap().code(), Some(47));

    let so = tmp.path("libutiny_v3.so");
    tc.build_module(
        &LlvmSsaEmitter,
        &verified,
        EmitKind::SharedLib,
        &so,
        &EmitOpts::default(),
        &LinkOpts::default(),
    )
    .expect("build PIC shared library");
    let dyn_exe = tmp.path("driver_shared");
    let dy_ok = Command::new("clang")
        .args([
            driver_c.to_str().unwrap(),
            "-L",
            tmp.0.to_str().unwrap(),
            "-lutiny_v3",
            &format!("-Wl,-rpath,{}", tmp.0.display()),
            "-o",
            dyn_exe.to_str().unwrap(),
        ])
        .status()
        .expect("link shared library via clang");
    assert!(dy_ok.success());
    assert_eq!(Command::new(&dyn_exe).status().unwrap().code(), Some(47));

    // Verify BSD (Mach-O) archive generation with `__.SYMDEF SORTED`.
    let mut macho_obj = ObjWriter::new(
        BinaryFormat::MachO,
        Architecture::Aarch64,
        Endianness::Little,
    );
    let text_sec = macho_obj.section_id(StandardSection::Text);
    let _off = macho_obj.append_section_data(text_sec, &[0xc0, 0x03, 0x5f, 0xd6], 4);
    macho_obj.add_symbol(ObjSymbol {
        name: b"darwin_fn".to_vec(),
        value: 0,
        size: 4,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text_sec),
        flags: SymbolFlags::None,
    });
    let macho_bytes = macho_obj.write().expect("write synthetic Mach-O .o");
    let bsd_archive = build_static_archive(
        &[ArchiveMemberInput {
            name: "darwin_unit.o",
            bytes: &macho_bytes,
        }],
        TargetSpec::from_triple(DARWIN),
    )
    .expect("build BSD static archive");
    let parsed = ArchiveFile::parse(bsd_archive.as_slice()).expect("parse BSD archive");
    assert_eq!(parsed.kind(), ArchiveKind::Bsd);
    let bsd_syms = read_archive_symbols(&bsd_archive).expect("read BSD symbols");
    assert!(
        bsd_syms.iter().any(|(name, _)| name == "_darwin_fn"),
        "expected _darwin_fn in BSD SYMDEF: {bsd_syms:?}"
    );
    let _ = SectionKind::Text;
}

#[test]
fn test_v2_dwarf_01_dwarf5_disubprogram_real_lines_and_dilocalvariable() {
    let tmp = TempDir::new("dwarf01");
    let mut b = SsaModuleBuilder::new("dwarf_mod", X86_64);
    b.set_source_file("kernel_demo.c");
    let mut f = b.begin_function(
        "compute",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    f.set_debug_subprogram(DebugSubprogram {
        name: "compute".to_owned(),
        file: "kernel_demo.c".to_owned(),
        line: 42,
    });
    let x = f.param_value(0);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let loc = Some(DebugLoc {
        file: "kernel_demo.c".to_owned(),
        line: 45,
        column: 9,
    });
    let slot = f.emit_with_loc(
        entry,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: SsaTypeTable::I32,
            align: 4,
            count: None,
        },
        None,
        loc.clone(),
    );
    f.emit_with_loc(
        entry,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: slot,
            val: x,
            align: 4,
            volatile: false,
            atomic: None,
        },
        None,
        loc.clone(),
    );
    let val = f.emit_with_loc(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Load {
            ptr: slot,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
        None,
        loc,
    );
    f.terminate(entry, Term::Ret(Some(val)));
    b.finish_function(f);
    let verified = verify_ssa(b.finish()).expect("dwarf module verifies");

    let dbg_opts = EmitOpts {
        debug: true,
        ..EmitOpts::default()
    };
    let emitted = LlvmSsaEmitter
        .emit(&verified, &dbg_opts)
        .expect("emit dwarf IR");
    let ll = &emitted.llvm_ir;
    for needle in [
        "!\"Dwarf Version\", i32 5",
        "!DICompileUnit",
        "!DISubprogram(name: \"compute\",",
        "line: 42",
        "scopeLine: 42",
        "!DILocalVariable(name: \"x\", arg: 1,",
        "@llvm.dbg.value",
        "@llvm.dbg.declare",
        "!DILocation(line: 45, column: 9,",
    ] {
        assert!(ll.contains(needle), "missing `{needle}` in IR:\n{ll}");
    }

    let tc = host_toolchain(X86_64);
    let obj_bytes = tc
        .compile_ir_to_object(
            ll,
            &CompileObjectOpts {
                opt_level: 0,
                debug: true,
                pic: false,
                sanitizers: vec![],
                codegen_flags: vec![],
            },
        )
        .expect("compile DWARF5 object");
    let summary = inspect_object(&obj_bytes).expect("inspect object");
    assert!(
        summary.sections.iter().any(|s| s == ".debug_info"),
        "missing .debug_info: {:?}",
        summary.sections
    );
    assert!(
        summary.sections.iter().any(|s| s == ".debug_line"),
        "missing .debug_line: {:?}",
        summary.sections
    );
    let _ = tmp;
}

#[test]
fn test_v2_target_01_cross_target_isolation_and_toolchain_port_di() {
    for triple in SUPPORTED_TARGET_TRIPLES {
        let spec = TargetSpec::from_triple(triple).unwrap();
        let mut b = SsaModuleBuilder::new("xtarget", triple);
        let mut f = b.begin_function(
            "id",
            Linkage::External,
            CallingConv::C,
            vec![("x", SsaTypeTable::I32)],
            SsaTypeTable::I32,
            false,
        );
        let x = f.param_value(0);
        let entry = f.new_block("entry");
        f.set_entry(entry);
        f.terminate(entry, Term::Ret(Some(x)));
        b.finish_function(f);
        let verified = verify_ssa(b.finish()).expect("cross-target module verifies");
        let emitted = LlvmSsaEmitter
            .emit(&verified, &EmitOpts::default())
            .expect("pure offline emit succeeds");
        assert!(
            emitted
                .llvm_ir
                .contains(&format!("target triple = \"{}\"", spec.triple)),
            "triple mismatch for {triple}:\n{}",
            emitted.llvm_ir
        );
        assert!(
            emitted
                .llvm_ir
                .contains(&format!("target datalayout = \"{}\"", spec.datalayout)),
            "datalayout mismatch for {triple}:\n{}",
            emitted.llvm_ir
        );
    }

    // Two independent HostToolchain instances with mock ToolchainPort DI.
    let darwin_port = RecordingPort::default();
    let wasm_port = RecordingPort::default();
    let darwin_tc = HostToolchain::new(
        PathBuf::from("/fake/clang"),
        PathBuf::from("/fake/clang"),
        true,
        true,
        "clang version 18".to_owned(),
        TargetSpec::from_triple(DARWIN).unwrap(),
        Some(PathBuf::from("/sdk/darwin")),
        Arc::new(darwin_port.clone()),
    );
    let wasm_tc = HostToolchain::new(
        PathBuf::from("/fake/clang"),
        PathBuf::from("/fake/clang"),
        true,
        true,
        "clang version 18".to_owned(),
        TargetSpec::from_triple(WASM32).unwrap(),
        None,
        Arc::new(wasm_port.clone()),
    );

    let tmp = TempDir::new("di");
    darwin_tc
        .link_shared(&[], &tmp.path("libdemo.dylib"), &LinkOpts::default())
        .expect("mock darwin link_shared");
    wasm_tc
        .link_executable(&[], &tmp.path("demo.wasm"), &LinkOpts::default())
        .expect("mock wasm link_executable");

    let d_cmds = darwin_port.cmds.lock().unwrap();
    assert_eq!(d_cmds.len(), 1);
    assert_eq!(d_cmds[0].program, PathBuf::from("/fake/clang"));
    let d_args: Vec<String> = d_cmds[0]
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(d_args.contains(&"-Wl,-no_uuid".to_owned()), "{d_args:?}");
    assert!(
        d_args
            .iter()
            .any(|a| a == "-Wl,-install_name,@rpath/libdemo.dylib"),
        "{d_args:?}"
    );
    assert!(
        d_args.contains(&"--sysroot=/sdk/darwin".to_owned()),
        "{d_args:?}"
    );

    let w_cmds = wasm_port.cmds.lock().unwrap();
    assert_eq!(w_cmds.len(), 1);
    assert_eq!(w_cmds[0].program, PathBuf::from("/fake/clang"));
    let w_args: Vec<String> = w_cmds[0]
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(w_args.contains(&"-nostdlib".to_owned()), "{w_args:?}");
    assert!(w_args.contains(&"-Wl,--no-entry".to_owned()), "{w_args:?}");
    assert!(
        w_args.contains(&"-Wl,--export-all".to_owned()),
        "{w_args:?}"
    );
    assert!(!w_args.contains(&"-lm".to_owned()), "{w_args:?}");
}

#[test]
fn test_v2_abi_01_aggregate_coercion_and_c_header_parity_with_clang() {
    let tmp = TempDir::new("abi01");
    let mut b = SsaModuleBuilder::new("abi_agg", X86_64);
    let pair_f = b.intern_type(SsaType::Struct {
        name: Some("PairF".to_owned()),
        fields: vec![SsaTypeTable::F64, SsaTypeTable::F64],
        packed: false,
    });
    let mixed = b.intern_type(SsaType::Struct {
        name: Some("Mixed".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::F32, SsaTypeTable::F64],
        packed: false,
    });
    let big = b.intern_type(SsaType::Struct {
        name: Some("Big".to_owned()),
        fields: vec![
            SsaTypeTable::I64,
            SsaTypeTable::I64,
            SsaTypeTable::I64,
            SsaTypeTable::I64,
        ],
        packed: false,
    });

    // sum_pair(PairF p) -> double
    let mut f1 = b.begin_function(
        "sum_pair",
        Linkage::External,
        CallingConv::C,
        vec![("p", pair_f)],
        SsaTypeTable::F64,
        false,
    );
    let p = f1.param_value(0);
    let e1 = f1.new_block("entry");
    f1.set_entry(e1);
    let a = f1.emit(
        e1,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: p,
            agg_ty: pair_f,
            indices: vec![0],
        },
    );
    let bb = f1.emit(
        e1,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: p,
            agg_ty: pair_f,
            indices: vec![1],
        },
    );
    let s = f1.emit(
        e1,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::FAdd,
            lhs: a,
            rhs: bb,
        },
    );
    f1.terminate(e1, Term::Ret(Some(s)));
    b.finish_function(f1);

    // make_pair(double a, double b) -> PairF
    let mut f2 = b.begin_function(
        "make_pair",
        Linkage::External,
        CallingConv::C,
        vec![("a", SsaTypeTable::F64), ("b", SsaTypeTable::F64)],
        pair_f,
        false,
    );
    let pa = f2.param_value(0);
    let pb = f2.param_value(1);
    let e2 = f2.new_block("entry");
    f2.set_entry(e2);
    let slot = f2.emit(
        e2,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: pair_f,
            align: 8,
            count: None,
        },
    );
    let p0 = f2.emit(
        e2,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Gep {
            base: slot,
            base_ty: pair_f,
            indices: vec![GepIndex::Field(0)],
        },
    );
    f2.emit(
        e2,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: p0,
            val: pa,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let p1 = f2.emit(
        e2,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Gep {
            base: slot,
            base_ty: pair_f,
            indices: vec![GepIndex::Field(1)],
        },
    );
    f2.emit(
        e2,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: p1,
            val: pb,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let loaded = f2.emit(
        e2,
        pair_f,
        utiny_ir::ssa::Inst::Load {
            ptr: slot,
            ty: pair_f,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    f2.terminate(e2, Term::Ret(Some(loaded)));
    b.finish_function(f2);

    // mixed_score(Mixed m) -> double
    let mut f3 = b.begin_function(
        "mixed_score",
        Linkage::External,
        CallingConv::C,
        vec![("m", mixed)],
        SsaTypeTable::F64,
        false,
    );
    let m = f3.param_value(0);
    let e3 = f3.new_block("entry");
    f3.set_entry(e3);
    let mi = f3.emit(
        e3,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: m,
            agg_ty: mixed,
            indices: vec![0],
        },
    );
    let mf = f3.emit(
        e3,
        SsaTypeTable::F32,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: m,
            agg_ty: mixed,
            indices: vec![1],
        },
    );
    let md = f3.emit(
        e3,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: m,
            agg_ty: mixed,
            indices: vec![2],
        },
    );
    let mi_d = f3.emit(
        e3,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::FpCast {
            op: utiny_ir::ssa::FpCastOp::SIToFp,
            val: mi,
            to: SsaTypeTable::F64,
        },
    );
    let mf_d = f3.emit(
        e3,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::FpCast {
            op: utiny_ir::ssa::FpCastOp::FpExt,
            val: mf,
            to: SsaTypeTable::F64,
        },
    );
    let s1 = f3.emit(
        e3,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::FAdd,
            lhs: mi_d,
            rhs: mf_d,
        },
    );
    let s2 = f3.emit(
        e3,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::FAdd,
            lhs: s1,
            rhs: md,
        },
    );
    f3.terminate(e3, Term::Ret(Some(s2)));
    b.finish_function(f3);

    // big_sum(Big x) -> Big (shifts fields with sum in slot 0)
    let mut f4 = b.begin_function(
        "big_sum",
        Linkage::External,
        CallingConv::C,
        vec![("x", big)],
        big,
        false,
    );
    let bx = f4.param_value(0);
    let e4 = f4.new_block("entry");
    f4.set_entry(e4);
    let b0 = f4.emit(
        e4,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: bx,
            agg_ty: big,
            indices: vec![0],
        },
    );
    let b1 = f4.emit(
        e4,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: bx,
            agg_ty: big,
            indices: vec![1],
        },
    );
    let b2 = f4.emit(
        e4,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: bx,
            agg_ty: big,
            indices: vec![2],
        },
    );
    let b3 = f4.emit(
        e4,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ExtractValue {
            agg: bx,
            agg_ty: big,
            indices: vec![3],
        },
    );
    let t01 = f4.emit(
        e4,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: b0,
            rhs: b1,
        },
    );
    let t23 = f4.emit(
        e4,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: b2,
            rhs: b3,
        },
    );
    let total = f4.emit(
        e4,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: t01,
            rhs: t23,
        },
    );
    let bslot = f4.emit(
        e4,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: big,
            align: 8,
            count: None,
        },
    );
    f4.emit(
        e4,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: bslot,
            val: bx,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let slot0 = f4.emit(
        e4,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Gep {
            base: bslot,
            base_ty: big,
            indices: vec![GepIndex::Field(0)],
        },
    );
    f4.emit(
        e4,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: slot0,
            val: total,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let bres = f4.emit(
        e4,
        big,
        utiny_ir::ssa::Inst::Load {
            ptr: bslot,
            ty: big,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    f4.terminate(e4, Term::Ret(Some(bres)));
    b.finish_function(f4);

    let verified = verify_ssa(b.finish()).expect("abi module verifies");

    // 1. Validate generated C header passes `clang -fsyntax-only`.
    let hdr = emit_ssa_c_header(&verified).expect("emit C header");
    let hdr_path = tmp.path("utiny_abi.h");
    fs::write(&hdr_path, &hdr).unwrap();
    let syntax_ok = Command::new("clang")
        .args(["-fsyntax-only", "-x", "c", hdr_path.to_str().unwrap()])
        .status()
        .expect("clang syntax-only header");
    assert!(syntax_ok.success(), "generated C header invalid:\n{hdr}");

    // 2. Link SSA .o against a real C caller passing/receiving structs by value.
    let tc = host_toolchain(X86_64);
    let obj_path = tmp.path("abi_agg.o");
    tc.build_module(
        &LlvmSsaEmitter,
        &verified,
        EmitKind::Object,
        &obj_path,
        &EmitOpts::default(),
        &LinkOpts::default(),
    )
    .expect("compile abi_agg.o");
    let caller_c = tmp.path("caller.c");
    fs::write(
        &caller_c,
        r#"#include "utiny_abi.h"
int main(void) {
    PairF p = make_pair(1.5, 2.5);
    if (sum_pair(p) != 4.0) return 1;
    Mixed m = { 10, 2.5f, 3.5 };
    if (mixed_score(m) != 16.0) return 2;
    Big b = { 1, 2, 3, 4 };
    Big r = big_sum(b);
    if (r.f0 != 10 || r.f1 != 2 || r.f2 != 3 || r.f3 != 4) return 3;
    return 0;
}
"#,
    )
    .unwrap();
    let exe = tmp.path("abi_exe");
    let link_ok = Command::new("clang")
        .args([
            caller_c.to_str().unwrap(),
            obj_path.to_str().unwrap(),
            "-I",
            tmp.0.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .status()
        .expect("link C caller with SSA .o");
    assert!(link_ok.success());
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(0));

    // 3. Verify AAPCS64 HFA lowering `[4 x float]` on aarch64-apple-darwin.
    let mut hb = SsaModuleBuilder::new("hfa_mod", DARWIN);
    let vec4 = hb.intern_type(SsaType::Struct {
        name: Some("Vec4".to_owned()),
        fields: vec![
            SsaTypeTable::F32,
            SsaTypeTable::F32,
            SsaTypeTable::F32,
            SsaTypeTable::F32,
        ],
        packed: false,
    });
    let mut hf = hb.begin_function(
        "take_vec4",
        Linkage::External,
        CallingConv::C,
        vec![("v", vec4)],
        vec4,
        false,
    );
    let v = hf.param_value(0);
    let he = hf.new_block("entry");
    hf.set_entry(he);
    hf.terminate(he, Term::Ret(Some(v)));
    hb.finish_function(hf);
    let hfa_v = verify_ssa(hb.finish()).expect("hfa verifies");
    let hfa_ll = LlvmSsaEmitter
        .emit(&hfa_v, &EmitOpts::default())
        .expect("emit darwin hfa");
    assert!(
        hfa_ll
            .llvm_ir
            .contains("define [4 x float] @take_vec4([4 x float]"),
        "expected AAPCS64 HFA [4 x float] lowering:\n{}",
        hfa_ll.llvm_ir
    );
}

fn assert_clang_compiles_ll(tmp: &TempDir, name: &str, ll: &str, triple: &str, debug: bool) {
    let ll_path = tmp.path(&format!("{name}.ll"));
    fs::write(&ll_path, ll).expect("write .ll");
    let mut cmd = Command::new("clang");
    cmd.args(["-target", triple, "-x", "ir", "-c"]);
    if debug {
        cmd.arg("-g");
    }
    cmd.args([ll_path.to_str().unwrap(), "-o", "/dev/null"]);
    let out = cmd.output().expect("run clang -x ir -c");
    assert!(
        out.status.success(),
        "clang failed on {name} ({triple}):\nstderr:\n{}\nir:\n{ll}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn test_v2_backend_02_edge_cases_odd_aggregates_variadic_sret_empty_ret_dwarf_inc_and_guards() {
    let tmp = TempDir::new("edge02");

    // 1. Odd-sized SysV64 structs S5 (i40), FloatPad ({ float, double }), S17 (sret align 1),
    //    variadic sret call (no attrs in function type), RetAbi::Empty, <<__UTINY_ALLOCAS__>>
    //    inside InlineAsm, quoted colliding struct names, anonymous packed CmpXchg, foreign DWARF5.
    let mut b = SsaModuleBuilder::new("edge_mod", X86_64);
    b.set_source_file("main.c");
    let bytes5 = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 5,
    });
    let s5 = b.intern_type(SsaType::Struct {
        name: Some("S5".to_owned()),
        fields: vec![bytes5],
        packed: false,
    });
    let float_pad = b.intern_type(SsaType::Struct {
        name: Some("FloatPad".to_owned()),
        fields: vec![SsaTypeTable::F32, SsaTypeTable::F64],
        packed: false,
    });
    let bytes17 = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 17,
    });
    let s17 = b.intern_type(SsaType::Struct {
        name: Some("S17".to_owned()),
        fields: vec![bytes17],
        packed: false,
    });
    let empty_s = b.intern_type(SsaType::Struct {
        name: Some("Empty".to_owned()),
        fields: vec![],
        packed: false,
    });
    let _bad_name = b.intern_type(SsaType::Struct {
        name: Some("foo::bar".to_owned()),
        fields: vec![SsaTypeTable::I32],
        packed: false,
    });
    let _dup_a = b.intern_type(SsaType::Struct {
        name: Some("Foo".to_owned()),
        fields: vec![SsaTypeTable::I32],
        packed: false,
    });
    let dup_b = b.intern_type(SsaType::Struct {
        name: Some("Foo".to_owned()),
        fields: vec![SsaTypeTable::I64],
        packed: false,
    });
    // Literal name matching disambiguated pattern `Foo.t{id}`.
    let _dup_clash = b.intern_type(SsaType::Struct {
        name: Some(format!("Foo.t{}", dup_b.0)),
        fields: vec![SsaTypeTable::I16],
        packed: false,
    });
    let packed_cx = b.intern_type(SsaType::Struct {
        name: None,
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I1],
        packed: true,
    });
    let _kw_struct = b.intern_type(SsaType::Struct {
        name: Some("struct".to_owned()),
        fields: vec![SsaTypeTable::I32],
        packed: false,
    });

    let vsret_id = b.declare_function("vsret", CallingConv::C, vec![SsaTypeTable::I32], s17, true);
    let empty_fn = b.declare_function("mk_empty", CallingConv::C, vec![], empty_s, false);

    // id_s5(S5) -> S5 (must use i40, NOT i64)
    let mut f_s5 = b.begin_function(
        "id_s5",
        Linkage::External,
        CallingConv::C,
        vec![("x", s5)],
        s5,
        false,
    );
    let e = f_s5.new_block("entry");
    f_s5.set_entry(e);
    let x5 = f_s5.param_value(0);
    f_s5.terminate(e, Term::Ret(Some(x5)));
    b.finish_function(f_s5);

    // id_fpad(FloatPad) -> FloatPad (must use { float, double }, NOT { double, double })
    let mut f_fp = b.begin_function(
        "id_fpad",
        Linkage::External,
        CallingConv::C,
        vec![("p", float_pad)],
        float_pad,
        false,
    );
    let e = f_fp.new_block("entry");
    f_fp.set_entry(e);
    let p_fp = f_fp.param_value(0);
    f_fp.terminate(e, Term::Ret(Some(p_fp)));
    b.finish_function(f_fp);

    // id_s17(S17) -> S17 (sret align 1, NOT align 8)
    let mut f_s17 = b.begin_function(
        "id_s17",
        Linkage::External,
        CallingConv::C,
        vec![("v", s17)],
        s17,
        false,
    );
    let e = f_s17.new_block("entry");
    f_s17.set_entry(e);
    let v17 = f_s17.param_value(0);
    f_s17.terminate(e, Term::Ret(Some(v17)));
    b.finish_function(f_s17);

    // call_edge(ptr p) -> void: exercises variadic sret, RetAbi::Empty downstream use,
    // <<__UTINY_ALLOCAS__>> inside asm template, packed CmpXchg, foreign DWARF5 file/line.
    let mut f_ce = b.begin_function(
        "call_edge",
        Linkage::External,
        CallingConv::C,
        vec![("p", SsaTypeTable::PTR)],
        SsaTypeTable::VOID,
        false,
    );
    f_ce.set_debug_subprogram(DebugSubprogram {
        name: "call_edge".to_owned(),
        file: "main.c".to_owned(),
        line: 50,
    });
    let e = f_ce.new_block("entry");
    f_ce.set_entry(e);
    let ptr_p = f_ce.param_value(0);
    let inc_loc = Some(DebugLoc {
        file: "inc.h".to_owned(),
        line: 7,
        column: 3,
    });
    let local_slot = f_ce.emit_with_loc(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: SsaTypeTable::I32,
            align: 4,
            count: None,
        },
        None,
        inc_loc.clone(),
    );
    let one = f_ce.emit(
        e,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let two = f_ce.emit(
        e,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 2,
        },
    );
    let _vs = f_ce.emit_with_loc(
        e,
        s17,
        utiny_ir::ssa::Inst::Call {
            callee: vsret_id,
            args: vec![one, two],
        },
        None,
        inc_loc,
    );
    let emp = f_ce.emit(
        e,
        empty_s,
        utiny_ir::ssa::Inst::Call {
            callee: empty_fn,
            args: vec![],
        },
    );
    let emp_slot = f_ce.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: empty_s,
            align: 1,
            count: None,
        },
    );
    f_ce.emit(
        e,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: emp_slot,
            val: emp,
            align: 1,
            volatile: false,
            atomic: None,
        },
    );
    let _asm = f_ce.emit(
        e,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::InlineAsm(InlineAsmPayload {
            template: "# <<__UTINY_ALLOCAS__>>".to_owned(),
            constraints: "".to_owned(),
            args: vec![],
            arg_types: vec![],
            arg_elem_types: Vec::new(),
            side_effects: true,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    let _cx = f_ce.emit(
        e,
        packed_cx,
        utiny_ir::ssa::Inst::CmpXchg {
            ptr: ptr_p,
            expected: one,
            new_val: two,
            success: utiny_ir::ssa::AtomicOrdering::AcqRel,
            failure: utiny_ir::ssa::AtomicOrdering::Acquire,
        },
    );
    let _ = local_slot;
    f_ce.terminate(e, Term::Ret(None));
    b.finish_function(f_ce);

    let verified = verify_ssa(b.finish()).expect("edge module verifies");
    let emitted = LlvmSsaEmitter
        .emit(
            &verified,
            &EmitOpts {
                debug: true,
                ..EmitOpts::default()
            },
        )
        .expect("emit edge IR");
    let ll = &emitted.llvm_ir;

    assert!(
        ll.contains("define i40 @id_s5(i40"),
        "S5 must use i40:\n{ll}"
    );
    assert!(
        ll.contains("define { float, double } @id_fpad(float %__p0_c0, double %__p0_c1)"),
        "FloatPad must use {{ float, double }}:\n{ll}"
    );
    assert!(
        ll.contains("define void @id_s17(ptr sret(%S17) align 1 %__sret"),
        "S17 sret must be align 1:\n{ll}"
    );
    assert!(
        ll.contains("call void (ptr, i32, ...) @vsret(ptr sret(%S17) align 1"),
        "variadic call type must strip attrs:\n{ll}"
    );
    assert!(
        ll.contains("# <<__UTINY_ALLOCAS__>>") && !ll.contains("#   %v"),
        "sentinel must not corrupt inline asm:\n{ll}"
    );
    assert!(
        ll.contains("%\"foo::bar\" = type"),
        "invalid struct identifier must be quoted:\n{ll}"
    );
    assert!(
        ll.contains("!DILexicalBlockFile("),
        "foreign file DebugLoc must emit DILexicalBlockFile:\n{ll}"
    );
    assert!(
        ll.contains("file: !5, line: 7") || ll.contains("line: 7, type:"),
        "alloca DILocalVariable must preserve header line 7 (< scope line 50):\n{ll}"
    );
    // Validate the whole IR through host clang 18.1.3 with -g!
    assert_clang_compiles_ll(&tmp, "edge_x86_64", ll, X86_64, true);

    // 2. Live native C parity for S5, FloatPad, and S17!
    let obj = tmp.path("edge_x86_64.o");
    host_toolchain(X86_64)
        .build_module(
            &LlvmSsaEmitter,
            &verified,
            EmitKind::Object,
            &obj,
            &EmitOpts::default(),
            &LinkOpts::default(),
        )
        .expect("compile edge_x86_64.o");
    let driver = tmp.path("edge_driver.c");
    fs::write(
        &driver,
        r#"#include <stdint.h>
typedef struct { uint8_t b[5]; } S5;
typedef struct { float a; double b; } FloatPad;
typedef struct { uint8_t b[17]; } S17;
S17 vsret(int n, ...) { S17 r = {{ (uint8_t)n }}; return r; }
void mk_empty(void) {}
S5 id_s5(S5 x);
FloatPad id_fpad(FloatPad p);
S17 id_s17(S17 v);
int main(void) {
    S5 s = {{ 1, 2, 3, 4, 5 }};
    S5 r = id_s5(s);
    for (int i = 0; i < 5; i++) if (r.b[i] != s.b[i]) return 1;
    FloatPad fp = { 1.5f, 3.25 };
    FloatPad rf = id_fpad(fp);
    if (rf.a != 1.5f || rf.b != 3.25) return 2;
    S17 big = {{ 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16 }};
    S17 rb = id_s17(big);
    for (int i = 0; i < 17; i++) if (rb.b[i] != big.b[i]) return 3;
    return 0;
}
"#,
    )
    .unwrap();
    let exe = tmp.path("edge_exe");
    let st = Command::new("clang")
        .args([
            driver.to_str().unwrap(),
            obj.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(0));

    // 3. AAPCS64 non-HFA 5-byte & 13-byte structs emit zero-padded [8 x i8]/[16 x i8] buffers.
    let mut ab = SsaModuleBuilder::new("aapcs_odd", DARWIN);
    let a5 = ab.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 5,
    });
    let s5a = ab.intern_type(SsaType::Struct {
        name: Some("A5".to_owned()),
        fields: vec![a5],
        packed: false,
    });
    let a13 = ab.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 13,
    });
    let s13a = ab.intern_type(SsaType::Struct {
        name: Some("A13".to_owned()),
        fields: vec![a13],
        packed: false,
    });
    let mut fa5 = ab.begin_function(
        "id_a5",
        Linkage::External,
        CallingConv::C,
        vec![("x", s5a)],
        s5a,
        false,
    );
    let e = fa5.new_block("entry");
    fa5.set_entry(e);
    let v = fa5.param_value(0);
    fa5.terminate(e, Term::Ret(Some(v)));
    ab.finish_function(fa5);
    let mut fa13 = ab.begin_function(
        "id_a13",
        Linkage::External,
        CallingConv::C,
        vec![("x", s13a)],
        s13a,
        false,
    );
    let e = fa13.new_block("entry");
    fa13.set_entry(e);
    let v = fa13.param_value(0);
    fa13.terminate(e, Term::Ret(Some(v)));
    ab.finish_function(fa13);
    let av = verify_ssa(ab.finish()).expect("aapcs odd verifies");
    let a_ll = LlvmSsaEmitter
        .emit(&av, &EmitOpts::default())
        .expect("emit aapcs odd");
    assert!(
        a_ll.llvm_ir.contains("alloca [8 x i8], align 8"),
        "AAPCS64 5B param must widen via [8 x i8]:\n{}",
        a_ll.llvm_ir
    );
    assert!(
        a_ll.llvm_ir.contains("alloca [16 x i8], align 8")
            && a_ll.llvm_ir.contains("store [16 x i8] zeroinitializer"),
        "AAPCS64 13B must widen via zero-initialized [16 x i8]:\n{}",
        a_ll.llvm_ir
    );

    // 4. emit_ssa_c_header rejects empty structs and guards C keywords.
    let mut eb = SsaModuleBuilder::new("empty_hdr", X86_64);
    let empty_t = eb.intern_type(SsaType::Struct {
        name: Some("Empty".to_owned()),
        fields: vec![],
        packed: false,
    });
    let mut ef = eb.begin_function(
        "use_empty",
        Linkage::External,
        CallingConv::C,
        vec![("e", empty_t)],
        SsaTypeTable::VOID,
        false,
    );
    let e = ef.new_block("entry");
    ef.set_entry(e);
    ef.terminate(e, Term::Ret(None));
    eb.finish_function(ef);
    let ev = verify_ssa(eb.finish()).expect("empty verifies");
    assert_eq!(
        emit_ssa_c_header(&ev).unwrap_err().code,
        "E-ABI-TYPE-UNSUPPORTED"
    );

    let mut kb = SsaModuleBuilder::new("kw_hdr", X86_64);
    let kw_t = kb.intern_type(SsaType::Struct {
        name: Some("struct".to_owned()),
        fields: vec![SsaTypeTable::I32],
        packed: false,
    });
    let mut kf = kb.begin_function(
        "use_kw",
        Linkage::External,
        CallingConv::C,
        vec![("x", kw_t)],
        SsaTypeTable::VOID,
        false,
    );
    let e = kf.new_block("entry");
    kf.set_entry(e);
    kf.terminate(e, Term::Ret(None));
    kb.finish_function(kf);
    let kv = verify_ssa(kb.finish()).expect("kw verifies");
    let kh = emit_ssa_c_header(&kv).expect("kw header emits");
    assert!(
        !kh.contains("typedef struct struct "),
        "must escape keyword:\n{kh}"
    );

    // 5. HostToolchain guards: missing output fails, target mismatch fails, sanitizers/debug merge.
    let silent_port = RecordingPort {
        cmds: Arc::new(Mutex::new(Vec::new())),
        write_output: false,
        stdout_bytes: Vec::new(),
    };
    let silent_tc = HostToolchain::new(
        PathBuf::from("/fake/clang"),
        PathBuf::from("/fake/clang"),
        true,
        true,
        "clang version 18".to_owned(),
        TargetSpec::from_triple(X86_64).unwrap(),
        None,
        Arc::new(silent_port),
    );
    let err = silent_tc
        .link_executable(&[], &tmp.path("never_written"), &LinkOpts::default())
        .expect_err("linker exiting 0 without writing -o must fail");
    assert_eq!(err.code, "E-NATIVE-LINKER-FAILED");

    let merge_port = RecordingPort {
        cmds: Arc::new(Mutex::new(Vec::new())),
        write_output: true,
        stdout_bytes: b"fake-obj".to_vec(),
    };
    let merge_tc = HostToolchain::new(
        PathBuf::from("/fake/clang"),
        PathBuf::from("/fake/clang"),
        true,
        true,
        "clang version 18".to_owned(),
        TargetSpec::from_triple(X86_64).unwrap(),
        None,
        Arc::new(merge_port.clone()),
    );
    let mismatch = merge_tc
        .build_module(
            &LlvmSsaEmitter,
            &av, // DARWIN module vs X86_64 toolchain
            EmitKind::Executable,
            &tmp.path("mismatch_out"),
            &EmitOpts::default(),
            &LinkOpts::default(),
        )
        .expect_err("mismatched module/toolchain target must fail");
    assert_eq!(mismatch.items()[0].code, "E-ABI-TARGET-UNSUPPORTED");

    merge_tc
        .build_module(
            &LlvmSsaEmitter,
            &kv,
            EmitKind::Executable,
            &tmp.path("merged_san"),
            &EmitOpts {
                debug: true,
                sanitizers: vec!["address".to_owned()],
                ..EmitOpts::default()
            },
            &LinkOpts::default(),
        )
        .expect("build_module succeeds with mock port");
    let cmds = merge_port.cmds.lock().unwrap();
    assert_eq!(cmds.len(), 2);
    let link_args: Vec<String> = cmds[1]
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(link_args.contains(&"-g".to_owned()), "{link_args:?}");
    assert!(
        link_args.contains(&"-fsanitize=address".to_owned()),
        "{link_args:?}"
    );
}

#[test]
fn test_v2_abi_sysv64_reg_exhaustion_downgrades_to_byval() {
    let tmp = TempDir::new("sysv64_reg_exhaust");
    let mut b = SsaModuleBuilder::new("reg_exhaust", X86_64);
    let pair_i64 = b.intern_type(SsaType::Struct {
        name: Some("PairI64".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::I64],
        packed: false,
    });
    // Non-tail eightbyte has occupied end 5 (i32 @ 0..4, i8 @ 4..5, pad @ 5..8, i64 @ 8..16).
    let pad_pair = b.intern_type(SsaType::Struct {
        name: Some("PadPair".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I8, SsaTypeTable::I64],
        packed: false,
    });
    let check_overflow = b.declare_function(
        "check_overflow",
        CallingConv::C,
        vec![
            SsaTypeTable::I64,
            SsaTypeTable::I64,
            SsaTypeTable::I64,
            SsaTypeTable::I64,
            SsaTypeTable::I64,
            pair_i64,
            SsaTypeTable::I64,
        ],
        SsaTypeTable::I32,
        false,
    );
    let check_padded = b.declare_function(
        "check_padded",
        CallingConv::C,
        vec![pad_pair],
        SsaTypeTable::I32,
        false,
    );
    // Tail-only eightbyte has occupied end 5 (i32 @ 0..4, i8 @ 4..5, tail pad @ 5..8, size 8).
    let tail_pad = b.intern_type(SsaType::Struct {
        name: Some("TailPad".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I8],
        packed: false,
    });
    let check_tail_pad = b.declare_function(
        "check_tail_pad",
        CallingConv::C,
        vec![tail_pad],
        SsaTypeTable::I32,
        false,
    );

    let mut main_f = b.begin_function(
        "main",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let entry = main_f.new_block("entry");
    main_f.set_entry(entry);

    let c = |f: &mut utiny_ir::ssa::FuncBuilder, ty, value| {
        f.emit(entry, ty, utiny_ir::ssa::Inst::ConstInt { ty, value })
    };
    let a1 = c(&mut main_f, SsaTypeTable::I64, 1);
    let a2 = c(&mut main_f, SsaTypeTable::I64, 2);
    let a3 = c(&mut main_f, SsaTypeTable::I64, 3);
    let a4 = c(&mut main_f, SsaTypeTable::I64, 4);
    let a5 = c(&mut main_f, SsaTypeTable::I64, 5);
    let p0 = c(&mut main_f, SsaTypeTable::I64, 11);
    let p1 = c(&mut main_f, SsaTypeTable::I64, 22);
    let tail = c(&mut main_f, SsaTypeTable::I64, 99);

    let pair_slot = main_f.emit(
        entry,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: pair_i64,
            align: 8,
            count: None,
        },
    );
    for (idx, val) in [p0, p1].into_iter().enumerate() {
        let fp = main_f.emit(
            entry,
            SsaTypeTable::PTR,
            utiny_ir::ssa::Inst::Gep {
                base: pair_slot,
                base_ty: pair_i64,
                indices: vec![GepIndex::Field(idx as u32)],
            },
        );
        main_f.emit(
            entry,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::Store {
                ptr: fp,
                val,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
    }
    let pair_val = main_f.emit(
        entry,
        pair_i64,
        utiny_ir::ssa::Inst::Load {
            ptr: pair_slot,
            ty: pair_i64,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );

    let r1 = main_f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: check_overflow,
            args: vec![a1, a2, a3, a4, a5, pair_val, tail],
        },
    );

    let pad_slot = main_f.emit(
        entry,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: pad_pair,
            align: 8,
            count: None,
        },
    );
    let f_i32 = c(&mut main_f, SsaTypeTable::I32, 0x1234_5678);
    let f_i8 = c(&mut main_f, SsaTypeTable::I8, 0x5a);
    let f_i64 = c(&mut main_f, SsaTypeTable::I64, 0x0102_0304_0506_0708);
    for (idx, val, align) in [(0, f_i32, 4), (1, f_i8, 1), (2, f_i64, 8)] {
        let fp = main_f.emit(
            entry,
            SsaTypeTable::PTR,
            utiny_ir::ssa::Inst::Gep {
                base: pad_slot,
                base_ty: pad_pair,
                indices: vec![GepIndex::Field(idx)],
            },
        );
        main_f.emit(
            entry,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::Store {
                ptr: fp,
                val,
                align,
                volatile: false,
                atomic: None,
            },
        );
    }
    let pad_val = main_f.emit(
        entry,
        pad_pair,
        utiny_ir::ssa::Inst::Load {
            ptr: pad_slot,
            ty: pad_pair,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let r2 = main_f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: check_padded,
            args: vec![pad_val],
        },
    );
    let tail_slot = main_f.emit(
        entry,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: tail_pad,
            align: 4,
            count: None,
        },
    );
    for (idx, val, align) in [(0, f_i32, 4), (1, f_i8, 1)] {
        let fp = main_f.emit(
            entry,
            SsaTypeTable::PTR,
            utiny_ir::ssa::Inst::Gep {
                base: tail_slot,
                base_ty: tail_pad,
                indices: vec![GepIndex::Field(idx)],
            },
        );
        main_f.emit(
            entry,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::Store {
                ptr: fp,
                val,
                align,
                volatile: false,
                atomic: None,
            },
        );
    }
    let tail_val = main_f.emit(
        entry,
        tail_pad,
        utiny_ir::ssa::Inst::Load {
            ptr: tail_slot,
            ty: tail_pad,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let r3 = main_f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: check_tail_pad,
            args: vec![tail_val],
        },
    );
    let sum12 = main_f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: r1,
            rhs: r2,
        },
    );
    let sum = main_f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: sum12,
            rhs: r3,
        },
    );
    main_f.terminate(entry, Term::Ret(Some(sum)));
    b.finish_function(main_f);

    let verified = verify_ssa(b.finish()).expect("reg exhaustion module verifies");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit succeeds");
    assert!(
        emitted.llvm_ir.contains("byval(%PairI64) align 8"),
        "PairI64 must downgrade to byval when only 1 GPR remains:\n{}",
        emitted.llvm_ir
    );
    assert!(
        emitted
            .llvm_ir
            .contains("declare i32 @check_padded(i64, i64)"),
        "non-tail SysV64 integer eightbyte must emit i64:\n{}",
        emitted.llvm_ir
    );
    assert!(
        emitted.llvm_ir.contains("declare i32 @check_tail_pad(i64)"),
        "tail-padded 8B SysV64 integer eightbyte must emit i64, not i40:\n{}",
        emitted.llvm_ir
    );

    let tc = host_toolchain(X86_64);
    let main_obj = tmp.path("main.o");
    tc.build_module(
        &LlvmSsaEmitter,
        &verified,
        EmitKind::Object,
        &main_obj,
        &EmitOpts::default(),
        &LinkOpts::default(),
    )
    .expect("compile main.o");

    let callee_c = tmp.path("callee.c");
    fs::write(
        &callee_c,
        r#"
#include <stdint.h>
struct PairI64 { int64_t a; int64_t b; };
struct PadPair { int32_t x; int8_t y; int64_t z; };
struct TailPad { int32_t x; int8_t y; };
int check_overflow(
    int64_t a1, int64_t a2, int64_t a3, int64_t a4, int64_t a5,
    struct PairI64 p, int64_t tail
) {
    if (a1 != 1 || a2 != 2 || a3 != 3 || a4 != 4 || a5 != 5) return 1;
    if (p.a != 11 || p.b != 22) return 2;
    if (tail != 99) return 3;
    return 0;
}
int check_padded(struct PadPair s) {
    if (s.x != 0x12345678 || s.y != 0x5a || s.z != 0x0102030405060708LL) return 10;
    return 0;
}
int check_tail_pad(struct TailPad s) {
    if (s.x != 0x12345678 || s.y != 0x5a) return 20;
    return 0;
}
"#,
    )
    .unwrap();
    let exe = tmp.path("reg_exhaust_exe");
    let status = Command::new("clang")
        .args([
            callee_c.to_str().unwrap(),
            main_obj.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .status()
        .expect("link against clang C callee");
    assert!(status.success(), "clang link failed");
    assert_eq!(
        Command::new(&exe).status().expect("run exe").code(),
        Some(0),
        "SysV64 register exhaustion / padded eightbyte must match clang 18.1.3"
    );
}

#[test]
fn test_v2_hardening_keyword_archive_and_wasm_sharedlib() {
    // 1. C11 underscore keyword exported function name rejected by emit_ssa_c_header.
    let mut b = SsaModuleBuilder::new("kw_hdr", X86_64);
    let mut f = b.begin_function(
        "_Atomic",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let entry = f.new_block("entry");
    f.set_entry(entry);
    f.terminate(entry, Term::Ret(None));
    b.finish_function(f);
    let verified = verify_ssa(b.finish()).expect("keyword module verifies");
    let hdr_err =
        emit_ssa_c_header(&verified).expect_err("C11 keyword export must fail C header emit");
    assert_eq!(hdr_err.code, "E-ABI-SYMBOL-INVALID");

    // 2. Empty archive member name rejected.
    let ar_err = build_static_archive(
        &[ArchiveMemberInput {
            name: "",
            bytes: &[],
        }],
        TargetSpec::from_triple(X86_64),
    )
    .expect_err("empty archive member name must fail");
    assert_eq!(ar_err.code, "E-NATIVE-LINKER-FAILED");

    // 3. wasm32 SharedLib rejected before invoking compiler subprocess (0 mock calls).
    let mut wb = SsaModuleBuilder::new("wasm_cdylib", WASM32);
    let mut wf = wb.begin_function(
        "add_one",
        Linkage::External,
        CallingConv::Wasm,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let x = wf.param_value(0);
    let we = wf.new_block("entry");
    wf.set_entry(we);
    wf.terminate(we, Term::Ret(Some(x)));
    wb.finish_function(wf);
    let wv = verify_ssa(wb.finish()).expect("wasm module verifies");

    let port = RecordingPort::default();
    let wasm_tc = HostToolchain::new(
        PathBuf::from("/fake/clang"),
        PathBuf::from("/fake/clang"),
        true,
        true,
        "clang version 18".to_owned(),
        TargetSpec::from_triple(WASM32).unwrap(),
        None,
        Arc::new(port.clone()),
    );
    let tmp = TempDir::new("wasm_shared_reject");
    let err = wasm_tc
        .build_module(
            &LlvmSsaEmitter,
            &wv,
            EmitKind::SharedLib,
            &tmp.path("libdemo.so"),
            &EmitOpts::default(),
            &LinkOpts::default(),
        )
        .expect_err("wasm32 SharedLib must fail fast");
    assert_eq!(err.items()[0].code, "E-NATIVE-EMIT-UNSUPPORTED");
    assert!(
        port.cmds.lock().unwrap().is_empty(),
        "wasm32 SharedLib rejection must not spawn toolchain subprocesses"
    );
}

#[test]
fn test_v2_backend_v3_alloca_dyn_memmove_va_module_asm_path_and_header_dedup() {
    use utiny_ir::ssa::VaOp;

    // 1. Emit module with module_asm, dynamic alloca in non-entry block, memmove, va_start/copy/end, va_arg.
    let mut b = SsaModuleBuilder::new("backend_v3_ext", X86_64);
    b.push_module_asm(".globl utiny_v3_mod_sym");
    let va_buf = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 24,
    });
    let mut f = b.begin_function(
        "v3_demo",
        Linkage::External,
        CallingConv::C,
        vec![
            ("p", SsaTypeTable::I64),
            ("p", SsaTypeTable::PTR),
            ("p_1", SsaTypeTable::PTR),
        ],
        SsaTypeTable::I32,
        true,
    );
    let n = f.param_value(0);
    let dst = f.param_value(1);
    let src = f.param_value(2);
    let entry = f.new_block("entry");
    let body = f.new_block("body");
    f.set_entry(entry);
    let ap = f.alloca(entry, va_buf, 8);
    let ap2 = f.alloca(entry, va_buf, 8);
    f.terminate(entry, Term::Br(body));

    // Dynamic alloca uses a value from entry, emitted in non-entry `body` (must NOT be hoisted above body!).
    let dyn_slot = f.alloca_dyn(body, SsaTypeTable::I32, 4, n);
    f.memmove(body, dst, src, n, false);
    f.va_ctl(body, VaOp::Start, ap, None);
    f.va_ctl(body, VaOp::Copy, ap2, Some(ap));
    let val = f.va_arg(body, ap2, SsaTypeTable::I32);
    f.va_ctl(body, VaOp::End, ap2, None);
    f.va_ctl(body, VaOp::End, ap, None);
    f.emit(
        body,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: dyn_slot,
            val,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    f.terminate(body, Term::Ret(Some(val)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("v3 backend module verifies");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit succeeds");
    let ir = &emitted.llvm_ir;
    assert!(
        ir.contains("module asm \".globl utiny_v3_mod_sym\""),
        "missing module asm:\n{ir}"
    );
    assert!(
        ir.contains("alloca i32, i64 %__p0, align 4"),
        "missing dynamic alloca:\n{ir}"
    );
    assert!(
        ir.contains("declare void @llvm.memmove.p0.p0.i64"),
        "missing memmove decl:\n{ir}"
    );
    assert!(
        ir.contains("call void @llvm.memmove.p0.p0.i64("),
        "missing memmove call:\n{ir}"
    );
    assert!(
        ir.contains("declare void @llvm.va_start(ptr)"),
        "missing va_start decl:\n{ir}"
    );
    assert!(
        ir.contains("declare void @llvm.va_end(ptr)"),
        "missing va_end decl:\n{ir}"
    );
    assert!(
        ir.contains("declare void @llvm.va_copy(ptr, ptr)"),
        "missing va_copy decl:\n{ir}"
    );
    assert!(
        ir.contains("call ptr @__utiny_va_arg_x86_64_gp(ptr "),
        "missing SysV64 va_arg helper call:\n{ir}"
    );

    // 2. Verify clang -x ir -c accepts the emitted LLVM 18 IR cleanly.
    let tmp = TempDir::new("backend_v3_clang");
    let ll_path = tmp.path("v3.ll");
    let obj_path = tmp.path("v3.o");
    fs::write(&ll_path, ir).unwrap();
    let status = Command::new("clang")
        .args([
            "-x",
            "ir",
            "-c",
            ll_path.to_str().unwrap(),
            "-o",
            obj_path.to_str().unwrap(),
        ])
        .status()
        .expect("run clang -x ir -c");
    assert!(
        status.success(),
        "clang failed to compile emitted IR:\n{ir}"
    );

    // 3. Verify emit_ssa_c_header deduplicates colliding parameter names ("p", "p", "p_1").
    let hdr = emit_ssa_c_header(&verified).expect("header emit succeeds");
    assert!(
        hdr.contains("int32_t v3_demo(int64_t p, void * p_1, void * p_1_1);"),
        "expected deduplicated params in C header:\n{hdr}"
    );
    let hdr_path = tmp.path("v3.h");
    fs::write(&hdr_path, &hdr).unwrap();
    let hdr_status = Command::new("clang")
        .args([
            "-x",
            "c",
            "-std=c11",
            "-fsyntax-only",
            hdr_path.to_str().unwrap(),
        ])
        .status()
        .expect("syntax check generated header");
    assert!(
        hdr_status.success(),
        "generated C header failed clang:\n{hdr}"
    );

    // 4. Verify ProcessToolchainPort preserves PATH after env_clear().
    let port = ProcessToolchainPort;
    let out = port
        .run(&ToolchainCmd {
            program: PathBuf::from("/bin/sh"),
            args: vec![
                std::ffi::OsString::from("-c"),
                std::ffi::OsString::from("printf '%s' \"$PATH\""),
            ],
            stdin: None,
            env: std::collections::BTreeMap::new(),
        })
        .expect("run /bin/sh via ProcessToolchainPort");
    assert_eq!(out.exit_code, 0);
    let child_path = String::from_utf8_lossy(&out.stdout);
    assert!(
        !child_path.is_empty(),
        "PATH must be preserved by ProcessToolchainPort"
    );
}

#[test]
fn test_v2_backend_global_symbol_offset_gep() {
    let tmp = TempDir::new("sym_off");
    let mut b = SsaModuleBuilder::new("sym_off_mod", X86_64);
    let arr_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I32,
        len: 4,
    });
    let g_arr = b.add_global(GlobalData {
        name: "g_arr".to_owned(),
        ty: arr_ty,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    let _g_off8 = b.add_global(GlobalData {
        name: "g_off8".to_owned(),
        ty: SsaTypeTable::PTR,
        linkage: Linkage::External,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(g_arr),
            offset: 8,
        },
        span: None,
    });
    let _g_off0 = b.add_global(GlobalData {
        name: "g_off0".to_owned(),
        ty: SsaTypeTable::PTR,
        linkage: Linkage::External,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(g_arr),
            offset: 0,
        },
        span: None,
    });
    let _g_off_neg = b.add_global(GlobalData {
        name: "g_off_neg".to_owned(),
        ty: SsaTypeTable::PTR,
        linkage: Linkage::External,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(g_arr),
            offset: -4,
        },
        span: None,
    });
    let verified = verify_ssa(b.finish()).expect("sym_off module verifies");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit sym_off LLVM IR");
    assert!(
        emitted
            .llvm_ir
            .contains("@g_off8 = global ptr getelementptr (i8, ptr @g_arr, i64 8)"),
        "expected GEP global initializer for offset 8:\n{}",
        emitted.llvm_ir
    );
    assert!(
        emitted.llvm_ir.contains("@g_off0 = global ptr @g_arr"),
        "expected plain ptr @g_arr for offset 0:\n{}",
        emitted.llvm_ir
    );
    assert!(
        emitted
            .llvm_ir
            .contains("@g_off_neg = global ptr getelementptr (i8, ptr @g_arr, i64 -4)"),
        "expected negative GEP global initializer for offset -4:\n{}",
        emitted.llvm_ir
    );
    assert_clang_compiles_ll(&tmp, "sym_off", &emitted.llvm_ir, X86_64, false);
}

#[test]
fn test_v2_3a3_06_inline_asm_elementtype_and_clang_obj() {
    let tmp = TempDir::new("3a3-06-asm");
    let mut b = SsaModuleBuilder::new("cas-mod", X86_64);
    let mut f = b.begin_function(
        "a_cas",
        Linkage::External,
        CallingConv::C,
        vec![
            ("p", SsaTypeTable::PTR),
            ("t", SsaTypeTable::I32),
            ("s", SsaTypeTable::I32),
        ],
        SsaTypeTable::I32,
        false,
    );
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let p = f.param_value(0);
    let t = f.param_value(1);
    let s = f.param_value(2);
    let out = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::InlineAsm(InlineAsmPayload {
            template: "lock ; cmpxchg $3, $1".to_owned(),
            constraints: "={ax},=*m,{ax},r,~{memory}".to_owned(),
            args: vec![p, t, s],
            arg_types: vec![SsaTypeTable::PTR, SsaTypeTable::I32, SsaTypeTable::I32],
            arg_elem_types: vec![Some(SsaTypeTable::I32), None, None],
            side_effects: true,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    f.terminate(entry, Term::Ret(Some(out)));
    b.finish_function(f);
    let verified = verify_ssa(b.finish()).expect("a_cas module verifies");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit a_cas LLVM IR");
    assert!(
        emitted.llvm_ir.contains("ptr elementtype(i32)"),
        "expected ptr elementtype(i32) in LLVM IR:\n{}",
        emitted.llvm_ir
    );
    assert!(
        emitted.llvm_ir.contains("={ax},=*m,{ax},r,~{memory}"),
        "expected x86_64 register constraints in LLVM IR:\n{}",
        emitted.llvm_ir
    );
    assert_clang_compiles_ll(&tmp, "a_cas", &emitted.llvm_ir, X86_64, false);
}

#[test]
fn test_v2_3a3_09_va_arg_aggregates_sysv64_native() {
    use utiny_ir::ssa::VaOp;

    let tmp = TempDir::new("3a3-09-va-agg");
    let mut b = SsaModuleBuilder::new("va-agg-mod", X86_64);
    let va_buf = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 24,
    });
    let semun_ty = b.intern_type(SsaType::Struct {
        name: Some("Semun".to_owned()),
        fields: vec![SsaTypeTable::I64],
        packed: false,
    });
    let pair_ty = b.intern_type(SsaType::Struct {
        name: Some("Pair16".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::I64],
        packed: false,
    });
    let big_ty = b.intern_type(SsaType::Struct {
        name: Some("Big24".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::I64, SsaTypeTable::I64],
        packed: false,
    });

    // Helper: read one semun (8B), one Pair16 (16B) in regs, one Pair16 (16B) overflowing gp_offset,
    // and one Big24 (24B) from overflow_arg_area.
    // Call signature: int64_t read_aggs(int64_t a, int64_t b, int64_t c, ...)
    // On entry: gp_offset = 24 (rdi=a, rsi=b, rdx=c).
    // 1. semun (8B) -> rcx (gp_offset 24 -> 32)
    // 2. pair_reg (16B) -> r8, r9 (gp_offset 32 -> 48, since 32 <= 32)
    // 3. pair_ovf (16B) -> overflow_arg_area (gp_offset 48 > 32, ovf += 16)
    // 4. big (24B) -> overflow_arg_area (ovf += 24)
    let mut f = b.begin_function(
        "read_aggs",
        Linkage::External,
        CallingConv::C,
        vec![
            ("a", SsaTypeTable::I64),
            ("b", SsaTypeTable::I64),
            ("c", SsaTypeTable::I64),
        ],
        SsaTypeTable::I64,
        true,
    );
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let ap = f.alloca(entry, va_buf, 8);
    f.va_ctl(entry, VaOp::Start, ap, None);

    let sem = f.va_arg(entry, ap, semun_ty);
    let sem_slot = f.alloca(entry, semun_ty, 8);
    f.emit(
        entry,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: sem_slot,
            val: sem,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let sem_f0_p = f.emit(
        entry,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Gep {
            base: sem_slot,
            base_ty: semun_ty,
            indices: vec![GepIndex::Field(0)],
        },
    );
    let sem_v = f.emit(
        entry,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::Load {
            ptr: sem_f0_p,
            ty: SsaTypeTable::I64,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );

    let load_field = |f: &mut utiny_ir::ssa::FuncBuilder, val, ty, idx| {
        let slot = f.alloca(entry, ty, 8);
        f.emit(
            entry,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::Store {
                ptr: slot,
                val,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let fp = f.emit(
            entry,
            SsaTypeTable::PTR,
            utiny_ir::ssa::Inst::Gep {
                base: slot,
                base_ty: ty,
                indices: vec![GepIndex::Field(idx)],
            },
        );
        f.emit(
            entry,
            SsaTypeTable::I64,
            utiny_ir::ssa::Inst::Load {
                ptr: fp,
                ty: SsaTypeTable::I64,
                align: 8,
                volatile: false,
                atomic: None,
            },
        )
    };

    let p_reg = f.va_arg(entry, ap, pair_ty);
    let pr0 = load_field(&mut f, p_reg, pair_ty, 0);
    let pr1 = load_field(&mut f, p_reg, pair_ty, 1);

    let p_ovf = f.va_arg(entry, ap, pair_ty);
    let po0 = load_field(&mut f, p_ovf, pair_ty, 0);
    let po1 = load_field(&mut f, p_ovf, pair_ty, 1);

    let big = f.va_arg(entry, ap, big_ty);
    let b0 = load_field(&mut f, big, big_ty, 0);
    let b1 = load_field(&mut f, big, big_ty, 1);
    let b2 = load_field(&mut f, big, big_ty, 2);
    f.va_ctl(entry, VaOp::End, ap, None);

    // Weighted checksum so any field mixup fails loudly.
    let add = |f: &mut utiny_ir::ssa::FuncBuilder, l, r| {
        f.emit(
            entry,
            SsaTypeTable::I64,
            utiny_ir::ssa::Inst::BinOp {
                op: BinOp::Add,
                lhs: l,
                rhs: r,
            },
        )
    };
    let s1 = add(&mut f, sem_v, pr0);
    let s2 = add(&mut f, s1, pr1);
    let s3 = add(&mut f, s2, po0);
    let s4 = add(&mut f, s3, po1);
    let s5 = add(&mut f, s4, b0);
    let s6 = add(&mut f, s5, b1);
    let s7 = add(&mut f, s6, b2);
    f.terminate(entry, Term::Ret(Some(s7)));
    b.finish_function(f);

    // Second function crossing gp_offset == 40 boundary (4 fixed args: gp_offset = 32,
    // then 8B semun -> gp_offset = 40, then 16B Pair16 MUST go to overflow_arg_area!).
    let mut f2 = b.begin_function(
        "read_boundary",
        Linkage::External,
        CallingConv::C,
        vec![
            ("a", SsaTypeTable::I64),
            ("b", SsaTypeTable::I64),
            ("c", SsaTypeTable::I64),
            ("d", SsaTypeTable::I64),
        ],
        SsaTypeTable::I64,
        true,
    );
    let e2 = f2.new_block("entry");
    f2.set_entry(e2);
    let ap2 = f2.alloca(e2, va_buf, 8);
    f2.va_ctl(e2, VaOp::Start, ap2, None);
    let s2_val = f2.va_arg(e2, ap2, semun_ty);
    let p2_val = f2.va_arg(e2, ap2, pair_ty);
    let b2_val = f2.va_arg(e2, ap2, big_ty);
    f2.va_ctl(e2, VaOp::End, ap2, None);
    let ld2 = |f2: &mut utiny_ir::ssa::FuncBuilder, val, ty, idx| {
        let slot = f2.alloca(e2, ty, 8);
        f2.emit(
            e2,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::Store {
                ptr: slot,
                val,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let fp = f2.emit(
            e2,
            SsaTypeTable::PTR,
            utiny_ir::ssa::Inst::Gep {
                base: slot,
                base_ty: ty,
                indices: vec![GepIndex::Field(idx)],
            },
        );
        f2.emit(
            e2,
            SsaTypeTable::I64,
            utiny_ir::ssa::Inst::Load {
                ptr: fp,
                ty: SsaTypeTable::I64,
                align: 8,
                volatile: false,
                atomic: None,
            },
        )
    };
    let x0 = ld2(&mut f2, s2_val, semun_ty, 0);
    let y0 = ld2(&mut f2, p2_val, pair_ty, 0);
    let y1 = ld2(&mut f2, p2_val, pair_ty, 1);
    let z0 = ld2(&mut f2, b2_val, big_ty, 0);
    let z1 = ld2(&mut f2, b2_val, big_ty, 1);
    let z2 = ld2(&mut f2, b2_val, big_ty, 2);
    let add2 = |f2: &mut utiny_ir::ssa::FuncBuilder, l, r| {
        f2.emit(
            e2,
            SsaTypeTable::I64,
            utiny_ir::ssa::Inst::BinOp {
                op: BinOp::Add,
                lhs: l,
                rhs: r,
            },
        )
    };
    let t1 = add2(&mut f2, x0, y0);
    let t2 = add2(&mut f2, t1, y1);
    let t3 = add2(&mut f2, t2, z0);
    let t4 = add2(&mut f2, t3, z1);
    let t5 = add2(&mut f2, t4, z2);
    f2.terminate(e2, Term::Ret(Some(t5)));
    b.finish_function(f2);

    let verified = verify_ssa(b.finish()).expect("va_arg agg module verifies");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit va_arg agg LLVM IR");
    assert!(
        !emitted.llvm_ir.lines().any(|l| {
            l.contains("va_arg ptr ")
                && (l.contains(", %") || l.contains(", {") || l.contains(", ["))
        }),
        "aggregate va_arg must never emit `va_arg ptr <agg>`:\n{}",
        emitted.llvm_ir
    );
    assert!(
        emitted.llvm_ir.contains("@__utiny_va_arg_x86_64_agg16"),
        "9..=16B aggregate va_arg must emit SysV64 helper:\n{}",
        emitted.llvm_ir
    );

    let tc = host_toolchain(X86_64);
    let obj = tmp.path("va_agg.o");
    tc.build_module(
        &LlvmSsaEmitter,
        &verified,
        EmitKind::Object,
        &obj,
        &EmitOpts::default(),
        &LinkOpts::default(),
    )
    .expect("compile va_agg.o");

    let driver_c = tmp.path("driver.c");
    fs::write(
        &driver_c,
        r#"
#include <stdint.h>
union semun { int val; void *buf; unsigned short *array; };
struct Pair16 { long a; long b; };
struct Big24 { long a; long b; long c; };
extern long read_aggs(long a, long b, long c, ...);
extern long read_boundary(long a, long b, long c, long d, ...);
int main(void) {
    union semun s = { .val = 100 };
    struct Pair16 p1 = { 200, 300 };
    struct Pair16 p2 = { 400, 500 };
    struct Big24 big = { 600, 700, 800 };
    long r1 = read_aggs(1, 2, 3, s, p1, p2, big);
    if (r1 != 3600) return 1;
    long r2 = read_boundary(1, 2, 3, 4, s, p2, big);
    if (r2 != 3100) return 2;
    return 0;
}
"#,
    )
    .unwrap();
    let exe = tmp.path("va_agg_exe");
    let status = Command::new("clang")
        .args([
            driver_c.to_str().unwrap(),
            obj.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .status()
        .expect("link va_agg_exe");
    assert!(status.success(), "clang link failed for va_agg_exe");
    assert_eq!(
        Command::new(&exe).status().expect("run va_agg_exe").code(),
        Some(0),
        "va_arg aggregate runtime values must match SysV64 ABI"
    );
}

#[test]
fn test_v2_3a3_15_native_two_tu_extern_weak_and_aliases() {
    let tmp = TempDir::new("3a3-15-aliases");
    // TU1: _DYNAMIC (ExternWeak), static target, weak alias overridden by TU2,
    // unoverridden weak alias, global alias, and sret struct-returning function alias.
    let mut b1 = SsaModuleBuilder::new("tu1_alias", X86_64);
    let pair24 = b1.intern_type(SsaType::Struct {
        name: Some("Pair24".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::I64, SsaTypeTable::I64],
        packed: false,
    });
    let dyn_g = b1.add_global(GlobalData {
        name: "_DYNAMIC".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::ExternWeak,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let static_g = b1.add_global(GlobalData {
        name: "static_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 31,
        },
        span: None,
    });
    let mut dummy_fn = b1.begin_function(
        "dummy_impl",
        Linkage::Internal,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let de = dummy_fn.new_block("entry");
    dummy_fn.set_entry(de);
    let dx = dummy_fn.param_value(0);
    let c10 = dummy_fn.emit(
        de,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 10,
        },
    );
    let sum = dummy_fn.emit(
        de,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: dx,
            rhs: c10,
        },
    );
    dummy_fn.terminate(de, Term::Ret(Some(sum)));
    let dummy_id = b1.finish_function(dummy_fn);

    let mut sret_fn = b1.begin_function(
        "make_pair24_impl",
        Linkage::Internal,
        CallingConv::C,
        vec![("v", SsaTypeTable::I64)],
        pair24,
        false,
    );
    let se = sret_fn.new_block("entry");
    sret_fn.set_entry(se);
    let sv = sret_fn.param_value(0);
    let sp = sret_fn.emit(
        se,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: pair24,
            align: 8,
            count: None,
        },
    );
    let f0 = sret_fn.emit(
        se,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Gep {
            base: sp,
            base_ty: pair24,
            indices: vec![GepIndex::Field(0)],
        },
    );
    sret_fn.emit(
        se,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: f0,
            val: sv,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let f1 = sret_fn.emit(
        se,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Gep {
            base: sp,
            base_ty: pair24,
            indices: vec![GepIndex::Field(1)],
        },
    );
    sret_fn.emit(
        se,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: f1,
            val: sv,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let f2 = sret_fn.emit(
        se,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Gep {
            base: sp,
            base_ty: pair24,
            indices: vec![GepIndex::Field(2)],
        },
    );
    sret_fn.emit(
        se,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: f2,
            val: sv,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let sval = sret_fn.emit(
        se,
        pair24,
        utiny_ir::ssa::Inst::Load {
            ptr: sp,
            ty: pair24,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    sret_fn.terminate(se, Term::Ret(Some(sval)));
    let sret_id = b1.finish_function(sret_fn);

    let unovr_decl = b1.declare_function(
        "unoverridden_fn",
        CallingConv::C,
        vec![SsaTypeTable::I32],
        SsaTypeTable::I32,
        false,
    );
    b1.add_alias(SymbolAlias {
        name: "unoverridden_fn".to_owned(),
        target: SymbolRef::Func(dummy_id),
        linkage: Linkage::Weak,
        span: None,
    });
    b1.add_alias(SymbolAlias {
        name: "overridden_fn".to_owned(),
        target: SymbolRef::Func(dummy_id),
        linkage: Linkage::Weak,
        span: None,
    });
    b1.add_alias(SymbolAlias {
        name: "alias_g".to_owned(),
        target: SymbolRef::Global(static_g),
        linkage: Linkage::Weak,
        span: None,
    });
    b1.add_alias(SymbolAlias {
        name: "make_pair24_alias".to_owned(),
        target: SymbolRef::Func(sret_id),
        linkage: Linkage::Weak,
        span: None,
    });

    let mut caller = b1.begin_function(
        "tu1_check",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let ce = caller.new_block("entry");
    caller.set_entry(ce);
    let dyn_addr = caller.emit(
        ce,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: SymbolRef::Global(dyn_g),
        },
    );
    let null_p = caller.emit(ce, SsaTypeTable::PTR, utiny_ir::ssa::Inst::ConstNull);
    let is_null = caller.emit(
        ce,
        SsaTypeTable::I1,
        utiny_ir::ssa::Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: dyn_addr,
            rhs: null_p,
        },
    );
    let c5 = caller.emit(
        ce,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 5,
        },
    );
    let unovr_res = caller.emit(
        ce,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: unovr_decl,
            args: vec![c5],
        },
    );
    let is_null_i32 = caller.emit(
        ce,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ZExt {
            val: is_null,
            to: SsaTypeTable::I32,
        },
    );
    let combined = caller.emit(
        ce,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: is_null_i32,
            rhs: unovr_res,
        },
    );
    caller.terminate(ce, Term::Ret(Some(combined)));
    b1.finish_function(caller);
    let m1 = verify_ssa(b1.finish()).expect("verify tu1_alias");

    // TU2: strong override for `overridden_fn`.
    let mut b2 = SsaModuleBuilder::new("tu2_strong", X86_64);
    let mut ovr = b2.begin_function(
        "overridden_fn",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let oe = ovr.new_block("entry");
    ovr.set_entry(oe);
    let ox = ovr.param_value(0);
    let c100 = ovr.emit(
        oe,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 100,
        },
    );
    let osum = ovr.emit(
        oe,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: ox,
            rhs: c100,
        },
    );
    ovr.terminate(oe, Term::Ret(Some(osum)));
    b2.finish_function(ovr);
    let m2 = verify_ssa(b2.finish()).expect("verify tu2_strong");

    let emitter = LlvmSsaEmitter;
    let opts = EmitOpts {
        target_triple: Some(X86_64.to_owned()),
        ..Default::default()
    };
    let ir1 = emitter.emit(&m1, &opts).expect("emit tu1").llvm_ir;
    let ir2 = emitter.emit(&m2, &opts).expect("emit tu2").llvm_ir;
    assert!(ir1.contains("extern_weak"), "{ir1}");
    assert!(
        ir1.contains("@unoverridden_fn = weak alias i32 (i32), ptr @dummy_impl"),
        "{ir1}"
    );
    assert!(
        ir1.contains("@make_pair24_alias = weak alias void (ptr, i64), ptr @make_pair24_impl"),
        "{ir1}"
    );
    assert!(!ir1.contains("declare i32 @unoverridden_fn"), "{ir1}");

    let ll1 = tmp.path("tu1.ll");
    let ll2 = tmp.path("tu2.ll");
    let main_c = tmp.path("main.c");
    fs::write(&ll1, &ir1).unwrap();
    fs::write(&ll2, &ir2).unwrap();
    fs::write(
        &main_c,
        r#"
struct Pair24 { long a, b, c; };
extern int tu1_check(void);
extern int overridden_fn(int x);
extern int unoverridden_fn(int x);
extern int alias_g;
extern struct Pair24 make_pair24_alias(long v);
int main(void) {
    if (tu1_check() != 16) return 1;
    if (overridden_fn(7) != 107) return 2;
    if (unoverridden_fn(7) != 17) return 3;
    if (alias_g != 31) return 4;
    struct Pair24 p = make_pair24_alias(42);
    if (p.a != 42 || p.b != 42 || p.c != 42) return 5;
    return 0;
}
"#,
    )
    .unwrap();
    let exe = tmp.path("alias_exe");
    let status = Command::new("clang")
        .args([
            "-static",
            "-Wno-override-module",
            ll1.to_str().unwrap(),
            ll2.to_str().unwrap(),
            main_c.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .status()
        .expect("clang link alias_exe");
    assert!(status.success(), "clang link failed for alias_exe");
    assert_eq!(
        Command::new(&exe).status().expect("run alias_exe").code(),
        Some(0),
        "ExternWeak + SymbolAlias runtime check failed"
    );
}

#[test]
fn test_v2_3a3_20_f80_llvm_emission_sysv64_abi_and_native_exec() {
    use utiny_ir::ssa::{FloatKind, Inst, VaOp};

    let tmp = TempDir::new("f80_abi");
    let mut b = SsaModuleBuilder::new("f80_abi_mod", X86_64);
    let f80_ty = b.intern_type(SsaType::Float(FloatKind::F80));
    let ld_struct = b.intern_type(SsaType::Struct {
        name: Some("ld_box".to_owned()),
        fields: vec![f80_ty],
        packed: false,
    });
    let ld_union = b.intern_type(SsaType::Struct {
        name: Some("ld_union_box".to_owned()),
        fields: vec![f80_ty, SsaTypeTable::I64],
        packed: false,
    });
    let va_list_arr = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 24,
    });

    let one_bits: u128 = 0x3FFF_8000_0000_0000_0000;
    let pi_bits: u128 = 0x4000_C90F_DAA2_2168_C235;
    b.add_global(GlobalData {
        name: "g_ld_one".to_owned(),
        ty: f80_ty,
        linkage: Linkage::External,
        is_const: true,
        align: 16,
        section: None,
        init: GlobalInit::Float {
            ty: f80_ty,
            bits: one_bits,
        },
        span: None,
    });

    // Helper: pass 10 scalars including x86_fp80 before the 8th double so we verify
    // x86_fp80 does NOT consume an %xmm register slot!
    let mut ext_params = vec![("ld0", f80_ty)];
    for i in 0..8 {
        ext_params.push((
            match i {
                0 => "d0",
                1 => "d1",
                2 => "d2",
                3 => "d3",
                4 => "d4",
                5 => "d5",
                6 => "d6",
                _ => "d7",
            },
            SsaTypeTable::F64,
        ));
    }
    let ext_take = b.declare_function(
        "c_check_xmm_slots",
        CallingConv::C,
        vec![
            f80_ty,
            SsaTypeTable::F64,
            SsaTypeTable::F64,
            SsaTypeTable::F64,
            SsaTypeTable::F64,
            SsaTypeTable::F64,
            SsaTypeTable::F64,
            SsaTypeTable::F64,
            SsaTypeTable::F64,
        ],
        SsaTypeTable::F64,
        false,
    );
    let mut caller = b.begin_function(
        "utiny_forward_xmm",
        Linkage::External,
        CallingConv::C,
        ext_params,
        SsaTypeTable::F64,
        false,
    );
    let ce = caller.new_block("entry");
    caller.set_entry(ce);
    let args: Vec<_> = (0..9).map(|i| caller.param_value(i)).collect();
    let r = caller.emit(
        ce,
        SsaTypeTable::F64,
        Inst::Call {
            callee: ext_take,
            args,
        },
    );
    caller.terminate(ce, Term::Ret(Some(r)));
    b.finish_function(caller);

    // Function taking struct{x86_fp80} (must be byval) and returning x86_fp80.
    let mut fs = b.begin_function(
        "utiny_unbox_struct",
        Linkage::External,
        CallingConv::C,
        vec![("s", ld_struct)],
        f80_ty,
        false,
    );
    let fse = fs.new_block("entry");
    fs.set_entry(fse);
    let sv = fs.param_value(0);
    let sf = fs.emit(
        fse,
        f80_ty,
        Inst::ExtractValue {
            agg: sv,
            agg_ty: ld_struct,
            indices: vec![0],
        },
    );
    fs.terminate(fse, Term::Ret(Some(sf)));
    b.finish_function(fs);

    // Function taking union-shaped aggregate containing x86_fp80 (must be byval).
    let mut fu = b.begin_function(
        "utiny_unbox_union",
        Linkage::External,
        CallingConv::C,
        vec![("u", ld_union)],
        f80_ty,
        false,
    );
    let fue = fu.new_block("entry");
    fu.set_entry(fue);
    let uv = fu.param_value(0);
    let uf = fu.emit(
        fue,
        f80_ty,
        Inst::ExtractValue {
            agg: uv,
            agg_ty: ld_union,
            indices: vec![0],
        },
    );
    fu.terminate(fue, Term::Ret(Some(uf)));
    b.finish_function(fu);

    // Variadic function reading double then x86_fp80 then double via va_arg.
    let mut fv = b.begin_function(
        "utiny_va_mix",
        Linkage::External,
        CallingConv::C,
        vec![("n", SsaTypeTable::I32)],
        f80_ty,
        true,
    );
    let fve = fv.new_block("entry");
    fv.set_entry(fve);
    let ap = fv.emit(
        fve,
        SsaTypeTable::PTR,
        Inst::Alloca {
            ty: va_list_arr,
            align: 16,
            count: None,
        },
    );
    fv.emit(
        fve,
        SsaTypeTable::VOID,
        Inst::VaCtl {
            op: VaOp::Start,
            ap,
            src: None,
        },
    );
    let d1 = fv.emit(
        fve,
        SsaTypeTable::F64,
        Inst::VaArg {
            ap,
            ty: SsaTypeTable::F64,
        },
    );
    let ld = fv.emit(fve, f80_ty, Inst::VaArg { ap, ty: f80_ty });
    let d2 = fv.emit(
        fve,
        SsaTypeTable::F64,
        Inst::VaArg {
            ap,
            ty: SsaTypeTable::F64,
        },
    );
    fv.emit(
        fve,
        SsaTypeTable::VOID,
        Inst::VaCtl {
            op: VaOp::End,
            ap,
            src: None,
        },
    );
    let d1_80 = fv.emit(
        fve,
        f80_ty,
        Inst::FpCast {
            op: utiny_ir::ssa::FpCastOp::FpExt,
            val: d1,
            to: f80_ty,
        },
    );
    let d2_80 = fv.emit(
        fve,
        f80_ty,
        Inst::FpCast {
            op: utiny_ir::ssa::FpCastOp::FpExt,
            val: d2,
            to: f80_ty,
        },
    );
    let s1 = fv.emit(
        fve,
        f80_ty,
        Inst::BinOp {
            op: BinOp::FAdd,
            lhs: ld,
            rhs: d1_80,
        },
    );
    let s2 = fv.emit(
        fve,
        f80_ty,
        Inst::BinOp {
            op: BinOp::FAdd,
            lhs: s1,
            rhs: d2_80,
        },
    );
    fv.terminate(fve, Term::Ret(Some(s2)));
    b.finish_function(fv);

    // Function returning pi constant and inspecting exponent via union ldshape memory store/load.
    let mut fpi = b.begin_function(
        "utiny_pi_ld",
        Linkage::External,
        CallingConv::C,
        vec![],
        f80_ty,
        false,
    );
    let fpie = fpi.new_block("entry");
    fpi.set_entry(fpie);
    let piv = fpi.emit(
        fpie,
        f80_ty,
        Inst::ConstFloat {
            ty: f80_ty,
            bits: pi_bits,
        },
    );
    fpi.terminate(fpie, Term::Ret(Some(piv)));
    b.finish_function(fpi);

    let verified = verify_ssa(b.finish()).expect("verify f80_abi_mod");
    let opts = EmitOpts {
        target_triple: Some(X86_64.to_owned()),
        ..Default::default()
    };
    let ir = LlvmSsaEmitter
        .emit(&verified, &opts)
        .expect("emit f80")
        .llvm_ir;
    assert!(ir.contains("x86_fp80"), "expected x86_fp80 in IR:\n{ir}");
    assert!(
        ir.contains("0xK3FFF8000000000000000"),
        "expected global 1.0L hex constant:\n{ir}"
    );
    assert!(
        ir.contains("0xK4000C90FDAA22168C235"),
        "expected pi 80-bit hex constant:\n{ir}"
    );
    assert!(
        ir.contains("byval(%ld_box) align 16"),
        "expected struct{{x86_fp80}} byval:\n{ir}"
    );
    assert!(
        ir.contains("byval(%ld_union_box) align 16"),
        "expected union containing x86_fp80 byval:\n{ir}"
    );
    assert!(
        ir.contains("load x86_fp80, ptr") && ir.contains("align 16"),
        "expected 16-byte aligned va_arg x86_fp80 load:\n{ir}"
    );

    let ll_path = tmp.path("f80_abi.ll");
    let main_c = tmp.path("main.c");
    fs::write(&ll_path, &ir).unwrap();
    fs::write(
        &main_c,
        r#"
#include <stdint.h>
union ldshape { long double f; struct { uint64_t m; uint16_t se; } i; };
struct ld_box { long double f; };
extern const long double g_ld_one;
extern double utiny_forward_xmm(long double ld0, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7);
extern long double utiny_unbox_struct(struct ld_box s);
extern long double utiny_va_mix(int n, ...);
extern long double utiny_pi_ld(void);

double c_check_xmm_slots(long double ld0, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7) {
    return (double)ld0 + d0 + d1 + d2 + d3 + d4 + d5 + d6 + d7;
}

int main(void) {
    union ldshape u1 = { g_ld_one };
    if (u1.i.se != 0x3fff) return 1;
    union ldshape up = { 3.14L };
    if (up.i.se != 0x4000) return 2;
    union ldshape upi = { utiny_pi_ld() };
    if (upi.i.se != 0x4000 || upi.i.m != 0xc90fdaa22168c235ULL) return 3;
    double s = utiny_forward_xmm(100.0L, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0);
    if (s != 136.0) return 4;
    struct ld_box bx = { 42.5L };
    if (utiny_unbox_struct(bx) != 42.5L) return 5;
    long double vm = utiny_va_mix(3, 1.5, 0x1.0000000000000002p0L, 2.5);
    if (vm != (4.0L + 0x1.0000000000000002p0L)) return 6;
    return 0;
}
"#,
    )
    .unwrap();
    let exe = tmp.path("f80_abi_exe");
    let status = Command::new("clang")
        .args([
            "-static",
            "-Wno-override-module",
            ll_path.to_str().unwrap(),
            main_c.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .status()
        .expect("clang link f80_abi_exe");
    assert!(status.success(), "clang link failed for f80_abi_exe");
    assert_eq!(
        Command::new(&exe).status().expect("run f80_abi_exe").code(),
        Some(0),
        "f80 ABI runtime test failed"
    );
}

#[test]
fn test_v2_3a3_23_sysv64_va_arg_abi_and_non_sysv() {
    let tmp = TempDir::new("3a3-23-vaarg");
    let mut b = SsaModuleBuilder::new("vaarg_abi_mod", X86_64);
    let f64_ty = SsaTypeTable::F64;
    let f80_ty = b.intern_type(SsaType::Float(utiny_ir::ssa::types::FloatKind::F80));
    let i32_ty = SsaTypeTable::I32;
    let i64_ty = SsaTypeTable::I64;
    let i128_ty = b.intern_type(SsaType::Int { bits: 128 });
    let ptr_ty = SsaTypeTable::PTR;

    let s_ld = b.intern_type(SsaType::Struct {
        name: Some("s_ld".to_owned()),
        fields: vec![f80_ty],
        packed: false,
    });
    let s_d1 = b.intern_type(SsaType::Struct {
        name: Some("s_d1".to_owned()),
        fields: vec![f64_ty],
        packed: false,
    });
    let s_d2 = b.intern_type(SsaType::Struct {
        name: Some("s_d2".to_owned()),
        fields: vec![f64_ty, f64_ty],
        packed: false,
    });
    let s_id = b.intern_type(SsaType::Struct {
        name: Some("s_id".to_owned()),
        fields: vec![i32_ty, f64_ty],
        packed: false,
    });
    let s_di = b.intern_type(SsaType::Struct {
        name: Some("s_di".to_owned()),
        fields: vec![f64_ty, i32_ty],
        packed: false,
    });
    let va_list_arr = b.intern_type(SsaType::Array {
        elem: i64_ty,
        len: 3,
    });

    // Helper closure to build a variadic function taking `n` fixed i64s then reading `agg_ty`.
    let add_va_fn = |b: &mut SsaModuleBuilder,
                     name: &str,
                     n_fixed: usize,
                     arg_ty: utiny_ir::ssa::TypeId,
                     out_ty: utiny_ir::ssa::TypeId,
                     extract: Option<u32>| {
        let params: Vec<(&str, utiny_ir::ssa::TypeId)> =
            (0..n_fixed).map(|_| ("p", i64_ty)).collect();
        let mut f = b.begin_function(
            name,
            Linkage::External,
            CallingConv::C,
            params,
            out_ty,
            true,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let ap = f.emit(
            e,
            ptr_ty,
            utiny_ir::ssa::Inst::Alloca {
                ty: va_list_arr,
                count: None,
                align: 8,
            },
        );
        let _ = f.emit(
            e,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::VaCtl {
                op: utiny_ir::ssa::inst::VaOp::Start,
                ap,
                src: None,
            },
        );
        let v = f.emit(e, arg_ty, utiny_ir::ssa::Inst::VaArg { ap, ty: arg_ty });
        let ret = if let Some(idx) = extract {
            f.emit(
                e,
                out_ty,
                utiny_ir::ssa::Inst::ExtractValue {
                    agg: v,
                    agg_ty: arg_ty,
                    indices: vec![idx],
                },
            )
        } else {
            v
        };
        let _ = f.emit(
            e,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::VaCtl {
                op: utiny_ir::ssa::inst::VaOp::End,
                ap,
                src: None,
            },
        );
        f.terminate(e, Term::Ret(Some(ret)));
        b.finish_function(f);
    };

    add_va_fn(&mut b, "va_s_ld", 1, s_ld, f80_ty, Some(0));
    add_va_fn(&mut b, "va_s_d1", 1, s_d1, f64_ty, Some(0));
    add_va_fn(&mut b, "va_s_d2", 1, s_d2, f64_ty, Some(1));
    add_va_fn(&mut b, "va_s_id", 1, s_id, f64_ty, Some(1));
    add_va_fn(&mut b, "va_s_di", 1, s_di, f64_ty, Some(0));
    add_va_fn(&mut b, "va_i128_odd", 7, i128_ty, i128_ty, None);

    // Also test trailing i64 after __int128 on stack with odd prior stack args (6 GP regs + 1 stack i64).
    {
        let mut f = b.begin_function(
            "va_i128_then_i64",
            Linkage::External,
            CallingConv::C,
            vec![
                ("a0", i64_ty),
                ("a1", i64_ty),
                ("a2", i64_ty),
                ("a3", i64_ty),
                ("a4", i64_ty),
                ("a5", i64_ty),
                ("a6", i64_ty),
                ("out_lo", ptr_ty),
                ("out_hi", ptr_ty),
            ],
            i64_ty,
            true,
        );
        let e = f.new_block("entry");
        f.set_entry(e);
        let ap = f.emit(
            e,
            ptr_ty,
            utiny_ir::ssa::Inst::Alloca {
                ty: va_list_arr,
                count: None,
                align: 8,
            },
        );
        let _ = f.emit(
            e,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::VaCtl {
                op: utiny_ir::ssa::inst::VaOp::Start,
                ap,
                src: None,
            },
        );
        let big = f.emit(e, i128_ty, utiny_ir::ssa::Inst::VaArg { ap, ty: i128_ty });
        let lo = f.emit(
            e,
            i64_ty,
            utiny_ir::ssa::Inst::Trunc {
                val: big,
                to: i64_ty,
            },
        );
        let sh = f.emit(
            e,
            i128_ty,
            utiny_ir::ssa::Inst::ConstInt {
                ty: i128_ty,
                value: 64,
            },
        );
        let hi128 = f.emit(
            e,
            i128_ty,
            utiny_ir::ssa::Inst::BinOp {
                op: BinOp::LShr,
                lhs: big,
                rhs: sh,
            },
        );
        let hi = f.emit(
            e,
            i64_ty,
            utiny_ir::ssa::Inst::Trunc {
                val: hi128,
                to: i64_ty,
            },
        );
        let out_lo = f.param_value(7);
        let out_hi = f.param_value(8);
        let _ = f.emit(
            e,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::Store {
                ptr: out_lo,
                val: lo,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let _ = f.emit(
            e,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::Store {
                ptr: out_hi,
                val: hi,
                align: 8,
                volatile: false,
                atomic: None,
            },
        );
        let copy_len = f.emit(
            e,
            i64_ty,
            utiny_ir::ssa::Inst::ConstInt {
                ty: i64_ty,
                value: 0,
            },
        );
        let _ = f.emit(
            e,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::Memcpy {
                dst: out_lo,
                src: out_hi,
                len: copy_len,
                volatile: false,
                allow_overlap: false,
            },
        );
        let tail = f.emit(e, i64_ty, utiny_ir::ssa::Inst::VaArg { ap, ty: i64_ty });
        let _ = f.emit(
            e,
            SsaTypeTable::VOID,
            utiny_ir::ssa::Inst::VaCtl {
                op: utiny_ir::ssa::inst::VaOp::End,
                ap,
                src: None,
            },
        );
        f.terminate(e, Term::Ret(Some(tail)));
        b.finish_function(f);
    }

    let verified = verify_ssa(b.finish()).expect("verify vaarg_abi_mod");
    let ir = LlvmSsaEmitter
        .emit(
            &verified,
            &EmitOpts {
                target_triple: Some(X86_64.to_owned()),
                ..Default::default()
            },
        )
        .expect("emit x86_64 vaarg")
        .llvm_ir;

    assert_eq!(
        ir.matches("declare void @llvm.memcpy.p0.p0.i64").count(),
        1,
        "must emit exactly one canonical llvm.memcpy.p0.p0.i64 declaration:\n{ir}"
    );
    assert!(
        ir.contains("@__utiny_va_arg_x86_64_fp16"),
        "expected SSE+SSE helper in IR:\n{ir}"
    );
    assert!(
        ir.contains("@__utiny_va_arg_x86_64_gp_fp"),
        "expected INT+SSE helper in IR:\n{ir}"
    );
    assert!(
        ir.contains("@__utiny_va_arg_x86_64_fp_gp"),
        "expected SSE+INT helper in IR:\n{ir}"
    );
    assert!(
        ir.contains("alloca i128, align 16"),
        "expected 16B-aligned i128 va_arg alloca:\n{ir}"
    );

    // Confirm struct { long double } reads overflow_arg_area (not agg16 / gp_offset).
    let va_s_ld_ir = ir
        .split("define ")
        .find(|seg| seg.contains("@va_s_ld("))
        .expect("va_s_ld def");
    assert!(
        !va_s_ld_ir.contains("__utiny_va_arg_x86_64_agg16")
            && !va_s_ld_ir.contains("__utiny_va_arg_x86_64_gp")
            && !va_s_ld_ir.contains("__utiny_va_arg_x86_64_fp"),
        "struct {{ long double }} must read overflow_arg_area directly:\n{va_s_ld_ir}"
    );

    // Confirm non-SysV target (wasm32) does NOT emit SysV64 +8 va_list offsets or x86_64 helpers.
    let mut bw = SsaModuleBuilder::new("vaarg_wasm", WASM32);
    let wf64 = SsaTypeTable::F64;
    let wi32 = SsaTypeTable::I32;
    let wi128 = bw.intern_type(SsaType::Int { bits: 128 });
    let ws_d2 = bw.intern_type(SsaType::Struct {
        name: Some("ws_d2".to_owned()),
        fields: vec![wf64, wf64],
        packed: false,
    });
    let ws_id = bw.intern_type(SsaType::Struct {
        name: Some("ws_id".to_owned()),
        fields: vec![wi32, wf64],
        packed: false,
    });
    let mut wf = bw.begin_function(
        "w_va",
        Linkage::External,
        CallingConv::C,
        vec![("n", wi32)],
        wi32,
        true,
    );
    let we = wf.new_block("entry");
    wf.set_entry(we);
    let wap = wf.emit(
        we,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: SsaTypeTable::PTR,
            count: None,
            align: 4,
        },
    );
    let _ = wf.emit(
        we,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::VaCtl {
            op: utiny_ir::ssa::inst::VaOp::Start,
            ap: wap,
            src: None,
        },
    );
    let _ = wf.emit(we, ws_d2, utiny_ir::ssa::Inst::VaArg { ap: wap, ty: ws_d2 });
    let _ = wf.emit(we, ws_id, utiny_ir::ssa::Inst::VaArg { ap: wap, ty: ws_id });
    let _ = wf.emit(we, wi128, utiny_ir::ssa::Inst::VaArg { ap: wap, ty: wi128 });
    let _ = wf.emit(
        we,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::VaCtl {
            op: utiny_ir::ssa::inst::VaOp::End,
            ap: wap,
            src: None,
        },
    );
    let wz = wf.emit(
        we,
        wi32,
        utiny_ir::ssa::Inst::ConstInt { ty: wi32, value: 0 },
    );
    wf.terminate(we, Term::Ret(Some(wz)));
    bw.finish_function(wf);
    let w_verified = verify_ssa(bw.finish()).expect("verify vaarg_wasm");
    let w_ir = LlvmSsaEmitter
        .emit(
            &w_verified,
            &EmitOpts {
                target_triple: Some(WASM32.to_owned()),
                ..Default::default()
            },
        )
        .expect("emit wasm32 vaarg")
        .llvm_ir;
    assert!(
        !w_ir.contains("__utiny_va_arg_x86_64") && !w_ir.contains("getelementptr i8, ptr"),
        "wasm32 must NOT emit SysV64 va_list offsets or helpers:\n{w_ir}"
    );

    // Native runtime execution cross-checking against clang caller!
    let ll_path = tmp.path("vaarg.ll");
    let main_c = tmp.path("main.c");
    fs::write(&ll_path, &ir).unwrap();
    fs::write(
        &main_c,
        r#"
#include <stdint.h>
struct s_ld { long double x; };
struct s_d1 { double a; };
struct s_d2 { double a, b; };
struct s_id { int a; double b; };
struct s_di { double a; int b; };
extern long double va_s_ld(long p, ...);
extern double va_s_d1(long p, ...);
extern double va_s_d2(long p, ...);
extern double va_s_id(long p, ...);
extern double va_s_di(long p, ...);
extern long va_i128_then_i64(long a0, long a1, long a2, long a3, long a4, long a5, long a6, long *out_lo, long *out_hi, ...);

int main(void) {
    struct s_ld sld = { 1.0L + 1.0e-18L };
    if (va_s_ld(11L, sld) != sld.x) return 1;
    struct s_d1 sd1 = { 3.25 };
    if (va_s_d1(1L, sd1) != 3.25) return 2;
    struct s_d2 sd2 = { 1.5, 2.75 };
    if (va_s_d2(1L, sd2) != 2.75) return 3;
    struct s_id sid = { 42, 6.5 };
    if (va_s_id(1L, sid) != 6.5) return 4;
    struct s_di sdi = { 9.25, 77 };
    if (va_s_di(1L, sdi) != 9.25) return 5;
    long lo = 0, hi = 0;
    unsigned __int128 big = ((unsigned __int128)0x0123456789abcdefULL << 64) | 0xfedcba9876543210ULL;
    // 6 GP regs (a0..a5), 3 stack args (a6, out_lo, out_hi) -> odd count! Next arg (__int128) must align to 16B.
    long tail = va_i128_then_i64(1, 2, 3, 4, 5, 6, 7, &lo, &hi, big, 98765L);
    if ((uint64_t)lo != 0xfedcba9876543210ULL) return 6;
    if ((uint64_t)hi != 0x0123456789abcdefULL) return 7;
    if (tail != 98765L) return 8;
    return 0;
}
"#,
    )
    .unwrap();
    let exe = tmp.path("vaarg_exe");
    let status = Command::new("clang")
        .args([
            "-static",
            "-Wno-override-module",
            ll_path.to_str().unwrap(),
            main_c.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .status()
        .expect("clang link vaarg_exe");
    assert!(status.success(), "clang link failed for vaarg_exe");
    assert_eq!(
        Command::new(&exe).status().expect("run vaarg_exe").code(),
        Some(0),
        "SysV64 va_arg runtime test failed"
    );
}

#[test]
fn test_v2_3a4_04_inline_asm_imm_const_exprs_and_clang_obj() {
    let tmp = TempDir::new("asm_imm_3a4_04");
    let mut b = SsaModuleBuilder::new("asm_imm", X86_64);
    let sym_a = b.declare_function("sym_a", CallingConv::C, vec![], SsaTypeTable::I32, false);
    let arr_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I32,
        len: 4,
    });
    let arr_g = b.add_global(GlobalData {
        name: "arr".to_owned(),
        ty: arr_ty,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: utiny_ir::ssa::module::GlobalInit::ZeroInit,
        span: None,
    });
    let str_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 6,
    });
    let str_g = b.add_global(GlobalData {
        name: ".str.file".to_owned(),
        ty: str_ty,
        linkage: Linkage::Internal,
        is_const: true,
        align: 1,
        section: None,
        init: utiny_ir::ssa::module::GlobalInit::Bytes(b"imm.c\0".to_vec()),
        span: None,
    });

    let mut f = b.begin_function(
        "imm_ops",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::PTR,
        false,
    );
    let e = f.new_block("entry");
    f.set_entry(e);
    let fn_addr = f.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: utiny_ir::ssa::SymbolRef::Func(sym_a),
        },
    );
    let str_addr = f.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: utiny_ir::ssa::SymbolRef::Global(str_g),
        },
    );
    let arr_base = f.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: utiny_ir::ssa::SymbolRef::Global(arr_g),
        },
    );
    let idx2 = f.emit(
        e,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 2,
        },
    );
    let elem2 = f.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Gep {
            base: arr_base,
            base_ty: SsaTypeTable::I32,
            indices: vec![utiny_ir::ssa::GepIndex::Elem(idx2)],
        },
    );
    let c42 = f.emit(
        e,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 42,
        },
    );
    let c16_i32 = f.emit(
        e,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 16,
        },
    );
    let c16_i64 = f.emit(
        e,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ZExt {
            val: c16_i32,
            to: SsaTypeTable::I64,
        },
    );
    let p1 = f.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::InlineAsm(InlineAsmPayload {
            template: "leaq ${1:c}(%rip), $0".to_owned(),
            constraints: "=r,i".to_owned(),
            args: vec![fn_addr],
            arg_types: vec![SsaTypeTable::PTR],
            arg_elem_types: vec![None],
            side_effects: false,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    let _p2 = f.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::InlineAsm(InlineAsmPayload {
            template: "leaq ${1:c}(%rip), $0".to_owned(),
            constraints: "=r,i".to_owned(),
            args: vec![str_addr],
            arg_types: vec![SsaTypeTable::PTR],
            arg_elem_types: vec![None],
            side_effects: false,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    let _p3 = f.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::InlineAsm(InlineAsmPayload {
            template: "leaq ${1:c}(%rip), $0".to_owned(),
            constraints: "=r,i".to_owned(),
            args: vec![elem2],
            arg_types: vec![SsaTypeTable::PTR],
            arg_elem_types: vec![None],
            side_effects: false,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    let _v1 = f.emit(
        e,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::InlineAsm(InlineAsmPayload {
            template: "movq $1, $0".to_owned(),
            constraints: "=r,i".to_owned(),
            args: vec![c42],
            arg_types: vec![SsaTypeTable::I64],
            arg_elem_types: vec![None],
            side_effects: false,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    let _v2 = f.emit(
        e,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::InlineAsm(InlineAsmPayload {
            template: "movq $1, $0".to_owned(),
            constraints: "=r,i".to_owned(),
            args: vec![c16_i64],
            arg_types: vec![SsaTypeTable::I64],
            arg_elem_types: vec![None],
            side_effects: false,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    f.terminate(e, Term::Ret(Some(p1)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("verify asm_imm");
    let emitted = LlvmSsaEmitter
        .emit(
            &verified,
            &EmitOpts {
                codegen_flags: vec!["-fno-PIE".to_owned()],
                ..EmitOpts::default()
            },
        )
        .expect("emit asm_imm");
    let ll = &emitted.llvm_ir;
    assert!(
        ll.contains("\"=r,i\"(ptr @sym_a)"),
        "expected ptr @sym_a:\n{ll}"
    );
    assert!(
        ll.contains("\"=r,i\"(ptr @.str.file)"),
        "expected ptr @.str.file:\n{ll}"
    );
    assert!(
        ll.contains("\"=r,i\"(ptr getelementptr (i32, ptr @arr, i64 2))"),
        "expected constant getelementptr:\n{ll}"
    );
    assert!(ll.contains("\"=r,i\"(i64 42)"), "expected i64 42:\n{ll}");
    assert!(ll.contains("\"=r,i\"(i64 16)"), "expected i64 16:\n{ll}");
    assert_clang_compiles_ll(&tmp, "asm_imm", ll, "x86_64-unknown-linux-gnu", false);
}

#[test]
fn test_v2_3a4_06_kernel_codegen_flags_forward_and_objdump() {
    let tmp = TempDir::new("kflags_3a4_06");
    let mut b = SsaModuleBuilder::new("kflags", X86_64);
    let ext_g = b.add_global(GlobalData {
        name: "ext_g".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 8,
        section: None,
        init: utiny_ir::ssa::module::GlobalInit::Extern,
        span: None,
    });
    let mut f = b.begin_function(
        "kaddr",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I64,
        false,
    );
    let e = f.new_block("entry");
    f.set_entry(e);
    let g_ptr = f.emit(
        e,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: utiny_ir::ssa::SymbolRef::Global(ext_g),
        },
    );
    let g_int = f.emit(
        e,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::PtrToInt {
            val: g_ptr,
            to: SsaTypeTable::I64,
        },
    );
    f.terminate(e, Term::Ret(Some(g_int)));
    b.finish_function(f);

    let mut rz = b.begin_function(
        "no_rz",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I64)],
        SsaTypeTable::I64,
        false,
    );
    let re = rz.new_block("entry");
    rz.set_entry(re);
    let rx = rz.param_value(0);
    let slot = rz.emit(
        re,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: SsaTypeTable::I64,
            align: 8,
            count: None,
        },
    );
    rz.emit(
        re,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Store {
            ptr: slot,
            val: rx,
            align: 8,
            volatile: true,
            atomic: None,
        },
    );
    let lv = rz.emit(
        re,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::Load {
            ptr: slot,
            ty: SsaTypeTable::I64,
            align: 8,
            volatile: true,
            atomic: None,
        },
    );
    rz.set_section(".init.text");
    rz.terminate(re, Term::Ret(Some(lv)));
    b.finish_function(rz);

    let kflags = vec![
        "-mcmodel=kernel".to_owned(),
        "-mno-red-zone".to_owned(),
        "-mno-sse".to_owned(),
        "-mno-mmx".to_owned(),
        "-mno-sse2".to_owned(),
        "-mno-80387".to_owned(),
        "-fno-PIE".to_owned(),
    ];
    let verified = verify_ssa(b.finish()).expect("verify kflags");
    let emitted = LlvmSsaEmitter
        .emit(
            &verified,
            &EmitOpts {
                pic: false,
                codegen_flags: kflags.clone(),
                ..EmitOpts::default()
            },
        )
        .expect("emit kflags IR");
    let tc = HostToolchain::discover(
        ToolchainConfig {
            target_triple: Some("x86_64-unknown-linux-gnu".to_owned()),
            ..ToolchainConfig::default()
        },
        std::sync::Arc::new(ProcessToolchainPort),
    )
    .expect("discover clang");
    let obj_bytes = tc
        .compile_ir_to_object(
            &emitted.llvm_ir,
            &CompileObjectOpts {
                opt_level: 2,
                pic: true, // must be suppressed by -fno-PIE
                codegen_flags: kflags,
                ..CompileObjectOpts::default()
            },
        )
        .expect("compile kernel obj");
    let obj_path = tmp.path("kflags.o");
    fs::write(&obj_path, &obj_bytes).expect("write kflags.o");

    let relocs = String::from_utf8_lossy(
        &Command::new("readelf")
            .args(["-r", obj_path.to_str().unwrap()])
            .output()
            .expect("readelf")
            .stdout,
    )
    .into_owned();
    assert!(
        relocs.contains("R_X86_64_32S"),
        "expected R_X86_64_32S kernel reloc, got:\n{relocs}"
    );
    let dis = String::from_utf8_lossy(
        &Command::new("objdump")
            .args(["-d", obj_path.to_str().unwrap()])
            .output()
            .expect("objdump")
            .stdout,
    )
    .into_owned();
    assert!(!dis.contains("xmm"), "unexpected XMM instruction:\n{dis}");
    assert!(
        !dis.contains("-%rsp") && !dis.contains("-0x8(%rsp)"),
        "unexpected red-zone stack offset:\n{dis}"
    );

    let bad = tc.compile_ir_to_object(
        &emitted.llvm_ir,
        &CompileObjectOpts {
            codegen_flags: vec!["-flto=full".to_owned()],
            ..CompileObjectOpts::default()
        },
    );
    assert!(bad.is_err(), "disallowed codegen flag must be rejected");
}

#[test]
fn test_v2_3a4_20_llvm_emit_compiler_used_and_noreturn() {
    let mut b = SsaModuleBuilder::new("used_emit", X86_64);
    let def_g = b.add_global(GlobalData {
        name: "kept_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: Some(".discard.addressable".to_owned()),
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 5,
        },
        span: None,
    });
    let ext_g = b.add_global(GlobalData {
        name: "ext_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let ext_f = b.declare_function(
        "ext_panic",
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    b.set_func_noreturn(ext_f, true);
    let mut def_f = b.begin_function(
        "my_die",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    def_f.set_noreturn(true);
    def_f.set_section(".text.unlikely");
    let bb = def_f.new_block("entry");
    def_f.set_entry(bb);
    def_f.terminate(bb, Term::Unreachable);
    let def_fid = b.finish_function(def_f);

    b.mark_used(SymbolRef::Global(def_g));
    b.mark_used(SymbolRef::Global(ext_g));
    b.mark_used(SymbolRef::Func(ext_f));
    b.mark_used(SymbolRef::Func(def_fid));
    b.mark_used(SymbolRef::Func(def_fid)); // dup ignored

    let verified = verify_ssa(b.finish()).expect("verify used_emit");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit used_emit");
    let ir = &emitted.llvm_ir;
    assert!(
        ir.contains(
            "@llvm.compiler.used = appending global [2 x ptr] [ptr @kept_g, ptr @my_die], section \"llvm.metadata\""
        ),
        "expected @llvm.compiler.used with defined symbols only, got:\n{ir}"
    );
    assert!(
        ir.contains("declare void @ext_panic() noreturn"),
        "expected noreturn on declare, got:\n{ir}"
    );
    assert!(
        ir.contains("define void @my_die() noreturn section \".text.unlikely\""),
        "expected noreturn before section on define, got:\n{ir}"
    );
}

#[test]
fn test_v2_3a4_24_hidden_pie_zero_got_relocs() {
    let tmp = TempDir::new("vis-pie-b24");
    let mut b = SsaModuleBuilder::new("vis_pie_b24", X86_64);
    let ext_var = b.add_global(GlobalData {
        name: "ext_var".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    b.set_symbol_visibility(SymbolRef::Global(ext_var), SymbolVisibility::Hidden);
    let def_var = b.add_global(GlobalData {
        name: "def_var".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 42,
        },
        span: None,
    });
    b.set_symbol_visibility(SymbolRef::Global(def_var), SymbolVisibility::Hidden);
    let prot_var = b.add_global(GlobalData {
        name: "prot_var".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 3,
        },
        span: None,
    });
    b.set_symbol_visibility(SymbolRef::Global(prot_var), SymbolVisibility::Protected);
    let _stat_var = b.add_global(GlobalData {
        name: "stat_var".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 7,
        },
        span: None,
    });
    let ext_fn = b.declare_function(
        "ext_fn",
        CallingConv::C,
        vec![SsaTypeTable::I32],
        SsaTypeTable::I32,
        false,
    );
    b.set_symbol_visibility(SymbolRef::Func(ext_fn), SymbolVisibility::Hidden);

    let mut def_fn = b.begin_function(
        "def_fn",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let x = def_fn.param_value(0);
    let bb = def_fn.new_block("entry");
    def_fn.set_entry(bb);
    let p_ext = def_fn.emit(
        bb,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: SymbolRef::Global(ext_var),
        },
    );
    let v_ext = def_fn.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Load {
            ptr: p_ext,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let p_def = def_fn.emit(
        bb,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: SymbolRef::Global(def_var),
        },
    );
    let v_def = def_fn.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Load {
            ptr: p_def,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let p_prot = def_fn.emit(
        bb,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: SymbolRef::Global(prot_var),
        },
    );
    let v_prot = def_fn.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Load {
            ptr: p_prot,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let c_res = def_fn.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: ext_fn,
            args: vec![x],
        },
    );
    let s1 = def_fn.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: v_ext,
            rhs: v_def,
        },
    );
    let s2 = def_fn.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: s1,
            rhs: v_prot,
        },
    );
    let s3 = def_fn.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: s2,
            rhs: c_res,
        },
    );
    def_fn.terminate(bb, Term::Ret(Some(s3)));
    let def_fid = b.finish_function(def_fn);
    b.set_symbol_visibility(SymbolRef::Func(def_fid), SymbolVisibility::Hidden);

    b.add_alias(SymbolAlias {
        name: "aliased_fn".to_owned(),
        target: SymbolRef::Func(def_fid),
        linkage: Linkage::External,
        span: None,
    });
    b.set_alias_visibility("aliased_fn", SymbolVisibility::Hidden);

    let verified = verify_ssa(b.finish()).expect("verify vis_pie_b24");
    let pie_flags = vec!["-fPIE".to_owned()];
    let emitted = LlvmSsaEmitter
        .emit(
            &verified,
            &EmitOpts {
                pic: true,
                codegen_flags: pie_flags.clone(),
                ..EmitOpts::default()
            },
        )
        .expect("emit vis_pie_b24 IR");
    let ir = &emitted.llvm_ir;
    assert!(
        ir.contains("@ext_var = external hidden global"),
        "expected external hidden global, got:\n{ir}"
    );
    assert!(
        ir.contains("@def_var = hidden global"),
        "expected hidden global, got:\n{ir}"
    );
    assert!(
        ir.contains("@prot_var = protected global"),
        "expected protected global, got:\n{ir}"
    );
    assert!(
        ir.contains("declare hidden i32 @ext_fn"),
        "expected declare hidden, got:\n{ir}"
    );
    assert!(
        ir.contains("define hidden i32 @def_fn"),
        "expected define hidden, got:\n{ir}"
    );
    assert!(
        ir.contains("@aliased_fn = hidden alias"),
        "expected hidden alias, got:\n{ir}"
    );
    assert!(
        ir.contains("!{i32 7, !\"PIE Level\", i32 2}"),
        "expected PIE Level 2 flag, got:\n{ir}"
    );
    assert!(
        !ir.contains("internal hidden"),
        "must never emit internal hidden:\n{ir}"
    );

    let tc = HostToolchain::discover(
        ToolchainConfig {
            target_triple: Some(X86_64.to_owned()),
            ..ToolchainConfig::default()
        },
        std::sync::Arc::new(ProcessToolchainPort),
    )
    .expect("discover clang");
    let obj_bytes = tc
        .compile_ir_to_object(
            ir,
            &CompileObjectOpts {
                opt_level: 2,
                pic: true,
                codegen_flags: pie_flags,
                ..CompileObjectOpts::default()
            },
        )
        .expect("compile vis_pie_b24 obj");
    let obj_path = tmp.path("vis_pie_b24.o");
    fs::write(&obj_path, &obj_bytes).expect("write vis_pie_b24.o");

    let relocs = String::from_utf8_lossy(
        &Command::new("llvm-readobj")
            .args(["-r", obj_path.to_str().unwrap()])
            .output()
            .expect("llvm-readobj -r")
            .stdout,
    )
    .into_owned();
    assert!(
        !relocs.contains("GOTPCREL") && !relocs.contains("R_X86_64_REX_GOTPCRELX"),
        "expected 0 GOT relocations, got:\n{relocs}"
    );

    let syms = String::from_utf8_lossy(
        &Command::new("llvm-readelf")
            .args(["-s", obj_path.to_str().unwrap()])
            .output()
            .expect("llvm-readelf -s")
            .stdout,
    )
    .into_owned();
    assert!(
        syms.contains("HIDDEN") && syms.contains("PROTECTED"),
        "expected HIDDEN and PROTECTED ELF symbol visibilities, got:\n{syms}"
    );
}

#[test]
fn test_v2_3a4_25_ptrtoint_global_init_relocs() {
    // TEST-V2-3A4-25: Pointer-width integer globals initialized with SymbolAddr/SymbolOffset
    // emit ptrtoint constant expressions and exact R_X86_64_64 relocations under -mcmodel=kernel.
    let tmp = TempDir::new("3a4-25-ptrtoint");
    let mut b = SsaModuleBuilder::new("ptrtoint_b25", X86_64);
    let brk_base = b.add_global(GlobalData {
        name: "__brk_base".to_owned(),
        ty: SsaTypeTable::I8,
        linkage: Linkage::External,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    let end_task = b.add_global(GlobalData {
        name: "__end_init_task".to_owned(),
        ty: SsaTypeTable::I8,
        linkage: Linkage::External,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    let init_stack = b.add_global(GlobalData {
        name: "init_stack".to_owned(),
        ty: SsaTypeTable::I8,
        linkage: Linkage::External,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    b.add_global(GlobalData {
        name: "_brk_start".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::External,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::SymbolAddr(SymbolRef::Global(brk_base)),
        span: None,
    });
    let st = b.intern_type(SsaType::Struct {
        name: Some("KernelTask".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::I64],
        packed: false,
    });
    b.add_global(GlobalData {
        name: "task_ptrs".to_owned(),
        ty: st,
        linkage: Linkage::External,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::Aggregate(vec![
            GlobalInit::SymbolOffset {
                sym: SymbolRef::Global(end_task),
                offset: -168,
            },
            GlobalInit::SymbolOffset {
                sym: SymbolRef::Global(init_stack),
                offset: 16384,
            },
        ]),
        span: None,
    });
    let verified = verify_ssa(b.finish()).expect("verify ptrtoint_b25");
    let flags = vec!["-mcmodel=kernel".to_owned(), "-fno-PIE".to_owned()];
    let emitted = LlvmSsaEmitter
        .emit(
            &verified,
            &EmitOpts {
                codegen_flags: flags.clone(),
                ..EmitOpts::default()
            },
        )
        .expect("emit ptrtoint_b25 IR");
    let ir = &emitted.llvm_ir;
    assert!(
        ir.contains("ptrtoint (ptr @__brk_base to i64)"),
        "expected ptrtoint for __brk_base, got:\n{ir}"
    );
    assert!(
        ir.contains("ptrtoint (ptr getelementptr (i8, ptr @__end_init_task, i64 -168) to i64)"),
        "expected ptrtoint GEP -168 for __end_init_task, got:\n{ir}"
    );
    assert!(
        ir.contains("ptrtoint (ptr getelementptr (i8, ptr @init_stack, i64 16384) to i64)"),
        "expected ptrtoint GEP 16384 for init_stack, got:\n{ir}"
    );

    let tc = host_toolchain(X86_64);
    let obj_bytes = tc
        .compile_ir_to_object(
            ir,
            &CompileObjectOpts {
                opt_level: 2,
                pic: false,
                codegen_flags: flags,
                ..CompileObjectOpts::default()
            },
        )
        .expect("compile ptrtoint_b25 obj");
    let obj_path = tmp.path("ptrtoint_b25.o");
    fs::write(&obj_path, &obj_bytes).expect("write ptrtoint_b25.o");
    let relocs = String::from_utf8_lossy(
        &Command::new("llvm-readobj")
            .args(["-r", obj_path.to_str().unwrap()])
            .output()
            .expect("llvm-readobj -r")
            .stdout,
    )
    .into_owned();
    assert!(
        relocs.contains("R_X86_64_64 __brk_base 0x0"),
        "missing __brk_base 0x0 reloc:\n{relocs}"
    );
    assert!(
        relocs.contains("R_X86_64_64 __end_init_task 0xFFFFFFFFFFFFFF58"),
        "missing __end_init_task -0xa8 reloc:\n{relocs}"
    );
    assert!(
        relocs.contains("R_X86_64_64 init_stack 0x4000"),
        "missing init_stack 0x4000 reloc:\n{relocs}"
    );
}

#[test]
fn test_v2_3a4_28_unreferenced_hidden_extern_omitted_from_symtab() {
    let tmp = TempDir::new("vis-unref-b28");
    let mut b = SsaModuleBuilder::new("vis_unref_b28", X86_64);

    let ref_hid_g = b.add_global(GlobalData {
        name: "ref_hid_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    b.set_symbol_visibility(SymbolRef::Global(ref_hid_g), SymbolVisibility::Hidden);

    let ref_hid_f = b.declare_function(
        "ref_hid_f",
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    b.set_symbol_visibility(SymbolRef::Func(ref_hid_f), SymbolVisibility::Hidden);

    let unused_hid_g = b.add_global(GlobalData {
        name: "unused_hid_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    b.set_symbol_visibility(SymbolRef::Global(unused_hid_g), SymbolVisibility::Hidden);

    let unused_hid_f = b.declare_function(
        "unused_hid_f",
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    b.set_symbol_visibility(SymbolRef::Func(unused_hid_f), SymbolVisibility::Hidden);

    let mut def_hid_f = b.begin_function(
        "def_hid_f",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let dbb = def_hid_f.new_block("entry");
    def_hid_f.set_entry(dbb);
    let c1 = def_hid_f.emit(
        dbb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    def_hid_f.terminate(dbb, Term::Ret(Some(c1)));
    let def_hid_fid = b.finish_function(def_hid_f);
    b.set_symbol_visibility(SymbolRef::Func(def_hid_fid), SymbolVisibility::Hidden);

    let mut caller = b.begin_function(
        "caller",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let cbb = caller.new_block("entry");
    caller.set_entry(cbb);
    let pg = caller.emit(
        cbb,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: SymbolRef::Global(ref_hid_g),
        },
    );
    let gv = caller.emit(
        cbb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Load {
            ptr: pg,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let fv = caller.emit(
        cbb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: ref_hid_f,
            args: vec![],
        },
    );
    let sum = caller.emit(
        cbb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: gv,
            rhs: fv,
        },
    );
    caller.terminate(cbb, Term::Ret(Some(sum)));
    b.finish_function(caller);

    let verified = verify_ssa(b.finish()).expect("verify vis_unref_b28");
    let pie_flags = vec!["-fPIE".to_owned()];
    let emitted = LlvmSsaEmitter
        .emit(
            &verified,
            &EmitOpts {
                pic: false,
                codegen_flags: pie_flags.clone(),
                ..EmitOpts::default()
            },
        )
        .expect("emit vis_unref_b28 IR");
    let ir = &emitted.llvm_ir;
    assert!(
        ir.contains("!{i32 7, !\"PIE Level\", i32 2}")
            && ir.contains("!{i32 8, !\"PIC Level\", i32 2}"),
        "P2-1: -fPIE with opts.pic=false must emit both PIE Level 2 and PIC Level 2, got:\n{ir}"
    );
    assert!(
        ir.contains("@ref_hid_g = external hidden global"),
        "referenced hidden extern global must stay hidden:\n{ir}"
    );
    assert!(
        ir.contains("declare hidden i32 @ref_hid_f"),
        "referenced hidden extern func must stay hidden:\n{ir}"
    );
    assert!(
        ir.contains("define hidden i32 @def_hid_f"),
        "defined unreferenced hidden func must stay hidden:\n{ir}"
    );
    assert!(
        !ir.contains("@unused_hid_g = external hidden")
            && !ir.contains("declare hidden i32 @unused_hid_f"),
        "unreferenced hidden externs must NOT carry hidden visibility:\n{ir}"
    );

    let tc = host_toolchain(X86_64);
    let obj_bytes = tc
        .compile_ir_to_object(
            ir,
            &CompileObjectOpts {
                opt_level: 2,
                pic: false,
                codegen_flags: pie_flags,
                ..CompileObjectOpts::default()
            },
        )
        .expect("compile vis_unref_b28 obj");
    let obj_path = tmp.path("vis_unref_b28.o");
    fs::write(&obj_path, &obj_bytes).expect("write vis_unref_b28.o");
    let syms = String::from_utf8_lossy(
        &Command::new("llvm-readelf")
            .args(["-s", obj_path.to_str().unwrap()])
            .output()
            .expect("llvm-readelf -s")
            .stdout,
    )
    .into_owned();
    let has_sym = |name: &str| {
        syms.lines()
            .find(|l| l.split_whitespace().last() == Some(name))
    };
    let l_ref_g = has_sym("ref_hid_g").expect("ref_hid_g must be in symtab");
    assert!(
        l_ref_g.contains("HIDDEN") && l_ref_g.contains("UND"),
        "ref_hid_g must be HIDDEN UND, got: {l_ref_g}"
    );
    let l_ref_f = has_sym("ref_hid_f").expect("ref_hid_f must be in symtab");
    assert!(
        l_ref_f.contains("HIDDEN") && l_ref_f.contains("UND"),
        "ref_hid_f must be HIDDEN UND, got: {l_ref_f}"
    );
    let l_def_f = has_sym("def_hid_f").expect("def_hid_f must be in symtab");
    assert!(
        l_def_f.contains("GLOBAL") && l_def_f.contains("HIDDEN") && !l_def_f.contains("UND"),
        "def_hid_f must be GLOBAL HIDDEN definition, got: {l_def_f}"
    );
    assert!(
        has_sym("unused_hid_g").is_none(),
        "unused_hid_g must be absent from symtab, got:\n{syms}"
    );
    assert!(
        has_sym("unused_hid_f").is_none(),
        "unused_hid_f must be absent from symtab, got:\n{syms}"
    );
}

#[test]
fn test_v2_3a4_28_no_llvm18_zext_sext_constexpr_and_asm_imm_only() {
    let mut b = SsaModuleBuilder::new("constexpr_b28", X86_64);
    let sym_g = b.add_global(GlobalData {
        name: "sym_g".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 9,
        },
        span: None,
    });
    let mut f = b.begin_function(
        "asm_cast_user",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let bb = f.new_block("entry");
    f.set_entry(bb);
    let p = f.emit(
        bb,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::ConstAddr {
            sym: SymbolRef::Global(sym_g),
        },
    );
    let pi = f.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::PtrToInt {
            val: p,
            to: SsaTypeTable::I32,
        },
    );
    let sx = f.emit(
        bb,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::SExt {
            val: pi,
            to: SsaTypeTable::I64,
        },
    );
    let zx = f.emit(
        bb,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ZExt {
            val: pi,
            to: SsaTypeTable::I64,
        },
    );
    let tr = f.emit(
        bb,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Trunc {
            val: zx,
            to: SsaTypeTable::I32,
        },
    );
    f.emit(
        bb,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::InlineAsm(utiny_ir::ssa::InlineAsmPayload {
            template: "nop".to_owned(),
            constraints: "r,r,r,r".to_owned(),
            args: vec![sx, zx, tr, pi],
            arg_types: vec![
                SsaTypeTable::I64,
                SsaTypeTable::I64,
                SsaTypeTable::I32,
                SsaTypeTable::I32,
            ],
            arg_elem_types: vec![None, None, None, None],
            side_effects: true,
            align_stack: false,
            dialect: utiny_ir::ssa::AsmDialect::Att,
        }),
    );
    f.terminate(bb, Term::Ret(None));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("verify constexpr_b28");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit constexpr_b28 IR");
    let ir = &emitted.llvm_ir;
    assert!(
        !ir.contains("sext (") && !ir.contains("zext (") && !ir.contains("trunc ("),
        "LLVM 18 forbids sext/zext/trunc constexprs, got:\n{ir}"
    );
    assert!(
        !ir.contains("asm sideeffect \"nop\", \"r,r,r,r\"(i64 ptrtoint")
            && !ir.contains("i32 ptrtoint (ptr @sym_g"),
        "\"r\" asm operand must not inline ptrtoint constexpr, got:\n{ir}"
    );
    let tc = host_toolchain(X86_64);
    tc.compile_ir_to_object(ir, &CompileObjectOpts::default())
        .expect("compile constexpr_b28 obj via clang");
}

// TEST-V2-LTO-01: cross-language LLVM 18 IR link + opt -O2 inlining, constant folding, and native exec.
#[test]
fn test_v2_lto_01_cross_language_llvm18_inlining_and_exec() {
    use utiny_backend_llvm::toolchain::LinkInput;

    let mut b = SsaModuleBuilder::new("c_mul_mod", X86_64);
    let mut f = b.begin_function(
        "utiny_c_mul",
        Linkage::External,
        CallingConv::C,
        vec![("a", SsaTypeTable::I32), ("b", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let a = f.param_value(0);
    let bb_arg = f.param_value(1);
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let prod = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Mul,
            lhs: a,
            rhs: bb_arg,
        },
    );
    f.terminate(entry, Term::Ret(Some(prod)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("verify c_mul_mod");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit c_mul_mod LLVM IR");
    let ext_ir = format!(
        "target triple = \"{X86_64}\"\n\
         declare i32 @utiny_c_mul(i32, i32)\n\
         define i32 @main() {{\n\
         entry:\n\
           %r = call i32 @utiny_c_mul(i32 6, i32 7)\n\
           ret i32 %r\n\
         }}\n"
    );

    let tc = host_toolchain(X86_64);
    let opt_ir = tc
        .link_and_optimize_llvm_ir(&[emitted.llvm_ir.as_str(), ext_ir.as_str()], 2)
        .expect("link and optimize cross-language LLVM IR");
    let main_body = opt_ir
        .split("@main(")
        .nth(1)
        .expect("optimized IR must define @main")
        .split('}')
        .next()
        .expect("@main must close");
    assert!(
        !main_body.contains("call i32 @utiny_c_mul"),
        "expected cross-language inlining to remove call inside @main:\n{opt_ir}"
    );
    assert!(
        main_body.contains("ret i32 42"),
        "expected constant folding to ret i32 42 inside @main:\n{opt_ir}"
    );

    let obj = tc
        .compile_ir_to_object(
            &opt_ir,
            &CompileObjectOpts {
                opt_level: 2,
                ..CompileObjectOpts::default()
            },
        )
        .expect("compile optimized LTO IR to object");
    let tmp = TempDir::new("lto-01");
    let exe = tmp.path("lto_exec");
    tc.link_executable_inputs(
        &[LinkInput::Object {
            name: "merged.o".to_owned(),
            bytes: obj,
        }],
        &exe,
        &LinkOpts::default(),
    )
    .expect("link LTO executable");
    let status = Command::new(&exe).status().expect("run LTO executable");
    assert_eq!(status.code(), Some(42));
}

// TEST-V2-LTO-02: mock ToolchainPort verifies llvm-link/opt discovery, skipping rules, and error propagation.
#[test]
fn test_v2_lto_02_mock_port_discovers_and_invokes_llvm_link_and_opt() {
    #[derive(Clone)]
    struct LtoMockPort {
        cmds: Arc<Mutex<Vec<ToolchainCmd>>>,
        fail_program: Option<String>,
    }

    impl ToolchainPort for LtoMockPort {
        fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
            self.cmds.lock().expect("lock cmds").push(cmd.clone());
            if let Some(fail) = &self.fail_program {
                if cmd.program.to_string_lossy().contains(fail) {
                    return Ok(ToolchainOutput {
                        exit_code: 7,
                        stdout: Vec::new(),
                        stderr: b"mock lto failure".to_vec(),
                    });
                }
            }
            let out = if cmd.program.to_string_lossy().contains("llvm-link") {
                b"; linked-ir\n".to_vec()
            } else {
                b"; opted-ir\n".to_vec()
            };
            Ok(ToolchainOutput {
                exit_code: 0,
                stdout: out,
                stderr: Vec::new(),
            })
        }
    }

    let make_tc = |port: LtoMockPort| {
        HostToolchain::new(
            PathBuf::from("/fake/clang-18"),
            PathBuf::from("/fake/clang-18"),
            true,
            true,
            "clang version 18.1.3".to_owned(),
            TargetSpec::from_triple(X86_64).unwrap(),
            None,
            Arc::new(port),
        )
        .with_lto_tools(
            Some(PathBuf::from("/fake/llvm-link-18")),
            Some(PathBuf::from("/fake/opt-18")),
        )
    };

    // Empty slice rejected.
    let cmds = Arc::new(Mutex::new(Vec::new()));
    let tc = make_tc(LtoMockPort {
        cmds: cmds.clone(),
        fail_program: None,
    });
    let empty_err = tc
        .link_and_optimize_llvm_ir(&[], 2)
        .expect_err("empty slice must fail");
    assert_eq!(empty_err.code, "E-NATIVE-TOOLCHAIN-FAILED");
    assert!(cmds.lock().unwrap().is_empty());

    // Single module + opt_level == 0 skips both llvm-link and opt.
    let passthrough = tc
        .link_and_optimize_llvm_ir(&["define i32 @f() { ret i32 1 }"], 0)
        .expect("single opt0 passthrough");
    assert_eq!(passthrough, "define i32 @f() { ret i32 1 }");
    assert!(cmds.lock().unwrap().is_empty());

    // Single module + opt_level == 2 skips llvm-link and runs opt only.
    let opted_only = tc
        .link_and_optimize_llvm_ir(&["define i32 @f() { ret i32 1 }"], 2)
        .expect("single opt2");
    assert_eq!(opted_only, "; opted-ir\n");
    {
        let log = cmds.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].program, PathBuf::from("/fake/opt-18"));
        assert_eq!(
            log[0].args,
            vec!["-S", "-O2", "-", "-o", "-"]
                .into_iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            log[0].stdin.as_deref(),
            Some(b"define i32 @f() { ret i32 1 }".as_slice())
        );
    }

    // Two modules + opt_level == 0 runs llvm-link only.
    cmds.lock().unwrap().clear();
    let linked_only = tc
        .link_and_optimize_llvm_ir(&["; mod0\n", "; mod1\n"], 0)
        .expect("two mods opt0");
    assert_eq!(linked_only, "; linked-ir\n");
    {
        let log = cmds.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].program, PathBuf::from("/fake/llvm-link-18"));
        assert_eq!(log[0].args.first().and_then(|s| s.to_str()), Some("-S"));
        assert_eq!(log[0].args.len(), 5);
        assert_eq!(log[0].args[3].to_str(), Some("-o"));
        assert_eq!(log[0].args[4].to_str(), Some("-"));
    }

    // Two modules + opt_level == 3 runs llvm-link then opt -O3.
    cmds.lock().unwrap().clear();
    let both = tc
        .link_and_optimize_llvm_ir(&["; mod0\n", "; mod1\n"], 3)
        .expect("two mods opt3");
    assert_eq!(both, "; opted-ir\n");
    {
        let log = cmds.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].program, PathBuf::from("/fake/llvm-link-18"));
        assert_eq!(log[1].program, PathBuf::from("/fake/opt-18"));
        assert_eq!(log[1].args[1].to_str(), Some("-O3"));
        assert_eq!(log[1].stdin.as_deref(), Some(b"; linked-ir\n".as_slice()));
    }

    // Non-zero exit from llvm-link and opt propagates as E-NATIVE-TOOLCHAIN-FAILED.
    let fail_link_tc = make_tc(LtoMockPort {
        cmds: Arc::new(Mutex::new(Vec::new())),
        fail_program: Some("llvm-link".to_owned()),
    });
    let err = fail_link_tc
        .link_and_optimize_llvm_ir(&["; a\n", "; b\n"], 2)
        .expect_err("llvm-link failure must propagate");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-FAILED");

    let fail_opt_tc = make_tc(LtoMockPort {
        cmds: Arc::new(Mutex::new(Vec::new())),
        fail_program: Some("opt-18".to_owned()),
    });
    let err = fail_opt_tc
        .link_and_optimize_llvm_ir(&["; a\n"], 2)
        .expect_err("opt failure must propagate");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-FAILED");
}

// TEST-V2-LINK-INPUT-01: links objects before archives, sanitizes traversal names, and supports shared link.
#[test]
fn test_v2_link_input_01_links_object_and_static_archive_in_order() {
    use utiny_backend_llvm::toolchain::LinkInput;

    // Build lib_add(i32, i32) -> i32 archive.
    let mut lb = SsaModuleBuilder::new("libmath_mod", X86_64);
    let mut lf = lb.begin_function(
        "lib_add",
        Linkage::External,
        CallingConv::C,
        vec![("a", SsaTypeTable::I32), ("b", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let la = lf.param_value(0);
    let lbb = lf.param_value(1);
    let le = lf.new_block("entry");
    lf.set_entry(le);
    let lsum = lf.emit(
        le,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::BinOp {
            op: BinOp::Add,
            lhs: la,
            rhs: lbb,
        },
    );
    lf.terminate(le, Term::Ret(Some(lsum)));
    lb.finish_function(lf);
    let lib_mod = verify_ssa(lb.finish()).expect("verify libmath");
    let lib_ir = LlvmSsaEmitter
        .emit(&lib_mod, &EmitOpts::default())
        .expect("emit libmath IR")
        .llvm_ir;

    // Build main() calling lib_add(19, 23).
    let mut mb = SsaModuleBuilder::new("main_mod", X86_64);
    let add_decl = mb.declare_function(
        "lib_add",
        CallingConv::C,
        vec![SsaTypeTable::I32, SsaTypeTable::I32],
        SsaTypeTable::I32,
        false,
    );
    let mut mf = mb.begin_function(
        "main",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let me = mf.new_block("entry");
    mf.set_entry(me);
    let c19 = mf.emit(
        me,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 19,
        },
    );
    let c23 = mf.emit(
        me,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 23,
        },
    );
    let res = mf.emit(
        me,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Call {
            callee: add_decl,
            args: vec![c19, c23],
        },
    );
    mf.terminate(me, Term::Ret(Some(res)));
    mb.finish_function(mf);
    let main_mod = verify_ssa(mb.finish()).expect("verify main");
    let main_ir = LlvmSsaEmitter
        .emit(&main_mod, &EmitOpts::default())
        .expect("emit main IR")
        .llvm_ir;

    let tc = host_toolchain(X86_64);
    let pic_opts = CompileObjectOpts {
        pic: true,
        ..CompileObjectOpts::default()
    };
    let lib_obj = tc
        .compile_ir_to_object(&lib_ir, &pic_opts)
        .expect("compile libmath.o");
    let main_obj = tc
        .compile_ir_to_object(&main_ir, &pic_opts)
        .expect("compile main.o");
    let archive_bytes = build_static_archive(
        &[ArchiveMemberInput {
            name: "libmath.o",
            bytes: &lib_obj,
        }],
        Some(tc.target()),
    )
    .expect("build libmath.a");

    let tmp = TempDir::new("link-input-01");
    let exe = tmp.path("app");
    // Deliberately pass Archive BEFORE Object with path-traversal names.
    tc.link_executable_inputs(
        &[
            LinkInput::Archive {
                name: "../evil/libmath.a".to_owned(),
                bytes: archive_bytes.clone(),
            },
            LinkInput::Object {
                name: "../evil/main.o".to_owned(),
                bytes: main_obj.clone(),
            },
        ],
        &exe,
        &LinkOpts::default(),
    )
    .expect("link executable with archive before object");
    let status = Command::new(&exe).status().expect("run linked executable");
    assert_eq!(status.code(), Some(42));

    // Shared library link with LinkInput + extra_args.
    let so = tmp.path("libapp.so");
    tc.link_shared_inputs(
        &[
            LinkInput::Archive {
                name: "../evil/libmath.a".to_owned(),
                bytes: archive_bytes.clone(),
            },
            LinkInput::Object {
                name: "../evil/main.o".to_owned(),
                bytes: main_obj.clone(),
            },
        ],
        &so,
        &LinkOpts {
            extra_args: vec!["-Wl,--as-needed".to_owned()],
            ..LinkOpts::default()
        },
    )
    .expect("link shared library with LinkInput");
    assert!(so.is_file());

    // Verify with mock port that objects precede archives, traversal segments are stripped,
    // and multiple Linux archives are wrapped in --start-group / --end-group.
    let port = RecordingPort::default();
    let mock_tc = HostToolchain::new(
        PathBuf::from("/fake/clang"),
        PathBuf::from("/fake/clang"),
        true,
        true,
        "clang version 18".to_owned(),
        TargetSpec::from_triple(X86_64).unwrap(),
        None,
        Arc::new(port.clone()),
    );
    let mock_out = tmp.path("mock_bin");
    mock_tc
        .link_executable_inputs(
            &[
                LinkInput::Archive {
                    name: "../evil/a.a".to_owned(),
                    bytes: b"arch1".to_vec(),
                },
                LinkInput::Archive {
                    name: "../../b.a".to_owned(),
                    bytes: b"arch2".to_vec(),
                },
                LinkInput::Object {
                    name: "../evil/main.o".to_owned(),
                    bytes: b"obj1".to_vec(),
                },
            ],
            &mock_out,
            &LinkOpts {
                extra_args: vec!["-Wl,--gc-sections".to_owned()],
                ..LinkOpts::default()
            },
        )
        .expect("mock link_executable_inputs");
    let cmds = port.cmds.lock().unwrap();
    let args: Vec<String> = cmds[0]
        .args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let obj_idx = args
        .iter()
        .position(|a| a.ends_with("_main.o"))
        .expect("staged main.o arg");
    let start_grp = args
        .iter()
        .position(|a| a == "-Wl,--start-group")
        .expect("--start-group");
    let end_grp = args
        .iter()
        .position(|a| a == "-Wl,--end-group")
        .expect("--end-group");
    assert!(obj_idx < start_grp && start_grp < end_grp, "args: {args:?}");
    assert!(
        args.iter().all(|a| !a.contains("..")),
        "traversal segment leaked into args: {args:?}"
    );
    assert!(args.iter().any(|a| a == "-Wl,--gc-sections"));
}

// TEST-V2-LINK-INPUT-02: Darwin link orders objects before archives without GNU --start-group/--end-group.
#[test]
fn test_v2_link_input_02_darwin_orders_objects_before_archives_without_group() {
    use utiny_backend_llvm::toolchain::LinkInput;

    let tmp = TempDir::new("link-input-02-darwin");
    let port = RecordingPort::default();
    let darwin_tc = HostToolchain::new(
        PathBuf::from("/fake/clang"),
        PathBuf::from("/fake/clang"),
        true,
        true,
        "Apple clang version 15.0.0".to_owned(),
        TargetSpec::from_triple(DARWIN).unwrap(),
        None,
        Arc::new(port.clone()),
    );
    let out_path = tmp.path("darwin_bin");
    darwin_tc
        .link_executable_inputs(
            &[
                LinkInput::Archive {
                    name: "liba.a".to_owned(),
                    bytes: b"a".to_vec(),
                },
                LinkInput::Archive {
                    name: "libb.a".to_owned(),
                    bytes: b"b".to_vec(),
                },
                LinkInput::Object {
                    name: "main.o".to_owned(),
                    bytes: b"o".to_vec(),
                },
            ],
            &out_path,
            &LinkOpts::default(),
        )
        .expect("darwin mock link_executable_inputs");
    let cmds = port.cmds.lock().unwrap();
    let args: Vec<String> = cmds[0]
        .args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let obj_idx = args
        .iter()
        .position(|a| a.ends_with("_main.o"))
        .expect("main.o");
    let liba_idx = args
        .iter()
        .position(|a| a.ends_with("_liba.a"))
        .expect("liba.a");
    let libb_idx = args
        .iter()
        .position(|a| a.ends_with("_libb.a"))
        .expect("libb.a");
    assert!(obj_idx < liba_idx && liba_idx < libb_idx, "args: {args:?}");
    assert!(
        args.iter()
            .all(|a| a != "-Wl,--start-group" && a != "-Wl,--end-group"),
        "Darwin must not emit GNU --start-group/--end-group: {args:?}"
    );
}

#[test]
fn test_v2_w7_perf_01_emit_type_cache_deterministic() {
    use utiny_ir::ssa::arena::SymbolRef;
    use utiny_ir::ssa::inst::{
        AsmDialect, CallingConv, GepIndex, ICmpPred, InlineAsmPayload, Inst,
    };
    use utiny_ir::ssa::module::{GlobalData, GlobalInit, SymbolAlias, SymbolVisibility};

    let mut b = SsaModuleBuilder::new("perf_emit_det", "x86_64-unknown-linux-gnu");
    let pair_ty = b.intern_type(SsaType::Struct {
        name: Some("Pair".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I64],
        packed: false,
    });
    let packed_ty = b.intern_type(SsaType::Struct {
        name: Some("Packed".to_owned()),
        fields: vec![SsaTypeTable::I8, SsaTypeTable::I32],
        packed: true,
    });
    let arr_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I32,
        len: 4,
    });
    let ext_g = b.add_global(GlobalData {
        name: "asm_ref_sym".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 4,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let def_g = b.add_global(GlobalData {
        name: "g_arr".to_owned(),
        ty: arr_ty,
        linkage: Linkage::External,
        is_const: true,
        align: 4,
        section: None,
        init: GlobalInit::Aggregate(vec![
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 1,
            },
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 2,
            },
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 3,
            },
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 4,
            },
        ]),
        span: None,
    });
    let _ = b.add_global(GlobalData {
        name: "g_pair".to_owned(),
        ty: pair_ty,
        linkage: Linkage::Internal,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });
    let _ = b.add_global(GlobalData {
        name: "g_packed".to_owned(),
        ty: packed_ty,
        linkage: Linkage::Internal,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    });

    let mut fb = b.begin_function(
        "compute",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32), ("p", SsaTypeTable::PTR)],
        SsaTypeTable::I32,
        false,
    );
    let x = fb.param_value(0);
    let p = fb.param_value(1);
    let entry = fb.new_block("entry");
    fb.set_entry(entry);
    let then_bb = fb.new_block("then_bb");
    let else_bb = fb.new_block("else_bb");
    let merge_bb = fb.new_block("merge_bb");
    let g_addr = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(def_g),
        },
    );
    let elem_p = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: g_addr,
            base_ty: arr_ty,
            indices: vec![GepIndex::Elem(x)],
        },
    );
    let ld = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: elem_p,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let slot = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::Alloca {
            ty: pair_ty,
            align: 8,
            count: None,
        },
    );
    let f0 = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: slot,
            base_ty: pair_ty,
            indices: vec![GepIndex::Field(0)],
        },
    );
    fb.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: f0,
            val: ld,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let agg = fb.emit(
        entry,
        pair_ty,
        Inst::Load {
            ptr: slot,
            ty: pair_ty,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let ev = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ExtractValue {
            agg,
            agg_ty: pair_ty,
            indices: vec![0],
        },
    );
    let ins = fb.emit(
        entry,
        pair_ty,
        Inst::InsertValue {
            agg,
            agg_ty: pair_ty,
            val: x,
            indices: vec![0],
        },
    );
    fb.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: p,
            val: ins,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let zero = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    let cond = fb.emit(
        entry,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Sge,
            lhs: ev,
            rhs: zero,
        },
    );
    fb.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::InlineAsm(InlineAsmPayload {
            template: "/* asm_ref_sym */".to_owned(),
            constraints: String::new(),
            args: Vec::new(),
            arg_types: Vec::new(),
            arg_elem_types: Vec::new(),
            side_effects: true,
            align_stack: false,
            dialect: AsmDialect::Att,
        }),
    );
    fb.terminate(
        entry,
        Term::CondBr {
            cond,
            then_bb,
            else_bb,
        },
    );
    let one = fb.emit(
        then_bb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let v1 = fb.emit(
        then_bb,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: ev,
            rhs: one,
        },
    );
    fb.terminate(then_bb, Term::Br(merge_bb));
    let one2 = fb.emit(
        else_bb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let v2 = fb.emit(
        else_bb,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Sub,
            lhs: ev,
            rhs: one2,
        },
    );
    fb.terminate(else_bb, Term::Br(merge_bb));
    let phi = fb.emit(
        merge_bb,
        SsaTypeTable::I32,
        Inst::Phi {
            incoming: vec![(then_bb, v1), (else_bb, v2)],
        },
    );
    fb.terminate(merge_bb, Term::Ret(Some(phi)));
    let fid = b.finish_function(fb);
    b.add_alias(SymbolAlias {
        name: "compute_alias".to_owned(),
        target: SymbolRef::Func(fid),
        linkage: Linkage::Weak,
        span: None,
    });
    b.set_symbol_visibility(SymbolRef::Global(ext_g), SymbolVisibility::Hidden);

    let verified = verify_ssa(b.finish()).expect("module verifies");
    let opts_nodebug = EmitOpts {
        debug: false,
        opt_level: 2,
        target_triple: Some("x86_64-unknown-linux-gnu".to_owned()),
        ..EmitOpts::default()
    };
    let ir1 = LlvmSsaEmitter
        .emit(&verified, &opts_nodebug)
        .expect("emit 1")
        .llvm_ir;
    let ir2 = LlvmSsaEmitter
        .emit(&verified, &opts_nodebug)
        .expect("emit 2")
        .llvm_ir;
    assert_eq!(ir1, ir2, "LLVM IR emission must be 100% deterministic");
    assert!(ir1.contains("%Pair = type { i32, i64 }"));
    assert!(ir1.contains("%Packed = type <{ i8, i32 }>"));
    assert!(
        ir1.contains("hidden global i32"),
        "borrowed asm_tokens must preserve visibility: {ir1}"
    );
    assert!(ir1.contains("= phi i32 ["));
    assert!(ir1.contains("= getelementptr"));
    assert!(ir1.contains("= extractvalue %Pair"));
    assert!(ir1.contains("= insertvalue %Pair"));

    let opts_dbg = EmitOpts {
        debug: true,
        opt_level: 0,
        target_triple: Some("x86_64-unknown-linux-gnu".to_owned()),
        ..EmitOpts::default()
    };
    let dbg1 = LlvmSsaEmitter
        .emit(&verified, &opts_dbg)
        .expect("dbg emit 1")
        .llvm_ir;
    let dbg2 = LlvmSsaEmitter
        .emit(&verified, &opts_dbg)
        .expect("dbg emit 2")
        .llvm_ir;
    assert_eq!(
        dbg1, dbg2,
        "debug LLVM IR emission must be 100% deterministic"
    );
}

// TEST-V2-W10-10C-PHI-SWITCH-01
#[test]
fn test_v2_w10_10c_phi_switch_multiedge_llvm_verify() {
    let mut b = SsaModuleBuilder::new("phi_multiedge", X86_64);
    let mut f = b.begin_function(
        "f",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I64)],
        SsaTypeTable::I32,
        false,
    );
    let entry = f.new_block("entry");
    let b_def = f.new_block("def");
    let b_dup = f.new_block("dup");
    let b_cond = f.new_block("cond");
    let b_join = f.new_block("join");
    f.set_entry(entry);

    let x = f.param_value(0);
    let c10 = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 10,
        },
    );
    let c20 = f.emit(
        b_cond,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 20,
        },
    );
    // 1) default == case 1 (b_def), 2) duplicate non-default case 2 & 3 -> b_dup
    f.terminate(
        entry,
        Term::Switch {
            scrutinee: x,
            default_bb: b_def,
            cases: vec![(1, b_def), (2, b_dup), (3, b_dup), (4, b_cond)],
        },
    );
    let zero64 = f.emit(
        b_cond,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 0,
        },
    );
    let is_zero = f.emit(
        b_cond,
        SsaTypeTable::I1,
        utiny_ir::ssa::Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: x,
            rhs: zero64,
        },
    );
    // 3) CondBr with then_bb == else_bb == b_join
    f.terminate(
        b_cond,
        Term::CondBr {
            cond: is_zero,
            then_bb: b_join,
            else_bb: b_join,
        },
    );
    f.terminate(b_def, Term::Br(b_join));
    let p_dup = f.emit(
        b_dup,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Phi {
            incoming: vec![(entry, c10)],
        },
    );
    f.terminate(b_dup, Term::Br(b_join));
    let p_def_v = f.emit(
        b_def,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Phi {
            incoming: vec![(entry, c10)],
        },
    );
    let p_join = f.emit(
        b_join,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::Phi {
            incoming: vec![(b_def, p_def_v), (b_dup, p_dup), (b_cond, c20)],
        },
    );
    f.terminate(b_join, Term::Ret(Some(p_join)));
    b.finish_function(f);

    let verified = verify_ssa(b.finish()).expect("phi_multiedge SSA verifies");
    let emitted = LlvmSsaEmitter
        .emit(&verified, &EmitOpts::default())
        .expect("emit LLVM IR");
    let tmp = TempDir::new("phi_multiedge");
    let ll_path = tmp.path("phi_multiedge.ll");
    fs::write(&ll_path, &emitted.llvm_ir).expect("write ll");
    let out = Command::new("opt-18")
        .args(["-passes=verify", "-disable-output"])
        .arg(&ll_path)
        .output()
        .expect("run opt-18 verify");
    assert!(
        out.status.success(),
        "opt-18 verify failed:\n{}\nIR:\n{}",
        String::from_utf8_lossy(&out.stderr),
        emitted.llvm_ir
    );
}

#[test]
fn test_v2_w10_10c_thread_local_globals_roundtrip_link_and_emit() {
    let mut b0 = SsaModuleBuilder::new("tls_m0", "x86_64-unknown-linux-gnu");
    let g_ext = b0.add_global(GlobalData {
        name: "ext_tls_sym".to_owned(),
        ty: SsaTypeTable::I8,
        linkage: Linkage::ExternDecl,
        is_const: false,
        align: 1,
        section: None,
        init: GlobalInit::Extern,
        span: None,
    });
    let g_pad = b0.add_global(GlobalData {
        name: "pad_plain".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::Internal,
        is_const: true,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 7,
        },
        span: None,
    });
    let mut m0 = b0.finish();
    m0.set_global_thread_local(g_ext, true);
    assert!(m0.is_global_thread_local(g_ext));
    assert!(!m0.is_global_thread_local(g_pad));
    assert!(m0.to_string().contains("thread_local"));

    // Verify out-of-bounds GlobalId in thread_local_globals triggers E-SSA-GLOBAL.
    let mut bad = m0.clone();
    bad.set_global_thread_local(utiny_ir::ssa::GlobalId(999), true);
    let bad_err = verify_ssa(bad).expect_err("out-of-bounds TLS gid must fail");
    assert!(
        bad_err.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
        "expected E-SSA-GLOBAL, got {:?}",
        bad_err.items()
    );

    // Verify link_ssa_modules merges and remaps internal TLS globals.
    let mut b1 = SsaModuleBuilder::new("tls_m1", "x86_64-unknown-linux-gnu");
    let g_int = b1.add_global(GlobalData {
        name: "int_tls_sym".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::Internal,
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I64,
            value: 42,
        },
        span: None,
    });
    let mut m1 = b1.finish();
    m1.set_global_thread_local(g_int, true);

    let v0 = verify_ssa(m0).expect("verify m0");
    let v1 = verify_ssa(m1).expect("verify m1");
    let linked = utiny_ir::ssa::link_ssa_modules("tls_linked", &[v0, v1]).expect("link TLS");
    let ext_id = linked
        .globals()
        .iter()
        .find_map(|(id, g)| (g.name == "ext_tls_sym").then_some(utiny_ir::ssa::GlobalId(id)))
        .expect("ext_tls_sym");
    let int_id = linked
        .globals()
        .iter()
        .find_map(|(id, g)| (g.name.contains("int_tls_sym")).then_some(utiny_ir::ssa::GlobalId(id)))
        .expect("int_tls_sym");
    assert!(linked.is_global_thread_local(ext_id));
    assert!(linked.is_global_thread_local(int_id));

    let emitted = LlvmSsaEmitter
        .emit(&linked, &EmitOpts::default())
        .expect("emit TLS LLVM IR");
    assert!(
        emitted
            .llvm_ir
            .contains("@ext_tls_sym = external thread_local global i8, align 1"),
        "{}",
        emitted.llvm_ir
    );
    assert!(
        emitted
            .llvm_ir
            .contains("internal thread_local global i64 42, align 8"),
        "{}",
        emitted.llvm_ir
    );
    let tmp = TempDir::new("tls_emit");
    let ll_path = tmp.path("tls_emit.ll");
    fs::write(&ll_path, &emitted.llvm_ir).expect("write tls ll");
    let out = Command::new("opt-18")
        .args(["-passes=verify", "-disable-output"])
        .arg(&ll_path)
        .output()
        .expect("run opt-18 verify");
    assert!(
        out.status.success(),
        "opt-18 verify failed:\n{}\nIR:\n{}",
        String::from_utf8_lossy(&out.stderr),
        emitted.llvm_ir
    );
}

// TEST-V2-W11-11D-COV-TOOLCHAIN-01
#[test]
fn test_v2_w11_11d_cov_toolchain_error_branches() {
    use std::collections::BTreeMap;

    // 1. ProcessToolchainPort spawn failure -> E-NATIVE-TOOLCHAIN-NOT-FOUND
    let port = ProcessToolchainPort;
    let err_spawn = port
        .run(&ToolchainCmd {
            program: PathBuf::from("/nonexistent/utiny-no-such-bin"),
            args: Vec::new(),
            stdin: None,
            env: BTreeMap::new(),
        })
        .expect_err("spawn nonexistent must fail");
    assert_eq!(err_spawn.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");

    // 2. link_shared_inputs on wasm32 -> E-NATIVE-EMIT-UNSUPPORTED
    let wasm_tc = host_toolchain(WASM32);
    let tmp = TempDir::new("w11d-tc-err");
    let err_wasm = wasm_tc
        .link_shared(&[], &tmp.path("lib.so"), &LinkOpts::default())
        .expect_err("wasm32 shared link must fail");
    assert_eq!(err_wasm.code, "E-NATIVE-EMIT-UNSUPPORTED");

    // 3. Mock port returning controlled responses after `--version` discovery succeeds
    struct FixedPort {
        exit_code: i32,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    }
    impl ToolchainPort for FixedPort {
        fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
            if cmd.args.iter().any(|a| a == "--version") {
                return ProcessToolchainPort.run(cmd);
            }
            Ok(ToolchainOutput {
                exit_code: self.exit_code,
                stdout: self.stdout.clone(),
                stderr: self.stderr.clone(),
            })
        }
    }

    let make_tc = |exit_code: i32, stdout: Vec<u8>, stderr: Vec<u8>| {
        HostToolchain::discover(
            ToolchainConfig {
                target_triple: Some(X86_64.to_owned()),
                ..ToolchainConfig::default()
            },
            Arc::new(FixedPort {
                exit_code,
                stdout,
                stderr,
            }),
        )
        .expect("discover with FixedPort")
    };

    let tc_fail = make_tc(1, Vec::new(), b"boom".to_vec());
    let e_sh_fail = tc_fail
        .link_shared(&[b"obj".to_vec()], &tmp.path("a.so"), &LinkOpts::default())
        .expect_err("shared link nonzero must fail");
    assert_eq!(e_sh_fail.code, "E-NATIVE-LINKER-FAILED");

    let e_link_fail = tc_fail
        .link_and_optimize_llvm_ir(
            &[
                "define void @a() { ret void }\n",
                "define void @b() { ret void }\n",
            ],
            2,
        )
        .expect_err("llvm-link nonzero must fail");
    assert_eq!(e_link_fail.code, "E-NATIVE-TOOLCHAIN-FAILED");

    let tc_nowrite = make_tc(0, Vec::new(), Vec::new());
    let e_sh_nowrite = tc_nowrite
        .link_shared(&[b"obj".to_vec()], &tmp.path("b.so"), &LinkOpts::default())
        .expect_err("shared link missing output must fail");
    assert_eq!(e_sh_nowrite.code, "E-NATIVE-LINKER-FAILED");

    let e_link_empty = tc_nowrite
        .link_and_optimize_llvm_ir(
            &[
                "define void @a() { ret void }\n",
                "define void @b() { ret void }\n",
            ],
            0,
        )
        .expect_err("empty llvm-link stdout must fail");
    assert_eq!(e_link_empty.code, "E-NATIVE-TOOLCHAIN-FAILED");

    let e_opt_empty = tc_nowrite
        .link_and_optimize_llvm_ir(&["define void @f() { ret void }\n"], 2)
        .expect_err("empty opt stdout must fail");
    assert_eq!(e_opt_empty.code, "E-NATIVE-TOOLCHAIN-FAILED");

    let tc_bad_utf8 = make_tc(0, vec![0xff, 0xfe], Vec::new());
    let e_link_utf8 = tc_bad_utf8
        .link_and_optimize_llvm_ir(
            &[
                "define void @a() { ret void }\n",
                "define void @b() { ret void }\n",
            ],
            0,
        )
        .expect_err("non-utf8 llvm-link stdout must fail");
    assert_eq!(e_link_utf8.code, "E-NATIVE-TOOLCHAIN-FAILED");

    let e_opt_utf8 = tc_bad_utf8
        .link_and_optimize_llvm_ir(&["define void @f() { ret void }\n"], 2)
        .expect_err("non-utf8 opt stdout must fail");
    assert_eq!(e_opt_utf8.code, "E-NATIVE-TOOLCHAIN-FAILED");
}

// TEST-V2-W11-11D-COV-BACKEND-01
#[test]
fn test_v2_w11_11d_cov_abi_spills_archive_and_probe_cache() {
    // 1. emit/abi.rs: SysV64 GPR spill for 1-field i128 struct, XMM spill for 1-field f64 struct,
    //    and over-aligned aggregate param (byval_align > 16).
    let mut b = SsaModuleBuilder::new("abi_spill_m", X86_64);
    let i128_ty = b.intern_type(SsaType::Int { bits: 128 });
    let s_i128 = b.intern_type(SsaType::Struct {
        name: Some("S128".to_owned()),
        fields: vec![i128_ty],
        packed: false,
    });
    let s_f64 = b.intern_type(SsaType::Struct {
        name: Some("SF64".to_owned()),
        fields: vec![SsaTypeTable::F64],
        packed: false,
    });
    let s_big_align = b.intern_type(SsaType::Struct {
        name: Some("SAlign32".to_owned()),
        fields: vec![SsaTypeTable::I64, SsaTypeTable::I64],
        packed: false,
    });
    let mut callee_b = b.begin_function(
        "spill_target",
        Linkage::External,
        CallingConv::C,
        vec![
            ("g0", SsaTypeTable::I64),
            ("g1", SsaTypeTable::I64),
            ("g2", SsaTypeTable::I64),
            ("g3", SsaTypeTable::I64),
            ("g4", SsaTypeTable::I64),
            ("si", s_i128),
            ("x0", SsaTypeTable::F64),
            ("x1", SsaTypeTable::F64),
            ("x2", SsaTypeTable::F64),
            ("x3", SsaTypeTable::F64),
            ("x4", SsaTypeTable::F64),
            ("x5", SsaTypeTable::F64),
            ("x6", SsaTypeTable::F64),
            ("x7", SsaTypeTable::F64),
            ("sf", s_f64),
            ("sa", s_big_align),
        ],
        SsaTypeTable::VOID,
        false,
    );
    let cbb = callee_b.new_block("entry");
    callee_b.set_entry(cbb);
    callee_b.terminate(cbb, Term::Ret(None));
    let fid = b.finish_function(callee_b);

    let mut f = b.begin_function(
        "caller",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let bb = f.new_block("entry");
    f.set_entry(bb);
    let z64 = f.emit(
        bb,
        SsaTypeTable::I64,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 0,
        },
    );
    let zf = f.emit(
        bb,
        SsaTypeTable::F64,
        utiny_ir::ssa::Inst::ConstFloat {
            ty: SsaTypeTable::F64,
            bits: 0,
        },
    );
    let a128 = f.emit(
        bb,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: s_i128,
            align: 16,
            count: None,
        },
    );
    let v128 = f.emit(
        bb,
        s_i128,
        utiny_ir::ssa::Inst::Load {
            ptr: a128,
            ty: s_i128,
            align: 16,
            volatile: false,
            atomic: None,
        },
    );
    let af64 = f.emit(
        bb,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: s_f64,
            align: 8,
            count: None,
        },
    );
    let vf64 = f.emit(
        bb,
        s_f64,
        utiny_ir::ssa::Inst::Load {
            ptr: af64,
            ty: s_f64,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let a32 = f.emit(
        bb,
        SsaTypeTable::PTR,
        utiny_ir::ssa::Inst::Alloca {
            ty: s_big_align,
            align: 32,
            count: None,
        },
    );
    let v32 = f.emit(
        bb,
        s_big_align,
        utiny_ir::ssa::Inst::Load {
            ptr: a32,
            ty: s_big_align,
            align: 32,
            volatile: false,
            atomic: None,
        },
    );
    f.emit(
        bb,
        SsaTypeTable::VOID,
        utiny_ir::ssa::Inst::Call {
            callee: fid,
            args: vec![
                z64, z64, z64, z64, z64, v128, zf, zf, zf, zf, zf, zf, zf, zf, vf64, v32,
            ],
        },
    );
    f.terminate(bb, Term::Ret(None));
    b.finish_function(f);
    let mut unv = b.finish();
    unv.data_mut().functions.get_mut(fid.0).expect("fid").params[15].byval_align = Some(32);
    let vmod = verify_ssa(unv).expect("verify abi_spill_m");
    let emitted = LlvmSsaEmitter
        .emit(&vmod, &EmitOpts::default())
        .expect("emit abi_spill_m");
    assert!(emitted.llvm_ir.contains("byval("), "{}", emitted.llvm_ir);

    // 2. archive.rs: corrupt archive, unsupported member format, mixed ELF+Mach-O
    let err_parse = read_archive_symbols(b"not-an-archive").expect_err("corrupt archive");
    assert_eq!(err_parse.code, "E-NATIVE-LINKER-FAILED");

    let mut coff_bytes = vec![0u8; 20];
    coff_bytes[0..2].copy_from_slice(&0x8664u16.to_le_bytes()); // IMAGE_FILE_MACHINE_AMD64
    let err_fmt = build_static_archive(
        &[ArchiveMemberInput {
            name: "a.obj",
            bytes: &coff_bytes,
        }],
        None,
    )
    .expect_err("coff unsupported");
    assert_eq!(err_fmt.code, "E-NATIVE-LINKER-FAILED");

    let mut elf = ObjWriter::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let esec = elf.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    elf.append_section_data(esec, &[0xc3], 1);
    let elf_bytes = elf.write().expect("write elf");

    let mut macho = ObjWriter::new(
        BinaryFormat::MachO,
        Architecture::Aarch64,
        Endianness::Little,
    );
    let msec = macho.section_id(StandardSection::Text);
    macho.append_section_data(msec, &[0x00, 0x00, 0x00, 0xd6], 4);
    let macho_bytes = macho.write().expect("write macho");
    let err_mix = build_static_archive(
        &[
            ArchiveMemberInput {
                name: "a.o",
                bytes: &elf_bytes,
            },
            ArchiveMemberInput {
                name: "b.o",
                bytes: &macho_bytes,
            },
        ],
        None,
    )
    .expect_err("mixed elf + macho");
    assert_eq!(err_mix.code, "E-NATIVE-LINKER-FAILED");

    // 3. probe_cache.rs: relative cc_override with ./ and ../ components
    let rel_cc = PathBuf::from("./.././no-such-utiny-dir/clang-18");
    let res_rel = HostToolchain::discover(
        ToolchainConfig {
            cc_override: Some(rel_cc),
            target_triple: Some(X86_64.to_owned()),
            ..ToolchainConfig::default()
        },
        Arc::new(ProcessToolchainPort),
    );
    match res_rel {
        Ok(_) => panic!("relative nonexistent cc_override must fail"),
        Err(e) => assert_eq!(e.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND"),
    }

    // 4. utiny_abi::classify::AbiError Display
    let msg = utiny_abi::classify::AbiError::OverAligned { align: 32 }.to_string();
    assert!(msg.contains("32"), "unexpected AbiError message: {msg}");
}

// TEST-V2-W12-12A-LLVM-USED-01 (IR/serde/text/verify/link/emit)
#[test]
fn test_v2_w12_12a_linker_used_symbols_roundtrip_link_and_emit() {
    let mut b0 = SsaModuleBuilder::new("lu_m0", X86_64);
    let _g_lnk = b0.add_global(GlobalData {
        name: "keep_lnk".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: true,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 11,
        },
        span: None,
    });
    let g_cmp = b0.add_global(GlobalData {
        name: "keep_cmp".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        is_const: true,
        align: 4,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 22,
        },
        span: None,
    });
    b0.mark_used(SymbolRef::Global(g_cmp));
    let mut m0 = b0.finish();
    m0.set_linker_used_symbol("keep_lnk", true);
    assert!(m0.linker_used_symbols().contains("keep_lnk"));
    assert!(m0.to_string().contains("linker_used [@keep_lnk]"));

    // Verify rejects unknown and empty/whitespace names with E-SSA-GLOBAL
    for bad_name in ["", "bad name", "nonexistent_sym"] {
        let mut bad = m0.clone();
        bad.set_linker_used_symbol(bad_name, true);
        let err = verify_ssa(bad).expect_err("invalid linker_used_symbols entry must fail");
        assert!(
            err.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "bad_name={bad_name:?}: {:?}",
            err.items()
        );
    }

    // Internal symbol rename during link_ssa_modules keeps linker_used_symbols in sync
    let mut b1 = SsaModuleBuilder::new("lu_m1", X86_64);
    b1.add_global(GlobalData {
        name: "priv_lnk".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::Internal,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I64,
            value: 33,
        },
        span: None,
    });
    let mut m1 = b1.finish();
    m1.set_linker_used_symbol("priv_lnk", true);

    let v0 = verify_ssa(m0).expect("v0");
    let v1 = verify_ssa(m1).expect("v1");
    let linked = link_ssa_modules("lu_linked", &[v0, v1]).expect("link");
    assert!(linked.linker_used_symbols().contains("keep_lnk"));
    assert!(
        linked
            .linker_used_symbols()
            .iter()
            .any(|n| n.contains("priv_lnk")),
        "{:?}",
        linked.linker_used_symbols()
    );

    let emitted = LlvmSsaEmitter
        .emit(&linked, &EmitOpts::default())
        .expect("emit");
    assert!(
        emitted
            .llvm_ir
            .contains("@llvm.used = appending global [2 x ptr]")
            && emitted.llvm_ir.contains("ptr @keep_lnk")
            && emitted.llvm_ir.contains("priv_lnk"),
        "expected @llvm.used in:\n{}",
        emitted.llvm_ir
    );
    assert!(
        emitted
            .llvm_ir
            .contains("@llvm.compiler.used = appending global [1 x ptr] [ptr @keep_cmp]"),
        "expected @llvm.compiler.used with keep_cmp only in:\n{}",
        emitted.llvm_ir
    );
    let tmp = TempDir::new("lu_emit");
    let ll_path = tmp.path("lu_emit.ll");
    fs::write(&ll_path, &emitted.llvm_ir).expect("write ll");
    let out = Command::new("opt-18")
        .args(["-passes=verify", "-disable-output"])
        .arg(&ll_path)
        .output()
        .expect("opt-18 verify");
    assert!(
        out.status.success(),
        "opt-18 verify failed:\n{}\nIR:\n{}",
        String::from_utf8_lossy(&out.stderr),
        emitted.llvm_ir
    );
}
