use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_terminator(
        &mut self,
        term: &TerminatorV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<LirTerminator> {
        Ok(match term {
            TerminatorV2::Return { count } => {
                if let Some(sret_ty) = self.sret {
                    if *count != 1 {
                        return Err(super::support::unsupported_inst(format!(
                            "aggregate-returning function has a return of {count} values"
                        )));
                    }
                    let value = self.pop(stack, "Return")?;
                    let size = self.size_of(sret_ty)?;
                    self.memcpy(Reg(0), value.reg, size);
                    return Ok(LirTerminator::Return(Vec::new()));
                }
                let mut regs = Vec::with_capacity(*count);
                for _ in 0..*count {
                    regs.push(self.pop(stack, "Return")?.reg);
                }
                regs.reverse();
                LirTerminator::Return(regs)
            }
            TerminatorV2::Jump { target } => LirTerminator::Jump(*target),
            TerminatorV2::Branch { if_true, if_false } => {
                let c = self.pop(stack, "Branch")?;
                let cond = self.ensure_bool(c)?;
                LirTerminator::Branch {
                    cond,
                    if_true: *if_true,
                    if_false: *if_false,
                }
            }
            TerminatorV2::AsmGoto {
                targets,
                labels,
                fallthrough,
            } => {
                for label in labels {
                    if is_generated_block_label(label) {
                        return Err(Diagnostic::ir_invalid(
                            "E-C11-ASM-GOTO",
                            "lower",
                            format!(
                                "`asm goto` label `{label}` collides with the generated block label `utiny_bb<N>`"
                            ),
                            "rename the `asm goto` label so it does not match `utiny_bb<digits>`",
                        ));
                    }
                }
                // IR block indices and LIR block ids are 1:1: the lowering
                // walks `f.blocks` with `cur_id = bidx` (lower/program.rs).
                LirTerminator::AsmGoto {
                    targets: targets.clone(),
                    labels: labels.clone(),
                    fallthrough: *fallthrough,
                }
            }
        })
    }
}

/// True for a label shaped like the C emitter's generated block labels:
/// `utiny_bb` followed by one or more ASCII digits. C gives labels their own
/// namespace, so only this shape can collide with `utiny_bbN`.
fn is_generated_block_label(label: &str) -> bool {
    label
        .strip_prefix("utiny_bb")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}
