use super::*;

/// Canonical structural type spelling used by interface and ABI digests.
///
/// The spelling is profile-independent: the same shape produced by two
/// frontends (for example an aggregate declared in C and in minilang) must
/// digest identically at the ABI boundary. `visited` keeps every aggregate
/// already expanded for the rest of this spelling, so shared kernel type
/// graphs are rendered once instead of re-expanded per referencing field.
pub(crate) fn format_canonical_type(table: &TypeTable, ty: TypeId, out: &mut String, depth: usize) {
    let mut visited = BTreeSet::new();
    format_canonical_type_inner(table, ty, out, depth, &mut visited);
}

fn format_canonical_type_inner(
    table: &TypeTable,
    ty: TypeId,
    out: &mut String,
    depth: usize,
    visited: &mut BTreeSet<TypeId>,
) {
    if depth > 32 {
        out.push_str("...");
        return;
    }
    let Some(kind) = table.get(ty) else {
        out.push_str("?oob");
        return;
    };
    match kind {
        TypeKind::Unit => out.push_str("unit"),
        TypeKind::Bool => out.push_str("bool"),
        TypeKind::Int { width, signed } => {
            out.push(if *signed { 'i' } else { 'u' });
            out.push_str(&width.bits().to_string());
        }
        TypeKind::Float { width } => {
            out.push('f');
            out.push_str(&(width.bytes() * 8).to_string());
        }
        TypeKind::Complex { elem } => {
            out.push('c');
            out.push_str(&(elem.bytes() * 16).to_string());
        }
        TypeKind::String => out.push_str("str"),
        TypeKind::Pointer {
            target,
            qualifiers,
            allow_arithmetic,
        } => {
            out.push_str("ptr(");
            if qualifiers.is_const {
                out.push_str("const ");
            }
            if *allow_arithmetic {
                out.push_str("c ");
            }
            format_canonical_type_inner(table, *target, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::Slice { elem } => {
            out.push_str("[]");
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
        }
        TypeKind::Array { elem, len } => {
            out.push_str(&format!("[{len}]"));
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
        }
        TypeKind::Struct {
            nominal_id,
            fields,
            size,
            align,
            has_flex_array,
            flex_member,
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("struct({})", nominal_id.name));
                return;
            }
            out.push_str(&format!(
                "struct({}:{size}:{align}:{has_flex_array}",
                nominal_id.name
            ));
            if let Some(flex) = flex_member {
                out.push_str(&format!(
                    ":flex({}@{}:{}:",
                    flex.name, flex.byte_offset, flex.align
                ));
                format_canonical_type_inner(table, flex.elem, out, depth + 1, visited);
                out.push(')');
            }
            out.push('{');
            for f in fields {
                out.push_str(&format!("{}:{}@", f.name, f.byte_offset));
                format_canonical_type_inner(table, f.ty, out, depth + 1, visited);
                out.push(';');
            }
            out.push_str("})");
        }
        TypeKind::Union {
            nominal_id,
            fields,
            size,
            align,
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("union({})", nominal_id.name));
                return;
            }
            out.push_str(&format!("union({}:{size}:{align}{{", nominal_id.name));
            for f in fields {
                out.push_str(&f.name);
                out.push(':');
                format_canonical_type_inner(table, f.ty, out, depth + 1, visited);
                out.push(';');
            }
            out.push_str("})");
        }
        TypeKind::Enum {
            nominal_id,
            underlying,
            ..
        } => {
            out.push_str(&format!("enum({}:", nominal_id.name));
            format_canonical_type_inner(table, *underlying, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::Func {
            params,
            results,
            is_closure,
        } => {
            out.push_str(if *is_closure { "closure(" } else { "fn(" });
            for p in params {
                format_canonical_type_inner(table, *p, out, depth + 1, visited);
                out.push(',');
            }
            out.push_str(")->(");
            for r in results {
                format_canonical_type_inner(table, *r, out, depth + 1, visited);
                out.push(',');
            }
            out.push(')');
        }
        TypeKind::Map { key, value } => {
            out.push_str("map[");
            format_canonical_type_inner(table, *key, out, depth + 1, visited);
            out.push(']');
            format_canonical_type_inner(table, *value, out, depth + 1, visited);
        }
        TypeKind::Interface {
            nominal_id,
            methods,
        } => {
            out.push_str(&format!(
                "iface({:?}{{",
                nominal_id.as_ref().map(|n| n.name.as_str())
            ));
            for m in methods {
                out.push_str(&m.name);
                out.push('(');
                for p in &m.params {
                    format_canonical_type_inner(table, *p, out, depth + 1, visited);
                    out.push(',');
                }
                out.push_str(")->(");
                for r in &m.results {
                    format_canonical_type_inner(table, *r, out, depth + 1, visited);
                    out.push(',');
                }
                out.push_str(");");
            }
            out.push_str("})");
        }
        TypeKind::Chan { elem, dir } => {
            out.push_str(&format!("chan({dir:?},"));
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::Named {
            nominal_id,
            underlying,
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("named({})", nominal_id.name));
                return;
            }
            out.push_str(&format!("named({}:", nominal_id.name));
            format_canonical_type_inner(table, *underlying, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::TaggedEnum {
            nominal_id,
            variants,
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("tagged_enum({})", nominal_id.name));
                return;
            }
            out.push_str(&format!("tagged_enum({}{{", nominal_id.name));
            for v in variants {
                out.push_str(&format!("{}#{}", v.name, v.tag));
                out.push('(');
                for p in &v.payload {
                    format_canonical_type_inner(table, *p, out, depth + 1, visited);
                    out.push(',');
                }
                out.push_str(");");
            }
            out.push_str("})");
        }
        TypeKind::DynValue => out.push_str("dyn"),
        TypeKind::Rc { elem } => {
            out.push_str("rc(");
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
            out.push(')');
        }
        TypeKind::RefCell { elem } => {
            out.push_str("refcell(");
            format_canonical_type_inner(table, *elem, out, depth + 1, visited);
            out.push(')');
        }
    }
}
