use super::*;

pub const MAX_INCLUDE_DEPTH: usize = 64;

pub const MAX_MACRO_DEPTH: usize = 64;

/// Max source lines one function-like invocation may span (skbuff.h ~118).
pub const MAX_MULTI_LINE_INVOCATION_LINES: usize = 256;

pub const MAX_PREPROC_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// Cumulative expansion-work budget charged by `Preprocessor::charge_work`
/// (expanded bytes, prescans, bodies, splice/join rewrites). Bombs never
/// complete a line, so the final-output check cannot stop them; healthy
/// kernel-scale units measure in the tens of MiB.
pub const MAX_EXPANSION_WORK_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct MacroDef {
    pub(crate) origin: MacroOrigin,
    pub(crate) params: Option<Vec<String>>,
    pub(crate) variadic: bool,
    pub(crate) body: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CondFrame {
    pub(crate) parent_active: bool,
    pub(crate) this_active: bool,
    pub(crate) any_taken: bool,
    pub(crate) saw_else: bool,
}

pub(crate) struct Preprocessor<'a> {
    pub(crate) headers: &'a BTreeMap<String, String>,
    pub(crate) include_dirs: &'a [String],
    pub(crate) macros: BTreeMap<String, MacroDef>,
    pub(crate) pragma_once: BTreeSet<String>,
    pub(crate) included_headers: BTreeSet<String>,
    pub(crate) include_edges: BTreeSet<(String, String)>,
    pub(crate) expansion_sites: Vec<ExpansionSite>,
    pub(crate) line_origins: Vec<LineOrigin>,
    pub(crate) direct_user_includes: Vec<DirectUserInclude>,
    /// GNU `__COUNTER__` builtin: monotonically increasing per unit.
    pub(crate) counter: u32,
    pub(crate) output: String,
    pub(crate) expansion_work: usize,
    /// asm-cpp (`-x assembler-with-cpp`): unrecognized `#` lines are copied
    /// to the output verbatim instead of erroring.
    pub(crate) asm_hash_passthrough: bool,
    /// `c11-native/0.5` compiles hosted programs (Linux build host tools,
    /// TinyCore userland), so configured include dirs may provide headers whose
    /// names are host-excluded for the deterministic VM profiles.
    pub(crate) host_headers_allowed: bool,
}

/// C language standard edition mode (`SPEC-STD-001`, `ADR-016`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CStandardMode {
    #[default]
    C11,
    C23,
    /// GNU C11 dialect with inline assembly (`c11-native/0.5`).
    C11Native,
    /// Preprocess-only assembly (`asm-cpp/0.1`): unrecognized `#` lines are
    /// assembler input and pass through to the output verbatim.
    AsmCpp,
}

impl CStandardMode {
    pub fn is_c23(self) -> bool {
        matches!(self, Self::C23)
    }
}

/// A command-line/derived macro definition anchored to `file` with an empty span.
fn macro_def(file: &str, name: &str, val: &str) -> MacroDef {
    MacroDef {
        origin: MacroOrigin {
            name: name.to_owned(),
            file: file.to_owned(),
            span: 0..0,
        },
        params: None,
        variadic: false,
        body: val.to_owned(),
    }
}

pub fn preprocess_unit(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
) -> DiagnosticResult<PreprocessedUnit> {
    preprocess_unit_with_mode(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        CStandardMode::C11,
    )
}

pub fn preprocess_unit_with_mode(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    mode: CStandardMode,
) -> DiagnosticResult<PreprocessedUnit> {
    preprocess_unit_with_mode_and_forced(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        mode,
        &[],
    )
}

/// Variant of [`preprocess_unit_with_mode`] that force-includes the named
/// headers before the unit's first line (clang/gcc `-include` semantics).
pub fn preprocess_unit_with_mode_and_forced(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    mode: CStandardMode,
    forced_includes: &[String],
) -> DiagnosticResult<PreprocessedUnit> {
    let int128_size = if mode == CStandardMode::C11Native {
        "16"
    } else {
        "0"
    };
    let stdc_ver = match mode {
        CStandardMode::C11 | CStandardMode::C11Native | CStandardMode::AsmCpp => "201112L",
        CStandardMode::C23 => "202311L",
    };
    let mut macros = BTreeMap::new();
    for (name, val) in [
        ("__STDC__", "1"),
        ("__STDC_VERSION__", stdc_ver),
        ("__UTINY_VM64__", "1"),
        // GCC builtin: kernel `#ifdef __SIZEOF_INT128__` blocks enter here.
        ("__SIZEOF_INT128__", int128_size),
    ] {
        macros.insert(name.to_owned(), macro_def(file_path, name, val));
    }
    for (name, val) in defines {
        macros.insert(name.clone(), macro_def(file_path, name, val));
    }

    let mut pp = Preprocessor {
        headers,
        include_dirs,
        macros,
        pragma_once: BTreeSet::new(),
        included_headers: BTreeSet::new(),
        include_edges: BTreeSet::new(),
        expansion_sites: Vec::new(),
        line_origins: Vec::new(),
        direct_user_includes: Vec::new(),
        counter: 0,
        output: String::new(),
        expansion_work: 0,
        asm_hash_passthrough: mode == CStandardMode::AsmCpp,
        host_headers_allowed: mode == CStandardMode::C11Native,
    };
    // Forced includes (`-include` semantics): processed as real files pushed
    // before the unit's first line; origins/spans point at the forced file.
    for fi in forced_includes {
        let resolved = pp.resolve_header("", fi, true);
        let text = resolved.as_ref().and_then(|r| pp.headers.get(r)).cloned();
        let Some((resolved, text)) = resolved.zip(text) else {
            return Err(pp_err(
                file_path,
                0..0,
                "E-PP-INCLUDE-NOT-FOUND",
                format!("forced include not found: {fi}"),
            ));
        };
        pp.process_file(&resolved, &text, 0)?;
    }
    pp.process_file(file_path, source, 0)?;

    let macro_defs = pp.macros.into_iter().map(|(k, v)| (k, v.origin)).collect();
    Ok(PreprocessedUnit {
        expanded: pp.output,
        included_headers: pp.included_headers.into_iter().collect(),
        include_edges: pp.include_edges.into_iter().collect(),
        macro_defs,
        expansion_sites: pp.expansion_sites,
        line_origins: pp.line_origins,
        direct_user_includes: pp.direct_user_includes,
    })
}

/// Multi-error variant of `preprocess_unit` that returns a `DiagnosticBag` for SPI callers.
pub fn preprocess_unit_bag(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    limits: DiagnosticLimits,
) -> (Option<PreprocessedUnit>, DiagnosticBag) {
    preprocess_unit_bag_with_mode(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        CStandardMode::C11,
        limits,
    )
}

pub fn preprocess_unit_bag_with_mode(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    mode: CStandardMode,
    limits: DiagnosticLimits,
) -> (Option<PreprocessedUnit>, DiagnosticBag) {
    preprocess_unit_bag_with_mode_and_forced(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        mode,
        &[],
        limits,
    )
}

/// Variant of [`preprocess_unit_bag_with_mode`] with forced includes
/// (clang/gcc `-include` semantics).
#[allow(clippy::too_many_arguments)]
pub fn preprocess_unit_bag_with_mode_and_forced(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    mode: CStandardMode,
    forced_includes: &[String],
    limits: DiagnosticLimits,
) -> (Option<PreprocessedUnit>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    match preprocess_unit_with_mode_and_forced(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        mode,
        forced_includes,
    ) {
        Ok(unit) => {
            emit_unused_include_warnings(file_path, &unit, &mut bag);
            (Some(unit), bag)
        }
        Err(err) => {
            bag.push_boxed(err);
            (None, bag)
        }
    }
}
