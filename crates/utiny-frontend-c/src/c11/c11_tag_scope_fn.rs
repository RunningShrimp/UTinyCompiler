use super::*;

fn lookup_visible(
    scopes: &[BTreeMap<String, usize>],
    global: &BTreeMap<String, usize>,
    name: &str,
) -> Option<usize> {
    scopes
        .iter()
        .rev()
        .find_map(|scope| scope.get(name).copied())
        .or_else(|| global.get(name).copied())
}

fn lookup_in_current_scope(
    scopes: &[BTreeMap<String, usize>],
    global: &BTreeMap<String, usize>,
    name: &str,
) -> Option<usize> {
    match scopes.last() {
        Some(scope) => scope.get(name).copied(),
        None => global.get(name).copied(),
    }
}

fn define_tag(
    scopes: &mut [BTreeMap<String, usize>],
    global: &mut BTreeMap<String, usize>,
    name: String,
    id: usize,
) {
    if let Some(scope) = scopes.last_mut() {
        scope.insert(name, id);
    } else {
        global.insert(name, id);
    }
}

/// C11 6.2.1/6.7.2.3 block-scope tags: each active block owns one layer.
/// File-scope parsing runs with an empty stack, so its definitions keep
/// writing the global `struct_by_name` table directly.
impl C11TypeEnv {
    pub(crate) fn push_local_tag_scope(&mut self) {
        self.local_struct_tag_scopes.push(BTreeMap::new());
    }

    pub(crate) fn pop_local_tag_scope(&mut self) {
        self.local_struct_tag_scopes.pop();
    }

    pub(crate) fn lookup_struct_tag(&self, name: &str) -> Option<usize> {
        lookup_visible(&self.local_struct_tag_scopes, &self.struct_by_name, name)
    }

    pub(crate) fn lookup_struct_tag_in_current_scope(&self, name: &str) -> Option<usize> {
        lookup_in_current_scope(&self.local_struct_tag_scopes, &self.struct_by_name, name)
    }

    pub(crate) fn define_struct_tag(&mut self, name: String, id: usize) {
        define_tag(
            &mut self.local_struct_tag_scopes,
            &mut self.struct_by_name,
            name,
            id,
        );
    }
}
