//! Interpreter value model (N-01b, AC-NATIVE-12): the constant-expression
//! stack values, the string-literal backing buffers and the write-recording
//! half of the `Interp` impl. N-03 (2026-12-18) adds function addresses,
//! `MakeUnion` and the readonly/volatile qualifiers.

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::inst::InstructionV2;
use utiny_ir::v2::types::{TypeId, TypeKind, TypeTable};

use super::dynamic_init;
use super::global_const::GlobalConst;
use super::interp_fn::Interp;
use super::pointee_of;

#[derive(Debug, Clone, Default)]
pub(super) enum Value {
    Bits(u64),
    Float(u64),
    Str(Vec<u8>),
    #[default]
    Null,
    Agg(Vec<GlobalConst>),
    /// N-03c: a finished constant that already carries its shape (a
    /// designated union initializer); rendered as-is.
    Konst(GlobalConst),
    CellPtr {
        name: String,
        elem_offset: i64,
    },
    /// N-03: the address of a module function (a `ConstFunc` in the init
    /// program); rendered as `&name`.
    FnRef(String),
    Zero,
    /// Address of a string-literal backing buffer (a `HeapAllocAt` inside the
    /// init function); the buffer's bytes become a private static object.
    HeapRef(usize),
}

/// Backing storage of one string-literal allocation.
#[derive(Debug)]
pub(super) struct HeapBuf {
    pub(super) content_ty: TypeId,
    pub(super) content: Option<GlobalConst>,
}

impl Interp {
    pub(super) fn const_of(&mut self, v: Value, ty_hint: TypeId) -> DiagnosticResult<GlobalConst> {
        match v {
            Value::Bits(bits) | Value::Float(bits) => {
                // The type travels with the cell; the renderer masks/renders by
                // the cell's own scalar width.
                Ok(GlobalConst::Scalar { ty: ty_hint, bits })
            }
            Value::Str(b) => Ok(GlobalConst::Str(b)),
            Value::Null => Ok(GlobalConst::Null),
            Value::Agg(items) => Ok(GlobalConst::Agg(items)),
            Value::Konst(k) => Ok(k),
            Value::CellPtr { name, elem_offset } => Ok(GlobalConst::PtrCell {
                base: name,
                elem_offset,
            }),
            Value::FnRef(name) => Ok(GlobalConst::FnAddr { name }),
            Value::HeapRef(id) => {
                // A pointer cell whose value is a string-literal buffer points
                // at the private static object the emitter emits for it.
                Ok(GlobalConst::PtrCell {
                    base: format!("utiny_lit{id}"),
                    elem_offset: 0,
                })
            }
            Value::Zero => Ok(GlobalConst::Null),
        }
    }

    pub(super) fn record_write(
        &mut self,
        table: &TypeTable,
        name: String,
        offset: i64,
        hint: TypeId,
        konst: GlobalConst,
    ) -> DiagnosticResult<()> {
        // r18-c52: a struct with a flexible array member carries the fixed
        // fields and the tail as two stores (fixed at offset 0, tail at the
        // flex member's byte offset); merge them into one static initializer.
        let flex_cell = self
            .cell_tys
            .get(&name)
            .copied()
            .and_then(|ptr_ty| pointee_of(table, ptr_ty).ok())
            .and_then(
                |content_ty| match table.get(table.unwrap_named(content_ty)) {
                    Some(TypeKind::Struct {
                        fields,
                        flex_member: Some(flex),
                        ..
                    }) => Some((flex.clone(), fields.len())),
                    _ => None,
                },
            );
        if let Some((flex, field_count)) = flex_cell {
            let fixed_hint = matches!(
                table.get(table.unwrap_named(hint)),
                Some(TypeKind::Struct { .. })
            );
            let slot = self.writes.entry(name).or_insert(None);
            return super::flex_merge_fn::record_flex_write(
                slot,
                &flex,
                field_count,
                offset,
                fixed_hint,
                konst,
            );
        }
        let slot = self.writes.entry(name).or_insert(None);
        match slot {
            Some(existing) => match (&mut *existing, konst) {
                (GlobalConst::Agg(items), GlobalConst::Agg(items2)) => {
                    if items2.len() != items.len() {
                        return Err(dynamic_init("conflicting whole-block initializers"));
                    }
                    *existing = GlobalConst::Agg(items2);
                }
                (GlobalConst::Agg(items), other) => {
                    let idx = usize::try_from(offset)
                        .map_err(|_| dynamic_init("a negative element offset"))?;
                    if idx >= items.len() {
                        return Err(dynamic_init("an element write beyond the cell"));
                    }
                    items[idx] = other;
                }
                (_, other) => {
                    if offset != 0 {
                        return Err(dynamic_init("an element write on a scalar cell"));
                    }
                    *slot = Some(other);
                }
            },
            None => {
                *slot = Some(match offset {
                    0 => konst,
                    _ => {
                        return Err(dynamic_init(
                            "an element write on a cell whose whole-block initializer is unknown",
                        ));
                    }
                });
            }
        }
        Ok(())
    }

    /// N-03: a `ConstFunc` in the init program — the address of module
    /// function `function`, resolved through the module function table.
    pub(super) fn const_func(
        &mut self,
        function: usize,
        fn_names: &[String],
    ) -> DiagnosticResult<()> {
        let name = fn_names.get(function).cloned().ok_or_else(|| {
            dynamic_init(format!(
                "a ConstFunc index {function} outside the module function table"
            ))
        })?;
        self.stack.push(Value::FnRef(name));
        Ok(())
    }

    /// N-03 (updated N-03c): a `MakeUnion` in the init program — one
    /// designated (or first) member value. The ACTIVE member must travel with
    /// the value as a C designator: a positional union initializer list
    /// initializes the FIRST member, which is the wrong member whenever a
    /// non-first member was designated (and even for the first member when it
    /// is a scalar, where `{ x }` would re-wrap the list). Rendering the
    /// designator reproduces the designated member's bytes exactly.
    pub(super) fn make_union(
        &mut self,
        table: &TypeTable,
        ty: TypeId,
        field_idx: usize,
    ) -> DiagnosticResult<()> {
        let resolved = table.unwrap_named(ty);
        let (field_name, field_ty) = match table.get(resolved) {
            Some(TypeKind::Union { fields, .. }) => {
                fields.get(field_idx).map(|f| (f.name.clone(), f.ty))
            }
            _ => None,
        }
        .ok_or_else(|| dynamic_init("a MakeUnion over a non-union type or field"))?;
        let v = self
            .stack
            .pop()
            .ok_or_else(|| dynamic_init("empty stack"))?;
        let konst = self.const_of(v, field_ty)?;
        self.stack.push(Value::Konst(GlobalConst::UnionInit {
            field: field_name,
            value: Box::new(konst),
        }));
        Ok(())
    }

    /// N-03: the `MarkReadonly` trailer of a const cell. The frontend pushes
    /// the cell pointer right before it; pop it (the old no-op handling left
    /// it on the stack) and record the object as `const`.
    ///
    /// N-04b (2026-12-18): a string literal INSIDE an initializer also ends
    /// in `MarkReadonly` (`lower_expr/literal.rs` marks the backing buffer
    /// readonly right after storing the bytes, mirroring the VM's own
    /// handling). There the stack holds the private literal buffer
    /// (`Value::HeapRef`), not a global cell — pop and consume it like the
    /// VM does: the buffer's readonly-ness is inherent (C11 6.4.5) and the
    /// renderer already emits every literal object as `static const`.
    pub(super) fn mark_readonly_cell(&mut self) -> DiagnosticResult<()> {
        match self.stack.pop() {
            Some(Value::CellPtr { name, .. }) => {
                self.readonly.insert(name);
                Ok(())
            }
            Some(Value::HeapRef(_)) => Ok(()),
            Some(_) | None => Err(dynamic_init(
                "a MarkReadonly not applied to a global cell pointer",
            )),
        }
    }
}

/// r18-c52: a zero-initialized aggregate ELEMENT inside an array/struct
/// initializer keeps its braces (`{ 0 }`). Rendering it as a bare `0` would
/// let C brace elision fold the following element's initializer into the
/// same struct (an array of structs with a zero slot before a nonzero slot).
pub(super) fn zero_element(table: &TypeTable, ty: TypeId, v: Value) -> Value {
    match v {
        Value::Zero
            if matches!(
                table.get(table.unwrap_named(ty)),
                Some(TypeKind::Struct { .. } | TypeKind::Union { .. } | TypeKind::Array { .. })
            ) =>
        {
            Value::Agg(vec![GlobalConst::Null])
        }
        other => other,
    }
}

pub(super) fn inst_opcode(inst: &InstructionV2) -> &'static str {
    match inst {
        InstructionV2::CallDirect { .. } => "CallDirect",
        InstructionV2::CallExtern { .. } => "CallExtern",
        InstructionV2::CallDirectVariadic { .. } => "CallDirectVariadic",
        InstructionV2::CallExternVariadic { .. } => "CallExternVariadic",
        InstructionV2::CallIndirectVariadic { .. } => "CallIndirectVariadic",
        InstructionV2::IntOpAt { .. } => "IntOpAt",
        InstructionV2::FloatOpAt { .. } => "FloatOpAt",
        InstructionV2::CompareAt { .. } => "CompareAt",
        InstructionV2::CastAt { .. } => "CastAt",
        InstructionV2::SliceMakeAt { .. } => "SliceMakeAt",
        InstructionV2::MapMake { .. } => "MapMake",
        InstructionV2::HeapAllocAt { .. } => "HeapAllocAt",
        InstructionV2::StackAllocAt { .. } => "StackAllocAt",
        _ => "a non-constant instruction",
    }
}
