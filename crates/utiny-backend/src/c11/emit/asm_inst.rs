//! GNU extended inline assembly emission (`LirInst::Asm`), printed verbatim
//! into the C stream for the c11-native/0.5 profile.

use utiny_lir::LirInst;

use super::types::c_type;
use super::writer::Writer;

/// GNU extended inline assembly, printed verbatim into the C stream. Output
/// operands carry pointer registers the asm writes through, so the emitter
/// dereferences them with the operand's pointee type; input operands carry
/// value registers and pass through as plain locals. Aggregate memory
/// operands print `*(unsigned char (*)[n])vR` for both directions, so the
/// whole object reaches the assembler with its exact byte size. Named
/// operands print `[name] ` before their constraint; the template and
/// clobbers are emitted as escaped C string literals, and operand references
/// stay the user's `%[name]` / `%N` forms.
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
        let name = op
            .name
            .as_deref()
            .map(|name| format!("[{name}] "))
            .unwrap_or_default();
        let head = op.constraint.trim_start().as_bytes().first().copied();
        let is_output = head == Some(b'=') || head == Some(b'+');
        let operand = if let Some(bytes) = op.aggregate_bytes {
            format!("*(unsigned char (*)[{bytes}])v{}", op.reg.0)
        } else if is_output {
            format!("*({} *)v{}", c_type(op.ty), op.reg.0)
        } else {
            format!("v{}", op.reg.0)
        };
        let rendered = format!("{name}{}({operand})", c_quote(&op.constraint));
        if is_output {
            outputs.push(rendered);
        } else {
            inputs.push(rendered);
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

/// A C string literal for `s`, escaping every byte that cannot appear
/// literally inside one: `\\`, `\"` and `\?` keep their C meaning, `\n \r \t
/// \b \f \v` use their short escapes, and other non-printable bytes use a
/// three-digit octal escape (so a following hex digit is not swallowed the
/// way `\x` would). Every `?` is escaped so the generated text can never
/// contain a trigraph: the downstream compiler is fixed at `-std=c11`, whose
/// translation phase 1 would otherwise turn `??=` into `#` and `??/` into
/// `\` (splicing the next escape into the template).
pub(super) fn c_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for &byte in s.as_bytes() {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'?' => out.push_str("\\?"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            0x0b => out.push_str("\\v"),
            0x20..=0x7e => out.push(byte as char),
            _ => out.push_str(&format!("\\{byte:03o}")),
        }
    }
    out.push('"');
    out
}
