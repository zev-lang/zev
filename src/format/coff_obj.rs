//! Minimal pure-Rust relocatable COFF (`IMAGE_FILE_MACHINE_AMD64`) object writer for Windows x86-64.
//!
//! Emitted **only** when a Zev program declares `extern "C" fn` symbols (so zero-dependency
//! standalone PE32+ executables remain completely unchanged by default).

use std::collections::HashMap;

pub use super::obj::ObjInput;

const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;

const IMAGE_SCN_CNT_CODE: u32 = 0x0000_0020;
const IMAGE_SCN_CNT_INITIALIZED_DATA: u32 = 0x0000_0040;
const IMAGE_SCN_ALIGN_8BYTES: u32 = 0x0040_0000;
const IMAGE_SCN_ALIGN_16BYTES: u32 = 0x0050_0000;
const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
const IMAGE_SCN_MEM_READ: u32 = 0x4000_0000;

const IMAGE_REL_AMD64_ADDR64: u16 = 0x0001;
const IMAGE_REL_AMD64_REL32: u16 = 0x0004;

const IMAGE_SYM_CLASS_EXTERNAL: u8 = 2;
const IMAGE_SYM_CLASS_STATIC: u8 = 3;
const IMAGE_SYM_DTYPE_FUNCTION: u16 = 0x0020;

fn align_up(n: usize, align: usize) -> usize {
    (n + align - 1) & !(align - 1)
}

fn push_coff_name(sym: &mut Vec<u8>, strtab: &mut Vec<u8>, name: &str) {
    let bytes = name.as_bytes();
    if bytes.len() <= 8 {
        let mut fixed = [0u8; 8];
        fixed[..bytes.len()].copy_from_slice(bytes);
        sym.extend_from_slice(&fixed);
    } else {
        let off = strtab.len() as u32;
        strtab.extend_from_slice(bytes);
        strtab.push(0);
        sym.extend_from_slice(&0u32.to_le_bytes());
        sym.extend_from_slice(&off.to_le_bytes());
    }
}

fn emit_coff_sym(
    sym: &mut Vec<u8>,
    strtab: &mut Vec<u8>,
    name: &str,
    value: u32,
    section_number: i16,
    sym_type: u16,
    storage_class: u8,
) {
    push_coff_name(sym, strtab, name);
    sym.extend_from_slice(&value.to_le_bytes());
    sym.extend_from_slice(&section_number.to_le_bytes());
    sym.extend_from_slice(&sym_type.to_le_bytes());
    sym.push(storage_class);
    sym.push(0); // NumberOfAuxSymbols
}

#[allow(clippy::too_many_arguments)]
fn emit_section_hdr(
    buf: &mut Vec<u8>,
    name: &[u8; 8],
    size_of_raw_data: u32,
    ptr_to_raw_data: u32,
    ptr_to_relocs: u32,
    num_relocs: u16,
    characteristics: u32,
) {
    buf.extend_from_slice(name);
    buf.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    buf.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    buf.extend_from_slice(&size_of_raw_data.to_le_bytes());
    buf.extend_from_slice(&ptr_to_raw_data.to_le_bytes());
    buf.extend_from_slice(&ptr_to_relocs.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    buf.extend_from_slice(&num_relocs.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    buf.extend_from_slice(&characteristics.to_le_bytes());
}

/// Emit a relocatable Windows x86-64 COFF (`.obj`) file.
pub fn emit_coff_x86_64_object(input: &ObjInput) -> Vec<u8> {
    let has_rodata = !input.rodata.is_empty();
    let num_sections: u16 = if has_rodata { 2 } else { 1 };

    let mut text = input.text.clone();
    // COFF string table starts with a 4-byte total-size field (filled in at the end).
    let mut strtab = vec![0u8; 4];
    let mut symtab = Vec::new();
    let mut next_sym: u32 = 0;

    // Section symbol: .text (section 1)
    emit_coff_sym(
        &mut symtab,
        &mut strtab,
        ".text",
        0,
        1,
        0,
        IMAGE_SYM_CLASS_STATIC,
    );
    next_sym += 1;

    // Optional section symbol: .rdata (section 2)
    let rdata_sym_idx = if has_rodata {
        let idx = next_sym;
        emit_coff_sym(
            &mut symtab,
            &mut strtab,
            ".rdata",
            0,
            2,
            0,
            IMAGE_SYM_CLASS_STATIC,
        );
        next_sym += 1;
        Some(idx)
    } else {
        None
    };

    // Defined global `main`
    emit_coff_sym(
        &mut symtab,
        &mut strtab,
        "main",
        input.main_offset as u32,
        1,
        IMAGE_SYM_DTYPE_FUNCTION,
        IMAGE_SYM_CLASS_EXTERNAL,
    );
    next_sym += 1;
    for (exp_name, exp_off) in &input.export_syms {
        if exp_name == "main" {
            continue;
        }
        emit_coff_sym(
            &mut symtab,
            &mut strtab,
            exp_name,
            *exp_off as u32,
            1,
            IMAGE_SYM_DTYPE_FUNCTION,
            IMAGE_SYM_CLASS_EXTERNAL,
        );
        next_sym += 1;
    }

    // Undefined external symbols
    let mut sym_indices: HashMap<&str, u32> = HashMap::new();
    for name in &input.extern_syms {
        if sym_indices.contains_key(name.as_str()) {
            continue;
        }
        emit_coff_sym(
            &mut symtab,
            &mut strtab,
            name,
            0,
            0,
            IMAGE_SYM_DTYPE_FUNCTION,
            IMAGE_SYM_CLASS_EXTERNAL,
        );
        sym_indices.insert(name.as_str(), next_sym);
        next_sym += 1;
    }
    let num_symbols = next_sym;

    // Build `.text` relocation table (10 bytes per IMAGE_RELOCATION).
    let mut reloc_buf = Vec::with_capacity(input.relocs.len() * 10);
    let mut num_relocs: u16 = 0;
    for rel in &input.relocs {
        if rel.is_rodata {
            if let Some(rsym) = rdata_sym_idx {
                let off = rel.offset as usize;
                let addend = rel.addend as u64;
                text[off..off + 8].copy_from_slice(&addend.to_le_bytes());
                reloc_buf.extend_from_slice(&(rel.offset as u32).to_le_bytes());
                reloc_buf.extend_from_slice(&rsym.to_le_bytes());
                reloc_buf.extend_from_slice(&IMAGE_REL_AMD64_ADDR64.to_le_bytes());
                num_relocs += 1;
            }
        } else {
            let sym_idx = *sym_indices
                .get(rel.sym_name.as_str())
                .expect("extern relocation symbol must be in symtab");
            reloc_buf.extend_from_slice(&(rel.offset as u32).to_le_bytes());
            reloc_buf.extend_from_slice(&sym_idx.to_le_bytes());
            reloc_buf.extend_from_slice(&IMAGE_REL_AMD64_REL32.to_le_bytes());
            num_relocs += 1;
        }
    }

    // Patch COFF string table length prefix.
    let strtab_len = strtab.len() as u32;
    strtab[0..4].copy_from_slice(&strtab_len.to_le_bytes());

    // Compute file layout.
    let headers_end = 20 + (num_sections as usize) * 40;
    let text_off = align_up(headers_end, 16);
    let rodata_off = align_up(text_off + text.len(), 8);
    let reloc_off = if has_rodata {
        rodata_off + input.rodata.len()
    } else {
        text_off + text.len()
    };
    let sym_off = reloc_off + reloc_buf.len();

    let mut out = Vec::with_capacity(sym_off + symtab.len() + strtab.len());

    // IMAGE_FILE_HEADER (20 bytes)
    out.extend_from_slice(&IMAGE_FILE_MACHINE_AMD64.to_le_bytes());
    out.extend_from_slice(&num_sections.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    out.extend_from_slice(&(sym_off as u32).to_le_bytes());
    out.extend_from_slice(&num_symbols.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    out.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // Section 1: .text
    emit_section_hdr(
        &mut out,
        b".text\0\0\0",
        text.len() as u32,
        text_off as u32,
        if num_relocs > 0 { reloc_off as u32 } else { 0 },
        num_relocs,
        IMAGE_SCN_CNT_CODE | IMAGE_SCN_ALIGN_16BYTES | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ,
    );

    // Section 2: .rdata (optional)
    if has_rodata {
        emit_section_hdr(
            &mut out,
            b".rdata\0\0",
            input.rodata.len() as u32,
            rodata_off as u32,
            0,
            0,
            IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_ALIGN_8BYTES | IMAGE_SCN_MEM_READ,
        );
    }

    // Raw payloads
    out.resize(text_off, 0);
    out.extend_from_slice(&text);
    if has_rodata {
        out.resize(rodata_off, 0);
        out.extend_from_slice(&input.rodata);
    }
    out.extend_from_slice(&reloc_buf);
    out.extend_from_slice(&symtab);
    out.extend_from_slice(&strtab);

    out
}
