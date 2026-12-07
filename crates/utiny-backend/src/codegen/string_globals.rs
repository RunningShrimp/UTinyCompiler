//! String-literal globals: interned on first use and emitted once as
//! private, unnamed-address byte arrays.

use super::*;

impl<'a> Emitter<'a> {
    pub(super) fn emit_string_globals(&mut self, out: &mut String) {
        self.flush_decls(out);
        let strings = std::mem::take(&mut self.strings);
        let had_strings = !strings.is_empty();
        for (bytes, id) in strings {
            let escaped = escape_llvm_string(&bytes);
            let _ = writeln!(
                out,
                "@\"str{id}\" = private unnamed_addr constant [{} x i8] c\"{escaped}\", align 1",
                bytes.len()
            );
        }
        if had_strings {
            let _ = writeln!(out);
        }
    }

    pub(super) fn intern_string(&mut self, bytes: &[u8]) -> usize {
        if let Some(id) = self.strings.get(bytes) {
            return *id;
        }
        let id = self.strings.len();
        self.strings.insert(bytes.to_vec(), id);
        id
    }
}
