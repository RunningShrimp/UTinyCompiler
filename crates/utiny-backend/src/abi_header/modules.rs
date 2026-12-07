use super::*;
use utiny_ir::v2::ExportFunc;

/// Canonical header parts of one verified module.
///
/// Typedefs are keyed by their canonical name (a signature hash), prototypes by
/// export symbol; both maps therefore merge across modules without reordering.
pub(super) struct HeaderParts {
    pub(super) typedefs: BTreeMap<String, String>,
    pub(super) prototypes: BTreeMap<String, String>,
}

/// Validates every public export of one module and renders its header parts.
pub(super) fn collect_module(module: &VerifiedModuleIrV2) -> DiagnosticResult<HeaderParts> {
    let m = module.module();
    let table = &m.local_type_table;
    let mut public: Vec<&ExportFunc> = m
        .exports
        .iter()
        .filter(|e| e.is_public && !e.is_hidden)
        .collect();
    public.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    let mut fn_types: BTreeMap<String, TypeId> = BTreeMap::new();
    for export in &public {
        validate_symbol(&export.symbol)?;
        for &param in &export.params {
            type_key(table, param, Position::Param, &mut fn_types)?;
        }
        match export.results.as_slice() {
            [] => {}
            [result] => {
                type_key(table, *result, Position::Result, &mut fn_types)?;
            }
            _ => {
                return Err(abi_error(
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "public export {:?} returns {} values; a C prototype has exactly one result (ABI-CC-06)",
                        export.symbol,
                        export.results.len()
                    ),
                    "return one value and pass the rest through pointer parameters",
                ));
            }
        }
    }
    for pair in public.windows(2) {
        if pair[0].symbol == pair[1].symbol {
            return Err(abi_error(
                "E-ABI-SYMBOL-INVALID",
                format!(
                    "public export symbol {:?} is exported twice (ABI-SYM-06)",
                    pair[0].symbol
                ),
                "give each public export a unique symbol",
            ));
        }
    }
    let fn_names: BTreeMap<TypeId, String> = fn_types
        .iter()
        .map(|(key, &ty)| (ty, render::fn_name(key)))
        .collect();
    let mut typedefs = BTreeMap::new();
    for (&ty, name) in &fn_names {
        typedefs.insert(name.clone(), render::typedef_line(table, &fn_names, ty)?);
    }
    let mut prototypes = BTreeMap::new();
    for export in &public {
        prototypes.insert(
            export.symbol.clone(),
            render::prototype_line(table, &fn_names, export)?,
        );
    }
    Ok(HeaderParts {
        typedefs,
        prototypes,
    })
}

/// Merges every verified module's public exports into one deterministic header.
///
/// The per-module type tables never meet: typedef identity is the signature
/// hash, and prototypes are ordered by symbol. A symbol exported by two modules
/// is an ABI-SYM-06 collision and becomes E-ABI-SYMBOL-INVALID.
pub fn emit_abi_header_for_modules(modules: &[VerifiedModuleIrV2]) -> DiagnosticResult<String> {
    let mut typedefs: BTreeMap<String, String> = BTreeMap::new();
    let mut prototypes: BTreeMap<String, String> = BTreeMap::new();
    for module in modules {
        let parts = collect_module(module)?;
        typedefs.extend(parts.typedefs);
        for (symbol, line) in parts.prototypes {
            if prototypes.insert(symbol.clone(), line).is_some() {
                return Err(abi_error(
                    "E-ABI-SYMBOL-INVALID",
                    format!(
                        "public export symbol {symbol:?} is exported by more than one module (ABI-SYM-06)"
                    ),
                    "give each public export a unique symbol",
                ));
            }
        }
    }
    Ok(render::render_header(&typedefs, &prototypes))
}
