//! r18-c52: merge the fixed struct initializer and the flexible-array tail
//! of a file-scope object. c51 emits the fixed `MakeStruct` store at offset
//! 0 and a separate `StorePtrAt` of the tail array at `flex.byte_offset`;
//! both orders are accepted, while mismatched offsets and duplicate or
//! conflicting stores become explicit diagnostics instead of silent loss.

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::types::StructFlexMember;

use super::dynamic_init;
use super::global_const::GlobalConst;

pub(super) fn record_flex_write(
    slot: &mut Option<GlobalConst>,
    flex: &StructFlexMember,
    field_count: usize,
    offset: i64,
    fixed_hint: bool,
    konst: GlobalConst,
) -> DiagnosticResult<()> {
    let flex_off = i64::try_from(flex.byte_offset)
        .map_err(|_| dynamic_init("a flexible array member offset outside i64"))?;
    if offset == 0 && fixed_hint {
        merge_fixed(slot, flex, field_count, konst)
    } else if offset == flex_off {
        merge_tail(slot, flex, field_count, konst)
    } else {
        Err(dynamic_init(format!(
            "a write at byte offset {offset} into a struct whose flexible array member `{}` is at offset {flex_off}; the entry-less emission cannot express this as a static initializer",
            flex.name
        )))
    }
}

fn merge_fixed(
    slot: &mut Option<GlobalConst>,
    flex: &StructFlexMember,
    field_count: usize,
    konst: GlobalConst,
) -> DiagnosticResult<()> {
    let fixed_items = match konst {
        GlobalConst::Agg(items) => Some(check_field_count(items, field_count)?),
        GlobalConst::Null => None,
        _ => {
            return Err(dynamic_init(format!(
                "a fixed initializer for flexible-array member `{}` that is not an aggregate",
                flex.name
            )));
        }
    };
    let next = match slot.take() {
        None => fixed_const(fixed_items),
        Some(GlobalConst::Null) => fixed_const(fixed_items),
        Some(GlobalConst::Agg(items)) => {
            if fixed_items.is_some() {
                return Err(dynamic_init(format!(
                    "a duplicate fixed whole-block initializer for flexible-array member `{}`",
                    flex.name
                )));
            }
            GlobalConst::Agg(items)
        }
        Some(GlobalConst::FlexAgg { field, fixed, tail }) => {
            if fixed_items.is_some() && !fixed.is_empty() {
                return Err(dynamic_init(format!(
                    "a duplicate fixed initializer for flexible-array member `{}`",
                    flex.name
                )));
            }
            let fixed = if fixed.is_empty() {
                fixed_items.unwrap_or_default()
            } else {
                fixed
            };
            GlobalConst::FlexAgg { field, fixed, tail }
        }
        Some(_) => {
            return Err(dynamic_init(format!(
                "a conflicting fixed initializer for flexible-array member `{}`",
                flex.name
            )));
        }
    };
    *slot = Some(next);
    Ok(())
}

fn merge_tail(
    slot: &mut Option<GlobalConst>,
    flex: &StructFlexMember,
    field_count: usize,
    konst: GlobalConst,
) -> DiagnosticResult<()> {
    let next = match slot.take() {
        None => GlobalConst::FlexAgg {
            field: flex.name.clone(),
            fixed: Vec::new(),
            tail: Box::new(konst),
        },
        Some(GlobalConst::Null) => GlobalConst::FlexAgg {
            field: flex.name.clone(),
            fixed: Vec::new(),
            tail: Box::new(konst),
        },
        Some(GlobalConst::Agg(items)) => GlobalConst::FlexAgg {
            field: flex.name.clone(),
            fixed: check_field_count(items, field_count)?,
            tail: Box::new(konst),
        },
        Some(GlobalConst::FlexAgg { .. }) => {
            return Err(dynamic_init(format!(
                "a duplicate flexible-array tail initializer for member `{}`",
                flex.name
            )));
        }
        Some(_) => {
            return Err(dynamic_init(format!(
                "a conflicting flexible-array tail initializer for member `{}`",
                flex.name
            )));
        }
    };
    *slot = Some(next);
    Ok(())
}

fn check_field_count(
    items: Vec<GlobalConst>,
    field_count: usize,
) -> DiagnosticResult<Vec<GlobalConst>> {
    if items.len() != field_count {
        return Err(dynamic_init(format!(
            "a fixed initializer with {} fields for a struct with {field_count} fixed fields",
            items.len()
        )));
    }
    Ok(items)
}

fn fixed_const(items: Option<Vec<GlobalConst>>) -> GlobalConst {
    match items {
        Some(items) => GlobalConst::Agg(items),
        None => GlobalConst::Null,
    }
}
