use super::support::*;
use super::*;

// 13. temporal UB tracing under check --miri (P5.1d, ADR-018 Phase 5)
pub(super) fn add_ub_rules(reg: &mut ExplainRegistry) {
    register_uniform_family(
        reg,
        RuleMeta {
            category: "project_config",
            stage: "project_input",
            profiles: ALL_PROFILES,
            action_kind: "inspect",
            action_target: "artifact",
        },
        &[
            (
                "E-UB-USE-AFTER-FREE",
                "heap allocation was used after being freed",
                "check --miri traces every allocation to its last free; any load or store through a pointer that aliases a freed allocation is undefined behavior. Re-order the code so the final use happens before free, or allocate again if two owners need independent lifetimes",
            ),
            (
                "E-UB-DOUBLE-FREE",
                "heap allocation was freed twice",
                "freeing the same allocation twice corrupts the allocator; after the first free the pointer is invalid and must not be freed or used again. Restructure ownership so exactly one free site runs per allocation",
            ),
            (
                "E-UB-UNINITIALIZED-READ",
                "heap allocation was read before it was initialized",
                "check --miri only treats a heap allocation as initialized after a store through the pointer, or when the allocator zero-fills it (calloc). Store a value before loading, or use a zero-initializing allocator, so the read is defined",
            ),
            (
                "E-UB-LEAK",
                "heap allocation was never freed",
                "check --miri tracks every allocation to the end of the program; an allocation that is still live at exit is a leak. Free the allocation on every path that outlives its use, or hand ownership to a structure that frees it",
            ),
            (
                "E-UB-NULL-DEREF",
                "the proven-null constant `null` was dereferenced",
                "check --miri tracks `null` constants through casts and locals; loading or storing through a pointer whose value is provably `null` crashes. Guard the pointer before the dereference, or pass a real allocation",
            ),
            (
                "E-UB-NULL-ARG",
                "the proven-null constant `null` was passed to a callee that dereferences it on every path",
                "check --miri summarizes which parameters each function dereferences unconditionally; passing `null` into such a parameter crashes inside the callee. Check the pointer for `null` before the call, or make the callee tolerate missing data",
            ),
            (
                "E-UB-PTR-OUT-OF-BOUNDS",
                "pointer arithmetic stepped past the end of a provably fixed-size allocation",
                "check --miri tracks constant-size heap allocations and constant pointer offsets; an offset at or past the allocation size already crashes on first use. Keep the offset inside the allocation, or grow it with a larger count",
            ),
        ],
    );
}
