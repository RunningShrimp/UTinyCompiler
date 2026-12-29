//! Narrow-waist backend SPI, LLVM emitter entry point, and C ABI header bridge.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::{
    ABI_ID, ABI_VERSION, AbiHeaderFunc, AbiHeaderManifest, AbiHeaderParam, AbiHeaderType,
    TargetSpec, emit_c_header, is_valid_c_symbol,
};
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_ir::ssa::arena::TypeId;
use utiny_ir::ssa::inst::Linkage;
use utiny_ir::ssa::module::{SsaFunction, SsaModule, Verified};
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};

use crate::emit::emit_ssa_module;

/// Default native code generation backend identifier.
pub const DEFAULT_BACKEND: &str = "llvm-ir";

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
        if opts.opt_level >= 1 {
            let optimized = utiny_ir::ssa::optimize_ssa(module.clone(), opts.opt_level)?;
            emit_ssa_module(&optimized, opts)
        } else {
            emit_ssa_module(module, opts)
        }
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

/// Returns the 13 active `E-NATIVE-*` / `W-NATIVE-*` diagnostic explanation rules.
pub fn native_explain_rules() -> Vec<ExplainRule> {
    vec![
        ExplainRule {
            explain_id: "E-NATIVE-BACKEND-UNKNOWN".to_owned(),
            code: "E-NATIVE-BACKEND-UNKNOWN".to_owned(),
            category: "project_config".to_owned(),
            stage: "project_input".to_owned(),
            summary: "Unknown native code generation backend".to_owned(),
            rule: "the requested `--backend` identifier is not supported; use `llvm-ir`".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "utiny build --target native --backend foo".to_owned(),
                good: "utiny build --target native --backend llvm-ir".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-DUPLICATE-BACKEND".to_owned(),
            code: "E-NATIVE-DUPLICATE-BACKEND".to_owned(),
            category: "project_config".to_owned(),
            stage: "project_input".to_owned(),
            summary: "Duplicate code generation backend registration".to_owned(),
            rule: "each downstream `NativeEmitter` backend must use a globally unique backend identifier".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "registering two native emitters with the same id `llvm-ir`".to_owned(),
                good: "assigning distinct backend ids to distinct `NativeEmitter` implementations".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-EMIT-UNSUPPORTED".to_owned(),
            code: "E-NATIVE-EMIT-UNSUPPORTED".to_owned(),
            category: "project_config".to_owned(),
            stage: "project_input".to_owned(),
            summary: "Requested emit form is unsupported by backend or target".to_owned(),
            rule: "the requested `--emit` form is not supported by the selected native backend or bridge artifact combination".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "utiny build --emit utir".to_owned(),
                good: "utiny build --target native --emit exe".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-SANITIZER-UNKNOWN".to_owned(),
            code: "E-NATIVE-SANITIZER-UNKNOWN".to_owned(),
            category: "project_config".to_owned(),
            stage: "project_input".to_owned(),
            summary: "Unknown sanitizer requested via --sanitize".to_owned(),
            rule: "only LLVM sanitizers `address`, `undefined`, and `thread` are supported by `--sanitize`".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "utiny build --sanitize memory".to_owned(),
                good: "utiny build --sanitize address,undefined".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "W-NATIVE-SAFETY-DISABLED".to_owned(),
            code: "W-NATIVE-SAFETY-DISABLED".to_owned(),
            category: "project_config".to_owned(),
            stage: "project_input".to_owned(),
            summary: "`--safety-checks off` requested on a native build (accepted for CLI compatibility)".to_owned(),
            rule: "`--safety-checks off` is accepted for CLI compatibility and emits `W-NATIVE-SAFETY-DISABLED` (which `--deny-warnings` upgrades to an error); native LLVM lowering does not toggle software trap instrumentation. Use `--safety-checks on` (default) to avoid this warning and `--sanitize undefined,address` for runtime UB/bounds safety checks on native builds".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "utiny build --target native --safety-checks off  # emits W-NATIVE-SAFETY-DISABLED; does not toggle native LLVM trap instrumentation".to_owned(),
                good: "utiny build --target native --safety-checks on --sanitize undefined,address  # default flag with runtime UB/bounds checks".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-TARGET-MISMATCH".to_owned(),
            code: "E-NATIVE-TARGET-MISMATCH".to_owned(),
            category: "project_config".to_owned(),
            stage: "project_input".to_owned(),
            summary: "Incompatible profile or target requested for a native build".to_owned(),
            rule: "`--target native` requires a compatible native language profile (`c`, `c11/0.3`, `c23/0.4`, `cpp20/0.1`, `rust2024/0.1`, `py3/0.1`, `go1/0.3`)".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "utiny build --target native  # with an incompatible profile/target".to_owned(),
                good: "utiny build --target native  # with a c11/0.3 native project".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-TOOLCHAIN-NOT-FOUND".to_owned(),
            code: "E-NATIVE-TOOLCHAIN-NOT-FOUND".to_owned(),
            category: "project_config".to_owned(),
            stage: "project_input".to_owned(),
            summary: "Native host toolchain not found".to_owned(),
            rule: "no usable native `clang`/`cc` could be located on the host PATH or via explicit `--cc` / `UTINY_CC` override".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "utiny build --target native --cc /missing/clang".to_owned(),
                good: "utiny build --target native --cc /usr/bin/clang".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-TOOLCHAIN-FAILED".to_owned(),
            code: "E-NATIVE-TOOLCHAIN-FAILED".to_owned(),
            category: "project_config".to_owned(),
            stage: "codegen".to_owned(),
            summary: "Native toolchain invocation failed".to_owned(),
            rule: "the external native compiler or linker exited with a non-zero status while processing a verified `.ll` module".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "clang -x ir -c -o module.o module.ll  # exits 1 with an LLVM parse error".to_owned(),
                good: "clang -x ir -c -o module.o module.ll  # exits 0 after fixing the emitted IR".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-UNSUPPORTED-TYPE".to_owned(),
            code: "E-NATIVE-UNSUPPORTED-TYPE".to_owned(),
            category: "project_config".to_owned(),
            stage: "codegen".to_owned(),
            summary: "Native backend does not yet support this IR type".to_owned(),
            rule: "the LLVM SSA IR v3 emitter cannot lower this verified SSA type for the requested target".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "emitting an unsupported SSA type through the `llvm-ir` emitter".to_owned(),
                good: "use target-supported scalars, vectors, arrays, structs, or pointers".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-UNSUPPORTED-INST".to_owned(),
            code: "E-NATIVE-UNSUPPORTED-INST".to_owned(),
            category: "project_config".to_owned(),
            stage: "codegen".to_owned(),
            summary: "Native backend does not yet support this IR instruction".to_owned(),
            rule: "the LLVM SSA IR v3 emitter cannot lower this verified SSA instruction form for the requested target".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "emitting an unsupported SSA instruction variant through the `llvm-ir` emitter".to_owned(),
                good: "ensure the frontend lowers into verified SSA IR v3 forms supported by `utiny-backend-llvm`".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-ASM".to_owned(),
            code: "E-NATIVE-ASM".to_owned(),
            category: "project_config".to_owned(),
            stage: "codegen".to_owned(),
            summary: "Inline assembly is not representable in the llvm-ir backend".to_owned(),
            rule: "the `llvm-ir` emitter encountered an inline-assembly form that cannot be lowered to LLVM IR for the selected target".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "utiny build --target native --backend llvm-ir  # unsupported inline assembly constraint".to_owned(),
                good: "// use LLVM-supported GCC extended asm constraints or portable C".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-STACK-UNDERFLOW".to_owned(),
            code: "E-NATIVE-STACK-UNDERFLOW".to_owned(),
            category: "project_config".to_owned(),
            stage: "codegen".to_owned(),
            summary: "Internal code generator operand stack underflow".to_owned(),
            rule: "the code generator encountered an unbalanced verified IR operand state, indicating an internal compiler defect".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "an internal compiler bug produced an invalid SSA operand state".to_owned(),
                good: "report this internal error; verified IR must pass `verify_ssa`".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-NATIVE-LINKER-FAILED".to_owned(),
            code: "E-NATIVE-LINKER-FAILED".to_owned(),
            category: "project_config".to_owned(),
            stage: "link".to_owned(),
            summary: "Native linker invocation failed".to_owned(),
            rule: "the external native linker/compiler driver exited with a non-zero status while linking native objects into the final artifact".to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: vec![ExplainExample {
                bad: "clang module.o -o app  # exits 1: undefined symbol".to_owned(),
                good: "clang module.o -lfoo -o app  # exits 0 after supplying the missing library".to_owned(),
                note: None,
            }],
        },
    ]
}
