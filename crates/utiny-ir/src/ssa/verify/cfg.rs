//! CFG edge construction, iterative Cooper-Harvey-Kennedy dominators, and Euler-tour queries.

use crate::ssa::arena::BlockId;
use crate::ssa::module::SsaFunction;
use crate::ssa::visitor::{IrVisitor, walk_term};

/// Control-flow graph and dominator tree for a single `SsaFunction`.
#[derive(Debug, Clone)]
pub struct SsaCfg {
    pub entry: BlockId,
    pub successors: Vec<Vec<BlockId>>,
    pub predecessors: Vec<Vec<BlockId>>,
    pub reachable: Vec<bool>,
    pub rpo: Vec<BlockId>,
    pub idom: Vec<Option<BlockId>>,
    pub tin: Vec<u32>,
    pub tout: Vec<u32>,
}

pub(super) struct BlockRefCollector(pub(super) Vec<BlockId>);
impl IrVisitor for BlockRefCollector {
    fn visit_block_ref(&mut self, block: BlockId) {
        self.0.push(block);
    }
}

impl SsaCfg {
    /// Builds CFG edges, reachability, RPO ordering, iterative dominators, and Euler tour timestamps.
    pub fn build(func: &SsaFunction) -> Self {
        let count = func.blocks.len();
        let mut successors = vec![Vec::new(); count];
        let mut predecessors = vec![Vec::new(); count];
        let mut refs = BlockRefCollector(Vec::new());
        for (raw, block) in func.blocks.iter() {
            refs.0.clear();
            walk_term(&mut refs, &block.term);
            for &target in &refs.0 {
                if (target.0 as usize) < count {
                    successors[raw as usize].push(target);
                    predecessors[target.0 as usize].push(BlockId(raw));
                }
            }
        }
        let entry = func
            .entry
            .filter(|b| (b.0 as usize) < count)
            .unwrap_or(BlockId(0));
        let mut reachable = vec![false; count];
        let mut postorder = Vec::with_capacity(count);
        if count > 0 {
            let mut stack = vec![(entry.0 as usize, 0_usize)];
            reachable[entry.0 as usize] = true;
            while let Some((node, next_i)) = stack.last_mut() {
                if *next_i < successors[*node].len() {
                    let succ = successors[*node][*next_i].0 as usize;
                    *next_i += 1;
                    if !reachable[succ] {
                        reachable[succ] = true;
                        stack.push((succ, 0));
                    }
                } else {
                    postorder.push(BlockId(*node as u32));
                    stack.pop();
                }
            }
        }
        postorder.reverse();
        let rpo = postorder;
        let mut rpo_num = vec![usize::MAX; count];
        for (pos, bb) in rpo.iter().enumerate() {
            rpo_num[bb.0 as usize] = pos;
        }
        let mut idom = vec![None; count];
        if !rpo.is_empty() {
            idom[entry.0 as usize] = Some(entry);
            let mut changed = true;
            while changed {
                changed = false;
                for &bb in rpo.iter().skip(1) {
                    let mut new_idom = None;
                    for &pred in &predecessors[bb.0 as usize] {
                        if !reachable[pred.0 as usize] || idom[pred.0 as usize].is_none() {
                            continue;
                        }
                        new_idom = Some(match new_idom {
                            None => pred,
                            Some(cur) => intersect_dom(pred, cur, &idom, &rpo_num),
                        });
                    }
                    if new_idom != idom[bb.0 as usize] {
                        idom[bb.0 as usize] = new_idom;
                        changed = true;
                    }
                }
            }
        }
        // Build flat linked-list dominator tree and run iterative Euler-tour DFS.
        let mut tin = vec![0_u32; count];
        let mut tout = vec![0_u32; count];
        if !rpo.is_empty() {
            let mut first_child = vec![u32::MAX; count];
            let mut next_sibling = vec![u32::MAX; count];
            for (i, parent_opt) in idom.iter().enumerate().rev() {
                if let Some(p) = parent_opt {
                    let pi = p.0 as usize;
                    if pi != i {
                        next_sibling[i] = first_child[pi];
                        first_child[pi] = i as u32;
                    }
                }
            }
            let mut timer = 0_u32;
            let e = entry.0 as usize;
            timer += 1;
            tin[e] = timer;
            let mut stack = vec![(e, first_child[e])];
            while let Some((node, next_c)) = stack.last_mut() {
                if *next_c != u32::MAX {
                    let child = *next_c as usize;
                    *next_c = next_sibling[child];
                    timer += 1;
                    tin[child] = timer;
                    stack.push((child, first_child[child]));
                } else {
                    tout[*node] = timer;
                    stack.pop();
                }
            }
        }
        Self {
            entry,
            successors,
            predecessors,
            reachable,
            rpo,
            idom,
            tin,
            tout,
        }
    }

    #[inline]
    pub fn dominates(&self, a: BlockId, b: BlockId) -> bool {
        let (ai, bi) = (a.0 as usize, b.0 as usize);
        if ai >= self.reachable.len()
            || bi >= self.reachable.len()
            || !self.reachable[ai]
            || !self.reachable[bi]
        {
            return false;
        }
        self.tin[ai] <= self.tin[bi] && self.tout[bi] <= self.tout[ai]
    }

    #[inline]
    pub fn strictly_dominates(&self, a: BlockId, b: BlockId) -> bool {
        a != b && self.dominates(a, b)
    }
}

fn intersect_dom(
    mut b1: BlockId,
    mut b2: BlockId,
    idom: &[Option<BlockId>],
    rpo_num: &[usize],
) -> BlockId {
    while b1 != b2 {
        while rpo_num[b1.0 as usize] > rpo_num[b2.0 as usize] {
            b1 = idom[b1.0 as usize].expect("reachable predecessor has idom");
        }
        while rpo_num[b2.0 as usize] > rpo_num[b1.0 as usize] {
            b2 = idom[b2.0 as usize].expect("reachable predecessor has idom");
        }
    }
    b1
}
