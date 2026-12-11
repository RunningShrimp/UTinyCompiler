use super::run_function_v2::run_function_v2;
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmExecResult {
    pub values: Vec<VmValue>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub fn execute_v2(program: &VerifiedIrV2, limits: RunLimitsV2) -> DiagnosticResult<Vec<VmValue>> {
    crate::v2::materialize::ensure_materialized(program.program())?;
    Ok(run_function_v2(program, 0, &[], limits)?.values)
}

pub fn execute_v2_with_output(
    program: &VerifiedIrV2,
    limits: RunLimitsV2,
) -> DiagnosticResult<VmExecResult> {
    crate::v2::materialize::ensure_materialized(program.program())?;
    run_function_v2(program, 0, &[], limits)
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
