use super::ClassRegistration;
use super::*;
use crate::ast::ClassDecl;
use crate::sema::Sema;
use crate::types::ClassInfo;
use std::collections::BTreeSet;
use utiny_core::diagnostic::RelatedSpan;

impl<'a> Sema<'a> {
    /// Handles the forward-declaration shortcut, the complete-redefinition
    /// diagnostic and the early incomplete shell insert. Returns the ancestor
    /// set when the class still has to be registered, or None when this pass is
    /// already complete.
    pub(super) fn begin_class_registration(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
    ) -> Option<BTreeSet<String>> {
        let mut all_ancestors = BTreeSet::new();
        all_ancestors.insert(qname.to_owned());
        if cd.is_forward_decl {
            if !self.classes.contains_key(qname) {
                self.classes.insert(
                    qname.to_owned(),
                    incomplete_class_info(qname, cd, &all_ancestors),
                );
            }
            return None;
        }
        if let Some(existing) = self.classes.get(qname) {
            if existing.is_complete {
                self.emit_error_with_related(
                    "E-CPP-REDEF",
                    cd.name_span.clone(),
                    format!("redefinition of class '{qname}'"),
                    "remove the duplicate class definition",
                    vec![RelatedSpan::new(
                        self.file.to_owned(),
                        existing.span.start,
                        existing.span.end,
                        format!("previous definition of '{qname}' here"),
                    )],
                );
                return None;
            }
        }
        // Insert the shell early so self-referential pointers such as
        // Node* next; can resolve while the class is still incomplete.
        self.classes.insert(
            qname.to_owned(),
            incomplete_class_info(qname, cd, &all_ancestors),
        );
        Some(all_ancestors)
    }

    /// Collects friend declarations and registers nested items before fields
    /// and methods, so both can reference them.
    pub(super) fn collect_nested_members(&mut self, cd: &ClassDecl, reg: &mut ClassRegistration) {
        for m in &cd.members {
            match m {
                ClassMember::Friend { class_name, .. } => {
                    reg.friends.insert(class_name.clone());
                    reg.friends.insert(self.qualify(class_name));
                }
                // Friend function: register as a free function of the ENCLOSING
                // namespace (no class-name push), giving it namespace-level
                // visibility for unqualified calls ([namespace.memdef]p3).
                ClassMember::FriendFunction { func, .. } => {
                    // The friend function may access this class's private
                    // members: grant it in the access-control friend set…
                    match &func.name {
                        crate::ast::FuncName::Ident(simple) => {
                            reg.friends.insert(simple.clone());
                            reg.friends.insert(self.qualify(simple));
                        }
                        // Operator friends register under the same decorated
                        // key register_free_function derives for them.
                        crate::ast::FuncName::Operator(op) => {
                            let key = format!("operator{op:?}");
                            reg.friends.insert(key.clone());
                            reg.friends.insert(self.qualify(&key));
                        }
                        _ => {}
                    }
                    // …and check its body with the class context active, so
                    // `cur == owner_class` grants private access ([class.friend]p5
                    // approximation: friends are checked as if inside the class).
                    let item = crate::ast::Item::Function(func.clone());
                    let prev_class = self.current_class.take();
                    self.current_class = Some(cd.name.clone());
                    self.collect_item(&item);
                    self.current_class = prev_class;
                }
                ClassMember::NestedItem { item, .. } => {
                    self.current_ns.push(cd.name.clone());
                    self.collect_item(item);
                    self.current_ns.pop();
                }
                _ => {}
            }
        }
    }
}

/// Builds the incomplete ClassInfo shell shared by forward declarations and
/// the early insert of a concrete class.
fn incomplete_class_info(
    qname: &str,
    cd: &ClassDecl,
    all_ancestors: &BTreeSet<String>,
) -> ClassInfo {
    ClassInfo {
        qualified_name: qname.to_owned(),
        is_final: cd.is_final,
        is_complete: false,
        stl_kind: None,
        bases: Vec::new(),
        all_ancestors: all_ancestors.clone(),
        fields: Vec::new(),
        methods: Vec::new(),
        friends: BTreeSet::new(),
        is_polymorphic: false,
        has_own_vptr: false,
        vtable: Vec::new(),
        needs_dtor: false,
        dtor_mangled: None,
        abstract_methods: Vec::new(),
        span: cd.span.clone(),
    }
}
