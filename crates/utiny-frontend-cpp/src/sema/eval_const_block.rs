use super::*;

impl<'a> Sema<'a> {
    pub(super) fn eval_const_block(
        &mut self,
        stmts: &[Stmt],
        env: &mut BTreeMap<String, ConstVal>,
        steps: &mut usize,
    ) -> Option<ConstVal> {
        for s in stmts {
            if *steps == 0 {
                return None;
            }
            *steps -= 1;
            match s {
                Stmt::Return(Some(e), _) => {
                    return self.eval_const_inner(e, env, steps, &mut BTreeMap::new());
                }
                Stmt::VarDecl(vars, _) => {
                    for v in vars {
                        let iv = match &v.init {
                            Some(VarInit::Assign(e)) => {
                                self.eval_const_inner(e, env, steps, &mut BTreeMap::new())?
                            }
                            _ => ConstVal::Int(0),
                        };
                        env.insert(v.name.clone(), iv);
                    }
                }
                Stmt::If {
                    cond,
                    then_branch,
                    else_branch,
                    ..
                } => {
                    let c = self.eval_const_inner(cond, env, steps, &mut BTreeMap::new())?;
                    if c.as_bool() {
                        if let Some(r) = self.eval_const_stmt(then_branch, env, steps) {
                            return Some(r);
                        }
                    } else if let Some(eb) = else_branch {
                        if let Some(r) = self.eval_const_stmt(eb, env, steps) {
                            return Some(r);
                        }
                    }
                }
                Stmt::Block(inner, _) => {
                    if let Some(r) = self.eval_const_block(inner, env, steps) {
                        return Some(r);
                    }
                }
                _ => return None,
            }
        }
        None
    }

    fn eval_const_stmt(
        &mut self,
        stmt: &Stmt,
        env: &mut BTreeMap<String, ConstVal>,
        steps: &mut usize,
    ) -> Option<ConstVal> {
        match stmt {
            Stmt::Block(ss, _) => self.eval_const_block(ss, env, steps),
            other => self.eval_const_block(std::slice::from_ref(other), env, steps),
        }
    }

    pub fn approx_sizeof(&self, ty: &CppType) -> u64 {
        match ty {
            CppType::Void => 0,
            CppType::Bool | CppType::Char | CppType::SChar | CppType::UChar => 1,
            CppType::Short | CppType::UShort => 2,
            CppType::Int | CppType::UInt | CppType::Float | CppType::Enum(_) => 4,
            CppType::Long
            | CppType::ULong
            | CppType::LongLong
            | CppType::ULongLong
            | CppType::Double
            | CppType::NullptrT
            | CppType::Pointer { .. }
            | CppType::LValueRef { .. }
            | CppType::RValueRef { .. }
            | CppType::FuncPtr { .. }
            | CppType::Closure { .. } => 8,
            CppType::Array { elem, len } => self.approx_sizeof(elem).saturating_mul(*len),
            CppType::Class(c) => {
                if let Some(ci) = self.classes.get(c) {
                    if let Some(StlKind::Array(ref e, n)) = ci.stl_kind {
                        return self.approx_sizeof(e).saturating_mul(n);
                    }
                    let mut sum = if ci.has_own_vptr { 8 } else { 0 };
                    for b in &ci.bases {
                        sum += self.approx_sizeof(&CppType::Class(b.base_class.clone()));
                    }
                    for f in &ci.fields {
                        sum += self.approx_sizeof(&f.ty).max(1);
                    }
                    sum.max(1)
                } else {
                    8
                }
            }
            CppType::InitList(_) => 16,
            CppType::Error => 8,
        }
    }

    pub fn is_derived_from(&self, derived: &str, base: &str) -> bool {
        if derived == base {
            return true;
        }
        self.classes
            .get(derived)
            .is_some_and(|ci| ci.all_ancestors.contains(base))
    }

    /// Computes field-index path from `derived` class struct to `base` subobject.
    pub fn find_base_path(&self, derived: &str, base: &str) -> Option<Vec<usize>> {
        if derived == base {
            return Some(Vec::new());
        }
        let ci = self.classes.get(derived)?;
        for b in &ci.bases {
            if b.base_class == base {
                return Some(vec![b.field_idx]);
            }
            if let Some(mut sub) = self.find_base_path(&b.base_class, base) {
                let mut path = vec![b.field_idx];
                path.append(&mut sub);
                return Some(path);
            }
        }
        None
    }

    /// Looks up a field in `class_name` or any base class, returning `(owner_class, FieldInfo, base_path)`.
    pub fn find_field_in_class(
        &self,
        class_name: &str,
        field_name: &str,
    ) -> Option<(String, FieldInfo, Vec<usize>)> {
        let ci = self.classes.get(class_name)?;
        if let Some(fi) = ci.fields.iter().find(|f| f.name == field_name) {
            return Some((class_name.to_owned(), fi.clone(), Vec::new()));
        }
        for b in &ci.bases {
            if let Some((owner, fi, mut sub)) = self.find_field_in_class(&b.base_class, field_name)
            {
                let mut path = vec![b.field_idx];
                path.append(&mut sub);
                return Some((owner, fi, path));
            }
        }
        None
    }

    /// Collects all candidate methods with `method_name` in `class_name` and base classes.
    pub fn find_methods_in_class(&self, class_name: &str, method_name: &str) -> Vec<MethodInfo> {
        let mut out = Vec::new();
        let mut visited = BTreeSet::new();
        self.collect_methods_rec(class_name, method_name, &mut visited, &mut out);
        out
    }

    fn collect_methods_rec(
        &self,
        class_name: &str,
        method_name: &str,
        visited: &mut BTreeSet<String>,
        out: &mut Vec<MethodInfo>,
    ) {
        if !visited.insert(class_name.to_owned()) {
            return;
        }
        let Some(ci) = self.classes.get(class_name) else {
            return;
        };
        for m in &ci.methods {
            if m.name == method_name {
                out.push(m.clone());
            }
        }
        // Only walk bases if not hidden (or always include inherited virtuals/methods for lookup)
        if out.is_empty() {
            for b in &ci.bases {
                self.collect_methods_rec(&b.base_class, method_name, visited, out);
            }
        }
    }

    /// Inherited operator lookup: walks the base chain collecting methods
    /// with the given operator kind ([class.member.lookup] applies to
    /// operator functions like any other member).
    pub fn find_methods_by_op_kind(&self, class_name: &str, kind: OpKind) -> Vec<MethodInfo> {
        let mut out = Vec::new();
        let mut visited = BTreeSet::new();
        self.collect_ops_rec(class_name, kind, &mut visited, &mut out);
        out
    }

    fn collect_ops_rec(
        &self,
        class_name: &str,
        kind: OpKind,
        visited: &mut BTreeSet<String>,
        out: &mut Vec<MethodInfo>,
    ) {
        if !visited.insert(class_name.to_owned()) {
            return;
        }
        let Some(ci) = self.classes.get(class_name) else {
            return;
        };
        for m in &ci.methods {
            if m.op_kind == Some(kind) {
                out.push(m.clone());
            }
        }
        if out.is_empty() {
            for b in &ci.bases {
                self.collect_ops_rec(&b.base_class, kind, visited, out);
                self.collect_ops_rec(&b.base_class, kind, visited, out);
            }
        }
    }

    pub fn check_member_access(
        &mut self,
        owner_class: &str,
        access: Access,
        member_label: &str,
        use_span: Span,
        decl_span: Span,
    ) {
        match access {
            Access::Public => {}
            Access::Private => {
                if let Some(ref cur) = self.current_class {
                    if cur == owner_class {
                        return;
                    }
                    if self
                        .classes
                        .get(owner_class)
                        .is_some_and(|ci| ci.friends.contains(cur))
                    {
                        return;
                    }
                }
                self.emit_error_with_related(
                    "E-CPP-ACCESS-DENIED",
                    use_span,
                    format!("cannot access `private` member '{owner_class}::{member_label}'"),
                    "access via a public method or change member access specifier",
                    vec![RelatedSpan::new(
                        self.file.to_owned(),
                        decl_span.start,
                        decl_span.end,
                        format!("'{member_label}' declared `private` here"),
                    )],
                );
            }
            Access::Protected => {
                if let Some(ref cur) = self.current_class {
                    if self.is_derived_from(cur, owner_class) {
                        return;
                    }
                    if self
                        .classes
                        .get(owner_class)
                        .is_some_and(|ci| ci.friends.contains(cur))
                    {
                        return;
                    }
                }
                self.emit_error_with_related(
                    "E-CPP-ACCESS-DENIED",
                    use_span,
                    format!("cannot access `protected` member '{owner_class}::{member_label}'"),
                    "access protected members only from derived classes or friends",
                    vec![RelatedSpan::new(
                        self.file.to_owned(),
                        decl_span.start,
                        decl_span.end,
                        format!("'{member_label}' declared `protected` here"),
                    )],
                );
            }
        }
    }
}
