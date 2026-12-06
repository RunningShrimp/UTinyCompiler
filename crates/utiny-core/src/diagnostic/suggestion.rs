use super::*;

pub struct SuggestionBuilder;

impl SuggestionBuilder {
    pub fn single_edit(
        snapshot: &Snapshot,
        file: &str,
        start: usize,
        end: usize,
        replacement: impl Into<String>,
        applicability: Applicability,
        message: impl Into<String>,
    ) -> Option<DiagnosticSuggestion> {
        if start > end {
            return None;
        }
        let captured = snapshot.files.iter().find(|f| f.logical_path == file)?;
        captured.bytes.get(start..end)?;
        if let Ok(text) = std::str::from_utf8(&captured.bytes) {
            if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                return None;
            }
        }
        Some(DiagnosticSuggestion {
            message: message.into(),
            file: file.to_owned(),
            byte_start: start,
            byte_end: end,
            replacement: replacement.into(),
            applicability,
        })
    }
}

/// Computes deterministic Levenshtein edit distance between two identifier strings.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.is_empty() {
        return bc.len();
    }
    if bc.is_empty() {
        return ac.len();
    }
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut curr = vec![0; bc.len() + 1];
    for (i, &ca) in ac.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bc.len()]
}

/// Finds the closest deterministic identifier suggestion within edit distance <= 2
/// (and at most half the target length for short names).
pub fn find_similar_name<'a>(
    target: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    if target.len() < 2 {
        return None;
    }
    let max_dist = (target.len() / 2).clamp(1, 2);
    let mut best: Option<(usize, &'a str)> = None;
    for cand in candidates {
        if cand == target || cand.is_empty() || cand.starts_with("__ut") {
            continue;
        }
        if cand.len().abs_diff(target.len()) > max_dist {
            continue;
        }
        let d = levenshtein_distance(target, cand);
        if d <= max_dist {
            match best {
                None => best = Some((d, cand)),
                Some((bd, bc)) if d < bd || (d == bd && cand < bc) => best = Some((d, cand)),
                _ => {}
            }
        }
    }
    best.map(|(_, c)| c)
}
