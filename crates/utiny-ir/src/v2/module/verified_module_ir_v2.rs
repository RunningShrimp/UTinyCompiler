use super::module_artifact::mod_err;
use super::*;
use crate::v2::module::verify_exports::{check_export_surface, check_export_unwind_surface};

#[derive(Debug, Clone)]
pub struct VerifiedModuleIrV2 {
    module: ModuleIrV2,
}

impl VerifiedModuleIrV2 {
    pub fn module(&self) -> &ModuleIrV2 {
        &self.module
    }

    pub(super) fn into_module(self) -> ModuleIrV2 {
        self.module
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
