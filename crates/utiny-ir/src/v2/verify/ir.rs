use std::collections::BTreeSet;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{EntrySignaturePolicy, IrVersion, TARGET_VM64_V2, lookup_profile};

use super::block::verify_block_with_imports;
use super::function::{collect_locals, verify_initialization, verify_itables};
use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub fn verify_ir_v2(
    program: ProgramIrV2,
    language_profile: &str,
) -> DiagnosticResult<VerifiedIrV2> {
    if program.target != TARGET_VM64_V2 {
        return Err(Diagnostic::target_limitation(
            "E-IR-TARGET",
            "IR v2 target is not supported",
            "build the program for utiny-vm64-v2",
        ));
    }
    let Some(profile_desc) =
        lookup_profile(language_profile).filter(|desc| desc.ir_version == IrVersion::V2)
    else {
        return Err(invalid(
            "E-IR-PROFILE",
            "IR v2 requires a registered v2 language profile",
        ));
    };
    // asm-cpp/0.1 (FEAT-F-04, user ruling 2026-12-16): preprocess-only
    // assembly verifies as opaque units — no entry, no functions, no blocks.
    if profile_desc.entry_policy == EntrySignaturePolicy::AsmUnit {
        return super::ir_asm_unit::verify_asm_unit_program(program, language_profile);
    }
    if program.data_model_version != DATA_MODEL_VERSION
        || program.numeric_semantics_version != NUMERIC_SEMANTICS_VERSION
        || program.type_rules_version != TYPE_RULES_VERSION
    {
        return Err(invalid(
            "E-IR-DIGEST",
            "IR v2 metadata versions do not match the supported target model",
        ));
    }
    program.type_table.validate()?;
    if program.type_table_digest != program.type_table.digest()
        || program.aggregate_layout_digest != program.type_table.aggregate_layout_digest()
    {
        return Err(invalid(
            "E-IR-DIGEST",
            "IR v2 type table or aggregate layout digest mismatch",
        ));
    }

    let entry_fn = program
        .functions
        .first()
        .ok_or_else(|| invalid("E-IR-NO-ENTRY", "program contains no functions"))?;
    if entry_fn.name != "main" {
        return Err(invalid("E-IR-ENTRY", "entry function must be named main"));
    }
    // Hosted C programs (`c11-native/0.5`: Linux build tools, userland)
    // may declare the standard `main(int argc, char **argv[, ...])`.
    let hosted_c_args =
        language_profile == "c11-native/0.5" && matches!(entry_fn.params.len(), 2 | 3);
    if !entry_fn.params.is_empty() && !hosted_c_args {
        return Err(invalid(
            "E-IR-ENTRY-SIGNATURE",
            "main cannot have parameters",
        ));
    }
    match profile_desc.entry_policy {
        EntrySignaturePolicy::I32Return => {
            if entry_fn.results.len() != 1
                || !matches!(
                    program.type_table.get(entry_fn.results[0]),
                    Some(TypeKind::Int {
                        width: IntWidth::I32,
                        signed: true
                    })
                )
            {
                return Err(invalid(
                    "E-IR-ENTRY",
                    &format!("{language_profile} main must return int (i32)"),
                ));
            }
        }
        EntrySignaturePolicy::UnitReturn => {
            if !entry_fn.results.is_empty() {
                return Err(invalid(
                    "E-IR-ENTRY",
                    &format!("{language_profile} main must have no return values"),
                ));
            }
        }
        EntrySignaturePolicy::AnyScalarOrUnit => {
            if entry_fn.results.len() > 1 {
                return Err(invalid(
                    "E-IR-ENTRY",
                    &format!("{language_profile} main must return at most one scalar value"),
                ));
            }
            if let Some(&ret_ty) = entry_fn.results.first() {
                if !matches!(
                    program.type_table.get(ret_ty),
                    Some(TypeKind::Int { .. } | TypeKind::Float { .. } | TypeKind::Bool)
                ) {
                    return Err(invalid(
                        "E-IR-ENTRY",
                        "main return type must be scalar or unit",
                    ));
                }
            }
        }
        // asm-cpp/0.1 programs returned from `verify_asm_unit_program` above:
        // they never reach the entry-signature checks.
        EntrySignaturePolicy::AsmUnit => unreachable!("handled before the entry checks"),
    }

    verify_itables(&program.itables, &program.type_table, &program.functions)?;

    let mut names = BTreeSet::new();
    let mut local_counts = Vec::with_capacity(program.functions.len());
    // D1: the linker always prefixes synthetic init functions (`__m<idx>_`),
    // so an unprefixed strict reserved name can only be user code. Prefixed
    // reserved names are legitimate only in linker output (entry exported at
    // index 0) and must keep the empty synthetic signature.
    let linked_program = program.exports.get("main") == Some(&0);
    for func in &program.functions {
        if !names.insert(func.name.as_str()) {
            return Err(invalid("E-IR-FUNCTIONS", "function names must be unique"));
        }
        let strict_reserved = crate::v2::is_globals_init_name(&func.name);
        // r18-c98 D1: only the whole function name (strict, or one linker
        // `__m<digits>_` prefix stripped) can collide with the reserved
        // synthetic initializer after linking; namespace leaves are not
        // inspected.
        let linked_reserved = crate::v2::is_globals_init_linked_name(&func.name);
        let legitimate_linked = linked_program
            && linked_reserved
            && !strict_reserved
            && func.params.is_empty()
            && func.results.is_empty();
        if linked_reserved && !legitimate_linked {
            return Err(invalid(
                "E-IR-FUNCTIONS",
                &format!(
                    "function \"{}\" is a reserved synthetic globals initializer name; user code may not define it",
                    func.name
                ),
            ));
        }
        // Route C lazy stubs (design 2026-12-11 §3.2): a `__lazy:<key>` function
        // is a placeholder swapped for its side-table body by the VM on first
        // call. Verify the stub shape and its pairing instead of the body (the
        // body is verified when materialized).
        if let Some(key) = func.name.strip_prefix("__lazy:") {
            // RA-2 side-table split: an empty map means the bodies ship in a
            // companion `<artifact>.lazy` file; the driver re-attaches them
            // before materialization, which still fails closed on a missing
            // or mismatched body. With a non-empty map (legacy in-table
            // layout) the pairing stays verified here.
            if !program.lazy_functions.is_empty() {
                let body = program.lazy_functions.get(key).ok_or_else(|| {
                    invalid(
                        "E-IR-LAZY-STUB",
                        "lazy stub has no matching side-table body",
                    )
                })?;
                if body.name != key
                    || body.params.len() != func.params.len()
                    || body.results.len() != func.results.len()
                {
                    return Err(invalid(
                        "E-IR-LAZY-STUB",
                        "lazy stub signature does not match its side-table body",
                    ));
                }
            }
            if func.blocks.len() != 1
                || !func.blocks[0].instructions.is_empty()
                || !matches!(
                    &func.blocks[0].terminator,
                    TerminatorV2::Return { count: 0 }
                )
            {
                return Err(invalid(
                    "E-IR-LAZY-STUB",
                    "lazy stub must be a single empty block returning nothing",
                ));
            }
            local_counts.push(0usize);
            continue;
        }
        for &ret_ty in &func.results {
            require_non_unit_type(&program.type_table, ret_ty)?;
        }
        if func.entry >= func.blocks.len() {
            return Err(invalid(
                "E-IR-ENTRY-BLOCK",
                "entry does not refer to a block",
            ));
        }
        // Reachability is reported by `v2::analysis::ControlFlowGraph` but is
        // NOT a hard verify gate yet: existing frontends still emit dead blocks
        // (e.g. go1 block 9 in `query symbols` fixtures), so enforcing it here
        // would reject every currently-valid program. Wire it in once frontends
        // clean up unreachable blocks.
        let locals = collect_locals(func, &program.type_table)?;
        let mut effects = Vec::with_capacity(func.blocks.len());
        for (bidx, block) in func.blocks.iter().enumerate() {
            // Whole-program native-external imports (AC-NATIVE-07): when present,
            // `CallExtern` sites resolve against `extern_imports` (native library
            // symbols to be resolved by the downstream native linker) instead of
            // being forbidden as unlinked.
            let extern_imps: Vec<(Vec<TypeId>, Vec<TypeId>)> = program
                .extern_imports
                .iter()
                .map(|i| (i.params.clone(), i.results.clone()))
                .collect();
            let imps_ref = if extern_imps.is_empty() {
                None
            } else {
                Some(extern_imps.as_slice())
            };
            effects.push(
                verify_block_with_imports(
                    block,
                    func,
                    &locals,
                    &program.type_table,
                    &program.functions,
                    &program.itables,
                    imps_ref,
                )
                .map_err(|mut diag| {
                    diag.note.push(format!(
                        "in IR function `{}` block #{bidx} (insts={}, term={:?})",
                        func.name,
                        block.instructions.len(),
                        block.terminator
                    ));
                    diag
                })?,
            );
        }
        verify_initialization(func, &effects)?;
        local_counts.push(locals.len());
    }

    Ok(VerifiedIrV2 {
        program,
        local_counts,
        language_profile: language_profile.to_owned(),
    })
}
