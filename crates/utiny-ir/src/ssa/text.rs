//! Deterministic human-readable text printer for SSA IR v3 modules.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::ssa::arena::{FuncId, GlobalId, SymbolRef, TypeId};
use crate::ssa::inst::{GepIndex, Inst, Term, VaOp};
use crate::ssa::module::{InlineHint, SsaModuleData, SymbolVisibility};
use crate::ssa::types::{FloatKind, SsaType, SsaTypeTable};

pub fn dump_ssa_module(module: &SsaModuleData) -> String {
    let mut name_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, ty) in module.types.iter() {
        if let SsaType::Struct {
            name: Some(name), ..
        } = ty
        {
            *name_counts.entry(name.as_str()).or_insert(0) += 1;
        }
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "module \"{}\" target \"{}\"",
        module.module_id, module.target_triple
    );
    for asm in &module.module_asm {
        let _ = writeln!(out, "module_asm {asm:?}");
    }
    for (id, g) in module.globals.iter() {
        let link = match g.linkage {
            crate::ssa::inst::Linkage::ExternWeak => "extern_weak".to_owned(),
            other => format!("{other:?}"),
        };
        let vis = match module.symbol_visibility(SymbolRef::Global(GlobalId(id))) {
            SymbolVisibility::Default => "",
            SymbolVisibility::Hidden => " hidden",
            SymbolVisibility::Protected => " protected",
        };
        let tls = if module.thread_local_globals.contains(&GlobalId(id)) {
            " thread_local"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "global @{} (g{id}) {link}{vis}{tls} {}",
            g.name,
            fmt_ty(&module.types, g.ty, &name_counts)
        );
    }
    for alias in &module.aliases {
        let link = match alias.linkage {
            crate::ssa::inst::Linkage::External => "external",
            crate::ssa::inst::Linkage::Weak => "weak",
            crate::ssa::inst::Linkage::Internal => "internal",
            crate::ssa::inst::Linkage::ExternDecl => "extern_decl",
            crate::ssa::inst::Linkage::ExternWeak => "extern_weak",
        };
        let vis = match module.alias_visibility(&alias.name) {
            SymbolVisibility::Default => "",
            SymbolVisibility::Hidden => " hidden",
            SymbolVisibility::Protected => " protected",
        };
        let target = match alias.target {
            SymbolRef::Func(fid) => format!("f{}", fid.0),
            SymbolRef::Global(gid) => format!("g{}", gid.0),
        };
        let _ = writeln!(out, "alias @{} = {link}{vis} {target}", alias.name);
    }
    if !module.used_symbols.is_empty() {
        let items = module
            .used_symbols
            .iter()
            .map(|s| match s {
                SymbolRef::Func(fid) => format!("f{}", fid.0),
                SymbolRef::Global(gid) => format!("g{}", gid.0),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "used [{items}]");
    }
    if !module.linker_used_symbols.is_empty() {
        let items = module
            .linker_used_symbols
            .iter()
            .map(|s| format!("@{s}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "linker_used [{items}]");
    }
    for (fid, f) in module.functions.iter() {
        let params = f
            .params
            .iter()
            .map(|p| {
                format!(
                    "{} %v{}: {}",
                    p.name,
                    p.value.0,
                    fmt_ty(&module.types, p.ty, &name_counts)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let link_prefix = match f.linkage {
            crate::ssa::inst::Linkage::ExternWeak => "extern_weak ",
            _ => "",
        };
        let vis_suffix = match module.symbol_visibility(SymbolRef::Func(FuncId(fid))) {
            SymbolVisibility::Default => "",
            SymbolVisibility::Hidden => " hidden",
            SymbolVisibility::Protected => " protected",
        };
        let nr_suffix = if f.is_noreturn { " noreturn" } else { "" };
        let inl_suffix = match f.inline_hint {
            InlineHint::None => "",
            InlineHint::NoInline => " noinline",
            InlineHint::AlwaysInline => " alwaysinline",
        };
        let _ = writeln!(
            out,
            "{link_prefix}func @{} (f{fid}) ({params}) -> {}{vis_suffix}{nr_suffix}{inl_suffix} {{",
            f.name,
            fmt_ty(&module.types, f.ret_ty, &name_counts)
        );
        for (bid, b) in f.blocks.iter() {
            let _ = writeln!(out, "  b{bid} ({}):", b.name);
            for node in &b.insts {
                let _ = write!(out, "    %v{} = ", node.result.0);
                write_inst(
                    &mut out,
                    &module.types,
                    node.result_ty,
                    &node.inst,
                    &name_counts,
                );
                out.push('\n');
            }
            let _ = write!(out, "    ");
            write_term(&mut out, &b.term);
            out.push('\n');
        }
        out.push_str("}\n");
    }
    out
}

fn fmt_ty(tt: &SsaTypeTable, ty: TypeId, name_counts: &BTreeMap<&str, usize>) -> String {
    match tt.get(ty) {
        Some(SsaType::Void) => "void".to_owned(),
        Some(SsaType::Int { bits }) => format!("i{bits}"),
        Some(SsaType::Float(FloatKind::F32)) => "f32".to_owned(),
        Some(SsaType::Float(FloatKind::F64)) => "f64".to_owned(),
        Some(SsaType::Float(FloatKind::F80)) => "f80".to_owned(),
        Some(SsaType::Ptr) => "ptr".to_owned(),
        Some(SsaType::Array { elem, len }) => {
            format!("[{len} x {}]", fmt_ty(tt, *elem, name_counts))
        }
        Some(SsaType::Struct {
            name: Some(name), ..
        }) => {
            if name_counts.get(name.as_str()).copied().unwrap_or(0) > 1 {
                format!("%{name}.t{}", ty.0)
            } else {
                format!("%{name}")
            }
        }
        Some(SsaType::Struct { name: None, .. }) => format!("struct#{}", ty.0),
        Some(SsaType::Func { ret, .. }) => {
            format!("fn(...) -> {}", fmt_ty(tt, *ret, name_counts))
        }
        None => format!("?t{}", ty.0),
    }
}

fn write_inst(
    out: &mut String,
    tt: &SsaTypeTable,
    res_ty: TypeId,
    inst: &Inst,
    name_counts: &BTreeMap<&str, usize>,
) {
    match inst {
        Inst::ConstInt { ty, value } => {
            let _ = write!(out, "const_int {} {value}", fmt_ty(tt, *ty, name_counts));
        }
        Inst::ConstFloat { ty, bits } => {
            if tt.float_bits(*ty) == Some(80) {
                let _ = write!(
                    out,
                    "const_float {} 0x{:020x}",
                    fmt_ty(tt, *ty, name_counts),
                    bits & ((1u128 << 80) - 1)
                );
            } else {
                let _ = write!(
                    out,
                    "const_float {} 0x{bits:x}",
                    fmt_ty(tt, *ty, name_counts)
                );
            }
        }
        Inst::ConstNull => out.push_str("const_null ptr"),
        Inst::ConstAddr { sym } => match sym {
            SymbolRef::Func(fid) => {
                let _ = write!(out, "const_addr f{}", fid.0);
            }
            SymbolRef::Global(gid) => {
                let _ = write!(out, "const_addr g{}", gid.0);
            }
        },
        Inst::BinOp { op, lhs, rhs } => {
            let _ = write!(
                out,
                "{op:?} {} %v{}, %v{}",
                fmt_ty(tt, res_ty, name_counts),
                lhs.0,
                rhs.0
            );
        }
        Inst::Phi { incoming } => {
            let edges = incoming
                .iter()
                .map(|(bb, val)| format!("[b{}: %v{}]", bb.0, val.0))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write!(out, "phi {} {edges}", fmt_ty(tt, res_ty, name_counts));
        }
        Inst::Gep { base, indices, .. } => {
            let idx = indices
                .iter()
                .map(|i| match i {
                    GepIndex::Field(n) => format!(".{n}"),
                    GepIndex::Elem(v) => format!("[%v{}]", v.0),
                })
                .collect::<Vec<_>>()
                .join("");
            let _ = write!(out, "gep %v{}{idx}", base.0);
        }
        Inst::Call { callee, args } => {
            let a = args
                .iter()
                .map(|v| format!("%v{}", v.0))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write!(out, "call f{}({a})", callee.0);
        }
        Inst::Alloca { ty, align, count } => {
            if let Some(c) = count {
                let _ = write!(
                    out,
                    "alloca {}, %v{}, align {align}",
                    fmt_ty(tt, *ty, name_counts),
                    c.0
                );
            } else {
                let _ = write!(
                    out,
                    "alloca {}, align {align}",
                    fmt_ty(tt, *ty, name_counts)
                );
            }
        }
        Inst::Memcpy {
            dst,
            src,
            len,
            volatile,
            allow_overlap,
        } => {
            let op = if *allow_overlap { "memmove" } else { "memcpy" };
            let _ = write!(
                out,
                "{op} %v{}, %v{}, %v{}, volatile={volatile}",
                dst.0, src.0, len.0
            );
        }
        Inst::VaCtl { op, ap, src } => match (op, src) {
            (VaOp::Start, _) => {
                let _ = write!(out, "va_start %v{}", ap.0);
            }
            (VaOp::End, _) => {
                let _ = write!(out, "va_end %v{}", ap.0);
            }
            (VaOp::Copy, Some(s)) => {
                let _ = write!(out, "va_copy %v{}, %v{}", ap.0, s.0);
            }
            (VaOp::Copy, None) => {
                let _ = write!(out, "va_copy %v{}, <none>", ap.0);
            }
        },
        Inst::VaArg { ap, ty } => {
            let _ = write!(out, "va_arg {} %v{}", fmt_ty(tt, *ty, name_counts), ap.0);
        }
        other => {
            let _ = write!(out, "{other:?}");
        }
    }
}

fn write_term(out: &mut String, term: &Term) {
    match term {
        Term::Br(bb) => {
            let _ = write!(out, "br b{}", bb.0);
        }
        Term::CondBr {
            cond,
            then_bb,
            else_bb,
        } => {
            let _ = write!(out, "cond_br %v{}, b{}, b{}", cond.0, then_bb.0, else_bb.0);
        }
        Term::Switch {
            scrutinee,
            default_bb,
            cases,
        } => {
            let _ = write!(
                out,
                "switch %v{} default b{} ({} cases)",
                scrutinee.0,
                default_bb.0,
                cases.len()
            );
        }
        Term::CallBr {
            result,
            normal,
            indirect,
            ..
        } => {
            let _ = write!(
                out,
                "callbr %v{} -> b{} ({} indirect)",
                result.0,
                normal.0,
                indirect.len()
            );
        }
        Term::Ret(Some(v)) => {
            let _ = write!(out, "ret %v{}", v.0);
        }
        Term::Ret(None) => out.push_str("ret void"),
        Term::Unreachable => out.push_str("unreachable"),
        Term::Trap(code) => {
            let _ = write!(out, "trap {code:?}");
        }
    }
}
