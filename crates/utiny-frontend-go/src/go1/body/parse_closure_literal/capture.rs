use super::*;

/// The generated closure capture environment: the struct id, the pointer type
/// passed to the closure as a hidden first parameter, and the `(slot, *T)`
/// pairs unpacked into locals when the closure body starts.
pub(super) type ClosureEnvParts = (usize, GoType, Vec<(usize, GoType)>);

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Free outer variables of the closure body that name locals of the
    /// enclosing function, in name order.
    pub(super) fn capture_free_vars(
        &self,
        body_tokens: &[Token<'a>],
        param_names: &BTreeSet<&str>,
    ) -> Vec<(String, Local)> {
        let mut referenced: BTreeSet<&str> = BTreeSet::new();
        for tok in body_tokens {
            if is_identifier(tok.text) && !param_names.contains(tok.text) {
                referenced.insert(tok.text);
            }
        }
        let mut captured: Vec<(String, Local)> = Vec::new();
        for name in referenced {
            if let Some(loc) = self.find_local(name) {
                captured.push((name.to_owned(), loc));
            }
        }
        captured
    }

    /// Build the optional capture environment struct `*CaptureEnv`.
    pub(super) fn build_capture_env(
        &mut self,
        captured: &[(String, Local)],
        start_span: &Range<usize>,
    ) -> (Option<ClosureEnvParts>, Option<GoType>) {
        if captured.is_empty() {
            return (None, None);
        }
        let env_name = format!("__closure_env_{}", self.env.structs.len());
        let mut fields = Vec::with_capacity(captured.len());
        let mut ir_fields = Vec::with_capacity(captured.len());
        let mut cap_slots = Vec::with_capacity(captured.len());
        for (idx, (cname, loc)) in captured.iter().enumerate() {
            let cptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
            let cptr_ir = self.env.intern_ir(&cptr_ty);
            let off = (idx as u64) * 8;
            fields.push(GoStructField {
                name: cname.clone(),
                ty: cptr_ty.clone(),
                embedded: false,
                byte_offset: off,
            });
            ir_fields.push(StructFieldDef {
                name: cname.clone(),
                ty: cptr_ir,
                byte_offset: off,
                bitfield: None,
                embedded: false,
            });
            cap_slots.push((loc.slot, cptr_ty));
        }
        let size = (captured.len() as u64) * 8;
        let def_digest = digest_bytes(format!("go1.cenv:{env_name}:{ir_fields:?}").as_bytes());
        let ir_id = self.env.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: GO1_PROFILE.to_owned(),
                file: self.cursor.file.to_owned(),
                name: env_name.clone(),
                def_digest: def_digest.clone(),
            },
            fields: ir_fields,
            size,
            align: 8,
            has_flex_array: false,
            flex_member: None,
        });
        let sid = self.env.structs.len();
        self.env.structs.push(GoStructDef {
            name: env_name,
            file: self.cursor.file.to_owned(),
            span: start_span.clone(),
            fields,
            size,
            align: 8,
            ir_id,
            def_digest,
        });
        let ptr_ty = GoType::Pointer(Box::new(GoType::Struct(sid)));
        self.env.intern_ir(&ptr_ty);
        (Some((sid, ptr_ty.clone(), cap_slots)), Some(ptr_ty))
    }
}
