use super::*;
use std::ops::Range;

pub type C11Result<T> = DiagnosticResult<T>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum C11Type {
    Void,
    Bool,
    Char,
    SChar,
    UChar,
    Short,
    UShort,
    Int,
    UInt,
    Long,
    ULong,
    LongLong,
    ULongLong,
    /// GNU `__int128` (c11-native/0.5 only; IR-interned as i64, layout 16).
    Int128,
    /// GNU `unsigned __int128` / `__uint128`.
    UInt128,
    Float,
    Double,
    LongDouble,
    FloatComplex,
    DoubleComplex,
    LongDoubleComplex,
    Array(Box<C11Type>, u64),
    /// C11 6.7.7p17: array of unknown size (incomplete) — `typedef T
    /// name[];` (W5-B, include/linux/parser.h match_table_t). Complete as a
    /// function parameter (adjusts to a pointer to the element, qualifiers
    /// apply to the element) and in definitions with an initializer; every
    /// other use keeps the type incomplete.
    IncompleteArray(Box<C11Type>),
    Struct(usize),
    Union(usize),
    Enum(usize),
    Pointer {
        target: Box<C11Type>,
        quals: Qualifiers,
    },
    FuncPtr {
        params: Vec<C11Type>,
        return_type: Box<C11Type>,
        /// W12-A (ABI-CC-07): the parameter list ends with `...`.
        is_variadic: bool,
    },
    Vla(Box<C11Type>),
    /// C23 `nullptr_t` (`SPEC-STD-001`, ISO/IEC 9899:2024 §6.2.5).
    Nullptr,
    /// C23 `_BitInt(N)` / `unsigned _BitInt(N)` (`1 <= N <= 64`).
    BitInt {
        bits: u8,
        signed: bool,
    },
    /// GCC/clang `aligned(N)` carrier (typedef trailing aligned, member
    /// aligned): raises alignment to `max(natural, N)` without changing
    /// sizeof (clang-measured 2026-12-18); interned transparently.
    Aligned(Box<C11Type>, u64),
    /// Poison error type used during multi-error recovery to suppress cascading noise.
    Error,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct C23Attrs {
    pub(crate) nodiscard: bool,
    pub(crate) maybe_unused: bool,
    pub(crate) deprecated: bool,
    pub(crate) noreturn: bool,
    pub(crate) fallthrough: bool,
}

impl C23Attrs {
    pub(crate) fn merge(&mut self, other: Self) {
        self.nodiscard |= other.nodiscard;
        self.maybe_unused |= other.maybe_unused;
        self.deprecated |= other.deprecated;
        self.noreturn |= other.noreturn;
        self.fallthrough |= other.fallthrough;
    }
}

#[derive(Debug, Clone)]
pub(crate) struct C11Field {
    pub(crate) name: String,
    pub(crate) ty: C11Type,
    #[allow(dead_code)]
    pub(crate) byte_offset: u64,
    pub(crate) bitfield: Option<BitFieldSpec>,
    pub(crate) is_anonymous: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct C11StructDef {
    pub(crate) name: String,
    #[allow(dead_code)]
    pub(crate) file: String,
    #[allow(dead_code)]
    pub(crate) span: Range<usize>,
    pub(crate) fields: Vec<C11Field>,
    pub(crate) size: u64,
    pub(crate) align: u64,
    pub(crate) has_flex_array: bool,
    /// `(name, declared type, fixed byte offset, member alignment)`.
    pub(crate) flex_member: Option<(String, C11Type, u64, u64)>,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
    pub(crate) complete: bool,
}

/// The element type of a flexible array member. The member's declared C11
/// type is the element itself for `T m[]`; typedef/attribute spellings may
/// carry an incomplete/array wrapper, which is stripped here so the IR
/// element type and member-access decay agree.
pub(crate) fn flex_member_elem_type(fty: &C11Type) -> C11Type {
    match fty.strip_aligned() {
        C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) | C11Type::Vla(elem) => {
            (**elem).clone()
        }
        other => other.clone(),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct C11UnionDef {
    pub(crate) name: String,
    pub(crate) fields: Vec<(String, C11Type)>,
    pub(crate) anon_flags: Vec<bool>,
    pub(crate) size: u64,
    pub(crate) align: u64,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
    /// False for a forwarded placeholder (`typedef union Tag Alias;`) until
    /// the body definition arrives; an empty defined union is complete in
    /// c11-native.
    pub(crate) complete: bool,
    /// GNU `transparent_union`: call arguments accept the union itself or any
    /// member type (W4-A, include/linux/mm.h:2265 release_pages_arg).
    pub(crate) transparent: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct C11EnumDef {
    pub(crate) name: String,
    pub(crate) underlying: C11Type,
    pub(crate) variants: Vec<(String, i128)>,
    pub(crate) ir_id: TypeId,
}

/// One typedef name's binding (W9M-4b): the resolved type and whether the
/// typedef denotes a function type (`typedef int F(int);`) rather than an
/// object type. `C11Type::FuncPtr` models both a function type and a
/// pointer-to-function object, so this bit is what lets `parse_pointer_stars`
/// tell `F *fn` (a function pointer: the `*` collapses) from
/// `rcu_callback_t *p` (a pointer to a function-pointer object: no collapse).
#[derive(Debug, Clone)]
pub(crate) struct TypedefBinding {
    pub(crate) ty: C11Type,
    pub(crate) fn_type: bool,
    /// Top-level qualifiers of the aliased type (`typedef const unsigned
    /// char font_data_t;` makes `font_data_t *` a const unsigned char *).
    pub(crate) quals: Qualifiers,
}

#[derive(Debug, Clone)]
pub(crate) struct C11TypeEnv {
    pub(crate) mode: CStandardMode,
    pub(crate) table: TypeTable,
    pub(crate) structs: Vec<C11StructDef>,
    pub(crate) struct_by_name: BTreeMap<String, usize>,
    pub(crate) unions: Vec<C11UnionDef>,
    pub(crate) union_by_name: BTreeMap<String, usize>,
    pub(crate) enums: Vec<C11EnumDef>,
    pub(crate) enum_by_name: BTreeMap<String, usize>,
    pub(crate) enum_consts: BTreeMap<String, (C11Type, i128)>,
    /// Block-scope enumerator bindings, one layer per active scope mirroring
    /// `local_type_scopes`: `(type, value, declaration span start)`.
    pub(crate) local_enum_scopes: Vec<BTreeMap<String, (C11Type, i128, usize)>>,
    /// True while parsing a function-body (block-scope) declaration: block-local
    /// `enum` definitions may legitimately redeclare the same enumerator name
    /// (the `STATIC_ASSERT` idiom), so duplicates are shadowed instead of rejected.
    pub(crate) parsing_local_decl: bool,
    pub(crate) constexpr_vals: BTreeMap<String, (C11Type, i128)>,
    /// Declared types of file-scope objects, keyed by name. Populated by the
    /// global-variable parser so `typeof(IDENT)` (GNU, __same_type chains)
    /// resolves the object's declared type instead of falling back to `int`.
    pub(crate) global_var_types: BTreeMap<String, C11Type>,
    /// W5-H2: names of file-scope `extern T name[];` interface declarations
    /// (C11 6.9.2) with no completed definition in this TU. The registry
    /// above keeps the length-1 placeholder the body lowering relies on;
    /// this set marks the unknown length so file-scope constant contexts
    /// reject `sizeof(name)` (AC-STD-NATIVE-16). A later bounded or
    /// initialized definition removes the name (C11 6.2.7).
    pub(crate) global_unsized_externs: std::collections::BTreeSet<String>,
    /// File-scope function types for `typeof(fn)` synthesis (kernel
    /// EXPORT_SYMBOL idiom re-declares functions this way).
    pub(crate) fn_signatures: BTreeMap<String, C11Type>,
    pub(crate) fn_attrs: BTreeMap<String, C23Attrs>,
    pub(crate) typedefs: BTreeMap<String, TypedefBinding>,
    /// W9M-4b: whether the type just produced by a declaration-specifier
    /// parse is a function type (a function-type typedef or `typeof` of a
    /// function designator) rather than an object type. Written by
    /// `parse_type_specifier_with_quals` and read by `parse_pointer_stars`
    /// at entry and by `parse_declarator_impl`. A caller that reuses one
    /// parsed specifier across several declarators saves the value after
    /// the specifier parse and restores it before each later declarator.
    pub(crate) specifier_is_fn_type: bool,
    /// W9M-4b: whether the declarator parsed last by
    /// `parse_declarator_impl` declared a function type (read by the
    /// typedef registration sites).
    pub(crate) declarator_fn_type: bool,
    /// True while a top-level `typedef` declaration is being parsed, so the
    /// `struct Tag Alias;` forward form registers an incomplete record
    /// (C11 6.7.2.3 allows typedefs of incomplete types).
    pub(crate) parsing_typedef: bool,
    /// Mirror of the body parser's local scope stack, keyed by declared name
    /// and holding only the declared `C11Type`. Populated by the body parser
    /// (`register_local`) and consumed by the constant-expression parser so
    /// `sizeof(IDENT)` / `alignof(IDENT)` (C11 6.5.3.4 expression form) can
    /// fold to the declared layout size without an expression lowering pass.
    /// Bottom layer stays empty; function definitions push one parameter
    /// layer while their body lowers, so `typeof(param ...)` expression
    /// synthesis resolves members. Globals are mirrored through
    /// `global_var_types` instead of a scope layer.
    pub(crate) local_type_scopes: Vec<BTreeMap<String, C11Type>>,
    /// K-14: block-scope `typedef` names, one layer per block (C11 6.2.1);
    /// resolution falls back here after the file-scope `typedefs` table.
    pub(crate) local_typedef_scopes: Vec<BTreeMap<String, TypedefBinding>>,
    /// C11 6.2.1/6.7.2.3 block-scope struct tags, one layer per active block;
    /// empty at file scope so global definitions keep writing `struct_by_name`.
    pub(crate) local_struct_tag_scopes: Vec<BTreeMap<String, usize>>,
    /// K-14: block-scope `extern` function declarations (C11 6.2.2p5) with
    /// no TU definition; the usize is the declaration-order slot that call
    /// sites bake into their `CallExtern` placeholder import index.
    pub(crate) block_extern_fns: BTreeMap<String, (usize, BlockExternFn)>,
    /// W5-Q (AC-STD-NATIVE-20): manifest `stdlib` surface flag; the VM
    /// stdio shims only exist on the hosted surface.
    pub(crate) stdlib: bool,
    /// r18-c86: body-derived summaries of simple static unary predicates.
    pub(crate) predicate_summaries:
        BTreeMap<String, crate::c11::predicate_summary::PredicateSummary>,
    /// r18-c86: macro expansion output ranges per preprocessed unit file.
    pub(crate) macro_expansion_ranges: BTreeMap<String, Vec<Range<usize>>>,
}

/// Declared shape of a block-scope `extern` function the TU does not define;
/// call sites join the file-scope external-import path (see
/// `append_block_extern_imports`).
#[derive(Debug, Clone)]
pub(crate) struct BlockExternFn {
    pub(crate) params: Vec<C11Type>,
    pub(crate) return_type: C11Type,
    /// W12-A: the declaration's parameter list ends with `...`.
    pub(crate) is_variadic: bool,
    /// Span of the block declaration, reported by the link stage when the
    /// symbol stays unresolved.
    pub(crate) source: SourceSpan,
}
