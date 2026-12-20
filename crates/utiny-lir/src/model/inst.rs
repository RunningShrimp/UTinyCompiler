use super::*;

/// A single SSA instruction (each `dst` is a fresh SSA definition).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "inst", rename_all = "snake_case")]
pub enum LirInst {
    ConstInt {
        dst: Reg,
        ty: LirType,
        bits: u64,
    },
    ConstBool {
        dst: Reg,
        value: bool,
    },
    ConstFloat {
        dst: Reg,
        ty: LirType,
        bits: u64,
    },
    /// Materialize a dynamic-value literal; `dst` is a `Dyn` handle. Reads no
    /// registers. It is a pure constant (removable when unused) but, unlike the
    /// scalar constants, it is not an arithmetic constant the optimizers fold.
    ConstDyn {
        dst: Reg,
        lit: LirDynLiteral,
    },
    /// Materialize the address of function `function` as a `Ptr` (a plain
    /// function value, not a closure).
    ConstFunc {
        dst: Reg,
        function: usize,
    },
    /// Materialize the address of a named module-level global cell (N-01b,
    /// 2026-12-18, AC-NATIVE-12): every function referencing the name observes
    /// the same storage, so cross-function writes are observable. The emitters
    /// define one zero-initialized (or statically initialized) object per name
    /// and lower references to that address.
    CellAddr {
        dst: Reg,
        name: String,
    },
    /// Box a concrete scalar/pointer value into a fresh `Dyn` handle.
    DynBox {
        dst: Reg,
        src: Reg,
    },
    /// Unbox a `Dyn` handle to the concrete type `to`.
    DynUnbox {
        dst: Reg,
        to: LirType,
        src: Reg,
    },
    /// Apply a dynamic unary operator; the result type comes from the op.
    DynUnary {
        dst: Reg,
        op: LirDynUnaryOp,
        src: Reg,
    },
    /// Apply a dynamic binary operator; the result type comes from the op.
    DynBinary {
        dst: Reg,
        op: LirDynBinaryOp,
        lhs: Reg,
        rhs: Reg,
    },
    /// Apply a dynamic container/attribute operator. `args` are in operand
    /// push order; pure-effect ops define no register.
    DynContainer {
        dst: Option<Reg>,
        op: LirDynContainerOp,
        args: Vec<Reg>,
    },
    /// Apply an opaque slice operation. `args` are in operand-push order and
    /// the result type comes from the op; `Set` defines no register.
    Slice {
        dst: Option<Reg>,
        op: LirSliceOp,
        args: Vec<Reg>,
    },
    /// Apply a string operation. `args` are in operand-push order; the result
    /// type comes from the op.
    Str {
        dst: Reg,
        op: LirStrOp,
        args: Vec<Reg>,
    },
    /// Apply an opaque map operation; a map handle is a `Ptr` and the result type comes from the op.
    Map {
        dst: Option<Reg>,
        op: LirMapOp,
        args: Vec<Reg>,
    },
    /// A stack slot of `size * count` bytes; `dst` is a `Ptr`.
    Alloca {
        dst: Reg,
        size: u64,
        count: Reg,
    },
    BinOp {
        dst: Reg,
        op: BinOpKind,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
        /// Trap when the result does not fit `ty` (checked overflow).
        checked: bool,
    },
    UnOp {
        dst: Reg,
        op: UnOpKind,
        ty: LirType,
        src: Reg,
        /// Trap when the result does not fit `ty` (checked overflow).
        checked: bool,
    },
    /// Comparison of two `ty` operands producing a `Bool` in `dst`.
    Cmp {
        dst: Reg,
        op: CmpOpKind,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
    },
    /// Explicit conversion of `src` from `from` to `to`.
    Cast {
        dst: Reg,
        kind: CastKind,
        from: LirType,
        to: LirType,
        src: Reg,
    },
    /// `dst = base + index * scale` byte address arithmetic; `dst` is a `Ptr`.
    Gep {
        dst: Reg,
        base: Reg,
        index: Reg,
        scale: u64,
    },
    /// `dst = (lhs - rhs) / scale` as an integer.
    PtrDiff {
        dst: Reg,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
        scale: u64,
    },
    Load {
        dst: Reg,
        ty: LirType,
        addr: Reg,
    },
    Store {
        ty: LirType,
        addr: Reg,
        src: Reg,
    },
    Call {
        dst: Option<Reg>,
        ty: Option<LirType>,
        callee: String,
        args: Vec<Reg>,
        /// W13-A: the trailing arguments that are a variadic call's tail (0
        /// for an ordinary fixed-arity call); c11-emit writes `, ...` into
        /// the prototype of a variadic external callee.
        variadic_tail: u32,
    },
    /// Build a closure value: function `function` plus the captured
    /// environment pointer `env`; `dst` is an opaque closure handle (`Ptr`).
    MakeClosure {
        dst: Reg,
        function: usize,
        env: Option<Reg>,
    },
    /// Call through a function value or closure handle. `callee` is a `Ptr`;
    /// `is_closure` prepends the captured environment as the first argument.
    CallIndirect {
        dst: Option<Reg>,
        ty: Option<LirType>,
        callee: Reg,
        args: Vec<Reg>,
        is_closure: bool,
    },
    /// One operation over an opaque interface handle; `dst` is the payload
    /// value, an `ok` bool, a method result or the concrete type id, as the
    /// op declares. The handle itself is a `Ptr`.
    Interface {
        dst: Option<Reg>,
        op: LirInterfaceOp,
        args: Vec<Reg>,
    },
    /// One operation over an opaque channel handle; `dst` is the new channel,
    /// the received element, the `ok` bool or the length/capacity, as the op
    /// declares. The handle itself is a `Ptr`.
    Chan {
        dst: Option<Reg>,
        op: LirChanOp,
        args: Vec<Reg>,
    },
    /// Start a goroutine running `target` with `args`; it produces no value
    /// and the spawn itself cannot fail, budget faults happen inside the
    /// runtime. A direct target names the IR function; an indirect one reads
    /// the function value or closure handle (a `Ptr`) the spawn lists first.
    Spawn {
        target: LirSpawnTarget,
        args: Vec<Reg>,
    },
    /// Select over channel operations: `dst` is the index of the chosen case
    /// as an `I64` (the default case compares equal to `cases.len()`). A
    /// receive case stores its value and `ok` flag through the local
    /// addresses it carries; LIR allows one definition per instruction.
    Select {
        dst: Reg,
        cases: Vec<LirSelectCase>,
        has_default: bool,
        site_id: u32,
    },
    /// Push `thunk` (an opaque function or closure handle, a `Ptr`) onto the
    /// frame defer stack; `recover_block` is the block a panic unwinds to
    /// while the thunk runs (Go recover), when the frontend supplies one.
    DeferPush {
        thunk: Reg,
        recover_block: Option<u32>,
    },
    /// Run the pending deferred thunks of the frame in LIFO order; the
    /// runtime re-executes this instruction until the stack is empty.
    DeferRun,
    /// One operation of the exception family: marking a try region, leaving
    /// it, throwing, catching and clearing. `catch_block` is a plain LIR block
    /// id; the CFG has no edge to it because unwinding stays opaque.
    Exception {
        dst: Option<Reg>,
        op: LirExceptionOp,
        args: Vec<Reg>,
    },
    Phi {
        dst: Reg,
        ty: LirType,
        /// `(predecessor_block_id, incoming_reg)` pairs.
        incomings: Vec<(usize, Reg)>,
    },
    /// W13-A (VA-1 D): a variadic definition's signature marker. It has no
    /// effect and every pass keeps it in place so the c11-emit signature
    /// writer still sees the `...`.
    MarkVariadic,
    /// W13-A: the C11 7.16 va_list builtins. `ap` / `dst` / `src` are pointers
    /// to the va_list storage; c11-emit renders the storage as
    /// `*(__builtin_va_list *)vN`.
    VaStart {
        ap: Reg,
        last_param: u32,
    },
    VaEnd {
        ap: Reg,
    },
    VaCopy {
        dst: Reg,
        src: Reg,
    },
    VaArg {
        dst: Reg,
        ty: LirType,
        ap: Reg,
    },
    /// r14: `__builtin_frame_address(level)` / `__builtin_return_address(level)`.
    FrameAddr {
        dst: Reg,
        level: u32,
    },
    ReturnAddr {
        dst: Reg,
        level: u32,
    },
    /// GNU extended inline assembly block, lowered from `InstructionV2::AsmAt`.
    /// The block is an opaque scheduling barrier: the mid-end must never fold,
    /// duplicate, eliminate or reorder it, the VM refuses to execute it, and
    /// only the C emitter prints it verbatim.
    Asm {
        template: String,
        volatile: bool,
        operands: Vec<LirAsmOperand>,
        clobbers: Vec<String>,
    },
}
