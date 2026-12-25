//! `asm goto` support for the `c11-emit` backend: pre-emission validation of
//! the phi restriction and the source-label alias table printed next to the
//! generated block labels.

use std::collections::BTreeMap;

use utiny_core::diagnostic::Diagnostic;
use utiny_lir::{LirFunction, LirInst, LirTerminator};

use crate::spi::native_codegen_error;

/// Refuses an `asm goto` whose target or fallthrough block carries a phi:
/// the asm jump lands on the block label directly, so there is no edge place
/// to write different phi temporaries for each label.
pub fn validate_asm_goto(functions: &[LirFunction]) -> Result<(), Box<Diagnostic>> {
    for f in functions {
        for block in &f.blocks {
            let LirTerminator::AsmGoto {
                targets,
                fallthrough,
                ..
            } = &block.terminator
            else {
                continue;
            };
            for &target in targets {
                check_no_phi(f, target, "target")?;
            }
            check_no_phi(f, *fallthrough, "fallthrough")?;
        }
    }
    Ok(())
}

fn check_no_phi(f: &LirFunction, id: usize, role: &str) -> Result<(), Box<Diagnostic>> {
    let Some(block) = f.blocks.iter().find(|b| b.id == id) else {
        return Err(asm_goto_error(&format!(
            "asm goto {role} block {id} in function `{}` does not exist",
            f.name
        )));
    };
    if block
        .insts
        .iter()
        .any(|inst| matches!(inst, LirInst::Phi { .. }))
    {
        return Err(asm_goto_error(&format!(
            "asm goto {role} block {id} in function `{}` contains a phi; phi copies cannot be placed on the asm jump edge",
            f.name
        )));
    }
    Ok(())
}

/// The source labels targeted per block, in first-seen order, deduplicated:
/// a label shared by several asm gotos is printed once at its block.
pub fn asm_goto_aliases(f: &LirFunction) -> BTreeMap<usize, Vec<String>> {
    let mut aliases: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for block in &f.blocks {
        let LirTerminator::AsmGoto {
            targets, labels, ..
        } = &block.terminator
        else {
            continue;
        };
        for (target, label) in targets.iter().zip(labels) {
            let names = aliases.entry(*target).or_default();
            if !names.contains(label) {
                names.push(label.clone());
            }
        }
    }
    aliases
}

fn asm_goto_error(message: &str) -> Box<Diagnostic> {
    native_codegen_error(
        "E-C11-ASM-GOTO",
        message.to_owned(),
        "make the asm goto target and fallthrough blocks simple blocks without phi nodes",
    )
}
