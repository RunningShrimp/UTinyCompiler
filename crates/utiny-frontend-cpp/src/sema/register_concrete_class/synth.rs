use super::ClassRegistration;
use super::*;
use crate::ast::{Access, ClassDecl, FuncBody, FuncDecl, FuncName};
use crate::sema::{PendingMethodBody, Sema, TemplateArgVal};
use crate::types::{CppType, MethodInfo};
use std::collections::BTreeMap;

impl<'a> Sema<'a> {
    /// Marks every vtable slot that still has no implementation as abstract.
    pub(super) fn collect_abstract_methods(&mut self, reg: &mut ClassRegistration) {
        let mut abstract_methods = Vec::new();
        for slot in &reg.vtable {
            if slot.impl_mangled.is_none() {
                abstract_methods.push((
                    format!("{}::{}", slot.defining_class, slot.method_name),
                    slot.decl_span.clone(),
                ));
            }
        }
        for base in reg.bases.iter().skip(1) {
            for slot in &base.vtable_slots {
                if slot.impl_mangled.is_none() {
                    abstract_methods.push((
                        format!("{}::{}", slot.defining_class, slot.method_name),
                        slot.decl_span.clone(),
                    ));
                }
            }
        }
        reg.abstract_methods = abstract_methods;
    }

    /// Synthesizes an implicit destructor when one is needed and none was
    /// declared, updating the vtable slot and queueing the defaulted body.
    pub(super) fn synthesize_dtor(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
        reg: &mut ClassRegistration,
    ) {
        let any_base_dtor = reg.bases.iter().any(|b| {
            self.classes
                .get(&b.base_class)
                .is_some_and(|bi| bi.needs_dtor)
        });
        let any_field_dtor = reg.fields.iter().any(|f| self.type_needs_dtor(&f.ty));
        let needs_dtor = reg.has_user_dtor || any_base_dtor || any_field_dtor;
        reg.needs_dtor = needs_dtor;
        if needs_dtor && reg.dtor_mangled.is_none() {
            let synth_mangled = mangle_function(
                &format!("{qname}::__dtor"),
                &[],
                false,
                false,
                false,
                self.file,
            );
            reg.dtor_mangled = Some(synth_mangled.clone());
            // Update virtual dtor slot in vtable if base had virtual dtor!
            let mut vslot = None;
            for slot in &mut reg.vtable {
                if slot.is_dtor {
                    slot.impl_mangled = Some(synth_mangled.clone());
                    vslot = Some(slot.slot_idx);
                }
            }
            let midx = reg.methods.len();
            reg.methods.push(MethodInfo {
                name: "__dtor".to_owned(),
                op_kind: None,
                is_ctor: false,
                is_dtor: true,
                is_static: false,
                is_const: false,
                is_virtual: vslot.is_some(),
                is_pure_virtual: false,
                is_final: false,
                is_deleted: false,
                is_defaulted: true,
                is_explicit: false,
                is_inline: true,
                access: Access::Public,
                params: Vec::new(),
                min_args: 0,
                default_args: Vec::new(),
                ret_type: CppType::Void,
                mangled: synth_mangled,
                display_sig: format!("~{}()", cd.name),
                vtable_slot: vslot,
                owner_class: qname.to_owned(),
                span: cd.span.clone(),
            });
            self.pending_method_bodies.push(PendingMethodBody {
                class_name: qname.to_owned(),
                method_idx: midx,
                decl: FuncDecl {
                    template_params: Vec::new(),
                    qualifier_path: Vec::new(),
                    name: FuncName::Destructor(cd.name.clone()),
                    return_type: None,
                    params: Vec::new(),
                    is_const: false,
                    is_virtual: vslot.is_some(),
                    is_override: false,
                    is_final: false,
                    is_pure_virtual: false,
                    is_static: false,
                    is_inline: true,
                    is_constexpr: false,
                    is_explicit: false,
                    is_noexcept: true,
                    is_extern_c: false,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Defaulted,
                    name_span: cd.name_span.clone(),
                    span: cd.span.clone(),
                },
                namespace: self.current_ns.clone(),
                tsubst: tsubst.clone(),
            });
        }
    }

    /// Synthesizes a default constructor when the class declares none.
    pub(super) fn synthesize_ctor(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
        reg: &mut ClassRegistration,
    ) {
        if !reg.has_user_ctor {
            let synth_ctor_mangled = mangle_function(
                &format!("{qname}::__ctor"),
                &[],
                false,
                false,
                false,
                self.file,
            );
            let midx = reg.methods.len();
            reg.methods.push(MethodInfo {
                name: "__ctor".to_owned(),
                op_kind: None,
                is_ctor: true,
                is_dtor: false,
                is_static: false,
                is_const: false,
                is_virtual: false,
                is_pure_virtual: false,
                is_final: false,
                is_deleted: false,
                is_defaulted: true,
                is_explicit: false,
                is_inline: true,
                access: Access::Public,
                params: Vec::new(),
                min_args: 0,
                default_args: Vec::new(),
                ret_type: CppType::Void,
                mangled: synth_ctor_mangled,
                display_sig: format!("{}()", cd.name),
                vtable_slot: None,
                owner_class: qname.to_owned(),
                span: cd.span.clone(),
            });
            self.pending_method_bodies.push(PendingMethodBody {
                class_name: qname.to_owned(),
                method_idx: midx,
                decl: FuncDecl {
                    template_params: Vec::new(),
                    qualifier_path: Vec::new(),
                    name: FuncName::Constructor(cd.name.clone()),
                    return_type: None,
                    params: Vec::new(),
                    is_const: false,
                    is_virtual: false,
                    is_override: false,
                    is_final: false,
                    is_pure_virtual: false,
                    is_static: false,
                    is_inline: true,
                    is_constexpr: false,
                    is_explicit: false,
                    is_noexcept: false,
                    is_extern_c: false,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Defaulted,
                    name_span: cd.name_span.clone(),
                    span: cd.span.clone(),
                },
                namespace: self.current_ns.clone(),
                tsubst: tsubst.clone(),
            });
        }
    }
}
