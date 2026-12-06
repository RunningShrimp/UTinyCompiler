use super::*;
use crate::ast::Alias;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_import(&mut self, aliases: &'a [Alias]) {
        for a in aliases {
            if a.name == "__future__" {
                continue;
            }
            let (key, bind) = match &a.asname {
                Some(asn) => (a.name.clone(), asn.clone()),
                None => {
                    let root = a.name.split('.').next().unwrap().to_owned();
                    (root.clone(), root)
                }
            };
            let reg = self.temp_alloc();
            self.emit_cell_read(1);
            self.t_store(reg);
            self.t_load(reg);
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(key.as_bytes().to_vec()),
            });
            self.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: self.sp(),
            });
            let v = self.temp_alloc();
            self.t_store(v);
            self.emit_name_store(&bind, v);
            self.temp_free(v);
            self.temp_free(reg);
        }
    }

    pub(super) fn emit_import_from(
        &mut self,
        level: usize,
        module: Option<&str>,
        names: &'a [Alias],
    ) {
        if level == 0 && module == Some("__future__") {
            return;
        }
        let module_id = self.prog.module_ids[self.module_idx].clone();
        let is_pkg = self.prog.module_is_pkg[self.module_idx];
        let Some(target) = resolve_relative_module(&module_id, is_pkg, level, module) else {
            return; // checker already reported the error
        };
        let reg = self.temp_alloc();
        self.emit_cell_read(1);
        self.t_store(reg);
        self.t_load(reg);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(target.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: self.sp(),
        });
        let modobj = self.temp_alloc();
        self.t_store(modobj);
        self.temp_free(reg);
        for a in names {
            if a.name == "*" {
                let dst = self.temp_alloc();
                self.emit_cell_read(0);
                self.t_store(dst);
                let r = self.emit_helper_call("__py_import_star", &[modobj, dst]);
                self.temp_free(r);
                self.temp_free(dst);
                continue;
            }
            self.t_load(modobj);
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(a.name.as_bytes().to_vec()),
            });
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::ObjGetAttr,
                arity: 2,
                source: self.sp(),
            });
            let v = self.temp_alloc();
            self.t_store(v);
            let bind = a.asname.clone().unwrap_or_else(|| a.name.clone());
            self.emit_name_store(&bind, v);
            self.temp_free(v);
        }
        self.temp_free(modobj);
    }
}
