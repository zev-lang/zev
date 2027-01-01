//! Direct zero-dependency AArch64 (ARM64) machine code backend.
//!
//! Targets both **macOS Apple Silicon (`macos-aarch64`)** and **Linux ARM64 (`linux-aarch64`)**.
//! All instructions are fixed 32-bit little-endian ARMv8-A encodings with no external assembler.

mod emit;
mod encoder;
mod helpers;
mod regalloc;

use std::collections::HashMap;

use crate::Target;
use crate::backend::x86_64::AsmOutput;
use crate::diag::Diagnostic;
use crate::ir::*;

use emit::compile_func;
use encoder::Encoder;
use helpers::{
    emit_open_helper, emit_path_syscall_helper, emit_print_i64_helper, emit_read_echo_helper,
    emit_region_free_helper, emit_region_grow_helper, emit_sbuf_grow_helper, emit_str_eq_helper,
    emit_tcp_connect_helper, emit_tcp_listen_helper, emit_thread_join_helper,
    emit_thread_spawn_helper, emit_vec_grow_helper,
};

/// Hardware AArch64 general-purpose registers (0..=31).
pub(super) const REGION_BYTES: i64 = 1024 * 1024; // 1 MiB lexical bump arena
pub(super) const FREESTANDING_REGION_BYTES: i64 = 64 * 1024; // 64 KiB page-matched freestanding arena

pub(super) const X0: u32 = 0;
pub(super) const X1: u32 = 1;
pub(super) const X2: u32 = 2;
pub(super) const X3: u32 = 3;
pub(super) const X4: u32 = 4;
pub(super) const X5: u32 = 5;
pub(super) const X6: u32 = 6;
pub(super) const X7: u32 = 7;
pub(super) const X8: u32 = 8; // Linux AArch64 syscall number register
pub(super) const X9: u32 = 9; // scratch
pub(super) const X10: u32 = 10; // scratch
pub(super) const X11: u32 = 11; // scratch
pub(super) const X12: u32 = 12; // scratch
pub(super) const X13: u32 = 13; // scratch
pub(super) const X16: u32 = 16; // macOS AArch64 syscall number register
pub(super) const X19: u32 = 19; // callee-saved helper reg
pub(super) const X27: u32 = 27; // reserved process argc (saved at _start)
pub(super) const X28: u32 = 28; // reserved process argv (saved at _start)
pub(super) const X29: u32 = 29; // FP
pub(super) const SP: u32 = 31;
pub(super) const XZR: u32 = 31;

pub(super) const ARG_REGS: [u32; 8] = [X0, X1, X2, X3, X4, X5, X6, X7];

/// ARM64 condition codes (`B.cond`, `CSET`).
pub(super) const COND_EQ: u32 = 0x0;
pub(super) const COND_NE: u32 = 0x1;
pub(super) const COND_CS: u32 = 0x2; // unsigned >= (HS)
pub(super) const COND_CC: u32 = 0x3; // unsigned < (LO)
pub(super) const COND_MI: u32 = 0x4; // negative / N==1 (IEEE-754 float <)
pub(super) const COND_VS: u32 = 0x6; // overflow
pub(super) const COND_HI: u32 = 0x8; // unsigned >
pub(super) const COND_LS: u32 = 0x9; // unsigned <=
pub(super) const COND_GE: u32 = 0xA;
pub(super) const COND_LT: u32 = 0xB;
pub(super) const COND_GT: u32 = 0xC;
pub(super) const COND_LE: u32 = 0xD;

#[derive(Clone, Copy)]
pub(super) struct SysAbi {
    pub(super) is_macos: bool,
    pub(super) sys_reg: u32,
    pub(super) svc_imm: u32,
    pub(super) sys_read: u64,
    pub(super) sys_write: u64,
    pub(super) sys_open: u64,
    pub(super) sys_close: u64,
    pub(super) sys_exit: u64,
    pub(super) sys_mmap: u64,
    pub(super) sys_munmap: u64,
    pub(super) sys_socket: u64,
    pub(super) sys_bind: u64,
    pub(super) sys_listen: u64,
    pub(super) sys_accept: u64,
    pub(super) sys_connect: u64,
    pub(super) sys_setsockopt: u64,
    pub(super) sys_fcntl: u64,
    pub(super) sys_poll: u64,
    pub(super) sys_unlink: u64,
    pub(super) sys_mkdir: u64,
    pub(super) sys_rmdir: u64,
    pub(super) o_nonblock: u64,
    pub(super) sol_socket: u64,
    pub(super) so_reuseaddr: u64,
    pub(super) so_reuseport: u64,
    pub(super) mmap_flags: u64,
    pub(super) o_wronly_creat_trunc: u64,
}

impl SysAbi {
    pub(super) fn for_target(target: Target) -> Self {
        match target {
            Target::MacosAarch64 => Self {
                is_macos: true,
                sys_reg: X16,
                svc_imm: 0x80,
                sys_read: 3,
                sys_write: 4,
                sys_open: 5,
                sys_close: 6,
                sys_exit: 1,
                sys_mmap: 197,
                sys_munmap: 73,
                sys_socket: 97,
                sys_bind: 104,
                sys_listen: 106,
                sys_accept: 30,
                sys_connect: 98,
                sys_setsockopt: 105,
                sys_fcntl: 92,
                sys_poll: 230, // poll(fds, nfds, timeout_ms)
                sys_unlink: 10,
                sys_mkdir: 136,
                sys_rmdir: 137,
                o_nonblock: 0x0004,
                sol_socket: 0xFFFF,
                so_reuseaddr: 0x0004,
                so_reuseport: 0x0200,
                mmap_flags: 0x1002, // MAP_PRIVATE | MAP_ANON (macOS)
                o_wronly_creat_trunc: 0x0601,
            },
            _ => Self {
                // Linux AArch64
                is_macos: false,
                sys_reg: X8,
                svc_imm: 0,
                sys_read: 63,
                sys_write: 64,
                sys_open: 56, // SYS_openat(AT_FDCWD, path, flags, mode)
                sys_close: 57,
                sys_exit: 93,
                sys_mmap: 222,
                sys_munmap: 215,
                sys_socket: 198,
                sys_bind: 200,
                sys_listen: 201,
                sys_accept: 202,
                sys_connect: 203,
                sys_setsockopt: 208,
                sys_fcntl: 25,
                sys_poll: 73,   // ppoll(fds, nfds, tmo_p, sigmask, sigsetsize)
                sys_unlink: 35, // SYS_unlinkat(AT_FDCWD, path, 0)
                sys_mkdir: 34,  // SYS_mkdirat(AT_FDCWD, path, mode)
                sys_rmdir: 35,  // SYS_unlinkat(AT_FDCWD, path, AT_REMOVEDIR=0x200)
                o_nonblock: 0x0800,
                sol_socket: 1,
                so_reuseaddr: 2,
                so_reuseport: 15,
                mmap_flags: 0x22, // MAP_PRIVATE | MAP_ANONYMOUS (Linux)
                o_wronly_creat_trunc: 0x241,
            },
        }
    }
}

pub(super) enum FixupTarget {
    Func(String),
    Block(usize, BlockId),
    Trap,
    TrapStub(usize),
    TrapMsg(usize),
    StrAddr(StrId),
}

pub(super) enum FixupKind {
    B,
    Bl,
    BCond(u32),
    Adr(u32),
}

pub(super) struct Fixup {
    pub(super) word_offset: usize,
    pub(super) kind: FixupKind,
    pub(super) target: FixupTarget,
}

pub fn compile_module_for_target_with_opts(
    module: &IrModule,
    target: Target,
    trace: bool,
) -> Result<AsmOutput, Vec<Diagnostic>> {
    let (code, entry_offset, _relocs, _exports, func_syms, func_locs, _has_main, _ext) =
        compile_module_inner(module, target, false, false, trace)?;
    Ok(AsmOutput {
        code,
        entry_offset,
        func_syms,
        func_locs,
    })
}

pub fn compile_module_object(
    module: &IrModule,
    target: Target,
) -> Result<crate::format::obj::ObjInput, Vec<Diagnostic>> {
    compile_module_object_inner(module, target, false)
}

pub fn compile_module_freestanding_object(
    module: &IrModule,
    target: Target,
) -> Result<crate::format::obj::ObjInput, Vec<Diagnostic>> {
    compile_module_object_inner(module, target, true)
}

fn compile_module_object_inner(
    module: &IrModule,
    target: Target,
    freestanding: bool,
) -> Result<crate::format::obj::ObjInput, Vec<Diagnostic>> {
    let (text, main_offset, relocs, export_syms, _syms, _locs, has_main, extern_syms) =
        compile_module_inner(module, target, true, freestanding, false)?;
    Ok(crate::format::obj::ObjInput {
        text,
        rodata: Vec::new(),
        data: Vec::new(),
        bss_size: 0,
        has_main,
        main_offset: main_offset as u64,
        export_syms,
        extern_syms,
        relocs,
    })
}

type CompiledModule = (
    Vec<u8>,
    usize,
    Vec<crate::format::obj::ObjReloc>,
    Vec<(String, u64)>,
    Vec<(String, u64, u64)>,
    Vec<(u64, u64, String, u32)>,
    bool,
    Vec<String>,
);

fn compile_module_inner(
    module: &IrModule,
    target: Target,
    is_object: bool,
    freestanding: bool,
    trace: bool,
) -> Result<CompiledModule, Vec<Diagnostic>> {
    let abi = SysAbi::for_target(target);
    let mut enc = Encoder::new();

    // _start stub at offset 0 for standalone executables; skipped for relocatable .o files.
    let mut entry_offset = enc.byte_len();
    if !is_object {
        if target == Target::MacosAarch64 {
            // LC_MAIN entry via dyld receives (argc, argv) in (x0, x1)
            enc.emit_mov_rr(X27, X0);
            enc.emit_mov_rr(X28, X1);
        } else {
            enc.emit_ldr_uimm(X27, SP, 0); // ldr x27, [sp] (argc)
            enc.emit_add_imm12(X28, SP, 8); // add x28, sp, #8 (argv)
        }
        enc.emit_bl_fixup(FixupTarget::Func("main".to_string()));
        enc.emit_mov_imm64(abi.sys_reg, abi.sys_exit as i64);
        enc.emit_svc(abi.svc_imm);
        enc.emit_brk0();
    }

    let mut func_offsets: HashMap<String, usize> = HashMap::new();
    let mut block_offsets: HashMap<(usize, BlockId), usize> = HashMap::new();
    let mut trap_msgs: Vec<Vec<u8>> = Vec::new();
    let mut stmt_locs: Vec<(u64, u64, String, u32)> = Vec::new();
    let enable_trace = trace && !is_object;

    for (func_idx, func) in module.funcs.iter().enumerate() {
        let foff = enc.byte_len();
        if is_object && func.name == "main" {
            entry_offset = foff;
        }
        func_offsets.insert(func.name.clone(), foff);
        compile_func(
            &mut enc,
            func_idx,
            func,
            abi,
            &mut block_offsets,
            freestanding,
            enable_trace,
            &mut trap_msgs,
            &mut stmt_locs,
        );
    }

    // Shared hardware trap stub (+ per-trap diagnostic stubs when `--trace` is enabled).
    let trap_offset = enc.byte_len();
    let mut trap_stub_offsets: Vec<usize> = Vec::with_capacity(trap_msgs.len());
    if enable_trace {
        let fallback_id = trap_msgs.len();
        trap_msgs.push(b"zev trap: runtime fault\n".to_vec());
        let emit_stub = |enc: &mut Encoder, msg_id: usize, len: usize| {
            enc.emit_adr_fixup(X1, FixupTarget::TrapMsg(msg_id));
            enc.emit_mov_imm64(X2, len as i64);
            enc.emit_mov_imm64(X0, 2);
            enc.emit_mov_imm64(abi.sys_reg, abi.sys_write as i64);
            enc.emit_svc(abi.svc_imm);
            enc.emit_mov_imm64(X0, 101);
            enc.emit_mov_imm64(abi.sys_reg, abi.sys_exit as i64);
            enc.emit_svc(abi.svc_imm);
        };
        emit_stub(&mut enc, fallback_id, trap_msgs[fallback_id].len());
        for (id, msg) in trap_msgs.iter().enumerate().take(fallback_id) {
            trap_stub_offsets.push(enc.byte_len());
            emit_stub(&mut enc, id, msg.len());
        }
    } else {
        enc.emit_brk0();
    }

    // Dead-strip runtime helpers
    let mut needs_print_i64 = false;
    let mut needs_str_eq = false;
    let mut needs_read_echo = false;
    let mut needs_open_read = false;
    let mut needs_open_write = false;
    let mut needs_unlink = false;
    let mut needs_mkdir = false;
    let mut needs_rmdir = false;
    let mut needs_region = false;
    let mut needs_tcp_listen = false;
    let mut needs_tcp_connect = false;
    let mut needs_thread = false;
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                match inst {
                    Inst::PrintI64 { .. } => needs_print_i64 = true,
                    Inst::StrEq { .. } => needs_str_eq = true,
                    Inst::SysReadEcho { .. } => needs_read_echo = true,
                    Inst::SysOpenRead { .. } => needs_open_read = true,
                    Inst::SysOpenWrite { .. } => needs_open_write = true,
                    Inst::SysUnlink { .. } => needs_unlink = true,
                    Inst::SysMkdir { .. } => needs_mkdir = true,
                    Inst::SysRmdir { .. } => needs_rmdir = true,
                    Inst::RegionEnter { .. } => needs_region = true,
                    Inst::SysTcpListen { .. } => needs_tcp_listen = true,
                    Inst::SysTcpConnect { .. } => needs_tcp_connect = true,
                    Inst::SysThreadSpawn { .. } | Inst::SysThreadJoin { .. } => needs_thread = true,
                    _ => {}
                }
            }
        }
    }

    if needs_print_i64 {
        func_offsets.insert("__zev_print_i64".to_string(), enc.byte_len());
        emit_print_i64_helper(&mut enc, abi);
    }
    if needs_str_eq {
        func_offsets.insert("__zev_str_eq".to_string(), enc.byte_len());
        emit_str_eq_helper(&mut enc);
    }
    if needs_read_echo {
        func_offsets.insert("__zev_read_echo".to_string(), enc.byte_len());
        emit_read_echo_helper(&mut enc, abi);
    }
    if needs_open_read {
        func_offsets.insert("__zev_open_read".to_string(), enc.byte_len());
        emit_open_helper(&mut enc, abi, 0, 0);
    }
    if needs_open_write {
        func_offsets.insert("__zev_open_write".to_string(), enc.byte_len());
        emit_open_helper(&mut enc, abi, abi.o_wronly_creat_trunc, 0o644);
    }
    if needs_unlink {
        func_offsets.insert("__zev_unlink".to_string(), enc.byte_len());
        emit_path_syscall_helper(&mut enc, abi, abi.sys_unlink, 0);
    }
    if needs_mkdir {
        func_offsets.insert("__zev_mkdir".to_string(), enc.byte_len());
        emit_path_syscall_helper(&mut enc, abi, abi.sys_mkdir, 0o755);
    }
    if needs_rmdir {
        func_offsets.insert("__zev_rmdir".to_string(), enc.byte_len());
        let rmdir_flags = if abi.is_macos { 0 } else { 0x200 }; // AT_REMOVEDIR
        emit_path_syscall_helper(&mut enc, abi, abi.sys_rmdir, rmdir_flags);
    }
    if needs_region {
        func_offsets.insert("__zev_region_grow".to_string(), enc.byte_len());
        emit_region_grow_helper(&mut enc, abi, freestanding);
        func_offsets.insert("__zev_region_free".to_string(), enc.byte_len());
        emit_region_free_helper(&mut enc, abi, freestanding);
        func_offsets.insert("__zev_vec_grow".to_string(), enc.byte_len());
        emit_vec_grow_helper(&mut enc);
        func_offsets.insert("__zev_sbuf_grow".to_string(), enc.byte_len());
        emit_sbuf_grow_helper(&mut enc);
    }
    if needs_tcp_listen {
        func_offsets.insert("__zev_tcp_listen".to_string(), enc.byte_len());
        emit_tcp_listen_helper(&mut enc, abi);
    }
    if needs_tcp_connect {
        func_offsets.insert("__zev_tcp_connect".to_string(), enc.byte_len());
        emit_tcp_connect_helper(&mut enc, abi);
    }
    if needs_thread {
        func_offsets.insert("__zev_thread_spawn".to_string(), enc.byte_len());
        emit_thread_spawn_helper(&mut enc, abi);
        func_offsets.insert("__zev_thread_join".to_string(), enc.byte_len());
        emit_thread_join_helper(&mut enc, abi);
    }

    // Append .rodata string literals (4-byte aligned)
    let mut str_offsets: Vec<usize> = Vec::with_capacity(module.strings.len());
    for s in &module.strings {
        str_offsets.push(enc.byte_len());
        enc.code.extend_from_slice(s);
        while enc.code.len() % 4 != 0 {
            enc.code.push(0);
        }
    }
    let mut trap_msg_offsets: Vec<usize> = Vec::with_capacity(trap_msgs.len());
    for m in &trap_msgs {
        trap_msg_offsets.push(enc.byte_len());
        enc.code.extend_from_slice(m);
        while enc.code.len() % 4 != 0 {
            enc.code.push(0);
        }
    }

    // Patch all PC-relative fixups (recording R_AARCH64_CALL26 relocs for externs in object mode)
    let mut extern_syms: Vec<String> = module.externs.clone();
    if freestanding && needs_region {
        for hook in ["__zev_alloc_pages", "__zev_free_pages"] {
            if !extern_syms.iter().any(|s| s == hook) {
                extern_syms.push(hook.to_string());
            }
        }
    }
    let extern_set: std::collections::HashSet<&str> =
        extern_syms.iter().map(|s| s.as_str()).collect();
    let has_main = func_offsets.contains_key("main");
    let mut relocs: Vec<crate::format::obj::ObjReloc> = Vec::new();
    let mut diags: Vec<Diagnostic> = Vec::new();
    for fx in enc.fixups {
        let target_byte = match fx.target {
            FixupTarget::Func(name) => match func_offsets.get(&name) {
                Some(&off) => off,
                None if is_object && extern_set.contains(name.as_str()) => {
                    let pc_byte = fx.word_offset * 4;
                    let bl_zero: u32 = 0x9400_0000;
                    enc.code[pc_byte..pc_byte + 4].copy_from_slice(&bl_zero.to_le_bytes());
                    relocs.push(crate::format::obj::ObjReloc {
                        offset: pc_byte as u64,
                        sym_name: name,
                        r_type: crate::format::elf_obj::R_AARCH64_CALL26,
                        addend: 0,
                        is_rodata: false,
                    });
                    continue;
                }
                None => {
                    diags.push(Diagnostic::new(
                        "Z3003",
                        format!("unresolved function symbol '{}'", name),
                        crate::diag::Span::new(0, 0),
                    ));
                    continue;
                }
            },
            FixupTarget::Block(fi, bi) => match block_offsets.get(&(fi, bi)) {
                Some(&off) => off,
                None => {
                    diags.push(Diagnostic::new(
                        "Z3003",
                        format!("unresolved basic block target ({}, {:?})", fi, bi),
                        crate::diag::Span::new(0, 0),
                    ));
                    continue;
                }
            },
            FixupTarget::Trap => trap_offset,
            FixupTarget::TrapStub(id) => trap_stub_offsets[id],
            FixupTarget::TrapMsg(id) => trap_msg_offsets[id],
            FixupTarget::StrAddr(StrId(sid)) => str_offsets[sid as usize],
        };
        let pc_byte = fx.word_offset * 4;
        let rel_bytes = (target_byte as i64) - (pc_byte as i64);
        let rel_words = rel_bytes >> 2;
        let insn = match fx.kind {
            FixupKind::B => 0x1400_0000 | ((rel_words as u32) & 0x03FF_FFFF),
            FixupKind::Bl => 0x9400_0000 | ((rel_words as u32) & 0x03FF_FFFF),
            FixupKind::BCond(cond) => 0x5400_0000 | (((rel_words as u32) & 0x7_FFFF) << 5) | cond,
            FixupKind::Adr(rd) => {
                let imm21 = (rel_bytes as u32) & 0x1F_FFFF;
                let immlo = imm21 & 0x3;
                let immhi = (imm21 >> 2) & 0x7_FFFF;
                0x1000_0000 | (immlo << 29) | (immhi << 5) | rd
            }
        };
        enc.code[pc_byte..pc_byte + 4].copy_from_slice(&insn.to_le_bytes());
    }

    if diags.is_empty() {
        let mut export_syms = Vec::new();
        for f in &module.funcs {
            if let Some(ref sym) = f.export_name
                && let Some(&off) = func_offsets.get(&f.name)
            {
                export_syms.push((sym.clone(), off as u64));
            }
        }
        let mut sorted: Vec<(String, usize)> = func_offsets
            .into_iter()
            .chain(std::iter::once(("_start".to_string(), entry_offset)))
            .collect();
        sorted.sort_by_key(|(_, off)| *off);
        let loc_map: HashMap<&str, (&str, u32)> = module
            .funcs
            .iter()
            .filter_map(|f| f.file.as_deref().map(|fp| (f.name.as_str(), (fp, f.line))))
            .collect();
        let mut func_syms = Vec::with_capacity(sorted.len());
        let mut func_locs = Vec::new();
        for i in 0..sorted.len() {
            let (ref name, off) = sorted[i];
            let end = sorted.get(i + 1).map(|(_, o)| *o).unwrap_or(trap_offset);
            let size = end.saturating_sub(off) as u64;
            func_syms.push((name.clone(), off as u64, size));
            if let Some(&(fp, ln)) = loc_map.get(name.as_str())
                && ln > 0
            {
                func_locs.push((off as u64, size, fp.to_string(), ln));
            }
        }
        let final_locs = if !stmt_locs.is_empty() {
            stmt_locs
        } else {
            func_locs
        };
        Ok((
            enc.code,
            entry_offset,
            relocs,
            export_syms,
            func_syms,
            final_locs,
            has_main,
            extern_syms,
        ))
    } else {
        Err(diags)
    }
}
