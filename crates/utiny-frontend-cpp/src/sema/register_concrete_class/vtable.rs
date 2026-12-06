use super::signature::MethodSig;
use super::*;
use crate::ast::FuncDecl;
use crate::sema::Sema;
use crate::types::{BaseSubobject, VTableSlot};
use utiny_core::diagnostic::RelatedSpan;

impl<'a> Sema<'a> {
    /// Matches one method against the primary and secondary base vtables,
    /// reports final/override violations, and appends a new virtual slot when
    /// the method introduces one.
    pub(super) fn resolve_method_vtable(
        &mut self,
        qname: &str,
        func: &FuncDecl,
        sig: &MethodSig,
        vtable: &mut Vec<VTableSlot>,
        bases: &mut [BaseSubobject],
    ) -> (bool, Option<usize>) {
        let is_dtor = sig.is_dtor;
        let mut vtable_slot: Option<usize> = None;
        let mut matched_base_virtual = false;
        let mut is_virtual = func.is_virtual || func.is_pure_virtual;

        // Check primary vtable
        for slot in vtable.iter_mut() {
            let matches = if is_dtor {
                slot.is_dtor
            } else {
                !slot.is_dtor
                    && slot.method_name == sig.mname
                    && slot.param_types == sig.param_types
                    && slot.is_const == func.is_const
            };
            if matches {
                matched_base_virtual = true;
                is_virtual = true;
                if slot.is_final {
                    self.emit_error_with_related(
                        "E-CPP-FINAL-OVERRIDE",
                        func.name_span.clone(),
                        format!(
                            "cannot override `final` virtual method '{}'",
                            slot.method_name
                        ),
                        "remove `final` from the base method or do not override it",
                        vec![RelatedSpan::new(
                            self.file.to_owned(),
                            slot.decl_span.start,
                            slot.decl_span.end,
                            "base `final` method declared here",
                        )],
                    );
                }
                if !func.is_pure_virtual {
                    slot.impl_mangled = Some(sig.mangled.clone());
                }
                if func.is_final {
                    slot.is_final = true;
                }
                vtable_slot = Some(slot.slot_idx);
                break;
            }
        }

        // Also update secondary base subobject vtables (for multiple interface inheritance!)
        for base in bases.iter_mut().skip(1) {
            for slot in &mut base.vtable_slots {
                let matches = if is_dtor {
                    slot.is_dtor
                } else {
                    !slot.is_dtor
                        && slot.method_name == sig.mname
                        && slot.param_types == sig.param_types
                        && slot.is_const == func.is_const
                };
                if matches {
                    matched_base_virtual = true;
                    is_virtual = true;
                    if slot.is_final {
                        self.emit_error_with_related(
                            "E-CPP-FINAL-OVERRIDE",
                            func.name_span.clone(),
                            format!(
                                "cannot override `final` virtual method '{}'",
                                slot.method_name
                            ),
                            "remove `final` from the base method or do not override it",
                            vec![RelatedSpan::new(
                                self.file.to_owned(),
                                slot.decl_span.start,
                                slot.decl_span.end,
                                "base `final` method declared here",
                            )],
                        );
                    }
                    if !func.is_pure_virtual {
                        slot.impl_mangled = Some(sig.mangled.clone());
                    }
                    if func.is_final {
                        slot.is_final = true;
                    }
                }
            }
        }

        // Check `override` mismatch!
        if func.is_override && !matched_base_virtual {
            let mut rels = Vec::new();
            for slot in vtable.iter() {
                if slot.method_name == sig.mname {
                    let bps: Vec<String> = slot.param_types.iter().map(CppType::display).collect();
                    rels.push(RelatedSpan::new(
                        self.file.to_owned(),
                        slot.decl_span.start,
                        slot.decl_span.end,
                        format!(
                            "base virtual candidate: {}::{}({}){}",
                            slot.defining_class,
                            slot.method_name,
                            bps.join(", "),
                            if slot.is_const { " const" } else { "" }
                        ),
                    ));
                }
            }
            self.emit_error_with_related(
                "E-CPP-OVERRIDE-MISMATCH",
                func.name_span.clone(),
                format!(
                    "method '{}' marked `override` does not override any base virtual method",
                    sig.mname
                ),
                "match the base virtual method's parameter types and const qualifier",
                rels,
            );
        }

        // New virtual slot if virtual and not already overriding a primary slot
        if is_virtual && vtable_slot.is_none() && !sig.is_ctor {
            let sidx = vtable.len();
            vtable.push(VTableSlot {
                slot_idx: sidx,
                method_name: sig.mname.clone(),
                is_dtor,
                param_types: sig.param_types.clone(),
                ret_type: sig.ret_type.clone(),
                is_const: func.is_const,
                defining_class: qname.to_owned(),
                impl_mangled: if func.is_pure_virtual {
                    None
                } else {
                    Some(sig.mangled.clone())
                },
                is_final: func.is_final,
                decl_span: func.name_span.clone(),
            });
            vtable_slot = Some(sidx);
        }
        (is_virtual, vtable_slot)
    }
}
