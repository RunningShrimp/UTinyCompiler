//! `InstructionV2`: the flat, verified IR v2 instruction set (T12 split of
//! the former single-file inst.rs; review r2 decision 25). The enum is kept
//! whole on purpose: splitting variants across files would fight the serde
//! tag model and the exhaustive verifier matches.

use serde::{Deserialize, Serialize};

use utiny_core::diagnostic::SourceSpan;

use super::ops::{AsmOperandV2, CastMode, CompareOpV2, ComplexOp, FloatOp, IntOp, OverflowMode};
use super::program::{
    DynBinaryOp, DynContainerOp, DynLiteral, DynUnaryOp, SelectCaseOp, StdlibBuiltinOp,
};
use crate::v2::types::TypeId;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum InstructionV2 {
    ConstUnit,
    ConstBool(bool),
    ConstInt {
        ty: TypeId,
        bits: u64,
    },
    ConstFloat {
        ty: TypeId,
        bits: u64,
    },
    ConstComplex {
        ty: TypeId,
        re_bits: u64,
        im_bits: u64,
    },
    ConstString(Vec<u8>),
    ConstNull(TypeId),
    ConstFunc {
        ty: TypeId,
        function: usize,
    },
    ZeroInit(TypeId),
    Local(usize, TypeId),
    LoadLocal(usize),
    StoreLocal(usize),
    MakeArray {
        ty: TypeId,
        len: u64,
    },
    MakeStruct {
        ty: TypeId,
    },
    MakeUnion {
        ty: TypeId,
        field_idx: usize,
    },
    IndexArrayAt {
        ty: TypeId,
        source: SourceSpan,
    },
    SetArrayElemAt {
        ty: TypeId,
        source: SourceSpan,
    },
    ProjectField {
        ty: TypeId,
        field_idx: usize,
    },
    SetField {
        ty: TypeId,
        field_idx: usize,
    },
    ReadUnionFieldAt {
        ty: TypeId,
        field_idx: usize,
        source: SourceSpan,
    },
    WriteUnionFieldAt {
        ty: TypeId,
        field_idx: usize,
        source: SourceSpan,
    },
    WrapNamed {
        from: TypeId,
        to: TypeId,
    },
    UnwrapNamed {
        from: TypeId,
        to: TypeId,
    },
    // Deterministic memory, scope & pointers (M3)
    ScopeEnter,
    ScopeExit,
    StackAllocAt {
        ptr_ty: TypeId,
        count_on_stack: bool,
        readonly: bool,
        source: SourceSpan,
    },
    HeapAllocAt {
        ptr_ty: TypeId,
        count_on_stack: bool,
        source: SourceSpan,
    },
    /// Pushes the pointer of a named program-level shared cell. Cells live in
    /// the VM/global storage, not in any frame, so every function (and every
    /// goroutine) observes the same storage. This is the lowering target for
    /// real file-scope globals (R2-01 rework, 2026-12-13).
    GlobalCell {
        name: String,
        ptr_ty: TypeId,
        source: SourceSpan,
    },
    HeapFreeAt {
        ptr_ty: TypeId,
        source: SourceSpan,
    },
    MarkReadonly {
        ptr_ty: TypeId,
    },
    LoadPtrAt {
        ptr_ty: TypeId,
        volatile: bool,
        atomic: bool,
        source: SourceSpan,
    },
    StorePtrAt {
        ptr_ty: TypeId,
        volatile: bool,
        atomic: bool,
        source: SourceSpan,
    },
    PtrAddAt {
        ptr_ty: TypeId,
        source: SourceSpan,
    },
    PtrDiffAt {
        ptr_ty: TypeId,
        source: SourceSpan,
    },
    FieldPtr {
        ptr_ty: TypeId,
        field_idx: usize,
        out_ptr_ty: TypeId,
    },
    // Strings & slices (M3)
    SliceMakeAt {
        slice_ty: TypeId,
        has_cap: bool,
        source: SourceSpan,
    },
    SliceSubAt {
        slice_ty: TypeId,
        has_max: bool,
        source: SourceSpan,
    },
    SliceLen(TypeId),
    SliceCap(TypeId),
    SliceGetAt {
        slice_ty: TypeId,
        source: SourceSpan,
    },
    SliceSetAt {
        slice_ty: TypeId,
        source: SourceSpan,
    },
    SliceAppendAt {
        slice_ty: TypeId,
        source: SourceSpan,
    },
    SliceCopyAt {
        slice_ty: TypeId,
        source: SourceSpan,
    },
    StringLen,
    StringIndexAt {
        source: SourceSpan,
    },
    StringSliceAt {
        source: SourceSpan,
    },
    StringConcatAt {
        source: SourceSpan,
    },
    // Arithmetic, compare, casts & calls
    IntOpAt {
        ty: TypeId,
        op: IntOp,
        overflow: OverflowMode,
        source: SourceSpan,
    },
    FloatOpAt {
        ty: TypeId,
        op: FloatOp,
        source: SourceSpan,
    },
    ComplexOpAt {
        ty: TypeId,
        op: ComplexOp,
        source: SourceSpan,
    },
    CompareAt {
        ty: TypeId,
        op: CompareOpV2,
        source: SourceSpan,
    },
    Not,
    CastAt {
        from: TypeId,
        to: TypeId,
        mode: CastMode,
        source: SourceSpan,
    },
    CallDirect {
        function: usize,
    },
    CallExtern {
        import_idx: usize,
    },
    CallIndirectAt {
        func_ty: TypeId,
        source: SourceSpan,
    },
    // W12-A (ABI-CC-07, user ruling 2026-12-19): variadic CALLS. The fixed
    // parameters sit on the operand stack exactly as for the non-variadic
    // call; `tail` operands follow them, the last one on top, each one a
    // scalar or a pointer (the default argument promotions already applied).
    CallDirectVariadic {
        function: usize,
        tail: u32,
    },
    CallExternVariadic {
        import_idx: usize,
        tail: u32,
    },
    CallIndirectVariadic {
        func_ty: TypeId,
        tail: u32,
        source: SourceSpan,
    },
    // W13-A (VA-1 D, ABI-CC-07): variadic function DEFINITIONS. `MarkVariadic`
    // is a no-stack-effect marker on a variadic definition (LIR turns it into
    // the `is_variadic` signature flag c11-emit writes as `...`). The four
    // va_list builtins (C11 7.16) consume pointers to the va_list storage;
    // `VaCopy` pops dst then src and `VaArg` pushes a value of `ty`.
    MarkVariadic,
    VaStart {
        ptr_ty: TypeId,
        last_param: u32,
        source: SourceSpan,
    },
    VaEnd {
        ptr_ty: TypeId,
        source: SourceSpan,
    },
    VaCopy {
        ptr_ty: TypeId,
        source: SourceSpan,
    },
    VaArg {
        ptr_ty: TypeId,
        ty: TypeId,
        source: SourceSpan,
    },
    // r14 card 3: GNU address builtins (`__builtin_frame_address(level)`,
    // `__builtin_return_address(level)`); both push a `void *`.
    FrameAddr {
        ptr_ty: TypeId,
        level: u32,
        source: SourceSpan,
    },
    ReturnAddr {
        ptr_ty: TypeId,
        level: u32,
        source: SourceSpan,
    },
    // M4: Maps, Closures & Interface Dynamic Dispatch
    MapMake {
        map_ty: TypeId,
    },
    MapGetAt {
        map_ty: TypeId,
        source: SourceSpan,
    },
    MapSetAt {
        map_ty: TypeId,
        source: SourceSpan,
    },
    MapDeleteAt {
        map_ty: TypeId,
        source: SourceSpan,
    },
    MapLen(TypeId),
    MapEntriesAt {
        map_ty: TypeId,
        keys_slice_ty: TypeId,
        vals_slice_ty: TypeId,
        source: SourceSpan,
    },
    MakeClosure {
        func_ty: TypeId,
        function: usize,
        env_ptr_ty: Option<TypeId>,
    },
    MakeInterface {
        iface_ty: TypeId,
        concrete_ty: TypeId,
        itable_idx: Option<usize>,
    },
    WidenInterface {
        src_iface_ty: TypeId,
        dst_iface_ty: TypeId,
    },
    CallInterfaceAt {
        iface_ty: TypeId,
        method_idx: usize,
        source: SourceSpan,
    },
    TypeAssertAt {
        src_iface_ty: TypeId,
        target_ty: TypeId,
        checked: bool,
        source: SourceSpan,
    },
    InterfaceTypeId(TypeId),
    // M5: Deterministic Channels & Single-Thread Cooperative Goroutines
    ChanMakeAt {
        chan_ty: TypeId,
        source: SourceSpan,
    },
    ChanSendAt {
        chan_ty: TypeId,
        source: SourceSpan,
    },
    ChanRecvAt {
        chan_ty: TypeId,
        checked: bool,
        source: SourceSpan,
    },
    ChanCloseAt {
        chan_ty: TypeId,
        source: SourceSpan,
    },
    ChanLen(TypeId),
    ChanCap(TypeId),
    SpawnGoroutineDirect {
        function: usize,
        source: SourceSpan,
    },
    SpawnGoroutineIndirect {
        func_ty: TypeId,
        source: SourceSpan,
    },
    SelectAt {
        cases: Vec<SelectCaseOp>,
        has_default: bool,
        site_id: u32,
        source: SourceSpan,
    },
    BuiltinAt {
        op: StdlibBuiltinOp,
        aux_ty: Option<TypeId>,
        source: SourceSpan,
    },
    // SPEC-STD-001: Deterministic Go defer / panic / recover unwinding
    DeferPush {
        func_ty: TypeId,
        recover_block: Option<usize>,
    },
    DeferRun {
        source: SourceSpan,
    },
    PanicAt {
        any_ty: TypeId,
        source: SourceSpan,
    },
    Recover {
        any_ty: TypeId,
    },
    /// Creates a Go slice view aliasing an in-memory fixed array pointer (`arr_ptr -> []T`).
    SliceFromArrayPtr {
        slice_ty: TypeId,
        array_ptr_ty: TypeId,
    },
    // ADR-017: Algebraic tagged sum types
    MakeTaggedEnum {
        ty: TypeId,
        variant_idx: usize,
    },
    TaggedEnumTag {
        ty: TypeId,
    },
    TaggedEnumPayloadAt {
        ty: TypeId,
        variant_idx: usize,
        field_idx: usize,
        source: SourceSpan,
    },
    // ADR-017: Deterministic boxed dynamic values
    DynBox {
        from_ty: TypeId,
    },
    DynUnboxAt {
        to_ty: TypeId,
        source: SourceSpan,
    },
    DynConst {
        lit: DynLiteral,
    },
    DynUnaryAt {
        op: DynUnaryOp,
        source: SourceSpan,
    },
    DynBinaryAt {
        op: DynBinaryOp,
        source: SourceSpan,
    },
    DynContainerAt {
        op: DynContainerOp,
        arity: usize,
        source: SourceSpan,
    },
    // ADR-017: Deterministic RAII scope cleanup & structured exception unwinding
    CleanupPush {
        func_ty: TypeId,
    },
    TryPush {
        catch_block: usize,
        exc_ty: TypeId,
    },
    TryPop,
    ThrowAt {
        exc_ty: TypeId,
        source: SourceSpan,
    },
    CatchValue {
        exc_ty: TypeId,
    },
    RethrowAt {
        source: SourceSpan,
    },
    ClearException,
    // ADR-017: Deterministic Rc & RefCell handles
    RcNewAt {
        rc_ty: TypeId,
        mutable: bool,
        source: SourceSpan,
    },
    RcClone {
        rc_ty: TypeId,
    },
    RcDropAt {
        rc_ty: TypeId,
        source: SourceSpan,
    },
    RcDerefAt {
        rc_ty: TypeId,
        source: SourceSpan,
    },
    RcAsPtrAt {
        rc_ty: TypeId,
        out_ptr_ty: TypeId,
        source: SourceSpan,
    },
    RcStrongCount {
        rc_ty: TypeId,
    },
    RefCellNewAt {
        cell_ty: TypeId,
        source: SourceSpan,
    },
    RefCellBorrowAt {
        cell_ty: TypeId,
        ptr_ty: TypeId,
        mutable: bool,
        source: SourceSpan,
    },
    RefCellReleaseAt {
        cell_ty: TypeId,
        mutable: bool,
        source: SourceSpan,
    },
    Drop,
    /// GNU extended inline assembly (`c11-native/0.5`, user ruling
    /// 2026-12-14): opaque to the mid end — no folding, no DCE, no reordering
    /// across it. The deterministic VM refuses execution (`E-VM-ASM`); the
    /// `c11-emit` backend prints the block verbatim for the downstream native
    /// compiler. Operand stack order: outputs (pointers) first, then inputs
    /// (values), mirroring the call-argument convention.
    AsmAt {
        template: String,
        volatile: bool,
        operands: Vec<AsmOperandV2>,
        clobbers: Vec<String>,
        source: SourceSpan,
    },
}
