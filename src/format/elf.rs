use std::fs;
use std::io;
use std::path::Path;

use super::{write_u16, write_u32, write_u64};

const VADDR_BASE: u64 = 0x0040_0000;
const BSS_VADDR: u64 = 0x0060_0000;
const ELF_HEADER_SIZE: u64 = 64;
const PHDR_SIZE: u64 = 56;
const CODE_OFFSET: u64 = 0xC0;

/// Emit a standalone Linux x86-64 ELF64 executable with zero external dependencies.
pub fn emit_elf64(code: &[u8], entry_offset: usize) -> Vec<u8> {
    emit_elf64_machine(code, entry_offset, 0x3E, &[], &[]) // EM_X86_64
}

/// Emit a standalone Linux AArch64 (ARM64) ELF64 executable with zero external dependencies.
pub fn emit_elf64_aarch64(code: &[u8], entry_offset: usize) -> Vec<u8> {
    emit_elf64_machine(code, entry_offset, 0xB7, &[], &[]) // EM_AARCH64
}

/// Emit a standalone Linux ELF64 executable with an optional `.symtab` / `.strtab`
/// and DWARF v4 `.debug_line` / `.debug_info` / `.debug_abbrev` tables so
/// `nm`, `objdump`, `addr2line`, `gdb`, and `perf` resolve Zev symbols and source lines.
pub fn emit_elf64_with_symbols(
    code: &[u8],
    entry_offset: usize,
    e_machine: u16,
    symbols: &[(String, u64, u64)],
    func_locs: &[(u64, u64, String, u32)],
) -> Vec<u8> {
    emit_elf64_machine(code, entry_offset, e_machine, symbols, func_locs)
}

fn push_uleb(buf: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        buf.push(b);
        if v == 0 {
            break;
        }
    }
}

fn push_sleb(buf: &mut Vec<u8>, mut v: i64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
        if !done {
            b |= 0x80;
        }
        buf.push(b);
        if done {
            break;
        }
    }
}

/// Build minimal DWARF v4 (`.debug_abbrev`, `.debug_info`, `.debug_line`) sections
/// mapping each Zev function's `[vaddr, vaddr + size)` range to `(file, line)`.
fn build_dwarf4_sections(
    text_vaddr: u64,
    text_size: u64,
    func_locs: &[(u64, u64, String, u32)],
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut files: Vec<String> = Vec::new();
    let mut file_map: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    let mut entries: Vec<(u64, u64, u64, u32)> = Vec::new(); // (off, size, file_idx, line)
    for (off, size, file, line) in func_locs {
        if *line == 0 || file.is_empty() {
            continue;
        }
        let idx = if let Some(&i) = file_map.get(file) {
            i
        } else {
            let i = (files.len() + 1) as u64;
            files.push(file.clone());
            file_map.insert(file.clone(), i);
            i
        };
        entries.push((*off, *size, idx, *line));
    }
    entries.sort_by_key(|(off, _, _, _)| *off);

    let root_name = files.first().map(|s| s.as_str()).unwrap_or("<zev>");

    // 1. .debug_abbrev: single DW_TAG_compile_unit (code = 1, DW_CHILDREN_no).
    let mut abbrev = Vec::new();
    push_uleb(&mut abbrev, 1); // abbrev code
    push_uleb(&mut abbrev, 0x11); // DW_TAG_compile_unit
    abbrev.push(0x00); // DW_CHILDREN_no
    abbrev.extend_from_slice(&[0x25, 0x08]); // DW_AT_producer, DW_FORM_string
    abbrev.extend_from_slice(&[0x13, 0x05]); // DW_AT_language, DW_FORM_data2
    abbrev.extend_from_slice(&[0x03, 0x08]); // DW_AT_name, DW_FORM_string
    abbrev.extend_from_slice(&[0x10, 0x17]); // DW_AT_stmt_list, DW_FORM_sec_offset
    abbrev.extend_from_slice(&[0x11, 0x01]); // DW_AT_low_pc, DW_FORM_addr
    abbrev.extend_from_slice(&[0x12, 0x07]); // DW_AT_high_pc, DW_FORM_data8 (relative length)
    abbrev.extend_from_slice(&[0x00, 0x00, 0x00]); // end attrs + end abbrev table

    // 2. .debug_info: DWARF v4 CU header + DIE.
    let mut cu_body = Vec::new();
    cu_body.extend_from_slice(&4u16.to_le_bytes()); // version = 4
    cu_body.extend_from_slice(&0u32.to_le_bytes()); // debug_abbrev_offset = 0
    cu_body.push(8); // address_size = 8
    push_uleb(&mut cu_body, 1); // abbrev code 1
    cu_body.extend_from_slice(b"zev\0"); // DW_AT_producer
    cu_body.extend_from_slice(&0x000Cu16.to_le_bytes()); // DW_LANG_C99
    cu_body.extend_from_slice(root_name.as_bytes());
    cu_body.push(0); // DW_AT_name NUL
    cu_body.extend_from_slice(&0u32.to_le_bytes()); // DW_AT_stmt_list = 0
    cu_body.extend_from_slice(&text_vaddr.to_le_bytes()); // DW_AT_low_pc
    cu_body.extend_from_slice(&text_size.to_le_bytes()); // DW_AT_high_pc (offset from low_pc)
    let mut info = Vec::with_capacity(4 + cu_body.len());
    info.extend_from_slice(&(cu_body.len() as u32).to_le_bytes());
    info.extend_from_slice(&cu_body);

    // 3. .debug_line: DWARF v4 line number program.
    let mut line_hdr = vec![
        1,            // minimum_instruction_length
        1,            // maximum_operations_per_instruction
        1,            // default_is_stmt
        (-5i8) as u8, // line_base
        14,           // line_range
        13,           // opcode_base
    ];
    line_hdr.extend_from_slice(&[0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1]); // std opcode lengths
    line_hdr.push(0); // empty include_directories
    for f in &files {
        line_hdr.extend_from_slice(f.as_bytes());
        line_hdr.push(0);
        line_hdr.push(0); // dir_idx = 0
        line_hdr.push(0); // mtime = 0
        line_hdr.push(0); // size = 0
    }
    line_hdr.push(0); // end file_names

    let mut prog = Vec::new();
    let mut cur_file: u64 = 1;
    let mut cur_line: i64 = 1;
    let mut max_end: u64 = text_vaddr;
    for (off, size, fidx, line) in &entries {
        let addr = text_vaddr + *off;
        let end_addr = addr + (*size).max(1);
        if end_addr > max_end {
            max_end = end_addr;
        }
        if *fidx != cur_file {
            prog.push(0x04); // DW_LNS_set_file
            push_uleb(&mut prog, *fidx);
            cur_file = *fidx;
        }
        let target_line = *line as i64;
        if target_line != cur_line {
            prog.push(0x03); // DW_LNS_advance_line
            push_sleb(&mut prog, target_line - cur_line);
            cur_line = target_line;
        }
        prog.extend_from_slice(&[0x00, 9, 0x02]); // DW_LNE_set_address
        prog.extend_from_slice(&addr.to_le_bytes());
        prog.push(0x01); // DW_LNS_copy
    }
    if !entries.is_empty() {
        let seq_end = max_end.max(text_vaddr + text_size);
        prog.extend_from_slice(&[0x00, 9, 0x02]); // DW_LNE_set_address
        prog.extend_from_slice(&seq_end.to_le_bytes());
        prog.extend_from_slice(&[0x00, 1, 0x01]); // DW_LNE_end_sequence
    }

    let mut line_body = Vec::new();
    line_body.extend_from_slice(&4u16.to_le_bytes()); // version = 4
    line_body.extend_from_slice(&(line_hdr.len() as u32).to_le_bytes()); // header_length
    line_body.extend_from_slice(&line_hdr);
    line_body.extend_from_slice(&prog);

    let mut line_sec = Vec::with_capacity(4 + line_body.len());
    line_sec.extend_from_slice(&(line_body.len() as u32).to_le_bytes());
    line_sec.extend_from_slice(&line_body);

    (abbrev, info, line_sec)
}

fn push_cstr(tab: &mut Vec<u8>, s: &str) -> u32 {
    let off = tab.len() as u32;
    tab.extend_from_slice(s.as_bytes());
    tab.push(0);
    off
}

fn emit_elf64_sym(buf: &mut Vec<u8>, name: u32, info: u8, shndx: u16, value: u64, size: u64) {
    buf.extend_from_slice(&name.to_le_bytes());
    buf.push(info);
    buf.push(0); // st_other
    buf.extend_from_slice(&shndx.to_le_bytes());
    buf.extend_from_slice(&value.to_le_bytes());
    buf.extend_from_slice(&size.to_le_bytes());
}

#[allow(clippy::too_many_arguments)]
fn emit_elf64_shdr(
    buf: &mut Vec<u8>,
    name: u32,
    sh_type: u32,
    flags: u64,
    addr: u64,
    offset: u64,
    size: u64,
    link: u32,
    info: u32,
    addralign: u64,
    entsize: u64,
) {
    buf.extend_from_slice(&name.to_le_bytes());
    buf.extend_from_slice(&sh_type.to_le_bytes());
    buf.extend_from_slice(&flags.to_le_bytes());
    buf.extend_from_slice(&addr.to_le_bytes());
    buf.extend_from_slice(&offset.to_le_bytes());
    buf.extend_from_slice(&size.to_le_bytes());
    buf.extend_from_slice(&link.to_le_bytes());
    buf.extend_from_slice(&info.to_le_bytes());
    buf.extend_from_slice(&addralign.to_le_bytes());
    buf.extend_from_slice(&entsize.to_le_bytes());
}

fn emit_elf64_machine(
    code: &[u8],
    entry_offset: usize,
    e_machine: u16,
    symbols: &[(String, u64, u64)],
    func_locs: &[(u64, u64, String, u32)],
) -> Vec<u8> {
    let total_file_size = CODE_OFFSET + code.len() as u64;
    let entry_vaddr = VADDR_BASE + CODE_OFFSET + entry_offset as u64;

    let mut buf = vec![0u8; CODE_OFFSET as usize];

    // ELF64 header (64 bytes)
    buf[0..4].copy_from_slice(b"\x7FELF");
    buf[4] = 2; // EI_CLASS: 64-bit
    buf[5] = 1; // EI_DATA: little-endian
    buf[6] = 1; // EI_VERSION: current
    buf[7] = 0; // EI_OSABI: System V
    write_u16(&mut buf, 16, 2); // e_type: ET_EXEC
    write_u16(&mut buf, 18, e_machine); // e_machine
    write_u32(&mut buf, 20, 1); // e_version: EV_CURRENT
    write_u64(&mut buf, 24, entry_vaddr); // e_entry
    write_u64(&mut buf, 32, ELF_HEADER_SIZE); // e_phoff
    write_u64(&mut buf, 40, 0); // e_shoff
    write_u32(&mut buf, 48, 0); // e_flags
    write_u16(&mut buf, 52, ELF_HEADER_SIZE as u16); // e_ehsize
    write_u16(&mut buf, 54, PHDR_SIZE as u16); // e_phentsize
    write_u16(&mut buf, 56, 2); // e_phnum: 2 PT_LOAD segments (RX code+rodata, RW bss)
    write_u16(&mut buf, 58, 0); // e_shentsize
    write_u16(&mut buf, 60, 0); // e_shnum
    write_u16(&mut buf, 62, 0); // e_shstrndx

    // Program Header 0: PT_LOAD (PF_R | PF_X) covering headers + code
    let ph = ELF_HEADER_SIZE as usize;
    write_u32(&mut buf, ph, 1); // p_type: PT_LOAD
    write_u32(&mut buf, ph + 4, 5); // p_flags: PF_R | PF_X
    write_u64(&mut buf, ph + 8, 0); // p_offset
    write_u64(&mut buf, ph + 16, VADDR_BASE); // p_vaddr
    write_u64(&mut buf, ph + 24, VADDR_BASE); // p_paddr
    write_u64(&mut buf, ph + 32, total_file_size); // p_filesz
    write_u64(&mut buf, ph + 40, total_file_size); // p_memsz
    write_u64(&mut buf, ph + 48, 0x1000); // p_align

    // Program Header 1: PT_LOAD (PF_R | PF_W) zero-filled .bss (argc/argv storage)
    let ph1 = (ELF_HEADER_SIZE + PHDR_SIZE) as usize;
    write_u32(&mut buf, ph1, 1); // p_type: PT_LOAD
    write_u32(&mut buf, ph1 + 4, 6); // p_flags: PF_R | PF_W
    write_u64(&mut buf, ph1 + 8, 0); // p_offset
    write_u64(&mut buf, ph1 + 16, BSS_VADDR); // p_vaddr
    write_u64(&mut buf, ph1 + 24, BSS_VADDR); // p_paddr
    write_u64(&mut buf, ph1 + 32, 0); // p_filesz (zero-filled BSS)
    write_u64(&mut buf, ph1 + 40, 0x1000); // p_memsz (4 KiB page)
    write_u64(&mut buf, ph1 + 48, 0x1000); // p_align

    buf.extend_from_slice(code);

    if !symbols.is_empty() {
        let mut shstrtab = vec![0u8];
        let sh_text = push_cstr(&mut shstrtab, ".text");
        let sh_symtab = push_cstr(&mut shstrtab, ".symtab");
        let sh_strtab = push_cstr(&mut shstrtab, ".strtab");
        let sh_dabbrev = push_cstr(&mut shstrtab, ".debug_abbrev");
        let sh_dinfo = push_cstr(&mut shstrtab, ".debug_info");
        let sh_dline = push_cstr(&mut shstrtab, ".debug_line");
        let sh_shstrtab = push_cstr(&mut shstrtab, ".shstrtab");

        let (dabbrev, dinfo, dline) =
            build_dwarf4_sections(VADDR_BASE + CODE_OFFSET, code.len() as u64, func_locs);

        let mut strtab = vec![0u8];
        let mut symtab = Vec::with_capacity((symbols.len() + 1) * 24);
        emit_elf64_sym(&mut symtab, 0, 0, 0, 0, 0); // STN_UNDEF
        for (name, off, size) in symbols {
            let noff = push_cstr(&mut strtab, name);
            emit_elf64_sym(
                &mut symtab,
                noff,
                (1 << 4) | 2,
                1,
                VADDR_BASE + CODE_OFFSET + *off,
                *size,
            );
        }

        while !buf.len().is_multiple_of(8) {
            buf.push(0);
        }
        let symtab_off = buf.len() as u64;
        let symtab_size = symtab.len() as u64;
        buf.extend_from_slice(&symtab);

        let strtab_off = buf.len() as u64;
        let strtab_size = strtab.len() as u64;
        buf.extend_from_slice(&strtab);

        let dabbrev_off = buf.len() as u64;
        let dabbrev_size = dabbrev.len() as u64;
        buf.extend_from_slice(&dabbrev);

        let dinfo_off = buf.len() as u64;
        let dinfo_size = dinfo.len() as u64;
        buf.extend_from_slice(&dinfo);

        let dline_off = buf.len() as u64;
        let dline_size = dline.len() as u64;
        buf.extend_from_slice(&dline);

        let shstrtab_off = buf.len() as u64;
        let shstrtab_size = shstrtab.len() as u64;
        buf.extend_from_slice(&shstrtab);

        while !buf.len().is_multiple_of(8) {
            buf.push(0);
        }
        let shoff = buf.len() as u64;
        // 0: NULL
        emit_elf64_shdr(&mut buf, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // 1: .text
        emit_elf64_shdr(
            &mut buf,
            sh_text,
            1,
            0x2 | 0x4,
            VADDR_BASE + CODE_OFFSET,
            CODE_OFFSET,
            code.len() as u64,
            0,
            0,
            16,
            0,
        );
        // 2: .symtab (link=3 .strtab, info=1 first global)
        emit_elf64_shdr(
            &mut buf,
            sh_symtab,
            2,
            0,
            0,
            symtab_off,
            symtab_size,
            3,
            1,
            8,
            24,
        );
        // 3: .strtab
        emit_elf64_shdr(
            &mut buf,
            sh_strtab,
            3,
            0,
            0,
            strtab_off,
            strtab_size,
            0,
            0,
            1,
            0,
        );
        // 4: .debug_abbrev
        emit_elf64_shdr(
            &mut buf,
            sh_dabbrev,
            1,
            0,
            0,
            dabbrev_off,
            dabbrev_size,
            0,
            0,
            1,
            0,
        );
        // 5: .debug_info
        emit_elf64_shdr(
            &mut buf, sh_dinfo, 1, 0, 0, dinfo_off, dinfo_size, 0, 0, 1, 0,
        );
        // 6: .debug_line
        emit_elf64_shdr(
            &mut buf, sh_dline, 1, 0, 0, dline_off, dline_size, 0, 0, 1, 0,
        );
        // 7: .shstrtab
        emit_elf64_shdr(
            &mut buf,
            sh_shstrtab,
            3,
            0,
            0,
            shstrtab_off,
            shstrtab_size,
            0,
            0,
            1,
            0,
        );

        write_u64(&mut buf, 40, shoff); // e_shoff
        write_u16(&mut buf, 58, 64); // e_shentsize
        write_u16(&mut buf, 60, 8); // e_shnum
        write_u16(&mut buf, 62, 7); // e_shstrndx
    }
    buf
}

pub fn write_executable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}
