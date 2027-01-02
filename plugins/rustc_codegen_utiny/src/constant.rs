use std::collections::BTreeMap;

use rustc_abi::{BackendRepr, CanonAbi, Endian, HasDataLayout};
use rustc_attr_ir::Linkage as RustcLinkage;
use rustc_middle::mir::interpret::{AllocId, ConstAllocation, GlobalAlloc};
use rustc_middle::mono::MonoItem;
use rustc_middle::ty::{Instance, Ty, TyCtxt, TypingEnv};
use rustc_span::def_id::{DefId, LOCAL_CRATE};
use rustc_structures::CrateType;
use rustc_target::callconv::FnAbi;
use utiny_ir::ssa::{
    GlobalData, GlobalId, GlobalInit, Linkage, SsaModule, SsaTypeTable, SymbolRef,
    SymbolVisibility, TypeId, Unverified,
};

use crate::types::{is_valid_mem_align, lower_fn_abi, slot_array_type, struct_type};

/// Returns true if `fn_abi` passes or returns any `SimdVector` / `SimdScalableVector`.
pub fn fn_abi_has_simd<'tcx>(fn_abi: &FnAbi<'tcx, Ty<'tcx>>) -> bool {
    matches!(
        fn_abi.ret.layout.backend_repr,
        BackendRepr::SimdVector { .. } | BackendRepr::SimdScalableVector { .. }
    ) || fn_abi.args.iter().any(|a| {
        matches!(
            a.layout.backend_repr,
            BackendRepr::SimdVector { .. } | BackendRepr::SimdScalableVector { .. }
        )
    })
}

/// Maps Rust `Linkage` values to UTiny SSA `Linkage`.
pub fn map_linkage(linkage: RustcLinkage) -> Linkage {
    match linkage {
        RustcLinkage::External => Linkage::External,
        RustcLinkage::Internal => Linkage::Internal,
        RustcLinkage::AvailableExternally => Linkage::Internal,
        RustcLinkage::LinkOnceAny
        | RustcLinkage::LinkOnceODR
        | RustcLinkage::WeakAny
        | RustcLinkage::WeakODR => Linkage::Weak,
        RustcLinkage::ExternalWeak => Linkage::ExternWeak,
    }
}

/// Maps Rust `Visibility` values to UTiny SSA `SymbolVisibility`.
pub fn map_visibility(vis: rustc_middle::mono::Visibility) -> SymbolVisibility {
    match vis {
        rustc_middle::mono::Visibility::Default => SymbolVisibility::Default,
        rustc_middle::mono::Visibility::Hidden => SymbolVisibility::Hidden,
        rustc_middle::mono::Visibility::Protected => SymbolVisibility::Protected,
    }
}

/// Per-CGU symbol table and `ConstAllocation` emitter targeting `SsaModule<Unverified>`.
pub struct ModuleCtx<'tcx> {
    pub tcx: TyCtxt<'tcx>,
    pub module: SsaModule<Unverified>,
    pub func_ids: BTreeMap<String, utiny_ir::ssa::FuncId>,
    pub global_ids: BTreeMap<String, GlobalId>,
    pub alloc_globals: BTreeMap<AllocId, GlobalId>,
    pub typeid_globals: BTreeMap<u128, GlobalId>,
    pub crate_defined_fns: BTreeMap<String, Linkage>,
    pub has_rlib_output: bool,
    pub has_foreign_library_output: bool,
    pub alloc_seq: u64,
    pub ptr_bytes: u64,
    pub ptr_bits: u16,
}

impl<'tcx> ModuleCtx<'tcx> {
    pub fn new(
        tcx: TyCtxt<'tcx>,
        module: SsaModule<Unverified>,
        crate_defined_fns: BTreeMap<String, Linkage>,
    ) -> Self {
        let ptr_bytes = tcx.data_layout().pointer_size().bytes();
        let ptr_bits = (ptr_bytes * 8) as u16;
        let has_rlib_output = tcx.crate_types().contains(&CrateType::Rlib);
        let has_foreign_library_output = tcx.crate_types().iter().any(|ct| {
            matches!(
                ct,
                CrateType::Cdylib | CrateType::Dylib | CrateType::StaticLib | CrateType::ProcMacro
            )
        });
        Self {
            tcx,
            module,
            func_ids: BTreeMap::new(),
            global_ids: BTreeMap::new(),
            alloc_globals: BTreeMap::new(),
            typeid_globals: BTreeMap::new(),
            crate_defined_fns,
            has_rlib_output,
            has_foreign_library_output,
            alloc_seq: 0,
            ptr_bytes,
            ptr_bits,
        }
    }

    /// Returns true only when `instance` is defined inside the current crate's CGUs
    /// and is permitted to use an internal `SimdVector` ABI boundary:
    /// - Foreign library outputs (`cdylib`/`dylib`/`staticlib`/`proc-macro`) reject all
    ///   exported and `is_reachable_non_generic` SIMD symbols;
    /// - `rlib` outputs reject exported (`pub fn`), `extern`, and reified fn-pointer SIMD
    ///   symbols, while permitting private (`!is_exported`) `CanonAbi::Rust` helpers
    ///   reachable only via `#[inline]`/generic MIR under a homogeneous
    ///   `-Zcodegen-backend=rustc_codegen_utiny` Cargo graph (mixing `rustc_codegen_utiny`
    ///   `.rlib`s with stock `rustc_codegen_llvm` downstream crates is unsupported;
    ///   cross-crate direct calls inside `rustc_codegen_utiny` still fail closed via
    ///   `crate_defined_fns`).
    pub fn is_internal_simd_fn(&self, instance: Instance<'tcx>) -> bool {
        let name = self.tcx.symbol_name(instance).name;
        self.is_internal_simd_sym(name, instance)
    }

    pub fn is_internal_simd_sym(&self, name: &str, instance: Instance<'tcx>) -> bool {
        if !self.crate_defined_fns.contains_key(name) {
            return false;
        }
        let def_id = instance.def_id();
        let attrs = self.tcx.codegen_fn_attrs(def_id);
        if attrs.contains_extern_indicator() {
            return false;
        }
        let is_exported = def_id
            .as_local()
            .is_some_and(|local| self.tcx.effective_visibilities(()).is_exported(local));
        if self.has_foreign_library_output
            && (self.tcx.is_reachable_non_generic(def_id) || is_exported)
        {
            return false;
        }
        if self.has_rlib_output && is_exported {
            return false;
        }
        true
    }

    pub fn mono_item_symbol(&self, item: &MonoItem<'tcx>) -> String {
        match *item {
            MonoItem::Fn(instance) => self.tcx.symbol_name(instance).name.to_owned(),
            MonoItem::Static(def_id) => self
                .tcx
                .symbol_name(Instance::mono(self.tcx, def_id))
                .name
                .to_owned(),
            MonoItem::GlobalAsm(_) => String::new(),
        }
    }

    /// Pre-registers a placeholder function entry in the module for a defined `MonoItem::Fn`.
    pub fn reserve_func(
        &mut self,
        name: &str,
        instance: Instance<'tcx>,
        linkage: Linkage,
        visibility: SymbolVisibility,
    ) -> utiny_ir::ssa::FuncId {
        if let Some(&fid) = self.func_ids.get(name) {
            return fid;
        }
        let fn_abi = self
            .tcx
            .fn_abi_of_instance(
                TypingEnv::fully_monomorphized()
                    .as_query_input((instance, rustc_middle::ty::List::empty())),
            )
            .unwrap_or_else(|e| {
                self.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: failed to compute FnAbi for `{name}`: {e:?}"
                ))
            });
        let allow_simd = self.is_internal_simd_sym(name, instance);
        let sig =
            lower_fn_abi(self.tcx, &mut self.module, fn_abi, allow_simd).unwrap_or_else(|e| {
                self.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: unsupported FnAbi for `{name}`: {e}"
                ))
            });
        let is_nonlocal_simd_helper = allow_simd
            && !instance.def_id().is_local()
            && matches!(fn_abi.conv, CanonAbi::Rust)
            && fn_abi_has_simd(fn_abi);
        let (emitted_name, emitted_vis) = if is_nonlocal_simd_helper {
            let crate_hash = self.tcx.stable_crate_id(LOCAL_CRATE).as_u64();
            let vis = if linkage != Linkage::Internal {
                SymbolVisibility::Hidden
            } else {
                SymbolVisibility::Default
            };
            (format!("{name}__utiny_simd_{crate_hash:016x}"), vis)
        } else {
            (name.to_owned(), visibility)
        };
        let mut values = utiny_ir::ssa::Arena::new();
        let params = sig
            .param_tys
            .iter()
            .enumerate()
            .map(|(i, &ty)| {
                let value = utiny_ir::ssa::ValueId(values.alloc(utiny_ir::ssa::ValueDef {
                    ty,
                    kind: utiny_ir::ssa::ValueKind::Param { index: i as u32 },
                }));
                utiny_ir::ssa::SsaParam {
                    name: format!("p{i}"),
                    ty,
                    value,
                    byval_align: sig.param_byval_aligns.get(i).copied().flatten(),
                }
            })
            .collect();
        let fid = utiny_ir::ssa::FuncId(self.module.functions_mut().alloc(
            utiny_ir::ssa::SsaFunction {
                name: emitted_name,
                linkage,
                calling_conv: utiny_ir::ssa::CallingConv::C,
                params,
                ret_ty: sig.ret_ty,
                variadic: sig.variadic,
                section: None,
                is_declaration: true,
                blocks: utiny_ir::ssa::Arena::new(),
                values,
                entry: None,
                span: None,
                debug_subprogram: None,
                is_noreturn: false,
                inline_hint: utiny_ir::ssa::InlineHint::None,
            },
        ));
        if emitted_vis != SymbolVisibility::Default {
            self.module
                .set_symbol_visibility(SymbolRef::Func(fid), emitted_vis);
        }
        self.func_ids.insert(name.to_owned(), fid);
        fid
    }

    /// Looks up or declares an external function for `instance`.
    pub fn get_or_declare_instance(&mut self, instance: Instance<'tcx>) -> utiny_ir::ssa::FuncId {
        let name = self.tcx.symbol_name(instance).name.to_owned();
        if let Some(&fid) = self.func_ids.get(&name) {
            return fid;
        }
        let attrs = self.tcx.codegen_fn_attrs(instance.def_id());
        let linkage = match attrs.linkage {
            Some(RustcLinkage::ExternalWeak) => Linkage::ExternWeak,
            _ => Linkage::ExternDecl,
        };
        self.reserve_func(&name, instance, linkage, SymbolVisibility::Default)
    }

    /// Looks up or declares an arbitrary C / LLVM helper function by exact symbol name.
    pub fn get_or_declare_raw_fn(
        &mut self,
        name: &str,
        params: Vec<TypeId>,
        ret_ty: TypeId,
        variadic: bool,
    ) -> utiny_ir::ssa::FuncId {
        if let Some(&fid) = self.func_ids.get(name) {
            return fid;
        }
        let mut values = utiny_ir::ssa::Arena::new();
        let ssa_params = params
            .iter()
            .enumerate()
            .map(|(i, &ty)| {
                let value = utiny_ir::ssa::ValueId(values.alloc(utiny_ir::ssa::ValueDef {
                    ty,
                    kind: utiny_ir::ssa::ValueKind::Param { index: i as u32 },
                }));
                utiny_ir::ssa::SsaParam {
                    name: format!("p{i}"),
                    ty,
                    value,
                    byval_align: None,
                }
            })
            .collect();
        let fid = utiny_ir::ssa::FuncId(self.module.functions_mut().alloc(
            utiny_ir::ssa::SsaFunction {
                name: name.to_owned(),
                linkage: Linkage::ExternDecl,
                calling_conv: utiny_ir::ssa::CallingConv::C,
                params: ssa_params,
                ret_ty,
                variadic,
                section: None,
                is_declaration: true,
                blocks: utiny_ir::ssa::Arena::new(),
                values,
                entry: None,
                span: None,
                debug_subprogram: None,
                is_noreturn: false,
                inline_hint: utiny_ir::ssa::InlineHint::None,
            },
        ));
        self.func_ids.insert(name.to_owned(), fid);
        fid
    }

    /// Pre-registers a `MonoItem::Static` placeholder global.
    pub fn reserve_static(
        &mut self,
        def_id: DefId,
        linkage: Linkage,
        visibility: SymbolVisibility,
    ) -> GlobalId {
        let name = self
            .tcx
            .symbol_name(Instance::mono(self.tcx, def_id))
            .name
            .to_owned();
        if let Some(&gid) = self.global_ids.get(&name) {
            return gid;
        }
        let is_const = !self.tcx.is_mutable_static(def_id)
            && self
                .tcx
                .normalize_erasing_regions(
                    TypingEnv::fully_monomorphized(),
                    self.tcx.type_of(def_id).instantiate_identity(),
                )
                .is_freeze(self.tcx, TypingEnv::fully_monomorphized());
        let gid = GlobalId(self.module.globals_mut().alloc(GlobalData {
            name: name.clone(),
            ty: SsaTypeTable::I8,
            linkage,
            is_const,
            align: 1,
            section: None,
            init: if matches!(linkage, Linkage::ExternDecl | Linkage::ExternWeak) {
                GlobalInit::Extern
            } else {
                GlobalInit::ZeroInit
            },
            span: None,
        }));
        let is_tls = self
            .tcx
            .codegen_fn_attrs(def_id)
            .flags
            .contains(rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags::THREAD_LOCAL);
        if is_tls {
            self.module.set_global_thread_local(gid, true);
        }
        if visibility != SymbolVisibility::Default {
            self.module
                .set_symbol_visibility(SymbolRef::Global(gid), visibility);
        }
        self.global_ids.insert(name, gid);
        gid
    }

    /// Looks up or declares an external static global.
    pub fn get_or_declare_static(&mut self, def_id: DefId) -> GlobalId {
        let name = self
            .tcx
            .symbol_name(Instance::mono(self.tcx, def_id))
            .name
            .to_owned();
        if let Some(&gid) = self.global_ids.get(&name) {
            return gid;
        }
        let attrs = self.tcx.codegen_fn_attrs(def_id);
        let linkage = match attrs.linkage {
            Some(RustcLinkage::ExternalWeak) => Linkage::ExternWeak,
            _ => Linkage::ExternDecl,
        };
        let is_const = !self.tcx.is_mutable_static(def_id)
            && self
                .tcx
                .normalize_erasing_regions(
                    TypingEnv::fully_monomorphized(),
                    self.tcx.type_of(def_id).instantiate_identity(),
                )
                .is_freeze(self.tcx, TypingEnv::fully_monomorphized());
        let gid = GlobalId(self.module.globals_mut().alloc(GlobalData {
            name: name.clone(),
            ty: SsaTypeTable::I8,
            linkage,
            is_const,
            align: 1,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        }));
        if attrs
            .flags
            .contains(rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags::THREAD_LOCAL)
        {
            self.module.set_global_thread_local(gid, true);
        }
        self.global_ids.insert(name, gid);
        gid
    }

    /// Emits a defined `MonoItem::Static` into its pre-reserved `GlobalId`.
    pub fn emit_static(&mut self, def_id: DefId, gid: GlobalId) {
        let alloc = match self.tcx.eval_static_initializer(def_id) {
            Ok(a) => a,
            Err(e) => {
                self.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: failed to evaluate static `{}`: {e:?}",
                    self.tcx.def_path_str(def_id)
                ));
            }
        };
        let (ty, init, align) = self.encode_const_allocation(alloc);
        let attrs = self.tcx.codegen_fn_attrs(def_id);
        let section = attrs.link_section.map(|sym| sym.as_str().to_owned());
        let g_is_const = !self.tcx.is_mutable_static(def_id)
            && self
                .tcx
                .normalize_erasing_regions(
                    TypingEnv::fully_monomorphized(),
                    self.tcx.type_of(def_id).instantiate_identity(),
                )
                .is_freeze(self.tcx, TypingEnv::fully_monomorphized());
        if let Some(g) = self.module.globals_mut().get_mut(gid.0) {
            g.ty = ty;
            g.init = init;
            g.align = is_valid_mem_align(align);
            g.is_const = g_is_const;
            g.section = section;
        }
        let used_linker = attrs
            .flags
            .contains(rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags::USED_LINKER);
        let used_compiler = attrs
            .flags
            .contains(rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags::USED_COMPILER);
        if used_linker {
            if let Some(name) = self.module.globals().get(gid.0).map(|g| g.name.clone()) {
                self.module.set_linker_used_symbol(name, true);
            }
        } else if used_compiler {
            let sym = SymbolRef::Global(gid);
            if !self.module.used_symbols().contains(&sym) {
                self.module.used_symbols_mut().push(sym);
            }
        }
    }

    /// Resolves a `GlobalAlloc` into a `SymbolRef` inside the current module.
    pub fn resolve_global_alloc(&mut self, alloc_id: AllocId) -> SymbolRef {
        match self.tcx.global_alloc(alloc_id) {
            GlobalAlloc::Memory(alloc) => {
                let gid = self.get_or_emit_alloc_global(alloc_id, alloc);
                SymbolRef::Global(gid)
            }
            GlobalAlloc::Function { instance } => {
                let fn_abi = self
                    .tcx
                    .fn_abi_of_instance(
                        TypingEnv::fully_monomorphized()
                            .as_query_input((instance, rustc_middle::ty::List::empty())),
                    )
                    .unwrap_or_else(|e| {
                        self.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: failed to compute FnAbi for const fn `{instance}`: {e:?}"
                        ))
                    });
                if fn_abi_has_simd(fn_abi) {
                    self.tcx.dcx().fatal(
                        "rustc_codegen_utiny: cannot emit function pointer constant for SIMD-vector ABI function",
                    );
                }
                let fid = self.get_or_declare_instance(instance);
                SymbolRef::Func(fid)
            }
            GlobalAlloc::Static(def_id) => {
                let gid = self.get_or_declare_static(def_id);
                SymbolRef::Global(gid)
            }
            GlobalAlloc::VTable(ty, dyn_pred) => {
                let principal = dyn_pred
                    .principal()
                    .map(|p| self.tcx.instantiate_bound_regions_with_erased(p));
                let vtable_alloc_id = self.tcx.vtable_allocation((ty, principal));
                self.resolve_global_alloc(vtable_alloc_id)
            }
            GlobalAlloc::TypeId { ty } => {
                let hash = self.tcx.type_id_hash(ty).as_u128();
                if let Some(&gid) = self.typeid_globals.get(&hash) {
                    return SymbolRef::Global(gid);
                }
                let bytes = match self.tcx.data_layout().endian {
                    Endian::Little => hash.to_le_bytes(),
                    Endian::Big => hash.to_be_bytes(),
                };
                let seq = self.alloc_seq;
                self.alloc_seq += 1;
                let name = format!("__utiny_typeid_{seq}");
                let arr_ty = slot_array_type(&mut self.module, bytes.len() as u64);
                let gid = GlobalId(self.module.globals_mut().alloc(GlobalData {
                    name: name.clone(),
                    ty: arr_ty,
                    linkage: Linkage::Internal,
                    is_const: true,
                    align: 16,
                    section: None,
                    init: GlobalInit::Bytes(bytes.to_vec()),
                    span: None,
                }));
                self.typeid_globals.insert(hash, gid);
                self.global_ids.insert(name, gid);
                SymbolRef::Global(gid)
            }
        }
    }

    /// Emits an internal constant global backing `alloc_id` if not already emitted.
    pub fn get_or_emit_alloc_global(
        &mut self,
        alloc_id: AllocId,
        alloc: ConstAllocation<'tcx>,
    ) -> GlobalId {
        if let Some(&gid) = self.alloc_globals.get(&alloc_id) {
            return gid;
        }
        let seq = self.alloc_seq;
        self.alloc_seq += 1;
        let name = format!("__utiny_alloc_{seq}");
        let is_const = alloc.inner().mutability.is_not();
        let gid = GlobalId(self.module.globals_mut().alloc(GlobalData {
            name: name.clone(),
            ty: SsaTypeTable::I8,
            linkage: Linkage::Internal,
            is_const,
            align: 1,
            section: None,
            init: GlobalInit::ZeroInit,
            span: None,
        }));
        self.alloc_globals.insert(alloc_id, gid);
        self.global_ids.insert(name, gid);

        let (ty, init, align) = self.encode_const_allocation(alloc);
        if let Some(g) = self.module.globals_mut().get_mut(gid.0) {
            g.ty = ty;
            g.init = init;
            g.align = is_valid_mem_align(align);
        }
        gid
    }

    /// Encodes a `ConstAllocation` (raw bytes + pointer relocations with addends) into an
    /// exact byte-level SSA type and `GlobalInit`.
    pub fn encode_const_allocation(
        &mut self,
        alloc: ConstAllocation<'tcx>,
    ) -> (TypeId, GlobalInit, u64) {
        let inner = alloc.inner();
        let len = inner.len();
        let align = inner.align.bytes();
        let bytes = inner.inspect_with_uninit_and_ptr_outside_interpreter(0..len);
        let ptr_size = self.ptr_bytes as usize;

        let mut relocs: Vec<(usize, AllocId)> = inner
            .provenance()
            .ptrs()
            .iter()
            .map(|(size, prov)| (size.bytes() as usize, prov.alloc_id()))
            .collect();
        relocs.sort_by_key(|(off, _)| *off);

        if relocs.is_empty() {
            let ty = slot_array_type(&mut self.module, len as u64);
            let init = if len > 0 && bytes.iter().all(|&b| b == 0) {
                GlobalInit::ZeroInit
            } else {
                GlobalInit::Bytes(bytes.to_vec())
            };
            return (ty, init, align);
        }

        let mut fields: Vec<TypeId> = Vec::new();
        let mut inits: Vec<GlobalInit> = Vec::new();
        let mut cursor = 0usize;

        for (off, target_alloc) in relocs {
            if off < cursor || off + ptr_size > len {
                self.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: overlapping/out-of-bounds relocation at offset {off} in alloc of size {len}"
                ));
            }
            if off > cursor {
                let run = &bytes[cursor..off];
                fields.push(slot_array_type(&mut self.module, run.len() as u64));
                inits.push(GlobalInit::Bytes(run.to_vec()));
            }
            let mut raw = [0u8; 8];
            let copy_len = ptr_size.min(8);
            let endian = self.tcx.data_layout().endian;
            match endian {
                Endian::Little => raw[..copy_len].copy_from_slice(&bytes[off..off + copy_len]),
                Endian::Big => raw[8 - copy_len..].copy_from_slice(&bytes[off..off + copy_len]),
            }
            fields.push(SsaTypeTable::PTR);
            if matches!(
                self.tcx.global_alloc(target_alloc),
                GlobalAlloc::TypeId { .. }
            ) {
                // TypeId provenance carries no backing symbol; the slot bytes hold the hash bits.
                let hash_bits = match endian {
                    Endian::Little => u64::from_le_bytes(raw),
                    Endian::Big => u64::from_be_bytes(raw),
                } as u128;
                inits.push(GlobalInit::Int {
                    ty: SsaTypeTable::PTR,
                    value: hash_bits,
                });
            } else {
                let addend = if ptr_size == 4 {
                    let b4 = [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]];
                    match endian {
                        Endian::Little => i32::from_le_bytes(b4) as i64,
                        Endian::Big => i32::from_be_bytes(b4) as i64,
                    }
                } else {
                    match endian {
                        Endian::Little => i64::from_le_bytes(raw),
                        Endian::Big => i64::from_be_bytes(raw),
                    }
                };
                let sym = self.resolve_global_alloc(target_alloc);
                if addend == 0 {
                    inits.push(GlobalInit::SymbolAddr(sym));
                } else {
                    inits.push(GlobalInit::SymbolOffset {
                        sym,
                        offset: addend,
                    });
                }
            }
            cursor = off + ptr_size;
        }
        if cursor < len {
            let tail = &bytes[cursor..len];
            fields.push(slot_array_type(&mut self.module, tail.len() as u64));
            inits.push(GlobalInit::Bytes(tail.to_vec()));
        }

        let ty = struct_type(&mut self.module, fields, true);
        let init = GlobalInit::Aggregate(inits);
        (ty, init, align)
    }
}
