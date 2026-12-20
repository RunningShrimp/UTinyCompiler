//! GNU extended inline assembly emission (`LirInst::Asm`), printed verbatim
//! into the C stream for the c11-native/0.5 profile.

use utiny_lir::LirInst;

use super::types::c_type;
use super::writer::Writer;

/// GNU extended inline assembly, printed verbatim into the C stream. Output
/// operands carry pointer registers the asm writes through, so the emitter
/// dereferences them with the operand's pointee type; input operands carry
/// value registers and pass through as plain locals. The template passes
/// through with C string escaping only; operand references stay the user's
/// `%[name]` / `%N` forms and clobbers list verbatim.
pub fn emit_asm(w: &mut Writer, inst: &LirInst) {
    let LirInst::Asm {
        template,
        volatile,
        operands,
        clobbers,
    } = inst
    else {
        return;
    };
    let mut outputs = Vec::new();
    let mut inputs = Vec::new();
    for op in operands {
        let head = op.constraint.trim_start().as_bytes().first().copied();
        if head == Some(b'=') || head == Some(b'+') {
            outputs.push(format!(
                "{}(*({} *)v{})",
                c_quote(&op.constraint),
                c_type(op.ty),
                op.reg.0
            ));
        } else {
            inputs.push(format!("{}(v{})", c_quote(&op.constraint), op.reg.0));
        }
    }
    let mut parts = vec![c_quote(template)];
    // GNU extended asm keeps the output/input/clobber sections positional:
    // an input-only asm still needs its empty output list (`: : "a"(v)`).
    if !outputs.is_empty() || !inputs.is_empty() || !clobbers.is_empty() {
        parts.push(outputs.join(", "));
        if !inputs.is_empty() || !clobbers.is_empty() {
            parts.push(inputs.join(", "));
        }
        if !clobbers.is_empty() {
            parts.push(
                clobbers
                    .iter()
                    .map(|c| c_quote(c))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
    }
    let keyword = if *volatile {
        "__asm__ __volatile__"
    } else {
        "__asm__"
    };
    w.line(&format!("{keyword}({});", parts.join(" : ")));
}

/// A C string literal with the two escapes C requires inside string literals.
fn c_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}
