use super::ClassRegistration;
use crate::ast::{ClassDecl, ClassMember, VarInit};
use crate::sema::Sema;
use crate::types::ClassInfo;

impl<'a> Sema<'a> {
    /// Publishes the completed class record.
    pub(super) fn insert_class(&mut self, qname: &str, cd: &ClassDecl, reg: ClassRegistration) {
        self.classes.insert(
            qname.to_owned(),
            ClassInfo {
                qualified_name: qname.to_owned(),
                is_final: cd.is_final,
                is_complete: true,
                stl_kind: None,
                bases: reg.bases,
                all_ancestors: reg.all_ancestors,
                fields: reg.fields,
                methods: reg.methods,
                friends: reg.friends,
                is_polymorphic: reg.is_polymorphic,
                has_own_vptr: reg.has_own_vptr,
                vtable: reg.vtable,
                needs_dtor: reg.needs_dtor,
                dtor_mangled: reg.dtor_mangled,
                abstract_methods: reg.abstract_methods,
                span: cd.span.clone(),
            },
        );
    }

    /// Evaluates default field initializers now that the class is registered.
    pub(super) fn apply_default_field_inits(&mut self, qname: &str, cd: &ClassDecl) {
        for m in &cd.members {
            if let ClassMember::Field { decl, .. } = m {
                if !decl.is_static {
                    if let Some(ref init) = decl.init {
                        let expr_opt = match init {
                            VarInit::Assign(e) => Some(e.clone()),
                            VarInit::Brace(es) | VarInit::Direct(es) if es.len() == 1 => {
                                Some(es[0].clone())
                            }
                            _ => None,
                        };
                        if let Some(expr) = expr_opt {
                            let ce = self.check_standalone_expr(&expr);
                            if let Some(ci) = self.classes.get_mut(qname) {
                                if let Some(fi) = ci.fields.iter_mut().find(|f| f.name == decl.name)
                                {
                                    fi.default_init = Some(ce);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
