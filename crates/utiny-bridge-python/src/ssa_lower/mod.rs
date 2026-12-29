//! Tier-1 SSA IR v3 AOT lowerer, CPython 3.12 extension glue emitter, and
//! standalone embedded Python executable builder for `utiny-bridge-python`.

mod cpython_glue;
mod func_emit;

use cpython_glue::{build_embedded_exe_module, emit_c_abi_wrapper, emit_cpython_module_glue};
use func_emit::FuncEmitCtx;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_spi::spi::{BridgeBuildKind, BridgeCompileContext};
use utiny_ir::ssa::{
    CallingConv, FuncId, GlobalData, GlobalId, GlobalInit, Linkage, SsaModule, SsaModuleBuilder,
    SsaType, SsaTypeTable, Term, TypeId, Verified, verify_ssa,
};

use crate::ast_bridge::{ParsedPyModule, node_tag, query_embed_ldflags};
use crate::diagnostics::ast_node_span;

pub(super) const PYTHON_API_VERSION: u128 = 1013;
pub(super) const METH_VARARGS: u128 = 1;

pub(super) const ERR_ZERO_DIV: u128 = 1;
pub(super) const ERR_VALUE: u128 = 2;
pub(super) const ERR_OVERFLOW: u128 = 3;

const C_KEYWORDS: &[&str] = &[
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
    "_Alignas",
    "_Alignof",
    "_Atomic",
    "_Bool",
    "_Complex",
    "_Generic",
    "_Imaginary",
    "_Noreturn",
    "_Static_assert",
    "_Thread_local",
];

pub struct LoweredOutput {
    pub ssa_modules: Vec<SsaModule<Verified>>,
    pub extra_link_libs: Vec<String>,
    pub extra_link_args: Vec<String>,
    pub has_entry_main: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScalarTy {
    Int,
    Float,
    Bool,
    Void,
}

impl ScalarTy {
    pub(super) fn to_ssa(self) -> TypeId {
        match self {
            ScalarTy::Int => SsaTypeTable::I64,
            ScalarTy::Float => SsaTypeTable::F64,
            ScalarTy::Bool => SsaTypeTable::I1,
            ScalarTy::Void => SsaTypeTable::VOID,
        }
    }

    pub(super) fn align(self) -> u32 {
        match self {
            ScalarTy::Int | ScalarTy::Float => 8,
            ScalarTy::Bool => 1,
            ScalarTy::Void => 1,
        }
    }

    fn parse_ann(ann: &Value) -> Option<Self> {
        match node_tag(ann) {
            "Name" => match ann.get("id").and_then(Value::as_str)? {
                "int" => Some(ScalarTy::Int),
                "float" => Some(ScalarTy::Float),
                "bool" => Some(ScalarTy::Bool),
                _ => None,
            },
            "Constant" if ann.pointer("/value/_c").and_then(Value::as_str) == Some("none") => {
                Some(ScalarTy::Void)
            }
            _ => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct FnDef<'a> {
    pub(super) name: String,
    pub(super) params: Vec<(String, ScalarTy)>,
    pub(super) ret: ScalarTy,
    pub(super) is_extern_stub: bool,
    pub(super) math_imported: bool,
    pub(super) body: &'a [Value],
    pub(super) span: SourceSpan,
}

pub fn lower_python_module(
    ctx: &BridgeCompileContext<'_>,
    py_files: &[(String, String)],
    all_ws_py: &[(String, String)],
    parsed: &ParsedPyModule,
    bag: &mut DiagnosticBag,
) -> LoweredOutput {
    let empty = LoweredOutput {
        ssa_modules: Vec::new(),
        extra_link_libs: Vec::new(),
        extra_link_args: Vec::new(),
        has_entry_main: false,
    };
    if (ctx.build_kind == BridgeBuildKind::CheckOnly && !ctx.is_mixed) || py_files.is_empty() {
        return empty;
    }

    let needs_host_cpython = ctx.build_kind == BridgeBuildKind::SharedLib
        || (ctx.build_kind == BridgeBuildKind::Executable && !ctx.is_mixed);
    if needs_host_cpython && !check_host_target_compat(ctx.target_triple, bag) {
        return empty;
    }

    // Standalone non-mixed executable: embed full dynamic workspace Python.
    if ctx.build_kind == BridgeBuildKind::Executable && !ctx.is_mixed {
        let Some((extra_libs, extra_args)) = query_embed_ldflags(bag) else {
            return empty;
        };
        let Some(entry_path) = pick_entry_py_file(py_files) else {
            return empty;
        };
        let Some(module) = build_embedded_exe_module(
            &ctx.module.module_id,
            ctx.target_triple,
            &entry_path,
            all_ws_py,
            bag,
        ) else {
            return empty;
        };
        return LoweredOutput {
            ssa_modules: vec![module],
            extra_link_libs: extra_libs,
            extra_link_args: extra_args,
            has_entry_main: true,
        };
    }

    // Tier-1 SSA IR v3 AOT path (`SharedLib`, `StaticLib`, `Object`, `LlvmIr`, or mixed).
    let strict_aot = matches!(
        ctx.build_kind,
        BridgeBuildKind::SharedLib | BridgeBuildKind::StaticLib | BridgeBuildKind::Object
    ) || ctx.is_mixed;

    let entry_path = pick_entry_py_file(py_files).unwrap_or_else(|| py_files[0].0.clone());
    let mod_name = Path::new(&entry_path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    if ctx.build_kind == BridgeBuildKind::SharedLib && !is_valid_py_mod_name(&mod_name) {
        bag.push_boxed(Diagnostic::project_config(
            "E-PY-ABI-UNSUPPORTED",
            format!("Python extension module stem `{mod_name}` from `{entry_path}` is not a valid C identifier"),
            "rename the entry `.py` file stem to match `[A-Za-z_][A-Za-z0-9_]*`",
        ));
        return empty;
    }

    let mut src_map = BTreeMap::new();
    for (p, s) in py_files {
        src_map.insert(p.as_str(), s.as_str());
    }
    let known_mod_files: BTreeSet<String> = py_files.iter().map(|(p, _)| p.clone()).collect();

    let mut fns: Vec<FnDef<'_>> = Vec::new();
    let mut fn_names = BTreeSet::new();
    for (path, tree) in &parsed.file_asts {
        let src = src_map.get(path.as_str()).copied().unwrap_or("");
        let Some(body) = tree.get("body").and_then(Value::as_array) else {
            continue;
        };
        let file_has_math = body.iter().any(is_plain_math_import);
        for (idx, stmt) in body.iter().enumerate() {
            if is_skippable_top_stmt(stmt, idx == 0, &known_mod_files, path) {
                continue;
            }
            if node_tag(stmt) != "FunctionDef" {
                if strict_aot {
                    bag.push_boxed(Diagnostic::user_source_with_span(
                        "E-PY-AOT-UNSUPPORTED",
                        "lower",
                        format!(
                            "top-level `{}` statement cannot be compiled in strict AOT mode",
                            node_tag(stmt)
                        ),
                        ast_node_span(path, src, stmt),
                        "keep only typed scalar `def` declarations (and typing/math imports/docstrings) in AOT modules",
                    ));
                }
                continue;
            }
            let span = ast_node_span(path, src, stmt);
            let name = stmt
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if name.starts_with("__utiny_py")
                || (ctx.build_kind == BridgeBuildKind::SharedLib && name.starts_with("PyInit_"))
            {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-PY-ABI-UNSUPPORTED",
                    "link",
                    format!("function `{name}` uses a reserved Python bridge symbol prefix"),
                    span,
                    "rename the Python function so it does not start with `__utiny_py` or `PyInit_`",
                ));
                continue;
            }
            match parse_aot_func_def(stmt, span.clone(), ctx.is_mixed, file_has_math) {
                Ok(fd) => {
                    if !fn_names.insert(fd.name.clone()) {
                        bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-PY-AOT-UNSUPPORTED",
                            "lower",
                            format!("duplicate top-level function `{}` in AOT module", fd.name),
                            span,
                            "give every top-level AOT function a unique name",
                        ));
                    } else {
                        fns.push(fd);
                    }
                }
                Err(msg) => {
                    if strict_aot {
                        bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-PY-AOT-UNSUPPORTED",
                            "lower",
                            format!("function `{name}` is not AOT-lowerable: {msg}"),
                            span,
                            "annotate all parameters and return type using `int`, `float`, `bool`, or `None`",
                        ));
                    }
                }
            }
        }
    }
    if fn_names.contains("math") {
        for f in &mut fns {
            f.math_imported = false;
        }
    }

    if bag.has_errors() {
        return empty;
    }

    let concrete_count = fns.iter().filter(|f| !f.is_extern_stub).count();
    if ctx.build_kind == BridgeBuildKind::SharedLib && concrete_count == 0 {
        bag.push_boxed(Diagnostic::project_config(
            "E-PY-ABI-UNSUPPORTED",
            format!("Python extension module `{mod_name}` defines zero AOT-exportable functions"),
            "add at least one typed scalar `def` function to build a CPython `.so` extension",
        ));
        return empty;
    }

    if fns.is_empty() && !strict_aot {
        // Non-strict LlvmIr on pure dynamic script: emit minimal verified module.
        let mut b = SsaModuleBuilder::new(&ctx.module.module_id, ctx.target_triple);
        b.set_source_file(&entry_path);
        return match verify_ssa(b.finish()) {
            Ok(v) => LoweredOutput {
                ssa_modules: vec![v],
                extra_link_libs: Vec::new(),
                extra_link_args: Vec::new(),
                has_entry_main: false,
            },
            Err(eb) => {
                bag.merge(eb);
                empty
            }
        };
    }

    // Validate bodies and determine transitive fallibility.
    let mut fn_sigs: BTreeMap<String, (Vec<ScalarTy>, ScalarTy)> = BTreeMap::new();
    for f in &fns {
        fn_sigs.insert(
            f.name.clone(),
            (f.params.iter().map(|(_, t)| *t).collect(), f.ret),
        );
    }

    let mut fallible: BTreeSet<String> = BTreeSet::new();
    let mut call_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in &fns {
        if f.is_extern_stub {
            continue;
        }
        let math_ok = f.math_imported
            && !f.params.iter().any(|(p, _)| p == "math")
            && !body_binds_name(f.body, "math");
        let pow_builtin_ok = !fn_sigs.contains_key("pow")
            && !f.params.iter().any(|(p, _)| p == "pow")
            && !body_binds_name(f.body, "pow");
        let mut info = BodyScan::default();
        let mut known_tys = BTreeMap::new();
        for (pname, pty) in &f.params {
            known_tys.insert(pname.clone(), *pty);
        }
        collect_local_tys(f.body, &fn_sigs, math_ok, pow_builtin_ok, &mut known_tys);
        scan_stmts_fallible(
            f.body,
            &fn_sigs,
            &known_tys,
            f.ret,
            math_ok,
            pow_builtin_ok,
            &mut info,
        );
        if info.direct_fallible {
            fallible.insert(f.name.clone());
        }
        call_edges.insert(f.name.clone(), info.callees);
    }
    loop {
        let mut changed = false;
        for (caller, callees) in &call_edges {
            if fallible.contains(caller) {
                continue;
            }
            if callees.iter().any(|c| fallible.contains(c)) {
                fallible.insert(caller.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut b = SsaModuleBuilder::new(&ctx.module.module_id, ctx.target_triple);
    b.set_source_file(&entry_path);

    let mut lowerer = AotLowerer {
        b,
        fn_sigs,
        fallible,
        impl_ids: BTreeMap::new(),
        export_ids: BTreeMap::new(),
        extern_spans: BTreeMap::new(),
        fn_spans: BTreeMap::new(),
        pow_id: None,
        libm_unary_ids: BTreeMap::new(),
        used_libm: false,
        str_counter: 0,
        str_globals: BTreeMap::new(),
        exc_globals: BTreeMap::new(),
        none_struct: None,
        py_obj_ty: None,
        py_err_set_string: None,
        has_entry_main: false,
    };

    // Declare extern stubs and pre-declare concrete functions so recursion and forward calls work.
    for f in &fns {
        if f.is_extern_stub {
            let p_tys: Vec<TypeId> = f.params.iter().map(|(_, t)| t.to_ssa()).collect();
            let id =
                lowerer
                    .b
                    .declare_function(&f.name, CallingConv::C, p_tys, f.ret.to_ssa(), false);
            lowerer.impl_ids.insert(f.name.clone(), id);
            lowerer.extern_spans.insert(id, f.span.clone());
        }
    }

    // Reserve function slots ahead of body lowering by recording signatures (actual bodies finish in order).
    // Note: SsaModuleBuilder only allocates FuncId on finish_function/declare_function; emit non-recursive
    // or forward calls cleanly via a two-phase declaration table? Wait: SsaModuleBuilder checks
    // duplicates in linker, not builder — we can emit bodies using placeholder FuncIds? NO!
    // SsaFunction arenas allocate sequential FuncIds. Let's allocate placeholder slots in `data.functions`
    // by inserting into a temporary Vec and swapping after building!
    // Even simpler: pre-allocate FuncId entries inside SsaModuleBuilder via finish_function of empty stub
    // isn't clean; instead, call `build_lowered_functions` with an `SsaModule` mutator after `finish()`.
    let mut lowered_defs: Vec<(String, utiny_ir::ssa::FuncId, SourceSpan)> = Vec::new();
    let emit_stubs_only = false;
    let _ = emit_stubs_only;

    // Pre-allocate FuncIds in deterministic order so mutual recursion and forward calls resolve directly.
    let mut mod_data = lowerer.b.finish().into_data();
    for f in &fns {
        if f.is_extern_stub {
            continue;
        }
        let is_fall = lowerer.fallible.contains(&f.name);
        if is_fall {
            let mut impl_params = Vec::with_capacity(f.params.len() + 1);
            for (pn, pt) in &f.params {
                impl_params.push((pn.as_str(), pt.to_ssa()));
            }
            impl_params.push(("__err_out", SsaTypeTable::PTR));
            let id = alloc_placeholder_func(
                &mut mod_data,
                &format!("__utiny_py_impl_{}", f.name),
                Linkage::Internal,
                &impl_params,
                f.ret.to_ssa(),
                Some(f.span.clone()),
            );
            lowerer.impl_ids.insert(f.name.clone(), id);
            lowerer.fn_spans.insert(id, f.span.clone());

            let exp_link = export_linkage(&f.name);
            if exp_link == Linkage::External {
                let c_params: Vec<(&str, TypeId)> = f
                    .params
                    .iter()
                    .map(|(pn, pt)| (pn.as_str(), pt.to_ssa()))
                    .collect();
                let eid = alloc_placeholder_func(
                    &mut mod_data,
                    &f.name,
                    exp_link,
                    &c_params,
                    f.ret.to_ssa(),
                    Some(f.span.clone()),
                );
                lowerer.export_ids.insert(f.name.clone(), eid);
            }
        } else {
            let exp_link = export_linkage(&f.name);
            let c_params: Vec<(&str, TypeId)> = f
                .params
                .iter()
                .map(|(pn, pt)| (pn.as_str(), pt.to_ssa()))
                .collect();
            let id = alloc_placeholder_func(
                &mut mod_data,
                &f.name,
                exp_link,
                &c_params,
                f.ret.to_ssa(),
                Some(f.span.clone()),
            );
            lowerer.impl_ids.insert(f.name.clone(), id);
            lowerer.export_ids.insert(f.name.clone(), id);
            lowerer.fn_spans.insert(id, f.span.clone());
        }
    }
    lowerer.b = SsaModuleBuilder::new(&ctx.module.module_id, ctx.target_triple);
    // Replace builder internals safely by rebuilding through finish/from_data at the end;
    // keep mod_data directly in our helper!
    let mut final_data = mod_data;
    // Attach extern spans.
    for (fid, span) in &lowerer.extern_spans {
        if let Some(f) = final_data.functions.get_mut(fid.0) {
            f.span = Some(span.clone());
        }
    }

    // Emit concrete function bodies into their pre-allocated FuncId slots.
    for f in &fns {
        if f.is_extern_stub {
            continue;
        }
        let is_fall = lowerer.fallible.contains(&f.name);
        let impl_id = lowerer.impl_ids[&f.name];
        let fc = FuncEmitCtx::new(&mut final_data, &mut lowerer, f, is_fall, bag);
        let built = fc.emit_body();
        if let Some(built_fn) = built {
            if let Some(slot) = final_data.functions.get_mut(impl_id.0) {
                *slot = built_fn;
            }
            lowered_defs.push((f.name.clone(), impl_id, f.span.clone()));
        }
        if is_fall {
            if let Some(&eid) = lowerer.export_ids.get(&f.name) {
                let wrap = emit_c_abi_wrapper(&f.name, &f.params, f.ret, impl_id, f.span.clone());
                if let Some(slot) = final_data.functions.get_mut(eid.0) {
                    *slot = wrap;
                }
            }
        }
    }

    if bag.has_errors() {
        return empty;
    }

    let mut extra_link_libs = Vec::new();
    let mut extra_link_args = Vec::new();
    if lowerer.used_libm {
        extra_link_libs.push("m".to_owned());
    }

    // Emit CPython 3.12 extension glue for SharedLib.
    if ctx.build_kind == BridgeBuildKind::SharedLib {
        emit_cpython_module_glue(&mut final_data, &mut lowerer, &mod_name, &fns);
        if cfg!(target_os = "macos") {
            extra_link_args.push("-undefined".to_owned());
            extra_link_args.push("dynamic_lookup".to_owned());
        } else {
            extra_link_args.push("-Wl,--allow-shlib-undefined".to_owned());
        }
    }

    let module = SsaModule::from_data(final_data);
    match verify_ssa(module) {
        Ok(verified) => LoweredOutput {
            ssa_modules: vec![verified],
            extra_link_libs,
            extra_link_args,
            has_entry_main: lowerer.has_entry_main,
        },
        Err(eb) => {
            bag.merge(eb);
            empty
        }
    }
}

fn check_host_target_compat(triple: &str, bag: &mut DiagnosticBag) -> bool {
    let lower = triple.to_ascii_lowercase();
    if lower.contains("wasm") {
        bag.push_boxed(Diagnostic::project_config(
            "E-PY-ABI-UNSUPPORTED",
            format!("Python C-API target `{triple}` is not supported on wasm targets"),
            "compile Python extensions/executables for the host native target",
        ));
        return false;
    }
    let host_arch = std::env::consts::ARCH;
    let host_os = std::env::consts::OS;
    let arch_ok = if host_arch == "x86_64" {
        lower.starts_with("x86_64") || lower.starts_with("amd64")
    } else if host_arch == "aarch64" {
        lower.starts_with("aarch64") || lower.starts_with("arm64")
    } else {
        lower.starts_with(host_arch)
    };
    let os_ok = if host_os == "macos" {
        lower.contains("darwin") || lower.contains("apple")
    } else {
        lower.contains(host_os)
    };
    if !arch_ok || !os_ok {
        bag.push_boxed(Diagnostic::project_config(
            "E-ABI-TARGET-UNSUPPORTED",
            format!(
                "requested target `{triple}` does not match host `{host_arch}-{host_os}` required for CPython 3.12 ABI linking"
            ),
            "target the host architecture and OS when linking against host `libpython`",
        ));
        return false;
    }
    true
}

fn pick_entry_py_file(py_files: &[(String, String)]) -> Option<String> {
    for pref in ["main.py", "__main__.py"] {
        if let Some((p, _)) = py_files
            .iter()
            .find(|(p, _)| p == pref || p.ends_with(&format!("/{pref}")))
        {
            return Some(p.clone());
        }
    }
    py_files
        .iter()
        .find(|(p, _)| !p.ends_with("__init__.py"))
        .or_else(|| py_files.first())
        .map(|(p, _)| p.clone())
}

fn is_valid_py_mod_name(s: &str) -> bool {
    utiny_bridge_kit::is_valid_c_ident(s) && !s.starts_with("__utiny_")
}

fn export_linkage(name: &str) -> Linkage {
    if name == "main"
        || name.starts_with("PyInit_")
        || C_KEYWORDS.contains(&name)
        || !utiny_bridge_kit::is_valid_c_ident(name)
        || utiny_bridge_kit::is_reserved_abi_prefix(name)
    {
        Linkage::Internal
    } else {
        Linkage::External
    }
}

fn is_skippable_top_stmt(
    stmt: &Value,
    is_first: bool,
    known_mod_files: &BTreeSet<String>,
    cur_file: &str,
) -> bool {
    match node_tag(stmt) {
        "Pass" => true,
        "Expr" => {
            let Some(val) = stmt.get("value") else {
                return false;
            };
            if node_tag(val) != "Constant" {
                return false;
            }
            let kind = val.pointer("/value/_c").and_then(Value::as_str);
            kind == Some("ellipsis") || (is_first && kind == Some("str"))
        }
        "Import" => stmt
            .get("names")
            .and_then(Value::as_array)
            .is_some_and(|ns| {
                ns.iter().all(|a| {
                    let nm = a.get("name").and_then(Value::as_str).unwrap_or("");
                    nm == "typing"
                        || (nm == "math" && a.get("asname").is_none_or(Value::is_null))
                        || {
                            let imp = crate::ScannedImport {
                                level: 0,
                                module: Some(nm.to_owned()),
                                names: Vec::new(),
                            };
                            crate::resolve_workspace_import(cur_file, &imp, known_mod_files)
                                .is_some()
                        }
                })
            }),
        "ImportFrom" => {
            let mod_nm = stmt.get("module").and_then(Value::as_str).unwrap_or("");
            if matches!(mod_nm, "__future__" | "typing") {
                return true;
            }
            let level = stmt.get("level").and_then(Value::as_u64).unwrap_or(0) as usize;
            let names = stmt
                .get("names")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.get("name").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let imp = crate::ScannedImport {
                level,
                module: stmt
                    .get("module")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                names,
            };
            crate::resolve_workspace_import(cur_file, &imp, known_mod_files).is_some()
        }
        "If" => {
            let Some(test) = stmt.get("test") else {
                return false;
            };
            match node_tag(test) {
                "Name" => test.get("id").and_then(Value::as_str) == Some("TYPE_CHECKING"),
                "Attribute" => test.get("attr").and_then(Value::as_str) == Some("TYPE_CHECKING"),
                _ => false,
            }
        }
        _ => false,
    }
}

fn is_plain_math_import(stmt: &Value) -> bool {
    node_tag(stmt) == "Import"
        && stmt
            .get("names")
            .and_then(Value::as_array)
            .is_some_and(|ns| {
                ns.iter().any(|a| {
                    a.get("name").and_then(Value::as_str) == Some("math")
                        && a.get("asname").is_none_or(Value::is_null)
                })
            })
}

fn body_binds_name(stmts: &[Value], target: &str) -> bool {
    for stmt in stmts {
        match node_tag(stmt) {
            "Assign"
                if stmt
                    .get("targets")
                    .and_then(Value::as_array)
                    .is_some_and(|ts| {
                        ts.iter().any(|t| {
                            node_tag(t) == "Name"
                                && t.get("id").and_then(Value::as_str) == Some(target)
                        })
                    }) =>
            {
                return true;
            }
            "AnnAssign" | "AugAssign" | "For"
                if stmt.get("target").is_some_and(|t| {
                    node_tag(t) == "Name" && t.get("id").and_then(Value::as_str) == Some(target)
                }) =>
            {
                return true;
            }
            _ => {}
        }
        for key in ["body", "orelse"] {
            if let Some(sub) = stmt.get(key).and_then(Value::as_array) {
                if body_binds_name(sub, target) {
                    return true;
                }
            }
        }
    }
    false
}

fn parse_aot_func_def<'a>(
    stmt: &'a Value,
    span: SourceSpan,
    is_mixed: bool,
    math_imported: bool,
) -> Result<FnDef<'a>, String> {
    let name = stmt
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing function name".to_owned())?
        .to_owned();
    if stmt
        .get("decorator_list")
        .and_then(Value::as_array)
        .is_some_and(|d| !d.is_empty())
    {
        return Err("decorators are not supported in AOT functions".to_owned());
    }
    let args = stmt
        .get("args")
        .ok_or_else(|| "missing parameter list".to_owned())?;
    if args.get("vararg").is_some_and(|v| !v.is_null())
        || args.get("kwarg").is_some_and(|v| !v.is_null())
        || args
            .get("kwonlyargs")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        || args
            .get("defaults")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
    {
        return Err("varargs, keyword-only args, and defaults are unsupported in AOT".to_owned());
    }
    let mut params = Vec::new();
    for key in ["posonlyargs", "args"] {
        if let Some(arr) = args.get(key).and_then(Value::as_array) {
            for arg in arr {
                let pname = arg
                    .get("arg")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing parameter name".to_owned())?;
                let ann = arg
                    .get("annotation")
                    .filter(|v| !v.is_null())
                    .ok_or_else(|| format!("parameter `{pname}` requires a scalar annotation"))?;
                let sty = ScalarTy::parse_ann(ann)
                    .filter(|t| *t != ScalarTy::Void)
                    .ok_or_else(|| {
                        format!("parameter `{pname}` must be `int`, `float`, or `bool`")
                    })?;
                params.push((pname.to_owned(), sty));
            }
        }
    }
    let ret = match stmt.get("returns").filter(|v| !v.is_null()) {
        Some(r) => ScalarTy::parse_ann(r)
            .ok_or_else(|| "return type must be `int`, `float`, `bool`, or `None`".to_owned())?,
        None => return Err("return annotation is required in AOT functions".to_owned()),
    };
    let body = stmt
        .get("body")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let is_extern_stub = is_ellipsis_stub(body);
    if is_extern_stub && !is_mixed {
        return Err("PEP 484 `...` extern stub requires a mixed C+Python workspace".to_owned());
    }
    Ok(FnDef {
        name,
        params,
        ret,
        is_extern_stub,
        math_imported,
        body,
        span,
    })
}

fn is_ellipsis_stub(body: &[Value]) -> bool {
    let mut iter = body.iter().peekable();
    if let Some(first) = iter.peek() {
        if node_tag(first) == "Expr"
            && first.get("value").is_some_and(|v| {
                node_tag(v) == "Constant"
                    && v.pointer("/value/_c").and_then(Value::as_str) == Some("str")
            })
        {
            iter.next();
        }
    }
    let rest: Vec<&Value> = iter.collect();
    rest.len() == 1
        && node_tag(rest[0]) == "Expr"
        && rest[0].get("value").is_some_and(|v| {
            node_tag(v) == "Constant"
                && v.pointer("/value/_c").and_then(Value::as_str) == Some("ellipsis")
        })
}

#[derive(Default)]
struct BodyScan {
    direct_fallible: bool,
    callees: BTreeSet<String>,
}

pub(super) fn promote_pair(a: ScalarTy, b: ScalarTy) -> ScalarTy {
    if a == ScalarTy::Float || b == ScalarTy::Float {
        ScalarTy::Float
    } else if a == ScalarTy::Int || b == ScalarTy::Int {
        ScalarTy::Int
    } else {
        a
    }
}

pub(super) fn infer_scalar_ty_with(
    expr: &Value,
    sigs: &BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    math_ok: bool,
    pow_builtin_ok: bool,
    var_ty: &impl Fn(&str) -> Option<ScalarTy>,
) -> Option<ScalarTy> {
    match node_tag(expr) {
        "Constant" => match expr.pointer("/value/_c").and_then(Value::as_str)? {
            "int" => Some(ScalarTy::Int),
            "float" => Some(ScalarTy::Float),
            "bool" => Some(ScalarTy::Bool),
            "none" => Some(ScalarTy::Void),
            _ => None,
        },
        "Name" => var_ty(expr.get("id").and_then(Value::as_str)?),
        "UnaryOp" => {
            if expr.get("op").map(node_tag) == Some("Not") {
                Some(ScalarTy::Bool)
            } else {
                infer_scalar_ty_with(expr.get("operand")?, sigs, math_ok, pow_builtin_ok, var_ty)
            }
        }
        "BinOp" => {
            let op = expr.get("op").map(node_tag)?;
            let l = infer_scalar_ty_with(expr.get("left")?, sigs, math_ok, pow_builtin_ok, var_ty)?;
            let r =
                infer_scalar_ty_with(expr.get("right")?, sigs, math_ok, pow_builtin_ok, var_ty)?;
            if op == "Div"
                || (op == "Pow" && const_i64(expr.get("right")?).is_some_and(|n| n < 0))
                || l == ScalarTy::Float
                || r == ScalarTy::Float
            {
                Some(ScalarTy::Float)
            } else {
                Some(ScalarTy::Int)
            }
        }
        "Compare" => Some(ScalarTy::Bool),
        "BoolOp" => {
            let vs = expr.get("values").and_then(Value::as_array)?;
            let mut acc = infer_scalar_ty_with(vs.first()?, sigs, math_ok, pow_builtin_ok, var_ty)?;
            for v in vs.iter().skip(1) {
                let vt = infer_scalar_ty_with(v, sigs, math_ok, pow_builtin_ok, var_ty)?;
                acc = promote_pair(acc, vt);
            }
            Some(acc)
        }
        "IfExp" => {
            let t = infer_scalar_ty_with(expr.get("body")?, sigs, math_ok, pow_builtin_ok, var_ty)?;
            let e =
                infer_scalar_ty_with(expr.get("orelse")?, sigs, math_ok, pow_builtin_ok, var_ty)?;
            Some(promote_pair(t, e))
        }
        "Call" => {
            let func = expr.get("func")?;
            if node_tag(func) == "Attribute" {
                if math_ok
                    && func.get("value").is_some_and(|b| {
                        node_tag(b) == "Name" && b.get("id").and_then(Value::as_str) == Some("math")
                    })
                {
                    return match func.get("attr").and_then(Value::as_str)? {
                        "sqrt" | "fabs" | "sin" | "cos" => Some(ScalarTy::Float),
                        "floor" | "ceil" => Some(ScalarTy::Int),
                        _ => None,
                    };
                }
                return None;
            }
            let nm = func.get("id")?.as_str()?;
            match nm {
                "int" => Some(ScalarTy::Int),
                "float" => Some(ScalarTy::Float),
                "bool" => Some(ScalarTy::Bool),
                "abs" => infer_scalar_ty_with(
                    expr.get("args")?.as_array()?.first()?,
                    sigs,
                    math_ok,
                    pow_builtin_ok,
                    var_ty,
                ),
                "pow" if pow_builtin_ok => {
                    let args = expr.get("args")?.as_array()?;
                    if args.len() != 2 {
                        return None;
                    }
                    let l = infer_scalar_ty_with(&args[0], sigs, math_ok, pow_builtin_ok, var_ty)?;
                    let r = infer_scalar_ty_with(&args[1], sigs, math_ok, pow_builtin_ok, var_ty)?;
                    if const_i64(&args[1]).is_some_and(|n| n < 0)
                        || l == ScalarTy::Float
                        || r == ScalarTy::Float
                    {
                        Some(ScalarTy::Float)
                    } else {
                        Some(ScalarTy::Int)
                    }
                }
                "min" | "max" => {
                    let args = expr.get("args")?.as_array()?;
                    let mut acc =
                        infer_scalar_ty_with(args.first()?, sigs, math_ok, pow_builtin_ok, var_ty)?;
                    for a in args.iter().skip(1) {
                        let at = infer_scalar_ty_with(a, sigs, math_ok, pow_builtin_ok, var_ty)?;
                        acc = promote_pair(acc, at);
                    }
                    Some(acc)
                }
                other => sigs.get(other).map(|(_, r)| *r),
            }
        }
        _ => None,
    }
}

fn collect_local_tys(
    stmts: &[Value],
    sigs: &BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    math_ok: bool,
    pow_builtin_ok: bool,
    known_tys: &mut BTreeMap<String, ScalarTy>,
) {
    for stmt in stmts {
        match node_tag(stmt) {
            "AnnAssign" => {
                if let (Some(target), Some(ann)) = (stmt.get("target"), stmt.get("annotation")) {
                    if node_tag(target) == "Name" {
                        if let (Some(nm), Some(ty)) = (
                            target.get("id").and_then(Value::as_str),
                            ScalarTy::parse_ann(ann).filter(|t| *t != ScalarTy::Void),
                        ) {
                            known_tys.entry(nm.to_owned()).or_insert(ty);
                        }
                    }
                }
            }
            "Assign" => {
                if let (Some(ts), Some(val)) = (
                    stmt.get("targets").and_then(Value::as_array),
                    stmt.get("value"),
                ) {
                    if ts.len() == 1 && node_tag(&ts[0]) == "Name" {
                        if let Some(nm) = ts[0].get("id").and_then(Value::as_str) {
                            if !known_tys.contains_key(nm) {
                                if let Some(ty) = infer_scalar_ty_with(
                                    val,
                                    sigs,
                                    math_ok,
                                    pow_builtin_ok,
                                    &|id| known_tys.get(id).copied(),
                                )
                                .filter(|t| *t != ScalarTy::Void)
                                {
                                    known_tys.insert(nm.to_owned(), ty);
                                } else if expr_may_be_float(val, sigs, known_tys) {
                                    known_tys.insert(nm.to_owned(), ScalarTy::Float);
                                }
                            }
                        }
                    }
                }
            }
            "For" => {
                if let Some(nm) = stmt
                    .get("target")
                    .filter(|t| node_tag(t) == "Name")
                    .and_then(|t| t.get("id"))
                    .and_then(Value::as_str)
                {
                    if nm != "_" {
                        known_tys.entry(nm.to_owned()).or_insert(ScalarTy::Int);
                    }
                }
                for key in ["body", "orelse"] {
                    if let Some(arr) = stmt.get(key).and_then(Value::as_array) {
                        collect_local_tys(arr, sigs, math_ok, pow_builtin_ok, known_tys);
                    }
                }
            }
            "If" | "While" => {
                for key in ["body", "orelse"] {
                    if let Some(arr) = stmt.get(key).and_then(Value::as_array) {
                        collect_local_tys(arr, sigs, math_ok, pow_builtin_ok, known_tys);
                    }
                }
            }
            _ => {}
        }
    }
}

fn expr_may_be_float(
    v: &Value,
    sigs: &BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    known_tys: &BTreeMap<String, ScalarTy>,
) -> bool {
    match node_tag(v) {
        "Constant" => v.pointer("/value/_c").and_then(Value::as_str) == Some("float"),
        "Name" => v
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|nm| known_tys.get(nm) == Some(&ScalarTy::Float)),
        "UnaryOp" => {
            v.get("op").map(node_tag) != Some("Not")
                && v.get("operand")
                    .is_some_and(|op| expr_may_be_float(op, sigs, known_tys))
        }
        "BinOp" => {
            let op = v.get("op").map(node_tag).unwrap_or("");
            op == "Div"
                || (op == "Pow" && v.get("right").and_then(const_i64).is_some_and(|n| n < 0))
                || v.get("left")
                    .is_some_and(|l| expr_may_be_float(l, sigs, known_tys))
                || v.get("right")
                    .is_some_and(|r| expr_may_be_float(r, sigs, known_tys))
        }
        "BoolOp" => v
            .get("values")
            .and_then(Value::as_array)
            .is_some_and(|vals| {
                vals.iter()
                    .any(|item| expr_may_be_float(item, sigs, known_tys))
            }),
        "IfExp" => {
            v.get("body")
                .is_some_and(|b| expr_may_be_float(b, sigs, known_tys))
                || v.get("orelse")
                    .is_some_and(|e| expr_may_be_float(e, sigs, known_tys))
        }
        "Call" => {
            let Some(func) = v.get("func") else {
                return false;
            };
            if node_tag(func) == "Name" {
                let Some(nm) = func.get("id").and_then(Value::as_str) else {
                    return false;
                };
                match nm {
                    "float" => true,
                    "int" | "bool" => false,
                    "abs" => v
                        .get("args")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .is_some_and(|a| expr_may_be_float(a, sigs, known_tys)),
                    "min" | "max" | "pow" => {
                        v.get("args").and_then(Value::as_array).is_some_and(|args| {
                            args.iter().any(|a| expr_may_be_float(a, sigs, known_tys))
                        })
                    }
                    _ => sigs.get(nm).is_some_and(|(_, r)| *r == ScalarTy::Float),
                }
            } else if node_tag(func) == "Attribute" {
                !matches!(
                    func.get("attr").and_then(Value::as_str),
                    Some("floor" | "ceil")
                )
            } else {
                true
            }
        }
        _ => false,
    }
}

fn scan_stmts_fallible(
    stmts: &[Value],
    sigs: &BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    known_tys: &BTreeMap<String, ScalarTy>,
    ret_ty: ScalarTy,
    math_ok: bool,
    pow_builtin_ok: bool,
    out: &mut BodyScan,
) {
    for s in stmts {
        scan_value_fallible(s, sigs, known_tys, ret_ty, math_ok, pow_builtin_ok, out);
    }
}

fn scan_value_fallible(
    v: &Value,
    sigs: &BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    known_tys: &BTreeMap<String, ScalarTy>,
    ret_ty: ScalarTy,
    math_ok: bool,
    pow_builtin_ok: bool,
    out: &mut BodyScan,
) {
    match node_tag(v) {
        "Return" if ret_ty == ScalarTy::Int => {
            if let Some(val) = v.get("value") {
                if !is_safe_floor_ceil_lit(val) && expr_may_be_float(val, sigs, known_tys) {
                    out.direct_fallible = true;
                }
            }
        }
        "AnnAssign" => {
            if let (Some(ann), Some(val)) = (v.get("annotation"), v.get("value")) {
                if ScalarTy::parse_ann(ann) == Some(ScalarTy::Int)
                    && !is_safe_floor_ceil_lit(val)
                    && expr_may_be_float(val, sigs, known_tys)
                {
                    out.direct_fallible = true;
                }
            }
        }
        "Assign" => {
            if let (Some(ts), Some(val)) =
                (v.get("targets").and_then(Value::as_array), v.get("value"))
            {
                if ts.len() == 1 && node_tag(&ts[0]) == "Name" {
                    if let Some(nm) = ts[0].get("id").and_then(Value::as_str) {
                        if known_tys.get(nm) == Some(&ScalarTy::Int)
                            && !is_safe_floor_ceil_lit(val)
                            && expr_may_be_float(val, sigs, known_tys)
                        {
                            out.direct_fallible = true;
                        }
                    }
                }
            }
        }
        "BinOp" => {
            let op = v.get("op").map(node_tag).unwrap_or("");
            let rhs = v.get("right");
            match op {
                "Div" if !rhs.is_some_and(is_nonzero_numeric_lit) => out.direct_fallible = true,
                "FloorDiv" | "Mod" if !rhs.is_some_and(is_safe_int_divisor_lit) => {
                    out.direct_fallible = true;
                }
                "LShift" | "RShift" | "Pow"
                    if !rhs.is_some_and(|r| const_i64(r).is_some_and(|n| n >= 0)) =>
                {
                    out.direct_fallible = true;
                }
                _ => {}
            }
        }
        "AugAssign" => {
            let op = v.get("op").map(node_tag).unwrap_or("");
            let rhs = v.get("value");
            match op {
                "Div" if !rhs.is_some_and(is_nonzero_numeric_lit) => out.direct_fallible = true,
                "FloorDiv" | "Mod" if !rhs.is_some_and(is_safe_int_divisor_lit) => {
                    out.direct_fallible = true;
                }
                "LShift" | "RShift"
                    if !rhs.is_some_and(|r| const_i64(r).is_some_and(|n| n >= 0)) =>
                {
                    out.direct_fallible = true;
                }
                "Pow" if !rhs.is_some_and(|r| const_i64(r).is_some_and(|n| n >= 0)) => {
                    out.direct_fallible = true;
                }
                _ => {}
            }
            if let (Some(target), Some(rhs)) = (v.get("target"), rhs) {
                if node_tag(target) == "Name" {
                    if let Some(nm) = target.get("id").and_then(Value::as_str) {
                        if known_tys.get(nm) == Some(&ScalarTy::Int)
                            && !is_safe_floor_ceil_lit(rhs)
                            && expr_may_be_float(rhs, sigs, known_tys)
                        {
                            out.direct_fallible = true;
                        }
                    }
                }
            }
        }
        "Call" => {
            if let Some(func) = v.get("func") {
                if node_tag(func) == "Name" {
                    if let Some(nm) = func.get("id").and_then(Value::as_str) {
                        if nm == "range" {
                            if let Some(args) = v.get("args").and_then(Value::as_array) {
                                if args.len() == 3 && !is_nonzero_numeric_lit(&args[2]) {
                                    out.direct_fallible = true;
                                }
                            }
                        } else if nm == "int" {
                            if let Some(args) = v.get("args").and_then(Value::as_array) {
                                if args.len() == 1 && !is_safe_floor_ceil_lit(&args[0]) {
                                    out.direct_fallible = true;
                                }
                            }
                        } else if nm == "pow" && pow_builtin_ok {
                            if let Some(args) = v.get("args").and_then(Value::as_array) {
                                if args.len() == 2 && !const_i64(&args[1]).is_some_and(|n| n >= 0) {
                                    out.direct_fallible = true;
                                }
                            }
                        } else if let Some((param_tys, _)) = sigs.get(nm) {
                            if let Some(args) = v.get("args").and_then(Value::as_array) {
                                for (arg, &pty) in args.iter().zip(param_tys.iter()) {
                                    if pty == ScalarTy::Int
                                        && !is_safe_floor_ceil_lit(arg)
                                        && expr_may_be_float(arg, sigs, known_tys)
                                    {
                                        out.direct_fallible = true;
                                    }
                                }
                            }
                            out.callees.insert(nm.to_owned());
                        }
                    }
                } else if math_ok
                    && node_tag(func) == "Attribute"
                    && func.get("value").is_some_and(|base| {
                        node_tag(base) == "Name"
                            && base.get("id").and_then(Value::as_str) == Some("math")
                    })
                {
                    match func.get("attr").and_then(Value::as_str) {
                        Some("sqrt") => {
                            let nonneg =
                                v.get("args").and_then(Value::as_array).is_some_and(|args| {
                                    args.len() == 1 && is_nonneg_numeric_lit(&args[0])
                                });
                            if !nonneg {
                                out.direct_fallible = true;
                            }
                        }
                        Some("floor" | "ceil") => {
                            let safe =
                                v.get("args").and_then(Value::as_array).is_some_and(|args| {
                                    args.len() == 1 && is_safe_floor_ceil_lit(&args[0])
                                });
                            if !safe {
                                out.direct_fallible = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            if k == "_t" {
                continue;
            }
            if val.is_object() {
                scan_value_fallible(val, sigs, known_tys, ret_ty, math_ok, pow_builtin_ok, out);
            } else if let Some(arr) = val.as_array() {
                for item in arr {
                    scan_value_fallible(
                        item,
                        sigs,
                        known_tys,
                        ret_ty,
                        math_ok,
                        pow_builtin_ok,
                        out,
                    );
                }
            }
        }
    }
}

pub(super) fn const_i64(v: &Value) -> Option<i64> {
    if node_tag(v) == "UnaryOp" && v.get("op").map(node_tag) == Some("USub") {
        let inner = v.get("operand")?;
        if inner.pointer("/value/_c").and_then(Value::as_str) == Some("int") {
            let s = inner.pointer("/value/v")?.as_str()?;
            return format!("-{s}").parse::<i64>().ok();
        }
    }
    if node_tag(v) == "Constant" {
        match v.pointer("/value/_c").and_then(Value::as_str) {
            Some("int") => v.pointer("/value/v")?.as_str()?.parse::<i64>().ok(),
            Some("bool") => Some(i64::from(v.pointer("/value/v")?.as_bool()?)),
            _ => None,
        }
    } else {
        None
    }
}

pub(super) fn const_f64(v: &Value) -> Option<f64> {
    if node_tag(v) == "UnaryOp" && v.get("op").map(node_tag) == Some("USub") {
        return const_f64(v.get("operand")?).map(|x| -x);
    }
    if node_tag(v) == "Constant" && v.pointer("/value/_c").and_then(Value::as_str) == Some("float")
    {
        return v.pointer("/value/v")?.as_str()?.parse::<f64>().ok();
    }
    None
}

pub(super) fn is_nonzero_numeric_lit(v: &Value) -> bool {
    const_i64(v).is_some_and(|n| n != 0) || const_f64(v).is_some_and(|f| f != 0.0)
}

pub(super) fn is_nonneg_numeric_lit(v: &Value) -> bool {
    const_i64(v).is_some_and(|n| n >= 0) || const_f64(v).is_some_and(|f| f >= 0.0)
}

pub(super) fn is_safe_floor_ceil_lit(v: &Value) -> bool {
    const_i64(v).is_some()
        || const_f64(v).is_some_and(|f| {
            f.is_finite() && (-9223372036854775808.0..9223372036854775808.0).contains(&f)
        })
}

pub(super) fn is_safe_int_divisor_lit(v: &Value) -> bool {
    const_i64(v).is_some_and(|n| n != 0 && n != -1) || const_f64(v).is_some_and(|f| f != 0.0)
}

fn alloc_placeholder_func(
    data: &mut utiny_ir::ssa::SsaModuleData,
    name: &str,
    linkage: Linkage,
    params: &[(&str, TypeId)],
    ret_ty: TypeId,
    span: Option<SourceSpan>,
) -> FuncId {
    let mut b = SsaModuleBuilder::new("", "");
    let mut fb = b.begin_function(
        name,
        linkage,
        CallingConv::C,
        params.to_vec(),
        ret_ty,
        false,
    );
    let entry = fb.new_block("entry");
    fb.set_entry(entry);
    fb.terminate(entry, Term::Unreachable);
    b.finish_function(fb);
    let mut func = b
        .finish()
        .into_data()
        .functions
        .iter()
        .next()
        .unwrap()
        .1
        .clone();
    func.span = span;
    FuncId(data.functions.alloc(func))
}

pub(super) struct AotLowerer {
    b: SsaModuleBuilder,
    pub(super) fn_sigs: BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    pub(super) fallible: BTreeSet<String>,
    pub(super) impl_ids: BTreeMap<String, FuncId>,
    export_ids: BTreeMap<String, FuncId>,
    extern_spans: BTreeMap<FuncId, SourceSpan>,
    fn_spans: BTreeMap<FuncId, SourceSpan>,
    pow_id: Option<FuncId>,
    libm_unary_ids: BTreeMap<&'static str, FuncId>,
    used_libm: bool,
    str_counter: usize,
    str_globals: BTreeMap<Vec<u8>, GlobalId>,
    pub(super) exc_globals: BTreeMap<&'static str, GlobalId>,
    pub(super) none_struct: Option<GlobalId>,
    pub(super) py_obj_ty: Option<TypeId>,
    pub(super) py_err_set_string: Option<FuncId>,
    has_entry_main: bool,
}

impl AotLowerer {
    pub(super) fn intern_cstr(
        &mut self,
        data: &mut utiny_ir::ssa::SsaModuleData,
        text: &str,
    ) -> GlobalId {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        if let Some(&gid) = self.str_globals.get(&bytes) {
            return gid;
        }
        let arr_ty = data.types.intern(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: bytes.len() as u64,
        });
        let name = format!("__utiny_py_str_{}", self.str_counter);
        self.str_counter += 1;
        let gid = GlobalId(data.globals.alloc(GlobalData {
            name,
            ty: arr_ty,
            linkage: Linkage::Internal,
            is_const: true,
            align: 1,
            section: None,
            init: GlobalInit::Bytes(bytes.clone()),
            span: None,
        }));
        self.str_globals.insert(bytes, gid);
        gid
    }

    pub(super) fn ensure_pow(&mut self, data: &mut utiny_ir::ssa::SsaModuleData) -> FuncId {
        self.used_libm = true;
        if let Some(id) = self.pow_id {
            return id;
        }
        let id = declare_ext_fn(
            data,
            "pow",
            &[SsaTypeTable::F64, SsaTypeTable::F64],
            SsaTypeTable::F64,
            false,
        );
        self.pow_id = Some(id);
        id
    }

    pub(super) fn ensure_libm_unary(
        &mut self,
        data: &mut utiny_ir::ssa::SsaModuleData,
        name: &'static str,
    ) -> FuncId {
        self.used_libm = true;
        if let Some(&id) = self.libm_unary_ids.get(name) {
            return id;
        }
        let id = declare_ext_fn(data, name, &[SsaTypeTable::F64], SsaTypeTable::F64, false);
        self.libm_unary_ids.insert(name, id);
        id
    }

    pub(super) fn ensure_exc_global(
        &mut self,
        data: &mut utiny_ir::ssa::SsaModuleData,
        name: &'static str,
    ) -> GlobalId {
        if let Some(&gid) = self.exc_globals.get(name) {
            return gid;
        }
        let gid = GlobalId(data.globals.alloc(GlobalData {
            name: name.to_owned(),
            ty: SsaTypeTable::PTR,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 8,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        }));
        self.exc_globals.insert(name, gid);
        gid
    }

    pub(super) fn ensure_py_obj_ty(&mut self, data: &mut utiny_ir::ssa::SsaModuleData) -> TypeId {
        if let Some(ty) = self.py_obj_ty {
            return ty;
        }
        let ty = data.types.intern(SsaType::Struct {
            name: Some("PyObject".to_owned()),
            fields: vec![SsaTypeTable::I64, SsaTypeTable::PTR],
            packed: false,
        });
        self.py_obj_ty = Some(ty);
        ty
    }

    pub(super) fn ensure_none_struct(
        &mut self,
        data: &mut utiny_ir::ssa::SsaModuleData,
    ) -> GlobalId {
        if let Some(gid) = self.none_struct {
            return gid;
        }
        let ty = self.ensure_py_obj_ty(data);
        let gid = GlobalId(data.globals.alloc(GlobalData {
            name: "_Py_NoneStruct".to_owned(),
            ty,
            linkage: Linkage::ExternDecl,
            is_const: false,
            align: 8,
            section: None,
            init: GlobalInit::Extern,
            span: None,
        }));
        self.none_struct = Some(gid);
        gid
    }

    pub(super) fn ensure_py_err_set_string(
        &mut self,
        data: &mut utiny_ir::ssa::SsaModuleData,
    ) -> FuncId {
        if let Some(id) = self.py_err_set_string {
            return id;
        }
        let id = declare_ext_fn(
            data,
            "PyErr_SetString",
            &[SsaTypeTable::PTR, SsaTypeTable::PTR],
            SsaTypeTable::VOID,
            false,
        );
        self.py_err_set_string = Some(id);
        id
    }
}

pub(super) fn declare_ext_fn(
    data: &mut utiny_ir::ssa::SsaModuleData,
    name: &str,
    params: &[TypeId],
    ret_ty: TypeId,
    variadic: bool,
) -> FuncId {
    if let Some((raw_id, _)) = data.functions.iter().find(|(_, f)| f.name == name) {
        return FuncId(raw_id);
    }
    let mut b = SsaModuleBuilder::new("", "");
    b.declare_function(name, CallingConv::C, params.to_vec(), ret_ty, variadic);
    let func = b
        .finish()
        .into_data()
        .functions
        .iter()
        .next()
        .unwrap()
        .1
        .clone();
    FuncId(data.functions.alloc(func))
}
