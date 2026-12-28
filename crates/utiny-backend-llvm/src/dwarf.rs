//! DWARF5 debug metadata emitter for LLVM 18 IR.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use utiny_abi::TargetSpec;
use utiny_ir::ssa::arena::TypeId;
use utiny_ir::ssa::inst::DebugLoc;
use utiny_ir::ssa::module::SsaFunction;
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};

const CU_ID: u32 = 0;
const CU_FILE_ID: u32 = 1;
const DWARF_VERSION_FLAG_ID: u32 = 2;
const DEBUG_INFO_VERSION_FLAG_ID: u32 = 3;

/// Active subprogram scope tracked while lowering a single `SsaFunction`.
#[derive(Debug, Clone)]
pub struct DebugFnScope {
    pub sp_id: u32,
    pub name: String,
    pub file_id: u32,
    pub file_path: String,
    pub line: u32,
    pub subroutine_ty_id: u32,
    pub param_vars: Vec<(usize, u32)>,
    retained_nodes: Vec<u32>,
}

/// Stateful DWARF5 metadata builder producing deterministic ordered `!N` nodes.
pub struct DwarfEmitter {
    next_id: u32,
    nodes: BTreeMap<u32, String>,
    files: BTreeMap<String, u32>,
    lexical_files: BTreeMap<(u32, u32), u32>,
    types: BTreeMap<TypeId, u32>,
    locations: BTreeMap<(u32, u32, u32, u32), u32>,
    cu_file_path: String,
}

impl DwarfEmitter {
    /// Creates a new DWARF5 emitter rooted at `cu_file`.
    pub fn new(cu_file: &str) -> Self {
        let mut nodes = BTreeMap::new();
        let mut files = BTreeMap::new();
        let escaped = escape_md_string(cu_file);
        files.insert(cu_file.to_owned(), CU_FILE_ID);
        nodes.insert(
            CU_FILE_ID,
            format!("!DIFile(filename: \"{escaped}\", directory: \".\")"),
        );
        nodes.insert(
            CU_ID,
            format!(
                "distinct !DICompileUnit(language: DW_LANG_C11, file: !{CU_FILE_ID}, producer: \"utiny 2.0\", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)"
            ),
        );
        nodes.insert(
            DWARF_VERSION_FLAG_ID,
            "!{i32 7, !\"Dwarf Version\", i32 5}".to_owned(),
        );
        nodes.insert(
            DEBUG_INFO_VERSION_FLAG_ID,
            "!{i32 2, !\"Debug Info Version\", i32 3}".to_owned(),
        );
        Self {
            next_id: 4,
            nodes,
            files,
            lexical_files: BTreeMap::new(),
            types: BTreeMap::new(),
            locations: BTreeMap::new(),
            cu_file_path: cu_file.to_owned(),
        }
    }

    pub fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn insert_node(&mut self, id: u32, body: String) {
        self.nodes.insert(id, body);
    }

    pub fn module_flag_ids(&self) -> [u32; 2] {
        [DWARF_VERSION_FLAG_ID, DEBUG_INFO_VERSION_FLAG_ID]
    }

    pub fn file_id(&mut self, path: &str) -> u32 {
        if let Some(&id) = self.files.get(path) {
            return id;
        }
        let id = self.alloc_id();
        self.files.insert(path.to_owned(), id);
        let escaped = escape_md_string(path);
        self.nodes.insert(
            id,
            format!("!DIFile(filename: \"{escaped}\", directory: \".\")"),
        );
        id
    }

    fn lexical_block_file(&mut self, sp_id: u32, file_id: u32) -> u32 {
        if let Some(&id) = self.lexical_files.get(&(sp_id, file_id)) {
            return id;
        }
        let id = self.alloc_id();
        self.lexical_files.insert((sp_id, file_id), id);
        self.nodes.insert(
            id,
            format!("!DILexicalBlockFile(scope: !{sp_id}, file: !{file_id}, discriminator: 0)"),
        );
        id
    }

    /// Reserves a `!DISubprogram` and emits parameter `!DILocalVariable` nodes.
    pub fn begin_function(
        &mut self,
        func: &SsaFunction,
        module_source_file: Option<&str>,
        tt: &SsaTypeTable,
        target: &TargetSpec,
    ) -> DebugFnScope {
        let (sp_name, sp_file, sp_line) = if let Some(sp) = &func.debug_subprogram {
            (sp.name.clone(), sp.file.clone(), sp.line.max(1))
        } else {
            let first_loc = func
                .blocks
                .iter()
                .flat_map(|(_, b)| b.insts.iter())
                .find_map(|n| n.debug_loc.as_ref());
            let file = first_loc
                .map(|l| l.file.clone())
                .or_else(|| module_source_file.map(str::to_owned))
                .unwrap_or_else(|| self.cu_file_path.clone());
            let line = first_loc.map(|l| l.line.max(1)).unwrap_or(1);
            (func.name.clone(), file, line)
        };
        let file_id = self.file_id(&sp_file);
        let ret_md = self.type_node(func.ret_ty, tt, target);
        let mut sig_types = Vec::with_capacity(func.params.len() + 1);
        sig_types.push(ret_md.map_or_else(|| "null".to_owned(), |id| format!("!{id}")));
        let mut param_type_ids = Vec::with_capacity(func.params.len());
        for param in &func.params {
            let md = self.type_node(param.ty, tt, target);
            sig_types.push(md.map_or_else(|| "null".to_owned(), |id| format!("!{id}")));
            param_type_ids.push(md);
        }
        let types_list_id = self.alloc_id();
        self.nodes
            .insert(types_list_id, format!("!{{{}}}", sig_types.join(", ")));
        let subroutine_ty_id = self.alloc_id();
        self.nodes.insert(
            subroutine_ty_id,
            format!("!DISubroutineType(types: !{types_list_id})"),
        );

        let sp_id = self.alloc_id();
        let mut param_vars = Vec::with_capacity(func.params.len());
        let mut retained_nodes = Vec::with_capacity(func.params.len());
        for (idx, param) in func.params.iter().enumerate() {
            let var_id = self.alloc_id();
            let pname = if param.name.is_empty() {
                format!("arg{idx}")
            } else {
                param.name.clone()
            };
            let ty_ref =
                param_type_ids[idx].map_or_else(|| "null".to_owned(), |id| format!("!{id}"));
            self.nodes.insert(
                var_id,
                format!(
                    "!DILocalVariable(name: \"{}\", arg: {}, scope: !{sp_id}, file: !{file_id}, line: {sp_line}, type: {ty_ref})",
                    escape_md_string(&pname),
                    idx + 1
                ),
            );
            param_vars.push((idx, var_id));
            retained_nodes.push(var_id);
        }

        DebugFnScope {
            sp_id,
            name: sp_name,
            file_id,
            file_path: sp_file,
            line: sp_line,
            subroutine_ty_id,
            param_vars,
            retained_nodes,
        }
    }

    /// Registers a stack-allocated local `!DILocalVariable` preserving foreign-file attribution.
    pub fn add_local_alloca(
        &mut self,
        scope: &mut DebugFnScope,
        name: &str,
        alloc_ty: TypeId,
        loc: Option<&DebugLoc>,
        tt: &SsaTypeTable,
        target: &TargetSpec,
    ) -> u32 {
        let var_id = self.alloc_id();
        let ty_ref = self
            .type_node(alloc_ty, tt, target)
            .map_or_else(|| "null".to_owned(), |id| format!("!{id}"));
        let (file_id, eff_line) = match loc {
            Some(l) => (self.file_id(&l.file), l.line.max(1)),
            None => (scope.file_id, scope.line),
        };
        self.nodes.insert(
            var_id,
            format!(
                "!DILocalVariable(name: \"{}\", scope: !{}, file: !{file_id}, line: {eff_line}, type: {ty_ref})",
                escape_md_string(name),
                scope.sp_id
            ),
        );
        scope.retained_nodes.push(var_id);
        var_id
    }

    /// Finalizes and stores the `!DISubprogram` node with all collected `retainedNodes`.
    pub fn finish_function(&mut self, scope: DebugFnScope) {
        let retained_id = self.alloc_id();
        let retained_elems: Vec<String> = scope
            .retained_nodes
            .iter()
            .map(|id| format!("!{id}"))
            .collect();
        self.nodes
            .insert(retained_id, format!("!{{{}}}", retained_elems.join(", ")));
        self.nodes.insert(
            scope.sp_id,
            format!(
                "distinct !DISubprogram(name: \"{}\", scope: !{}, file: !{}, line: {}, type: !{}, scopeLine: {}, spFlags: DISPFlagDefinition, unit: !{CU_ID}, retainedNodes: !{retained_id})",
                escape_md_string(&scope.name),
                scope.file_id,
                scope.file_id,
                scope.line,
                scope.subroutine_ty_id,
                scope.line
            ),
        );
    }

    /// Returns a memoized `!DILocation` id for `loc` inside `scope`.
    /// Foreign files emit a `!DILexicalBlockFile` scope; missing locations emit `line: 0`.
    pub fn location(&mut self, scope: &DebugFnScope, loc: Option<&DebugLoc>) -> u32 {
        let (eff_file_id, eff_scope_id, line, col) = match loc {
            Some(l) => {
                let fid = self.file_id(&l.file);
                let sid = if l.file != scope.file_path {
                    self.lexical_block_file(scope.sp_id, fid)
                } else {
                    scope.sp_id
                };
                (fid, sid, l.line, l.column)
            }
            None => (scope.file_id, scope.sp_id, 0, 0),
        };
        let key = (scope.sp_id, eff_file_id, line, col);
        if let Some(&id) = self.locations.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.locations.insert(key, id);
        self.nodes.insert(
            id,
            format!("!DILocation(line: {line}, column: {col}, scope: !{eff_scope_id})"),
        );
        id
    }

    fn type_node(&mut self, ty: TypeId, tt: &SsaTypeTable, target: &TargetSpec) -> Option<u32> {
        if let Some(&id) = self.types.get(&ty) {
            return Some(id);
        }
        let id = match tt.get(ty)? {
            SsaType::Void | SsaType::Func { .. } => return None,
            SsaType::Int { bits } => {
                let id = self.alloc_id();
                let (name, enc) = if *bits == 1 {
                    ("bool".to_owned(), "DW_ATE_boolean")
                } else {
                    (format!("i{bits}"), "DW_ATE_signed")
                };
                self.nodes.insert(
                    id,
                    format!("!DIBasicType(name: \"{name}\", size: {bits}, encoding: {enc})"),
                );
                id
            }
            SsaType::Float(kind) => {
                let id = self.alloc_id();
                let (name, bits) = match kind {
                    FloatKind::F32 => ("float", 32),
                    FloatKind::F64 => ("double", 64),
                    FloatKind::F80 => ("long double", 128),
                };
                self.nodes.insert(
                    id,
                    format!("!DIBasicType(name: \"{name}\", size: {bits}, encoding: DW_ATE_float)"),
                );
                id
            }
            SsaType::Ptr => {
                let id = self.alloc_id();
                let ptr_bits = u64::from(target.pointer_width) * 8;
                self.nodes.insert(
                    id,
                    format!(
                        "!DIDerivedType(tag: DW_TAG_pointer_type, baseType: null, size: {ptr_bits})"
                    ),
                );
                id
            }
            SsaType::Array { elem, len } => {
                let base_id = self.type_node(*elem, tt, target);
                let base_ref = base_id.map_or_else(|| "null".to_owned(), |b| format!("!{b}"));
                let subrange_id = self.alloc_id();
                self.nodes
                    .insert(subrange_id, format!("!DISubrange(count: {len})"));
                let elems_id = self.alloc_id();
                self.nodes.insert(elems_id, format!("!{{!{subrange_id}}}"));
                let size_bits = tt.size_of(target, ty).unwrap_or(0).saturating_mul(8);
                let id = self.alloc_id();
                self.nodes.insert(
                    id,
                    format!(
                        "!DICompositeType(tag: DW_TAG_array_type, baseType: {base_ref}, size: {size_bits}, elements: !{elems_id})"
                    ),
                );
                id
            }
            SsaType::Struct { name, fields, .. } => {
                let mut member_refs = Vec::with_capacity(fields.len());
                for (idx, &f_ty) in fields.iter().enumerate() {
                    let base_ref = self
                        .type_node(f_ty, tt, target)
                        .map_or_else(|| "null".to_owned(), |b| format!("!{b}"));
                    let f_bits = tt.size_of(target, f_ty).unwrap_or(0).saturating_mul(8);
                    let f_off = tt
                        .field_offset(target, ty, idx)
                        .unwrap_or(0)
                        .saturating_mul(8);
                    let member_id = self.alloc_id();
                    self.nodes.insert(
                        member_id,
                        format!(
                            "!DIDerivedType(tag: DW_TAG_member, name: \"f{idx}\", file: !{CU_FILE_ID}, baseType: {base_ref}, size: {f_bits}, offset: {f_off})"
                        ),
                    );
                    member_refs.push(format!("!{member_id}"));
                }
                let elems_id = self.alloc_id();
                self.nodes
                    .insert(elems_id, format!("!{{{}}}", member_refs.join(", ")));
                let size_bits = tt.size_of(target, ty).unwrap_or(0).saturating_mul(8);
                let name_attr = name
                    .as_deref()
                    .map(|n| format!("name: \"{}\", ", escape_md_string(n)))
                    .unwrap_or_default();
                let id = self.alloc_id();
                self.nodes.insert(
                    id,
                    format!(
                        "!DICompositeType(tag: DW_TAG_structure_type, {name_attr}file: !{CU_FILE_ID}, size: {size_bits}, elements: !{elems_id})"
                    ),
                );
                id
            }
        };
        self.types.insert(ty, id);
        Some(id)
    }

    /// Writes `!llvm.dbg.cu`, merged `!llvm.module.flags`, and all ordered metadata nodes.
    pub fn emit_metadata_footer(&self, out: &mut String, extra_module_flags: &[u32]) {
        let _ = writeln!(out, "!llvm.dbg.cu = !{{!{CU_ID}}}");
        let mut flags = vec![
            format!("!{DWARF_VERSION_FLAG_ID}"),
            format!("!{DEBUG_INFO_VERSION_FLAG_ID}"),
        ];
        for &fid in extra_module_flags {
            flags.push(format!("!{fid}"));
        }
        let _ = writeln!(out, "!llvm.module.flags = !{{{}}}", flags.join(", "));
        for (id, body) in &self.nodes {
            let _ = writeln!(out, "!{id} = {body}");
        }
    }
}

fn escape_md_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:02X}");
            }
        }
    }
    out
}
