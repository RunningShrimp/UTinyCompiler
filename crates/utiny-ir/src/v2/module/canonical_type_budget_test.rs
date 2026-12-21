use super::format_canonical_type;
use crate::v2::types::{NominalId, StructFieldDef, TypeKind, TypeTable};

const LIMIT: usize = 8192;

fn nominal(name: &str) -> NominalId {
    NominalId {
        profile: "c11/0.3".to_owned(),
        file: "m.c".to_owned(),
        name: name.to_owned(),
        def_digest: format!("sha256:{name}"),
    }
}

fn field(name: &str, ty: crate::v2::types::TypeId, byte_offset: u64) -> StructFieldDef {
    StructFieldDef {
        name: name.to_owned(),
        ty,
        byte_offset,
        bitfield: None,
        embedded: false,
    }
}

/// r14 card 5: a kernel struct graph shares aggregate types across sibling
/// fields (e.g. `struct iomap_iter` has two `struct iomap` fields and
/// `struct inode` nests pointer graphs). Re-expanding each occurrence made
/// `compute_interface_digest` allocate tens of gigabytes; formatting must
/// expand each aggregate type at most once per top-level spelling.
#[test]
fn repeated_nested_struct_expansion_is_bounded() {
    let mut table = TypeTable::new_v2();
    let leaf = table.i64_id();
    let mut cur = leaf;
    for level in 1..=14 {
        cur = table.intern(TypeKind::Struct {
            nominal_id: nominal(&format!("S{level}")),
            fields: vec![field("a", cur, 0), field("b", cur, 8)],
            size: 16,
            align: 8,
            has_flex_array: false,
            flex_member: None,
        });
    }
    let mut out = String::new();
    format_canonical_type(&table, cur, &mut out, 0);
    assert!(
        out.len() <= LIMIT,
        "canonical type spelling expanded to {} bytes",
        out.len()
    );
}
