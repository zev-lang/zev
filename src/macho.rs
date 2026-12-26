//! Minimal zero-dependency macOS Mach-O 64-bit (`MH_EXECUTE`) emitter.
//!
//! Emits a PIE Mach-O executable with `__PAGEZERO`, `__TEXT` (`__text`),
//! `__DATA` (zero-filled BSS page), `__LINKEDIT`, `LC_LOAD_DYLINKER`
//! (`/usr/lib/dyld`), `LC_MAIN`, `LC_BUILD_VERSION`, and `LC_LOAD_DYLIB`
//! (`/usr/lib/libSystem.B.dylib`). Zero libc calls are emitted in user code —
//! compiled programs execute direct kernel syscalls (`svc #0x80` / `syscall`).

pub const MACHO_TEXT_BASE: u64 = 0x0040_0000;
pub const MACHO_BSS_VADDR: u64 = 0x0060_0000;
pub const MACHO_CODE_OFFSET: u64 = 0x1000;

/// Apple Silicon (arm64) macOS requires 16 KiB page alignment and a 4 GiB __PAGEZERO.
pub const MACHO_ARM64_TEXT_BASE: u64 = 0x1_0000_0000;
pub const MACHO_ARM64_CODE_OFFSET: u64 = 0x4000;
const MACHO_ARM64_PAGE_ALIGN: u64 = 0x4000;

const MH_MAGIC_64: u32 = 0xFEED_FACF;
const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const CPU_SUBTYPE_X86_64_ALL: u32 = 3;
const CPU_TYPE_ARM64: u32 = 0x0100_000C;
const CPU_SUBTYPE_ARM64_ALL: u32 = 0;
const MH_EXECUTE: u32 = 2;
const MH_NOUNDEFS: u32 = 1;
const MH_DYLDLINK: u32 = 0x4;
const MH_TWOLEVEL: u32 = 0x80;
const MH_PIE: u32 = 0x0020_0000;

const LC_SEGMENT_64: u32 = 0x19;
const LC_LOAD_DYLIB: u32 = 0x0C;
const LC_LOAD_DYLINKER: u32 = 0x0E;
const LC_BUILD_VERSION: u32 = 0x32;
const LC_MAIN: u32 = 0x8000_0028;

const PLATFORM_MACOS: u32 = 1;
const MACOS_MIN_OS: u32 = 0x000B_0000; // 11.0.0

const VM_PROT_READ: u32 = 1;
const VM_PROT_WRITE: u32 = 2;
const VM_PROT_EXECUTE: u32 = 4;

const S_ATTR_PURE_INSTRUCTIONS: u32 = 0x8000_0000;
const S_ATTR_SOME_INSTRUCTIONS: u32 = 0x0000_0400;

/// Emit a standalone macOS x86-64 Mach-O 64-bit executable.
pub fn emit_macho64(code: &[u8], entry_offset: usize) -> Vec<u8> {
    emit_macho64_arch(
        code,
        entry_offset,
        CPU_TYPE_X86_64,
        CPU_SUBTYPE_X86_64_ALL,
        MACHO_TEXT_BASE,
        MACHO_CODE_OFFSET,
        0x1000,
        MACHO_BSS_VADDR,
    )
}

/// Emit a standalone macOS Apple Silicon (ARM64) Mach-O 64-bit executable.
/// Uses a 4 GiB `__PAGEZERO`, `__TEXT` at `0x1_0000_0000`, and 16 KiB page alignment.
pub fn emit_macho64_arm64(code: &[u8], entry_offset: usize) -> Vec<u8> {
    let text_vm_size = align_up_u64(
        MACHO_ARM64_CODE_OFFSET + code.len() as u64,
        MACHO_ARM64_PAGE_ALIGN,
    );
    let bss_vaddr = MACHO_ARM64_TEXT_BASE + text_vm_size;
    emit_macho64_arch(
        code,
        entry_offset,
        CPU_TYPE_ARM64,
        CPU_SUBTYPE_ARM64_ALL,
        MACHO_ARM64_TEXT_BASE,
        MACHO_ARM64_CODE_OFFSET,
        MACHO_ARM64_PAGE_ALIGN,
        bss_vaddr,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_macho64_arch(
    code: &[u8],
    entry_offset: usize,
    cpu_type: u32,
    cpu_subtype: u32,
    text_base: u64,
    code_offset: u64,
    page_align: u64,
    bss_vaddr: u64,
) -> Vec<u8> {
    let text_file_size = align_up_u64(code_offset + code.len() as u64, page_align);
    let text_vm_size = text_file_size;
    let entry_off = code_offset + entry_offset as u64;

    // Load command sizes (all 8-byte aligned):
    // 0: LC_SEGMENT_64 __PAGEZERO (72)
    // 1: LC_SEGMENT_64 __TEXT (72) + section_64 __text (80) = 152
    // 2: LC_SEGMENT_64 __DATA (72)
    // 3: LC_SEGMENT_64 __LINKEDIT (72) — trailing segment required by codesign / dyld
    // 4: LC_LOAD_DYLINKER /usr/lib/dyld (32)
    // 5: LC_MAIN (24)
    // 6: LC_BUILD_VERSION (24)
    // 7: LC_LOAD_DYLIB /usr/lib/libSystem.B.dylib (56)
    let pagezero_cmd_sz: u32 = 72;
    let text_cmd_sz: u32 = 72 + 80;
    let data_cmd_sz: u32 = 72;
    let linkedit_cmd_sz: u32 = 72;
    let dylinker_cmd_sz: u32 = 32;
    let main_cmd_sz: u32 = 24;
    let build_ver_cmd_sz: u32 = 24;
    let dylib_cmd_sz: u32 = 56;
    let sizeofcmds: u32 = pagezero_cmd_sz
        + text_cmd_sz
        + data_cmd_sz
        + linkedit_cmd_sz
        + dylinker_cmd_sz
        + main_cmd_sz
        + build_ver_cmd_sz
        + dylib_cmd_sz;

    let mut buf = vec![0u8; code_offset as usize];

    // mach_header_64 (32 bytes)
    write_u32(&mut buf, 0, MH_MAGIC_64);
    write_u32(&mut buf, 4, cpu_type);
    write_u32(&mut buf, 8, cpu_subtype);
    write_u32(&mut buf, 12, MH_EXECUTE);
    write_u32(&mut buf, 16, 8); // ncmds
    write_u32(&mut buf, 20, sizeofcmds);
    write_u32(&mut buf, 24, MH_NOUNDEFS | MH_DYLDLINK | MH_TWOLEVEL | MH_PIE);
    write_u32(&mut buf, 28, 0); // reserved

    let mut off = 32usize;

    // LC_SEGMENT_64: __PAGEZERO (prot = 0, covers 0..text_base)
    write_segment_64(
        &mut buf,
        off,
        b"__PAGEZERO\0\0\0\0\0\0",
        0,
        text_base,
        0,
        0,
        0,
        0,
        0,
    );
    off += pagezero_cmd_sz as usize;

    // LC_SEGMENT_64: __TEXT (contains headers + __text)
    write_u32(&mut buf, off, LC_SEGMENT_64);
    write_u32(&mut buf, off + 4, text_cmd_sz);
    buf[off + 8..off + 24].copy_from_slice(b"__TEXT\0\0\0\0\0\0\0\0\0\0");
    write_u64(&mut buf, off + 24, text_base); // vmaddr
    write_u64(&mut buf, off + 32, text_vm_size); // vmsize
    write_u64(&mut buf, off + 40, 0); // fileoff
    write_u64(&mut buf, off + 48, text_file_size); // filesize
    write_u32(&mut buf, off + 56, VM_PROT_READ | VM_PROT_EXECUTE); // maxprot
    write_u32(&mut buf, off + 60, VM_PROT_READ | VM_PROT_EXECUTE); // initprot
    write_u32(&mut buf, off + 64, 1); // nsects
    write_u32(&mut buf, off + 68, 0); // flags

    // section_64: __text
    let s = off + 72;
    buf[s..s + 16].copy_from_slice(b"__text\0\0\0\0\0\0\0\0\0\0");
    buf[s + 16..s + 32].copy_from_slice(b"__TEXT\0\0\0\0\0\0\0\0\0\0");
    write_u64(&mut buf, s + 32, text_base + code_offset); // addr
    write_u64(&mut buf, s + 40, code.len() as u64); // size
    write_u32(&mut buf, s + 48, code_offset as u32); // offset
    write_u32(&mut buf, s + 52, 4); // align (2^4 = 16)
    write_u32(&mut buf, s + 56, 0); // reloff
    write_u32(&mut buf, s + 60, 0); // nreloc
    write_u32(
        &mut buf,
        s + 64,
        S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS,
    );
    off += text_cmd_sz as usize;

    // LC_SEGMENT_64: __DATA (zero-filled BSS page)
    write_segment_64(
        &mut buf,
        off,
        b"__DATA\0\0\0\0\0\0\0\0\0\0",
        bss_vaddr,
        page_align,
        0,
        0,
        VM_PROT_READ | VM_PROT_WRITE,
        VM_PROT_READ | VM_PROT_WRITE,
        0,
    );
    off += data_cmd_sz as usize;

    // LC_SEGMENT_64: __LINKEDIT (trailing segment required by macOS codesign)
    let linkedit_vmaddr = bss_vaddr + page_align;
    write_segment_64(
        &mut buf,
        off,
        b"__LINKEDIT\0\0\0\0\0\0",
        linkedit_vmaddr,
        page_align,
        text_file_size,
        0,
        VM_PROT_READ,
        VM_PROT_READ,
        0,
    );
    off += linkedit_cmd_sz as usize;

    // LC_LOAD_DYLINKER: /usr/lib/dyld (32 bytes)
    write_u32(&mut buf, off, LC_LOAD_DYLINKER);
    write_u32(&mut buf, off + 4, dylinker_cmd_sz);
    write_u32(&mut buf, off + 8, 12); // name offset
    buf[off + 12..off + 26].copy_from_slice(b"/usr/lib/dyld\0");
    off += dylinker_cmd_sz as usize;

    // LC_MAIN (24 bytes)
    write_u32(&mut buf, off, LC_MAIN);
    write_u32(&mut buf, off + 4, main_cmd_sz);
    write_u64(&mut buf, off + 8, entry_off);
    write_u64(&mut buf, off + 16, 0); // stacksize = default
    off += main_cmd_sz as usize;

    // LC_BUILD_VERSION (24 bytes)
    write_u32(&mut buf, off, LC_BUILD_VERSION);
    write_u32(&mut buf, off + 4, build_ver_cmd_sz);
    write_u32(&mut buf, off + 8, PLATFORM_MACOS);
    write_u32(&mut buf, off + 12, MACOS_MIN_OS);
    write_u32(&mut buf, off + 16, MACOS_MIN_OS);
    write_u32(&mut buf, off + 20, 0); // ntools
    off += build_ver_cmd_sz as usize;

    // LC_LOAD_DYLIB: /usr/lib/libSystem.B.dylib (56 bytes)
    write_u32(&mut buf, off, LC_LOAD_DYLIB);
    write_u32(&mut buf, off + 4, dylib_cmd_sz);
    write_u32(&mut buf, off + 8, 24); // dylib.name.offset
    write_u32(&mut buf, off + 12, 2); // timestamp
    write_u32(&mut buf, off + 16, 0x0001_0000); // current_version
    write_u32(&mut buf, off + 20, 0x0001_0000); // compatibility_version
    buf[off + 24..off + 51].copy_from_slice(b"/usr/lib/libSystem.B.dylib\0");

    buf.extend_from_slice(code);
    // Pad file out to page_align so filesize matches __TEXT segment exactly
    buf.resize(text_file_size as usize, 0);
    buf
}

#[allow(clippy::too_many_arguments)]
fn write_segment_64(
    buf: &mut [u8],
    off: usize,
    segname: &[u8; 16],
    vmaddr: u64,
    vmsize: u64,
    fileoff: u64,
    filesize: u64,
    maxprot: u32,
    initprot: u32,
    nsects: u32,
) {
    write_u32(buf, off, LC_SEGMENT_64);
    write_u32(buf, off + 4, 72);
    buf[off + 8..off + 24].copy_from_slice(segname);
    write_u64(buf, off + 24, vmaddr);
    write_u64(buf, off + 32, vmsize);
    write_u64(buf, off + 40, fileoff);
    write_u64(buf, off + 48, filesize);
    write_u32(buf, off + 56, maxprot);
    write_u32(buf, off + 60, initprot);
    write_u32(buf, off + 64, nsects);
    write_u32(buf, off + 68, 0);
}

fn align_up_u64(v: u64, align: u64) -> u64 {
    (v + align - 1) & !(align - 1)
}

fn write_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn write_u64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_valid_macho64_header() {
        let m = emit_macho64(&[0xC3], 0);
        assert_eq!(
            u32::from_le_bytes(m[0..4].try_into().unwrap()),
            MH_MAGIC_64
        );
        assert_eq!(
            u32::from_le_bytes(m[4..8].try_into().unwrap()),
            CPU_TYPE_X86_64
        );
        assert_eq!(
            u32::from_le_bytes(m[12..16].try_into().unwrap()),
            MH_EXECUTE
        );
        assert_eq!(u32::from_le_bytes(m[16..20].try_into().unwrap()), 8);
        assert_eq!(
            u32::from_le_bytes(m[24..28].try_into().unwrap()),
            MH_NOUNDEFS | MH_DYLDLINK | MH_TWOLEVEL | MH_PIE
        );
        assert_eq!(m[MACHO_CODE_OFFSET as usize], 0xC3);
    }
}
