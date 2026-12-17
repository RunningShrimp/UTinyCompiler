use super::run_function_v2::run_function_v2;
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmExecResult {
    pub values: Vec<VmValue>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub fn execute_v2(program: &VerifiedIrV2, limits: RunLimitsV2) -> DiagnosticResult<Vec<VmValue>> {
    refuse_asm_units(program)?;
    crate::v2::materialize::ensure_materialized(program.program())?;
    Ok(run_function_v2(program, 0, &[], limits)?.values)
}

pub fn execute_v2_with_output(
    program: &VerifiedIrV2,
    limits: RunLimitsV2,
) -> DiagnosticResult<VmExecResult> {
    refuse_asm_units(program)?;
    crate::v2::materialize::ensure_materialized(program.program())?;
    run_function_v2(program, 0, &[], limits)
}

/// asm-cpp/0.1 (FEAT-F-04, user ruling 2026-12-16): a preprocess-only
/// assembly program has no executable semantics — the deterministic VM
/// refuses it with the structured inline-assembly code.
fn refuse_asm_units(program: &VerifiedIrV2) -> DiagnosticResult<()> {
    if !program.program().asm_units.is_empty() {
        return Err(Diagnostic::project_config(
            "E-VM-ASM",
            "the VM cannot execute a preprocess-only assembly program",
            "assemble it downstream: `utiny build --target native --backend asm-emit --emit obj`",
        ));
    }
    Ok(())
}

pub fn execute_v2_function(
    program: &VerifiedIrV2,
    name: &str,
    arguments: &[VmValue],
    limits: RunLimitsV2,
) -> DiagnosticResult<Vec<VmValue>> {
    crate::v2::materialize::ensure_materialized(program.program())?;
    Ok(execute_v2_function_with_output(program, name, arguments, limits)?.values)
}

pub fn execute_v2_function_with_output(
    program: &VerifiedIrV2,
    name: &str,
    arguments: &[VmValue],
    limits: RunLimitsV2,
) -> DiagnosticResult<VmExecResult> {
    crate::v2::materialize::ensure_materialized(program.program())?;
    let (entry, func) = program
        .program()
        .functions
        .iter()
        .enumerate()
        .find(|(_, f)| f.name == name)
        .ok_or_else(|| {
            Diagnostic::project_config(
                "E-VM-FUNCTION",
                format!("program has no function named {name}"),
                "select a function defined in the verified IR v2 program",
            )
        })?;
    let table = &program.program().type_table;
    if func.params.len() != arguments.len()
        || !func
            .params
            .iter()
            .zip(arguments)
            .all(|(param_ty, arg)| arg.matches_type_in(table, *param_ty))
    {
        return Err(Diagnostic::project_config(
            "E-VM-ARGUMENTS",
            format!("arguments do not match the signature of {name}"),
            "supply one value of the declared type per parameter",
        ));
    }
    run_function_v2(program, entry, arguments, limits)
}
