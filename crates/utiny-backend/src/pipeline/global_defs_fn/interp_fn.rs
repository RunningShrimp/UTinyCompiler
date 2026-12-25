//! Constant-expression interpreter over the `__utiny_globals_init*` program
//! (N-01b, AC-NATIVE-12): walks the init segment instruction by instruction
//! and records which cells receive which static initializers. N-03
//! (2026-12-18): `ConstFunc` (function addresses), `MakeUnion` and the
//! const/volatile qualifiers of the initialized cells.

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::inst::InstructionV2;
use utiny_ir::v2::types::{TypeId, TypeKind, TypeTable};

use super::dynamic_init;
use super::global_const::GlobalConst;
use super::interp_value_fn::{HeapBuf, Value, inst_opcode, zero_element};
use super::{elem_of, pointee_of, struct_field_tys};

#[derive(Default)]
pub(super) struct Interp {
    pub(super) slots: BTreeMap<usize, Value>,
    pub(super) stack: Vec<Value>,
    /// Cell name → whole-block initializer or element writes.
    pub(super) writes: BTreeMap<String, Option<GlobalConst>>,
    pub(super) cell_tys: BTreeMap<String, TypeId>,
    /// W9M-3: cells the init program only references — another TU owns them
    /// (name → pointer type). Declared `extern`, never defined, here.
    pub(super) extern_refs: BTreeMap<String, TypeId>,
    /// String-literal backing buffers, in allocation order.
    pub(super) heaps: Vec<HeapBuf>,
    /// N-03: cells whose init segment ends in `MarkReadonly` (`const`).
    pub(super) readonly: BTreeSet<String>,
    /// N-03: cells stored through a volatile-qualified store.
    pub(super) volatile: BTreeSet<String>,
}

impl Interp {
    pub(super) fn exec(
        &mut self,
        insts: &[InstructionV2],
        table: &TypeTable,
        fn_names: &[String],
    ) -> DiagnosticResult<()> {
        for (i, inst) in insts.iter().enumerate() {
            match inst {
                InstructionV2::Local(slot, _ty) => {
                    self.slots.insert(*slot, Value::Zero);
                }
                InstructionV2::LoadLocal(slot) => {
                    let v = self.slots.get(slot).cloned().ok_or_else(|| {
                        dynamic_init(format!("local slot {slot} read before initialization"))
                    })?;
                    self.stack.push(v);
                }
                InstructionV2::StoreLocal(slot) => {
                    let v = self
                        .stack
                        .pop()
                        .ok_or_else(|| dynamic_init("empty stack"))?;
                    self.slots.insert(*slot, v);
                }
                InstructionV2::GlobalCell { name, ptr_ty, .. } => {
                    // W9M-3: a module owns a cell through one shape only —
                    // `Local(slot)`, `GlobalCell`, `StoreLocal(slot)` with one
                    // and the same slot (`global_init_fn`). Any other
                    // `GlobalCell` in an init program references a cell
                    // another TU owns: declared there, never defined here.
                    let re_binding = matches!(
                        insts.get(i + 1),
                        Some(InstructionV2::StoreLocal(store))
                            if matches!(
                                self.slots.get(store),
                                Some(Value::CellPtr { name: bound, .. }) if bound == name
                            )
                    );
                    let owned = re_binding
                        || matches!(
                            (insts.get(i.saturating_sub(1)), insts.get(i + 1)),
                            (Some(InstructionV2::Local(slot, _)), Some(InstructionV2::StoreLocal(store))) if slot == store
                        );
                    if owned {
                        self.cell_tys.insert(name.clone(), *ptr_ty);
                    } else {
                        self.extern_refs.insert(name.clone(), *ptr_ty);
                    }
                    self.stack.push(Value::CellPtr {
                        name: name.clone(),
                        elem_offset: 0,
                    });
                }
                InstructionV2::ZeroInit(_ty) => {
                    self.stack.push(Value::Zero);
                }
                InstructionV2::MakeArray { ty, len, .. } => {
                    let n = *len as usize;
                    if self.stack.len() < n {
                        return Err(dynamic_init("an array literal with too few elements"));
                    }
                    let elem_ty = elem_of(table, *ty)?;
                    let elems = self.stack.split_off(self.stack.len() - n);
                    let mut vals = Vec::with_capacity(n);
                    for v in elems {
                        let v = zero_element(table, elem_ty, v);
                        vals.push(self.const_of(v, elem_ty)?);
                    }
                    self.stack.push(Value::Agg(vals));
                }
                InstructionV2::MakeStruct { ty, .. } => {
                    let field_tys = struct_field_tys(table, *ty)?;
                    if self.stack.len() < field_tys.len() {
                        return Err(dynamic_init("a struct literal with too few fields"));
                    }
                    let elems = self.stack.split_off(self.stack.len() - field_tys.len());
                    let mut vals = Vec::with_capacity(field_tys.len());
                    for (v, fty) in elems.into_iter().zip(field_tys.iter()) {
                        let v = zero_element(table, *fty, v);
                        vals.push(self.const_of(v, *fty)?);
                    }
                    self.stack.push(Value::Agg(vals));
                }
                InstructionV2::MakeUnion { ty, field_idx, .. } => {
                    self.make_union(table, *ty, *field_idx)?;
                }
                InstructionV2::ConstFunc { function, .. } => {
                    self.const_func(*function, fn_names)?;
                }
                InstructionV2::ConstUnit => {
                    self.stack.push(Value::Null);
                }
                InstructionV2::ConstBool(b) => {
                    self.stack.push(Value::Bits(u64::from(*b)));
                }
                InstructionV2::ConstInt { bits, .. } => {
                    self.stack.push(Value::Bits(*bits));
                }
                InstructionV2::ConstFloat { bits, .. } => {
                    self.stack.push(Value::Float(*bits));
                }
                InstructionV2::ConstNull(_) => {
                    self.stack.push(Value::Null);
                }
                InstructionV2::ConstString(bytes) => {
                    self.stack.push(Value::Str(bytes.clone()));
                }
                InstructionV2::MarkReadonly { .. } => {
                    self.mark_readonly_cell()?;
                }
                InstructionV2::HeapAllocAt { ptr_ty, .. } => {
                    // A string-literal backing buffer: one private static
                    // object per allocation (N-01b, AC-NATIVE-12).
                    let content_ty = pointee_of(table, *ptr_ty)?;
                    let id = self.heaps.len();
                    self.heaps.push(HeapBuf {
                        content_ty,
                        content: None,
                    });
                    self.stack.push(Value::HeapRef(id));
                }
                InstructionV2::StorePtrAt {
                    ptr_ty, volatile, ..
                } => {
                    let value = self
                        .stack
                        .pop()
                        .ok_or_else(|| dynamic_init("empty stack"))?;
                    let ptr = self
                        .stack
                        .pop()
                        .ok_or_else(|| dynamic_init("empty stack"))?;
                    let (name, offset) = match ptr {
                        Value::CellPtr { name, elem_offset } => (name, elem_offset),
                        Value::HeapRef(id) => {
                            // N-01c fix (2026-12-18): this arm used to `return
                            // Ok(())`, aborting the rest of the init program, so
                            // any cell initialized after the first string literal
                            // (e.g. `const int scale = 7` following
                            // `msg = "hi"`) silently lost its static initializer
                            // and fell back to zeroinitializer (read() returned 3
                            // instead of 10, n01b_04). Record the byte content and
                            // keep interpreting the remaining instructions.
                            let content_ty = self.heaps[id].content_ty;
                            match value {
                                // Actual byte content of the static object.
                                Value::Str(_)
                                | Value::Agg(_)
                                | Value::Bits(_)
                                | Value::Float(_) => {
                                    let konst = self.const_of(value, content_ty)?;
                                    self.heaps[id].content = Some(konst);
                                }
                                // Pointer-valued stores (the literal's own address,
                                // materialized by the frontend for the VM's
                                // `{ptr, len}` string values) are structural
                                // overhead, not byte content: skip them.
                                _ => {}
                            }
                            continue;
                        }
                        _ => {
                            return Err(dynamic_init(
                                "a store through something that is not a global cell",
                            ));
                        }
                    };
                    if *volatile {
                        self.volatile.insert(name.clone());
                    }
                    let hint = pointee_of(table, *ptr_ty)?;
                    // A string-literal buffer stored into the cell: an array
                    // cell takes the bytes as its initializer, a pointer cell
                    // points at the private literal object (N-01b).
                    let konst = match value {
                        Value::HeapRef(id) => {
                            let resolved = table.unwrap_named(hint);
                            match table.get(resolved) {
                                Some(TypeKind::Array { .. }) => self.heaps[id]
                                    .content
                                    .clone()
                                    .ok_or_else(|| dynamic_init("an empty literal buffer"))?,
                                _ => GlobalConst::PtrCell {
                                    base: format!("utiny_lit{id}"),
                                    elem_offset: 0,
                                },
                            }
                        }
                        v => self.const_of(v, hint)?,
                    };
                    self.record_write(table, name, offset, hint, konst)?;
                }
                InstructionV2::CastAt { .. } => {
                    // A cast in the cell-address arithmetic (the frontend
                    // adapts  to  before PtrAdd): a cast
                    // never changes a constant value, so it passes through.
                    let v = self
                        .stack
                        .pop()
                        .ok_or_else(|| dynamic_init("empty stack"))?;
                    self.stack.push(v);
                }
                InstructionV2::PtrAddAt { .. } => {
                    let off = self
                        .stack
                        .pop()
                        .ok_or_else(|| dynamic_init("empty stack"))?;
                    let base = self
                        .stack
                        .pop()
                        .ok_or_else(|| dynamic_init("empty stack"))?;
                    let delta = match off {
                        Value::Bits(bits) => bits as i64,
                        _ => return Err(dynamic_init("a non-constant pointer offset")),
                    };
                    match base {
                        Value::CellPtr { name, elem_offset } => {
                            self.stack.push(Value::CellPtr {
                                name,
                                elem_offset: elem_offset + delta,
                            });
                        }
                        _ => return Err(dynamic_init("pointer arithmetic on a non-cell value")),
                    }
                }
                InstructionV2::WrapNamed { .. } | InstructionV2::UnwrapNamed { .. } => {
                    // N-03c: named/enum wrappers are value-transparent — the
                    // VM treats them as no-ops (step_values) and the LIR
                    // lowerer pops and re-pushes the value retyped. A constant
                    // initializer (`enum E e = E_A;`) passes through as-is.
                    let v = self
                        .stack
                        .pop()
                        .ok_or_else(|| dynamic_init("empty stack"))?;
                    self.stack.push(v);
                }
                InstructionV2::FieldPtr { field_idx, .. } => {
                    let _ = field_idx;
                    let _ = self.stack.pop();
                    return Err(dynamic_init(
                        "a struct-field pointer in a global initializer",
                    ));
                }
                other => {
                    return Err(dynamic_init(format!(
                        "an instruction ({}) that a constant initializer cannot contain",
                        inst_opcode(other)
                    )));
                }
            }
        }
        Ok(())
    }
}
