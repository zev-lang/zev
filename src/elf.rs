use std::fs;
use std::io;
use std::path::Path;

const VADDR_BASE: u64 = 0x0040_0000;
const BSS_VADDR: u64 = 0x0060_0000;
const ELF_HEADER_SIZE: u64 = 64;
const PHDR_SIZE: u64 = 56;
const CODE_OFFSET: u64 = 0x1000;

/// Emit a standalone Linux x86-64 ELF64 executable with zero external dependencies.
pub fn emit_elf64(code: &[u8], entry_offset: usize) -> Vec<u8> {
    emit_elf64_machine(code, entry_offset, 0x3E) // EM_X86_64
}

/// Emit a standalone Linux AArch64 (ARM64) ELF64 executable with zero external dependencies.
pub fn emit_elf64_aarch64(code: &[u8], entry_offset: usize) -> Vec<u8> {
    emit_elf64_machine(code, entry_offset, 0xB7) // EM_AARCH64
}

fn emit_elf64_machine(code: &[u8], entry_offset: usize, e_machine: u16) -> Vec<u8> {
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

fn write_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn write_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn write_u64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}
