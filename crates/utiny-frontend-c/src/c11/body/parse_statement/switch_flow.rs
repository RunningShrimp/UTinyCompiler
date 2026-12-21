use super::*;

/// Sequential reachability state for one `case`/`default` body region (or the
/// statements before the first case label) of a `switch` statement.
pub(super) struct SwitchRegionFlow {
    pub(super) live: bool,
    pub(super) restored: bool,
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers one switch-body substatement while tracking whether a dead
    /// `const_dead` baseline was restored to live flow by a reachable label.
    /// Dead statements keep the inherited baseline; once restored, the rest
    /// of the region and its fallthrough regions stay live.
    pub(super) fn parse_switch_region_stmt(
        &mut self,
        baseline: u32,
        flow: &mut SwitchRegionFlow,
    ) -> C11Result<bool> {
        self.const_dead = if flow.live { 0 } else { baseline };
        let t = self.parse_substatement()?;
        if !flow.live && self.flow_restored_fallthrough && !t {
            flow.live = true;
            flow.restored = true;
        }
        if t {
            flow.live = false;
        }
        Ok(t)
    }

    /// Emits `W-C11-SWITCH-FALLTHROUGH` when a non-empty case region falls
    /// into the following `case`/`default` label without a break/comment.
    pub(super) fn warn_switch_fallthrough(
        &mut self,
        kw_span: &Range<usize>,
        prev_end_span: Range<usize>,
        had_attr: bool,
        message: &str,
    ) {
        let has_ft_comment = had_attr
            || self
                .symbols
                .sources
                .get(self.file)
                .and_then(|src| src.get(prev_end_span.end..kw_span.start))
                .is_some_and(|gap| {
                    let lo = gap.to_ascii_lowercase();
                    lo.contains("fallthrough") || lo.contains("falls through")
                });
        if !has_ft_comment && self.in_recovery_mode() {
            let mut w = Diagnostic::warning_with_span(
                "W-C11-SWITCH-FALLTHROUGH",
                "type_check",
                message,
                self.span(kw_span),
                "add `break;` or mark intentional fallthrough with `/* fallthrough */`",
            );
            w.anchor = Some(format!(
                "fn:{}/fallthrough:{}",
                self.function, kw_span.start
            ));
            w.related.push(
                RelatedSpan::new(
                    self.file,
                    prev_end_span.start,
                    prev_end_span.end,
                    "previous non-empty case ends here without terminating",
                )
                .with_kind("fallthrough_source"),
            );
            self.push_warning(w);
        }
    }
}
