use super::*;

impl GoTypeEnv {
    /// Breadth-first Go selector resolution supporting anonymous embedded struct fields.
    /// Returns the sequence of `(struct_id, field_idx)` hops and the leaf field type.
    pub(crate) fn resolve_selector(
        &self,
        root_sid: usize,
        field_name: &str,
        file: &str,
        span: Range<usize>,
    ) -> Go1Result<(Vec<(usize, usize)>, GoType)> {
        type SelectorPath = Vec<(usize, usize)>;
        let mut queue: VecDeque<(usize, SelectorPath, usize)> = VecDeque::new();
        queue.push_back((root_sid, Vec::new(), 0));
        let mut found_depth: Option<usize> = None;
        let mut matches: Vec<(SelectorPath, GoType)> = Vec::new();

        while let Some((sid, path, depth)) = queue.pop_front() {
            if found_depth.is_some_and(|d| depth > d) {
                break;
            }
            let sdef = &self.structs[sid];
            for (fidx, f) in sdef.fields.iter().enumerate() {
                if f.name == field_name {
                    found_depth = Some(depth);
                    let mut p = path.clone();
                    p.push((sid, fidx));
                    matches.push((p, f.ty.clone()));
                }
            }
            if found_depth.is_none() {
                for (fidx, f) in sdef.fields.iter().enumerate() {
                    if f.embedded {
                        if let GoType::Struct(emb_sid) = *self.underlying(&f.ty) {
                            let mut p = path.clone();
                            p.push((sid, fidx));
                            queue.push_back((emb_sid, p, depth + 1));
                        }
                    }
                }
            }
        }

        match matches.len() {
            0 => Err(go1_error(
                file,
                span,
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!(
                    "type {} has no field {field_name}",
                    self.structs[root_sid].name
                ),
            )),
            1 => Ok(matches.into_iter().next().unwrap()),
            _ => Err(go1_error(
                file,
                span,
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                format!(
                    "ambiguous selector {field_name} on embedded struct {}",
                    self.structs[root_sid].name
                ),
            )),
        }
    }
}

impl GoType {
    pub(crate) fn from_builtin_name(name: &str) -> Option<Self> {
        Some(match name {
            "bool" => Self::Bool,
            "int" => Self::Int,
            "uint" => Self::Uint,
            "uintptr" => Self::Uintptr,
            "int8" => Self::Int8,
            "int16" => Self::Int16,
            "int32" | "rune" => Self::Int32,
            "int64" => Self::Int64,
            "uint8" | "byte" => Self::Uint8,
            "uint16" => Self::Uint16,
            "uint32" => Self::Uint32,
            "uint64" => Self::Uint64,
            "float32" => Self::Float32,
            "float64" => Self::Float64,
            "complex64" => Self::Complex64,
            "complex128" => Self::Complex128,
            "string" => Self::String,
            _ => return None,
        })
    }

    pub(crate) fn int_info(&self) -> Option<(IntWidth, bool)> {
        Some(match self {
            Self::Int8 => (IntWidth::I8, true),
            Self::Uint8 => (IntWidth::I8, false),
            Self::Int16 => (IntWidth::I16, true),
            Self::Uint16 => (IntWidth::I16, false),
            Self::Int32 => (IntWidth::I32, true),
            Self::Uint32 => (IntWidth::I32, false),
            Self::Int | Self::Int64 => (IntWidth::I64, true),
            Self::Uint | Self::Uintptr | Self::Uint64 => (IntWidth::I64, false),
            _ => return None,
        })
    }

    pub(crate) fn is_integer(&self) -> bool {
        self.int_info().is_some()
    }

    pub(crate) fn is_float(&self) -> bool {
        matches!(self, Self::Float32 | Self::Float64)
    }

    pub(crate) fn is_complex(&self) -> bool {
        matches!(self, Self::Complex64 | Self::Complex128)
    }

    pub(crate) fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float() || self.is_complex()
    }

    pub(crate) fn is_poisoned(&self) -> bool {
        matches!(self, Self::Error)
    }

    pub(crate) fn complex_component(&self) -> Option<GoType> {
        match self {
            Self::Complex64 => Some(Self::Float32),
            Self::Complex128 => Some(Self::Float64),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ConstValue {
    Bool(bool),
    Int(BigInt),
    Rune(BigInt),
    Float(ExactFloat),
    Complex(ExactFloat, ExactFloat),
    Str(Vec<u8>),
    Nil,
}

impl ConstValue {
    pub(crate) fn default_go_type(&self) -> GoType {
        match self {
            Self::Bool(_) => GoType::Bool,
            Self::Int(_) => GoType::Int,
            Self::Rune(_) => GoType::Int32,
            Self::Float(_) => GoType::Float64,
            Self::Complex(_, _) => GoType::Complex128,
            Self::Str(_) => GoType::String,
            Self::Nil => GoType::Unit,
        }
    }

    pub(crate) fn rank(&self) -> u8 {
        match self {
            Self::Bool(_) | Self::Str(_) | Self::Nil => 0,
            Self::Int(_) => 1,
            Self::Rune(_) => 2,
            Self::Float(_) => 3,
            Self::Complex(_, _) => 4,
        }
    }

    pub(crate) fn as_exact_float(&self) -> Option<ExactFloat> {
        match self {
            Self::Int(i) | Self::Rune(i) => Some(ExactFloat::from_bigint(i)),
            Self::Float(f) => Some(f.clone()),
            Self::Complex(re, im) if im.is_zero() => Some(re.clone()),
            _ => None,
        }
    }

    pub(crate) fn as_exact_complex(&self) -> Option<(ExactFloat, ExactFloat)> {
        match self {
            Self::Int(i) | Self::Rune(i) => {
                Some((ExactFloat::from_bigint(i), ExactFloat::zero(false)))
            }
            Self::Float(f) => Some((f.clone(), ExactFloat::zero(false))),
            Self::Complex(re, im) => Some((re.clone(), im.clone())),
            _ => None,
        }
    }

    pub(crate) fn as_exact_bigint(&self) -> Option<BigInt> {
        match self {
            Self::Int(i) | Self::Rune(i) => Some(i.clone()),
            Self::Float(f) => f.to_exact_bigint(),
            Self::Complex(re, im) if im.is_zero() => re.to_exact_bigint(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ConstDef {
    pub(crate) ty: Option<GoType>,
    pub(crate) value: ConstValue,
    pub(crate) file: String,
    pub(crate) span: Range<usize>,
}

pub fn compile_project(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
) -> Go1Result<Option<ProgramIrV2>> {
    compile_with_cache(files, target, snapshot_id, require_entry, None, None, None)
}

pub fn analyze_project(files: &[CapturedFile], facts: &mut AnalysisFacts) -> Go1Result<()> {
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
) -> Go1Result<Option<ProgramIrV2>> {
    let (prog, bag) = compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        false,
        GoStandardMode::Go1_22,
        DiagnosticLimits::default(),
        false,
    );
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(prog)
}

pub fn compile_merged_workspace(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
) -> Go1Result<Option<ProgramIrV2>> {
    compile_merged_workspace_with_cache(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        None,
        None,
    )
}
