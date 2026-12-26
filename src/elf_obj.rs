//! Minimal pure-Rust relocatable ELF64 (`ET_REL`) object writer for Linux x86-64.
//!
//! Emitted **only** when a Zev program declares `extern "C" fn` symbols (so zero-dependency
//! standalone ELF64 executables remain completely unchanged by default).

use std::collections::HashMap;

pub struct ObjReloc {
    pub offset: u64,
    pub sym_name: String,
    pub r_type: u32,
    pub addend: i64,
    pub is_rodata: bool,
}

pub struct ObjInput {
    pub text: Vec<u8>,
    pub rodata: Vec<u8>,
    pub main_offset: u64,
    pub extern_syms: Vec<String>,
    pub relocs: Vec<ObjReloc>,
}

const ET_REL: u16 = 1;
const EM_X86_64: u16 = 0x3E;
const SHT_PROGBITS: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const SHT_RELA: u32 = 4;
const SHF_ALLOC: u64 = 0x2;
const SHF_EXECINSTR: u64 = 0x4;

const STB_LOCAL: u8 = 0;
const STB_GLOBAL: u8 = 1;
const STT_NOTYPE: u8 = 0;
const STT_FUNC: u8 = 2;
const STT_SECTION: u8 = 3;

pub const R_X86_64_64: u32 = 1;
pub const R_X86_64_PLT32: u32 = 4;

fn align_up(n: usize, align: usize) -> usize {
    (n + align - 1) & !(align - 1)
}

fn push_str(tab: &mut Vec<u8>, s: &str) -> u32 {
    let off = tab.len() as u32;
    tab.extend_from_slice(s.as_bytes());
    tab.push(0);
    off
}

fn emit_sym(buf: &mut Vec<u8>, name: u32, info: u8, shndx: u16, value: u64, size: u64) {
    buf.extend_from_slice(&name.to_le_bytes());
    buf.push(info);
    buf.push(0); // st_other
    buf.extend_from_slice(&shndx.to_le_bytes());
    buf.extend_from_slice(&value.to_le_bytes());
    buf.extend_from_slice(&size.to_le_bytes());
}

#[allow(clippy::too_many_arguments)]
fn emit_shdr(
    buf: &mut Vec<u8>,
    name: u32,
    sh_type: u32,
    flags: u64,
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
    buf.extend_from_slice(&0u64.to_le_bytes()); // sh_addr
    buf.extend_from_slice(&offset.to_le_bytes());
    buf.extend_from_slice(&size.to_le_bytes());
    buf.extend_from_slice(&link.to_le_bytes());
    buf.extend_from_slice(&info.to_le_bytes());
    buf.extend_from_slice(&addralign.to_le_bytes());
    buf.extend_from_slice(&entsize.to_le_bytes());
}

pub fn emit_elf64_object(input: &ObjInput) -> Vec<u8> {
    let mut shstrtab = vec![0u8];
    let sh_text_name = push_str(&mut shstrtab, ".text");
    let sh_rodata_name = push_str(&mut shstrtab, ".rodata");
    let sh_rela_text_name = push_str(&mut shstrtab, ".rela.text");
    let sh_symtab_name = push_str(&mut shstrtab, ".symtab");
    let sh_strtab_name = push_str(&mut shstrtab, ".strtab");
    let sh_shstrtab_name = push_str(&mut shstrtab, ".shstrtab");

    let mut strtab = vec![0u8];
    let main_name_off = push_str(&mut strtab, "main");

    let mut symtab = Vec::new();
    // 0: STN_UNDEF
    emit_sym(&mut symtab, 0, 0, 0, 0, 0);
    // 1: .text section symbol
    emit_sym(&mut symtab, 0, (STB_LOCAL << 4) | STT_SECTION, 1, 0, 0);
    // 2: .rodata section symbol
    emit_sym(&mut symtab, 0, (STB_LOCAL << 4) | STT_SECTION, 2, 0, 0);

    let first_global: u32 = 3;
    // 3: global `main`
    emit_sym(
        &mut symtab,
        main_name_off,
        (STB_GLOBAL << 4) | STT_FUNC,
        1,
        input.main_offset,
        0,
    );

    let mut sym_indices: HashMap<&str, u32> = HashMap::new();
    let mut next_sym = 4u32;
    for name in &input.extern_syms {
        if sym_indices.contains_key(name.as_str()) {
            continue;
        }
        let off = push_str(&mut strtab, name);
        emit_sym(&mut symtab, off, (STB_GLOBAL << 4) | STT_NOTYPE, 0, 0, 0);
        sym_indices.insert(name.as_str(), next_sym);
        next_sym += 1;
    }

    let mut rela_text = Vec::with_capacity(input.relocs.len() * 24);
    for rel in &input.relocs {
        let sym_idx = if rel.is_rodata {
            2u32 // .rodata section symbol
        } else {
            *sym_indices
                .get(rel.sym_name.as_str())
                .expect("extern relocation symbol must be in symtab")
        };
        let r_info = ((sym_idx as u64) << 32) | (rel.r_type as u64);
        rela_text.extend_from_slice(&rel.offset.to_le_bytes());
        rela_text.extend_from_slice(&r_info.to_le_bytes());
        rela_text.extend_from_slice(&rel.addend.to_le_bytes());
    }

    // Compute section file offsets
    let mut out = vec![0u8; 64]; // reserve ELF64 header
    let text_off = align_up(out.len(), 16);
    out.resize(text_off, 0);
    out.extend_from_slice(&input.text);

    let rodata_off = align_up(out.len(), 8);
    out.resize(rodata_off, 0);
    out.extend_from_slice(&input.rodata);

    let rela_off = align_up(out.len(), 8);
    out.resize(rela_off, 0);
    out.extend_from_slice(&rela_text);

    let symtab_off = align_up(out.len(), 8);
    out.resize(symtab_off, 0);
    out.extend_from_slice(&symtab);

    let strtab_off = out.len();
    out.extend_from_slice(&strtab);

    let shstrtab_off = out.len();
    out.extend_from_slice(&shstrtab);

    let shoff = align_up(out.len(), 8);
    out.resize(shoff, 0);

    // 7 section headers (64 bytes each)
    emit_shdr(&mut out, 0, 0, 0, 0, 0, 0, 0, 0, 0); // 0: NULL
    emit_shdr(
        &mut out,
        sh_text_name,
        SHT_PROGBITS,
        SHF_ALLOC | SHF_EXECINSTR,
        text_off as u64,
        input.text.len() as u64,
        0,
        0,
        16,
        0,
    ); // 1: .text
    emit_shdr(
        &mut out,
        sh_rodata_name,
        SHT_PROGBITS,
        SHF_ALLOC,
        rodata_off as u64,
        input.rodata.len() as u64,
        0,
        0,
        8,
        0,
    ); // 2: .rodata
    emit_shdr(
        &mut out,
        sh_rela_text_name,
        SHT_RELA,
        0,
        rela_off as u64,
        rela_text.len() as u64,
        4, // .symtab
        1, // .text
        8,
        24,
    ); // 3: .rela.text
    emit_shdr(
        &mut out,
        sh_symtab_name,
        SHT_SYMTAB,
        0,
        symtab_off as u64,
        symtab.len() as u64,
        5, // .strtab
        first_global,
        8,
        24,
    ); // 4: .symtab
    emit_shdr(
        &mut out,
        sh_strtab_name,
        SHT_STRTAB,
        0,
        strtab_off as u64,
        strtab.len() as u64,
        0,
        0,
        1,
        0,
    ); // 5: .strtab
    emit_shdr(
        &mut out,
        sh_shstrtab_name,
        SHT_STRTAB,
        0,
        shstrtab_off as u64,
        shstrtab.len() as u64,
        0,
        0,
        1,
        0,
    ); // 6: .shstrtab

    // Write ELF64 header
    let mut hdr = [0u8; 64];
    hdr[0..4].copy_from_slice(b"\x7FELF");
    hdr[4] = 2; // EI_CLASS: 64-bit
    hdr[5] = 1; // EI_DATA: little-endian
    hdr[6] = 1; // EI_VERSION: current
    hdr[16..18].copy_from_slice(&ET_REL.to_le_bytes());
    hdr[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
    hdr[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version
    hdr[40..48].copy_from_slice(&(shoff as u64).to_le_bytes()); // e_shoff
    hdr[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    hdr[58..60].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
    hdr[60..62].copy_from_slice(&7u16.to_le_bytes()); // e_shnum
    hdr[62..64].copy_from_slice(&6u16.to_le_bytes()); // e_shstrndx
    out[0..64].copy_from_slice(&hdr);

    out
}
