use super::ClassRegistration;
use crate::ast::{ClassDecl, ClassMember, VarInit};
use crate::sema::Sema;
use crate::types::FieldInfo;
use std::collections::BTreeSet;

impl<'a> Sema<'a> {
    /// Collects instance fields and static constexpr constants.
    pub(super) fn collect_class_fields(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        reg: &mut ClassRegistration,
    ) {
        let mut seen_fields = BTreeSet::new();
        for m in &cd.members {
            if let ClassMember::Field { decl, access } = m {
                if !seen_fields.insert(decl.name.clone()) {
                    self.emit_error(
                        "E-CPP-REDEF",
                        decl.name_span.clone(),
                        format!("duplicate member '{}' in class '{qname}'", decl.name),
                        "rename one of the duplicate class members",
                    );
                    continue;
                }
                let fty = self.resolve_type(&decl.ty);
                if decl.is_static {
                    let cv = match &decl.init {
                        Some(VarInit::Assign(e)) => self.eval_const_expr(e),
                        Some(VarInit::Brace(es)) | Some(VarInit::Direct(es)) if es.len() == 1 => {
                            self.eval_const_expr(&es[0])
                        }
                        _ => None,
                    };
                    if let Some(v) = cv {
                        self.static_class_consts
                            .insert((qname.to_owned(), decl.name.clone()), v);
                    } else if decl.is_constexpr {
                        self.emit_error(
                            "E-CPP-CONSTEXPR",
                            decl.span.clone(),
                            format!(
                                "static constexpr member '{}::{}' is not a constant expression",
                                qname, decl.name
                            ),
                            "initialize with a compile-time constant expression",
                        );
                    }
                    continue;
                }
                let has_default = decl.init.is_some();
                let fidx = reg.next_field_idx;
                reg.next_field_idx += 1;
                reg.fields.push(FieldInfo {
                    name: decl.name.clone(),
                    ty: fty,
                    is_const: decl.ty.is_const || decl.is_constexpr,
                    is_static: false,
                    is_mutable: decl.is_mutable,
                    access: *access,
                    has_default_init: has_default,
                    default_init: None,
                    field_idx: fidx,
                    span: decl.span.clone(),
                });
            }
        }
    }
}
