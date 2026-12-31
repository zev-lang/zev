//! Minimal pure-Rust relocatable Mach-O 64-bit (`MH_OBJECT`) writer for macOS x86-64 and ARM64.
//!
//! Emitted **only** when a Zev program declares `extern "C" fn` symbols (so zero-dependency
//! standalone Mach-O executables remain completely unchanged by default).

use std::collections::HashMap;

pub use super::obj::ObjInput;

const MH_MAGIC_64: u32 = 0xFEED_FACF;
const MH_OBJECT: u32 = 1;
const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const CPU_SUBTYPE_X86_64_ALL: u32 = 3;
const CPU_TYPE_ARM64: u32 = 0x0100_000C;
const CPU_SUBTYPE_ARM64_ALL: u32 = 0;

const LC_SEGMENT_64: u32 = 0x19;
const LC_SYMTAB: u32 = 0x02;
const LC_BUILD_VERSION: u32 = 0x32;

const PLATFORM_MACOS: u32 = 1;
const MACOS_MIN_OS: u32 = 0x000B_0000; // 11.0.0

const VM_PROT_READ: u32 = 1;
const VM_PROT_WRITE: u32 = 2;
const VM_PROT_EXECUTE: u32 = 4;

const S_ATTR_PURE_INSTRUCTIONS: u32 = 0x8000_0000;
const S_ATTR_SOME_INSTRUCTIONS: u32 = 0x0000_0400;

const N_EXT: u8 = 0x01;
const N_UNDF: u8 = 0x00;
const N_SECT: u8 = 0x0E;

// Relocation types
const X86_64_RELOC_UNSIGNED: u32 = 0;
const X86_64_RELOC_BRANCH: u32 = 2;
const ARM64_RELOC_BRANCH26: u32 = 2;

fn align_up(n: usize, align: usize) -> usize {
    (n + align - 1) & !(align - 1)
}

fn push_name16(buf: &mut Vec<u8>, name: &str) {
    let mut fixed = [0u8; 16];
    let bytes = name.as_bytes();
    let len = bytes.len().min(16);
    fixed[..len].copy_from_slice(&bytes[..len]);
    buf.extend_from_slice(&fixed);
}

fn push_str_with_underscore(tab: &mut Vec<u8>, name: &str) -> u32 {
    let off = tab.len() as u32;
    if !name.starts_with('_') {
        tab.push(b'_');
    }
    tab.extend_from_slice(name.as_bytes());
    tab.push(0);
    off
}

fn emit_nlist64(buf: &mut Vec<u8>, strx: u32, n_type: u8, n_sect: u8, n_desc: u16, n_value: u64) {
    buf.extend_from_slice(&strx.to_le_bytes());
    buf.push(n_type);
    buf.push(n_sect);
    buf.extend_from_slice(&n_desc.to_le_bytes());
    buf.extend_from_slice(&n_value.to_le_bytes());
}

fn emit_reloc(
    buf: &mut Vec<u8>,
    r_address: i32,
    r_symbolnum: u32,
    r_pcrel: u32,
    r_length: u32,
    r_extern: u32,
    r_type: u32,
) {
    let packed = (r_symbolnum & 0x00FF_FFFF)
        | ((r_pcrel & 1) << 24)
        | ((r_length & 3) << 25)
        | ((r_extern & 1) << 27)
        | ((r_type & 0xF) << 28);
    buf.extend_from_slice(&r_address.to_le_bytes());
    buf.extend_from_slice(&packed.to_le_bytes());
}

#[allow(clippy::too_many_arguments)]
fn emit_section64(
    buf: &mut Vec<u8>,
    sectname: &str,
    segname: &str,
    addr: u64,
    size: u64,
    offset: u32,
    align_pow2: u32,
    reloff: u32,
    nreloc: u32,
    flags: u32,
) {
    push_name16(buf, sectname);
    push_name16(buf, segname);
    buf.extend_from_slice(&addr.to_le_bytes());
    buf.extend_from_slice(&size.to_le_bytes());
    buf.extend_from_slice(&offset.to_le_bytes());
    buf.extend_from_slice(&align_pow2.to_le_bytes());
    buf.extend_from_slice(&reloff.to_le_bytes());
    buf.extend_from_slice(&nreloc.to_le_bytes());
    buf.extend_from_slice(&flags.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // reserved1
    buf.extend_from_slice(&0u32.to_le_bytes()); // reserved2
    buf.extend_from_slice(&0u32.to_le_bytes()); // reserved3
}

/// Emit a relocatable Mach-O 64-bit (`MH_OBJECT`) file for macOS x86-64 or ARM64.
pub fn emit_macho64_object(input: &ObjInput, is_arm64: bool) -> Vec<u8> {
    let has_rodata = !input.rodata.is_empty();
    let nsects: u32 = if has_rodata { 2 } else { 1 };

    let mut text = input.text.clone();
    let rodata_vmaddr = align_up(text.len(), 8) as u64;

    // Build string table and nlist_64 symbol table (leading `_` on all Mach-O global/extern symbols).
    let mut strtab = vec![0u8];
    let mut symtab = Vec::new();

    // Symbol 0: defined global `_main` in section 1 (`__TEXT,__text`)
    let main_strx = push_str_with_underscore(&mut strtab, "main");
    emit_nlist64(
        &mut symtab,
        main_strx,
        N_SECT | N_EXT,
        1,
        0,
        input.main_offset,
    );

    let mut sym_indices: HashMap<&str, u32> = HashMap::new();
    let mut next_sym: u32 = 1;
    for (exp_name, exp_off) in &input.export_syms {
        if exp_name == "main" {
            continue;
        }
        let strx = push_str_with_underscore(&mut strtab, exp_name);
        emit_nlist64(&mut symtab, strx, N_SECT | N_EXT, 1, 0, *exp_off);
        next_sym += 1;
    }
    for name in &input.extern_syms {
        if sym_indices.contains_key(name.as_str()) {
            continue;
        }
        let strx = push_str_with_underscore(&mut strtab, name);
        emit_nlist64(&mut symtab, strx, N_UNDF | N_EXT, 0, 0, 0);
        sym_indices.insert(name.as_str(), next_sym);
        next_sym += 1;
    }
    let nsyms = next_sym;

    // Build `__text` relocation table.
    let mut reloc_buf = Vec::with_capacity(input.relocs.len() * 8);
    let mut nreloc: u32 = 0;
    for rel in &input.relocs {
        if rel.is_rodata {
            if !is_arm64 && has_rodata {
                // Mach-O non-external unsigned 64-bit reloc targeting section 2 (`__TEXT,__const`).
                let off = rel.offset as usize;
                let target_addr = rodata_vmaddr.wrapping_add(rel.addend as u64);
                text[off..off + 8].copy_from_slice(&target_addr.to_le_bytes());
                emit_reloc(
                    &mut reloc_buf,
                    rel.offset as i32,
                    2, // 1-based section index for `__TEXT,__const`
                    0, // absolute (not pc-relative)
                    3, // 8 bytes (2^3)
                    0, // section-relative (non-extern)
                    X86_64_RELOC_UNSIGNED,
                );
                nreloc += 1;
            }
        } else {
            let sym_idx = *sym_indices
                .get(rel.sym_name.as_str())
                .expect("extern relocation symbol must be in symtab");
            let r_type = if is_arm64 {
                ARM64_RELOC_BRANCH26
            } else {
                X86_64_RELOC_BRANCH
            };
            emit_reloc(
                &mut reloc_buf,
                rel.offset as i32,
                sym_idx,
                1, // pc-relative
                2, // 4 bytes (2^2)
                1, // extern symbol index
                r_type,
            );
            nreloc += 1;
        }
    }

    // Load command sizes (all 8-byte aligned).
    let seg_cmd_sz: u32 = 72 + 80 * nsects;
    let build_ver_cmd_sz: u32 = 24;
    let symtab_cmd_sz: u32 = 24;
    let ncmds: u32 = 3;
    let sizeofcmds: u32 = seg_cmd_sz + build_ver_cmd_sz + symtab_cmd_sz;

    let header_and_cmds = 32 + sizeofcmds as usize;
    let text_off = align_up(header_and_cmds, 16);
    let rodata_off = if has_rodata {
        align_up(text_off + text.len(), 8)
    } else {
        text_off + text.len()
    };
    let seg_file_size = if has_rodata {
        (rodata_off + input.rodata.len()) - text_off
    } else {
        text.len()
    };

    let reloc_off = align_up(text_off + seg_file_size, 4);
    let sym_off = align_up(reloc_off + reloc_buf.len(), 8);
    let str_off = sym_off + symtab.len();

    let (cpu_type, cpu_subtype) = if is_arm64 {
        (CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL)
    } else {
        (CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL)
    };

    let mut out = Vec::with_capacity(str_off + strtab.len());

    // mach_header_64 (32 bytes)
    out.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
    out.extend_from_slice(&cpu_type.to_le_bytes());
    out.extend_from_slice(&cpu_subtype.to_le_bytes());
    out.extend_from_slice(&MH_OBJECT.to_le_bytes());
    out.extend_from_slice(&ncmds.to_le_bytes());
    out.extend_from_slice(&sizeofcmds.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved

    // LC_SEGMENT_64 (72 bytes) + sections
    out.extend_from_slice(&LC_SEGMENT_64.to_le_bytes());
    out.extend_from_slice(&seg_cmd_sz.to_le_bytes());
    push_name16(&mut out, ""); // unnamed segment for MH_OBJECT
    out.extend_from_slice(&0u64.to_le_bytes()); // vmaddr
    out.extend_from_slice(&(seg_file_size as u64).to_le_bytes()); // vmsize
    out.extend_from_slice(&(text_off as u64).to_le_bytes()); // fileoff
    out.extend_from_slice(&(seg_file_size as u64).to_le_bytes()); // filesize
    let prot = VM_PROT_READ | VM_PROT_WRITE | VM_PROT_EXECUTE;
    out.extend_from_slice(&prot.to_le_bytes()); // maxprot
    out.extend_from_slice(&prot.to_le_bytes()); // initprot
    out.extend_from_slice(&nsects.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags

    // Section 1: __TEXT,__text
    emit_section64(
        &mut out,
        "__text",
        "__TEXT",
        0,
        text.len() as u64,
        text_off as u32,
        4, // 16-byte alignment
        if nreloc > 0 { reloc_off as u32 } else { 0 },
        nreloc,
        S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS,
    );

    // Section 2: __TEXT,__const (when rodata is non-empty)
    if has_rodata {
        emit_section64(
            &mut out,
            "__const",
            "__TEXT",
            rodata_vmaddr,
            input.rodata.len() as u64,
            rodata_off as u32,
            3, // 8-byte alignment
            0,
            0,
            0,
        );
    }

    // LC_BUILD_VERSION (24 bytes)
    out.extend_from_slice(&LC_BUILD_VERSION.to_le_bytes());
    out.extend_from_slice(&build_ver_cmd_sz.to_le_bytes());
    out.extend_from_slice(&PLATFORM_MACOS.to_le_bytes());
    out.extend_from_slice(&MACOS_MIN_OS.to_le_bytes()); // minos
    out.extend_from_slice(&MACOS_MIN_OS.to_le_bytes()); // sdk
    out.extend_from_slice(&0u32.to_le_bytes()); // ntools

    // LC_SYMTAB (24 bytes)
    out.extend_from_slice(&LC_SYMTAB.to_le_bytes());
    out.extend_from_slice(&symtab_cmd_sz.to_le_bytes());
    out.extend_from_slice(&(sym_off as u32).to_le_bytes());
    out.extend_from_slice(&nsyms.to_le_bytes());
    out.extend_from_slice(&(str_off as u32).to_le_bytes());
    out.extend_from_slice(&(strtab.len() as u32).to_le_bytes());

    // Section payloads
    out.resize(text_off, 0);
    out.extend_from_slice(&text);
    if has_rodata {
        out.resize(rodata_off, 0);
        out.extend_from_slice(&input.rodata);
    }

    // Relocations, symbol table, and string table
    out.resize(reloc_off, 0);
    out.extend_from_slice(&reloc_buf);
    out.resize(sym_off, 0);
    out.extend_from_slice(&symtab);
    out.extend_from_slice(&strtab);

    out
}
