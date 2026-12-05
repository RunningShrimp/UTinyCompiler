use super::*;

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Value path resolution
    // ------------------------------------------------------------------

    pub fn lookup_value_path(&mut self, segs: &[String], span: &SourceSpan) -> ValueRes {
        if segs.is_empty() {
            return ValueRes::NotFound;
        }
        // Local variable first (single-segment only).
        if segs.len() == 1 {
            let name = &segs[0];
            if self.lookup_local(name).is_some() {
                return ValueRes::NotFound; // handled by caller via locals
            }
            // prelude value ctors and free fns
            match name.as_str() {
                "Some" => return ValueRes::OptionSome,
                "None" => return ValueRes::OptionNone,
                "Ok" => return ValueRes::ResultOk,
                "Err" => return ValueRes::ResultErr,
                "drop" => return ValueRes::Builtin(BuiltinMethod::MemDrop),
                _ => {}
            }
        }
        // Associated paths: `Type::Assoc` / `Enum::Variant`.
        if segs.len() >= 2 {
            if let Some(res) = self.resolve_assoc_value(segs, span) {
                return res;
            }
        }
        // Module paths to fns/consts.
        let name = segs.last().cloned().unwrap_or_default();
        // Local module walk.
        if let Some(res) = self.lookup_module_value(&name, segs, span) {
            return res;
        }
        ValueRes::NotFound
    }

    fn lookup_module_value(
        &mut self,
        name: &str,
        segs: &[String],
        span: &SourceSpan,
    ) -> Option<ValueRes> {
        // Canonicalize the module prefix, then append the item name.
        let mut canon: Vec<String> = if segs.len() > 1 {
            self.canonicalize(&segs[..segs.len() - 1])?
        } else {
            // plain name: walk current module chain.
            let mut cur = self.module.clone();
            loop {
                if let Some(v) = self.module_value_in(&cur, name, span) {
                    return Some(v);
                }
                // use bindings.
                if let Some(scope) = self.prog.modules.get(&cur) {
                    for u in &scope.uses {
                        if !u.is_glob && u.local_name == name {
                            self.out.used_imports.insert((cur.clone(), name.to_owned()));
                            return self.lookup_value_in_path(&u.target_path.clone(), span);
                        }
                    }
                    for u in &scope.uses {
                        if u.is_glob {
                            let mut t = u.target_path.clone();
                            t.push(name.to_owned());
                            if let Some(v) = self.lookup_value_in_path(&t, span) {
                                return Some(v);
                            }
                        }
                    }
                }
                if cur.len() <= 1 {
                    break;
                }
                cur.pop();
            }
            return None;
        };
        canon.push(name.to_owned());
        self.lookup_value_in_path(&canon, span)
    }

    fn module_value_in(
        &mut self,
        module: &ModPath,
        name: &str,
        span: &SourceSpan,
    ) -> Option<ValueRes> {
        let scope = self.prog.modules.get(module)?;
        if let Some(&fid) = scope.fns.get(name) {
            let fdef = &self.prog.fns[fid];
            let (def_mod, vis, def_span) =
                (fdef.module.clone(), fdef.vis.clone(), fdef.span.clone());
            self.check_item_vis(&def_mod, &vis, &def_span, name, span);
            return Some(ValueRes::Fn(fid, Vec::new()));
        }
        if let Some(&cid) = scope.consts.get(name) {
            return Some(ValueRes::Const(cid));
        }
        if let Some(&sid) = scope.structs.get(name) {
            let sdef = &self.prog.structs[sid];
            self.check_item_vis(&sdef.module, &sdef.vis, &sdef.span, name, span);
            if sdef.is_unit {
                return Some(ValueRes::UnitStruct(sid));
            }
            if sdef.is_tuple {
                return Some(ValueRes::StructCtor(sid));
            }
            return None;
        }
        if let Some(child) = scope.children.get(name) {
            return Some(ValueRes::Module(child.clone()));
        }
        None
    }

    fn lookup_value_in_path(&mut self, path: &[String], span: &SourceSpan) -> Option<ValueRes> {
        if path.is_empty() {
            return None;
        }
        // std / prelude free fns.
        if is_virtual_std_root(&path[0]) {
            return self.lookup_std_value(path, span);
        }
        let (mod_prefix, name) = (path[..path.len() - 1].to_vec(), path.last().cloned()?);
        if mod_prefix.is_empty() {
            return None;
        }
        self.module_value_in(&mod_prefix, &name, span)
    }

    fn lookup_std_value(&mut self, path: &[String], _span: &SourceSpan) -> Option<ValueRes> {
        let last = path.last()?.as_str();
        match last {
            "Some" => Some(ValueRes::OptionSome),
            "None" => Some(ValueRes::OptionNone),
            "Ok" => Some(ValueRes::ResultOk),
            "Err" => Some(ValueRes::ResultErr),
            "drop" => Some(ValueRes::Builtin(BuiltinMethod::MemDrop)),
            _ => None,
        }
    }

    pub(super) fn canonicalize(&self, segs: &[String]) -> Option<Vec<String>> {
        let first = segs.first()?.as_str();
        match first {
            "crate" => {
                let mut out = vec![self.module[0].clone()];
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            "self" => {
                let mut out = self.module.clone();
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            "super" => {
                let mut out = self.module.clone();
                out.pop();
                if out.is_empty() {
                    out.push(self.module[0].clone());
                }
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            _ => {
                if self
                    .prog
                    .modules
                    .contains_key(std::slice::from_ref(&first.to_owned()))
                    || is_virtual_std_root(first)
                {
                    Some(segs.to_vec())
                } else {
                    // Try local module path prefix from current module.
                    let mut cur = self.module.clone();
                    loop {
                        let mut trial = cur.clone();
                        trial.extend(segs.iter().cloned());
                        if self
                            .prog
                            .modules
                            .contains_key(&trial[..trial.len().min(segs.len() + 1)])
                            || self.module_value_exists(&trial)
                        {
                            return Some(trial);
                        }
                        if cur.len() <= 1 {
                            break;
                        }
                        cur.pop();
                    }
                    None
                }
            }
        }
    }

    fn module_value_exists(&self, path: &[String]) -> bool {
        if path.len() < 2 {
            return false;
        }
        let (m, n) = (&path[..path.len() - 1], path.last().unwrap());
        self.prog.modules.get(m).is_some_and(|s| {
            s.fns.contains_key(n)
                || s.consts.contains_key(n)
                || s.structs.contains_key(n)
                || s.enums.contains_key(n)
        })
    }

    fn resolve_assoc_value(&mut self, segs: &[String], span: &SourceSpan) -> Option<ValueRes> {
        // Enum variant: `Enum::Variant` (or `crate::m::Enum::Variant`).
        let (type_segs, last) = (&segs[..segs.len() - 1], segs.last().unwrap().as_str());
        // Option/Result prelude variants via `Option::Some` etc.
        match (type_segs.last().map(String::as_str), last) {
            (Some("Option"), "Some") => return Some(ValueRes::OptionSome),
            (Some("Option"), "None") => return Some(ValueRes::OptionNone),
            (Some("Result"), "Ok") => return Some(ValueRes::ResultOk),
            (Some("Result"), "Err") => return Some(ValueRes::ResultErr),
            _ => {}
        }
        let tres = self.lookup_type_path_pub(type_segs, span);
        match tres {
            TypeRes::Enum(eid) => {
                let edef = &self.prog.enums[eid];
                edef.variants.iter().enumerate().find_map(|(vi, v)| {
                    if v.name == last {
                        Some(ValueRes::VariantCtor(eid, vi))
                    } else {
                        None
                    }
                })
            }
            TypeRes::Struct(sid) => {
                // Associated fns on the struct (inherent impls).
                let base = Ty::Struct {
                    id: sid,
                    args: Vec::new(),
                };
                let r = self.lookup_inherent_assoc(base.clone(), last);
                if matches!(
                    r,
                    Some(ValueRes::Builtin(
                        BuiltinMethod::DefaultCtor | BuiltinMethod::MapNew
                    ))
                ) {
                    self.out.default_ctor_tys.insert(span_key(span), base);
                }
                r
            }
            TypeRes::Prim(name) => {
                let base = prim_ty_simple(name);
                let r = self.lookup_inherent_assoc(base.clone(), last);
                if matches!(
                    r,
                    Some(ValueRes::Builtin(
                        BuiltinMethod::DefaultCtor | BuiltinMethod::MapNew
                    ))
                ) {
                    self.out.default_ctor_tys.insert(span_key(span), base);
                }
                r
            }
            _ => None,
        }
    }
}
