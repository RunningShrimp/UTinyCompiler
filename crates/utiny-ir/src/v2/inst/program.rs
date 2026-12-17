//! Program-shape IR v2 types (T12 split of the former single-file
//! inst.rs; review r2 decision 25). Public paths are preserved by the
//! re-exports in the parent inst module.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::instruction::InstructionV2;
use super::ops::TerminatorV2;
use crate::v2::types::{TypeId, TypeTable};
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
    /// Route C lazy side table (design `docs/architecture/py3-route-c-lazy-materialization-design-2026-12-11.md`):
    /// function bodies reachable only through `ConstFunc` registration constants.
    /// The main table carries `__lazy:<key>` stubs; the VM swaps in the real
    /// body on first call. Empty = legacy eager layout (byte-compatible).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lazy_functions: BTreeMap<String, FunctionIrV2>,
    /// Preprocess-only assembly units (`asm-cpp/0.1`, FEAT-F-04): opaque
    /// verified text handed to the downstream assembler. Empty for every
    /// IR-language program; a non-empty list makes the VM refuse execution
    /// (`E-VM-ASM`) and every IR-language backend refuse the module.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asm_units: Vec<crate::v2::asm_unit::AsmUnitV2>,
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
