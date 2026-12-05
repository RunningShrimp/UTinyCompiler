use super::*;

pub(super) fn collect_top_level_decls(
    toks: &[Token<'_>],
    syms: &mut BTreeSet<String>,
    init_cnt: &mut usize,
) {
    let mut i = 0;
    let mut depth = 0_usize;
    while i < toks.len() {
        match toks[i].text {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            "func" if depth == 0 => {
                if toks.get(i + 1).is_some_and(|t| t.text != "(") {
                    if let Some(n) = toks.get(i + 1) {
                        if n.text == "init" {
                            *init_cnt += 1;
                        } else if is_identifier(n.text) {
                            syms.insert(n.text.to_owned());
                        }
                    }
                }
            }
            "type" if depth == 0 => {
                if toks.get(i + 1).map(|t| t.text) == Some("(") {
                    let mut j = i + 2;
                    let mut pdepth = 1usize;
                    let mut at_stmt_start = true;
                    while j < toks.len() && pdepth > 0 {
                        match toks[j].text {
                            "(" => pdepth += 1,
                            ")" => {
                                pdepth -= 1;
                                if pdepth == 0 {
                                    break;
                                }
                            }
                            ";" if pdepth == 1 => at_stmt_start = true,
                            t if pdepth == 1 && at_stmt_start && is_identifier(t) => {
                                if t != "_" {
                                    syms.insert(t.to_owned());
                                }
                                at_stmt_start = false;
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    i = j;
                } else if let Some(n) = toks.get(i + 1) {
                    if is_identifier(n.text) {
                        syms.insert(n.text.to_owned());
                    }
                }
            }
            "const" | "var" if depth == 0 => {
                if toks.get(i + 1).map(|t| t.text) == Some("(") {
                    let mut j = i + 2;
                    let mut pdepth = 1usize;
                    let mut at_stmt_start = true;
                    while j < toks.len() && pdepth > 0 {
                        match toks[j].text {
                            "(" => pdepth += 1,
                            ")" => {
                                pdepth -= 1;
                                if pdepth == 0 {
                                    break;
                                }
                            }
                            ";" if pdepth == 1 => at_stmt_start = true,
                            t if pdepth == 1 && at_stmt_start && is_identifier(t) => {
                                if t != "_" {
                                    syms.insert(t.to_owned());
                                }
                                at_stmt_start = false;
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    i = j;
                } else if let Some(n) = toks.get(i + 1) {
                    if is_identifier(n.text) && n.text != "_" {
                        syms.insert(n.text.to_owned());
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
}
