//! Slice↔string aggregate casts for the LLVM-IR codegen path, split out of
//! `emit_cast.rs` to keep that dispatch file within the layout budget.

use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    /// `[]byte {ptr, len, cap} -> string {ptr, len}` (drops the cap).
    pub(super) fn emit_bytes_to_string(&mut self, v: &str, to_r: TypeId) {
        let sp = self.v();
        self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {v}, 0"));
        let sl = self.v();
        self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {v}, 1"));
        let a = self.v();
        self.line(format!("{a} = insertvalue {{ptr, i64}} undef, ptr {sp}, 0"));
        let b = self.v();
        self.line(format!("{b} = insertvalue {{ptr, i64}} {a}, i64 {sl}, 1"));
        self.push(to_r, b);
    }

    /// `string {ptr, len} -> []byte {ptr, len, cap=len}`.
    pub(super) fn emit_string_to_bytes(&mut self, v: &str, to_r: TypeId) {
        let sp = self.v();
        self.line(format!("{sp} = extractvalue {{ptr, i64}} {v}, 0"));
        let sl = self.v();
        self.line(format!("{sl} = extractvalue {{ptr, i64}} {v}, 1"));
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {sp}, 0"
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
}
