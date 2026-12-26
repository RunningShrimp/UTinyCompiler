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
    ICmpPred, InlineAsmPayload, Linkage, SsaModuleBuilder, SsaType, SsaTypeTable, SymbolRef, Term,
    ValueKind, link_ssa_modules, verify_ssa,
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
        },
        Arc::new(ProcessToolchainPort),
    )
    .expect("discover host clang toolchain")
}

#[derive(Clone, Default)]
struct RecordingPort {
    cmds: Arc<Mutex<Vec<ToolchainCmd>>>,
}

impl ToolchainPort for RecordingPort {
    fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
        self.cmds.lock().expect("lock cmds").push(cmd.clone());
        Ok(ToolchainOutput {
            exit_code: 0,
            stdout: Vec::new(),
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
        utiny_ir::ssa::Inst::Alloca { ty: big, align: 8 },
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
