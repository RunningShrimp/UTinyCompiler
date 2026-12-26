use crate::MAX_ARTIFACT_BYTES;
use utiny_abi::is_valid_c_symbol;
use utiny_abi::reserved_export_prefix;
use utiny_base::diagnostic::Diagnostic;

use super::inst::{FunctionIrV2, ITableDef};
use super::types::{TypeId, TypeKind, TypeTable};
use super::verify::{check_module_abi_lifetimes, verify_functions_with_imports};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use utiny_base::diagnostic::{DiagnosticResult, SourceSpan};
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::TARGET_NATIVE;

// --- canonical_type ---
/// Canonical structural type spelling used by interface and ABI digests.
///
/// The spelling is profile-independent: the same shape produced by two
/// frontends (for example an aggregate declared in C and in Go) must
/// digest identically at the ABI boundary.
pub(crate) fn format_canonical_type(table: &TypeTable, ty: TypeId, out: &mut String, depth: usize) {
    let mut visited = BTreeSet::new();
    format_canonical_type_inner(table, ty, out, depth, &mut visited);
}

fn format_canonical_type_inner(
    table: &TypeTable,
    ty: TypeId,
    out: &mut String,
    depth: usize,
    visited: &mut BTreeSet<TypeId>,
) {
    if depth > 32 {
        out.push_str("...");
        return;
    }
    let Some(kind) = table.get(ty) else {
        out.push_str("?oob");
        return;
    };
    match kind {
        TypeKind::Unit => out.push_str("unit"),
        TypeKind::Bool => out.push_str("bool"),
        TypeKind::Int { width, signed } => {
            out.push(if *signed { 'i' } else { 'u' });
            out.push_str(&width.bits().to_string());
        }
        TypeKind::Float { width } => {
            out.push('f');
            out.push_str(&(width.bytes() * 8).to_string());
        }
        TypeKind::Complex { elem } => {
            out.push('c');
            out.push_str(&(elem.bytes() * 16).to_string());
        }
        TypeKind::String => out.push_str("str"),
        TypeKind::Pointer {
            target,
            qualifiers,
            allow_arithmetic,
        } => {
            out.push_str("ptr(");
            if qualifiers.is_const {
                out.push_str("const ");
            }
            if *allow_arithmetic {
                out.push_str("c ");
            }
            format_canonical_type_inner(table, *target, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::Slice { elem } => {
            out.push_str("[]");
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
        }
        TypeKind::Array { elem, len } => {
            out.push_str(&format!("[{len}]"));
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
        }
        TypeKind::Struct {
            nominal_id,
            fields,
            size,
            align,
            has_flex_array,
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("struct({})", nominal_id.name));
                return;
            }
            out.push_str(&format!(
                "struct({}:{size}:{align}:{has_flex_array}{{",
                nominal_id.name
            ));
            for f in fields {
                out.push_str(&format!("{}:{}@", f.name, f.byte_offset));
                format_canonical_type_inner(table, f.ty, out, depth + 1, visited);
                out.push(';');
            }
            out.push_str("})");
            visited.remove(&ty);
        }
        TypeKind::Union {
            nominal_id,
            fields,
            size,
            align,
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("union({})", nominal_id.name));
                return;
            }
            out.push_str(&format!("union({}:{size}:{align}{{", nominal_id.name));
            for f in fields {
                out.push_str(&f.name);
                out.push(':');
                format_canonical_type_inner(table, f.ty, out, depth + 1, visited);
                out.push(';');
            }
            out.push_str("})");
            visited.remove(&ty);
        }
        TypeKind::Enum {
            nominal_id,
            underlying,
            ..
        } => {
            out.push_str(&format!("enum({}:", nominal_id.name));
            format_canonical_type_inner(table, *underlying, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::Func {
            params,
            results,
            is_closure,
        } => {
            out.push_str(if *is_closure { "closure(" } else { "fn(" });
            for p in params {
                format_canonical_type_inner(table, *p, out, depth + 1, visited);
                out.push(',');
            }
            out.push_str(")->(");
            for r in results {
                format_canonical_type_inner(table, *r, out, depth + 1, visited);
                out.push(',');
            }
            out.push(')');
        }
        TypeKind::Map { key, value } => {
            out.push_str("map[");
            format_canonical_type_inner(table, *key, out, depth + 1, visited);
            out.push(']');
            format_canonical_type_inner(table, *value, out, depth + 1, visited);
        }
        TypeKind::Interface {
            nominal_id,
            methods,
        } => {
            out.push_str(&format!(
                "iface({:?}{{",
                nominal_id.as_ref().map(|n| n.name.as_str())
            ));
            for m in methods {
                out.push_str(&m.name);
                out.push('(');
                for p in &m.params {
                    format_canonical_type_inner(table, *p, out, depth + 1, visited);
                    out.push(',');
                }
                out.push_str(")->(");
                for r in &m.results {
                    format_canonical_type_inner(table, *r, out, depth + 1, visited);
                    out.push(',');
                }
                out.push_str(");");
            }
            out.push_str("})");
        }
        TypeKind::Chan { elem, dir } => {
            out.push_str(&format!("chan({dir:?},"));
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::Named {
            nominal_id,
            underlying,
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("named({})", nominal_id.name));
                return;
            }
            out.push_str(&format!("named({}:", nominal_id.name));
            format_canonical_type_inner(table, *underlying, out, depth + 1, visited);
            out.push(')');
            visited.remove(&ty);
        }
        TypeKind::TaggedEnum {
            nominal_id,
            variants,
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("tagged_enum({})", nominal_id.name));
                return;
            }
            out.push_str(&format!("tagged_enum({}{{", nominal_id.name));
            for v in variants {
                out.push_str(&format!("{}#{}", v.name, v.tag));
                out.push('(');
                for p in &v.payload {
                    format_canonical_type_inner(table, *p, out, depth + 1, visited);
                    out.push(',');
                }
                out.push_str(");");
            }
            out.push_str("})");
            visited.remove(&ty);
        }
        TypeKind::DynValue => out.push_str("dyn"),
        TypeKind::Rc { elem } => {
            out.push_str("rc(");
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::RefCell { elem } => {
            out.push_str("refcell(");
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
            out.push(')');
        }
    }
}

// --- library_artifact ---
// ABI-VER-05: library archives record the ABI identity shared by every member
// module, so a .utlib built against a different ABI surface is rejected at
// load time instead of failing later in the linker.

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LibraryEnvelope {
    format: String,
    /// ABI-VER-04/05: the same identity record as a module envelope, bound to
    /// every member module the archive carries.
    #[serde(default)]
    abi_id: String,
    #[serde(default)]
    abi_version: String,
    #[serde(default)]
    abi_digest: String,
    name: String,
    version: String,
    archive_digest: String,
    modules: Vec<ModuleIrV2>,
}

#[derive(Debug, Clone)]
pub struct LibraryArchive {
    envelope: LibraryEnvelope,
}

#[derive(Debug, Clone)]
pub struct VerifiedLibraryArchive {
    pub name: String,
    pub version: String,
    pub archive_digest: String,
    pub modules: Vec<VerifiedModuleIrV2>,
}

impl LibraryArchive {
    pub fn from_modules(
        name: impl Into<String>,
        version: impl Into<String>,
        mut modules: Vec<VerifiedModuleIrV2>,
    ) -> DiagnosticResult<Self> {
        modules.sort_by(|a, b| a.module().module_id.cmp(&b.module().module_id));
        let raw_mods: Vec<ModuleIrV2> = modules.into_iter().map(|m| m.into_module()).collect();
        let payload = serde_json::to_vec(&raw_mods).expect("modules serializable");
        let archive_digest = digest_bytes(&payload);
        let abi_digest = library_abi_digest(&raw_mods);
        Ok(Self {
            envelope: LibraryEnvelope {
                format: LIBRARY_FORMAT_V1.to_owned(),
                abi_id: utiny_abi::ABI_ID.to_owned(),
                abi_version: utiny_abi::ABI_VERSION.to_owned(),
                abi_digest,
                name: name.into(),
                version: version.into(),
                archive_digest,
                modules: raw_mods,
            },
        })
    }

    pub fn encode(&self) -> DiagnosticResult<Vec<u8>> {
        let bytes = serde_json::to_vec(&self.envelope)
            .map_err(|e| mod_err("E-MOD-DECODE", &format!("encode .utlib failed: {e}")))?;
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(mod_err(
                "E-ARTIFACT-SIZE",
                ".utlib archive exceeds size limit",
            ));
        }
        Ok(bytes)
    }

    pub fn decode_and_verify(bytes: &[u8]) -> DiagnosticResult<VerifiedLibraryArchive> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(mod_err(
                "E-ARTIFACT-SIZE",
                ".utlib archive exceeds size limit",
            ));
        }
        let env: LibraryEnvelope = serde_json::from_slice(bytes)
            .map_err(|e| mod_err("E-MOD-DECODE", &format!("invalid .utlib JSON: {e}")))?;
        if env.format != LIBRARY_FORMAT_V1 {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "archive format is not utiny.lib.v1",
            ));
        }
        check_abi_record(
            &env.abi_id,
            &env.abi_version,
            &env.abi_digest,
            &library_abi_digest(&env.modules),
            ".utlib archive",
        )?;
        let payload = serde_json::to_vec(&env.modules).expect("modules serializable");
        if digest_bytes(&payload) != env.archive_digest {
            return Err(mod_err(
                "E-MOD-DIGEST",
                ".utlib archive digest does not match contents",
            ));
        }
        let mut verified = Vec::with_capacity(env.modules.len());
        for m in env.modules {
            verified.push(verify_module_ir_v2(m)?);
        }
        Ok(VerifiedLibraryArchive {
            name: env.name,
            version: env.version,
            archive_digest: env.archive_digest,
            modules: verified,
        })
    }
}

// --- module_artifact ---
// ABI-VER-02/04/05: module artifacts carry the ABI identity they are built
// against.
//
// The v1 envelope used to be a bare format/payload_digest/module JSON object,
// so a module built by an older toolchain (or with a different aggregate
// layout) could be linked without any identity check. The envelope now records
// abi_id, abi_version and abi_digest. Decoding recomputes the digest and
// rejects a mismatch (ABI-VER-02); artifacts without the record are treated as
// utiny.abi.v0 and rejected instead of being trusted (ABI-VER-04).

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModuleEnvelope {
    format: String,
    /// ABI-VER-04/05: identity record of the toolchain that produced the
    /// artifact. Old artifacts without these fields decode with empty strings
    /// and are rejected as utiny.abi.v0 instead of being trusted.
    #[serde(default)]
    abi_id: String,
    #[serde(default)]
    abi_version: String,
    #[serde(default)]
    abi_digest: String,
    payload_digest: String,
    module: ModuleIrV2,
}

#[derive(Debug, Clone)]
pub struct ModuleArtifact {
    envelope: ModuleEnvelope,
}

impl ModuleArtifact {
    pub fn from_verified(verified: &VerifiedModuleIrV2) -> Self {
        let module = verified.module();
        let payload = serde_json::to_vec(module).expect("ModuleIrV2 serializable");
        Self {
            envelope: ModuleEnvelope {
                format: MODULE_FORMAT_V1.to_owned(),
                abi_id: utiny_abi::ABI_ID.to_owned(),
                abi_version: utiny_abi::ABI_VERSION.to_owned(),
                abi_digest: module.compute_abi_digest(),
                payload_digest: digest_bytes(&payload),
                module: module.clone(),
            },
        }
    }

    pub fn encode(&self) -> DiagnosticResult<Vec<u8>> {
        let bytes = serde_json::to_vec(&self.envelope)
            .map_err(|e| mod_err("E-MOD-DECODE", &format!("encode failed: {e}")))?;
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(mod_err(
                "E-ARTIFACT-SIZE",
                "module artifact exceeds size limit",
            ));
        }
        Ok(bytes)
    }

    pub fn decode_and_verify(bytes: &[u8]) -> DiagnosticResult<VerifiedModuleIrV2> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(mod_err(
                "E-ARTIFACT-SIZE",
                "module artifact exceeds size limit",
            ));
        }
        let env: ModuleEnvelope = serde_json::from_slice(bytes)
            .map_err(|e| mod_err("E-MOD-DECODE", &format!("invalid .utmod JSON: {e}")))?;
        if env.format != MODULE_FORMAT_V1 {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "artifact format is not utiny.mod.v1",
            ));
        }
        check_abi_record(
            &env.abi_id,
            &env.abi_version,
            &env.abi_digest,
            &env.module.compute_abi_digest(),
            ".utmod module",
        )?;
        let payload = serde_json::to_vec(&env.module).expect("ModuleIrV2 serializable");
        if digest_bytes(&payload) != env.payload_digest {
            return Err(mod_err(
                "E-MOD-DIGEST",
                ".utmod payload digest does not match contents",
            ));
        }
        verify_module_ir_v2(env.module)
    }
}

/// ABI-VER-02/04: validate the ABI identity record carried by an artifact.
fn check_abi_record(
    abi_id: &str,
    abi_version: &str,
    abi_digest: &str,
    expected_digest: &str,
    what: &str,
) -> DiagnosticResult<()> {
    if abi_id.is_empty() || abi_version.is_empty() || abi_digest.is_empty() {
        return Err(mod_err_stage(
            "E-ABI-VERSION-MISSING",
            format!(
                "{what} has no ABI identity record (ABI-VER-04): artifacts built before utiny.abi.v1 are treated as utiny.abi.v0"
            ),
            "module_load",
        ));
    }
    if abi_id != utiny_abi::ABI_ID {
        return Err(mod_err_stage(
            "E-ABI-IDENT-MISMATCH",
            format!(
                "{what} records ABI id {abi_id:?} but this compiler implements {:?}",
                utiny_abi::ABI_ID
            ),
            "module_load",
        ));
    }
    if abi_version != utiny_abi::ABI_VERSION {
        return Err(mod_err_stage(
            "E-ABI-VERSION-MISMATCH",
            format!(
                "{what} records ABI version {abi_version:?} but this compiler implements {:?} (ABI-VER-01)",
                utiny_abi::ABI_VERSION
            ),
            "module_load",
        ));
    }
    if abi_digest != expected_digest {
        return Err(mod_err_stage(
            "E-ABI-VERSION-MISMATCH",
            format!(
                "{what} declares ABI digest {abi_digest:?} but its contents hash to {expected_digest:?} (ABI-VER-02)"
            ),
            "module_load",
        ));
    }
    Ok(())
}

/// ABI-VER-05: the archive digest binds every member module ABI digest, so a
/// library cannot mix modules built against different ABI surfaces.
fn library_abi_digest(modules: &[ModuleIrV2]) -> String {
    let mut repr = String::new();
    repr.push_str(utiny_abi::ABI_ID);
    repr.push('|');
    repr.push_str(utiny_abi::ABI_VERSION);
    for module in modules {
        repr.push('|');
        repr.push_str(&module.module_id);
        repr.push(':');
        repr.push_str(&module.compute_abi_digest());
    }
    digest_bytes(repr.as_bytes())
}

fn mod_err(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "rebuild module with a matching compiler version",
    )
}

fn mod_err_stage(code: &str, message: impl Into<String>, stage: &str) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        code,
        message,
        "rebuild the artifact with a matching compiler version",
    );
    diagnostic.stage = stage.to_owned();
    diagnostic
}

// --- module_format_v1 ---
pub const MODULE_FORMAT_V1: &str = "utiny.mod.v1";

pub const LIBRARY_FORMAT_V1: &str = "utiny.lib.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportFunc {
    pub symbol: String,
    pub local_fn_idx: usize,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
    pub is_public: bool,
    /// ABI-SYM-02: a compiler helper exported inside utiny but not part of the
    /// C ABI surface. Hidden exports are exempt from the reserved-prefix rule
    /// and are skipped by the header, manifest and wrapper emitters.
    #[serde(default)]
    pub is_hidden: bool,
    /// Source location of the declaration that produced this export, when the
    /// frontend knows it. ABI-SYM-06 collision diagnostics report it for both
    /// sides; compiler-generated exports (stdlib helpers, thunks) carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportFunc {
    pub symbol: String,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
    pub source: SourceSpan,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleIrV2 {
    pub module_id: String,
    pub language_profile: String,
    pub target: String,
    pub snapshot_id: String,
    pub data_model_version: String,
    pub type_rules_version: String,
    pub numeric_semantics_version: String,
    pub interface_digest: String,
    pub local_type_table: TypeTable,
    pub exports: Vec<ExportFunc>,
    pub imports: Vec<ImportFunc>,
    pub functions: Vec<FunctionIrV2>,
    #[serde(default)]
    pub init_functions: Vec<usize>,
    #[serde(default)]
    pub itables: Vec<ITableDef>,
}

impl ModuleIrV2 {
    /// Computes the canonical `InterfaceDigest` purely from public exported symbols and their
    /// structural type shapes — independent of private helper functions and function bodies!
    pub fn compute_interface_digest(&self) -> String {
        let mut pub_exports: Vec<&ExportFunc> =
            self.exports.iter().filter(|e| e.is_public).collect();
        pub_exports.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        let mut repr = String::new();
        repr.push_str(&self.language_profile);
        repr.push('|');
        repr.push_str(&self.data_model_version);
        repr.push('|');
        for exp in pub_exports {
            repr.push_str(&exp.symbol);
            repr.push('(');
            for (i, &p) in exp.params.iter().enumerate() {
                if i > 0 {
                    repr.push(',');
                }
                format_canonical_type(&self.local_type_table, p, &mut repr, 0);
            }
            repr.push_str(")->(");
            for (i, &r) in exp.results.iter().enumerate() {
                if i > 0 {
                    repr.push(',');
                }
                format_canonical_type(&self.local_type_table, r, &mut repr, 0);
            }
            repr.push_str(");");
        }
        digest_bytes(repr.as_bytes())
    }

    /// ABI-VER-02/05: digest over the ABI-visible surface of this module.
    ///
    /// It binds the ABI identity/version, the target, the public interface
    /// digest and the aggregate layout digest. A module whose declared
    /// `abi_digest` differs from this recomputation cannot be linked, even
    /// when the `abi_id` string matches.
    pub fn compute_abi_digest(&self) -> String {
        let mut repr = String::new();
        repr.push_str(utiny_abi::ABI_ID);
        repr.push('|');
        repr.push_str(utiny_abi::ABI_VERSION);
        repr.push('|');
        repr.push_str(&self.target);
        repr.push('|');
        repr.push_str(&self.interface_digest);
        repr.push('|');
        repr.push_str(&self.local_type_table.aggregate_layout_digest());
        digest_bytes(repr.as_bytes())
    }
}

// --- verified_module_ir_v2 ---
#[derive(Debug, Clone)]
pub struct VerifiedModuleIrV2 {
    module: ModuleIrV2,
}

impl VerifiedModuleIrV2 {
    pub fn module(&self) -> &ModuleIrV2 {
        &self.module
    }

    fn into_module(self) -> ModuleIrV2 {
        self.module
    }
}

pub fn verify_module_ir_v2(module: ModuleIrV2) -> DiagnosticResult<VerifiedModuleIrV2> {
    if module.target != TARGET_NATIVE {
        return Err(mod_err("E-IR-TARGET", "module target must be native"));
    }
    if module.language_profile.is_empty() {
        return Err(mod_err(
            "E-MOD-FORMAT",
            "unsupported module language profile",
        ));
    }
    if module.data_model_version != DATA_MODEL_VERSION
        || module.type_rules_version != TYPE_RULES_VERSION
        || module.numeric_semantics_version != NUMERIC_SEMANTICS_VERSION
    {
        return Err(mod_err("E-IR-DIGEST", "module semantics version mismatch"));
    }
    module.local_type_table.validate()?;
    if module.interface_digest != module.compute_interface_digest() {
        return Err(mod_err(
            "E-MOD-DIGEST",
            "module interface_digest does not match exported signatures",
        ));
    }
    for exp in &module.exports {
        if exp.is_public && !exp.is_hidden {
            check_export_surface(&module.local_type_table, exp)?;
        }
        let Some(f) = module.functions.get(exp.local_fn_idx) else {
            return Err(mod_err("E-MOD-FORMAT", "export local_fn_idx out of bounds"));
        };
        if f.params != exp.params || f.results != exp.results {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "export signature does not match local function",
            ));
        }
        if exp.is_public && !exp.is_hidden {
            check_export_unwind_surface(f, &exp.symbol)?;
        }
    }
    let import_sigs: Vec<(Vec<TypeId>, Vec<TypeId>)> = module
        .imports
        .iter()
        .map(|i| (i.params.clone(), i.results.clone()))
        .collect();
    for (ps, rs) in &import_sigs {
        for &t in ps.iter().chain(rs) {
            if module.local_type_table.get(t).is_none() {
                return Err(mod_err("E-IR-TYPE-ID", "import TypeId out of bounds"));
            }
        }
    }
    for &init_idx in &module.init_functions {
        let Some(f) = module.functions.get(init_idx) else {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "init_functions index out of bounds",
            ));
        };
        if !f.params.is_empty() || !f.results.is_empty() {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "init function must have no parameters or return values",
            ));
        }
    }
    verify_functions_with_imports(
        &module.local_type_table,
        &module.functions,
        &module.itables,
        Some(&import_sigs),
    )?;
    check_module_abi_lifetimes(&module, &import_sigs)?;
    Ok(VerifiedModuleIrV2 { module })
}

// --- verify_exports ---
// Static utiny.abi.v1 checks for the C ABI surface of public module exports.
//
// The export side mirrors the linker boundary rules for native imports:
// symbol grammar and reserved prefixes (ABI-SYM-01/SYM-02), runtime-handle
// escape (ABI-BOUND-10), slices and tagged enums by value (SLICE-02,
// ABI-LAYOUT-07), multi-value returns (ABI-CC-06) and over-aligned
// aggregates passed by value (ABI-LAYOUT-05).
//
// Module verification runs before header, manifest or codegen work starts, so
// a public export that cannot cross the C ABI fails at check time with the
// spec code and message instead of surfacing later as a backend or header
// error. Hidden exports are compiler helpers: they keep their module link
// name and never appear on the C ABI surface, so they are exempt.

fn check_export_surface(table: &TypeTable, exp: &ExportFunc) -> DiagnosticResult<()> {
    if let Some(prefix) = reserved_export_prefix(&exp.symbol) {
        return Err(abi_mod_err(
            "E-ABI-SYMBOL-RESERVED",
            &format!(
                "public export symbol {:?} uses the reserved prefix {prefix:?} (ABI-SYM-02)",
                exp.symbol
            ),
            "rename the export; utiny_, utiny_rt_ and llvm. are reserved for compiler and runtime helpers",
        ));
    }
    if !is_valid_c_symbol(&exp.symbol) {
        return Err(abi_mod_err(
            "E-ABI-SYMBOL-INVALID",
            &format!(
                "public export symbol {:?} is not a valid C identifier (ABI-SYM-01)",
                exp.symbol
            ),
            "rename the export to match [A-Za-z_][A-Za-z0-9_]{0,254}",
        ));
    }
    if exp.results.len() > 1 {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} returns {} values; multi-value returns are utiny-to-utiny only (ABI-CC-06)",
                exp.symbol,
                exp.results.len()
            ),
            "return one C-compatible value or an explicit out-parameter",
        ));
    }
    for (index, &param) in exp.params.iter().enumerate() {
        check_parameter(table, exp, index, param)?;
    }
    for (index, &result) in exp.results.iter().enumerate() {
        check_result(table, exp, index, result)?;
    }
    Ok(())
}

fn check_parameter(
    table: &TypeTable,
    exp: &ExportFunc,
    index: usize,
    ty: TypeId,
) -> DiagnosticResult<()> {
    if table.handle_escape(ty) {
        return Err(abi_mod_err(
            "E-ABI-HANDLE-ESCAPE",
            &format!(
                "public export {:?} parameter {index} exposes an utiny runtime handle across the C ABI boundary (ABI-BOUND-10)",
                exp.symbol
            ),
            "pass an opaque pointer to stable memory instead of a runtime handle",
        ));
    }
    if table.tagged_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} parameter {index} passes a tagged enum by value across the C ABI boundary (ABI-LAYOUT-07)",
                exp.symbol
            ),
            "pass a pointer to the tagged enum or lower it to an explicit tag and payload",
        ));
    }
    if table.slice_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} parameter {index} passes a slice by value; the 24-byte utiny_slice layout must not cross a non-utiny boundary (SLICE-02)",
                exp.symbol
            ),
            "pass a pointer to the slice or wait for the SLICE-02 boundary shim",
        ));
    }
    if let Some((align, size)) = table.over_aligned_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} parameter {index} passes a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                exp.symbol
            ),
            "pass the over-aligned aggregate by pointer",
        ));
    }
    Ok(())
}

fn check_result(
    table: &TypeTable,
    exp: &ExportFunc,
    index: usize,
    ty: TypeId,
) -> DiagnosticResult<()> {
    if table.handle_escape(ty) {
        return Err(abi_mod_err(
            "E-ABI-HANDLE-ESCAPE",
            &format!(
                "public export {:?} result {index} exposes an utiny runtime handle across the C ABI boundary (ABI-BOUND-10)",
                exp.symbol
            ),
            "return an opaque pointer to stable memory instead of a runtime handle",
        ));
    }
    if table.tagged_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} result {index} is a tagged enum returned by value (ABI-LAYOUT-07)",
                exp.symbol
            ),
            "return a pointer or an explicit tag and payload pair",
        ));
    }
    if table.slice_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} result {index} is a slice by value; the 24-byte utiny_slice layout must not cross a non-utiny boundary (SLICE-02)",
                exp.symbol
            ),
            "return a pointer to the slice or wait for the SLICE-02 boundary shim",
        ));
    }
    if let Some((align, size)) = table.over_aligned_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} result {index} is a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                exp.symbol
            ),
            "return a pointer to the over-aligned aggregate",
        ));
    }
    Ok(())
}

/// An ABI boundary error raised while verifying a module: same stage as the
/// linker boundary checker so diagnostics group under "link".
fn abi_mod_err(code: &str, message: &str, help: &str) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(code, message, help);
    diagnostic.stage = "link".to_owned();
    diagnostic
}

/// ABI-CC-10 (SPEC-ABI-001 7.6): rejects an exported function whose body
/// statically unwinds past the C ABI boundary at exception-handler depth 0.
/// The compiler's own rethrow tail for unmatched catch types runs inside an
/// active handler and is not statically decidable here, so it stays on the
/// SPEC runtime-guard TODO path.
fn check_export_unwind_surface(
    function: &FunctionIrV2,
    symbol: &str,
) -> Result<(), Box<Diagnostic>> {
    if let Some(source) = crate::v2::first_unwind_escape(function) {
        let mut diagnostic = abi_mod_err(
            "E-ABI-UNWIND-UNSUPPORTED",
            &format!(
                "public export {:?} can unwind out of the C ABI boundary with an exception at handler depth 0 (ABI-CC-10), at {}:{}:{}",
                symbol, source.file, source.start, source.end
            ),
            "catch the exception or convert it into an error-code result before the function is exported",
        );
        diagnostic.anchor = Some(format!("check:abi:unwind:{}", symbol));
        return Err(diagnostic);
    }
    Ok(())
}
