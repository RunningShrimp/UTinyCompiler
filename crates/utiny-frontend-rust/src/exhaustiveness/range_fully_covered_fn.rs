pub(super) fn range_fully_covered(lo: i128, hi: i128, ranges: &[(i128, i128)]) -> bool {
    if lo > hi {
        return true;
    }
    let mut clipped: Vec<(i128, i128)> = ranges
        .iter()
        .filter_map(|&(a, b)| {
            let s = a.max(lo);
            let e = b.min(hi);
            (s <= e).then_some((s, e))
        })
        .collect();
    if clipped.is_empty() {
        return false;
    }
    clipped.sort_unstable();
    let mut cur_end: Option<i128> = None;
    for (s, e) in clipped {
        match cur_end {
            None => {
                if s > lo {
                    return false;
                }
                cur_end = Some(e);
            }
            Some(ce) => {
                if s > ce.saturating_add(1) {
                    return false;
                }
                if e > ce {
                    cur_end = Some(e);
                }
            }
        }
        if cur_end == Some(hi) {
            return true;
        }
    }
    cur_end == Some(hi)
}
