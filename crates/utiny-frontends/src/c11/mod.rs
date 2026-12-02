use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, RelatedSpan, SourceSpan};
use utiny_core::numerics::{
    BigInt, DATA_MODEL_VERSION, ExactFloat, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION,
};
use utiny_core::project::C11_PROFILE;
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_ir::v2::inst::{FunctionIrV2, ProgramIrV2};
use utiny_ir::v2::types::{
    BitFieldSpec, FloatWidth, IntWidth, MAX_BY_VALUE_AGGREGATE_BYTES, NominalId, Qualifiers,
    StructFieldDef, TypeId, TypeKind, TypeTable, UnionFieldDef,
};

use crate::facts::{AnalysisFacts, EntityKind};
use crate::{BodyCacheV2, CachedBodyV2, LexCache, TokenSpans};

mod body;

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
}

#[derive(Debug, Clone)]
pub(crate) struct C11Field {
    pub(crate) name: String,
    pub(crate) ty: C11Type,
    #[allow(dead_code)]
    pub(crate) byte_offset: u64,
    pub(crate) bitfield: Option<BitFieldSpec>,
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
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
    pub(crate) complete: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct C11UnionDef {
    pub(crate) name: String,
    pub(crate) fields: Vec<(String, C11Type)>,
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
    pub(crate) table: TypeTable,
    pub(crate) structs: Vec<C11StructDef>,
    pub(crate) struct_by_name: BTreeMap<String, usize>,
    pub(crate) unions: Vec<C11UnionDef>,
    pub(crate) union_by_name: BTreeMap<String, usize>,
    pub(crate) enums: Vec<C11EnumDef>,
    pub(crate) enum_by_name: BTreeMap<String, usize>,
    pub(crate) enum_consts: BTreeMap<String, (C11Type, i128)>,
    pub(crate) typedefs: BTreeMap<String, C11Type>,
}

impl C11TypeEnv {
    pub(crate) fn new() -> Self {
        Self {
            table: TypeTable::new_v2(),
            structs: Vec::new(),
            struct_by_name: BTreeMap::new(),
            unions: Vec::new(),
            union_by_name: BTreeMap::new(),
            enums: Vec::new(),
            enum_by_name: BTreeMap::new(),
            enum_consts: BTreeMap::new(),
            typedefs: BTreeMap::new(),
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
            | C11Type::FuncPtr { .. } => (8, 8),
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
        self.is_arithmetic() || self.is_pointer_or_func()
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
    mut facts: Option<&mut AnalysisFacts>,
    mut cache: Option<&mut dyn LexCache>,
    mut body_cache: Option<&mut dyn BodyCacheV2>,
) -> C11Result<Option<ProgramIrV2>> {
    let mut env = C11TypeEnv::new();
    let mut declarations = Vec::new();
    let mut all_signatures: BTreeMap<String, Signature> = BTreeMap::new();
    let mut declaration_spans: BTreeMap<String, SourceSpan> = BTreeMap::new();

    for file in files {
        let source = std::str::from_utf8(&file.bytes).map_err(|_| {
            Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", file.logical_path),
                "save the listed source file as UTF-8 and retry",
            )
        })?;
        let tokens = match cache.as_mut() {
            Some(c) => cached_tokens(source, file, *c)?,
            None => tokenize(source, &file.logical_path)?,
        };
        let mut parser = DeclParser::new(tokens, &file.logical_path, source.len());
        let mut visible: BTreeMap<String, Signature> = BTreeMap::new();
        while !parser.at_end() {
            if parser.consume_sym(";") {
                continue;
            }
            if parser.peek_kw("typedef") {
                parser.parse_typedef(&mut env)?;
                continue;
            }
            if let Some(decl) = parser.parse_top_level(&mut visible, &mut env)? {
                if let Some(prev) = all_signatures.get(&decl.signature.name) {
                    if !signatures_compatible(prev, &decl.signature, &env) {
                        let mut diag = parser.error_at(
                            decl.span.clone(),
                            "E-C11-SIGNATURE",
                            "conflicting C11 function declarations",
                            "type_check",
                        );
                        if let Some(prev_span) = declaration_spans.get(&decl.signature.name) {
                            diag.related.push(RelatedSpan {
                                file: prev_span.file.clone(),
                                start: prev_span.start,
                                end: prev_span.end,
                                label: "previous declaration".to_owned(),
                            });
                        }
                        return Err(diag);
                    }
                }
                if decl.body.is_some()
                    && declarations.iter().any(|item: &FunctionDecl| {
                        item.signature.name == decl.signature.name && item.body.is_some()
                    })
                {
                    return Err(parser.error_at(
                        decl.span.clone(),
                        "E-C11-DUPLICATE-DEFINITION",
                        "function has more than one definition",
                        "type_check",
                    ));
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
                                .map(|r| digest_bytes(&file.bytes[r.clone()])),
                        },
                    );
                }
                declarations.push(decl);
            }
        }
    }

    let mut definitions: Vec<_> = declarations
        .into_iter()
        .filter(|d| d.body.is_some())
        .collect();
    definitions.sort_unstable_by(|a, b| {
        (a.signature.name != "main", a.signature.name.as_str())
            .cmp(&(b.signature.name != "main", b.signature.name.as_str()))
    });
    if require_entry && !definitions.first().is_some_and(FunctionDecl::is_entry) {
        return Err(Diagnostic::project_config(
            "E-C11-ENTRY",
            "executable C11 target requires int main(void)",
            "define int main(void) before building an executable",
        ));
    }

    let mut function_indices = BTreeMap::new();
    for (idx, def) in definitions.iter().enumerate() {
        function_indices.insert(def.signature.name.clone(), idx);
    }
    let symbols = body::Symbols {
        indices: &function_indices,
        signatures: &all_signatures,
        spans: &declaration_spans,
    };
    if let Some(cache) = body_cache.as_deref_mut() {
        cache.prepare(&declaration_environment(&symbols, &definitions, &env));
    }

    let mut functions = Vec::new();
    for def in &definitions {
        let lowered = match body_cache.as_deref_mut() {
            Some(cache) => lower_cached(
                def,
                &symbols,
                &mut env,
                require_entry,
                facts.as_deref_mut(),
                cache,
            )?,
            None => body::lower(def, &symbols, &mut env, require_entry, facts.as_deref_mut())?,
        };
        if let Some(func) = lowered {
            functions.push(func);
        }
    }

    if !require_entry {
        return Ok(None);
    }
    let type_table_digest = env.table.digest();
    let aggregate_layout_digest = env.table.aggregate_layout_digest();
    Ok(Some(ProgramIrV2 {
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
    }))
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
    if a == b {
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

fn lower_cached(
    def: &FunctionDecl,
    symbols: &body::Symbols<'_>,
    env: &mut C11TypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: &mut dyn BodyCacheV2,
) -> C11Result<Option<FunctionIrV2>> {
    let collect_facts = facts.is_some();
    if let Some(cached) = cache.load_body(&def.file, &def.signature.name, emit_ir, collect_facts) {
        let valid_for_table = cached.ir.as_ref().is_none_or(|ir| {
            let limit = env.table.len() as u32;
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
            if let Some(facts) = facts {
                facts.entities.extend(cached.facts.entities);
                facts.references.extend(cached.facts.references);
            }
            return Ok(cached.ir);
        }
    }
    let mut body_facts = AnalysisFacts::default();
    let result = body::lower(
        def,
        symbols,
        env,
        emit_ir,
        collect_facts.then_some(&mut body_facts),
    );
    if let Ok(ir) = &result {
        cache.store_body(
            &def.file,
            &def.signature.name,
            emit_ir,
            collect_facts,
            CachedBodyV2 {
                ir: ir.clone(),
                facts: body_facts.clone(),
            },
        );
    }
    if let Some(facts) = facts {
        facts.entities.extend(body_facts.entities);
        facts.references.extend(body_facts.references);
    }
    result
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
}

#[derive(Debug, Clone)]
pub(crate) struct Parameter {
    pub(crate) name: String,
    pub(crate) ty: C11Type,
    pub(crate) quals: Qualifiers,
    pub(crate) span: Range<usize>,
}

pub(crate) struct FunctionDecl {
    pub(crate) signature: Signature,
    pub(crate) params: Vec<Parameter>,
    pub(crate) body: Option<Vec<Token>>,
    pub(crate) body_span: Option<Range<usize>>,
    pub(crate) span: Range<usize>,
    pub(crate) file: String,
    pub(crate) visible: BTreeMap<String, Signature>,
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
    Symbol(String),
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) span: Range<usize>,
}

struct DeclParser {
    tokens: Vec<Token>,
    index: usize,
    file: String,
    source_len: usize,
}

impl DeclParser {
    fn new(tokens: Vec<Token>, file: &str, source_len: usize) -> Self {
        Self {
            tokens,
            index: 0,
            file: file.to_owned(),
            source_len,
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
        let (base_ret, base_quals) = parse_type_specifier_with_quals(
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        if self.consume_sym(";") {
            return Ok(None);
        }
        let (return_type, _ptr_quals) = parse_pointer_stars(
            base_ret,
            base_quals,
            &self.tokens,
            &mut self.index,
            &self.file,
            env,
        )?;
        let (name, name_span) = self.expect_ident()?;
        self.expect_sym("(")?;
        let mut params = Vec::new();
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
                let (pbase, pquals) = parse_type_specifier_with_quals(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?;
                let (pname, pty, final_quals, pspan) = parse_declarator(
                    pbase,
                    pquals,
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?;
                if pty == C11Type::Void {
                    return Err(self.error_at(
                        pspan,
                        "E-TYPE-INCOMPLETE",
                        "parameter cannot have incomplete type void",
                        "type_check",
                    ));
                }
                crate::local_slot_limit(&self.file, pspan.clone(), params.len())?;
                if let Some(prev) = params.iter().find(|p: &&Parameter| p.name == pname) {
                    let mut err = self.error_at(
                        pspan,
                        "E-C11-DUPLICATE-PARAMETER",
                        "parameter name is declared more than once",
                        "type_check",
                    );
                    err.related.push(RelatedSpan {
                        file: self.file.clone(),
                        start: prev.span.start,
                        end: prev.span.end,
                        label: "previous parameter".to_owned(),
                    });
                    return Err(err);
                }
                params.push(Parameter {
                    name: pname,
                    ty: pty,
                    quals: final_quals,
                    span: pspan,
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
        };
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
                | "char"
                | "short"
                | "int"
                | "long"
                | "signed"
                | "unsigned"
                | "float"
                | "double"
                | "_Complex"
                | "const"
                | "volatile"
                | "restrict"
                | "_Atomic"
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
    let (ty_after_stars, final_quals) =
        parse_pointer_stars(base_ty, base_quals, tokens, index, file, env)?;

    // Check function pointer declarator: `(*name)(param_types)`
    if matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token { kind: TokenKind::Symbol(a), .. }),
            Some(Token { kind: TokenKind::Symbol(b), .. })
        ) if a == "(" && b == "*"
    ) {
        *index += 2; // consume `(` `*`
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
        let fptr = C11Type::FuncPtr {
            params,
            return_type: Box::new(ty_after_stars),
        };
        env.intern_ir(&fptr);
        return Ok((name, fptr, final_quals, span));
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
                "expected declarator identifier",
            ));
        }
    };
    let final_ty = parse_array_suffixes(ty_after_stars, tokens, index, file, source_len, env)?;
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

fn parse_const_i128(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &C11TypeEnv,
) -> C11Result<i128> {
    let neg = if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "-")
    {
        *index += 1;
        true
    } else {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "+")
        {
            *index += 1;
        }
        false
    };
    let tok = tokens.get(*index).ok_or_else(|| {
        c11_error(
            file,
            source_len..source_len,
            "E-C11-SYNTAX",
            "parse",
            "expected integer constant expression",
        )
    })?;
    let val = match &tok.kind {
        TokenKind::IntLit(text) => {
            let (ty, bits) = parse_c11_int_literal(text, file, tok.span.clone())?;
            *index += 1;
            let (w, signed) = ty.int_info(env).unwrap();
            if signed {
                i128::from(utiny_core::numerics::sign_extend(bits, w.bits()))
            } else {
                i128::from(bits)
            }
        }
        TokenKind::CharLit(c) => {
            *index += 1;
            i128::from(*c)
        }
        TokenKind::Ident(name) => {
            let Some((_, v)) = env.enum_consts.get(name) else {
                return Err(c11_error(
                    file,
                    tok.span.clone(),
                    "E-TYPE-ARRAY-LENGTH",
                    "type_check",
                    format!("expected integer constant, found {name}"),
                ));
            };
            *index += 1;
            *v
        }
        _ => {
            return Err(c11_error(
                file,
                tok.span.clone(),
                "E-TYPE-ARRAY-LENGTH",
                "type_check",
                "expected integer constant expression",
            ));
        }
    };
    Ok(if neg { -val } else { val })
}

fn parse_const_u64(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &C11TypeEnv,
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

pub(crate) fn parse_type_specifier_with_quals(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, Qualifiers)> {
    let mut quals = Qualifiers::default();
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

    if let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(*index)
    {
        if k == "struct" {
            let t = parse_struct_specifier(tokens, index, file, source_len, env)?;
            return Ok((t, quals));
        }
        if k == "union" {
            let t = parse_union_specifier(tokens, index, file, source_len, env)?;
            return Ok((t, quals));
        }
        if k == "enum" {
            let t = parse_enum_specifier(tokens, index, file, source_len, env)?;
            return Ok((t, quals));
        }
    }

    if let Some(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = tokens.get(*index)
    {
        if let Some(resolved) = env.typedefs.get(name).cloned() {
            *index += 1;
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
    let mut any = false;

    while let Some(Token {
        kind: TokenKind::Keyword(k),
        span,
    }) = tokens.get(*index)
    {
        match k.as_str() {
            "const" => quals.is_const = true,
            "volatile" => quals.is_volatile = true,
            "restrict" => quals.is_restrict = true,
            "_Atomic" => quals.is_atomic = true,
            "void" => saw_void = true,
            "_Bool" => saw_bool = true,
            "char" => saw_char = true,
            "short" => saw_short = true,
            "int" => saw_int = true,
            "long" => {
                long_count += 1;
                if long_count > 2 {
                    return Err(c11_error(
                        file,
                        span.clone(),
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
            _ => break,
        }
        any = true;
        *index += 1;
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
        let Some(&id) = env.struct_by_name.get(&tag_name) else {
            return Err(c11_error(
                file,
                tag_span,
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                format!("incomplete or recursive struct {tag_name}"),
            ));
        };
        return Ok(C11Type::Struct(id));
    }
    *index += 1;

    struct ParsedField {
        name: Option<String>,
        ty: C11Type,
        bf_width: Option<u32>,
        span: Range<usize>,
        is_flex: bool,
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
        if saw_flex {
            return Err(c11_error(
                file,
                tokens[*index].span.clone(),
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "flexible array member must be the last member of a struct",
            ));
        }
        let (fbase, fquals) =
            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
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
            });
            continue;
        }
        let (fbase_ptr, _) = parse_pointer_stars(fbase, fquals, tokens, index, file, env)?;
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

    for ParsedField {
        name: opt_name,
        ty: fty,
        bf_width: opt_bf_width,
        span: fspan,
        is_flex,
    } in parsed_fields
    {
        if is_flex {
            active_bf = None;
            if let Some((_, fa)) = env.size_and_align(&fty) {
                max_align = max_align.max(fa);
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
                });
            }
            continue;
        }
        active_bf = None;
        let (fsize, falign) = env.size_and_align(&fty).ok_or_else(|| {
            c11_error(
                file,
                fspan.clone(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "struct member has incomplete type",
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
    let mut ir_fields = Vec::new();
    let mut seen = BTreeSet::new();
    let mut max_size = 0_u64;
    let mut max_align = 1_u64;
    while !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}")
    {
        let (fbase, fquals) =
            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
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

    let underlying = if min_val >= i128::from(i32::MIN) && max_val <= i128::from(i32::MAX) {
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
    let mut s = text;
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
            "0" => 0,
            "\\" => b'\\' as i32,
            "'" => b'\'' as i32,
            "\"" => b'"' as i32,
            _ if rest.starts_with('x') => i32::from_str_radix(&rest[1..], 16).ok()?,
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

fn tokenize(source: &str, file: &str) -> C11Result<Vec<Token>> {
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let rest = &source[i..];
        if let Some(comment) = rest.strip_prefix("//") {
            i += 2 + comment.find('\n').unwrap_or(comment.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let end = comment.find("*/").ok_or_else(|| {
                c11_error(
                    file,
                    i..source.len(),
                    "E-C11-SYNTAX",
                    "parse",
                    "unterminated block comment",
                )
            })?;
            i += 4 + end;
            continue;
        }
        if b == b'#' {
            return Err(crate::unsupported_feature(
                file,
                i..i + 1,
                "c11.preprocessor",
                "preprocessor directives are excluded from explicit-manifest c11/0.2",
                "list all source files explicitly in project.json",
            ));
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
            let val = decode_char_literal(text).ok_or_else(|| {
                c11_error(
                    file,
                    start..i,
                    "E-C11-SYNTAX",
                    "parse",
                    "invalid character literal",
                )
            })?;
            tokens.push(Token {
                kind: TokenKind::CharLit(val),
                span: start..i,
            });
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &source[start..i];
            let kind = if is_keyword(word) {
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
            if is_hex {
                i += 2;
            }
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_alphanumeric() || c == b'.' {
                    if matches!(c, b'e' | b'E')
                        && !is_hex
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
            "<<=", ">>=", "&&", "||", "==", "!=", "<=", ">=", "<<", ">>", "++", "--", "+=", "-=",
            "*=", "/=", "%=", "&=", "^=", "|=", "->",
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
        return Err(c11_error(
            file,
            i..i + ch.len_utf8(),
            "E-C11-SYNTAX",
            "parse",
            format!("unexpected character {ch:?}"),
        ));
    }
    Ok(tokens)
}

fn is_keyword(word: &str) -> bool {
    matches!(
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
    )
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
