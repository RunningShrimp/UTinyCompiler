use utiny_core::source::digest_bytes;

use super::{TypeId, TypeKind, TypeTable};

impl TypeTable {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[TypeKind] {
        &self.entries
    }

    pub fn get(&self, id: TypeId) -> Option<&TypeKind> {
        self.entries.get(id.0 as usize)
    }

    pub fn push_raw(&mut self, kind: TypeKind) -> TypeId {
        let id = TypeId(self.entries.len() as u32);
        self.entries.push(kind);
        id
    }

    pub fn set_entry(&mut self, id: TypeId, kind: TypeKind) {
        self.entries[id.0 as usize] = kind;
    }

    pub fn intern(&mut self, kind: TypeKind) -> TypeId {
        if let Some(pos) = self.entries.iter().position(|e| e == &kind) {
            return TypeId(pos as u32);
        }
        self.push_raw(kind)
    }

    pub fn digest(&self) -> String {
        let bytes = serde_json::to_vec(&self.entries).expect("TypeTable is serializable");
        digest_bytes(&bytes)
    }

    pub fn unwrap_named(&self, mut id: TypeId) -> TypeId {
        while let Some(TypeKind::Named { underlying, .. } | TypeKind::Enum { underlying, .. }) =
            self.get(id)
        {
            id = *underlying;
        }
        id
    }
}
