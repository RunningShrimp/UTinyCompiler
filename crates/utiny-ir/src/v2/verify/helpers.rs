use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::project::validate_logical_path;

use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn require_type(table: &TypeTable, ty: TypeId) -> DiagnosticResult<&TypeKind> {
    table.get(ty).ok_or_else(|| {
        invalid(
            "E-IR-TYPE-ID",
            "instruction refers to an out-of-bounds TypeId",
        )
    })
}

pub(super) fn require_non_unit_type(table: &TypeTable, ty: TypeId) -> DiagnosticResult<&TypeKind> {
    let kind = require_type(table, ty)?;
    if matches!(kind, TypeKind::Unit) {
        return Err(invalid(
            "E-IR-TYPE",
            "value slot or signature cannot be unit",
        ));
    }
    Ok(kind)
}

pub(super) fn check_span(span: &SourceSpan) -> DiagnosticResult<()> {
    if span.start > span.end || validate_logical_path(&span.file).is_err() {
        return Err(invalid(
            "E-IR-SOURCE-SPAN",
            "source span must use an ordered range and a project-relative file path",
        ));
    }
    Ok(())
}

pub(super) fn pop_any_int(stack: &mut Vec<TypeId>, table: &TypeTable) -> DiagnosticResult<()> {
    let ty = stack.pop().ok_or_else(stack_err)?;
    if !matches!(require_type(table, ty)?, TypeKind::Int { .. }) {
        return Err(invalid("E-IR-TYPE", "operand must have an integer TypeId"));
    }
    Ok(())
}

pub(super) fn find_dyn_type_id(table: &TypeTable) -> DiagnosticResult<TypeId> {
    table
        .entries()
        .iter()
        .position(|k| matches!(k, TypeKind::DynValue))
        .map(|i| TypeId(i as u32))
        .ok_or_else(|| {
            invalid(
                "E-IR-DYN",
                "DynValue instruction requires a TypeKind::DynValue entry in TypeTable",
            )
        })
}

pub(super) fn pop_dyn(stack: &mut Vec<TypeId>, table: &TypeTable) -> DiagnosticResult<()> {
    let ty = stack.pop().ok_or_else(stack_err)?;
    if !matches!(
        require_type(table, table.unwrap_named(ty))?,
        TypeKind::DynValue
    ) {
        return Err(invalid("E-IR-DYN", "operand must have TypeKind::DynValue"));
    }
    Ok(())
}

pub(super) fn cast_is_valid(
    table: &TypeTable,
    from: &TypeKind,
    to: &TypeKind,
    mode: CastMode,
) -> bool {
    match mode {
        CastMode::IntToInt => {
            matches!(from, TypeKind::Int { .. }) && matches!(to, TypeKind::Int { .. })
        }
        CastMode::IntToFloat => {
            matches!(from, TypeKind::Int { .. }) && matches!(to, TypeKind::Float { .. })
        }
        CastMode::FloatToIntC11 | CastMode::FloatToIntGo => {
            matches!(from, TypeKind::Float { .. }) && matches!(to, TypeKind::Int { .. })
        }
        CastMode::FloatToFloat => {
            matches!(from, TypeKind::Float { .. }) && matches!(to, TypeKind::Float { .. })
        }
        CastMode::ScalarToBool => {
            matches!(
                from,
                TypeKind::Bool
                    | TypeKind::Int { .. }
                    | TypeKind::Float { .. }
                    | TypeKind::Complex { .. }
                    | TypeKind::Pointer { .. }
                    | TypeKind::Func { .. }
            ) && matches!(to, TypeKind::Bool)
        }
        CastMode::BoolToInt => matches!(from, TypeKind::Bool) && matches!(to, TypeKind::Int { .. }),
        CastMode::FloatToComplex => {
            matches!(from, TypeKind::Float { .. }) && matches!(to, TypeKind::Complex { .. })
        }
        CastMode::ComplexToComplex => {
            matches!(from, TypeKind::Complex { .. }) && matches!(to, TypeKind::Complex { .. })
        }
        CastMode::PtrToPtr => {
            matches!(to, TypeKind::Pointer { .. })
                && matches!(from, TypeKind::Pointer { .. } | TypeKind::Array { .. })
                // C11 6.3.2.1p3 function-designator decay (W9-B): a function
                // reference (Func) retypes to any pointer view — the decayed
                // `F *` carrier, or an object-pointer view of the same
                // address (implementation-defined; clang gnu11 accepts with
                // a warning only).
                || matches!(from, TypeKind::Func { .. }) && matches!(to, TypeKind::Pointer { .. })
        }
        CastMode::PtrToInt => {
            // W9-B (C11 6.3.2.3): function pointers cast to integers under
            // the same implementation-defined rule as object pointers.
            matches!(from, TypeKind::Pointer { .. } | TypeKind::Func { .. })
                && matches!(to, TypeKind::Int { .. })
        }
        CastMode::IntToPtr => {
            // W9-B (C11 6.3.2.3): integers cast to function pointers under
            // the same rule as object pointers.
            matches!(from, TypeKind::Int { .. })
                && matches!(to, TypeKind::Pointer { .. } | TypeKind::Func { .. })
        }
        CastMode::BytesToString => {
            matches!(from, TypeKind::Slice { elem } if matches!(table.get(*elem), Some(TypeKind::Int { width: IntWidth::I8, signed: false })))
                && matches!(to, TypeKind::String)
        }
        CastMode::StringToBytes => {
            matches!(from, TypeKind::String)
                && matches!(to, TypeKind::Slice { elem } if matches!(table.get(*elem), Some(TypeKind::Int { width: IntWidth::I8, signed: false })))
        }
        CastMode::RunesToString => {
            matches!(from, TypeKind::Slice { elem } if matches!(table.get(*elem), Some(TypeKind::Int { width: IntWidth::I32, signed: true })))
                && matches!(to, TypeKind::String)
        }
        CastMode::StringToRunes => {
            matches!(from, TypeKind::String)
                && matches!(to, TypeKind::Slice { elem } if matches!(table.get(*elem), Some(TypeKind::Int { width: IntWidth::I32, signed: true })))
        }
        CastMode::StrToPtr => {
            matches!(from, TypeKind::String)
                && matches!(to, TypeKind::Pointer { target, .. } if matches!(table.get(*target), Some(TypeKind::Int { width: IntWidth::I8, .. })))
        }
        CastMode::RuneToString => {
            matches!(from, TypeKind::Int { .. }) && matches!(to, TypeKind::String)
        }
        CastMode::ChanToDir => {
            matches!(
                (from, to),
                (
                    TypeKind::Chan {
                        elem: e1,
                        dir: ChanDir::Both
                    },
                    TypeKind::Chan { elem: e2, .. }
                ) if e1 == e2
            )
        }
    }
}

pub(super) fn local_type(locals: &[Option<TypeId>], slot: usize) -> DiagnosticResult<TypeId> {
    locals.get(slot).copied().flatten().ok_or_else(|| {
        invalid(
            "E-IR-LOCAL",
            "instruction refers to an undeclared local slot",
        )
    })
}

pub(super) fn pop_expect(stack: &mut Vec<TypeId>, expected: TypeId) -> DiagnosticResult<()> {
    let actual = stack.pop().ok_or_else(stack_err)?;
    if actual != expected {
        return Err(invalid(
            "E-IR-TYPE",
            &format!(
                "operand has the wrong type: expected {:?} actual {:?}",
                expected, actual
            ),
        ));
    }
    Ok(())
}

pub(super) fn stack_err() -> Box<Diagnostic> {
    invalid(
        "E-IR-SHAPE",
        "operand stack does not match the instructions or terminator",
    )
}

pub(super) fn invalid(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "rebuild the program with a matching IR v2 compiler",
    )
}

pub(super) fn successors(term: &TerminatorV2) -> Vec<usize> {
    match term {
        TerminatorV2::Return { .. } => Vec::new(),
        TerminatorV2::Jump { target } => vec![*target],
        TerminatorV2::Branch { if_true, if_false } => vec![*if_true, *if_false],
        TerminatorV2::AsmGoto {
            targets,
            fallthrough,
            ..
        } => {
            let mut out = targets.clone();
            out.push(*fallthrough);
            out
        }
    }
}
