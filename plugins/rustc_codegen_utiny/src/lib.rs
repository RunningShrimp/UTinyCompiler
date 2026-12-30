#![feature(rustc_private)]

extern crate rustc_abi;
extern crate rustc_ast;
extern crate rustc_attr_ir;
extern crate rustc_codegen_ssa;
extern crate rustc_data_structures;
extern crate rustc_driver;
extern crate rustc_errors;
extern crate rustc_hir;
extern crate rustc_index;
extern crate rustc_metadata;
extern crate rustc_middle;
extern crate rustc_session;
extern crate rustc_span;
extern crate rustc_structures;
extern crate rustc_symbol_mangling;
extern crate rustc_target;

mod constant;
mod intrinsics;
mod lower;
mod types;

use std::any::Any;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use rustc_ast::expand::allocator::{
    AllocatorMethod, AllocatorTy, NO_ALLOC_SHIM_IS_UNSTABLE, default_fn_name, global_fn_name,
};
use rustc_codegen_ssa::back::archive::ArArchiveBuilderBuilder;
use rustc_codegen_ssa::back::link::link_binary;
use rustc_codegen_ssa::base::{allocator_kind_for_codegen, allocator_shim_contents};
use rustc_codegen_ssa::target_features::rust_target_features;
use rustc_codegen_ssa::traits::CodegenBackend;
use rustc_codegen_ssa::{CompiledModule, CompiledModules, CrateInfo, ModuleKind, TargetConfig};
use rustc_metadata::EncodedMetadata;
use rustc_middle::dep_graph::IncrCompSession;
use rustc_middle::mono::MonoItem;
use rustc_middle::ty::TyCtxt;
use rustc_session::config::{OptLevel, OutputFilenames};
use rustc_session::output::OutputType;
use rustc_session::{CodegenBackendInit, EarlySession, Session};
use utiny_backend_llvm::{
    CompileObjectOpts, EmitOpts, HostToolchain, LlvmSsaEmitter, NativeEmitter,
    ProcessToolchainPort, ToolchainConfig,
};
use utiny_ir::ssa::{
    CallingConv, GlobalData, GlobalInit, Inst, Linkage, SsaModuleBuilder, SsaTypeTable, Term,
    TypeId, verify_ssa,
};

use crate::constant::{ModuleCtx, map_linkage, map_visibility};
use crate::lower::lower_function;
use crate::types::target_spec_from_sess;

pub struct UtinyCodegenBackend;

struct OngoingUtinyCodegen {
    modules: Vec<CompiledModule>,
    allocator_module: Option<CompiledModule>,
}

fn opt_level_num(sess: &Session) -> u8 {
    match sess.opts.optimize {
        OptLevel::No => 0,
        OptLevel::Less => 1,
        OptLevel::More | OptLevel::Size | OptLevel::SizeMin => 2,
        OptLevel::Aggressive => 3,
    }
}

fn compile_verified_cgu(
    sess: &Session,
    toolchain: &HostToolchain,
    target_triple: &str,
    cgu_name: &str,
    verified: &utiny_ir::ssa::SsaModule<utiny_ir::ssa::Verified>,
    outputs: &OutputFilenames,
    kind: ModuleKind,
) -> CompiledModule {
    let opt_level = opt_level_num(sess);
    let disable_ssa_opt = std::env::var("UTINY_CG_DISABLE_SSA_OPT").as_deref() == Ok("1");
    let pic = sess.opts.cg.relocation_model == Some(rustc_target::spec::RelocModel::Pic);
    let emitted = LlvmSsaEmitter
        .emit(
            verified,
            &EmitOpts {
                debug: false,
                opt_level: if disable_ssa_opt { 0 } else { opt_level },
                pic,
                target_triple: Some(target_triple.to_owned()),
                ..EmitOpts::default()
            },
        )
        .unwrap_or_else(|bag| {
            sess.dcx().fatal(format!(
                "rustc_codegen_utiny: LLVM 18 emission failed for CGU `{cgu_name}`: {bag:?}"
            ))
        });

    if let Ok(dump_dir) = std::env::var("UTINY_CG_DUMP_IR_DIR") {
        let dir = PathBuf::from(dump_dir);
        let _ = fs::create_dir_all(&dir);
        let ll_path = dir.join(format!("{cgu_name}.ll"));
        if let Err(e) = fs::write(&ll_path, &emitted.llvm_ir) {
            sess.dcx().fatal(format!(
                "rustc_codegen_utiny: failed to dump IR `{}`: {e}",
                ll_path.display()
            ));
        }
    }

    let obj_path = outputs.temp_path_for_cgu(OutputType::Object, cgu_name);
    let llvm_ir_path = if sess
        .opts
        .output_types
        .contains_key(&OutputType::LlvmAssembly)
    {
        let p = outputs.temp_path_for_cgu(OutputType::LlvmAssembly, cgu_name);
        if let Err(e) = fs::write(&p, &emitted.llvm_ir) {
            sess.dcx().fatal(format!(
                "rustc_codegen_utiny: failed to write LLVM IR `{}`: {e}",
                p.display()
            ));
        }
        Some(p)
    } else {
        None
    };

    let obj_bytes = toolchain
        .compile_ir_to_object(
            &emitted.llvm_ir,
            &CompileObjectOpts {
                opt_level,
                debug: false,
                pic,
                ..CompileObjectOpts::default()
            },
        )
        .unwrap_or_else(|diag| {
            sess.dcx().fatal(format!(
                "rustc_codegen_utiny: LLVM 18 object compile failed for CGU `{cgu_name}`: {}",
                diag.message
            ))
        });
    if let Err(e) = fs::write(&obj_path, &obj_bytes) {
        sess.dcx().fatal(format!(
            "rustc_codegen_utiny: failed to write object `{}`: {e}",
            obj_path.display()
        ));
    }

    CompiledModule {
        name: cgu_name.to_owned(),
        kind,
        object: Some(obj_path),
        global_asm_object: None,
        dwarf_object: None,
        bytecode: None,
        assembly: None,
        llvm_ir: llvm_ir_path,
    }
}

fn alloc_ty_to_ssa(ty: AllocatorTy, usize_ty: TypeId) -> Vec<TypeId> {
    match ty {
        AllocatorTy::Layout => vec![usize_ty, usize_ty],
        AllocatorTy::Ptr => vec![SsaTypeTable::PTR],
        AllocatorTy::ResultPtr => vec![SsaTypeTable::PTR],
        AllocatorTy::Unit => vec![],
        AllocatorTy::Never => vec![],
        AllocatorTy::Usize => vec![usize_ty],
    }
}

fn build_allocator_shim<'tcx>(
    tcx: TyCtxt<'tcx>,
    toolchain: &HostToolchain,
    target_triple: &str,
    outputs: &OutputFilenames,
) -> Option<CompiledModule> {
    let kind = allocator_kind_for_codegen(tcx)?;
    let methods: Vec<AllocatorMethod> = allocator_shim_contents(tcx, kind);
    let usize_ty = match tcx.sess.target.pointer_width {
        32 => SsaTypeTable::I32,
        _ => SsaTypeTable::I64,
    };
    let mut mb = SsaModuleBuilder::new("utiny_allocator_shim", target_triple);

    for method in methods {
        let mut params = Vec::new();
        for inp in method.inputs {
            params.extend(alloc_ty_to_ssa(inp.ty, usize_ty));
        }
        let ret_ty = match method.output {
            AllocatorTy::ResultPtr | AllocatorTy::Ptr => SsaTypeTable::PTR,
            AllocatorTy::Usize => usize_ty,
            AllocatorTy::Unit | AllocatorTy::Never | AllocatorTy::Layout => SsaTypeTable::VOID,
        };
        let shim_name =
            rustc_symbol_mangling::mangle_internal_symbol(tcx, &global_fn_name(method.name));
        let target_name =
            rustc_symbol_mangling::mangle_internal_symbol(tcx, &default_fn_name(method.name));
        let callee =
            mb.declare_function(target_name, CallingConv::C, params.clone(), ret_ty, false);
        let named_params: Vec<(&str, TypeId)> = params.iter().map(|&t| ("a", t)).collect();
        let mut fb = mb.begin_function(
            shim_name,
            Linkage::External,
            CallingConv::C,
            named_params,
            ret_ty,
            false,
        );
        let entry = fb.new_block("entry");
        fb.set_entry(entry);
        let args: Vec<utiny_ir::ssa::ValueId> =
            (0..params.len()).map(|i| fb.param_value(i)).collect();
        let call = fb.emit(entry, ret_ty, Inst::Call { callee, args });
        if matches!(method.output, AllocatorTy::Never) {
            fb.terminate(entry, Term::Unreachable);
        } else if ret_ty == SsaTypeTable::VOID {
            fb.terminate(entry, Term::Ret(None));
        } else {
            fb.terminate(entry, Term::Ret(Some(call)));
        }
        mb.finish_function(fb);
    }

    let unstable_name =
        rustc_symbol_mangling::mangle_internal_symbol(tcx, NO_ALLOC_SHIM_IS_UNSTABLE);
    let mut ufb = mb.begin_function(
        unstable_name,
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        false,
    );
    let uentry = ufb.new_block("entry");
    ufb.set_entry(uentry);
    ufb.terminate(uentry, Term::Ret(None));
    mb.finish_function(ufb);

    mb.add_global(GlobalData {
        name: rustc_symbol_mangling::mangle_internal_symbol(
            tcx,
            "__rust_alloc_error_handler_should_panic",
        ),
        ty: SsaTypeTable::I8,
        linkage: Linkage::External,
        is_const: true,
        align: 1,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I8,
            value: 0,
        },
        span: None,
    });

    let verified = verify_ssa(mb.finish()).unwrap_or_else(|bag| {
        tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: allocator shim failed verify_ssa: {bag:?}"
        ))
    });
    let crate_name = tcx.crate_name(rustc_span::def_id::LOCAL_CRATE);
    let crate_hash = tcx
        .stable_crate_id(rustc_span::def_id::LOCAL_CRATE)
        .as_u64();
    let shim_cgu_name = format!("{crate_name}_{crate_hash:016x}_allocator_shim");
    Some(compile_verified_cgu(
        tcx.sess,
        toolchain,
        target_triple,
        &shim_cgu_name,
        &verified,
        outputs,
        ModuleKind::Allocator,
    ))
}

fn maybe_emit_entry_wrapper<'tcx>(
    cx: &mut ModuleCtx<'tcx>,
    cgu: &rustc_middle::mono::CodegenUnit<'tcx>,
) {
    let tcx = cx.tcx;
    let Some((main_def_id, entry_type)) = tcx.entry_fn(()) else {
        return;
    };
    let main_instance = rustc_middle::ty::Instance::mono(tcx, main_def_id);
    if main_def_id.is_local() {
        if !cgu.contains_item(&MonoItem::Fn(main_instance)) {
            return;
        }
    } else if !cgu.is_primary() {
        return;
    }
    if cx.func_ids.contains_key("main") {
        return;
    }

    let rustc_session::config::EntryFnType::Main { sigpipe } = entry_type;
    let main_ret_ty = tcx.fn_sig(main_def_id).no_bound_vars().unwrap().output();
    let main_ret_ty = tcx.normalize_erasing_regions(
        rustc_middle::ty::TypingEnv::fully_monomorphized(),
        rustc_middle::ty::Unnormalized::new_wip(main_ret_ty.no_bound_vars().unwrap()),
    );
    let start_def_id = tcx.require_lang_item(rustc_attr_ir::LangItem::Start, rustc_span::DUMMY_SP);
    let start_instance = rustc_middle::ty::Instance::expect_resolve(
        tcx,
        rustc_middle::ty::TypingEnv::fully_monomorphized(),
        start_def_id,
        tcx.mk_args(&[main_ret_ty.into()]),
        rustc_span::DUMMY_SP,
    );

    let main_fid = cx.get_or_declare_instance(main_instance);
    let start_fid = cx.get_or_declare_instance(start_instance);
    let isize_ty = match tcx.sess.target.pointer_width {
        32 => SsaTypeTable::I32,
        _ => SsaTypeTable::I64,
    };

    let mut values = utiny_ir::ssa::Arena::new();
    let argc_val = utiny_ir::ssa::ValueId(values.alloc(utiny_ir::ssa::ValueDef {
        ty: SsaTypeTable::I32,
        kind: utiny_ir::ssa::ValueKind::Param { index: 0 },
    }));
    let argv_val = utiny_ir::ssa::ValueId(values.alloc(utiny_ir::ssa::ValueDef {
        ty: SsaTypeTable::PTR,
        kind: utiny_ir::ssa::ValueKind::Param { index: 1 },
    }));
    let mut blocks = utiny_ir::ssa::Arena::new();
    let entry = utiny_ir::ssa::BlockId(blocks.alloc(utiny_ir::ssa::SsaBlock {
        name: "entry".to_owned(),
        insts: Vec::new(),
        term: Term::Unreachable,
    }));
    let emit = |blocks: &mut utiny_ir::ssa::Arena<utiny_ir::ssa::SsaBlock>,
                values: &mut utiny_ir::ssa::Arena<utiny_ir::ssa::ValueDef>,
                ty: TypeId,
                inst: Inst| {
        let index = blocks.get(entry.0).expect("entry").insts.len() as u32;
        let result = utiny_ir::ssa::ValueId(values.alloc(utiny_ir::ssa::ValueDef {
            ty,
            kind: utiny_ir::ssa::ValueKind::Inst {
                block: entry,
                index,
            },
        }));
        blocks
            .get_mut(entry.0)
            .expect("entry")
            .insts
            .push(utiny_ir::ssa::InstNode {
                inst,
                result,
                result_ty: ty,
                span: None,
                debug_loc: None,
            });
        result
    };

    let main_ptr = emit(
        &mut blocks,
        &mut values,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: utiny_ir::ssa::SymbolRef::Func(main_fid),
        },
    );
    let argc_isize = if isize_ty == SsaTypeTable::I32 {
        argc_val
    } else {
        emit(
            &mut blocks,
            &mut values,
            isize_ty,
            Inst::SExt {
                val: argc_val,
                to: isize_ty,
            },
        )
    };
    let sigpipe_val = emit(
        &mut blocks,
        &mut values,
        SsaTypeTable::I8,
        Inst::ConstInt {
            ty: SsaTypeTable::I8,
            value: u128::from(sigpipe),
        },
    );
    let res_isize = emit(
        &mut blocks,
        &mut values,
        isize_ty,
        Inst::Call {
            callee: start_fid,
            args: vec![main_ptr, argc_isize, argv_val, sigpipe_val],
        },
    );
    let res_i32 = if isize_ty == SsaTypeTable::I32 {
        res_isize
    } else {
        emit(
            &mut blocks,
            &mut values,
            SsaTypeTable::I32,
            Inst::Trunc {
                val: res_isize,
                to: SsaTypeTable::I32,
            },
        )
    };
    blocks.get_mut(entry.0).expect("entry").term = Term::Ret(Some(res_i32));

    let fid = utiny_ir::ssa::FuncId(cx.module.functions_mut().alloc(utiny_ir::ssa::SsaFunction {
        name: "main".to_owned(),
        linkage: Linkage::External,
        calling_conv: CallingConv::C,
        params: vec![
            utiny_ir::ssa::SsaParam {
                name: "argc".to_owned(),
                ty: SsaTypeTable::I32,
                value: argc_val,
                byval_align: None,
            },
            utiny_ir::ssa::SsaParam {
                name: "argv".to_owned(),
                ty: SsaTypeTable::PTR,
                value: argv_val,
                byval_align: None,
            },
        ],
        ret_ty: SsaTypeTable::I32,
        variadic: false,
        section: None,
        is_declaration: false,
        blocks,
        values,
        entry: Some(entry),
        span: None,
        debug_subprogram: None,
        is_noreturn: false,
        inline_hint: utiny_ir::ssa::InlineHint::None,
    }));
    cx.func_ids.insert("main".to_owned(), fid);
}

impl CodegenBackend for UtinyCodegenBackend {
    fn name(&self) -> &'static str {
        "utiny"
    }

    fn init(&mut self, sess: &EarlySession) -> (CodegenBackendInit, TargetConfig) {
        let init = CodegenBackendInit::default();
        let abi_required_features = sess.target.abi_required_features();
        let rust_target_features = rust_target_features::<0>(
            sess,
            |_feature| Default::default(),
            |feature| abi_required_features.required.contains(&feature),
        );
        let config = TargetConfig {
            rust_target_features,
            has_reliable_f16: false,
            has_reliable_f16_math: false,
            has_reliable_f16b: false,
            has_reliable_f128: false,
            has_reliable_f128_math: false,
        };
        (init, config)
    }

    fn target_cpu(&self, sess: &Session) -> String {
        sess.target.cpu.as_ref().to_owned()
    }

    fn codegen_crate<'tcx>(&self, tcx: TyCtxt<'tcx>) -> Box<dyn Any> {
        if tcx.sess.panic_strategy() != rustc_target::spec::PanicStrategy::Abort {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: only supports `-C panic=abort` (got panic strategy `{:?}`)",
                tcx.sess.panic_strategy()
            ));
        }
        let target_spec = target_spec_from_sess(tcx.sess);
        let toolchain = HostToolchain::discover(
            ToolchainConfig {
                target_triple: Some(target_spec.triple.to_owned()),
                ..ToolchainConfig::default()
            },
            Arc::new(ProcessToolchainPort),
        )
        .unwrap_or_else(|diag| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: failed to discover LLVM 18 toolchain: {}",
                diag.message
            ))
        });

        let outputs = tcx.output_filenames(());
        let partitions = tcx.collect_and_partition_mono_items(());
        let mut crate_defined_fns = std::collections::BTreeMap::new();
        for cgu in partitions.codegen_units {
            for (mono_item, data) in cgu.items_in_deterministic_order(tcx) {
                if let MonoItem::Fn(instance) = mono_item {
                    let linkage = map_linkage(data.linkage);
                    crate_defined_fns
                        .entry(tcx.symbol_name(instance).name.to_owned())
                        .and_modify(|existing| {
                            if linkage == Linkage::External {
                                *existing = Linkage::External;
                            }
                        })
                        .or_insert(linkage);
                }
            }
        }
        let mut modules = Vec::with_capacity(partitions.codegen_units.len());

        for cgu in partitions.codegen_units {
            let cgu_name = cgu.name().as_str().to_owned();
            let mb = SsaModuleBuilder::new(&cgu_name, target_spec.triple);
            let mut cx = ModuleCtx::new(tcx, mb.finish(), crate_defined_fns.clone());

            let items = cgu.items_in_deterministic_order(tcx);
            let mut fns_to_lower = Vec::new();
            let mut statics_to_lower = Vec::new();

            // Pass 1: reserve stable FuncIds and GlobalIds for all defined items in this CGU.
            for (mono_item, data) in &items {
                let linkage = map_linkage(data.linkage);
                let vis = map_visibility(data.visibility);
                match *mono_item {
                    MonoItem::Fn(instance) => {
                        let name = cx.mono_item_symbol(mono_item);
                        let fid = cx.reserve_func(&name, instance, linkage, vis);
                        fns_to_lower.push((instance, fid));
                    }
                    MonoItem::Static(def_id) => {
                        let gid = cx.reserve_static(def_id, linkage, vis);
                        statics_to_lower.push((def_id, gid));
                    }
                    MonoItem::GlobalAsm(item_id) => {
                        let item = tcx.hir_item(item_id);
                        tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: GlobalAsm is not supported yet ({:?})",
                            item.span
                        ));
                    }
                }
            }

            // Pass 2: emit static initializers and lower MIR bodies into UTiny SSA.
            for (def_id, gid) in statics_to_lower {
                cx.emit_static(def_id, gid);
            }
            for (instance, fid) in fns_to_lower {
                lower_function(&mut cx, instance, fid);
            }
            maybe_emit_entry_wrapper(&mut cx, cgu);

            // Mandatory R4 / C5 typestate verification gate before LLVM 18 emission!
            let verified = verify_ssa(cx.module).unwrap_or_else(|bag| {
                tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: CGU `{cgu_name}` failed verify_ssa: {bag:?}"
                ))
            });

            modules.push(compile_verified_cgu(
                tcx.sess,
                &toolchain,
                target_spec.triple,
                &cgu_name,
                &verified,
                outputs,
                ModuleKind::Regular,
            ));
        }

        let allocator_module = build_allocator_shim(tcx, &toolchain, target_spec.triple, outputs);

        Box::new(OngoingUtinyCodegen {
            modules,
            allocator_module,
        })
    }

    fn join_codegen(
        &self,
        ongoing_codegen: Box<dyn Any>,
        _sess: &Session,
        _incr_comp_session: Option<&mut IncrCompSession>,
    ) -> Box<dyn Any> {
        ongoing_codegen
    }

    fn perform_lto(
        &self,
        pending_lto: Box<dyn Any>,
        _sess: &Session,
        _incr_comp_session: Option<&mut IncrCompSession>,
        _crate_info: &CrateInfo,
    ) -> CompiledModules {
        let ongoing = *pending_lto
            .downcast::<OngoingUtinyCodegen>()
            .expect("OngoingUtinyCodegen downcast");
        CompiledModules {
            modules: ongoing.modules,
            allocator_module: ongoing.allocator_module,
        }
    }

    fn link(
        &self,
        sess: &Session,
        compiled_modules: CompiledModules,
        crate_info: CrateInfo,
        metadata: EncodedMetadata,
        outputs: &OutputFilenames,
    ) {
        link_binary(
            sess,
            &ArArchiveBuilderBuilder,
            compiled_modules,
            crate_info,
            metadata,
            outputs,
            self.name(),
        );
    }
}

#[unsafe(no_mangle)]
pub fn __rustc_codegen_backend() -> Box<dyn CodegenBackend> {
    Box::new(UtinyCodegenBackend)
}
