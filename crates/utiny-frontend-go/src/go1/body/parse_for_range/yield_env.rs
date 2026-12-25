use super::*;

type YieldEnvInfo = Option<(TypeId, GoType, Vec<(String, Local)>)>;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn build_yield_env(
        &mut self,
        captured: Vec<(String, Local)>,
        rspan: std::ops::Range<usize>,
    ) -> YieldEnvInfo {
        if captured.is_empty() {
            return None;
        }
        let env_name = format!("__yield_env_{}", self.env.structs.len());
        let mut fields = Vec::with_capacity(captured.len());
        let mut ir_fields = Vec::with_capacity(captured.len());
        let mut offset = 0u64;
        for (idx, (cname, loc)) in captured.iter().enumerate() {
            let cptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
            let cptr_ir = self.env.intern_ir(&cptr_ty);
            fields.push(GoStructField {
                name: format!("c{idx}_{cname}"),
                ty: cptr_ty,
                embedded: false,
                byte_offset: offset,
            });
            ir_fields.push(StructFieldDef {
                name: format!("c{idx}_{cname}"),
                ty: cptr_ir,
                byte_offset: offset,
                bitfield: None,
                embedded: false,
            });
            offset += 8;
        }
        let def_digest = digest_bytes(format!("go1.yenv:{env_name}:{ir_fields:?}").as_bytes());
        let env_ir = self.env.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: GO1_PROFILE.to_owned(),
                file: self.cursor.file.to_owned(),
                name: env_name.clone(),
                def_digest: def_digest.clone(),
            },
            fields: ir_fields,
            size: offset,
            align: 8,
            has_flex_array: false,
            flex_member: None,
        });
        let sid = self.env.structs.len();
        self.env.structs.push(GoStructDef {
            name: env_name,
            file: self.cursor.file.to_owned(),
            span: rspan.clone(),
            fields,
            size: offset,
            align: 8,
            ir_id: env_ir,
            def_digest,
        });
        let env_ptr_ty = GoType::Pointer(Box::new(GoType::Struct(sid)));
        let env_ptr_ir = self.env.intern_ir(&env_ptr_ty);
        Some((env_ptr_ir, env_ptr_ty, captured))
    }
}
