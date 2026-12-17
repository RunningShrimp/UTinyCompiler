//! Module-level global definitions for the entry-less emission (N-01b,
//! 2026-12-18, AC-NATIVE-12). The c11 frontend materializes every file-scope
//! global as a named `GlobalCell` initialized once by a synthetic
//! `__utiny_globals_init*` function that the linker prepends to the linked
//! entry. An entry-less module has no entry to prepend to, so this module
//! interprets those init functions as constant-expression programs and turns
//! each mutable cell into one module-level object with a **static
//! initializer** — exactly what a C compiler or LLVM would emit for the same
//! source-level definition.
//!
//! Scope: constant initializers only (scalar, aggregate, string literal,
//! pointer-to-cell). A dynamic initializer (`int x = f();`) cannot become a
//! static initializer in C or LLVM, so it keeps the historical refusal
//! instead of silently producing a wrong product. Const cells are untouched:
//! their per-function prologue replay already carries the values and an
//! immutable private copy is observationally equivalent to the shared cell.

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;
use utiny_ir::v2::inst::InstructionV2;
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};

use crate::spi::native_codegen_error;

/// A static initializer, target-neutral. The C renderer only needs the type
/// table; the LLVM renderer needs the emitter's type lowering and string
/// pool, so the tree travels to both render sites.
#[derive(Debug, Clone, PartialEq)]
pub enum GlobalConst {
    /// Integer/boolean value masked to the cell's scalar width.
    Scalar {
        ty: TypeId,
        bits: u64,
    },
    /// Float value as its IEEE bit pattern.
    Float {
        ty: TypeId,
        bits: u64,
    },
    Null,
    Str(Vec<u8>),
    Agg(Vec<GlobalConst>),
    /// `&base[elem_offset]` — the address of another cell's element.
    PtrCell {
        base: String,
        elem_offset: i64,
    },
}

/// One emitted module-level object.
#[derive(Debug, Clone)]
pub struct GlobalDefIR {
    pub name: String,
    pub is_public: bool,
    /// The cell content type: `GlobalCell.ptr_ty`'s pointee (an array keeps
    /// its length so the C definition is complete).
    pub content_ty: TypeId,
    pub init: Option<GlobalConst>,
}

#[derive(Debug)]
pub struct GlobalDefs {
    pub defs: Vec<GlobalDefIR>,
    /// String-literal backing objects (`static const char utiny_lit0[] = ...`)
    /// that pointer cells reference: private, read-only.
    pub lits: Vec<GlobalDefIR>,
    /// Init functions whose bodies were fully translated into the static
    /// initializers above; the emitters skip them.
    pub absorbed: BTreeSet<String>,
}

/// Interprets every `__utiny_globals_init*` function of the module as a
/// constant-expression program and returns the module-level global defs.
pub fn resolve_global_defs(module: &VerifiedModuleIrV2) -> DiagnosticResult<GlobalDefs> {
    let m = module.module();
    let is_public: BTreeMap<String, bool> = m
        .exports
        .iter()
        .map(|e| (e.symbol.clone(), e.is_public))
        .collect();
    let mut defs: Vec<GlobalDefIR> = Vec::new();
    let mut lits: Vec<GlobalDefIR> = Vec::new();
    let mut absorbed = BTreeSet::new();
    for f in &m.functions {
        if !f.name.starts_with("__utiny_globals_init") {
            continue;
        }
        let mut interp = Interp::default();
        let entry_idx = f.entry;
        for (bi, blk) in f.blocks.iter().enumerate() {
            if bi == entry_idx {
                interp.exec(&blk.instructions, &m.local_type_table)?;
            } else if !blk.instructions.is_empty() {
                return Err(dynamic_init(
                    "an initializer block with side effects outside the entry block",
                ));
            }
        }
        // Every referenced cell gets a definition; cells without a write in
        // the init program are zero-initialized (tentative C definition).
        for (name, ptr_ty) in &interp.cell_tys {
            let init = interp.writes.get(name).cloned().flatten();
            let is_public = *is_public.get(name).unwrap_or(&true);
            defs.push(GlobalDefIR {
                name: name.clone(),
                is_public,
                content_ty: pointee_of(&m.local_type_table, *ptr_ty)?,
                init,
            });
        }
        absorbed.insert(f.name.clone());
        // String literals allocate their backing storage on the VM heap; for
        // the entry-less emission they become private read-only objects.
        for (id, buf) in interp.heaps.iter().enumerate() {
            lits.push(GlobalDefIR {
                name: format!("utiny_lit{id}"),
                is_public: false,
                content_ty: buf.content_ty,
                init: buf.content.clone(),
            });
        }
    }
    Ok(GlobalDefs {
        defs,
        lits,
        absorbed,
    })
}

/// The C definition text of one module-level object, storage class included:
/// `int32_t arr[4] = {1, 2, 3, 0};` / `static int32_t hidden;` /
/// `int32_t *alias = &arr[1];`.
pub fn render_c_def(table: &TypeTable, def: &GlobalDefIR) -> DiagnosticResult<String> {
    let storage = if def.is_public { "" } else { "static " };
    let (base, suffix) = c_type_target(table, def.content_ty)?;
    let init = match &def.init {
        None => String::new(),
        Some(k) => format!(" = {}", c_const(table, k)),
    };
    Ok(format!("{storage}{base} {}{suffix}{init};", def.name))
}

#[allow(dead_code)]
pub(super) fn c_pointee(table: &TypeTable, ptr_ty: TypeId) -> DiagnosticResult<(String, String)> {
    let resolved = table.unwrap_named(ptr_ty);
    match table.get(resolved) {
        Some(TypeKind::Pointer { target, .. }) => c_type_target(table, *target),
        _ => Err(dynamic_init(
            "a cell whose GlobalCell type is not a pointer",
        )),
    }
}

/// `(base, suffix)` of the C declarator for one cell-content type: an array
/// contributes `[len]`, a pointer contributes `*`, so `int32_t *p` and
/// `int32_t arr[4]` both come out of the same walk.
fn c_type_target(table: &TypeTable, ty: TypeId) -> DiagnosticResult<(String, String)> {
    let resolved = table.unwrap_named(ty);
    let Some(kind) = table.get(resolved) else {
        return Err(dynamic_init("an out-of-bounds type id"));
    };
    match kind {
        TypeKind::Int { width, signed } => {
            Ok((int_c_name(*width, *signed).to_owned(), String::new()))
        }
        TypeKind::Bool => Ok(("bool".to_owned(), String::new())),
        TypeKind::Float { width } => Ok((
            match width {
                FloatWidth::F32 => "float",
                FloatWidth::F64 => "double",
            }
            .to_owned(),
            String::new(),
        )),
        TypeKind::Pointer { target, .. } => {
            let (base, suffix) = c_type_target(table, *target)?;
            Ok((format!("{base} *"), suffix))
        }
        TypeKind::Array { elem, len } => {
            let (base, mut suffix) = c_type_target(table, *elem)?;
            suffix.push_str(&format!("[{len}]"));
            Ok((base, suffix))
        }
        TypeKind::Struct { nominal_id, .. } | TypeKind::Named { nominal_id, .. } => {
            Ok((format!("struct {}", nominal_id.name), String::new()))
        }
        TypeKind::Enum { nominal_id, .. } => {
            Ok((format!("enum {}", nominal_id.name), String::new()))
        }
        _ => Err(dynamic_init(format!(
            "a file-scope global of an unsupported type ({:?})",
            std::mem::discriminant(kind)
        ))),
    }
}

fn int_c_name(width: IntWidth, signed: bool) -> &'static str {
    match (width, signed) {
        (IntWidth::I8, true) => "int8_t",
        (IntWidth::I16, true) => "int16_t",
        (IntWidth::I32, true) => "int32_t",
        (IntWidth::I64, true) => "int64_t",
        (IntWidth::I8, false) => "uint8_t",
        (IntWidth::I16, false) => "uint16_t",
        (IntWidth::I32, false) => "uint32_t",
        (IntWidth::I64, false) => "uint64_t",
    }
}

fn c_const(table: &TypeTable, k: &GlobalConst) -> String {
    match k {
        GlobalConst::Scalar { ty, bits } => {
            let resolved = table.unwrap_named(*ty);
            match table.get(resolved) {
                Some(TypeKind::Float { .. }) => format!("{:e}", float_value(table, *ty, *bits)),
                Some(TypeKind::Bool) => format!("{bits}"),
                Some(TypeKind::Int { width, signed }) => {
                    let text = match width {
                        IntWidth::I64 if !*signed && *bits == u64::MAX => {
                            "18446744073709551615".to_owned()
                        }
                        IntWidth::I64 if *signed => format!("{} as i64", *bits as i64 as i128),
                        _ => format!("{bits}"),
                    };
                    if *signed && *width == IntWidth::I64 {
                        format!("({text})")
                    } else {
                        text
                    }
                }
                _ => format!("{bits}"),
            }
        }
        GlobalConst::Float { ty, bits } => format!("{:e}", float_value(table, *ty, *bits)),
        GlobalConst::Null => "0".to_owned(),
        GlobalConst::Str(b) => {
            let mut out = String::from("\"");
            for &byte in b {
                match byte {
                    b'"' => out.push_str("\\\""),
                    b'\\' => out.push_str("\\\\"),
                    b'\n' => out.push_str("\\n"),
                    b'\t' => out.push_str("\\t"),
                    0x20..=0x7e => out.push(byte as char),
                    other => out.push_str(&format!("\\{:03o}", other)),
                }
            }
            out.push('"');
            out
        }
        GlobalConst::Agg(items) => {
            let inner = items
                .iter()
                .map(|item| c_const(table, item))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{ {inner} }}")
        }
        GlobalConst::PtrCell { base, elem_offset } => format!("&{base}[{elem_offset}]"),
    }
}

pub fn float_value(table: &TypeTable, ty: TypeId, bits: u64) -> f64 {
    let resolved = table.unwrap_named(ty);
    match table.get(resolved) {
        Some(TypeKind::Float { width }) => match width {
            FloatWidth::F32 => f32::from_bits(bits as u32) as f64,
            FloatWidth::F64 => f64::from_bits(bits),
        },
        _ => f64::from_bits(bits),
    }
}

fn pointee_of(table: &TypeTable, ptr_ty: TypeId) -> DiagnosticResult<TypeId> {
    let resolved = table.unwrap_named(ptr_ty);
    match table.get(resolved) {
        Some(TypeKind::Pointer { target, .. }) => Ok(*target),
        _ => Err(dynamic_init("a GlobalCell whose type is not a pointer")),
    }
}

fn elem_of(table: &TypeTable, array_ty: TypeId) -> DiagnosticResult<TypeId> {
    let resolved = table.unwrap_named(array_ty);
    match table.get(resolved) {
        Some(TypeKind::Array { elem, .. }) => Ok(*elem),
        _ => Err(dynamic_init("a MakeArray over a non-array type")),
    }
}

fn struct_field_tys(table: &TypeTable, struct_ty: TypeId) -> DiagnosticResult<Vec<TypeId>> {
    let resolved = table.unwrap_named(struct_ty);
    match table.get(resolved) {
        Some(TypeKind::Struct { fields, .. }) => Ok(fields.iter().map(|f| f.ty).collect()),
        _ => Err(dynamic_init("a MakeStruct over a non-struct type")),
    }
}

fn dynamic_init(what: impl Into<String>) -> Box<utiny_core::diagnostic::Diagnostic> {
    native_codegen_error(
        "E-LIR-UNSUPPORTED-INST",
        format!(
            "a dynamic file-scope global initializer ({}); the entry-less emission needs constant initializers because C and LLVM static initialization cannot express anything else",
            what.into()
        ),
        "keep the global initializer constant, or provide an entry symbol so the VM/linker init chain can run",
    )
}

#[derive(Debug, Clone, Default)]
enum Value {
    Bits(u64),
    Float(u64),
    Str(Vec<u8>),
    #[default]
    Null,
    Agg(Vec<GlobalConst>),
    CellPtr {
        name: String,
        elem_offset: i64,
    },
    Zero,
    /// Address of a string-literal backing buffer (a `HeapAllocAt` inside the
    /// init function); the buffer's bytes become a private static object.
    HeapRef(usize),
}

#[derive(Default)]
struct Interp {
    slots: BTreeMap<usize, Value>,
    stack: Vec<Value>,
    /// Cell name → whole-block initializer or element writes.
    writes: BTreeMap<String, Option<GlobalConst>>,
    cell_tys: BTreeMap<String, TypeId>,
    /// String-literal backing buffers, in allocation order.
    heaps: Vec<HeapBuf>,
}

/// Backing storage of one string-literal allocation.
#[derive(Debug)]
struct HeapBuf {
    content_ty: TypeId,
    content: Option<GlobalConst>,
}

impl Interp {
    fn exec(&mut self, insts: &[InstructionV2], table: &TypeTable) -> DiagnosticResult<()> {
        for inst in insts {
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
                    self.cell_tys.insert(name.clone(), *ptr_ty);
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
                        vals.push(self.const_of(v, *fty)?);
                    }
                    self.stack.push(Value::Agg(vals));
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
                InstructionV2::MarkReadonly { .. } => {}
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
                InstructionV2::StorePtrAt { ptr_ty, .. } => {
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
                    self.record_write(name, offset, konst)?;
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

    fn const_of(&mut self, v: Value, ty_hint: TypeId) -> DiagnosticResult<GlobalConst> {
        match v {
            Value::Bits(bits) | Value::Float(bits) => {
                // The type travels with the cell; the renderer masks/renders by
                // the cell's own scalar width.
                Ok(GlobalConst::Scalar { ty: ty_hint, bits })
            }
            Value::Str(b) => Ok(GlobalConst::Str(b)),
            Value::Null => Ok(GlobalConst::Null),
            Value::Agg(items) => Ok(GlobalConst::Agg(items)),
            Value::CellPtr { name, elem_offset } => Ok(GlobalConst::PtrCell {
                base: name,
                elem_offset,
            }),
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

    fn record_write(
        &mut self,
        name: String,
        offset: i64,
        konst: GlobalConst,
    ) -> DiagnosticResult<()> {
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
}

fn inst_opcode(inst: &InstructionV2) -> &'static str {
    match inst {
        InstructionV2::CallDirect { .. } => "CallDirect",
        InstructionV2::CallExtern { .. } => "CallExtern",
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
