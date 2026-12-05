use super::*;

pub fn attach_macro_origin(diag: &mut Diagnostic, origin: &Option<Arc<MacroOrigin>>) {
    if let Some(orig) = origin {
        if !diag
            .related
            .iter()
            .any(|r| r.kind.as_deref() == Some("macro_expansion"))
        {
            diag.related.push(
                RelatedSpan::new(
                    orig.def_span.file.clone(),
                    orig.def_span.start,
                    orig.def_span.end,
                    format!("in expansion of macro `{}`", orig.macro_name),
                )
                .with_kind("macro_expansion"),
            );
        }
    }
}

pub fn is_visible_from(def_mod: &[String], vis: &Visibility, access_mod: &[String]) -> bool {
    match vis {
        Visibility::Pub => true,
        Visibility::PubCrate => def_mod.first() == access_mod.first(),
        Visibility::PubSuper => {
            let parent = if def_mod.len() > 1 {
                &def_mod[..def_mod.len() - 1]
            } else {
                def_mod
            };
            access_mod.starts_with(parent)
        }
        Visibility::Private | Visibility::PubSelf => access_mod.starts_with(def_mod),
        Visibility::PubIn(scope) => access_mod.starts_with(scope.as_slice()),
    }
}
