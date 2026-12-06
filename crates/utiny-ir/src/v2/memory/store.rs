use super::allocation::Allocation;

#[derive(Debug)]
pub struct MemoryStore {
    pub(super) allocs: Vec<Allocation>,
    pub(super) live_bytes: usize,
    pub(super) max_bytes: usize,
    pub(super) next_gen: u64,
}

impl MemoryStore {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            allocs: Vec::new(),
            live_bytes: 0,
            max_bytes,
            next_gen: 1,
        }
    }

    pub(super) fn get_alloc(&self, alloc_id: u64) -> Option<&Allocation> {
        if alloc_id == 0 {
            return None;
        }
        self.allocs.get((alloc_id - 1) as usize)
    }

    pub(super) fn get_alloc_mut(&mut self, alloc_id: u64) -> Option<&mut Allocation> {
        if alloc_id == 0 {
            return None;
        }
        self.allocs.get_mut((alloc_id - 1) as usize)
    }
}
