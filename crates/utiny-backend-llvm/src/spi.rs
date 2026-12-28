//! Narrow-waist backend SPI, LLVM emitter entry point, and C ABI header bridge.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::{
    ABI_ID, ABI_VERSION, AbiHeaderFunc, AbiHeaderManifest, AbiHeaderParam, AbiHeaderType,
    TargetSpec, emit_c_header, is_valid_c_symbol,
};
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_ir::ssa::arena::TypeId;
use utiny_ir::ssa::inst::Linkage;
use utiny_ir::ssa::module::{SsaFunction, SsaModule, Verified};
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};

use crate::emit::emit_ssa_module;

/// Supported downstream artifact forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EmitKind {
    LlvmIr,
    Object,
    StaticLib,
    SharedLib,
    Executable,
}

impl EmitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EmitKind::LlvmIr => "llvm-ir",
            EmitKind::Object => "obj",
            EmitKind::StaticLib => "staticlib",
            EmitKind::SharedLib => "cdylib",
            EmitKind::Executable => "exe",
        }
    }
}

/// Options controlling LLVM IR emission from `SsaModule<Verified>`.
#[derive(Debug, Clone, Default)]
pub struct EmitOpts {
    pub debug: bool,
    pub opt_level: u8,
    pub pic: bool,
    pub target_triple: Option<String>,
    pub sanitizers: Vec<String>,
    pub codegen_flags: Vec<String>,
}

/// Emitted LLVM IR unit and associated target metadata/warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct EmittedUnit {
    pub backend_id: &'static str,
    pub target: TargetSpec,
    pub llvm_ir: String,
    pub warnings: Vec<Diagnostic>,
}

/// Downstream native emitter contract consuming strictly `SsaModule<Verified>`.
pub trait NativeEmitter: Send + Sync {
    fn id(&self) -> &'static str;

    fn emit(
        &self,
        module: &SsaModule<Verified>,
        opts: &EmitOpts,
    ) -> Result<EmittedUnit, DiagnosticBag>;
}

/// Default LLVM 18 textual IR emitter for SSA IR v3.
#[derive(Debug, Clone, Copy, Default)]
pub struct LlvmSsaEmitter;

impl NativeEmitter for LlvmSsaEmitter {
    fn id(&self) -> &'static str {
        "llvm-ir-v3"
    }

    fn emit(
        &self,
        module: &SsaModule<Verified>,
        opts: &EmitOpts,
    ) -> Result<EmittedUnit, DiagnosticBag> {
        emit_ssa_module(module, opts)
    }
}

/// Validates and canonically sorts/deduplicates `--sanitize` names.
pub fn validate_sanitizers(sanitizers: &[String]) -> DiagnosticResult<Vec<String>> {
    let mut out = Vec::with_capacity(sanitizers.len());
    for raw in sanitizers {
        let name = raw.trim();
        match name {
            "address" | "undefined" | "thread" => {
                if !out.iter().any(|existing: &String| existing == name) {
                    out.push(name.to_owned());
                }
            }
            _ => {
                return Err(backend_config_error(
                    "E-NATIVE-SANITIZER-UNKNOWN",
                    format!("unknown sanitizer '{name}'"),
                    "supported sanitizers are: address, undefined, thread",
                ));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Constructs a project-configuration diagnostic originating in the backend.
pub fn backend_config_error(code: &str, message: impl Into<String>, help: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(code, message, help)
}

/// Constructs a codegen-stage diagnostic originating in the backend.
pub fn backend_codegen_error(
    code: &str,
    message: impl Into<String>,
    help: &str,
) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, message, help);
    diag.stage = "codegen".to_owned();
    diag
}

fn is_c_or_cpp_keyword(name: &str) -> bool {
    matches!(
        name,
        "_Alignas"
            | "_Alignof"
            | "_Atomic"
            | "_BitInt"
            | "_Bool"
            | "_Complex"
            | "_Decimal32"
            | "_Decimal64"
            | "_Decimal128"
            | "_Generic"
            | "_Imaginary"
            | "_Noreturn"
            | "_Static_assert"
            | "_Thread_local"
            | "alignas"
            | "alignof"
            | "and"
            | "and_eq"
            | "asm"
            | "auto"
            | "bitand"
            | "bitor"
            | "bool"
            | "break"
            | "case"
            | "catch"
            | "char"
            | "class"
            | "compl"
            | "const"
            | "constexpr"
            | "continue"
            | "default"
            | "delete"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "float"
            | "for"
            | "friend"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "namespace"
            | "new"
            | "noexcept"
            | "not"
            | "not_eq"
            | "nullptr"
            | "operator"
            | "or"
            | "or_eq"
            | "private"
            | "protected"
            | "public"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "static_assert"
            | "struct"
            | "switch"
            | "template"
            | "this"
            | "thread_local"
            | "throw"
            | "true"
            | "try"
            | "typedef"
            | "typename"
            | "typeof"
            | "typeof_unqual"
            | "union"
            | "unsigned"
            | "using"
            | "virtual"
            | "void"
            | "volatile"
            | "while"
            | "xor"
            | "xor_eq"
    )
}

/// Computes deterministic, collision-free, keyword-safe C struct identifiers.
pub fn struct_c_names(tt: &SsaTypeTable) -> BTreeMap<TypeId, String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (_, ty) in tt.iter() {
        if let SsaType::Struct {
            name: Some(name), ..
        } = ty
        {
            *counts.entry(name.clone()).or_insert(0) += 1;
        }
    }
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut out = BTreeMap::new();
    for (id, ty) in tt.iter() {
        if let SsaType::Struct { name, .. } = ty {
            let candidate = match name {
                Some(n)
                    if counts.get(n).copied().unwrap_or(0) == 1
                        && is_valid_c_symbol(n)
                        && !is_c_or_cpp_keyword(n) =>
                {
                    n.clone()
                }
                Some(n) => {
                    let sanitized: String = n
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() || c == '_' {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    let prefix = if sanitized.is_empty() || sanitized.as_bytes()[0].is_ascii_digit()
                    {
                        format!("utiny_{sanitized}")
                    } else {
                        sanitized
                    };
                    format!("{prefix}_t{}", id.0)
                }
                None => format!("utiny_anon_t{}", id.0),
            };
            let unique = if !is_c_or_cpp_keyword(&candidate) && used.insert(candidate.clone()) {
                candidate
            } else {
                let mut suffix = 0_u32;
                loop {
                    let alt = format!("{candidate}_{suffix}");
                    if !is_c_or_cpp_keyword(&alt) && used.insert(alt.clone()) {
                        break alt;
                    }
                    suffix += 1;
                }
            };
            out.insert(id, unique);
        }
    }
    out
}

/// Builds the deterministic C ABI header manifest for all exported definitions in `module`.
pub fn emit_ssa_c_header_manifest(
    module: &SsaModule<Verified>,
) -> DiagnosticResult<AbiHeaderManifest> {
    let tt = module.types();
    let names = struct_c_names(tt);
    let mut exported: Vec<&SsaFunction> = module
        .functions()
        .iter()
        .map(|(_, f)| f)
        .filter(|func| {
            !func.is_declaration && matches!(func.linkage, Linkage::External | Linkage::Weak)
        })
        .collect();
    // Sort exports before collecting types so emitted_types order is deterministic.
    exported.sort_by(|a, b| a.name.cmp(&b.name));

    let mut visited = BTreeSet::new();
    let mut emitted_types = Vec::new();
    let mut functions = Vec::with_capacity(exported.len());

    for func in exported {
        if !is_valid_c_symbol(&func.name) || is_c_or_cpp_keyword(&func.name) {
            return Err(backend_config_error(
                "E-ABI-SYMBOL-INVALID",
                format!(
                    "exported symbol `{}` is not a valid C identifier or is a reserved keyword",
                    func.name
                ),
                "rename the export to a non-keyword [A-Za-z_][A-Za-z0-9_]* identifier",
            ));
        }
        collect_header_type(tt, &names, func.ret_ty, &mut visited, &mut emitted_types)?;
        let ret = c_type_spelling(tt, &names, func.ret_ty, true)?;
        let mut params = Vec::with_capacity(func.params.len());
        let mut used_param_names = BTreeSet::new();
        for (idx, param) in func.params.iter().enumerate() {
            collect_header_type(tt, &names, param.ty, &mut visited, &mut emitted_types)?;
            let c_type = c_type_spelling(tt, &names, param.ty, false)?;
            let base = if is_valid_c_symbol(&param.name) && !is_c_or_cpp_keyword(&param.name) {
                param.name.clone()
            } else {
                format!("arg{idx}")
            };
            let pname = if used_param_names.insert(base.clone()) {
                base
            } else {
                let mut suffix = 1_u32;
                loop {
                    let alt = format!("{base}_{suffix}");
                    if !is_c_or_cpp_keyword(&alt) && used_param_names.insert(alt.clone()) {
                        break alt;
                    }
                    suffix += 1;
                }
            };
            params.push(AbiHeaderParam {
                name: pname,
                c_type,
            });
        }
        functions.push(AbiHeaderFunc {
            symbol: func.name.clone(),
            return_type: ret,
            params,
        });
    }

    Ok(AbiHeaderManifest {
        include_guard: "UTINY_ABI_H".to_owned(),
        abi_id: ABI_ID.to_owned(),
        abi_version: ABI_VERSION.to_owned(),
        target_triple: module.target_triple().to_owned(),
        types: emitted_types,
        functions,
    })
}

/// Renders a deterministic C11/C++ header for all exported definitions in `module`.
pub fn emit_ssa_c_header(module: &SsaModule<Verified>) -> DiagnosticResult<String> {
    Ok(emit_c_header(&emit_ssa_c_header_manifest(module)?))
}

fn collect_header_type(
    tt: &SsaTypeTable,
    names: &BTreeMap<TypeId, String>,
    ty: TypeId,
    visited: &mut BTreeSet<TypeId>,
    out: &mut Vec<AbiHeaderType>,
) -> DiagnosticResult<()> {
    if !visited.insert(ty) {
        return Ok(());
    }
    match tt.get(ty) {
        Some(SsaType::Array { elem, .. }) => {
            collect_header_type(tt, names, *elem, visited, out)?;
        }
        Some(SsaType::Struct { fields, packed, .. }) => {
            if fields.is_empty() {
                return Err(backend_config_error(
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "empty struct type t{} has no portable ISO C11 representation",
                        ty.0
                    ),
                    "avoid exporting empty structs by value across the C ABI boundary",
                ));
            }
            let mut field_lines = Vec::with_capacity(fields.len());
            for (idx, &f_ty) in fields.iter().enumerate() {
                collect_header_type(tt, names, f_ty, visited, out)?;
                field_lines.push(format!(
                    "    {};",
                    c_field_decl(tt, names, f_ty, &format!("f{idx}"))?
                ));
            }
            let sname = names
                .get(&ty)
                .cloned()
                .unwrap_or_else(|| format!("utiny_anon_t{}", ty.0));
            let attr = if *packed {
                " __attribute__((packed))"
            } else {
                ""
            };
            let decl = format!(
                "typedef struct {sname} {{\n{}\n}}{attr} {sname};",
                field_lines.join("\n")
            );
            out.push(AbiHeaderType {
                decl,
                contains_handle: false,
            });
        }
        Some(SsaType::Func { .. }) => {
            return Err(backend_config_error(
                "E-ABI-TYPE-UNSUPPORTED",
                "raw SsaType::Func cannot cross C header boundary directly",
                "pass a pointer to the function instead",
            ));
        }
        Some(_) => {}
        None => {
            return Err(backend_config_error(
                "E-ABI-TYPE-UNSUPPORTED",
                format!("unknown SSA TypeId t{}", ty.0),
                "ensure the module passed verify_ssa",
            ));
        }
    }
    Ok(())
}

fn c_field_decl(
    tt: &SsaTypeTable,
    names: &BTreeMap<TypeId, String>,
    ty: TypeId,
    field_name: &str,
) -> DiagnosticResult<String> {
    if let Some(SsaType::Array { elem, len }) = tt.get(ty) {
        let mut dims = vec![*len];
        let mut cur = *elem;
        while let Some(SsaType::Array { elem: next, len: n }) = tt.get(cur) {
            dims.push(*n);
            cur = *next;
        }
        let base = c_type_spelling(tt, names, cur, false)?;
        let suffix: String = dims.iter().map(|d| format!("[{d}]")).collect();
        return Ok(format!("{base} {field_name}{suffix}"));
    }
    Ok(format!(
        "{} {field_name}",
        c_type_spelling(tt, names, ty, false)?
    ))
}

fn c_type_spelling(
    tt: &SsaTypeTable,
    names: &BTreeMap<TypeId, String>,
    ty: TypeId,
    allow_void: bool,
) -> DiagnosticResult<String> {
    match tt.get(ty) {
        Some(SsaType::Void) if allow_void => Ok("void".to_owned()),
        Some(SsaType::Int { bits: 1 }) => Ok("bool".to_owned()),
        Some(SsaType::Int { bits: 8 }) => Ok("int8_t".to_owned()),
        Some(SsaType::Int { bits: 16 }) => Ok("int16_t".to_owned()),
        Some(SsaType::Int { bits: 32 }) => Ok("int32_t".to_owned()),
        Some(SsaType::Int { bits: 64 }) => Ok("int64_t".to_owned()),
        Some(SsaType::Int { bits: 128 }) => Ok("__int128".to_owned()),
        Some(SsaType::Float(FloatKind::F32)) => Ok("float".to_owned()),
        Some(SsaType::Float(FloatKind::F64)) => Ok("double".to_owned()),
        Some(SsaType::Float(FloatKind::F80)) => Ok("long double".to_owned()),
        Some(SsaType::Ptr) => Ok("void *".to_owned()),
        Some(SsaType::Struct { .. }) => Ok(names
            .get(&ty)
            .cloned()
            .unwrap_or_else(|| format!("utiny_anon_t{}", ty.0))),
        _ => Err(backend_config_error(
            "E-ABI-TYPE-UNSUPPORTED",
            format!("SSA type t{} has no C header representation", ty.0),
            "use C-compatible scalars, pointers, or structs",
        )),
    }
}
