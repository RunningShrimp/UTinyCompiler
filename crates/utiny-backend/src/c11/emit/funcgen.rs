//! Function-body emission for the `c11-emit` backend.
//!
//! Layout of one emitted function: parameters are the first registers, every
//! other register is declared once at function scope initialized to zero
//! (function-scope declarations keep `goto` targets well-defined), fixed
//! allocas become `_Alignas(16)` byte arrays, phi temporaries are plain
//! variables written on incoming edges and read at the head of the phi block
//! (the two-phase copy itself lives in `control.rs`). The LIR entry block is
//! emitted first: the C body starts executing at the top, so the first
//! emitted block is the one entered by fall-through.

use std::collections::BTreeMap;

use utiny_lir::{LirFunction, LirInst, LirTerminator, LirType};

use super::control::{emit_phi_resolutions, emit_terminator, targeted_blocks};
use super::fnctx::FuncCtx;
use super::instgen::emit_inst;
use super::types::{c_type, zero_init};
use super::writer::Writer;
use utiny_core::diagnostic::Diagnostic;

/// The return type of a function: void, one scalar, or a struct of results.
pub enum ReturnType {
    Void,
    Scalar(LirType),
    Struct { name: String, tys: Vec<LirType> },
}

impl ReturnType {
    /// The C text of `RET NAME` for a definition or declaration.
    /// The visible (non-static) form for a C ABI export of an entry-less
    /// unlinked module; plain `decl_text` keeps every whole-program function
    /// static because the `int main` wrapper is the only required symbol.
    pub fn decl_text_visible(&self, name: &str) -> String {
        match self {
            Self::Void => format!("void {name}"),
            Self::Scalar(t) => format!("{} {name}", c_type(*t)),
            Self::Struct { name: sname, .. } => format!("{sname} {name}"),
        }
    }

    pub fn decl_text(&self, name: &str) -> String {
        match self {
            Self::Void => format!("static void {name}"),
            Self::Scalar(t) => format!("static {} {name}", c_type(*t)),
            Self::Struct { name: sname, .. } => format!("static {sname} {name}"),
        }
    }

    /// The `typedef struct { ... } utiny_ret_N;` of a multi-result function.
    pub fn typedef_text(&self) -> Option<String> {
        let Self::Struct { name, tys } = self else {
            return None;
        };
        let fields: Vec<String> = tys
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{} f{i};", c_type(*t)))
            .collect();
        Some(format!("typedef struct {{ {} }} {name};", fields.join(" ")))
    }
}

pub fn return_type(idx: usize, results: &[LirType]) -> ReturnType {
    match results.len() {
        0 => ReturnType::Void,
        1 => ReturnType::Scalar(results[0]),
        _ => ReturnType::Struct {
            name: format!("utiny_ret_{idx}"),
            tys: results.to_vec(),
        },
    }
}

fn params_text(f: &LirFunction) -> String {
    let tail = if super::types::is_variadic_fn(f) {
        ", ..."
    } else {
        ""
    };
    if f.params.is_empty() {
        return if tail.is_empty() {
            "void".to_owned()
        } else {
            "...".to_owned()
        };
    }
    f.params
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{} v{i}", c_type(*t)))
        .collect::<Vec<_>>()
        .join(", ")
        + tail
}

/// The full emission of one function definition. `cname` is the emitted C
/// name (positional for whole programs, the LIR name for exported functions of
/// an entry-less unlinked module, N-01) and `storage` prefixes the definition
/// (`"static "` keeps a module-internal helper out of the object symbol table).
#[allow(clippy::too_many_arguments)]
pub fn emit_function_body(
    w: &mut Writer,
    functions: &[LirFunction],
    idx: usize,
    ctx: &FuncCtx,
    index: &BTreeMap<&str, usize>,
    names: &[String],
    safety: bool,
    ret_ty: &ReturnType,
    lines: &BTreeMap<String, utiny_core::diagnostic::LineIndex>,
    sources: &BTreeMap<String, String>,
    anchor: &mut Option<(String, usize)>,
    cname: &str,
    visible: bool,
) -> Result<(), Box<Diagnostic>> {
    let f = &functions[idx];

    w.raw("");
    w.raw(&format!("/* LIR function: {} */", f.name));
    let defn = if visible {
        ret_ty.decl_text_visible(cname)
    } else {
        ret_ty.decl_text(cname)
    };
    w.open(&format!("{defn}({}) {{", params_text(f)));
    emit_local_decls(w, ctx);
    emit_phi_temp_decls(w, ctx);
    if ctx.has_dyn_alloca {
        w.line("struct utiny_alloca_rec *utiny_dyn = NULL;");
    }
    let targeted = targeted_blocks(f);
    let aliases = super::asm_goto::asm_goto_aliases(f);
    // Entry block first (see module docs); the rest keep their slice order.
    // `sort_by_key` is stable, so equal keys preserve `f.blocks` order.
    let mut blocks: Vec<&utiny_lir::LirBlock> = f.blocks.iter().collect();
    blocks.sort_by_key(|b| if b.id == f.entry { 0 } else { 1 });
    for block in blocks {
        emit_line_anchor(w, block, lines, sources, anchor);
        if targeted.contains(&block.id) {
            w.raw(&format!("utiny_bb{}: ;", block.id));
        }
        if let Some(names) = aliases.get(&block.id) {
            for name in names {
                w.raw(&format!("{name}: ;"));
            }
        }
        emit_phi_resolutions(w, block);
        let goto_labels = match &block.terminator {
            LirTerminator::AsmGoto { labels, .. } => Some(labels.as_slice()),
            _ => None,
        };
        for inst in &block.insts {
            if matches!(inst, LirInst::Phi { .. }) {
                continue;
            }
            if let Some(labels) = goto_labels {
                if matches!(inst, LirInst::Asm { .. }) {
                    super::asm_inst::emit_asm_goto(w, safety, inst, labels);
                    continue;
                }
            }
            emit_inst(w, &f.name, ctx, index, names, safety, inst)?;
        }
        emit_terminator(w, ctx, ret_ty, f, block)?;
    }
    w.close("}");
    Ok(())
}

fn emit_local_decls(w: &mut Writer, ctx: &FuncCtx) {
    for (r, ty) in &ctx.reg_ty {
        if *r < ctx.params_len {
            continue;
        }
        w.line(&format!(
            "{c} v{r} = {z};",
            c = c_type(*ty),
            z = zero_init(*ty)
        ));
    }
    for a in &ctx.fixed_allocas {
        w.line(&format!(
            "_Alignas(16) uint8_t utiny_s{}[{}];",
            a.dst.0, a.bytes
        ));
    }
}

fn emit_phi_temp_decls(w: &mut Writer, ctx: &FuncCtx) {
    for p in &ctx.phi_temps {
        w.line(&format!(
            "{} utiny_ph{} = {};",
            c_type(p.ty),
            p.dst.0,
            zero_init(p.ty)
        ));
    }
}

/// Emits a `#line N "file"` anchor when the block carries a source span that
/// resolves against `CodegenOptions.sources` and differs from the previous
/// anchor. A wrong anchor is worse than no anchor, so any resolution failure
/// (unknown file, offset past the source) silently keeps the previous state.
fn emit_line_anchor(
    w: &mut Writer,
    block: &utiny_lir::LirBlock,
    lines: &BTreeMap<String, utiny_core::diagnostic::LineIndex>,
    sources: &BTreeMap<String, String>,
    anchor: &mut Option<(String, usize)>,
) {
    let Some(span) = &block.source else {
        return;
    };
    let Some(src) = sources.get(&span.file) else {
        return;
    };
    let Some(index) = lines.get(&span.file) else {
        return;
    };
    let end = span.end.max(span.start);
    let loc = index.location(src, span.start, end);
    if anchor.as_ref() != Some(&(span.file.clone(), loc.line)) {
        w.raw(&format!(
            "#line {} {}",
            loc.line,
            super::asm_inst::c_quote(&span.file)
        ));
        *anchor = Some((span.file.clone(), loc.line));
    }
}
