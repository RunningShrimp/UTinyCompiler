//! Rust 2024 semantic analysis: module/visibility resolution, type checking, trait solving,
//! monomorphization requests, exhaustiveness hook-up and strict static warnings (`SPEC-RUST-001`).

use utiny_frontends_common::ScopeStack;

use super::ast::{
    AssocTypeDecl, Attr, Block, CrateFile, EnumItem, Expr, ExprKind, FieldPattern, FnItem, FnParam,
    GenericArg, GenericParamKind, ImplAssocItem, ImplItem, Item, ItemKind, LitExpr, MatchArm,
    PathSegment, Pattern, PatternKind, SelfKind, Stmt, StmtKind, StructItem, StructKind, TraitItem,
    TypeBound, TypeExpr, TypeExprKind, TypePath, UseTree, UseTreeKind, VariantKind, Visibility,
};
use super::exhaustiveness::check_match_exhaustiveness;
use super::lexer::MacroOrigin;
use super::types::{
    BuiltinMethod, Callee, CheckedCrate, ConstDef, EnumDef, EnumId, EnumVariantInfo, FnDef, FnId,
    ImplDef, ImplId, IntKind, ModPath, ModuleScope, StructDef, StructFieldInfo, StructId,
    TraitBoundInfo, TraitDef, TraitId, TraitMethodSig, Ty, UseBinding, attach_macro_origin,
    is_visible_from, make_subst,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_stdlib::rust2024_stdlib::{
    is_supported_std_path, is_virtual_std_root, unsupported_host_std_reason,
};

// --- build_modules ---
impl<'a> Sema<'a> {
    /// Builds crate/module structure from parsed ASTs.
    pub fn build_modules(&mut self, crates: &[CrateRoot], asts: BTreeMap<String, CrateFile>) {
        self.crates = crates.to_vec();
        self.asts = asts;
        // Assign files to modules.
        for krate in &self.crates {
            for file in self.asts.keys() {
                if let Some(mods) = file_module_path(krate, file) {
                    let is_root = mods.is_empty();
                    let mut path: ModPath = vec![krate.name.clone()];
                    path.extend(mods);
                    // Root files of the *other* crate kind sharing a src dir are skipped.
                    if is_root && *file != krate.root_file {
                        continue;
                    }
                    if !is_root || *file == krate.root_file {
                        self.file_mod.insert(file.clone(), path.clone());
                        self.mod_file.entry(path).or_insert_with(|| file.clone());
                    }
                }
            }
        }
        // Create module scopes for every discovered module.
        let paths: Vec<ModPath> = self.file_mod.values().cloned().collect();
        for path in paths {
            if !self.prog.modules.contains_key(&path) {
                let file = self.mod_file.get(&path).cloned().unwrap_or_default();
                self.prog.modules.insert(
                    path.clone(),
                    ModuleScope {
                        path: path.clone(),
                        file,
                        vis: Visibility::Pub,
                        span: None,
                        ..ModuleScope::default()
                    },
                );
            }
        }
        // Walk each crate root registering items recursively.
        let roots: Vec<(String, String)> = self
            .crates
            .iter()
            .map(|c| (c.name.clone(), c.root_file.clone()))
            .collect();
        for (crate_name, root_file) in roots {
            let root_path = vec![crate_name];
            self.walk_file_items(&root_file, &root_path);
        }
    }

    fn walk_file_items(&mut self, file: &str, mod_path: &ModPath) {
        let Some(ast) = self.asts.get(file).cloned() else {
            return;
        };
        let items = ast.items.clone();
        self.walk_items(&items, mod_path, file);
    }

    fn walk_items(&mut self, items: &[Item], mod_path: &ModPath, file: &str) {
        for item in items {
            if super::parser::is_cfg_test_disabled(&item.attrs) {
                continue;
            }
            if let Some(d) = check_item_unsupported(item) {
                self.bag.push_boxed(d);
                continue;
            }
            match &item.kind {
                ItemKind::Mod { name, items: sub } => {
                    let mut child = mod_path.clone();
                    child.push(name.clone());
                    match sub {
                        Some(inner) => {
                            self.register_module_scope(&child, file, &item.vis, &item.span);
                            self.walk_items(inner, &child, file);
                        }
                        None => {
                            // File module: resolve foo.rs / foo/mod.rs relative to this module.
                            if let Some(f) = self.find_file_module(mod_path, name) {
                                let fm = self.file_mod.get(&f).cloned();
                                if let Some(fm) = fm {
                                    if fm != child {
                                        // File assigned to a different (shallower) path; adopt it.
                                        self.file_mod.insert(f.clone(), child.clone());
                                        self.mod_file.insert(child.clone(), f.clone());
                                        if let Some(scope) = self.prog.modules.get_mut(&fm) {
                                            let scope = scope.clone();
                                            self.prog.modules.insert(child.clone(), scope);
                                        }
                                    }
                                    self.register_module_scope(&child, &f, &item.vis, &item.span);
                                    self.walk_file_items(&f.clone(), &child);
                                }
                            } else {
                                self.bag.push_boxed(err_span(
                                    "E-RUST-BIND",
                                    "type_check",
                                    format!("file not found for module `{name}`"),
                                    &item.span,
                                    "create `foo.rs` or `foo/mod.rs` next to the declaring module",
                                ));
                            }
                        }
                    }
                }
                ItemKind::Use(tree) => {
                    self.register_uses(tree, mod_path, &item.vis, &item.span);
                }
                ItemKind::Fn(f) => {
                    self.register_fn(f, mod_path, &item.vis, None, None, None, &item.attrs);
                }
                ItemKind::Struct(s) => {
                    self.register_struct(s, mod_path, &item.vis, &item.attrs);
                }
                ItemKind::Enum(e) => {
                    self.register_enum(e, mod_path, &item.vis, &item.attrs);
                }
                ItemKind::Trait(t) => {
                    self.register_trait(t, mod_path, &item.vis);
                }
                ItemKind::Impl(i) => {
                    self.register_impl(i, mod_path);
                }
                ItemKind::Const { name, ty, expr } => {
                    let id = self.prog.consts.len();
                    let mut cd = ConstDef {
                        name: name.clone(),
                        module: mod_path.clone(),
                        vis: item.vis.clone(),
                        ty: Ty::Infer,
                        expr: expr.clone(),
                        int_val: None,
                        span: item.span.clone(),
                    };
                    cd.ty = self.resolve_type_pub(ty, mod_path, &[]);
                    self.prog.consts.push(cd);
                    if let Some(scope) = self.prog.modules.get_mut(mod_path) {
                        scope.consts.insert(name.clone(), id);
                    }
                }
                ItemKind::TypeAlias { name, ty, .. } => {
                    if let Some(ty) = ty {
                        if let Some(scope) = self.prog.modules.get_mut(mod_path) {
                            scope.type_aliases.insert(
                                name.clone(),
                                (item.vis.clone(), ty.clone(), item.span.clone()),
                            );
                        }
                    }
                }
                ItemKind::ExternCrate { name, .. } => {
                    if !is_virtual_std_root(name) {
                        let mut d = err_span(
                            "E-RUST-EXTERNAL-CRATE-UNSUPPORTED",
                            "import",
                            format!(
                                "external crates.io dependency `{name}` is unsupported in offline mode"
                            ),
                            &item.span,
                            "vendor local modules inside the workspace instead of external crates",
                        );
                        d.category = "unsupported_feature".to_owned();
                        self.bag.push_boxed(d);
                    }
                }
                ItemKind::Static { .. } => {
                    self.bag.push_boxed(unsupported_diag(
                        &item.span,
                        "static",
                        "mutable/global statics are outside the deterministic single-VM boundary",
                    ));
                }
                ItemKind::Unsupported { reason } => {
                    self.bag
                        .push_boxed(unsupported_diag(&item.span, "item", reason));
                }
            }
        }
    }

    fn register_module_scope(
        &mut self,
        path: &ModPath,
        file: &str,
        vis: &Visibility,
        span: &SourceSpan,
    ) {
        let parent: ModPath = path[..path.len() - 1].to_vec();
        let name = path.last().cloned().unwrap_or_default();
        let scope = self
            .prog
            .modules
            .entry(path.clone())
            .or_insert_with(|| ModuleScope {
                path: path.clone(),
                file: file.to_owned(),
                ..ModuleScope::default()
            });
        scope.vis = vis.clone();
        scope.span = Some(span.clone());
        scope.file = file.to_owned();
        if let Some(p) = self.prog.modules.get_mut(&parent) {
            p.children.insert(name, path.clone());
        }
    }

    /// Finds the file backing `mod name;` declared in `mod_path`.
    fn find_file_module(&self, mod_path: &ModPath, name: &str) -> Option<String> {
        // Candidate: module registered for path mod_path + [name].
        let mut candidate = mod_path.clone();
        candidate.push(name.to_owned());
        if let Some(f) = self.mod_file.get(&candidate) {
            return Some(f.clone());
        }
        None
    }
}

// --- canonicalize_path ---
impl<'a> Sema<'a> {
    /// Canonicalizes leading `crate`/`self`/`super` and workspace crate names.
    fn canonicalize_path(&self, segs: &[String], mod_path: &ModPath) -> Option<Vec<String>> {
        let first = segs.first()?.as_str();
        match first {
            "crate" => {
                let mut out = vec![mod_path[0].clone()];
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            "self" => {
                let mut out = mod_path.clone();
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            "super" => {
                let mut out = mod_path.clone();
                out.pop();
                if out.is_empty() {
                    out.push(mod_path[0].clone());
                }
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            _ => {
                if self
                    .prog
                    .modules
                    .contains_key(std::slice::from_ref(&first.to_owned()))
                {
                    Some(segs.to_vec())
                } else {
                    None
                }
            }
        }
    }

    fn lookup_absolute_type(
        &mut self,
        canonical: &[String],
        original: &[String],
        access_mod: &ModPath,
        use_span: Option<&SourceSpan>,
    ) -> TypeRes {
        // Navigate module tree.
        let mut idx = 0;
        let mut cur: Option<&ModuleScope> = None;
        while idx < canonical.len() {
            let trial: Vec<String> = canonical[..=idx].to_vec();
            if let Some(scope) = self.prog.modules.get(&trial) {
                cur = Some(scope);
                idx += 1;
            } else {
                break;
            }
        }
        let Some(scope) = cur else {
            return TypeRes::NotFound;
        };
        let rest = &canonical[idx..];
        if rest.is_empty() {
            return TypeRes::NotFound;
        }
        let name = &rest[0];
        let res = if let Some(&id) = scope.structs.get(name) {
            Some(TypeRes::Struct(id))
        } else if let Some(&id) = scope.enums.get(name) {
            Some(TypeRes::Enum(id))
        } else if let Some(&id) = scope.traits.get(name) {
            Some(TypeRes::Trait(id))
        } else {
            None
        };
        if let Some(res) = &res {
            // Visibility check.
            let (def_mod, vis, def_span) = match res {
                TypeRes::Struct(id) => {
                    let d = &self.prog.structs[*id];
                    (d.module.clone(), d.vis.clone(), d.span.clone())
                }
                TypeRes::Enum(id) => {
                    let d = &self.prog.enums[*id];
                    (d.module.clone(), d.vis.clone(), d.span.clone())
                }
                TypeRes::Trait(id) => {
                    let d = &self.prog.traits[*id];
                    (d.module.clone(), d.vis.clone(), d.span.clone())
                }
                TypeRes::Alias(m, _) => (
                    m.clone(),
                    Visibility::Pub,
                    scope.span.clone().unwrap_or_else(dummy_span),
                ),
                TypeRes::Prim(_) | TypeRes::NotFound => unreachable!(),
            };
            let is_local = def_mod == *access_mod
                || (access_mod.len() > def_mod.len() && access_mod.starts_with(&def_mod));
            if !is_local && !is_visible_from(&def_mod, &vis, access_mod) {
                let span = use_span.cloned().unwrap_or_else(dummy_span);
                let mut d = err_span(
                    "E-RUST-VISIBILITY",
                    "type_check",
                    format!(
                        "`{}` is private and not visible from this module",
                        original.join("::")
                    ),
                    &span,
                    format!("mark `{name}` as `pub` to expose it outside its module"),
                );
                d.related.push(RelatedSpan::new(
                    def_span.file,
                    def_span.start,
                    def_span.end,
                    format!("private item `{name}` defined here"),
                ));
                self.bag.push_boxed(d);
                return TypeRes::NotFound;
            }
            return res.clone();
        }
        TypeRes::NotFound
    }
}

fn dummy_span() -> SourceSpan {
    SourceSpan {
        file: String::new(),
        start: 0,
        end: 0,
    }
}

#[allow(clippy::ptr_arg)]
fn flatten_use_tree(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, Option<String>, bool, SourceSpan)>,
) {
    let mut base = prefix.clone();
    base.extend(tree.prefix.iter().cloned());
    match &tree.kind {
        UseTreeKind::Simple(alias) => {
            out.push((base, alias.clone(), false, tree.span.clone()));
        }
        UseTreeKind::Glob => {
            out.push((base, None, true, tree.span.clone()));
        }
        UseTreeKind::Group(trees) => {
            for t in trees {
                flatten_use_tree(t, &mut base, out);
            }
        }
    }
}

/// Public helper: binding name of a parameter pattern.
pub fn pattern_name_of(pat: &Pattern) -> String {
    pattern_binding_name(pat)
}

/// Public helper: whether a parameter pattern is `mut`.
pub fn pattern_is_mut_of(pat: &Pattern) -> bool {
    pattern_is_mut(pat)
}

fn pattern_binding_name(pat: &Pattern) -> String {
    match &pat.kind {
        PatternKind::Binding { name, .. } => name.clone(),
        _ => "_".to_owned(),
    }
}

fn pattern_is_mut(pat: &Pattern) -> bool {
    match &pat.kind {
        PatternKind::Binding { mutable, .. } => *mutable,
        _ => false,
    }
}

pub fn parse_derives(attrs: &[Attr]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for a in attrs {
        if a.name == "derive" {
            for arg in &a.args {
                for name in arg.split(',') {
                    let n = name.trim();
                    if !n.is_empty() {
                        out.insert(n.to_owned());
                    }
                }
            }
        }
    }
    out
}

/// Rejects items that hit the explicit `recognized_unsupported` boundary.
fn check_item_unsupported(item: &Item) -> Option<Box<Diagnostic>> {
    // proc-macro attributes.
    for a in &item.attrs {
        if a.name.starts_with("proc_macro") {
            return Some(unsupported_diag(
                &a.span,
                "proc-macro",
                "custom external procedural macros are outside the offline deterministic boundary",
            ));
        }
    }
    match &item.kind {
        ItemKind::Fn(f) => {
            if f.is_async {
                return Some(unsupported_diag(
                    &f.span,
                    "async",
                    "`async`/`await` requires a scheduler outside the deterministic single-VM boundary",
                ));
            }
            if f.is_unsafe {
                return Some(unsupported_diag(
                    &f.span,
                    "unsafe",
                    "`unsafe fn` permits raw-memory operations outside the Safe Rust 2024 boundary",
                ));
            }
            if f.is_extern {
                return Some(unsupported_diag(
                    &f.span,
                    "ffi",
                    "`extern \"C\"` FFI is outside the deterministic VM boundary",
                ));
            }
            for p in &f.generics.params {
                if let GenericParamKind::Type { bounds, .. } = &p.kind {
                    for b in bounds {
                        if b.is_hrtb {
                            return Some(unsupported_diag(
                                &b.span,
                                "hrtb",
                                "higher-ranked trait bounds (`for<'a>`) are unsupported",
                            ));
                        }
                    }
                }
            }
            None
        }
        _ => None,
    }
}

// --- check_binary ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Operators, fields, indexing, try, match, closures
    // ------------------------------------------------------------------

    fn check_binary(&mut self, op: super::ast::BinOp, lhs: &Expr, rhs: &Expr, expr: &Expr) -> Ty {
        use super::ast::BinOp::*;
        match op {
            And | Or => {
                let lt = self.check_expr(lhs, None);
                self.unify_or_report(&Ty::Bool, &lt, &lhs.span);
                let rt = self.check_expr(rhs, None);
                self.unify_or_report(&Ty::Bool, &rt, &rhs.span);
                Ty::Bool
            }
            Eq | Ne | Lt | Le | Gt | Ge => {
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, Some(&lt));
                let unified = self.unify(&lt, &rt).unwrap_or_else(|| lt.clone());
                self.refine_expr(lhs, &unified);
                self.refine_expr(rhs, &unified);
                self.unify_or_report_origin(&lt, &rt, &rhs.span, &rhs.origin);
                // Ordering requires PartialOrd.
                if matches!(op, Lt | Le | Gt | Ge) && !self.ty_has_trait(&lt, "PartialOrd") {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "cannot compare `{}` with ordering operators",
                            lt.display_in(self.prog)
                        ),
                        &expr.span,
                        "ordering comparisons require `PartialOrd`",
                    ));
                }
                if matches!(op, Eq | Ne) && !self.ty_has_trait(&lt, "PartialEq") {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("cannot compare `{}` for equality", lt.display_in(self.prog)),
                        &expr.span,
                        "equality comparisons require `PartialEq`",
                    ));
                }
                Ty::Bool
            }
            Add | Sub | Mul | Div | Rem | BitAnd | BitOr | BitXor | Shl | Shr => {
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, Some(&lt));
                let operand = self.unify(&lt, &rt).unwrap_or_else(|| lt.clone());
                self.refine_expr(lhs, &operand);
                self.refine_expr(rhs, &operand);
                let unified = self.unify_or_report_origin(&lt, &rt, &rhs.span, &expr.origin);
                // Const div/rem by zero.
                if matches!(op, Div | Rem) {
                    if let Some(0) = const_eval_int_prog(self.prog, rhs, &self.module) {
                        let mut d = err_span(
                            "E-RUST-CONST-DIV-ZERO",
                            "type_check",
                            "this operation will panic at runtime: attempt to divide by zero",
                            &rhs.span,
                            "ensure the divisor is non-zero",
                        );
                        d.category = "user_source".to_owned();
                        self.error(d);
                    }
                }
                if !unified.is_numeric() && !matches!(unified, Ty::Error | Ty::Infer) {
                    // String + &str concatenation.
                    if matches!(op, Add) && unified == Ty::String && rt.is_str_ref() {
                        return Ty::String;
                    }
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "cannot apply arithmetic operator to `{}`",
                            unified.display_in(self.prog)
                        ),
                        &expr.span,
                        "arithmetic requires numeric operands",
                    ));
                }
                unified.resolve_defaults()
            }
        }
    }

    fn check_unary(&mut self, op: super::ast::UnaryOp, inner: &Expr, expr: &Expr) -> Ty {
        use super::ast::UnaryOp::*;
        match op {
            Neg => {
                let t = self.check_expr(inner, None);
                if !t.is_numeric() && !matches!(t, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("cannot negate `{}`", t.display_in(self.prog)),
                        &expr.span,
                        "negation requires a numeric type",
                    ));
                }
                t
            }
            Not => {
                let t = self.check_expr(inner, None);
                if t != Ty::Bool && !t.is_int() && !matches!(t, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("cannot apply `!` to `{}`", t.display_in(self.prog)),
                        &expr.span,
                        "`!` requires `bool` or an integer type",
                    ));
                }
                t
            }
            Deref => {
                let t = self.check_expr(inner, None);
                match &t {
                    Ty::Ref { inner, .. } => (**inner).clone(),
                    Ty::Box(inner) | Ty::Rc(inner) => (**inner).clone(),
                    Ty::RefGuard { elem, .. } => (**elem).clone(),
                    Ty::String => Ty::Str,
                    Ty::Vec(e) => Ty::Slice(e.clone()),
                    _ => {
                        if !matches!(t, Ty::Error | Ty::Infer) {
                            self.error(err_span(
                                "E-RUST-TYPE",
                                "type_check",
                                format!("cannot dereference `{}`", t.display_in(self.prog)),
                                &expr.span,
                                "dereference requires a reference or smart pointer",
                            ));
                        }
                        Ty::Error
                    }
                }
            }
        }
    }

    fn check_assign(&mut self, op: Option<super::ast::BinOp>, lhs: &Expr, rhs: &Expr) {
        self.mark_place_mutated(lhs);
        let lt = self.check_expr(lhs, None);
        let rt = self.check_expr(rhs, Some(&lt));
        if let Some(o) = op {
            // Compound assignment requires numeric ops on matching types.
            self.unify_or_report(&lt, &rt, &rhs.span);
            use super::ast::BinOp::*;
            if matches!(o, Div | Rem) {
                if let Some(0) = const_eval_int_prog(self.prog, rhs, &self.module) {
                    self.error(err_span(
                        "E-RUST-CONST-DIV-ZERO",
                        "type_check",
                        "this operation will panic at runtime: attempt to divide by zero",
                        &rhs.span,
                        "ensure the divisor is non-zero",
                    ));
                }
            }
        } else {
            self.unify_or_report(&lt, &rt, &rhs.span);
        }
        // Back-propagate concrete types into the assigned local (NLL-style inference).
        if let Some(u) = self.unify(&lt, &rt) {
            self.refine_expr(lhs, &u);
        }
    }

    /// Field access with autoderef; returns (field_ty, field_is_place).
    fn check_field_access(
        &mut self,
        receiver: &Expr,
        field: &str,
        span: &SourceSpan,
    ) -> (Ty, bool) {
        let rt = self.check_expr(receiver, None);
        self.field_ty_of(&rt, receiver, field, span)
    }

    fn field_ty_of(
        &mut self,
        rt: &Ty,
        receiver: &Expr,
        field: &str,
        span: &SourceSpan,
    ) -> (Ty, bool) {
        let mut cur = rt.clone();
        let mut deref_steps = 0usize;
        loop {
            match &cur {
                Ty::Ref { inner, .. } | Ty::Box(inner) | Ty::Rc(inner) => {
                    cur = (**inner).clone();
                    deref_steps += 1;
                }
                Ty::RefGuard { elem, .. } => {
                    cur = (**elem).clone();
                    deref_steps += 1;
                }
                Ty::Struct { id, args } => {
                    let sdef = &self.prog.structs[*id];
                    if let Some(fi) = sdef.fields.iter().find(|f| f.name == field).cloned() {
                        self.check_field_vis(&fi, &sdef.module, span);
                        let subst = make_subst(&sdef.type_params, args);
                        return (fi.ty.subst(&subst), true);
                    }
                    // Tuple index on tuple struct.
                    if sdef.is_tuple {
                        if let Ok(idx) = field.parse::<usize>() {
                            if let Some(fi) = sdef.fields.get(idx).cloned() {
                                self.check_field_vis(&fi, &sdef.module, span);
                                let subst = make_subst(&sdef.type_params, args);
                                return (fi.ty.subst(&subst), true);
                            }
                        }
                    }
                    self.error(bind_err_prog(span, field, self.prog));
                    return (Ty::Error, false);
                }
                Ty::Tuple(ts) => {
                    if let Ok(idx) = field.parse::<usize>() {
                        if let Some(t) = ts.get(idx) {
                            return (t.clone(), true);
                        }
                    }
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("no field `{field}` on type `{}`", rt.display_in(self.prog)),
                        span,
                        "access existing fields only",
                    ));
                    return (Ty::Error, false);
                }
                Ty::Error | Ty::Infer => return (Ty::Error, false),
                _ => {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("no field `{field}` on type `{}`", rt.display_in(self.prog)),
                        span,
                        "field access requires a struct value",
                    ));
                    return (Ty::Error, false);
                }
            }
            let _ = deref_steps;
            let _ = receiver;
        }
    }
}

// --- check_builtin_assoc_call ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    /// Built-in associated fn calls (`String::from`, `Vec::new`, ...).
    fn check_builtin_assoc_call(
        &mut self,
        b: BuiltinMethod,
        args: &[Expr],
        span: &SourceSpan,
        expected: Option<&Ty>,
        callee_span: &SourceSpan,
    ) -> Ty {
        use BuiltinMethod::*;
        match b {
            StrNew => {
                self.record_call(span, Callee::Builtin(StrNew));
                Ty::String
            }
            StrFrom => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let _ = t;
                self.record_call(span, Callee::Builtin(StrFrom));
                Ty::String
            }
            VecNew | VecWithCapacity => {
                if matches!(b, VecWithCapacity) {
                    if let Some(a) = args.first() {
                        self.check_expr(a, None);
                    }
                }
                let elem = match expected {
                    Some(Ty::Vec(e)) => (**e).clone(),
                    _ => Ty::Infer,
                };
                self.record_call(span, Callee::Builtin(b));
                Ty::Vec(Box::new(elem))
            }
            MapNew => {
                let recorded = self
                    .out
                    .default_ctor_tys
                    .get(&span_key(callee_span))
                    .cloned();
                let (k, v) = match expected {
                    Some(Ty::BTreeMap(k, v)) => ((**k).clone(), (**v).clone()),
                    Some(Ty::HashMap(k, v)) => ((**k).clone(), (**v).clone()),
                    _ => (Ty::Infer, Ty::Infer),
                };
                self.record_call(span, Callee::Builtin(MapNew));
                let want_hash = matches!(expected, Some(Ty::HashMap(_, _)))
                    || (expected.is_none() && matches!(recorded, Some(Ty::HashMap(_, _))));
                if want_hash {
                    Ty::HashMap(Box::new(k), Box::new(v))
                } else {
                    Ty::BTreeMap(Box::new(k), Box::new(v))
                }
            }
            RcNew => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                self.record_call(span, Callee::Builtin(RcNew));
                Ty::Rc(Box::new(t))
            }
            RcClone => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let t = peel_refs_ty(&t);
                let inner = match &t {
                    Ty::Rc(i) => (**i).clone(),
                    _ => Ty::Infer,
                };
                self.record_call(span, Callee::Builtin(RcClone));
                Ty::Rc(Box::new(inner))
            }
            RcStrongCount => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(RcStrongCount));
                Ty::Int(IntKind::Usize)
            }
            RefCellNew => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                self.record_call(span, Callee::Builtin(RefCellNew));
                Ty::RefCell(Box::new(t))
            }
            BoxNew => {
                // `dyn Trait` expectations apply to the Box result, not the wrapped value.
                let inner_expected = match expected {
                    Some(Ty::Box(e)) if !matches!(e.as_ref(), Ty::DynTrait { .. }) => {
                        Some((**e).clone())
                    }
                    _ => None,
                };
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, inner_expected.as_ref()))
                    .unwrap_or(Ty::Error);
                self.record_call(span, Callee::Builtin(BoxNew));
                Ty::Box(Box::new(t))
            }
            DefaultCtor => {
                let t = expected
                    .cloned()
                    .or_else(|| {
                        self.out
                            .default_ctor_tys
                            .get(&span_key(callee_span))
                            .cloned()
                    })
                    .unwrap_or(Ty::Infer);
                self.record_call(span, Callee::Builtin(DefaultCtor));
                t
            }
            MemDrop => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(MemDrop));
                Ty::Unit
            }
            _ => Ty::Error,
        }
    }
}

// --- check_closure_call ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    fn check_closure_call(
        &mut self,
        callee: &Expr,
        ct: &Ty,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Ty {
        let (params, ret) = match ct {
            Ty::Closure { params, ret, .. } | Ty::FnPtr { params, ret } => {
                (params.clone(), (**ret).clone())
            }
            Ty::Error => (Vec::new(), Ty::Error),
            _ => {
                self.error(err_span(
                    "E-RUST-TYPE",
                    "type_check",
                    format!("cannot call value of type `{}`", ct.display_in(self.prog)),
                    &callee.span,
                    "only functions and closures are callable",
                ));
                (Vec::new(), Ty::Error)
            }
        };
        for (i, a) in args.iter().enumerate() {
            let expected = params.get(i).cloned();
            self.check_expr(a, expected.as_ref());
        }
        self.record_call(span, Callee::Closure { ty: ct.clone() });
        ret
    }

    /// Checks a call to a known fn, performing generic inference + trait bound validation.
    fn check_fn_call(
        &mut self,
        fid: FnId,
        args: &[Expr],
        span: &SourceSpan,
        callee_span: &SourceSpan,
        _expected: Option<&Ty>,
    ) -> Ty {
        let fdef = self.prog.fns[fid].clone();
        let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
        let self_offset = usize::from(fdef.has_self);
        for (i, a) in args.iter().enumerate() {
            let pi = i + self_offset;
            let declared = fdef.param_tys.get(pi).cloned();
            match declared {
                Some(d) => {
                    let d = d.subst(&self.subst);
                    let expected_d = d.subst(&subst_map);
                    // With type params present, infer first (bounds validate the concrete type).
                    let got = if ty_contains_param(&expected_d, &fdef.type_params) {
                        self.check_expr(a, None)
                    } else {
                        self.check_expr(a, Some(&expected_d))
                    };
                    // Unsizing coercions (`&Vec<T>` -> `&[T]`, `&String` -> `&str`)
                    // hide the element type behind a different container; bind
                    // generic params through the coerced view of the argument.
                    let bind_got = coerce_view(&d, &got).unwrap_or_else(|| got.clone());
                    collect_infer_bindings(&d, &bind_got, &fdef.type_params, &mut subst_map);
                    // Retry with inferred bindings for coercion recording.
                    if !subst_map.is_empty() {
                        let refined = d.subst(&subst_map);
                        if refined != expected_d {
                            self.try_record_coercion(a, &got, &refined);
                        }
                    } else if can_coerce(self.prog, &got, &expected_d)
                        && self.unify(&got, &expected_d).is_none()
                    {
                        // No generic params to infer, but a deref/unsizing coercion applies.
                        self.try_record_coercion(a, &got, &expected_d);
                    }
                }
                None => {
                    self.check_expr(a, None);
                }
            }
        }
        // Arity check.
        let want = fdef.param_tys.len() - self_offset;
        if args.len() != want {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!(
                    "this function takes {want} argument(s) but {} were supplied",
                    args.len()
                ),
                span,
                "supply exactly the declared argument count",
            ));
        }
        // Trait bounds.
        let type_args: Vec<Ty> = fdef
            .type_params
            .iter()
            .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
            .collect();
        self.check_trait_bounds(&fdef, &type_args, span, callee_span);
        let mut fn_subst = make_subst(&fdef.type_params, &type_args);
        if let Some(st) = &fdef.owner_self_ty {
            fn_subst.insert("Self".to_owned(), st.clone());
        }
        let ret = fdef.ret_ty.subst(&fn_subst);
        self.record_call(
            span,
            Callee::Fn {
                id: fid,
                args: type_args,
            },
        );
        ret
    }

    fn try_record_coercion(&mut self, arg: &Expr, got: &Ty, refined: &Ty) {
        if self.unify(got, refined).is_none() && can_coerce(self.prog, got, refined) {
            self.out
                .coercions
                .insert(span_key(&arg.span), (got.clone(), refined.clone()));
        }
    }

    fn check_trait_bounds(
        &mut self,
        fdef: &FnDef,
        type_args: &[Ty],
        span: &SourceSpan,
        _callee_span: &SourceSpan,
    ) {
        for b in &fdef.trait_bounds {
            let Some(pos) = fdef.type_params.iter().position(|p| p == &b.type_param) else {
                continue;
            };
            let concrete = type_args.get(pos).cloned().unwrap_or(Ty::Infer);
            if matches!(concrete, Ty::Infer | Ty::Error | Ty::TypeParam(_)) {
                continue;
            }
            let ok = match b.trait_id {
                Some(tid) => self.prog.implements_trait_id(&concrete, tid),
                None => self.prog.implements_trait_name(&concrete, &b.trait_name),
            };
            if !ok {
                let mut d = err_span(
                    "E-RUST-TRAIT-BOUND",
                    "type_check",
                    format!(
                        "the trait bound `{}: {}` is not satisfied",
                        concrete.display_in(self.prog),
                        b.trait_name
                    ),
                    span,
                    format!(
                        "implement `{}` for `{}`",
                        b.trait_name,
                        concrete.display_in(self.prog)
                    ),
                );
                d.related.push(RelatedSpan::new(
                    b.span.file.clone(),
                    b.span.start,
                    b.span.end,
                    format!(
                        "required by a bound declared here: `{}: {}`",
                        b.type_param, b.trait_name
                    ),
                ));
                if let Some(tid) = self
                    .prog
                    .traits
                    .iter()
                    .find(|t| t.name == b.trait_name)
                    .map(|t| t.id)
                {
                    let td = &self.prog.traits[tid];
                    d.related.push(RelatedSpan::new(
                        td.span.file.clone(),
                        td.span.start,
                        td.span.end,
                        format!("trait `{}` defined here", b.trait_name),
                    ));
                }
                if let Ty::Struct { id, .. } = &concrete {
                    let sd = &self.prog.structs[*id];
                    d.related.push(RelatedSpan::new(
                        sd.span.file.clone(),
                        sd.span.start,
                        sd.span.end,
                        format!("type `{}` defined here", sd.name),
                    ));
                }
                self.error(d);
            }
        }
    }
}

// --- check_expr_inner ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    fn check_expr_inner(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        match &expr.kind {
            ExprKind::Lit(lit) => lit_type(lit),
            ExprKind::Path { segments } => self.check_path_expr(segments, &expr.span, expected),
            ExprKind::Tuple(elems) => self.check_tuple(elems, expected),
            ExprKind::Array(elems) => self.check_array(elems, expected),
            ExprKind::ArrayRepeat { elem, len } => self.check_array_repeat(elem, len, expected),
            ExprKind::StructLit { path, fields, base } => {
                self.check_struct_lit(path, fields, base.as_deref(), &expr.span, expected)
            }
            ExprKind::Block { block, .. } => {
                self.push_scope();
                let t = self.check_block(block, expected);
                self.pop_scope();
                t.unwrap_or(Ty::Unit)
            }
            ExprKind::UnsafeBlock(block) => {
                self.error(unsupported_diag(
                    &block.span,
                    "unsafe",
                    "`unsafe` blocks permit raw-memory operations outside the Safe Rust 2024 boundary",
                ));
                Ty::Error
            }
            ExprKind::AsyncBlock(block) => {
                self.error(unsupported_diag(
                    &block.span,
                    "async",
                    "`async` blocks require a scheduler outside the deterministic VM boundary",
                ));
                Ty::Error
            }
            ExprKind::Binary { op, lhs, rhs } => self.check_binary(*op, lhs, rhs, expr),
            ExprKind::Unary { op, expr: inner } => self.check_unary(*op, inner, expr),
            ExprKind::Ref {
                mutable,
                expr: inner,
            } => {
                if *mutable {
                    self.mark_place_mutated(inner);
                }
                // `&s[a..b]` / `&v[a..b]`: slicing already produces a reference type.
                if let ExprKind::Index { index, .. } = &inner.kind {
                    if matches!(index.kind, ExprKind::Range { .. }) {
                        return self.check_expr(inner, None);
                    }
                }
                let it = self.check_expr(inner, None);
                if matches!(it, Ty::Str) {
                    // `&str literal` style: &"abc" stays &str.
                    return Ty::Ref {
                        mutable: false,
                        lifetime: Some("static".to_owned()),
                        inner: Box::new(Ty::Str),
                    };
                }
                Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new(it),
                }
            }
            ExprKind::Assign { op, lhs, rhs } => {
                self.check_assign(*op, lhs, rhs);
                Ty::Unit
            }
            ExprKind::Cast { expr: inner, ty } => {
                let from = self.check_expr(inner, None);
                let target = resolve_type_pub_of(self, ty);
                if !cast_allowed(&from, &target) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "invalid cast from `{}` to `{}`",
                            from.display_in(self.prog),
                            target.display_in(self.prog)
                        ),
                        &expr.span,
                        "only numeric, char, and bool casts are supported",
                    ));
                }
                target
            }
            ExprKind::Call { callee, args } => self.check_call(callee, args, &expr.span, expected),
            ExprKind::MethodCall {
                receiver,
                method,
                turbofish,
                args,
                method_span,
            } => {
                let t = self.check_method_call(
                    receiver,
                    method,
                    turbofish,
                    args,
                    method_span,
                    &expr.span,
                    expected,
                );
                // Track potential mutation for unused-mut analysis.
                if let Some(Callee::Fn { id, .. }) =
                    self.out.calls.get(&span_key(&expr.span)).cloned()
                {
                    let fdef = &self.prog.fns[id];
                    let mutates = fdef.self_mut
                        || matches!(fdef.param_tys.first(), Some(Ty::Ref { mutable: true, .. }));
                    if mutates {
                        self.mark_place_mutated(receiver);
                    }
                } else if let Some(Callee::Builtin(b)) =
                    self.out.calls.get(&span_key(&expr.span)).cloned()
                {
                    use BuiltinMethod::*;
                    if matches!(
                        b,
                        VecPush
                            | VecPop
                            | MapInsert
                            | MapRemove
                            | EntryOrInsert
                            | StrPush
                            | StrPushStr
                            | SliceSwap
                            | RefCellBorrowMut
                            | VecExtend
                    ) {
                        self.mark_place_mutated(receiver);
                    }
                }
                t
            }
            ExprKind::Field { receiver, field } => {
                let (t, _) = self.check_field_access(receiver, field, &expr.span);
                t
            }
            ExprKind::TupleIndex { receiver, index } => {
                let rt = self.check_expr(receiver, None);
                let peeled = peel_refs_ty(&rt);
                match peeled {
                    Ty::Tuple(ts) => ts.get(*index).cloned().unwrap_or_else(|| {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!("tuple index {index} out of range"),
                            &expr.span,
                            "index within the tuple arity",
                        ));
                        Ty::Error
                    }),
                    _ => {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!(
                                "cannot index into `{}` by tuple index",
                                rt.display_in(self.prog)
                            ),
                            &expr.span,
                            "tuple indexing requires a tuple value",
                        ));
                        Ty::Error
                    }
                }
            }
            ExprKind::Index { receiver, index } => self.check_index(receiver, index, &expr.span),
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let st = start.as_deref().map(|e| self.check_expr(e, None));
                let et = end.as_deref().map(|e| self.check_expr(e, st.as_ref()));
                let elem = match (&st, &et) {
                    (Some(a), Some(b)) => self.unify(a, b).unwrap_or_else(|| a.clone()),
                    (Some(a), None) => a.clone(),
                    (None, Some(b)) => b.clone(),
                    (None, None) => Ty::IntVar,
                };
                Ty::Range {
                    elem: Box::new(elem.resolve_defaults()),
                    inclusive: *inclusive,
                }
            }
            ExprKind::Try(inner) => self.check_try(inner, &expr.span),
            ExprKind::Await(inner) => {
                self.error(unsupported_diag(
                    &inner.span,
                    "async",
                    "`await` requires an async runtime outside the deterministic VM boundary",
                ));
                Ty::Error
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => self.check_if(expr, cond, then_block, else_branch, expected),
            ExprKind::IfLet {
                pat,
                scrutinee,
                then_block,
                else_branch,
            } => self.check_if_let(expr, pat, scrutinee, then_block, else_branch, expected),
            ExprKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, arms, &expr.span, expected)
            }
            ExprKind::Loop { body, .. } => self.check_loop(body),
            ExprKind::While { cond, body, .. } => self.check_while(cond, body),
            ExprKind::WhileLet {
                pat,
                scrutinee,
                body,
                ..
            } => self.check_while_let(pat, scrutinee, body),
            ExprKind::For {
                pat, iter, body, ..
            } => self.check_for(pat, iter, body),
            ExprKind::Break { value, .. } => self.check_break(expr, value),
            ExprKind::Continue { .. } => self.check_continue(expr),
            ExprKind::Return(value) => {
                let ret = self.ret_ty.clone();
                match value {
                    Some(v) => {
                        self.check_expr(v, Some(&ret));
                    }
                    None => {
                        if ret != Ty::Unit {
                            self.error(err_span(
                                "E-RUST-TYPE",
                                "type_check",
                                format!(
                                    "mismatched types: expected `{}` because of return type",
                                    ret.display_in(self.prog)
                                ),
                                &expr.span,
                                "return a value of the declared type",
                            ));
                        }
                    }
                }
                self.diverges = true;
                Ty::Never
            }
            ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body,
            } => self.check_closure(
                *is_move,
                params,
                ret_ty.as_ref(),
                body,
                &expr.span,
                expected,
            ),
            ExprKind::MacroCall { name, args } => self.check_macro_call(name, args, expr, expected),
            ExprKind::Error => Ty::Error,
        }
    }
}

// --- containers ---
impl<'a> FnChecker<'a> {
    fn check_tuple(&mut self, elems: &[Expr], expected: Option<&Ty>) -> Ty {
        let elem_expected: Vec<Option<Ty>> = match expected {
            Some(Ty::Tuple(ts)) if ts.len() == elems.len() => {
                ts.iter().cloned().map(Some).collect()
            }
            _ => vec![None; elems.len()],
        };
        let tys: Vec<Ty> = elems
            .iter()
            .enumerate()
            .map(|(i, e)| self.check_expr(e, elem_expected.get(i).and_then(|x| x.as_ref())))
            .collect();
        if tys.is_empty() {
            // Canonicalize the unit expression `()` to `Ty::Unit`.
            Ty::Unit
        } else {
            Ty::Tuple(tys)
        }
    }

    fn check_array(&mut self, elems: &[Expr], expected: Option<&Ty>) -> Ty {
        let elem_expected = match expected {
            Some(Ty::Array { elem, .. }) => Some((**elem).clone()),
            _ => None,
        };
        let mut elem_ty = elem_expected.clone().unwrap_or(Ty::Infer);
        for e in elems {
            let t = self.check_expr(e, elem_expected.as_ref());
            elem_ty = self
                .unify(&t, &elem_ty)
                .unwrap_or_else(|| self.unify_or_report(&elem_ty, &t, &e.span));
        }
        Ty::Array {
            elem: Box::new(elem_ty.resolve_defaults()),
            len: elems.len(),
        }
    }

    fn check_array_repeat(&mut self, elem: &Expr, len: &Expr, expected: Option<&Ty>) -> Ty {
        let elem_expected = match expected {
            Some(Ty::Array { elem, .. }) => Some((**elem).clone()),
            _ => None,
        };
        let t = self.check_expr(elem, elem_expected.as_ref());
        let n = const_eval_int_prog(self.prog, len, &self.module).unwrap_or(0);
        Ty::Array {
            elem: Box::new(t.resolve_defaults()),
            len: usize::try_from(n).unwrap_or(0),
        }
    }
}

// --- control_flow ---
impl<'a> FnChecker<'a> {
    fn check_if(
        &mut self,
        expr: &Expr,
        cond: &Expr,
        then_block: &Block,
        else_branch: &Option<Box<Expr>>,
        expected: Option<&Ty>,
    ) -> Ty {
        let ct = self.check_expr(cond, None);
        self.unify_or_report(&Ty::Bool, &ct, &cond.span);
        let saved = self.diverges;
        self.diverges = false;
        let tt = self.check_block(then_block, expected);
        let then_div = self.diverges;
        self.diverges = false;
        let et = match else_branch {
            Some(e) => {
                let t = self.check_expr(e, expected);
                Some((t, self.diverges))
            }
            None => None,
        };
        let else_div = et.as_ref().map(|(_, d)| *d).unwrap_or(false);
        self.diverges = saved || (then_div && else_branch.is_some() && else_div);
        match (tt, et) {
            (Some(a), Some((b, _))) => {
                if b == Ty::Never {
                    a
                } else if a == Ty::Never {
                    b
                } else {
                    self.unify_or_report(&a, &b, &expr.span)
                }
            }
            (Some(a), None) => {
                if a != Ty::Unit && a != Ty::Never {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "`if` without `else` must have unit type, found `{}`",
                            a.display_in(self.prog)
                        ),
                        &expr.span,
                        "add an `else` branch or make the `if` body return unit",
                    ));
                }
                Ty::Unit
            }
            _ => Ty::Unit,
        }
    }

    fn check_if_let(
        &mut self,
        expr: &Expr,
        pat: &Pattern,
        scrutinee: &Expr,
        then_block: &Block,
        else_branch: &Option<Box<Expr>>,
        expected: Option<&Ty>,
    ) -> Ty {
        let st = self.check_expr(scrutinee, None);
        self.check_pattern_with_scrut_mode(pat, &st);
        let saved = self.diverges;
        self.diverges = false;
        let tt = self.check_block(then_block, expected);
        let then_div = self.diverges;
        self.diverges = false;
        let et = else_branch.as_ref().map(|e| {
            let t = self.check_expr(e, expected);
            (t, self.diverges)
        });
        let else_div = et.as_ref().map(|(_, d)| *d).unwrap_or(false);
        self.diverges = saved || (then_div && else_branch.is_some() && else_div);
        match (tt, et) {
            (Some(a), Some((b, _))) => self.unify_or_report(&a, &b, &expr.span),
            _ => Ty::Unit,
        }
    }

    fn check_loop(&mut self, body: &Block) -> Ty {
        self.loop_depth += 1;
        self.check_block(body, None);
        self.loop_depth -= 1;
        Ty::Never
    }

    fn check_while(&mut self, cond: &Expr, body: &Block) -> Ty {
        let ct = self.check_expr(cond, None);
        self.unify_or_report(&Ty::Bool, &ct, &cond.span);
        self.loop_depth += 1;
        self.check_block(body, None);
        self.loop_depth -= 1;
        Ty::Unit
    }

    fn check_while_let(&mut self, pat: &Pattern, scrutinee: &Expr, body: &Block) -> Ty {
        let st = self.check_expr(scrutinee, None);
        self.check_pattern_with_scrut_mode(pat, &st);
        self.loop_depth += 1;
        self.check_block(body, None);
        self.loop_depth -= 1;
        Ty::Unit
    }

    fn check_for(&mut self, pat: &Pattern, iter: &Expr, body: &Block) -> Ty {
        let it = self.check_expr(iter, None);
        let item_ty = self.iterator_item_ty(&it, &iter.span);
        self.check_pattern_mode(pat, &item_ty, BindMode::Value);
        self.loop_depth += 1;
        self.check_block(body, None);
        self.loop_depth -= 1;
        Ty::Unit
    }

    fn check_break(&mut self, expr: &Expr, value: &Option<Box<Expr>>) -> Ty {
        if self.loop_depth == 0 {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                "`break` outside of a loop",
                &expr.span,
                "use `break` only inside loops",
            ));
        }
        if let Some(v) = value {
            self.check_expr(v, None);
        }
        self.diverges = true;
        Ty::Never
    }

    fn check_continue(&mut self, expr: &Expr) -> Ty {
        if self.loop_depth == 0 {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                "`continue` outside of a loop",
                &expr.span,
                "use `continue` only inside loops",
            ));
        }
        self.diverges = true;
        Ty::Never
    }
}

// --- check_index ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    fn check_index(&mut self, receiver: &Expr, index: &Expr, span: &SourceSpan) -> Ty {
        let rt = self.check_expr(receiver, None);
        // Range indexing: `&s[3..]`, `arr[a..b]`.
        if matches!(index.kind, ExprKind::Range { .. }) {
            let (start, end, _inc) = match &index.kind {
                ExprKind::Range {
                    start,
                    end,
                    inclusive,
                } => (start, end, inclusive),
                _ => unreachable!(),
            };
            if let Some(s) = start {
                self.check_expr(s, None);
            }
            if let Some(e) = end {
                self.check_expr(e, None);
            }
            return match &rt {
                Ty::Ref { inner, mutable, .. }
                    if matches!(inner.as_ref(), Ty::Str) || rt == Ty::String =>
                {
                    let _ = mutable;
                    Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(Ty::Str),
                    }
                }
                Ty::String => Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Str),
                },
                Ty::Ref { inner, mutable, .. } => match inner.as_ref() {
                    Ty::Slice(e) | Ty::Vec(e) => Ty::Ref {
                        mutable: *mutable,
                        lifetime: None,
                        inner: Box::new(Ty::Slice(e.clone())),
                    },
                    Ty::Array { elem, .. } => Ty::Ref {
                        mutable: *mutable,
                        lifetime: None,
                        inner: Box::new(Ty::Slice(elem.clone())),
                    },
                    Ty::Str => Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(Ty::Str),
                    },
                    _ => {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!("cannot slice-index `{}`", rt.display_in(self.prog)),
                            span,
                            "range indexing requires slices, arrays, vectors, or strings",
                        ));
                        Ty::Error
                    }
                },
                Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Slice(e.clone())),
                },
                Ty::Array { elem, .. } => Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Slice(elem.clone())),
                },
                _ => {
                    if !matches!(rt, Ty::Error | Ty::Infer) {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!("cannot slice-index `{}`", rt.display_in(self.prog)),
                            span,
                            "range indexing requires slices, arrays, vectors, or strings",
                        ));
                    }
                    Ty::Error
                }
            };
        }
        let it = self.check_expr(index, None);
        let base = peel_refs_ty(&rt);
        match &base {
            Ty::Array { elem, len } => {
                // Const bounds check.
                if let Some(v) = const_eval_int_prog(self.prog, index, &self.module) {
                    if v < 0 || v >= (*len as i128) {
                        let mut d = err_span(
                            "E-RUST-CONST-BOUNDS",
                            "type_check",
                            format!("index out of bounds: the len is {len} but the index is {v}"),
                            &index.span,
                            "keep constant indices within `0..len`",
                        );
                        d.related.push(RelatedSpan::new(
                            receiver.span.file.clone(),
                            receiver.span.start,
                            receiver.span.end,
                            format!("array of type `[{}; {len}]`", elem.display_in(self.prog)),
                        ));
                        self.error(d);
                    }
                }
                if !it.is_int() && !matches!(it, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        "slice indices must be integers",
                        &index.span,
                        "use an integer index",
                    ));
                }
                (**elem).clone()
            }
            Ty::Slice(e) | Ty::Vec(e) => (**e).clone(),
            Ty::BTreeMap(k, v) | Ty::HashMap(k, v) => {
                self.unify_or_report(k, &it, &index.span);
                (**v).clone()
            }
            _ => {
                if !matches!(base, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("cannot index into `{}`", rt.display_in(self.prog)),
                        span,
                        "indexing requires arrays, slices, vectors, or maps",
                    ));
                }
                Ty::Error
            }
        }
    }

    fn check_try(&mut self, inner: &Expr, span: &SourceSpan) -> Ty {
        let it = self.check_expr(inner, None);
        let ret = self.ret_ty.clone();
        match &it {
            Ty::Option(t) => match &ret {
                Ty::Option(_) => (**t).clone(),
                _ => {
                    let mut d = err_span(
                        "E-RUST-TRY-TYPE",
                        "type_check",
                        format!(
                            "the `?` operator can only be used on `Option` in a function returning `Option` (this function returns `{}`)",
                            ret.display_in(self.prog)
                        ),
                        span,
                        "change the function return type to `Option` or handle the `None` case explicitly",
                    );
                    if let Some(rs) = &self.fdef().ret_span {
                        d.related.push(RelatedSpan::new(
                            rs.file.clone(),
                            rs.start,
                            rs.end,
                            format!("this function returns `{}`", ret.display_in(self.prog)),
                        ));
                    }
                    self.error(d);
                    (**t).clone()
                }
            },
            Ty::Result(t, e) => match &ret {
                Ty::Result(_, re) => {
                    let compatible = re.strip_lifetimes() == e.strip_lifetimes()
                        || self.prog.implements_trait_name(e, "Into")
                        || e.strip_lifetimes() == Ty::String
                        || matches!(re.strip_lifetimes(), Ty::String);
                    if !compatible {
                        let mut d = err_span(
                            "E-RUST-TRY-TYPE",
                            "type_check",
                            format!(
                                "the `?` operator cannot convert `{}` into the function error type `{}`",
                                e.display_in(self.prog),
                                re.display_in(self.prog)
                            ),
                            span,
                            "convert the error with `.map_err(...)` or change the function return type",
                        );
                        if let Some(rs) = &self.fdef().ret_span {
                            d.related.push(RelatedSpan::new(
                                rs.file.clone(),
                                rs.start,
                                rs.end,
                                format!("this function returns `{}`", ret.display_in(self.prog)),
                            ));
                        }
                        self.error(d);
                    }
                    (**t).clone()
                }
                _ => {
                    let mut d = err_span(
                        "E-RUST-TRY-TYPE",
                        "type_check",
                        format!(
                            "the `?` operator can only be used on `Result` in a function returning `Result` (this function returns `{}`)",
                            ret.display_in(self.prog)
                        ),
                        span,
                        "change the function return type to `Result` or handle the error explicitly",
                    );
                    if let Some(rs) = &self.fdef().ret_span {
                        d.related.push(RelatedSpan::new(
                            rs.file.clone(),
                            rs.start,
                            rs.end,
                            format!("this function returns `{}`", ret.display_in(self.prog)),
                        ));
                    }
                    self.error(d);
                    (**t).clone()
                }
            },
            _ => {
                if !matches!(it, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TRY-TYPE",
                        "type_check",
                        format!(
                            "the `?` operator requires `Option` or `Result`, found `{}`",
                            it.display_in(self.prog)
                        ),
                        span,
                        "apply `?` only to `Option` or `Result` values",
                    ));
                }
                Ty::Error
            }
        }
    }

    fn check_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        _span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        let st = self.check_expr(scrutinee, None);
        // Exhaustiveness matrix + unreachable arms (skip in silent instantiation rechecks).
        if !self.silent {
            check_match_exhaustiveness(self.prog, &st, &scrutinee.span, arms, self.bag);
        }
        let mut result: Option<Ty> = expected.cloned();
        let mut all_div = !arms.is_empty();
        for arm in arms {
            let saved = self.diverges;
            self.diverges = false;
            self.push_scope();
            self.check_pattern_with_scrut_mode(&arm.pat, &st);
            if let Some(g) = &arm.guard {
                let gt = self.check_expr(g, None);
                self.unify_or_report(&Ty::Bool, &gt, &g.span);
            }
            let bt = self.check_expr(&arm.body, result.as_ref());
            let arm_div = self.diverges || bt == Ty::Never;
            all_div &= arm_div;
            result = Some(match (&result, &bt) {
                (Some(r), Ty::Never) => r.clone(),
                (Some(r), t) => self.unify_or_report(&r.clone(), t, &arm.body.span),
                (None, t) => t.clone(),
            });
            self.pop_scope();
            self.diverges = saved;
        }
        if all_div {
            self.diverges = true;
        }
        result.unwrap_or(Ty::Unit)
    }
}

// --- check_macro_call ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Built-in macros
    // ------------------------------------------------------------------

    fn check_macro_call(
        &mut self,
        name: &str,
        args: &[super::lexer::Token],
        expr: &Expr,
        expected: Option<&Ty>,
    ) -> Ty {
        let file = expr.span.file.clone();
        match name {
            "println" | "print" | "eprintln" | "eprint" | "format" | "panic" => {
                let parsed = super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                for (i, a) in parsed.iter().enumerate() {
                    self.check_expr(a, None);
                    let _ = i;
                }
                // Verify the format string literal is present and a string.
                if let Some(first) = parsed.first() {
                    if name != "panic" || parsed.len() > 1 {
                        if !matches!(first.kind, ExprKind::Lit(LitExpr::Str(_))) {
                            self.error(err_span(
                                "E-RUST-MACRO-EXPAND",
                                "preprocess",
                                format!("`{name}!` requires a string literal as its format string"),
                                &expr.span,
                                "pass a string literal as the first argument",
                            ));
                        } else {
                            self.check_format_args(first, &parsed[1..], &expr.span);
                        }
                    }
                } else if name != "panic" {
                    self.error(err_span(
                        "E-RUST-MACRO-EXPAND",
                        "preprocess",
                        format!("`{name}!` requires at least a format string argument"),
                        &expr.span,
                        "pass a format string literal",
                    ));
                }
                match name {
                    "format" => Ty::String,
                    "panic" => {
                        self.diverges = true;
                        Ty::Never
                    }
                    _ => Ty::Unit,
                }
            }
            "vec" => {
                let parsed =
                    super::parser::parse_vec_macro_args(&file, args, self.limits(), self.bag_mut());
                let elem_expected = match expected {
                    Some(Ty::Vec(e)) => Some((**e).clone()),
                    Some(Ty::Ref { inner, .. }) => match inner.as_ref() {
                        Ty::Slice(e) => Some((**e).clone()),
                        _ => None,
                    },
                    _ => None,
                };
                match parsed {
                    super::parser::VecMacroArgs::Elements(elems) => {
                        let mut elem_ty = elem_expected.clone().unwrap_or(Ty::Infer);
                        for e in &elems {
                            let t = self.check_expr(e, elem_expected.as_ref());
                            elem_ty = self.unify_or_report_origin(&elem_ty, &t, &e.span, &e.origin);
                        }
                        Ty::Vec(Box::new(elem_ty.resolve_defaults()))
                    }
                    super::parser::VecMacroArgs::Repeat { elem, count } => {
                        let t = self.check_expr(&elem, elem_expected.as_ref());
                        self.check_expr(&count, None);
                        Ty::Vec(Box::new(t.resolve_defaults()))
                    }
                }
            }
            "assert" => {
                let parsed = super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                if let Some(cond) = parsed.first() {
                    let t = self.check_expr(cond, None);
                    self.unify_or_report(&Ty::Bool, &t, &cond.span);
                }
                for extra in parsed.iter().skip(1) {
                    self.check_expr(extra, None);
                }
                Ty::Unit
            }
            "assert_eq" | "assert_ne" => {
                let parsed = super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                if parsed.len() >= 2 {
                    let lt = self.check_expr(&parsed[0], None);
                    let rt = self.check_expr(&parsed[1], Some(&lt));
                    self.unify_or_report(&lt, &rt, &parsed[1].span);
                }
                for extra in parsed.iter().skip(2) {
                    self.check_expr(extra, None);
                }
                Ty::Unit
            }
            "matches" => {
                let parsed = super::parser::parse_matches_macro_args(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                if let Some((scrut, pat, guard)) = parsed {
                    let st = self.check_expr(&scrut, None);
                    self.check_pattern_with_scrut_mode(&pat, &st);
                    if let Some(g) = guard {
                        let gt = self.check_expr(&g, None);
                        self.unify_or_report(&Ty::Bool, &gt, &g.span);
                    }
                }
                Ty::Bool
            }
            "unreachable" | "todo" => {
                let parsed = super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                for a in &parsed {
                    self.check_expr(a, None);
                }
                self.diverges = true;
                Ty::Never
            }
            "dbg" => {
                let parsed = super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                parsed
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Unit)
            }
            "concat" | "stringify" | "env" | "option_env" | "include_str" | "include_bytes"
            | "line" | "column" | "file" | "cfg" | "write" | "writeln" => {
                self.error(unsupported_diag(
                    &expr.span,
                    name,
                    "this built-in macro is outside the supported deterministic macro subset",
                ));
                Ty::Error
            }
            _ => {
                self.error(err_span(
                    "E-RUST-MACRO-EXPAND",
                    "preprocess",
                    format!("cannot find macro `{name}!` in this scope"),
                    &expr.span,
                    "define the macro with `macro_rules!` or use a supported built-in macro",
                ));
                Ty::Error
            }
        }
    }

    /// Validates `{}` / `{:?}` argument count and Display/Debug trait requirements.
    fn check_format_args(&mut self, fmt_expr: &Expr, args: &[Expr], _span: &SourceSpan) {
        let ExprKind::Lit(LitExpr::Str(fmt)) = &fmt_expr.kind else {
            return;
        };
        let arg_tys: Vec<Ty> = args
            .iter()
            .map(|a| self.expr_ty(&a.span).unwrap_or(Ty::Infer))
            .collect();
        let mut needed = 0usize;
        let mut debug_flags: Vec<bool> = Vec::new();
        let bytes = fmt.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    i += 2;
                    continue;
                }
                let mut j = i + 1;
                let mut is_debug = false;
                while j < bytes.len() && bytes[j] != b'}' {
                    if bytes[j] == b':' && j + 1 < bytes.len() && bytes[j + 1] == b'?' {
                        is_debug = true;
                    }
                    j += 1;
                }
                needed += 1;
                debug_flags.push(is_debug);
                i = j + 1;
            } else if bytes[i] == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                i += 2;
            } else {
                i += 1;
            }
        }
        for (idx, is_debug) in debug_flags.iter().enumerate() {
            if let Some(ty) = arg_tys.get(idx) {
                let trait_name = if *is_debug { "Debug" } else { "Display" };
                let base = peel_refs_ty(ty);
                if !self.prog.implements_trait_name(&base, trait_name)
                    && !matches!(base, Ty::Infer | Ty::Error | Ty::IntVar)
                {
                    self.error(err_span(
                        "E-RUST-TRAIT-BOUND",
                        "type_check",
                        format!(
                            "`{}` doesn't implement `{trait_name}`",
                            base.display_in(self.prog)
                        ),
                        &args[idx].span,
                        format!(
                            "implement or derive `{trait_name}` for `{}`",
                            base.display_in(self.prog)
                        ),
                    ));
                }
            }
        }
        if needed != args.len() {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!(
                    "format string references {} argument(s) but {} were supplied",
                    needed,
                    args.len()
                ),
                &fmt_expr.span,
                "match the number of `{}` placeholders and arguments",
            ));
        }
    }
}

// --- check_method_call ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Method calls
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn check_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        turbofish: &[GenericArg],
        args: &[Expr],
        method_span: &SourceSpan,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        let rt = self.check_expr(receiver, None);
        let base = peel_refs_ty(&rt);
        // Built-in receiver families.
        if let Some(res) = self.try_builtin_method(
            &rt,
            &base,
            receiver,
            method,
            turbofish,
            args,
            method_span,
            span,
            expected,
        ) {
            return res;
        }
        // Inherent impl methods.
        if let Some((fid, is_trait)) = self.find_method_on_ty(&base, method) {
            let _ = is_trait;
            return self.check_resolved_method_call(fid, rt, receiver, args, method_span, span);
        }
        // Trait methods via any impl.
        if let Some(fid) = self.find_trait_method_on_ty(&base, method) {
            return self.check_resolved_method_call(fid, rt, receiver, args, method_span, span);
        }
        // Trait default-method fallback: impl exists, method comes from trait (default body).
        if let Some((tid, msig)) = self.find_trait_default_on_ty(&base, method) {
            for a in args {
                self.check_expr(a, None);
            }
            self.record_call(
                span,
                Callee::TraitMethod {
                    trait_id: tid,
                    method: method.to_owned(),
                    recv: base.clone(),
                },
            );
            return msig.ret_ty.clone();
        }
        // TypeParam receiver: resolve through bounds.
        if let Ty::TypeParam(name) = &base {
            if let Some((tid, mname)) = self.bound_trait_method(name, method) {
                for a in args {
                    self.check_expr(a, None);
                }
                let tdef = &self.prog.traits[tid];
                let msig = tdef.methods.iter().find(|m| m.name == mname).unwrap();
                self.record_call(
                    span,
                    Callee::TraitMethod {
                        trait_id: tid,
                        method: mname.clone(),
                        recv: base.clone(),
                    },
                );
                return msig.ret_ty.clone();
            }
        }
        // Dyn trait receiver (also through `Box<dyn Trait>` / `&Box<dyn Trait>`).
        let dyn_inner = match &base {
            Ty::DynTrait { trait_id, .. } => Some(*trait_id),
            Ty::Box(inner) | Ty::Rc(inner) => match inner.as_ref() {
                Ty::DynTrait { trait_id, .. } => Some(*trait_id),
                _ => None,
            },
            _ => None,
        };
        if let Some(trait_id) = dyn_inner {
            if let Some(msig) = self.trait_method_lookup(trait_id, method) {
                for a in args {
                    self.check_expr(a, None);
                }
                self.record_call(
                    span,
                    Callee::DynDispatch {
                        trait_id,
                        method: method.to_owned(),
                    },
                );
                return msig.ret_ty.clone();
            }
        }
        if matches!(base, Ty::Error | Ty::Infer) {
            for a in args {
                self.check_expr(a, None);
            }
            return Ty::Error;
        }
        let _ = method_span;
        self.error(err_span(
            "E-RUST-BIND",
            "type_check",
            format!(
                "no method named `{method}` found for type `{}`",
                rt.display_in(self.prog)
            ),
            method_span,
            "check the method name or import the trait that provides it",
        ));
        for a in args {
            self.check_expr(a, None);
        }
        Ty::Error
    }

    fn check_resolved_method_call(
        &mut self,
        fid: FnId,
        receiver_ty: Ty,
        receiver: &Expr,
        args: &[Expr],
        _method_span: &SourceSpan,
        span: &SourceSpan,
    ) -> Ty {
        let fdef = self.prog.fns[fid].clone();
        // Self param typing: receiver must match (autoref handled at lowering).
        let self_decl = fdef.param_tys.first().cloned().unwrap_or(Ty::Error);
        let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
        // Bind impl-level and fn-level type params from receiver.
        if let Some(st) = &fdef.owner_self_ty {
            super::types::collect_type_bindings(
                st,
                &peel_refs_ty(&receiver_ty),
                &fdef.type_params,
                &mut subst_map,
            );
            if let Some(imp) = fdef.owner_impl.and_then(|i| self.prog.impls.get(i)) {
                let imp_params = imp.type_params.clone();
                super::types::collect_type_bindings(
                    st,
                    &peel_refs_ty(&receiver_ty),
                    &imp_params,
                    &mut subst_map,
                );
            }
        }
        let want_self = self_decl.subst(&subst_map);
        // Check receiver compatibility (deref/autoref coercions allowed).
        let recv_matches = self.unify(&receiver_ty, &want_self).is_some()
            || self
                .unify(
                    &Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(receiver_ty.clone()),
                    },
                    &want_self,
                )
                .is_some()
            || self
                .unify(
                    &Ty::Ref {
                        mutable: true,
                        lifetime: None,
                        inner: Box::new(receiver_ty.clone()),
                    },
                    &want_self,
                )
                .is_some()
            || can_coerce(self.prog, &receiver_ty, &want_self);
        if !recv_matches && !matches!(receiver_ty, Ty::Error) {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!(
                    "mismatched receiver type: expected `{}`, found `{}`",
                    want_self.display_in(self.prog),
                    receiver_ty.display_in(self.prog)
                ),
                &receiver.span,
                "adjust the receiver with `&`, `&mut`, or an explicit dereference",
            ));
        }
        // Args.
        let self_offset = usize::from(fdef.has_self);
        for (i, a) in args.iter().enumerate() {
            let pi = i + self_offset;
            if let Some(d) = fdef.param_tys.get(pi) {
                let d = d.subst(&subst_map);
                let got = self.check_expr(a, Some(&d));
                collect_infer_bindings(&d, &got, &fdef.type_params, &mut subst_map);
            } else {
                self.check_expr(a, None);
            }
        }
        let type_args: Vec<Ty> = fdef
            .type_params
            .iter()
            .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
            .collect();
        self.check_trait_bounds(&fdef, &type_args, span, span);
        let mut fn_subst = make_subst(&fdef.type_params, &type_args);
        if let Some(st) = &fdef.owner_self_ty {
            fn_subst.insert("Self".to_owned(), st.clone());
        }
        let ret = fdef.ret_ty.subst(&fn_subst);
        self.record_call(
            span,
            Callee::Fn {
                id: fid,
                args: type_args,
            },
        );
        ret
    }
}

// --- check_path_expr ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Paths & calls
    // ------------------------------------------------------------------

    fn check_path_expr(
        &mut self,
        segments: &[PathSegment],
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        let names: Vec<String> = segments.iter().map(|s| s.name.clone()).collect();
        // Local variable.
        if names.len() == 1 {
            let name = &names[0];
            if let Some(id) = self.lookup_local(name) {
                self.mark_read(id);
                self.path_refs.push((span_key(span), id));
                return self.locals[id].1.ty.clone();
            }
            match name.as_str() {
                "true" | "false" => return Ty::Bool,
                "None" => {
                    let inner = match expected {
                        Some(Ty::Option(t)) => (**t).clone(),
                        _ => Ty::Infer,
                    };
                    self.record_call(span, Callee::Builtin(BuiltinMethod::NoneCtor));
                    return Ty::Option(Box::new(inner));
                }
                _ => {}
            }
        }
        let res = self.lookup_value_path(&names, span);
        match res {
            ValueRes::Fn(fid, _) => {
                let fdef = &self.prog.fns[fid];
                let ty = Ty::FnPtr {
                    params: fdef
                        .param_tys
                        .iter()
                        .map(|t| t.subst(&self.subst))
                        .collect(),
                    ret: Box::new(fdef.ret_ty.subst(&self.subst)),
                };
                self.record_call(
                    span,
                    Callee::Fn {
                        id: fid,
                        args: Vec::new(),
                    },
                );
                ty
            }
            ValueRes::VariantCtor(eid, vi) => {
                let args = match expected {
                    Some(Ty::Enum { args, .. }) => args.clone(),
                    _ => vec![Ty::Infer; self.prog.enums[eid].type_params.len()],
                };
                self.record_call(
                    span,
                    Callee::VariantCtor {
                        enum_id: eid,
                        variant_idx: vi,
                    },
                );
                Ty::Enum { id: eid, args }
            }
            ValueRes::OptionSome => unreachable!("Some is a call, handled in check_call"),
            ValueRes::OptionNone => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::NoneCtor));
                Ty::Option(Box::new(Ty::Infer))
            }
            ValueRes::StructCtor(sid) => {
                let sdef = &self.prog.structs[sid];
                let args = match expected {
                    Some(Ty::Struct { args, .. }) => args.clone(),
                    _ => vec![Ty::Infer; sdef.type_params.len()],
                };
                self.record_call(span, Callee::StructCtor { struct_id: sid });
                Ty::Struct { id: sid, args }
            }
            ValueRes::UnitStruct(sid) => {
                let sdef = &self.prog.structs[sid];
                Ty::Struct {
                    id: sid,
                    args: vec![Ty::Infer; sdef.type_params.len()],
                }
            }
            ValueRes::Const(cid) => self.prog.consts[cid].ty.clone(),
            ValueRes::Builtin(_) => Ty::Error,
            ValueRes::Module(_) => {
                self.error(err_span(
                    "E-RUST-TYPE",
                    "type_check",
                    format!("expected value, found module `{}`", names.join("::")),
                    span,
                    "modules are not values",
                ));
                Ty::Error
            }
            ValueRes::ResultOk | ValueRes::ResultErr => unreachable!("handled in check_call"),
            ValueRes::NotFound => {
                self.bind_err_here(span, &names.join("::"));
                Ty::Error
            }
        }
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        // Path callee: fns, variant ctors, struct ctors, assoc fns.
        if let ExprKind::Path { segments } = &callee.kind {
            let names: Vec<String> = segments.iter().map(|s| s.name.clone()).collect();
            if names.len() == 1 {
                if let Some(id) = self.lookup_local(&names[0]) {
                    self.mark_read(id);
                    let ty = self.locals[id].1.ty.clone();
                    return self.check_closure_call(callee, &ty, args, span);
                }
                match names[0].as_str() {
                    "Some" => {
                        let inner = match expected {
                            Some(Ty::Option(t)) => Some((**t).clone()),
                            _ => None,
                        };
                        let t = args
                            .first()
                            .map(|a| self.check_expr(a, inner.as_ref()))
                            .unwrap_or(Ty::Error);
                        self.record_call(span, Callee::Builtin(BuiltinMethod::SomeCtor));
                        return Ty::Option(Box::new(t));
                    }
                    "Ok" => {
                        let (wt, we) = match expected {
                            Some(Ty::Result(t, e)) => (Some((**t).clone()), Some((**e).clone())),
                            _ => (None, None),
                        };
                        let _ = we;
                        let t = args
                            .first()
                            .map(|a| self.check_expr(a, wt.as_ref()))
                            .unwrap_or(Ty::Error);
                        self.record_call(span, Callee::Builtin(BuiltinMethod::OkCtor));
                        return Ty::Result(Box::new(t), Box::new(we.unwrap_or(Ty::Infer)));
                    }
                    "Err" => {
                        let (wt, we) = match expected {
                            Some(Ty::Result(t, e)) => (Some((**t).clone()), Some((**e).clone())),
                            _ => (None, None),
                        };
                        let _ = wt;
                        let t = args
                            .first()
                            .map(|a| self.check_expr(a, we.as_ref()))
                            .unwrap_or(Ty::Error);
                        self.record_call(span, Callee::Builtin(BuiltinMethod::ErrCtor));
                        return Ty::Result(Box::new(wt.unwrap_or(Ty::Infer)), Box::new(t));
                    }
                    _ => {}
                }
            }
            let res = self.lookup_value_path(&names, &callee.span);
            match res {
                ValueRes::Fn(fid, _) => {
                    return self.check_fn_call(fid, args, span, &callee.span, expected);
                }
                ValueRes::VariantCtor(eid, vi) => {
                    let edef = &self.prog.enums[eid];
                    let n_params = edef.type_params.len();
                    let vdef = &edef.variants[vi];
                    let field_tys: Vec<Ty> = vdef.fields.iter().map(|(_, t)| t.clone()).collect();
                    let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
                    if let Some(Ty::Enum { args, .. }) = expected {
                        for (p, a) in edef.type_params.iter().zip(args) {
                            subst_map.insert(p.clone(), a.clone());
                        }
                    }
                    for (i, fty) in field_tys.iter().enumerate() {
                        let expected_f = fty.subst(&subst_map);
                        if let Some(arg) = args.get(i) {
                            let got = self.check_expr(arg, Some(&expected_f));
                            collect_infer_bindings(
                                &expected_f,
                                &got,
                                &edef.type_params,
                                &mut subst_map,
                            );
                        }
                    }
                    let final_args: Vec<Ty> = edef
                        .type_params
                        .iter()
                        .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
                        .collect();
                    let _ = n_params;
                    self.record_call(
                        span,
                        Callee::VariantCtor {
                            enum_id: eid,
                            variant_idx: vi,
                        },
                    );
                    return Ty::Enum {
                        id: eid,
                        args: final_args,
                    };
                }
                ValueRes::StructCtor(sid) => {
                    let sdef = &self.prog.structs[sid];
                    let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
                    if let Some(Ty::Struct { args, .. }) = expected {
                        for (p, a) in sdef.type_params.iter().zip(args) {
                            subst_map.insert(p.clone(), a.clone());
                        }
                    }
                    for (i, fi) in sdef.fields.iter().enumerate() {
                        let expected_f = fi.ty.subst(&subst_map);
                        if let Some(arg) = args.get(i) {
                            let got = self.check_expr(arg, Some(&expected_f));
                            collect_infer_bindings(
                                &expected_f,
                                &got,
                                &sdef.type_params,
                                &mut subst_map,
                            );
                        }
                    }
                    let final_args: Vec<Ty> = sdef
                        .type_params
                        .iter()
                        .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
                        .collect();
                    self.record_call(span, Callee::StructCtor { struct_id: sid });
                    return Ty::Struct {
                        id: sid,
                        args: final_args,
                    };
                }
                ValueRes::Builtin(b) => {
                    return self.check_builtin_assoc_call(b, args, span, expected, &callee.span);
                }
                ValueRes::OptionSome | ValueRes::ResultOk | ValueRes::ResultErr => {
                    // Qualified `Option::Some(..)` etc.
                    let t = args
                        .first()
                        .map(|a| self.check_expr(a, None))
                        .unwrap_or(Ty::Error);
                    match res {
                        ValueRes::OptionSome => {
                            self.record_call(span, Callee::Builtin(BuiltinMethod::SomeCtor));
                            return Ty::Option(Box::new(t));
                        }
                        ValueRes::ResultOk => {
                            self.record_call(span, Callee::Builtin(BuiltinMethod::OkCtor));
                            return Ty::Result(Box::new(t), Box::new(Ty::Infer));
                        }
                        _ => {
                            self.record_call(span, Callee::Builtin(BuiltinMethod::ErrCtor));
                            return Ty::Result(Box::new(Ty::Infer), Box::new(t));
                        }
                    }
                }
                _ => {}
            }
            // Fall through: unknown callee.
            self.bind_err_here(&callee.span, &names.join("::"));
            for a in args {
                self.check_expr(a, None);
            }
            return Ty::Error;
        }
        // Non-path callee: closure/fn-ptr value.
        let ct = self.check_expr(callee, None);
        self.check_closure_call(callee, &ct, args, span)
    }
}

// --- check_pattern_mode ---
impl<'a> FnChecker<'a> {
    fn check_pattern_mode(&mut self, pat: &Pattern, scrut_ty: &Ty, mode: BindMode) {
        let base_ty = scrut_ty.subst(&self.subst);
        match &pat.kind {
            PatternKind::Wildcard | PatternKind::Rest => {}
            PatternKind::Lit(lit) => {
                let lt = lit_type(lit);
                self.unify_or_report(&base_ty, &lt, &pat.span);
            }
            PatternKind::Range { start, end, .. } => {
                for l in [start, end].into_iter().flatten() {
                    let lt = lit_type(l);
                    self.unify_or_report(&base_ty, &lt, &pat.span);
                }
            }
            PatternKind::Ref { mutable, inner } => {
                let inner_ty = match &base_ty {
                    Ty::Ref { inner, .. } => (**inner).clone(),
                    _ => Ty::Infer,
                };
                let mode2 = if *mutable {
                    BindMode::RefMut
                } else {
                    BindMode::Ref
                };
                self.check_pattern_mode(inner, &inner_ty, mode2);
            }
            PatternKind::Binding {
                by_ref,
                mutable,
                mut_span,
                name,
                subpat,
            } => {
                if name != "_" {
                    let bind_ty = match (by_ref, &mode) {
                        (true, _) => Ty::Ref {
                            mutable: *mutable,
                            lifetime: None,
                            inner: Box::new(base_ty.clone()),
                        },
                        (_, BindMode::Ref) => Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new(base_ty.clone()),
                        },
                        (_, BindMode::RefMut) => Ty::Ref {
                            mutable: true,
                            lifetime: None,
                            inner: Box::new(base_ty.clone()),
                        },
                        (_, BindMode::Value) => base_ty.clone(),
                    };
                    self.out
                        .bind_types
                        .insert(span_key(&pat.span), bind_ty.clone());
                    let mutable_flag = *mutable || matches!(mode, BindMode::RefMut);
                    self.declare(
                        name,
                        LocalInfo {
                            ty: bind_ty,
                            mutable: mutable_flag,
                            decl_span: pat.span.clone(),
                            ever_read: false,
                            ever_mutated: false,
                            mut_span: mut_span.clone(),
                            init_span: None,
                        },
                    );
                }
                if let Some(sub) = subpat {
                    self.check_pattern_mode(sub, &base_ty, mode);
                }
            }
            PatternKind::Tuple(pats) => {
                let elem_tys = match &base_ty {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => vec![Ty::Infer; pats.len()],
                };
                if elem_tys.len() != pats.len() && !matches!(base_ty, Ty::Infer | Ty::Error) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "tuple pattern arity mismatch: expected {} elements",
                            elem_tys.len()
                        ),
                        &pat.span,
                        "match the tuple arity in the pattern",
                    ));
                }
                for (i, sp) in pats.iter().enumerate() {
                    let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
                    self.check_pattern_mode(sp, &ety, mode);
                }
            }
            PatternKind::Slice(pats) => {
                let elem = match &base_ty {
                    Ty::Slice(e) | Ty::Vec(e) => (**e).clone(),
                    Ty::Array { elem, .. } => (**elem).clone(),
                    _ => Ty::Infer,
                };
                for sp in pats {
                    self.check_pattern_mode(sp, &elem, mode);
                }
            }
            PatternKind::Or(alts) => {
                // Bindings must be consistent; check each alternative.
                for a in alts {
                    self.check_pattern_mode(a, &base_ty, mode);
                }
            }
            PatternKind::Path(segs) => {
                self.check_ctor_pattern(pat, segs, &base_ty, mode, &[], false);
            }
            PatternKind::TupleStruct { path, fields } => {
                self.check_ctor_pattern(pat, path, &base_ty, mode, fields, false);
            }
            PatternKind::Struct {
                path,
                fields,
                has_rest,
            } => {
                self.check_struct_pattern(pat, path, fields, *has_rest, &base_ty, mode);
            }
        }
    }

    fn check_ctor_pattern(
        &mut self,
        pat: &Pattern,
        segs: &[String],
        scrut_ty: &Ty,
        mode: BindMode,
        fields: &[Pattern],
        _is_struct: bool,
    ) {
        // Match ergonomics: peel reference layers off the scrutinee, downgrading
        // the default binding mode (value -> ref -> ref mut).
        let mut scrut_peeled = scrut_ty.clone();
        let mut mode = mode;
        while let Ty::Ref { inner, mutable, .. } = scrut_peeled.clone() {
            scrut_peeled = (*inner).clone();
            mode = match (mode, mutable) {
                (BindMode::Value, true) => BindMode::RefMut,
                (BindMode::Value, false) => BindMode::Ref,
                (BindMode::Ref, true) => BindMode::RefMut,
                (m, _) => m,
            };
        }
        let scrut_ty = &scrut_peeled;
        let last = segs.last().map(String::as_str).unwrap_or("");
        // Option / Result prelude ctors.
        match (last, scrut_ty) {
            ("None", Ty::Option(_)) => return,
            ("Some", Ty::Option(inner)) => {
                if let Some(f) = fields.first() {
                    self.check_pattern_mode(f, inner, mode);
                }
                return;
            }
            ("Ok", Ty::Result(ok, _)) => {
                if let Some(f) = fields.first() {
                    self.check_pattern_mode(f, ok, mode);
                }
                return;
            }
            ("Err", Ty::Result(_, err)) => {
                if let Some(f) = fields.first() {
                    self.check_pattern_mode(f, err, mode);
                }
                return;
            }
            _ => {}
        }
        // Enum variant ctor.
        if let Ty::Enum { id, args } = scrut_ty {
            let edef = &self.prog.enums[*id];
            if let Some(vdef) = edef.variants.iter().find(|v| v.name == last) {
                let subst = make_subst(&edef.type_params, args);
                if vdef.is_struct {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("`{last}` is a struct variant and must be matched with `{{ .. }}`"),
                        &pat.span,
                        "use a struct pattern for struct variants",
                    ));
                    return;
                }
                if vdef.fields.len() != fields.len() && !vdef.fields.is_empty() {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "pattern has {} fields but variant `{last}` has {}",
                            fields.len(),
                            vdef.fields.len()
                        ),
                        &pat.span,
                        "match the variant field count",
                    ));
                }
                for (i, f) in fields.iter().enumerate() {
                    if let Some((_, fty)) = vdef.fields.get(i) {
                        let fty = fty.subst(&subst);
                        self.check_pattern_mode(f, &fty, mode);
                    }
                }
                return;
            }
        }
        // Tuple struct ctor / unit struct / const.
        let res = self.lookup_value_path(segs, &pat.span);
        match res {
            ValueRes::StructCtor(sid) => {
                let sdef = &self.prog.structs[sid];
                let subst = make_subst(&sdef.type_params, &generic_args_of(scrut_ty));
                for (i, f) in fields.iter().enumerate() {
                    if let Some(fi) = sdef.fields.get(i) {
                        let fty = fi.ty.subst(&subst);
                        self.check_pattern_mode(f, &fty, mode);
                    }
                }
            }
            ValueRes::UnitStruct(_) | ValueRes::Const(_) | ValueRes::OptionNone => {}
            _ => {
                // Single-segment lowercase paths are variable bindings in Rust patterns.
                if segs.len() == 1 {
                    let name = &segs[0];
                    if name.chars().next().is_some_and(|c| c.is_lowercase()) {
                        self.out
                            .bind_types
                            .insert(span_key(&pat.span), scrut_ty.clone());
                        self.declare(
                            name,
                            LocalInfo {
                                ty: scrut_ty.clone(),
                                mutable: matches!(mode, BindMode::RefMut),
                                decl_span: pat.span.clone(),
                                ever_read: false,
                                ever_mutated: false,
                                mut_span: None,
                                init_span: None,
                            },
                        );
                        return;
                    }
                }
                if !matches!(res, ValueRes::NotFound) {
                    return;
                }
                if segs.len() > 1 {
                    self.bind_err_here(&pat.span, &segs.join("::"));
                }
            }
        }
    }
}

// --- check_pattern_with_scrut_mode ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    /// Pattern check with match-ergonomics: scrutinee `&T` switches bindings to ref mode.
    fn check_pattern_with_scrut_mode(&mut self, pat: &Pattern, scrut_ty: &Ty) {
        let (inner, mode) = match scrut_ty {
            Ty::Ref { inner, mutable, .. } => (
                (**inner).clone(),
                if *mutable {
                    BindMode::RefMut
                } else {
                    BindMode::Ref
                },
            ),
            _ => (scrut_ty.clone(), BindMode::Value),
        };
        self.check_pattern_mode(pat, &inner, mode);
    }

    fn check_closure(
        &mut self,
        is_move: bool,
        params: &[(Pattern, Option<TypeExpr>, SourceSpan)],
        ret_ty: Option<&TypeExpr>,
        body: &Expr,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        // Expected closure signature from context (iterator adapters supply it).
        let (exp_params, exp_ret) = match expected {
            Some(Ty::Closure { params, ret, .. }) | Some(Ty::FnPtr { params, ret }) => {
                (params.clone(), Some((**ret).clone()))
            }
            _ => (Vec::new(), None),
        };
        self.push_scope();
        let mut param_tys = Vec::new();
        for (i, (pat, ann, pspan)) in params.iter().enumerate() {
            let ty = if let Some(ann) = ann {
                resolve_type_pub_of(self, ann)
            } else {
                exp_params.get(i).cloned().unwrap_or(Ty::Infer)
            };
            let _ = pspan;
            self.check_pattern_mode(pat, &ty, BindMode::Value);
            param_tys.push(ty);
        }
        let declared_ret = ret_ty.map(|t| resolve_type_pub_of(self, t));
        let body_ret_expected = declared_ret.clone().or(exp_ret);
        let bt = self.check_expr(body, body_ret_expected.as_ref());
        let ret = declared_ret.unwrap_or(bt);
        self.pop_scope();
        let _ = span;
        Ty::Closure {
            params: param_tys,
            ret: Box::new(ret),
            is_move,
        }
    }

    /// Iterator item type for `for` loops (IntoIterator on ranges, slices, vecs, iters).
    fn iterator_item_ty(&mut self, it: &Ty, span: &SourceSpan) -> Ty {
        match it {
            Ty::Range { elem, .. } => (**elem).clone(),
            Ty::Iter { item, .. } => (**item).clone(),
            Ty::Vec(e) => (**e).clone(),
            Ty::Ref { inner, mutable, .. } => match inner.as_ref() {
                Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new((**e).clone()),
                },
                Ty::Array { elem, .. } => Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new((**elem).clone()),
                },
                _ => {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("`{}` is not iterable", it.display_in(self.prog)),
                        span,
                        "iterate over ranges, slices, vectors, maps, or iterators",
                    ));
                    Ty::Error
                }
            },
            Ty::Array { elem, .. } => (**elem).clone(),
            _ => {
                if !matches!(it, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("`{}` is not iterable", it.display_in(self.prog)),
                        span,
                        "iterate over ranges, slices, vectors, maps, or iterators",
                    ));
                }
                Ty::Error
            }
        }
    }

    // ------------------------------------------------------------------
    // Struct literals
    // ------------------------------------------------------------------

    fn check_struct_lit(
        &mut self,
        path: &[String],
        fields: &[(String, Expr, SourceSpan)],
        base: Option<&Expr>,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        // Enum struct variant: `Expr::Scale { factor, inner }`.
        if path.len() >= 2 {
            let (type_segs, last) = (&path[..path.len() - 1], path.last().unwrap().as_str());
            if let TypeRes::Enum(eid) = self.lookup_type_path_pub(type_segs, span) {
                let edef = &self.prog.enums[eid];
                if let Some(vdef) = edef
                    .variants
                    .iter()
                    .find(|v| v.name == last && v.is_struct)
                    .cloned()
                {
                    let subst = make_subst(
                        &edef.type_params,
                        &match expected {
                            Some(Ty::Enum { args, .. }) => args.clone(),
                            _ => vec![Ty::Infer; edef.type_params.len()],
                        },
                    );
                    for (fname, fexpr, fspan) in fields {
                        let fty = vdef
                            .fields
                            .iter()
                            .find(|(n, _)| n == fname)
                            .map(|(_, t)| t.subst(&subst));
                        match fty {
                            Some(t) => {
                                self.check_expr(fexpr, Some(&t));
                            }
                            None => {
                                self.error(err_span(
                                    "E-RUST-TYPE",
                                    "type_check",
                                    format!("variant `{last}` has no field `{fname}`"),
                                    fspan,
                                    "remove the unknown field",
                                ));
                            }
                        }
                    }
                    self.record_call(
                        span,
                        Callee::VariantCtor {
                            enum_id: eid,
                            variant_idx: vdef.tag as usize,
                        },
                    );
                    return Ty::Enum {
                        id: eid,
                        args: edef
                            .type_params
                            .iter()
                            .map(|p| subst.get(p).cloned().unwrap_or(Ty::Infer))
                            .collect(),
                    };
                }
            }
        }
        let tres = if path == ["Self"] {
            match &self.self_ty {
                Some(Ty::Struct { id, .. }) => TypeRes::Struct(*id),
                Some(Ty::Enum { id, .. }) => TypeRes::Enum(*id),
                _ => self.lookup_type_path_pub(path, span),
            }
        } else {
            self.lookup_type_path_pub(path, span)
        };
        let TypeRes::Struct(sid) = tres else {
            self.bind_err_here(span, &path.join("::"));
            for (_, e, _) in fields {
                self.check_expr(e, None);
            }
            return Ty::Error;
        };
        let sdef = self.prog.structs[sid].clone();
        if sdef.is_tuple || sdef.is_unit {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!("cannot construct `{}` with named fields", sdef.name),
                span,
                "use tuple-struct constructor syntax",
            ));
            return Ty::Error;
        }
        let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
        if let Some(Ty::Struct { args, .. }) = expected {
            for (p, a) in sdef.type_params.iter().zip(args) {
                subst_map.insert(p.clone(), a.clone());
            }
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for (fname, fexpr, fspan) in fields {
            seen.insert(fname.as_str());
            let fi = sdef.fields.iter().find(|f| f.name == *fname).cloned();
            match fi {
                Some(fi) => {
                    self.check_field_vis(&fi, &sdef.module, fspan);
                    let fty = fi.ty.subst(&subst_map);
                    let got = self.check_expr(fexpr, Some(&fty));
                    collect_infer_bindings(&fty, &got, &sdef.type_params, &mut subst_map);
                }
                None => {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("struct `{}` has no field `{fname}`", sdef.name),
                        fspan,
                        "remove the unknown field",
                    ));
                }
            }
        }
        if base.is_none() {
            for f in &sdef.fields {
                if !seen.contains(f.name.as_str()) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "missing field `{}` in struct literal of `{}`",
                            f.name, sdef.name
                        ),
                        span,
                        "provide every field or use `..base` functional update syntax",
                    ));
                    break;
                }
            }
        } else if let Some(b) = base {
            let bt = self.check_expr(b, expected);
            let _ = bt;
        }
        let final_args: Vec<Ty> = sdef
            .type_params
            .iter()
            .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
            .collect();
        Ty::Struct {
            id: sid,
            args: final_args,
        }
    }
}

// --- check_prelude_method_call ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    /// Calls a free prelude fn as a method (receiver becomes the first argument).
    fn check_prelude_method_call(
        &mut self,
        fid: FnId,
        receiver: &Expr,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Ty {
        let fdef = self.prog.fns[fid].clone();
        let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
        let mut all_args: Vec<&Expr> = vec![receiver];
        all_args.extend(args.iter());
        for (i, a) in all_args.iter().enumerate() {
            let declared = fdef.param_tys.get(i).cloned();
            match declared {
                Some(d) => {
                    let expected_d = d.subst(&subst_map);
                    let got = self.check_expr(a, None);
                    // Method receiver autoref / deref coercion.
                    if i == 0 && self.unify(&got, &expected_d).is_none() {
                        if can_coerce(self.prog, &got, &expected_d) {
                            self.out
                                .coercions
                                .insert(span_key(&a.span), (got.clone(), expected_d.clone()));
                            continue;
                        }
                        if let Ty::Ref { inner, .. } = &expected_d {
                            if super::types::collect_type_bindings(
                                inner,
                                &got,
                                &fdef.type_params,
                                &mut subst_map,
                            ) {
                                continue;
                            }
                            // Autoref + deref coercion (`String` -> `&str`, `Vec<T>` -> `&[T]`).
                            let autoref_ty = Ty::Ref {
                                mutable: false,
                                lifetime: None,
                                inner: Box::new(got.clone()),
                            };
                            if can_coerce(self.prog, &autoref_ty, &expected_d) {
                                self.out.coercions.insert(
                                    span_key(&a.span),
                                    (autoref_ty.clone(), expected_d.clone()),
                                );
                                continue;
                            }
                        }
                        self.unify_or_report_origin(&expected_d, &got, &a.span, &a.origin);
                    }
                    collect_infer_bindings(&d, &got, &fdef.type_params, &mut subst_map);
                }
                None => {
                    self.check_expr(a, None);
                }
            }
        }
        let type_args: Vec<Ty> = fdef
            .type_params
            .iter()
            .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
            .collect();
        self.check_trait_bounds(&fdef, &type_args, span, span);
        let mut full_subst = make_subst(&fdef.type_params, &type_args);
        if let Some(st) = &fdef.owner_self_ty {
            full_subst.insert("Self".to_owned(), st.clone());
        }
        let ret = fdef.ret_ty.subst(&full_subst);
        self.record_call(
            span,
            Callee::Fn {
                id: fid,
                args: type_args,
            },
        );
        ret
    }

    /// Inherent + deref-target method lookup.
    fn find_method_on_ty(&self, base: &Ty, method: &str) -> Option<(FnId, bool)> {
        for imp in &self.prog.impls {
            if imp.trait_id.is_some() {
                continue;
            }
            if super::types::ty_matches_impl_self(base, &imp.self_ty, &imp.type_params) {
                if let Some(&fid) = imp.methods.get(method) {
                    return Some((fid, false));
                }
            }
        }
        None
    }

    fn find_trait_method_on_ty(&self, base: &Ty, method: &str) -> Option<FnId> {
        for imp in &self.prog.impls {
            if imp.trait_id.is_none() {
                continue;
            }
            if super::types::ty_matches_impl_self(base, &imp.self_ty, &imp.type_params) {
                if let Some(&fid) = imp.methods.get(method) {
                    return Some(fid);
                }
                // Default methods on the trait.
                if let Some(tid) = imp.trait_id {
                    let tdef = &self.prog.traits[tid];
                    if tdef.methods.iter().any(|m| m.name == method) {
                        // Synthesize a call through the trait: resolve at lowering.
                        // Represented as the first impl fn id is wrong; return None and let
                        // caller use TraitMethod path instead.
                        return None;
                    }
                }
            }
        }
        None
    }

    fn bound_trait_method(&self, param: &str, method: &str) -> Option<(TraitId, String)> {
        let fdef = self.fdef();
        // Own fn bounds.
        for b in &fdef.trait_bounds {
            if b.type_param == *param {
                if let Some(tid) = b.trait_id.or_else(|| {
                    self.prog
                        .traits
                        .iter()
                        .find(|t| t.name == b.trait_name)
                        .map(|t| t.id)
                }) {
                    if let Some(m) = self.trait_method_lookup(tid, method) {
                        return Some((tid, m.name.clone()));
                    }
                }
            }
        }
        // Impl-level bounds (methods inside trait impls / inherent impls with generics).
        if let Some(iid) = fdef.owner_impl {
            let imp = &self.prog.impls[iid];
            for b in &imp.trait_bounds {
                if b.type_param == *param {
                    if let Some(tid) = b.trait_id.or_else(|| {
                        self.prog
                            .traits
                            .iter()
                            .find(|t| t.name == b.trait_name)
                            .map(|t| t.id)
                    }) {
                        if let Some(m) = self.trait_method_lookup(tid, method) {
                            return Some((tid, m.name.clone()));
                        }
                    }
                }
            }
        }
        // `Self` inside a trait default body resolves through the trait itself.
        if param == "Self" {
            if let Some(tid) = fdef.owner_trait_id {
                if let Some(m) = self.trait_method_lookup(tid, method) {
                    return Some((tid, m.name.clone()));
                }
            }
        }
        None
    }

    /// Finds a trait (with default body) implemented by `base` providing `method`.
    fn find_trait_default_on_ty(
        &self,
        base: &Ty,
        method: &str,
    ) -> Option<(TraitId, TraitMethodSig)> {
        for imp in &self.prog.impls {
            let Some(tid) = imp.trait_id else {
                continue;
            };
            if !super::types::ty_matches_impl_self(base, &imp.self_ty, &imp.type_params) {
                continue;
            }
            if let Some(msig) = self.trait_method_lookup(tid, method) {
                return Some((tid, msig));
            }
        }
        None
    }

    /// Trait method lookup including supertraits (returns the signature).
    fn trait_method_lookup(&self, tid: TraitId, method: &str) -> Option<TraitMethodSig> {
        let tdef = &self.prog.traits[tid];
        if let Some(m) = tdef.methods.iter().find(|m| m.name == method) {
            return Some(m.clone());
        }
        for (sid, _) in &tdef.supertraits {
            if let Some(m) = self.trait_method_lookup(*sid, method) {
                return Some(m);
            }
        }
        None
    }
}

// --- check_struct_pattern ---
impl<'a> FnChecker<'a> {
    fn check_struct_pattern(
        &mut self,
        pat: &Pattern,
        path: &[String],
        fields: &[FieldPattern],
        _has_rest: bool,
        scrut_ty: &Ty,
        mode: BindMode,
    ) {
        // Match ergonomics: peel reference layers off the scrutinee.
        let mut scrut_peeled = scrut_ty.clone();
        let mut mode = mode;
        while let Ty::Ref { inner, mutable, .. } = scrut_peeled.clone() {
            scrut_peeled = (*inner).clone();
            mode = match (mode, mutable) {
                (BindMode::Value, true) => BindMode::RefMut,
                (BindMode::Value, false) => BindMode::Ref,
                (BindMode::Ref, true) => BindMode::RefMut,
                (m, _) => m,
            };
        }
        let scrut_ty = &scrut_peeled;
        let last = path.last().map(String::as_str).unwrap_or("");
        // Enum struct variant?
        if let Ty::Enum { id, args } = scrut_ty {
            let edef = &self.prog.enums[*id];
            if let Some(vdef) = edef.variants.iter().find(|v| v.name == last && v.is_struct) {
                let subst = make_subst(&edef.type_params, args);
                for fp in fields {
                    let fty = vdef
                        .fields
                        .iter()
                        .find(|(n, _)| n == &fp.name)
                        .map(|(_, t)| t.subst(&subst));
                    match fty {
                        Some(fty) => self.check_pattern_mode(&fp.pat, &fty, mode),
                        None => {
                            self.error(err_span(
                                "E-RUST-TYPE",
                                "type_check",
                                format!("variant `{last}` has no field `{}`", fp.name),
                                &fp.span,
                                "remove the unknown field pattern",
                            ));
                        }
                    }
                }
                return;
            }
        }
        // Named struct.
        if let Ty::Struct { id, args } = scrut_ty {
            let sdef = &self.prog.structs[*id];
            let subst = make_subst(&sdef.type_params, args);
            for fp in fields {
                let finfo = sdef.fields.iter().find(|f| f.name == fp.name).cloned();
                match finfo {
                    Some(fi) => {
                        // Field visibility check.
                        self.check_field_vis(&fi, &sdef.module, &fp.span);
                        let fty = fi.ty.subst(&subst);
                        self.check_pattern_mode(&fp.pat, &fty, mode);
                    }
                    None => {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!("struct `{}` has no field `{}`", sdef.name, fp.name),
                            &fp.span,
                            "remove the unknown field pattern",
                        ));
                    }
                }
            }
            return;
        }
        if !matches!(scrut_ty, Ty::Infer | Ty::Error) {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!(
                    "mismatched types: struct pattern requires a struct or enum, found `{}`",
                    scrut_ty.display_in(self.prog)
                ),
                &pat.span,
                "match the scrutinee type",
            ));
        }
    }

    fn check_field_vis(&mut self, fi: &StructFieldInfo, def_mod: &ModPath, span: &SourceSpan) {
        let is_local = self.module == *def_mod
            || (self.module.len() > def_mod.len() && self.module.starts_with(def_mod));
        if !is_local && !is_visible_from(def_mod, &fi.vis, &self.module) {
            let mut d = err_span(
                "E-RUST-VISIBILITY",
                "type_check",
                format!("field `{}` is private", fi.name),
                span,
                format!(
                    "mark the field `pub` to access it outside `{}`",
                    def_mod.join("::")
                ),
            );
            d.related.push(RelatedSpan::new(
                fi.span.file.clone(),
                fi.span.start,
                fi.span.end,
                format!("private field `{}` declared here", fi.name),
            ));
            self.error(d);
        }
    }

    // ------------------------------------------------------------------
    // Type compatibility / unification
    // ------------------------------------------------------------------

    pub fn types_compatible(&self, found: &Ty, expected: &Ty) -> bool {
        self.unify(found, expected).is_some()
    }

    /// Trait implementation check that understands fn-level generic bounds.
    pub fn ty_has_trait(&self, ty: &Ty, trait_name: &str) -> bool {
        let mut base = ty.resolve_defaults().strip_lifetimes();
        while let Ty::Ref { inner, .. } = base {
            base = (*inner).clone();
        }
        if let Ty::TypeParam(name) = &base {
            let fdef = self.fdef();
            let mut bounds: Vec<&TraitBoundInfo> = fdef.trait_bounds.iter().collect();
            if let Some(iid) = fdef.owner_impl {
                bounds.extend(self.prog.impls[iid].trait_bounds.iter());
            }
            // `Self` inside a trait: the trait itself is the bound.
            if name == "Self" {
                if let Some(tid) = fdef.owner_trait_id {
                    if self.prog.traits[tid].name == trait_name {
                        return true;
                    }
                }
                if let Some(st) = &self.self_ty {
                    return self.prog.implements_trait_name(st, trait_name);
                }
            }
            for b in bounds {
                if &b.type_param == name && b.trait_name == trait_name {
                    return true;
                }
                // Built-in marker implications (`Ord: Eq + PartialOrd`, `Eq: PartialEq`).
                if &b.type_param == name
                    && matches!(
                        (b.trait_name.as_str(), trait_name),
                        ("Ord", "PartialOrd")
                            | ("Ord", "Eq")
                            | ("Ord", "PartialEq")
                            | ("Eq", "PartialEq")
                    )
                {
                    return true;
                }
                // Supertrait transitively satisfies.
                if &b.type_param == name {
                    if let Some(tid) = b.trait_id.or_else(|| {
                        self.prog
                            .traits
                            .iter()
                            .find(|t| t.name == b.trait_name)
                            .map(|t| t.id)
                    }) {
                        if trait_is_super_of(self.prog, tid, trait_name) {
                            return true;
                        }
                    }
                }
            }
            // Built-in implied bounds on type params used with concrete semantics.
            return matches!(trait_name, "Sized");
        }
        self.prog.implements_trait_name(&base, trait_name)
    }
}

// --- const_eval_int_prog_pub_fn ---
/// Public const-eval for lowering (array repeat counts).
pub fn const_eval_int_prog_pub(prog: &CheckedCrate, expr: &Expr, module: &ModPath) -> Option<i128> {
    const_eval_int_prog(prog, expr, module)
}

fn const_eval_int_prog(prog: &CheckedCrate, expr: &Expr, module: &ModPath) -> Option<i128> {
    match &expr.kind {
        ExprKind::Lit(LitExpr::Int { value, .. }) => Some(*value),
        ExprKind::Lit(LitExpr::Char(c)) => Some(i128::from(*c as u32)),
        ExprKind::Lit(LitExpr::Byte(b)) => Some(i128::from(*b)),
        ExprKind::Path { segments } if segments.len() == 1 => {
            let name = &segments[0].name;
            let mut cur = module.clone();
            loop {
                if let Some(scope) = prog.modules.get(&cur) {
                    if let Some(&cid) = scope.consts.get(name) {
                        let cd = &prog.consts[cid];
                        return cd.int_val.or_else(|| {
                            cd.expr
                                .as_ref()
                                .and_then(|e| const_eval_int_prog(prog, e, module))
                        });
                    }
                }
                if cur.len() <= 1 {
                    break;
                }
                cur.pop();
            }
            None
        }
        _ => None,
    }
}

/// Is the pattern refutable for the given scrutinee type (conservative)?
fn pattern_is_refutable_shape(prog: &CheckedCrate, pat: &Pattern, scrut_ty: &Ty) -> bool {
    match &pat.kind {
        PatternKind::Path(segs) => {
            let last = segs.last().map(String::as_str).unwrap_or("");
            matches!(last, "Some" | "None" | "Ok" | "Err")
                || matches!(scrut_ty, Ty::Enum { id, .. } if prog.enums[*id].variants.iter().any(|v| v.name == last))
        }
        PatternKind::TupleStruct { .. }
        | PatternKind::Struct { .. }
        | PatternKind::Lit(_)
        | PatternKind::Range { .. } => true,
        PatternKind::Or(alts) => alts
            .iter()
            .any(|a| pattern_is_refutable_shape(prog, a, scrut_ty)),
        PatternKind::Ref { inner, .. } => pattern_is_refutable_shape(prog, inner, scrut_ty),
        _ => false,
    }
}

/// Checks whether trait `tid` (or one of its supertraits) is `trait_name`, or whether
/// the built-in marker relationship holds (`Ord: Eq + PartialOrd`, `Eq: PartialEq`).
fn trait_is_super_of(prog: &CheckedCrate, tid: TraitId, trait_name: &str) -> bool {
    let tdef = &prog.traits[tid];
    if tdef.name == trait_name {
        return true;
    }
    for (sid, _) in &tdef.supertraits {
        if trait_is_super_of(prog, *sid, trait_name) {
            return true;
        }
    }
    matches!(
        (tdef.name.as_str(), trait_name),
        ("Ord", "Eq") | ("Ord", "PartialOrd") | ("Ord", "PartialEq") | ("Eq", "PartialEq")
    )
}

/// Implicit coercion rules (deref coercion + dyn unsizing).
pub fn can_coerce(prog: &CheckedCrate, found: &Ty, expected: &Ty) -> bool {
    let f = found.strip_lifetimes();
    let e = expected.strip_lifetimes();
    match (&f, &e) {
        // &String -> &str, &mut String -> &str
        (Ty::Ref { inner, .. }, Ty::Ref { inner: e2, .. })
            if matches!(inner.as_ref(), Ty::String) && matches!(e2.as_ref(), Ty::Str) =>
        {
            true
        }
        // &Vec<T> / &mut Vec<T> -> &[T] / &mut [T]
        (
            Ty::Ref {
                mutable: m1, inner, ..
            },
            Ty::Ref {
                mutable: m2,
                inner: e2,
                ..
            },
        ) if matches!(inner.as_ref(), Ty::Vec(_)) && matches!(e2.as_ref(), Ty::Slice(_)) => {
            let (Ty::Vec(v), Ty::Slice(s)) = (inner.as_ref(), e2.as_ref()) else {
                return false;
            };
            v.strip_lifetimes() == s.strip_lifetimes() && (!*m2 || *m1)
        }
        // &&T -> &T / &Box<T> -> &T / &Rc<T> -> &T
        (Ty::Ref { inner, .. }, Ty::Ref { inner: e2, .. })
            if matches!(inner.as_ref(), Ty::Ref { .. } | Ty::Box(_) | Ty::Rc(_)) =>
        {
            let peeled = peel_one_ref(inner);
            peeled.strip_lifetimes() == e2.strip_lifetimes()
        }
        // &[T; N] -> &[T]
        (Ty::Ref { inner, .. }, Ty::Ref { inner: e2, .. })
            if matches!(inner.as_ref(), Ty::Array { .. })
                && matches!(e2.as_ref(), Ty::Slice(_)) =>
        {
            let (Ty::Array { elem, .. }, Ty::Slice(s)) = (inner.as_ref(), e2.as_ref()) else {
                return false;
            };
            elem.strip_lifetimes() == s.strip_lifetimes()
        }
        // dyn unsizing: &T / Box<T> -> &dyn Trait / Box<dyn Trait>
        (Ty::Ref { inner, .. }, Ty::Ref { inner: e2, .. })
            if matches!(e2.as_ref(), Ty::DynTrait { .. }) =>
        {
            let Ty::Ref { inner: ei, .. } = &e else {
                return false;
            };
            let Ty::DynTrait { trait_id, .. } = ei.as_ref() else {
                return false;
            };
            prog.implements_trait_id(inner, *trait_id)
        }
        (Ty::Box(inner), Ty::Box(e2)) if matches!(e2.as_ref(), Ty::DynTrait { .. }) => {
            let Ty::DynTrait { trait_id, .. } = e2.as_ref() else {
                return false;
            };
            prog.implements_trait_id(inner, *trait_id)
        }
        _ => false,
    }
}

fn peel_one_ref(ty: &Ty) -> Ty {
    match ty {
        Ty::Ref { inner, .. } | Ty::Box(inner) | Ty::Rc(inner) => (**inner).clone(),
        other => other.clone(),
    }
}

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    pub fn expr_ty(&self, span: &SourceSpan) -> Option<Ty> {
        self.out.expr_types.get(&span_key(span)).cloned()
    }

    pub fn check_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        let ty = self.check_expr_inner(expr, expected);
        let unified = match expected {
            Some(e) => self.unify_or_report_origin(e, &ty, &expr.span, &expr.origin),
            None => ty.clone(),
        };
        if unified != ty && !matches!(unified, Ty::Error) {
            self.refine_expr(expr, &unified);
            self.refine_chain(expr, &unified);
        }
        self.record_ty(&expr.span, &unified);
        unified
    }

    /// Emits a diagnostic, attaching macro-expansion provenance when present.
    pub fn error_at(
        &mut self,
        mut d: Box<Diagnostic>,
        origin: &Option<std::sync::Arc<super::lexer::MacroOrigin>>,
    ) {
        attach_macro_origin(&mut d, origin);
        self.error(d);
    }

    /// Refines an expression's recorded type after unification (integer/float inference),
    /// updating locals and their initializer records so lowering sees concrete types.
    fn refine_expr(&mut self, expr: &Expr, refined: &Ty) {
        let cur = self.expr_ty(&expr.span).unwrap_or(Ty::Infer);
        if cur == *refined {
            return;
        }
        // Only refine along compatible inference structure.
        if !refinement_compatible(&cur, refined) {
            return;
        }
        self.out
            .expr_types
            .insert(span_key(&expr.span), refined.clone());
        match &expr.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                if let Some(lid) = self.lookup_local(&segments[0].name) {
                    let lty = self.locals[lid].1.ty.clone();
                    if refinement_compatible(&lty, refined) {
                        self.locals[lid].1.ty = refined.clone();
                        if let Some(init_key) = self.locals[lid].1.init_span.clone() {
                            self.out.expr_types.insert(init_key, refined.clone());
                        }
                    }
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.refine_expr(lhs, refined);
                self.refine_expr(rhs, refined);
            }
            ExprKind::Unary { expr: inner, .. } => {
                self.refine_expr(inner, refined);
            }
            _ => {}
        }
    }

    /// Back-propagates refined types through parse/unwrap/map_err chains so recorded
    /// expression types become concrete for lowering.
    fn refine_chain(&mut self, expr: &Expr, refined: &Ty) {
        self.out
            .expr_types
            .insert(span_key(&expr.span), refined.clone());
        match &expr.kind {
            ExprKind::MethodCall {
                receiver, method, ..
            } => {
                let cur = self.expr_ty(&receiver.span);
                let Some(cur) = cur else { return };
                let recv_refined: Option<Ty> = match (method.as_str(), &cur) {
                    ("unwrap" | "expect" | "unwrap_or" | "unwrap_or_else", Ty::Option(_)) => {
                        Some(Ty::Option(Box::new(refined.clone())))
                    }
                    ("unwrap" | "expect" | "unwrap_or" | "unwrap_or_else", Ty::Result(_, e)) => {
                        Some(Ty::Result(Box::new(refined.clone()), e.clone()))
                    }
                    ("map_err", Ty::Result(_, e)) => match refined {
                        Ty::Result(t, _) => Some(Ty::Result(t.clone(), e.clone())),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(r) = recv_refined {
                    if r != cur {
                        self.refine_chain(receiver, &r);
                    }
                }
            }
            ExprKind::Try(inner) => {
                if let Some(cur) = self.expr_ty(&inner.span) {
                    let inner_refined = match &cur {
                        Ty::Result(_, e) => Ty::Result(Box::new(refined.clone()), e.clone()),
                        Ty::Option(_) => Ty::Option(Box::new(refined.clone())),
                        _ => cur.clone(),
                    };
                    if inner_refined != cur {
                        self.refine_chain(inner, &inner_refined);
                    }
                }
            }
            // Literal-carrying expressions: propagate the refined numeric type inward
            // so lowering sees concrete types (e.g. `-1` unified with `i64`).
            ExprKind::Unary { expr: inner, .. } => {
                if refinement_compatible(&self.expr_ty(&inner.span).unwrap_or(Ty::Infer), refined) {
                    self.refine_chain(inner, refined);
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                if refinement_compatible(&self.expr_ty(&lhs.span).unwrap_or(Ty::Infer), refined) {
                    self.refine_chain(lhs, refined);
                }
                if refinement_compatible(&self.expr_ty(&rhs.span).unwrap_or(Ty::Infer), refined) {
                    self.refine_chain(rhs, refined);
                }
            }
            ExprKind::Cast { expr: inner, .. } => {
                let _ = inner;
            }
            _ => {}
        }
    }
}

// --- lookup_inherent_assoc ---
impl<'a> FnChecker<'a> {
    /// Associated (static) functions on a type: inherent impls + built-in ctors.
    fn lookup_inherent_assoc(&mut self, base: Ty, name: &str) -> Option<ValueRes> {
        // Built-in associated functions.
        match (&base, name) {
            (Ty::String, "new") => return Some(ValueRes::Builtin(BuiltinMethod::StrNew)),
            (Ty::String, "from") => return Some(ValueRes::Builtin(BuiltinMethod::StrFrom)),
            (Ty::Vec(_), "new") => return Some(ValueRes::Builtin(BuiltinMethod::VecNew)),
            (Ty::Vec(_), "with_capacity") => {
                return Some(ValueRes::Builtin(BuiltinMethod::VecWithCapacity));
            }
            (Ty::BTreeMap(_, _), "new") | (Ty::HashMap(_, _), "new") => {
                return Some(ValueRes::Builtin(BuiltinMethod::MapNew));
            }
            (Ty::Rc(_), "new") => return Some(ValueRes::Builtin(BuiltinMethod::RcNew)),
            (Ty::Rc(_), "clone") => return Some(ValueRes::Builtin(BuiltinMethod::RcClone)),
            (Ty::Rc(_), "strong_count") => {
                return Some(ValueRes::Builtin(BuiltinMethod::RcStrongCount));
            }
            (Ty::RefCell(_), "new") => return Some(ValueRes::Builtin(BuiltinMethod::RefCellNew)),
            (Ty::Box(_), "new") => return Some(ValueRes::Builtin(BuiltinMethod::BoxNew)),
            _ => {}
        }
        // `Type::default()` via Default impl/derive.
        if name == "default" && self.prog.implements_trait_name(&base, "Default") {
            return Some(ValueRes::Builtin(BuiltinMethod::DefaultCtor));
        }
        // Inherent impl fns.
        for imp in &self.prog.impls {
            if imp.trait_id.is_none()
                && super::types::ty_matches_impl_self(&base, &imp.self_ty, &imp.type_params)
            {
                if let Some(&fid) = imp.methods.get(name) {
                    return Some(ValueRes::Fn(fid, Vec::new()));
                }
            }
        }
        // Trait static fns (e.g. `Rect::default` handled above; `Type::from_x` via traits skipped).
        None
    }

    pub fn lookup_type_path_pub(&mut self, segs: &[String], span: &SourceSpan) -> TypeRes {
        if segs.len() == 1 {
            let name = &segs[0];
            // `Self` resolves to the enclosing impl's self type.
            if name == "Self" {
                if let Some(st) = self.self_ty.clone() {
                    match st {
                        Ty::Struct { id, .. } => return TypeRes::Struct(id),
                        Ty::Enum { id, .. } => return TypeRes::Enum(id),
                        _ => {}
                    }
                }
            }
            if let Some(res) = self.lookup_local_type_pub(name) {
                return res;
            }
            // use bindings
            let mut cur = self.module.clone();
            loop {
                if let Some(scope) = self.prog.modules.get(&cur) {
                    for u in &scope.uses {
                        if !u.is_glob && u.local_name == *name {
                            self.out.used_imports.insert((cur.clone(), name.clone()));
                            let t = u.target_path.clone();
                            return self.lookup_type_absolute(&t, span);
                        }
                    }
                }
                if cur.len() <= 1 {
                    break;
                }
                cur.pop();
            }
            // Primitives.
            return match name.as_str() {
                "String" => TypeRes::Prim("String"),
                "Vec" => TypeRes::Prim("Vec"),
                "Box" => TypeRes::Prim("Box"),
                "Rc" => TypeRes::Prim("Rc"),
                "RefCell" => TypeRes::Prim("RefCell"),
                "Option" => TypeRes::Prim("Option"),
                "Result" => TypeRes::Prim("Result"),
                "BTreeMap" => TypeRes::Prim("BTreeMap"),
                "HashMap" => TypeRes::Prim("HashMap"),
                "bool" => TypeRes::Prim("bool"),
                "char" => TypeRes::Prim("char"),
                "str" => TypeRes::Prim("str"),
                "i8" => TypeRes::Prim("i8"),
                "i16" => TypeRes::Prim("i16"),
                "i32" => TypeRes::Prim("i32"),
                "i64" => TypeRes::Prim("i64"),
                "isize" => TypeRes::Prim("isize"),
                "u8" => TypeRes::Prim("u8"),
                "u16" => TypeRes::Prim("u16"),
                "u32" => TypeRes::Prim("u32"),
                "u64" => TypeRes::Prim("u64"),
                "usize" => TypeRes::Prim("usize"),
                "f32" => TypeRes::Prim("f32"),
                "f64" => TypeRes::Prim("f64"),
                _ => TypeRes::NotFound,
            };
        }
        let canon = self.canonicalize(segs);
        match canon {
            Some(c) => self.lookup_type_absolute(&c, span),
            None => TypeRes::NotFound,
        }
    }

    fn lookup_local_type_pub(&self, name: &str) -> Option<TypeRes> {
        let mut cur = self.module.clone();
        loop {
            if let Some(scope) = self.prog.modules.get(&cur) {
                if let Some(&id) = scope.structs.get(name) {
                    return Some(TypeRes::Struct(id));
                }
                if let Some(&id) = scope.enums.get(name) {
                    return Some(TypeRes::Enum(id));
                }
                if let Some(&id) = scope.traits.get(name) {
                    return Some(TypeRes::Trait(id));
                }
                if scope.type_aliases.contains_key(name) {
                    return Some(TypeRes::Alias(cur.clone(), name.to_owned()));
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        None
    }

    fn lookup_type_absolute(&mut self, path: &[String], span: &SourceSpan) -> TypeRes {
        if path.is_empty() {
            return TypeRes::NotFound;
        }
        if is_virtual_std_root(&path[0]) {
            let last = path.last().unwrap().as_str();
            return match last {
                "String" => TypeRes::Prim("String"),
                "Vec" => TypeRes::Prim("Vec"),
                "Box" => TypeRes::Prim("Box"),
                "Rc" => TypeRes::Prim("Rc"),
                "RefCell" => TypeRes::Prim("RefCell"),
                "Option" => TypeRes::Prim("Option"),
                "Result" => TypeRes::Prim("Result"),
                "BTreeMap" => TypeRes::Prim("BTreeMap"),
                "HashMap" => TypeRes::Prim("HashMap"),
                _ => TypeRes::NotFound,
            };
        }
        // Navigate module prefix.
        let name = path.last().unwrap();
        let mod_prefix = &path[..path.len() - 1];
        if let Some(scope) = self.prog.modules.get(mod_prefix) {
            let res = if let Some(&id) = scope.structs.get(name) {
                Some(TypeRes::Struct(id))
            } else if let Some(&id) = scope.enums.get(name) {
                Some(TypeRes::Enum(id))
            } else if let Some(&id) = scope.traits.get(name) {
                Some(TypeRes::Trait(id))
            } else {
                None
            };
            if let Some(res) = res {
                let (def_mod, vis, def_span) = match &res {
                    TypeRes::Struct(id) => {
                        let d = &self.prog.structs[*id];
                        (d.module.clone(), d.vis.clone(), d.span.clone())
                    }
                    TypeRes::Enum(id) => {
                        let d = &self.prog.enums[*id];
                        (d.module.clone(), d.vis.clone(), d.span.clone())
                    }
                    TypeRes::Trait(id) => {
                        let d = &self.prog.traits[*id];
                        (d.module.clone(), d.vis.clone(), d.span.clone())
                    }
                    _ => unreachable!(),
                };
                self.check_item_vis(&def_mod, &vis, &def_span, name, span);
                return res;
            }
        }
        TypeRes::NotFound
    }

    fn check_item_vis(
        &mut self,
        def_mod: &ModPath,
        vis: &Visibility,
        def_span: &SourceSpan,
        name: &str,
        access_span: &SourceSpan,
    ) {
        let is_local = self.module == *def_mod
            || (self.module.len() > def_mod.len() && self.module.starts_with(def_mod));
        if !is_local && !is_visible_from(def_mod, vis, &self.module) {
            let mut d = err_span(
                "E-RUST-VISIBILITY",
                "type_check",
                format!("`{name}` is private"),
                access_span,
                format!("mark `{name}` as `pub` to access it from other modules"),
            );
            d.related.push(RelatedSpan::new(
                def_span.file.clone(),
                def_span.start,
                def_span.end,
                format!("`{name}` defined here"),
            ));
            self.error(d);
        }
    }
}

/// Binding mode for match ergonomics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindMode {
    Value,
    Ref,
    RefMut,
}

fn lit_type(lit: &LitExpr) -> Ty {
    match lit {
        LitExpr::Bool(_) => Ty::Bool,
        LitExpr::Int { suffix, .. } => suffix
            .as_deref()
            .and_then(IntKind::from_name)
            .map(Ty::Int)
            .unwrap_or(Ty::IntVar),
        LitExpr::Float { suffix, .. } => match suffix.as_deref() {
            Some("f32") => Ty::Float(super::types::FloatKind::F32),
            Some("f64") => Ty::Float(super::types::FloatKind::F64),
            _ => Ty::FloatVar,
        },
        LitExpr::Char(_) => Ty::Char,
        LitExpr::Byte(_) => Ty::Int(IntKind::U8),
        LitExpr::Str(_) => Ty::Ref {
            mutable: false,
            lifetime: Some("static".to_owned()),
            inner: Box::new(Ty::Str),
        },
        LitExpr::ByteStr(_) => Ty::Ref {
            mutable: false,
            lifetime: Some("static".to_owned()),
            inner: Box::new(Ty::Slice(Box::new(Ty::Int(IntKind::U8)))),
        },
    }
}

/// Whether `ty` mentions any of the given type parameters.
fn ty_contains_param(ty: &Ty, params: &[String]) -> bool {
    match ty {
        Ty::TypeParam(n) => params.contains(n),
        Ty::Ref { inner, .. } => ty_contains_param(inner, params),
        Ty::Array { elem, .. }
        | Ty::Slice(elem)
        | Ty::Vec(elem)
        | Ty::Box(elem)
        | Ty::Rc(elem)
        | Ty::RefCell(elem)
        | Ty::Option(elem) => ty_contains_param(elem, params),
        Ty::Tuple(ts) => ts.iter().any(|t| ty_contains_param(t, params)),
        Ty::Result(a, b) | Ty::BTreeMap(a, b) | Ty::HashMap(a, b) => {
            ty_contains_param(a, params) || ty_contains_param(b, params)
        }
        Ty::Struct { args, .. } | Ty::Enum { args, .. } | Ty::DynTrait { args, .. } => {
            args.iter().any(|t| ty_contains_param(t, params))
        }
        Ty::FnPtr { params: ps, ret }
        | Ty::Closure {
            params: ps, ret, ..
        } => ps.iter().any(|t| ty_contains_param(t, params)) || ty_contains_param(ret, params),
        Ty::Iter { item, .. } => ty_contains_param(item, params),
        Ty::AssocType { base, .. } => ty_contains_param(base, params),
        _ => false,
    }
}

// --- lookup_local ---
impl<'a> FnChecker<'a> {
    pub fn lookup_local(&self, name: &str) -> Option<usize> {
        self.scopes.lookup(name).copied()
    }

    pub fn mark_read(&mut self, id: usize) {
        if let Some((_, info)) = self.locals.get_mut(id) {
            info.ever_read = true;
        }
    }

    pub fn mark_mutated(&mut self, id: usize) {
        if let Some((_, info)) = self.locals.get_mut(id) {
            info.ever_mutated = true;
        }
    }

    // ------------------------------------------------------------------
    // Entry: check the whole body
    // ------------------------------------------------------------------

    pub fn check_body(&mut self) {
        let fdef = self.fdef().clone();
        // Bind parameters.
        for (i, name) in fdef.param_names.iter().enumerate() {
            let ty = fdef.param_tys[i].subst(&self.subst);
            let span = fdef.param_spans[i].clone();
            let id = self.declare(
                name,
                LocalInfo {
                    ty: ty.clone(),
                    mutable: fdef.param_muts[i],
                    decl_span: span,
                    ever_read: false,
                    ever_mutated: false,
                    mut_span: None,
                    init_span: None,
                },
            );
            let _ = id;
            // Destructure complex param patterns.
            if let Some(pat) = fdef.ast_params.get(i) {
                if !matches!(
                    pat.kind,
                    PatternKind::Binding { .. } | PatternKind::Wildcard
                ) {
                    self.check_pattern(pat, &ty, false);
                }
            }
        }
        let Some(body) = &fdef.body else {
            return;
        };
        let body = body.clone();
        let tail_ty = self.check_block(&body, Some(&self.ret_ty.clone()));
        // Default any remaining inference variables (i32/f64) consistently across
        // locals, recorded expression types and pattern binding types.
        for (_, info) in self.locals.iter_mut() {
            info.ty = info.ty.resolve_defaults();
        }
        // Rewrite every local-path record with the local's FINAL type (NLL inference
        // refines types after earlier use sites were recorded).
        let path_refs = std::mem::take(&mut self.path_refs);
        for (key, lid) in path_refs {
            let ty = self.locals[lid].1.ty.clone();
            self.out.expr_types.insert(key, ty);
        }
        for t in self.out.expr_types.values_mut() {
            *t = t.resolve_defaults();
        }
        for t in self.out.bind_types.values_mut() {
            *t = t.resolve_defaults();
        }
        let tail_ty = tail_ty.map(|t| t.resolve_defaults());
        // Return type verification.
        if fdef.ret_ty != Ty::Unit {
            let compatible = self.diverges
                || tail_ty.is_some_and(|t| self.types_compatible(&t, &self.ret_ty.clone()));
            if !compatible {
                let span = body.span.clone();
                let mut d = err_span(
                    "E-RUST-MISSING-RETURN",
                    "type_check",
                    format!(
                        "mismatched types: expected `{}` because of return type",
                        self.ret_ty.display_in(self.prog)
                    ),
                    &span,
                    "provide a tail expression or `return` on every control-flow path",
                );
                if let Some(rs) = &fdef.ret_span {
                    d.related.push(RelatedSpan::new(
                        rs.file.clone(),
                        rs.start,
                        rs.end,
                        format!("return type is `{}`", self.ret_ty.display_in(self.prog)),
                    ));
                }
                self.error(d);
            }
        }
    }

    /// Checks a block; returns the tail-expression type (or `None` when no tail).
    pub fn check_block(&mut self, block: &Block, expected: Option<&Ty>) -> Option<Ty> {
        self.push_scope();
        let mut warned_unreachable = false;
        for stmt in &block.stmts {
            if self.diverges && !warned_unreachable {
                warned_unreachable = true;
                let mut d = warn_span(
                    "W-RUST-UNREACHABLE",
                    "unreachable statement",
                    &stmt.span,
                    "remove this statement or restructure the control flow",
                );
                d.related.push(RelatedSpan::new(
                    block.span.file.clone(),
                    block.span.start,
                    block.span.end,
                    "any code after a diverging statement can never execute",
                ));
                self.error(d);
            }
            self.check_stmt(stmt);
        }
        let tail_ty = if let Some(tail) = &block.tail {
            if self.diverges && !warned_unreachable {
                let d = warn_span(
                    "W-RUST-UNREACHABLE",
                    "unreachable expression",
                    &tail.span,
                    "remove this expression or restructure the control flow",
                );
                self.error(d);
            }
            // Thread `expected` into value-producing tails (enables `Ok(7)`/`Some(x)`
            // ctor inference), but keep unit-shaped tails (`if` without `else`, loops)
            // un-expected so `check_body` reports E-RUST-MISSING-RETURN instead of a
            // spurious unit mismatch.
            let t = if tail_may_be_unit(tail) {
                self.check_expr(tail, None)
            } else {
                self.check_expr(tail, expected)
            };
            // A unit tail in a non-unit context is a missing-return error (handled by
            // `check_body`), not a type mismatch.
            if !matches!(t, Ty::Unit | Ty::Never) {
                if let Some(e) = expected {
                    self.unify_or_report_origin(e, &t, &tail.span, &tail.origin);
                }
            }
            if t != Ty::Never {
                Some(t)
            } else {
                self.diverges = true;
                None
            }
        } else {
            None
        };
        self.pop_scope();
        tail_ty
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                pat,
                ty,
                init,
                else_block,
            } => {
                let expected = ty
                    .as_ref()
                    .map(|t| resolve_type_pub_of(self, t))
                    .map(|t| t.resolve_defaults());
                let init_ty = init.as_ref().map(|e| self.check_expr(e, expected.as_ref()));
                let bind_ty = match (&expected, &init_ty) {
                    (Some(e), Some(i)) => self.unify_or_report(e, i, &stmt.span),
                    (Some(e), None) => e.clone(),
                    (None, Some(i)) => i.clone(),
                    (None, None) => {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            "type annotations needed: cannot infer the type of this binding",
                            &stmt.span,
                            "add an explicit type annotation",
                        ));
                        Ty::Error
                    }
                };
                let init_key = init.as_ref().map(|e| span_key(&e.span));
                if let Some(else_block) = else_block {
                    // `let PAT = expr else { ... }`: else must diverge.
                    if !pattern_is_refutable_shape(self.prog, pat, &bind_ty) {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            "irrefutable `let...else` pattern",
                            &pat.span,
                            "`let...else` requires a refutable pattern",
                        ));
                    }
                    let saved = self.diverges;
                    self.diverges = false;
                    self.check_block(else_block, None);
                    if !self.diverges {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            "`else` block of `let...else` must diverge",
                            &else_block.span,
                            "end the else block with `return`, `break`, `continue` or `panic!`",
                        ));
                    }
                    self.diverges = saved;
                }
                self.check_pattern(pat, &bind_ty, else_block.is_none());
                if let Some(key) = init_key {
                    if let PatternKind::Binding { name, .. } = &pat.kind {
                        if name != "_" {
                            if let Some(lid) = self.lookup_local(name) {
                                self.locals[lid].1.init_span = Some(key);
                            }
                        }
                    }
                }
            }
            StmtKind::Item(item) => {
                // Items in fn bodies were already registered at module walk; only nested
                // inline modules are walked lazily here.
                if let ItemKind::Mod {
                    name,
                    items: Some(inner),
                } = &item.kind
                {
                    let mut child = self.module.clone();
                    child.push(name.clone());
                    // Registration happened during module walk only for file modules; inline
                    // body-local modules are registered on demand.
                    if !self.prog.modules.contains_key(&child) {
                        // Not registered: skip (body-local items are out of scope for tests).
                    }
                    let _ = inner;
                }
            }
            StmtKind::Expr { expr, has_semi } => {
                let t = self.check_expr(expr, None);
                if t == Ty::Never {
                    self.diverges = true;
                }
                let _ = has_semi;
            }
        }
    }

    // ------------------------------------------------------------------
    // Patterns
    // ------------------------------------------------------------------

    /// Checks a pattern against a scrutinee type, declaring bindings.
    /// `ref_binding_mode` tracks match ergonomics (binding under reference scrutinee).
    pub fn check_pattern(&mut self, pat: &Pattern, scrut_ty: &Ty, _irrefutable: bool) {
        self.check_pattern_mode(pat, scrut_ty, BindMode::Value);
    }
}

// --- lookup_value_path ---
impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Value path resolution
    // ------------------------------------------------------------------

    pub fn lookup_value_path(&mut self, segs: &[String], span: &SourceSpan) -> ValueRes {
        if segs.is_empty() {
            return ValueRes::NotFound;
        }
        // Local variable first (single-segment only).
        if segs.len() == 1 {
            let name = &segs[0];
            if self.lookup_local(name).is_some() {
                return ValueRes::NotFound; // handled by caller via locals
            }
            // prelude value ctors and free fns
            match name.as_str() {
                "Some" => return ValueRes::OptionSome,
                "None" => return ValueRes::OptionNone,
                "Ok" => return ValueRes::ResultOk,
                "Err" => return ValueRes::ResultErr,
                "drop" => return ValueRes::Builtin(BuiltinMethod::MemDrop),
                _ => {}
            }
        }
        // Associated paths: `Type::Assoc` / `Enum::Variant`.
        if segs.len() >= 2 {
            if let Some(res) = self.resolve_assoc_value(segs, span) {
                return res;
            }
        }
        // Module paths to fns/consts.
        let name = segs.last().cloned().unwrap_or_default();
        // Local module walk.
        if let Some(res) = self.lookup_module_value(&name, segs, span) {
            return res;
        }
        ValueRes::NotFound
    }

    fn lookup_module_value(
        &mut self,
        name: &str,
        segs: &[String],
        span: &SourceSpan,
    ) -> Option<ValueRes> {
        // Canonicalize the module prefix, then append the item name.
        let mut canon: Vec<String> = if segs.len() > 1 {
            self.canonicalize(&segs[..segs.len() - 1])?
        } else {
            // plain name: walk current module chain.
            let mut cur = self.module.clone();
            loop {
                if let Some(v) = self.module_value_in(&cur, name, span) {
                    return Some(v);
                }
                // use bindings.
                if let Some(scope) = self.prog.modules.get(&cur) {
                    for u in &scope.uses {
                        if !u.is_glob && u.local_name == name {
                            self.out.used_imports.insert((cur.clone(), name.to_owned()));
                            return self.lookup_value_in_path(&u.target_path.clone(), span);
                        }
                    }
                    for u in &scope.uses {
                        if u.is_glob {
                            let mut t = u.target_path.clone();
                            t.push(name.to_owned());
                            if let Some(v) = self.lookup_value_in_path(&t, span) {
                                return Some(v);
                            }
                        }
                    }
                }
                if cur.len() <= 1 {
                    break;
                }
                cur.pop();
            }
            return None;
        };
        canon.push(name.to_owned());
        self.lookup_value_in_path(&canon, span)
    }

    fn module_value_in(
        &mut self,
        module: &ModPath,
        name: &str,
        span: &SourceSpan,
    ) -> Option<ValueRes> {
        let scope = self.prog.modules.get(module)?;
        if let Some(&fid) = scope.fns.get(name) {
            let fdef = &self.prog.fns[fid];
            let (def_mod, vis, def_span) =
                (fdef.module.clone(), fdef.vis.clone(), fdef.span.clone());
            self.check_item_vis(&def_mod, &vis, &def_span, name, span);
            return Some(ValueRes::Fn(fid, Vec::new()));
        }
        if let Some(&cid) = scope.consts.get(name) {
            return Some(ValueRes::Const(cid));
        }
        if let Some(&sid) = scope.structs.get(name) {
            let sdef = &self.prog.structs[sid];
            self.check_item_vis(&sdef.module, &sdef.vis, &sdef.span, name, span);
            if sdef.is_unit {
                return Some(ValueRes::UnitStruct(sid));
            }
            if sdef.is_tuple {
                return Some(ValueRes::StructCtor(sid));
            }
            return None;
        }
        if let Some(child) = scope.children.get(name) {
            return Some(ValueRes::Module(child.clone()));
        }
        None
    }

    fn lookup_value_in_path(&mut self, path: &[String], span: &SourceSpan) -> Option<ValueRes> {
        if path.is_empty() {
            return None;
        }
        // std / prelude free fns.
        if is_virtual_std_root(&path[0]) {
            return self.lookup_std_value(path, span);
        }
        let (mod_prefix, name) = (path[..path.len() - 1].to_vec(), path.last().cloned()?);
        if mod_prefix.is_empty() {
            return None;
        }
        self.module_value_in(&mod_prefix, &name, span)
    }

    fn lookup_std_value(&mut self, path: &[String], _span: &SourceSpan) -> Option<ValueRes> {
        let last = path.last()?.as_str();
        match last {
            "Some" => Some(ValueRes::OptionSome),
            "None" => Some(ValueRes::OptionNone),
            "Ok" => Some(ValueRes::ResultOk),
            "Err" => Some(ValueRes::ResultErr),
            "drop" => Some(ValueRes::Builtin(BuiltinMethod::MemDrop)),
            _ => None,
        }
    }

    fn canonicalize(&self, segs: &[String]) -> Option<Vec<String>> {
        let first = segs.first()?.as_str();
        match first {
            "crate" => {
                let mut out = vec![self.module[0].clone()];
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            "self" => {
                let mut out = self.module.clone();
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            "super" => {
                let mut out = self.module.clone();
                out.pop();
                if out.is_empty() {
                    out.push(self.module[0].clone());
                }
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            _ => {
                if self
                    .prog
                    .modules
                    .contains_key(std::slice::from_ref(&first.to_owned()))
                    || is_virtual_std_root(first)
                {
                    Some(segs.to_vec())
                } else {
                    // Try local module path prefix from current module.
                    let mut cur = self.module.clone();
                    loop {
                        let mut trial = cur.clone();
                        trial.extend(segs.iter().cloned());
                        if self
                            .prog
                            .modules
                            .contains_key(&trial[..trial.len().min(segs.len() + 1)])
                            || self.module_value_exists(&trial)
                        {
                            return Some(trial);
                        }
                        if cur.len() <= 1 {
                            break;
                        }
                        cur.pop();
                    }
                    None
                }
            }
        }
    }

    fn module_value_exists(&self, path: &[String]) -> bool {
        if path.len() < 2 {
            return false;
        }
        let (m, n) = (&path[..path.len() - 1], path.last().unwrap());
        self.prog.modules.get(m).is_some_and(|s| {
            s.fns.contains_key(n)
                || s.consts.contains_key(n)
                || s.structs.contains_key(n)
                || s.enums.contains_key(n)
        })
    }

    fn resolve_assoc_value(&mut self, segs: &[String], span: &SourceSpan) -> Option<ValueRes> {
        // Enum variant: `Enum::Variant` (or `crate::m::Enum::Variant`).
        let (type_segs, last) = (&segs[..segs.len() - 1], segs.last().unwrap().as_str());
        // Option/Result prelude variants via `Option::Some` etc.
        match (type_segs.last().map(String::as_str), last) {
            (Some("Option"), "Some") => return Some(ValueRes::OptionSome),
            (Some("Option"), "None") => return Some(ValueRes::OptionNone),
            (Some("Result"), "Ok") => return Some(ValueRes::ResultOk),
            (Some("Result"), "Err") => return Some(ValueRes::ResultErr),
            _ => {}
        }
        let tres = self.lookup_type_path_pub(type_segs, span);
        match tres {
            TypeRes::Enum(eid) => {
                let edef = &self.prog.enums[eid];
                edef.variants.iter().enumerate().find_map(|(vi, v)| {
                    if v.name == last {
                        Some(ValueRes::VariantCtor(eid, vi))
                    } else {
                        None
                    }
                })
            }
            TypeRes::Struct(sid) => {
                // Associated fns on the struct (inherent impls).
                let base = Ty::Struct {
                    id: sid,
                    args: Vec::new(),
                };
                let r = self.lookup_inherent_assoc(base.clone(), last);
                if matches!(
                    r,
                    Some(ValueRes::Builtin(
                        BuiltinMethod::DefaultCtor | BuiltinMethod::MapNew
                    ))
                ) {
                    self.out.default_ctor_tys.insert(span_key(span), base);
                }
                r
            }
            TypeRes::Prim(name) => {
                let base = prim_ty_simple(name);
                let r = self.lookup_inherent_assoc(base.clone(), last);
                if matches!(
                    r,
                    Some(ValueRes::Builtin(
                        BuiltinMethod::DefaultCtor | BuiltinMethod::MapNew
                    ))
                ) {
                    self.out.default_ctor_tys.insert(span_key(span), base);
                }
                r
            }
            _ => None,
        }
    }
}

// --- mark_place_mutated ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Mutation marking helpers (for W-RUST-UNUSED-MUT)
    // ------------------------------------------------------------------

    /// Marks the root local of a place expression as mutated.
    pub fn mark_place_mutated(&mut self, place: &Expr) {
        let mut cur = place;
        loop {
            match &cur.kind {
                ExprKind::Path { segments } if segments.len() == 1 => {
                    if let Some(id) = self.lookup_local(&segments[0].name) {
                        self.mark_mutated(id);
                    }
                    return;
                }
                ExprKind::Field { receiver, .. }
                | ExprKind::TupleIndex { receiver, .. }
                | ExprKind::Index { receiver, .. } => {
                    cur = receiver;
                }
                ExprKind::Unary {
                    op: super::ast::UnaryOp::Deref,
                    expr,
                } => {
                    cur = expr;
                }
                _ => return,
            }
        }
    }
}

impl<'a> FnChecker<'a> {
    fn limits(&self) -> DiagnosticLimits {
        DiagnosticLimits::default()
    }

    fn bag_mut(&mut self) -> &mut DiagnosticBag {
        self.bag
    }
}

// ============================================================================
// Whole-crate driver
// ============================================================================

impl<'a> Sema<'a> {
    /// Checks all function bodies, const-folds constants, and emits warnings.
    pub fn check_all_bodies(&mut self) {
        let fn_ids: Vec<FnId> = self
            .prog
            .fns
            .iter()
            .filter(|f| f.body.is_some())
            .map(|f| f.id)
            .collect();
        let mut all_locals: Vec<(FnId, Vec<(String, LocalInfo)>)> = Vec::new();
        for fid in fn_ids {
            let mut out = BodyOut::default();
            {
                let self_ty = self.prog.fns[fid].owner_self_ty.clone();
                let mut subst = BTreeMap::new();
                if let Some(st) = &self_ty {
                    subst.insert("Self".to_owned(), st.clone());
                }
                let mut ck =
                    FnChecker::new(&self.prog, &mut out, self.bag, fid, subst, self_ty, false);
                ck.check_body();
                all_locals.push((fid, ck.locals));
            }
            self.prog.expr_types.append(&mut out.expr_types);
            self.prog.calls.append(&mut out.calls);
            self.prog.bind_types.append(&mut out.bind_types);
            self.prog.coercions.append(&mut out.coercions);
            for key in out.used_imports {
                self.use_used.insert(key, true);
            }
        }
        // Const folding.
        for cid in 0..self.prog.consts.len() {
            let (expr, module) = {
                let cd = &self.prog.consts[cid];
                (cd.expr.clone(), cd.module.clone())
            };
            if let Some(e) = expr {
                let v = const_eval_int_prog(&self.prog, &e, &module);
                self.prog.consts[cid].int_val = v;
            }
        }
        // Unused variable / mut warnings.
        for (fid, locals) in &all_locals {
            let _ = fid;
            for (name, info) in locals {
                if !info.ever_read && !name.starts_with('_') && name != "self" {
                    self.bag.push_boxed(warn_span(
                        "W-RUST-UNUSED-VAR",
                        format!("unused variable: `{name}`"),
                        &info.decl_span,
                        "prefix the name with `_` if the binding is intentional",
                    ));
                }
                let declared_mut = info.mutable || info.mut_span.is_some();
                if declared_mut && !info.ever_mutated && !name.starts_with('_') && name != "self" {
                    let span = info
                        .mut_span
                        .clone()
                        .unwrap_or_else(|| info.decl_span.clone());
                    self.bag.push_boxed(warn_span(
                        "W-RUST-UNUSED-MUT",
                        format!("variable does not need to be mutable: `{name}`"),
                        &span,
                        "remove the `mut` keyword",
                    ));
                }
            }
        }
        self.emit_dead_code_warnings();
        self.emit_unused_import_warnings();
    }

    /// Whether the diagnostic bag contains errors (forwarded for pipeline gates).
    pub fn has_errors(&self) -> bool {
        self.bag.has_errors()
    }

    /// Pushes a diagnostic through the owned bag.
    pub fn push_diag(&mut self, d: Box<Diagnostic>) {
        self.bag.push_boxed(d);
    }

    /// Debug helper: formatted diagnostics of the owned bag.
    pub fn prog_diag_strings(&self) -> Vec<String> {
        self.bag
            .items()
            .iter()
            .map(|d| {
                format!(
                    "{} {} {:?}",
                    d.code,
                    d.message,
                    d.primary.as_ref().map(|p| (p.start, p.end))
                )
            })
            .collect()
    }

    /// Runs the ownership/borrow/lifetime checker over all function bodies.
    pub fn borrowck_all(&mut self) {
        let fn_ids: Vec<FnId> = self
            .prog
            .fns
            .iter()
            .filter(|f| f.body.is_some())
            .map(|f| f.id)
            .collect();
        for fid in fn_ids {
            let mut ck = super::borrowck::BorrowCk::new(&self.prog, self.bag, fid);
            ck.analyze();
        }
    }

    /// W-RUST-DEAD-CODE: private fns unreachable from `main` / public roots.
    fn emit_dead_code_warnings(&mut self) {
        let mut reachable: BTreeSet<FnId> = BTreeSet::new();
        let mut work: Vec<FnId> = Vec::new();
        if let Some(m) = self.prog.main_fn {
            work.push(m);
        }
        // Public items and impl methods are roots (library surface).
        for f in &self.prog.fns {
            if matches!(f.vis, Visibility::Pub | Visibility::PubCrate) || f.owner_impl.is_some() {
                work.push(f.id);
            }
        }
        while let Some(fid) = work.pop() {
            if !reachable.insert(fid) {
                continue;
            }
            let fdef = &self.prog.fns[fid];
            // Collect calls recorded anywhere inside this fn's spans.
            let file = fdef.span.file.clone();
            for ((f, _, _), callee) in &self.prog.calls {
                if *f != file {
                    continue;
                }
                if let Callee::Fn { id, .. } = callee {
                    work.push(*id);
                }
            }
        }
        for f in &self.prog.fns {
            if f.body.is_none() || f.owner_impl.is_some() || f.owner_trait_id.is_some() {
                continue;
            }
            if matches!(f.vis, Visibility::Pub | Visibility::PubCrate) {
                continue;
            }
            if f.name == "main" || f.name.starts_with('_') {
                continue;
            }
            // Prelude fns are compiler internals.
            if f.module.first().is_some_and(|m| m == PRELUDE_MOD[0]) {
                continue;
            }
            if !reachable.contains(&f.id) {
                self.bag.push_boxed(warn_span(
                    "W-RUST-DEAD-CODE",
                    format!("function `{}` is never used", f.name),
                    &f.span,
                    "remove the function, mark it `pub`, or prefix the name with `_`",
                ));
            }
        }
    }

    /// W-RUST-UNUSED-IMPORT for unused private `use` bindings.
    fn emit_unused_import_warnings(&mut self) {
        let mut to_emit: Vec<(SourceSpan, String)> = Vec::new();
        for (mpath, scope) in &self.prog.modules {
            for u in &scope.uses {
                if u.is_glob || u.is_pub {
                    continue;
                }
                let used = self
                    .use_used
                    .get(&(mpath.clone(), u.local_name.clone()))
                    .copied()
                    .unwrap_or(false);
                if !used && !u.local_name.starts_with('_') {
                    to_emit.push((u.span.clone(), u.local_name.clone()));
                }
            }
        }
        for (span, name) in to_emit {
            self.bag.push_boxed(warn_span(
                "W-RUST-UNUSED-IMPORT",
                format!("unused import: `{name}`"),
                &span,
                "remove the unused `use` declaration",
            ));
        }
    }
}

/// Whether `cur` may be refined to `refined` (inference variables filled structurally).
fn refinement_compatible(cur: &Ty, refined: &Ty) -> bool {
    match (cur, refined) {
        (Ty::Infer, _) | (Ty::IntVar, _) | (Ty::FloatVar, _) => true,
        (Ty::Vec(a), Ty::Vec(b))
        | (Ty::Box(a), Ty::Box(b))
        | (Ty::Rc(a), Ty::Rc(b))
        | (Ty::RefCell(a), Ty::RefCell(b))
        | (Ty::Option(a), Ty::Option(b))
        | (Ty::Slice(a), Ty::Slice(b)) => refinement_compatible(a, b),
        (Ty::Result(a1, a2), Ty::Result(b1, b2))
        | (Ty::BTreeMap(a1, a2), Ty::BTreeMap(b1, b2))
        | (Ty::HashMap(a1, a2), Ty::HashMap(b1, b2)) => {
            refinement_compatible(a1, b1) && refinement_compatible(a2, b2)
        }
        (Ty::Ref { inner: a, .. }, Ty::Ref { inner: b, .. }) => refinement_compatible(a, b),
        (Ty::Tuple(a), Ty::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| refinement_compatible(x, y))
        }
        (a, b) => a.strip_lifetimes() == b.strip_lifetimes(),
    }
}

// --- prelude_mod ---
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

fn sanitize_crate_name(name: &str) -> String {
    name.chars()
        .map(|c| if c == '-' { '_' } else { c })
        .collect()
}

/// Computes the owning `src` directory for a file path (Cargo convention).
fn src_dir_of(path: &str) -> String {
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

fn span_key(span: &SourceSpan) -> (String, usize, usize) {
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

// --- prim_ty_fn ---
#[allow(clippy::vec_box)]
fn prim_ty(
    sema: &mut Sema,
    name: &str,
    last_seg: Option<&PathSegment>,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Ty {
    match name {
        "bool" => Ty::Bool,
        "char" => Ty::Char,
        "str" => Ty::Str,
        "String" => Ty::String,
        "f32" => Ty::Float(super::types::FloatKind::F32),
        "f64" => Ty::Float(super::types::FloatKind::F64),
        "Vec" => Ty::Vec(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "Box" => Ty::Box(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "Rc" => Ty::Rc(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "RefCell" => Ty::RefCell(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "Option" => Ty::Option(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "Result" => {
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let t = args.first().cloned().unwrap_or(Ty::Infer);
            let e = args.get(1).cloned().unwrap_or(Ty::Infer);
            Ty::Result(Box::new(t), Box::new(e))
        }
        "BTreeMap" => {
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let k = args.first().cloned().unwrap_or(Ty::Infer);
            let v = args.get(1).cloned().unwrap_or(Ty::Infer);
            Ty::BTreeMap(Box::new(k), Box::new(v))
        }
        "HashMap" => {
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let k = args.first().cloned().unwrap_or(Ty::Infer);
            let v = args.get(1).cloned().unwrap_or(Ty::Infer);
            Ty::HashMap(Box::new(k), Box::new(v))
        }
        other => {
            if let Some(k) = IntKind::from_name(other) {
                Ty::Int(k)
            } else {
                Ty::Error
            }
        }
    }
}

#[allow(clippy::vec_box)]
fn first_generic_arg(
    sema: &mut Sema,
    seg: Option<&PathSegment>,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Ty {
    resolve_generic_args(sema, seg, mod_path, type_params, errs)
        .into_iter()
        .next()
        .unwrap_or(Ty::Infer)
}

#[allow(clippy::vec_box)]
fn resolve_generic_args(
    sema: &mut Sema,
    seg: Option<&PathSegment>,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Vec<Ty> {
    let Some(seg) = seg else {
        return Vec::new();
    };
    seg.args
        .iter()
        .filter_map(|a| match a {
            GenericArg::Type(te) => Some(resolve_type(sema, te, mod_path, type_params, errs)),
            GenericArg::AssocBinding { ty, .. } => {
                Some(resolve_type(sema, ty, mod_path, type_params, errs))
            }
            _ => None,
        })
        .collect()
}

fn fill_infer_args(mut args: Vec<Ty>, want: usize) -> Vec<Ty> {
    while args.len() < want {
        args.push(Ty::Infer);
    }
    args
}

/// `E-RUST-BIND` with Levenshtein typo suggestions.
pub fn bind_err(
    span: &SourceSpan,
    name: &str,
    sema: &Sema,
    _mod_path: &ModPath,
) -> Box<Diagnostic> {
    bind_err_prog(span, name, &sema.prog)
}

/// `E-RUST-BIND` computed directly from a `CheckedCrate`.
pub fn bind_err_prog(span: &SourceSpan, name: &str, prog: &CheckedCrate) -> Box<Diagnostic> {
    let mut candidates: Vec<&str> = Vec::new();
    for s in &prog.structs {
        candidates.push(s.name.as_str());
    }
    for e in &prog.enums {
        candidates.push(e.name.as_str());
    }
    for t in &prog.traits {
        candidates.push(t.name.as_str());
    }
    for f in &prog.fns {
        candidates.push(f.name.as_str());
    }
    candidates.extend([
        "bool", "char", "str", "String", "Vec", "Option", "Result", "Box", "i32", "i64", "u32",
        "usize", "true", "false",
    ]);
    let mut best: Option<(&str, usize)> = None;
    for c in candidates {
        let d = edit_distance(name, c);
        if d <= 2 && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((c, d));
        }
    }
    let mut d = err_span(
        "E-RUST-BIND",
        "type_check",
        format!("cannot find `{name}` in this scope"),
        span,
        "check the name is declared and in scope",
    );
    if let Some((c, _)) = best {
        d.help = Box::new(vec![format!("a similar name exists: `{c}`")]);
    }
    d
}

/// Compile-time constant integer evaluation (array lengths, const items, bounds checks).
pub fn const_eval_int(sema: &Sema, expr: &Expr, mod_path: &ModPath) -> Option<i128> {
    match &expr.kind {
        ExprKind::Lit(LitExpr::Int { value, .. }) => Some(*value),
        ExprKind::Lit(LitExpr::Char(c)) => Some(i128::from(*c as u32)),
        ExprKind::Lit(LitExpr::Byte(b)) => Some(i128::from(*b)),
        ExprKind::Unary {
            op: super::ast::UnaryOp::Neg,
            expr,
        } => Some(-const_eval_int(sema, expr, mod_path)?),
        ExprKind::Binary { op, lhs, rhs } => {
            let l = const_eval_int(sema, lhs, mod_path)?;
            let r = const_eval_int(sema, rhs, mod_path)?;
            use super::ast::BinOp::*;
            Some(match op {
                Add => l.checked_add(r)?,
                Sub => l.checked_sub(r)?,
                Mul => l.checked_mul(r)?,
                Div => {
                    if r == 0 {
                        return None;
                    }
                    l.checked_div(r)?
                }
                Rem => {
                    if r == 0 {
                        return None;
                    }
                    l.checked_rem(r)?
                }
                Shl => l.checked_shl(u32::try_from(r).ok()?)?,
                Shr => l.checked_shr(u32::try_from(r).ok()?)?,
                BitAnd => l & r,
                BitOr => l | r,
                BitXor => l ^ r,
                _ => return None,
            })
        }
        ExprKind::Path { segments } => {
            if segments.len() == 1 {
                let name = &segments[0].name;
                // Local const lookup.
                let mut cur = mod_path.clone();
                loop {
                    if let Some(scope) = sema.prog.modules.get(&cur) {
                        if let Some(&cid) = scope.consts.get(name) {
                            return sema.prog.consts[cid].int_val.or_else(|| {
                                sema.prog.consts[cid]
                                    .expr
                                    .as_ref()
                                    .and_then(|e| const_eval_int(sema, e, mod_path))
                            });
                        }
                    }
                    if cur.len() <= 1 {
                        break;
                    }
                    cur.pop();
                }
            }
            None
        }
        ExprKind::Cast { expr, .. } => const_eval_int(sema, expr, mod_path),
        _ => None,
    }
}

#[allow(clippy::vec_box)]
fn const_eval_usize(
    sema: &Sema,
    expr: &Expr,
    mod_path: &ModPath,
    errs: &mut Vec<Box<Diagnostic>>,
) -> Option<usize> {
    match const_eval_int(sema, expr, mod_path) {
        Some(v) if v >= 0 => usize::try_from(v).ok(),
        _ => {
            errs.push(err_span(
                "E-RUST-TYPE",
                "type_check",
                "array length must be a non-negative integer constant",
                &expr.span,
                "use a literal or `const` item for the array length",
            ));
            None
        }
    }
}

// --- prim_ty_simple_fn ---
fn prim_ty_simple(name: &str) -> Ty {
    match name {
        "bool" => Ty::Bool,
        "char" => Ty::Char,
        "str" => Ty::Str,
        "String" => Ty::String,
        "f32" => Ty::Float(super::types::FloatKind::F32),
        "f64" => Ty::Float(super::types::FloatKind::F64),
        "Vec" => Ty::Vec(Box::new(Ty::Infer)),
        "Box" => Ty::Box(Box::new(Ty::Infer)),
        "Rc" => Ty::Rc(Box::new(Ty::Infer)),
        "RefCell" => Ty::RefCell(Box::new(Ty::Infer)),
        "Option" => Ty::Option(Box::new(Ty::Infer)),
        "Result" => Ty::Result(Box::new(Ty::Infer), Box::new(Ty::Infer)),
        "BTreeMap" => Ty::BTreeMap(Box::new(Ty::Infer), Box::new(Ty::Infer)),
        "HashMap" => Ty::HashMap(Box::new(Ty::Infer), Box::new(Ty::Infer)),
        other => IntKind::from_name(other).map(Ty::Int).unwrap_or(Ty::Error),
    }
}

/// Resolves a type expr within a FnChecker context (with its module + subst params).
fn resolve_type_pub_of(ck: &mut FnChecker, t: &TypeExpr) -> Ty {
    let params = ck.fdef().type_params.clone();
    let module = ck.module.clone();
    // Build a temporary resolver shim: reuse the free resolve_type with a dummy Sema is not
    // possible; instead resolve against prog directly.
    resolve_type_in(ck.prog, t, &module, &params, &mut |d| ck.error(d))
}

fn resolve_type_in(
    prog: &CheckedCrate,
    t: &TypeExpr,
    _module: &ModPath,
    type_params: &[String],
    emit: &mut dyn FnMut(Box<Diagnostic>),
) -> Ty {
    match &t.kind {
        TypeExprKind::Unit => Ty::Unit,
        TypeExprKind::Never => Ty::Never,
        TypeExprKind::Infer => Ty::Infer,
        TypeExprKind::Ref {
            lifetime,
            mutable,
            inner,
        } => Ty::Ref {
            mutable: *mutable,
            lifetime: lifetime.clone(),
            inner: Box::new(resolve_type_in(prog, inner, _module, type_params, emit)),
        },
        TypeExprKind::Slice(inner) => Ty::Slice(Box::new(resolve_type_in(
            prog,
            inner,
            _module,
            type_params,
            emit,
        ))),
        TypeExprKind::Array { elem, len } => {
            let it = resolve_type_in(prog, elem, _module, type_params, emit);
            let n = const_eval_int_prog(prog, len, _module)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(0);
            Ty::Array {
                elem: Box::new(it),
                len: n,
            }
        }
        TypeExprKind::Tuple(ts) => {
            if ts.is_empty() {
                Ty::Unit
            } else {
                Ty::Tuple(
                    ts.iter()
                        .map(|x| resolve_type_in(prog, x, _module, type_params, emit))
                        .collect(),
                )
            }
        }
        TypeExprKind::Path(tp) => {
            let segs: Vec<String> = tp.segments.iter().map(|s| s.name.clone()).collect();
            if segs.len() == 1 && type_params.contains(&segs[0]) {
                return Ty::TypeParam(segs[0].clone());
            }
            if segs[0] == "Self" {
                if segs.len() == 1 {
                    return Ty::TypeParam("Self".to_owned());
                }
                return Ty::AssocType {
                    base: Box::new(Ty::TypeParam("Self".to_owned())),
                    name: segs[1].clone(),
                };
            }
            resolve_type_path_in(prog, &segs, tp, _module, type_params, emit)
        }
        TypeExprKind::DynTrait(bounds) => {
            if let Some(b) = bounds.first() {
                let name = b
                    .path
                    .segments
                    .last()
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                if let Some(tid) = prog.traits.iter().find(|t| t.name == name).map(|t| t.id) {
                    return Ty::DynTrait {
                        trait_id: tid,
                        args: Vec::new(),
                    };
                }
            }
            Ty::Error
        }
        _ => {
            emit(unsupported_diag(
                &t.span,
                "type",
                "this type form is outside the supported subset",
            ));
            Ty::Error
        }
    }
}

fn resolve_type_path_in(
    prog: &CheckedCrate,
    segs: &[String],
    tp: &TypePath,
    module: &ModPath,
    _type_params: &[String],
    _emit: &mut dyn FnMut(Box<Diagnostic>),
) -> Ty {
    // Single-segment: primitives, locals.
    if segs.len() == 1 {
        let name = &segs[0];
        if matches!(
            name.as_str(),
            "Vec" | "Box" | "Rc" | "RefCell" | "Option" | "Result" | "BTreeMap" | "HashMap"
        ) {
            let args = generic_args_in(prog, tp, module, _type_params, _emit);
            return match name.as_str() {
                "Vec" => Ty::Vec(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "Box" => Ty::Box(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "Rc" => Ty::Rc(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "RefCell" => Ty::RefCell(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "Option" => Ty::Option(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "Result" => Ty::Result(
                    Box::new(args.first().cloned().unwrap_or(Ty::Infer)),
                    Box::new(args.get(1).cloned().unwrap_or(Ty::Infer)),
                ),
                "BTreeMap" => Ty::BTreeMap(
                    Box::new(args.first().cloned().unwrap_or(Ty::Infer)),
                    Box::new(args.get(1).cloned().unwrap_or(Ty::Infer)),
                ),
                _ => Ty::HashMap(
                    Box::new(args.first().cloned().unwrap_or(Ty::Infer)),
                    Box::new(args.get(1).cloned().unwrap_or(Ty::Infer)),
                ),
            };
        }
        let prim = prim_ty_simple(name);
        if prim != Ty::Error {
            return prim;
        }
        let mut cur = module.clone();
        loop {
            if let Some(scope) = prog.modules.get(&cur) {
                if let Some(&id) = scope.structs.get(name) {
                    let args = generic_args_in(prog, tp, module, _type_params, _emit);
                    return Ty::Struct {
                        id,
                        args: fill_infer_args(args, prog.structs[id].type_params.len()),
                    };
                }
                if let Some(&id) = scope.enums.get(name) {
                    let args = generic_args_in(prog, tp, module, _type_params, _emit);
                    return Ty::Enum {
                        id,
                        args: fill_infer_args(args, prog.enums[id].type_params.len()),
                    };
                }
                if let Some(&id) = scope.traits.get(name) {
                    return Ty::DynTrait {
                        trait_id: id,
                        args: Vec::new(),
                    };
                }
                for u in &scope.uses {
                    if !u.is_glob && u.local_name == *name {
                        return resolve_type_path_in(
                            prog,
                            &u.target_path.clone(),
                            tp,
                            &cur,
                            _type_params,
                            _emit,
                        );
                    }
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        return Ty::Error;
    }
    // Multi-segment: canonicalize.
    let first = segs[0].as_str();
    let canon: Vec<String> = match first {
        "crate" => {
            let mut v = vec![module[0].clone()];
            v.extend(segs[1..].iter().cloned());
            v
        }
        "self" => {
            let mut v = module.clone();
            v.extend(segs[1..].iter().cloned());
            v
        }
        "super" => {
            let mut v = module.clone();
            v.pop();
            if v.is_empty() {
                v.push(module[0].clone());
            }
            v.extend(segs[1..].iter().cloned());
            v
        }
        _ => segs.to_vec(),
    };
    // std roots.
    if is_virtual_std_root(&canon[0]) {
        let last = canon.last().unwrap().as_str();
        let prim = prim_ty_simple(last);
        if prim != Ty::Error {
            return prim;
        }
        return Ty::Error;
    }
    let name = canon.last().unwrap();
    let mod_prefix = &canon[..canon.len() - 1];
    if let Some(scope) = prog.modules.get(mod_prefix) {
        if let Some(&id) = scope.structs.get(name) {
            let args = generic_args_in(prog, tp, module, _type_params, _emit);
            return Ty::Struct {
                id,
                args: fill_infer_args(args, prog.structs[id].type_params.len()),
            };
        }
        if let Some(&id) = scope.enums.get(name) {
            let args = generic_args_in(prog, tp, module, _type_params, _emit);
            return Ty::Enum {
                id,
                args: fill_infer_args(args, prog.enums[id].type_params.len()),
            };
        }
        if let Some(&id) = scope.traits.get(name) {
            return Ty::DynTrait {
                trait_id: id,
                args: Vec::new(),
            };
        }
    }
    Ty::Error
}

fn generic_args_in(
    prog: &CheckedCrate,
    tp: &TypePath,
    module: &ModPath,
    type_params: &[String],
    emit: &mut dyn FnMut(Box<Diagnostic>),
) -> Vec<Ty> {
    let Some(seg) = tp.segments.last() else {
        return Vec::new();
    };
    seg.args
        .iter()
        .filter_map(|a| match a {
            GenericArg::Type(te) => Some(resolve_type_in(prog, te, module, type_params, emit)),
            _ => None,
        })
        .collect()
}

// --- register_impl ---
impl<'a> Sema<'a> {
    fn register_impl(&mut self, i: &ImplItem, mod_path: &ModPath) {
        let id = self.prog.impls.len();
        let type_params: Vec<String> = i
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let self_ty = self.resolve_type_pub(&i.self_ty, mod_path, &type_params);
        let (trait_id, trait_name) = i.trait_ref.as_ref().map_or((None, None), |tp| {
            let name = tp.segments.last().map(|s| s.name.clone());
            let tid = name.as_deref().and_then(|n| self.find_trait_by_name(n));
            (tid, name)
        });
        let mut methods = BTreeMap::new();
        let mut assoc_types = BTreeMap::new();
        let mut bounds: Vec<TraitBoundInfo> = Vec::new();
        for p in &i.generics.params {
            if let GenericParamKind::Type {
                name, bounds: bs, ..
            } = &p.kind
            {
                for b in bs {
                    bounds.push(self.make_bound_info(name, b));
                }
            }
        }
        self.prog.impls.push(ImplDef {
            id,
            module: mod_path.clone(),
            type_params: type_params.clone(),
            trait_bounds: bounds,
            trait_id,
            trait_name: trait_name.clone(),
            self_ty: self_ty.clone(),
            assoc_types: BTreeMap::new(),
            methods: BTreeMap::new(),
            span: i.span.clone(),
        });
        for item in &i.items {
            match item {
                ImplAssocItem::Fn(f, vis) => {
                    let fid =
                        self.register_fn(f, mod_path, vis, Some(id), trait_id, Some(&self_ty), &[]);
                    methods.insert(f.name.clone(), fid);
                }
                ImplAssocItem::TypeAlias { name, ty, .. } => {
                    let rty = self.resolve_type_pub(ty, mod_path, &type_params);
                    assoc_types.insert(name.clone(), rty);
                }
                ImplAssocItem::Const { .. } => {}
            }
        }
        if let Some(imp) = self.prog.impls.get_mut(id) {
            imp.methods = methods;
            imp.assoc_types = assoc_types;
        }
        // Record Drop impls for RAII glue.
        if trait_name.as_deref() == Some("Drop") {
            match &self_ty {
                Ty::Struct { id: sid, .. } => {
                    if let Some(&drop_fn) = self.prog.impls[id].methods.get("drop") {
                        self.prog.drop_impls_struct.insert(*sid, drop_fn);
                    }
                }
                Ty::Enum { id: eid, .. } => {
                    if let Some(&drop_fn) = self.prog.impls[id].methods.get("drop") {
                        self.prog.drop_impls_enum.insert(*eid, drop_fn);
                    }
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------------
    // Public type resolution used across registration (lenient: errors recorded).
    // ------------------------------------------------------------------

    pub fn resolve_type_pub(
        &mut self,
        ty: &TypeExpr,
        mod_path: &ModPath,
        type_params: &[String],
    ) -> Ty {
        let mut errs = Vec::new();
        let out = resolve_type(self, ty, mod_path, type_params, &mut errs);
        for d in errs {
            self.bag.push_boxed(d);
        }
        out
    }

    /// Looks up a visible type-namespace item named `name` from `mod_path`.
    pub fn lookup_type_name(&mut self, name: &'static str, mod_path: &ModPath) -> TypeRes {
        // Primitives first.
        let prim: Option<&'static str> = match name {
            "bool" | "char" | "str" | "String" | "Vec" | "Box" | "Rc" | "RefCell" | "Option"
            | "Result" | "BTreeMap" | "HashMap" | "i8" | "i16" | "i32" | "i64" | "isize" | "u8"
            | "u16" | "u32" | "u64" | "usize" | "f32" | "f64" => Some(name),
            _ => None,
        };
        if let Some(p) = prim {
            return TypeRes::Prim(p);
        }
        self.lookup_type_path(&[name.to_owned()], mod_path, None)
    }

    /// Resolves a type path of segments against modules and `use` bindings.
    pub fn lookup_type_path(
        &mut self,
        segs: &[String],
        mod_path: &ModPath,
        use_span: Option<&SourceSpan>,
    ) -> TypeRes {
        let Some(first) = segs.first() else {
            return TypeRes::NotFound;
        };
        // Primitive / virtual-std type names first (single-segment).
        if segs.len() == 1 {
            if matches!(
                first.as_str(),
                "bool"
                    | "char"
                    | "str"
                    | "String"
                    | "Vec"
                    | "Box"
                    | "Rc"
                    | "RefCell"
                    | "Option"
                    | "Result"
                    | "BTreeMap"
                    | "HashMap"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "isize"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "usize"
                    | "f32"
                    | "f64"
            ) {
                let name: &'static str = match first.as_str() {
                    "bool" => "bool",
                    "char" => "char",
                    "str" => "str",
                    "String" => "String",
                    "Vec" => "Vec",
                    "Box" => "Box",
                    "Rc" => "Rc",
                    "RefCell" => "RefCell",
                    "Option" => "Option",
                    "Result" => "Result",
                    "BTreeMap" => "BTreeMap",
                    "HashMap" => "HashMap",
                    "i8" => "i8",
                    "i16" => "i16",
                    "i32" => "i32",
                    "i64" => "i64",
                    "isize" => "isize",
                    "u8" => "u8",
                    "u16" => "u16",
                    "u32" => "u32",
                    "u64" => "u64",
                    "usize" => "usize",
                    "f32" => "f32",
                    _ => "f64",
                };
                return TypeRes::Prim(name);
            }
            if let Some(res) = self.lookup_local_type(first, mod_path) {
                return res;
            }
            // Use bindings.
            if let Some(target) = self.resolve_use_name(first, mod_path, use_span) {
                return self.lookup_type_path(&target, mod_path, use_span);
            }
        }
        // Absolute / multi-segment paths.
        let canonical = self.canonicalize_path(segs, mod_path);
        if let Some(c) = &canonical {
            return self.lookup_absolute_type(c, segs, mod_path, use_span);
        }
        TypeRes::NotFound
    }

    fn lookup_local_type(&self, name: &str, mod_path: &ModPath) -> Option<TypeRes> {
        // Walk from current module up to crate root.
        let mut cur = mod_path.clone();
        loop {
            if let Some(scope) = self.prog.modules.get(&cur) {
                if let Some(&id) = scope.structs.get(name) {
                    return Some(TypeRes::Struct(id));
                }
                if let Some(&id) = scope.enums.get(name) {
                    return Some(TypeRes::Enum(id));
                }
                if let Some(&id) = scope.traits.get(name) {
                    return Some(TypeRes::Trait(id));
                }
                if scope.type_aliases.contains_key(name) {
                    return Some(TypeRes::Alias(cur.clone(), name.to_owned()));
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        None
    }

    /// Finds a `use` binding for `name`, marking it used.
    fn resolve_use_name(
        &mut self,
        name: &str,
        mod_path: &ModPath,
        _use_span: Option<&SourceSpan>,
    ) -> Option<Vec<String>> {
        let mut cur = mod_path.clone();
        loop {
            if let Some(scope) = self.prog.modules.get(&cur) {
                for u in &scope.uses {
                    if !u.is_glob && u.local_name == name {
                        self.use_used.insert((cur.clone(), name.to_owned()), true);
                        return Some(u.target_path.clone());
                    }
                }
                // Glob bindings: try appending.
                for u in &scope.uses {
                    if u.is_glob {
                        let mut t = u.target_path.clone();
                        t.push(name.to_owned());
                        return Some(t);
                    }
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        None
    }
}

// --- register_struct ---
impl<'a> Sema<'a> {
    fn register_struct(
        &mut self,
        s: &StructItem,
        mod_path: &ModPath,
        vis: &Visibility,
        attrs: &[Attr],
    ) {
        let id = self.prog.structs.len();
        let type_params: Vec<String> = s
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        // Pre-register for recursive field references (`struct Node { next: Box<Node> }`).
        self.prog.structs.push(StructDef {
            id,
            name: s.name.clone(),
            module: mod_path.clone(),
            vis: vis.clone(),
            type_params: type_params.clone(),
            is_tuple: false,
            is_unit: false,
            fields: Vec::new(),
            derives: parse_derives(attrs),
            span: s.span.clone(),
        });
        if let Some(scope) = self.prog.modules.get_mut(mod_path) {
            scope.structs.insert(s.name.clone(), id);
        }
        let (is_tuple, is_unit, fields) = match &s.kind {
            StructKind::Named(fs) => (
                false,
                false,
                fs.iter()
                    .map(|f| StructFieldInfo {
                        name: f.name.clone(),
                        vis: f.vis.clone(),
                        ty: self.resolve_type_pub(&f.ty, mod_path, &type_params),
                        span: f.span.clone(),
                    })
                    .collect(),
            ),
            StructKind::Tuple(fs) => (
                true,
                false,
                fs.iter()
                    .enumerate()
                    .map(|(i, f)| StructFieldInfo {
                        name: i.to_string(),
                        vis: f.vis.clone(),
                        ty: self.resolve_type_pub(&f.ty, mod_path, &type_params),
                        span: f.span.clone(),
                    })
                    .collect(),
            ),
            StructKind::Unit => (false, true, Vec::new()),
        };
        if let Some(def) = self.prog.structs.get_mut(id) {
            def.is_tuple = is_tuple;
            def.is_unit = is_unit;
            def.fields = fields;
        }
    }

    fn register_enum(
        &mut self,
        e: &EnumItem,
        mod_path: &ModPath,
        vis: &Visibility,
        attrs: &[Attr],
    ) {
        let id = self.prog.enums.len();
        let type_params: Vec<String> = e
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        // Pre-register the enum so variants may reference it recursively (`Box<Expr>`).
        self.prog.enums.push(EnumDef {
            id,
            name: e.name.clone(),
            module: mod_path.clone(),
            vis: vis.clone(),
            type_params: type_params.clone(),
            variants: Vec::new(),
            derives: parse_derives(attrs),
            span: e.span.clone(),
        });
        if let Some(scope) = self.prog.modules.get_mut(mod_path) {
            scope.enums.insert(e.name.clone(), id);
        }
        let variants: Vec<EnumVariantInfo> = e
            .variants
            .iter()
            .enumerate()
            .map(|(tag, v)| {
                let (is_tuple, is_struct, fields) = match &v.kind {
                    VariantKind::Unit => (false, false, Vec::new()),
                    VariantKind::Tuple(ts) => (
                        true,
                        false,
                        ts.iter()
                            .enumerate()
                            .map(|(i, t)| {
                                (
                                    i.to_string(),
                                    self.resolve_type_pub(t, mod_path, &type_params),
                                )
                            })
                            .collect(),
                    ),
                    VariantKind::Struct(fs) => (
                        false,
                        true,
                        fs.iter()
                            .map(|f| {
                                (
                                    f.name.clone(),
                                    self.resolve_type_pub(&f.ty, mod_path, &type_params),
                                )
                            })
                            .collect(),
                    ),
                };
                EnumVariantInfo {
                    name: v.name.clone(),
                    tag: tag as u32,
                    is_tuple,
                    is_struct,
                    fields,
                    span: v.span.clone(),
                }
            })
            .collect();
        if let Some(def) = self.prog.enums.get_mut(id) {
            def.variants = variants;
        }
    }

    fn register_trait(&mut self, t: &TraitItem, mod_path: &ModPath, vis: &Visibility) {
        let id = self.prog.traits.len();
        let type_params: Vec<String> = t
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let supertraits: Vec<(TraitId, SourceSpan)> = t
            .supertraits
            .iter()
            .filter_map(|b| {
                let name = b.path.segments.last().map(|s| s.name.as_str())?;
                self.find_trait_by_name(name)
                    .map(|tid| (tid, b.span.clone()))
            })
            .collect();
        let assoc_types: Vec<(String, SourceSpan)> = t
            .assoc_types
            .iter()
            .map(|a: &AssocTypeDecl| (a.name.clone(), a.span.clone()))
            .collect();
        let methods: Vec<TraitMethodSig> = t
            .methods
            .iter()
            .map(|m| {
                let mut param_tys = Vec::new();
                let mut has_self = false;
                let mut self_mut = false;
                let mut self_by_value = false;
                for p in &m.params {
                    if p.is_self {
                        has_self = true;
                        if let Some(SelfKind::Ref { is_mut }) = p.self_kind {
                            self_mut = is_mut;
                        }
                        if matches!(p.self_kind, Some(SelfKind::Value { .. })) {
                            self_by_value = true;
                        }
                        continue;
                    }
                    param_tys.push(self.resolve_type_pub(&p.ty, mod_path, &type_params));
                }
                let ret_ty = m
                    .ret_ty
                    .as_ref()
                    .map(|t| self.resolve_type_pub(t, mod_path, &type_params))
                    .unwrap_or(Ty::Unit);
                TraitMethodSig {
                    name: m.name.clone(),
                    has_self,
                    self_mut,
                    self_by_value,
                    param_tys,
                    ret_ty,
                    default_body: m.body.clone(),
                    ast_fn: m.clone(),
                    span: m.span.clone(),
                }
            })
            .collect();
        let def = TraitDef {
            id,
            name: t.name.clone(),
            module: mod_path.clone(),
            vis: vis.clone(),
            type_params,
            supertraits,
            assoc_types,
            methods,
            span: t.span.clone(),
        };
        self.prog.traits.push(def);
        if let Some(scope) = self.prog.modules.get_mut(mod_path) {
            scope.traits.insert(t.name.clone(), id);
        }
    }

    fn find_trait_by_name(&self, name: &str) -> Option<TraitId> {
        self.prog
            .traits
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.id)
    }
}

// --- register_uses ---
impl<'a> Sema<'a> {
    fn register_uses(
        &mut self,
        tree: &UseTree,
        mod_path: &ModPath,
        vis: &Visibility,
        span: &SourceSpan,
    ) {
        let mut flat: Vec<(Vec<String>, Option<String>, bool, SourceSpan)> = Vec::new();
        flatten_use_tree(tree, &mut Vec::new(), &mut flat);
        for (segs, alias, is_glob, sp) in flat {
            if segs.is_empty() {
                continue;
            }
            // Resolve leading `crate`/`self`/`super`.
            let resolved = self.resolve_use_prefix(&segs, mod_path, span);
            let Some(mut target) = resolved else {
                continue;
            };
            // External crate check.
            let first = target.first().cloned().unwrap_or_default();
            if !self.prog.modules.contains_key(std::slice::from_ref(&first))
                && !is_virtual_std_root(&first)
                && first != "crate"
                && segs[0] != "self"
                && segs[0] != "super"
                && segs[0] != "crate"
            {
                let mut d = err_span(
                    "E-RUST-EXTERNAL-CRATE-UNSUPPORTED",
                    "import",
                    format!(
                        "external crates.io dependency `{first}` is unsupported in offline mode"
                    ),
                    &sp,
                    "only local workspace crates and virtual `core`/`alloc`/`std` are resolvable offline",
                );
                d.category = "unsupported_feature".to_owned();
                self.bag.push_boxed(d);
                continue;
            }
            // Unsupported host std paths.
            if is_virtual_std_root(&first) {
                let joined = target.join("::");
                if let Some(reason) = unsupported_host_std_reason(&joined) {
                    self.bag.push_boxed(unsupported_diag(&sp, &joined, reason));
                    continue;
                }
                if !is_supported_std_path(&joined) && !joined.starts_with("std::prelude") {
                    self.bag.push_boxed(unsupported_diag(
                        &sp,
                        &joined,
                        "this `std` submodule is outside the virtual deterministic core subset",
                    ));
                    continue;
                }
            }
            let local = alias.clone().unwrap_or_else(|| {
                if is_glob {
                    String::new()
                } else {
                    target.last().cloned().unwrap_or_default()
                }
            });
            // std paths resolve directly; local paths are validated lazily at use.
            if let Some(scope) = self.prog.modules.get_mut(mod_path) {
                scope.uses.push(UseBinding {
                    local_name: local.clone(),
                    target_path: std::mem::take(&mut target),
                    is_pub: matches!(vis, Visibility::Pub),
                    is_glob,
                    span: sp.clone(),
                });
                if !is_glob {
                    self.use_used.insert((mod_path.clone(), local), false);
                }
            }
        }
    }

    /// Resolves `crate`/`self`/`super` prefixes of a use path to a canonical module path.
    fn resolve_use_prefix(
        &self,
        segs: &[String],
        mod_path: &ModPath,
        _span: &SourceSpan,
    ) -> Option<Vec<String>> {
        let first = segs[0].as_str();
        let mut out: Vec<String>;
        match first {
            "crate" => {
                out = vec![mod_path[0].clone()];
                out.extend(segs[1..].iter().cloned());
            }
            "self" => {
                out = mod_path.clone();
                out.extend(segs[1..].iter().cloned());
            }
            "super" => {
                let mut base = mod_path.clone();
                base.pop();
                if base.is_empty() {
                    base.push(mod_path[0].clone());
                }
                out = base;
                out.extend(segs[1..].iter().cloned());
            }
            _ => {
                out = segs.to_vec();
            }
        }
        Some(out)
    }

    // ------------------------------------------------------------------
    // Declaration registration
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn register_fn(
        &mut self,
        f: &FnItem,
        mod_path: &ModPath,
        vis: &Visibility,
        owner_impl: Option<ImplId>,
        owner_trait: Option<TraitId>,
        self_ty: Option<&Ty>,
        _attrs: &[Attr],
    ) -> FnId {
        let id = self.prog.fns.len();
        let type_params: Vec<String> = f
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let lifetime_params: Vec<(String, Vec<String>, SourceSpan)> = f
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Lifetime { name, bounds } => {
                    Some((name.clone(), bounds.clone(), p.span.clone()))
                }
                _ => None,
            })
            .collect();
        let mut bounds: Vec<TraitBoundInfo> = Vec::new();
        for p in &f.generics.params {
            if let GenericParamKind::Type {
                name, bounds: bs, ..
            } = &p.kind
            {
                for b in bs {
                    bounds.push(self.make_bound_info(name, b));
                }
            }
        }
        for wp in &f.generics.where_clause {
            if let TypeExprKind::Path(tp) = &wp.target_ty.kind {
                if let Some(tname) = tp.segments.first().map(|s| s.name.clone()) {
                    for b in &wp.bounds {
                        bounds.push(self.make_bound_info(&tname, b));
                    }
                }
            }
        }
        let mut param_names = Vec::new();
        let mut param_muts = Vec::new();
        let mut param_tys = Vec::new();
        let mut param_spans = Vec::new();
        let mut ast_params = Vec::new();
        let mut has_self = false;
        let mut self_mut = false;
        let mut self_by_value = false;
        for FnParam {
            pat,
            ty,
            is_self,
            self_kind,
            span,
        } in &f.params
        {
            if *is_self {
                has_self = true;
                let base = self_ty.cloned().unwrap_or(Ty::Infer);
                let (sk_mut, by_value) = match self_kind {
                    Some(SelfKind::Value { is_mut }) => (*is_mut, true),
                    Some(SelfKind::Ref { is_mut }) => (*is_mut, false),
                    None => (false, false),
                };
                self_mut = sk_mut;
                self_by_value = by_value;
                let sty = match self_kind {
                    Some(SelfKind::Ref { is_mut }) => Ty::Ref {
                        mutable: *is_mut,
                        lifetime: None,
                        inner: Box::new(base),
                    },
                    _ => base,
                };
                param_names.push("self".to_owned());
                param_muts.push(sk_mut);
                param_tys.push(sty);
                param_spans.push(span.clone());
                ast_params.push(pat.clone());
                continue;
            }
            let pty = self.resolve_type_pub(ty, mod_path, &type_params);
            param_names.push(pattern_binding_name(pat));
            param_muts.push(pattern_is_mut(pat));
            param_tys.push(pty);
            param_spans.push(span.clone());
            ast_params.push(pat.clone());
        }
        let ret_ty = f
            .ret_ty
            .as_ref()
            .map(|t| self.resolve_type_pub(t, mod_path, &type_params))
            .unwrap_or(Ty::Unit);
        let qualified = if let Some(st) = self_ty {
            format!("{}::{}", st.display_in(&self.prog), f.name)
        } else {
            format!("{}::{}", mod_path.join("::"), f.name)
        };
        let def = FnDef {
            id,
            name: f.name.clone(),
            qualified_name: qualified,
            module: mod_path.clone(),
            vis: vis.clone(),
            owner_impl,
            owner_self_ty: self_ty.cloned(),
            owner_trait_id: owner_trait,
            type_params,
            lifetime_params,
            trait_bounds: bounds,
            has_self,
            self_mut,
            self_by_value,
            param_names,
            param_muts,
            param_tys,
            param_spans,
            ret_ty,
            ret_span: f.ret_ty.as_ref().map(|t| t.span.clone()),
            sig_span: f.sig_span.clone(),
            span: f.span.clone(),
            body: f.body.clone(),
            ast_params,
            generics: f.generics.clone(),
        };
        self.prog.fns.push(def);
        if owner_impl.is_none() && owner_trait.is_none() {
            if let Some(scope) = self.prog.modules.get_mut(mod_path) {
                scope.fns.insert(f.name.clone(), id);
            }
        }
        if f.name == "main" && owner_impl.is_none() && owner_trait.is_none() {
            self.prog.main_fn = Some(id);
        }
        id
    }

    fn make_bound_info(&self, type_param: &str, b: &TypeBound) -> TraitBoundInfo {
        TraitBoundInfo {
            type_param: type_param.to_owned(),
            trait_name: b
                .path
                .segments
                .last()
                .map(|s| s.name.clone())
                .unwrap_or_default(),
            trait_id: None,
            span: b.span.clone(),
        }
    }
}

// --- resolve_type_fn ---
// ============================================================================
// TypeExpr -> Ty resolution
// ============================================================================

/// Resolves a syntactic type expression to a semantic `Ty`, collecting diagnostics.
#[allow(clippy::vec_box)]
pub fn resolve_type(
    sema: &mut Sema,
    ty: &TypeExpr,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Ty {
    match &ty.kind {
        TypeExprKind::Unit => Ty::Unit,
        TypeExprKind::Never => Ty::Never,
        TypeExprKind::Infer => Ty::Infer,
        TypeExprKind::Ref {
            lifetime,
            mutable,
            inner,
        } => {
            let it = resolve_type(sema, inner, mod_path, type_params, errs);
            // `&str` stays a string ref; `&[T]` stays slice ref.
            Ty::Ref {
                mutable: *mutable,
                lifetime: lifetime.clone(),
                inner: Box::new(it),
            }
        }
        TypeExprKind::RawPtr { .. } => {
            errs.push(unsupported_diag(
                &ty.span,
                "raw-pointer",
                "raw pointers permit unchecked memory access outside the Safe Rust 2024 boundary",
            ));
            Ty::Error
        }
        TypeExprKind::Slice(inner) => {
            let it = resolve_type(sema, inner, mod_path, type_params, errs);
            Ty::Slice(Box::new(it))
        }
        TypeExprKind::Array { elem, len } => {
            let it = resolve_type(sema, elem, mod_path, type_params, errs);
            let n = const_eval_usize(sema, len, mod_path, errs).unwrap_or(0);
            Ty::Array {
                elem: Box::new(it),
                len: n,
            }
        }
        TypeExprKind::Tuple(ts) => {
            if ts.is_empty() {
                Ty::Unit
            } else {
                Ty::Tuple(
                    ts.iter()
                        .map(|t| resolve_type(sema, t, mod_path, type_params, errs))
                        .collect(),
                )
            }
        }
        TypeExprKind::DynTrait(bounds) => {
            if let Some(b) = bounds.first() {
                let name = b
                    .path
                    .segments
                    .last()
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                if let Some(tid) = sema.find_trait_by_name(&name) {
                    let args = resolve_generic_args(
                        sema,
                        b.path.segments.last(),
                        mod_path,
                        type_params,
                        errs,
                    );
                    return Ty::DynTrait {
                        trait_id: tid,
                        args,
                    };
                }
                errs.push(bind_err(&b.span, &name, sema, mod_path));
            }
            Ty::Error
        }
        TypeExprKind::ImplTrait(_) => {
            errs.push(unsupported_diag(
                &ty.span,
                "impl-trait",
                "`impl Trait` in argument/return position is outside the supported core subset",
            ));
            Ty::Error
        }
        TypeExprKind::FnPtr { params, ret } => {
            let ps = params
                .iter()
                .map(|t| resolve_type(sema, t, mod_path, type_params, errs))
                .collect();
            let r = ret
                .as_ref()
                .map(|t| resolve_type(sema, t, mod_path, type_params, errs))
                .unwrap_or(Ty::Unit);
            Ty::FnPtr {
                params: ps,
                ret: Box::new(r),
            }
        }
        TypeExprKind::QualifiedAssoc { .. } => {
            errs.push(unsupported_diag(
                &ty.span,
                "qualified-assoc",
                "fully-qualified associated-type paths are outside the supported core subset",
            ));
            Ty::Error
        }
        TypeExprKind::Path(tp) => resolve_type_path(sema, tp, mod_path, type_params, errs),
    }
}

#[allow(clippy::vec_box)]
fn resolve_type_path(
    sema: &mut Sema,
    tp: &TypePath,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Ty {
    let segs: Vec<String> = tp.segments.iter().map(|s| s.name.clone()).collect();
    if segs.is_empty() {
        return Ty::Error;
    }
    // Type parameter.
    if segs.len() == 1 && type_params.contains(&segs[0]) {
        return Ty::TypeParam(segs[0].clone());
    }
    // Arg-less primitive types resolve without a module lookup (generic std types such as
    // `Vec<T>` must flow through `prim_ty` so their generic arguments are resolved).
    if segs.len() == 1
        && tp.segments.last().is_some_and(|s| s.args.is_empty())
        && !matches!(
            segs[0].as_str(),
            "Vec" | "Box" | "Rc" | "RefCell" | "Option" | "Result" | "BTreeMap" | "HashMap"
        )
    {
        let prim = prim_ty_simple(&segs[0]);
        if prim != Ty::Error {
            return prim;
        }
    }
    if segs[0] == "Self" {
        if segs.len() == 1 {
            return Ty::TypeParam("Self".to_owned());
        }
        // Self::AssocType
        return Ty::AssocType {
            base: Box::new(Ty::TypeParam("Self".to_owned())),
            name: segs[1].clone(),
        };
    }
    let last_seg = tp.segments.last();
    let res = sema.lookup_type_path(&segs, mod_path, Some(&tp.span));
    match res {
        TypeRes::Prim(name) => prim_ty(sema, name, last_seg, mod_path, type_params, errs),
        TypeRes::Struct(id) => {
            let def = &sema.prog.structs[id];
            let params = def.type_params.clone();
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let args = fill_infer_args(args, params.len());
            Ty::Struct { id, args }
        }
        TypeRes::Enum(id) => {
            let def = &sema.prog.enums[id];
            let params = def.type_params.clone();
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let args = fill_infer_args(args, params.len());
            Ty::Enum { id, args }
        }
        TypeRes::Trait(id) => {
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            Ty::DynTrait { trait_id: id, args }
        }
        TypeRes::Alias(m, name) => {
            let aliased = sema
                .prog
                .modules
                .get(&m)
                .and_then(|s| s.type_aliases.get(&name))
                .map(|(_, te, _)| te.clone());
            if let Some(te) = aliased {
                resolve_type(sema, &te, &m, type_params, errs)
            } else {
                Ty::Error
            }
        }
        TypeRes::NotFound => {
            // Assoc type on a type param: `T::Item`.
            if segs.len() == 2 && type_params.contains(&segs[0]) {
                return Ty::AssocType {
                    base: Box::new(Ty::TypeParam(segs[0].clone())),
                    name: segs[1].clone(),
                };
            }
            errs.push(bind_err(&tp.span, &segs.join("::"), sema, mod_path));
            Ty::Error
        }
    }
}

// --- sema_2 ---
// ============================================================================
// Post-registration validation: trait impl completeness, bound resolution
// ============================================================================

impl<'a> Sema<'a> {
    /// Validates trait impls (missing methods/assoc types/signature mismatch) and
    /// resolves `trait_id`s inside fn bound tables.
    pub fn validate_traits(&mut self) {
        // Resolve trait ids for fn bounds.
        let mut all_bounds: Vec<(usize, Vec<TraitBoundInfo>)> = Vec::new();
        for f in &self.prog.fns {
            all_bounds.push((f.id, f.trait_bounds.clone()));
        }
        for (fid, bounds) in all_bounds {
            let resolved: Vec<TraitBoundInfo> = bounds
                .into_iter()
                .map(|mut b| {
                    b.trait_id = self.find_trait_by_name(&b.trait_name);
                    b
                })
                .collect();
            self.prog.fns[fid].trait_bounds = resolved;
        }
        // Validate impls.
        for imp in self.prog.impls.clone() {
            let Some(tid) = imp.trait_id else {
                continue;
            };
            let tdef = self.prog.traits[tid].clone();
            // Supertrait requirement: self_ty must implement every supertrait.
            for (sid, sspan) in &tdef.supertraits {
                if !self.prog.implements_trait_id(&imp.self_ty, *sid) {
                    let mut d = err_span(
                        "E-RUST-TRAIT-BOUND",
                        "type_check",
                        format!(
                            "the trait bound `{}: {}` is not satisfied (required by supertrait of `{}`)",
                            imp.self_ty.display_in(&self.prog),
                            self.prog.traits[*sid].name,
                            tdef.name
                        ),
                        &imp.span,
                        format!(
                            "implement `{}` for `{}` as well",
                            self.prog.traits[*sid].name,
                            imp.self_ty.display_in(&self.prog)
                        ),
                    );
                    d.related.push(RelatedSpan::new(
                        sspan.file.clone(),
                        sspan.start,
                        sspan.end,
                        "supertrait requirement declared here",
                    ));
                    self.bag.push_boxed(d);
                }
            }
            // Required methods.
            let subst = make_subst(&tdef.type_params, &generic_args_of(&imp.self_ty));
            for m in &tdef.methods {
                if m.default_body.is_some() {
                    continue;
                }
                let Some(&impl_fn) = imp.methods.get(&m.name) else {
                    let mut d = err_span(
                        "E-RUST-TRAIT-MISSING-METHOD",
                        "type_check",
                        format!("not all trait items implemented, missing: `{}`", m.name),
                        &imp.span,
                        format!("implement the missing method `{}`", m.name),
                    );
                    d.related.push(RelatedSpan::new(
                        m.span.file.clone(),
                        m.span.start,
                        m.span.end,
                        format!("required method `{}` declared here", m.name),
                    ));
                    self.bag.push_boxed(d);
                    continue;
                };
                let fdef = &self.prog.fns[impl_fn];
                let resolve_assoc = |t: &Ty| -> Ty {
                    match t {
                        Ty::AssocType { base, name } if matches!(base.as_ref(), Ty::TypeParam(n) if n == "Self") => {
                            imp.assoc_types
                                .get(name)
                                .cloned()
                                .unwrap_or_else(|| t.clone())
                        }
                        _ => t.clone(),
                    }
                };
                let want_params: Vec<Ty> = m
                    .param_tys
                    .iter()
                    .map(|t| resolve_assoc(&t.subst(&subst)))
                    .collect();
                let want_ret = resolve_assoc(&m.ret_ty.subst(&subst));
                let self_offset = usize::from(fdef.has_self);
                let got_params: Vec<Ty> = fdef.param_tys[self_offset..]
                    .iter()
                    .map(|t| t.strip_lifetimes())
                    .collect();
                let want_stripped: Vec<Ty> =
                    want_params.iter().map(|t| t.strip_lifetimes()).collect();
                if got_params != want_stripped
                    || fdef.ret_ty.strip_lifetimes() != want_ret.strip_lifetimes()
                {
                    let mut d = err_span(
                        "E-RUST-TRAIT-MISSING-METHOD",
                        "type_check",
                        format!(
                            "method `{}` has an incompatible signature for trait `{}`",
                            m.name, tdef.name
                        ),
                        &fdef.sig_span,
                        "match the trait method declaration exactly",
                    );
                    d.related.push(RelatedSpan::new(
                        m.span.file.clone(),
                        m.span.start,
                        m.span.end,
                        format!("trait method `{}` declared here", m.name),
                    ));
                    self.bag.push_boxed(d);
                }
            }
            // Required associated types.
            for (aname, aspan) in &tdef.assoc_types {
                if !imp.assoc_types.contains_key(aname) {
                    let mut d = err_span(
                        "E-RUST-TRAIT-MISSING-METHOD",
                        "type_check",
                        format!(
                            "not all trait items implemented, missing associated type: `{aname}`"
                        ),
                        &imp.span,
                        format!("add `type {aname} = ...;` to the impl"),
                    );
                    d.related.push(RelatedSpan::new(
                        aspan.file.clone(),
                        aspan.start,
                        aspan.end,
                        format!("associated type `{aname}` declared here"),
                    ));
                    self.bag.push_boxed(d);
                }
            }
        }
    }
}

fn generic_args_of(ty: &Ty) -> Vec<Ty> {
    match ty {
        Ty::Struct { args, .. } | Ty::Enum { args, .. } | Ty::DynTrait { args, .. } => args.clone(),
        _ => Vec::new(),
    }
}

// ============================================================================
// Function body checker
// ============================================================================

/// Per-local binding information tracked while checking a function body.
#[derive(Debug, Clone)]
pub struct LocalInfo {
    pub ty: Ty,
    pub mutable: bool,
    pub decl_span: SourceSpan,
    pub ever_read: bool,
    pub ever_mutated: bool,
    pub mut_span: Option<SourceSpan>,
    /// Span of the initializing expression (for inference refinement of cell types).
    pub init_span: Option<(String, usize, usize)>,
}

/// Body-check output (merged into `CheckedCrate` or kept local for silent rechecks).
#[derive(Debug, Default)]
pub struct BodyOut {
    pub expr_types: BTreeMap<(String, usize, usize), Ty>,
    pub calls: BTreeMap<(String, usize, usize), Callee>,
    pub bind_types: BTreeMap<(String, usize, usize), Ty>,
    pub coercions: BTreeMap<(String, usize, usize), (Ty, Ty)>,
    pub locals: Vec<(String, LocalInfo)>,
    pub used_imports: BTreeSet<(ModPath, String)>,
    /// `Type::default()` call sites -> resolved Self type (for inference without annotation).
    pub default_ctor_tys: BTreeMap<(String, usize, usize), Ty>,
}

/// Function body type checker (used for sema-time checks and silent generic instantiation).
pub struct FnChecker<'a> {
    pub prog: &'a CheckedCrate,
    pub out: &'a mut BodyOut,
    pub bag: &'a mut DiagnosticBag,
    pub fn_id: FnId,
    pub module: ModPath,
    pub subst: BTreeMap<String, Ty>,
    pub self_ty: Option<Ty>,
    pub scopes: ScopeStack<usize>,
    pub locals: Vec<(String, LocalInfo)>,
    /// Path-expression sites referencing locals, for final type consistency.
    pub path_refs: Vec<((String, usize, usize), usize)>,
    pub ret_ty: Ty,
    pub diverges: bool,
    pub silent: bool,
    pub loop_depth: usize,
}

impl<'a> FnChecker<'a> {
    pub fn new(
        prog: &'a CheckedCrate,
        out: &'a mut BodyOut,
        bag: &'a mut DiagnosticBag,
        fn_id: FnId,
        subst: BTreeMap<String, Ty>,
        self_ty: Option<Ty>,
        silent: bool,
    ) -> Self {
        let fdef = &prog.fns[fn_id];
        let ret_ty = fdef.ret_ty.subst(&subst);
        Self {
            prog,
            out,
            bag,
            fn_id,
            module: fdef.module.clone(),
            subst,
            self_ty,
            scopes: ScopeStack::from_scope(BTreeMap::new()),
            locals: Vec::new(),
            path_refs: Vec::new(),
            ret_ty,
            diverges: false,
            silent,
            loop_depth: 0,
        }
    }

    pub fn fdef(&self) -> &FnDef {
        &self.prog.fns[self.fn_id]
    }

    pub fn error(&mut self, d: Box<Diagnostic>) {
        if !self.silent {
            self.bag.push_boxed(d);
        }
    }

    pub fn record_ty(&mut self, span: &SourceSpan, ty: &Ty) {
        self.out.expr_types.insert(span_key(span), ty.clone());
    }

    pub fn record_call(&mut self, span: &SourceSpan, callee: Callee) {
        self.out.calls.insert(span_key(span), callee);
    }

    pub fn subst_ty(&self, ty: &Ty) -> Ty {
        ty.subst(&self.subst)
    }

    pub fn push_scope(&mut self) {
        self.scopes.push();
    }

    pub fn pop_scope(&mut self) {
        if self.scopes.depth() > 1 {
            self.scopes.pop();
        }
    }

    pub fn declare(&mut self, name: &str, info: LocalInfo) -> usize {
        let id = self.locals.len();
        self.locals.push((name.to_owned(), info));
        self.scopes.define(name, id);
        id
    }
}

// --- tail_may_be_unit_fn ---
/// Whether a block-tail expression is unit-shaped (`if` without `else`, loops),
/// in which case a non-unit `expected` must surface as E-RUST-MISSING-RETURN.
fn tail_may_be_unit(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::If { else_branch, .. } | ExprKind::IfLet { else_branch, .. } => {
            else_branch.is_none()
        }
        ExprKind::Loop { .. }
        | ExprKind::While { .. }
        | ExprKind::WhileLet { .. }
        | ExprKind::For { .. } => true,
        ExprKind::Block { block, .. } => match &block.tail {
            Some(t) => tail_may_be_unit(t),
            None => true,
        },
        _ => false,
    }
}

pub(crate) fn peel_refs_ty(ty: &Ty) -> Ty {
    let mut cur = ty.clone();
    loop {
        match cur {
            Ty::Ref { inner, .. } => cur = (*inner).clone(),
            _ => return cur,
        }
    }
}

/// Views an argument type through an unsizing coercion so generic inference can
/// bind parameters: `&Vec<T>` as `&[T]`, `&[T; N]` as `&[T]`, `&String` as `&str`.
fn coerce_view(declared: &Ty, got: &Ty) -> Option<Ty> {
    let (
        Ty::Ref { inner: di, .. },
        Ty::Ref {
            mutable, inner: gi, ..
        },
    ) = (declared, got)
    else {
        return None;
    };
    let viewed = match (di.as_ref(), gi.as_ref()) {
        (Ty::Slice(_), Ty::Vec(e)) => Ty::Slice(e.clone()),
        (Ty::Slice(_), Ty::Array { elem, .. }) => Ty::Slice(elem.clone()),
        (Ty::Str, Ty::String) => Ty::Str,
        _ => return None,
    };
    Some(Ty::Ref {
        mutable: *mutable,
        lifetime: None,
        inner: Box::new(viewed),
    })
}

/// Collects inferred generic bindings from a (declared, actual) type pair.
pub fn collect_infer_bindings(
    declared: &Ty,
    actual: &Ty,
    params: &[String],
    out: &mut BTreeMap<String, Ty>,
) {
    match (declared, actual) {
        (Ty::TypeParam(name), a) if params.contains(name) => {
            out.entry(name.clone()).or_insert_with(|| a.clone());
        }
        (Ty::Ref { inner: d, .. }, Ty::Ref { inner: a, .. }) => {
            collect_infer_bindings(d, a, params, out);
        }
        (Ty::Vec(d), Ty::Vec(a))
        | (Ty::Box(d), Ty::Box(a))
        | (Ty::Rc(d), Ty::Rc(a))
        | (Ty::RefCell(d), Ty::RefCell(a))
        | (Ty::Option(d), Ty::Option(a))
        | (Ty::Slice(d), Ty::Slice(a)) => collect_infer_bindings(d, a, params, out),
        (Ty::Vec(d), Ty::Slice(a)) => collect_infer_bindings(d, a, params, out),
        (Ty::Result(d1, d2), Ty::Result(a1, a2)) => {
            collect_infer_bindings(d1, a1, params, out);
            collect_infer_bindings(d2, a2, params, out);
        }
        (Ty::BTreeMap(d1, d2), Ty::BTreeMap(a1, a2))
        | (Ty::HashMap(d1, d2), Ty::HashMap(a1, a2)) => {
            collect_infer_bindings(d1, a1, params, out);
            collect_infer_bindings(d2, a2, params, out);
        }
        (Ty::Tuple(d), Ty::Tuple(a)) => {
            for (x, y) in d.iter().zip(a) {
                collect_infer_bindings(x, y, params, out);
            }
        }
        (Ty::Struct { id: d1, args: a1 }, Ty::Struct { id: d2, args: a2 }) if d1 == d2 => {
            for (x, y) in a1.iter().zip(a2) {
                collect_infer_bindings(x, y, params, out);
            }
        }
        (Ty::Enum { id: d1, args: a1 }, Ty::Enum { id: d2, args: a2 }) if d1 == d2 => {
            for (x, y) in a1.iter().zip(a2) {
                collect_infer_bindings(x, y, params, out);
            }
        }
        (Ty::Array { elem: d, .. }, Ty::Array { elem: a, .. } | Ty::Slice(a)) => {
            collect_infer_bindings(d, a, params, out);
        }
        _ => {}
    }
}

fn cast_allowed(from: &Ty, to: &Ty) -> bool {
    let f = from.resolve_defaults().strip_lifetimes();
    let t = to.strip_lifetimes();
    match (&f, &t) {
        (a, b) if a.is_numeric() && b.is_numeric() => true,
        (Ty::Char, b) if b.is_int() => true,
        (Ty::Bool, b) if b.is_int() => true,
        (a, Ty::Char) if a.is_int() => true,
        (Ty::Enum { .. }, b) if b.is_int() => true,
        _ => false,
    }
}

// --- try_builtin_method ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Built-in virtual-std method families
    // ------------------------------------------------------------------

    /// Tries the built-in virtual-std method families on `base`.
    ///
    /// Each receiver family lives in its own child module and returns
    /// `Some(ty)` when it handled the call; `None` falls through to the next
    /// family, preserving the original fall-through order.
    #[allow(clippy::too_many_arguments)]
    fn try_builtin_method(
        &mut self,
        rt: &Ty,
        base: &Ty,
        _receiver: &Expr,
        method: &str,
        turbofish: &[GenericArg],
        args: &[Expr],
        method_span: &SourceSpan,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        let _ = (method_span, turbofish);
        // Vec<T> methods.
        if let Ty::Vec(elem) = base {
            if let Some(t) = self.builtin_vec_method(elem, _receiver, method, args, span) {
                return Some(t);
            }
        }
        // String / &str methods.
        let is_str_like = matches!(base, Ty::String)
            || matches!(rt, Ty::Ref { inner, .. } if matches!(inner.as_ref(), Ty::Str));
        if is_str_like {
            if let Some(t) = self.builtin_str_method(base, _receiver, method, args, span) {
                return Some(t);
            }
        }
        // Slices.
        if let Ty::Slice(elem) = base {
            if let Some(t) = self.builtin_slice_method(elem, rt, _receiver, method, args, span) {
                return Some(t);
            }
        }
        // Maps.
        if let Ty::BTreeMap(k, v) | Ty::HashMap(k, v) = base {
            if let Some(t) = self.builtin_map_method(base, k, v, _receiver, method, args, span) {
                return Some(t);
            }
        }
        // Map Entry.
        if let Ty::MapEntry { val, .. } = base {
            if let Some(t) = self.builtin_map_entry_method(val, method, args, span) {
                return Some(t);
            }
        }
        // Option<T>.
        if let Ty::Option(inner) = base {
            if let Some(t) = self.builtin_option_method(inner, method, args, span) {
                return Some(t);
            }
        }
        // Result<T, E>.
        if let Ty::Result(ok, err) = base {
            if let Some(t) = self.builtin_result_method(ok, err, method, args, span) {
                return Some(t);
            }
        }
        // Rc<T> (and auto-deref into `RefCell<T>` for `borrow`/`borrow_mut`).
        if let Ty::Rc(inner) = base {
            if let Some(t) = self.builtin_rc_method(inner, method, span) {
                return Some(t);
            }
        }
        // RefCell<T>.
        if let Ty::RefCell(inner) = base {
            if let Some(t) = self.builtin_refcell_method(inner, method, span) {
                return Some(t);
            }
        }
        // Iterators.
        if let Ty::Iter { item, kind } = base {
            return self.try_iterator_method(item, kind, method, args, span, expected);
        }
        // Generic `.clone()` on cloneable types (incl. type params with a Clone bound).
        if method == "clone" && args.is_empty() && self.ty_has_trait(base, "Clone") {
            self.record_call(span, Callee::Builtin(CloneMethod));
            return Some(base.clone());
        }
        None
    }
}

// --- map ---
impl<'a> FnChecker<'a> {
    /// Built-in methods on `BTreeMap`/`HashMap` receivers.
    #[allow(clippy::too_many_arguments)]
    fn builtin_map_method(
        &mut self,
        base: &Ty,
        k: &Ty,
        v: &Ty,
        _receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "insert" => {
                let kt = args
                    .first()
                    .map(|a| self.check_expr(a, Some(k)))
                    .unwrap_or(Ty::Error);
                let ku = self.unify(k, &kt).unwrap_or_else(|| kt.clone());
                self.refine_expr(&args[0], &ku);
                let vt = args
                    .get(1)
                    .map(|a| self.check_expr(a, Some(v)))
                    .unwrap_or(Ty::Error);
                let vu = self.unify(v, &vt).unwrap_or_else(|| vt.clone());
                self.refine_expr(&args[1], &vu);
                // Refine the map's own type from the inserted pair (inference).
                let refined_map = match base {
                    Ty::BTreeMap(_, _) => Ty::BTreeMap(Box::new(ku.clone()), Box::new(vu.clone())),
                    _ => Ty::HashMap(Box::new(ku.clone()), Box::new(vu.clone())),
                };
                self.refine_expr(_receiver, &refined_map);
                self.record_call(span, Callee::Builtin(MapInsert));
                return Some(Ty::Option(Box::new(vu)));
            }
            "get" | "get_mut" => {
                let kt = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let want_k = Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(k.clone()),
                };
                if self.unify(&kt, &want_k).is_none()
                    && self.unify(&kt, k).is_none()
                    && !matches!(kt, Ty::Error)
                {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "expected `&{}`, found `{}`",
                            k.display_in(self.prog),
                            kt.display_in(self.prog)
                        ),
                        args.first().map(|a| &a.span).unwrap_or(span),
                        "map keys are looked up by reference",
                    ));
                }
                let mutable = method == "get_mut";
                self.record_call(span, Callee::Builtin(MapGet));
                return Some(Ty::Option(Box::new(Ty::Ref {
                    mutable,
                    lifetime: None,
                    inner: Box::new(v.clone()),
                })));
            }
            "remove" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(MapRemove));
                return Some(Ty::Option(Box::new(v.clone())));
            }
            "contains_key" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(MapContainsKey));
                return Some(Ty::Bool);
            }
            "len" => {
                self.record_call(span, Callee::Builtin(MapLen));
                return Some(Ty::Int(IntKind::Usize));
            }
            "is_empty" => {
                self.record_call(span, Callee::Builtin(MapLen));
                return Some(Ty::Bool);
            }
            "iter" => {
                self.record_call(span, Callee::Builtin(MapIter));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Tuple(vec![
                        Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new(k.clone()),
                        },
                        Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new(v.clone()),
                        },
                    ])),
                    kind: crate::types::IterKind::MapEntries,
                });
            }
            "keys" => {
                self.record_call(span, Callee::Builtin(MapKeys));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(k.clone()),
                    }),
                    kind: crate::types::IterKind::MapKeys,
                });
            }
            "values" => {
                self.record_call(span, Callee::Builtin(MapValues));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(v.clone()),
                    }),
                    kind: crate::types::IterKind::MapValues,
                });
            }
            "entry" => {
                let kt = args
                    .first()
                    .map(|a| self.check_expr(a, Some(k)))
                    .unwrap_or(Ty::Error);
                self.unify_or_report(k, &kt, args.first().map(|a| &a.span).unwrap_or(span));
                self.record_call(span, Callee::Builtin(MapEntry));
                return Some(Ty::MapEntry {
                    is_btree: matches!(base, Ty::BTreeMap(_, _)),
                    key: Box::new(k.clone()),
                    val: Box::new(v.clone()),
                });
            }
            _ => {}
        }
        None
    }

    /// Built-in methods on a `MapEntry` receiver (`or_insert`).
    fn builtin_map_entry_method(
        &mut self,
        val: &Ty,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        if method == "or_insert" {
            let t = args
                .first()
                .map(|a| self.check_expr(a, Some(val)))
                .unwrap_or(Ty::Error);
            self.unify_or_report(val, &t, args.first().map(|a| &a.span).unwrap_or(span));
            self.record_call(span, Callee::Builtin(EntryOrInsert));
            return Some(Ty::Ref {
                mutable: true,
                lifetime: None,
                inner: Box::new(val.clone()),
            });
        }
        None
    }
}

// --- option ---
impl<'a> FnChecker<'a> {
    /// Built-in methods on an `Option<T>` receiver.
    fn builtin_option_method(
        &mut self,
        inner: &Ty,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        let opt_of = |t: Ty| Ty::Option(Box::new(t));
        match method {
            "unwrap" => {
                self.record_call(span, Callee::Builtin(OptionUnwrap));
                return Some(inner.clone());
            }
            "expect" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(OptionExpect));
                return Some(inner.clone());
            }
            "unwrap_or" => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, Some(inner)))
                    .unwrap_or(Ty::Error);
                self.unify_or_report(inner, &t, args.first().map(|a| &a.span).unwrap_or(span));
                self.record_call(span, Callee::Builtin(OptionUnwrapOr));
                return Some(inner.clone());
            }
            "unwrap_or_else" => {
                let ft = Ty::Closure {
                    params: Vec::new(),
                    ret: Box::new(inner.clone()),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(OptionUnwrapOrElse));
                return Some(inner.clone());
            }
            "is_some" => {
                self.record_call(span, Callee::Builtin(OptionIsSome));
                return Some(Ty::Bool);
            }
            "is_none" => {
                self.record_call(span, Callee::Builtin(OptionIsNone));
                return Some(Ty::Bool);
            }
            "map" => {
                let ft = Ty::Closure {
                    params: vec![inner.clone()],
                    ret: Box::new(Ty::Infer),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        mapped = *ret;
                    }
                }
                self.record_call(span, Callee::Builtin(OptionMap));
                return Some(opt_of(mapped));
            }
            "and_then" => {
                let ft = Ty::Closure {
                    params: vec![inner.clone()],
                    ret: Box::new(Ty::Option(Box::new(Ty::Infer))),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        if let Ty::Option(t) = *ret {
                            mapped = *t;
                        }
                    }
                }
                self.record_call(span, Callee::Builtin(OptionAndThen));
                return Some(opt_of(mapped));
            }
            "ok_or" => {
                let et = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                self.record_call(span, Callee::Builtin(OptionOkOr));
                return Some(Ty::Result(Box::new(inner.clone()), Box::new(et)));
            }
            "as_ref" => {
                self.record_call(span, Callee::Builtin(OptionAsRef));
                return Some(opt_of(Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(inner.clone()),
                }));
            }
            _ => {}
        }
        None
    }
}

// --- rc ---
impl<'a> FnChecker<'a> {
    /// Built-in methods on an `Rc<T>` receiver, including the `RefCell<T>` auto-deref.
    fn builtin_rc_method(&mut self, inner: &Ty, method: &str, span: &SourceSpan) -> Option<Ty> {
        use BuiltinMethod::*;
        if method == "clone" {
            self.record_call(span, Callee::Builtin(CloneMethod));
            return Some(Ty::Rc(Box::new(inner.clone())));
        }
        if let Ty::RefCell(cell_inner) = inner {
            match method {
                "borrow" => {
                    self.record_call(span, Callee::Builtin(RefCellBorrow));
                    return Some(Ty::RefGuard {
                        mutable: false,
                        elem: cell_inner.clone(),
                    });
                }
                "borrow_mut" => {
                    self.record_call(span, Callee::Builtin(RefCellBorrowMut));
                    return Some(Ty::RefGuard {
                        mutable: true,
                        elem: cell_inner.clone(),
                    });
                }
                _ => {}
            }
        }
        None
    }

    /// Built-in methods on a `RefCell<T>` receiver.
    fn builtin_refcell_method(
        &mut self,
        inner: &Ty,
        method: &str,
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "borrow" => {
                self.record_call(span, Callee::Builtin(RefCellBorrow));
                return Some(Ty::RefGuard {
                    mutable: false,
                    elem: Box::new(inner.clone()),
                });
            }
            "borrow_mut" => {
                self.record_call(span, Callee::Builtin(RefCellBorrowMut));
                return Some(Ty::RefGuard {
                    mutable: true,
                    elem: Box::new(inner.clone()),
                });
            }
            _ => {}
        }
        None
    }
}

// --- result ---
impl<'a> FnChecker<'a> {
    /// Built-in methods on a `Result<T, E>` receiver.
    fn builtin_result_method(
        &mut self,
        ok: &Ty,
        err: &Ty,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "unwrap" => {
                self.record_call(span, Callee::Builtin(ResultUnwrap));
                return Some(ok.clone());
            }
            "expect" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(ResultExpect));
                return Some(ok.clone());
            }
            "is_ok" => {
                self.record_call(span, Callee::Builtin(ResultIsOk));
                return Some(Ty::Bool);
            }
            "is_err" => {
                self.record_call(span, Callee::Builtin(ResultIsErr));
                return Some(Ty::Bool);
            }
            "map" => {
                let ft = Ty::Closure {
                    params: vec![ok.clone()],
                    ret: Box::new(Ty::Infer),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        mapped = *ret;
                    }
                }
                self.record_call(span, Callee::Builtin(ResultMap));
                return Some(Ty::Result(Box::new(mapped), Box::new(err.clone())));
            }
            "map_err" => {
                let ft = Ty::Closure {
                    params: vec![err.clone()],
                    ret: Box::new(Ty::Infer),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        mapped = *ret;
                    }
                }
                self.record_call(span, Callee::Builtin(ResultMapErr));
                return Some(Ty::Result(Box::new(ok.clone()), Box::new(mapped)));
            }
            "and_then" => {
                let ft = Ty::Closure {
                    params: vec![ok.clone()],
                    ret: Box::new(Ty::Result(Box::new(Ty::Infer), Box::new(err.clone()))),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        if let Ty::Result(t, _) = *ret {
                            mapped = *t;
                        }
                    }
                }
                self.record_call(span, Callee::Builtin(ResultAndThen));
                return Some(Ty::Result(Box::new(mapped), Box::new(err.clone())));
            }
            _ => {}
        }
        None
    }
}

// --- slice ---
impl<'a> FnChecker<'a> {
    /// Built-in methods on a slice receiver.
    fn builtin_slice_method(
        &mut self,
        elem: &Ty,
        rt: &Ty,
        _receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "len" => {
                self.record_call(span, Callee::Builtin(SliceLen));
                return Some(Ty::Int(IntKind::Usize));
            }
            "is_empty" => {
                self.record_call(span, Callee::Builtin(SliceLen));
                return Some(Ty::Bool);
            }
            "get" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                let mutable = matches!(rt, Ty::Ref { mutable: true, .. });
                self.record_call(span, Callee::Builtin(SliceGet));
                return Some(Ty::Option(Box::new(Ty::Ref {
                    mutable,
                    lifetime: None,
                    inner: Box::new(elem.clone()),
                })));
            }
            "swap" => {
                for a in args {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(SliceSwap));
                return Some(Ty::Unit);
            }
            "iter" => {
                self.record_call(span, Callee::Builtin(SliceIter));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(elem.clone()),
                    }),
                    kind: crate::types::IterKind::SliceRef,
                });
            }
            _ => {}
        }
        let prelude = match method {
            "contains" => Some("__std_slice_contains"),
            _ => None,
        };
        if let Some(pname) = prelude {
            if let Some(fid) = self.prelude_fn(pname) {
                return Some(self.check_prelude_method_call(fid, _receiver, args, span));
            }
        }
        None
    }
}

// --- string ---
impl<'a> FnChecker<'a> {
    /// Built-in methods on `String`/`&str` receivers.
    fn builtin_str_method(
        &mut self,
        base: &Ty,
        _receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        match method {
            "len" => {
                self.record_call(span, Callee::Builtin(StrLen));
                return Some(Ty::Int(IntKind::Usize));
            }
            "is_empty" => {
                self.record_call(span, Callee::Builtin(StrIsEmpty));
                return Some(Ty::Bool);
            }
            "push" if matches!(base, Ty::String) => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                self.unify_or_report(&Ty::Char, &t, args.first().map(|a| &a.span).unwrap_or(span));
                self.record_call(span, Callee::Builtin(StrPush));
                return Some(Ty::Unit);
            }
            "push_str" if matches!(base, Ty::String) => {
                let str_ref = Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Str),
                };
                if let Some(a) = args.first() {
                    let t = self.check_expr(a, Some(&str_ref));
                    if !t.is_str_ref() && t != Ty::String && !matches!(t, Ty::Error | Ty::Infer) {
                        self.unify_or_report(&str_ref, &t, &a.span);
                    }
                }
                self.record_call(span, Callee::Builtin(StrPushStr));
                return Some(Ty::Unit);
            }
            "chars" => {
                self.record_call(span, Callee::Builtin(StrChars));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Char),
                    kind: crate::types::IterKind::StrChars,
                });
            }
            "bytes" => {
                self.record_call(span, Callee::Builtin(StrBytes));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Int(IntKind::U8)),
                    kind: crate::types::IterKind::StrBytes,
                });
            }
            "split" => {
                let d = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                if !d.is_str_ref() && d != Ty::String && !matches!(d, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "expected `&str` delimiter, found `{}`",
                            d.display_in(self.prog)
                        ),
                        args.first().map(|a| &a.span).unwrap_or(span),
                        "pass a string slice delimiter",
                    ));
                }
                self.record_call(span, Callee::Builtin(StrSplit));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(Ty::Str),
                    }),
                    kind: crate::types::IterKind::StrSplit,
                });
            }
            "parse" => {
                self.record_call(span, Callee::Builtin(StrParse));
                return Some(Ty::Result(Box::new(Ty::Infer), Box::new(Ty::String)));
            }
            "as_str" if matches!(base, Ty::String) => {
                self.record_call(span, Callee::Builtin(StrAsStr));
                return Some(Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Str),
                });
            }
            "to_string" => {
                self.record_call(span, Callee::Builtin(ToStringMethod));
                return Some(Ty::String);
            }
            _ => {}
        }
        let prelude = match method {
            "trim" => Some("__std_str_trim"),
            "starts_with" => Some("__std_str_starts_with"),
            "ends_with" => Some("__std_str_ends_with"),
            "contains" => Some("__std_str_contains"),
            "replace" => Some("__std_str_replace"),
            _ => None,
        };
        if let Some(pname) = prelude {
            if let Some(fid) = self.prelude_fn(pname) {
                return Some(self.check_prelude_method_call(fid, _receiver, args, span));
            }
        }
        None
    }
}

// --- vec ---
impl<'a> FnChecker<'a> {
    /// Built-in methods on a `Vec<T>` receiver.
    fn builtin_vec_method(
        &mut self,
        elem: &Ty,
        _receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Option<Ty> {
        use BuiltinMethod::*;
        let res: Option<(BuiltinMethod, Ty)> = match method {
            "len" => Some((VecLen, Ty::Int(IntKind::Usize))),
            "is_empty" => Some((VecLen, Ty::Bool)),
            "push" => {
                let t = args
                    .first()
                    .map(|a| self.check_expr(a, Some(elem)))
                    .unwrap_or(Ty::Error);
                self.unify_or_report(elem, &t, args.first().map(|a| &a.span).unwrap_or(span));
                self.record_call(span, Callee::Builtin(VecPush));
                return Some(Ty::Unit);
            }
            "pop" => {
                self.record_call(span, Callee::Builtin(VecPop));
                return Some(Ty::Option(Box::new(elem.clone())));
            }
            "get" => {
                let it = args.first().map(|a| self.check_expr(a, None));
                let _ = it;
                self.record_call(span, Callee::Builtin(VecGet));
                return Some(Ty::Option(Box::new(Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(elem.clone()),
                })));
            }
            "as_slice" => {
                self.record_call(span, Callee::Builtin(VecAsSlice));
                return Some(Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Slice(Box::new(elem.clone()))),
                });
            }
            "iter" => {
                self.record_call(span, Callee::Builtin(VecIter));
                return Some(Ty::Iter {
                    item: Box::new(Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(elem.clone()),
                    }),
                    kind: crate::types::IterKind::SliceRef,
                });
            }
            "swap" => {
                for a in args {
                    self.check_expr(a, None);
                }
                self.record_call(span, Callee::Builtin(SliceSwap));
                return Some(Ty::Unit);
            }
            _ => None,
        };
        if let Some((b, t)) = res {
            self.record_call(span, Callee::Builtin(b));
            return Some(t);
        }
        // Prelude-delegated Vec methods.
        let prelude = match method {
            "sort" => Some("__std_vec_sort"),
            "reverse" => Some("__std_vec_reverse"),
            "contains" => Some("__std_vec_contains"),
            "is_empty" => Some("__std_vec_is_empty"),
            "clear" => Some("__std_vec_clear"),
            "extend" => Some("__std_vec_extend"),
            _ => None,
        };
        if let Some(pname) = prelude {
            if let Some(fid) = self.prelude_fn(pname) {
                return Some(self.check_prelude_method_call(fid, _receiver, args, span));
            }
        }
        None
    }
}

// --- try_iterator_method ---
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    /// Iterator adapter/consumer method typing.
    fn try_iterator_method(
        &mut self,
        item: &Ty,
        _kind: &super::types::IterKind,
        method: &str,
        args: &[Expr],
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Option<Ty> {
        use super::types::IterKind as IK;
        let iter_of = |item: Ty| Ty::Iter {
            item: Box::new(item),
            kind: IK::Adapter,
        };
        let ref_item = || Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(item.clone()),
        };
        match method {
            "next" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterNext));
                Some(Ty::Option(Box::new(item.clone())))
            }
            "map" => {
                let ft = Ty::Closure {
                    params: vec![item.clone()],
                    ret: Box::new(Ty::Infer),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        mapped = *ret;
                    }
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterMap));
                Some(iter_of(mapped))
            }
            "filter" => {
                let ft = Ty::Closure {
                    params: vec![ref_item()],
                    ret: Box::new(Ty::Bool),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterFilter));
                Some(iter_of(item.clone()))
            }
            "filter_map" => {
                let ft = Ty::Closure {
                    params: vec![item.clone()],
                    ret: Box::new(Ty::Option(Box::new(Ty::Infer))),
                    is_move: false,
                };
                let mut mapped = Ty::Infer;
                if let Some(a) = args.first() {
                    let ct = self.check_expr(a, Some(&ft));
                    if let Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } = ct {
                        if let Ty::Option(t) = *ret {
                            mapped = *t;
                        }
                    }
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterFilterMap));
                Some(iter_of(mapped))
            }
            "enumerate" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterEnumerate));
                Some(iter_of(Ty::Tuple(vec![
                    Ty::Int(IntKind::Usize),
                    item.clone(),
                ])))
            }
            "zip" => {
                let other = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let other_item = match &other {
                    Ty::Iter { item, .. } => (**item).clone(),
                    Ty::Vec(e) => Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: e.clone(),
                    },
                    Ty::Ref { inner, .. } => match inner.as_ref() {
                        Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new((**e).clone()),
                        },
                        _ => Ty::Infer,
                    },
                    Ty::Range { elem, .. } => (**elem).clone(),
                    _ => Ty::Infer,
                };
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterZip));
                Some(iter_of(Ty::Tuple(vec![item.clone(), other_item])))
            }
            "take" | "skip" => {
                if let Some(a) = args.first() {
                    self.check_expr(a, None);
                }
                let b = if method == "take" {
                    BuiltinMethod::IterTake
                } else {
                    BuiltinMethod::IterSkip
                };
                self.record_call(span, Callee::Builtin(b));
                Some(iter_of(item.clone()))
            }
            "rev" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterRev));
                Some(iter_of(item.clone()))
            }
            "copied" => {
                let inner = match item {
                    Ty::Ref { inner, .. } => (**inner).clone(),
                    _ => item.clone(),
                };
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterCopied));
                Some(iter_of(inner))
            }
            "fold" => {
                let acc_ty = args
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Error);
                let ft = Ty::Closure {
                    params: vec![acc_ty.clone(), item.clone()],
                    ret: Box::new(acc_ty.clone()),
                    is_move: false,
                };
                if let Some(f) = args.get(1) {
                    self.check_expr(f, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterFold));
                Some(acc_ty)
            }
            "sum" | "product" => {
                let b = if method == "sum" {
                    BuiltinMethod::IterSum
                } else {
                    BuiltinMethod::IterProduct
                };
                self.record_call(span, Callee::Builtin(b));
                let out = match expected {
                    Some(t) => t.clone(),
                    _ => match item {
                        Ty::Ref { inner, .. } => (**inner).clone(),
                        _ => item.clone(),
                    },
                };
                Some(out)
            }
            "any" | "all" => {
                let ft = Ty::Closure {
                    params: vec![item.clone()],
                    ret: Box::new(Ty::Bool),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                let b = if method == "any" {
                    BuiltinMethod::IterAny
                } else {
                    BuiltinMethod::IterAll
                };
                self.record_call(span, Callee::Builtin(b));
                Some(Ty::Bool)
            }
            "find" => {
                let ft = Ty::Closure {
                    params: vec![ref_item()],
                    ret: Box::new(Ty::Bool),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterFind));
                Some(Ty::Option(Box::new(item.clone())))
            }
            "position" => {
                let ft = Ty::Closure {
                    params: vec![item.clone()],
                    ret: Box::new(Ty::Bool),
                    is_move: false,
                };
                if let Some(a) = args.first() {
                    self.check_expr(a, Some(&ft));
                }
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterPosition));
                Some(Ty::Option(Box::new(Ty::Int(IntKind::Usize))))
            }
            "count" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterCount));
                Some(Ty::Int(IntKind::Usize))
            }
            "collect" => {
                self.record_call(span, Callee::Builtin(BuiltinMethod::IterCollect));
                let out = match expected {
                    Some(t) => t.clone(),
                    _ => Ty::Vec(Box::new(item.clone())),
                };
                Some(out)
            }
            _ => None,
        }
    }

    /// Looks up a prelude helper fn by name.
    fn prelude_fn(&self, name: &str) -> Option<FnId> {
        let module: ModPath = PRELUDE_MOD.iter().map(|s| (*s).to_owned()).collect();
        self.prog
            .modules
            .get(&module)
            .and_then(|s| s.fns.get(name))
            .copied()
    }
}

// --- unify ---
impl<'a> FnChecker<'a> {
    /// Structural unification with integer/float inference variables.
    pub fn unify(&self, found: &Ty, expected: &Ty) -> Option<Ty> {
        let f = found.clone();
        let e = expected.clone();
        match (&f, &e) {
            (Ty::Error, _) | (_, Ty::Error) => Some(Ty::Error),
            (Ty::Infer, x) | (x, Ty::Infer) => Some(x.clone()),
            (Ty::Never, x) => Some(x.clone()),
            (Ty::IntVar, x) if x.is_int() => Some(x.clone()),
            (x, Ty::IntVar) if x.is_int() => Some(x.clone()),
            (Ty::FloatVar, x) if x.is_float() => Some(x.clone()),
            (x, Ty::FloatVar) if x.is_float() => Some(x.clone()),
            (Ty::TypeParam(a), Ty::TypeParam(b)) if a == b => Some(f.clone()),
            (Ty::Vec(a), Ty::Vec(b))
            | (Ty::Box(a), Ty::Box(b))
            | (Ty::Rc(a), Ty::Rc(b))
            | (Ty::RefCell(a), Ty::RefCell(b))
            | (Ty::Option(a), Ty::Option(b))
            | (Ty::Slice(a), Ty::Slice(b)) => {
                let u = self.unify(a, b)?;
                Some(match &f {
                    Ty::Vec(_) => Ty::Vec(Box::new(u)),
                    Ty::Box(_) => Ty::Box(Box::new(u)),
                    Ty::Rc(_) => Ty::Rc(Box::new(u)),
                    Ty::RefCell(_) => Ty::RefCell(Box::new(u)),
                    Ty::Option(_) => Ty::Option(Box::new(u)),
                    _ => Ty::Slice(Box::new(u)),
                })
            }
            (Ty::Result(a1, a2), Ty::Result(b1, b2))
            | (Ty::BTreeMap(a1, a2), Ty::BTreeMap(b1, b2))
            | (Ty::HashMap(a1, a2), Ty::HashMap(b1, b2)) => {
                let u1 = self.unify(a1, b1)?;
                let u2 = self.unify(a2, b2)?;
                Some(match &f {
                    Ty::Result(_, _) => Ty::Result(Box::new(u1), Box::new(u2)),
                    Ty::BTreeMap(_, _) => Ty::BTreeMap(Box::new(u1), Box::new(u2)),
                    _ => Ty::HashMap(Box::new(u1), Box::new(u2)),
                })
            }
            (
                Ty::Ref {
                    mutable: m1,
                    inner: i1,
                    ..
                },
                Ty::Ref {
                    mutable: m2,
                    inner: i2,
                    ..
                },
            ) if m1 == m2 => {
                let u = self.unify(i1, i2)?;
                Some(Ty::Ref {
                    mutable: *m1,
                    lifetime: None,
                    inner: Box::new(u),
                })
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                if a.len() != b.len() {
                    return None;
                }
                let mut parts = Vec::new();
                for (x, y) in a.iter().zip(b.iter()) {
                    parts.push(self.unify(x, y)?);
                }
                Some(Ty::Tuple(parts))
            }
            (
                Ty::Struct {
                    id: a1,
                    args: aargs,
                },
                Ty::Struct {
                    id: b1,
                    args: bargs,
                },
            ) if a1 == b1 => {
                if aargs.len() != bargs.len() {
                    return None;
                }
                let mut parts = Vec::new();
                for (x, y) in aargs.iter().zip(bargs.iter()) {
                    parts.push(self.unify(x, y)?);
                }
                Some(Ty::Struct {
                    id: *a1,
                    args: parts,
                })
            }
            (
                Ty::Enum {
                    id: a1,
                    args: aargs,
                },
                Ty::Enum {
                    id: b1,
                    args: bargs,
                },
            ) if a1 == b1 => {
                if aargs.len() != bargs.len() {
                    return None;
                }
                let mut parts = Vec::new();
                for (x, y) in aargs.iter().zip(bargs.iter()) {
                    parts.push(self.unify(x, y)?);
                }
                Some(Ty::Enum {
                    id: *a1,
                    args: parts,
                })
            }
            (
                Ty::Closure {
                    params: p1,
                    ret: r1,
                    is_move: m1,
                },
                Ty::Closure {
                    params: p2,
                    ret: r2,
                    ..
                },
            ) => {
                if p1.len() == p2.len()
                    && p1
                        .iter()
                        .zip(p2.iter())
                        .all(|(a, b)| self.unify(a, b).is_some())
                {
                    let r = self.unify(r1, r2)?;
                    Some(Ty::Closure {
                        params: p2.clone(),
                        ret: Box::new(r),
                        is_move: *m1,
                    })
                } else {
                    None
                }
            }
            (
                Ty::FnPtr {
                    params: p1,
                    ret: r1,
                },
                Ty::Closure {
                    params: p2,
                    ret: r2,
                    is_move,
                },
            )
            | (
                Ty::Closure {
                    params: p1,
                    ret: r1,
                    is_move,
                },
                Ty::FnPtr {
                    params: p2,
                    ret: r2,
                },
            ) => {
                if p1.len() == p2.len()
                    && p1
                        .iter()
                        .zip(p2.iter())
                        .all(|(a, b)| self.unify(a, b).is_some())
                {
                    let r = self.unify(r1, r2)?;
                    Some(Ty::Closure {
                        params: p2.clone(),
                        ret: Box::new(r),
                        is_move: *is_move,
                    })
                } else {
                    None
                }
            }
            _ => {
                if f.strip_lifetimes() == e.strip_lifetimes() {
                    Some(e.clone())
                } else {
                    None
                }
            }
        }
    }

    pub fn unify_or_report(&mut self, expected: &Ty, found: &Ty, span: &SourceSpan) -> Ty {
        self.unify_or_report_origin(expected, found, span, &None)
    }

    /// Unification with macro-expansion provenance attached to mismatch diagnostics.
    pub fn unify_or_report_origin(
        &mut self,
        expected: &Ty,
        found: &Ty,
        span: &SourceSpan,
        origin: &Option<Arc<MacroOrigin>>,
    ) -> Ty {
        if let Some(t) = self.unify(found, expected) {
            return t;
        }
        // Deref coercion attempts (e.g. `&String` -> `&str`).
        if let Some(t) = self.try_coercion(found, expected, span) {
            return t;
        }
        let mut d = err_span(
            "E-RUST-TYPE",
            "type_check",
            format!(
                "mismatched types: expected `{}`, found `{}`",
                expected.display_in(self.prog),
                found.display_in(self.prog)
            ),
            span,
            "use matching concrete types or an explicit conversion",
        );
        d.expected = Some(Box::new(expected.display_in(self.prog).into()));
        d.actual = Some(Box::new(found.display_in(self.prog).into()));
        attach_macro_origin(&mut d, origin);
        self.error(d);
        expected.clone()
    }

    /// Attempts an implicit coercion, recording it for lowering.
    fn try_coercion(&mut self, found: &Ty, expected: &Ty, span: &SourceSpan) -> Option<Ty> {
        if can_coerce(self.prog, found, expected) {
            self.out
                .coercions
                .insert(span_key(span), (found.clone(), expected.clone()));
            return Some(expected.clone());
        }
        None
    }

    fn bind_err_here(&mut self, span: &SourceSpan, name: &str) {
        let mut d = bind_err_prog(span, name, self.prog);
        // Also suggest locals from the current function's scopes (Levenshtein <= 2).
        let mut best: Option<(&str, usize)> = d.help.first().and_then(|h| {
            h.strip_prefix("a similar name exists: `")
                .and_then(|s| s.strip_suffix('`'))
                .map(|s| (s, usize::MAX))
        });
        for (lname, _) in &self.locals {
            let dist = edit_distance(name, lname);
            if dist <= 2 && best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((lname, dist));
            }
        }
        if let Some((c, _)) = best {
            d.help = Box::new(vec![format!("a similar name exists: `{c}`")]);
        }
        self.error(d);
    }
}
