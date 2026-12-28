//! Tier-1 SSA IR v3 AOT lowerer, CPython 3.12 extension glue emitter, and
//! standalone embedded Python executable builder for `utiny-bridge-python`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_spi::spi::{BridgeBuildKind, BridgeCompileContext};
use utiny_ir::ssa::{
    BinOp, BlockId, CallingConv, FCmpPred, FpCastOp, FuncBuilder, FuncId, GepIndex, GlobalData,
    GlobalId, GlobalInit, ICmpPred, Inst, Linkage, SsaModule, SsaModuleBuilder, SsaType,
    SsaTypeTable, SymbolRef, Term, TypeId, UnaryOp, ValueId, Verified, verify_ssa,
};

use crate::ast_bridge::{ParsedPyModule, node_tag, query_embed_ldflags};
use crate::diagnostics::ast_node_span;
use crate::normalize_slash;

const PYTHON_API_VERSION: u128 = 1013;
const METH_VARARGS: u128 = 1;

const ERR_ZERO_DIV: u128 = 1;
const ERR_VALUE: u128 = 2;
const ERR_OVERFLOW: u128 = 3;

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
enum ScalarTy {
    Int,
    Float,
    Bool,
    Void,
}

impl ScalarTy {
    fn to_ssa(self) -> TypeId {
        match self {
            ScalarTy::Int => SsaTypeTable::I64,
            ScalarTy::Float => SsaTypeTable::F64,
            ScalarTy::Bool => SsaTypeTable::I1,
            ScalarTy::Void => SsaTypeTable::VOID,
        }
    }

    fn align(self) -> u32 {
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
struct FnDef<'a> {
    name: String,
    params: Vec<(String, ScalarTy)>,
    ret: ScalarTy,
    is_extern_stub: bool,
    body: &'a [Value],
    span: SourceSpan,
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
                        "keep only typed scalar `def` declarations (and typing imports/docstrings) in AOT modules",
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
            match parse_aot_func_def(stmt, span.clone(), ctx.is_mixed) {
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
        let mut info = BodyScan::default();
        scan_stmts_fallible(f.body, &fn_sigs, &mut info);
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
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !s.starts_with("__utiny_")
}

fn export_linkage(name: &str) -> Linkage {
    if name == "main"
        || name.starts_with("PyInit_")
        || C_KEYWORDS.contains(&name)
        || !utiny_abi::is_valid_c_symbol(name)
        || utiny_abi::reserved_export_prefix(name).is_some()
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
                    nm == "typing" || {
                        let imp = crate::ScannedImport {
                            level: 0,
                            module: Some(nm.to_owned()),
                            names: Vec::new(),
                        };
                        crate::resolve_workspace_import(cur_file, &imp, known_mod_files).is_some()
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

fn parse_aot_func_def<'a>(
    stmt: &'a Value,
    span: SourceSpan,
    is_mixed: bool,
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

fn scan_stmts_fallible(
    stmts: &[Value],
    sigs: &BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    out: &mut BodyScan,
) {
    for s in stmts {
        scan_value_fallible(s, sigs, out);
    }
}

fn scan_value_fallible(
    v: &Value,
    sigs: &BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    out: &mut BodyScan,
) {
    match node_tag(v) {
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
        }
        "Call" => {
            if let Some(nm) = v
                .get("func")
                .filter(|f| node_tag(f) == "Name")
                .and_then(|f| f.get("id"))
                .and_then(Value::as_str)
            {
                if nm == "range" {
                    if let Some(args) = v.get("args").and_then(Value::as_array) {
                        if args.len() == 3 && !is_nonzero_numeric_lit(&args[2]) {
                            out.direct_fallible = true;
                        }
                    }
                } else if sigs.contains_key(nm) {
                    out.callees.insert(nm.to_owned());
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
                scan_value_fallible(val, sigs, out);
            } else if let Some(arr) = val.as_array() {
                for item in arr {
                    scan_value_fallible(item, sigs, out);
                }
            }
        }
    }
}

fn const_i64(v: &Value) -> Option<i64> {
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

fn const_f64(v: &Value) -> Option<f64> {
    if node_tag(v) == "UnaryOp" && v.get("op").map(node_tag) == Some("USub") {
        return const_f64(v.get("operand")?).map(|x| -x);
    }
    if node_tag(v) == "Constant" && v.pointer("/value/_c").and_then(Value::as_str) == Some("float")
    {
        return v.pointer("/value/v")?.as_str()?.parse::<f64>().ok();
    }
    None
}

fn is_nonzero_numeric_lit(v: &Value) -> bool {
    const_i64(v).is_some_and(|n| n != 0) || const_f64(v).is_some_and(|f| f != 0.0)
}

fn is_safe_int_divisor_lit(v: &Value) -> bool {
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

struct AotLowerer {
    b: SsaModuleBuilder,
    fn_sigs: BTreeMap<String, (Vec<ScalarTy>, ScalarTy)>,
    fallible: BTreeSet<String>,
    impl_ids: BTreeMap<String, FuncId>,
    export_ids: BTreeMap<String, FuncId>,
    extern_spans: BTreeMap<FuncId, SourceSpan>,
    fn_spans: BTreeMap<FuncId, SourceSpan>,
    pow_id: Option<FuncId>,
    used_libm: bool,
    str_counter: usize,
    str_globals: BTreeMap<Vec<u8>, GlobalId>,
    exc_globals: BTreeMap<&'static str, GlobalId>,
    none_struct: Option<GlobalId>,
    py_obj_ty: Option<TypeId>,
    py_err_set_string: Option<FuncId>,
    has_entry_main: bool,
}

impl AotLowerer {
    fn intern_cstr(&mut self, data: &mut utiny_ir::ssa::SsaModuleData, text: &str) -> GlobalId {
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

    fn ensure_pow(&mut self, data: &mut utiny_ir::ssa::SsaModuleData) -> FuncId {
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

    fn ensure_exc_global(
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

    fn ensure_py_obj_ty(&mut self, data: &mut utiny_ir::ssa::SsaModuleData) -> TypeId {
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

    fn ensure_none_struct(&mut self, data: &mut utiny_ir::ssa::SsaModuleData) -> GlobalId {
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

    fn ensure_py_err_set_string(&mut self, data: &mut utiny_ir::ssa::SsaModuleData) -> FuncId {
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

fn declare_ext_fn(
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

struct FuncEmitCtx<'a, 'b> {
    data: &'a mut utiny_ir::ssa::SsaModuleData,
    lowerer: &'a mut AotLowerer,
    fdef: &'a FnDef<'b>,
    err_out: Option<ValueId>,
    fb: FuncBuilder,
    entry: BlockId,
    body_bb: BlockId,
    cur: BlockId,
    terminated: bool,
    vars: BTreeMap<String, (ValueId, ScalarTy)>,
    loops: Vec<(BlockId, BlockId, bool)>,
    bag: &'a mut DiagnosticBag,
    had_error: bool,
}

impl<'a, 'b> FuncEmitCtx<'a, 'b> {
    fn new(
        data: &'a mut utiny_ir::ssa::SsaModuleData,
        lowerer: &'a mut AotLowerer,
        fdef: &'a FnDef<'b>,
        is_fallible: bool,
        bag: &'a mut DiagnosticBag,
    ) -> Self {
        let mut params: Vec<(&str, TypeId)> = fdef
            .params
            .iter()
            .map(|(n, t)| (n.as_str(), t.to_ssa()))
            .collect();
        let (fn_name, linkage) = if is_fallible {
            params.push(("__err_out", SsaTypeTable::PTR));
            (format!("__utiny_py_impl_{}", fdef.name), Linkage::Internal)
        } else {
            let link = data
                .functions
                .get(lowerer.impl_ids[&fdef.name].0)
                .map(|f| f.linkage)
                .unwrap_or(Linkage::Internal);
            (fdef.name.clone(), link)
        };
        let mut tmp_b = SsaModuleBuilder::new("", "");
        let mut fb = tmp_b.begin_function(
            fn_name,
            linkage,
            CallingConv::C,
            params,
            fdef.ret.to_ssa(),
            false,
        );
        let entry = fb.new_block("entry");
        let body_bb = fb.new_block("body");
        fb.set_entry(entry);
        let err_out = if is_fallible {
            Some(fb.param_value(fdef.params.len()))
        } else {
            None
        };
        let mut vars = BTreeMap::new();
        for (i, (pname, pty)) in fdef.params.iter().enumerate() {
            let slot = fb.alloca(entry, pty.to_ssa(), pty.align());
            let pv = fb.param_value(i);
            fb.emit(
                entry,
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: slot,
                    val: pv,
                    align: pty.align(),
                    volatile: false,
                    atomic: None,
                },
            );
            vars.insert(pname.clone(), (slot, *pty));
        }
        Self {
            data,
            lowerer,
            fdef,
            err_out,
            fb,
            entry,
            body_bb,
            cur: body_bb,
            terminated: false,
            vars,
            loops: Vec::new(),
            bag,
            had_error: false,
        }
    }

    fn emit_body(mut self) -> Option<utiny_ir::ssa::SsaFunction> {
        let mut iter = self.fdef.body.iter().peekable();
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
        let body_stmts: Vec<&Value> = iter.collect();
        self.preallocate_locals(&body_stmts);
        for s in body_stmts {
            if self.terminated || self.had_error {
                break;
            }
            self.lower_stmt(s);
        }
        if !self.terminated && !self.had_error {
            let ret = self.default_ret_val(self.fdef.ret);
            self.fb.terminate(self.cur, Term::Ret(ret));
        }
        self.fb.terminate(self.entry, Term::Br(self.body_bb));
        if self.had_error {
            return None;
        }
        let mut tmp_b = SsaModuleBuilder::new("", "");
        tmp_b.finish_function(self.fb);
        let mut built = tmp_b
            .finish()
            .into_data()
            .functions
            .iter()
            .next()
            .unwrap()
            .1
            .clone();
        built.span = Some(self.fdef.span.clone());
        Some(built)
    }

    fn preallocate_locals(&mut self, stmts: &[&Value]) {
        for s in stmts {
            self.prealloc_stmt(s);
        }
    }

    fn prealloc_stmt(&mut self, stmt: &Value) {
        match node_tag(stmt) {
            "AnnAssign" => {
                if let (Some(nm), Some(ann)) = (
                    stmt.get("target")
                        .filter(|t| node_tag(t) == "Name")
                        .and_then(|t| t.get("id"))
                        .and_then(Value::as_str),
                    stmt.get("annotation"),
                ) {
                    if let Some(ty) = ScalarTy::parse_ann(ann).filter(|t| *t != ScalarTy::Void) {
                        self.ensure_var(nm, ty);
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
                            if !self.vars.contains_key(nm) {
                                if let Some(ty) = self.infer_scalar_ty(val) {
                                    if ty != ScalarTy::Void {
                                        self.ensure_var(nm, ty);
                                    }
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
                    if nm != "_" && !self.vars.contains_key(nm) {
                        self.ensure_var(nm, ScalarTy::Int);
                    }
                }
                for key in ["body", "orelse"] {
                    if let Some(arr) = stmt.get(key).and_then(Value::as_array) {
                        for s in arr {
                            self.prealloc_stmt(s);
                        }
                    }
                }
            }
            "If" | "While" => {
                for key in ["body", "orelse"] {
                    if let Some(arr) = stmt.get(key).and_then(Value::as_array) {
                        for s in arr {
                            self.prealloc_stmt(s);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn ensure_var(&mut self, name: &str, ty: ScalarTy) -> (ValueId, ScalarTy) {
        if let Some(&existing) = self.vars.get(name) {
            return existing;
        }
        let slot = self.fb.alloca(self.entry, ty.to_ssa(), ty.align());
        let zero = self.zero_val(self.entry, ty);
        self.fb.emit(
            self.entry,
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: zero,
                align: ty.align(),
                volatile: false,
                atomic: None,
            },
        );
        self.vars.insert(name.to_owned(), (slot, ty));
        (slot, ty)
    }

    fn fail_aot(&mut self, msg: impl Into<String>) {
        if !self.had_error {
            self.bag.push_boxed(Diagnostic::user_source_with_span(
                "E-PY-AOT-UNSUPPORTED",
                "lower",
                msg.into(),
                self.fdef.span.clone(),
                "restrict AOT functions to typed scalar (`int`, `float`, `bool`, `None`) operations",
            ));
            self.had_error = true;
        }
    }

    fn zero_val(&mut self, bb: BlockId, ty: ScalarTy) -> ValueId {
        match ty {
            ScalarTy::Int => self.fb.emit(
                bb,
                SsaTypeTable::I64,
                Inst::ConstInt {
                    ty: SsaTypeTable::I64,
                    value: 0,
                },
            ),
            ScalarTy::Float => self.fb.emit(
                bb,
                SsaTypeTable::F64,
                Inst::ConstFloat {
                    ty: SsaTypeTable::F64,
                    bits: 0.0_f64.to_bits() as u128,
                },
            ),
            ScalarTy::Bool => self.fb.emit(
                bb,
                SsaTypeTable::I1,
                Inst::ConstInt {
                    ty: SsaTypeTable::I1,
                    value: 0,
                },
            ),
            ScalarTy::Void => self.fb.emit(
                bb,
                SsaTypeTable::I64,
                Inst::ConstInt {
                    ty: SsaTypeTable::I64,
                    value: 0,
                },
            ),
        }
    }

    fn default_ret_val(&mut self, ty: ScalarTy) -> Option<ValueId> {
        if ty == ScalarTy::Void {
            None
        } else {
            Some(self.zero_val(self.cur, ty))
        }
    }

    fn emit_err_return(&mut self, bb: BlockId, code: u128) {
        if let Some(ep) = self.err_out {
            let cv = self.fb.emit(
                bb,
                SsaTypeTable::I32,
                Inst::ConstInt {
                    ty: SsaTypeTable::I32,
                    value: code,
                },
            );
            self.fb.emit(
                bb,
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: ep,
                    val: cv,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
        }
        let ret = if self.fdef.ret == ScalarTy::Void {
            None
        } else {
            Some(self.zero_val(bb, self.fdef.ret))
        };
        self.fb.terminate(bb, Term::Ret(ret));
    }

    fn emit_guard_err(&mut self, cond_is_bad: ValueId, code: u128) {
        let err_bb = self.fb.new_block("err_trap");
        let ok_bb = self.fb.new_block("ok_cont");
        self.fb.terminate(
            self.cur,
            Term::CondBr {
                cond: cond_is_bad,
                then_bb: err_bb,
                else_bb: ok_bb,
            },
        );
        self.emit_err_return(err_bb, code);
        self.cur = ok_bb;
    }

    fn infer_scalar_ty(&self, expr: &Value) -> Option<ScalarTy> {
        match node_tag(expr) {
            "Constant" => match expr.pointer("/value/_c").and_then(Value::as_str)? {
                "int" => Some(ScalarTy::Int),
                "float" => Some(ScalarTy::Float),
                "bool" => Some(ScalarTy::Bool),
                "none" => Some(ScalarTy::Void),
                _ => None,
            },
            "Name" => {
                let id = expr.get("id").and_then(Value::as_str)?;
                self.vars.get(id).map(|(_, t)| *t)
            }
            "UnaryOp" => {
                if expr.get("op").map(node_tag) == Some("Not") {
                    Some(ScalarTy::Bool)
                } else {
                    self.infer_scalar_ty(expr.get("operand")?)
                }
            }
            "BinOp" => {
                let op = expr.get("op").map(node_tag)?;
                let l = self.infer_scalar_ty(expr.get("left")?)?;
                let r = self.infer_scalar_ty(expr.get("right")?)?;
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
                let mut acc = self.infer_scalar_ty(vs.first()?)?;
                for v in vs.iter().skip(1) {
                    acc = promote_pair(acc, self.infer_scalar_ty(v)?);
                }
                Some(acc)
            }
            "IfExp" => {
                let t = self.infer_scalar_ty(expr.get("body")?)?;
                let e = self.infer_scalar_ty(expr.get("orelse")?)?;
                Some(promote_pair(t, e))
            }
            "Call" => {
                let nm = expr.get("func")?.get("id")?.as_str()?;
                match nm {
                    "int" => Some(ScalarTy::Int),
                    "float" => Some(ScalarTy::Float),
                    "bool" => Some(ScalarTy::Bool),
                    "abs" => self.infer_scalar_ty(expr.get("args")?.as_array()?.first()?),
                    "min" | "max" => {
                        let args = expr.get("args")?.as_array()?;
                        let mut acc = self.infer_scalar_ty(args.first()?)?;
                        for a in args.iter().skip(1) {
                            acc = promote_pair(acc, self.infer_scalar_ty(a)?);
                        }
                        Some(acc)
                    }
                    other => self.lowerer.fn_sigs.get(other).map(|(_, r)| *r),
                }
            }
            _ => None,
        }
    }

    fn require_int_like(&mut self, val: ValueId, ty: ScalarTy, ctx: &str) -> Option<ValueId> {
        match ty {
            ScalarTy::Int => Some(val),
            ScalarTy::Bool => self.coerce(val, ty, ScalarTy::Int),
            other => {
                self.fail_aot(format!("{ctx} requires `int` operand, got `{other:?}`"));
                None
            }
        }
    }

    fn coerce(&mut self, val: ValueId, from: ScalarTy, to: ScalarTy) -> Option<ValueId> {
        if from == to {
            return Some(val);
        }
        match (from, to) {
            (ScalarTy::Bool, ScalarTy::Int) => Some(self.fb.emit(
                self.cur,
                SsaTypeTable::I64,
                Inst::ZExt {
                    val,
                    to: SsaTypeTable::I64,
                },
            )),
            (ScalarTy::Int, ScalarTy::Float) => Some(self.fb.emit(
                self.cur,
                SsaTypeTable::F64,
                Inst::FpCast {
                    op: FpCastOp::SIToFp,
                    val,
                    to: SsaTypeTable::F64,
                },
            )),
            (ScalarTy::Bool, ScalarTy::Float) => {
                let i = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I64,
                    Inst::ZExt {
                        val,
                        to: SsaTypeTable::I64,
                    },
                );
                Some(self.fb.emit(
                    self.cur,
                    SsaTypeTable::F64,
                    Inst::FpCast {
                        op: FpCastOp::SIToFp,
                        val: i,
                        to: SsaTypeTable::F64,
                    },
                ))
            }
            (ScalarTy::Float, ScalarTy::Int) => Some(self.fb.emit(
                self.cur,
                SsaTypeTable::I64,
                Inst::FpCast {
                    op: FpCastOp::FpToSI,
                    val,
                    to: SsaTypeTable::I64,
                },
            )),
            (ScalarTy::Int, ScalarTy::Bool) => {
                let z = self.zero_val(self.cur, ScalarTy::Int);
                Some(self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: val,
                        rhs: z,
                    },
                ))
            }
            (ScalarTy::Float, ScalarTy::Bool) => {
                let z = self.zero_val(self.cur, ScalarTy::Float);
                Some(self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Une,
                        lhs: val,
                        rhs: z,
                    },
                ))
            }
            _ => {
                self.fail_aot(format!("cannot coerce `{from:?}` to `{to:?}`"));
                None
            }
        }
    }

    fn lower_stmt(&mut self, stmt: &Value) {
        match node_tag(stmt) {
            "Pass" => {}
            "Expr" => {
                if let Some(v) = stmt.get("value") {
                    if !(node_tag(v) == "Constant"
                        && matches!(
                            v.pointer("/value/_c").and_then(Value::as_str),
                            Some("str" | "ellipsis" | "none")
                        ))
                    {
                        let _ = self.lower_expr(v);
                    }
                }
            }
            "AnnAssign" => {
                let Some(t) = stmt.get("target") else {
                    return;
                };
                let Some(nm) = t.get("id").and_then(Value::as_str) else {
                    self.fail_aot("only simple variable annotated assignment is supported");
                    return;
                };
                let Some(ty) = stmt.get("annotation").and_then(ScalarTy::parse_ann) else {
                    self.fail_aot(format!("variable `{nm}` must have scalar annotation"));
                    return;
                };
                if ty == ScalarTy::Void {
                    if let Some(val_node) = stmt.get("value").filter(|v| !v.is_null()) {
                        if let Some((_, vty)) = self.lower_expr(val_node) {
                            if vty != ScalarTy::Void {
                                self.fail_aot(format!(
                                    "cannot assign non-`None` value of type `{vty:?}` to `{nm}: None`"
                                ));
                            }
                        }
                    }
                    return;
                }
                let (slot, slot_ty) = self.ensure_var(nm, ty);
                if let Some(val_node) = stmt.get("value").filter(|v| !v.is_null()) {
                    if let Some((v, vty)) = self.lower_expr(val_node) {
                        if let Some(cv) = self.coerce(v, vty, slot_ty) {
                            self.store_var(slot, cv, slot_ty);
                        }
                    }
                }
            }
            "Assign" => {
                let Some(targets) = stmt.get("targets").and_then(Value::as_array) else {
                    return;
                };
                let Some(val_node) = stmt.get("value") else {
                    return;
                };
                if targets.len() != 1 || node_tag(&targets[0]) != "Name" {
                    self.fail_aot("only single simple variable assignment is supported in AOT");
                    return;
                }
                let nm = targets[0].get("id").and_then(Value::as_str).unwrap_or("_");
                let Some((v, vty)) = self.lower_expr(val_node) else {
                    return;
                };
                if nm == "_" {
                    return;
                }
                if vty == ScalarTy::Void {
                    self.fail_aot("cannot assign `None` to scalar variable in AOT");
                    return;
                }
                let (slot, slot_ty) = self.ensure_var(nm, vty);
                if let Some(cv) = self.coerce(v, vty, slot_ty) {
                    self.store_var(slot, cv, slot_ty);
                }
            }
            "AugAssign" => {
                let Some(t) = stmt.get("target") else {
                    return;
                };
                let Some(nm) = t.get("id").and_then(Value::as_str) else {
                    self.fail_aot("augmented assignment requires simple local name");
                    return;
                };
                let Some(&(slot, lty)) = self.vars.get(nm) else {
                    self.fail_aot(format!("undefined variable `{nm}` in augmented assignment"));
                    return;
                };
                let lhs = self.load_var(slot, lty);
                let Some((rhs, rty)) = stmt.get("value").and_then(|v| self.lower_expr(v)) else {
                    return;
                };
                let op = stmt.get("op").map(node_tag).unwrap_or("");
                if let Some((res, res_ty)) =
                    self.lower_binop_vals(op, (lhs, lty), (rhs, rty), stmt.get("value"))
                {
                    if let Some(cv) = self.coerce(res, res_ty, lty) {
                        self.store_var(slot, cv, lty);
                    }
                }
            }
            "Return" => {
                if self.fdef.ret == ScalarTy::Void {
                    if let Some(val_node) = stmt.get("value").filter(|v| !v.is_null()) {
                        if let Some((_, vty)) = self.lower_expr(val_node) {
                            if vty != ScalarTy::Void {
                                self.fail_aot("non-`None` return value in `-> None` AOT function");
                                return;
                            }
                        } else {
                            return;
                        }
                    }
                    self.fb.terminate(self.cur, Term::Ret(None));
                } else if let Some(val_node) = stmt.get("value").filter(|v| !v.is_null()) {
                    if let Some((v, vty)) = self.lower_expr(val_node) {
                        if let Some(cv) = self.coerce(v, vty, self.fdef.ret) {
                            self.fb.terminate(self.cur, Term::Ret(Some(cv)));
                        }
                    }
                } else {
                    self.fail_aot("missing return value in non-void AOT function");
                    return;
                }
                self.terminated = true;
            }
            "If" => {
                let Some((tv, tty)) = stmt.get("test").and_then(|t| self.lower_expr(t)) else {
                    return;
                };
                let Some(cond) = self.coerce(tv, tty, ScalarTy::Bool) else {
                    return;
                };
                let then_bb = self.fb.new_block("if_then");
                let else_bb = self.fb.new_block("if_else");
                let join_bb = self.fb.new_block("if_join");
                self.fb.terminate(
                    self.cur,
                    Term::CondBr {
                        cond,
                        then_bb,
                        else_bb,
                    },
                );
                let mut any_cont = false;

                self.cur = then_bb;
                self.terminated = false;
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    for s in body {
                        if self.terminated || self.had_error {
                            break;
                        }
                        self.lower_stmt(s);
                    }
                }
                if !self.terminated {
                    self.fb.terminate(self.cur, Term::Br(join_bb));
                    any_cont = true;
                }

                self.cur = else_bb;
                self.terminated = false;
                if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
                    for s in orelse {
                        if self.terminated || self.had_error {
                            break;
                        }
                        self.lower_stmt(s);
                    }
                }
                if !self.terminated {
                    self.fb.terminate(self.cur, Term::Br(join_bb));
                    any_cont = true;
                }

                if any_cont {
                    self.cur = join_bb;
                    self.terminated = false;
                } else {
                    self.fb.terminate(join_bb, Term::Unreachable);
                    self.terminated = true;
                }
            }
            "While" => {
                let cond_bb = self.fb.new_block("while_cond");
                let body_bb = self.fb.new_block("while_body");
                let orelse_bb = self.fb.new_block("while_else");
                let after_bb = self.fb.new_block("while_exit");
                self.fb.terminate(self.cur, Term::Br(cond_bb));

                self.cur = cond_bb;
                self.terminated = false;
                let Some((tv, tty)) = stmt.get("test").and_then(|t| self.lower_expr(t)) else {
                    return;
                };
                let Some(cond) = self.coerce(tv, tty, ScalarTy::Bool) else {
                    return;
                };
                self.fb.terminate(
                    self.cur,
                    Term::CondBr {
                        cond,
                        then_bb: body_bb,
                        else_bb: orelse_bb,
                    },
                );

                self.loops.push((cond_bb, after_bb, false));
                self.cur = body_bb;
                self.terminated = false;
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    for s in body {
                        if self.terminated || self.had_error {
                            break;
                        }
                        self.lower_stmt(s);
                    }
                }
                if !self.terminated {
                    self.fb.terminate(self.cur, Term::Br(cond_bb));
                }
                let saw_break = self.loops.pop().is_some_and(|(_, _, b)| b);

                self.cur = orelse_bb;
                self.terminated = false;
                if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
                    for s in orelse {
                        if self.terminated || self.had_error {
                            break;
                        }
                        self.lower_stmt(s);
                    }
                }
                let mut orelse_cont = false;
                if !self.terminated {
                    self.fb.terminate(self.cur, Term::Br(after_bb));
                    orelse_cont = true;
                }
                if orelse_cont || saw_break {
                    self.cur = after_bb;
                    self.terminated = false;
                } else {
                    self.fb.terminate(after_bb, Term::Unreachable);
                    self.terminated = true;
                }
            }
            "For" => self.lower_for_range(stmt),
            "Break" => {
                let Some(&mut (_, exit_bb, ref mut saw_break)) = self.loops.last_mut() else {
                    self.fail_aot("`break` outside loop");
                    return;
                };
                *saw_break = true;
                self.fb.terminate(self.cur, Term::Br(exit_bb));
                self.terminated = true;
            }
            "Continue" => {
                let Some(&(cont_bb, _, _)) = self.loops.last() else {
                    self.fail_aot("`continue` outside loop");
                    return;
                };
                self.fb.terminate(self.cur, Term::Br(cont_bb));
                self.terminated = true;
            }
            other => {
                self.fail_aot(format!(
                    "statement `{other}` is not supported in Tier-1 AOT"
                ));
            }
        }
    }

    fn lower_for_range(&mut self, stmt: &Value) {
        let Some(target_nm) = stmt
            .get("target")
            .filter(|t| node_tag(t) == "Name")
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
        else {
            self.fail_aot("AOT `for` loop requires a single loop variable name");
            return;
        };
        let Some(iter) = stmt.get("iter") else {
            return;
        };
        if node_tag(iter) != "Call"
            || iter
                .get("func")
                .and_then(|f| f.get("id"))
                .and_then(Value::as_str)
                != Some("range")
        {
            self.fail_aot("AOT `for` loop supports only `range(...)`");
            return;
        }
        let user_slot = if target_nm == "_" {
            None
        } else if let Some(&(slot, slot_ty)) = self.vars.get(target_nm) {
            if slot_ty != ScalarTy::Int {
                self.fail_aot(format!(
                    "loop variable `{target_nm}` conflicts with existing non-int variable type `{slot_ty:?}`"
                ));
                return;
            }
            Some(slot)
        } else {
            Some(self.ensure_var(target_nm, ScalarTy::Int).0)
        };
        let args = iter
            .get("args")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let (start_v, stop_v, step_v, step_node) = match args.len() {
            1 => {
                let z = self.zero_val(self.cur, ScalarTy::Int);
                let Some((sv, st)) = self.lower_expr(&args[0]) else {
                    return;
                };
                let Some(stop) = self.require_int_like(sv, st, "`range()`") else {
                    return;
                };
                let one = self.const_i64_val(1);
                (z, stop, one, None)
            }
            2 => {
                let Some((av, at)) = self.lower_expr(&args[0]) else {
                    return;
                };
                let Some(start) = self.require_int_like(av, at, "`range()`") else {
                    return;
                };
                let Some((bv, bt)) = self.lower_expr(&args[1]) else {
                    return;
                };
                let Some(stop) = self.require_int_like(bv, bt, "`range()`") else {
                    return;
                };
                let one = self.const_i64_val(1);
                (start, stop, one, None)
            }
            3 => {
                let Some((av, at)) = self.lower_expr(&args[0]) else {
                    return;
                };
                let Some(start) = self.require_int_like(av, at, "`range()`") else {
                    return;
                };
                let Some((bv, bt)) = self.lower_expr(&args[1]) else {
                    return;
                };
                let Some(stop) = self.require_int_like(bv, bt, "`range()`") else {
                    return;
                };
                let Some((cv, ct)) = self.lower_expr(&args[2]) else {
                    return;
                };
                let Some(step) = self.require_int_like(cv, ct, "`range()`") else {
                    return;
                };
                (start, stop, step, Some(&args[2]))
            }
            _ => {
                self.fail_aot("`range()` requires 1, 2, or 3 arguments");
                return;
            }
        };

        if let Some(sn) = step_node {
            if !is_nonzero_numeric_lit(sn) {
                let z = self.const_i64_val(0);
                let is_zero = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: step_v,
                        rhs: z,
                    },
                );
                self.emit_guard_err(is_zero, ERR_VALUE);
            }
        }

        // Compute exact unsigned 64-bit remaining iteration count so signed
        // wrap-around and `step == i64::MIN` can never overflow or loop forever.
        let z = self.const_i64_val(0);
        let one = self.const_i64_val(1);
        let step_pos = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Sgt,
                lhs: step_v,
                rhs: z,
            },
        );
        let has_pos = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Slt,
                lhs: start_v,
                rhs: stop_v,
            },
        );
        let has_neg = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Sgt,
                lhs: start_v,
                rhs: stop_v,
            },
        );
        let has_iter = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::Select {
                cond: step_pos,
                then_val: has_pos,
                else_val: has_neg,
            },
        );
        let span_pos = self.emit_ibin(BinOp::Sub, stop_v, start_v);
        let span_neg = self.emit_ibin(BinOp::Sub, start_v, stop_v);
        let span = self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::Select {
                cond: step_pos,
                then_val: span_pos,
                else_val: span_neg,
            },
        );
        let neg_step = self.emit_ibin(BinOp::Sub, z, step_v);
        let abs_step = self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::Select {
                cond: step_pos,
                then_val: step_v,
                else_val: neg_step,
            },
        );
        let span_m1 = self.emit_ibin(BinOp::Sub, span, one);
        let q = self.emit_ibin(BinOp::UDiv, span_m1, abs_step);
        let count = self.emit_ibin(BinOp::Add, q, one);
        let rem_init = self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::Select {
                cond: has_iter,
                then_val: count,
                else_val: z,
            },
        );

        let cur_slot = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let rem_slot = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let step_slot = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        self.store_var(cur_slot, start_v, ScalarTy::Int);
        self.store_var(rem_slot, rem_init, ScalarTy::Int);
        self.store_var(step_slot, step_v, ScalarTy::Int);

        let cond_bb = self.fb.new_block("for_cond");
        let body_bb = self.fb.new_block("for_body");
        let step_bb = self.fb.new_block("for_step");
        let orelse_bb = self.fb.new_block("for_else");
        let after_bb = self.fb.new_block("for_exit");
        self.fb.terminate(self.cur, Term::Br(cond_bb));

        self.cur = cond_bb;
        let rem_v = self.load_var(rem_slot, ScalarTy::Int);
        let z_cond = self.const_i64_val(0);
        let cont_cond = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: rem_v,
                rhs: z_cond,
            },
        );
        self.fb.terminate(
            self.cur,
            Term::CondBr {
                cond: cont_cond,
                then_bb: body_bb,
                else_bb: orelse_bb,
            },
        );

        self.loops.push((step_bb, after_bb, false));
        self.cur = body_bb;
        self.terminated = false;
        if let Some(uslot) = user_slot {
            let cur_i = self.load_var(cur_slot, ScalarTy::Int);
            self.store_var(uslot, cur_i, ScalarTy::Int);
        }
        if let Some(body) = stmt.get("body").and_then(Value::as_array) {
            for s in body {
                if self.terminated || self.had_error {
                    break;
                }
                self.lower_stmt(s);
            }
        }
        if !self.terminated {
            self.fb.terminate(self.cur, Term::Br(step_bb));
        }
        let saw_break = self.loops.pop().is_some_and(|(_, _, b)| b);

        self.cur = step_bb;
        let cur_rem = self.load_var(rem_slot, ScalarTy::Int);
        let c1 = self.const_i64_val(1);
        let next_rem = self.emit_ibin(BinOp::Sub, cur_rem, c1);
        self.store_var(rem_slot, next_rem, ScalarTy::Int);
        let cur_i = self.load_var(cur_slot, ScalarTy::Int);
        let cur_step = self.load_var(step_slot, ScalarTy::Int);
        let next_i = self.emit_ibin(BinOp::Add, cur_i, cur_step);
        self.store_var(cur_slot, next_i, ScalarTy::Int);
        self.fb.terminate(self.cur, Term::Br(cond_bb));

        self.cur = orelse_bb;
        self.terminated = false;
        if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
            for s in orelse {
                if self.terminated || self.had_error {
                    break;
                }
                self.lower_stmt(s);
            }
        }
        let mut orelse_cont = false;
        if !self.terminated {
            self.fb.terminate(self.cur, Term::Br(after_bb));
            orelse_cont = true;
        }
        if orelse_cont || saw_break {
            self.cur = after_bb;
            self.terminated = false;
        } else {
            self.fb.terminate(after_bb, Term::Unreachable);
            self.terminated = true;
        }
    }

    fn lower_expr(&mut self, expr: &Value) -> Option<(ValueId, ScalarTy)> {
        match node_tag(expr) {
            "Constant" => match expr.pointer("/value/_c").and_then(Value::as_str)? {
                "int" => {
                    let s = expr.pointer("/value/v")?.as_str()?;
                    let Ok(val) = s.parse::<i64>() else {
                        self.fail_aot(format!("integer literal `{s}` overflows 64-bit AOT int"));
                        return None;
                    };
                    Some((self.const_i64_val(val), ScalarTy::Int))
                }
                "float" => {
                    let s = expr.pointer("/value/v")?.as_str()?;
                    let Ok(val) = s.parse::<f64>() else {
                        self.fail_aot(format!("invalid float literal `{s}`"));
                        return None;
                    };
                    let v = self.fb.emit(
                        self.cur,
                        SsaTypeTable::F64,
                        Inst::ConstFloat {
                            ty: SsaTypeTable::F64,
                            bits: val.to_bits() as u128,
                        },
                    );
                    Some((v, ScalarTy::Float))
                }
                "bool" => {
                    let b = expr.pointer("/value/v")?.as_bool()?;
                    let v = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ConstInt {
                            ty: SsaTypeTable::I1,
                            value: u128::from(b),
                        },
                    );
                    Some((v, ScalarTy::Bool))
                }
                "none" => {
                    let z = self.zero_val(self.cur, ScalarTy::Int);
                    Some((z, ScalarTy::Void))
                }
                other => {
                    self.fail_aot(format!("constant `{other}` is not supported in AOT"));
                    None
                }
            },
            "Name" => {
                let nm = expr.get("id")?.as_str()?;
                let Some(&(slot, ty)) = self.vars.get(nm) else {
                    self.fail_aot(format!("unsupported or undefined name `{nm}` in AOT"));
                    return None;
                };
                Some((self.load_var(slot, ty), ty))
            }
            "UnaryOp" => {
                let op = expr.get("op").map(node_tag)?;
                if op == "USub" {
                    if let Some(operand) = expr.get("operand") {
                        if node_tag(operand) == "Constant"
                            && operand.pointer("/value/_c").and_then(Value::as_str) == Some("int")
                            && operand.pointer("/value/v").and_then(Value::as_str)
                                == Some("9223372036854775808")
                        {
                            return Some((self.const_i64_val(i64::MIN), ScalarTy::Int));
                        }
                    }
                }
                let (v, ty) = self.lower_expr(expr.get("operand")?)?;
                match op {
                    "Not" => {
                        let b = self.coerce(v, ty, ScalarTy::Bool)?;
                        let one = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::ConstInt {
                                ty: SsaTypeTable::I1,
                                value: 1,
                            },
                        );
                        let res = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::BinOp {
                                op: BinOp::Xor,
                                lhs: b,
                                rhs: one,
                            },
                        );
                        Some((res, ScalarTy::Bool))
                    }
                    "USub" => {
                        if ty == ScalarTy::Float {
                            let res = self.fb.emit(
                                self.cur,
                                SsaTypeTable::F64,
                                Inst::UnaryOp {
                                    op: UnaryOp::FNeg,
                                    operand: v,
                                },
                            );
                            Some((res, ScalarTy::Float))
                        } else {
                            let iv = self.coerce(v, ty, ScalarTy::Int)?;
                            let z = self.const_i64_val(0);
                            let res = self.fb.emit(
                                self.cur,
                                SsaTypeTable::I64,
                                Inst::BinOp {
                                    op: BinOp::Sub,
                                    lhs: z,
                                    rhs: iv,
                                },
                            );
                            Some((res, ScalarTy::Int))
                        }
                    }
                    "UAdd" => {
                        if ty == ScalarTy::Float {
                            Some((v, ScalarTy::Float))
                        } else {
                            Some((self.coerce(v, ty, ScalarTy::Int)?, ScalarTy::Int))
                        }
                    }
                    "Invert" => {
                        let iv = self.require_int_like(v, ty, "bitwise `~`")?;
                        let res = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I64,
                            Inst::UnaryOp {
                                op: UnaryOp::BitNot,
                                operand: iv,
                            },
                        );
                        Some((res, ScalarTy::Int))
                    }
                    _ => {
                        self.fail_aot(format!("unsupported unary op `{op}`"));
                        None
                    }
                }
            }
            "BinOp" => {
                let op = expr.get("op").map(node_tag)?;
                let l = self.lower_expr(expr.get("left")?)?;
                let r_node = expr.get("right")?;
                let r = self.lower_expr(r_node)?;
                self.lower_binop_vals(op, l, r, Some(r_node))
            }
            "BoolOp" => self.lower_boolop(expr),
            "Compare" => self.lower_compare(expr),
            "IfExp" => {
                let (tv, tty) = self.lower_expr(expr.get("test")?)?;
                let cond = self.coerce(tv, tty, ScalarTy::Bool)?;
                let then_ty = self
                    .infer_scalar_ty(expr.get("body")?)
                    .unwrap_or(ScalarTy::Int);
                let else_ty = self
                    .infer_scalar_ty(expr.get("orelse")?)
                    .unwrap_or(ScalarTy::Int);
                let res_ty = promote_pair(then_ty, else_ty);
                let slot = self.fb.alloca(self.entry, res_ty.to_ssa(), res_ty.align());
                let then_bb = self.fb.new_block("tern_then");
                let else_bb = self.fb.new_block("tern_else");
                let join_bb = self.fb.new_block("tern_join");
                self.fb.terminate(
                    self.cur,
                    Term::CondBr {
                        cond,
                        then_bb,
                        else_bb,
                    },
                );
                self.cur = then_bb;
                let (bv, bt) = self.lower_expr(expr.get("body")?)?;
                let bc = self.coerce(bv, bt, res_ty)?;
                self.store_var(slot, bc, res_ty);
                self.fb.terminate(self.cur, Term::Br(join_bb));

                self.cur = else_bb;
                let (ev, et) = self.lower_expr(expr.get("orelse")?)?;
                let ec = self.coerce(ev, et, res_ty)?;
                self.store_var(slot, ec, res_ty);
                self.fb.terminate(self.cur, Term::Br(join_bb));

                self.cur = join_bb;
                Some((self.load_var(slot, res_ty), res_ty))
            }
            "Call" => self.lower_call(expr),
            other => {
                self.fail_aot(format!(
                    "expression `{other}` is not supported in Tier-1 AOT"
                ));
                None
            }
        }
    }

    fn lower_binop_vals(
        &mut self,
        op: &str,
        (lv, lt): (ValueId, ScalarTy),
        (rv, rt): (ValueId, ScalarTy),
        r_node: Option<&Value>,
    ) -> Option<(ValueId, ScalarTy)> {
        if op == "Div" {
            let lf = self.coerce(lv, lt, ScalarTy::Float)?;
            let rf = self.coerce(rv, rt, ScalarTy::Float)?;
            if !r_node.is_some_and(is_nonzero_numeric_lit) {
                let z = self.zero_val(self.cur, ScalarTy::Float);
                let is_z = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Oeq,
                        lhs: rf,
                        rhs: z,
                    },
                );
                self.emit_guard_err(is_z, ERR_ZERO_DIV);
            }
            let q = self.fb.emit(
                self.cur,
                SsaTypeTable::F64,
                Inst::BinOp {
                    op: BinOp::FDiv,
                    lhs: lf,
                    rhs: rf,
                },
            );
            return Some((q, ScalarTy::Float));
        }

        if op == "Pow" {
            let neg_int_lit = r_node.and_then(const_i64).is_some_and(|n| n < 0);
            if lt == ScalarTy::Float || rt == ScalarTy::Float || neg_int_lit {
                let lf = self.coerce(lv, lt, ScalarTy::Float)?;
                let rf = self.coerce(rv, rt, ScalarTy::Float)?;
                if !r_node.is_some_and(|n| const_i64(n).is_some_and(|k| k >= 0)) {
                    let z = self.zero_val(self.cur, ScalarTy::Float);
                    let base_z = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Oeq,
                            lhs: lf,
                            rhs: z,
                        },
                    );
                    let exp_neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: rf,
                            rhs: z,
                        },
                    );
                    let is_bad = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: base_z,
                            rhs: exp_neg,
                        },
                    );
                    self.emit_guard_err(is_bad, ERR_ZERO_DIV);
                }
                let pow_fn = self.lowerer.ensure_pow(self.data);
                let res = self.fb.emit(
                    self.cur,
                    SsaTypeTable::F64,
                    Inst::Call {
                        callee: pow_fn,
                        args: vec![lf, rf],
                    },
                );
                return Some((res, ScalarTy::Float));
            }
            let base = self.coerce(lv, lt, ScalarTy::Int)?;
            let exp = self.coerce(rv, rt, ScalarTy::Int)?;
            if !r_node.is_some_and(|n| const_i64(n).is_some_and(|k| k >= 0)) {
                let z = self.const_i64_val(0);
                let is_neg = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: exp,
                        rhs: z,
                    },
                );
                self.emit_guard_err(is_neg, ERR_VALUE);
            }
            return Some((self.emit_int_pow_loop(base, exp), ScalarTy::Int));
        }

        if matches!(op, "BitAnd" | "BitOr" | "BitXor" | "LShift" | "RShift") {
            let li = self.require_int_like(lv, lt, &format!("operator `{op}`"))?;
            let ri = self.require_int_like(rv, rt, &format!("operator `{op}`"))?;
            return match op {
                "BitAnd" => Some((self.emit_ibin(BinOp::And, li, ri), ScalarTy::Int)),
                "BitOr" => Some((self.emit_ibin(BinOp::Or, li, ri), ScalarTy::Int)),
                "BitXor" => Some((self.emit_ibin(BinOp::Xor, li, ri), ScalarTy::Int)),
                "LShift" | "RShift" => {
                    if !r_node.is_some_and(|n| const_i64(n).is_some_and(|k| k >= 0)) {
                        let z = self.const_i64_val(0);
                        let neg = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Slt,
                                lhs: ri,
                                rhs: z,
                            },
                        );
                        self.emit_guard_err(neg, ERR_VALUE);
                    }
                    let c64 = self.const_i64_val(64);
                    let huge = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Sge,
                            lhs: ri,
                            rhs: c64,
                        },
                    );
                    let c0 = self.const_i64_val(0);
                    let safe_shift = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: huge,
                            then_val: c0,
                            else_val: ri,
                        },
                    );
                    let bin = if op == "LShift" {
                        BinOp::Shl
                    } else {
                        BinOp::AShr
                    };
                    let shifted = self.emit_ibin(bin, li, safe_shift);
                    let ovf_val = if op == "LShift" {
                        c0
                    } else {
                        let neg1 = self.const_i64_val(-1);
                        let neg_lhs = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Slt,
                                lhs: li,
                                rhs: c0,
                            },
                        );
                        self.fb.emit(
                            self.cur,
                            SsaTypeTable::I64,
                            Inst::Select {
                                cond: neg_lhs,
                                then_val: neg1,
                                else_val: c0,
                            },
                        )
                    };
                    let out = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: huge,
                            then_val: ovf_val,
                            else_val: shifted,
                        },
                    );
                    Some((out, ScalarTy::Int))
                }
                _ => unreachable!(),
            };
        }

        if lt == ScalarTy::Float || rt == ScalarTy::Float {
            let lf = self.coerce(lv, lt, ScalarTy::Float)?;
            let rf = self.coerce(rv, rt, ScalarTy::Float)?;
            return match op {
                "Add" => Some((self.emit_fbin(BinOp::FAdd, lf, rf), ScalarTy::Float)),
                "Sub" => Some((self.emit_fbin(BinOp::FSub, lf, rf), ScalarTy::Float)),
                "Mult" => Some((self.emit_fbin(BinOp::FMul, lf, rf), ScalarTy::Float)),
                "FloorDiv" | "Mod" => {
                    if !r_node.is_some_and(is_nonzero_numeric_lit) {
                        let z = self.zero_val(self.cur, ScalarTy::Float);
                        let is_z = self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::FCmp {
                                pred: FCmpPred::Oeq,
                                lhs: rf,
                                rhs: z,
                            },
                        );
                        self.emit_guard_err(is_z, ERR_ZERO_DIV);
                    }
                    let rem = self.emit_fbin(BinOp::FRem, lf, rf);
                    let z = self.zero_val(self.cur, ScalarTy::Float);
                    let rem_nz = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::One,
                            lhs: rem,
                            rhs: z,
                        },
                    );
                    let r_neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: rem,
                            rhs: z,
                        },
                    );
                    let rhs_neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: rf,
                            rhs: z,
                        },
                    );
                    let diff_sign = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: r_neg,
                            rhs: rhs_neg,
                        },
                    );
                    let adj = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: rem_nz,
                            rhs: diff_sign,
                        },
                    );
                    let rem_plus = self.emit_fbin(BinOp::FAdd, rem, rf);
                    let py_rem = self.fb.emit(
                        self.cur,
                        SsaTypeTable::F64,
                        Inst::Select {
                            cond: adj,
                            then_val: rem_plus,
                            else_val: rem,
                        },
                    );
                    if op == "Mod" {
                        Some((py_rem, ScalarTy::Float))
                    } else {
                        let diff = self.emit_fbin(BinOp::FSub, lf, py_rem);
                        let q = self.emit_fbin(BinOp::FDiv, diff, rf);
                        Some((q, ScalarTy::Float))
                    }
                }
                _ => {
                    self.fail_aot(format!("unsupported float binop `{op}`"));
                    None
                }
            };
        }

        let li = self.coerce(lv, lt, ScalarTy::Int)?;
        let ri = self.coerce(rv, rt, ScalarTy::Int)?;
        match op {
            "Add" => Some((self.emit_ibin(BinOp::Add, li, ri), ScalarTy::Int)),
            "Sub" => Some((self.emit_ibin(BinOp::Sub, li, ri), ScalarTy::Int)),
            "Mult" => Some((self.emit_ibin(BinOp::Mul, li, ri), ScalarTy::Int)),
            "FloorDiv" | "Mod" => {
                if !r_node.is_some_and(is_safe_int_divisor_lit) {
                    let z = self.const_i64_val(0);
                    let is_z = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: ri,
                            rhs: z,
                        },
                    );
                    self.emit_guard_err(is_z, ERR_ZERO_DIV);

                    let min_v = self.const_i64_val(i64::MIN);
                    let neg1 = self.const_i64_val(-1);
                    let l_min = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: li,
                            rhs: min_v,
                        },
                    );
                    let r_m1 = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: ri,
                            rhs: neg1,
                        },
                    );
                    let is_ovf = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: l_min,
                            rhs: r_m1,
                        },
                    );
                    self.emit_guard_err(is_ovf, ERR_OVERFLOW);
                }
                let q = self.emit_ibin(BinOp::SDiv, li, ri);
                let r = self.emit_ibin(BinOp::SRem, li, ri);
                let z = self.const_i64_val(0);
                let r_nz = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: r,
                        rhs: z,
                    },
                );
                let rx = self.emit_ibin(BinOp::Xor, r, ri);
                let diff_sign = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: rx,
                        rhs: z,
                    },
                );
                let adj = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: r_nz,
                        rhs: diff_sign,
                    },
                );
                if op == "FloorDiv" {
                    let c1 = self.const_i64_val(1);
                    let qm1 = self.emit_ibin(BinOp::Sub, q, c1);
                    let out = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: adj,
                            then_val: qm1,
                            else_val: q,
                        },
                    );
                    Some((out, ScalarTy::Int))
                } else {
                    let rp = self.emit_ibin(BinOp::Add, r, ri);
                    let out = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: adj,
                            then_val: rp,
                            else_val: r,
                        },
                    );
                    Some((out, ScalarTy::Int))
                }
            }
            _ => {
                self.fail_aot(format!("unsupported int binop `{op}`"));
                None
            }
        }
    }

    fn emit_int_pow_loop(&mut self, base_init: ValueId, exp_init: ValueId) -> ValueId {
        let acc_s = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let b_s = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let e_s = self.fb.alloca(self.entry, SsaTypeTable::I64, 8);
        let one = self.const_i64_val(1);
        self.store_var(acc_s, one, ScalarTy::Int);
        self.store_var(b_s, base_init, ScalarTy::Int);
        self.store_var(e_s, exp_init, ScalarTy::Int);

        let cond_bb = self.fb.new_block("pow_cond");
        let body_bb = self.fb.new_block("pow_body");
        let done_bb = self.fb.new_block("pow_done");
        self.fb.terminate(self.cur, Term::Br(cond_bb));

        self.cur = cond_bb;
        let ev = self.load_var(e_s, ScalarTy::Int);
        let z = self.const_i64_val(0);
        let gt0 = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Sgt,
                lhs: ev,
                rhs: z,
            },
        );
        self.fb.terminate(
            self.cur,
            Term::CondBr {
                cond: gt0,
                then_bb: body_bb,
                else_bb: done_bb,
            },
        );

        self.cur = body_bb;
        let e_cur = self.load_var(e_s, ScalarTy::Int);
        let b_cur = self.load_var(b_s, ScalarTy::Int);
        let a_cur = self.load_var(acc_s, ScalarTy::Int);
        let c1 = self.const_i64_val(1);
        let c0 = self.const_i64_val(0);
        let odd_bit = self.emit_ibin(BinOp::And, e_cur, c1);
        let is_odd = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: odd_bit,
                rhs: c0,
            },
        );
        let a_mul = self.emit_ibin(BinOp::Mul, a_cur, b_cur);
        let a_next = self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::Select {
                cond: is_odd,
                then_val: a_mul,
                else_val: a_cur,
            },
        );
        self.store_var(acc_s, a_next, ScalarTy::Int);
        let e_next = self.emit_ibin(BinOp::AShr, e_cur, c1);
        self.store_var(e_s, e_next, ScalarTy::Int);
        let b_next = self.emit_ibin(BinOp::Mul, b_cur, b_cur);
        self.store_var(b_s, b_next, ScalarTy::Int);
        self.fb.terminate(self.cur, Term::Br(cond_bb));

        self.cur = done_bb;
        self.load_var(acc_s, ScalarTy::Int)
    }

    fn lower_boolop(&mut self, expr: &Value) -> Option<(ValueId, ScalarTy)> {
        let is_and = expr.get("op").map(node_tag) == Some("And");
        let vals = expr.get("values").and_then(Value::as_array)?;
        if vals.is_empty() {
            return None;
        }
        let mut res_ty = self.infer_scalar_ty(&vals[0]).unwrap_or(ScalarTy::Bool);
        for v in &vals[1..] {
            if let Some(vt) = self.infer_scalar_ty(v) {
                res_ty = promote_pair(res_ty, vt);
            }
        }
        let res_slot = self.fb.alloca(self.entry, res_ty.to_ssa(), res_ty.align());
        let done_bb = self.fb.new_block("boolop_done");

        let (v0, t0) = self.lower_expr(&vals[0])?;
        let c0 = self.coerce(v0, t0, res_ty)?;
        self.store_var(res_slot, c0, res_ty);

        let mut cur_raw = (v0, t0);
        for rhs in &vals[1..] {
            let bval = self.coerce(cur_raw.0, cur_raw.1, ScalarTy::Bool)?;
            let next_bb = self.fb.new_block("boolop_rhs");
            let (then_bb, else_bb) = if is_and {
                (next_bb, done_bb)
            } else {
                (done_bb, next_bb)
            };
            self.fb.terminate(
                self.cur,
                Term::CondBr {
                    cond: bval,
                    then_bb,
                    else_bb,
                },
            );
            self.cur = next_bb;
            let (rv, rt) = self.lower_expr(rhs)?;
            let rc = self.coerce(rv, rt, res_ty)?;
            self.store_var(res_slot, rc, res_ty);
            cur_raw = (rv, rt);
        }
        self.fb.terminate(self.cur, Term::Br(done_bb));
        self.cur = done_bb;
        Some((self.load_var(res_slot, res_ty), res_ty))
    }

    fn lower_compare(&mut self, expr: &Value) -> Option<(ValueId, ScalarTy)> {
        let ops = expr.get("ops").and_then(Value::as_array)?;
        let comps = expr.get("comparators").and_then(Value::as_array)?;
        let mut lhs = self.lower_expr(expr.get("left")?)?;
        if ops.len() == 1 {
            let rhs = self.lower_expr(&comps[0])?;
            return Some((self.emit_cmp(node_tag(&ops[0]), lhs, rhs)?, ScalarTy::Bool));
        }
        let res_slot = self.fb.alloca(self.entry, SsaTypeTable::I1, 1);
        let f_val = self.fb.emit(
            self.cur,
            SsaTypeTable::I1,
            Inst::ConstInt {
                ty: SsaTypeTable::I1,
                value: 0,
            },
        );
        self.store_var(res_slot, f_val, ScalarTy::Bool);
        let done_bb = self.fb.new_block("cmp_done");
        for (i, (op, cnode)) in ops.iter().zip(comps.iter()).enumerate() {
            let rhs = self.lower_expr(cnode)?;
            let ok = self.emit_cmp(node_tag(op), lhs, rhs)?;
            if i + 1 == ops.len() {
                self.store_var(res_slot, ok, ScalarTy::Bool);
                self.fb.terminate(self.cur, Term::Br(done_bb));
            } else {
                let next_bb = self.fb.new_block("cmp_next");
                self.fb.terminate(
                    self.cur,
                    Term::CondBr {
                        cond: ok,
                        then_bb: next_bb,
                        else_bb: done_bb,
                    },
                );
                self.cur = next_bb;
                lhs = rhs;
            }
        }
        self.cur = done_bb;
        Some((self.load_var(res_slot, ScalarTy::Bool), ScalarTy::Bool))
    }

    fn emit_cmp(
        &mut self,
        op: &str,
        (lv, lt): (ValueId, ScalarTy),
        (rv, rt): (ValueId, ScalarTy),
    ) -> Option<ValueId> {
        if lt == ScalarTy::Float || rt == ScalarTy::Float {
            let lf = self.coerce(lv, lt, ScalarTy::Float)?;
            let rf = self.coerce(rv, rt, ScalarTy::Float)?;
            let pred = match op {
                "Eq" => FCmpPred::Oeq,
                "NotEq" => FCmpPred::Une,
                "Lt" => FCmpPred::Olt,
                "LtE" => FCmpPred::Ole,
                "Gt" => FCmpPred::Ogt,
                "GtE" => FCmpPred::Oge,
                _ => {
                    self.fail_aot(format!("unsupported float comparison `{op}`"));
                    return None;
                }
            };
            Some(self.fb.emit(
                self.cur,
                SsaTypeTable::I1,
                Inst::FCmp {
                    pred,
                    lhs: lf,
                    rhs: rf,
                },
            ))
        } else {
            let li = self.coerce(lv, lt, ScalarTy::Int)?;
            let ri = self.coerce(rv, rt, ScalarTy::Int)?;
            let pred = match op {
                "Eq" => ICmpPred::Eq,
                "NotEq" => ICmpPred::Ne,
                "Lt" => ICmpPred::Slt,
                "LtE" => ICmpPred::Sle,
                "Gt" => ICmpPred::Sgt,
                "GtE" => ICmpPred::Sge,
                _ => {
                    self.fail_aot(format!("unsupported int comparison `{op}`"));
                    return None;
                }
            };
            Some(self.fb.emit(
                self.cur,
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred,
                    lhs: li,
                    rhs: ri,
                },
            ))
        }
    }

    fn lower_call(&mut self, call: &Value) -> Option<(ValueId, ScalarTy)> {
        let Some(fname) = call
            .get("func")
            .filter(|f| node_tag(f) == "Name")
            .and_then(|f| f.get("id"))
            .and_then(Value::as_str)
        else {
            self.fail_aot("only direct named function calls are supported in AOT");
            return None;
        };
        if call
            .get("keywords")
            .and_then(Value::as_array)
            .is_some_and(|k| !k.is_empty())
        {
            self.fail_aot("keyword arguments are not supported in AOT calls");
            return None;
        }
        let args = call
            .get("args")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        match fname {
            "abs" if args.len() == 1 => {
                let (v, ty) = self.lower_expr(&args[0])?;
                if ty == ScalarTy::Float {
                    let z = self.zero_val(self.cur, ScalarTy::Float);
                    let neg = self.fb.emit(
                        self.cur,
                        SsaTypeTable::F64,
                        Inst::UnaryOp {
                            op: UnaryOp::FNeg,
                            operand: v,
                        },
                    );
                    let lt = self.fb.emit(
                        self.cur,
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Olt,
                            lhs: v,
                            rhs: z,
                        },
                    );
                    return Some((
                        self.fb.emit(
                            self.cur,
                            SsaTypeTable::F64,
                            Inst::Select {
                                cond: lt,
                                then_val: neg,
                                else_val: v,
                            },
                        ),
                        ScalarTy::Float,
                    ));
                }
                let iv = self.coerce(v, ty, ScalarTy::Int)?;
                let z = self.const_i64_val(0);
                let neg = self.emit_ibin(BinOp::Sub, z, iv);
                let lt = self.fb.emit(
                    self.cur,
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: iv,
                        rhs: z,
                    },
                );
                return Some((
                    self.fb.emit(
                        self.cur,
                        SsaTypeTable::I64,
                        Inst::Select {
                            cond: lt,
                            then_val: neg,
                            else_val: iv,
                        },
                    ),
                    ScalarTy::Int,
                ));
            }
            "min" | "max" if args.len() >= 2 => {
                let is_min = fname == "min";
                let mut acc = self.lower_expr(&args[0])?;
                for a in &args[1..] {
                    let nxt = self.lower_expr(a)?;
                    let ty = promote_pair(acc.1, nxt.1);
                    let lv = self.coerce(acc.0, acc.1, ty)?;
                    let rv = self.coerce(nxt.0, nxt.1, ty)?;
                    let cond = if ty == ScalarTy::Float {
                        self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::FCmp {
                                pred: if is_min { FCmpPred::Olt } else { FCmpPred::Ogt },
                                lhs: rv,
                                rhs: lv,
                            },
                        )
                    } else {
                        self.fb.emit(
                            self.cur,
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: if is_min { ICmpPred::Slt } else { ICmpPred::Sgt },
                                lhs: rv,
                                rhs: lv,
                            },
                        )
                    };
                    let sel = self.fb.emit(
                        self.cur,
                        ty.to_ssa(),
                        Inst::Select {
                            cond,
                            then_val: rv,
                            else_val: lv,
                        },
                    );
                    acc = (sel, ty);
                }
                return Some(acc);
            }
            "int" if args.len() == 1 => {
                let (v, ty) = self.lower_expr(&args[0])?;
                return Some((self.coerce(v, ty, ScalarTy::Int)?, ScalarTy::Int));
            }
            "float" if args.len() == 1 => {
                let (v, ty) = self.lower_expr(&args[0])?;
                return Some((self.coerce(v, ty, ScalarTy::Float)?, ScalarTy::Float));
            }
            "bool" if args.len() == 1 => {
                let (v, ty) = self.lower_expr(&args[0])?;
                return Some((self.coerce(v, ty, ScalarTy::Bool)?, ScalarTy::Bool));
            }
            _ => {}
        }

        let Some((param_tys, ret_ty)) = self.lowerer.fn_sigs.get(fname).cloned() else {
            self.fail_aot(format!("call to unsupported function `{fname}` in AOT"));
            return None;
        };
        if args.len() != param_tys.len() {
            self.fail_aot(format!("arity mismatch calling `{fname}`"));
            return None;
        }
        let mut call_args = Vec::with_capacity(args.len() + 1);
        for (a, pty) in args.iter().zip(param_tys.iter()) {
            let (av, at) = self.lower_expr(a)?;
            call_args.push(self.coerce(av, at, *pty)?);
        }
        let callee = self.lowerer.impl_ids[fname];
        let callee_fallible = self.lowerer.fallible.contains(fname);
        if callee_fallible {
            let sub_err = self.fb.alloca(self.entry, SsaTypeTable::I32, 4);
            let z32 = self.fb.emit(
                self.cur,
                SsaTypeTable::I32,
                Inst::ConstInt {
                    ty: SsaTypeTable::I32,
                    value: 0,
                },
            );
            self.fb.emit(
                self.cur,
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: sub_err,
                    val: z32,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            call_args.push(sub_err);
            let res = self.fb.emit(
                self.cur,
                ret_ty.to_ssa(),
                Inst::Call {
                    callee,
                    args: call_args,
                },
            );
            let code = self.fb.emit(
                self.cur,
                SsaTypeTable::I32,
                Inst::Load {
                    ptr: sub_err,
                    ty: SsaTypeTable::I32,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let has_err = self.fb.emit(
                self.cur,
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: code,
                    rhs: z32,
                },
            );
            let prop_bb = self.fb.new_block("prop_err");
            let ok_bb = self.fb.new_block("call_ok");
            self.fb.terminate(
                self.cur,
                Term::CondBr {
                    cond: has_err,
                    then_bb: prop_bb,
                    else_bb: ok_bb,
                },
            );
            if let Some(ep) = self.err_out {
                self.fb.emit(
                    prop_bb,
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: ep,
                        val: code,
                        align: 4,
                        volatile: false,
                        atomic: None,
                    },
                );
            }
            let dret = if self.fdef.ret == ScalarTy::Void {
                None
            } else {
                Some(self.zero_val(prop_bb, self.fdef.ret))
            };
            self.fb.terminate(prop_bb, Term::Ret(dret));
            self.cur = ok_bb;
            Some((res, ret_ty))
        } else {
            let res = self.fb.emit(
                self.cur,
                ret_ty.to_ssa(),
                Inst::Call {
                    callee,
                    args: call_args,
                },
            );
            Some((res, ret_ty))
        }
    }

    fn emit_ibin(&mut self, op: BinOp, lhs: ValueId, rhs: ValueId) -> ValueId {
        self.fb
            .emit(self.cur, SsaTypeTable::I64, Inst::BinOp { op, lhs, rhs })
    }

    fn emit_fbin(&mut self, op: BinOp, lhs: ValueId, rhs: ValueId) -> ValueId {
        self.fb
            .emit(self.cur, SsaTypeTable::F64, Inst::BinOp { op, lhs, rhs })
    }

    fn const_i64_val(&mut self, v: i64) -> ValueId {
        self.fb.emit(
            self.cur,
            SsaTypeTable::I64,
            Inst::ConstInt {
                ty: SsaTypeTable::I64,
                value: v as u64 as u128,
            },
        )
    }

    fn store_var(&mut self, slot: ValueId, val: ValueId, ty: ScalarTy) {
        self.fb.emit(
            self.cur,
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val,
                align: ty.align(),
                volatile: false,
                atomic: None,
            },
        );
    }

    fn load_var(&mut self, slot: ValueId, ty: ScalarTy) -> ValueId {
        self.fb.emit(
            self.cur,
            ty.to_ssa(),
            Inst::Load {
                ptr: slot,
                ty: ty.to_ssa(),
                align: ty.align(),
                volatile: false,
                atomic: None,
            },
        )
    }
}

fn promote_pair(a: ScalarTy, b: ScalarTy) -> ScalarTy {
    if a == ScalarTy::Float || b == ScalarTy::Float {
        ScalarTy::Float
    } else if a == ScalarTy::Int || b == ScalarTy::Int {
        ScalarTy::Int
    } else {
        a
    }
}

fn emit_c_abi_wrapper(
    name: &str,
    params: &[(String, ScalarTy)],
    ret: ScalarTy,
    impl_id: FuncId,
    span: SourceSpan,
) -> utiny_ir::ssa::SsaFunction {
    let mut b = SsaModuleBuilder::new("", "");
    let p_refs: Vec<(&str, TypeId)> = params
        .iter()
        .map(|(n, t)| (n.as_str(), t.to_ssa()))
        .collect();
    let mut fb = b.begin_function(
        name,
        Linkage::External,
        CallingConv::C,
        p_refs,
        ret.to_ssa(),
        false,
    );
    let entry = fb.new_block("entry");
    fb.set_entry(entry);
    let err_slot = fb.alloca(entry, SsaTypeTable::I32, 4);
    let z = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    fb.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: err_slot,
            val: z,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let mut args = Vec::with_capacity(params.len() + 1);
    for i in 0..params.len() {
        args.push(fb.param_value(i));
    }
    args.push(err_slot);
    let r = fb.emit(
        entry,
        ret.to_ssa(),
        Inst::Call {
            callee: impl_id,
            args,
        },
    );
    if ret == ScalarTy::Void {
        fb.terminate(entry, Term::Ret(None));
    } else {
        fb.terminate(entry, Term::Ret(Some(r)));
    }
    b.finish_function(fb);
    let mut f = b
        .finish()
        .into_data()
        .functions
        .iter()
        .next()
        .unwrap()
        .1
        .clone();
    f.span = Some(span);
    f
}

fn emit_cpython_module_glue(
    data: &mut utiny_ir::ssa::SsaModuleData,
    lowerer: &mut AotLowerer,
    mod_name: &str,
    fns: &[FnDef<'_>],
) {
    let py_arg_parse = declare_ext_fn(
        data,
        "PyArg_ParseTuple",
        &[SsaTypeTable::PTR, SsaTypeTable::PTR],
        SsaTypeTable::I32,
        true,
    );
    let py_long_from = declare_ext_fn(
        data,
        "PyLong_FromLongLong",
        &[SsaTypeTable::I64],
        SsaTypeTable::PTR,
        false,
    );
    let py_float_from = declare_ext_fn(
        data,
        "PyFloat_FromDouble",
        &[SsaTypeTable::F64],
        SsaTypeTable::PTR,
        false,
    );
    let py_bool_from = declare_ext_fn(
        data,
        "PyBool_FromLong",
        &[SsaTypeTable::I64],
        SsaTypeTable::PTR,
        false,
    );
    let py_new_ref = declare_ext_fn(
        data,
        "Py_NewRef",
        &[SsaTypeTable::PTR],
        SsaTypeTable::PTR,
        false,
    );
    let py_mod_create = declare_ext_fn(
        data,
        "PyModule_Create2",
        &[SsaTypeTable::PTR, SsaTypeTable::I32],
        SsaTypeTable::PTR,
        false,
    );

    let mut method_entries: Vec<(GlobalId, FuncId)> = Vec::new();
    for f in fns {
        if f.is_extern_stub {
            continue;
        }
        let impl_id = lowerer.impl_ids[&f.name];
        let is_fall = lowerer.fallible.contains(&f.name);
        let fmt_str: String = f
            .params
            .iter()
            .map(|(_, t)| match t {
                ScalarTy::Int => 'L',
                ScalarTy::Float => 'd',
                ScalarTy::Bool => 'p',
                ScalarTy::Void => ' ',
            })
            .collect();
        let fmt_gid = lowerer.intern_cstr(data, &fmt_str);
        let name_gid = lowerer.intern_cstr(data, &f.name);

        let mut b = SsaModuleBuilder::new("", "");
        let mut fb = b.begin_function(
            format!("__utiny_pywrap_{}", f.name),
            Linkage::Internal,
            CallingConv::C,
            vec![("self", SsaTypeTable::PTR), ("args", SsaTypeTable::PTR)],
            SsaTypeTable::PTR,
            false,
        );
        let entry = fb.new_block("entry");
        let parsed_ok = fb.new_block("parsed_ok");
        let parse_fail = fb.new_block("parse_fail");
        fb.set_entry(entry);

        let mut slots = Vec::with_capacity(f.params.len());
        let mut parse_args = Vec::with_capacity(f.params.len() + 2);
        parse_args.push(fb.param_value(1));
        let fmt_ptr = fb.emit(
            entry,
            SsaTypeTable::PTR,
            Inst::ConstAddr {
                sym: SymbolRef::Global(fmt_gid),
            },
        );
        parse_args.push(fmt_ptr);
        for (_, pt) in &f.params {
            let (slot_ty, align) = match pt {
                ScalarTy::Int => (SsaTypeTable::I64, 8),
                ScalarTy::Float => (SsaTypeTable::F64, 8),
                ScalarTy::Bool => (SsaTypeTable::I32, 4),
                ScalarTy::Void => (SsaTypeTable::I64, 8),
            };
            let s = fb.alloca(entry, slot_ty, align);
            slots.push((s, *pt));
            parse_args.push(s);
        }
        let err_slot = if is_fall {
            let es = fb.alloca(entry, SsaTypeTable::I32, 4);
            let z = fb.emit(
                entry,
                SsaTypeTable::I32,
                Inst::ConstInt {
                    ty: SsaTypeTable::I32,
                    value: 0,
                },
            );
            fb.emit(
                entry,
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: es,
                    val: z,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            Some(es)
        } else {
            None
        };

        let ok_rc = fb.emit(
            entry,
            SsaTypeTable::I32,
            Inst::Call {
                callee: py_arg_parse,
                args: parse_args,
            },
        );
        let z0 = fb.emit(
            entry,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 0,
            },
        );
        let is_bad = fb.emit(
            entry,
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: ok_rc,
                rhs: z0,
            },
        );
        fb.terminate(
            entry,
            Term::CondBr {
                cond: is_bad,
                then_bb: parse_fail,
                else_bb: parsed_ok,
            },
        );
        let nptr = fb.emit(parse_fail, SsaTypeTable::PTR, Inst::ConstNull);
        fb.terminate(parse_fail, Term::Ret(Some(nptr)));

        let mut call_args = Vec::with_capacity(slots.len() + 1);
        for (slot, pt) in slots {
            match pt {
                ScalarTy::Int => call_args.push(fb.emit(
                    parsed_ok,
                    SsaTypeTable::I64,
                    Inst::Load {
                        ptr: slot,
                        ty: SsaTypeTable::I64,
                        align: 8,
                        volatile: false,
                        atomic: None,
                    },
                )),
                ScalarTy::Float => call_args.push(fb.emit(
                    parsed_ok,
                    SsaTypeTable::F64,
                    Inst::Load {
                        ptr: slot,
                        ty: SsaTypeTable::F64,
                        align: 8,
                        volatile: false,
                        atomic: None,
                    },
                )),
                ScalarTy::Bool => {
                    let b32 = fb.emit(
                        parsed_ok,
                        SsaTypeTable::I32,
                        Inst::Load {
                            ptr: slot,
                            ty: SsaTypeTable::I32,
                            align: 4,
                            volatile: false,
                            atomic: None,
                        },
                    );
                    let z32 = fb.emit(
                        parsed_ok,
                        SsaTypeTable::I32,
                        Inst::ConstInt {
                            ty: SsaTypeTable::I32,
                            value: 0,
                        },
                    );
                    call_args.push(fb.emit(
                        parsed_ok,
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: b32,
                            rhs: z32,
                        },
                    ));
                }
                ScalarTy::Void => {}
            }
        }
        if let Some(es) = err_slot {
            call_args.push(es);
        }
        let raw_ret = fb.emit(
            parsed_ok,
            f.ret.to_ssa(),
            Inst::Call {
                callee: impl_id,
                args: call_args,
            },
        );
        let box_bb = if let Some(es) = err_slot {
            let ecode = fb.emit(
                parsed_ok,
                SsaTypeTable::I32,
                Inst::Load {
                    ptr: es,
                    ty: SsaTypeTable::I32,
                    align: 4,
                    volatile: false,
                    atomic: None,
                },
            );
            let z = fb.emit(
                parsed_ok,
                SsaTypeTable::I32,
                Inst::ConstInt {
                    ty: SsaTypeTable::I32,
                    value: 0,
                },
            );
            let has_err = fb.emit(
                parsed_ok,
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: ecode,
                    rhs: z,
                },
            );
            let raise_bb = fb.new_block("raise_py_exc");
            let ok_bb = fb.new_block("box_ret");
            fb.terminate(
                parsed_ok,
                Term::CondBr {
                    cond: has_err,
                    then_bb: raise_bb,
                    else_bb: ok_bb,
                },
            );

            let exc_zdiv = lowerer.ensure_exc_global(data, "PyExc_ZeroDivisionError");
            let exc_val = lowerer.ensure_exc_global(data, "PyExc_ValueError");
            let exc_ovf = lowerer.ensure_exc_global(data, "PyExc_OverflowError");
            let msg_zdiv = lowerer.intern_cstr(data, "division or modulo by zero");
            let msg_val = lowerer.intern_cstr(data, "invalid argument value");
            let msg_ovf = lowerer.intern_cstr(data, "integer division or modulo overflow");
            let set_str = lowerer.ensure_py_err_set_string(data);

            let r_zdiv = fb.new_block("raise_zdiv");
            let r_val = fb.new_block("raise_val");
            let r_ovf = fb.new_block("raise_ovf");
            fb.terminate(
                raise_bb,
                Term::Switch {
                    scrutinee: ecode,
                    default_bb: r_val,
                    cases: vec![(ERR_ZERO_DIV, r_zdiv), (ERR_OVERFLOW, r_ovf)],
                },
            );
            for (bb, exc_gid, msg_gid) in [
                (r_zdiv, exc_zdiv, msg_zdiv),
                (r_val, exc_val, msg_val),
                (r_ovf, exc_ovf, msg_ovf),
            ] {
                let exc_slot_addr = fb.emit(
                    bb,
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Global(exc_gid),
                    },
                );
                // CRITICAL: PyExc_* are `PyObject *` global variables; load the pointer value!
                let exc_ptr = fb.emit(
                    bb,
                    SsaTypeTable::PTR,
                    Inst::Load {
                        ptr: exc_slot_addr,
                        ty: SsaTypeTable::PTR,
                        align: 8,
                        volatile: false,
                        atomic: None,
                    },
                );
                let msg_ptr = fb.emit(
                    bb,
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Global(msg_gid),
                    },
                );
                fb.emit(
                    bb,
                    SsaTypeTable::VOID,
                    Inst::Call {
                        callee: set_str,
                        args: vec![exc_ptr, msg_ptr],
                    },
                );
                let nul = fb.emit(bb, SsaTypeTable::PTR, Inst::ConstNull);
                fb.terminate(bb, Term::Ret(Some(nul)));
            }
            ok_bb
        } else {
            parsed_ok
        };

        let boxed = match f.ret {
            ScalarTy::Int => fb.emit(
                box_bb,
                SsaTypeTable::PTR,
                Inst::Call {
                    callee: py_long_from,
                    args: vec![raw_ret],
                },
            ),
            ScalarTy::Float => fb.emit(
                box_bb,
                SsaTypeTable::PTR,
                Inst::Call {
                    callee: py_float_from,
                    args: vec![raw_ret],
                },
            ),
            ScalarTy::Bool => {
                let z = fb.emit(
                    box_bb,
                    SsaTypeTable::I64,
                    Inst::ZExt {
                        val: raw_ret,
                        to: SsaTypeTable::I64,
                    },
                );
                fb.emit(
                    box_bb,
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: py_bool_from,
                        args: vec![z],
                    },
                )
            }
            ScalarTy::Void => {
                let none_gid = lowerer.ensure_none_struct(data);
                let np = fb.emit(
                    box_bb,
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Global(none_gid),
                    },
                );
                fb.emit(
                    box_bb,
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: py_new_ref,
                        args: vec![np],
                    },
                )
            }
        };
        fb.terminate(box_bb, Term::Ret(Some(boxed)));
        b.finish_function(fb);
        let wrap_fn = b
            .finish()
            .into_data()
            .functions
            .iter()
            .next()
            .unwrap()
            .1
            .clone();
        let wrap_id = FuncId(data.functions.alloc(wrap_fn));
        method_entries.push((name_gid, wrap_id));
    }

    // Build exact LP64 CPython 3.12 structs:
    // PyObject (16B), PyModuleDef_Base (40B), PyMethodDef (32B), PyModuleDef (104B).
    let py_obj_ty = lowerer.ensure_py_obj_ty(data);
    let mod_base_ty = data.types.intern(SsaType::Struct {
        name: Some("PyModuleDef_Base".to_owned()),
        fields: vec![
            py_obj_ty,
            SsaTypeTable::PTR,
            SsaTypeTable::I64,
            SsaTypeTable::PTR,
        ],
        packed: false,
    });
    let meth_def_ty = data.types.intern(SsaType::Struct {
        name: Some("PyMethodDef".to_owned()),
        fields: vec![
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::I32,
            SsaTypeTable::PTR,
        ],
        packed: false,
    });
    let meth_arr_ty = data.types.intern(SsaType::Array {
        elem: meth_def_ty,
        len: (method_entries.len() + 1) as u64,
    });
    let mod_def_ty = data.types.intern(SsaType::Struct {
        name: Some("PyModuleDef".to_owned()),
        fields: vec![
            mod_base_ty,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::I64,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
        ],
        packed: false,
    });

    let null_ptr = GlobalInit::Int {
        ty: SsaTypeTable::PTR,
        value: 0,
    };
    let mut meth_inits = Vec::with_capacity(method_entries.len() + 1);
    for (name_gid, wrap_id) in method_entries {
        meth_inits.push(GlobalInit::Aggregate(vec![
            GlobalInit::SymbolAddr(SymbolRef::Global(name_gid)),
            GlobalInit::SymbolAddr(SymbolRef::Func(wrap_id)),
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: METH_VARARGS,
            },
            null_ptr.clone(),
        ]));
    }
    meth_inits.push(GlobalInit::Aggregate(vec![
        null_ptr.clone(),
        null_ptr.clone(),
        GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 0,
        },
        null_ptr.clone(),
    ]));
    let methods_gid = GlobalId(data.globals.alloc(GlobalData {
        name: format!("__utiny_pymethods_{mod_name}"),
        ty: meth_arr_ty,
        linkage: Linkage::Internal,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::Aggregate(meth_inits),
        span: None,
    }));

    let mod_name_gid = lowerer.intern_cstr(data, mod_name);
    let mod_def_gid = GlobalId(data.globals.alloc(GlobalData {
        name: format!("__utiny_pymod_{mod_name}"),
        ty: mod_def_ty,
        linkage: Linkage::Internal,
        // CPython mutates m_base when loading the extension module; MUST be writable `.data`.
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::Aggregate(vec![
            GlobalInit::Aggregate(vec![
                GlobalInit::Aggregate(vec![
                    GlobalInit::Int {
                        ty: SsaTypeTable::I64,
                        value: 1,
                    },
                    null_ptr.clone(),
                ]),
                null_ptr.clone(),
                GlobalInit::Int {
                    ty: SsaTypeTable::I64,
                    value: 0,
                },
                null_ptr.clone(),
            ]),
            GlobalInit::SymbolAddr(SymbolRef::Global(mod_name_gid)),
            null_ptr.clone(),
            GlobalInit::Int {
                ty: SsaTypeTable::I64,
                value: (-1_i64) as u64 as u128,
            },
            GlobalInit::SymbolAddr(SymbolRef::Global(methods_gid)),
            null_ptr.clone(),
            null_ptr.clone(),
            null_ptr.clone(),
            null_ptr,
        ]),
        span: None,
    }));

    let mut b = SsaModuleBuilder::new("", "");
    let mut fb = b.begin_function(
        format!("PyInit_{mod_name}"),
        Linkage::External,
        CallingConv::C,
        Vec::new(),
        SsaTypeTable::PTR,
        false,
    );
    let entry = fb.new_block("entry");
    fb.set_entry(entry);
    let def_ptr = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(mod_def_gid),
        },
    );
    let api_ver = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: PYTHON_API_VERSION,
        },
    );
    let m = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::Call {
            callee: py_mod_create,
            args: vec![def_ptr, api_ver],
        },
    );
    fb.terminate(entry, Term::Ret(Some(m)));
    b.finish_function(fb);
    let init_fn = b
        .finish()
        .into_data()
        .functions
        .iter()
        .next()
        .unwrap()
        .1
        .clone();
    data.functions.alloc(init_fn);
}

fn build_embedded_exe_module(
    module_id: &str,
    target_triple: &str,
    entry_path: &str,
    all_ws_py: &[(String, String)],
    bag: &mut DiagnosticBag,
) -> Option<SsaModule<Verified>> {
    let mut src_map = serde_json::Map::new();
    for (p, s) in all_ws_py {
        src_map.insert(normalize_slash(p), Value::String(s.clone()));
    }
    let json_text = serde_json::to_string(&Value::Object(src_map)).expect("serialize py sources");
    let py_json_lit = escape_py_ascii_str(&json_text);
    let py_entry_lit = escape_py_ascii_str(entry_path);

    let bootstrap = format!(
        r#"import importlib.abc, importlib.util, json, sys, types
_UTINY_SRCS = json.loads("{py_json_lit}")
_UTINY_ENTRY = "{py_entry_lit}"
_UTINY_PREFIX = _UTINY_ENTRY.rsplit("/", 1)[0] + "/" if "/" in _UTINY_ENTRY else ""

def _utiny_lookup(fullname):
    rel = fullname.replace(".", "/")
    cands = [
        (rel + "/__init__.py", True),
        (rel + ".py", False),
    ]
    if _UTINY_PREFIX:
        cands.extend([
            (_UTINY_PREFIX + rel + "/__init__.py", True),
            (_UTINY_PREFIX + rel + ".py", False),
        ])
    for path, is_pkg in cands:
        if path in _UTINY_SRCS:
            return path, is_pkg
    return None, False

class _UTinyLoader(importlib.abc.Loader):
    def __init__(self, path, is_pkg):
        self._path = path
        self._is_pkg = is_pkg
    def create_module(self, spec):
        return None
    def exec_module(self, module):
        module.__file__ = self._path
        if self._is_pkg:
            module.__path__ = [self._path.rsplit("/", 1)[0]]
        code = compile(_UTINY_SRCS[self._path], self._path, "exec")
        exec(code, module.__dict__)

class _UTinyFinder(importlib.abc.MetaPathFinder):
    def find_spec(self, fullname, path, target=None):
        found, is_pkg = _utiny_lookup(fullname)
        if found is None:
            return None
        spec = importlib.util.spec_from_loader(fullname, _UTinyLoader(found, is_pkg), is_package=is_pkg)
        spec.origin = found
        if is_pkg:
            spec.submodule_search_locations = [found.rsplit("/", 1)[0]]
        return spec

sys.meta_path.insert(0, _UTinyFinder())
_utiny_main = types.ModuleType("__main__")
_utiny_main.__file__ = _UTINY_ENTRY
_utiny_main.__package__ = ""
sys.modules["__main__"] = _utiny_main
exec(compile(_UTINY_SRCS[_UTINY_ENTRY], _UTINY_ENTRY, "exec"), _utiny_main.__dict__)
"#
    );

    let mut script_bytes = bootstrap.into_bytes();
    script_bytes.push(0);
    let mut argv_key_bytes = b"argv".to_vec();
    argv_key_bytes.push(0);
    let mut entry_bytes = entry_path.as_bytes().to_vec();
    entry_bytes.push(0);

    let mut b = SsaModuleBuilder::new(module_id, target_triple);
    b.set_source_file(entry_path);
    let arr_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: script_bytes.len() as u64,
    });
    let boot_gid = b.add_global(GlobalData {
        name: "__utiny_py_bootstrap".to_owned(),
        ty: arr_ty,
        linkage: Linkage::Internal,
        is_const: true,
        align: 1,
        section: None,
        init: GlobalInit::Bytes(script_bytes),
        span: None,
    });
    let argv_key_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: argv_key_bytes.len() as u64,
    });
    let argv_key_gid = b.add_global(GlobalData {
        name: "__utiny_py_argv_key".to_owned(),
        ty: argv_key_ty,
        linkage: Linkage::Internal,
        is_const: true,
        align: 1,
        section: None,
        init: GlobalInit::Bytes(argv_key_bytes),
        span: None,
    });
    let entry_arr_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: entry_bytes.len() as u64,
    });
    let entry_gid = b.add_global(GlobalData {
        name: "__utiny_py_entry_path".to_owned(),
        ty: entry_arr_ty,
        linkage: Linkage::Internal,
        is_const: true,
        align: 1,
        section: None,
        init: GlobalInit::Bytes(entry_bytes),
        span: None,
    });

    let py_init = b.declare_function(
        "Py_InitializeEx",
        CallingConv::C,
        vec![SsaTypeTable::I32],
        SsaTypeTable::VOID,
        false,
    );
    let py_list_new = b.declare_function(
        "PyList_New",
        CallingConv::C,
        vec![SsaTypeTable::I64],
        SsaTypeTable::PTR,
        false,
    );
    let py_decode_fs = b.declare_function(
        "PyUnicode_DecodeFSDefault",
        CallingConv::C,
        vec![SsaTypeTable::PTR],
        SsaTypeTable::PTR,
        false,
    );
    let py_list_append = b.declare_function(
        "PyList_Append",
        CallingConv::C,
        vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
        SsaTypeTable::I32,
        false,
    );
    let py_sys_set = b.declare_function(
        "PySys_SetObject",
        CallingConv::C,
        vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
        SsaTypeTable::I32,
        false,
    );
    let py_decref = b.declare_function(
        "Py_DecRef",
        CallingConv::C,
        vec![SsaTypeTable::PTR],
        SsaTypeTable::VOID,
        false,
    );
    let py_run = b.declare_function(
        "PyRun_SimpleString",
        CallingConv::C,
        vec![SsaTypeTable::PTR],
        SsaTypeTable::I32,
        false,
    );
    let py_fin = b.declare_function(
        "Py_FinalizeEx",
        CallingConv::C,
        Vec::new(),
        SsaTypeTable::I32,
        false,
    );

    let mut fb = b.begin_function(
        "main",
        Linkage::External,
        CallingConv::C,
        vec![("argc", SsaTypeTable::I32), ("argv", SsaTypeTable::PTR)],
        SsaTypeTable::I32,
        false,
    );
    let entry = fb.new_block("entry");
    let check_argc = fb.new_block("check_argc");
    let argv_fallback = fb.new_block("argv_fallback");
    let fallback_append = fb.new_block("fallback_append");
    let argv_cond = fb.new_block("argv_cond");
    let argv_body = fb.new_block("argv_body");
    let argv_append = fb.new_block("argv_append");
    let argv_next = fb.new_block("argv_next");
    let set_argv = fb.new_block("set_argv");
    let run_boot = fb.new_block("run_boot");
    let decref_list_err = fb.new_block("decref_list_err");
    let fin_err = fb.new_block("fin_err");
    fb.set_entry(entry);

    let argc = fb.param_value(0);
    let argv = fb.param_value(1);
    let i_slot = fb.alloca(entry, SsaTypeTable::I32, 4);
    let z = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    let one = fb.emit(
        entry,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let z64 = fb.emit(
        entry,
        SsaTypeTable::I64,
        Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: 0,
        },
    );
    let null_ptr = fb.emit(entry, SsaTypeTable::PTR, Inst::ConstNull);
    fb.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: i_slot,
            val: z,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    fb.emit(
        entry,
        SsaTypeTable::VOID,
        Inst::Call {
            callee: py_init,
            args: vec![one],
        },
    );
    let argv_list = fb.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::Call {
            callee: py_list_new,
            args: vec![z64],
        },
    );
    let list_ok = fb.emit(
        entry,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Ne,
            lhs: argv_list,
            rhs: null_ptr,
        },
    );
    fb.terminate(
        entry,
        Term::CondBr {
            cond: list_ok,
            then_bb: check_argc,
            else_bb: fin_err,
        },
    );

    let has_argc = fb.emit(
        check_argc,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Sgt,
            lhs: argc,
            rhs: z,
        },
    );
    fb.terminate(
        check_argc,
        Term::CondBr {
            cond: has_argc,
            then_bb: argv_cond,
            else_bb: argv_fallback,
        },
    );

    let ep = fb.emit(
        argv_fallback,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(entry_gid),
        },
    );
    let py_e = fb.emit(
        argv_fallback,
        SsaTypeTable::PTR,
        Inst::Call {
            callee: py_decode_fs,
            args: vec![ep],
        },
    );
    let e_ok = fb.emit(
        argv_fallback,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Ne,
            lhs: py_e,
            rhs: null_ptr,
        },
    );
    fb.terminate(
        argv_fallback,
        Term::CondBr {
            cond: e_ok,
            then_bb: fallback_append,
            else_bb: decref_list_err,
        },
    );

    let fb_arc = fb.emit(
        fallback_append,
        SsaTypeTable::I32,
        Inst::Call {
            callee: py_list_append,
            args: vec![argv_list, py_e],
        },
    );
    fb.emit(
        fallback_append,
        SsaTypeTable::VOID,
        Inst::Call {
            callee: py_decref,
            args: vec![py_e],
        },
    );
    let fb_arc_ok = fb.emit(
        fallback_append,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: fb_arc,
            rhs: z,
        },
    );
    fb.terminate(
        fallback_append,
        Term::CondBr {
            cond: fb_arc_ok,
            then_bb: set_argv,
            else_bb: decref_list_err,
        },
    );

    let cur_i = fb.emit(
        argv_cond,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: i_slot,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    let more = fb.emit(
        argv_cond,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Slt,
            lhs: cur_i,
            rhs: argc,
        },
    );
    fb.terminate(
        argv_cond,
        Term::CondBr {
            cond: more,
            then_bb: argv_body,
            else_bb: set_argv,
        },
    );

    let idx64 = fb.emit(
        argv_body,
        SsaTypeTable::I64,
        Inst::SExt {
            val: cur_i,
            to: SsaTypeTable::I64,
        },
    );
    let elem_ptr = fb.emit(
        argv_body,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: argv,
            base_ty: SsaTypeTable::PTR,
            indices: vec![GepIndex::Elem(idx64)],
        },
    );
    let cstr = fb.emit(
        argv_body,
        SsaTypeTable::PTR,
        Inst::Load {
            ptr: elem_ptr,
            ty: SsaTypeTable::PTR,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let py_s = fb.emit(
        argv_body,
        SsaTypeTable::PTR,
        Inst::Call {
            callee: py_decode_fs,
            args: vec![cstr],
        },
    );
    let s_ok = fb.emit(
        argv_body,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Ne,
            lhs: py_s,
            rhs: null_ptr,
        },
    );
    fb.terminate(
        argv_body,
        Term::CondBr {
            cond: s_ok,
            then_bb: argv_append,
            else_bb: decref_list_err,
        },
    );

    let arc = fb.emit(
        argv_append,
        SsaTypeTable::I32,
        Inst::Call {
            callee: py_list_append,
            args: vec![argv_list, py_s],
        },
    );
    fb.emit(
        argv_append,
        SsaTypeTable::VOID,
        Inst::Call {
            callee: py_decref,
            args: vec![py_s],
        },
    );
    let arc_ok = fb.emit(
        argv_append,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: arc,
            rhs: z,
        },
    );
    fb.terminate(
        argv_append,
        Term::CondBr {
            cond: arc_ok,
            then_bb: argv_next,
            else_bb: decref_list_err,
        },
    );

    let next_i = fb.emit(
        argv_next,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: cur_i,
            rhs: one,
        },
    );
    fb.emit(
        argv_next,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: i_slot,
            val: next_i,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    fb.terminate(argv_next, Term::Br(argv_cond));

    let key_ptr = fb.emit(
        set_argv,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(argv_key_gid),
        },
    );
    let set_rc = fb.emit(
        set_argv,
        SsaTypeTable::I32,
        Inst::Call {
            callee: py_sys_set,
            args: vec![key_ptr, argv_list],
        },
    );
    fb.emit(
        set_argv,
        SsaTypeTable::VOID,
        Inst::Call {
            callee: py_decref,
            args: vec![argv_list],
        },
    );
    let set_ok = fb.emit(
        set_argv,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: set_rc,
            rhs: z,
        },
    );
    fb.terminate(
        set_argv,
        Term::CondBr {
            cond: set_ok,
            then_bb: run_boot,
            else_bb: fin_err,
        },
    );

    let bptr = fb.emit(
        run_boot,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(boot_gid),
        },
    );
    let rc = fb.emit(
        run_boot,
        SsaTypeTable::I32,
        Inst::Call {
            callee: py_run,
            args: vec![bptr],
        },
    );
    let frc = fb.emit(
        run_boot,
        SsaTypeTable::I32,
        Inst::Call {
            callee: py_fin,
            args: Vec::new(),
        },
    );
    let rc_bad = fb.emit(
        run_boot,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Ne,
            lhs: rc,
            rhs: z,
        },
    );
    let frc_bad = fb.emit(
        run_boot,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Ne,
            lhs: frc,
            rhs: z,
        },
    );
    let any_bad = fb.emit(
        run_boot,
        SsaTypeTable::I1,
        Inst::BinOp {
            op: BinOp::Or,
            lhs: rc_bad,
            rhs: frc_bad,
        },
    );
    let exit_code = fb.emit(
        run_boot,
        SsaTypeTable::I32,
        Inst::Select {
            cond: any_bad,
            then_val: one,
            else_val: z,
        },
    );
    fb.terminate(run_boot, Term::Ret(Some(exit_code)));

    fb.emit(
        decref_list_err,
        SsaTypeTable::VOID,
        Inst::Call {
            callee: py_decref,
            args: vec![argv_list],
        },
    );
    fb.terminate(decref_list_err, Term::Br(fin_err));

    fb.emit(
        fin_err,
        SsaTypeTable::I32,
        Inst::Call {
            callee: py_fin,
            args: Vec::new(),
        },
    );
    fb.terminate(fin_err, Term::Ret(Some(one)));
    b.finish_function(fb);

    match verify_ssa(b.finish()) {
        Ok(v) => Some(v),
        Err(eb) => {
            bag.merge(eb);
            None
        }
    }
}

fn escape_py_ascii_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii() && (c as u32) >= 0x20 && (c as u32) < 0x7f => out.push(c),
            c if (c as u32) <= 0xFFFF => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out
}
