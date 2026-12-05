use super::*;

pub const PRELUDE_MOD: &[&str] = &["__rust_prelude__"];

/// Input file for the Rust frontend pipeline.
#[derive(Debug, Clone)]
pub struct RustSourceFile {
    pub logical_path: String,
    pub text: String,
}

/// Crate root discovered from the workspace layout.
#[derive(Debug, Clone)]
pub struct CrateRoot {
    pub name: String,
    pub root_file: String,
    /// Source directory prefix that owns module files (e.g. `src` or `member/src`).
    pub src_dir: String,
    pub is_lib: bool,
}

/// Groups workspace files into crate roots using Cargo layout conventions.
pub fn plan_crates(files: &[RustSourceFile], ws_module_ids: &[String]) -> Vec<CrateRoot> {
    let mut by_src_dir: BTreeMap<String, Vec<&RustSourceFile>> = BTreeMap::new();
    for f in files {
        let dir = src_dir_of(&f.logical_path);
        by_src_dir.entry(dir).or_default().push(f);
    }
    let mut crates = Vec::new();
    let mut pkg_names = ws_module_ids.iter();
    for (src_dir, group) in &by_src_dir {
        let crate_name = if by_src_dir.len() == 1 && !ws_module_ids.is_empty() {
            ws_module_ids[0].clone()
        } else {
            pkg_names
                .next()
                .cloned()
                .unwrap_or_else(|| "main".to_owned())
        };
        let has_lib = group.iter().any(|f| f.logical_path.ends_with("/lib.rs"));
        let has_main = group.iter().any(|f| f.logical_path.ends_with("/main.rs"));
        if has_lib {
            crates.push(CrateRoot {
                name: sanitize_crate_name(&crate_name),
                root_file: format!("{src_dir}/lib.rs"),
                src_dir: src_dir.clone(),
                is_lib: true,
            });
        }
        if has_main || !has_lib {
            let root = if has_main {
                format!("{src_dir}/main.rs")
            } else {
                let mut sorted: Vec<&str> = group.iter().map(|f| f.logical_path.as_str()).collect();
                sorted.sort_unstable();
                sorted[0].to_owned()
            };
            let name = if has_lib {
                format!("{}$bin", sanitize_crate_name(&crate_name))
            } else {
                sanitize_crate_name(&crate_name)
            };
            crates.push(CrateRoot {
                name: name.clone(),
                root_file: root,
                src_dir: src_dir.clone(),
                is_lib: false,
            });
        }
    }
    crates
}

pub(super) fn sanitize_crate_name(name: &str) -> String {
    name.chars()
        .map(|c| if c == '-' { '_' } else { c })
        .collect()
}

/// Computes the owning `src` directory for a file path (Cargo convention).
pub(super) fn src_dir_of(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    if let Some(pos) = parts.iter().position(|p| *p == "src") {
        parts[..=pos].join("/")
    } else {
        String::new()
    }
}

/// Maps a non-root file to its module path inside a crate (`src/foo/bar.rs` -> `[foo, bar]`).
/// Returns `None` for `lib.rs`/`main.rs` that are roots of a *different* crate kind, so
/// each source file belongs to exactly one crate.
pub fn file_module_path(krate: &CrateRoot, file: &str) -> Option<Vec<String>> {
    if file == krate.root_file {
        return Some(Vec::new());
    }
    let rel = file.strip_prefix(&krate.src_dir)?.strip_prefix('/')?;
    if rel == "lib.rs" || rel == "main.rs" {
        // A lib/bin root of the *other* crate kind sharing this src dir: not ours.
        return None;
    }
    let mut segs: Vec<String> = rel
        .split('/')
        .map(|s| s.trim_end_matches(".rs").to_owned())
        .collect();
    if segs.last().is_some_and(|s| s == "mod") {
        segs.pop();
    }
    if segs.iter().any(|s| s.is_empty()) {
        return None;
    }
    Some(segs)
}

/// Diagnostic helpers.
pub fn err_span(
    code: &str,
    stage: &str,
    message: impl Into<String>,
    span: &SourceSpan,
    help: impl Into<String>,
) -> Box<Diagnostic> {
    let mut d =
        Diagnostic::user_source_with_span(code, stage, message.into(), span.clone(), help.into());
    d.category = "user_source".to_owned();
    d
}

pub fn unsupported_diag(span: &SourceSpan, feature: &str, reason: &str) -> Box<Diagnostic> {
    let mut d = Diagnostic::user_source_with_span(
        "E-RUST-UNSUPPORTED",
        "type_check",
        format!("unsupported Rust feature ({feature}): {reason}"),
        span.clone(),
        "rewrite using the Safe Rust 2024 deterministic subset (see SPEC-RUST-001 §4)",
    );
    d.category = "unsupported_feature".to_owned();
    d.constraint_id = Some(format!("recognized_unsupported.{feature}"));
    d
}

pub fn warn_span(
    code: &str,
    message: impl Into<String>,
    span: &SourceSpan,
    help: impl Into<String>,
) -> Box<Diagnostic> {
    Diagnostic::warning_with_span(
        code,
        "type_check",
        message.into(),
        span.clone(),
        help.into(),
    )
}

pub(super) fn span_key(span: &SourceSpan) -> (String, usize, usize) {
    (span.file.clone(), span.start, span.end)
}

/// Public span key helper shared with `borrowck`.
pub fn span_key_pub(span: &SourceSpan) -> (String, usize, usize) {
    span_key(span)
}

/// Levenshtein edit distance (bounded, deterministic) for `E-RUST-BIND` typo help.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

// ============================================================================
// Sema driver: crate construction, declarations, use resolution
// ============================================================================

/// Whole-project semantic analyzer.
pub struct Sema<'a> {
    pub bag: &'a mut DiagnosticBag,
    pub limits: DiagnosticLimits,
    pub prog: CheckedCrate,
    pub crates: Vec<CrateRoot>,
    /// `(file) -> module path` and reverse mapping.
    pub file_mod: BTreeMap<String, ModPath>,
    pub mod_file: BTreeMap<ModPath, String>,
    pub asts: BTreeMap<String, CrateFile>,
    /// `use` bindings resolved per module, plus usage flags for `W-RUST-UNUSED-IMPORT`.
    pub use_used: BTreeMap<(ModPath, String), bool>,
    /// Names of prelude functions made available for builtin-method lowering.
    pub prelude_fns: BTreeMap<String, FnId>,
}

/// Resolution result for a value-namespace path.
#[derive(Debug, Clone)]
pub enum ValueRes {
    Fn(FnId, Vec<Ty>),
    VariantCtor(EnumId, usize),
    OptionSome,
    OptionNone,
    ResultOk,
    ResultErr,
    StructCtor(StructId),
    UnitStruct(StructId),
    Const(usize),
    Builtin(BuiltinMethod),
    Module(ModPath),
    NotFound,
}

/// Resolution result for a type-namespace path.
#[derive(Debug, Clone)]
pub enum TypeRes {
    Struct(StructId),
    Enum(EnumId),
    Trait(TraitId),
    Prim(&'static str),
    Alias(ModPath, String),
    NotFound,
}

impl<'a> Sema<'a> {
    pub fn new(bag: &'a mut DiagnosticBag, limits: DiagnosticLimits) -> Self {
        Self {
            bag,
            limits,
            prog: CheckedCrate::default(),
            crates: Vec::new(),
            file_mod: BTreeMap::new(),
            mod_file: BTreeMap::new(),
            asts: BTreeMap::new(),
            use_used: BTreeMap::new(),
            prelude_fns: BTreeMap::new(),
        }
    }
}
