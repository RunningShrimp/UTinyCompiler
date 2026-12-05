use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use utiny_core::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, RelatedSpan, SourceSpan,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{
    BigInt, DATA_MODEL_VERSION, ExactFloat, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION,
};
use utiny_core::project::{C11_PROFILE, C11_V3_PROFILE};
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_ir::v2::inst::{FunctionIrV2, InstructionV2, ProgramIrV2};
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2};
use utiny_ir::v2::types::{
    BitFieldSpec, FloatWidth, IntWidth, MAX_BY_VALUE_AGGREGATE_BYTES, NominalId, Qualifiers,
    StructFieldDef, TypeId, TypeKind, TypeTable, UnionFieldDef,
};

use crate::facts::{AnalysisFacts, EntityKind};
use crate::{BodyCacheV2, CachedBodyV2, LexCache, TokenSpans};

mod body;
pub mod preproc;
pub mod stdlib_archive;

pub use preproc::CStandardMode;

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
    Float,
    Double,
    LongDouble,
    FloatComplex,
    DoubleComplex,
    LongDoubleComplex,
    Array(Box<C11Type>, u64),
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
    },
    Vla(Box<C11Type>),
    /// C23 `nullptr_t` (`SPEC-STD-001`, ISO/IEC 9899:2024 §6.2.5).
    Nullptr,
    /// C23 `_BitInt(N)` / `unsigned _BitInt(N)` (`1 <= N <= 64`).
    BitInt {
        bits: u8,
        signed: bool,
    },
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
    pub(crate) flex_member: Option<(String, C11Type, u64)>,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
    pub(crate) complete: bool,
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
}

#[derive(Debug, Clone)]
pub(crate) struct C11EnumDef {
    pub(crate) name: String,
    pub(crate) underlying: C11Type,
    pub(crate) variants: Vec<(String, i128)>,
    pub(crate) ir_id: TypeId,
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
    pub(crate) constexpr_vals: BTreeMap<String, (C11Type, i128)>,
    pub(crate) fn_attrs: BTreeMap<String, C23Attrs>,
    pub(crate) typedefs: BTreeMap<String, C11Type>,
}

impl C11TypeEnv {
    pub(crate) fn new() -> Self {
        Self::new_with_mode(CStandardMode::C11)
    }

    pub(crate) fn new_with_mode(mode: CStandardMode) -> Self {
        Self {
            mode,
            table: TypeTable::new_v2(),
            structs: Vec::new(),
            struct_by_name: BTreeMap::new(),
            unions: Vec::new(),
            union_by_name: BTreeMap::new(),
            enums: Vec::new(),
            enum_by_name: BTreeMap::new(),
            enum_consts: BTreeMap::new(),
            constexpr_vals: BTreeMap::new(),
            fn_attrs: BTreeMap::new(),
            typedefs: BTreeMap::new(),
        }
    }

    /// Resolves a direct or anonymous-member-promoted field path starting from a `struct` or `union`.
    /// Each step is `(is_union, aggregate_id, field_idx, field_ty)`.
    pub(crate) fn resolve_member_path(
        &self,
        is_union: bool,
        agg_id: usize,
        field_name: &str,
    ) -> Option<Vec<(bool, usize, usize, C11Type)>> {
        if !is_union {
            let def = &self.structs[agg_id];
            if let Some((idx, f)) = def
                .fields
                .iter()
                .enumerate()
                .find(|(_, f)| !f.is_anonymous && f.name == field_name)
            {
                return Some(vec![(false, agg_id, idx, f.ty.clone())]);
            }
            for (idx, f) in def.fields.iter().enumerate() {
                if !f.is_anonymous {
                    continue;
                }
                let sub = match f.ty {
                    C11Type::Struct(sub_id) => self.resolve_member_path(false, sub_id, field_name),
                    C11Type::Union(sub_id) => self.resolve_member_path(true, sub_id, field_name),
                    _ => None,
                };
                if let Some(mut rest) = sub {
                    let mut path = Vec::with_capacity(1 + rest.len());
                    path.push((false, agg_id, idx, f.ty.clone()));
                    path.append(&mut rest);
                    return Some(path);
                }
            }
            None
        } else {
            let def = &self.unions[agg_id];
            if let Some((idx, (_, ty))) = def.fields.iter().enumerate().find(|(idx, (n, _))| {
                !def.anon_flags.get(*idx).copied().unwrap_or(false) && n == field_name
            }) {
                return Some(vec![(true, agg_id, idx, ty.clone())]);
            }
            for (idx, (_, ty)) in def.fields.iter().enumerate() {
                if !def.anon_flags.get(idx).copied().unwrap_or(false) {
                    continue;
                }
                let sub = match ty {
                    C11Type::Struct(sub_id) => self.resolve_member_path(false, *sub_id, field_name),
                    C11Type::Union(sub_id) => self.resolve_member_path(true, *sub_id, field_name),
                    _ => None,
                };
                if let Some(mut rest) = sub {
                    let mut path = Vec::with_capacity(1 + rest.len());
                    path.push((true, agg_id, idx, ty.clone()));
                    path.append(&mut rest);
                    return Some(path);
                }
            }
            None
        }
    }

    pub(crate) fn display_name(&self, ty: &C11Type) -> String {
        match ty {
            C11Type::Void => "void".to_owned(),
            C11Type::Bool => "_Bool".to_owned(),
            C11Type::Char => "char".to_owned(),
            C11Type::SChar => "signed char".to_owned(),
            C11Type::UChar => "unsigned char".to_owned(),
            C11Type::Short => "short".to_owned(),
            C11Type::UShort => "unsigned short".to_owned(),
            C11Type::Int => "int".to_owned(),
            C11Type::UInt => "unsigned int".to_owned(),
            C11Type::Long => "long".to_owned(),
            C11Type::ULong => "unsigned long".to_owned(),
            C11Type::LongLong => "long long".to_owned(),
            C11Type::ULongLong => "unsigned long long".to_owned(),
            C11Type::Float => "float".to_owned(),
            C11Type::Double => "double".to_owned(),
            C11Type::LongDouble => "long double".to_owned(),
            C11Type::FloatComplex => "float _Complex".to_owned(),
            C11Type::DoubleComplex => "double _Complex".to_owned(),
            C11Type::LongDoubleComplex => "long double _Complex".to_owned(),
            C11Type::Array(elem, len) => format!("{}[{len}]", self.display_name(elem)),
            C11Type::Vla(elem) => format!("{}[*]", self.display_name(elem)),
            C11Type::Struct(id) => format!("struct {}", self.structs[*id].name),
            C11Type::Union(id) => format!("union {}", self.unions[*id].name),
            C11Type::Enum(id) => format!("enum {}", self.enums[*id].name),
            C11Type::Pointer { target, quals } => {
                let prefix = if quals.is_const { "const " } else { "" };
                format!("{prefix}{}*", self.display_name(target))
            }
            C11Type::FuncPtr {
                params,
                return_type,
            } => {
                let ps: Vec<String> = params.iter().map(|p| self.display_name(p)).collect();
                format!("{} (*)({})", self.display_name(return_type), ps.join(", "))
            }
            C11Type::Nullptr => "nullptr_t".to_owned(),
            C11Type::BitInt { bits, signed } => {
                if *signed {
                    format!("_BitInt({bits})")
                } else {
                    format!("unsigned _BitInt({bits})")
                }
            }
            C11Type::Error => "<error>".to_owned(),
        }
    }

    pub(crate) fn intern_ir(&mut self, ty: &C11Type) -> TypeId {
        match ty {
            C11Type::Void => self.table.unit_id(),
            C11Type::Bool => self.table.bool_id(),
            C11Type::Char | C11Type::SChar => self.table.i8_id(),
            C11Type::UChar => self.table.u8_id(),
            C11Type::Short => self.table.i16_id(),
            C11Type::UShort => self.table.u16_id(),
            C11Type::Int => self.table.i32_id(),
            C11Type::UInt => self.table.u32_id(),
            C11Type::Long | C11Type::LongLong => self.table.i64_id(),
            C11Type::ULong | C11Type::ULongLong => self.table.u64_id(),
            C11Type::BitInt { signed: true, .. } => self.table.i64_id(),
            C11Type::BitInt { signed: false, .. } => self.table.u64_id(),
            C11Type::Nullptr => {
                let void_id = self.table.unit_id();
                self.table.intern(TypeKind::Pointer {
                    target: void_id,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: false,
                })
            }
            C11Type::Float => self.table.f32_id(),
            C11Type::Double | C11Type::LongDouble => self.table.f64_id(),
            C11Type::FloatComplex => self.table.complex64_id(),
            C11Type::DoubleComplex | C11Type::LongDoubleComplex => self.table.complex128_id(),
            C11Type::Array(elem, len) => {
                let elem_id = self.intern_ir(elem);
                self.table.intern(TypeKind::Array {
                    elem: elem_id,
                    len: *len,
                })
            }
            C11Type::Struct(id) => self.structs[*id].ir_id,
            C11Type::Union(id) => self.unions[*id].ir_id,
            C11Type::Enum(id) => self.enums[*id].ir_id,
            C11Type::Pointer { target, quals } => {
                let target_id = self.intern_ir(target);
                let allow_arith = !matches!(**target, C11Type::Void);
                self.table.intern(TypeKind::Pointer {
                    target: target_id,
                    qualifiers: *quals,
                    allow_arithmetic: allow_arith,
                })
            }
            C11Type::Vla(elem) => {
                let elem_id = self.intern_ir(elem);
                self.table.intern(TypeKind::Pointer {
                    target: elem_id,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                })
            }
            C11Type::FuncPtr {
                params,
                return_type,
            } => {
                let p_ids = params.iter().map(|p| self.intern_ir(p)).collect();
                let r_ids = if **return_type == C11Type::Void {
                    Vec::new()
                } else {
                    vec![self.intern_ir(return_type)]
                };
                self.table.intern(TypeKind::Func {
                    params: p_ids,
                    results: r_ids,
                    is_closure: false,
                })
            }
            C11Type::Error => self.table.unit_id(),
        }
    }

    pub(crate) fn ptr_ir_for(&mut self, target: &C11Type, quals: Qualifiers) -> TypeId {
        let p = C11Type::Pointer {
            target: Box::new(target.clone()),
            quals,
        };
        self.intern_ir(&p)
    }

    pub(crate) fn size_and_align(&self, ty: &C11Type) -> Option<(u64, u64)> {
        Some(match ty {
            C11Type::Void | C11Type::Vla(_) => return None,
            C11Type::Bool | C11Type::Char | C11Type::SChar | C11Type::UChar => (1, 1),
            C11Type::Short | C11Type::UShort => (2, 2),
            C11Type::Int | C11Type::UInt | C11Type::Float => (4, 4),
            C11Type::Long
            | C11Type::ULong
            | C11Type::LongLong
            | C11Type::ULongLong
            | C11Type::Double
            | C11Type::LongDouble
            | C11Type::Pointer { .. }
            | C11Type::FuncPtr { .. }
            | C11Type::Nullptr => (8, 8),
            C11Type::BitInt { bits, .. } => {
                let bytes = u64::from(*bits).div_ceil(8).next_power_of_two().clamp(1, 8);
                (bytes, bytes)
            }
            C11Type::FloatComplex => (8, 4),
            C11Type::DoubleComplex | C11Type::LongDoubleComplex => (16, 8),
            C11Type::Array(elem, len) => {
                let (es, ea) = self.size_and_align(elem)?;
                (es.checked_mul(*len)?, ea)
            }
            C11Type::Struct(id) => {
                let s = &self.structs[*id];
                if !s.complete {
                    return None;
                }
                (s.size, s.align)
            }
            C11Type::Union(id) => {
                let u = &self.unions[*id];
                (u.size, u.align)
            }
            C11Type::Enum(id) => self.size_and_align(&self.enums[*id].underlying)?,
            C11Type::Error => (0, 1),
        })
    }

    pub(crate) fn unwrap_enum<'a>(&'a self, ty: &'a C11Type) -> &'a C11Type {
        match ty {
            C11Type::Enum(id) => &self.enums[*id].underlying,
            other => other,
        }
    }
}

impl C11Type {
    pub(crate) fn is_integer(&self) -> bool {
        matches!(
            self,
            Self::Bool
                | Self::Char
                | Self::SChar
                | Self::UChar
                | Self::Short
                | Self::UShort
                | Self::Int
                | Self::UInt
                | Self::Long
                | Self::ULong
                | Self::LongLong
                | Self::ULongLong
                | Self::Enum(_)
                | Self::BitInt { .. }
        )
    }

    pub(crate) fn is_real_float(&self) -> bool {
        matches!(self, Self::Float | Self::Double | Self::LongDouble)
    }

    pub(crate) fn is_complex(&self) -> bool {
        matches!(
            self,
            Self::FloatComplex | Self::DoubleComplex | Self::LongDoubleComplex
        )
    }

    pub(crate) fn is_arithmetic(&self) -> bool {
        self.is_integer() || self.is_real_float() || self.is_complex()
    }

    pub(crate) fn is_pointer_or_func(&self) -> bool {
        matches!(self, Self::Pointer { .. } | Self::FuncPtr { .. })
    }

    pub(crate) fn is_scalar(&self) -> bool {
        self.is_arithmetic() || self.is_pointer_or_func() || matches!(self, Self::Nullptr)
    }

    pub(crate) fn is_poisoned(&self) -> bool {
        matches!(self, Self::Error)
    }

    pub(crate) fn bitint_width(&self) -> Option<(u8, bool)> {
        match *self {
            Self::BitInt { bits, signed } => Some((bits, signed)),
            _ => None,
        }
    }

    pub(crate) fn int_info(&self, env: &C11TypeEnv) -> Option<(IntWidth, bool)> {
        match env.unwrap_enum(self) {
            Self::Char | Self::SChar => Some((IntWidth::I8, true)),
            Self::UChar => Some((IntWidth::I8, false)),
            Self::Short => Some((IntWidth::I16, true)),
            Self::UShort => Some((IntWidth::I16, false)),
            Self::Int => Some((IntWidth::I32, true)),
            Self::UInt => Some((IntWidth::I32, false)),
            Self::Long | Self::LongLong => Some((IntWidth::I64, true)),
            Self::ULong | Self::ULongLong => Some((IntWidth::I64, false)),
            Self::BitInt { signed, .. } => Some((IntWidth::I64, *signed)),
            _ => None,
        }
    }

    pub(crate) fn float_width(&self) -> Option<FloatWidth> {
        match self {
            Self::Float | Self::FloatComplex => Some(FloatWidth::F32),
            Self::Double | Self::LongDouble | Self::DoubleComplex | Self::LongDoubleComplex => {
                Some(FloatWidth::F64)
            }
            _ => None,
        }
    }

    pub(crate) fn complex_real_type(&self) -> Option<C11Type> {
        match self {
            Self::FloatComplex => Some(Self::Float),
            Self::DoubleComplex => Some(Self::Double),
            Self::LongDoubleComplex => Some(Self::LongDouble),
            _ => None,
        }
    }

    fn int_rank(&self) -> u8 {
        match self {
            Self::Bool => 1,
            Self::Char | Self::SChar | Self::UChar => 2,
            Self::Short | Self::UShort => 3,
            Self::Int | Self::UInt => 4,
            Self::Long | Self::ULong => 5,
            Self::LongLong | Self::ULongLong => 6,
            _ => 0,
        }
    }

    fn is_signed_int(&self) -> bool {
        matches!(
            self,
            Self::Char | Self::SChar | Self::Short | Self::Int | Self::Long | Self::LongLong
        )
    }

    fn unsigned_counterpart(&self) -> Self {
        match self {
            Self::Int => Self::UInt,
            Self::Long => Self::ULong,
            Self::LongLong => Self::ULongLong,
            other => other.clone(),
        }
    }

    pub(crate) fn integer_promotion(&self, env: &C11TypeEnv) -> Self {
        match env.unwrap_enum(self) {
            Self::Bool | Self::Char | Self::SChar | Self::UChar | Self::Short | Self::UShort => {
                Self::Int
            }
            other => other.clone(),
        }
    }

    pub(crate) fn usual_arith_conv(a: &Self, b: &Self, env: &C11TypeEnv) -> Self {
        let a = env.unwrap_enum(a);
        let b = env.unwrap_enum(b);
        let complex = a.is_complex() || b.is_complex();
        let real_a = a.complex_real_type().unwrap_or_else(|| a.clone());
        let real_b = b.complex_real_type().unwrap_or_else(|| b.clone());
        if real_a == Self::LongDouble || real_b == Self::LongDouble {
            return if complex {
                Self::LongDoubleComplex
            } else {
                Self::LongDouble
            };
        }
        if real_a == Self::Double || real_b == Self::Double {
            return if complex {
                Self::DoubleComplex
            } else {
                Self::Double
            };
        }
        if real_a == Self::Float || real_b == Self::Float {
            return if complex {
                Self::FloatComplex
            } else {
                Self::Float
            };
        }

        let pa = a.integer_promotion(env);
        let pb = b.integer_promotion(env);
        if pa == pb {
            return pa;
        }
        if matches!(pa, Self::BitInt { .. }) || matches!(pb, Self::BitInt { .. }) {
            let bw_of = |t: &Self| -> (u8, bool) {
                match *t {
                    Self::BitInt { bits, signed } => (bits, signed),
                    _ => {
                        let (w, s) = t.int_info(env).unwrap_or((IntWidth::I32, true));
                        (w.bits(), s)
                    }
                }
            };
            let (ba, sa) = bw_of(&pa);
            let (bb, sb) = bw_of(&pb);
            if ba > bb {
                return pa;
            }
            if bb > ba {
                return pb;
            }
            if !sa && sb {
                return pa;
            }
            if sa && !sb {
                return pb;
            }
            return pa;
        }
        if pa.is_signed_int() == pb.is_signed_int() {
            return if pa.int_rank() >= pb.int_rank() {
                pa
            } else {
                pb
            };
        }
        let (signed, unsigned) = if pa.is_signed_int() {
            (pa, pb)
        } else {
            (pb, pa)
        };
        if unsigned.int_rank() >= signed.int_rank() {
            return unsigned;
        }
        let (s_width, _) = signed.int_info(env).expect("signed int");
        let (u_width, _) = unsigned.int_info(env).expect("unsigned int");
        if s_width.bits() > u_width.bits() {
            signed
        } else {
            signed.unsigned_counterpart()
        }
    }
}

pub fn compile_project(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
) -> C11Result<Option<ProgramIrV2>> {
    compile_with_cache(files, target, snapshot_id, require_entry, None, None, None)
}

pub fn analyze_project(files: &[CapturedFile], facts: &mut AnalysisFacts) -> C11Result<()> {
    compile_with_cache(files, "", "", false, Some(facts), None, None).map(|_| ())
}

pub fn compile_with_cache(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
) -> C11Result<Option<ProgramIrV2>> {
    let (prog, bag) = compile_with_cache_bag(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        DiagnosticLimits::default(),
    );
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(prog)
}

/// Compiles a single preprocessed C11 translation unit into a standalone `ModuleIrV2` (`.utmod`).
/// Prototypes without a local body become external `ImportFunc` references (`CallExtern`) to be
/// resolved by the deterministic IR linker.
pub fn compile_single_tu_module(
    module_id: &str,
    source: &str,
    target: &str,
    snapshot_id: &str,
) -> C11Result<ModuleIrV2> {
    let (module_opt, bag) = compile_single_tu_module_bag(
        module_id,
        source,
        target,
        snapshot_id,
        DiagnosticLimits::default(),
    );
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(module_opt.expect("successful module compilation yields ModuleIrV2"))
}

#[allow(clippy::too_many_arguments)]
pub fn compile_with_cache_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    mut facts: Option<&mut AnalysisFacts>,
    mut cache: Option<&mut dyn LexCache>,
    mut body_cache: Option<&mut dyn BodyCacheV2>,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let mut env = C11TypeEnv::new();
    let mut declarations = Vec::new();
    let mut all_signatures: BTreeMap<String, Signature> = BTreeMap::new();
    let mut declaration_spans: BTreeMap<String, SourceSpan> = BTreeMap::new();
    let mut globals: Vec<GlobalVarDecl> = Vec::new();

    for file in files {
        let Ok(source) = std::str::from_utf8(&file.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", file.logical_path),
                "save the listed source file as UTF-8 and retry",
            ));
            continue;
        };
        let tokens = if let Some(c) = cache.as_mut() {
            if c.load(file).is_some() {
                match cached_tokens(source, file, *c) {
                    Ok(t) => t,
                    Err(_) => {
                        tokenize_bag(source, &file.logical_path, &mut bag, &mut recovery_steps)
                    }
                }
            } else {
                let before = bag.len();
                let toks = tokenize_bag(source, &file.logical_path, &mut bag, &mut recovery_steps);
                if bag.len() == before {
                    c.store(
                        file,
                        toks.iter().map(|t| (t.span.start, t.span.end)).collect(),
                    );
                }
                toks
            }
        } else {
            tokenize_bag(source, &file.logical_path, &mut bag, &mut recovery_steps)
        };
        let mut parser = DeclParser::new(tokens, &file.logical_path, source.len());
        let mut visible: BTreeMap<String, Signature> = BTreeMap::new();
        while !parser.at_end() {
            if parser.consume_sym(";") {
                continue;
            }
            let prev_idx = parser.index;
            if parser.peek_kw("typedef") {
                if let Err(err) = parser.parse_typedef(&mut env) {
                    bag.push_boxed(err);
                    if !sync_c11_top_level(&mut parser, prev_idx, &mut recovery_steps) {
                        break;
                    }
                }
                continue;
            }
            match parser.parse_top_level(&mut visible, &mut env) {
                Ok(Some(decl)) => {
                    if let Some(prev) = all_signatures.get(&decl.signature.name) {
                        if !signatures_compatible(prev, &decl.signature, &env) {
                            let mut diag = parser.error_at(
                                decl.span.clone(),
                                "E-C11-SIGNATURE",
                                "conflicting C11 function declarations",
                                "type_check",
                            );
                            diag.anchor = Some(format!("fn:{}", decl.signature.name));
                            if let Some(prev_span) = declaration_spans.get(&decl.signature.name) {
                                diag.related.push(RelatedSpan::new(
                                    prev_span.file.clone(),
                                    prev_span.start,
                                    prev_span.end,
                                    "previous declaration",
                                ));
                            }
                            bag.push_boxed(diag);
                            continue;
                        }
                    }
                    if decl.body.is_some()
                        && declarations.iter().any(|item: &FunctionDecl| {
                            item.signature.name == decl.signature.name && item.body.is_some()
                        })
                    {
                        let mut diag = parser.error_at(
                            decl.span.clone(),
                            "E-C11-DUPLICATE-DEFINITION",
                            "function has more than one definition",
                            "type_check",
                        );
                        diag.anchor = Some(format!("fn:{}", decl.signature.name));
                        bag.push_boxed(diag);
                        continue;
                    }
                    all_signatures.insert(decl.signature.name.clone(), decl.signature.clone());
                    declaration_spans.insert(
                        decl.signature.name.clone(),
                        SourceSpan {
                            file: decl.file.clone(),
                            start: decl.span.start,
                            end: decl.span.end,
                        },
                    );
                    if let Some(facts) = facts.as_deref_mut() {
                        facts.declare(
                            &decl.signature.name,
                            &decl.file,
                            &decl.span,
                            EntityKind::FunctionV2 {
                                params: decl
                                    .signature
                                    .params
                                    .iter()
                                    .map(|t| env.display_name(t))
                                    .collect(),
                                results: if decl.signature.return_type == C11Type::Void {
                                    Vec::new()
                                } else {
                                    vec![env.display_name(&decl.signature.return_type)]
                                },
                                definition_digest: decl
                                    .body_span
                                    .as_ref()
                                    .and_then(|r| file.bytes.get(r.clone()))
                                    .map(digest_bytes),
                            },
                        );
                    }
                    declarations.push(decl);
                }
                Ok(None) => {
                    if parser.index <= prev_idx {
                        parser.index = (prev_idx + 1).min(parser.tokens.len());
                    }
                }
                Err(err) => {
                    bag.push_boxed(err);
                    if !sync_c11_top_level(&mut parser, prev_idx, &mut recovery_steps) {
                        break;
                    }
                }
            }
        }
        globals.extend(parser.globals);
    }

    let mut definitions: Vec<_> = declarations
        .into_iter()
        .filter(|d| d.body.is_some())
        .collect();
    definitions.sort_unstable_by(|a, b| {
        (a.signature.name != "main", a.signature.name.as_str())
            .cmp(&(b.signature.name != "main", b.signature.name.as_str()))
    });
    if require_entry
        && !bag.has_errors()
        && !definitions.first().is_some_and(FunctionDecl::is_entry)
    {
        bag.push_boxed(Diagnostic::project_config(
            "E-C11-ENTRY",
            "executable C11 target requires int main(void)",
            "define int main(void) before building an executable",
        ));
    }

    let mut function_indices = BTreeMap::new();
    for (idx, def) in definitions.iter().enumerate() {
        function_indices.insert(def.signature.name.clone(), idx);
    }
    let mut file_sources: BTreeMap<String, String> = BTreeMap::new();
    for file in files {
        if let Ok(s) = std::str::from_utf8(&file.bytes) {
            file_sources.insert(file.logical_path.clone(), s.to_owned());
        }
    }
    let symbols = body::Symbols {
        indices: &function_indices,
        signatures: &all_signatures,
        spans: &declaration_spans,
        extern_imports: None,
        extern_thunks: None,
        globals: &globals,
        sources: &file_sources,
    };
    if !bag.has_errors() {
        if let Some(cache) = body_cache.as_deref_mut() {
            cache.prepare(&declaration_environment(&symbols, &definitions, &env));
        }
    }

    let mut functions = Vec::new();
    for def in &definitions {
        let emit_this = require_entry && !bag.has_errors();
        if !bag.has_errors() {
            if let Some(cache) = body_cache.as_deref_mut() {
                if let Ok(cached_fn) =
                    try_load_cached_c11(def, &env, emit_this, facts.as_deref_mut(), cache, &mut bag)
                {
                    if let Some(f) = cached_fn {
                        functions.push(f);
                    }
                    continue;
                }
            }
        }
        let pre_diag_len = bag.len();
        let pre_errors = bag.error_count();
        let collect_facts = facts.is_some();
        let mut local_facts = AnalysisFacts::default();
        let lowered = body::lower_bag(
            def,
            &symbols,
            &mut env,
            emit_this,
            collect_facts.then_some(&mut local_facts),
            &mut bag,
            &mut recovery_steps,
        );
        if bag.error_count() == pre_errors && !bag.has_errors() {
            let body_warnings: Vec<Diagnostic> = bag.items()[pre_diag_len..]
                .iter()
                .filter(|d| d.is_warning())
                .cloned()
                .collect();
            if let Some(cache) = body_cache.as_deref_mut() {
                cache.store_body(
                    &def.file,
                    &def.signature.name,
                    emit_this,
                    collect_facts,
                    CachedBodyV2 {
                        ir: lowered.clone(),
                        facts: local_facts.clone(),
                        warnings: body_warnings,
                    },
                );
            }
            if let Some(func) = lowered {
                functions.push(func);
            }
        }
        if let Some(facts_ref) = facts.as_deref_mut() {
            facts_ref.entities.extend(local_facts.entities);
            facts_ref.references.extend(local_facts.references);
        }
    }

    if bag.has_errors() || !require_entry {
        return (None, bag);
    }
    let type_table_digest = env.table.digest();
    let aggregate_layout_digest = env.table.aggregate_layout_digest();
    (
        Some(ProgramIrV2 {
            target: target.to_owned(),
            snapshot_id: snapshot_id.to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            type_table_digest,
            aggregate_layout_digest,
            type_table: env.table,
            functions,
            itables: Vec::new(),
            extern_imports: Vec::new(),
        }),
        bag,
    )
}

pub fn compile_single_tu_module_bag(
    module_id: &str,
    source: &str,
    target: &str,
    snapshot_id: &str,
    limits: DiagnosticLimits,
) -> (Option<ModuleIrV2>, DiagnosticBag) {
    compile_tu_module_with_facts_bag(
        module_id,
        &[(module_id.to_owned(), source.to_owned())],
        target,
        snapshot_id,
        None,
        limits,
    )
}

pub fn compile_tu_module_with_facts_bag(
    module_id: &str,
    units: &[(String, String)],
    target: &str,
    snapshot_id: &str,
    facts: Option<&mut AnalysisFacts>,
    limits: DiagnosticLimits,
) -> (Option<ModuleIrV2>, DiagnosticBag) {
    compile_tu_module_with_mode_bag(
        module_id,
        units,
        target,
        snapshot_id,
        facts,
        limits,
        CStandardMode::C11,
        C11_V3_PROFILE,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compile_tu_module_with_mode_bag(
    module_id: &str,
    units: &[(String, String)],
    target: &str,
    snapshot_id: &str,
    mut facts: Option<&mut AnalysisFacts>,
    limits: DiagnosticLimits,
    mode: CStandardMode,
    language_profile: &str,
) -> (Option<ModuleIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let mut env = C11TypeEnv::new_with_mode(mode);
    let mut all_signatures: BTreeMap<String, Signature> = BTreeMap::new();
    let mut declaration_spans: BTreeMap<String, SourceSpan> = BTreeMap::new();
    let mut defined_names: BTreeSet<String> = BTreeSet::new();
    let mut declarations: Vec<FunctionDecl> = Vec::new();
    let mut all_globals: Vec<GlobalVarDecl> = Vec::new();

    for (file_path, source) in units {
        let tokens = tokenize_bag_with_mode(source, file_path, mode, &mut bag, &mut recovery_steps);
        let mut visible: BTreeMap<String, Signature> = BTreeMap::new();
        let mut parser = DeclParser::new(tokens, file_path, source.len());
        while !parser.at_end() {
            if parser.consume_sym(";") {
                continue;
            }
            let prev_idx = parser.index;
            if parser.peek_kw("typedef") {
                if let Err(err) = parser.parse_typedef(&mut env) {
                    bag.push_boxed(err);
                    if !sync_c11_top_level(&mut parser, prev_idx, &mut recovery_steps) {
                        break;
                    }
                }
                continue;
            }
            match parser.parse_top_level(&mut visible, &mut env) {
                Ok(Some(decl)) => {
                    if let Some(prev) = all_signatures.get(&decl.signature.name) {
                        if !signatures_compatible(prev, &decl.signature, &env) {
                            let prev_span = &declaration_spans[&decl.signature.name];
                            let mut err = c11_error(
                                &decl.file,
                                decl.span.clone(),
                                "E-C11-CONFLICT",
                                "bind",
                                format!("conflicting declaration for {}", decl.signature.name),
                            );
                            err.anchor = Some(format!("fn:{}", decl.signature.name));
                            err.related.push(RelatedSpan::new(
                                prev_span.file.clone(),
                                prev_span.start,
                                prev_span.end,
                                "previous declaration here",
                            ));
                            bag.push_boxed(err);
                            continue;
                        }
                    } else {
                        all_signatures.insert(decl.signature.name.clone(), decl.signature.clone());
                        declaration_spans.insert(
                            decl.signature.name.clone(),
                            SourceSpan {
                                file: decl.file.clone(),
                                start: decl.span.start,
                                end: decl.span.end,
                            },
                        );
                    }
                    if decl.body.is_some() && !defined_names.insert(decl.signature.name.clone()) {
                        let mut err = c11_error(
                            &decl.file,
                            decl.span.clone(),
                            "E-C11-DUPLICATE-DEFINITION",
                            "bind",
                            format!("duplicate definition of {}", decl.signature.name),
                        );
                        err.anchor = Some(format!("fn:{}", decl.signature.name));
                        bag.push_boxed(err);
                        continue;
                    }
                    if let Some(facts_ref) = facts.as_deref_mut() {
                        facts_ref.declare(
                            &decl.signature.name,
                            &decl.file,
                            &decl.span,
                            EntityKind::FunctionV2 {
                                params: decl
                                    .signature
                                    .params
                                    .iter()
                                    .map(|t| env.display_name(t))
                                    .collect(),
                                results: if decl.signature.return_type == C11Type::Void {
                                    Vec::new()
                                } else {
                                    vec![env.display_name(&decl.signature.return_type)]
                                },
                                definition_digest: decl
                                    .body_span
                                    .as_ref()
                                    .and_then(|r| source.as_bytes().get(r.clone()))
                                    .map(digest_bytes),
                            },
                        );
                    }
                    declarations.push(decl);
                }
                Ok(None) => {
                    if parser.index <= prev_idx {
                        parser.index = (prev_idx + 1).min(parser.tokens.len());
                    }
                }
                Err(err) => {
                    bag.push_boxed(err);
                    if !sync_c11_top_level(&mut parser, prev_idx, &mut recovery_steps) {
                        break;
                    }
                }
            }
        }
        all_globals.extend(parser.globals);
    }

    let mut definitions: Vec<_> = declarations
        .into_iter()
        .filter(|d| d.body.is_some())
        .collect();
    definitions.sort_unstable_by(|a, b| a.signature.name.cmp(&b.signature.name));

    let mut function_indices = BTreeMap::new();
    for (idx, def) in definitions.iter().enumerate() {
        function_indices.insert(def.signature.name.clone(), idx);
    }

    let mut candidate_imports: Vec<ImportFunc> = Vec::new();
    let mut extern_map: BTreeMap<String, usize> = BTreeMap::new();
    for (name, sig) in &all_signatures {
        if function_indices.contains_key(name) {
            continue;
        }
        let params: Vec<_> = sig.params.iter().map(|t| env.intern_ir(t)).collect();
        let results = if sig.return_type == C11Type::Void {
            Vec::new()
        } else {
            vec![env.intern_ir(&sig.return_type)]
        };
        let idx = candidate_imports.len();
        extern_map.insert(name.clone(), idx);
        candidate_imports.push(ImportFunc {
            symbol: name.clone(),
            params,
            results,
            source: declaration_spans[name].clone(),
        });
    }

    let mut addr_taken_externs: BTreeSet<String> = BTreeSet::new();
    let mut scan_for_fptr = |toks: &[Token]| {
        for (ti, tok) in toks.iter().enumerate() {
            if let TokenKind::Ident(n) = &tok.kind {
                if extern_map.contains_key(n) {
                    let is_direct_call = matches!(
                        toks.get(ti + 1),
                        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "("
                    );
                    if !is_direct_call {
                        addr_taken_externs.insert(n.clone());
                    }
                }
            }
        }
    };
    for def in &definitions {
        if let Some(btoks) = &def.body {
            scan_for_fptr(btoks);
        }
    }
    for gv in &all_globals {
        if let Some(itoks) = &gv.init_tokens {
            scan_for_fptr(itoks);
        }
    }
    let mut extern_thunks: BTreeMap<String, usize> = BTreeMap::new();
    let mut thunk_functions: Vec<FunctionIrV2> = Vec::new();
    for sym in addr_taken_externs {
        let imp_idx = extern_map[&sym];
        let imp = &candidate_imports[imp_idx];
        let fn_idx = definitions.len() + thunk_functions.len();
        extern_thunks.insert(sym.clone(), fn_idx);
        let mut insts = Vec::with_capacity(imp.params.len() + 1);
        for p in 0..imp.params.len() {
            insts.push(InstructionV2::LoadLocal(p));
        }
        insts.push(InstructionV2::CallExtern {
            import_idx: imp_idx,
        });
        thunk_functions.push(FunctionIrV2 {
            name: format!("__utiny_thunk_{sym}"),
            params: imp.params.clone(),
            results: imp.results.clone(),
            entry: 0,
            blocks: vec![utiny_ir::v2::inst::BlockIrV2 {
                instructions: insts,
                terminator: utiny_ir::v2::inst::TerminatorV2::Return {
                    count: imp.results.len(),
                },
            }],
        });
    }

    let file_sources: BTreeMap<String, String> =
        units.iter().map(|(p, s)| (p.clone(), s.clone())).collect();
    let symbols = body::Symbols {
        indices: &function_indices,
        signatures: &all_signatures,
        spans: &declaration_spans,
        extern_imports: Some(&extern_map),
        extern_thunks: Some(&extern_thunks),
        globals: &all_globals,
        sources: &file_sources,
    };

    let mut functions = Vec::with_capacity(definitions.len() + thunk_functions.len());
    for def in &definitions {
        let emit_this = !bag.has_errors();
        if let Some(func) = body::lower_bag(
            def,
            &symbols,
            &mut env,
            emit_this,
            facts.as_deref_mut(),
            &mut bag,
            &mut recovery_steps,
        ) {
            functions.push(func);
        }
    }

    if bag.has_errors() {
        return (None, bag);
    }

    functions.extend(thunk_functions);
    let mut used_imp_indices = BTreeSet::new();
    for f in &functions {
        for b in &f.blocks {
            for inst in &b.instructions {
                if let InstructionV2::CallExtern { import_idx } = *inst {
                    used_imp_indices.insert(import_idx);
                }
            }
        }
    }
    let mut imp_remap: BTreeMap<usize, usize> = BTreeMap::new();
    let mut imports = Vec::new();
    for old_idx in used_imp_indices {
        let new_idx = imports.len();
        imp_remap.insert(old_idx, new_idx);
        imports.push(candidate_imports[old_idx].clone());
    }
    for f in &mut functions {
        for b in &mut f.blocks {
            for inst in &mut b.instructions {
                if let InstructionV2::CallExtern { import_idx } = inst {
                    *import_idx = imp_remap[import_idx];
                }
            }
        }
    }

    let mut exports = Vec::with_capacity(definitions.len());
    for (idx, def) in definitions.iter().enumerate() {
        let f = &functions[idx];
        exports.push(ExportFunc {
            symbol: def.signature.name.clone(),
            local_fn_idx: idx,
            params: f.params.clone(),
            results: f.results.clone(),
            is_public: !def.is_static,
        });
    }

    let mut module = ModuleIrV2 {
        module_id: module_id.to_owned(),
        language_profile: language_profile.to_owned(),
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: env.table,
        exports,
        imports,
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    (Some(module), bag)
}

fn sync_c11_top_level(
    parser: &mut DeclParser,
    prev_idx: usize,
    recovery_steps: &mut usize,
) -> bool {
    if *recovery_steps == 0 {
        return false;
    }
    *recovery_steps -= 1;
    let mut depth = 0usize;
    let end_consumed = parser.index.min(parser.tokens.len());
    for tok in &parser.tokens[prev_idx.min(end_consumed)..end_consumed] {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "{" => depth += 1,
            TokenKind::Symbol(s) if s == "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if parser.index <= prev_idx {
        parser.index = (prev_idx + 1).min(parser.tokens.len());
    }
    while let Some(tok) = parser.tokens.get(parser.index) {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "{" => {
                depth += 1;
                parser.index += 1;
            }
            TokenKind::Symbol(s) if s == "}" => {
                depth = depth.saturating_sub(1);
                parser.index += 1;
                if depth == 0 {
                    while matches!(
                        parser.tokens.get(parser.index).map(|t| &t.kind),
                        Some(TokenKind::Symbol(s)) if s == ";"
                    ) {
                        parser.index += 1;
                    }
                    break;
                }
            }
            TokenKind::Symbol(s) if s == ";" && depth == 0 => {
                parser.index += 1;
                break;
            }
            _ => {
                parser.index += 1;
            }
        }
    }
    !parser.at_end()
}

fn try_load_cached_c11(
    def: &FunctionDecl,
    env: &C11TypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: &mut dyn BodyCacheV2,
    bag: &mut DiagnosticBag,
) -> Result<Option<FunctionIrV2>, ()> {
    let collect_facts = facts.is_some();
    let Some(cached) = cache.load_body(&def.file, &def.signature.name, emit_ir, collect_facts)
    else {
        return Err(());
    };
    let limit = env.table.len() as u32;
    let valid_for_table = cached.ir.as_ref().is_none_or(|ir| {
        ir.params.iter().all(|t| t.0 < limit)
            && ir.results.iter().all(|t| t.0 < limit)
            && ir.blocks.iter().flat_map(|b| &b.instructions).all(|i| {
                use utiny_ir::v2::InstructionV2;
                match *i {
                    InstructionV2::Local(_, t)
                    | InstructionV2::ZeroInit(t)
                    | InstructionV2::ConstNull(t)
                    | InstructionV2::ConstFunc { ty: t, .. }
                    | InstructionV2::MakeArray { ty: t, .. }
                    | InstructionV2::MakeStruct { ty: t }
                    | InstructionV2::MakeUnion { ty: t, .. }
                    | InstructionV2::IndexArrayAt { ty: t, .. }
                    | InstructionV2::SetArrayElemAt { ty: t, .. }
                    | InstructionV2::ProjectField { ty: t, .. }
                    | InstructionV2::SetField { ty: t, .. }
                    | InstructionV2::ReadUnionFieldAt { ty: t, .. }
                    | InstructionV2::WriteUnionFieldAt { ty: t, .. }
                    | InstructionV2::StackAllocAt { ptr_ty: t, .. }
                    | InstructionV2::HeapAllocAt { ptr_ty: t, .. }
                    | InstructionV2::HeapFreeAt { ptr_ty: t, .. }
                    | InstructionV2::MarkReadonly { ptr_ty: t }
                    | InstructionV2::LoadPtrAt { ptr_ty: t, .. }
                    | InstructionV2::StorePtrAt { ptr_ty: t, .. }
                    | InstructionV2::PtrAddAt { ptr_ty: t, .. }
                    | InstructionV2::PtrDiffAt { ptr_ty: t, .. }
                    | InstructionV2::CallIndirectAt { func_ty: t, .. } => t.0 < limit,
                    InstructionV2::FieldPtr {
                        ptr_ty, out_ptr_ty, ..
                    } => ptr_ty.0 < limit && out_ptr_ty.0 < limit,
                    InstructionV2::CastAt { from, to, .. } => from.0 < limit && to.0 < limit,
                    _ => true,
                }
            })
    });
    if valid_for_table {
        if let Some(facts_ref) = facts {
            facts_ref.entities.extend(cached.facts.entities);
            facts_ref.references.extend(cached.facts.references);
        }
        for w in cached.warnings {
            bag.push(w);
        }
        Ok(cached.ir)
    } else {
        Err(())
    }
}

fn signatures_compatible(a: &Signature, b: &Signature, env: &C11TypeEnv) -> bool {
    a.name == b.name
        && c11_types_compatible(&a.return_type, &b.return_type, env)
        && a.params.len() == b.params.len()
        && a.params
            .iter()
            .zip(&b.params)
            .all(|(x, y)| c11_types_compatible(x, y, env))
}

pub(crate) fn c11_types_compatible(a: &C11Type, b: &C11Type, env: &C11TypeEnv) -> bool {
    if a == b || a.is_poisoned() || b.is_poisoned() {
        return true;
    }
    match (a, b) {
        (C11Type::Struct(id1), C11Type::Struct(id2)) => {
            let s1 = &env.structs[*id1];
            let s2 = &env.structs[*id2];
            s1.name == s2.name && s1.def_digest == s2.def_digest
        }
        (C11Type::Union(id1), C11Type::Union(id2)) => {
            let u1 = &env.unions[*id1];
            let u2 = &env.unions[*id2];
            u1.name == u2.name && u1.def_digest == u2.def_digest
        }
        (C11Type::Enum(id1), C11Type::Enum(id2)) => {
            let e1 = &env.enums[*id1];
            let e2 = &env.enums[*id2];
            e1.name == e2.name && e1.variants == e2.variants
        }
        (C11Type::Array(e1, l1), C11Type::Array(e2, l2)) => {
            l1 == l2 && c11_types_compatible(e1, e2, env)
        }
        (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) => q1.is_const == q2.is_const && c11_types_compatible(t1, t2, env),
        (
            C11Type::FuncPtr {
                params: p1,
                return_type: r1,
            },
            C11Type::FuncPtr {
                params: p2,
                return_type: r2,
            },
        ) => {
            c11_types_compatible(r1, r2, env)
                && p1.len() == p2.len()
                && p1
                    .iter()
                    .zip(p2)
                    .all(|(x, y)| c11_types_compatible(x, y, env))
        }
        _ => false,
    }
}

fn declaration_environment(
    symbols: &body::Symbols<'_>,
    definitions: &[FunctionDecl],
    env: &C11TypeEnv,
) -> Vec<u8> {
    let mut out = b"utiny.c11.declarations.v2".to_vec();
    encode_str(&mut out, DATA_MODEL_VERSION);
    encode_str(&mut out, NUMERIC_SEMANTICS_VERSION);
    encode_str(&mut out, TYPE_RULES_VERSION);
    encode_str(&mut out, &env.table.digest());
    encode_str(&mut out, &env.table.aggregate_layout_digest());
    for s in &env.structs {
        encode_str(&mut out, &s.name);
        encode_str(&mut out, &s.def_digest);
    }
    for u in &env.unions {
        encode_str(&mut out, &u.name);
        encode_str(&mut out, &u.def_digest);
    }
    for (name, sig) in symbols.signatures {
        encode_str(&mut out, name);
        encode_str(&mut out, &env.display_name(&sig.return_type));
        out.extend_from_slice(&(sig.params.len() as u64).to_be_bytes());
        for p in &sig.params {
            encode_str(&mut out, &env.display_name(p));
        }
        let span = &symbols.spans[name];
        encode_str(&mut out, &span.file);
        out.extend_from_slice(&(span.start as u64).to_be_bytes());
        out.extend_from_slice(&(span.end as u64).to_be_bytes());
        if let Some(&idx) = symbols.indices.get(name) {
            out.push(1);
            out.extend_from_slice(&(idx as u64).to_be_bytes());
            let d = &definitions[idx];
            encode_str(&mut out, &d.file);
            out.extend_from_slice(&(d.span.start as u64).to_be_bytes());
            out.extend_from_slice(&(d.span.end as u64).to_be_bytes());
        } else {
            out.push(0);
        }
    }
    out
}

fn encode_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_be_bytes());
    buf.extend_from_slice(s.as_bytes());
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Signature {
    pub(crate) name: String,
    pub(crate) params: Vec<C11Type>,
    pub(crate) return_type: C11Type,
    pub(crate) is_variadic: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Parameter {
    pub(crate) name: String,
    pub(crate) ty: C11Type,
    pub(crate) quals: Qualifiers,
    pub(crate) span: Range<usize>,
    pub(crate) maybe_unused: bool,
}

pub(crate) struct FunctionDecl {
    pub(crate) signature: Signature,
    pub(crate) params: Vec<Parameter>,
    pub(crate) body: Option<Vec<Token>>,
    pub(crate) body_span: Option<Range<usize>>,
    pub(crate) span: Range<usize>,
    pub(crate) file: String,
    pub(crate) visible: BTreeMap<String, Signature>,
    pub(crate) is_static: bool,
    #[allow(dead_code)]
    pub(crate) attrs: C23Attrs,
}

impl FunctionDecl {
    pub(crate) fn is_entry(&self) -> bool {
        self.signature.name == "main"
            && self.signature.return_type == C11Type::Int
            && self.signature.params.is_empty()
    }
}

#[derive(Debug, Clone)]
pub(crate) enum TokenKind {
    Keyword(String),
    Ident(String),
    IntLit(String),
    FloatLit(String),
    CharLit(i32),
    StringLit(Vec<u8>),
    Symbol(String),
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) span: Range<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct GlobalVarDecl {
    pub(crate) name: String,
    pub(crate) ty: C11Type,
    pub(crate) quals: Qualifiers,
    pub(crate) init_tokens: Option<Vec<Token>>,
    pub(crate) span: Range<usize>,
}

struct DeclParser {
    tokens: Vec<Token>,
    index: usize,
    file: String,
    source_len: usize,
    globals: Vec<GlobalVarDecl>,
}

impl DeclParser {
    fn new(tokens: Vec<Token>, file: &str, source_len: usize) -> Self {
        Self {
            tokens,
            index: 0,
            file: file.to_owned(),
            source_len,
            globals: Vec::new(),
        }
    }

    fn at_end(&self) -> bool {
        self.index >= self.tokens.len()
    }

    fn current_span(&self) -> Range<usize> {
        self.tokens
            .get(self.index)
            .map(|t| t.span.clone())
            .unwrap_or(self.source_len..self.source_len)
    }

    fn peek_kw(&self, kw: &str) -> bool {
        matches!(self.tokens.get(self.index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == kw)
    }

    fn peek_sym(&self, sym: &str) -> bool {
        matches!(self.tokens.get(self.index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == sym)
    }

    fn consume_sym(&mut self, sym: &str) -> bool {
        if matches!(self.tokens.get(self.index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == sym)
        {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, sym: &str) -> C11Result<Range<usize>> {
        if let Some(Token {
            kind: TokenKind::Symbol(s),
            span,
        }) = self.tokens.get(self.index)
        {
            if s == sym {
                let sp = span.clone();
                self.index += 1;
                return Ok(sp);
            }
        }
        Err(self.error_at(
            self.current_span(),
            "E-C11-SYNTAX",
            format!("expected symbol {sym}"),
            "parse",
        ))
    }

    fn expect_ident(&mut self) -> C11Result<(String, Range<usize>)> {
        if let Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) = self.tokens.get(self.index)
        {
            let res = (name.clone(), span.clone());
            self.index += 1;
            return Ok(res);
        }
        Err(self.error_at(
            self.current_span(),
            "E-C11-SYNTAX",
            "expected identifier",
            "parse",
        ))
    }

    fn error_at(
        &self,
        span: Range<usize>,
        code: &str,
        message: impl Into<String>,
        stage: &str,
    ) -> Box<Diagnostic> {
        c11_error(&self.file, span, code, stage, message)
    }

    fn parse_typedef(&mut self, env: &mut C11TypeEnv) -> C11Result<()> {
        self.index += 1;
        let (base_ty, base_quals) = parse_type_specifier_with_quals(
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        let (alias_name, final_ty, _, _) = parse_declarator(
            base_ty,
            base_quals,
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        self.expect_sym(";")?;
        env.typedefs.insert(alias_name, final_ty);
        Ok(())
    }

    fn parse_top_level(
        &mut self,
        visible: &mut BTreeMap<String, Signature>,
        env: &mut C11TypeEnv,
    ) -> C11Result<Option<FunctionDecl>> {
        let mut decl_attrs =
            parse_c23_attributes(&self.tokens, &mut self.index, &self.file, self.source_len)?;
        if self.peek_kw("_Static_assert") || self.peek_kw("static_assert") {
            parse_static_assert_decl(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            return Ok(None);
        }
        let mut is_static = false;
        let mut is_constexpr = false;
        while self.tokens.get(self.index).is_some() {
            let a =
                parse_c23_attributes(&self.tokens, &mut self.index, &self.file, self.source_len)?;
            decl_attrs.merge(a);
            let Some(tok) = self.tokens.get(self.index) else {
                break;
            };
            match &tok.kind {
                TokenKind::Keyword(k) if k == "static" => {
                    is_static = true;
                    self.index += 1;
                }
                TokenKind::Keyword(k) if k == "constexpr" => {
                    is_constexpr = true;
                    self.index += 1;
                }
                TokenKind::Keyword(k)
                    if matches!(k.as_str(), "extern" | "inline" | "_Noreturn") =>
                {
                    if k == "_Noreturn" {
                        decl_attrs.noreturn = true;
                    }
                    self.index += 1;
                }
                TokenKind::Ident(id) if matches!(id.as_str(), "__inline" | "__inline__") => {
                    self.index += 1;
                }
                _ => break,
            }
        }
        let (base_ret, mut base_quals) = parse_type_specifier_with_quals(
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        if is_constexpr {
            base_quals.is_const = true;
        }
        if self.consume_sym(";") {
            return Ok(None);
        }
        let (return_type, _ptr_quals) = parse_pointer_stars(
            base_ret.clone(),
            base_quals,
            &self.tokens,
            &mut self.index,
            &self.file,
            env,
        )?;
        // Support file-scope function pointer variable declarations: `static void *(*__malloc)(size_t) = NULL;`
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "(" && b == "*"
        ) {
            let (fp_name, fp_ty, fp_quals, fp_span) = parse_declarator(
                return_type,
                base_quals,
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            let init_tokens = if self.consume_sym("=") {
                let start = self.index;
                let mut depth = 0usize;
                while let Some(t) = self.tokens.get(self.index) {
                    match &t.kind {
                        TokenKind::Symbol(s) if matches!(s.as_str(), "{" | "(" | "[") => depth += 1,
                        TokenKind::Symbol(s) if matches!(s.as_str(), "}" | ")" | "]") => {
                            depth = depth.saturating_sub(1)
                        }
                        TokenKind::Symbol(s) if depth == 0 && s == ";" => break,
                        _ => {}
                    }
                    self.index += 1;
                }
                Some(self.tokens[start..self.index].to_vec())
            } else {
                None
            };
            self.expect_sym(";")?;
            self.globals.push(GlobalVarDecl {
                name: fp_name,
                ty: fp_ty,
                quals: fp_quals,
                init_tokens,
                span: fp_span,
            });
            return Ok(None);
        }
        let (name, name_span) = self.expect_ident()?;
        // If not followed by `(`, parse one or more file-scope variable declarations!
        if !self.peek_sym("(") {
            let mut cur_name = name;
            let mut cur_span = name_span;
            let mut cur_ty = return_type;
            let mut cur_quals = base_quals;
            loop {
                // Support unsized `arr[] = { ... }` as well as `[N]` / `[M][N]`
                let unsized_elem = if matches!(
                    (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                    (
                        Some(Token { kind: TokenKind::Symbol(a), .. }),
                        Some(Token { kind: TokenKind::Symbol(b), .. })
                    ) if a == "[" && b == "]"
                ) {
                    self.index += 2;
                    Some(cur_ty.clone())
                } else {
                    cur_ty = parse_array_suffixes(
                        cur_ty,
                        &self.tokens,
                        &mut self.index,
                        &self.file,
                        self.source_len,
                        env,
                    )?;
                    None
                };
                let init_tokens = if self.consume_sym("=") {
                    let start = self.index;
                    let mut depth = 0usize;
                    while let Some(t) = self.tokens.get(self.index) {
                        match &t.kind {
                            TokenKind::Symbol(s) if matches!(s.as_str(), "{" | "(" | "[") => {
                                depth += 1
                            }
                            TokenKind::Symbol(s) if matches!(s.as_str(), "}" | ")" | "]") => {
                                depth = depth.saturating_sub(1)
                            }
                            TokenKind::Symbol(s)
                                if depth == 0 && matches!(s.as_str(), ";" | ",") =>
                            {
                                break;
                            }
                            _ => {}
                        }
                        self.index += 1;
                    }
                    Some(self.tokens[start..self.index].to_vec())
                } else {
                    None
                };
                if let Some(elem_ty) = unsized_elem {
                    let count = init_tokens
                        .as_deref()
                        .map(count_brace_init_items)
                        .unwrap_or(1)
                        .max(1);
                    cur_ty = C11Type::Array(Box::new(elem_ty), count as u64);
                    env.intern_ir(&cur_ty);
                }
                if is_constexpr {
                    let Some(ref itoks) = init_tokens else {
                        return Err(self.error_at(
                            cur_span,
                            "E-C23-CONSTEXPR",
                            "constexpr object declaration requires a constant initializer",
                            "type_check",
                        ));
                    };
                    if cur_ty.is_integer() {
                        let mut cidx = 0usize;
                        let Ok(val) =
                            parse_const_i128(itoks, &mut cidx, &self.file, self.source_len, env)
                        else {
                            return Err(self.error_at(
                                cur_span,
                                "E-C23-CONSTEXPR",
                                "constexpr object initializer must be a compile-time constant expression",
                                "type_check",
                            ));
                        };
                        if cidx != itoks.len() {
                            return Err(self.error_at(
                                cur_span,
                                "E-C23-CONSTEXPR",
                                "constexpr object initializer must be a compile-time constant expression",
                                "type_check",
                            ));
                        }
                        env.constexpr_vals
                            .insert(cur_name.clone(), (cur_ty.clone(), val));
                    }
                }
                self.globals.push(GlobalVarDecl {
                    name: cur_name,
                    ty: cur_ty,
                    quals: cur_quals,
                    init_tokens,
                    span: cur_span,
                });
                if !self.consume_sym(",") {
                    break;
                }
                let (nt, nq) = parse_pointer_stars(
                    base_ret.clone(),
                    base_quals,
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    env,
                )?;
                let (nn, ns) = self.expect_ident()?;
                cur_ty = nt;
                cur_quals = nq;
                cur_name = nn;
                cur_span = ns;
            }
            self.expect_sym(";")?;
            return Ok(None);
        }
        self.expect_sym("(")?;
        let mut params = Vec::new();
        let mut is_variadic = false;
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Keyword(k), .. }),
                Some(Token { kind: TokenKind::Symbol(s), .. })
            ) if k == "void" && s == ")"
        ) {
            self.index += 2;
        } else if !self.consume_sym(")") {
            loop {
                if self.consume_sym("...") {
                    is_variadic = true;
                    self.expect_sym(")")?;
                    break;
                }
                let pattrs = parse_c23_attributes(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                )?;
                let (pbase, pquals) = parse_type_specifier_with_quals(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?;
                let (raw_pname, pty, final_quals, pspan) = parse_param_declarator(
                    pbase,
                    pquals,
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?;
                let pattrs_post = parse_c23_attributes(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                )?;
                let is_unnamed = raw_pname.is_empty();
                let pname = if is_unnamed {
                    format!("__unnamed_param_{}", params.len())
                } else {
                    raw_pname
                };
                let maybe_unused = is_unnamed || pattrs.maybe_unused || pattrs_post.maybe_unused;
                if pty == C11Type::Void {
                    return Err(self.error_at(
                        pspan,
                        "E-TYPE-INCOMPLETE",
                        "parameter cannot have incomplete type void",
                        "type_check",
                    ));
                }
                crate::local_slot_limit(&self.file, pspan.clone(), params.len())?;
                if !is_unnamed {
                    if let Some(prev) = params.iter().find(|p: &&Parameter| p.name == pname) {
                        let mut err = self.error_at(
                            pspan,
                            "E-C11-DUPLICATE-PARAMETER",
                            "parameter name is declared more than once",
                            "type_check",
                        );
                        err.related.push(RelatedSpan::new(
                            self.file.clone(),
                            prev.span.start,
                            prev.span.end,
                            "previous parameter",
                        ));
                        return Err(err);
                    }
                }
                params.push(Parameter {
                    name: pname,
                    ty: pty,
                    quals: final_quals,
                    span: pspan,
                    maybe_unused,
                });
                if self.consume_sym(")") {
                    break;
                }
                self.expect_sym(",")?;
            }
        }

        let signature = Signature {
            name: name.clone(),
            params: params.iter().map(|p| p.ty.clone()).collect(),
            return_type,
            is_variadic,
        };
        env.fn_attrs
            .entry(name.clone())
            .or_default()
            .merge(decl_attrs);
        visible.insert(name, signature.clone());
        if self.consume_sym(";") {
            return Ok(Some(FunctionDecl {
                signature,
                params,
                body: None,
                body_span: None,
                span: name_span,
                file: self.file.clone(),
                visible: visible.clone(),
                is_static,
                attrs: decl_attrs,
            }));
        }

        let body_start_idx = self.index;
        let open_span = self.expect_sym("{")?;
        let mut depth = 1_usize;
        while depth > 0 {
            let tok = self.tokens.get(self.index).ok_or_else(|| {
                self.error_at(self.current_span(), "E-C11-SYNTAX", "expected '}'", "parse")
            })?;
            match &tok.kind {
                TokenKind::Symbol(s) if s == "{" => depth += 1,
                TokenKind::Symbol(s) if s == "}" => depth -= 1,
                _ => {}
            }
            self.index += 1;
        }
        let body_end = self.tokens[self.index - 1].span.end;
        let body_tokens = self.tokens[body_start_idx..self.index].to_vec();
        Ok(Some(FunctionDecl {
            signature,
            params,
            body: Some(body_tokens),
            body_span: Some(open_span.start..body_end),
            span: name_span,
            file: self.file.clone(),
            visible: visible.clone(),
            is_static,
            attrs: decl_attrs,
        }))
    }
}

pub(crate) fn is_type_specifier_start(tok: Option<&Token>, env: &C11TypeEnv) -> bool {
    match tok {
        Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) => matches!(
            k.as_str(),
            "void"
                | "_Bool"
                | "bool"
                | "char"
                | "short"
                | "int"
                | "long"
                | "signed"
                | "unsigned"
                | "float"
                | "double"
                | "_Complex"
                | "_BitInt"
                | "const"
                | "constexpr"
                | "volatile"
                | "restrict"
                | "_Atomic"
                | "_Alignas"
                | "alignas"
                | "_Thread_local"
                | "thread_local"
                | "typeof"
                | "typeof_unqual"
                | "static"
                | "register"
                | "auto"
                | "struct"
                | "union"
                | "enum"
        ),
        Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) => env.typedefs.contains_key(name),
        _ => false,
    }
}

pub(crate) fn parse_pointer_stars(
    mut ty: C11Type,
    mut target_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, Qualifiers)> {
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "*") {
        *index += 1;
        let mut ptr_quals = Qualifiers::default();
        while let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            match k.as_str() {
                "const" => ptr_quals.is_const = true,
                "volatile" => ptr_quals.is_volatile = true,
                "restrict" => ptr_quals.is_restrict = true,
                "_Atomic" => ptr_quals.is_atomic = true,
                _ => break,
            }
            *index += 1;
        }
        ty = C11Type::Pointer {
            target: Box::new(ty),
            quals: target_quals,
        };
        env.intern_ir(&ty);
        target_quals = ptr_quals;
    }
    if target_quals.is_restrict && !matches!(ty, C11Type::Pointer { .. }) {
        let sp = tokens
            .get(index.saturating_sub(1))
            .map(|t| t.span.clone())
            .unwrap_or(0..0);
        return Err(c11_error(
            file,
            sp,
            "E-TYPE-RESTRICT-NON-PTR",
            "type_check",
            "'restrict' qualifier may only be applied to object pointer types",
        ));
    }
    Ok((ty, target_quals))
}

/// Parses a declarator including pointers, function pointers `ret (*name)(params)`, and fixed arrays.
pub(crate) fn parse_declarator(
    base_ty: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(String, C11Type, Qualifiers, Range<usize>)> {
    parse_declarator_impl(
        base_ty, base_quals, tokens, index, file, source_len, env, false,
    )
}

fn parse_param_declarator(
    base_ty: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(String, C11Type, Qualifiers, Range<usize>)> {
    parse_declarator_impl(
        base_ty, base_quals, tokens, index, file, source_len, env, true,
    )
}

#[allow(clippy::too_many_arguments)]
fn parse_declarator_impl(
    base_ty: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    decay_unsized_array: bool,
) -> C11Result<(String, C11Type, Qualifiers, Range<usize>)> {
    let (ty_after_stars, final_quals) =
        parse_pointer_stars(base_ty, base_quals, tokens, index, file, env)?;

    // Check function pointer declarator: `(*[const] name[[N]...])(param_types)`
    // and ISO C11 §6.7.6.3p8 function-parameter decay: `(name)(param_types)`
    let is_paren_fp = matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token { kind: TokenKind::Symbol(a), .. }),
            Some(Token { kind: TokenKind::Symbol(b), .. })
        ) if a == "(" && b == "*"
    );
    let is_param_fn_decay = !is_paren_fp
        && decay_unsized_array
        && matches!(
            (
                tokens.get(*index),
                tokens.get(*index + 1),
                tokens.get(*index + 2),
                tokens.get(*index + 3)
            ),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Ident(_), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. }),
                Some(Token { kind: TokenKind::Symbol(c), .. })
            ) if a == "(" && b == ")" && c == "("
        );
    if is_paren_fp || is_param_fn_decay {
        *index += if is_paren_fp { 2 } else { 1 }; // consume `(` `*` or `(`
        let mut fp_quals = final_quals;
        while let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            match k.as_str() {
                "const" => fp_quals.is_const = true,
                "volatile" => fp_quals.is_volatile = true,
                "restrict" => fp_quals.is_restrict = true,
                _ => break,
            }
            *index += 1;
        }
        let (name, span) = match tokens.get(*index) {
            Some(Token {
                kind: TokenKind::Ident(n),
                span,
            }) => {
                *index += 1;
                (n.clone(), span.clone())
            }
            _ => {
                return Err(c11_error(
                    file,
                    tokens
                        .get(*index)
                        .map(|t| t.span.clone())
                        .unwrap_or(source_len..source_len),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected function pointer identifier",
                ));
            }
        };
        let mut array_dims: Vec<u64> = Vec::new();
        while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[")
        {
            *index += 1;
            let len = parse_const_u64(tokens, index, file, source_len, env)?;
            expect_slice_sym(tokens, index, "]", file, source_len)?;
            array_dims.push(len);
        }
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        let mut params = Vec::new();
        if matches!(
            (tokens.get(*index), tokens.get(*index + 1)),
            (
                Some(Token { kind: TokenKind::Keyword(k), .. }),
                Some(Token { kind: TokenKind::Symbol(s), .. })
            ) if k == "void" && s == ")"
        ) {
            *index += 2;
        } else if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")")
        {
            loop {
                let (pt, pq) =
                    parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
                let (pt, _) = parse_pointer_stars(pt, pq, tokens, index, file, env)?;
                // Optional parameter name
                if matches!(
                    tokens.get(*index),
                    Some(Token {
                        kind: TokenKind::Ident(_),
                        ..
                    })
                ) {
                    *index += 1;
                }
                // Optional unsized array parameter decay `T name[]` -> `T *`
                let pt = if matches!(
                    (tokens.get(*index), tokens.get(*index + 1)),
                    (
                        Some(Token { kind: TokenKind::Symbol(a), .. }),
                        Some(Token { kind: TokenKind::Symbol(b), .. })
                    ) if a == "[" && b == "]"
                ) {
                    *index += 2;
                    let ptr = C11Type::Pointer {
                        target: Box::new(pt),
                        quals: pq,
                    };
                    env.intern_ir(&ptr);
                    ptr
                } else {
                    pt
                };
                params.push(pt);
                if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")")
                {
                    *index += 1;
                    break;
                }
                expect_slice_sym(tokens, index, ",", file, source_len)?;
            }
        } else {
            *index += 1;
        }
        let mut fptr = C11Type::FuncPtr {
            params,
            return_type: Box::new(ty_after_stars),
        };
        for &dim in array_dims.iter().rev() {
            fptr = C11Type::Array(Box::new(fptr), dim);
        }
        env.intern_ir(&fptr);
        return Ok((name, fptr, fp_quals, span));
    }

    let (name, span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(n),
            span,
        }) => {
            *index += 1;
            (n.clone(), span.clone())
        }
        Some(Token {
            kind: TokenKind::Symbol(s),
            span,
        }) if decay_unsized_array && matches!(s.as_str(), "," | ")" | "[") => {
            (String::new(), span.clone())
        }
        _ => {
            return Err(c11_error(
                file,
                tokens
                    .get(*index)
                    .map(|t| t.span.clone())
                    .unwrap_or(source_len..source_len),
                "E-C11-SYNTAX",
                "parse",
                "expected declarator identifier",
            ));
        }
    };
    let final_ty = if decay_unsized_array
        && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[")
        && matches!(tokens.get(*index + 1), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "]")
    {
        *index += 2;
        let elem_ty = parse_array_suffixes(ty_after_stars, tokens, index, file, source_len, env)?;
        let ptr_ty = C11Type::Pointer {
            target: Box::new(elem_ty),
            quals: final_quals,
        };
        env.intern_ir(&ptr_ty);
        ptr_ty
    } else {
        parse_array_suffixes(ty_after_stars, tokens, index, file, source_len, env)?
    };
    if final_quals.is_atomic && matches!(final_ty, C11Type::Array(..)) {
        return Err(c11_error(
            file,
            span,
            "E-TYPE-ATOMIC-INVALID",
            "type_check",
            "'_Atomic' qualifier cannot be applied to an array type",
        ));
    }
    Ok((name, final_ty, final_quals, span))
}

pub(crate) fn parse_array_suffixes(
    base: C11Type,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let mut dims = Vec::new();
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[") {
        let open_span = tokens[*index].span.clone();
        *index += 1;
        let len = parse_const_u64(tokens, index, file, source_len, env)?;
        if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "]")
        {
            return Err(c11_error(
                file,
                open_span,
                "E-C11-SYNTAX",
                "parse",
                "expected ']' after array length",
            ));
        }
        *index += 1;
        dims.push((len, open_span));
    }
    let mut ty = base;
    for (len, span) in dims.into_iter().rev() {
        if matches!(ty, C11Type::Struct(id) if env.structs[id].has_flex_array) {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "cannot form an array of structs containing a flexible array member",
            ));
        }
        if len == 0 {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-ARRAY-LENGTH",
                "type_check",
                "C11 fixed array length must be positive",
            ));
        }
        ty = C11Type::Array(Box::new(ty), len);
        let Some((sz, _)) = env.size_and_align(&ty) else {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "array element must be a complete type",
            ));
        };
        if sz > MAX_BY_VALUE_AGGREGATE_BYTES {
            return Err(c11_error(
                file,
                span,
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "fixed array exceeds 64 KiB by-value aggregate limit",
            ));
        }
        env.intern_ir(&ty);
    }
    Ok(ty)
}

pub(crate) fn parse_c23_attributes(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<C23Attrs> {
    let mut attrs = C23Attrs::default();
    while matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token { kind: TokenKind::Symbol(a), .. }),
            Some(Token { kind: TokenKind::Symbol(b), .. })
        ) if a == "[" && b == "["
    ) {
        *index += 2;
        loop {
            if matches!(
                (tokens.get(*index), tokens.get(*index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == "]" && b == "]"
            ) {
                *index += 2;
                break;
            }
            if *index >= tokens.len() {
                return Err(c11_error(
                    file,
                    source_len..source_len,
                    "E-C11-SYNTAX",
                    "parse",
                    "unterminated C23 attribute `[[...]]`",
                ));
            }
            // Optional vendor prefix `prefix::attr`
            let mut attr_name = match tokens.get(*index) {
                Some(Token {
                    kind: TokenKind::Ident(n) | TokenKind::Keyword(n),
                    ..
                }) => {
                    *index += 1;
                    n.clone()
                }
                _ => {
                    return Err(c11_error(
                        file,
                        tokens
                            .get(*index)
                            .map(|t| t.span.clone())
                            .unwrap_or(source_len..source_len),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected attribute identifier inside `[[...]]`",
                    ));
                }
            };
            if matches!(
                (tokens.get(*index), tokens.get(*index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == ":" && b == ":"
            ) {
                *index += 2;
                if let Some(Token {
                    kind: TokenKind::Ident(n) | TokenKind::Keyword(n),
                    ..
                }) = tokens.get(*index)
                {
                    attr_name = n.clone();
                    *index += 1;
                }
            }
            // Optional attribute argument clause `(...)`
            if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(")
            {
                *index += 1;
                let mut depth = 1usize;
                while *index < tokens.len() && depth > 0 {
                    match &tokens[*index].kind {
                        TokenKind::Symbol(s) if s == "(" => depth += 1,
                        TokenKind::Symbol(s) if s == ")" => depth -= 1,
                        _ => {}
                    }
                    *index += 1;
                }
            }
            let norm = attr_name.trim_matches('_');
            match norm {
                "nodiscard" => attrs.nodiscard = true,
                "maybe_unused" => attrs.maybe_unused = true,
                "deprecated" => attrs.deprecated = true,
                "noreturn" => attrs.noreturn = true,
                "fallthrough" => attrs.fallthrough = true,
                _ => {}
            }
            if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ",")
            {
                *index += 1;
            }
        }
    }
    Ok(attrs)
}

pub(crate) fn parse_static_assert_decl(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<()> {
    let kw_span = tokens[*index].span.clone();
    let is_c23_kw = matches!(
        tokens.get(*index),
        Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "static_assert"
    );
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let cond_span = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or_else(|| kw_span.clone());
    let cond = parse_const_i128(tokens, index, file, source_len, env)?;
    let msg = if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ",")
    {
        *index += 1;
        let mut s = String::new();
        while let Some(Token {
            kind: TokenKind::StringLit(bytes),
            ..
        }) = tokens.get(*index)
        {
            s.push_str(&String::from_utf8_lossy(bytes));
            *index += 1;
        }
        Some(s)
    } else {
        let _ = (is_c23_kw, env.mode.is_c23());
        None
    };
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    expect_slice_sym(tokens, index, ";", file, source_len)?;
    if cond == 0 {
        let detail = match msg {
            Some(m) if !m.is_empty() => format!("static assertion failed: {m}"),
            _ => "static assertion failed".to_owned(),
        };
        return Err(c11_error(
            file,
            cond_span,
            "E-C11-STATIC-ASSERT",
            "type_check",
            detail,
        ));
    }
    Ok(())
}

pub(crate) fn parse_const_i128(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    parse_const_ternary(tokens, index, file, source_len, env)
}

fn parse_const_ternary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let cond = parse_const_logor(tokens, index, file, source_len, env)?;
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "?") {
        *index += 1;
        let t = parse_const_i128(tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ":", file, source_len)?;
        let f = parse_const_ternary(tokens, index, file, source_len, env)?;
        return Ok(if cond != 0 { t } else { f });
    }
    Ok(cond)
}

fn parse_const_logor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_logand(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "||")
    {
        *index += 1;
        let rhs = parse_const_logand(tokens, index, file, source_len, env)?;
        lhs = i128::from(lhs != 0 || rhs != 0);
    }
    Ok(lhs)
}

fn parse_const_logand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_bitor(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "&&")
    {
        *index += 1;
        let rhs = parse_const_bitor(tokens, index, file, source_len, env)?;
        lhs = i128::from(lhs != 0 && rhs != 0);
    }
    Ok(lhs)
}

fn parse_const_bitor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_bitxor(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "|") {
        *index += 1;
        lhs |= parse_const_bitxor(tokens, index, file, source_len, env)?;
    }
    Ok(lhs)
}

fn parse_const_bitxor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_bitand(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "^") {
        *index += 1;
        lhs ^= parse_const_bitand(tokens, index, file, source_len, env)?;
    }
    Ok(lhs)
}

fn parse_const_bitand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_eq(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "&") {
        *index += 1;
        lhs &= parse_const_eq(tokens, index, file, source_len, env)?;
    }
    Ok(lhs)
}

fn parse_const_eq(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_rel(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "==")
        {
            *index += 1;
            let rhs = parse_const_rel(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs == rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "!=")
        {
            *index += 1;
            let rhs = parse_const_rel(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs != rhs);
        } else {
            break;
        }
    }
    Ok(lhs)
}

fn parse_const_rel(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_shift(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "<")
        {
            *index += 1;
            let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs < rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "<=")
        {
            *index += 1;
            let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs <= rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ">")
        {
            *index += 1;
            let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs > rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ">=")
        {
            *index += 1;
            let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs >= rhs);
        } else {
            break;
        }
    }
    Ok(lhs)
}

fn parse_const_shift(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_add(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "<<")
        {
            *index += 1;
            let rhs = parse_const_add(tokens, index, file, source_len, env)?;
            lhs = lhs.wrapping_shl((rhs.clamp(0, 127)) as u32);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ">>")
        {
            *index += 1;
            let rhs = parse_const_add(tokens, index, file, source_len, env)?;
            lhs = lhs.wrapping_shr((rhs.clamp(0, 127)) as u32);
        } else {
            break;
        }
    }
    Ok(lhs)
}

fn parse_const_add(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_mul(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "+")
        {
            *index += 1;
            lhs = lhs.wrapping_add(parse_const_mul(tokens, index, file, source_len, env)?);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "-")
        {
            *index += 1;
            lhs = lhs.wrapping_sub(parse_const_mul(tokens, index, file, source_len, env)?);
        } else {
            break;
        }
    }
    Ok(lhs)
}

fn parse_const_mul(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_unary(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "*")
        {
            *index += 1;
            lhs = lhs.wrapping_mul(parse_const_unary(tokens, index, file, source_len, env)?);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "/")
        {
            *index += 1;
            let rhs = parse_const_unary(tokens, index, file, source_len, env)?;
            if rhs == 0 {
                return Err(c11_error(
                    file,
                    source_len..source_len,
                    "E-TYPE-ARRAY-LENGTH",
                    "type_check",
                    "division by zero in constant expression",
                ));
            }
            lhs = lhs.wrapping_div(rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "%")
        {
            *index += 1;
            let rhs = parse_const_unary(tokens, index, file, source_len, env)?;
            if rhs == 0 {
                return Err(c11_error(
                    file,
                    source_len..source_len,
                    "E-TYPE-ARRAY-LENGTH",
                    "type_check",
                    "modulo by zero in constant expression",
                ));
            }
            lhs = lhs.wrapping_rem(rhs);
        } else {
            break;
        }
    }
    Ok(lhs)
}

fn parse_const_unary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "-") {
        *index += 1;
        return Ok(-parse_const_unary(tokens, index, file, source_len, env)?);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "+") {
        *index += 1;
        return parse_const_unary(tokens, index, file, source_len, env);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "~") {
        *index += 1;
        return Ok(!parse_const_unary(tokens, index, file, source_len, env)?);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "!") {
        *index += 1;
        return Ok(i128::from(
            parse_const_unary(tokens, index, file, source_len, env)? == 0,
        ));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "sizeof")
    {
        let sp = tokens[*index].span.clone();
        *index += 1;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
        let ty = parse_array_suffixes(ty, tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        let (sz, _) = env.size_and_align(&ty).ok_or_else(|| {
            c11_error(
                file,
                sp,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "cannot apply sizeof to incomplete type",
            )
        })?;
        return Ok(i128::from(sz));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "_Alignof" | "alignof"))
    {
        let sp = tokens[*index].span.clone();
        *index += 1;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
        let ty = parse_array_suffixes(ty, tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        let (_, al) = env.size_and_align(&ty).ok_or_else(|| {
            c11_error(
                file,
                sp,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "cannot apply alignof to incomplete type",
            )
        })?;
        return Ok(i128::from(al));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "true")
    {
        *index += 1;
        return Ok(1);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "false")
    {
        *index += 1;
        return Ok(0);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(") {
        *index += 1;
        let v = parse_const_i128(tokens, index, file, source_len, env)?;
        if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")")
        {
            return Err(c11_error(
                file,
                source_len..source_len,
                "E-C11-SYNTAX",
                "parse",
                "expected ')' in constant expression",
            ));
        }
        *index += 1;
        return Ok(v);
    }
    let tok = tokens.get(*index).ok_or_else(|| {
        c11_error(
            file,
            source_len..source_len,
            "E-C11-SYNTAX",
            "parse",
            "expected integer constant expression",
        )
    })?;
    match &tok.kind {
        TokenKind::IntLit(text) => {
            let (ty, bits) = parse_c11_int_literal(text, file, tok.span.clone())?;
            *index += 1;
            let (w, signed) = ty.int_info(env).unwrap();
            Ok(if signed {
                i128::from(utiny_core::numerics::sign_extend(bits, w.bits()))
            } else {
                i128::from(bits)
            })
        }
        TokenKind::CharLit(c) => {
            *index += 1;
            Ok(i128::from(*c))
        }
        TokenKind::Ident(name) => {
            if let Some((_, v)) = env
                .enum_consts
                .get(name)
                .or_else(|| env.constexpr_vals.get(name))
            {
                let v = *v;
                *index += 1;
                return Ok(v);
            }
            Err(c11_error(
                file,
                tok.span.clone(),
                "E-TYPE-ARRAY-LENGTH",
                "type_check",
                format!("expected integer constant, found {name}"),
            ))
        }
        _ => Err(c11_error(
            file,
            tok.span.clone(),
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "expected integer constant expression",
        )),
    }
}

fn parse_const_u64(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<u64> {
    let sp = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len);
    let v = parse_const_i128(tokens, index, file, source_len, env)?;
    if v < 0 {
        return Err(c11_error(
            file,
            sp,
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "array length cannot be negative",
        ));
    }
    u64::try_from(v).map_err(|_| {
        c11_error(
            file,
            sp,
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "array length exceeds supported bounds",
        )
    })
}

fn consume_trailing_quals(tokens: &[Token], index: &mut usize, quals: &mut Qualifiers) {
    while let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(*index)
    {
        match k.as_str() {
            "const" => quals.is_const = true,
            "volatile" => quals.is_volatile = true,
            "restrict" => quals.is_restrict = true,
            "_Atomic" => quals.is_atomic = true,
            _ => break,
        }
        *index += 1;
    }
}

pub(crate) fn parse_type_specifier_with_quals(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, Qualifiers)> {
    let mut quals = Qualifiers::default();
    loop {
        let _ = parse_c23_attributes(tokens, index, file, source_len)?;
        if let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            match k.as_str() {
                "const" => {
                    quals.is_const = true;
                    *index += 1;
                }
                "constexpr" => {
                    quals.is_const = true;
                    *index += 1;
                }
                "volatile" => {
                    quals.is_volatile = true;
                    *index += 1;
                }
                "restrict" => {
                    quals.is_restrict = true;
                    *index += 1;
                }
                "_Atomic" => {
                    quals.is_atomic = true;
                    *index += 1;
                }
                "static" | "register" | "auto" | "_Thread_local" | "thread_local" => {
                    *index += 1;
                }
                "_Alignas" | "alignas" => {
                    *index += 1;
                    expect_slice_sym(tokens, index, "(", file, source_len)?;
                    // Accept either constant integer expression or type name
                    let save = *index;
                    if parse_const_i128(tokens, index, file, source_len, env).is_err() {
                        *index = save;
                        let (base, q) =
                            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
                        let _ = parse_pointer_stars(base, q, tokens, index, file, env)?;
                    }
                    expect_slice_sym(tokens, index, ")", file, source_len)?;
                }
                _ => break,
            }
        } else {
            break;
        }
    }

    if let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(*index)
    {
        if k == "struct" {
            let t = parse_struct_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "union" {
            let t = parse_union_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "enum" {
            let t = parse_enum_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "typeof" || k == "typeof_unqual" {
            let strip_quals = k == "typeof_unqual";
            *index += 1;
            expect_slice_sym(tokens, index, "(", file, source_len)?;
            let (ty, inner_quals) = if matches!(
                tokens.get(*index),
                Some(Token { kind: TokenKind::Keyword(kw), .. }) if kw == "nullptr"
            ) {
                *index += 1;
                (C11Type::Nullptr, Qualifiers::default())
            } else {
                let save = *index;
                match parse_type_specifier_with_quals(tokens, index, file, source_len, env) {
                    Ok((base, q)) => {
                        let (t, pq) = parse_pointer_stars(base, q, tokens, index, file, env)?;
                        let t = parse_array_suffixes(t, tokens, index, file, source_len, env)?;
                        (t, pq)
                    }
                    Err(_) => {
                        *index = save;
                        match tokens.get(*index) {
                            Some(Token {
                                kind: TokenKind::IntLit(lit),
                                span,
                            }) => {
                                let (t, _) = parse_c11_int_literal(lit, file, span.clone())?;
                                *index += 1;
                                (t, Qualifiers::default())
                            }
                            Some(Token {
                                kind: TokenKind::Ident(name),
                                ..
                            }) => {
                                let t = env
                                    .constexpr_vals
                                    .get(name)
                                    .or_else(|| env.enum_consts.get(name))
                                    .map(|(t, _)| t.clone())
                                    .unwrap_or(C11Type::Int);
                                *index += 1;
                                (t, Qualifiers::default())
                            }
                            _ => {
                                return Err(c11_error(
                                    file,
                                    tokens
                                        .get(*index)
                                        .map(|t| t.span.clone())
                                        .unwrap_or(source_len..source_len),
                                    "E-C11-SYNTAX",
                                    "parse",
                                    "expected type or expression inside typeof(...)",
                                ));
                            }
                        }
                    }
                }
            };
            expect_slice_sym(tokens, index, ")", file, source_len)?;
            let mut out_q = if strip_quals {
                Qualifiers::default()
            } else {
                inner_quals
            };
            out_q.is_const |= quals.is_const;
            out_q.is_volatile |= quals.is_volatile;
            consume_trailing_quals(tokens, index, &mut out_q);
            return Ok((ty, out_q));
        }
    }

    if let Some(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = tokens.get(*index)
    {
        if let Some(resolved) = env.typedefs.get(name).cloned() {
            *index += 1;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((resolved, quals));
        }
    }

    let start_span = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len);
    let mut saw_void = false;
    let mut saw_bool = false;
    let mut saw_char = false;
    let mut saw_short = false;
    let mut saw_int = false;
    let mut long_count = 0_u8;
    let mut saw_signed = false;
    let mut saw_unsigned = false;
    let mut saw_float = false;
    let mut saw_double = false;
    let mut saw_complex = false;
    let mut bitint_bits: Option<(u8, Range<usize>)> = None;
    let mut any = false;

    while let Some(Token {
        kind: TokenKind::Keyword(k),
        span,
    }) = tokens.get(*index)
    {
        let span = span.clone();
        match k.as_str() {
            "const" | "constexpr" => quals.is_const = true,
            "volatile" => quals.is_volatile = true,
            "restrict" => quals.is_restrict = true,
            "_Atomic" => quals.is_atomic = true,
            "void" => saw_void = true,
            "_Bool" | "bool" => saw_bool = true,
            "char" => saw_char = true,
            "short" => saw_short = true,
            "int" => saw_int = true,
            "long" => {
                long_count += 1;
                if long_count > 2 {
                    return Err(c11_error(
                        file,
                        span,
                        "E-C11-SYNTAX",
                        "parse",
                        "too many 'long' type specifiers",
                    ));
                }
            }
            "signed" => saw_signed = true,
            "unsigned" => saw_unsigned = true,
            "float" => saw_float = true,
            "double" => saw_double = true,
            "_Complex" => saw_complex = true,
            "_BitInt" => {
                *index += 1;
                expect_slice_sym(tokens, index, "(", file, source_len)?;
                let w = parse_const_i128(tokens, index, file, source_len, env)?;
                expect_slice_sym(tokens, index, ")", file, source_len)?;
                if !(1..=64).contains(&w) {
                    return Err(c11_error(
                        file,
                        span,
                        "E-C23-BITINT",
                        "type_check",
                        format!("_BitInt width {w} is out of supported range 1..=64"),
                    ));
                }
                bitint_bits = Some((w as u8, span));
                any = true;
                continue;
            }
            _ => break,
        }
        any = true;
        *index += 1;
    }

    if let Some((bits, bspan)) = bitint_bits {
        let signed = !saw_unsigned;
        if signed && bits < 2 {
            return Err(c11_error(
                file,
                bspan,
                "E-C23-BITINT",
                "type_check",
                "signed _BitInt(N) requires N >= 2",
            ));
        }
        if saw_signed && saw_unsigned {
            return Err(c11_error(
                file,
                bspan,
                "E-C11-TYPE",
                "type_check",
                "cannot combine 'signed' and 'unsigned'",
            ));
        }
        return Ok((C11Type::BitInt { bits, signed }, quals));
    }

    if !any {
        return Err(c11_error(
            file,
            start_span,
            "E-C11-SYNTAX",
            "parse",
            "expected C11 type specifier",
        ));
    }
    let end = tokens
        .get(index.saturating_sub(1))
        .map(|t| t.span.end)
        .unwrap_or(start_span.end);
    let full_span = start_span.start..end;

    if saw_signed && saw_unsigned {
        return Err(c11_error(
            file,
            full_span,
            "E-C11-TYPE",
            "type_check",
            "cannot combine 'signed' and 'unsigned'",
        ));
    }
    let ty = if saw_void {
        if saw_bool
            || saw_char
            || saw_short
            || saw_int
            || long_count > 0
            || saw_signed
            || saw_unsigned
            || saw_float
            || saw_double
            || saw_complex
        {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with 'void'",
            ));
        }
        C11Type::Void
    } else if saw_bool {
        if saw_char
            || saw_short
            || saw_int
            || long_count > 0
            || saw_signed
            || saw_unsigned
            || saw_float
            || saw_double
            || saw_complex
        {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with '_Bool'",
            ));
        }
        C11Type::Bool
    } else if saw_float {
        if saw_char
            || saw_short
            || saw_int
            || long_count > 0
            || saw_signed
            || saw_unsigned
            || saw_double
        {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with 'float'",
            ));
        }
        if saw_complex {
            C11Type::FloatComplex
        } else {
            C11Type::Float
        }
    } else if saw_double {
        if saw_char || saw_short || saw_int || long_count > 1 || saw_signed || saw_unsigned {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with 'double'",
            ));
        }
        match (long_count, saw_complex) {
            (0, false) => C11Type::Double,
            (0, true) => C11Type::DoubleComplex,
            (1, false) => C11Type::LongDouble,
            (1, true) => C11Type::LongDoubleComplex,
            _ => unreachable!(),
        }
    } else if saw_complex {
        return Err(c11_error(
            file,
            full_span,
            "E-C11-TYPE",
            "type_check",
            "'_Complex' must combine with float, double or long double",
        ));
    } else if saw_char {
        if saw_short || saw_int || long_count > 0 {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with 'char'",
            ));
        }
        if saw_unsigned {
            C11Type::UChar
        } else if saw_signed {
            C11Type::SChar
        } else {
            C11Type::Char
        }
    } else if saw_short {
        if long_count > 0 {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "cannot combine 'short' and 'long'",
            ));
        }
        if saw_unsigned {
            C11Type::UShort
        } else {
            C11Type::Short
        }
    } else if long_count == 2 {
        if saw_unsigned {
            C11Type::ULongLong
        } else {
            C11Type::LongLong
        }
    } else if long_count == 1 {
        if saw_unsigned {
            C11Type::ULong
        } else {
            C11Type::Long
        }
    } else if saw_unsigned {
        C11Type::UInt
    } else if saw_signed || saw_int {
        C11Type::Int
    } else {
        return Err(c11_error(
            file,
            full_span,
            "E-C11-SYNTAX",
            "parse",
            "incomplete type specifier",
        ));
    };
    Ok((ty, quals))
}

fn parse_struct_specifier(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let kw_span = tokens[*index].span.clone();
    *index += 1;
    let (tag_name, tag_span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(n),
            span,
        }) => {
            *index += 1;
            (n.clone(), span.clone())
        }
        _ => (
            format!("__anon_struct_{}", env.structs.len()),
            kw_span.clone(),
        ),
    };

    if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        if let Some(&id) = env.struct_by_name.get(&tag_name) {
            return Ok(C11Type::Struct(id));
        }
        // Allow ISO C11 forward declaration (`struct Foo;` or `struct Foo *p;` / `typedef struct Foo *Bar;`)
        let is_forward_ref = matches!(
            tokens.get(*index),
            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "*" || s == ";"
        );
        if is_forward_ref {
            let placeholder_ir = env.table.push_raw(TypeKind::Unit);
            let id = env.structs.len();
            env.structs.push(C11StructDef {
                name: tag_name.clone(),
                file: file.to_owned(),
                span: tag_span.clone(),
                fields: Vec::new(),
                size: 0,
                align: 0,
                has_flex_array: false,
                flex_member: None,
                ir_id: placeholder_ir,
                def_digest: "__incomplete__".to_owned(),
                complete: false,
            });
            env.struct_by_name.insert(tag_name, id);
            return Ok(C11Type::Struct(id));
        }
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-STRUCT-FIELD",
            "type_check",
            format!("incomplete or recursive struct {tag_name}"),
        ));
    }
    *index += 1;

    // Pre-reserve an incomplete placeholder (or reuse an existing forward-declared incomplete placeholder)
    // so self-referential pointer fields (`struct Node *next`) and forward typedefs resolve cleanly.
    let reserved_id: Option<(usize, TypeId)> =
        if let Some(&existing_id) = env.struct_by_name.get(&tag_name) {
            if !env.structs[existing_id].complete {
                Some((existing_id, env.structs[existing_id].ir_id))
            } else {
                None
            }
        } else {
            let placeholder_ir = env.table.push_raw(TypeKind::Unit);
            let id = env.structs.len();
            env.structs.push(C11StructDef {
                name: tag_name.clone(),
                file: file.to_owned(),
                span: tag_span.clone(),
                fields: Vec::new(),
                size: 0,
                align: 0,
                has_flex_array: false,
                flex_member: None,
                ir_id: placeholder_ir,
                def_digest: "__incomplete__".to_owned(),
                complete: false,
            });
            env.struct_by_name.insert(tag_name.clone(), id);
            Some((id, placeholder_ir))
        };

    struct ParsedField {
        name: Option<String>,
        ty: C11Type,
        bf_width: Option<u32>,
        span: Range<usize>,
        is_flex: bool,
        is_anon: bool,
    }
    let mut parsed_fields: Vec<ParsedField> = Vec::new();
    let mut seen_names = BTreeSet::new();
    let mut saw_flex = false;
    while !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}")
    {
        if *index >= tokens.len() {
            return Err(c11_error(
                file,
                kw_span,
                "E-C11-SYNTAX",
                "parse",
                "unterminated struct definition",
            ));
        }
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "_Static_assert" | "static_assert"))
        {
            parse_static_assert_decl(tokens, index, file, source_len, env)?;
            continue;
        }
        if saw_flex {
            return Err(c11_error(
                file,
                tokens[*index].span.clone(),
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "flexible array member must be the last member of a struct",
            ));
        }
        let field_start_span = tokens[*index].span.clone();
        let (fbase, fquals) =
            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        // ISO C11 §6.7.2.1p13: anonymous struct/union member `struct { ... };` / `union { ... };`
        if matches!(fbase, C11Type::Struct(_) | C11Type::Union(_))
            && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ";")
        {
            *index += 1;
            let anon_name = format!("__anon_member_{}", parsed_fields.len());
            parsed_fields.push(ParsedField {
                name: Some(anon_name),
                ty: fbase,
                bf_width: None,
                span: field_start_span,
                is_flex: false,
                is_anon: true,
            });
            continue;
        }
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ":")
        {
            let colon_span = tokens[*index].span.clone();
            *index += 1;
            let width = parse_const_i128(tokens, index, file, source_len, env)?;
            if width < 0 {
                return Err(c11_error(
                    file,
                    colon_span,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "bit-field width cannot be negative",
                ));
            }
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            parsed_fields.push(ParsedField {
                name: None,
                ty: fbase,
                bf_width: Some(width as u32),
                span: colon_span,
                is_flex: false,
                is_anon: false,
            });
            continue;
        }
        let (fbase_ptr, fptr_quals) = parse_pointer_stars(fbase, fquals, tokens, index, file, env)?;
        if matches!(
            (tokens.get(*index), tokens.get(*index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "(" && b == "*"
        ) {
            let (fname, fty, _, fspan) =
                parse_declarator(fbase_ptr, fptr_quals, tokens, index, file, source_len, env)?;
            if !seen_names.insert(fname.clone()) {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("duplicate struct member {fname}"),
                ));
            }
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            parsed_fields.push(ParsedField {
                name: Some(fname),
                ty: fty,
                bf_width: None,
                span: fspan,
                is_flex: false,
                is_anon: false,
            });
            continue;
        }
        if fbase_ptr == C11Type::Void {
            return Err(c11_error(
                file,
                tokens[index.saturating_sub(1)].span.clone(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "struct member cannot have type void",
            ));
        }
        let (fname, fspan) = match tokens.get(*index) {
            Some(Token {
                kind: TokenKind::Ident(n),
                span,
            }) => {
                *index += 1;
                (n.clone(), span.clone())
            }
            _ => {
                return Err(c11_error(
                    file,
                    tokens
                        .get(*index)
                        .map(|t| t.span.clone())
                        .unwrap_or(source_len..source_len),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected struct member name",
                ));
            }
        };
        if !seen_names.insert(fname.clone()) {
            return Err(c11_error(
                file,
                fspan,
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                format!("duplicate struct member {fname}"),
            ));
        }
        if matches!(
            (tokens.get(*index), tokens.get(*index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "[" && b == "]"
        ) {
            *index += 2;
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            if parsed_fields.iter().all(|f| f.name.is_none()) {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-FLEX-ARRAY",
                    "type_check",
                    "flexible array member cannot be the sole member of a struct",
                ));
            }
            saw_flex = true;
            parsed_fields.push(ParsedField {
                name: Some(fname),
                ty: fbase_ptr,
                bf_width: None,
                span: fspan,
                is_flex: true,
                is_anon: false,
            });
            continue;
        }
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ":")
        {
            *index += 1;
            let width = parse_const_i128(tokens, index, file, source_len, env)?;
            if width <= 0 {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "named bit-field width must be positive",
                ));
            }
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            parsed_fields.push(ParsedField {
                name: Some(fname),
                ty: fbase_ptr,
                bf_width: Some(width as u32),
                span: fspan,
                is_flex: false,
                is_anon: false,
            });
            continue;
        }
        let fty = parse_array_suffixes(fbase_ptr, tokens, index, file, source_len, env)?;
        if matches!(fty, C11Type::Struct(id) if env.structs[id].has_flex_array) {
            return Err(c11_error(
                file,
                fspan,
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "struct with flexible array member cannot be nested by value",
            ));
        }
        expect_slice_sym(tokens, index, ";", file, source_len)?;
        parsed_fields.push(ParsedField {
            name: Some(fname),
            ty: fty,
            bf_width: None,
            span: fspan,
            is_flex: false,
            is_anon: false,
        });
    }
    *index += 1;

    if parsed_fields.is_empty() {
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-EMPTY-STRUCT",
            "type_check",
            "C11 does not permit an empty struct",
        ));
    }

    let mut offset = 0_u64;
    let mut max_align = 1_u64;
    let mut active_bf: Option<(u64, u8, u32)> = None;
    let mut fields = Vec::new();
    let mut ir_fields = Vec::new();
    let mut flex_member: Option<(String, C11Type, u64)> = None;

    for ParsedField {
        name: opt_name,
        ty: fty,
        bf_width: opt_bf_width,
        span: fspan,
        is_flex,
        is_anon,
    } in parsed_fields
    {
        if is_flex {
            active_bf = None;
            let fa = env.size_and_align(&fty).map_or(1, |(_, a)| a);
            let flex_off = align_up(offset, fa);
            max_align = max_align.max(fa);
            if let Some(fname) = opt_name {
                flex_member = Some((fname, fty, flex_off));
            }
            continue;
        }
        if let Some(bf_width) = opt_bf_width {
            if !fty.is_integer() {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "bit-field must have an integer or _Bool type",
                ));
            }
            let (unit_bytes_u64, unit_align) = env.size_and_align(&fty).expect("int size");
            let unit_bytes = unit_bytes_u64 as u8;
            let unit_bits = u32::from(unit_bytes) * 8;
            if bf_width > unit_bits {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-BITFIELD",
                    "type_check",
                    format!("bit-field width {bf_width} exceeds type width {unit_bits}"),
                ));
            }
            if bf_width == 0 {
                active_bf = None;
                offset = align_up(offset, unit_align);
                max_align = max_align.max(unit_align);
                continue;
            }
            max_align = max_align.max(unit_align);
            let (unit_offset, bit_offset) = match active_bf {
                Some((uoff, ubytes, used))
                    if ubytes == unit_bytes && used + bf_width <= unit_bits =>
                {
                    active_bf = Some((uoff, ubytes, used + bf_width));
                    (uoff, used)
                }
                _ => {
                    offset = align_up(offset, unit_align);
                    let uoff = offset;
                    offset += unit_bytes_u64;
                    active_bf = Some((uoff, unit_bytes, bf_width));
                    (uoff, 0)
                }
            };
            if let Some(name) = opt_name {
                let signed = fty != C11Type::Bool && fty.int_info(env).is_some_and(|(_, s)| s);
                let bf_spec = BitFieldSpec {
                    bit_offset,
                    bit_width: bf_width,
                    storage_unit_offset: unit_offset,
                    storage_unit_bytes: unit_bytes,
                    signed,
                };
                let ir_ty = env.intern_ir(&fty);
                ir_fields.push(StructFieldDef {
                    name: name.clone(),
                    ty: ir_ty,
                    byte_offset: unit_offset,
                    bitfield: Some(bf_spec),
                    embedded: false,
                });
                fields.push(C11Field {
                    name,
                    ty: fty,
                    byte_offset: unit_offset,
                    bitfield: Some(bf_spec),
                    is_anonymous: false,
                });
            }
            continue;
        }
        active_bf = None;
        let (fsize, falign) = env.size_and_align(&fty).ok_or_else(|| {
            let code = if matches!(fty, C11Type::Struct(id) if !env.structs[id].complete) {
                "E-TYPE-STRUCT-FIELD"
            } else {
                "E-TYPE-INCOMPLETE"
            };
            c11_error(
                file,
                fspan.clone(),
                code,
                "type_check",
                "struct member has incomplete or recursive type",
            )
        })?;
        offset = align_up(offset, falign);
        let byte_offset = offset;
        offset = offset.checked_add(fsize).ok_or_else(|| {
            c11_error(
                file,
                fspan,
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "struct size overflow",
            )
        })?;
        max_align = max_align.max(falign);
        let name = opt_name.expect("regular field has name");
        let ir_ty = env.intern_ir(&fty);
        ir_fields.push(StructFieldDef {
            name: name.clone(),
            ty: ir_ty,
            byte_offset,
            bitfield: None,
            embedded: false,
        });
        fields.push(C11Field {
            name,
            ty: fty,
            byte_offset,
            bitfield: None,
            is_anonymous: is_anon,
        });
    }

    let size = align_up(offset, max_align);
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        return Err(c11_error(
            file,
            tag_span,
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "struct exceeds 64 KiB by-value aggregate limit",
        ));
    }
    let def_digest = digest_bytes(
        format!("c11.struct:{tag_name}:{ir_fields:?}:{size}:{max_align}:{saw_flex}").as_bytes(),
    );

    if let Some((id, placeholder_ir)) = reserved_id {
        env.table.set_entry(
            placeholder_ir,
            TypeKind::Struct {
                nominal_id: NominalId {
                    profile: C11_PROFILE.to_owned(),
                    file: file.to_owned(),
                    name: tag_name.clone(),
                    def_digest: def_digest.clone(),
                },
                fields: ir_fields,
                size,
                align: max_align,
                has_flex_array: saw_flex,
            },
        );
        env.structs[id] = C11StructDef {
            name: tag_name,
            file: file.to_owned(),
            span: tag_span,
            fields,
            size,
            align: max_align,
            has_flex_array: saw_flex,
            flex_member,
            ir_id: placeholder_ir,
            def_digest,
            complete: true,
        };
        return Ok(C11Type::Struct(id));
    }

    if let Some(&existing_id) = env.struct_by_name.get(&tag_name) {
        if env.structs[existing_id].def_digest == def_digest {
            return Ok(C11Type::Struct(existing_id));
        }
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-STRUCT-FIELD",
            "type_check",
            format!("conflicting redefinition of struct {tag_name}"),
        ));
    }

    let ir_id = env.table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.clone(),
            def_digest: def_digest.clone(),
        },
        fields: ir_fields,
        size,
        align: max_align,
        has_flex_array: saw_flex,
    });
    let id = env.structs.len();
    env.structs.push(C11StructDef {
        name: tag_name.clone(),
        file: file.to_owned(),
        span: tag_span,
        fields,
        size,
        align: max_align,
        has_flex_array: saw_flex,
        flex_member,
        ir_id,
        def_digest,
        complete: true,
    });
    env.struct_by_name.insert(tag_name, id);
    Ok(C11Type::Struct(id))
}

fn parse_union_specifier(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let kw_span = tokens[*index].span.clone();
    *index += 1;
    let (tag_name, tag_span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(n),
            span,
        }) => {
            *index += 1;
            (n.clone(), span.clone())
        }
        _ => (
            format!("__anon_union_{}", env.unions.len()),
            kw_span.clone(),
        ),
    };
    if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        let Some(&id) = env.union_by_name.get(&tag_name) else {
            return Err(c11_error(
                file,
                tag_span,
                "E-TYPE-INCOMPLETE",
                "type_check",
                format!("unknown union {tag_name}"),
            ));
        };
        return Ok(C11Type::Union(id));
    }
    *index += 1;

    let mut fields = Vec::new();
    let mut anon_flags = Vec::new();
    let mut ir_fields = Vec::new();
    let mut seen = BTreeSet::new();
    let mut max_size = 0_u64;
    let mut max_align = 1_u64;
    while !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}")
    {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "_Static_assert" | "static_assert"))
        {
            parse_static_assert_decl(tokens, index, file, source_len, env)?;
            continue;
        }
        let fstart = tokens[*index].span.clone();
        let (fbase, fquals) =
            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (fname, fty, fspan, is_anon) = if matches!(
            fbase,
            C11Type::Struct(_) | C11Type::Union(_)
        ) && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ";")
        {
            *index += 1;
            (
                format!("__anon_member_{}", fields.len()),
                fbase,
                fstart,
                true,
            )
        } else {
            let (fname, fty, _, fspan) =
                parse_declarator(fbase, fquals, tokens, index, file, source_len, env)?;
            expect_slice_sym(tokens, index, ";", file, source_len)?;
            if !seen.insert(fname.clone()) {
                return Err(c11_error(
                    file,
                    fspan,
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("duplicate union member {fname}"),
                ));
            }
            (fname, fty, fspan, false)
        };
        let (fsz, fal) = env.size_and_align(&fty).ok_or_else(|| {
            c11_error(
                file,
                fspan,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "union member has incomplete type",
            )
        })?;
        max_size = max_size.max(fsz);
        max_align = max_align.max(fal);
        let fir = env.intern_ir(&fty);
        ir_fields.push(UnionFieldDef {
            name: fname.clone(),
            ty: fir,
        });
        fields.push((fname, fty));
        anon_flags.push(is_anon);
    }
    *index += 1;
    if fields.is_empty() {
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-EMPTY-STRUCT",
            "type_check",
            "C11 does not permit an empty union",
        ));
    }
    let size = align_up(max_size, max_align);
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        return Err(c11_error(
            file,
            tag_span,
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "union exceeds 64 KiB by-value aggregate limit",
        ));
    }
    let def_digest =
        digest_bytes(format!("c11.union:{tag_name}:{ir_fields:?}:{size}:{max_align}").as_bytes());
    if let Some(&existing) = env.union_by_name.get(&tag_name) {
        if env.unions[existing].def_digest == def_digest {
            return Ok(C11Type::Union(existing));
        }
    }
    let ir_id = env.table.intern(TypeKind::Union {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.clone(),
            def_digest: def_digest.clone(),
        },
        fields: ir_fields,
        size,
        align: max_align,
    });
    let id = env.unions.len();
    env.unions.push(C11UnionDef {
        name: tag_name.clone(),
        fields,
        anon_flags,
        size,
        align: max_align,
        ir_id,
        def_digest,
    });
    env.union_by_name.insert(tag_name, id);
    Ok(C11Type::Union(id))
}

fn parse_enum_specifier(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let kw_span = tokens[*index].span.clone();
    *index += 1;
    let (tag_name, tag_span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(n),
            span,
        }) => {
            *index += 1;
            (n.clone(), span.clone())
        }
        _ => (format!("__anon_enum_{}", env.enums.len()), kw_span.clone()),
    };

    // ISO C23 §6.7.2.2: optional fixed underlying type `enum Tag : uint8_t { ... }`
    let explicit_underlying = if env.mode.is_c23()
        && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ":")
    {
        *index += 1;
        let (ut, _) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        if !ut.is_integer() || matches!(ut, C11Type::Enum(_)) {
            return Err(c11_error(
                file,
                tag_span.clone(),
                "E-TYPE-ENUM",
                "type_check",
                "enum underlying type must be an integer type",
            ));
        }
        Some(ut)
    } else {
        None
    };

    if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        let Some(&id) = env.enum_by_name.get(&tag_name) else {
            return Err(c11_error(
                file,
                tag_span,
                "E-TYPE-ENUM",
                "type_check",
                format!("unknown enum {tag_name}"),
            ));
        };
        return Ok(C11Type::Enum(id));
    }
    *index += 1;

    let mut variants = Vec::new();
    let mut next_val: i128 = 0;
    let mut min_val: i128 = 0;
    let mut max_val: i128 = 0;
    while !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}")
    {
        let (vname, vspan) = match tokens.get(*index) {
            Some(Token {
                kind: TokenKind::Ident(n),
                span,
            }) => {
                *index += 1;
                (n.clone(), span.clone())
            }
            _ => {
                return Err(c11_error(
                    file,
                    kw_span,
                    "E-C11-SYNTAX",
                    "parse",
                    "expected enumerator identifier",
                ));
            }
        };
        if env.enum_consts.contains_key(&vname) {
            return Err(c11_error(
                file,
                vspan,
                "E-TYPE-ENUM",
                "type_check",
                format!("duplicate enumerator {vname}"),
            ));
        }
        let val = if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "=")
        {
            *index += 1;
            parse_const_i128(tokens, index, file, source_len, env)?
        } else {
            next_val
        };
        if variants.is_empty() {
            min_val = val;
            max_val = val;
        } else {
            min_val = min_val.min(val);
            max_val = max_val.max(val);
        }
        variants.push((vname.clone(), val));
        env.enum_consts.insert(vname, (C11Type::Int, val));
        next_val = val + 1;
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ",")
        {
            *index += 1;
        } else {
            break;
        }
    }
    expect_slice_sym(tokens, index, "}", file, source_len)?;
    if variants.is_empty() {
        return Err(c11_error(
            file,
            tag_span,
            "E-TYPE-ENUM",
            "type_check",
            "C11 enum must declare at least one enumerator",
        ));
    }

    let underlying = if let Some(ut) = explicit_underlying {
        ut
    } else if min_val >= i128::from(i32::MIN) && max_val <= i128::from(i32::MAX) {
        C11Type::Int
    } else if min_val >= 0 && max_val <= i128::from(u32::MAX) {
        C11Type::UInt
    } else if min_val >= i128::from(i64::MIN) && max_val <= i128::from(i64::MAX) {
        C11Type::Long
    } else {
        C11Type::ULong
    };
    for (vname, _) in &variants {
        if let Some(entry) = env.enum_consts.get_mut(vname) {
            entry.0 = underlying.clone();
        }
    }
    let underlying_ir = env.intern_ir(&underlying);
    let def_digest = digest_bytes(format!("c11.enum:{tag_name}:{variants:?}").as_bytes());
    let ir_id = env.table.intern(TypeKind::Enum {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.clone(),
            def_digest,
        },
        underlying: underlying_ir,
        variants: variants.clone(),
    });
    let id = env.enums.len();
    env.enums.push(C11EnumDef {
        name: tag_name.clone(),
        underlying,
        variants,
        ir_id,
    });
    env.enum_by_name.insert(tag_name, id);
    Ok(C11Type::Enum(id))
}

fn expect_slice_sym(
    tokens: &[Token],
    index: &mut usize,
    sym: &str,
    file: &str,
    source_len: usize,
) -> C11Result<Range<usize>> {
    if let Some(Token {
        kind: TokenKind::Symbol(s),
        span,
    }) = tokens.get(*index)
    {
        if s == sym {
            *index += 1;
            return Ok(span.clone());
        }
    }
    let span = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len);
    Err(c11_error(
        file,
        span,
        "E-C11-SYNTAX",
        "parse",
        format!("expected symbol {sym}"),
    ))
}

fn align_up(offset: u64, align: u64) -> u64 {
    if align <= 1 {
        return offset;
    }
    let rem = offset % align;
    if rem == 0 {
        offset
    } else {
        offset + (align - rem)
    }
}

pub(crate) fn parse_c11_int_literal(
    text: &str,
    file: &str,
    span: Range<usize>,
) -> C11Result<(C11Type, u64)> {
    let cleaned_owned: String;
    let text = if text.contains('\'') {
        cleaned_owned = text.replace('\'', "");
        cleaned_owned.as_str()
    } else {
        text
    };
    // Check C23 _BitInt suffixes: wb / WB / uwb / UWB / wbu / WBU
    let lower_suffix = text.to_ascii_lowercase();
    let (is_bitint, bitint_unsigned, body_without_suffix) =
        if lower_suffix.ends_with("uwb") || lower_suffix.ends_with("wbu") {
            (true, true, &text[..text.len() - 3])
        } else if lower_suffix.ends_with("wb") {
            (true, false, &text[..text.len() - 2])
        } else {
            (false, false, text)
        };
    if is_bitint {
        let (radix, digits) = if let Some(h) = body_without_suffix
            .strip_prefix("0x")
            .or_else(|| body_without_suffix.strip_prefix("0X"))
        {
            (16, h)
        } else if let Some(b) = body_without_suffix
            .strip_prefix("0b")
            .or_else(|| body_without_suffix.strip_prefix("0B"))
        {
            (2, b)
        } else if body_without_suffix.len() > 1 && body_without_suffix.starts_with('0') {
            (8, &body_without_suffix[1..])
        } else {
            (10, body_without_suffix)
        };
        let big = BigInt::from_radix(digits, radix).ok_or_else(|| {
            c11_error(
                file,
                span.clone(),
                "E-C11-SYNTAX",
                "parse",
                format!("invalid integer literal {text:?}"),
            )
        })?;
        let Some(bits) = big.to_bits_checked(64, !bitint_unsigned) else {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-CONST-OVERFLOW",
                "type_check",
                format!("_BitInt literal {text} exceeds 64-bit BITINT_MAXWIDTH"),
            ));
        };
        let needed_mag_bits = if bits == 0 {
            1u8
        } else {
            (64 - bits.leading_zeros()) as u8
        };
        let width = if bitint_unsigned {
            needed_mag_bits.clamp(1, 64)
        } else {
            (needed_mag_bits + 1).clamp(2, 64)
        };
        return Ok((
            C11Type::BitInt {
                bits: width,
                signed: !bitint_unsigned,
            },
            bits,
        ));
    }

    let mut end = text.len();
    let mut unsigned = false;
    let mut long_count = 0_u8;
    let bytes = text.as_bytes();
    while end > 0 {
        match bytes[end - 1] {
            b'u' | b'U' if !unsigned => {
                unsigned = true;
                end -= 1;
            }
            b'l' | b'L' if long_count < 2 => {
                long_count += 1;
                end -= 1;
            }
            _ => break,
        }
    }
    let body = &text[..end];
    let (radix, digits, is_decimal) =
        if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
            (16, h, false)
        } else if let Some(b) = body.strip_prefix("0b").or_else(|| body.strip_prefix("0B")) {
            (2, b, false)
        } else if body.len() > 1 && body.starts_with('0') {
            (8, &body[1..], false)
        } else {
            (10, body, true)
        };
    let big = BigInt::from_radix(digits, radix).ok_or_else(|| {
        c11_error(
            file,
            span.clone(),
            "E-C11-SYNTAX",
            "parse",
            format!("invalid integer literal {text:?}"),
        )
    })?;

    let candidates: &[C11Type] = match (unsigned, long_count, is_decimal) {
        (false, 0, true) => &[C11Type::Int, C11Type::Long, C11Type::LongLong],
        (false, 0, false) => &[
            C11Type::Int,
            C11Type::UInt,
            C11Type::Long,
            C11Type::ULong,
            C11Type::LongLong,
            C11Type::ULongLong,
        ],
        (true, 0, _) => &[C11Type::UInt, C11Type::ULong, C11Type::ULongLong],
        (false, 1, true) => &[C11Type::Long, C11Type::LongLong],
        (false, 1, false) => &[
            C11Type::Long,
            C11Type::ULong,
            C11Type::LongLong,
            C11Type::ULongLong,
        ],
        (true, 1, _) => &[C11Type::ULong, C11Type::ULongLong],
        (false, 2, true) => &[C11Type::LongLong],
        (false, 2, false) => &[C11Type::LongLong, C11Type::ULongLong],
        (true, 2, _) => &[C11Type::ULongLong],
        _ => unreachable!(),
    };
    let empty_env = C11TypeEnv::new();
    for ty in candidates {
        let (width, signed) = ty.int_info(&empty_env).expect("int type");
        if let Some(bits) = big.to_bits_checked(width.bits(), signed) {
            return Ok((ty.clone(), bits));
        }
    }
    Err(c11_error(
        file,
        span,
        "E-TYPE-CONST-OVERFLOW",
        "type_check",
        format!("integer literal {text} does not fit in any C11 integer type"),
    ))
}

pub(crate) fn parse_c11_float_literal(
    text: &str,
    file: &str,
    span: Range<usize>,
) -> C11Result<(C11Type, u64, bool)> {
    let cleaned_owned: String;
    let mut s = if text.contains('\'') {
        cleaned_owned = text.replace('\'', "");
        cleaned_owned.as_str()
    } else {
        text
    };
    let mut is_imag = false;
    let mut is_float = false;
    let mut is_long_double = false;
    loop {
        if let Some(r) = s.strip_suffix(['i', 'I']) {
            if !is_imag {
                is_imag = true;
                s = r;
                continue;
            }
        }
        if let Some(r) = s.strip_suffix(['f', 'F']) {
            if !is_float && !is_long_double {
                is_float = true;
                s = r;
                continue;
            }
        }
        if let Some(r) = s.strip_suffix(['l', 'L']) {
            if !is_float && !is_long_double {
                is_long_double = true;
                s = r;
                continue;
            }
        }
        break;
    }

    let exact = if s.starts_with("0x") || s.starts_with("0X") {
        ExactFloat::parse_hex(s)
    } else {
        ExactFloat::parse_decimal(s)
    }
    .map_err(|_| {
        c11_error(
            file,
            span.clone(),
            "E-C11-SYNTAX",
            "parse",
            format!("invalid floating-point literal {text:?}"),
        )
    })?;

    if is_float {
        let bits = exact.to_f32_bits().map_err(|_| {
            c11_error(
                file,
                span,
                "E-TYPE-CONST-OVERFLOW",
                "type_check",
                format!("float literal {text} overflows binary32"),
            )
        })?;
        let ty = if is_imag {
            C11Type::FloatComplex
        } else {
            C11Type::Float
        };
        Ok((ty, u64::from(bits), is_imag))
    } else {
        let bits = exact.to_f64_bits().map_err(|_| {
            c11_error(
                file,
                span,
                "E-TYPE-CONST-OVERFLOW",
                "type_check",
                format!("double literal {text} overflows binary64"),
            )
        })?;
        let ty = match (is_long_double, is_imag) {
            (false, false) => C11Type::Double,
            (false, true) => C11Type::DoubleComplex,
            (true, false) => C11Type::LongDouble,
            (true, true) => C11Type::LongDoubleComplex,
        };
        Ok((ty, bits, is_imag))
    }
}

fn cached_tokens(
    source: &str,
    file: &CapturedFile,
    cache: &mut dyn LexCache,
) -> C11Result<Vec<Token>> {
    if let Some(tokens) = cache
        .load(file)
        .and_then(|spans| restore_tokens(source, spans))
    {
        return Ok(tokens);
    }
    let tokens = tokenize(source, &file.logical_path)?;
    cache.store(
        file,
        tokens.iter().map(|t| (t.span.start, t.span.end)).collect(),
    );
    Ok(tokens)
}

fn restore_tokens(source: &str, spans: TokenSpans) -> Option<Vec<Token>> {
    let mut out = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        let text = source.get(start..end)?;
        let first = *text.as_bytes().first()?;
        let kind = if first == b'\'' {
            TokenKind::CharLit(decode_char_literal(text)?)
        } else if first.is_ascii_digit() || (first == b'.' && text.len() > 1) {
            if is_float_text(text) {
                TokenKind::FloatLit(text.to_owned())
            } else {
                TokenKind::IntLit(text.to_owned())
            }
        } else if first.is_ascii_alphabetic() || first == b'_' {
            if is_keyword(text) {
                TokenKind::Keyword(text.to_owned())
            } else {
                TokenKind::Ident(text.to_owned())
            }
        } else {
            TokenKind::Symbol(text.to_owned())
        };
        out.push(Token {
            kind,
            span: start..end,
        });
    }
    Some(out)
}

fn is_float_text(text: &str) -> bool {
    if text.starts_with("0x") || text.starts_with("0X") {
        text.contains('.') || text.contains(['p', 'P'])
    } else {
        text.contains('.') || text.contains(['e', 'E']) || text.ends_with(['f', 'F', 'i', 'I'])
    }
}

fn decode_char_literal(text: &str) -> Option<i32> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    if let Some(rest) = inner.strip_prefix('\\') {
        let val = match rest {
            "n" => b'\n' as i32,
            "r" => b'\r' as i32,
            "t" => b'\t' as i32,
            "a" => 0x07,
            "b" => 0x08,
            "f" => 0x0c,
            "v" => 0x0b,
            "0" => 0,
            "\\" => b'\\' as i32,
            "'" => b'\'' as i32,
            "\"" => b'"' as i32,
            "?" => b'?' as i32,
            _ if rest.starts_with('x') => i32::from_str_radix(&rest[1..], 16).ok()?,
            _ if rest.bytes().all(|b| matches!(b, b'0'..=b'7')) && !rest.is_empty() => {
                i32::from_str_radix(rest, 8).ok()?
            }
            _ => return None,
        };
        Some(val)
    } else {
        let mut chars = inner.chars();
        let ch = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        Some(ch as i32)
    }
}

fn count_brace_init_items(tokens: &[Token]) -> usize {
    if let [
        Token {
            kind: TokenKind::StringLit(bytes),
            ..
        },
    ] = tokens
    {
        return bytes.len() + 1;
    }
    if let [
        Token {
            kind: TokenKind::Symbol(l),
            ..
        },
        Token {
            kind: TokenKind::StringLit(bytes),
            ..
        },
        Token {
            kind: TokenKind::Symbol(r),
            ..
        },
    ] = tokens
    {
        if l == "{" && r == "}" {
            return bytes.len() + 1;
        }
    }
    if !matches!(tokens.first(), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        return 1;
    }
    let mut depth = 0usize;
    let mut items = 0usize;
    let mut saw_token = false;
    for tok in tokens {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "{" => {
                depth += 1;
                if depth > 1 {
                    saw_token = true;
                }
            }
            TokenKind::Symbol(s) if s == "}" => {
                if depth == 1 && saw_token {
                    items += 1;
                    saw_token = false;
                }
                depth = depth.saturating_sub(1);
            }
            TokenKind::Symbol(s) if s == "," && depth == 1 => {
                if saw_token {
                    items += 1;
                    saw_token = false;
                }
            }
            _ => {
                if depth >= 1 {
                    saw_token = true;
                }
            }
        }
    }
    items
}

fn tokenize(source: &str, file: &str) -> C11Result<Vec<Token>> {
    let mut bag = DiagnosticBag::new(DiagnosticLimits::default());
    let mut steps = bag.limits().max_recovery_steps;
    let tokens = tokenize_bag(source, file, &mut bag, &mut steps);
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(tokens)
}

fn is_keyword(word: &str) -> bool {
    is_keyword_for_mode(word, CStandardMode::C11)
}

fn is_keyword_for_mode(word: &str, mode: CStandardMode) -> bool {
    let base = matches!(
        word,
        "auto"
            | "break"
            | "case"
            | "char"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "struct"
            | "switch"
            | "typedef"
            | "union"
            | "unsigned"
            | "void"
            | "volatile"
            | "while"
            | "_Alignas"
            | "_Alignof"
            | "_Atomic"
            | "_Bool"
            | "_Complex"
            | "_Generic"
            | "_Imaginary"
            | "_Noreturn"
            | "_Static_assert"
            | "_Thread_local"
            | "__real__"
            | "__imag__"
    );
    if base {
        return true;
    }
    mode.is_c23()
        && matches!(
            word,
            "bool"
                | "true"
                | "false"
                | "nullptr"
                | "alignas"
                | "alignof"
                | "static_assert"
                | "constexpr"
                | "typeof"
                | "typeof_unqual"
                | "_BitInt"
                | "thread_local"
        )
}

fn tokenize_bag(
    source: &str,
    file: &str,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<Token> {
    tokenize_bag_with_mode(source, file, CStandardMode::C11, bag, recovery_steps)
}

fn tokenize_bag_with_mode(
    source: &str,
    file: &str,
    mode: CStandardMode,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<Token> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let rest = &source[i..];
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let Some(end) = comment.find("*/") else {
                bag.push_boxed(c11_error(
                    file,
                    i..source.len(),
                    "E-C11-SYNTAX",
                    "parse",
                    "unterminated block comment",
                ));
                break;
            };
            i += end + 4;
            continue;
        }
        if b == b'#' {
            bag.push_boxed(crate::unsupported_feature(
                file,
                i..i + 1,
                "c11.preprocessor",
                "preprocessor directives are excluded from explicit-manifest c11/0.2",
                "list all source files explicitly in project.json",
            ));
            i += rest.find('\n').unwrap_or(rest.len());
            if *recovery_steps == 0 {
                break;
            }
            *recovery_steps -= 1;
            continue;
        }
        if b == b'\'' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let text = &source[start..i];
            match decode_char_literal(text) {
                Some(val) => tokens.push(Token {
                    kind: TokenKind::CharLit(val),
                    span: start..i,
                }),
                None => {
                    bag.push_boxed(c11_error(
                        file,
                        start..i,
                        "E-C11-SYNTAX",
                        "parse",
                        "invalid character literal",
                    ));
                    if *recovery_steps == 0 {
                        break;
                    }
                    *recovery_steps -= 1;
                }
            }
            continue;
        }
        if b == b'"' {
            let start = i;
            i += 1;
            let mut decoded = Vec::new();
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    break;
                }
                if bytes[i] == b'\\' {
                    i += 1;
                    if i >= bytes.len() {
                        break;
                    }
                    let esc = match bytes[i] {
                        b'n' => {
                            i += 1;
                            b'\n'
                        }
                        b'r' => {
                            i += 1;
                            b'\r'
                        }
                        b't' => {
                            i += 1;
                            b'\t'
                        }
                        b'\\' => {
                            i += 1;
                            b'\\'
                        }
                        b'"' => {
                            i += 1;
                            b'"'
                        }
                        b'\'' => {
                            i += 1;
                            b'\''
                        }
                        other => {
                            i += 1;
                            other
                        }
                    };
                    decoded.push(esc);
                    continue;
                }
                decoded.push(bytes[i]);
                i += 1;
            }
            if !closed {
                bag.push_boxed(c11_error(
                    file,
                    start..i,
                    "E-C11-SYNTAX",
                    "parse",
                    "unterminated string literal",
                ));
                if *recovery_steps == 0 {
                    break;
                }
                *recovery_steps -= 1;
                continue;
            }
            tokens.push(Token {
                kind: TokenKind::StringLit(decoded),
                span: start..i,
            });
            continue;
        }
        // C23 u8'x' / u8"..." UTF-8 literal prefix
        if rest.starts_with("u8'") || rest.starts_with("u8\"") {
            i += 2;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &source[start..i];
            let kind = if is_keyword_for_mode(word, mode) {
                TokenKind::Keyword(word.to_owned())
            } else {
                TokenKind::Ident(word.to_owned())
            };
            tokens.push(Token {
                kind,
                span: start..i,
            });
            continue;
        }
        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            let is_hex = rest.starts_with("0x") || rest.starts_with("0X");
            let is_bin = rest.starts_with("0b") || rest.starts_with("0B");
            if is_hex || is_bin {
                i += 2;
            }
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\'' && bytes.get(i + 1).is_some_and(|n| n.is_ascii_alphanumeric()) {
                    i += 1;
                    continue;
                }
                if c.is_ascii_alphanumeric() || c == b'.' {
                    if matches!(c, b'e' | b'E')
                        && !is_hex
                        && !is_bin
                        && bytes.get(i + 1).is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        i += 2;
                        continue;
                    }
                    if matches!(c, b'p' | b'P')
                        && is_hex
                        && bytes.get(i + 1).is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        i += 2;
                        continue;
                    }
                    i += 1;
                } else {
                    break;
                }
            }
            let text = &source[start..i];
            let kind = if is_float_text(text) {
                TokenKind::FloatLit(text.to_owned())
            } else {
                TokenKind::IntLit(text.to_owned())
            };
            tokens.push(Token {
                kind,
                span: start..i,
            });
            continue;
        }
        if let Some(op) = [
            "...", "<<=", ">>=", "&&", "||", "==", "!=", "<=", ">=", "<<", ">>", "++", "--", "+=",
            "-=", "*=", "/=", "%=", "&=", "^=", "|=", "->",
        ]
        .into_iter()
        .find(|op| rest.starts_with(op))
        {
            tokens.push(Token {
                kind: TokenKind::Symbol(op.to_owned()),
                span: i..i + op.len(),
            });
            i += op.len();
            continue;
        }
        if "(){}[];,+-*/%=!<>&|^~?:.".contains(b as char) {
            tokens.push(Token {
                kind: TokenKind::Symbol(rest[..1].to_owned()),
                span: i..i + 1,
            });
            i += 1;
            continue;
        }
        let ch = rest.chars().next().expect("non-empty rest");
        bag.push_boxed(c11_error(
            file,
            i..i + ch.len_utf8(),
            "E-C11-SYNTAX",
            "parse",
            format!("unexpected character {ch:?}"),
        ));
        i += ch.len_utf8();
        if *recovery_steps == 0 {
            break;
        }
        *recovery_steps -= 1;
    }
    tokens
}

pub(crate) fn c11_error(
    file: &str,
    span: Range<usize>,
    code: &str,
    stage: &str,
    message: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diag =
        Diagnostic::project_config(code, message, "check the C11 source against c11/0.2 rules");
    diag.category = "user_source".to_owned();
    diag.stage = stage.to_owned();
    diag.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }));
    diag
}
