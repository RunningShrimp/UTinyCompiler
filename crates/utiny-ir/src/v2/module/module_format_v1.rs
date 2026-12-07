use super::*;

pub const MODULE_FORMAT_V1: &str = "utiny.mod.v1";

pub const LIBRARY_FORMAT_V1: &str = "utiny.lib.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportFunc {
    pub symbol: String,
    pub local_fn_idx: usize,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
    pub is_public: bool,
    /// ABI-SYM-02: a compiler helper exported inside utiny but not part of the
    /// C ABI surface. Hidden exports are exempt from the reserved-prefix rule
    /// and are skipped by the header, manifest and wrapper emitters.
    #[serde(default)]
    pub is_hidden: bool,
    /// Source location of the declaration that produced this export, when the
    /// frontend knows it. ABI-SYM-06 collision diagnostics report it for both
    /// sides; compiler-generated exports (stdlib helpers, thunks) carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportFunc {
    pub symbol: String,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
    pub source: SourceSpan,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleIrV2 {
    pub module_id: String,
    pub language_profile: String,
    pub target: String,
    pub snapshot_id: String,
    pub data_model_version: String,
    pub type_rules_version: String,
    pub numeric_semantics_version: String,
    pub interface_digest: String,
    pub local_type_table: TypeTable,
    pub exports: Vec<ExportFunc>,
    pub imports: Vec<ImportFunc>,
    pub functions: Vec<FunctionIrV2>,
    #[serde(default)]
    pub init_functions: Vec<usize>,
    #[serde(default)]
    pub itables: Vec<ITableDef>,
}

impl ModuleIrV2 {
    /// Computes the canonical `InterfaceDigest` purely from public exported symbols and their
    /// structural type shapes — independent of private helper functions and function bodies!
    pub fn compute_interface_digest(&self) -> String {
        let mut pub_exports: Vec<&ExportFunc> =
            self.exports.iter().filter(|e| e.is_public).collect();
        pub_exports.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        let mut repr = String::new();
        repr.push_str(&self.language_profile);
        repr.push('|');
        repr.push_str(&self.data_model_version);
        repr.push('|');
        for exp in pub_exports {
            repr.push_str(&exp.symbol);
            repr.push('(');
            for (i, &p) in exp.params.iter().enumerate() {
                if i > 0 {
                    repr.push(',');
                }
                format_canonical_type(&self.local_type_table, p, &mut repr, 0);
            }
            repr.push_str(")->(");
            for (i, &r) in exp.results.iter().enumerate() {
                if i > 0 {
                    repr.push(',');
                }
                format_canonical_type(&self.local_type_table, r, &mut repr, 0);
            }
            repr.push_str(");");
        }
        digest_bytes(repr.as_bytes())
    }
}

pub(crate) fn format_canonical_type(table: &TypeTable, ty: TypeId, out: &mut String, depth: usize) {
    let mut visited = BTreeSet::new();
    format_canonical_type_inner(table, ty, out, depth, &mut visited);
}

pub(super) fn format_canonical_type_inner(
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
        } => {
            if !visited.insert(ty) {
                out.push_str(&format!("struct({})", nominal_id.name));
                return;
            }
            out.push_str(&format!(
                "struct({}:{size}:{align}:{has_flex_array}{{",
                nominal_id.name
            ));
            for f in fields {
                out.push_str(&format!("{}:{}@", f.name, f.byte_offset));
                format_canonical_type_inner(table, f.ty, out, depth + 1, visited);
                out.push(';');
            }
            out.push_str("})");
            visited.remove(&ty);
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
            visited.remove(&ty);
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
            visited.remove(&ty);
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
            visited.remove(&ty);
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
