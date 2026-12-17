//! Data model of the entry-less module-level global definitions (N-01b,
//! AC-NATIVE-12): the static-initializer tree and one emitted object each.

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
