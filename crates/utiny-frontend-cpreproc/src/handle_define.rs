use super::*;

impl<'a> Preprocessor<'a> {
    pub(crate) fn handle_define(
        &mut self,
        file: &str,
        span: &Range<usize>,
        rest: &str,
    ) -> DiagnosticResult<()> {
        let rest = rest.trim_start();
        let name_end = rest
            .bytes()
            .position(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
            .unwrap_or(rest.len());
        if name_end == 0 {
            return Err(pp_err(
                file,
                span.clone(),
                "E-PP-DIRECTIVE",
                "expected macro name after #define",
            ));
        }
        let name = rest[..name_end].to_owned();
        let after_name = &rest[name_end..];
        let (params, variadic, body) = if let Some(after_lp) = after_name.strip_prefix('(') {
            let Some(rp) = after_lp.find(')') else {
                return Err(pp_err(
                    file,
                    span.clone(),
                    "E-PP-DIRECTIVE",
                    "unterminated macro parameter list",
                ));
            };
            let param_str = &after_lp[..rp];
            let mut params = Vec::new();
            let mut variadic = false;
            let mut body_owned: Option<String> = None;
            for part in param_str.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                if p == "..." {
                    variadic = true;
                } else if let Some(va_name) = p.strip_suffix("...") {
                    // GNU named variadic parameter (`MEMBERS...`): the body
                    // occurrences of the name are rewritten to the standard
                    // `__VA_ARGS__` placeholder before storage.
                    variadic = true;
                    let va_name = va_name.trim();
                    if !va_name.is_empty() {
                        let owned = body_owned.get_or_insert_with(|| after_lp[rp + 1..].to_owned());
                        *owned = rename_word(owned, va_name, "__VA_ARGS__");
                    }
                } else {
                    params.push(p.to_owned());
                }
            }
            let body = body_owned.unwrap_or_else(|| after_lp[rp + 1..].to_owned());
            (Some(params), variadic, body)
        } else {
            (None, false, after_name.trim().to_owned())
        };
        self.macros.insert(
            name.clone(),
            MacroDef {
                origin: MacroOrigin {
                    name,
                    file: file.to_owned(),
                    span: span.clone(),
                },
                params,
                variadic,
                body,
            },
        );
        Ok(())
    }

    pub(crate) fn handle_include(
        &mut self,
        current_file: &str,
        span: &Range<usize>,
        rest: &str,
        depth: usize,
    ) -> DiagnosticResult<()> {
        let trimmed = rest.trim();
        let (is_angle, target) = if let Some(inner) =
            trimmed.strip_prefix('"').and_then(|s| s.split('"').next())
        {
            (false, inner)
        } else if let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.split('>').next()) {
            (true, inner)
        } else {
            return Err(pp_err(
                current_file,
                span.clone(),
                "E-PP-DIRECTIVE",
                format!("invalid #include syntax: {trimmed}"),
            ));
        };

        if is_angle && utiny_stdlib::is_unsupported_host_c_header(target) {
            return Err(utiny_frontend_spi::unsupported_feature(
                current_file,
                span.clone(),
                "stdlib.host_excluded",
                &format!("host-dependent C header <{target}> is outside deterministic VM scope"),
                "use deterministic virtual C11 headers (<stddef.h>, <stdint.h>, <string.h>, <stdlib.h>, <math.h>, <stdio.h>)",
            ));
        }
        let resolved = self
            .resolve_header(current_file, target, is_angle)
            .ok_or_else(|| {
                pp_err(
                    current_file,
                    span.clone(),
                    "E-PP-INCLUDE-NOT-FOUND",
                    format!("header not found: {target}"),
                )
            })?;
        self.include_edges
            .insert((current_file.to_owned(), resolved.clone()));
        self.included_headers.insert(resolved.clone());
        if self.pragma_once.contains(&resolved) {
            return Ok(());
        }
        let content = self.headers[&resolved].clone();
        let start_out = self.output.len();
        self.process_file(&resolved, &content, depth + 1)?;
        let end_out = self.output.len();
        if depth == 0 && !is_angle && !resolved.starts_with('<') {
            self.direct_user_includes.push(DirectUserInclude {
                include_name: target.to_owned(),
                resolved_path: resolved,
                directive_span: span.clone(),
                expanded_range: start_out..end_out,
            });
        }
        Ok(())
    }

    pub(crate) fn resolve_header(
        &self,
        current_file: &str,
        target: &str,
        is_angle: bool,
    ) -> Option<String> {
        // 1. Relative to current file directory (for quoted includes)
        if !is_angle {
            if let Some(parent) = Path::new(current_file).parent() {
                let p = normalize_rel_path(&parent.join(target));
                if self.headers.contains_key(&p) {
                    return Some(p);
                }
            }
        }
        // 2. Configured -I include dirs
        for dir in self.include_dirs {
            let joined = if dir == "." || dir.is_empty() {
                Path::new(target).to_path_buf()
            } else {
                Path::new(dir).join(target)
            };
            let norm = normalize_rel_path(&joined);
            if self.headers.contains_key(&norm) {
                return Some(norm);
            }
        }
        // 3. Direct match (including virtual stdlib keys like `<stdint.h>` or `stdint.h`)
        let angle_key = format!("<{target}>");
        if self.headers.contains_key(&angle_key) {
            return Some(angle_key);
        }
        if self.headers.contains_key(target) {
            return Some(target.to_owned());
        }
        None
    }
}
