//! Per-instruction lowering for the `c11-emit` backend (everything that is
//! not arithmetic/comparison/cast (`arith.rs`), a call (`call.rs`), memory
//! access (`memory_inst.rs`) or inline assembly (`asm_inst.rs`).

use std::collections::BTreeMap;

use utiny_lir::{LirInst, LirType};

use super::arith::{emit_binop, emit_cmp, emit_unop};
use super::asm_inst::emit_asm;
use super::call::emit_call;
use super::cast::emit_cast;
use super::fnctx::FuncCtx;
use super::memory_inst::{emit_alloca, emit_memory};
use super::writer::Writer;
use crate::c11::emit::analysis::unsupported;
use crate::c11::emit::types::{c_type, is_signed, mask_bits, sext_bits};
use utiny_core::diagnostic::Diagnostic;

/// The C spelling of an integer constant for `ty`, decimal, masking first.
fn const_int_text(ty: LirType, bits: u64) -> String {
    let masked = mask_bits(ty, bits);
    if is_signed(ty) {
        let v = sext_bits(ty, bits);
        if ty == LirType::I64 && v == i64::MIN {
            return "(int64_t)(-9223372036854775807LL - 1)".to_owned();
        }
        let suffix = if ty == LirType::I64 { "LL" } else { "" };
        return format!("({}){}{}", c_type(ty), v, suffix);
    }
    let suffix = match ty {
        LirType::U64 => "ULL",
        LirType::U32 => "u",
        _ => "",
    };
    format!("({}){}{}", c_type(ty), masked, suffix)
}

/// Lowers one non-terminator instruction into the current block.
pub fn emit_inst(
    w: &mut Writer,
    fn_name: &str,
    ctx: &FuncCtx,
    index: &BTreeMap<&str, usize>,
    names: &[String],
    safety: bool,
    inst: &LirInst,
) -> Result<(), Box<Diagnostic>> {
    match inst {
        LirInst::ConstInt { .. } | LirInst::ConstBool { .. } | LirInst::ConstFloat { .. } => {
            emit_const(w, inst);
        }
        LirInst::BinOp {
            dst,
            op,
            ty,
            lhs,
            rhs,
            checked,
        } => {
            emit_binop(
                w,
                fn_name,
                safety,
                ctx.freestanding,
                dst.0,
                *op,
                *ty,
                lhs.0,
                rhs.0,
                *checked,
            )?;
        }
        LirInst::UnOp {
            dst,
            op,
            ty,
            src,
            checked,
        } => emit_unop(w, fn_name, safety, dst.0, *op, *ty, src.0, *checked)?,
        LirInst::Cmp {
            dst, op, lhs, rhs, ..
        } => emit_cmp(w, dst.0, *op, lhs.0, rhs.0),
        LirInst::Cast {
            dst,
            kind,
            from,
            to,
            src,
        } => emit_cast(
            w,
            fn_name,
            safety,
            ctx.freestanding,
            dst.0,
            *kind,
            *from,
            *to,
            src.0,
        )?,
        LirInst::Gep { .. }
        | LirInst::PtrDiff { .. }
        | LirInst::Load { .. }
        | LirInst::Store { .. } => emit_memory(w, safety, inst),
        LirInst::Alloca { dst, size, count } => {
            emit_alloca(w, ctx, safety, fn_name, *dst, *size, *count)?;
        }
        // N-01b (AC-NATIVE-12): the address of the module-level object `name`.
        // `&arr` (array decay) and `&counter` (scalar) both produce the object
        // address, so one shape serves every cell.
        LirInst::CellAddr { dst, name } => {
            w.line(&format!("v{} = (void *)&{};", dst.0, name));
        }
        LirInst::Call {
            dst, callee, args, ..
        } => emit_call(w, fn_name, ctx, index, dst.as_ref(), callee, args)?,
        // Phi resolution happens at the block head; the phi itself is a no-op.
        LirInst::Phi { .. } => {}
        // W13-A (VA-1 D): the variadic definition marker emits nothing; the
        // va_list builtins are the clang builtins on the storage pointer.
        LirInst::MarkVariadic => {}
        LirInst::VaStart { ap, last_param } => {
            w.line(&format!(
                "__builtin_va_start(*(__builtin_va_list *)v{}, v{});",
                ap.0, last_param
            ));
        }
        LirInst::VaEnd { ap } => {
            w.line(&format!(
                "__builtin_va_end(*(__builtin_va_list *)v{});",
                ap.0
            ));
        }
        LirInst::VaCopy { dst, src } => {
            w.line(&format!(
                "__builtin_va_copy(*(__builtin_va_list *)v{}, *(__builtin_va_list *)v{});",
                dst.0, src.0
            ));
        }
        LirInst::VaArg { dst, ty, ap } => {
            w.line(&format!(
                "v{} = __builtin_va_arg(*(__builtin_va_list *)v{}, {});",
                dst.0,
                ap.0,
                c_type(*ty)
            ));
        }
        LirInst::FrameAddr { dst, level } => {
            w.line(&format!("v{} = __builtin_frame_address({});", dst.0, level));
        }
        LirInst::ReturnAddr { dst, level } => {
            w.line(&format!(
                "v{} = __builtin_return_address({});",
                dst.0, level
            ));
        }
        // The pre-scan refuses dynamic values; do not silently skip one here.
        LirInst::ConstDyn { .. } => {
            return Err(unsupported(
                fn_name,
                "a dynamic-value constant (ConstDyn); dynamic values are outside the c11-emit subset",
            ));
        }
        // W9-B (C11 6.3.2.1p4): the address of a module-defined function is
        // its emitted C symbol; the register is a `void *` and the function
        // designator decays, so this is one pointer retype. Extern thunks
        // (an index outside the module slice) were refused by the pre-scan.
        LirInst::ConstFunc { dst, function } => {
            w.line(&format!("v{} = (void *){};", dst.0, names[*function]));
        }
        LirInst::MakeClosure { .. } => {
            return Err(unsupported(
                fn_name,
                "a closure value; closures are outside the c11-emit subset",
            ));
        }
        LirInst::CallIndirect {
            dst,
            ty,
            callee,
            args,
            is_closure,
        } => {
            if *is_closure {
                return Err(unsupported(
                    fn_name,
                    "a closure call; closures are outside the c11-emit subset",
                ));
            }
            let mut params = Vec::with_capacity(args.len());
            for a in args {
                let aty = ctx.reg_ty.get(&a.0).copied().ok_or_else(|| {
                    unsupported(
                        fn_name,
                        &format!("an indirect call with untyped argument register %{}", a.0),
                    )
                })?;
                params.push(c_type(aty));
            }
            let params_text = if params.is_empty() {
                "void".to_owned()
            } else {
                params.join(", ")
            };
            let ret = ty.map(c_type).unwrap_or("void");
            let args_text = args
                .iter()
                .map(|a| format!("v{}", a.0))
                .collect::<Vec<_>>()
                .join(", ");
            let call = format!(
                "(({} (*)({}))v{})({})",
                ret, params_text, callee.0, args_text
            );
            match dst {
                Some(d) => {
                    let dty = ctx.reg_ty.get(&d.0).copied().ok_or_else(|| {
                        unsupported(
                            fn_name,
                            &format!(
                                "an indirect call result of undeclared type (register %{})",
                                d.0
                            ),
                        )
                    })?;
                    w.line(&format!("v{} = ({}){};", d.0, c_type(dty), call));
                }
                None => w.line(&format!("{call};")),
            }
        }
        LirInst::Interface { .. }
        | LirInst::Chan { .. }
        | LirInst::Spawn { .. }
        | LirInst::Select { .. }
        | LirInst::DeferPush { .. }
        | LirInst::DeferRun
        | LirInst::Exception { .. } => {
            return Err(unsupported(
                fn_name,
                "an interface, channel, goroutine, defer or exception instruction; the native runtime is outside the c11-emit subset",
            ));
        }
        LirInst::DynBox { .. }
        | LirInst::DynUnbox { .. }
        | LirInst::DynUnary { .. }
        | LirInst::DynBinary { .. }
        | LirInst::DynContainer { .. } => {
            return Err(unsupported(
                fn_name,
                "a dynamic-value instruction; dynamic values are outside the c11-emit subset",
            ));
        }
        LirInst::Slice { .. } => {
            return Err(unsupported(
                fn_name,
                "a slice instruction; the native slice runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Map { .. } => {
            return Err(unsupported(
                fn_name,
                "a map instruction; the native map runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Str { .. } => {
            return Err(unsupported(
                fn_name,
                "a string instruction; the native string runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Asm { .. } => emit_asm(w, safety, inst),
    }
    Ok(())
}

/// A constant instruction; `emit_inst` sends the three constant forms here only.
fn emit_const(w: &mut Writer, inst: &LirInst) {
    if let LirInst::ConstInt { dst, ty, bits } = inst {
        w.line(&format!("v{} = {};", dst.0, const_int_text(*ty, *bits)));
    } else if let LirInst::ConstBool { dst, value } = inst {
        let v = if *value { "true" } else { "false" };
        w.line(&format!("v{} = {v};", dst.0));
    } else if let LirInst::ConstFloat { dst, ty, bits } = inst {
        let helper = if *ty == LirType::F32 {
            format!("utiny_f32_bits(0x{:08x}u)", *bits as u32)
        } else {
            format!("utiny_f64_bits(0x{bits:016x}ULL)")
        };
        w.line(&format!("v{} = {helper};", dst.0));
    }
}
