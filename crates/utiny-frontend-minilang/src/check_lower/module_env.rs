use super::*;

impl<'a> ModuleEnv<'a> {
    pub(super) fn type_name(&self, ty: MiniType) -> String {
        match ty {
            MiniType::I32 => "i32".to_owned(),
            MiniType::I64 => "i64".to_owned(),
            MiniType::F64 => "f64".to_owned(),
            MiniType::Bool => "bool".to_owned(),
            MiniType::Struct(idx) => self.structs[idx].display_name.clone(),
            MiniType::Error => "<error>".to_owned(),
        }
    }

    pub(super) fn ir_type(&self, ty: MiniType) -> Option<TypeId> {
        match ty {
            MiniType::I32 => Some(self.table.i32_id()),
            MiniType::I64 => Some(self.table.i64_id()),
            MiniType::F64 => Some(self.table.f64_id()),
            MiniType::Bool => Some(self.table.bool_id()),
            MiniType::Struct(idx) => self.structs[idx].ir_id,
            MiniType::Error => None,
        }
    }

    pub(super) fn snippet(&self, file: &str, span: &Range<usize>) -> &str {
        self.sources
            .get(file)
            .and_then(|src| src.get(span.start..span.end))
            .unwrap_or("")
    }

    pub(super) fn push_diag(&mut self, mut diag: Diagnostic) -> String {
        let fp = diag
            .fingerprint
            .clone()
            .unwrap_or_else(|| diag.compute_fingerprint().0);
        diag.fingerprint = Some(fp.clone());
        self.bag.push(diag);
        fp
    }

    pub(super) fn import_dep_module(&mut self, dep_id: &str, dep_vmod: &VerifiedModuleIrV2) {
        let dep_mod = dep_vmod.module();
        let pub_prefix = format!("{dep_id}::");
        let priv_prefix = format!("{dep_id}::{PRIV_STRUCT_MARKER}");

        // 1. Discover public & private structs declared in dep_mod's local_type_table
        let mut dep_type_memo: BTreeMap<TypeId, MiniType> = BTreeMap::new();
        for (idx, kind) in dep_mod.local_type_table.entries().iter().enumerate() {
            if let TypeKind::Struct { nominal_id, .. } = kind {
                if let Some(short) = nominal_id.name.strip_prefix(&priv_prefix) {
                    self.private_imported_structs
                        .insert((dep_id.to_owned(), short.to_owned()));
                } else if let Some(short) = nominal_id.name.strip_prefix(&pub_prefix) {
                    let dep_tid = TypeId(idx as u32);
                    if let Some(MiniType::Struct(sidx)) =
                        self.import_ir_type(&dep_mod.local_type_table, dep_tid, &mut dep_type_memo)
                    {
                        self.imported_struct_by_key
                            .insert((dep_id.to_owned(), short.to_owned()), sidx);
                    }
                }
            }
        }

        // 2. Discover exported and private functions for visibility checking & typing
        for exp in &dep_mod.exports {
            let member = if let Some(short) = exp.symbol.strip_prefix(&pub_prefix) {
                short.to_owned()
            } else {
                exp.symbol.clone()
            };
            let mut params = Vec::with_capacity(exp.params.len());
            let mut ok = true;
            for &ptid in &exp.params {
                if let Some(mt) =
                    self.import_ir_type(&dep_mod.local_type_table, ptid, &mut dep_type_memo)
                {
                    params.push(mt);
                } else {
                    ok = false;
                    break;
                }
            }
            let ret_ty = if exp.results.len() == 1 {
                self.import_ir_type(
                    &dep_mod.local_type_table,
                    exp.results[0],
                    &mut dep_type_memo,
                )
            } else {
                None
            };
            if let (true, Some(rt)) = (ok, ret_ty) {
                self.imported_fns.insert(
                    (dep_id.to_owned(), member),
                    ImportedFnInfo {
                        symbol: exp.symbol.clone(),
                        is_public: exp.is_public,
                        params,
                        ret_ty: rt,
                    },
                );
            }
        }
    }

    fn import_ir_type(
        &mut self,
        dep_table: &TypeTable,
        tid: TypeId,
        memo: &mut BTreeMap<TypeId, MiniType>,
    ) -> Option<MiniType> {
        if let Some(&cached) = memo.get(&tid) {
            return Some(cached);
        }
        let kind = dep_table.get(tid)?.clone();
        let mt = match kind {
            TypeKind::Bool => MiniType::Bool,
            TypeKind::Int {
                width: IntWidth::I32,
                signed: true,
            } => MiniType::I32,
            TypeKind::Int {
                width: IntWidth::I64,
                signed: true,
            } => MiniType::I64,
            TypeKind::Float {
                width: FloatWidth::F64,
            } => MiniType::F64,
            TypeKind::Struct {
                nominal_id,
                fields,
                size,
                align,
                has_flex_array,
                ..
            } => {
                let mut local_fields = Vec::with_capacity(fields.len());
                let mut ir_fields = Vec::with_capacity(fields.len());
                for f in fields {
                    let fmt = self.import_ir_type(dep_table, f.ty, memo)?;
                    let fir = self.ir_type(fmt)?;
                    local_fields.push(StructFieldInfo {
                        name: f.name.clone(),
                        ty: fmt,
                    });
                    ir_fields.push(StructFieldDef {
                        name: f.name,
                        ty: fir,
                        byte_offset: f.byte_offset,
                        bitfield: f.bitfield,
                        embedded: f.embedded,
                    });
                }
                let display_name = nominal_id.name.clone();
                let ir_id = self.table.intern(TypeKind::Struct {
                    nominal_id,
                    fields: ir_fields,
                    size,
                    align,
                    has_flex_array,
                    flex_member: None,
                });
                let sidx = self.structs.len();
                self.structs.push(StructInfo {
                    display_name,
                    fields: local_fields,
                    ir_id: Some(ir_id),
                });
                MiniType::Struct(sidx)
            }
            _ => return None,
        };
        memo.insert(tid, mt);
        Some(mt)
    }

    pub(super) fn resolve_type_ref(
        &mut self,
        file: &str,
        tref: &TypeRef,
        anchor: &str,
    ) -> MiniType {
        if let Some(mod_name) = &tref.module {
            if !self.imported_modules.contains(mod_name) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-IMPORT",
                    "import",
                    format!("module `{mod_name}` is not imported in this file"),
                    SourceSpan {
                        file: file.to_owned(),
                        start: tref.span.start,
                        end: tref.span.end,
                    },
                    format!("add `import {mod_name};` at the top of `{file}`"),
                );
                diag.anchor = Some(format!("{anchor}/import:{mod_name}"));
                self.push_diag(*diag);
                return MiniType::Error;
            }
            let key = (mod_name.clone(), tref.name.clone());
            if let Some(&sidx) = self.imported_struct_by_key.get(&key) {
                return MiniType::Struct(sidx);
            }
            if self.private_imported_structs.contains(&key) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-UNEXPORTED",
                    "type_check",
                    format!(
                        "struct `{mod_name}::{}` is private to module `{mod_name}`",
                        tref.name
                    ),
                    SourceSpan {
                        file: file.to_owned(),
                        start: tref.span.start,
                        end: tref.span.end,
                    },
                    format!(
                        "mark `struct {}` as `pub struct {}` in module `{mod_name}`",
                        tref.name, tref.name
                    ),
                );
                diag.anchor = Some(format!("{anchor}/unexported:{mod_name}::{}", tref.name));
                self.push_diag(*diag);
                return MiniType::Error;
            }
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-BIND",
                "bind",
                format!("unknown type `{mod_name}::{}`", tref.name),
                SourceSpan {
                    file: file.to_owned(),
                    start: tref.span.start,
                    end: tref.span.end,
                },
                format!(
                    "check that `{}` is declared `pub struct` in module `{mod_name}`",
                    tref.name
                ),
            );
            diag.anchor = Some(format!("{anchor}/type:{mod_name}::{}", tref.name));
            self.push_diag(*diag);
            return MiniType::Error;
        }

        match tref.name.as_str() {
            "i32" => MiniType::I32,
            "i64" => MiniType::I64,
            "f64" => MiniType::F64,
            "bool" => MiniType::Bool,
            other => {
                if let Some(&sidx) = self.local_struct_by_name.get(other) {
                    MiniType::Struct(sidx)
                } else {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-BIND",
                        "bind",
                        format!("unknown type `{other}`"),
                        SourceSpan {
                            file: file.to_owned(),
                            start: tref.span.start,
                            end: tref.span.end,
                        },
                        "use `i32`, `i64`, `f64`, `bool`, or a declared struct name",
                    );
                    diag.anchor = Some(format!("{anchor}/type:{other}"));
                    self.push_diag(*diag);
                    MiniType::Error
                }
            }
        }
    }

    pub(super) fn ensure_import_fn(
        &mut self,
        symbol: &str,
        params: Vec<TypeId>,
        results: Vec<TypeId>,
        source: SourceSpan,
    ) -> usize {
        if let Some(&idx) = self.import_idx_by_sym.get(symbol) {
            return idx;
        }
        let idx = self.imports_ir.len();
        self.imports_ir.push(ImportFunc {
            symbol: symbol.to_owned(),
            params,
            results,
            source,
        });
        self.import_idx_by_sym.insert(symbol.to_owned(), idx);
        idx
    }
}
