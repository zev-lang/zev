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
    emit_elf64_machine(code, entry_offset, 0x3E, &[]) // EM_X86_64
}

/// Emit a standalone Linux AArch64 (ARM64) ELF64 executable with zero external dependencies.
pub fn emit_elf64_aarch64(code: &[u8], entry_offset: usize) -> Vec<u8> {
    emit_elf64_machine(code, entry_offset, 0xB7, &[]) // EM_AARCH64
}

/// Emit a standalone Linux ELF64 executable with an optional `.symtab` / `.strtab`
/// section table so `nm`, `objdump`, `gdb`, and `perf` resolve Zev function symbols.
pub fn emit_elf64_with_symbols(
    code: &[u8],
    entry_offset: usize,
    e_machine: u16,
    symbols: &[(String, u64, u64)],
) -> Vec<u8> {
    emit_elf64_machine(code, entry_offset, e_machine, symbols)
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
        let sh_shstrtab = push_cstr(&mut shstrtab, ".shstrtab");

        let mut strtab = vec![0u8];
        let mut symtab = Vec::with_capacity((symbols.len() + 1) * 24);
        emit_elf64_sym(&mut symtab, 0, 0, 0, 0, 0); // STN_UNDEF
        for (name, off, size) in symbols {
            let noff = push_cstr(&mut strtab, name);
            // STB_GLOBAL (1) << 4 | STT_FUNC (2), shndx = 1 (.text)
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

        let shstrtab_off = buf.len() as u64;
        let shstrtab_size = shstrtab.len() as u64;
        buf.extend_from_slice(&shstrtab);

        while !buf.len().is_multiple_of(8) {
            buf.push(0);
        }
        let shoff = buf.len() as u64;
        // 0: NULL
        emit_elf64_shdr(&mut buf, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // 1: .text (SHT_PROGBITS, SHF_ALLOC | SHF_EXECINSTR)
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
        // 2: .symtab (SHT_SYMTAB, link=3 (.strtab), info=1 (first global))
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
        // 3: .strtab (SHT_STRTAB)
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
        // 4: .shstrtab (SHT_STRTAB)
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
        write_u16(&mut buf, 60, 5); // e_shnum
        write_u16(&mut buf, 62, 4); // e_shstrndx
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
