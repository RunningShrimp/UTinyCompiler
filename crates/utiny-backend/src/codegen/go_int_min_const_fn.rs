use super::*;

pub(super) fn go_int_min_const(tbits: u8, tsigned: bool) -> String {
    if !tsigned {
        return "0".to_owned();
    }
    match tbits {
        8 => "-128".to_owned(),
        16 => "-32768".to_owned(),
        32 => "-2147483648".to_owned(),
        _ => "-9223372036854775808".to_owned(),
    }
}

pub(super) fn go_int_max_const(tbits: u8, tsigned: bool) -> String {
    match (tbits, tsigned) {
        (8, true) => "127".to_owned(),
        (16, true) => "32767".to_owned(),
        (32, true) => "2147483647".to_owned(),
        (_, true) => "9223372036854775807".to_owned(),
        (8, false) => "255".to_owned(),
        (16, false) => "65535".to_owned(),
        (32, false) => "4294967295".to_owned(),
        (_, false) => "-1".to_owned(),
    }
}

pub(super) fn stdout_global(triple: &str, stderr: bool) -> &'static str {
    let is_apple =
        triple.contains("-apple-") || triple.contains("darwin") || triple.contains("macosx");
    if is_apple {
        if stderr { "__stderrp" } else { "__stdoutp" }
    } else if stderr {
        "stderr"
    } else {
        "stdout"
    }
}

pub(super) fn stub_name_direct(function: usize) -> String {
    format!("__gostart_fn_{function}")
}

// ============================================================================
// DynValue opcode maps (must match `utiny_rt_poly` dispatch tables, M3-d)
// ============================================================================

pub(super) fn dyn_unary_opcode(op: utiny_ir::v2::inst::DynUnaryOp) -> u32 {
    use utiny_ir::v2::inst::DynUnaryOp as O;
    match op {
        O::Neg => 0,
        O::Pos => 1,
        O::BitNot => 2,
        O::Not => 3,
        O::Truthy => 4,
        O::TypeTag => 5,
        O::Len => 6,
        O::ToStr => 7,
        O::Repr => 8,
        O::Clone => 9,
    }
}

pub(super) fn dyn_binary_opcode(op: utiny_ir::v2::inst::DynBinaryOp) -> u32 {
    use utiny_ir::v2::inst::DynBinaryOp as O;
    match op {
        O::Add => 0,
        O::Sub => 1,
        O::Mul => 2,
        O::TrueDiv => 3,
        O::FloorDiv => 4,
        O::Mod => 5,
        O::Pow => 6,
        O::BitAnd => 7,
        O::BitOr => 8,
        O::BitXor => 9,
        O::Shl => 10,
        O::Shr => 11,
        O::Eq => 12,
        O::Ne => 13,
        O::Lt => 14,
        O::Le => 15,
        O::Gt => 16,
        O::Ge => 17,
        O::Is => 18,
        O::Contains => 19,
        O::GetItem => 20,
    }
}

pub(super) fn dyn_container_opcode(op: &utiny_ir::v2::inst::DynContainerOp) -> u32 {
    use utiny_ir::v2::inst::DynContainerOp as O;
    match op {
        O::MakeTuple => 0,
        O::MakeList => 1,
        O::MakeSet => 2,
        O::MakeDict => 3,
        O::MakeObject { .. } => 4,
        O::ListPush => 5,
        O::ListPop => 6,
        O::ListExtend => 7,
        O::ListInsert => 8,
        O::ListRemove => 9,
        O::ListReverse => 10,
        O::ListSort => 11,
        O::SliceGet => 12,
        O::SliceSet => 13,
        O::SetItem => 14,
        O::DelItem => 15,
        O::DictKeys => 16,
        O::DictValues => 17,
        O::DictItems => 18,
        O::DictGetDefault => 19,
        O::DictPop => 20,
        O::DictUpdate => 21,
        O::SetAdd => 22,
        O::SetDiscard => 23,
        O::SetUnion => 24,
        O::SetInter => 25,
        O::SetDiff => 26,
        O::ObjClassId => 27,
        O::ObjGetAttr => 28,
        O::ObjSetAttr => 29,
        O::ObjHasAttr => 30,
        O::ObjDelAttr => 31,
        O::ObjAttrsDict => 32,
        O::CallDyn => 33,
    }
}

// ============================================================================
// Interface deep-equality generator (Phase 1 M3-d)
// ============================================================================

/// Self-contained recursive generator of `__eq_<N>(ptr, ptr) -> i1` bodies that
/// mirror `vm_values_equal` byte-for-byte. Unlike the function-body codegen, this
/// emits into a standalone buffer with its own virtual-register counter so it can
/// be called from module-level `emit_itables` (no value stack). Nested aggregate /
/// interface types are queued into `nested` for the caller to emit on demand.
pub(super) struct EqGen<'a> {
    pub(super) table: &'a TypeTable,
    pub(super) ctr: usize,
    pub(super) buf: String,
}

impl<'a> EqGen<'a> {
    pub(super) fn new(table: &'a TypeTable) -> Self {
        Self {
            table,
            ctr: 0,
            buf: String::new(),
        }
    }

    pub(super) fn v(&mut self) -> String {
        let n = self.ctr;
        self.ctr += 1;
        format!("%e{n}")
    }

    pub(super) fn line(&mut self, text: impl AsRef<str>) {
        let _ = writeln!(self.buf, "  {}", text.as_ref());
    }

    pub(super) fn kind(&self, ty: TypeId) -> DiagnosticResult<&'a TypeKind> {
        self.table
            .get(self.table.unwrap_named(ty))
            .ok_or_else(|| native_codegen_error("E-IR-TYPE-ID", "type id out of bounds", ""))
    }

    pub(super) fn size_of(&self, ty: TypeId) -> u64 {
        self.table.size_of(ty).unwrap_or(1)
    }

    pub(super) fn align_of(&self, ty: TypeId) -> u64 {
        self.table.align_of(ty).unwrap_or(1)
    }

    /// Emits the full function body (`entry:` … `ret i1`) comparing `*a` vs `*b`.
    pub(super) fn gen_root(&mut self, ty: TypeId) -> DiagnosticResult<String> {
        self.line("entry:");
        let r = self.gen_eq(ty, "%a", "%b")?;
        self.line(format!("ret i1 {r}"));
        Ok(std::mem::take(&mut self.buf))
    }
}
