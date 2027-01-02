//! Pure zero-IO target specification, calling-convention classification, and
//! C ABI header rendering crate (`utiny-abi`).

pub mod classify;
/// Pure C header model and renderer for `utiny.abi.v1` exports.
pub mod header {
    use std::fmt::Write as _;

    use serde::{Deserialize, Serialize};

    /// Single parameter entry in an exported C ABI prototype.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct AbiHeaderParam {
        pub name: String,
        pub c_type: String,
    }

    /// Exported C ABI function prototype.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct AbiHeaderFunc {
        pub symbol: String,
        pub return_type: String,
        pub params: Vec<AbiHeaderParam>,
    }

    /// Exported C ABI type declaration.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct AbiHeaderType {
        pub decl: String,
        pub contains_handle: bool,
    }

    /// Complete language-agnostic data needed to render a deterministic `utiny_abi.h`.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct AbiHeaderManifest {
        pub include_guard: String,
        pub abi_id: String,
        pub abi_version: String,
        pub target_triple: String,
        pub types: Vec<AbiHeaderType>,
        pub functions: Vec<AbiHeaderFunc>,
    }

    /// Renders a deterministic C11/C++ extern-"C" header from `manifest`.
    pub fn emit_c_header(manifest: &AbiHeaderManifest) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "#ifndef {}", manifest.include_guard);
        let _ = writeln!(out, "#define {}", manifest.include_guard);
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "/* ABI: {} v{} ({}) */",
            manifest.abi_id, manifest.abi_version, manifest.target_triple
        );
        let _ = writeln!(out, "#include <stdbool.h>");
        let _ = writeln!(out, "#include <stdint.h>");
        let _ = writeln!(out);
        let _ = writeln!(out, "#ifdef __cplusplus");
        let _ = writeln!(out, "extern \"C\" {{");
        let _ = writeln!(out, "#endif");
        let _ = writeln!(out);
        for ty in &manifest.types {
            if ty.contains_handle {
                let _ = writeln!(out, "/* opaque handle-bearing type */");
            }
            let _ = writeln!(out, "{}", ty.decl);
        }
        if !manifest.types.is_empty() {
            let _ = writeln!(out);
        }
        for func in &manifest.functions {
            let params = if func.params.is_empty() {
                "void".to_owned()
            } else {
                func.params
                    .iter()
                    .map(|p| format!("{} {}", p.c_type, p.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let _ = writeln!(out, "{} {}({});", func.return_type, func.symbol, params);
        }
        let _ = writeln!(out);
        let _ = writeln!(out, "#ifdef __cplusplus");
        let _ = writeln!(out, "}}");
        let _ = writeln!(out, "#endif");
        let _ = writeln!(out);
        let _ = writeln!(out, "#endif /* {} */", manifest.include_guard);
        out
    }

    /// Canonical handle-reachability predicate reused by header emission and boundary checks.
    pub fn type_reaches_handle<T: Copy + Ord>(
        root: T,
        visited: &mut std::collections::BTreeSet<T>,
        is_direct_handle: impl Fn(T) -> bool + Copy,
        children: impl Fn(T) -> Vec<T> + Copy,
    ) -> bool {
        if !visited.insert(root) {
            return false;
        }
        if is_direct_handle(root) {
            return true;
        }
        children(root)
            .into_iter()
            .any(|c| type_reaches_handle(c, visited, is_direct_handle, children))
    }
}
pub mod target;

pub use classify::{
    AbiClass, AbiError, AbiPlan, ArgPassMode, FieldLayout, ScalarAbiKind, TypeLayout,
    classify_aggregate,
};
pub use header::{
    AbiHeaderFunc, AbiHeaderManifest, AbiHeaderParam, AbiHeaderType, emit_c_header,
    type_reaches_handle,
};
pub use target::{
    ABI_ID, ABI_VERSION, AbiCodegenProfile, AbiTarget, CcId, MAX_SYMBOL_LEN,
    SUPPORTED_TARGET_TRIPLES, TargetSpec, abi_codegen_profile, abi_target, is_valid_c_symbol,
    reserved_export_prefix,
};
