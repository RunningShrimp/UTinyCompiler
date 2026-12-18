use super::support::*;
use super::*;

// 10. VM32 & VM64 runtime faults
pub(super) fn add_vm_rules(reg: &mut ExplainRegistry) {
    register_uniform_family(
        reg,
        RuleMeta {
            category: "runtime_fault",
            stage: "runtime",
            profiles: ALL_PROFILES,
            action_kind: "inspect",
            action_target: "runtime",
        },
        &[
            (
                "E-VM-ARGUMENTS",
                "VM invocation received wrong arguments",
                "VM entry invocation arguments must match the entry function signature",
            ),
            (
                "E-VM-ARRAY-BOUNDS",
                "runtime array index out of bounds",
                "array indexing at runtime must satisfy `0 <= index < len`",
            ),
            (
                "E-VM-BUDGET",
                "VM execution exceeded instruction step budget",
                "execution halts deterministically when `--max-steps` is exhausted; check for infinite loops or increase budget",
            ),
            (
                "E-VM-CHAN-CAP",
                "invalid channel capacity in `make(chan T, cap)`",
                "channel capacity must be non-negative and within deterministic VM limits",
            ),
            (
                "E-VM-CLOSE-CLOSED-CHAN",
                "attempted to close an already closed channel",
                "closing a channel more than once causes a deterministic runtime fault",
            ),
            (
                "E-VM-CLOSE-NIL-CHAN",
                "attempted to close a nil channel",
                "`close` requires an initialized non-nil channel",
            ),
            (
                "E-VM-CONST-WRITE",
                "runtime write to immutable/const allocation",
                "memory allocated as read-only or const cannot be mutated at runtime",
            ),
            (
                "E-VM-DANGLING-PTR",
                "dereference of freed or out-of-scope allocation",
                "pointers may only dereference live allocations",
            ),
            (
                "E-VM-DEADLOCK",
                "all goroutines are blocked — deterministic deadlock",
                "when every active goroutine is blocked on channels and `main` has not returned, the scheduler traps with E-VM-DEADLOCK",
            ),
            (
                "E-VM-DIVIDE-BY-ZERO",
                "runtime integer division or remainder by zero",
                "guard integer `/` and `%` divisors against zero before executing the division",
            ),
            (
                "E-VM-DOUBLE-FREE",
                "attempted double free or invalid heap handle",
                "each dynamic allocation may be freed at most once",
            ),
            (
                "E-VM-FLOAT-TO-INT",
                "undefined C11 float-to-integer conversion",
                "C11 float-to-integer conversions trap when the value is NaN, infinite, or outside target integer bounds",
            ),
            (
                "E-VM-FRAME-BUDGET",
                "VM call stack exceeded `--max-frames` limit",
                "recursion depth must stay within `--max-frames` to prevent unbounded call stacks",
            ),
            (
                "E-VM-FUNC-PTR-CAST",
                "integer-to-function-pointer cast cannot materialize an unnamed function in the VM",
                "VM function pointers only carry a function index, so casting a nonzero integer materializes no function; integer 0 casts to the legal null function pointer, and full value semantics require the native channel",
            ),
            (
                "E-VM-FUNCTION",
                "VM could not resolve target function",
                "VM calls must target a verified function present in the loaded artifact",
            ),
            (
                "E-VM-GOROUTINE-BUDGET",
                "goroutine spawn limit exceeded",
                "concurrent goroutines in `utiny-vm64-v2` are bounded by the deterministic goroutine budget",
            ),
            (
                "E-VM-MEMORY-BUDGET",
                "VM deterministic heap memory budget exceeded",
                "total live VM allocations must remain within the deterministic memory budget",
            ),
            (
                "E-VM-NEGATIVE-SHIFT",
                "bit shift by a negative shift count",
                "shift counts must be non-negative at runtime",
            ),
            (
                "E-VM-NIL-INTERFACE",
                "method call or dereference on a nil interface",
                "verify that an interface value holds a concrete value before invoking methods on it",
            ),
            (
                "E-VM-NIL-MAP-WRITE",
                "assignment to entry in a nil Go map",
                "initialize maps with `make(map[K]V)` or a map literal before writing keys",
            ),
            (
                "E-VM-NULL-CALL",
                "attempted call through null or nil function pointer",
                "check function pointers and closure values for non-null before calling",
            ),
            (
                "E-VM-NULL-DEREF",
                "dereference of a null or nil pointer",
                "guard pointers against null/nil before loading or storing through them",
            ),
            (
                "E-VM-OUTPUT-BUDGET",
                "deterministic stdout/stderr output buffer exceeded",
                "captured program stdout/stderr must remain within the deterministic output buffer limit",
            ),
            (
                "E-VM-OVERFLOW",
                "checked signed integer arithmetic overflow",
                "C0 and C11 signed integer overflow traps deterministically at the arithmetic operator",
            ),
            (
                "E-VM-PTR-ALIGN",
                "misaligned pointer memory access",
                "pointer loads and stores must respect the natural alignment of the target type",
            ),
            (
                "E-VM-PTR-BOUNDS",
                "pointer access out of allocation bounds",
                "pointer dereferences must lie completely within the backing allocation's byte range",
            ),
            (
                "E-VM-PTR-PROVENANCE",
                "pointer comparison or subtraction across distinct allocations",
                "pointer subtraction and ordered pointer comparisons require pointers derived from the same allocation",
            ),
            (
                "E-VM-SEND-CLOSED-CHAN",
                "attempted send on a closed channel",
                "sending to a closed channel traps deterministically at runtime",
            ),
            (
                "E-VM-SHIFT-OVERFLOW",
                "C11 shift count equals or exceeds operand bit width",
                "C11 shift amounts must be strictly less than the bit width of the promoted left operand",
            ),
            (
                "E-VM-SLICE-BOUNDS",
                "runtime slice index or subslice range out of bounds",
                "slice indices must satisfy `0 <= i < len(s)` and subslices must satisfy `0 <= low <= high <= cap(s)`",
            ),
            (
                "E-VM-SLICE-CAP",
                "invalid slice length or capacity in `make`",
                "`make([]T, len, cap)` requires `0 <= len <= cap` within VM limits",
            ),
            (
                "E-VM-STRING-BOUNDS",
                "runtime string byte index or slice out of bounds",
                "string indexing and slicing must remain within `0..=len(s)`",
            ),
            (
                "E-VM-TYPE-ASSERT",
                "failed unchecked Go interface type assertion",
                "use the comma-ok form `v, ok := x.(T)` when the dynamic interface type is not guaranteed",
            ),
        ],
    );

    // TEST-EXPLAIN-AUTHORITATIVE-EXAMPLES: E-VM-ASM carries an authoritative example
    // instead of the generic `E-VM-*` placeholder. No operand/bounds/budget guard
    // makes inline assembly executable on the VM; the only remedy is the native
    // `c11-emit` path, so the placeholder's "guard operands ..." fix would mislead.
    reg.register(ExplainRule {
        explain_id: "E-VM-ASM".to_owned(),
        code: "E-VM-ASM".to_owned(),
        category: "runtime_fault".to_owned(),
        stage: "runtime".to_owned(),
        summary: "inline assembly cannot execute on the portable VM".to_owned(),
        rule: "the deterministic VM stays a pure-software verification oracle and refuses `AsmAt` blocks; build with the `c11-emit` native backend to run programs that use inline assembly".to_owned(),
        applicable_profiles: ALL_PROFILES.iter().map(|p| (*p).to_owned()).collect(),
        examples: vec![ExplainExample {
            bad: "utiny run --artifact app.utir   // the program reaches an `asm` block: the VM refuses to execute it (E-VM-ASM)".to_owned(),
            good: "utiny build --target native --backend c11-emit  // asm blocks pass through verbatim to the native compiler".to_owned(),
            note: None,
        }],
    });
}
