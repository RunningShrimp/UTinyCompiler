use super::*;

/// D2.3 `asm goto` invariants:
/// - the terminator's block holds exactly one `LirInst::Asm`;
/// - `targets` is non-empty and has one entry per source label;
/// - every target and the fallthrough block exist in the function.
pub(super) fn check_asm_goto(f: &LirFunction) -> DiagnosticResult<()> {
    for b in &f.blocks {
        let LirTerminator::AsmGoto {
            targets,
            labels,
            fallthrough,
        } = &b.terminator
        else {
            continue;
        };
        let asm_count = b
            .insts
            .iter()
            .filter(|inst| matches!(inst, LirInst::Asm { .. }))
            .count();
        if asm_count != 1 {
            return Err(err(
                "E-LIR-TYPE",
                format!(
                    "asm_goto block {} must contain exactly one asm instruction, found {asm_count}",
                    b.id
                ),
            ));
        }
        if targets.is_empty() || targets.len() != labels.len() {
            return Err(err(
                "E-LIR-TYPE",
                format!(
                    "asm_goto terminator in block {} needs a non-empty label table with one target per label ({} targets, {} labels)",
                    b.id,
                    targets.len(),
                    labels.len()
                ),
            ));
        }
        for &target in targets.iter().chain(std::iter::once(fallthrough)) {
            if f.block(target).is_none() {
                return Err(err(
                    "E-LIR-ENTRY",
                    format!(
                        "asm_goto terminator in block {} targets missing block {target}",
                        b.id
                    ),
                ));
            }
        }
    }
    Ok(())
}
