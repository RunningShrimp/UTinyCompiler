//! Contiguous arena storage and strongly typed index newtypes for SSA IR v3.

use serde::{Deserialize, Serialize};

/// Contiguous indexed storage with stable `u32` handles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arena<T> {
    items: Vec<T>,
}

impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl<T> Arena<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn alloc(&mut self, value: T) -> u32 {
        let id = u32::try_from(self.items.len()).expect("SSA arena exceeded u32::MAX entries");
        self.items.push(value);
        id
    }

    pub fn get(&self, index: u32) -> Option<&T> {
        self.items.get(index as usize)
    }

    pub fn get_mut(&mut self, index: u32) -> Option<&mut T> {
        self.items.get_mut(index as usize)
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, &T)> {
        self.items
            .iter()
            .enumerate()
            .map(|(i, item)| (i as u32, item))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut T)> {
        self.items
            .iter_mut()
            .enumerate()
            .map(|(i, item)| (i as u32, item))
    }

    pub fn as_slice(&self) -> &[T] {
        &self.items
    }
}

macro_rules! define_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[repr(transparent)]
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        pub struct $name(pub u32);
    };
}

define_id!(ValueId, "SSA value handle within a single `SsaFunction`.");
define_id!(BlockId, "Basic block handle within a single `SsaFunction`.");
define_id!(TypeId, "Interned type handle within an `SsaTypeTable`.");
define_id!(FuncId, "Function handle within an `SsaModuleData`.");
define_id!(
    GlobalId,
    "Global variable handle within an `SsaModuleData`."
);
define_id!(InstId, "Instruction handle within a basic block.");

/// Relocation-aware reference to a module-level function or global symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SymbolRef {
    Func(FuncId),
    Global(GlobalId),
}
