use super::*;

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
    pub(super) has_default: bool,
    pub(super) is_enum: bool,
    pub(super) enum_variants: BTreeSet<i64>,
    pub(super) seen: BTreeSet<i64>,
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
                sema.inst_stack.push(super::super::sema::InstFrame {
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
                sema.inst_stack.push(super::super::sema::InstFrame {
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
