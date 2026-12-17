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

    /// R2-01 rework: interns one module-level mutable global cell. First
    /// reference renders the zero-initialized definition; the returned symbol
    /// is what every referencing function must use, so cross-function writes
    /// observe one storage object.
    pub(super) fn intern_global_cell(&mut self, name: &str, elem_llvm: &str, align: u64) -> String {
        let escaped = name.replace('\\', "\\\\").replace('"', "\\22");
        let sym = format!("@\"utiny.g.{escaped}\"");
        let init = self
            .global_cell_inits
            .get(name)
            .cloned()
            .unwrap_or_else(|| "zeroinitializer".to_owned());
        let line = format!("{sym} = global {elem_llvm} {init}, align {align}");
        self.global_cells.entry(name.to_string()).or_insert(line);
        sym
    }

    pub(super) fn emit_global_cells(&mut self, out: &mut String) {
        let cells = std::mem::take(&mut self.global_cells);
        let had_cells = !cells.is_empty();
        for def_line in cells.values() {
            let _ = writeln!(out, "{def_line}");
        }
        if had_cells {
            let _ = writeln!(out);
        }
    }
}
