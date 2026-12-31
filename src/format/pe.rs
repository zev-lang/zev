//! Minimal zero-dependency Windows x86-64 PE32+ (`.exe`) executable emitter.
//!
//! Produces a console-subsystem PE32+ binary importing only from `kernel32.dll`
//! (no C runtime, no libc, no external linker).

pub const PE_IMAGE_BASE: u64 = 0x0040_0000;
pub const PE_TEXT_RVA: u32 = 0x1000;
const PE_SECTION_ALIGN: u32 = 0x1000;
const PE_FILE_ALIGN: u32 = 0x200;
const PE_HEADERS_SIZE: u32 = 0x200;
const PE_DOS_LFANEW: u32 = 0x80;

/// Ordered list of `kernel32.dll` imports embedded in every generated PE32+ image.
pub const KERNEL32_IMPORTS: &[&str] = &[
    "ExitProcess",
    "GetStdHandle",
    "WriteFile",
    "VirtualAlloc",
    "VirtualFree",
    "CloseHandle",
    "CreateFileA",
    "ReadFile",
    "GetCommandLineA",
];

pub const IAT_EXIT_PROCESS: usize = 0;
pub const IAT_GET_STD_HANDLE: usize = 1;
pub const IAT_WRITE_FILE: usize = 2;
pub const IAT_VIRTUAL_ALLOC: usize = 3;
pub const IAT_VIRTUAL_FREE: usize = 4;
pub const IAT_CLOSE_HANDLE: usize = 5;
pub const IAT_CREATE_FILE_A: usize = 6;
pub const IAT_READ_FILE: usize = 7;
pub const IAT_GET_COMMAND_LINE_A: usize = 8;

fn align_up(v: usize, align: usize) -> usize {
    (v + align - 1) & !(align - 1)
}

fn align_up_u32(v: u32, align: u32) -> u32 {
    (v + align - 1) & !(align - 1)
}

/// RVA of the start of the `.rdata` section given the raw length of `.text`.
pub fn pe_rdata_rva(text_len: usize) -> u32 {
    align_up_u32(PE_TEXT_RVA + text_len.max(1) as u32, PE_SECTION_ALIGN)
}

/// Fixed virtual address of a `kernel32.dll` Import Address Table (IAT) slot.
/// Valid because `DllCharacteristics` leaves `DYNAMIC_BASE` disabled.
pub fn pe_iat_vaddr(text_len: usize, import_idx: usize) -> u64 {
    let rdata_rva = pe_rdata_rva(text_len);
    let table_len = ((KERNEL32_IMPORTS.len() + 1) * 8) as u32;
    let iat_rva = rdata_rva + 40 + table_len + (import_idx * 8) as u32;
    PE_IMAGE_BASE + iat_rva as u64
}

/// Fixed virtual address of the writable 4 KiB `.bss` page (used for `argc`/`argv`).
pub fn pe_bss_vaddr(text_len: usize) -> u64 {
    let rdata_rva = pe_rdata_rva(text_len);
    let rdata_len = build_rdata(rdata_rva).len() as u32;
    let bss_rva = rdata_rva + align_up_u32(rdata_len, PE_SECTION_ALIGN);
    PE_IMAGE_BASE + bss_rva as u64
}

/// Build a standalone Windows x86-64 PE32+ executable from raw `.text`+`.rodata` bytes.
pub fn emit_pe64(code: &[u8], entry_offset: usize) -> Vec<u8> {
    let text_vsize = code.len().max(1) as u32;
    let text_raw_size = align_up(code.len().max(1), PE_FILE_ALIGN as usize) as u32;
    let text_raw_ptr = PE_HEADERS_SIZE;

    let rdata_rva = pe_rdata_rva(code.len());
    let rdata_bytes = build_rdata(rdata_rva);
    let rdata_vsize = rdata_bytes.len() as u32;
    let rdata_raw_size = align_up(rdata_bytes.len(), PE_FILE_ALIGN as usize) as u32;
    let rdata_raw_ptr = text_raw_ptr + text_raw_size;

    let bss_rva = rdata_rva + align_up_u32(rdata_vsize, PE_SECTION_ALIGN);
    let bss_vsize: u32 = 0x1000;

    let table_len = ((KERNEL32_IMPORTS.len() + 1) * 8) as u32;
    let idt_rva = rdata_rva;
    let idt_size = 40u32;
    let iat_rva = rdata_rva + 40 + table_len;
    let iat_size = table_len;

    let size_of_image = bss_rva + bss_vsize;
    let entry_rva = PE_TEXT_RVA + entry_offset as u32;

    let total_size = (rdata_raw_ptr + rdata_raw_size) as usize;
    let mut buf = vec![0u8; total_size];

    // 1. DOS header (MZ)
    buf[0] = b'M';
    buf[1] = b'Z';
    write_u32(&mut buf, 0x3C, PE_DOS_LFANEW);

    // 2. PE signature ("PE\0\0")
    let pe = PE_DOS_LFANEW as usize;
    buf[pe..pe + 4].copy_from_slice(b"PE\0\0");

    // 3. COFF FileHeader (20 bytes at pe + 4)
    let coff = pe + 4;
    let opt_size: u16 = 240; // PE32+ Optional Header size
    write_u16(&mut buf, coff, 0x8664); // Machine: IMAGE_FILE_MACHINE_AMD64
    write_u16(&mut buf, coff + 2, 3); // NumberOfSections: .text, .rdata, .bss
    write_u16(&mut buf, coff + 16, opt_size); // SizeOfOptionalHeader
    write_u16(&mut buf, coff + 18, 0x0022); // EXECUTABLE_IMAGE | LARGE_ADDRESS_AWARE

    // 4. Optional Header PE32+ (240 bytes at coff + 20)
    let opt = coff + 20;
    write_u16(&mut buf, opt, 0x020B); // Magic: PE32+
    buf[opt + 2] = 14; // MajorLinkerVersion
    write_u32(&mut buf, opt + 4, text_raw_size); // SizeOfCode
    write_u32(&mut buf, opt + 8, rdata_raw_size); // SizeOfInitializedData
    write_u32(&mut buf, opt + 16, entry_rva); // AddressOfEntryPoint
    write_u32(&mut buf, opt + 20, PE_TEXT_RVA); // BaseOfCode
    write_u64(&mut buf, opt + 24, PE_IMAGE_BASE); // ImageBase
    write_u32(&mut buf, opt + 32, PE_SECTION_ALIGN); // SectionAlignment
    write_u32(&mut buf, opt + 36, PE_FILE_ALIGN); // FileAlignment
    write_u16(&mut buf, opt + 40, 6); // MajorOperatingSystemVersion
    write_u16(&mut buf, opt + 48, 6); // MajorSubsystemVersion
    write_u32(&mut buf, opt + 56, size_of_image); // SizeOfImage
    write_u32(&mut buf, opt + 60, PE_HEADERS_SIZE); // SizeOfHeaders
    write_u16(&mut buf, opt + 68, 3); // Subsystem: IMAGE_SUBSYSTEM_WINDOWS_CUI (console)
    write_u16(&mut buf, opt + 70, 0x0000); // DllCharacteristics (fixed base, no ASLR)
    write_u64(&mut buf, opt + 72, 0x10_0000); // SizeOfStackReserve (1 MiB)
    write_u64(&mut buf, opt + 80, 0x1_0000); // SizeOfStackCommit (64 KiB)
    write_u64(&mut buf, opt + 88, 0x10_0000); // SizeOfHeapReserve (1 MiB)
    write_u64(&mut buf, opt + 96, 0x1000); // SizeOfHeapCommit (4 KiB)
    write_u32(&mut buf, opt + 108, 16); // NumberOfRvaAndSizes

    // DataDirectory[1]: Import Table
    write_u32(&mut buf, opt + 112 + 8, idt_rva);
    write_u32(&mut buf, opt + 112 + 12, idt_size);
    // DataDirectory[12]: Import Address Table (IAT)
    write_u32(&mut buf, opt + 112 + 12 * 8, iat_rva);
    write_u32(&mut buf, opt + 112 + 12 * 8 + 4, iat_size);

    // 5. Section Headers (40 bytes each)
    let sh0 = opt + opt_size as usize;
    write_section_header(
        &mut buf,
        sh0,
        b".text\0\0\0",
        text_vsize,
        PE_TEXT_RVA,
        text_raw_size,
        text_raw_ptr,
        0x6000_0020, // CNT_CODE | MEM_EXECUTE | MEM_READ
    );

    let sh1 = sh0 + 40;
    write_section_header(
        &mut buf,
        sh1,
        b".rdata\0\0",
        rdata_vsize,
        rdata_rva,
        rdata_raw_size,
        rdata_raw_ptr,
        0x4000_0040, // CNT_INITIALIZED_DATA | MEM_READ
    );

    let sh2 = sh1 + 40;
    write_section_header(
        &mut buf,
        sh2,
        b".bss\0\0\0\0",
        bss_vsize,
        bss_rva,
        0,
        0,
        0xC000_0080, // CNT_UNINITIALIZED_DATA | MEM_READ | MEM_WRITE
    );

    // 6. Section payloads
    let tr = text_raw_ptr as usize;
    buf[tr..tr + code.len()].copy_from_slice(code);

    let rr = rdata_raw_ptr as usize;
    buf[rr..rr + rdata_bytes.len()].copy_from_slice(&rdata_bytes);

    buf
}

fn build_rdata(rdata_rva: u32) -> Vec<u8> {
    let n = KERNEL32_IMPORTS.len();
    let table_len = (n + 1) * 8;
    let ilt_off = 40usize;
    let iat_off = ilt_off + table_len;
    let mut out = vec![0u8; iat_off + table_len];

    // Hint/Name entries follow IAT
    let mut hint_rvas = Vec::with_capacity(n);
    for name in KERNEL32_IMPORTS {
        hint_rvas.push(rdata_rva + out.len() as u32);
        out.extend_from_slice(&0u16.to_le_bytes()); // Hint
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        if out.len() % 2 != 0 {
            out.push(0);
        }
    }

    // DLL name
    let dll_name_rva = rdata_rva + out.len() as u32;
    out.extend_from_slice(b"kernel32.dll\0");

    // Import Directory Table entry 0 (entry 1 is already all zeros)
    write_u32(&mut out, 0, rdata_rva + ilt_off as u32); // OriginalFirstThunk (ILT)
    write_u32(&mut out, 12, dll_name_rva); // Name
    write_u32(&mut out, 16, rdata_rva + iat_off as u32); // FirstThunk (IAT)

    // Populate ILT and IAT identically (loader overwrites IAT at runtime)
    for (i, &hrva) in hint_rvas.iter().enumerate() {
        write_u64(&mut out, ilt_off + i * 8, hrva as u64);
        write_u64(&mut out, iat_off + i * 8, hrva as u64);
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn write_section_header(
    buf: &mut [u8],
    off: usize,
    name: &[u8; 8],
    vsize: u32,
    rva: u32,
    raw_size: u32,
    raw_ptr: u32,
    characteristics: u32,
) {
    buf[off..off + 8].copy_from_slice(name);
    write_u32(buf, off + 8, vsize);
    write_u32(buf, off + 12, rva);
    write_u32(buf, off + 16, raw_size);
    write_u32(buf, off + 20, raw_ptr);
    write_u32(buf, off + 36, characteristics);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_valid_pe32_plus_headers() {
        let pe = emit_pe64(&[0xC3], 0);
        assert_eq!(&pe[0..2], b"MZ");
        let pe_off = u32::from_le_bytes(pe[0x3C..0x40].try_into().unwrap()) as usize;
        assert_eq!(&pe[pe_off..pe_off + 4], b"PE\0\0");
        // AMD64 machine
        assert_eq!(
            u16::from_le_bytes(pe[pe_off + 4..pe_off + 6].try_into().unwrap()),
            0x8664
        );
        // PE32+ magic
        assert_eq!(
            u16::from_le_bytes(pe[pe_off + 24..pe_off + 26].try_into().unwrap()),
            0x020B
        );
        // Contains kernel32.dll import name
        assert!(
            pe.windows(b"kernel32.dll".len())
                .any(|w| w == b"kernel32.dll")
        );
        assert!(
            pe.windows(b"ExitProcess".len())
                .any(|w| w == b"ExitProcess")
        );
    }
}
