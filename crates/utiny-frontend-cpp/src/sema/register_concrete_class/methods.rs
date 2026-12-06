use super::ClassRegistration;
use crate::ast::{ClassDecl, ClassMember, FuncBody, FuncDecl, FuncName};
use crate::sema::{FuncTemplateDef, PendingMethodBody, Sema, TemplateArgVal};
use crate::types::MethodInfo;
use std::collections::BTreeMap;

impl<'a> Sema<'a> {
    /// Registers every non-template member function: resolves its signature,
    /// updates the vtables, and queues its body for later lowering.
    pub(super) fn collect_class_methods(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
        reg: &mut ClassRegistration,
    ) {
        for m in &cd.members {
            let ClassMember::Method { func, access } = m else {
                continue;
            };
            if self.register_method_template(qname, func) {
                continue;
            }
            let sig = self.class_method_signature(cd, qname, func);
            if sig.is_ctor {
                reg.has_user_ctor = true;
            }
            if sig.is_dtor {
                reg.has_user_dtor = true;
            }
            let (is_virtual, vtable_slot) =
                self.resolve_method_vtable(qname, func, &sig, &mut reg.vtable, &mut reg.bases);
            if sig.is_dtor {
                reg.dtor_mangled = Some(sig.mangled.clone());
            }
            let midx = reg.methods.len();
            let has_body = matches!(func.body, FuncBody::Block(_) | FuncBody::Defaulted);
            reg.methods.push(MethodInfo {
                name: sig.mname,
                op_kind: sig.op_kind,
                is_ctor: sig.is_ctor,
                is_dtor: sig.is_dtor,
                is_static: func.is_static,
                is_const: func.is_const,
                is_virtual,
                is_pure_virtual: func.is_pure_virtual,
                is_final: func.is_final,
                is_deleted: matches!(func.body, FuncBody::Deleted),
                is_defaulted: matches!(func.body, FuncBody::Defaulted),
                is_explicit: func.is_explicit,
                is_inline: func.is_inline,
                access: *access,
                params: sig.param_types,
                min_args: sig.min_args,
                default_args: Vec::new(),
                ret_type: sig.ret_type,
                mangled: sig.mangled.clone(),
                display_sig: sig.display_sig,
                vtable_slot,
                owner_class: qname.to_owned(),
                span: func.span.clone(),
            });

            if has_body {
                self.pending_method_bodies.push(PendingMethodBody {
                    class_name: qname.to_owned(),
                    method_idx: midx,
                    decl: func.clone(),
                    namespace: self.current_ns.clone(),
                    tsubst: tsubst.clone(),
                });
            }
        }
    }

    /// Queues a member function template instead of registering a concrete
    /// method. Returns true when the member was a template.
    fn register_method_template(&mut self, qname: &str, func: &FuncDecl) -> bool {
        if func.template_params.is_empty() {
            return false;
        }
        let mname = match &func.name {
            FuncName::Ident(n) => format!("{qname}::{n}"),
            _ => format!("{qname}::__op"),
        };
        self.func_templates
            .entry(mname)
            .or_default()
            .push(FuncTemplateDef {
                namespace: self.current_ns.clone(),
                owner_class: Some(qname.to_owned()),
                decl: func.clone(),
            });
        true
    }
}
