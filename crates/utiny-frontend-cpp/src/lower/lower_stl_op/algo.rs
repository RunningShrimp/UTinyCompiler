use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_algo(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::AlgoSort(elem) | StlCallOp::AlgoStableSort(elem) => {
                let helper = self.algo_helper("sort", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoAccumulate(elem) => {
                let helper = self.algo_helper("accumulate", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoBinarySearch(elem) => {
                let helper = self.algo_helper("binary_search", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoMin(elem) | StlCallOp::AlgoMax(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let b_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(b_slot, et));
                fb.emit(InstructionV2::StoreLocal(b_slot));
                let a_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(a_slot, et));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                let keep_a = fb.new_block();
                let keep_b = fb.new_block();
                let merge = fb.new_block();
                let result = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(result, et));
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::LoadLocal(b_slot));
                let cmp = if matches!(op, StlCallOp::AlgoMin(_)) {
                    CompareOpV2::Lt
                } else {
                    CompareOpV2::Gt
                };
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: cmp,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: keep_a,
                    if_false: keep_b,
                });
                fb.goto(keep_a);
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(keep_b);
                fb.emit(InstructionV2::LoadLocal(b_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(merge);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::AlgoClamp(elem) => {
                // clamp(v, lo, hi)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                self.lower_expr(fb, &args[2], bag);
                let et = self.ty(elem);
                let hi_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(hi_slot, et));
                fb.emit(InstructionV2::StoreLocal(hi_slot));
                let lo_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(lo_slot, et));
                fb.emit(InstructionV2::StoreLocal(lo_slot));
                let v_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(v_slot, et));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                // v < lo ? lo : (v > hi ? hi : v)
                let use_lo = fb.new_block();
                let check_hi = fb.new_block();
                let use_hi = fb.new_block();
                let use_v = fb.new_block();
                let merge = fb.new_block();
                let result = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(result, et));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(lo_slot));
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: CompareOpV2::Lt,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: use_lo,
                    if_false: check_hi,
                });
                fb.goto(use_lo);
                fb.emit(InstructionV2::LoadLocal(lo_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(check_hi);
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(hi_slot));
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: CompareOpV2::Gt,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: use_hi,
                    if_false: use_v,
                });
                fb.goto(use_hi);
                fb.emit(InstructionV2::LoadLocal(hi_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(use_v);
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(merge);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::AlgoSwap(_) => {
                // swap(a, b): tmp = a; a = b; b = tmp
                // Mirror the proven `lower_assign` path (stash_expr + lower_store_local),
                // which manages the operand stack exactly like every working assignment.
                let tmp = self.stash_expr(fb, &args[0], bag);
                let b_tmp = self.stash_expr(fb, &args[1], bag);
                self.lower_store_local(fb, &args[0], b_tmp, bag);
                self.lower_store_local(fb, &args[1], tmp, bag);
            }
            StlCallOp::AlgoReverse(elem)
            | StlCallOp::AlgoFill(elem)
            | StlCallOp::AlgoCopy(elem)
            | StlCallOp::AlgoFind(elem)
            | StlCallOp::AlgoCount(elem)
            | StlCallOp::AlgoLowerBound(elem)
            | StlCallOp::AlgoUpperBound(elem) => {
                let name = match op {
                    StlCallOp::AlgoReverse(_) => "reverse",
                    StlCallOp::AlgoFill(_) => "fill",
                    StlCallOp::AlgoCopy(_) => "copy",
                    StlCallOp::AlgoFind(_) => "find",
                    StlCallOp::AlgoCount(_) => "count",
                    StlCallOp::AlgoLowerBound(_) => "lower_bound",
                    _ => "upper_bound",
                };
                let helper = self.algo_helper(name, elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoTransform(_) | StlCallOp::AlgoFindIf(_) | StlCallOp::AlgoCountIf(_) => {
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::ConstUnit);
            }
            _ => unreachable!("algo STL operations are dispatched from lower_stl_op"),
        }
    }
}
