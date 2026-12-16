//! Cumulative expansion-work budget (`FIX-K-05`): every expanded byte,
//! argument prescan, substituted body, rescan splice rewrite and multi-line
//! join pass is charged against one per-unit counter. Doubling macro chains
//! keep allocating intermediates without ever completing a line, so the
//! 16 MiB *final output* check alone cannot stop them; this bounds the total
//! work with a structured `E-PP-BUDGET` diagnostic instead of an OOM abort.

use super::*;

impl<'a> Preprocessor<'a> {
    /// Charge `bytes` of expansion work against the per-unit budget.
    pub(crate) fn charge_work(
        &mut self,
        file: &str,
        span: &Range<usize>,
        bytes: usize,
    ) -> DiagnosticResult<()> {
        self.expansion_work = self.expansion_work.saturating_add(bytes);
        if self.expansion_work > MAX_EXPANSION_WORK_BYTES {
            return Err(pp_err(
                file,
                span.clone(),
                "E-PP-BUDGET",
                format!(
                    "macro expansion work exceeds the {} MiB preprocessor budget",
                    MAX_EXPANSION_WORK_BYTES / (1024 * 1024)
                ),
            ));
        }
        Ok(())
    }
}
