//! IR v2 instruction/program surface (T12 split of the former 733-line
//! single-file inst.rs; review r2 decision 25). Re-exports keep every
//! crate::v2::inst::X path stable for downstream consumers.

use crate::v2::types::TypeId;
use crate::v2::types::TypeTable;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use utiny_base::diagnostic::SourceSpan;

// --- instruction ---
// `InstructionV2`: the flat, verified IR v2 instruction set (T12 split of
// the former single-file inst.rs; review r2 decision 25). The enum is kept
// whole on purpose: splitting variants across files would fight the serde
// tag model and the exhaustive verifier matches.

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
    /// `llvm-ir` backend currently refuses it (`E-NATIVE-ASM`) pending Wave 2
    /// LLVM InlineAsm/CallBr lowering. Operand stack order: outputs (pointers) first, then inputs
    /// (values), mirroring the call-argument convention.
    AsmAt {
        template: String,
        volatile: bool,
        operands: Vec<AsmOperandV2>,
        clobbers: Vec<String>,
        source: SourceSpan,
    },
}

// --- ops ---
// Block terminators and opcode enums for IR v2 (T12 split of the former
// single-file inst.rs; review r2 decision 25).

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminatorV2 {
    Return { count: usize },
    Jump { target: usize },
    Branch { if_true: usize, if_false: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComplexOp {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
    Real,
    Imag,
    Make,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverflowMode {
    Checked,
    UnsignedWrap,
    Wrapping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOpV2 {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastMode {
    IntToInt,
    IntToFloat,
    FloatToIntC11,
    FloatToIntGo,
    FloatToFloat,
    ScalarToBool,
    BoolToInt,
    FloatToComplex,
    ComplexToComplex,
    PtrToPtr,
    PtrToInt,
    IntToPtr,
    BytesToString,
    StringToBytes,
    RunesToString,
    StringToRunes,
    RuneToString,
    /// C string literal decay: materialize the string value as an immutable
    /// global buffer and hand out its address (cpp lane StrLit -> char*).
    StrToPtr,
    ChanToDir,
}

/// One GNU inline-assembly operand (user ruling 2026-12-14, `c11-native/0.5`).
/// Output operands carry the lvalue's pointer on the stack, input operands
/// carry their value; the mid end treats every operand as an opaque barrier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsmOperandV2 {
    /// Optional `[symbol]` operand name from the source.
    pub name: Option<String>,
    /// Constraint letters as written (for example `=r`, `+r`, `0`, `i`).
    pub constraint: String,
    /// IR type of the stack value backing the operand.
    pub ty: TypeId,
    /// True for output operands (stack slot holds a pointer).
    pub is_output: bool,
}

#[derive(Debug, Clone)]
pub struct VerifiedIrV2 {
    pub(crate) program: ProgramIrV2,
    pub(crate) language_profile: String,
}

impl VerifiedIrV2 {
    pub fn program(&self) -> &ProgramIrV2 {
        &self.program
    }

    pub fn language_profile(&self) -> &str {
        &self.language_profile
    }
}

// --- program ---
// Program-shape IR v2 types (T12 split of the former single-file
// inst.rs; review r2 decision 25). Public paths are preserved by the
// re-exports in the parent inst module.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StdlibBuiltinOp {
    WriteStdoutByte, // i32 -> i32
    WriteStdoutStr,  // String -> i64
    WriteStderrStr,  // String -> i64
    AllocBytes,      // u64 -> void* (out_ty)
    ReallocBytes,    // (void*, u64) -> void* (out_ty)
    FreeBytes,       // void* -> unit
    MemCopy,         // (void* dst, const void* src, u64 n) -> void* (dst, provenance-preserving!)
    MathSqrt,        // f64 -> f64
    MathFloor,       // f64 -> f64
    MathCeil,        // f64 -> f64
    MathFabs,        // f64 -> f64
    MathPow,         // (f64, f64) -> f64
    MathFmod,        // (f64, f64) -> f64
    MathSin,         // f64 -> f64
    MathCos,         // f64 -> f64
    MathLog,         // f64 -> f64
    MathExp,         // f64 -> f64
    MathTan,         // f64 -> f64
    MathAtan2,       // (f64, f64) -> f64
    MathRound,       // f64 -> f64
    MathTrunc,       // f64 -> f64
    FormatI64,       // i64 -> String
    FormatU64,       // u64 -> String
    FormatF64,       // f64 -> String
    FormatF64Prec,   // (f64, i32) -> String
    ParseI64,        // String -> (i64, bool)
    ParseF64,        // String -> (f64, bool)
    Utf8CharLen,     // String -> i64
    Utf8DecodeChar, // (String, i64) -> (u32, i64)  (scalar codepoint, byte width; 0 on invalid/eof)
    Utf8EncodeChar, // u32 -> String
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum DynLiteral {
    Null,
    Bool(bool),
    BigInt(String),
    Float(u64),
    Complex { re_bits: u64, im_bits: u64 },
    Str(Vec<u8>),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DynUnaryOp {
    Neg,
    Pos,
    BitNot,
    Not,
    Truthy,
    TypeTag,
    Len,
    ToStr,
    Repr,
    Clone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DynBinaryOp {
    Add,
    Sub,
    Mul,
    TrueDiv,
    FloorDiv,
    Mod,
    Pow,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Is,
    Contains,
    GetItem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DynContainerOp {
    MakeTuple,
    MakeList,
    MakeSet,
    MakeDict,
    MakeObject { class_id: u32 },
    ListPush,
    ListPop,
    ListExtend,
    ListInsert,
    ListRemove,
    ListReverse,
    ListSort,
    SliceGet,
    SliceSet,
    SetItem,
    DelItem,
    DictKeys,
    DictValues,
    DictItems,
    DictGetDefault,
    DictPop,
    DictUpdate,
    SetAdd,
    SetDiscard,
    SetUnion,
    SetInter,
    SetDiff,
    ObjClassId,
    ObjGetAttr,
    ObjSetAttr,
    ObjHasAttr,
    ObjDelAttr,
    ObjAttrsDict,
    CallDyn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SelectCaseOp {
    Send {
        chan_ty: TypeId,
    },
    Recv {
        chan_ty: TypeId,
        dst_slot: Option<usize>,
        ok_slot: Option<usize>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ITableDef {
    pub interface_ty: TypeId,
    pub concrete_ty: TypeId,
    pub methods: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgramIrV2 {
    pub target: String,
    pub snapshot_id: String,
    pub data_model_version: String,
    pub type_rules_version: String,
    pub numeric_semantics_version: String,
    pub type_table_digest: String,
    pub aggregate_layout_digest: String,
    pub type_table: TypeTable,
    pub functions: Vec<FunctionIrV2>,
    #[serde(default)]
    pub itables: Vec<ITableDef>,
    /// Native-external imports (whole-program): symbols declared `extern` but defined
    /// by a native library linked via `-L DIR -l LIB` (AC-NATIVE-07). Only populated
    /// when linking with `allow_native_extern`; their `CallExtern` sites survive
    /// whole-program verification and are emitted as extern `declare`s for the
    /// downstream native linker to resolve.
    #[serde(default)]
    pub extern_imports: Vec<crate::v2::module::ImportFunc>,
    /// Whole-program C ABI exports: symbol -> function index (ABI-CC-05).
    /// Populated by the module linker from public, non-hidden exports so a
    /// whole-program native build still exposes the promised C ABI surface.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exports: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionIrV2 {
    pub name: String,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
    pub entry: usize,
    pub blocks: Vec<BlockIrV2>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockIrV2 {
    pub instructions: Vec<InstructionV2>,
    pub terminator: TerminatorV2,
}
