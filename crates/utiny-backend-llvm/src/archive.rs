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
            "ensure the compiler produced a valid ELF or Mach-O object",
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
    let is_wasm_target = default_target.is_some_and(TargetSpec::is_wasm);
    let mut summaries = Vec::with_capacity(members.len());
    let mut chosen_format: Option<ArchiveFormat> = None;
    for member in members {
        if member.name.is_empty() || member.name.contains('\0') || member.name.contains('\n') {
            return Err(backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!("invalid archive member name {:?}", member.name),
                "use non-empty plain file names without NUL or newline characters",
            ));
        }
        let (summary, fmt) = if is_wasm_target && member.bytes.starts_with(b"\0asm") {
            (
                ObjectSummary {
                    format: BinaryFormat::Wasm,
                    defined_globals: Vec::new(),
                    sections: Vec::new(),
                },
                ArchiveFormat::Gnu,
            )
        } else {
            let summary = inspect_object(member.bytes)?;
            let fmt = match summary.format {
                BinaryFormat::MachO => ArchiveFormat::Bsd,
                BinaryFormat::Elf => ArchiveFormat::Gnu,
                other => {
                    return Err(backend_codegen_error(
                        "E-NATIVE-LINKER-FAILED",
                        format!(
                            "unsupported object format {other:?} for static archive member `{}`",
                            member.name
                        ),
                        "archive only ELF or Mach-O object files (or Wasm modules for wasm32)",
                    ));
                }
            };
            (summary, fmt)
        };
        if let Some(prev) = chosen_format {
            if prev != fmt {
                return Err(backend_codegen_error(
                    "E-NATIVE-LINKER-FAILED",
                    format!(
                        "mixed object formats in static archive at member `{}`",
                        member.name
                    ),
                    "do not mix Mach-O and ELF objects in one archive",
                ));
            }
        } else {
            chosen_format = Some(fmt);
        }
        summaries.push(summary);
    }
    let format = chosen_format.expect("non-empty members resolved archive format");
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

fn checked_add(a: usize, b: usize, ctx: &str) -> DiagnosticResult<usize> {
    a.checked_add(b).ok_or_else(|| {
        backend_codegen_error(
            "E-NATIVE-LINKER-FAILED",
            format!("archive size overflow ({ctx})"),
            "split the library into smaller archives",
        )
    })
}

fn checked_mul(a: usize, b: usize, ctx: &str) -> DiagnosticResult<usize> {
    a.checked_mul(b).ok_or_else(|| {
        backend_codegen_error(
            "E-NATIVE-LINKER-FAILED",
            format!("archive size overflow ({ctx})"),
            "split the library into smaller archives",
        )
    })
}

fn build_gnu_archive(
    members: &[ArchiveMemberInput<'_>],
    summaries: &[ObjectSummary],
) -> DiagnosticResult<Vec<u8>> {
    let mut strtab = Vec::new();
    let mut header_names = Vec::with_capacity(members.len());
    for member in members {
        if member.name.contains('/') {
            return Err(backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "GNU archive member name `{}` cannot contain `/`",
                    member.name
                ),
                "use basename member names without path separators",
            ));
        }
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
        sym_strings_len = checked_add(
            sym_strings_len,
            checked_add(s.len(), 1, "GNU sym nul")?,
            "GNU sym strings",
        )?;
    }
    let sym_off_bytes = checked_mul(sym_names.len(), 4, "GNU sym offsets")?;
    let symtab_len = checked_add(
        checked_add(4, sym_off_bytes, "GNU symtab header")?,
        sym_strings_len,
        "GNU symtab len",
    )?;
    let symtab_padded = checked_add(symtab_len, symtab_len % 2, "GNU symtab pad")?;
    let strtab_total = if strtab.is_empty() {
        0
    } else {
        checked_add(
            60,
            checked_add(strtab.len(), strtab.len() % 2, "GNU strtab pad")?,
            "GNU strtab total",
        )?
    };

    let mut member_offsets = Vec::with_capacity(members.len());
    let mut cursor = checked_add(
        checked_add(MAGIC.len(), 60, "GNU magic+symhdr")?,
        checked_add(symtab_padded, strtab_total, "GNU sym+str")?,
        "GNU first member",
    )?;
    for member in members {
        member_offsets.push(u32::try_from(cursor).map_err(|_| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                "GNU archive exceeds 32-bit offset limit",
                "split the library into smaller archives",
            )
        })?);
        let padded = checked_add(member.bytes.len(), member.bytes.len() % 2, "GNU member pad")?;
        cursor = checked_add(
            cursor,
            checked_add(60, padded, "GNU member entry")?,
            "GNU cursor",
        )?;
    }

    let mut out = Vec::with_capacity(cursor);
    out.extend_from_slice(&MAGIC);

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

    let offsets_len_usize = checked_mul(entries.len(), 8, "BSD sym offsets")?;
    let offsets_size = u32::try_from(offsets_len_usize).map_err(|_| {
        backend_codegen_error("E-NATIVE-LINKER-FAILED", "BSD symtab offset overflow", "")
    })?;
    let names_size = u32::try_from(sym_strings.len()).map_err(|_| {
        backend_codegen_error("E-NATIVE-LINKER-FAILED", "BSD symtab names overflow", "")
    })?;

    const SYMDEF_NAME: &[u8] = b"__.SYMDEF SORTED";
    let symdef_body_len = checked_add(
        checked_add(
            checked_add(SYMDEF_NAME.len(), 4, "BSD symdef hdr")?,
            offsets_len_usize,
            "BSD symdef body",
        )?,
        checked_add(4, sym_strings.len(), "BSD symdef names")?,
        "BSD symdef total",
    )?;
    let symdef_padded = checked_add(symdef_body_len, symdef_body_len % 2, "BSD symdef pad")?;

    let mut encoded_members: Vec<(String, Vec<u8>)> = Vec::with_capacity(members.len());
    let mut member_offsets = Vec::with_capacity(members.len());
    let mut cursor = checked_add(
        checked_add(MAGIC.len(), 60, "BSD magic+symhdr")?,
        symdef_padded,
        "BSD first member",
    )?;
    for member in members {
        member_offsets.push(u32::try_from(cursor).map_err(|_| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                "BSD archive exceeds 32-bit offset limit",
                "split the library into smaller archives",
            )
        })?);
        let payload_start = checked_add(cursor, 60, "BSD header end")?;
        let needs_ext =
            member.name.len() > 16 || member.name.contains(' ') || payload_start % 8 != 0;
        if needs_ext {
            let mut ext_name = member.name.as_bytes().to_vec();
            ext_name.push(0);
            // Align the Mach-O member payload itself to an 8-byte archive offset for ld64.
            while checked_add(payload_start, ext_name.len(), "BSD ext name align")? % 8 != 0 {
                ext_name.push(0);
            }
            let ext_len = ext_name.len();
            let mut body =
                Vec::with_capacity(checked_add(ext_len, member.bytes.len(), "BSD body")?);
            body.extend_from_slice(&ext_name);
            body.extend_from_slice(member.bytes);
            let padded = checked_add(body.len(), body.len() % 2, "BSD member pad")?;
            cursor = checked_add(
                cursor,
                checked_add(60, padded, "BSD member entry")?,
                "BSD cursor",
            )?;
            encoded_members.push((format!("#1/{ext_len}"), body));
        } else {
            let body = member.bytes.to_vec();
            let padded = checked_add(body.len(), body.len() % 2, "BSD member pad")?;
            cursor = checked_add(
                cursor,
                checked_add(60, padded, "BSD member entry")?,
                "BSD cursor",
            )?;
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

#[cfg(test)]
mod tests {
    use object::archive::MAGIC;
    use object::write::{Object, Symbol, SymbolSection};
    use object::{
        Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
    };
    use utiny_abi::TargetSpec;

    use crate::archive::{
        ArchiveMemberInput, build_static_archive, inspect_object, read_archive_symbols,
        write_member,
    };

    fn build_obj(
        format: BinaryFormat,
        arch: Architecture,
        sym_name: &str,
        odd_data: bool,
    ) -> Vec<u8> {
        let mut obj = Object::new(format, arch, Endianness::Little);
        let text = obj.section_id(object::write::StandardSection::Text);
        let code = if odd_data {
            vec![0x90_u8; 5]
        } else {
            vec![0x90_u8; 8]
        };
        let offset = obj.append_section_data(text, &code, 1);
        obj.add_symbol(Symbol {
            name: b"src.c".to_vec(),
            value: 0,
            size: 0,
            kind: SymbolKind::File,
            scope: SymbolScope::Compilation,
            weak: false,
            section: SymbolSection::None,
            flags: SymbolFlags::None,
        });
        obj.add_symbol(Symbol {
            name: Vec::new(),
            value: 0,
            size: 0,
            kind: SymbolKind::Section,
            scope: SymbolScope::Compilation,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        obj.add_symbol(Symbol {
            name: sym_name.as_bytes().to_vec(),
            value: offset,
            size: code.len() as u64,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        let data_sec = obj.add_section(Vec::new(), b".utiny_t".to_vec(), SectionKind::Data);
        obj.append_section_data(data_sec, &[1, 2, 3], 1);
        obj.write().expect("write synthetic object")
    }

    #[test]
    fn test_v2_w5_5d_archive_01_gnu_bsd_wasm_and_errors() {
        let empty = build_static_archive(&[], None).expect("empty archive");
        assert_eq!(empty, MAGIC);

        let err = inspect_object(b"not-an-object").expect_err("malformed object must fail");
        assert_eq!(err.code, "E-NATIVE-LINKER-FAILED");

        let elf_a = build_obj(BinaryFormat::Elf, Architecture::X86_64, "sym_alpha", true);
        let elf_b = build_obj(BinaryFormat::Elf, Architecture::X86_64, "sym_beta", false);
        let summary = inspect_object(&elf_a).expect("inspect ELF");
        assert_eq!(summary.format, BinaryFormat::Elf);
        assert_eq!(summary.defined_globals, vec!["sym_alpha".to_owned()]);
        assert!(!summary.sections.is_empty());

        let long_elf_name = "very_long_archive_member_name_exceeding_sixteen_bytes.o";
        let gnu_ar = build_static_archive(
            &[
                ArchiveMemberInput {
                    name: "short.o",
                    bytes: &elf_a,
                },
                ArchiveMemberInput {
                    name: long_elf_name,
                    bytes: &elf_b,
                },
            ],
            None,
        )
        .expect("build GNU archive");
        let gnu_syms = read_archive_symbols(&gnu_ar).expect("read GNU archive symbols");
        assert_eq!(
            gnu_syms,
            vec![
                ("sym_alpha".to_owned(), "short.o".to_owned()),
                ("sym_beta".to_owned(), long_elf_name.to_owned()),
            ]
        );

        let slash_err = build_static_archive(
            &[ArchiveMemberInput {
                name: "sub/member.o",
                bytes: &elf_a,
            }],
            None,
        )
        .expect_err("GNU member with slash must fail");
        assert_eq!(slash_err.code, "E-NATIVE-LINKER-FAILED");

        for bad_name in ["", "bad\0name.o", "bad\nname.o"] {
            let bad = build_static_archive(
                &[ArchiveMemberInput {
                    name: bad_name,
                    bytes: &elf_a,
                }],
                None,
            )
            .expect_err("invalid member name must fail");
            assert_eq!(bad.code, "E-NATIVE-LINKER-FAILED");
        }

        let macho_a = build_obj(
            BinaryFormat::MachO,
            Architecture::Aarch64,
            "z_macho_sym",
            true,
        );
        let macho_b = build_obj(
            BinaryFormat::MachO,
            Architecture::Aarch64,
            "a_macho_sym",
            false,
        );
        let long_macho_name = "macho member with spaces and long name.o";
        let bsd_ar = build_static_archive(
            &[
                ArchiveMemberInput {
                    name: "m1.o",
                    bytes: &macho_a,
                },
                ArchiveMemberInput {
                    name: long_macho_name,
                    bytes: &macho_b,
                },
            ],
            None,
        )
        .expect("build BSD archive");
        let bsd_syms = read_archive_symbols(&bsd_ar).expect("read BSD archive symbols");
        assert_eq!(
            bsd_syms,
            vec![
                ("_a_macho_sym".to_owned(), long_macho_name.to_owned()),
                ("_z_macho_sym".to_owned(), "m1.o".to_owned()),
            ]
        );

        // Two 14-byte Mach-O symbols (_sym_align_aaa) + NUL = 30 -> pad to 32 bytes;
        // payload_start = 8 + 60 + 16 + 4 + 16 + 4 + 32 + 60 = 200 (0 mod 8).
        let macho_al1 = build_obj(
            BinaryFormat::MachO,
            Architecture::Aarch64,
            "sym_align_aaa",
            false,
        );
        let macho_al2 = build_obj(
            BinaryFormat::MachO,
            Architecture::Aarch64,
            "sym_align_bbb",
            false,
        );
        let bsd_aligned = build_static_archive(
            &[
                ArchiveMemberInput {
                    name: "s1.o",
                    bytes: &macho_al1,
                },
                ArchiveMemberInput {
                    name: "s2.o",
                    bytes: &macho_al2,
                },
            ],
            None,
        )
        .expect("build aligned BSD archive");
        let bsd_al_syms = read_archive_symbols(&bsd_aligned).expect("read aligned BSD symbols");
        assert_eq!(
            bsd_al_syms,
            vec![
                ("_sym_align_aaa".to_owned(), "s1.o".to_owned()),
                ("_sym_align_bbb".to_owned(), "s2.o".to_owned()),
            ]
        );

        let mixed = build_static_archive(
            &[
                ArchiveMemberInput {
                    name: "a.o",
                    bytes: &elf_a,
                },
                ArchiveMemberInput {
                    name: "b.o",
                    bytes: &macho_a,
                },
            ],
            None,
        )
        .expect_err("mixed ELF+Mach-O must fail");
        assert_eq!(mixed.code, "E-NATIVE-LINKER-FAILED");

        let wasm_bytes = b"\0asm\x01\x00\x00\x00";
        let wasm_ar = build_static_archive(
            &[ArchiveMemberInput {
                name: "mod.wasm",
                bytes: wasm_bytes,
            }],
            TargetSpec::from_triple("wasm32-unknown-unknown"),
        )
        .expect("build wasm archive");
        assert!(
            read_archive_symbols(&wasm_ar)
                .expect("read wasm syms")
                .is_empty()
        );

        let bad_ar = read_archive_symbols(b"not-an-archive").expect_err("bad archive must fail");
        assert_eq!(bad_ar.code, "E-NATIVE-LINKER-FAILED");

        let mut no_symtab = MAGIC.to_vec();
        write_member(&mut no_symtab, "plain.o/", &elf_a);
        assert!(
            read_archive_symbols(&no_symtab)
                .expect("archive without symtab")
                .is_empty()
        );

        let mut bad_offset_ar = MAGIC.to_vec();
        let mut symtab_body = Vec::new();
        symtab_body.extend_from_slice(&1_u32.to_be_bytes());
        symtab_body.extend_from_slice(&0x7fff_u32.to_be_bytes());
        symtab_body.extend_from_slice(b"ghost\0");
        write_member(&mut bad_offset_ar, "/", &symtab_body);
        let bad_off_err =
            read_archive_symbols(&bad_offset_ar).expect_err("bad member offset must fail");
        assert_eq!(bad_off_err.code, "E-NATIVE-LINKER-FAILED");

        let mut bad_symtab_ar = MAGIC.to_vec();
        write_member(&mut bad_symtab_ar, "/", &[0, 0, 0]);
        let bad_sym_err =
            read_archive_symbols(&bad_symtab_ar).expect_err("truncated symtab must fail");
        assert_eq!(bad_sym_err.code, "E-NATIVE-LINKER-FAILED");
    }
}
