use super::*;

impl C11Type {
    /// Peels `Aligned` wrappers so every semantic predicate sees the base
    /// type (K-31a: `typedef T __attribute__((aligned(N)))` behaves like `T`
    /// everywhere except size/alignment).
    pub(crate) fn strip_aligned(&self) -> &Self {
        match self {
            Self::Aligned(inner, _) => inner.strip_aligned(),
            other => other,
        }
    }

    pub(crate) fn is_integer(&self) -> bool {
        matches!(
            self.strip_aligned(),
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
                | Self::Int128
                | Self::UInt128
                | Self::Enum(_)
                | Self::BitInt { .. }
        )
    }

    pub(crate) fn is_real_float(&self) -> bool {
        matches!(
            self.strip_aligned(),
            Self::Float | Self::Double | Self::LongDouble
        )
    }

    pub(crate) fn is_complex(&self) -> bool {
        matches!(
            self.strip_aligned(),
            Self::FloatComplex | Self::DoubleComplex | Self::LongDoubleComplex
        )
    }

    pub(crate) fn is_arithmetic(&self) -> bool {
        self.is_integer() || self.is_real_float() || self.is_complex()
    }

    pub(crate) fn is_pointer_or_func(&self) -> bool {
        matches!(
            self.strip_aligned(),
            Self::Pointer { .. } | Self::FuncPtr { .. }
        )
    }

    pub(crate) fn is_scalar(&self) -> bool {
        self.is_arithmetic() || self.is_pointer_or_func() || matches!(self, Self::Nullptr)
    }

    pub(crate) fn is_poisoned(&self) -> bool {
        matches!(self.strip_aligned(), Self::Error)
    }

    pub(crate) fn bitint_width(&self) -> Option<(u8, bool)> {
        match self.strip_aligned() {
            Self::BitInt { bits, signed } => Some((*bits, *signed)),
            _ => None,
        }
    }

    pub(crate) fn int_info(&self, env: &C11TypeEnv) -> Option<(IntWidth, bool)> {
        match env.unwrap_enum(self.strip_aligned()) {
            Self::Char | Self::SChar => Some((IntWidth::I8, true)),
            Self::UChar => Some((IntWidth::I8, false)),
            Self::Short => Some((IntWidth::I16, true)),
            Self::UShort => Some((IntWidth::I16, false)),
            Self::Int => Some((IntWidth::I32, true)),
            Self::UInt => Some((IntWidth::I32, false)),
            Self::Long | Self::LongLong => Some((IntWidth::I64, true)),
            Self::ULong | Self::ULongLong => Some((IntWidth::I64, false)),
            // GNU 128-bit ints ride the documented i64/u64 IR carrier
            // (`C11TypeEnv::intern_ir`, same precedent as `_BitInt`); the
            // true width and rank live in `int_rank`/`size_and_align`.
            Self::Int128 => Some((IntWidth::I64, true)),
            Self::UInt128 => Some((IntWidth::I64, false)),
            Self::BitInt { signed, .. } => Some((IntWidth::I64, *signed)),
            _ => None,
        }
    }

    pub(crate) fn float_width(&self) -> Option<FloatWidth> {
        match self.strip_aligned() {
            Self::Float | Self::FloatComplex => Some(FloatWidth::F32),
            Self::Double | Self::LongDouble | Self::DoubleComplex | Self::LongDoubleComplex => {
                Some(FloatWidth::F64)
            }
            _ => None,
        }
    }

    pub(crate) fn complex_real_type(&self) -> Option<C11Type> {
        match self.strip_aligned() {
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
            // GCC: `__int128` ranks above `long long` (GNU C manual).
            Self::Int128 | Self::UInt128 => 7,
            _ => 0,
        }
    }

    fn is_signed_int(&self) -> bool {
        matches!(
            self,
            Self::Char
                | Self::SChar
                | Self::Short
                | Self::Int
                | Self::Long
                | Self::LongLong
                | Self::Int128
        )
    }

    fn unsigned_counterpart(&self) -> Self {
        match self {
            Self::Int => Self::UInt,
            Self::Long => Self::ULong,
            Self::LongLong => Self::ULongLong,
            Self::Int128 => Self::UInt128,
            other => other.clone(),
        }
    }

    pub(crate) fn integer_promotion(&self, env: &C11TypeEnv) -> Self {
        match env.unwrap_enum(self.strip_aligned()) {
            Self::Bool | Self::Char | Self::SChar | Self::UChar | Self::Short | Self::UShort => {
                Self::Int
            }
            other => other.clone(),
        }
    }

    pub(crate) fn usual_arith_conv(a: &Self, b: &Self, env: &C11TypeEnv) -> Self {
        let a = env.unwrap_enum(a.strip_aligned());
        let b = env.unwrap_enum(b.strip_aligned());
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
        // C11 6.3.1.8p2: the signed type wins only when it can represent all
        // values of the unsigned type. A type without a known carrier width
        // (e.g. `_Bool`) cannot prove representability, so the unsigned side
        // wins instead of panicking on a `None` width.
        let (s_width, _) = match signed.int_info(env) {
            Some(info) => info,
            None => return unsigned.clone(),
        };
        let (u_width, _) = match unsigned.int_info(env) {
            Some(info) => info,
            None => return unsigned.clone(),
        };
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
