use super::ClassRegistration;
use super::*;
use crate::ast::ClassDecl;
use crate::sema::Sema;
use crate::types::{BaseSubobject, CppType};
use utiny_core::diagnostic::RelatedSpan;

impl<'a> Sema<'a> {
    /// Resolves base classes, inherits their vtables and ancestor sets, and
    /// reserves field slots for base subobjects (including the own vptr slot).
    pub(super) fn collect_class_bases(&mut self, cd: &ClassDecl, reg: &mut ClassRegistration) {
        for bspec in &cd.bases {
            if bspec.is_virtual {
                self.emit_unsupported(
                    bspec.span.clone(),
                    "virtual_base_inheritance",
                    "virtual base inheritance (diamond virtual base layout) is outside deterministic VM scope",
                );
                continue;
            }
            let bty = self.resolve_type(&bspec.ty);
            let CppType::Class(bname) = bty else {
                self.emit_error(
                    "E-CPP-BIND",
                    bspec.span.clone(),
                    format!("base specifier '{}' does not name a class", bty.display()),
                    "inherit only from a defined class or struct",
                );
                continue;
            };
            // Implicit base-class template instantiation ([temp.inst]):
            // inheriting `detail::buffer<T>` must register
            // `detail::buffer<char>` so derived-class member lookup walks
            // into the instantiated base.
            if !self.classes.contains_key(&bname) {
                if let crate::ast::TypeExprKind::Named(ref tqn) = bspec.ty.kind {
                    if let Some(seg) = tqn.segments.last() {
                        if !seg.template_args.is_empty() {
                            let mut parts = tqn.segments[..tqn.segments.len() - 1]
                                .iter()
                                .map(|x| x.name.clone())
                                .collect::<Vec<_>>();
                            parts.push(seg.name.clone());
                            let base_path = parts.join("::");
                            let mut rargs = Vec::with_capacity(seg.template_args.len());
                            for a in &seg.template_args {
                                match a {
                                    crate::ast::TemplateArg::Type(t) => {
                                        rargs.push(self.resolve_template_arg(t));
                                    }
                                    crate::ast::TemplateArg::Expr(e) => {
                                        let v = self
                                            .eval_const_expr(e)
                                            .and_then(|c| c.as_i64())
                                            .unwrap_or(0);
                                        rargs.push(TemplateArgVal::Int(v));
                                    }
                                }
                            }
                            let _ = self.instantiate_class_or_alias_template(
                                &base_path,
                                &rargs,
                                &bspec.span,
                            );
                        }
                    }
                }
            }
            if let Some(binfo) = self.classes.get(&bname).cloned() {
                if binfo.is_final {
                    self.emit_error_with_related(
                        "E-CPP-FINAL-OVERRIDE",
                        bspec.span.clone(),
                        format!("cannot inherit from `final` class '{bname}'"),
                        "remove `final` from the base class or avoid inheriting from it",
                        vec![RelatedSpan::new(
                            self.file.to_owned(),
                            binfo.span.start,
                            binfo.span.end,
                            format!("'{bname}' declared `final` here"),
                        )],
                    );
                }
                for anc in &binfo.all_ancestors {
                    reg.all_ancestors.insert(anc.clone());
                }
                if binfo.is_polymorphic {
                    reg.is_polymorphic = true;
                }
                let b_vslots = binfo.vtable.clone();
                if reg.bases.is_empty() && binfo.is_polymorphic {
                    reg.vtable = b_vslots.clone();
                }
                reg.bases.push(BaseSubobject {
                    base_class: bname,
                    access: bspec.access,
                    field_idx: reg.next_field_idx,
                    byte_offset: 0,
                    vtable_slots: b_vslots,
                });
                reg.next_field_idx += 1;
            } else {
                self.emit_error(
                    "E-CPP-BIND",
                    bspec.span.clone(),
                    format!("base class '{bname}' is not defined"),
                    "define the base class before inheriting from it",
                );
            }
        }

        // Check if this class declares any virtual methods of its own
        let has_declared_virtual = cd.members.iter().any(|m| {
            matches!(
                m,
                ClassMember::Method { func, .. } if func.is_virtual || func.is_pure_virtual
            )
        });
        if has_declared_virtual {
            reg.is_polymorphic = true;
        }
        let primary_base_has_vptr = reg
            .bases
            .first()
            .and_then(|b| self.classes.get(&b.base_class))
            .is_some_and(|bi| bi.is_polymorphic);
        let has_own_vptr = reg.is_polymorphic && !primary_base_has_vptr;
        if has_own_vptr {
            // Reserve field 0 for `__vptr` and shift base subobject indices by +1!
            for b in &mut reg.bases {
                b.field_idx += 1;
            }
            reg.next_field_idx += 1;
        }
        reg.has_own_vptr = has_own_vptr;
    }
}
