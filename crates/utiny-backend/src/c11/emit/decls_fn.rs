//! Shared text-shape helpers of the C11 emitter (N-01c refactor,
//! 2026-12-18, moved out of `emit.rs`): struct typedefs, external prototypes
//! and the internal forward declarations.

use super::*;

pub(super) fn write_struct_typedefs(w: &mut Writer, info: &ModuleInfo, functions: &[LirFunction]) {
    for (idx, f) in functions.iter().enumerate() {
        if Some(idx) == info.main_index || f.results.len() < 2 {
            continue;
        }
        if let Some(text) = return_type(idx, &f.results).typedef_text() {
            w.raw(&text);
        }
    }
}

pub(super) fn write_extern_prototypes(w: &mut Writer, info: &ModuleInfo, freestanding: bool) {
    if info.extern_protos.is_empty() {
        return;
    }
    w.raw("");
    w.raw(if freestanding {
        "/* External callees. */"
    } else {
        "/* External callees the included headers do not declare. */"
    });
    for p in &info.extern_protos {
        let params = if p.params.is_empty() {
            if p.is_variadic {
                "...".to_owned()
            } else {
                "void".to_owned()
            }
        } else {
            let list = p
                .params
                .iter()
                .map(|t| types::c_type(*t))
                .collect::<Vec<_>>()
                .join(", ");
            if p.is_variadic {
                format!("{list}, ...")
            } else {
                list
            }
        };
        let ret = types::c_type(p.ret);
        w.raw(&format!("{ret} {}({params});", p.name));
    }
}

pub(super) fn write_forward_decls(
    w: &mut Writer,
    functions: &[LirFunction],
    names: &[String],
    exported_of: &impl Fn(&LirFunction) -> bool,
    absorbed_inits: &std::collections::BTreeSet<String>,
) {
    w.raw("");
    w.raw("/* Internal functions, positionally named to avoid any source-name collision. */");
    for (idx, f) in functions.iter().enumerate() {
        if absorbed_inits.contains(&f.name) {
            continue;
        }
        let name = &names[idx];
        let decl = if exported_of(f) {
            return_type(idx, &f.results).decl_text_visible(name)
        } else {
            return_type(idx, &f.results).decl_text(name)
        };
        let params = params_decl(f);
        w.raw(&format!("{decl}({params});"));
    }
}

/// The parameter list of a declaration: `T v0, T v1, ...` or `void`.
pub(super) fn params_decl(f: &LirFunction) -> String {
    let tail = if types::is_variadic_fn(f) {
        ", ..."
    } else {
        ""
    };
    if f.params.is_empty() {
        return if tail.is_empty() {
            "void".to_owned()
        } else {
            "...".to_owned()
        };
    }
    f.params
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{} v{i}", types::c_type(*t)))
        .collect::<Vec<_>>()
        .join(", ")
        + tail
}
