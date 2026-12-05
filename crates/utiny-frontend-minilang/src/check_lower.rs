//! Multi-error type checker, poison cascade suppressor, `AnalysisFacts` emitter,
//! and `ModuleIrV2` lowerer for `minilang/0.1`.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::serde_json::json;
use utiny_core::source::digest_bytes;
use utiny_ir::v2::{
    BlockIrV2, CastMode, CompareOpV2, ExportFunc, FloatOp, FloatWidth, FunctionIrV2, ImportFunc,
    InstructionV2, IntOp, IntWidth, MAX_BY_VALUE_AGGREGATE_BYTES, ModuleIrV2, NominalId,
    OverflowMode, StructFieldDef, TerminatorV2, TypeId, TypeKind, TypeTable, VerifiedModuleIrV2,
};

use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::spi::{FrontendUnitOutput, UnitCompileContext};

use super::MINILANG_PROFILE;
use super::ast::{
    BinaryOp, BlockAst, CastTarget, Expr, ExprKind, FileAst, FnDecl, Item, Stmt, StructDecl,
    TypeRef, UnaryOp,
};
use super::parser::parse_file;

const PRIV_STRUCT_MARKER: &str = "(priv)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MiniType {
    I32,
    I64,
    F64,
    Bool,
    Struct(usize),
    Error,
}

impl MiniType {
    fn is_numeric(self) -> bool {
        matches!(self, Self::I32 | Self::I64 | Self::F64)
    }

    fn is_integer(self) -> bool {
        matches!(self, Self::I32 | Self::I64)
    }
}

#[derive(Debug, Clone)]
struct StructFieldInfo {
    name: String,
    ty: MiniType,
}

#[derive(Debug, Clone)]
struct StructInfo {
    display_name: String,
    fields: Vec<StructFieldInfo>,
    ir_id: Option<TypeId>,
}

#[derive(Debug, Clone)]
struct LocalFnInfo {
    name: String,
    canonical_name: String,
    is_pub: bool,
    file: String,
    name_span: Range<usize>,
    param_names: Vec<String>,
    param_spans: Vec<Range<usize>>,
    params: Vec<MiniType>,
    ret_ty: MiniType,
    local_fn_idx: usize,
}

#[derive(Debug, Clone)]
struct ImportedFnInfo {
    symbol: String,
    is_public: bool,
    params: Vec<MiniType>,
    ret_ty: MiniType,
}

#[derive(Debug, Clone)]
struct LocalVar {
    slot: usize,
    ty: MiniType,
    decl_file: String,
    decl_span: Range<usize>,
    poison_root: Option<String>,
    is_param: bool,
    read_count: usize,
    write_count: usize,
    last_write_span: Option<Range<usize>>,
}

#[derive(Debug, Clone)]
struct ExprResult {
    ty: MiniType,
    poison_root: Option<String>,
    cascade_recorded: bool,
    decl_info: Option<(String, Range<usize>, String)>,
}

impl ExprResult {
    fn ok(ty: MiniType) -> Self {
        Self {
            ty,
            poison_root: None,
            cascade_recorded: false,
            decl_info: None,
        }
    }

    fn ok_ident(ty: MiniType, file: String, span: Range<usize>, name: String) -> Self {
        Self {
            ty,
            poison_root: None,
            cascade_recorded: false,
            decl_info: Some((file, span, name)),
        }
    }

    fn error(poison_root: Option<String>, cascade_recorded: bool) -> Self {
        Self {
            ty: MiniType::Error,
            poison_root,
            cascade_recorded,
            decl_info: None,
        }
    }
}

struct ModuleEnv<'a> {
    module_id: String,
    sources: BTreeMap<String, &'a str>,
    table: TypeTable,
    structs: Vec<StructInfo>,
    local_struct_by_name: BTreeMap<String, usize>,
    imported_struct_by_key: BTreeMap<(String, String), usize>,
    private_imported_structs: BTreeSet<(String, String)>,
    local_fns: Vec<LocalFnInfo>,
    local_fn_by_name: BTreeMap<String, usize>,
    imported_modules: BTreeSet<String>,
    imported_fns: BTreeMap<(String, String), ImportedFnInfo>,
    imports_ir: Vec<ImportFunc>,
    import_idx_by_sym: BTreeMap<String, usize>,
    facts: AnalysisFacts,
    collect_facts: bool,
    bag: DiagnosticBag,
}

impl<'a> ModuleEnv<'a> {
    fn type_name(&self, ty: MiniType) -> String {
        match ty {
            MiniType::I32 => "i32".to_owned(),
            MiniType::I64 => "i64".to_owned(),
            MiniType::F64 => "f64".to_owned(),
            MiniType::Bool => "bool".to_owned(),
            MiniType::Struct(idx) => self.structs[idx].display_name.clone(),
            MiniType::Error => "<error>".to_owned(),
        }
    }

    fn ir_type(&self, ty: MiniType) -> Option<TypeId> {
        match ty {
            MiniType::I32 => Some(self.table.i32_id()),
            MiniType::I64 => Some(self.table.i64_id()),
            MiniType::F64 => Some(self.table.f64_id()),
            MiniType::Bool => Some(self.table.bool_id()),
            MiniType::Struct(idx) => self.structs[idx].ir_id,
            MiniType::Error => None,
        }
    }

    fn snippet(&self, file: &str, span: &Range<usize>) -> &str {
        self.sources
            .get(file)
            .and_then(|src| src.get(span.start..span.end))
            .unwrap_or("")
    }

    fn push_diag(&mut self, mut diag: Diagnostic) -> String {
        let fp = diag
            .fingerprint
            .clone()
            .unwrap_or_else(|| diag.compute_fingerprint().0);
        diag.fingerprint = Some(fp.clone());
        self.bag.push(diag);
        fp
    }

    fn import_dep_module(&mut self, dep_id: &str, dep_vmod: &VerifiedModuleIrV2) {
        let dep_mod = dep_vmod.module();
        let pub_prefix = format!("{dep_id}::");
        let priv_prefix = format!("{dep_id}::{PRIV_STRUCT_MARKER}");

        // 1. Discover public & private structs declared in dep_mod's local_type_table
        let mut dep_type_memo: BTreeMap<TypeId, MiniType> = BTreeMap::new();
        for (idx, kind) in dep_mod.local_type_table.entries().iter().enumerate() {
            if let TypeKind::Struct { nominal_id, .. } = kind {
                if let Some(short) = nominal_id.name.strip_prefix(&priv_prefix) {
                    self.private_imported_structs
                        .insert((dep_id.to_owned(), short.to_owned()));
                } else if let Some(short) = nominal_id.name.strip_prefix(&pub_prefix) {
                    let dep_tid = TypeId(idx as u32);
                    if let Some(MiniType::Struct(sidx)) =
                        self.import_ir_type(&dep_mod.local_type_table, dep_tid, &mut dep_type_memo)
                    {
                        self.imported_struct_by_key
                            .insert((dep_id.to_owned(), short.to_owned()), sidx);
                    }
                }
            }
        }

        // 2. Discover exported and private functions for visibility checking & typing
        for exp in &dep_mod.exports {
            let member = if let Some(short) = exp.symbol.strip_prefix(&pub_prefix) {
                short.to_owned()
            } else {
                exp.symbol.clone()
            };
            let mut params = Vec::with_capacity(exp.params.len());
            let mut ok = true;
            for &ptid in &exp.params {
                if let Some(mt) =
                    self.import_ir_type(&dep_mod.local_type_table, ptid, &mut dep_type_memo)
                {
                    params.push(mt);
                } else {
                    ok = false;
                    break;
                }
            }
            let ret_ty = if exp.results.len() == 1 {
                self.import_ir_type(
                    &dep_mod.local_type_table,
                    exp.results[0],
                    &mut dep_type_memo,
                )
            } else {
                None
            };
            if let (true, Some(rt)) = (ok, ret_ty) {
                self.imported_fns.insert(
                    (dep_id.to_owned(), member),
                    ImportedFnInfo {
                        symbol: exp.symbol.clone(),
                        is_public: exp.is_public,
                        params,
                        ret_ty: rt,
                    },
                );
            }
        }
    }

    fn import_ir_type(
        &mut self,
        dep_table: &TypeTable,
        tid: TypeId,
        memo: &mut BTreeMap<TypeId, MiniType>,
    ) -> Option<MiniType> {
        if let Some(&cached) = memo.get(&tid) {
            return Some(cached);
        }
        let kind = dep_table.get(tid)?.clone();
        let mt = match kind {
            TypeKind::Bool => MiniType::Bool,
            TypeKind::Int {
                width: IntWidth::I32,
                signed: true,
            } => MiniType::I32,
            TypeKind::Int {
                width: IntWidth::I64,
                signed: true,
            } => MiniType::I64,
            TypeKind::Float {
                width: FloatWidth::F64,
            } => MiniType::F64,
            TypeKind::Struct {
                nominal_id,
                fields,
                size,
                align,
                has_flex_array,
            } => {
                let mut local_fields = Vec::with_capacity(fields.len());
                let mut ir_fields = Vec::with_capacity(fields.len());
                for f in fields {
                    let fmt = self.import_ir_type(dep_table, f.ty, memo)?;
                    let fir = self.ir_type(fmt)?;
                    local_fields.push(StructFieldInfo {
                        name: f.name.clone(),
                        ty: fmt,
                    });
                    ir_fields.push(StructFieldDef {
                        name: f.name,
                        ty: fir,
                        byte_offset: f.byte_offset,
                        bitfield: f.bitfield,
                        embedded: f.embedded,
                    });
                }
                let display_name = nominal_id.name.clone();
                let ir_id = self.table.intern(TypeKind::Struct {
                    nominal_id,
                    fields: ir_fields,
                    size,
                    align,
                    has_flex_array,
                });
                let sidx = self.structs.len();
                self.structs.push(StructInfo {
                    display_name,
                    fields: local_fields,
                    ir_id: Some(ir_id),
                });
                MiniType::Struct(sidx)
            }
            _ => return None,
        };
        memo.insert(tid, mt);
        Some(mt)
    }

    fn resolve_type_ref(&mut self, file: &str, tref: &TypeRef, anchor: &str) -> MiniType {
        if let Some(mod_name) = &tref.module {
            if !self.imported_modules.contains(mod_name) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-IMPORT",
                    "import",
                    format!("module `{mod_name}` is not imported in this file"),
                    SourceSpan {
                        file: file.to_owned(),
                        start: tref.span.start,
                        end: tref.span.end,
                    },
                    format!("add `import {mod_name};` at the top of `{file}`"),
                );
                diag.anchor = Some(format!("{anchor}/import:{mod_name}"));
                self.push_diag(*diag);
                return MiniType::Error;
            }
            let key = (mod_name.clone(), tref.name.clone());
            if let Some(&sidx) = self.imported_struct_by_key.get(&key) {
                return MiniType::Struct(sidx);
            }
            if self.private_imported_structs.contains(&key) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-UNEXPORTED",
                    "type_check",
                    format!(
                        "struct `{mod_name}::{}` is private to module `{mod_name}`",
                        tref.name
                    ),
                    SourceSpan {
                        file: file.to_owned(),
                        start: tref.span.start,
                        end: tref.span.end,
                    },
                    format!(
                        "mark `struct {}` as `pub struct {}` in module `{mod_name}`",
                        tref.name, tref.name
                    ),
                );
                diag.anchor = Some(format!("{anchor}/unexported:{mod_name}::{}", tref.name));
                self.push_diag(*diag);
                return MiniType::Error;
            }
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-BIND",
                "bind",
                format!("unknown type `{mod_name}::{}`", tref.name),
                SourceSpan {
                    file: file.to_owned(),
                    start: tref.span.start,
                    end: tref.span.end,
                },
                format!(
                    "check that `{}` is declared `pub struct` in module `{mod_name}`",
                    tref.name
                ),
            );
            diag.anchor = Some(format!("{anchor}/type:{mod_name}::{}", tref.name));
            self.push_diag(*diag);
            return MiniType::Error;
        }

        match tref.name.as_str() {
            "i32" => MiniType::I32,
            "i64" => MiniType::I64,
            "f64" => MiniType::F64,
            "bool" => MiniType::Bool,
            other => {
                if let Some(&sidx) = self.local_struct_by_name.get(other) {
                    MiniType::Struct(sidx)
                } else {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-BIND",
                        "bind",
                        format!("unknown type `{other}`"),
                        SourceSpan {
                            file: file.to_owned(),
                            start: tref.span.start,
                            end: tref.span.end,
                        },
                        "use `i32`, `i64`, `f64`, `bool`, or a declared struct name",
                    );
                    diag.anchor = Some(format!("{anchor}/type:{other}"));
                    self.push_diag(*diag);
                    MiniType::Error
                }
            }
        }
    }

    fn ensure_import_fn(
        &mut self,
        symbol: &str,
        params: Vec<TypeId>,
        results: Vec<TypeId>,
        source: SourceSpan,
    ) -> usize {
        if let Some(&idx) = self.import_idx_by_sym.get(symbol) {
            return idx;
        }
        let idx = self.imports_ir.len();
        self.imports_ir.push(ImportFunc {
            symbol: symbol.to_owned(),
            params,
            results,
            source,
        });
        self.import_idx_by_sym.insert(symbol.to_owned(), idx);
        idx
    }
}

pub fn compile_module(ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
    let mut bag = DiagnosticBag::new(ctx.limits);
    let mut sorted_files = ctx.module.files.clone();
    sorted_files.sort();

    let mut sources: BTreeMap<String, &str> = BTreeMap::new();
    let mut file_digests: Vec<String> = Vec::with_capacity(sorted_files.len());
    let mut digest_buf = Vec::new();
    digest_buf.extend_from_slice(b"utiny.minilang.v01.unit.key.v1\0");
    digest_buf.extend_from_slice(ctx.module.module_id.as_bytes());
    digest_buf.push(0);

    for fpath in &sorted_files {
        let Some(cf) = ctx
            .workspace
            .snapshot
            .files
            .iter()
            .find(|f| f.logical_path == *fpath)
        else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PROJECT-MISSING-FILE",
                format!("module file missing from workspace snapshot: {fpath}"),
                "ensure all module files are captured in workspace snapshot",
            ));
            continue;
        };
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {fpath}"),
                "save source files as UTF-8",
            ));
            continue;
        };
        sources.insert(fpath.clone(), src);
        digest_buf.extend_from_slice(b"file:");
        digest_buf.extend_from_slice(fpath.as_bytes());
        digest_buf.push(b'=');
        digest_buf.extend_from_slice(cf.digest.as_bytes());
        digest_buf.push(b'\n');
        file_digests.push(cf.digest.clone());
    }

    let source_digest = if file_digests.len() == 1 {
        file_digests.remove(0)
    } else {
        digest_bytes(&digest_buf)
    };

    if bag.has_errors() {
        return FrontendUnitOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest,
            interface_digest: String::new(),
            module_ir: None,
            facts: AnalysisFacts::default(),
            diagnostics: bag,
        };
    }

    // Pass 1: Parse every file in this module with multi-error recovery
    let mut parsed_files: Vec<FileAst> = Vec::with_capacity(sorted_files.len());
    for fpath in &sorted_files {
        if let Some(&src) = sources.get(fpath.as_str()) {
            parsed_files.push(parse_file(fpath, src, &mut bag));
        }
    }

    let mut env = ModuleEnv {
        module_id: ctx.module.module_id.clone(),
        sources,
        table: TypeTable::new_v2(),
        structs: Vec::new(),
        local_struct_by_name: BTreeMap::new(),
        imported_struct_by_key: BTreeMap::new(),
        private_imported_structs: BTreeSet::new(),
        local_fns: Vec::new(),
        local_fn_by_name: BTreeMap::new(),
        imported_modules: BTreeSet::new(),
        imported_fns: BTreeMap::new(),
        imports_ir: Vec::new(),
        import_idx_by_sym: BTreeMap::new(),
        facts: AnalysisFacts::default(),
        collect_facts: ctx.collect_facts,
        bag,
    };

    // Pass 2: Validate imports & populate imported symbols/structs from `ctx.dep_exports`
    let known_ws_mods: BTreeSet<&str> = ctx
        .workspace
        .modules
        .iter()
        .map(|m| m.module_id.as_str())
        .collect();
    for ast in &parsed_files {
        for imp in &ast.imports {
            if !known_ws_mods.contains(imp.module_name.as_str()) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-IMPORT",
                    "import",
                    format!(
                        "imported module `{}` not found in workspace",
                        imp.module_name
                    ),
                    SourceSpan {
                        file: ast.file.clone(),
                        start: imp.name_span.start,
                        end: imp.name_span.end,
                    },
                    "add the module to the workspace manifest or check the module name",
                );
                diag.anchor = Some(format!("mod:{}/import:{}", env.module_id, imp.module_name));
                env.push_diag(*diag);
                continue;
            }
            if env.imported_modules.insert(imp.module_name.clone()) {
                if let Some(dep_vmod) = ctx.dep_exports.get(&imp.module_name) {
                    env.import_dep_module(&imp.module_name, dep_vmod);
                }
            }
        }
    }

    // Pass 3: Collect and layout local structs (with cycle detection)
    let mut local_struct_decls: Vec<(String, StructDecl)> = Vec::new();
    let mut local_fn_decls: Vec<(String, FnDecl)> = Vec::new();
    for ast in &parsed_files {
        for item in &ast.items {
            match item {
                Item::Struct(sd) => {
                    if env.local_struct_by_name.contains_key(&sd.name) {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-BIND",
                            "bind",
                            format!("duplicate struct declaration `{}`", sd.name),
                            SourceSpan {
                                file: ast.file.clone(),
                                start: sd.name_span.start,
                                end: sd.name_span.end,
                            },
                            "rename or remove the duplicate struct declaration",
                        );
                        diag.anchor = Some(format!("struct:{}:dup", sd.name));
                        env.push_diag(*diag);
                        continue;
                    }
                    let sidx = env.structs.len();
                    env.structs.push(StructInfo {
                        display_name: sd.name.clone(),
                        fields: Vec::new(),
                        ir_id: None,
                    });
                    env.local_struct_by_name.insert(sd.name.clone(), sidx);
                    local_struct_decls.push((ast.file.clone(), sd.clone()));
                }
                Item::Function(fd) => {
                    local_fn_decls.push((ast.file.clone(), fd.clone()));
                }
            }
        }
    }

    let mut struct_state: BTreeMap<usize, u8> = BTreeMap::new();
    let decl_by_sidx: BTreeMap<usize, (String, StructDecl)> = local_struct_decls
        .into_iter()
        .map(|(f, sd)| (env.local_struct_by_name[&sd.name], (f, sd)))
        .collect();
    let sidx_list: Vec<usize> = decl_by_sidx.keys().copied().collect();
    for sidx in sidx_list {
        resolve_local_struct(&mut env, sidx, &decl_by_sidx, &mut struct_state);
    }

    // Pass 4: Register all local function signatures
    let mut accepted_fns: Vec<(usize, String, FnDecl)> = Vec::new();
    for (file, fd) in local_fn_decls {
        if env.local_fn_by_name.contains_key(&fd.name) {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-BIND",
                "bind",
                format!("duplicate function declaration `{}`", fd.name),
                SourceSpan {
                    file: file.clone(),
                    start: fd.name_span.start,
                    end: fd.name_span.end,
                },
                "rename or remove the duplicate function definition",
            );
            diag.anchor = Some(format!("fn:{}:dup", fd.name));
            env.push_diag(*diag);
            continue;
        }
        let mut seen_params = BTreeSet::new();
        let mut param_names = Vec::with_capacity(fd.params.len());
        let mut param_spans = Vec::with_capacity(fd.params.len());
        let mut param_tys = Vec::with_capacity(fd.params.len());
        for p in &fd.params {
            if !seen_params.insert(p.name.clone()) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-BIND",
                    "bind",
                    format!("duplicate parameter `{}` in function `{}`", p.name, fd.name),
                    SourceSpan {
                        file: file.clone(),
                        start: p.name_span.start,
                        end: p.name_span.end,
                    },
                    "give each parameter a distinct name",
                );
                diag.anchor = Some(format!("fn:{}/param:{}:dup", fd.name, p.name));
                env.push_diag(*diag);
            }
            let pty =
                env.resolve_type_ref(&file, &p.ty, &format!("fn:{}/param:{}", fd.name, p.name));
            param_names.push(p.name.clone());
            param_spans.push(p.name_span.clone());
            param_tys.push(pty);
        }
        let ret_ty = env.resolve_type_ref(&file, &fd.ret_ty, &format!("fn:{}/ret", fd.name));

        // Validate `main` signature against EntrySignaturePolicy::I32Return
        if fd.name == "main"
            && (!param_tys.is_empty() || (ret_ty != MiniType::I32 && ret_ty != MiniType::Error))
        {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-ENTRY",
                "bind",
                "invalid `main` function signature: `main` must take no parameters and return `i32`",
                SourceSpan {
                    file: file.clone(),
                    start: fd.name_span.start,
                    end: fd.name_span.end,
                },
                "declare `pub fn main() -> i32 { ... }` or `fn main() -> i32 { ... }`",
            );
            diag.expected = Some(Box::new(json!("fn() -> i32")));
            diag.actual = Some(Box::new(json!(format!(
                "fn({}) -> {}",
                param_tys
                    .iter()
                    .map(|&t| env.type_name(t))
                    .collect::<Vec<_>>()
                    .join(", "),
                env.type_name(ret_ty)
            ))));
            diag.anchor = Some("fn:main/entry".to_owned());
            diag.constraint_id = Some("entry.executable".to_owned());
            env.push_diag(*diag);
        }

        let canonical_name = if fd.name == "main" {
            "main".to_owned()
        } else {
            format!("{}::{}", env.module_id, fd.name)
        };
        let local_fn_idx = env.local_fns.len();
        if env.collect_facts {
            let param_strs: Vec<String> = param_tys.iter().map(|&t| env.type_name(t)).collect();
            let ret_str = env.type_name(ret_ty);
            let def_digest = digest_bytes(env.snippet(&file, &fd.span).as_bytes());
            env.facts.declare(
                &canonical_name,
                &file,
                &fd.name_span,
                EntityKind::FunctionV2 {
                    params: param_strs,
                    results: vec![ret_str],
                    definition_digest: Some(def_digest),
                },
            );
        }
        env.local_fns.push(LocalFnInfo {
            name: fd.name.clone(),
            canonical_name,
            is_pub: fd.is_pub || fd.name == "main",
            file: file.clone(),
            name_span: fd.name_span.clone(),
            param_names,
            param_spans,
            params: param_tys,
            ret_ty,
            local_fn_idx,
        });
        env.local_fn_by_name.insert(fd.name.clone(), local_fn_idx);
        accepted_fns.push((local_fn_idx, file, fd));
    }

    // Pass 5: Type-check and lower all function bodies (continuing across errors!)
    let mut lowered_fns: Vec<Option<FunctionIrV2>> = vec![None; env.local_fns.len()];
    for (fn_idx, file, fd) in &accepted_fns {
        let ir_fn = check_and_lower_fn(&mut env, *fn_idx, file, fd);
        lowered_fns[*fn_idx] = ir_fn;
    }

    if env.bag.has_errors() {
        return FrontendUnitOutput {
            module_id: env.module_id,
            source_digest,
            interface_digest: String::new(),
            module_ir: None,
            facts: env.facts,
            diagnostics: env.bag,
        };
    }

    // Pass 6: Assemble verified `ModuleIrV2`
    let mut functions = Vec::with_capacity(lowered_fns.len());
    for f_opt in lowered_fns {
        let Some(f) = f_opt else {
            return FrontendUnitOutput {
                module_id: env.module_id,
                source_digest,
                interface_digest: String::new(),
                module_ir: None,
                facts: env.facts,
                diagnostics: env.bag,
            };
        };
        functions.push(f);
    }

    let mut exports = Vec::with_capacity(env.local_fns.len());
    for finfo in &env.local_fns {
        let params: Vec<TypeId> = finfo
            .params
            .iter()
            .filter_map(|&t| env.ir_type(t))
            .collect();
        let results: Vec<TypeId> = env.ir_type(finfo.ret_ty).into_iter().collect();
        exports.push(ExportFunc {
            symbol: finfo.canonical_name.clone(),
            local_fn_idx: finfo.local_fn_idx,
            params,
            results,
            is_public: finfo.is_pub,
        });
    }

    let mut module_ir = ModuleIrV2 {
        module_id: env.module_id.clone(),
        language_profile: MINILANG_PROFILE.to_owned(),
        target: ctx.target.to_owned(),
        snapshot_id: ctx.snapshot_id.to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: env.table,
        exports,
        imports: env.imports_ir,
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
    };
    let interface_digest = module_ir.compute_interface_digest();
    module_ir.interface_digest = interface_digest.clone();

    FrontendUnitOutput {
        module_id: env.module_id,
        source_digest,
        interface_digest,
        module_ir: Some(module_ir),
        facts: env.facts,
        diagnostics: env.bag,
    }
}

fn align_up(offset: u64, align: u64) -> u64 {
    let a = align.max(1);
    let rem = offset % a;
    if rem == 0 { offset } else { offset + (a - rem) }
}

fn resolve_local_struct(
    env: &mut ModuleEnv<'_>,
    sidx: usize,
    decls: &BTreeMap<usize, (String, StructDecl)>,
    state: &mut BTreeMap<usize, u8>,
) -> bool {
    match state.get(&sidx).copied().unwrap_or(0) {
        2 => return env.structs[sidx].ir_id.is_some(),
        1 => return false,
        _ => {}
    }
    state.insert(sidx, 1);
    let Some((file, sd)) = decls.get(&sidx).cloned() else {
        state.insert(sidx, 2);
        return env.structs[sidx].ir_id.is_some();
    };

    let mut seen_fields = BTreeSet::new();
    let mut fields = Vec::with_capacity(sd.fields.len());
    let mut ir_fields = Vec::with_capacity(sd.fields.len());
    let mut offset = 0u64;
    let mut max_align = 1u64;
    let mut layout_ok = true;

    for f in &sd.fields {
        if !seen_fields.insert(f.name.clone()) {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-TYPE-FIELD",
                "type_check",
                format!("duplicate field `{}` in struct `{}`", f.name, sd.name),
                SourceSpan {
                    file: file.clone(),
                    start: f.name_span.start,
                    end: f.name_span.end,
                },
                "give each struct field a unique name",
            );
            diag.anchor = Some(format!("struct:{}/field:{}:dup", sd.name, f.name));
            env.push_diag(*diag);
            layout_ok = false;
            continue;
        }
        let fty = env.resolve_type_ref(
            &file,
            &f.ty,
            &format!("struct:{}/field:{}", sd.name, f.name),
        );
        if let MiniType::Struct(target_sidx) = fty {
            if decls.contains_key(&target_sidx) {
                let target_state = state.get(&target_sidx).copied().unwrap_or(0);
                if target_state == 1 {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-FIELD",
                        "type_check",
                        format!(
                            "recursive by-value struct field `{}` in struct `{}` forms a cycle",
                            f.name, sd.name
                        ),
                        SourceSpan {
                            file: file.clone(),
                            start: f.span.start,
                            end: f.span.end,
                        },
                        "break the recursive struct cycle so structs have finite size",
                    );
                    diag.anchor = Some(format!("struct:{}/cycle:{}", sd.name, f.name));
                    env.push_diag(*diag);
                    layout_ok = false;
                    fields.push(StructFieldInfo {
                        name: f.name.clone(),
                        ty: MiniType::Error,
                    });
                    continue;
                }
                if !resolve_local_struct(env, target_sidx, decls, state) {
                    layout_ok = false;
                }
            }
        }
        fields.push(StructFieldInfo {
            name: f.name.clone(),
            ty: fty,
        });
        if let Some(ir_ty) = env.ir_type(fty) {
            let fsize = env.table.size_of(ir_ty).unwrap_or(0);
            let falign = env.table.align_of(ir_ty).unwrap_or(1).max(1);
            offset = align_up(offset, falign);
            let byte_offset = offset;
            offset = offset.saturating_add(fsize);
            max_align = max_align.max(falign);
            ir_fields.push(StructFieldDef {
                name: f.name.clone(),
                ty: ir_ty,
                byte_offset,
                bitfield: None,
                embedded: false,
            });
        } else {
            layout_ok = false;
        }
    }

    let size = align_up(offset, max_align);
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-FIELD",
            "type_check",
            format!("struct `{}` exceeds 64 KiB by-value size limit", sd.name),
            SourceSpan {
                file: file.clone(),
                start: sd.name_span.start,
                end: sd.name_span.end,
            },
            "reduce the size of struct fields",
        );
        diag.anchor = Some(format!("struct:{}/size", sd.name));
        env.push_diag(*diag);
        layout_ok = false;
    }

    env.structs[sidx].fields = fields;
    if layout_ok {
        let nominal_name = if sd.is_pub {
            format!("{}::{}", env.module_id, sd.name)
        } else {
            format!("{}::{PRIV_STRUCT_MARKER}{}", env.module_id, sd.name)
        };
        let layout_key: Vec<(&str, u64)> = ir_fields
            .iter()
            .map(|f| (f.name.as_str(), f.byte_offset))
            .collect();
        let def_digest = digest_bytes(
            format!("{MINILANG_PROFILE}:{nominal_name}:{size}:{max_align}:false:{layout_key:?}")
                .as_bytes(),
        );
        let ir_id = env.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: MINILANG_PROFILE.to_owned(),
                file,
                name: nominal_name,
                def_digest,
            },
            fields: ir_fields,
            size,
            align: max_align,
            has_flex_array: false,
        });
        env.structs[sidx].ir_id = Some(ir_id);
    }

    state.insert(sidx, 2);
    env.structs[sidx].ir_id.is_some()
}

struct FnLowerer<'a, 'b> {
    env: &'a mut ModuleEnv<'b>,
    file: &'a str,
    fn_name: String,
    caller_canonical: String,
    ret_ty: MiniType,
    scopes: Vec<BTreeMap<String, LocalVar>>,
    next_slot: usize,
    blocks: Vec<BlockIrV2>,
    cur: usize,
    terminated: bool,
    emit_ir: bool,
    call_counter: usize,
    op_counter: usize,
    ret_counter: usize,
}

impl<'a, 'b> FnLowerer<'a, 'b> {
    fn span(&self, r: &Range<usize>) -> SourceSpan {
        SourceSpan {
            file: self.file.to_owned(),
            start: r.start,
            end: r.end,
        }
    }

    fn alloc_slot(&mut self, range: &Range<usize>, ty: MiniType) -> Option<usize> {
        let slot = self.next_slot;
        if let Err(diag) = utiny_frontend_spi::local_slot_limit(self.file, range.clone(), slot) {
            self.env.push_diag(*diag);
            self.emit_ir = false;
            return None;
        }
        self.next_slot += 1;
        if let Some(ir_ty) = self.env.ir_type(ty) {
            self.push_inst(InstructionV2::Local(slot, ir_ty));
        }
        Some(slot)
    }

    fn push_inst(&mut self, inst: InstructionV2) {
        if self.emit_ir && !self.terminated {
            self.blocks[self.cur].instructions.push(inst);
        }
    }

    fn finish_block(&mut self, term: TerminatorV2) {
        if self.emit_ir && !self.terminated {
            self.blocks[self.cur].terminator = term;
            self.terminated = true;
        }
    }

    fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        idx
    }

    fn switch_to(&mut self, blk: usize) {
        self.cur = blk;
        self.terminated = false;
    }

    fn lookup_var(&self, name: &str) -> Option<&LocalVar> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v);
            }
        }
        None
    }

    fn lookup_var_mut(&mut self, name: &str) -> Option<&mut LocalVar> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(v) = scope.get_mut(name) {
                return Some(v);
            }
        }
        None
    }

    fn check_unused_scope(&mut self, scope: &BTreeMap<String, LocalVar>) {
        for (name, var) in scope {
            if var.ty == MiniType::Error || name.starts_with('_') {
                continue;
            }
            if var.read_count == 0 {
                if var.is_param {
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNUSED-PARAM",
                        "type_check",
                        format!("unused parameter `{name}`"),
                        self.span(&var.decl_span),
                        format!("prefix unused parameter with `_{name}`"),
                    );
                    w.anchor = Some(format!("fn:{}/unused_param:{name}", self.fn_name));
                    self.env.push_diag(*w);
                } else if var.write_count > 0 {
                    let wsp = var
                        .last_write_span
                        .clone()
                        .unwrap_or_else(|| var.decl_span.clone());
                    let mut w = Diagnostic::warning_with_span(
                        "W-WRITE-ONLY-LOCAL",
                        "type_check",
                        format!("value assigned to `{name}` is never read"),
                        self.span(&wsp),
                        format!("read `{name}` or remove the unused assignment"),
                    );
                    w.anchor = Some(format!("fn:{}/write_only:{name}", self.fn_name));
                    w.related.push(
                        RelatedSpan::new(
                            &var.decl_file,
                            var.decl_span.start,
                            var.decl_span.end,
                            format!("variable `{name}` declared here"),
                        )
                        .with_kind("declaration"),
                    );
                    self.env.push_diag(*w);
                } else {
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNUSED-LOCAL",
                        "type_check",
                        format!("unused variable `{name}`"),
                        self.span(&var.decl_span),
                        format!("remove `{name}` or prefix with `_{name}`"),
                    );
                    w.anchor = Some(format!("fn:{}/unused_local:{name}", self.fn_name));
                    self.env.push_diag(*w);
                }
            }
        }
    }

    fn attach_ident_typo_help(&self, name: &str, diag: &mut Diagnostic) {
        let mut cands: Vec<(String, String, Range<usize>)> = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (k, v) in sc {
                if v.ty != MiniType::Error && !cands.iter().any(|(n, _, _)| n == k) {
                    cands.push((k.clone(), v.decl_file.clone(), v.decl_span.clone()));
                }
            }
        }
        if let Some(best) = find_similar_name(name, cands.iter().map(|(n, _, _)| n.as_str())) {
            *diag.help = vec![format!(
                "a local variable with a similar name exists: '{best}'"
            )];
            if let Some((_, dfile, dspan)) = cands.iter().find(|(n, _, _)| n == best) {
                diag.related.push(
                    RelatedSpan::new(
                        dfile,
                        dspan.start,
                        dspan.end,
                        format!("similarly named variable `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
        }
    }

    fn record_cascade_once(&mut self, res: &ExprResult) -> ExprResult {
        if !res.cascade_recorded {
            self.env
                .bag
                .record_suppressed_cascade(res.poison_root.as_deref());
        }
        ExprResult::error(res.poison_root.clone(), true)
    }

    fn lower_block(&mut self, block: &BlockAst) -> bool {
        self.scopes.push(BTreeMap::new());
        let mut definitely_returns = false;
        let mut terminated_span: Option<Range<usize>> = None;
        let mut warned_unreachable = false;
        for stmt in &block.stmts {
            if let Some(ref tspan) = terminated_span {
                if !warned_unreachable {
                    warned_unreachable = true;
                    let sspan = stmt_span(stmt);
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNREACHABLE-CODE",
                        "type_check",
                        "unreachable statement after terminating control flow",
                        self.span(&sspan),
                        "remove the dead statement or adjust control flow",
                    );
                    w.anchor = Some(format!("fn:{}/unreachable:{}", self.fn_name, sspan.start));
                    w.related.push(
                        RelatedSpan::new(
                            self.file,
                            tspan.start,
                            tspan.end,
                            "control flow terminates here",
                        )
                        .with_kind("terminator"),
                    );
                    self.env.push_diag(*w);
                }
            }
            if self.lower_stmt(stmt) {
                definitely_returns = true;
                if terminated_span.is_none() {
                    terminated_span = Some(stmt_span(stmt));
                }
            }
        }
        if let Some(popped) = self.scopes.pop() {
            self.check_unused_scope(&popped);
        }
        definitely_returns
    }

    fn lower_stmt(&mut self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Let {
                name,
                name_span,
                ty,
                init,
                ..
            } => {
                let declared_ty = ty.as_ref().map(|tr| {
                    self.env.resolve_type_ref(
                        self.file,
                        tr,
                        &format!("fn:{}/let:{name}", self.fn_name),
                    )
                });
                let init_res = self.lower_expr(init, declared_ty);

                let (final_ty, poison_root) = match declared_ty {
                    Some(MiniType::Error) => (MiniType::Error, init_res.poison_root.clone()),
                    Some(exp_ty) => {
                        if init_res.ty == MiniType::Error {
                            let suppressed = self.record_cascade_once(&init_res);
                            (MiniType::Error, suppressed.poison_root)
                        } else if init_res.ty == exp_ty {
                            (exp_ty, None)
                        } else {
                            let fp = self.emit_assign_mismatch(
                                exp_ty,
                                &init_res,
                                &init.span,
                                format!("fn:{}/let:{name}", self.fn_name),
                            );
                            self.env.bag.poison_symbol(
                                format!("fn:{}/local:{name}", self.fn_name),
                                fp.clone(),
                            );
                            self.emit_ir = false;
                            (MiniType::Error, Some(fp))
                        }
                    }
                    None => {
                        if init_res.ty == MiniType::Error {
                            let suppressed = self.record_cascade_once(&init_res);
                            (MiniType::Error, suppressed.poison_root)
                        } else {
                            (init_res.ty, None)
                        }
                    }
                };

                if self.env.collect_facts && final_ty != MiniType::Error {
                    let ty_str = self.env.type_name(final_ty);
                    self.env
                        .facts
                        .declare(name, self.file, name_span, EntityKind::LocalV2(ty_str));
                }

                let slot = if self.emit_ir && final_ty != MiniType::Error {
                    let s = self.alloc_slot(name_span, final_ty).unwrap_or(0);
                    self.push_inst(InstructionV2::StoreLocal(s));
                    s
                } else {
                    0
                };

                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        name.clone(),
                        LocalVar {
                            slot,
                            ty: final_ty,
                            decl_file: self.file.to_owned(),
                            decl_span: name_span.clone(),
                            poison_root,
                            is_param: false,
                            read_count: 0,
                            write_count: 0,
                            last_write_span: None,
                        },
                    );
                }
                false
            }
            Stmt::Assign {
                target,
                target_span,
                value,
                ..
            } => {
                let existing = self.lookup_var(target).cloned();
                let Some(var) = existing else {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-BIND",
                        "bind",
                        format!("cannot assign to undeclared variable `{target}`"),
                        self.span(target_span),
                        format!(
                            "declare `{target}` with `let {target}: Type = ...;` before assigning"
                        ),
                    );
                    diag.anchor = Some(format!("fn:{}/assign:{target}:undef", self.fn_name));
                    self.attach_ident_typo_help(target, &mut diag);
                    self.env.push_diag(*diag);
                    self.emit_ir = false;
                    let _ = self.lower_expr(value, None);
                    return false;
                };
                if let Some(vm) = self.lookup_var_mut(target) {
                    vm.write_count += 1;
                    vm.last_write_span = Some(target_span.clone());
                }
                if self.env.collect_facts {
                    self.env.facts.local(self.file, target_span, &var.decl_span);
                }
                let expected = (var.ty != MiniType::Error).then_some(var.ty);
                let val_res = self.lower_expr(value, expected);
                if var.ty == MiniType::Error {
                    if !val_res.cascade_recorded {
                        self.env
                            .bag
                            .record_suppressed_cascade(var.poison_root.as_deref());
                    }
                    self.emit_ir = false;
                    return false;
                }
                if val_res.ty == MiniType::Error {
                    let _ = self.record_cascade_once(&val_res);
                    self.emit_ir = false;
                    return false;
                }
                if val_res.ty != var.ty {
                    self.emit_assign_mismatch(
                        var.ty,
                        &val_res,
                        &value.span,
                        format!("fn:{}/assign:{target}", self.fn_name),
                    );
                    self.emit_ir = false;
                    return false;
                }
                self.push_inst(InstructionV2::StoreLocal(var.slot));
                false
            }
            Stmt::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                if let ExprKind::BoolLit(b) = cond.kind {
                    let mut w = Diagnostic::warning_with_span(
                        "W-CONST-CONDITION",
                        "type_check",
                        format!("`if` condition is always {b}"),
                        self.span(&cond.span),
                        "simplify the branch or replace the constant condition with a runtime check",
                    );
                    w.anchor = Some(format!(
                        "fn:{}/const_cond:{}",
                        self.fn_name, cond.span.start
                    ));
                    self.env.push_diag(*w);
                }
                let cond_res = self.lower_expr(cond, Some(MiniType::Bool));
                if cond_res.ty == MiniType::Error {
                    let _ = self.record_cascade_once(&cond_res);
                    self.emit_ir = false;
                } else if cond_res.ty != MiniType::Bool {
                    self.emit_cond_type_error("if", &cond.span, cond_res.ty);
                    self.emit_ir = false;
                }

                if self.emit_ir && !self.terminated {
                    if let Some(eb) = else_block {
                        let then_blk = self.new_block();
                        let else_blk = self.new_block();
                        self.finish_block(TerminatorV2::Branch {
                            if_true: then_blk,
                            if_false: else_blk,
                        });

                        self.switch_to(then_blk);
                        let then_ret = self.lower_block(then_block);
                        let then_term = self.terminated;
                        let then_end = self.cur;

                        self.switch_to(else_blk);
                        let else_ret = self.lower_block(eb);
                        let else_term = self.terminated;
                        let else_end = self.cur;

                        if !then_term || !else_term {
                            let merge_blk = self.new_block();
                            if !then_term {
                                self.blocks[then_end].terminator =
                                    TerminatorV2::Jump { target: merge_blk };
                            }
                            if !else_term {
                                self.blocks[else_end].terminator =
                                    TerminatorV2::Jump { target: merge_blk };
                            }
                            self.switch_to(merge_blk);
                        } else {
                            self.terminated = true;
                        }
                        then_ret && else_ret
                    } else {
                        let then_blk = self.new_block();
                        let merge_blk = self.new_block();
                        self.finish_block(TerminatorV2::Branch {
                            if_true: then_blk,
                            if_false: merge_blk,
                        });
                        self.switch_to(then_blk);
                        let _ = self.lower_block(then_block);
                        if !self.terminated {
                            self.finish_block(TerminatorV2::Jump { target: merge_blk });
                        }
                        self.switch_to(merge_blk);
                        false
                    }
                } else {
                    let then_ret = self.lower_block(then_block);
                    let else_ret = else_block
                        .as_ref()
                        .map(|eb| self.lower_block(eb))
                        .unwrap_or(false);
                    then_ret && else_ret
                }
            }
            Stmt::While { cond, body, .. } => {
                if self.emit_ir && !self.terminated {
                    let cond_blk = self.new_block();
                    let body_blk = self.new_block();
                    let exit_blk = self.new_block();
                    self.finish_block(TerminatorV2::Jump { target: cond_blk });

                    self.switch_to(cond_blk);
                    let cond_res = self.lower_expr(cond, Some(MiniType::Bool));
                    if cond_res.ty == MiniType::Error {
                        let _ = self.record_cascade_once(&cond_res);
                        self.emit_ir = false;
                    } else if cond_res.ty != MiniType::Bool {
                        self.emit_cond_type_error("while", &cond.span, cond_res.ty);
                        self.emit_ir = false;
                    }
                    self.finish_block(TerminatorV2::Branch {
                        if_true: body_blk,
                        if_false: exit_blk,
                    });

                    self.switch_to(body_blk);
                    let _ = self.lower_block(body);
                    if !self.terminated {
                        self.finish_block(TerminatorV2::Jump { target: cond_blk });
                    }
                    self.switch_to(exit_blk);
                } else {
                    let cond_res = self.lower_expr(cond, Some(MiniType::Bool));
                    if cond_res.ty == MiniType::Error {
                        let _ = self.record_cascade_once(&cond_res);
                    } else if cond_res.ty != MiniType::Bool {
                        self.emit_cond_type_error("while", &cond.span, cond_res.ty);
                    }
                    let _ = self.lower_block(body);
                }
                false
            }
            Stmt::Return { value, .. } => {
                self.ret_counter += 1;
                let expected = (self.ret_ty != MiniType::Error).then_some(self.ret_ty);
                let val_res = self.lower_expr(value, expected);
                if self.ret_ty != MiniType::Error {
                    if val_res.ty == MiniType::Error {
                        let _ = self.record_cascade_once(&val_res);
                        self.emit_ir = false;
                    } else if val_res.ty != self.ret_ty {
                        let exp_s = self.env.type_name(self.ret_ty);
                        let act_s = self.env.type_name(val_res.ty);
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-RETURN",
                            "type_check",
                            format!(
                                "mismatched return type in `{}`: expected `{exp_s}`, found `{act_s}`",
                                self.fn_name
                            ),
                            self.span(&value.span),
                            format!("return an expression of type `{exp_s}`"),
                        );
                        diag.expected = Some(Box::new(json!(exp_s)));
                        diag.actual = Some(Box::new(json!(act_s)));
                        diag.anchor =
                            Some(format!("fn:{}/return:{}", self.fn_name, self.ret_counter));
                        diag.constraint_id = Some("minilang.type.return".to_owned());
                        self.env.push_diag(*diag);
                        self.emit_ir = false;
                    }
                }
                self.finish_block(TerminatorV2::Return { count: 1 });
                true
            }
            Stmt::Expr { expr } => {
                let res = self.lower_expr(expr, None);
                if res.ty == MiniType::Error {
                    let _ = self.record_cascade_once(&res);
                    self.emit_ir = false;
                } else {
                    self.push_inst(InstructionV2::Drop);
                }
                false
            }
        }
    }

    fn emit_assign_mismatch(
        &mut self,
        expected: MiniType,
        actual_res: &ExprResult,
        value_span: &Range<usize>,
        anchor: String,
    ) -> String {
        let exp_s = self.env.type_name(expected);
        let act_s = self.env.type_name(actual_res.ty);
        let expr_text = self.env.snippet(self.file, value_span).to_owned();
        let help = if expected.is_numeric() && actual_res.ty.is_numeric() && !expr_text.is_empty() {
            format!("convert explicitly with {exp_s}({expr_text})")
        } else {
            format!("provide a value of type `{exp_s}`")
        };
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-ASSIGN",
            "type_check",
            format!("type mismatch: expected `{exp_s}`, found `{act_s}`"),
            self.span(value_span),
            help,
        );
        diag.expected = Some(Box::new(json!(exp_s)));
        diag.actual = Some(Box::new(json!(act_s)));
        diag.anchor = Some(anchor);
        diag.constraint_id = Some("minilang.type.assign".to_owned());
        if let Some((df, ds, dname)) = &actual_res.decl_info {
            diag.related.push(
                RelatedSpan::new(
                    df.clone(),
                    ds.start,
                    ds.end,
                    format!("variable `{dname}` declared here with type `{act_s}`"),
                )
                .with_kind("declaration"),
            );
        }
        self.env.push_diag(*diag)
    }

    fn emit_cond_type_error(&mut self, kw: &str, span: &Range<usize>, actual: MiniType) {
        self.op_counter += 1;
        let act_s = self.env.type_name(actual);
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-OP",
            "type_check",
            format!("`{kw}` condition must have type `bool`, found `{act_s}`"),
            self.span(span),
            "use a boolean comparison or `bool` expression as the condition",
        );
        diag.expected = Some(Box::new(json!("bool")));
        diag.actual = Some(Box::new(json!(act_s)));
        diag.anchor = Some(format!("fn:{}/cond:{kw}:{}", self.fn_name, self.op_counter));
        diag.constraint_id = Some("operator.conditions".to_owned());
        self.env.push_diag(*diag);
    }

    fn lower_expr(&mut self, expr: &Expr, expected: Option<MiniType>) -> ExprResult {
        match &expr.kind {
            ExprKind::Error => {
                self.emit_ir = false;
                ExprResult::error(None, true)
            }
            ExprKind::BoolLit(b) => {
                self.push_inst(InstructionV2::ConstBool(*b));
                ExprResult::ok(MiniType::Bool)
            }
            ExprKind::FloatLit(v) => {
                let ty = self.env.table.f64_id();
                self.push_inst(InstructionV2::ConstFloat {
                    ty,
                    bits: v.to_bits(),
                });
                ExprResult::ok(MiniType::F64)
            }
            ExprKind::IntLit(v) => self.lower_int_lit(*v, false, &expr.span, expected),
            ExprKind::Ident(name) => {
                let Some(var) = self.lookup_var(name).cloned() else {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-BIND",
                        "bind",
                        format!("undefined identifier `{name}`"),
                        self.span(&expr.span),
                        format!("declare `{name}` before referencing it"),
                    );
                    diag.anchor = Some(format!("fn:{}/ident:{name}", self.fn_name));
                    self.attach_ident_typo_help(name, &mut diag);
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                };
                if let Some(vm) = self.lookup_var_mut(name) {
                    vm.read_count += 1;
                }
                if self.env.collect_facts {
                    self.env.facts.local(self.file, &expr.span, &var.decl_span);
                }
                if var.ty == MiniType::Error {
                    return ExprResult::error(var.poison_root, false);
                }
                self.push_inst(InstructionV2::LoadLocal(var.slot));
                ExprResult::ok_ident(var.ty, var.decl_file, var.decl_span, name.clone())
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    if let ExprKind::IntLit(v) = inner.kind {
                        return self.lower_int_lit(v, true, &expr.span, expected);
                    }
                    let inner_res = self.lower_expr(inner, expected);
                    if inner_res.ty == MiniType::Error {
                        self.emit_ir = false;
                        return self.record_cascade_once(&inner_res);
                    }
                    match inner_res.ty {
                        MiniType::I32 | MiniType::I64 => {
                            let ir_ty = self.env.ir_type(inner_res.ty).unwrap();
                            self.push_inst(InstructionV2::IntOpAt {
                                ty: ir_ty,
                                op: IntOp::Neg,
                                overflow: OverflowMode::Checked,
                                source: self.span(&expr.span),
                            });
                            ExprResult::ok(inner_res.ty)
                        }
                        MiniType::F64 => {
                            let ir_ty = self.env.table.f64_id();
                            self.push_inst(InstructionV2::FloatOpAt {
                                ty: ir_ty,
                                op: FloatOp::Neg,
                                source: self.span(&expr.span),
                            });
                            ExprResult::ok(MiniType::F64)
                        }
                        other => {
                            self.op_counter += 1;
                            let act_s = self.env.type_name(other);
                            let mut diag = Diagnostic::user_source_with_span(
                                "E-MINILANG-TYPE-OP",
                                "type_check",
                                format!("unary `-` cannot be applied to `{act_s}`"),
                                self.span(&expr.span),
                                "apply `-` only to `i32`, `i64`, or `f64`",
                            );
                            diag.actual = Some(Box::new(json!(act_s)));
                            diag.anchor =
                                Some(format!("fn:{}/op:neg:{}", self.fn_name, self.op_counter));
                            let fp = self.env.push_diag(*diag);
                            self.emit_ir = false;
                            ExprResult::error(Some(fp), true)
                        }
                    }
                }
                UnaryOp::Not => {
                    let inner_res = self.lower_expr(inner, Some(MiniType::Bool));
                    if inner_res.ty == MiniType::Error {
                        self.emit_ir = false;
                        return self.record_cascade_once(&inner_res);
                    }
                    if inner_res.ty != MiniType::Bool {
                        self.op_counter += 1;
                        let act_s = self.env.type_name(inner_res.ty);
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-OP",
                            "type_check",
                            format!("unary `!` requires `bool`, found `{act_s}`"),
                            self.span(&expr.span),
                            "apply `!` only to `bool` expressions",
                        );
                        diag.expected = Some(Box::new(json!("bool")));
                        diag.actual = Some(Box::new(json!(act_s)));
                        diag.anchor =
                            Some(format!("fn:{}/op:not:{}", self.fn_name, self.op_counter));
                        let fp = self.env.push_diag(*diag);
                        self.emit_ir = false;
                        return ExprResult::error(Some(fp), true);
                    }
                    self.push_inst(InstructionV2::Not);
                    ExprResult::ok(MiniType::Bool)
                }
            },
            ExprKind::Binary { op, lhs, rhs } => {
                self.lower_binary(*op, lhs, rhs, &expr.span, expected)
            }
            ExprKind::Cast {
                target,
                expr: inner,
            } => {
                let target_ty = match target {
                    CastTarget::I32 => MiniType::I32,
                    CastTarget::I64 => MiniType::I64,
                    CastTarget::F64 => MiniType::F64,
                };
                let inner_hint =
                    if target_ty.is_integer() && matches!(inner.kind, ExprKind::IntLit(_)) {
                        Some(target_ty)
                    } else {
                        None
                    };
                let inner_res = self.lower_expr(inner, inner_hint);
                if inner_res.ty == MiniType::Error {
                    self.emit_ir = false;
                    return self.record_cascade_once(&inner_res);
                }
                if !inner_res.ty.is_numeric() {
                    self.op_counter += 1;
                    let act_s = self.env.type_name(inner_res.ty);
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-OP",
                        "type_check",
                        format!("cannot convert `{act_s}` to `{}`", target.as_str()),
                        self.span(&expr.span),
                        "explicit numeric conversions accept `i32`, `i64`, or `f64`",
                    );
                    diag.expected = Some(Box::new(json!("numeric (i32 | i64 | f64)")));
                    diag.actual = Some(Box::new(json!(act_s)));
                    diag.anchor = Some(format!("fn:{}/cast:{}", self.fn_name, self.op_counter));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                if inner_res.ty != target_ty {
                    let from_ir = self.env.ir_type(inner_res.ty).unwrap();
                    let to_ir = self.env.ir_type(target_ty).unwrap();
                    let mode = match (inner_res.ty, target_ty) {
                        (MiniType::I32 | MiniType::I64, MiniType::I32 | MiniType::I64) => {
                            CastMode::IntToInt
                        }
                        (MiniType::I32 | MiniType::I64, MiniType::F64) => CastMode::IntToFloat,
                        (MiniType::F64, MiniType::I32 | MiniType::I64) => CastMode::FloatToIntGo,
                        _ => CastMode::FloatToFloat,
                    };
                    self.push_inst(InstructionV2::CastAt {
                        from: from_ir,
                        to: to_ir,
                        mode,
                        source: self.span(&expr.span),
                    });
                }
                ExprResult::ok(target_ty)
            }
            ExprKind::StructLit {
                module,
                name,
                name_span,
                fields,
            } => {
                let tref = TypeRef {
                    module: module.clone(),
                    name: name.clone(),
                    span: name_span.clone(),
                };
                let sty = self.env.resolve_type_ref(
                    self.file,
                    &tref,
                    &format!("fn:{}/struct_lit:{name}", self.fn_name),
                );
                let MiniType::Struct(sidx) = sty else {
                    for f in fields {
                        let _ = self.lower_expr(&f.value, None);
                    }
                    self.emit_ir = false;
                    return ExprResult::error(None, true);
                };
                let sdef_fields = self.env.structs[sidx].fields.clone();
                let sdisplay = self.env.structs[sidx].display_name.clone();
                let s_ir = self.env.structs[sidx].ir_id;

                let mut seen: BTreeMap<String, usize> = BTreeMap::new();
                let mut ordered_exact = fields.len() == sdef_fields.len();
                let mut field_eval_plan: Vec<(usize, &Expr, MiniType)> = Vec::new();
                let mut lit_error = false;

                for (pos, lit_f) in fields.iter().enumerate() {
                    if seen.contains_key(&lit_f.name) {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-FIELD",
                            "type_check",
                            format!("duplicate field `{}` in `{sdisplay}` literal", lit_f.name),
                            self.span(&lit_f.name_span),
                            "specify each struct field only once",
                        );
                        diag.anchor = Some(format!(
                            "fn:{}/struct_lit:{name}/dup:{}",
                            self.fn_name, lit_f.name
                        ));
                        self.env.push_diag(*diag);
                        let _ = self.lower_expr(&lit_f.value, None);
                        lit_error = true;
                        continue;
                    }
                    let Some((fidx, fdef)) = sdef_fields
                        .iter()
                        .enumerate()
                        .find(|(_, d)| d.name == lit_f.name)
                    else {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-FIELD",
                            "type_check",
                            format!("struct `{sdisplay}` has no field named `{}`", lit_f.name),
                            self.span(&lit_f.name_span),
                            format!("check the declared fields of `{sdisplay}`"),
                        );
                        diag.anchor = Some(format!(
                            "fn:{}/struct_lit:{name}/unknown:{}",
                            self.fn_name, lit_f.name
                        ));
                        self.env.push_diag(*diag);
                        let _ = self.lower_expr(&lit_f.value, None);
                        lit_error = true;
                        continue;
                    };
                    seen.insert(lit_f.name.clone(), fidx);
                    if fidx != pos {
                        ordered_exact = false;
                    }
                    field_eval_plan.push((fidx, &lit_f.value, fdef.ty));
                }

                for fdef in &sdef_fields {
                    if !seen.contains_key(&fdef.name) {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-FIELD",
                            "type_check",
                            format!("missing field `{}` in `{sdisplay}` literal", fdef.name),
                            self.span(name_span),
                            format!("initialize `{}: ...` in the struct literal", fdef.name),
                        );
                        diag.anchor = Some(format!(
                            "fn:{}/struct_lit:{name}/missing:{}",
                            self.fn_name, fdef.name
                        ));
                        self.env.push_diag(*diag);
                        lit_error = true;
                    }
                }

                if lit_error || s_ir.is_none() {
                    for (_, fexpr, fty) in field_eval_plan {
                        let res = self.lower_expr(fexpr, (fty != MiniType::Error).then_some(fty));
                        if res.ty == MiniType::Error {
                            let _ = self.record_cascade_once(&res);
                        }
                    }
                    self.emit_ir = false;
                    return ExprResult::ok(MiniType::Struct(sidx));
                }

                if ordered_exact {
                    for (_, fexpr, fty) in field_eval_plan {
                        let res = self.lower_expr(fexpr, Some(fty));
                        if res.ty == MiniType::Error {
                            let _ = self.record_cascade_once(&res);
                            self.emit_ir = false;
                        } else if res.ty != fty {
                            self.emit_field_type_mismatch(&sdisplay, fty, &res, &fexpr.span);
                            self.emit_ir = false;
                        }
                    }
                } else {
                    let mut tmp_slots: Vec<Option<usize>> = vec![None; sdef_fields.len()];
                    for (fidx, fexpr, fty) in field_eval_plan {
                        let res = self.lower_expr(fexpr, Some(fty));
                        if res.ty == MiniType::Error {
                            let _ = self.record_cascade_once(&res);
                            self.emit_ir = false;
                        } else if res.ty != fty {
                            self.emit_field_type_mismatch(&sdisplay, fty, &res, &fexpr.span);
                            self.emit_ir = false;
                        } else if self.emit_ir {
                            if let Some(slot) = self.alloc_slot(&fexpr.span, fty) {
                                self.push_inst(InstructionV2::StoreLocal(slot));
                                tmp_slots[fidx] = Some(slot);
                            }
                        }
                    }
                    if self.emit_ir {
                        for slot in tmp_slots.into_iter().flatten() {
                            self.push_inst(InstructionV2::LoadLocal(slot));
                        }
                    }
                }

                if let Some(ir_id) = s_ir {
                    self.push_inst(InstructionV2::MakeStruct { ty: ir_id });
                }
                ExprResult::ok(MiniType::Struct(sidx))
            }
            ExprKind::FieldAccess {
                base,
                field,
                field_span,
            } => {
                let base_res = self.lower_expr(base, None);
                if base_res.ty == MiniType::Error {
                    self.emit_ir = false;
                    return self.record_cascade_once(&base_res);
                }
                let MiniType::Struct(sidx) = base_res.ty else {
                    let act_s = self.env.type_name(base_res.ty);
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-FIELD",
                        "type_check",
                        format!("cannot access field `.{field}` on non-struct type `{act_s}`"),
                        self.span(field_span),
                        "field access `.field` is only valid on struct values",
                    );
                    diag.actual = Some(Box::new(json!(act_s)));
                    diag.anchor = Some(format!("fn:{}/field:{field}:non_struct", self.fn_name));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                };
                let Some((fidx, fty)) = self.env.structs[sidx]
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == *field)
                    .map(|(i, f)| (i, f.ty))
                else {
                    let sdisplay = self.env.structs[sidx].display_name.clone();
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-FIELD",
                        "type_check",
                        format!("struct `{sdisplay}` has no field named `{field}`"),
                        self.span(field_span),
                        format!("check the declared fields on struct `{sdisplay}`"),
                    );
                    diag.anchor = Some(format!("fn:{}/field:{sdisplay}.{field}", self.fn_name));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                };
                if let Some(ir_id) = self.env.structs[sidx].ir_id {
                    self.push_inst(InstructionV2::ProjectField {
                        ty: ir_id,
                        field_idx: fidx,
                    });
                }
                ExprResult::ok(fty)
            }
            ExprKind::Call {
                module,
                callee,
                callee_span,
                args,
            } => self.lower_call(module.as_deref(), callee, callee_span, args, &expr.span),
        }
    }

    fn lower_int_lit(
        &mut self,
        v: u128,
        neg: bool,
        span: &Range<usize>,
        expected: Option<MiniType>,
    ) -> ExprResult {
        let ty = match expected {
            Some(MiniType::I64) => MiniType::I64,
            _ => MiniType::I32,
        };
        match ty {
            MiniType::I32 => {
                let max = if neg {
                    (i32::MAX as u128) + 1
                } else {
                    i32::MAX as u128
                };
                if v > max {
                    self.op_counter += 1;
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-OP",
                        "type_check",
                        format!(
                            "integer literal out of `i32` range: {}{v}",
                            if neg { "-" } else { "" }
                        ),
                        self.span(span),
                        "use `i64` for integers outside 32-bit signed bounds",
                    );
                    diag.anchor =
                        Some(format!("fn:{}/int_range:{}", self.fn_name, self.op_counter));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                let signed_val: i32 = if neg {
                    if v == (i32::MAX as u128) + 1 {
                        i32::MIN
                    } else {
                        -(v as i32)
                    }
                } else {
                    v as i32
                };
                let ir_ty = self.env.table.i32_id();
                self.push_inst(InstructionV2::ConstInt {
                    ty: ir_ty,
                    bits: u64::from(signed_val as u32),
                });
                ExprResult::ok(MiniType::I32)
            }
            MiniType::I64 => {
                let max = if neg {
                    (i64::MAX as u128) + 1
                } else {
                    i64::MAX as u128
                };
                if v > max {
                    self.op_counter += 1;
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-OP",
                        "type_check",
                        format!(
                            "integer literal out of `i64` range: {}{v}",
                            if neg { "-" } else { "" }
                        ),
                        self.span(span),
                        "use an integer within 64-bit signed bounds",
                    );
                    diag.anchor =
                        Some(format!("fn:{}/int_range:{}", self.fn_name, self.op_counter));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                let signed_val: i64 = if neg {
                    if v == (i64::MAX as u128) + 1 {
                        i64::MIN
                    } else {
                        -(v as i64)
                    }
                } else {
                    v as i64
                };
                let ir_ty = self.env.table.i64_id();
                self.push_inst(InstructionV2::ConstInt {
                    ty: ir_ty,
                    bits: signed_val as u64,
                });
                ExprResult::ok(MiniType::I64)
            }
            _ => unreachable!(),
        }
    }

    fn lower_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        span: &Range<usize>,
        expected: Option<MiniType>,
    ) -> ExprResult {
        // Short-circuit `&&` and `||`
        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            if self.emit_ir && !self.terminated {
                let tmp_slot = self.alloc_slot(span, MiniType::Bool);
                let lres = self.lower_expr(lhs, Some(MiniType::Bool));
                if lres.ty == MiniType::Error {
                    self.emit_ir = false;
                    let suppressed = self.record_cascade_once(&lres);
                    let _ = self.lower_expr(rhs, Some(MiniType::Bool));
                    return suppressed;
                }
                if lres.ty != MiniType::Bool {
                    let fp = self.emit_binop_error(op, lres.ty, MiniType::Bool, &lhs.span);
                    self.emit_ir = false;
                    let _ = self.lower_expr(rhs, Some(MiniType::Bool));
                    return ExprResult::error(Some(fp), true);
                }
                let short_blk = self.new_block();
                let rhs_blk = self.new_block();
                let merge_blk = self.new_block();
                if op == BinaryOp::And {
                    self.finish_block(TerminatorV2::Branch {
                        if_true: rhs_blk,
                        if_false: short_blk,
                    });
                } else {
                    self.finish_block(TerminatorV2::Branch {
                        if_true: short_blk,
                        if_false: rhs_blk,
                    });
                }

                self.switch_to(short_blk);
                self.push_inst(InstructionV2::ConstBool(op == BinaryOp::Or));
                if let Some(s) = tmp_slot {
                    self.push_inst(InstructionV2::StoreLocal(s));
                }
                self.finish_block(TerminatorV2::Jump { target: merge_blk });

                self.switch_to(rhs_blk);
                let rres = self.lower_expr(rhs, Some(MiniType::Bool));
                if rres.ty == MiniType::Error {
                    self.emit_ir = false;
                    return self.record_cascade_once(&rres);
                }
                if rres.ty != MiniType::Bool {
                    let fp = self.emit_binop_error(op, MiniType::Bool, rres.ty, &rhs.span);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                if let Some(s) = tmp_slot {
                    self.push_inst(InstructionV2::StoreLocal(s));
                }
                self.finish_block(TerminatorV2::Jump { target: merge_blk });

                self.switch_to(merge_blk);
                if let Some(s) = tmp_slot {
                    self.push_inst(InstructionV2::LoadLocal(s));
                }
                return ExprResult::ok(MiniType::Bool);
            } else {
                let lres = self.lower_expr(lhs, Some(MiniType::Bool));
                let rres = self.lower_expr(rhs, Some(MiniType::Bool));
                if lres.ty == MiniType::Error {
                    return self.record_cascade_once(&lres);
                }
                if rres.ty == MiniType::Error {
                    return self.record_cascade_once(&rres);
                }
                if lres.ty != MiniType::Bool || rres.ty != MiniType::Bool {
                    let fp = self.emit_binop_error(op, lres.ty, rres.ty, span);
                    return ExprResult::error(Some(fp), true);
                }
                return ExprResult::ok(MiniType::Bool);
            }
        }

        // Contextual typing for integer literals in binary ops: if one side is an int literal
        // and the other side is a typed variable/expression (e.g. `i64`), match the peer type.
        let lhs_is_int_lit = is_int_literal(lhs);
        let rhs_is_int_lit = is_int_literal(rhs);
        let lhs_hint = if matches!(
            op,
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem
        ) {
            expected.filter(|t| t.is_integer())
        } else {
            None
        };
        let lhs_hint = if lhs_is_int_lit && !rhs_is_int_lit {
            self.peek_expr_int_type(rhs).or(lhs_hint)
        } else {
            lhs_hint
        };

        let lres = self.lower_expr(lhs, lhs_hint);
        let rhs_hint = if lres.ty.is_integer() {
            Some(lres.ty)
        } else {
            lhs_hint
        };
        let rres = self.lower_expr(rhs, rhs_hint);

        if lres.ty == MiniType::Error {
            self.emit_ir = false;
            return self.record_cascade_once(&lres);
        }
        if rres.ty == MiniType::Error {
            self.emit_ir = false;
            return self.record_cascade_once(&rres);
        }

        if lres.ty != rres.ty {
            let fp = self.emit_binop_error(op, lres.ty, rres.ty, span);
            self.emit_ir = false;
            return ExprResult::error(Some(fp), true);
        }

        let op_ty = lres.ty;
        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                match op_ty {
                    MiniType::I32 | MiniType::I64 => {
                        if matches!(op, BinaryOp::Div | BinaryOp::Rem)
                            && matches!(rhs.kind, ExprKind::IntLit(0))
                        {
                            self.op_counter += 1;
                            let mut diag = Diagnostic::user_source_with_span(
                                "E-CHECK-DIV-ZERO",
                                "type_check",
                                "compile-time integer division or remainder by zero",
                                self.span(span),
                                "use a non-zero divisor",
                            );
                            diag.anchor =
                                Some(format!("fn:{}/div_zero:{}", self.fn_name, self.op_counter));
                            let fp = self.env.push_diag(*diag);
                            self.emit_ir = false;
                            return ExprResult::error(Some(fp), true);
                        }
                        let ir_ty = self.env.ir_type(op_ty).unwrap();
                        let iop = match op {
                            BinaryOp::Add => IntOp::Add,
                            BinaryOp::Sub => IntOp::Sub,
                            BinaryOp::Mul => IntOp::Mul,
                            BinaryOp::Div => IntOp::Div,
                            BinaryOp::Rem => IntOp::Rem,
                            _ => unreachable!(),
                        };
                        self.push_inst(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: iop,
                            overflow: OverflowMode::Checked,
                            source: self.span(span),
                        });
                        ExprResult::ok(op_ty)
                    }
                    MiniType::F64 if op != BinaryOp::Rem => {
                        let ir_ty = self.env.table.f64_id();
                        let fop = match op {
                            BinaryOp::Add => FloatOp::Add,
                            BinaryOp::Sub => FloatOp::Sub,
                            BinaryOp::Mul => FloatOp::Mul,
                            BinaryOp::Div => FloatOp::Div,
                            _ => unreachable!(),
                        };
                        self.push_inst(InstructionV2::FloatOpAt {
                            ty: ir_ty,
                            op: fop,
                            source: self.span(span),
                        });
                        ExprResult::ok(MiniType::F64)
                    }
                    _ => {
                        let fp = self.emit_binop_error(op, lres.ty, rres.ty, span);
                        self.emit_ir = false;
                        ExprResult::error(Some(fp), true)
                    }
                }
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let Some(ir_ty) = self.env.ir_type(op_ty) else {
                    self.emit_ir = false;
                    return ExprResult::error(None, true);
                };
                let cop = if op == BinaryOp::Eq {
                    CompareOpV2::Eq
                } else {
                    CompareOpV2::Ne
                };
                self.push_inst(InstructionV2::CompareAt {
                    ty: ir_ty,
                    op: cop,
                    source: self.span(span),
                });
                ExprResult::ok(MiniType::Bool)
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                if !op_ty.is_numeric() {
                    let fp = self.emit_binop_error(op, lres.ty, rres.ty, span);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                let ir_ty = self.env.ir_type(op_ty).unwrap();
                let cop = match op {
                    BinaryOp::Lt => CompareOpV2::Lt,
                    BinaryOp::Le => CompareOpV2::Le,
                    BinaryOp::Gt => CompareOpV2::Gt,
                    BinaryOp::Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                self.push_inst(InstructionV2::CompareAt {
                    ty: ir_ty,
                    op: cop,
                    source: self.span(span),
                });
                ExprResult::ok(MiniType::Bool)
            }
            BinaryOp::And | BinaryOp::Or => unreachable!(),
        }
    }

    fn peek_expr_int_type(&self, expr: &Expr) -> Option<MiniType> {
        match &expr.kind {
            ExprKind::Ident(name) => self
                .lookup_var(name)
                .map(|v| v.ty)
                .filter(|t| t.is_integer()),
            ExprKind::Cast {
                target: CastTarget::I64,
                ..
            } => Some(MiniType::I64),
            ExprKind::Cast {
                target: CastTarget::I32,
                ..
            } => Some(MiniType::I32),
            _ => None,
        }
    }

    fn emit_binop_error(
        &mut self,
        op: BinaryOp,
        lhs: MiniType,
        rhs: MiniType,
        span: &Range<usize>,
    ) -> String {
        self.op_counter += 1;
        let ls = self.env.type_name(lhs);
        let rs = self.env.type_name(rhs);
        let op_str = match op {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
            BinaryOp::Eq => "==",
            BinaryOp::Ne => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Ge => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
        };
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-OP",
            "type_check",
            format!("invalid operand types `{ls}` and `{rs}` for operator `{op_str}`"),
            self.span(span),
            "ensure both operands have compatible types (use explicit numeric conversions where needed)",
        );
        diag.expected = Some(Box::new(json!(ls)));
        diag.actual = Some(Box::new(json!(rs)));
        diag.anchor = Some(format!(
            "fn:{}/op:{op_str}:{}",
            self.fn_name, self.op_counter
        ));
        self.env.push_diag(*diag)
    }

    fn emit_field_type_mismatch(
        &mut self,
        struct_name: &str,
        expected: MiniType,
        actual_res: &ExprResult,
        span: &Range<usize>,
    ) {
        let exp_s = self.env.type_name(expected);
        let act_s = self.env.type_name(actual_res.ty);
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-FIELD",
            "type_check",
            format!(
                "struct `{struct_name}` field type mismatch: expected `{exp_s}`, found `{act_s}`"
            ),
            self.span(span),
            format!("provide a field value of type `{exp_s}`"),
        );
        diag.expected = Some(Box::new(json!(exp_s)));
        diag.actual = Some(Box::new(json!(act_s)));
        diag.anchor = Some(format!(
            "fn:{}/struct_lit:{struct_name}/field_ty",
            self.fn_name
        ));
        self.env.push_diag(*diag);
    }

    fn lower_call(
        &mut self,
        module: Option<&str>,
        callee: &str,
        callee_span: &Range<usize>,
        args: &[Expr],
        call_span: &Range<usize>,
    ) -> ExprResult {
        self.call_counter += 1;
        if let Some(mod_name) = module {
            if !self.env.imported_modules.contains(mod_name) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-IMPORT",
                    "import",
                    format!("module `{mod_name}` is not imported"),
                    self.span(callee_span),
                    format!("add `import {mod_name};` at the top of `{}`", self.file),
                );
                diag.anchor = Some(format!(
                    "fn:{}/call:{mod_name}::{callee}:unimported",
                    self.fn_name
                ));
                let fp = self.env.push_diag(*diag);
                self.emit_ir = false;
                for arg in args {
                    let _ = self.lower_expr(arg, None);
                }
                return ExprResult::error(Some(fp), true);
            }
            let key = (mod_name.to_owned(), callee.to_owned());
            let Some(info) = self.env.imported_fns.get(&key).cloned() else {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-BIND",
                    "bind",
                    format!("unresolved function `{mod_name}::{callee}`"),
                    self.span(callee_span),
                    format!("check that `{callee}` is defined as `pub fn` in module `{mod_name}`"),
                );
                diag.anchor = Some(format!(
                    "fn:{}/call:{mod_name}::{callee}:unresolved",
                    self.fn_name
                ));
                let fp = self.env.push_diag(*diag);
                self.emit_ir = false;
                for arg in args {
                    let _ = self.lower_expr(arg, None);
                }
                return ExprResult::error(Some(fp), true);
            };
            if !info.is_public {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-UNEXPORTED",
                    "type_check",
                    format!("function `{mod_name}::{callee}` is private to module `{mod_name}`"),
                    self.span(callee_span),
                    format!("mark `fn {callee}` as `pub fn {callee}` in module `{mod_name}`"),
                );
                diag.anchor = Some(format!(
                    "fn:{}/call:{mod_name}::{callee}:unexported",
                    self.fn_name
                ));
                let fp = self.env.push_diag(*diag);
                self.emit_ir = false;
                for arg in args {
                    let _ = self.lower_expr(arg, None);
                }
                return ExprResult::error(Some(fp), true);
            }

            if self.env.collect_facts {
                self.env
                    .facts
                    .call(self.file, callee_span, &self.caller_canonical, &info.symbol);
            }

            let qualified_label = format!("{mod_name}::{callee}");
            self.check_call_args(&qualified_label, &info.params, None, args, call_span);

            if self.emit_ir {
                let ir_params: Option<Vec<TypeId>> =
                    info.params.iter().map(|&t| self.env.ir_type(t)).collect();
                let ir_ret = self.env.ir_type(info.ret_ty);
                if let (Some(ps), Some(rt)) = (ir_params, ir_ret) {
                    let imp_idx = self.env.ensure_import_fn(
                        &info.symbol,
                        ps,
                        vec![rt],
                        self.span(callee_span),
                    );
                    self.push_inst(InstructionV2::CallExtern {
                        import_idx: imp_idx,
                    });
                }
            }
            return ExprResult::ok(info.ret_ty);
        }

        // Local function call
        let Some(&fn_idx) = self.env.local_fn_by_name.get(callee) else {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-BIND",
                "bind",
                format!("undefined function `{callee}`"),
                self.span(callee_span),
                format!("define `fn {callee}(...) -> ...` or import it from another module"),
            );
            diag.anchor = Some(format!("fn:{}/call:{callee}:undef", self.fn_name));
            let fp = self.env.push_diag(*diag);
            self.emit_ir = false;
            for arg in args {
                let _ = self.lower_expr(arg, None);
            }
            return ExprResult::error(Some(fp), true);
        };
        let finfo = self.env.local_fns[fn_idx].clone();
        if self.env.collect_facts {
            self.env.facts.call(
                self.file,
                callee_span,
                &self.caller_canonical,
                &finfo.canonical_name,
            );
        }
        self.check_call_args(&finfo.name, &finfo.params, Some(&finfo), args, call_span);
        self.push_inst(InstructionV2::CallDirect {
            function: finfo.local_fn_idx,
        });
        ExprResult::ok(finfo.ret_ty)
    }

    fn check_call_args(
        &mut self,
        callee_label: &str,
        expected_params: &[MiniType],
        local_finfo: Option<&LocalFnInfo>,
        args: &[Expr],
        call_span: &Range<usize>,
    ) {
        if args.len() != expected_params.len() {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-TYPE-ARG",
                "type_check",
                format!(
                    "function `{callee_label}` expects {} argument(s), found {}",
                    expected_params.len(),
                    args.len()
                ),
                self.span(call_span),
                format!(
                    "pass exactly {} argument(s) to `{callee_label}`",
                    expected_params.len()
                ),
            );
            diag.expected = Some(Box::new(json!(expected_params.len())));
            diag.actual = Some(Box::new(json!(args.len())));
            diag.anchor = Some(format!("fn:{}/call:{callee_label}/arity", self.fn_name));
            diag.constraint_id = Some("minilang.type.arg".to_owned());
            if let Some(lf) = local_finfo {
                diag.related.push(
                    RelatedSpan::new(
                        lf.file.clone(),
                        lf.name_span.start,
                        lf.name_span.end,
                        format!("function `{}` defined here", lf.name),
                    )
                    .with_kind("declaration"),
                );
            }
            self.env.push_diag(*diag);
            self.emit_ir = false;
        }

        for (idx, arg) in args.iter().enumerate() {
            let exp_ty = expected_params.get(idx).copied();
            let hint = exp_ty.filter(|&t| t != MiniType::Error);
            let res = self.lower_expr(arg, hint);
            let Some(exp) = exp_ty else {
                continue;
            };
            if exp == MiniType::Error {
                continue;
            }
            if res.ty == MiniType::Error {
                let _ = self.record_cascade_once(&res);
                self.emit_ir = false;
                continue;
            }
            if res.ty != exp {
                let exp_s = self.env.type_name(exp);
                let act_s = self.env.type_name(res.ty);
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-TYPE-ARG",
                    "type_check",
                    format!(
                        "argument {} to `{callee_label}` has type `{act_s}`, expected `{exp_s}`",
                        idx + 1
                    ),
                    self.span(&arg.span),
                    format!("pass a value of type `{exp_s}`"),
                );
                diag.expected = Some(Box::new(json!(exp_s)));
                diag.actual = Some(Box::new(json!(act_s)));
                diag.anchor = Some(format!("fn:{}/call:{callee_label}/arg:{idx}", self.fn_name));
                diag.constraint_id = Some("minilang.type.arg".to_owned());
                if let Some(lf) = local_finfo {
                    if let (Some(pspan), Some(pname)) =
                        (lf.param_spans.get(idx), lf.param_names.get(idx))
                    {
                        diag.related.push(
                            RelatedSpan::new(
                                lf.file.clone(),
                                pspan.start,
                                pspan.end,
                                format!("parameter `{pname}` declared here with type `{exp_s}`"),
                            )
                            .with_kind("declaration"),
                        );
                    }
                }
                self.env.push_diag(*diag);
                self.emit_ir = false;
            }
        }
    }
}

fn is_int_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::IntLit(_) => true,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr: inner,
        } => matches!(inner.kind, ExprKind::IntLit(_)),
        _ => false,
    }
}

fn check_and_lower_fn(
    env: &mut ModuleEnv<'_>,
    fn_idx: usize,
    file: &str,
    fd: &FnDecl,
) -> Option<FunctionIrV2> {
    let finfo = env.local_fns[fn_idx].clone();
    let ir_params: Option<Vec<TypeId>> = finfo.params.iter().map(|&t| env.ir_type(t)).collect();
    let ir_ret = env.ir_type(finfo.ret_ty);
    let sig_ok = ir_params.is_some() && ir_ret.is_some();

    let mut param_scope = BTreeMap::new();
    for (slot, ((pname, pspan), &pty)) in finfo
        .param_names
        .iter()
        .zip(&finfo.param_spans)
        .zip(&finfo.params)
        .enumerate()
    {
        if env.collect_facts && pty != MiniType::Error {
            let ty_str = env.type_name(pty);
            env.facts
                .declare(pname, file, pspan, EntityKind::ParameterV2(ty_str));
        }
        param_scope.insert(
            pname.clone(),
            LocalVar {
                slot,
                ty: pty,
                decl_file: file.to_owned(),
                decl_span: pspan.clone(),
                poison_root: None,
                is_param: true,
                read_count: 0,
                write_count: 0,
                last_write_span: None,
            },
        );
    }

    let mut lowerer = FnLowerer {
        env,
        file,
        fn_name: finfo.name.clone(),
        caller_canonical: finfo.canonical_name.clone(),
        ret_ty: finfo.ret_ty,
        scopes: vec![param_scope],
        next_slot: finfo.params.len(),
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
        cur: 0,
        terminated: false,
        emit_ir: sig_ok,
        call_counter: 0,
        op_counter: 0,
        ret_counter: 0,
    };

    let definitely_returns = lowerer.lower_block(&fd.body);
    if let Some(root_scope) = lowerer.scopes.first().cloned() {
        lowerer.check_unused_scope(&root_scope);
    }
    if !definitely_returns {
        let close_end = fd.body.span.end;
        let close_start = close_end.saturating_sub(1);
        let ret_name = lowerer.env.type_name(finfo.ret_ty);
        let mut diag = Diagnostic::user_source_with_span(
            "E-CHECK-MISSING-RETURN",
            "type_check",
            format!(
                "not all control paths in function `{}` return a value of type `{ret_name}`",
                finfo.name
            ),
            SourceSpan {
                file: file.to_owned(),
                start: close_start,
                end: close_end,
            },
            format!("add a `return` statement returning `{ret_name}` on all paths"),
        );
        diag.anchor = Some(format!("fn:{}/return", finfo.name));
        diag.constraint_id = Some("return.paths".to_owned());
        diag.related.push(
            RelatedSpan::new(
                file,
                fd.name_span.start,
                fd.name_span.end,
                format!("expected `{ret_name}` return value on all paths"),
            )
            .with_kind("declaration"),
        );
        lowerer.env.push_diag(*diag);
        lowerer.emit_ir = false;
    }

    if !lowerer.emit_ir || !lowerer.terminated {
        return None;
    }

    Some(FunctionIrV2 {
        name: finfo.canonical_name,
        params: ir_params?,
        results: vec![ir_ret?],
        entry: 0,
        blocks: lowerer.blocks,
    })
}

fn stmt_span(stmt: &Stmt) -> Range<usize> {
    match stmt {
        Stmt::Let { name_span, .. } => name_span.clone(),
        Stmt::Assign { target_span, .. } => target_span.clone(),
        Stmt::If { span, .. } => span.clone(),
        Stmt::While { cond, .. } => cond.span.clone(),
        Stmt::Return { value } => value.span.clone(),
        Stmt::Expr { expr } => expr.span.clone(),
    }
}
