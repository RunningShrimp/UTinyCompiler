//! Slice↔string aggregate casts for the LLVM-IR codegen path, split out of
//! `emit_cast.rs` to keep that dispatch file within the layout budget.

use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    /// `[]byte {ptr, len, cap} -> string {ptr, len}` (copies backing bytes).
    pub(super) fn emit_bytes_to_string(&mut self, v: &str, to_r: TypeId) {
        let sp = self.v();
        self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {v}, 0"));
        let sl = self.v();
        self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {v}, 1"));
        let buf = self.copy_bytes(&sp, &sl);
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, i64}} undef, ptr {buf}, 0"
        ));
        let b = self.v();
        self.line(format!("{b} = insertvalue {{ptr, i64}} {a}, i64 {sl}, 1"));
        self.push(to_r, b);
    }

    /// `string {ptr, len} -> []byte {ptr, len, cap=len}` (copies backing bytes).
    pub(super) fn emit_string_to_bytes(&mut self, v: &str, to_r: TypeId) {
        let sp = self.v();
        self.line(format!("{sp} = extractvalue {{ptr, i64}} {v}, 0"));
        let sl = self.v();
        self.line(format!("{sl} = extractvalue {{ptr, i64}} {v}, 1"));
        let buf = self.copy_bytes(&sp, &sl);
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {buf}, 0"
        ));
        let b = self.v();
        self.line(format!(
            "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {sl}, 1"
        ));
        let c = self.v();
        self.line(format!(
            "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {sl}, 2"
        ));
        self.push(to_r, c);
    }

    fn copy_bytes(&mut self, src: &str, len: &str) -> String {
        self.em.decl_malloc();
        self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
        self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
        let sz = self.v();
        self.line(format!("{sz} = call i64 @llvm.umax.i64(i64 {len}, i64 1)"));
        let buf = self.v();
        self.line(format!("{buf} = call ptr @malloc(i64 {sz})"));
        self.line(format!("call ptr @memcpy(ptr {buf}, ptr {src}, i64 {len})"));
        buf
    }
}
