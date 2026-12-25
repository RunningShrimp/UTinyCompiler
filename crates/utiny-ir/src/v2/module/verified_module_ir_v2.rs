use super::module_artifact::mod_err;
use super::*;
use crate::v2::is_globals_init_linked_name;
use crate::v2::module::verify_exports::{check_export_surface, check_export_unwind_surface};
use std::collections::BTreeSet;
use utiny_core::diagnostic::Diagnostic;

/// D1: a reserved synthetic globals initializer name is not a user-definable
/// function name; the message names the function and the invariant reason.
fn reserved_init_err(name: &str, detail: &str) -> Box<Diagnostic> {
    mod_err(
        "E-MOD-FORMAT",
        &format!(
            "function \"{name}\" is a reserved synthetic globals initializer name; user code may not define it ({detail})"
        ),
    )
}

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
    let init_set: BTreeSet<usize> = module.init_functions.iter().copied().collect();
    for &init_idx in &module.init_functions {
        let Some(f) = module.functions.get(init_idx) else {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "init_functions index out of bounds",
            ));
        };
        if !is_globals_init_linked_name(&f.name) {
            return Err(reserved_init_err(
                &f.name,
                "init_functions entry does not use the reserved name",
            ));
        }
        if !f.params.is_empty() || !f.results.is_empty() {
            return Err(reserved_init_err(
                &f.name,
                "init function must have no parameters or return values",
            ));
        }
    }
    // D1 invariant (narrowed in r18-c98): only a whole function name that is
    // a reserved synthetic initializer name (strict or one linker prefix
    // `__m<digits>_`) must be an `init_functions` entry. Namespaced frontend
    // names (`module:fn`, `module::fn`, `module::Type::fn`) cannot collide
    // with the linked synthetic name.
    for (idx, f) in module.functions.iter().enumerate() {
        let reserved = is_globals_init_linked_name(&f.name);
        let exact_listed = reserved && init_set.contains(&idx);
        if reserved && !exact_listed {
            return Err(reserved_init_err(
                &f.name,
                "not registered in init_functions",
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
