use crate::stamp::InputStamp;
use std::collections::BTreeMap;

/// Identity of one memoized query result.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct QueryKey {
    pub kind: &'static str,
    pub id: String,
}

impl QueryKey {
    pub fn new(kind: &'static str, id: impl Into<String>) -> Self {
        Self {
            kind,
            id: id.into(),
        }
    }
}

/// Outcome of checking a memoized cell against current input fingerprints.
#[derive(Debug)]
pub enum Verify<'a, V> {
    /// Every recorded dependency still matches its input — reuse the value.
    Green(&'a V),
    /// No cell, or at least one dependency fingerprint changed — recompute.
    Red,
}

struct Cell<V> {
    value: V,
    computed_at: u64,
    deps: Vec<InputStamp>,
}

/// Red-green query database over content-fingerprint inputs.
pub struct QueryDb<V> {
    revision: u64,
    inputs: BTreeMap<String, u64>,
    cells: BTreeMap<QueryKey, Cell<V>>,
}

impl<V> QueryDb<V> {
    pub fn new() -> Self {
        Self {
            revision: 0,
            inputs: BTreeMap::new(),
            cells: BTreeMap::new(),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Publish the current fingerprint of one input. Content-addressed:
    /// re-publishing an identical fingerprint does not bump the revision.
    pub fn set_input(&mut self, input_id: impl Into<String>, fingerprint: u64) {
        let input_id = input_id.into();
        if self.inputs.get(&input_id) != Some(&fingerprint) {
            self.revision += 1;
            self.inputs.insert(input_id, fingerprint);
        }
    }

    pub fn input_fingerprint(&self, input_id: &str) -> Option<u64> {
        self.inputs.get(input_id).copied()
    }

    /// Store a recomputed result. The cell records the revision epoch it was
    /// computed in so callers can attribute staleness later.
    pub fn insert(&mut self, key: QueryKey, value: V, deps: Vec<InputStamp>) {
        let computed_at = self.revision;
        self.cells.insert(
            key,
            Cell {
                value,
                computed_at,
                deps,
            },
        );
    }

    /// A cell stays green while every recorded dependency fingerprint still
    /// matches the current input table; anything else is red.
    pub fn verify(&self, key: &QueryKey) -> Verify<'_, V> {
        match self.cells.get(key) {
            Some(cell) => {
                let still_green = cell
                    .deps
                    .iter()
                    .all(|dep| self.inputs.get(&dep.input_id).copied() == Some(dep.fingerprint));
                if still_green {
                    Verify::Green(&cell.value)
                } else {
                    Verify::Red
                }
            }
            None => Verify::Red,
        }
    }

    /// P4.2b: verify with caller-asserted expected deps. The cell must record
    /// a stamp for every expected (input_id, fingerprint) pair -- a dep the
    /// producer failed to record is red even while the recorded stamps still
    /// match -- and every recorded stamp must still be green.
    pub fn verify_with_expected(
        &self,
        key: &QueryKey,
        expected: &[(String, u64)],
    ) -> Verify<'_, V> {
        match self.cells.get(key) {
            Some(cell) => {
                let expected_recorded = expected.iter().all(|(input_id, fingerprint)| {
                    cell.deps
                        .iter()
                        .any(|dep| &dep.input_id == input_id && &dep.fingerprint == fingerprint)
                });
                let still_green = cell
                    .deps
                    .iter()
                    .all(|dep| self.inputs.get(&dep.input_id).copied() == Some(dep.fingerprint));
                if expected_recorded && still_green {
                    Verify::Green(&cell.value)
                } else {
                    Verify::Red
                }
            }
            None => Verify::Red,
        }
    }

    /// Keys whose memoized cell is red under the current input table, in key order.
    pub fn dirty_keys(&self) -> Vec<QueryKey> {
        self.cells
            .keys()
            .filter(|key| matches!(self.verify(key), Verify::Red))
            .cloned()
            .collect()
    }

    pub fn evict(&mut self, key: &QueryKey) -> Option<V> {
        self.cells.remove(key).map(|cell| cell.value)
    }

    /// Revision epoch the cell was last (re)computed in.
    pub fn computed_revision(&self, key: &QueryKey) -> Option<u64> {
        self.cells.get(key).map(|cell| cell.computed_at)
    }
}

impl<V> Default for QueryDb<V> {
    fn default() -> Self {
        Self::new()
    }
}
