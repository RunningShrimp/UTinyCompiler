//! Sequence index and slice normalization helpers.

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

pub(super) fn resolve_seq_index(
    idx: i64,
    len: usize,
    source: &SourceSpan,
) -> DiagnosticResult<usize> {
    let l = len as i64;
    let adj = if idx < 0 { l + idx } else { idx };
    if adj < 0 || adj >= l {
        return Err(Diagnostic::runtime_fault(
            "E-VM-ARRAY-BOUNDS",
            format!("sequence index {idx} out of range for length {len}"),
            "check sequence bounds before indexing",
            Some(source),
        ));
    }
    Ok(adj as usize)
}

pub(super) fn clamp_slice_bound(bound: i64, len: usize) -> usize {
    let l = len as i64;
    let adj = if bound < 0 { l + bound } else { bound };
    adj.clamp(0, l) as usize
}

pub(super) fn compute_slice_indices(
    len: usize,
    start: Option<i64>,
    stop: Option<i64>,
    step: i64,
) -> Vec<usize> {
    let l = len as i64;
    let mut out = Vec::new();
    if step > 0 {
        let mut s = match start {
            Some(v) => {
                let adj = if v < 0 { l + v } else { v };
                adj.clamp(0, l)
            }
            None => 0,
        };
        let e = match stop {
            Some(v) => {
                let adj = if v < 0 { l + v } else { v };
                adj.clamp(0, l)
            }
            None => l,
        };
        while s < e {
            out.push(s as usize);
            s += step;
        }
    } else {
        let mut s = match start {
            Some(v) => {
                let adj = if v < 0 { l + v } else { v };
                if adj < 0 {
                    -1
                } else if adj >= l {
                    l - 1
                } else {
                    adj
                }
            }
            None => l - 1,
        };
        let e = match stop {
            Some(v) => {
                let adj = if v < 0 { l + v } else { v };
                if adj < -1 {
                    -1
                } else if adj >= l {
                    l - 1
                } else {
                    adj
                }
            }
            None => -1,
        };
        while s > e {
            out.push(s as usize);
            s += step;
        }
    }
    out
}
