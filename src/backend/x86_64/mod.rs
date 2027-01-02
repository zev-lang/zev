mod emit;
mod encoder;
mod helpers;
mod regalloc;

use std::collections::HashMap;

use crate::Target;
use crate::diag::Diagnostic;
use crate::format::pe;
use crate::ir::*;

use emit::compile_func;
use encoder::{Encoder, Reg};
use helpers::{
    emit_chmod_syscall_helper, emit_env_get_helper, emit_env_get_helper_object, emit_open_helper,
    emit_path_syscall_helper, emit_path2_syscall_helper, emit_print_i64_helper,
    emit_read_echo_helper, emit_readdir_helper, emit_region_free_helper, emit_region_grow_helper,
    emit_sbuf_grow_helper, emit_sig_restorer_helper, emit_sig_stop_handler_helper,
    emit_spawn_helper, emit_stat_helper, emit_str_eq_helper, emit_tcp_connect_helper,
    emit_tcp_connect_ip_helper, emit_tcp_connect_ip_nb_helper, emit_tcp_listen_helper,
    emit_thread_join_helper, emit_thread_spawn_helper, emit_udp_exchange_helper,
    emit_vdso_clock_gettime_helper, emit_vec_grow_helper, emit_win_init_args_helper,
};

const VADDR_BASE: u64 = 0x0040_0000;
pub(super) const BSS_VADDR: u64 = 0x0060_0000;
const CODE_OFFSET: u64 = 0xC0;
const REGION_BYTES: i32 = 1024 * 1024; // 1 MiB lexical bump arena
pub(super) const FREESTANDING_REGION_BYTES: i32 = 64 * 1024; // 64 KiB page-matched freestanding arena

const ARG_REGS: [Reg; 6] = [Reg::Rdi, Reg::Rsi, Reg::Rdx, Reg::Rcx, Reg::R8, Reg::R9];
const CALLEE_SAVED: [Reg; 5] = [Reg::Rbx, Reg::R12, Reg::R13, Reg::R14, Reg::R15];
const LEAF_ALLOC_REGS: [Reg; 7] = [
    Reg::Rbx,
    Reg::R12,
    Reg::R13,
    Reg::R14,
    Reg::R15,
    Reg::R10,
    Reg::R11,
];
const LEAF_ALLOC_REGS_NO_DIV: [Reg; 10] = [
    Reg::Rbx,
    Reg::R12,
    Reg::R13,
    Reg::R14,
    Reg::R15,
    Reg::R10,
    Reg::R11,
    Reg::R8,
    Reg::R9,
    Reg::Rdi,
];

pub(super) enum FixupTarget {
    Func(String),
    Block(usize, BlockId),
    Trap,
    TrapStub(usize),
    TrapMsg(usize),
    StrAddr(StrId),
    GotPcrel(String),
    PeIat(usize),
    PeBss,
}

pub(super) struct Fixup {
    pub(super) patch_offset: usize,
    pub(super) is_abs64: bool,
    pub(super) target: FixupTarget,
}

pub struct AsmOutput {
    pub code: Vec<u8>,
    pub entry_offset: usize,
    pub func_syms: Vec<(String, u64, u64)>,
    pub func_locs: Vec<(u64, u64, String, u32)>,
}

#[derive(Clone, Copy)]
pub(super) struct SysAbi {
    pub(super) target: Target,
    pub(super) sys_read: u32,
    pub(super) sys_write: u32,
    pub(super) sys_open: u32,
    pub(super) sys_close: u32,
    pub(super) sys_mmap: u32,
    pub(super) sys_munmap: u32,
    pub(super) sys_exit: u32,
    pub(super) sys_socket: u32,
    pub(super) sys_connect: u32,
    pub(super) sys_accept: u32,
    pub(super) sys_bind: u32,
    pub(super) sys_listen: u32,
    pub(super) sys_setsockopt: u32,
    pub(super) sys_fcntl: u32,
    pub(super) sys_poll: u32,
    pub(super) sys_unlink: u32,
    pub(super) sys_link: u32,
    pub(super) sys_symlink: u32,
    pub(super) sys_rename: u32,
    pub(super) sys_chmod: u32,
    pub(super) sys_mkdir: u32,
    pub(super) sys_rmdir: u32,
    pub(super) o_nonblock: u32,
    pub(super) sol_socket: u32,
    pub(super) so_reuseaddr: u32,
    pub(super) so_reuseport: u32,
    pub(super) bsd_sockaddr: bool,
    pub(super) mmap_flags: u32,
    pub(super) o_wronly_creat_trunc: u32,
}

impl SysAbi {
    fn for_target(target: Target) -> Self {
        match target {
            Target::MacosX86_64 => Self {
                target,
                sys_read: 0x200_0003,
                sys_write: 0x200_0004,
                sys_open: 0x200_0005,
                sys_close: 0x200_0006,
                sys_mmap: 0x200_00C5,
                sys_munmap: 0x200_0049,
                sys_exit: 0x200_0001,
                sys_socket: 0x200_0061,
                sys_connect: 0x200_0062,
                sys_accept: 0x200_001E,
                sys_bind: 0x200_0068,
                sys_listen: 0x200_006A,
                sys_setsockopt: 0x200_0069,
                sys_fcntl: 0x200_005C,
                sys_poll: 0x200_00E6,
                sys_unlink: 0x200_000A,
                sys_link: 0x200_0009,
                sys_symlink: 0x200_0039,
                sys_rename: 0x200_0080,
                sys_chmod: 0x200_000F,
                sys_mkdir: 0x200_0088,
                sys_rmdir: 0x200_0089,
                o_nonblock: 0x0004,
                sol_socket: 0xFFFF,
                so_reuseaddr: 0x0004,
                so_reuseport: 0x0200,
                bsd_sockaddr: true,
                mmap_flags: 0x1002, // MAP_PRIVATE | MAP_ANON (macOS)
                o_wronly_creat_trunc: 0x0601,
            },
            Target::LinuxX86_64
            | Target::LinuxAarch64
            | Target::WindowsX86_64
            | Target::MacosAarch64 => Self {
                target,
                sys_read: 0,
                sys_write: 1,
                sys_open: 2,
                sys_close: 3,
                sys_mmap: 9,
                sys_munmap: 11,
                sys_exit: 60,
                sys_socket: 41,
                sys_connect: 42,
                sys_accept: 43,
                sys_bind: 49,
                sys_listen: 50,
                sys_setsockopt: 54,
                sys_fcntl: 72,
                sys_poll: 7,
                sys_unlink: 87,
                sys_link: 86,
                sys_symlink: 88,
                sys_rename: 82,
                sys_chmod: 90,
                sys_mkdir: 83,
                sys_rmdir: 84,
                o_nonblock: 0x0800,
                sol_socket: 1,
                so_reuseaddr: 2,
                so_reuseport: 15,
                bsd_sockaddr: false,
                mmap_flags: 0x22, // MAP_PRIVATE | MAP_ANONYMOUS (Linux)
                o_wronly_creat_trunc: 0x241,
            },
            Target::Wasm32 => unreachable!("wasm32 uses backend::wasm"),
        }
    }
}

pub fn compile_module_for_target(
    module: &IrModule,
    target: Target,
) -> Result<AsmOutput, Vec<Diagnostic>> {
    compile_module_for_target_with_opts(module, target, false)
}

pub fn compile_module_for_target_with_opts(
    module: &IrModule,
    target: Target,
    trace: bool,
) -> Result<AsmOutput, Vec<Diagnostic>> {
    let abi = SysAbi::for_target(target);
    let mut enc = Encoder::new();
    let mut diags = Vec::new();

    // Detect if Windows binary uses argc/argv so we only emit GetCommandLineA parser when needed.
    let needs_win_args = target == Target::WindowsX86_64
        && module.funcs.iter().any(|f| {
            f.blocks.iter().any(|bb| {
                bb.insts
                    .iter()
                    .any(|i| matches!(i, Inst::Argc { .. } | Inst::ArgAt { .. }))
            })
        });

    // _start stub at offset 0
    let entry_offset = enc.len();
    if target == Target::WindowsX86_64 {
        // Win64 entry: rsp is 16-byte aligned + 8 (return addr) on entry -> sub rsp, 0x28
        enc.emit_sub_rsp_imm32(0x28);
        if needs_win_args {
            enc.emit_call_fixup(FixupTarget::Func("__zev_win_init_args".to_string()));
        }
        enc.emit_call_fixup(FixupTarget::Func("main".to_string()));
        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
        enc.emit_mov_rax_iat_fixup(pe::IAT_EXIT_PROCESS);
        enc.emit(&[0xFF, 0x10]); // call qword ptr [rax]
        enc.emit_ud2();
    } else if target == Target::MacosX86_64 {
        // LC_MAIN entry via dyld receives (argc, argv) in (rdi, rsi) and runs as MH_PIE
        enc.emit_call_fixup(FixupTarget::Func("main".to_string()));
        enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
        enc.emit_mov_eax_imm32(abi.sys_exit);
        enc.emit_syscall();
    } else {
        // POSIX SysV _start: save argc/argv/envp to BSS, call main, sys_exit
        enc.emit(&[0x48, 0x8B, 0x04, 0x24]); // mov rax, [rsp] (argc)
        enc.emit_mov_r_imm64(Reg::Rcx, BSS_VADDR as i64);
        enc.emit(&[0x48, 0x89, 0x01]); // mov [rcx], rax
        enc.emit(&[0x48, 0x8D, 0x54, 0x24, 0x08]); // lea rdx, [rsp + 8] (argv)
        enc.emit(&[0x48, 0x89, 0x51, 0x08]); // mov [rcx + 8], rdx
        enc.emit(&[0x48, 0x8D, 0x54, 0xC2, 0x08]); // lea rdx, [rdx + rax*8 + 8] (envp)
        enc.emit(&[0x48, 0x89, 0x51, 0x10]); // mov [rcx + 16], rdx
        enc.emit_call_fixup(FixupTarget::Func("main".to_string()));
        enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
        enc.emit_mov_eax_imm32(abi.sys_exit);
        enc.emit_syscall();
    }

    let mut func_offsets: HashMap<String, usize> = HashMap::new();
    let mut block_offsets: HashMap<(usize, BlockId), usize> = HashMap::new();
    let mut trap_msgs: Vec<Vec<u8>> = Vec::new();
    let mut stmt_locs: Vec<(u64, u64, String, u32)> = Vec::new();
    let enable_trace = trace && target != Target::WindowsX86_64;

    let empty_externs: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (func_idx, func) in module.funcs.iter().enumerate() {
        func_offsets.insert(func.name.clone(), enc.len());
        compile_func(
            &mut enc,
            func_idx,
            func,
            abi,
            &empty_externs,
            &mut block_offsets,
            &mut diags,
            true,
            false,
            enable_trace,
            &mut trap_msgs,
            &mut stmt_locs,
        );
    }

    // Shared hardware trap stub for checked overflow / div-by-zero / bounds / contracts.
    // With `--trace` on Unix targets, emit per-trap diagnostic stubs + shared fallback stub.
    let trap_offset = enc.len();
    let mut trap_stub_offsets: Vec<usize> = Vec::with_capacity(trap_msgs.len());
    if enable_trace {
        let fallback_id = trap_msgs.len();
        trap_msgs.push(b"zev trap: runtime fault\n".to_vec());
        let emit_stub = |enc: &mut Encoder, msg_id: usize, len: usize| {
            enc.emit(&[0x48, 0x8D, 0x35]); // lea rsi, [rip + disp32]
            let patch_offset = enc.len();
            enc.emit_i32(0);
            enc.fixups.push(Fixup {
                patch_offset,
                is_abs64: false,
                target: FixupTarget::TrapMsg(msg_id),
            });
            let len_le = (len as u32).to_le_bytes();
            enc.emit(&[0xBA, len_le[0], len_le[1], len_le[2], len_le[3]]); // mov edx, len
            enc.emit(&[0xBF, 2, 0, 0, 0]); // mov edi, 2 (stderr)
            enc.emit_mov_eax_imm32(abi.sys_write);
            enc.emit_syscall();
            enc.emit(&[0xBF, 101, 0, 0, 0]); // mov edi, 101
            enc.emit_mov_eax_imm32(abi.sys_exit);
            enc.emit_syscall();
        };
        emit_stub(&mut enc, fallback_id, trap_msgs[fallback_id].len());
        for (id, msg) in trap_msgs.iter().enumerate().take(fallback_id) {
            trap_stub_offsets.push(enc.len());
            emit_stub(&mut enc, id, msg.len());
        }
    } else {
        enc.emit_ud2();
    }

    // Dead-strip runtime helpers: emit only the helpers actually referenced by IR.
    let mut needs_print_i64 = false;
    let mut needs_read_echo = false;
    let mut needs_open_read = false;
    let mut needs_open_write = false;
    let mut needs_unlink = false;
    let mut needs_link = false;
    let mut needs_symlink = false;
    let mut needs_rename = false;
    let mut needs_chmod = false;
    let mut needs_mkdir = false;
    let mut needs_rmdir = false;
    let mut needs_stat = false;
    let mut needs_readdir = false;
    let mut needs_spawn = false;
    let mut needs_thread = false;
    let mut needs_sig_stop = false;
    let mut needs_vdso_time = false;
    let mut needs_env_get = false;
    let mut needs_str_eq = false;
    let mut needs_tcp_listen = false;
    let mut needs_tcp_connect = false;
    let mut needs_tcp_connect_ip = false;
    let mut needs_tcp_connect_ip_nb = false;
    let mut needs_udp_exchange = false;
    let mut needs_region = false;
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                match inst {
                    Inst::PrintI64 { .. } => needs_print_i64 = true,
                    Inst::SysReadEcho { .. } => needs_read_echo = true,
                    Inst::SysOpenRead { .. } => needs_open_read = true,
                    Inst::SysOpenWrite { .. } => needs_open_write = true,
                    Inst::SysUnlink { .. } => needs_unlink = true,
                    Inst::SysLink { .. } => needs_link = true,
                    Inst::SysSymlink { .. } => needs_symlink = true,
                    Inst::SysRename { .. } => needs_rename = true,
                    Inst::SysChmod { .. } => needs_chmod = true,
                    Inst::SysMkdir { .. } => needs_mkdir = true,
                    Inst::SysRmdir { .. } => needs_rmdir = true,
                    Inst::SysStat { .. } => needs_stat = true,
                    Inst::SysReaddir { .. } => needs_readdir = true,
                    Inst::SysSpawn { .. } => needs_spawn = true,
                    Inst::SysThreadSpawn { .. } | Inst::SysThreadJoin { .. } => needs_thread = true,
                    Inst::SysTrapStop { .. } => needs_sig_stop = true,
                    Inst::SysTimeNs { .. } | Inst::SysTimeWallMs { .. } => needs_vdso_time = true,
                    Inst::SysEnvGet { .. } => needs_env_get = true,
                    Inst::StrEq { .. } => needs_str_eq = true,
                    Inst::SysTcpListen { .. } => needs_tcp_listen = true,
                    Inst::SysTcpConnect { .. } => needs_tcp_connect = true,
                    Inst::SysTcpConnectIp { .. } => needs_tcp_connect_ip = true,
                    Inst::SysTcpConnectIpNb { .. } => needs_tcp_connect_ip_nb = true,
                    Inst::SysUdpExchange { .. } => needs_udp_exchange = true,
                    Inst::RegionEnter { .. } => needs_region = true,
                    _ => {}
                }
            }
        }
    }

    if needs_print_i64 {
        func_offsets.insert("__zev_print_i64".to_string(), enc.len());
        emit_print_i64_helper(&mut enc, abi);
    }
    if needs_read_echo {
        func_offsets.insert("__zev_read_echo".to_string(), enc.len());
        emit_read_echo_helper(&mut enc, abi);
    }
    if needs_open_read {
        func_offsets.insert("__zev_open_read".to_string(), enc.len());
        emit_open_helper(&mut enc, abi, 0, 0); // O_RDONLY, 0
    }
    if needs_open_write {
        func_offsets.insert("__zev_open_write".to_string(), enc.len());
        emit_open_helper(&mut enc, abi, abi.o_wronly_creat_trunc, 0o644);
    }
    if needs_unlink {
        func_offsets.insert("__zev_unlink".to_string(), enc.len());
        emit_path_syscall_helper(&mut enc, abi, abi.sys_unlink, 0);
    }
    if needs_link {
        func_offsets.insert("__zev_link".to_string(), enc.len());
        emit_path2_syscall_helper(&mut enc, abi, abi.sys_link);
    }
    if needs_symlink {
        func_offsets.insert("__zev_symlink".to_string(), enc.len());
        emit_path2_syscall_helper(&mut enc, abi, abi.sys_symlink);
    }
    if needs_rename {
        func_offsets.insert("__zev_rename".to_string(), enc.len());
        emit_path2_syscall_helper(&mut enc, abi, abi.sys_rename);
    }
    if needs_chmod {
        func_offsets.insert("__zev_chmod".to_string(), enc.len());
        emit_chmod_syscall_helper(&mut enc, abi, abi.sys_chmod);
    }
    if needs_mkdir {
        func_offsets.insert("__zev_mkdir".to_string(), enc.len());
        emit_path_syscall_helper(&mut enc, abi, abi.sys_mkdir, 0o755);
    }
    if needs_rmdir {
        func_offsets.insert("__zev_rmdir".to_string(), enc.len());
        emit_path_syscall_helper(&mut enc, abi, abi.sys_rmdir, 0);
    }
    if needs_stat {
        func_offsets.insert("__zev_stat".to_string(), enc.len());
        emit_stat_helper(&mut enc, abi);
    }
    if needs_readdir {
        func_offsets.insert("__zev_readdir".to_string(), enc.len());
        emit_readdir_helper(&mut enc, abi);
    }
    if needs_spawn {
        func_offsets.insert("__zev_spawn".to_string(), enc.len());
        emit_spawn_helper(&mut enc, abi);
    }
    if needs_env_get {
        func_offsets.insert("__zev_env_get".to_string(), enc.len());
        emit_env_get_helper(&mut enc, abi);
    }
    if needs_str_eq {
        func_offsets.insert("__zev_str_eq".to_string(), enc.len());
        emit_str_eq_helper(&mut enc);
    }
    if needs_tcp_listen {
        func_offsets.insert("__zev_tcp_listen".to_string(), enc.len());
        emit_tcp_listen_helper(&mut enc, abi);
    }
    if needs_tcp_connect {
        func_offsets.insert("__zev_tcp_connect".to_string(), enc.len());
        emit_tcp_connect_helper(&mut enc, abi);
    }
    if needs_tcp_connect_ip {
        func_offsets.insert("__zev_tcp_connect_ip".to_string(), enc.len());
        emit_tcp_connect_ip_helper(&mut enc, abi);
    }
    if needs_tcp_connect_ip_nb {
        func_offsets.insert("__zev_tcp_connect_ip_nb".to_string(), enc.len());
        emit_tcp_connect_ip_nb_helper(&mut enc, abi);
    }
    if needs_udp_exchange {
        func_offsets.insert("__zev_udp_exchange".to_string(), enc.len());
        emit_udp_exchange_helper(&mut enc, abi);
    }
    if needs_region {
        func_offsets.insert("__zev_region_grow".to_string(), enc.len());
        emit_region_grow_helper(&mut enc, abi, true, false);
        func_offsets.insert("__zev_region_free".to_string(), enc.len());
        emit_region_free_helper(&mut enc, abi, true, false);
        func_offsets.insert("__zev_vec_grow".to_string(), enc.len());
        emit_vec_grow_helper(&mut enc);
        func_offsets.insert("__zev_sbuf_grow".to_string(), enc.len());
        emit_sbuf_grow_helper(&mut enc);
    }
    if needs_win_args {
        func_offsets.insert("__zev_win_init_args".to_string(), enc.len());
        emit_win_init_args_helper(&mut enc);
    }
    if needs_thread {
        func_offsets.insert("__zev_thread_spawn".to_string(), enc.len());
        emit_thread_spawn_helper(&mut enc, abi);
        func_offsets.insert("__zev_thread_join".to_string(), enc.len());
        emit_thread_join_helper(&mut enc, abi);
    }
    if needs_sig_stop {
        func_offsets.insert("__zev_sig_stop_handler".to_string(), enc.len());
        emit_sig_stop_handler_helper(&mut enc);
        func_offsets.insert("__zev_sig_restorer".to_string(), enc.len());
        emit_sig_restorer_helper(&mut enc);
    }
    if needs_vdso_time {
        func_offsets.insert("__zev_vdso_clock_gettime".to_string(), enc.len());
        emit_vdso_clock_gettime_helper(&mut enc, abi);
    }

    // Append .rodata string literals right after .text inside the same PT_LOAD segment
    let mut str_offsets: Vec<usize> = Vec::with_capacity(module.strings.len());
    for s in &module.strings {
        str_offsets.push(enc.len());
        enc.emit(s);
    }
    let mut trap_msg_offsets: Vec<usize> = Vec::with_capacity(trap_msgs.len());
    for m in &trap_msgs {
        trap_msg_offsets.push(enc.len());
        enc.emit(m);
    }

    // Patch all fixups (rel32 branches/calls and abs64 rodata/IAT addresses)
    let total_text_len = enc.code.len();
    for fx in enc.fixups {
        if fx.is_abs64 {
            let vaddr = match fx.target {
                FixupTarget::StrAddr(StrId(sid)) => {
                    VADDR_BASE + CODE_OFFSET + str_offsets[sid as usize] as u64
                }
                FixupTarget::PeIat(import_idx) => pe::pe_iat_vaddr(total_text_len, import_idx),
                FixupTarget::PeBss => {
                    if target == Target::WindowsX86_64 {
                        pe::pe_bss_vaddr(total_text_len)
                    } else {
                        BSS_VADDR
                    }
                }
                _ => unreachable!(),
            };
            enc.code[fx.patch_offset..fx.patch_offset + 8].copy_from_slice(&vaddr.to_le_bytes());
        } else {
            let target_addr = match fx.target {
                FixupTarget::Func(name) => match func_offsets.get(&name) {
                    Some(&off) => off,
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
                FixupTarget::StrAddr(_)
                | FixupTarget::GotPcrel(_)
                | FixupTarget::PeIat(_)
                | FixupTarget::PeBss => {
                    unreachable!()
                }
            };
            let next_ip = fx.patch_offset + 4;
            let rel = (target_addr as i64) - (next_ip as i64);
            let rel32 = i32::try_from(rel).expect("branch target out of rel32 range");
            enc.code[fx.patch_offset..fx.patch_offset + 4].copy_from_slice(&rel32.to_le_bytes());
        }
    }

    if diags.is_empty() {
        let mut sorted: Vec<(String, usize)> = func_offsets
            .into_iter()
            .chain(std::iter::once(("_start".to_string(), entry_offset)))
            .collect();
        sorted.sort_by_key(|(_, off)| *off);
        let mut func_syms = Vec::with_capacity(sorted.len());
        let loc_map: HashMap<&str, (&str, u32)> = module
            .funcs
            .iter()
            .filter_map(|f| f.file.as_deref().map(|fp| (f.name.as_str(), (fp, f.line))))
            .collect();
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
        Ok(AsmOutput {
            code: enc.code,
            entry_offset,
            func_syms,
            func_locs: final_locs,
        })
    } else {
        Err(diags)
    }
}

/// Compile an IR module containing `extern "C"` declarations into a relocatable
/// x86-64 object payload (`.text` + `.rodata` + relocations) for Linux or macOS.
pub fn compile_module_object(
    module: &IrModule,
) -> Result<crate::format::elf_obj::ObjInput, Vec<Diagnostic>> {
    compile_module_object_for_target(module, Target::LinuxX86_64)
}

pub fn compile_module_object_for_target(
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
    use crate::format::elf_obj::{
        ObjInput, ObjReloc, R_X86_64_64, R_X86_64_GOTPCREL, R_X86_64_PLT32,
    };

    let abi = SysAbi::for_target(target);
    let mut enc = Encoder::new();
    let mut diags = Vec::new();
    let mut func_offsets: HashMap<String, usize> = HashMap::new();
    let mut block_offsets: HashMap<(usize, BlockId), usize> = HashMap::new();

    let needs_region_early = module.funcs.iter().any(|f| {
        f.blocks.iter().any(|bb| {
            bb.insts
                .iter()
                .any(|i| matches!(i, Inst::RegionEnter { .. }))
        })
    });
    let mut extern_syms_set: std::collections::HashSet<String> =
        module.externs.iter().cloned().collect();
    if freestanding && needs_region_early {
        extern_syms_set.insert("__zev_alloc_pages".to_string());
        extern_syms_set.insert("__zev_free_pages".to_string());
    }
    let mut obj_trap_msgs: Vec<Vec<u8>> = Vec::new();
    let mut obj_stmt_locs: Vec<(u64, u64, String, u32)> = Vec::new();
    for (func_idx, func) in module.funcs.iter().enumerate() {
        func_offsets.insert(func.name.clone(), enc.len());
        compile_func(
            &mut enc,
            func_idx,
            func,
            abi,
            &extern_syms_set,
            &mut block_offsets,
            &mut diags,
            false,
            freestanding,
            false,
            &mut obj_trap_msgs,
            &mut obj_stmt_locs,
        );
    }

    let trap_offset = enc.len();
    enc.emit_ud2();

    // Emit any referenced runtime helpers
    let mut needs_print_i64 = false;
    let mut needs_str_eq = false;
    let mut needs_region = false;
    let mut needs_tcp_listen = false;
    let mut needs_tcp_connect = false;
    let mut needs_tcp_connect_ip = false;
    let mut needs_tcp_connect_ip_nb = false;
    let mut needs_udp_exchange = false;
    let mut needs_env_get = false;
    let mut needs_open_read = false;
    let mut needs_open_write = false;
    let mut needs_unlink = false;
    let mut needs_link = false;
    let mut needs_symlink = false;
    let mut needs_rename = false;
    let mut needs_chmod = false;
    let mut needs_mkdir = false;
    let mut needs_rmdir = false;
    let mut needs_stat = false;
    let mut needs_readdir = false;
    let mut needs_spawn = false;
    let mut needs_thread = false;
    let mut needs_sig_stop = false;
    let mut needs_vdso_time = false;
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                match inst {
                    Inst::PrintI64 { .. } => needs_print_i64 = true,
                    Inst::StrEq { .. } => needs_str_eq = true,
                    Inst::RegionEnter { .. } => needs_region = true,
                    Inst::SysTcpListen { .. } => needs_tcp_listen = true,
                    Inst::SysTcpConnect { .. } => needs_tcp_connect = true,
                    Inst::SysTcpConnectIp { .. } => needs_tcp_connect_ip = true,
                    Inst::SysTcpConnectIpNb { .. } => needs_tcp_connect_ip_nb = true,
                    Inst::SysUdpExchange { .. } => needs_udp_exchange = true,
                    Inst::SysEnvGet { .. } => needs_env_get = true,
                    Inst::SysOpenRead { .. } => needs_open_read = true,
                    Inst::SysOpenWrite { .. } => needs_open_write = true,
                    Inst::SysUnlink { .. } => needs_unlink = true,
                    Inst::SysLink { .. } => needs_link = true,
                    Inst::SysSymlink { .. } => needs_symlink = true,
                    Inst::SysRename { .. } => needs_rename = true,
                    Inst::SysChmod { .. } => needs_chmod = true,
                    Inst::SysMkdir { .. } => needs_mkdir = true,
                    Inst::SysRmdir { .. } => needs_rmdir = true,
                    Inst::SysStat { .. } => needs_stat = true,
                    Inst::SysReaddir { .. } => needs_readdir = true,
                    Inst::SysSpawn { .. } => needs_spawn = true,
                    Inst::SysThreadSpawn { .. } | Inst::SysThreadJoin { .. } => needs_thread = true,
                    Inst::SysTrapStop { .. } => needs_sig_stop = true,
                    Inst::SysTimeNs { .. } | Inst::SysTimeWallMs { .. } => needs_vdso_time = true,
                    _ => {}
                }
            }
        }
    }
    if needs_print_i64 {
        func_offsets.insert("__zev_print_i64".to_string(), enc.len());
        emit_print_i64_helper(&mut enc, abi);
    }
    if needs_str_eq {
        func_offsets.insert("__zev_str_eq".to_string(), enc.len());
        emit_str_eq_helper(&mut enc);
    }
    if needs_tcp_listen {
        func_offsets.insert("__zev_tcp_listen".to_string(), enc.len());
        emit_tcp_listen_helper(&mut enc, abi);
    }
    if needs_tcp_connect {
        func_offsets.insert("__zev_tcp_connect".to_string(), enc.len());
        emit_tcp_connect_helper(&mut enc, abi);
    }
    if needs_tcp_connect_ip {
        func_offsets.insert("__zev_tcp_connect_ip".to_string(), enc.len());
        emit_tcp_connect_ip_helper(&mut enc, abi);
    }
    if needs_tcp_connect_ip_nb {
        func_offsets.insert("__zev_tcp_connect_ip_nb".to_string(), enc.len());
        emit_tcp_connect_ip_nb_helper(&mut enc, abi);
    }
    if needs_udp_exchange {
        func_offsets.insert("__zev_udp_exchange".to_string(), enc.len());
        emit_udp_exchange_helper(&mut enc, abi);
    }
    let mut extra_extern_syms: Vec<String> = Vec::new();
    if needs_env_get {
        if target == Target::LinuxX86_64 {
            func_offsets.insert("__zev_env_get".to_string(), enc.len());
            emit_env_get_helper_object(&mut enc, abi);
            if !module.externs.iter().any(|s| s == "environ") {
                extra_extern_syms.push("environ".to_string());
            }
        } else {
            // Non-Linux object targets return None safely until target-specific environ wiring lands.
            func_offsets.insert("__zev_env_get".to_string(), enc.len());
            enc.emit(&[0x31, 0xC0]); // xor eax, eax (tag = 0 / None)
            enc.emit(&[0x31, 0xD2]); // xor edx, edx
            enc.emit(&[0x31, 0xC9]); // xor ecx, ecx
            enc.emit_ret();
        }
    }
    if needs_open_read {
        func_offsets.insert("__zev_open_read".to_string(), enc.len());
        emit_open_helper(&mut enc, abi, 0, 0);
    }
    if needs_open_write {
        func_offsets.insert("__zev_open_write".to_string(), enc.len());
        emit_open_helper(&mut enc, abi, abi.o_wronly_creat_trunc, 0o644);
    }
    if needs_unlink {
        func_offsets.insert("__zev_unlink".to_string(), enc.len());
        emit_path_syscall_helper(&mut enc, abi, abi.sys_unlink, 0);
    }
    if needs_link {
        func_offsets.insert("__zev_link".to_string(), enc.len());
        emit_path2_syscall_helper(&mut enc, abi, abi.sys_link);
    }
    if needs_symlink {
        func_offsets.insert("__zev_symlink".to_string(), enc.len());
        emit_path2_syscall_helper(&mut enc, abi, abi.sys_symlink);
    }
    if needs_rename {
        func_offsets.insert("__zev_rename".to_string(), enc.len());
        emit_path2_syscall_helper(&mut enc, abi, abi.sys_rename);
    }
    if needs_chmod {
        func_offsets.insert("__zev_chmod".to_string(), enc.len());
        emit_chmod_syscall_helper(&mut enc, abi, abi.sys_chmod);
    }
    if needs_mkdir {
        func_offsets.insert("__zev_mkdir".to_string(), enc.len());
        emit_path_syscall_helper(&mut enc, abi, abi.sys_mkdir, 0o755);
    }
    if needs_rmdir {
        func_offsets.insert("__zev_rmdir".to_string(), enc.len());
        emit_path_syscall_helper(&mut enc, abi, abi.sys_rmdir, 0);
    }
    if needs_stat {
        func_offsets.insert("__zev_stat".to_string(), enc.len());
        emit_stat_helper(&mut enc, abi);
    }
    if needs_readdir {
        func_offsets.insert("__zev_readdir".to_string(), enc.len());
        emit_readdir_helper(&mut enc, abi);
    }
    if needs_spawn {
        func_offsets.insert("__zev_spawn".to_string(), enc.len());
        emit_spawn_helper(&mut enc, abi);
    }
    if needs_thread {
        func_offsets.insert("__zev_thread_spawn".to_string(), enc.len());
        emit_thread_spawn_helper(&mut enc, abi);
        func_offsets.insert("__zev_thread_join".to_string(), enc.len());
        emit_thread_join_helper(&mut enc, abi);
    }
    if needs_sig_stop {
        func_offsets.insert("__zev_sig_stop_handler".to_string(), enc.len());
        emit_sig_stop_handler_helper(&mut enc);
        func_offsets.insert("__zev_sig_restorer".to_string(), enc.len());
        emit_sig_restorer_helper(&mut enc);
    }
    if needs_vdso_time {
        func_offsets.insert("__zev_vdso_clock_gettime".to_string(), enc.len());
        emit_vdso_clock_gettime_helper(&mut enc, abi);
    }
    if needs_region {
        func_offsets.insert("__zev_region_grow".to_string(), enc.len());
        emit_region_grow_helper(&mut enc, abi, false, freestanding);
        func_offsets.insert("__zev_region_free".to_string(), enc.len());
        emit_region_free_helper(&mut enc, abi, false, freestanding);
        func_offsets.insert("__zev_vec_grow".to_string(), enc.len());
        emit_vec_grow_helper(&mut enc);
        func_offsets.insert("__zev_sbuf_grow".to_string(), enc.len());
        emit_sbuf_grow_helper(&mut enc);
        if freestanding {
            for hook in ["__zev_alloc_pages", "__zev_free_pages"] {
                if !module.externs.iter().any(|s| s == hook) {
                    extra_extern_syms.push(hook.to_string());
                }
            }
        }
    }

    let mut rodata = Vec::new();
    let mut str_offsets: Vec<usize> = Vec::with_capacity(module.strings.len());
    for s in &module.strings {
        str_offsets.push(rodata.len());
        rodata.extend_from_slice(s);
    }

    let mut extern_set: std::collections::HashSet<&str> =
        module.externs.iter().map(|s| s.as_str()).collect();
    if freestanding && needs_region {
        extern_set.insert("__zev_alloc_pages");
        extern_set.insert("__zev_free_pages");
    }
    let has_main = func_offsets.contains_key("main");
    let mut relocs = Vec::new();
    let main_offset = if !freestanding && target == Target::LinuxX86_64 && has_main {
        let wrap_off = enc.len();
        // SysV C main(argc: rdi, argv: rsi, envp: rdx) -> save to __zev_bss, jmp zev main
        enc.emit_mov_reg_pe_bss_fixup(Reg::Rax);
        enc.emit(&[0x48, 0x89, 0x38]); // mov [rax], rdi (argc)
        enc.emit(&[0x48, 0x89, 0x70, 0x08]); // mov [rax + 8], rsi (argv)
        enc.emit(&[0x48, 0x89, 0x50, 0x10]); // mov [rax + 16], rdx (envp)
        enc.emit_jmp_fixup(FixupTarget::Func("main".to_string()));
        wrap_off as u64
    } else {
        *func_offsets.get("main").unwrap_or(&0) as u64
    };

    for fx in enc.fixups {
        if fx.is_abs64 {
            match fx.target {
                FixupTarget::StrAddr(StrId(sid)) => {
                    relocs.push(ObjReloc {
                        offset: fx.patch_offset as u64,
                        sym_name: String::new(),
                        r_type: R_X86_64_64,
                        addend: str_offsets[sid as usize] as i64,
                        is_rodata: true,
                    });
                }
                FixupTarget::PeBss => {
                    relocs.push(ObjReloc {
                        offset: fx.patch_offset as u64,
                        sym_name: "__zev_bss".to_string(),
                        r_type: R_X86_64_64,
                        addend: 0,
                        is_rodata: false,
                    });
                }
                _ => {
                    diags.push(Diagnostic::new(
                        "Z3003",
                        "unsupported absolute relocation in ELF64 object output",
                        crate::diag::Span::new(0, 0),
                    ));
                }
            }
        } else {
            let target_addr = match fx.target {
                FixupTarget::Func(ref name) if extern_set.contains(name.as_str()) => {
                    relocs.push(ObjReloc {
                        offset: fx.patch_offset as u64,
                        sym_name: name.clone(),
                        r_type: R_X86_64_PLT32,
                        addend: -4,
                        is_rodata: false,
                    });
                    continue;
                }
                FixupTarget::Func(name) => match func_offsets.get(&name) {
                    Some(&off) => off,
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
                FixupTarget::GotPcrel(name) => {
                    relocs.push(ObjReloc {
                        offset: fx.patch_offset as u64,
                        sym_name: name,
                        r_type: R_X86_64_GOTPCREL,
                        addend: -4,
                        is_rodata: false,
                    });
                    continue;
                }
                FixupTarget::Trap => trap_offset,
                FixupTarget::TrapStub(_) | FixupTarget::TrapMsg(_) => unreachable!(),
                FixupTarget::PeBss => {
                    relocs.push(ObjReloc {
                        offset: fx.patch_offset as u64,
                        sym_name: "__zev_bss".to_string(),
                        r_type: R_X86_64_64,
                        addend: 0,
                        is_rodata: false,
                    });
                    continue;
                }
                FixupTarget::StrAddr(_) | FixupTarget::PeIat(_) => {
                    unreachable!()
                }
            };
            let next_ip = fx.patch_offset + 4;
            let rel = (target_addr as i64) - (next_ip as i64);
            let rel32 = i32::try_from(rel).expect("branch target out of rel32 range");
            enc.code[fx.patch_offset..fx.patch_offset + 4].copy_from_slice(&rel32.to_le_bytes());
        }
    }

    let mut export_syms: Vec<(String, u64)> = Vec::new();
    for f in &module.funcs {
        if let Some(ref sym) = f.export_name
            && let Some(&off) = func_offsets.get(&f.name)
        {
            export_syms.push((sym.clone(), off as u64));
        }
    }
    let mut extern_syms = module.externs.clone();
    extern_syms.extend(extra_extern_syms);
    if diags.is_empty() {
        Ok(ObjInput {
            text: enc.code,
            rodata,
            data: Vec::new(),
            bss_size: if freestanding { 0 } else { 128 },
            has_main,
            main_offset,
            export_syms,
            extern_syms,
            relocs,
        })
    } else {
        Err(diags)
    }
}
