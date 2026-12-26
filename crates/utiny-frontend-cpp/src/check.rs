//! ISO C++20/23 body checker: expressions, statements, overload resolution,
//! RAII analysis, and strict static checks (`SPEC-CPP-001`, `SPEC-CHECK-001`).

use crate::ast::VarInit;

use super::ast::{Expr, ExprKind, FuncBody, FuncDecl, RangeForDecl, Stmt};
use super::lexer::Span;
use super::sema::{Sema, TemplateArgVal};
use super::types::{
    CheckedCatch, CheckedExpr, CheckedExprKind, CheckedFunc, CheckedLambda, CheckedParam,
    CheckedStmt, CheckedSwitchCase, CheckedVarDecl, CheckedVarInit, CppType, StlCallOp, StlKind,
    ValueCat,
};
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::RelatedSpan;

// --- base_init_plan ---
/// Base-class initializer plan: (base class, resolved ctor, args).
pub(crate) type BaseInitPlan = Vec<(String, Option<String>, Vec<CheckedExpr>)>;

/// Field initializer plan: (field_idx, field type, init expr).
pub(crate) type FieldInitPlan = Vec<(usize, CppType, CheckedExpr)>;

/// Destructor chain plan: (field/base dtor entries).
pub(crate) type DtorFieldPlan = Vec<(usize, CppType, String)>;

pub(crate) type DtorBasePlan = Vec<(usize, String, String)>;

// ============================================================================
// Checker state
// ============================================================================

#[derive(Debug, Clone)]
pub(crate) struct VInfo {
    pub(crate) ty: CppType,
    pub(crate) is_const: bool,
    pub(crate) span: Span,
    pub(crate) ever_read: bool,
    pub(crate) init: bool,
    pub(crate) moved: bool,
    pub(crate) maybe_unused: bool,
    pub(crate) has_dtor: bool,
    pub(crate) known_null: bool,
    pub(crate) is_param: bool,
}

/// Range-for `auto& x : c` alias: reads/writes of `x` map to element access.
#[derive(Debug, Clone)]
pub(crate) struct AliasInfo {
    pub(crate) container: String,
    pub(crate) elem_ty: CppType,
    pub(crate) iter_ty: CppType,
}

#[derive(Debug)]
pub(crate) struct SwitchCtx {
    has_default: bool,
    is_enum: bool,
    enum_variants: BTreeSet<i64>,
    seen: BTreeSet<i64>,
}

pub(crate) struct Ck<'s, 'a> {
    pub(crate) s: &'s mut Sema<'a>,
    pub(crate) scopes: Vec<BTreeMap<String, VInfo>>,
    pub(crate) aliases: Vec<BTreeMap<String, AliasInfo>>,
    pub(crate) ret_ty: CppType,
    pub(crate) ret_span: Span,
    pub(crate) fn_label: String,
    pub(crate) this_class: Option<String>,
    pub(crate) this_const: bool,
    pub(crate) terminated: bool,
    pub(crate) unreachable_warned: bool,
    pub(crate) loop_depth: usize,
    pub(crate) switch_stack: Vec<SwitchCtx>,
    pub(crate) lambdas: Vec<CheckedLambda>,
    pub(crate) tsubst: BTreeMap<String, TemplateArgVal>,
    pub(crate) tsubst_types: BTreeMap<String, CppType>, // non-type template param -> declared type
    pub(crate) generic_lambda_vars: BTreeMap<String, usize>, // local var -> generic lambda id
}

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn err(
        &mut self,
        code: &str,
        span: &Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        self.s.emit_error(code, span.clone(), msg, help);
    }

    pub(crate) fn err_rel(
        &mut self,
        code: &str,
        span: &Span,
        msg: impl Into<String>,
        help: impl Into<String>,
        related: Vec<RelatedSpan>,
    ) {
        self.s
            .emit_error_with_related(code, span.clone(), msg, help, related);
    }

    pub(crate) fn warn(
        &mut self,
        code: &str,
        span: &Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        self.warn_rel(code, span, msg, help, Vec::new());
    }

    pub(crate) fn warn_rel(
        &mut self,
        code: &str,
        span: &Span,
        msg: impl Into<String>,
        help: impl Into<String>,
        related: Vec<RelatedSpan>,
    ) {
        self.s
            .emit_warning_with_related(code, span.clone(), msg, help, related);
    }

    pub(crate) fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
        self.aliases.push(BTreeMap::new());
    }

    pub(crate) fn pop_scope(&mut self) {
        if let Some(scope) = self.scopes.pop() {
            for (name, v) in &scope {
                if !v.ever_read
                    && !v.maybe_unused
                    && !v.has_dtor
                    && !v.is_param
                    && !name.starts_with('_')
                    && !v.ty.is_ref()
                {
                    self.warn(
                        "W-CPP-UNUSED-LOCAL",
                        &v.span,
                        format!("unused local variable '{name}'"),
                        "remove it or mark it `[[maybe_unused]]`",
                    );
                }
            }
        }
        self.aliases.pop();
    }

    pub(crate) fn declare(&mut self, name: &str, v: VInfo) -> bool {
        let scope = self.scopes.last_mut().expect("scope");
        if scope.contains_key(name) {
            return false;
        }
        scope.insert(name.to_owned(), v);
        true
    }

    pub(crate) fn lookup(&self, name: &str) -> Option<&VInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v);
            }
        }
        None
    }

    pub(crate) fn lookup_mut(&mut self, name: &str) -> Option<&mut VInfo> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(v) = scope.get_mut(name) {
                return Some(v);
            }
        }
        None
    }

    pub(crate) fn lookup_alias(&self, name: &str) -> Option<&AliasInfo> {
        for scope in self.aliases.iter().rev() {
            if let Some(a) = scope.get(name) {
                return Some(a);
            }
        }
        None
    }

    pub(crate) fn error_expr(&self, span: &Span) -> CheckedExpr {
        CheckedExpr {
            kind: CheckedExprKind::Error,
            ty: CppType::Error,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }

    pub(crate) fn int_expr(&self, v: i64, span: &Span) -> CheckedExpr {
        CheckedExpr {
            kind: CheckedExprKind::IntLit(v),
            ty: CppType::Int,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

// ============================================================================
// Entry point
// ============================================================================

pub fn check_all_bodies(sema: &mut Sema) {
    // Template instantiations discovered while checking a body queue new
    // bodies; drain until fixpoint (memoized instantiation keys guarantee
    // termination, the bound is just a safety net).
    for _round in 0..256 {
        let pend_free = std::mem::take(&mut sema.pending_free_bodies);
        let pend_meth = std::mem::take(&mut sema.pending_method_bodies);
        if pend_free.is_empty() && pend_meth.is_empty() {
            break;
        }
        for (qn, idx, ns, tsubst) in &pend_free {
            let Some(fi) = sema.free_funcs.get(qn).and_then(|v| v.get(*idx)).cloned() else {
                continue;
            };
            let Some(decl) = fi.body_ast.clone() else {
                continue;
            };
            // Instantiated function template: push an instantiation frame so
            // body errors are wrapped in E-CPP-TEMPLATE-INST with a clean name.
            let framed = !tsubst.is_empty();
            if framed {
                sema.inst_stack.push(super::sema::InstFrame {
                    label: fi.display_sig.clone(),
                    call_span: fi.span.clone(),
                    def_span: decl.span.clone(),
                });
            }
            let prev_ns = std::mem::replace(&mut sema.current_ns, ns.clone());
            let friend_owner = sema
                .classes
                .iter()
                .find(|(_, ci)| ci.friends.contains(qn))
                .map(|(k, _)| k.clone());
            check_function(
                sema,
                &fi.mangled,
                &decl,
                None,
                tsubst.clone(),
                friend_owner.as_deref(),
            );
            sema.current_ns = prev_ns;
            if framed {
                sema.inst_stack.pop();
            }
        }

        for pm in &pend_meth {
            let mi = sema
                .classes
                .get(&pm.class_name)
                .and_then(|c| c.methods.get(pm.method_idx))
                .cloned();
            let Some(mi) = mi else { continue };
            let framed = !pm.tsubst.is_empty();
            if framed {
                sema.inst_stack.push(super::sema::InstFrame {
                    label: format!("{}::{}", pm.class_name, mi.display_sig),
                    call_span: mi.span.clone(),
                    def_span: pm.decl.span.clone(),
                });
            }
            let prev_ns = std::mem::replace(&mut sema.current_ns, pm.namespace.clone());
            check_function(
                sema,
                &mi.mangled,
                &pm.decl,
                Some((&pm.class_name, pm.method_idx)),
                pm.tsubst.clone(),
                None,
            );
            sema.current_ns = prev_ns;
            if framed {
                sema.inst_stack.pop();
            }
        }
    }
}

// --- check_function_fn ---
fn check_function(
    sema: &mut Sema,
    mangled: &str,
    decl: &FuncDecl,
    method: Option<(&str, usize)>,
    tsubst: BTreeMap<String, TemplateArgVal>,
    friend_of: Option<&str>,
) {
    let prev_tsubst = std::mem::replace(&mut sema.current_tsubst, tsubst.clone());
    let (ret_ty, is_ctor, is_dtor, owner, display, is_public) = match method {
        Some((cname, midx)) => {
            let mi = sema
                .classes
                .get(cname)
                .and_then(|c| c.methods.get(midx))
                .cloned();
            match mi {
                Some(mi) => {
                    // C++ vague-linkage rules: in-class definitions, defaulted or
                    // implicit special members, `inline`, and template
                    // instantiations may be emitted in multiple TUs — export
                    // them as module-private so the linker sees no duplicates.
                    let vague_linkage = mi.is_inline
                        || mi.is_defaulted
                        || decl.qualifier_path.is_empty()
                        || !tsubst.is_empty();
                    (
                        mi.ret_type,
                        mi.is_ctor,
                        mi.is_dtor,
                        Some(cname.to_owned()),
                        mi.display_sig,
                        matches!(mi.access, super::ast::Access::Public) && !vague_linkage,
                    )
                }
                None => {
                    sema.current_tsubst = prev_tsubst;
                    return;
                }
            }
        }
        None => {
            let ret = decl
                .return_type
                .as_ref()
                .map(|t| sema.resolve_type(t))
                .unwrap_or(CppType::Void);
            (ret, false, false, None, String::new(), true)
        }
    };
    let owner = owner.or_else(|| friend_of.map(|s| s.to_owned()));
    let prev_class = std::mem::replace(&mut sema.current_class, owner.clone());
    // Declared types of non-type template params (function template, or the
    // primary class template when checking a method of an instantiation).
    let mut tsubst_types: BTreeMap<String, CppType> = BTreeMap::new();
    for tp in &decl.template_params {
        if let super::ast::TemplateParam::NonType { ty, name, .. } = tp {
            let t = sema.resolve_type(ty);
            tsubst_types.insert(name.clone(), t);
        }
    }
    if let Some(cname) = &owner {
        let base = cname.split('<').next().unwrap_or(cname).trim().to_owned();
        if let Some(defs) = sema.class_templates.get(&base).cloned() {
            if let Some(primary) = defs
                .iter()
                .find(|d| d.decl.partial_spec_args.is_none())
                .or_else(|| defs.first())
            {
                for tp in &primary.decl.template_params {
                    if let super::ast::TemplateParam::NonType { ty, name, .. } = tp {
                        let t = sema.resolve_type(ty);
                        tsubst_types.insert(name.clone(), t);
                    }
                }
            }
        }
    }
    let mut ck = Ck {
        s: sema,
        scopes: vec![BTreeMap::new()],
        aliases: vec![BTreeMap::new()],
        ret_ty: ret_ty.clone(),
        ret_span: decl.name_span.clone(),
        fn_label: if display.is_empty() {
            mangled.to_owned()
        } else {
            display
        },
        this_class: owner.clone(),
        this_const: decl.is_const,
        terminated: false,
        unreachable_warned: false,
        loop_depth: 0,
        switch_stack: Vec::new(),
        lambdas: Vec::new(),
        tsubst,
        tsubst_types,
        generic_lambda_vars: BTreeMap::new(),
    };
    let mut params: Vec<CheckedParam> = Vec::new();
    if let Some(cname) = &owner {
        let this_ty = CppType::Pointer {
            pointee: Box::new(CppType::Class(cname.clone())),
            is_const: decl.is_const,
        };
        params.push(CheckedParam {
            name: "this".to_owned(),
            ty: this_ty.clone(),
            is_const: false,
            is_this: true,
            span: decl.span.clone(),
        });
        ck.declare(
            "this",
            VInfo {
                ty: this_ty,
                is_const: true,
                span: decl.span.clone(),
                ever_read: true,
                init: true,
                moved: false,
                maybe_unused: true,
                has_dtor: false,
                known_null: false,
                is_param: true,
            },
        );
    }
    for p in &decl.params {
        let mut ty = ck.s.resolve_type(&p.ty);
        ty = substitute_tparam(&ty, &ck.tsubst);
        let name = p.name.clone().unwrap_or_default();
        // param dtor tracking is not wired yet; the old `… && false` guard
        // (flagged as a logic bug by clippy 1.85) kept this permanently false.
        let has_dtor = false;
        if !name.is_empty()
            && !ck.declare(
                &name,
                VInfo {
                    ty: ty.clone(),
                    is_const: p.ty.is_const,
                    span: p.span.clone(),
                    ever_read: false,
                    init: true,
                    moved: false,
                    maybe_unused: p.is_maybe_unused,
                    has_dtor,
                    known_null: false,
                    is_param: true,
                },
            )
        {
            ck.err(
                "E-CPP-REDEF",
                &p.span,
                format!("duplicate parameter name '{name}'"),
                "rename one of the parameters",
            );
        }
        params.push(CheckedParam {
            name,
            ty,
            is_const: p.ty.is_const,
            is_this: false,
            span: p.span.clone(),
        });
    }
    // N-33 [dcl.fct.default]: publish checked parameter defaults.
    ck.fill_param_defaults(decl, method);
    let mut body = Vec::new();
    let mut base_inits = Vec::new();
    let mut field_inits = Vec::new();
    let mut dtor_fields = Vec::new();
    let mut dtor_bases = Vec::new();
    if let FuncBody::Block(stmts) = &decl.body {
        if is_ctor {
            let cname = owner.clone().unwrap_or_default();
            let (bi, fi) = ck.ctor_inits(&cname, decl);
            base_inits = bi;
            field_inits = fi;
        }
        if is_dtor {
            let cname = owner.clone().unwrap_or_default();
            let (df, db) = ck.dtor_chains(&cname);
            dtor_fields = df;
            dtor_bases = db;
        }
        for stmt in stmts {
            let st = ck.stmt(stmt);
            if matches!(stmt, Stmt::StructuredBinding { .. }) {
                if let CheckedStmt::Block(inner, _) = st {
                    body.extend(inner);
                    continue;
                }
            }
            // Multi-declarator declarations (`int a = 1, b = 2;`) declare all variables
            // in the function scope: flatten the declaration-group block so the
            // declarators are not popped out of scope by the block's RAII scoping.
            if matches!(stmt, Stmt::VarDecl(..)) {
                if let CheckedStmt::Block(inner, _) = st {
                    body.extend(inner);
                    continue;
                }
            }
            body.push(st);
        }
        if !is_ctor && !is_dtor && ck.ret_ty != CppType::Void && !ck.terminated {
            let simple = ck.fn_label.clone();
            let is_main = simple == "main" || simple == "int main()";
            if !is_main {
                ck.err_rel(
                    "E-CPP-MISSING-RETURN",
                    &decl.span,
                    format!(
                        "non-void function '{}' may reach the end without returning a value",
                        ck.fn_label
                    ),
                    "add a `return` statement on every control path",
                    vec![RelatedSpan::new(
                        ck.s.file.to_owned(),
                        ck.ret_span.start,
                        ck.ret_span.end,
                        "return type declared here".to_owned(),
                    )],
                );
            }
        }
        // Unused parameter + local warnings (function scope).
        let scope = ck.scopes.pop().unwrap_or_default();
        let unused_params: Vec<(String, Span)> = scope
            .iter()
            .filter(|(n, v)| {
                v.is_param && !v.ever_read && !v.maybe_unused && !n.starts_with('_') && *n != "this"
            })
            .map(|(n, v)| (n.clone(), v.span.clone()))
            .collect();
        for (name, span) in unused_params {
            ck.warn(
                "W-CPP-UNUSED-PARAM",
                &span,
                format!("unused parameter '{name}'"),
                "omit the parameter name or mark it `[[maybe_unused]]`",
            );
        }
        let unused_locals: Vec<(String, Span)> = scope
            .iter()
            .filter(|(n, v)| {
                !v.is_param
                    && !v.ever_read
                    && !v.maybe_unused
                    && !v.has_dtor
                    && !n.starts_with('_')
                    && !v.ty.is_ref()
            })
            .map(|(n, v)| (n.clone(), v.span.clone()))
            .collect();
        for (name, span) in unused_locals {
            ck.warn(
                "W-CPP-UNUSED-LOCAL",
                &span,
                format!("unused local variable '{name}'"),
                "remove it or mark it `[[maybe_unused]]`",
            );
        }
    }
    if ck.s.checked_func_mangled.insert(mangled.to_owned()) {
        ck.s.checked_funcs.push(CheckedFunc {
            mangled: mangled.to_owned(),
            display_name: ck.fn_label.clone(),
            params,
            ret_type: ck.ret_ty.clone(),
            is_public,
            is_defined: true,
            is_ctor,
            is_dtor,
            owner_class: owner,
            ctor_base_inits: base_inits,
            ctor_field_inits: field_inits,
            dtor_field_dtors: dtor_fields,
            dtor_base_dtors: dtor_bases,
            body,
            span: decl.span.clone(),
        });
    }
    ck.s.checked_lambdas.append(&mut ck.lambdas);
    ck.s.current_class = prev_class;
    ck.s.current_tsubst = prev_tsubst;
}

// --- check_globals_init ---
/// Namespace-scope global initializers: check each stored `raw_init` after
/// all bodies are checked (so callee and global references resolve), then
/// store the CheckedExpr for the lower lane's per-entry materialization
/// (N-37 layer 2). Single-element Direct/Brace forms keep the first element
/// as the stored initializer.
pub(crate) fn check_global_inits(sema: &mut Sema) {
    let jobs: Vec<(String, VarInit, Span)> = sema
        .global_vars
        .iter()
        .filter_map(|(n, gv)| {
            gv.raw_init
                .clone()
                .map(|ri| (n.clone(), ri, gv.span.clone()))
        })
        .collect();
    for (name, init, span) in jobs {
        let mut ck = Ck {
            s: sema,
            scopes: vec![BTreeMap::new()],
            aliases: vec![BTreeMap::new()],
            ret_ty: CppType::Void,
            ret_span: span.clone(),
            fn_label: format!("global-init:{name}"),
            this_class: None,
            this_const: false,
            terminated: false,
            unreachable_warned: false,
            loop_depth: 0,
            switch_stack: Vec::new(),
            lambdas: Vec::new(),
            tsubst: BTreeMap::new(),
            tsubst_types: BTreeMap::new(),
            generic_lambda_vars: BTreeMap::new(),
        };
        let checked = match &init {
            VarInit::Assign(e) => ck.expr(e),
            VarInit::Direct(es) | VarInit::Brace(es) => {
                let mut out = None;
                for e in es {
                    let c = ck.expr(e);
                    if out.is_none() {
                        out = Some(c);
                    }
                }
                match out {
                    Some(c) => c,
                    None => continue,
                }
            }
        };
        if let Some(gv) = ck.s.global_vars.get_mut(&name) {
            gv.init_expr = Some(checked);
        }
    }
}

// --- ck ---
impl<'s, 'a> Ck<'s, 'a> {
    /// Processes constructor member-initializer lists and default field inits.
    pub(crate) fn ctor_inits(
        &mut self,
        cname: &str,
        decl: &FuncDecl,
    ) -> (BaseInitPlan, FieldInitPlan) {
        let mut base_inits = Vec::new();
        let mut field_inits = Vec::new();
        let Some(ci) = self.s.classes.get(cname).cloned() else {
            return (base_inits, field_inits);
        };
        let mut mentioned: BTreeSet<String> = BTreeSet::new();
        for mi in &decl.ctor_inits {
            mentioned.insert(mi.name.clone());
            // Base class initializer? Compare by simple name (ignoring
            // namespace qualification and template arguments).
            fn simple(n: &str) -> &str {
                // Strip template arguments first (they may contain `::`,
                // e.g. `ValueBase<2, std::string>`), then namespaces.
                let no_tmpl = n.split('<').next().unwrap_or(n);
                no_tmpl.rsplit("::").next().unwrap_or(no_tmpl)
            }
            if let Some(base) = ci
                .bases
                .iter()
                .find(|b| b.base_class == mi.name || simple(&b.base_class) == simple(&mi.name))
            {
                let mut args = Vec::new();
                for a in &mi.args {
                    args.push(self.expr(a));
                }
                let bname = base.base_class.clone();
                let ctor = self.resolve_ctor(&bname, &mut args, &mi.span);
                base_inits.push((bname, ctor, args));
                continue;
            }
            // Field initializer.
            let Some((owner, fi, path)) = self.s.find_field_in_class(cname, &mi.name) else {
                self.err(
                    "E-CPP-BIND",
                    &mi.span,
                    format!("'{}' is not a member of '{cname}'", mi.name),
                    "member initializer must name a direct field or base class",
                );
                continue;
            };
            let _ = owner;
            let field_ty = fi.ty.clone();
            let fidx = fi.field_idx;
            let _ = path;
            let mut args = Vec::new();
            for a in &mi.args {
                args.push(self.expr(a));
            }
            let init_expr = if args.len() == 1 {
                self.convert(args.remove(0), &field_ty, &mi.span)
            } else {
                self.construct_value(&field_ty, args, &mi.span)
            };
            field_inits.push((fidx, field_ty, init_expr));
        }
        // Default initializers for unmentioned fields with source defaults.
        for f in &ci.fields {
            if mentioned.contains(&f.name) || f.is_static {
                continue;
            }
            if let Some(dflt) = &f.default_init {
                field_inits.push((f.field_idx, f.ty.clone(), dflt.clone()));
            } else if f.has_default_init {
                field_inits.push((f.field_idx, f.ty.clone(), self.zero_value(&f.ty, &f.span)));
            }
        }
        (base_inits, field_inits)
    }

    pub(crate) fn dtor_chains(&mut self, cname: &str) -> (DtorFieldPlan, DtorBasePlan) {
        let mut fields = Vec::new();
        let mut bases = Vec::new();
        if let Some(ci) = self.s.classes.get(cname).cloned() {
            for f in ci.fields.iter().rev() {
                if let Some(dm) = self.s.dtor_for_type(&f.ty) {
                    fields.push((f.field_idx, f.ty.clone(), dm));
                }
            }
            for b in ci.bases.iter().rev() {
                if let Some(dm) = self
                    .s
                    .classes
                    .get(&b.base_class)
                    .and_then(|bc| bc.dtor_mangled.clone())
                {
                    bases.push((b.field_idx, b.base_class.clone(), dm));
                }
            }
        }
        (fields, bases)
    }

    pub(crate) fn zero_value(&self, ty: &CppType, span: &Span) -> CheckedExpr {
        let kind = match ty {
            CppType::Bool => CheckedExprKind::BoolLit(false),
            CppType::Float | CppType::Double => CheckedExprKind::FloatLit(0.0),
            CppType::NullptrT => CheckedExprKind::Nullptr,
            CppType::Pointer { .. } => CheckedExprKind::Nullptr,
            _ if ty.is_int() || matches!(ty, CppType::Enum(_)) => CheckedExprKind::IntLit(0),
            _ => CheckedExprKind::IntLit(0),
        };
        CheckedExpr {
            kind,
            ty: ty.clone(),
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

// ============================================================================
// Template parameter substitution
// ============================================================================

pub(crate) fn substitute_tparam(
    ty: &CppType,
    tsubst: &BTreeMap<String, TemplateArgVal>,
) -> CppType {
    match ty {
        CppType::Class(n) | CppType::Enum(n) => {
            if let Some(TemplateArgVal::Type(t)) = tsubst.get(n) {
                return t.clone();
            }
            // Dependent member spelling like "C::char_type": substitute the leading
            // segment so `typename C::char_type` under C->Ctx becomes Ctx::char_type.
            let first = n.split("::").next().unwrap_or_default();
            if !first.is_empty() && n.len() > first.len() {
                if let Some(TemplateArgVal::Type(CppType::Class(sub_name))) = tsubst.get(first) {
                    let rebuilt = format!("{sub_name}{}", &n[first.len()..]);
                    return CppType::Class(rebuilt);
                }
            }
            ty.clone()
        }
        CppType::Pointer { pointee, is_const } => CppType::Pointer {
            pointee: Box::new(substitute_tparam(pointee, tsubst)),
            is_const: *is_const,
        },
        CppType::LValueRef { inner, is_const } => CppType::LValueRef {
            inner: Box::new(substitute_tparam(inner, tsubst)),
            is_const: *is_const,
        },
        CppType::RValueRef { inner, is_const } => CppType::RValueRef {
            inner: Box::new(substitute_tparam(inner, tsubst)),
            is_const: *is_const,
        },
        CppType::Array { elem, len } => CppType::Array {
            elem: Box::new(substitute_tparam(elem, tsubst)),
            len: *len,
        },
        CppType::FuncPtr { params, ret } => CppType::FuncPtr {
            params: params
                .iter()
                .map(|t| substitute_tparam(t, tsubst))
                .collect(),
            ret: Box::new(substitute_tparam(ret, tsubst)),
        },
        _ => ty.clone(),
    }
}

// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stmts_scoped(&mut self, stmts: &[Stmt], span: &Span) -> CheckedStmt {
        self.push_scope();
        let mut out = Vec::new();
        for s in stmts {
            let st = self.stmt(s);
            // Structured bindings declare names in the ENCLOSING scope (C++ [dcl.struct.bind]):
            // flatten the wrapper block so the bindings persist past it.
            if matches!(s, Stmt::StructuredBinding { .. }) {
                if let CheckedStmt::Block(inner, _) = st {
                    out.extend(inner);
                    continue;
                }
            }
            // Multi-declarator declarations (`int a = 1, b = 2;`) declare ALL variables
            // in the CURRENT scope — they must NOT be wrapped in a scope-creating block.
            // Flatten the declaration-group block so every declarator registers in scope.
            if matches!(s, Stmt::VarDecl(..)) {
                if let CheckedStmt::Block(inner, _) = st {
                    out.extend(inner);
                    continue;
                }
            }
            out.push(st);
        }
        self.pop_scope();
        CheckedStmt::Block(out, span.clone())
    }
}

// --- range_for ---
// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn range_for(
        &mut self,
        decl: &RangeForDecl,
        range: &Expr,
        body: &Stmt,
        span: &Span,
    ) -> CheckedStmt {
        let range_e = self.expr(range);
        let range_ty = range_e.ty.clone();
        let base = range_ty.strip_ref().clone();
        let tag = span.start;
        let range_name = format!("__rf_range_{tag}");
        let begin_name = format!("__rf_begin_{tag}");
        let end_name = format!("__rf_end_{tag}");

        // Determine container kind + element type + iterator ops
        let Some((elem_ty, begin_op)) = self.range_container(&base, range) else {
            return CheckedStmt::Empty;
        };
        let end_op = range_end_op(&begin_op);
        let iter_ty = self.range_iterator_type(&begin_op);

        let mut out = Vec::new();
        self.push_scope();
        // __range = range
        self.declare(
            &range_name,
            VInfo {
                ty: base.clone(),
                is_const: false,
                span: span.clone(),
                ever_read: true,
                init: true,
                moved: false,
                maybe_unused: true,
                has_dtor: false,
                known_null: false,
                is_param: false,
            },
        );
        out.push(CheckedStmt::VarDecl(CheckedVarDecl {
            name: range_name.clone(),
            ty: base.clone(),
            is_const: false,
            init: Some(CheckedVarInit::Expr(range_e)),
            dtor_mangled: None,
            span: span.clone(),
        }));
        let mk_iter = |op: StlCallOp, name: &str| {
            CheckedStmt::VarDecl(CheckedVarDecl {
                name: name.to_owned(),
                ty: iter_ty.clone(),
                is_const: false,
                init: Some(CheckedVarInit::Expr(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op,
                        args: vec![CheckedExpr {
                            kind: CheckedExprKind::Var(range_name.clone()),
                            ty: base.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }],
                    },
                    ty: iter_ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })),
                dtor_mangled: None,
                span: span.clone(),
            })
        };
        self.declare(
            &begin_name,
            VInfo {
                ty: iter_ty.clone(),
                is_const: false,
                span: span.clone(),
                ever_read: true,
                init: true,
                moved: false,
                maybe_unused: true,
                has_dtor: false,
                known_null: false,
                is_param: false,
            },
        );
        self.declare(
            &end_name,
            VInfo {
                ty: iter_ty.clone(),
                is_const: false,
                span: span.clone(),
                ever_read: true,
                init: true,
                moved: false,
                maybe_unused: true,
                has_dtor: false,
                known_null: false,
                is_param: false,
            },
        );
        out.push(mk_iter(begin_op.clone(), &begin_name));
        out.push(mk_iter(end_op, &end_name));

        // Loop variable
        let var_name = decl
            .names
            .first()
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| "__x".to_owned());
        let is_ref = matches!(
            decl.ty.kind,
            super::ast::TypeExprKind::LValueRef(_) | super::ast::TypeExprKind::RValueRef(_)
        );
        let loop_body: CheckedStmt = {
            self.push_scope();
            if is_ref {
                self.aliases.last_mut().expect("alias scope").insert(
                    var_name.clone(),
                    AliasInfo {
                        container: begin_name.clone(),
                        elem_ty: elem_ty.clone(),
                        iter_ty: iter_ty.clone(),
                    },
                );
            } else {
                let deref = CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::IterDeref(elem_ty.clone()),
                        args: vec![CheckedExpr {
                            kind: CheckedExprKind::Var(begin_name.clone()),
                            ty: iter_ty.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }],
                    },
                    ty: elem_ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
                self.declare(
                    &var_name,
                    VInfo {
                        ty: elem_ty.clone(),
                        is_const: decl.ty.is_const,
                        span: span.clone(),
                        ever_read: false,
                        init: true,
                        moved: false,
                        maybe_unused: false,
                        has_dtor: false,
                        known_null: false,
                        is_param: false,
                    },
                );
                // Materialize `x = *begin` at loop-body start
                let decl_stmt = CheckedStmt::VarDecl(CheckedVarDecl {
                    name: var_name.clone(),
                    ty: elem_ty.clone(),
                    is_const: decl.ty.is_const,
                    init: Some(CheckedVarInit::Expr(deref)),
                    dtor_mangled: None,
                    span: span.clone(),
                });
                let saved = self.terminated;
                self.terminated = false;
                self.loop_depth += 1;
                let b = self.stmt(body);
                self.loop_depth -= 1;
                self.terminated = saved;
                self.pop_scope();
                let cond = CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::IterNe(elem_ty.clone()),
                        args: vec![
                            CheckedExpr {
                                kind: CheckedExprKind::Var(begin_name.clone()),
                                ty: iter_ty.clone(),
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            CheckedExpr {
                                kind: CheckedExprKind::Var(end_name.clone()),
                                ty: iter_ty.clone(),
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                        ],
                    },
                    ty: CppType::Bool,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
                let step = CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::IterInc(elem_ty.clone()),
                        args: vec![CheckedExpr {
                            kind: CheckedExprKind::Var(begin_name.clone()),
                            ty: iter_ty.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }],
                    },
                    ty: iter_ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
                out.push(CheckedStmt::For {
                    init: None,
                    cond: Some(cond),
                    step: Some(step),
                    body: Box::new(CheckedStmt::Block(vec![decl_stmt, b], span.clone())),
                    span: span.clone(),
                });
                self.pop_scope();
                return CheckedStmt::Block(out, span.clone());
            }
            let saved = self.terminated;
            self.terminated = false;
            self.loop_depth += 1;
            let b = self.stmt(body);
            self.loop_depth -= 1;
            self.terminated = saved;
            self.pop_scope();
            b
        };
        let cond = CheckedExpr {
            kind: CheckedExprKind::StlOp {
                op: StlCallOp::IterNe(elem_ty.clone()),
                args: vec![
                    CheckedExpr {
                        kind: CheckedExprKind::Var(begin_name.clone()),
                        ty: iter_ty.clone(),
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                    CheckedExpr {
                        kind: CheckedExprKind::Var(end_name.clone()),
                        ty: iter_ty.clone(),
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                ],
            },
            ty: CppType::Bool,
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        let step = CheckedExpr {
            kind: CheckedExprKind::StlOp {
                op: StlCallOp::IterInc(elem_ty.clone()),
                args: vec![CheckedExpr {
                    kind: CheckedExprKind::Var(begin_name.clone()),
                    ty: iter_ty.clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                }],
            },
            ty: iter_ty.clone(),
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        out.push(CheckedStmt::For {
            init: None,
            cond: Some(cond),
            step: Some(step),
            body: Box::new(loop_body),
            span: span.clone(),
        });
        self.pop_scope();
        CheckedStmt::Block(out, span.clone())
    }
}

// --- container ---
/// The end iterator operation that pairs with the begin operation a range-for
/// classified the container with.
fn range_end_op(begin: &StlCallOp) -> StlCallOp {
    match begin {
        StlCallOp::VecBegin(e) => StlCallOp::VecEnd(e.clone()),
        StlCallOp::ArrBegin(e, n) => StlCallOp::ArrEnd(e.clone(), *n),
        StlCallOp::MapBegin(k, v) => StlCallOp::MapEnd(k.clone(), v.clone()),
        StlCallOp::StrBegin => StlCallOp::StrEnd,
        _ => unreachable!(),
    }
}

impl<'s, 'a> Ck<'s, 'a> {
    /// Element type and begin operation of the container a range-for iterates,
    /// or `None` after reporting that the type is not iterable.
    fn range_container(&mut self, base: &CppType, range: &Expr) -> Option<(CppType, StlCallOp)> {
        match base {
            CppType::Class(cn) => {
                let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                match stl {
                    Some(StlKind::Vector(e)) => Some((e.clone(), StlCallOp::VecBegin(e.clone()))),
                    Some(StlKind::Array(e, n)) => {
                        Some((e.clone(), StlCallOp::ArrBegin(e.clone(), n)))
                    }
                    Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => Some((
                        CppType::Class(format!("std::pair<{}, {}>", k.display(), v.display())),
                        StlCallOp::MapBegin(k.clone(), v.clone()),
                    )),
                    Some(StlKind::String) | Some(StlKind::StringView) => {
                        Some((CppType::Char, StlCallOp::StrBegin))
                    }
                    _ => {
                        self.err(
                            "E-CPP-BIND",
                            &range.span,
                            format!(
                                "type '{}' is not iterable in a range-for loop",
                                base.display()
                            ),
                            "range-for requires an array, std::vector, std::map, or std::string",
                        );
                        None
                    }
                }
            }
            CppType::Array { elem, .. } => {
                Some(((*elem.clone()), StlCallOp::ArrBegin(*elem.clone(), 0)))
            }
            _ => {
                self.err(
                    "E-CPP-BIND",
                    &range.span,
                    format!(
                        "type '{}' is not iterable in a range-for loop",
                        base.display()
                    ),
                    "range-for requires an array, std::vector, std::map, or std::string",
                );
                None
            }
        }
    }

    /// Register the iterator class of `op` so the lowerer has a layout, then
    /// return the iterator type.
    fn range_iterator_type(&mut self, op: &StlCallOp) -> CppType {
        match op {
            StlCallOp::VecBegin(e) => {
                let n = format!("std::vector<{}>::iterator", e.display());
                self.s.ensure_stl_class(&n, StlKind::VectorIter(e.clone()));
                CppType::Class(n)
            }
            StlCallOp::ArrBegin(e, n) => {
                let nm = format!("std::array<{}, {}>::iterator", e.display(), n);
                self.s
                    .ensure_stl_class(&nm, StlKind::ArrayIter(e.clone(), *n));
                CppType::Class(nm)
            }
            StlCallOp::MapBegin(k, v) => {
                let n = format!("std::map<{}, {}>::iterator", k.display(), v.display());
                self.s
                    .ensure_stl_class(&n, StlKind::MapIter(k.clone(), v.clone()));
                CppType::Class(n)
            }
            StlCallOp::StrBegin => {
                self.s
                    .ensure_stl_class("std::string::iterator", StlKind::StringIter);
                CppType::Class("std::string::iterator".to_owned())
            }
            _ => CppType::Class("std::string::iterator".to_owned()),
        }
    }
}

// --- stmt ---
// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stmt(&mut self, s: &Stmt) -> CheckedStmt {
        if self.terminated && !self.unreachable_warned && !matches!(s, Stmt::Empty(_)) {
            {
                self.unreachable_warned = true;
                self.warn(
                    "W-CPP-UNREACHABLE",
                    s.span(),
                    "unreachable statement after unconditional control transfer",
                    "remove code after `return`/`throw`/`break`/`continue`",
                );
            }
        }
        match s {
            Stmt::Block(stmts, span) => self.stmts_scoped(stmts, span),
            Stmt::VarDecl(decls, span) => {
                let mut out = Vec::new();
                for vd in decls {
                    out.push(self.var_decl(vd, span));
                }
                if out.len() == 1 {
                    out.remove(0)
                } else {
                    CheckedStmt::Block(out, span.clone())
                }
            }
            Stmt::StructuredBinding {
                is_const: _,
                is_ref: _,
                is_rval_ref: _,
                names,
                init,
                span,
            } => self.structured_binding(names, init, span),
            Stmt::Expr(e, span) => {
                let ce = self.expr(e);
                CheckedStmt::Expr(ce, span.clone())
            }
            Stmt::Return(e, span) => self.return_stmt(e.as_ref(), span),
            Stmt::If {
                is_constexpr,
                init,
                cond,
                then_branch,
                else_branch,
                span,
            } => self.if_stmt(
                *is_constexpr,
                init.as_deref(),
                cond,
                then_branch,
                else_branch.as_deref(),
                span,
            ),
            Stmt::While { cond, body, span } => {
                let c = self.expr(cond);
                let c = self.to_bool(c, &cond.span);
                let saved = self.terminated;
                self.terminated = false;
                self.loop_depth += 1;
                let b = self.stmt(body);
                self.loop_depth -= 1;
                self.terminated = saved;
                CheckedStmt::While {
                    cond: c,
                    body: Box::new(b),
                    span: span.clone(),
                }
            }
            Stmt::DoWhile { body, cond, span } => {
                let saved = self.terminated;
                self.terminated = false;
                self.loop_depth += 1;
                let b = self.stmt(body);
                self.loop_depth -= 1;
                self.terminated = saved;
                let c = self.expr(cond);
                let c = self.to_bool(c, &cond.span);
                CheckedStmt::DoWhile {
                    body: Box::new(b),
                    cond: c,
                    span: span.clone(),
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                span,
            } => self.for_stmt(init.as_deref(), cond.as_ref(), step.as_ref(), body, span),
            Stmt::RangeFor {
                decl,
                range,
                body,
                span,
            } => self.range_for(decl, range, body, span),
            Stmt::Switch { cond, cases, span } => self.switch_stmt(cond, cases, span),
            Stmt::Break(span) => {
                if self.loop_depth == 0 && self.switch_stack.is_empty() {
                    self.err(
                        "E-CPP-SYNTAX",
                        span,
                        "`break` outside of a loop or switch",
                        "use `break` only inside loops or switch statements",
                    );
                }
                self.terminated = true;
                CheckedStmt::Break(span.clone())
            }
            Stmt::Continue(span) => {
                if self.loop_depth == 0 {
                    self.err(
                        "E-CPP-SYNTAX",
                        span,
                        "`continue` outside of a loop",
                        "use `continue` only inside loops",
                    );
                }
                self.terminated = true;
                CheckedStmt::Continue(span.clone())
            }
            Stmt::Try {
                try_body,
                catches,
                span,
            } => self.try_stmt(try_body, catches, span),
            Stmt::Throw(e, span) => {
                let ce = e.as_ref().map(|x| self.expr(x));
                self.terminated = true;
                CheckedStmt::Throw {
                    expr: ce,
                    span: span.clone(),
                }
            }
            Stmt::StaticAssert { cond, msg, span } => {
                let v = self.s.eval_const_expr(cond);
                match v {
                    Some(cv) if cv.as_bool() => CheckedStmt::Empty,
                    Some(_) => {
                        self.err(
                            "E-CPP-CONSTEXPR",
                            span,
                            format!(
                                "static_assert failed: {}",
                                msg.clone()
                                    .unwrap_or_else(|| "assertion is false".to_owned())
                            ),
                            "ensure the constant expression evaluates to true",
                        );
                        CheckedStmt::Empty
                    }
                    None => {
                        self.err(
                            "E-CPP-CONSTEXPR",
                            span,
                            "static_assert condition is not a constant expression",
                            "use only compile-time evaluable expressions in static_assert",
                        );
                        CheckedStmt::Empty
                    }
                }
            }
            Stmt::LocalItem(item) => {
                // Local class/enum definitions: collect but do not codegen methods here.
                self.s.collect_item(item);
                // Trailing variables of a function-local class declaration
                // (`struct { ... } enter_state;`) arrive as an Item::GlobalVar,
                // possibly wrapped in an anonymous namespace by the parser.
                // They are function LOCALS: run them through the normal
                // local-variable path so lookup and lowering treat them as
                // locals instead of file-scope globals.
                let local_vars: &[crate::ast::VarDecl] = match item.as_ref() {
                    crate::ast::Item::GlobalVar(vs) => vs.as_slice(),
                    crate::ast::Item::Namespace { items, .. } => items
                        .iter()
                        .find_map(|it| match it {
                            crate::ast::Item::GlobalVar(vs) => Some(vs.as_slice()),
                            _ => None,
                        })
                        .unwrap_or(&[]),
                    _ => &[],
                };
                let mut out: Vec<CheckedStmt> = Vec::new();
                let mut last_span: Option<Span> = None;
                for v in local_vars {
                    last_span = Some(v.span.clone());
                    out.push(self.var_decl(v, &v.span));
                    // These are function locals, not file-scope globals: drop
                    // the collect-phase registration so check_global_inits
                    // does not re-check their initializers without scopes.
                    // Collect-phase registration is QUALIFIED (`detail::p`),
                    // so drop both the bare and any qualified forms (N-62).
                    let qn_suffix = format!("::{}", v.name);
                    self.s
                        .global_vars
                        .retain(|k, _| k != &v.name && !k.ends_with(&qn_suffix));
                }
                match out.len() {
                    0 => CheckedStmt::Empty,
                    1 => out.remove(0),
                    _ => CheckedStmt::Block(out, last_span.unwrap_or_else(|| item.span().clone())),
                }
            }
            Stmt::Fallthrough(_) => CheckedStmt::Empty,
            Stmt::Unsupported { feature, msg, span } => {
                let f = feature.clone();
                self.s.emit_unsupported(span.clone(), &f, msg.clone());
                CheckedStmt::Empty
            }
            Stmt::Empty(_) => CheckedStmt::Empty,
        }
    }
}

// --- structured_binding ---
// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn structured_binding(
        &mut self,
        names: &[(String, Span)],
        init: &Expr,
        span: &Span,
    ) -> CheckedStmt {
        let ce = self.expr(init);
        let base_ty = ce.ty.clone();
        let mut out = Vec::new();
        // Hidden temp holding the value
        let tmp = format!("__sb_{}", names.first().map(|n| n.1.start).unwrap_or(0));
        let tmp_inserted = self.declare(
            &tmp,
            VInfo {
                ty: base_ty.clone(),
                is_const: false,
                span: span.clone(),
                ever_read: true,
                init: true,
                moved: false,
                maybe_unused: true,
                has_dtor: false,
                known_null: false,
                is_param: false,
            },
        );
        let _ = tmp_inserted;
        out.push(CheckedStmt::VarDecl(CheckedVarDecl {
            name: tmp.clone(),
            ty: base_ty.clone(),
            is_const: false,
            init: Some(CheckedVarInit::Expr(ce)),
            dtor_mangled: None,
            span: span.clone(),
        }));
        // Resolve each name to a field/index
        let fields: Vec<(String, CppType, usize)> = match &base_ty {
            CppType::Class(cn) => {
                let ci = self.s.classes.get(cn).cloned();
                match ci {
                    Some(ci) if ci.stl_kind.is_some() || !ci.fields.is_empty() => ci
                        .fields
                        .iter()
                        .map(|f| (f.name.clone(), f.ty.clone(), f.field_idx))
                        .collect(),
                    _ => Vec::new(),
                }
            }
            CppType::Array { elem, .. } => (0..names.len())
                .map(|i| (format!("{i}"), (*elem.clone()), i))
                .collect(),
            _ => Vec::new(),
        };
        for (i, (name, nspan)) in names.iter().enumerate() {
            let Some((_, fty, fidx)) = fields.get(i) else {
                self.err(
                    "E-CPP-BIND",
                    nspan,
                    format!("cannot bind '{name}' in structured binding"),
                    "structured binding arity must match the destructured type",
                );
                continue;
            };
            let access = CheckedExpr {
                kind: match &base_ty {
                    CppType::Class(cn) => CheckedExprKind::FieldAccess {
                        base: Box::new(CheckedExpr {
                            kind: CheckedExprKind::Var(tmp.clone()),
                            ty: base_ty.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }),
                        is_arrow: false,
                        owner_class: cn.clone(),
                        field_idx: *fidx,
                        base_path: Vec::new(),
                    },
                    _ => CheckedExprKind::ArrayIndex {
                        base: Box::new(CheckedExpr {
                            kind: CheckedExprKind::Var(tmp.clone()),
                            ty: base_ty.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }),
                        index: Box::new(self.int_expr(i as i64, nspan)),
                    },
                },
                ty: fty.clone(),
                cat: ValueCat::LValue,
                span: nspan.clone(),
            };
            self.declare(
                name,
                VInfo {
                    ty: fty.clone(),
                    is_const: false,
                    span: nspan.clone(),
                    ever_read: false,
                    init: true,
                    moved: false,
                    maybe_unused: false,
                    has_dtor: false,
                    known_null: false,
                    is_param: false,
                },
            );
            out.push(CheckedStmt::VarDecl(CheckedVarDecl {
                name: name.clone(),
                ty: fty.clone(),
                is_const: false,
                init: Some(CheckedVarInit::Expr(access)),
                dtor_mangled: None,
                span: nspan.clone(),
            }));
        }
        CheckedStmt::Block(out, span.clone())
    }

    pub(crate) fn return_stmt(&mut self, e: Option<&Expr>, span: &Span) -> CheckedStmt {
        match e {
            None => {
                if self.ret_ty != CppType::Void {
                    let is_main = self.fn_label == "main" || self.fn_label == "int main()";
                    if !is_main {
                        self.err(
                            "E-CPP-MISSING-RETURN",
                            span,
                            format!("non-void function '{}' must return a value", self.fn_label),
                            "return a value of the declared return type",
                        );
                    }
                }
                self.terminated = true;
                CheckedStmt::Return(None, span.clone())
            }
            Some(re) => {
                let ce = self.expr(re);
                // Escaping reference check: returning a local by reference/pointer.
                if (self.ret_ty.is_ref() || matches!(self.ret_ty, CppType::Pointer { .. }))
                    && !matches!(self.ret_ty, CppType::Pointer { is_const: true, .. })
                {
                    if let CheckedExprKind::Var(name) = &ce.kind {
                        let is_local = self
                            .lookup(name)
                            .is_some_and(|v| !v.is_param && !matches!(v.ty, CppType::Class(_)));
                        let vspan = self.lookup(name).map(|v| v.span.clone());
                        if is_local && self.lookup(name).is_some() {
                            // Allow returning locals only if ret type is not ref/pointer
                            if self.ret_ty.is_ref() {
                                self.err_rel(
                                    "E-CPP-ESCAPING-REF",
                                    span,
                                    format!("returning reference to local variable '{name}'"),
                                    "return by value or allocate the object on the heap",
                                    vec![RelatedSpan::new(
                                        self.s.file.to_owned(),
                                        vspan.clone().unwrap_or(0..0).start,
                                        vspan.unwrap_or(0..0).end,
                                        "local declared here".to_owned(),
                                    )],
                                );
                            }
                        }
                    }
                }
                if self.ret_ty.is_ref() {
                    if let CheckedExprKind::Var(name) = &ce.kind {
                        let local = self.lookup(name).is_some_and(|v| !v.is_param);
                        if local {
                            let vspan = self.lookup(name).map(|v| v.span.clone()).unwrap_or(0..0);
                            self.err_rel(
                                "E-CPP-ESCAPING-REF",
                                span,
                                format!("returning reference to local variable '{name}'"),
                                "return by value or extend the variable's lifetime",
                                vec![RelatedSpan::new(
                                    self.s.file.to_owned(),
                                    vspan.start,
                                    vspan.end,
                                    "local declared here".to_owned(),
                                )],
                            );
                        }
                    }
                }
                let conv = if self.ret_ty == CppType::Void {
                    ce
                } else {
                    self.convert(ce, &self.ret_ty.clone(), span)
                };
                self.terminated = true;
                CheckedStmt::Return(Some(conv), span.clone())
            }
        }
    }

    pub(crate) fn if_stmt(
        &mut self,
        is_constexpr: bool,
        init: Option<&Stmt>,
        cond: &Expr,
        then_branch: &Stmt,
        else_branch: Option<&Stmt>,
        span: &Span,
    ) -> CheckedStmt {
        if is_constexpr {
            let v = self.s.eval_const_expr(cond);
            return match v.map(|c| c.as_bool()) {
                Some(true) => self.stmt(then_branch),
                Some(false) => else_branch
                    .map(|e| self.stmt(e))
                    .unwrap_or(CheckedStmt::Empty),
                None => {
                    self.err(
                        "E-CPP-CONSTEXPR",
                        &cond.span,
                        "`if constexpr` condition is not a constant expression",
                        "use a compile-time evaluable condition",
                    );
                    CheckedStmt::Empty
                }
            };
        }
        self.push_scope();
        let init_stmt = init.map(|s| self.stmt(s));
        let c = self.expr(cond);
        let c = self.to_bool(c, &cond.span);
        let saved = self.terminated;
        self.terminated = false;
        let t = self.stmt(then_branch);
        let t_term = self.terminated;
        self.terminated = false;
        let e = else_branch.map(|x| self.stmt(x));
        let e_term = self.terminated;
        self.terminated = saved || (t_term && e.is_some() && e_term);
        self.pop_scope();
        let then_b = match init_stmt {
            Some(i) => Box::new(CheckedStmt::Block(vec![i, t], span.clone())),
            None => Box::new(t),
        };
        CheckedStmt::If {
            cond: c,
            then_branch: then_b,
            else_branch: e.map(Box::new),
            span: span.clone(),
        }
    }

    pub(crate) fn for_stmt(
        &mut self,
        init: Option<&Stmt>,
        cond: Option<&Expr>,
        step: Option<&Expr>,
        body: &Stmt,
        span: &Span,
    ) -> CheckedStmt {
        self.push_scope();
        let init_b = init.map(|s| Box::new(self.stmt(s)));
        let cond_c = cond.map(|c| {
            let ce = self.expr(c);
            self.to_bool(ce, &c.span)
        });
        let step_c = step.map(|s| self.expr(s));
        let saved = self.terminated;
        self.terminated = false;
        self.loop_depth += 1;
        let body_b = self.stmt(body);
        self.loop_depth -= 1;
        self.terminated = saved;
        self.pop_scope();
        CheckedStmt::For {
            init: init_b,
            cond: cond_c,
            step: step_c,
            body: Box::new(body_b),
            span: span.clone(),
        }
    }
}

// --- switch_stmt ---
// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn switch_stmt(
        &mut self,
        cond: &Expr,
        cases: &[super::ast::SwitchCase],
        span: &Span,
    ) -> CheckedStmt {
        let cond_e = self.expr(cond);
        let cond_ty = cond_e.ty.clone();
        let (is_enum, enum_variants) = match &cond_ty {
            CppType::Enum(n) => {
                let vars = self
                    .s
                    .enums
                    .get(n)
                    .map(|e| e.variants.values().copied().collect())
                    .unwrap_or_default();
                (true, vars)
            }
            _ => (false, BTreeSet::new()),
        };
        self.switch_stack.push(SwitchCtx {
            has_default: false,
            is_enum,
            enum_variants,
            seen: BTreeSet::new(),
        });
        let mut checked_cases = Vec::new();
        for case in cases {
            let label = case.label.as_ref().map(|e| {
                let v = self.s.eval_const_expr(e);
                match v.and_then(|c| c.as_i64()) {
                    Some(v) => v,
                    None => {
                        self.err(
                            "E-CPP-CONSTEXPR",
                            &e.span,
                            "case label is not a constant expression",
                            "case labels must be compile-time constants",
                        );
                        0
                    }
                }
            });
            if let Some(l) = label {
                let ctx = self.switch_stack.last_mut().expect("switch ctx");
                ctx.seen.insert(l);
            }
            if label.is_none() {
                self.switch_stack
                    .last_mut()
                    .expect("switch ctx")
                    .has_default = true;
            }
            // Fallthrough warning for previous non-empty case
            let mut stmts = Vec::new();
            let saved = self.terminated;
            self.terminated = false;
            for s in &case.stmts {
                stmts.push(self.stmt(s));
            }
            let case_terminated = self.terminated;
            self.terminated = saved;
            if !case.stmts.is_empty() && !case_terminated && !case.has_fallthrough {
                // Only warn if a following case exists
                let idx = checked_cases.len();
                let _ = idx;
                let next_span = case.span.clone();
                self.warn(
                    "W-CPP-SWITCH-FALLTHROUGH",
                    &next_span,
                    "non-empty `case` falls through to the next case without `break`",
                    "add `break;` or mark intentional fallthrough with `[[fallthrough]];`",
                );
            }
            checked_cases.push(CheckedSwitchCase { label, stmts });
        }
        // Remove fallthrough warning for the last case (it doesn't fall through anywhere)
        let ctx = self.switch_stack.pop().expect("switch ctx");
        let covered = ctx.is_enum && ctx.seen == ctx.enum_variants && !ctx.enum_variants.is_empty();
        if !ctx.has_default && !covered {
            self.warn(
                "W-CPP-SWITCH-DEFAULT",
                span,
                "`switch` statement has no `default:` branch",
                "add a `default:` branch or cover all enumerators",
            );
        }
        CheckedStmt::Switch {
            cond: cond_e,
            cases: checked_cases,
            span: span.clone(),
        }
    }

    pub(crate) fn try_stmt(
        &mut self,
        try_body: &[Stmt],
        catches: &[super::ast::CatchClause],
        span: &Span,
    ) -> CheckedStmt {
        self.push_scope();
        let mut tb = Vec::new();
        for s in try_body {
            tb.push(self.stmt(s));
        }
        self.pop_scope();
        let saved = self.terminated;
        self.terminated = false;
        let mut cc = Vec::new();
        for c in catches {
            self.push_scope();
            let (catch_ty, match_class, var_name, by_ref) = match &c.param {
                None => (None, None, None, false),
                Some((te, name)) => {
                    let mut t = self.s.resolve_type(te);
                    t = substitute_tparam(&t, &self.tsubst);
                    let by_ref = t.is_ref();
                    let base = t.strip_ref().clone();
                    let mc = match &base {
                        CppType::Class(cn) => Some(cn.clone()),
                        _ => None,
                    };
                    if let Some(n) = name {
                        self.declare(
                            n,
                            VInfo {
                                ty: base.clone(),
                                is_const: te.is_const,
                                span: c.span.clone(),
                                ever_read: false,
                                init: true,
                                moved: false,
                                maybe_unused: false,
                                has_dtor: false,
                                known_null: false,
                                is_param: false,
                            },
                        );
                    }
                    (Some(base), mc, name.clone(), by_ref)
                }
            };
            let mut body = Vec::new();
            for s in &c.body {
                body.push(self.stmt(s));
            }
            self.pop_scope();
            cc.push(CheckedCatch {
                catch_ty,
                match_class,
                match_kind: None,
                var_name,
                by_ref,
                body,
                span: c.span.clone(),
            });
        }
        self.terminated = saved;
        CheckedStmt::Try {
            try_body: tb,
            catches: cc,
            span: span.clone(),
        }
    }
}

pub(crate) fn array_elem(ty: &CppType) -> CppType {
    match ty {
        CppType::Array { elem, .. } => (**elem).clone(),
        _ => ty.clone(),
    }
}

pub(crate) fn deduce_auto(ty: &CppType) -> CppType {
    match ty {
        CppType::LValueRef { inner, .. } | CppType::RValueRef { inner, .. } => (**inner).clone(),
        other => other.clone(),
    }
}

pub(crate) fn deduce_init_list(elems: &[CheckedExpr]) -> CppType {
    elems
        .first()
        .map(|e| e.ty.clone())
        .unwrap_or(CppType::Error)
}

// --- var_decl ---
// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn var_decl(&mut self, vd: &super::ast::VarDecl, _span: &Span) -> CheckedStmt {
        let mut ty = self.s.resolve_type(&vd.ty);
        ty = substitute_tparam(&ty, &self.tsubst);
        let is_auto = matches!(vd.ty.kind, super::ast::TypeExprKind::Auto);
        let is_const = vd.ty.is_const || vd.is_constexpr;
        // Review r2 stopgap R2-02 (decision 27): function-local `static`
        // storage duration is not modeled, so a mutable static local
        // silently resets on every call. Reject it; `static const` locals
        // keep their correct constant value. This gate covers both callers
        // of var_decl: plain local statements (Stmt::VarDecl) and the
        // trailing variables of function-local class declarations
        // (Stmt::LocalItem).
        if vd.is_static && !is_const {
            self.s
                .bag
                .push_boxed(utiny_frontend_spi::unsupported_feature(
                    self.s.file,
                    vd.span.clone(),
                    "mutable.static.local",
                    &format!(
                        "static local '{}' is mutable; only static const locals are supported",
                        vd.name
                    ),
                    "add `const` or use an automatic (non-static) variable instead",
                ));
        }

        // Evaluate initializer first for auto deduction.
        let mut init: Option<CheckedVarInit> = None;
        let mut deduced = ty.clone();
        match &vd.init {
            Some(super::ast::VarInit::Assign(e)) => {
                if let ExprKind::InitList(elems) = &e.kind {
                    // `= {a, b, c}` brace init
                    let checked: Vec<CheckedExpr> = elems.iter().map(|x| self.expr(x)).collect();
                    let target = if is_auto {
                        deduce_init_list(&checked)
                    } else {
                        deduced.clone()
                    };
                    deduced = target.clone();
                    init = Some(self.brace_init(&target, checked, &e.span));
                } else {
                    let ce = self.expr(e);
                    if is_auto {
                        deduced = deduce_auto(&ce.ty);
                    }
                    let cv = self.convert(ce, &deduced, &e.span);
                    init = Some(self.var_init_from_expr(&deduced, cv, &e.span));
                }
            }
            Some(super::ast::VarInit::Direct(args)) => {
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                if is_auto {
                    deduced =
                        deduce_auto(checked.first().map(|c| &c.ty).unwrap_or(&CppType::Error));
                }
                let ce = self.construct_value(&deduced, checked, &vd.span);
                init = Some(self.var_init_from_expr(&deduced, ce, &vd.span));
            }
            Some(super::ast::VarInit::Brace(args)) => {
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                if is_auto {
                    deduced =
                        deduce_auto(checked.first().map(|c| &c.ty).unwrap_or(&CppType::Error));
                }
                init = Some(self.brace_init(&deduced, checked, &vd.span));
            }
            None => {}
        }
        if is_auto && matches!(deduced, CppType::Error) {
            self.err(
                "E-CPP-BIND",
                &vd.name_span,
                format!("cannot deduce type for 'auto {}'", vd.name),
                "provide an initializer from which the type can be deduced",
            );
        }
        // constexpr check
        if vd.is_constexpr {
            let ok = match &vd.init {
                Some(super::ast::VarInit::Assign(e)) => self.s.eval_const_expr(e).is_some(),
                Some(super::ast::VarInit::Direct(args))
                | Some(super::ast::VarInit::Brace(args)) => {
                    args.len() == 1 && self.s.eval_const_expr(&args[0]).is_some()
                }
                None => false,
            };
            if !ok {
                self.err(
                    "E-CPP-CONSTEXPR",
                    &vd.name_span,
                    format!(
                        "constexpr variable '{}' is not initialized by a constant expression",
                        vd.name
                    ),
                    "initialize with a compile-time constant expression",
                );
            }
        }
        // Abstract class instantiation check.
        if let CppType::Class(cn) = &deduced {
            if let Some(ci) = self.s.classes.get(cn) {
                if ci.is_abstract() && ci.stl_kind.is_none() {
                    let abstract_methods: Vec<(String, Span)> = ci.abstract_methods.clone();
                    let related: Vec<RelatedSpan> = abstract_methods
                        .iter()
                        .map(|(m, sp)| {
                            RelatedSpan::new(
                                self.s.file.to_owned(),
                                sp.start,
                                sp.end,
                                format!("pure virtual function '{m}' declared here"),
                            )
                        })
                        .collect();
                    self.err_rel(
                        "E-CPP-ABSTRACT-INST",
                        &vd.name_span,
                        format!("cannot instantiate abstract class '{cn}'"),
                        "override all pure virtual functions or hold a pointer/reference",
                        related,
                    );
                }
            }
        }
        let has_dtor = self.s.dtor_for_type(&deduced).is_some()
            || matches!(&deduced, CppType::Class(cn) if self.s.classes.get(cn).is_some_and(|c| c.needs_dtor));
        let dtor_mangled = self.s.dtor_for_type(&deduced);
        let known_null = match &vd.init {
            Some(super::ast::VarInit::Assign(e)) => matches!(e.kind, ExprKind::Nullptr),
            Some(super::ast::VarInit::Direct(args)) | Some(super::ast::VarInit::Brace(args)) => {
                args.len() == 1 && matches!(args[0].kind, ExprKind::Nullptr)
            }
            None => false,
        };
        // Class-type variables are default-initialized by their constructor
        // (real or synthesized), so they never count as uninitialized.
        let default_initialized = matches!(&deduced, CppType::Class(_));
        let inserted = self.declare(
            &vd.name,
            VInfo {
                ty: deduced.clone(),
                is_const,
                span: vd.name_span.clone(),
                ever_read: false,
                init: init.is_some() || default_initialized,
                moved: false,
                maybe_unused: vd.is_maybe_unused,
                has_dtor,
                known_null,
                is_param: false,
            },
        );
        if !inserted {
            let first_span = self
                .lookup(&vd.name)
                .map(|v| v.span.clone())
                .unwrap_or(0..0);
            self.err_rel(
                "E-CPP-REDEF",
                &vd.name_span,
                format!("redefinition of local variable '{}'", vd.name),
                "rename the second variable or assign to the existing one",
                vec![RelatedSpan::new(
                    self.s.file.to_owned(),
                    first_span.start,
                    first_span.end,
                    "first defined here".to_owned(),
                )],
            );
        }
        // Track variables initialized from a generic lambda so call sites can
        // monomorphize the right lambda body.
        if let Some(CheckedVarInit::Expr(ie)) = &init {
            if let CheckedExprKind::MakeLambda { lambda_id, .. } = &ie.kind {
                if self.s.generic_lambdas.contains_key(lambda_id) {
                    self.generic_lambda_vars.insert(vd.name.clone(), *lambda_id);
                }
            }
        }
        CheckedStmt::VarDecl(CheckedVarDecl {
            name: vd.name.clone(),
            ty: deduced,
            is_const,
            init,
            dtor_mangled,
            span: vd.name_span.clone(),
        })
    }
}

// --- var_init ---
// ============================================================================
// Variable initializers
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn var_init_from_expr(
        &mut self,
        _ty: &CppType,
        e: CheckedExpr,
        _span: &Span,
    ) -> CheckedVarInit {
        match &e.kind {
            CheckedExprKind::Construct {
                class_name,
                ctor_mangled,
                args,
                is_aggregate: _,
            } => CheckedVarInit::CtorCall {
                class_name: class_name.clone(),
                ctor_mangled: ctor_mangled.clone(),
                args: args.clone(),
            },
            CheckedExprKind::InitList(elems) => CheckedVarInit::Aggregate(elems.clone()),
            _ => CheckedVarInit::Expr(e),
        }
    }

    pub(crate) fn brace_init(
        &mut self,
        ty: &CppType,
        elems: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedVarInit {
        // std::vector / initializer-list style
        if let CppType::Class(cn) = ty {
            let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
            if let Some(StlKind::Vector(elem)) = stl {
                let converted: Vec<CheckedExpr> = elems
                    .into_iter()
                    .map(|e| self.convert(e, &elem, span))
                    .collect();
                return CheckedVarInit::Expr(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::VecNew(elem.clone()),
                        args: converted,
                    },
                    ty: ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                });
            }
        }
        if let CppType::Array { elem, .. } = ty {
            let converted: Vec<CheckedExpr> = elems
                .into_iter()
                .map(|e| self.convert(e, elem, span))
                .collect();
            return CheckedVarInit::Aggregate(converted);
        }
        if let CppType::Class(cn) = ty {
            // Aggregate or std::array
            let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
            if let Some(StlKind::Array(elem, _)) = stl {
                let converted: Vec<CheckedExpr> = elems
                    .into_iter()
                    .map(|e| self.convert(e, &elem, span))
                    .collect();
                return CheckedVarInit::Aggregate(converted);
            }
            // Aggregate struct: match fields in order
            if let Some(ci) = self.s.classes.get(cn).cloned() {
                if !ci.fields.is_empty() && elems.len() == 1 {
                    // `fs{{1,2,3}}` single brace for array field
                    if matches!(ci.fields[0].ty, CppType::Array { .. }) {
                        if let CheckedExprKind::InitList(inner) = &elems[0].kind.clone() {
                            let conv: Vec<CheckedExpr> = inner
                                .iter()
                                .map(|e| {
                                    self.convert(e.clone(), &array_elem(&ci.fields[0].ty), span)
                                })
                                .collect();
                            return CheckedVarInit::Aggregate(vec![CheckedExpr {
                                kind: CheckedExprKind::InitList(conv),
                                ty: ci.fields[0].ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            }]);
                        }
                    }
                }
            }
            // C++ [dcl.init.aggr]: a class with no user-provided constructor
            // and no STL kind is an aggregate — brace elements initialize
            // members in declaration order. Route to the aggregate path
            // instead of resolve_ctor: the synthesized default ctor never
            // matches a non-empty brace list, which used to strand the
            // object cell (orphan stack operand -> E-IR-SHAPE).
            if let Some(ci) = self.s.classes.get(cn).cloned() {
                let has_user_ctor = ci.methods.iter().any(|m| m.is_ctor && !m.is_defaulted);
                if !has_user_ctor
                    && ci.stl_kind.is_none()
                    && !ci.fields.is_empty()
                    && elems.len() == ci.fields.len()
                {
                    let converted = elems
                        .into_iter()
                        .zip(ci.fields.iter())
                        .map(|(e, f)| self.convert(e, &f.ty, span))
                        .collect();
                    return CheckedVarInit::Aggregate(converted);
                }
            }
            let ce = self.construct_value(ty, elems, span);
            return self.var_init_from_expr(ty, ce, span);
        }
        // Scalar brace init
        let e = elems
            .into_iter()
            .next()
            .unwrap_or_else(|| self.zero_value(ty, span));
        CheckedVarInit::Expr(self.convert(e, ty, span))
    }
}
