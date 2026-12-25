//! Data model of the entry-less module-level global definitions (N-01b,
//! AC-NATIVE-12): the static-initializer tree and one emitted object each.
//! N-03 (2026-12-18) adds function addresses and per-object qualifiers.

use std::collections::BTreeSet;

use utiny_ir::v2::types::TypeId;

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
    /// N-03c: a designated union member initializer (`{ .c = { 1, 2 } }`).
    /// A union initializer list without a designator initializes the FIRST
    /// member, so the active member must travel with the value — positional
    /// braces silently initialize the wrong member (UNION-BUG.md).
    UnionInit {
        field: String,
        value: Box<GlobalConst>,
    },
    /// r18-c52: a struct with a flexible array member — the fixed field
    /// initializers plus the designated tail array value.
    FlexAgg {
        field: String,
        fixed: Vec<GlobalConst>,
        tail: Box<GlobalConst>,
    },
    /// `&base[elem_offset]` — the address of another cell's element.
    PtrCell {
        base: String,
        elem_offset: i64,
    },
    /// N-03: the address of a module function (a `ConstFunc` in the init
    /// program). A function designator cannot be indexed, so this renders
    /// `&name` rather than `&name[0]`.
    FnAddr {
        name: String,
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
    /// N-03: the init segment ended in `MarkReadonly` — the source object is
    /// `const`, so the C definition must carry the qualifier (clang places a
    /// const object in `.rodata`, a mutable one in `.data`).
    pub is_const: bool,
    /// N-03: the init segment stored through a volatile-qualified store.
    pub is_volatile: bool,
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
    /// W9M-3: cells the init program only references — another TU owns them
    /// (name, pointer type). The emitted C declares them `extern` before the
    /// definitions that address them and never defines them.
    pub extern_refs: Vec<(String, TypeId)>,
}
