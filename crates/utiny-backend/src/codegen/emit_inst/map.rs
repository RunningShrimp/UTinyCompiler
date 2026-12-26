use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_map_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MapMake { map_ty } => {
                let (kind, ksize, vsize) = self.map_kind_info(*map_ty)?;
                let m = self.v();
                if kind == 6 {
                    let (key_ty, _) = self.map_kv_tys(*map_ty)?;
                    let key_resolved = self.ctx.resolved(key_ty);
                    self.em.needed_eq_c_types.insert(key_resolved);
                    let id = key_resolved.0;
                    self.rt_str_fn("utiny_map_make_eq", "ptr", &["i32", "i32", "ptr"]);
                    self.line(format!(
                        "{m} = call ptr @utiny_map_make_eq(i32 {ksize}, i32 {vsize}, ptr @\"__eq_c_{id}\")"
                    ));
                } else {
                    self.rt_str_fn("utiny_map_make", "ptr", &["i32", "i32", "i32"]);
                    self.line(format!(
                        "{m} = call ptr @utiny_map_make(i32 {kind}, i32 {ksize}, i32 {vsize})"
                    ));
                }
                self.push(*map_ty, m);
            }
            InstructionV2::MapGetAt { map_ty, source: _ } => {
                let (key_ty, key) = self.pop()?;
                let (_, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(*map_ty)?;
                let (kty, vty) = self.map_kv_tys(*map_ty)?;
                debug_assert_eq!(key_ty, kty);
                let kptr = self.spill(key_ty, &key)?;
                self.rt_str_fn("utiny_map_get", "{ptr, i1}", &["ptr", "i32", "ptr"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i1}} @utiny_map_get(ptr {m}, i32 {kind}, ptr {kptr})"
                ));
                let vp = self.v();
                self.line(format!("{vp} = extractvalue {{ptr, i1}} {r}, 0"));
                let ok = self.v();
                self.line(format!("{ok} = extractvalue {{ptr, i1}} {r}, 1"));
                let val_llvm = self.llvm_ty(vty)?;
                let val_align = self.ctx.align_of(vty);
                // a missing key yields a null value pointer: route through a zero page
                // so the comma-ok path never dereferences null
                self.em.decl("@\"__zero_page\" = private unnamed_addr constant [65536 x i8] zeroinitializer, align 16");
                let sp = self.v();
                self.line(format!(
                    "{sp} = select i1 {ok}, ptr {vp}, ptr @\"__zero_page\""
                ));
                let loaded = self.v();
                self.line(format!(
                    "{loaded} = load {val_llvm}, ptr {sp}, align {val_align}"
                ));
                let sel = self.v();
                self.line(format!(
                    "{sel} = select i1 {ok}, {val_llvm} {loaded}, {val_llvm} zeroinitializer"
                ));
                self.push(vty, sel);
                self.push(TypeId(1), ok);
            }
            InstructionV2::MapSetAt { map_ty, source: _ } => {
                let (vty, val) = self.pop()?;
                let (key_ty, key) = self.pop()?;
                let (_, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(*map_ty)?;
                let (kty, vty2) = self.map_kv_tys(*map_ty)?;
                debug_assert_eq!((key_ty, vty), (kty, vty2));
                let kptr = self.spill(key_ty, &key)?;
                let vptr = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_map_set", "void", &["ptr", "i32", "ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_map_set(ptr {m}, i32 {kind}, ptr {kptr}, ptr {vptr})"
                ));
            }
            InstructionV2::MapDeleteAt { .. } => {
                let (key_ty, key) = self.pop()?;
                let (mty, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(mty)?;
                let kptr = self.spill(key_ty, &key)?;
                self.rt_str_fn("utiny_map_delete", "void", &["ptr", "i32", "ptr"]);
                self.line(format!(
                    "call void @utiny_map_delete(ptr {m}, i32 {kind}, ptr {kptr})"
                ));
            }
            InstructionV2::MapLen(map_ty) => {
                let (_, m) = self.pop()?;
                self.rt_str_fn("utiny_map_len", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_map_len(ptr {m})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = map_ty;
            }
            InstructionV2::MapEntriesAt {
                map_ty,
                keys_slice_ty,
                vals_slice_ty,
                source: _,
            } => {
                let (_, m) = self.pop()?;
                let (kty, vty) = self.map_kv_tys(*map_ty)?;
                let (kind, ksize, vsize) = self.map_kind_info(*map_ty)?;
                let _ = kind;
                self.rt_str_fn("utiny_map_len", "i64", &["ptr"]);
                let n = self.v();
                self.line(format!("{n} = call i64 @utiny_map_len(ptr {m})"));
                // allocate key/val backing arrays (max(count,1) * size)
                self.em.decl_malloc();
                let kbytes = self.v();
                self.line(format!("{kbytes} = mul i64 {n}, {ksize}"));
                let ksmax = self.v();
                self.line(format!(
                    "{ksmax} = call i64 @llvm.umax.i64(i64 {kbytes}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let kp = self.v();
                self.line(format!("{kp} = call ptr @malloc(i64 {ksmax})"));
                let vbytes = self.v();
                self.line(format!("{vbytes} = mul i64 {n}, {vsize}"));
                let vsmax = self.v();
                self.line(format!(
                    "{vsmax} = call i64 @llvm.umax.i64(i64 {vbytes}, i64 1)"
                ));
                let vp = self.v();
                self.line(format!("{vp} = call ptr @malloc(i64 {vsmax})"));
                self.rt_str_fn("utiny_map_entries", "i64", &["ptr", "ptr", "ptr"]);
                self.line(format!(
                    "call i64 @utiny_map_entries(ptr {m}, ptr {kp}, ptr {vp})"
                ));
                // build two slice values
                let ks = self.build_slice_value(*keys_slice_ty, &kp, &n, &n)?;
                let vs = self.build_slice_value(*vals_slice_ty, &vp, &n, &n)?;
                self.push(*keys_slice_ty, ks);
                self.push(*vals_slice_ty, vs);
                let _ = (kty, vty);
            }
            _ => unreachable!("instruction is not part of the map family"),
        }
        Ok(())
    }
}
