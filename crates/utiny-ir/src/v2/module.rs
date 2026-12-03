use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{IrVersion, TARGET_VM64_V2, lookup_profile};
use utiny_core::source::digest_bytes;

use crate::artifact::MAX_ARTIFACT_BYTES;

use super::inst::{FunctionIrV2, ITableDef};
use super::types::{TypeId, TypeKind, TypeTable};
use super::verify::verify_functions_with_imports;

pub const MODULE_FORMAT_V1: &str = "utiny.mod.v1";
pub const LIBRARY_FORMAT_V1: &str = "utiny.lib.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportFunc {
    pub symbol: String,
    pub local_fn_idx: usize,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
    pub is_public: bool,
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
}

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

#[derive(Debug, Clone)]
pub struct VerifiedModuleIrV2 {
    module: ModuleIrV2,
}

impl VerifiedModuleIrV2 {
    pub fn module(&self) -> &ModuleIrV2 {
        &self.module
    }
}

pub fn verify_module_ir_v2(module: ModuleIrV2) -> DiagnosticResult<VerifiedModuleIrV2> {
    if module.target != TARGET_VM64_V2 {
        return Err(mod_err(
            "E-IR-TARGET",
            "module target must be utiny-vm64-v2",
        ));
    }
    if !lookup_profile(&module.language_profile).is_some_and(|d| d.ir_version == IrVersion::V2) {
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
        let Some(f) = module.functions.get(exp.local_fn_idx) else {
            return Err(mod_err("E-MOD-FORMAT", "export local_fn_idx out of bounds"));
        };
        if f.params != exp.params || f.results != exp.results {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "export signature does not match local function",
            ));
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
    Ok(VerifiedModuleIrV2 { module })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModuleEnvelope {
    format: String,
    payload_digest: String,
    module: ModuleIrV2,
}

#[derive(Debug, Clone)]
pub struct ModuleArtifact {
    envelope: ModuleEnvelope,
}

impl ModuleArtifact {
    pub fn from_verified(verified: &VerifiedModuleIrV2) -> Self {
        let payload = serde_json::to_vec(&verified.module).expect("ModuleIrV2 serializable");
        Self {
            envelope: ModuleEnvelope {
                format: MODULE_FORMAT_V1.to_owned(),
                payload_digest: digest_bytes(&payload),
                module: verified.module.clone(),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LibraryEnvelope {
    format: String,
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
        let raw_mods: Vec<ModuleIrV2> = modules.into_iter().map(|m| m.module).collect();
        let payload = serde_json::to_vec(&raw_mods).expect("modules serializable");
        let archive_digest = digest_bytes(&payload);
        Ok(Self {
            envelope: LibraryEnvelope {
                format: LIBRARY_FORMAT_V1.to_owned(),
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

fn mod_err(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "rebuild module with a matching compiler version",
    )
}
