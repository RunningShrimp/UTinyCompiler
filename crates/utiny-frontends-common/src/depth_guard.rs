//! The nesting-depth guard shared by the frontend parsers.
//!
//! Recursive descent parsers bound their nesting so pathological inputs
//! cannot drive unbounded recursion. Each language picks its own
//! maximum (the minilang parser nests at 256, for example); the kernel
//! owns the enter/refuse/leave contract around that maximum.

/// The nesting-depth guard of one parse run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthGuard {
    depth: usize,
    max: usize,
}

impl DepthGuard {
    /// A guard refusing nesting beyond `max` levels.
    pub fn new(max: usize) -> Self {
        Self { depth: 0, max }
    }

    /// A guard resuming an inherited depth, as when a sub-parser
    /// continues nesting from its parent's level.
    pub fn resumed(depth: usize, max: usize) -> Self {
        Self { depth, max }
    }

    /// The current nesting depth.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// The configured maximum nesting depth.
    pub fn max(&self) -> usize {
        self.max
    }

    /// Enters one nesting level. Returns `false` at the maximum and
    /// keeps the counter unchanged, so the caller emits one diagnostic
    /// and bails instead of recursing.
    pub fn enter(&mut self) -> bool {
        if self.depth >= self.max {
            return false;
        }
        self.depth += 1;
        true
    }

    /// Leaves one nesting level. Leaving never underflows the counter.
    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_resumes_inherited_depth() {
        let mut sub = DepthGuard::resumed(1, 1);
        assert!(!sub.enter());
        sub = DepthGuard::resumed(0, 1);
        assert!(sub.enter());
        assert!(!sub.enter());
    }

    #[test]
    fn guard_tracks_balanced_nesting() {
        let mut guard = DepthGuard::new(1);
        assert!(guard.enter());
        assert!(!guard.enter());
        guard.leave();
        assert_eq!(guard.depth(), 0);
        assert!(guard.enter());
        assert_eq!(guard.depth(), 1);
    }
}
