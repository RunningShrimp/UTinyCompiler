//! K-14: the per-function body lowerer state, moved out of `local.rs` so the
//! 300-line source ratchet keeps headroom, and extended with block-scope
//! `extern` function-declaration scopes (C11 6.2.2p5): one layer per block,
//! visible only until the block ends, exactly like `scopes`.
use super::*;

/// One path's definite-assignment snapshot (one map per scope layer).
pub(super) type InitSnapEntry = (InitState, bool, ValueFact);
pub(super) type InitSnap = Vec<BTreeMap<String, InitSnapEntry>>;
/// Forward `goto` snapshots keyed by the resolved target block.
pub(super) type GotoEdgeSnaps = BTreeMap<usize, Vec<GotoEdgeSnap>>;

/// Per-path state of a local boolean/integer flag: it either was assigned a
/// known zero (cannot be truthy) or implies that the listed locals are
/// initialized when it is truthy. An absent key means no known guarantee.
#[derive(Clone)]
pub(super) enum FlagState {
    Zero,
    /// The flag was assigned a known non-zero constant on this path.
    Truthy(Vec<(String, Range<usize>)>),
    Implies(Vec<(String, Range<usize>)>),
}

pub(super) struct BodyLowerer<'a, 'facts, 'bag> {
    pub(super) tokens: &'a [Token],
    pub(super) index: usize,
    pub(super) source_len: usize,
    pub(super) file: &'a str,
    pub(super) function: &'a str,
    pub(super) return_type: C11Type,
    /// W13-A: the function being lowered is a variadic definition (`...`).
    pub(super) function_is_variadic: bool,
    /// W13-A fix (RP17): name and 0-based signature index of the last named
    /// parameter of a variadic definition; `None` for fixed-arity functions.
    pub(super) variadic_last_param: Option<(String, u32)>,
    pub(super) visible: &'a BTreeMap<&'a str, &'a Signature>,
    pub(super) symbols: &'a Symbols<'a>,
    pub(super) env: &'a mut C11TypeEnv,
    pub(super) facts: Option<&'facts mut AnalysisFacts>,
    pub(super) emit_ir: bool,
    pub(super) addressed: BTreeSet<String>,
    /// Token-derived escape/alias summary for guard tokens, computed once per
    /// function body (`guard_escapes`).
    pub(super) guard_escapes: GuardEscapes,
    pub(super) scopes: Vec<BTreeMap<String, Local>>,
    pub(super) block_fn_scopes: Vec<BTreeMap<String, Signature>>,
    pub(super) loops: Vec<LoopCtx>,
    /// r18 card 24: non-zero while lowering a loop condition or `for` post
    /// expression; loop-carried release must not borrow an enclosing loop.
    pub(super) loop_control_depth: usize,
    pub(super) slot_alloc: SlotAllocator,
    /// Token start index of each pushed lexical scope (parallel to `scopes`),
    /// used to refuse local-slot reuse when a label/case can jump into it.
    pub(super) pushed_scope_starts: Vec<usize>,
    pub(super) blocks: Vec<BlockIrV2>,
    pub(super) current: Option<usize>,
    pub(super) labels: BTreeMap<String, usize>,
    /// Labels targeted by a `goto` parsed in a reachable region. A label
    /// defines a new reachable entry only when the sequential flow reaches it
    /// or a reachable `goto` targets it (kernel `slab_empty:` sits after an
    /// unconditional early return whose `goto` is itself unreachable).
    pub(super) reachable_labels: BTreeSet<String>,
    /// r15 card 3: GNU `__label__` local label scopes, innermost last. A
    /// declared name shadows function-scope labels until its block ends; the
    /// block id is allocated lazily on first goto/definition.
    pub(super) label_scopes: Vec<BTreeMap<String, Option<usize>>>,
    /// r18-c74: real label definitions recorded by `parse_labeled_statement`
    /// as `(name, token index)`, including GNU `__label__` local labels.
    /// `for_post_detour_fn` intersects these with the loop body token range;
    /// ternary/bitfield/case colons are never recorded.
    pub(super) label_positions: Vec<(String, usize)>,
    /// r15 card 4: init-state snapshots of forward `goto` edges keyed by the
    /// resolved target block; merged into the sequential state when the
    /// labeled statement binds (§ an asm goto edge table keyed by name).
    pub(super) goto_edges: GotoEdgeSnaps,
    pub(super) bag: Option<&'bag mut DiagnosticBag>,
    pub(super) recovery_steps: usize,
    pub(super) last_poison_root: Option<String>,
    pub(super) cascade_recorded_in_expr: bool,
    pub(super) expr_depth: usize,
    pub(super) block_depth: usize,
    pub(super) last_terminator_span: Option<Range<usize>>,
    pub(super) last_stmt_had_fallthrough_attr: bool,
    /// GNU statement expression: while lowering an embedded `{ ... }` block
    /// the final expression statement's value stays on the IR stack.
    /// Statement-expression nesting: `usize::MAX` = not inside one; `1` =
    /// the root block (its final expression statement yields the value);
    /// `>= 2` = nested blocks (loop/if bodies) that must not leak values.
    pub(super) stmt_expr_depth: usize,
    pub(super) stmt_expr_result_ty: Option<C11Type>,
    pub(super) int128_reported: bool, // K-15 gate: one E-ABI-INT128 diag per function body
    /// r14 card 10: nesting depth of constant-unselected branches; strict
    /// runtime checks (constant division by zero, signed overflow) are not
    /// diagnosed in code that is provably never evaluated.
    pub(super) const_dead: u32,
    /// r18 card 42: a nested block or label restored live flow after a dead
    /// region and its restored path can fall through to the next statement.
    pub(super) flow_restored_fallthrough: bool,
    /// r15 card 22: local variables known truthy while lowering the RHS of
    /// `&&` (their non-null state may discharge a label-merged init guard).
    pub(super) truthy_locals: Vec<String>,
    /// r18-c66: linear truthiness facts persisted across early-exit branches.
    pub(super) flow_truthy: Vec<String>,
    /// r18: boolean flags assigned truthy in a branch imply the locals that
    /// were initialized at that assignment (`flag_implications_fn.rs`).
    pub(super) flag_implies: BTreeMap<String, FlagState>,
    /// r18-c86: loop-free predicate/path-fact gate for this function body.
    pub(super) predicate_paths_enabled: bool,
    /// r18-c86: summarized predicates called with a simple local argument.
    pub(super) predicate_arg_vars: BTreeMap<String, BTreeSet<String>>,
    /// r18-c68: outer state saved by active shadow declarations, one layer
    /// per local scope (matching `scopes`).
    pub(super) shadow_saves: Vec<BTreeMap<String, ShadowSave>>,
    /// AG-2 `asm goto` label bookkeeping (`asm_goto_flow.rs`).
    pub(super) asm_goto: AsmGotoCtx,
    /// r18-K1: pointer-origin provenance passes enabled for this body.
    pub(super) origin_proofs_enabled: bool,
    /// r18-K1: condition facts of lexically enclosing `if` branches.
    pub(super) origin_fact_frames: Vec<Vec<OriginFact>>,
    /// r18-K1: non-zero inside ternary / short-circuit conditional branches.
    pub(super) conditional_expr_depth: usize,
}
