//! GNU extended inline assembly emission (`LirInst::Asm`), printed verbatim
//! into the C stream for the c11-native/0.5 profile.

use utiny_lir::{LirAsmOperand, LirInst};

use super::arith::emit_trap;
use super::types::c_type;
use super::writer::Writer;

/// GNU extended inline assembly, printed verbatim into the C stream. Output
/// operands and exact-`"m"` inputs carry pointer registers to the object's
/// storage, so the emitter dereferences them with the operand's pointee type
/// (`*(T *)vR`); other inputs carry value registers and pass through as plain
/// locals. Aggregate memory operands print `*(unsigned char (*)[n])vR` for
/// both directions, so the whole object reaches the assembler with its exact
/// byte size. Named operands print `[name] ` before their constraint; the
/// template and clobbers are emitted as escaped C string literals, and
/// operand references stay the user's `%[name]` / `%N` forms.
///
/// Every emitted output is a `*(T *)vN` dereference (aggregates are cast
/// dereferences too), so the downstream compiler keeps the pointee address in
/// a register that memory operands still need. In a multi-instruction
/// template an unbound `"="` output without `&` may reuse that register and
/// clobber it before a later instruction uses it (a15: `[t] "=r"(got),
/// [out] "=m"(s) : [in] "m"(s)` with `movzbl %[in], %[t]` then
/// `movb $0x77, 1%[out]` segfaults). A single x86 instruction reads all its
/// source operands (including memory base registers) before writing its
/// destination, so it has no early-clobber hazard: only multi-instruction
/// templates (a newline or `;` in the decoded template) add `&` to unbound
/// `=` outputs; single-instruction templates keep r18's text, since adding
/// `&` there exhausts registers for legal programs with many register
/// outputs. Outputs tied to an input by `"0"` or a fixed register letter
/// (`"=a"` with `"a"`) keep their text.
///
/// With `safety` on, every operand rendered as a dereference is checked
/// against NULL before the statement in the same shape `emit_load` uses
/// (`if ((vN) == NULL) { utiny_trap(...); }`), so a null memory operand traps
/// before the template can run. `safety` off emits no check and keeps the
/// text byte-identical to the pre-check emitter.
pub fn emit_asm(w: &mut Writer, safety: bool, inst: &LirInst) {
    emit_asm_core(w, safety, inst, None);
}

/// GNU `asm goto` form: the same template/operand/clobber rendering and null
/// safety checks as [`emit_asm`], with the `goto` keyword after the
/// qualifiers and the source-label table as the fifth colon section.
pub fn emit_asm_goto(w: &mut Writer, safety: bool, inst: &LirInst, labels: &[String]) {
    emit_asm_core(w, safety, inst, Some(labels));
}

fn emit_asm_core(w: &mut Writer, safety: bool, inst: &LirInst, goto_labels: Option<&[String]>) {
    let LirInst::Asm {
        template,
        volatile,
        operands,
        clobbers,
    } = inst
    else {
        return;
    };
    let mut output_slots = Vec::with_capacity(operands.len());
    let mut output_count = 0usize;
    let mut has_deref_operand = false;
    for op in operands {
        if constraint_is_output(&op.constraint) {
            output_slots.push(Some(output_count));
            output_count += 1;
        } else {
            output_slots.push(None);
        }
        has_deref_operand |= op.is_deref_operand();
    }
    let mut outputs = Vec::new();
    let mut inputs = Vec::new();
    let multi_instruction = template_is_multi_instruction(template);
    for (index, op) in operands.iter().enumerate() {
        let name = op
            .name
            .as_deref()
            .map(|name| format!("[{name}] "))
            .unwrap_or_default();
        let is_output = output_slots[index].is_some();
        let constraint = match output_slots[index] {
            Some(slot)
                if has_deref_operand
                    && multi_instruction
                    && !output_is_bound(slot, op, operands) =>
            {
                add_early_clobber(&op.constraint)
            }
            _ => op.constraint.clone(),
        };
        let operand = if let Some(bytes) = op.aggregate_bytes {
            format!("*(unsigned char (*)[{bytes}])v{}", op.reg.0)
        } else if is_output || op.constraint == "m" {
            format!("*({} *)v{}", c_type(op.ty), op.reg.0)
        } else {
            format!("v{}", op.reg.0)
        };
        let rendered = format!("{name}{}({operand})", c_quote(&constraint));
        if is_output {
            outputs.push(rendered);
        } else {
            inputs.push(rendered);
        }
    }
    let mut parts = vec![c_quote(template)];
    if let Some(labels) = goto_labels {
        // `asm goto` always prints all five sections so the label table is
        // the fifth colon section (`template : out : in : clobber : labels`).
        parts.push(outputs.join(", "));
        parts.push(inputs.join(", "));
        parts.push(
            clobbers
                .iter()
                .map(|c| c_quote(c))
                .collect::<Vec<_>>()
                .join(", "),
        );
        parts.push(labels.join(", "));
    } else if !outputs.is_empty() || !inputs.is_empty() || !clobbers.is_empty() {
        // GNU extended asm keeps the output/input/clobber sections positional:
        // an input-only asm still needs its empty output list (`: : "a"(v)`).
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
    if safety {
        for op in operands {
            if op.is_deref_operand() {
                w.open(&format!("if ((v{}) == NULL) {{", op.reg.0));
                emit_trap(w, "E-VM-NULL-DEREF");
                w.close("}");
            }
        }
    }
    if goto_labels.is_some() {
        w.line(&format!("{keyword} goto({});", parts.join(" : ")));
    } else {
        w.line(&format!("{keyword}({});", parts.join(" : ")));
    }
}

/// Whether the decoded template holds more than one x86 instruction: a
/// newline (`\n` or `\r`) or a `;` separates instructions.
fn template_is_multi_instruction(template: &str) -> bool {
    template.contains('\n') || template.contains('\r') || template.contains(';')
}

/// An output constraint starts with `=` (write-only) or `+` (read-write),
/// ignoring leading whitespace.
fn constraint_is_output(constraint: &str) -> bool {
    let head = constraint.trim_start().as_bytes().first().copied();
    head == Some(b'=') || head == Some(b'+')
}

/// Whether output `slot` is tied to an input: either a numeric match
/// constraint (`"0"`) or the same fixed register letter (`"=a"` with `"a"`).
/// Generic constraints such as `"r"` or `"m"` do not tie an output to an
/// input, so they do not make the output bound.
fn output_is_bound(slot: usize, output: &LirAsmOperand, operands: &[LirAsmOperand]) -> bool {
    let output_letter = fixed_register_letter(
        output
            .constraint
            .trim()
            .strip_prefix('=')
            .unwrap_or(output.constraint.trim()),
    );
    operands
        .iter()
        .filter(|op| !constraint_is_output(&op.constraint))
        .any(|input| {
            let constraint = input.constraint.trim();
            if constraint.parse::<usize>().ok() == Some(slot) {
                return true;
            }
            let Some(output_letter) = output_letter else {
                return false;
            };
            let input_letter = constraint.strip_prefix('=').unwrap_or(constraint);
            fixed_register_letter(input_letter) == Some(output_letter)
        })
}

/// Fixed-register constraint letters on x86-64: only these tie an output and
/// an input to the same physical register implicitly.
fn fixed_register_letter(constraint: &str) -> Option<&str> {
    matches!(
        constraint,
        "a" | "b" | "c" | "d" | "S" | "D" | "A" | "t" | "u"
    )
    .then_some(constraint)
}

/// Inserts `&` after `=` in every alternative that lacks it. Read-write (`+`)
/// outputs and constraints starting with another modifier keep their text.
fn add_early_clobber(constraint: &str) -> String {
    if constraint.trim_start().starts_with('+') {
        return constraint.to_owned();
    }
    constraint
        .split(',')
        .map(|alternative| match alternative.strip_prefix('=') {
            Some(rest) if !alternative.contains('&') => format!("=&{rest}"),
            _ => alternative.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(",")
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
