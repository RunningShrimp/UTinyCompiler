use super::*;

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
    /// Preprocess-only assembly units (`asm-cpp/0.1`, FEAT-F-04): opaque
    /// verified text handed to the downstream assembler. Empty for every
    /// IR-language module.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asm_units: Vec<crate::v2::asm_unit::AsmUnitV2>,
    /// N-04 (2026-12-18): names of the file-scope variables this module
    /// DEFINES with external linkage (tentative definitions included, C11
    /// 6.9.2). The function-only `exports` surface cannot carry the source
    /// storage class; the entry-less C emission renders these definitions
    /// without `static` so other TUs' `extern` references bind, while
    /// `static` definitions stay private. Empty keeps serialization bytes
    /// unchanged for every existing module.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_exports: Vec<String>,
}

use super::canonical_type::format_canonical_type;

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
        repr.push_str(utiny_core::abi::ABI_ID);
        repr.push('|');
        repr.push_str(utiny_core::abi::ABI_VERSION);
        repr.push('|');
        repr.push_str(&self.target);
        repr.push('|');
        repr.push_str(&self.interface_digest);
        repr.push('|');
        repr.push_str(&self.local_type_table.aggregate_layout_digest());
        digest_bytes(repr.as_bytes())
    }
}
