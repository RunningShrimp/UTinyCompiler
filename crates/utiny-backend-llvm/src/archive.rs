//! Deterministic static archive writer/reader with GNU `/` and BSD `__.SYMDEF SORTED`
//! symbol tables powered by `object`.

use std::collections::BTreeSet;

use object::archive::{MAGIC, TERMINATOR};
use object::read::archive::ArchiveFile;
use object::{BinaryFormat, File, Object, ObjectSection, ObjectSymbol, SymbolKind};
use utiny_abi::TargetSpec;
use utiny_base::diagnostic::DiagnosticResult;

use crate::spi::backend_codegen_error;

/// Archive symbol table convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Gnu,
    Bsd,
}

/// Input object file placed into a static archive.
#[derive(Debug, Clone, Copy)]
pub struct ArchiveMemberInput<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
}

/// Summary extracted from a parsed relocatable object file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectSummary {
    pub format: BinaryFormat,
    pub defined_globals: Vec<String>,
    pub sections: Vec<String>,
}

/// Inspects a relocatable object file's binary format, defined globals, and sections.
pub fn inspect_object(bytes: &[u8]) -> DiagnosticResult<ObjectSummary> {
    let file = File::parse(bytes).map_err(|e| {
        backend_codegen_error(
            "E-NATIVE-LINKER-FAILED",
            format!("failed to parse relocatable object: {e}"),
            "ensure the compiler produced a valid ELF/Mach-O/COFF object",
        )
    })?;
    let mut globals = BTreeSet::new();
    for sym in file.symbols() {
        if !sym.is_definition() || !sym.is_global() {
            continue;
        }
        if matches!(sym.kind(), SymbolKind::File | SymbolKind::Section) {
            continue;
        }
        if let Ok(name) = sym.name() {
            if !name.is_empty() {
                globals.insert(name.to_owned());
            }
        }
    }
    let sections = file
        .sections()
        .filter_map(|sec| sec.name().ok().map(str::to_owned))
        .filter(|name| !name.is_empty())
        .collect();
    Ok(ObjectSummary {
        format: file.format(),
        defined_globals: globals.into_iter().collect(),
        sections,
    })
}

/// Builds a deterministic static archive (`.a`) with a valid symbol table.
pub fn build_static_archive(
    members: &[ArchiveMemberInput<'_>],
    default_target: Option<TargetSpec>,
) -> DiagnosticResult<Vec<u8>> {
    if members.is_empty() {
        return Ok(MAGIC.to_vec());
    }
    let mut summaries = Vec::with_capacity(members.len());
    let mut chosen_format: Option<ArchiveFormat> = None;
    for member in members {
        let summary = inspect_object(member.bytes)?;
        let fmt = match summary.format {
            BinaryFormat::MachO => ArchiveFormat::Bsd,
            BinaryFormat::Elf | BinaryFormat::Coff => ArchiveFormat::Gnu,
            other => {
                return Err(backend_codegen_error(
                    "E-NATIVE-LINKER-FAILED",
                    format!(
                        "unsupported object format {other:?} for static archive member `{}`",
                        member.name
                    ),
                    "archive only ELF, Mach-O, or COFF object files",
                ));
            }
        };
        if let Some(prev) = chosen_format {
            if prev != fmt {
                return Err(backend_codegen_error(
                    "E-NATIVE-LINKER-FAILED",
                    format!(
                        "mixed object formats in static archive at member `{}`",
                        member.name
                    ),
                    "do not mix Mach-O and ELF/COFF objects in one archive",
                ));
            }
        } else {
            chosen_format = Some(fmt);
        }
        summaries.push(summary);
    }
    let format = chosen_format.unwrap_or_else(|| {
        if default_target.is_some_and(TargetSpec::is_apple) {
            ArchiveFormat::Bsd
        } else {
            ArchiveFormat::Gnu
        }
    });
    match format {
        ArchiveFormat::Gnu => build_gnu_archive(members, &summaries),
        ArchiveFormat::Bsd => build_bsd_archive(members, &summaries),
    }
}

/// Reads all `(symbol_name, member_name)` pairs from an archive's symbol table.
pub fn read_archive_symbols(bytes: &[u8]) -> DiagnosticResult<Vec<(String, String)>> {
    let archive = ArchiveFile::parse(bytes).map_err(|e| {
        backend_codegen_error(
            "E-NATIVE-LINKER-FAILED",
            format!("failed to parse static archive: {e}"),
            "ensure the archive was written in GNU or BSD ar format",
        )
    })?;
    let sym_iter = archive.symbols().map_err(|e| {
        backend_codegen_error(
            "E-NATIVE-LINKER-FAILED",
            format!("failed to read static archive symbol table: {e}"),
            "rebuild the static archive with a valid symbol index",
        )
    })?;
    let Some(syms) = sym_iter else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in syms {
        let sym = entry.map_err(|e| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!("corrupt static archive symbol entry: {e}"),
                "rebuild the static archive",
            )
        })?;
        let member = archive.member(sym.offset()).map_err(|e| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!("invalid archive member offset: {e}"),
                "rebuild the static archive",
            )
        })?;
        let sym_name = String::from_utf8_lossy(sym.name()).into_owned();
        let member_name = member
            .decoded_name()
            .map(|c| c.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(member.name()).into_owned());
        out.push((sym_name, member_name));
    }
    Ok(out)
}

fn build_gnu_archive(
    members: &[ArchiveMemberInput<'_>],
    summaries: &[ObjectSummary],
) -> DiagnosticResult<Vec<u8>> {
    let mut strtab = Vec::new();
    let mut header_names = Vec::with_capacity(members.len());
    for member in members {
        let with_slash = format!("{}/", member.name);
        if with_slash.len() <= 16 {
            header_names.push(with_slash);
        } else {
            let offset = strtab.len();
            strtab.extend_from_slice(member.name.as_bytes());
            strtab.extend_from_slice(b"/\n");
            header_names.push(format!("/{offset}"));
        }
    }

    let mut sym_names = Vec::new();
    let mut sym_member_idx = Vec::new();
    for (idx, summary) in summaries.iter().enumerate() {
        for sym in &summary.defined_globals {
            sym_names.push(sym.as_str());
            sym_member_idx.push(idx);
        }
    }

    let sym_count = u32::try_from(sym_names.len()).map_err(|_| {
        backend_codegen_error(
            "E-NATIVE-LINKER-FAILED",
            "archive symbol count overflow",
            "",
        )
    })?;
    let mut sym_strings_len = 0_usize;
    for s in &sym_names {
        sym_strings_len += s.len() + 1;
    }
    let symtab_len = 4 + sym_names.len() * 4 + sym_strings_len;
    let symtab_padded = symtab_len + (symtab_len % 2);
    let strtab_total = if strtab.is_empty() {
        0
    } else {
        60 + strtab.len() + (strtab.len() % 2)
    };

    let mut member_offsets = Vec::with_capacity(members.len());
    let mut cursor = MAGIC.len() + 60 + symtab_padded + strtab_total;
    for member in members {
        member_offsets.push(u32::try_from(cursor).map_err(|_| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                "GNU archive exceeds 32-bit offset limit",
                "split the library into smaller archives",
            )
        })?);
        cursor += 60 + member.bytes.len() + (member.bytes.len() % 2);
    }

    let mut out = Vec::with_capacity(cursor);
    out.extend_from_slice(&MAGIC);

    // GNU symbol table member "/".
    let mut symtab_body = Vec::with_capacity(symtab_len);
    symtab_body.extend_from_slice(&sym_count.to_be_bytes());
    for idx in sym_member_idx {
        symtab_body.extend_from_slice(&member_offsets[idx].to_be_bytes());
    }
    for s in sym_names {
        symtab_body.extend_from_slice(s.as_bytes());
        symtab_body.push(0);
    }
    write_member(&mut out, "/", &symtab_body);

    // Optional GNU extended filename table "//".
    if !strtab.is_empty() {
        write_member(&mut out, "//", &strtab);
    }

    for (member, hdr_name) in members.iter().zip(header_names.iter()) {
        write_member(&mut out, hdr_name, member.bytes);
    }
    Ok(out)
}

fn build_bsd_archive(
    members: &[ArchiveMemberInput<'_>],
    summaries: &[ObjectSummary],
) -> DiagnosticResult<Vec<u8>> {
    let mut entries: Vec<(&str, usize)> = Vec::new();
    for (idx, summary) in summaries.iter().enumerate() {
        for sym in &summary.defined_globals {
            entries.push((sym.as_str(), idx));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(&b.1)));

    let mut sym_strings = Vec::new();
    let mut strx_list = Vec::with_capacity(entries.len());
    for (name, _) in &entries {
        let strx = u32::try_from(sym_strings.len()).map_err(|_| {
            backend_codegen_error("E-NATIVE-LINKER-FAILED", "BSD symtab string overflow", "")
        })?;
        sym_strings.extend_from_slice(name.as_bytes());
        sym_strings.push(0);
        strx_list.push(strx);
    }
    while sym_strings.len() % 4 != 0 {
        sym_strings.push(0);
    }

    let offsets_size = u32::try_from(entries.len() * 8).map_err(|_| {
        backend_codegen_error("E-NATIVE-LINKER-FAILED", "BSD symtab offset overflow", "")
    })?;
    let names_size = u32::try_from(sym_strings.len()).map_err(|_| {
        backend_codegen_error("E-NATIVE-LINKER-FAILED", "BSD symtab names overflow", "")
    })?;

    const SYMDEF_NAME: &[u8] = b"__.SYMDEF SORTED";
    let symdef_body_len = SYMDEF_NAME.len() + 4 + (offsets_size as usize) + 4 + sym_strings.len();
    let symdef_padded = symdef_body_len + (symdef_body_len % 2);

    let mut encoded_members: Vec<(String, Vec<u8>)> = Vec::with_capacity(members.len());
    let mut member_offsets = Vec::with_capacity(members.len());
    let mut cursor = MAGIC.len() + 60 + symdef_padded;
    for member in members {
        member_offsets.push(u32::try_from(cursor).map_err(|_| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                "BSD archive exceeds 32-bit offset limit",
                "split the library into smaller archives",
            )
        })?);
        let needs_ext = member.name.len() > 16 || member.name.contains(' ');
        if needs_ext {
            let mut ext_name = member.name.as_bytes().to_vec();
            while ext_name.len() % 8 != 0 {
                ext_name.push(0);
            }
            let ext_len = ext_name.len();
            let mut body = Vec::with_capacity(ext_len + member.bytes.len());
            body.extend_from_slice(&ext_name);
            body.extend_from_slice(member.bytes);
            cursor += 60 + body.len() + (body.len() % 2);
            encoded_members.push((format!("#1/{ext_len}"), body));
        } else {
            let body = member.bytes.to_vec();
            cursor += 60 + body.len() + (body.len() % 2);
            encoded_members.push((member.name.to_owned(), body));
        }
    }

    let mut out = Vec::with_capacity(cursor);
    out.extend_from_slice(&MAGIC);

    let mut symdef_body = Vec::with_capacity(symdef_body_len);
    symdef_body.extend_from_slice(SYMDEF_NAME);
    symdef_body.extend_from_slice(&offsets_size.to_le_bytes());
    for (strx, (_, member_idx)) in strx_list.into_iter().zip(entries) {
        symdef_body.extend_from_slice(&strx.to_le_bytes());
        symdef_body.extend_from_slice(&member_offsets[member_idx].to_le_bytes());
    }
    symdef_body.extend_from_slice(&names_size.to_le_bytes());
    symdef_body.extend_from_slice(&sym_strings);
    write_member(&mut out, "#1/16", &symdef_body);

    for (hdr_name, body) in encoded_members {
        write_member(&mut out, &hdr_name, &body);
    }
    Ok(out)
}

fn write_member(out: &mut Vec<u8>, name: &str, body: &[u8]) {
    let mut name_field = [b' '; 16];
    let nb = name.as_bytes();
    let copy_len = nb.len().min(16);
    name_field[..copy_len].copy_from_slice(&nb[..copy_len]);
    out.extend_from_slice(&name_field);
    out.extend_from_slice(format!("{:<12}", "0").as_bytes());
    out.extend_from_slice(format!("{:<6}", "0").as_bytes());
    out.extend_from_slice(format!("{:<6}", "0").as_bytes());
    out.extend_from_slice(format!("{:<8o}", 0o100644).as_bytes());
    out.extend_from_slice(format!("{:<10}", body.len()).as_bytes());
    out.extend_from_slice(&TERMINATOR);
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(b'\n');
    }
}
