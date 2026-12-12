use super::*;

mod bases;
mod enter;
mod fields;
mod finish;
mod methods;
mod signature;
mod synth;
mod vtable;

/// Accumulators for one concrete-class registration pass.
#[derive(Default)]
pub(super) struct ClassRegistration {
    pub(super) all_ancestors: BTreeSet<String>,
    pub(super) friends: BTreeSet<String>,
    pub(super) bases: Vec<BaseSubobject>,
    pub(super) is_polymorphic: bool,
    pub(super) has_own_vptr: bool,
    pub(super) vtable: Vec<VTableSlot>,
    pub(super) next_field_idx: usize,
    pub(super) fields: Vec<FieldInfo>,
    pub(super) methods: Vec<MethodInfo>,
    pub(super) abstract_methods: Vec<(String, Span)>,
    pub(super) has_user_ctor: bool,
    pub(super) has_user_dtor: bool,
    pub(super) dtor_mangled: Option<String>,
    pub(super) needs_dtor: bool,
}

impl<'a> Sema<'a> {
    /// Registers a concrete class definition: shell, bases, fields, methods,
    /// vtables, synthesized special members, then the completed record.
    pub fn register_concrete_class(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
    ) {
        let Some(all_ancestors) = self.begin_class_registration(qname, cd) else {
            return;
        };

        let prev_class = self.current_class.replace(qname.to_owned());
        let prev_tsubst = std::mem::replace(&mut self.current_tsubst, tsubst.clone());

        let mut reg = ClassRegistration {
            all_ancestors,
            ..ClassRegistration::default()
        };
        self.collect_nested_members(cd, &mut reg);
        self.collect_member_type_aliases(qname, cd);
        self.collect_class_bases(cd, &mut reg);
        self.collect_class_fields(qname, cd, &mut reg);
        self.collect_class_methods(qname, cd, tsubst, &mut reg);
        self.collect_abstract_methods(&mut reg);
        self.synthesize_dtor(qname, cd, tsubst, &mut reg);
        self.synthesize_ctor(qname, cd, tsubst, &mut reg);
        self.insert_class(qname, cd, reg);
        self.apply_default_field_inits(qname, cd);

        self.current_class = prev_class;
        self.current_tsubst = prev_tsubst;
    }

    /// Registers member type aliases (`using X = ...;` / `typedef ... X;`) declared in
    /// the class body so dependent spellings `C::char_type` resolve after substitution
    /// (C++ [class.mem]/[dcl.typedef]).
    fn collect_member_type_aliases(&mut self, qname: &str, cd: &ClassDecl) {
        for m in &cd.members {
            if let ClassMember::NestedItem { item, .. } = m {
                match item.as_ref() {
                    Item::UsingAlias {
                        name,
                        template_params,
                        target,
                        ..
                    } => {
                        // Member alias *templates* register into the alias-template
                        // table (keyed `Class::name`) so use sites like `W::fa<int>`
                        // instantiate through the same path as namespace-level
                        // alias templates; plain aliases resolve eagerly.
                        if !template_params.is_empty() {
                            self.alias_templates.insert(
                                format!("{qname}::{name}"),
                                AliasTemplateDef {
                                    namespace: self.current_ns.clone(),
                                    name: name.clone(),
                                    params: template_params.clone(),
                                    target: target.clone(),
                                },
                            );
                        } else {
                            let ty = self.resolve_type(target);
                            self.class_member_aliases
                                .insert(format!("{qname}::{name}"), ty);
                        }
                    }
                    Item::Typedef { name, target, .. } => {
                        let ty = self.resolve_type(target);
                        self.class_member_aliases
                            .insert(format!("{qname}::{name}"), ty);
                    }
                    _ => {}
                }
            }
        }
    }
}
