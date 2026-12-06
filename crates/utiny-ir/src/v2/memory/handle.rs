use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PtrHandle {
    pub alloc_id: u64,
    pub offset: i64,
    pub generation: u64,
}

impl PtrHandle {
    pub const fn null() -> Self {
        Self {
            alloc_id: 0,
            offset: 0,
            generation: 0,
        }
    }

    pub const fn is_null(self) -> bool {
        self.alloc_id == 0
    }
}
