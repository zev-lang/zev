use std::collections::{HashMap, HashSet};

use crate::diag::Diagnostic;
use crate::ir::*;
use crate::pe;
use crate::Target;

const VADDR_BASE: u64 = 0x0040_0000;
const BSS_VADDR: u64 = 0x0060_0000;
const CODE_OFFSET: u64 = 0x1000;

/// Hardware x86-64 GPR encoding (0..=15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Reg {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rbx = 3,
    Rsp = 4,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R12 = 12,
    R13 = 13,
    R14 = 14,
    R15 = 15,
}

impl Reg {
    fn low(self) -> u8 {
        (self as u8) & 7
    }
    fn hi(self) -> bool {
        (self as u8) >= 8
    }
}

const REGION_BYTES: i32 = 1024 * 1024; // 1 MiB lexical bump arena
const SBUF_MAX_CAP: i32 = REGION_BYTES - 32;

const ARG_REGS: [Reg; 6] = [Reg::Rdi, Reg::Rsi, Reg::Rdx, Reg::Rcx, Reg::R8, Reg::R9];
const CALLEE_SAVED: [Reg; 5] = [Reg::Rbx, Reg::R12, Reg::R13, Reg::R14, Reg::R15];

enum FixupTarget {
    Func(String),
    Block(usize, BlockId),
    Trap,
    StrAddr(StrId),
    PeIat(usize),
    PeBss,
}

struct Fixup {
    patch_offset: usize,
    is_abs64: bool,
    target: FixupTarget,
}

pub struct AsmOutput {
    pub code: Vec<u8>,
    pub entry_offset: usize,
}

#[derive(Clone, Copy)]
struct SysAbi {
    target: Target,
    sys_read: u32,
    sys_write: u32,
    sys_open: u32,
    sys_close: u32,
    sys_mmap: u32,
    sys_munmap: u32,
    sys_exit: u32,
    mmap_flags: u32,
    o_wronly_creat_trunc: u32,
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
                mmap_flags: 0x22, // MAP_PRIVATE | MAP_ANONYMOUS (Linux)
                o_wronly_creat_trunc: 0x241,
            },
        }
    }
}

pub fn compile_module(module: &IrModule) -> Result<AsmOutput, Vec<Diagnostic>> {
    compile_module_for_target(module, Target::LinuxX86_64)
}

pub fn compile_module_for_target(
    module: &IrModule,
    target: Target,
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
        // POSIX SysV _start: save argc/argv to BSS, call main, sys_exit
        enc.emit(&[0x48, 0x8B, 0x04, 0x24]); // mov rax, [rsp] (argc)
        enc.emit_mov_r_imm64(Reg::Rcx, BSS_VADDR as i64);
        enc.emit(&[0x48, 0x89, 0x01]); // mov [rcx], rax
        enc.emit(&[0x48, 0x8D, 0x44, 0x24, 0x08]); // lea rax, [rsp + 8] (argv)
        enc.emit(&[0x48, 0x89, 0x41, 0x08]); // mov [rcx + 8], rax
        enc.emit_call_fixup(FixupTarget::Func("main".to_string()));
        enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
        enc.emit_mov_eax_imm32(abi.sys_exit);
        enc.emit_syscall();
    }

    let mut func_offsets: HashMap<String, usize> = HashMap::new();
    let mut block_offsets: HashMap<(usize, BlockId), usize> = HashMap::new();

    for (func_idx, func) in module.funcs.iter().enumerate() {
        func_offsets.insert(func.name.clone(), enc.len());
        compile_func(&mut enc, func_idx, func, abi, &mut block_offsets, &mut diags);
    }

    // Shared hardware trap stub for checked overflow / div-by-zero / arena OOM
    let trap_offset = enc.len();
    enc.emit_ud2();

    // Dead-strip runtime helpers: emit only the helpers actually referenced by IR.
    let mut needs_print_i64 = false;
    let mut needs_read_echo = false;
    let mut needs_open_read = false;
    let mut needs_open_write = false;
    let mut needs_str_eq = false;
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                match inst {
                    Inst::PrintI64 { .. } => needs_print_i64 = true,
                    Inst::SysReadEcho { .. } => needs_read_echo = true,
                    Inst::SysOpenRead { .. } => needs_open_read = true,
                    Inst::SysOpenWrite { .. } => needs_open_write = true,
                    Inst::StrEq { .. } => needs_str_eq = true,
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
    if needs_str_eq {
        func_offsets.insert("__zev_str_eq".to_string(), enc.len());
        emit_str_eq_helper(&mut enc);
    }
    if needs_win_args {
        func_offsets.insert("__zev_win_init_args".to_string(), enc.len());
        emit_win_init_args_helper(&mut enc);
    }

    // Append .rodata string literals right after .text inside the same PT_LOAD segment
    let mut str_offsets: Vec<usize> = Vec::with_capacity(module.strings.len());
    for s in &module.strings {
        str_offsets.push(enc.len());
        enc.emit(s);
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
                FixupTarget::PeBss => pe::pe_bss_vaddr(total_text_len),
                _ => unreachable!(),
            };
            enc.code[fx.patch_offset..fx.patch_offset + 8].copy_from_slice(&vaddr.to_le_bytes());
        } else {
            let target_addr = match fx.target {
                FixupTarget::Func(name) => *func_offsets.get(&name).unwrap_or(&trap_offset),
                FixupTarget::Block(fi, bi) => *block_offsets.get(&(fi, bi)).unwrap_or(&trap_offset),
                FixupTarget::Trap => trap_offset,
                FixupTarget::StrAddr(_) | FixupTarget::PeIat(_) | FixupTarget::PeBss => {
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
        Ok(AsmOutput {
            code: enc.code,
            entry_offset,
        })
    } else {
        Err(diags)
    }
}

/// Promote up to 5 non-address-taken 1-word slots into callee-saved registers,
/// and return the remaining free callee-saved registers for linear-scan VReg allocation.
fn allocate_slot_regs(func: &IrFunc) -> (HashMap<SlotId, Reg>, Vec<Reg>, Vec<Reg>) {
    let mut pinned: HashSet<SlotId> = HashSet::new();
    let mut uses: HashMap<SlotId, usize> = HashMap::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            match inst {
                Inst::AddrOfSlot { slot, .. } => {
                    pinned.insert(*slot);
                }
                Inst::RegionEnter { state_slot }
                | Inst::RegionAlloc { state_slot, .. }
                | Inst::RegionExit { state_slot }
                | Inst::VecNew { state_slot, .. }
                | Inst::SBufNew { state_slot, .. } => {
                    pinned.insert(*state_slot);
                }
                Inst::LoadSlot { slot, .. } | Inst::StoreSlot { slot, .. } => {
                    *uses.entry(*slot).or_insert(0) += 1;
                }
                _ => {}
            }
        }
    }

    let mut candidates: Vec<(SlotId, usize)> = func
        .slot_words
        .iter()
        .enumerate()
        .filter_map(|(i, &words)| {
            let sid = SlotId(i as u32);
            if words == 1 && !pinned.contains(&sid) {
                let u = *uses.get(&sid).unwrap_or(&0);
                if u > 0 {
                    return Some((sid, u));
                }
            }
            None
        })
        .collect();

    candidates.sort_by_key(|a| std::cmp::Reverse(a.1));

    let mut map = HashMap::new();
    let mut used_regs = Vec::new();
    let mut free_regs = Vec::new();
    for (idx, &reg) in CALLEE_SAVED.iter().enumerate() {
        if let Some((sid, _)) = candidates.get(idx) {
            map.insert(*sid, reg);
            used_regs.push(reg);
        } else {
            free_regs.push(reg);
        }
    }
    (map, used_regs, free_regs)
}

/// Classic Poletto-Sarkar linear-scan register allocator for single-block scalar VRegs
/// using remaining callee-saved registers (so values survive across `call` instructions!).
fn linear_scan_vregs(
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
    vreg_uses: &HashMap<VReg, usize>,
    available_regs: &[Reg],
) -> (HashMap<VReg, Reg>, Vec<Reg>) {
    let mut assigned = HashMap::new();
    let mut used_by_vregs = Vec::new();
    if available_regs.is_empty() {
        return (assigned, used_by_vregs);
    }

    // Build [def_idx, last_use_idx] intervals per basic block for VRegs that actually
    // cross at least one instruction (gap > 1) or span a call.
    let mut intervals: Vec<(VReg, usize, usize)> = Vec::new();
    let mut global_idx = 0usize;

    for bb in &func.blocks {
        let mut defs: HashMap<VReg, usize> = HashMap::new();
        let mut last_use: HashMap<VReg, usize> = HashMap::new();
        let mut has_call_between: HashSet<VReg> = HashSet::new();
        let mut calls_seen: Vec<usize> = Vec::new();

        for inst in &bb.insts {
            let cur = global_idx;
            global_idx += 1;

            let record = |v: VReg,
                          defs: &HashMap<VReg, usize>,
                          last_use: &mut HashMap<VReg, usize>,
                          has_call_between: &mut HashSet<VReg>,
                          calls_seen: &[usize]| {
                if let Some(&d) = defs.get(&v) {
                    last_use.insert(v, cur);
                    if calls_seen.iter().any(|&c| c > d && c < cur) {
                        has_call_between.insert(v);
                    }
                }
            };

            match inst {
                Inst::StoreSlot { src, .. }
                | Inst::Neg { src, .. }
                | Inst::FNeg { src, .. }
                | Inst::Not { src, .. } => record(*src, &defs, &mut last_use, &mut has_call_between, &calls_seen),
                Inst::Add { lhs, rhs, .. }
                | Inst::Sub { lhs, rhs, .. }
                | Inst::Mul { lhs, rhs, .. }
                | Inst::Div { lhs, rhs, .. }
                | Inst::Rem { lhs, rhs, .. }
                | Inst::BitAnd { lhs, rhs, .. }
                | Inst::BitOr { lhs, rhs, .. }
                | Inst::BitXor { lhs, rhs, .. }
                | Inst::Shl { lhs, rhs, .. }
                | Inst::Shr { lhs, rhs, .. }
                | Inst::FAdd { lhs, rhs, .. }
                | Inst::FSub { lhs, rhs, .. }
                | Inst::FMul { lhs, rhs, .. }
                | Inst::FDiv { lhs, rhs, .. }
                | Inst::Cmp { lhs, rhs, .. }
                | Inst::FCmp { lhs, rhs, .. } => {
                    record(*lhs, &defs, &mut last_use, &mut has_call_between, &calls_seen);
                    record(*rhs, &defs, &mut last_use, &mut has_call_between, &calls_seen);
                }
                Inst::Call { args, .. } | Inst::Call2 { args, .. } => {
                    for a in args {
                        record(*a, &defs, &mut last_use, &mut has_call_between, &calls_seen);
                    }
                    calls_seen.push(cur);
                }
                _ => {}
            }

            // Record eligible single-word defs (skip ConstInt/ConstBool/LoadSlot — handled by val_cache).
            let def = match inst {
                Inst::Add { dst, .. }
                | Inst::Sub { dst, .. }
                | Inst::Mul { dst, .. }
                | Inst::Div { dst, .. }
                | Inst::FAdd { dst, .. }
                | Inst::FSub { dst, .. }
                | Inst::FMul { dst, .. }
                | Inst::FDiv { dst, .. }
                | Inst::Call { dst: Some(dst), .. }
                | Inst::BitAnd { dst, .. }
                | Inst::BitOr { dst, .. }
                | Inst::BitXor { dst, .. }
                | Inst::Shl { dst, .. }
                | Inst::Shr { dst, .. } => Some(*dst),
                _ => None,
            };
            if let Some(d) = def
                && !cross_block_vregs.contains(&d) && vreg_uses.get(&d).copied().unwrap_or(0) >= 1 {
                    defs.insert(d, cur);
                }
        }

        let term_idx = global_idx;
        global_idx += 1;
        if let Terminator::Ret(Some(v)) = &bb.term
            && let Some(&d) = defs.get(v) {
                last_use.insert(*v, term_idx);
                if calls_seen.iter().any(|&c| c > d && c < term_idx) {
                    has_call_between.insert(*v);
                }
            }

        for (v, d) in defs {
            if let Some(&u) = last_use.get(&v) {
                // Only promote VRegs that actually span a call or multiple instructions (avoid stealing from rax-forwarding).
                if has_call_between.contains(&v) || u > d + 1 {
                    intervals.push((v, d, u));
                }
            }
        }
    }

    intervals.sort_by_key(|&(_, start, _)| start);
    let mut free_pool: Vec<Reg> = available_regs.to_vec();
    let mut active: Vec<(VReg, usize, Reg)> = Vec::new(); // (vreg, end, reg)
    let mut ever_used: HashSet<u8> = HashSet::new();

    for (v, start, end) in intervals {
        // Expire finished intervals
        let mut i = 0;
        while i < active.len() {
            if active[i].1 < start {
                let (_, _, r) = active.remove(i);
                free_pool.push(r);
            } else {
                i += 1;
            }
        }
        if let Some(reg) = free_pool.pop() {
            assigned.insert(v, reg);
            active.push((v, end, reg));
            if ever_used.insert(reg as u8) {
                used_by_vregs.push(reg);
            }
        }
    }

    (assigned, used_by_vregs)
}

#[derive(Clone, Copy)]
enum ValLoc {
    Imm(i64),
    Reg(Reg),
    Stack(i32),
}

fn fits_i32(v: i64) -> Option<i32> {
    i32::try_from(v).ok()
}

fn compile_func(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    abi: SysAbi,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
    _diags: &mut Vec<Diagnostic>,
) {
    let (slot_regs, mut used_callee_regs, free_callee_regs) = allocate_slot_regs(func);

    // Count global vreg uses and detect cross-block vregs (must be spilled to stack slot).
    let mut vreg_def_bb: HashMap<VReg, BlockId> = HashMap::new();
    let mut vreg_uses: HashMap<VReg, usize> = HashMap::new();
    let mut cross_block_vregs: HashSet<VReg> = HashSet::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            let def = match inst {
                Inst::ConstInt { dst, .. }
                | Inst::ConstBool { dst, .. }
                | Inst::LoadSlot { dst, .. }
                | Inst::Add { dst, .. }
                | Inst::Sub { dst, .. }
                | Inst::Mul { dst, .. }
                | Inst::Div { dst, .. }
                | Inst::Rem { dst, .. }
                | Inst::BitAnd { dst, .. }
                | Inst::BitOr { dst, .. }
                | Inst::BitXor { dst, .. }
                | Inst::Shl { dst, .. }
                | Inst::Shr { dst, .. }
                | Inst::Neg { dst, .. }
                | Inst::FNeg { dst, .. }
                | Inst::Not { dst, .. }
                | Inst::Cmp { dst, .. }
                | Inst::FCmp { dst, .. }
                | Inst::FAdd { dst, .. }
                | Inst::FSub { dst, .. }
                | Inst::FMul { dst, .. }
                | Inst::FDiv { dst, .. }
                | Inst::Call { dst: Some(dst), .. }
                | Inst::LoadMem { dst, .. }
                | Inst::VecGet { dst, .. }
                | Inst::VecLen { dst, .. }
                | Inst::Argc { dst }
                | Inst::StrEq { dst, .. }
                | Inst::StrByteAt { dst, .. }
                | Inst::Cast { dst, .. } => Some(*dst),
                _ => None,
            };
            if let Some(d) = def {
                vreg_def_bb.insert(d, bb.id);
            }
        }
    }
    let mut record_use = |v: VReg, bb_id: BlockId| {
        *vreg_uses.entry(v).or_insert(0) += 1;
        if let Some(&def_bb) = vreg_def_bb.get(&v)
            && def_bb != bb_id {
                cross_block_vregs.insert(v);
            }
    };
    for bb in &func.blocks {
        for inst in &bb.insts {
            match inst {
                Inst::StoreSlot { src, .. }
                | Inst::Neg { src, .. }
                | Inst::FNeg { src, .. }
                | Inst::Not { src, .. }
                | Inst::Cast { src, .. } => record_use(*src, bb.id),
                Inst::LoadMem { ptr, .. } => record_use(*ptr, bb.id),
                Inst::StoreMem { ptr, src, .. } => {
                    record_use(*ptr, bb.id);
                    record_use(*src, bb.id);
                }
                Inst::WriteStr { ptr, len, .. } => {
                    record_use(*ptr, bb.id);
                    record_use(*len, bb.id);
                }
                Inst::PrintI64 { val, .. } => record_use(*val, bb.id),
                Inst::Exit { code } => record_use(*code, bb.id),
                Inst::SysOpenRead {
                    path_ptr, path_len, ..
                }
                | Inst::SysOpenWrite {
                    path_ptr, path_len, ..
                } => {
                    record_use(*path_ptr, bb.id);
                    record_use(*path_len, bb.id);
                }
                Inst::SysWriteFd { fd, ptr, len, .. } => {
                    record_use(*fd, bb.id);
                    record_use(*ptr, bb.id);
                    record_use(*len, bb.id);
                }
                Inst::SysClose { fd, .. } => record_use(*fd, bb.id),
                Inst::SysReadEcho { fd, .. } => record_use(*fd, bb.id),
                Inst::SysReadFd { fd, buf_ptr, .. } => {
                    record_use(*fd, bb.id);
                    record_use(*buf_ptr, bb.id);
                }
                Inst::ArgAt { idx, .. } => record_use(*idx, bb.id),
                Inst::StrEq {
                    a_ptr,
                    a_len,
                    b_ptr,
                    b_len,
                    ..
                } => {
                    record_use(*a_ptr, bb.id);
                    record_use(*a_len, bb.id);
                    record_use(*b_ptr, bb.id);
                    record_use(*b_len, bb.id);
                }
                Inst::StrByteAt { ptr, len, idx, .. } => {
                    record_use(*ptr, bb.id);
                    record_use(*len, bb.id);
                    record_use(*idx, bb.id);
                }
                Inst::StrSlice {
                    ptr,
                    len,
                    start,
                    end,
                    ..
                } => {
                    record_use(*ptr, bb.id);
                    record_use(*len, bb.id);
                    record_use(*start, bb.id);
                    record_use(*end, bb.id);
                }
                Inst::SBufNew { cap, .. } => record_use(*cap, bb.id),
                Inst::SBufPushStr {
                    buf_ptr,
                    str_ptr,
                    str_len,
                } => {
                    record_use(*buf_ptr, bb.id);
                    record_use(*str_ptr, bb.id);
                    record_use(*str_len, bb.id);
                }
                Inst::SBufPushByte { buf_ptr, byte } => {
                    record_use(*buf_ptr, bb.id);
                    record_use(*byte, bb.id);
                }
                Inst::SBufAsStr { buf_ptr, .. } => record_use(*buf_ptr, bb.id),
                Inst::Add { lhs, rhs, .. }
                | Inst::Sub { lhs, rhs, .. }
                | Inst::Mul { lhs, rhs, .. }
                | Inst::Div { lhs, rhs, .. }
                | Inst::Rem { lhs, rhs, .. }
                | Inst::BitAnd { lhs, rhs, .. }
                | Inst::BitOr { lhs, rhs, .. }
                | Inst::BitXor { lhs, rhs, .. }
                | Inst::Shl { lhs, rhs, .. }
                | Inst::Shr { lhs, rhs, .. }
                | Inst::Cmp { lhs, rhs, .. }
                | Inst::FAdd { lhs, rhs, .. }
                | Inst::FSub { lhs, rhs, .. }
                | Inst::FMul { lhs, rhs, .. }
                | Inst::FDiv { lhs, rhs, .. }
                | Inst::FCmp { lhs, rhs, .. } => {
                    record_use(*lhs, bb.id);
                    record_use(*rhs, bb.id);
                }
                Inst::Call { args, .. } | Inst::Call2 { args, .. } => {
                    for a in args {
                        record_use(*a, bb.id);
                    }
                }
                Inst::VecNew { cap, .. } => record_use(*cap, bb.id),
                Inst::VecPush { vec_ptr, val } => {
                    record_use(*vec_ptr, bb.id);
                    record_use(*val, bb.id);
                }
                Inst::VecGet { vec_ptr, idx, .. } => {
                    record_use(*vec_ptr, bb.id);
                    record_use(*idx, bb.id);
                }
                Inst::VecSet { vec_ptr, idx, val } => {
                    record_use(*vec_ptr, bb.id);
                    record_use(*idx, bb.id);
                    record_use(*val, bb.id);
                }
                Inst::VecLen { vec_ptr, .. } => record_use(*vec_ptr, bb.id),
                _ => {}
            }
        }
        match &bb.term {
            Terminator::Ret(Some(v)) => record_use(*v, bb.id),
            Terminator::Ret2(t, v) => {
                record_use(*t, bb.id);
                record_use(*v, bb.id);
            }
            Terminator::CondBr { cond, .. } => record_use(*cond, bb.id),
            _ => {}
        }
    }

    // Run linear-scan VReg allocation on remaining callee-saved registers.
    let (vreg_regs, vreg_callee_used) =
        linear_scan_vregs(func, &cross_block_vregs, &vreg_uses, &free_callee_regs);
    used_callee_regs.extend(vreg_callee_used);

    // Reserve space for saved callee-saved registers at [rbp - 8*K .. rbp - 8]
    // before allocating non-promoted stack slots and spilled vregs.
    let mut slot_disps: Vec<i32> = Vec::with_capacity(func.slot_words.len());
    let mut total_words: usize = used_callee_regs.len();
    let mut needs_stack_slots = false;
    for (i, &words) in func.slot_words.iter().enumerate() {
        let sid = SlotId(i as u32);
        if slot_regs.contains_key(&sid) {
            slot_disps.push(0);
        } else {
            needs_stack_slots = true;
            total_words += words as usize;
            slot_disps.push(-(total_words as i32 * 8));
        }
    }
    let vreg_base_words = total_words;
    let mut vreg_disps: HashMap<VReg, i32> = HashMap::new();
    let mut needs_vreg_spills = false;
    // Track vregs that are unconditionally stored via `vreg_disp` (even if unused).
    let mut always_spill: HashSet<VReg> = HashSet::new();
    let mut cached_only: HashSet<VReg> = HashSet::new();
    for bb in &func.blocks {
        let fused_cmp_dst: Option<VReg> = match (&bb.term, bb.insts.last()) {
            (Terminator::CondBr { cond, .. }, Some(Inst::Cmp { dst, .. }))
                if dst == cond && vreg_uses.get(dst).copied().unwrap_or(0) == 1 =>
            {
                Some(*dst)
            }
            _ => None,
        };
        let inst_count = if fused_cmp_dst.is_some() {
            bb.insts.len() - 1
        } else {
            bb.insts.len()
        };
        if let Some(d) = fused_cmp_dst {
            cached_only.insert(d);
        }
        for (inst_idx, inst) in bb.insts[..inst_count].iter().enumerate() {
            let is_reg_forwarded = |d: VReg| -> bool {
                if vreg_uses.get(&d).copied().unwrap_or(0) != 1 || cross_block_vregs.contains(&d) {
                    return false;
                }
                if inst_idx + 1 == inst_count {
                    return matches!(&bb.term, Terminator::Ret(Some(v)) if *v == d)
                        || matches!(&bb.term, Terminator::CondBr { cond, .. } if *cond == d);
                }
                let next = &bb.insts[inst_idx + 1];
                match next {
                    Inst::StoreSlot { src, .. }
                    | Inst::Neg { src, .. }
                    | Inst::Not { src, .. } => *src == d,
                    Inst::Call { args, .. } => args.len() == 1 && args[0] == d,
                    Inst::Add { lhs, rhs, .. }
                    | Inst::Sub { lhs, rhs, .. }
                    | Inst::Mul { lhs, rhs, .. }
                    | Inst::Cmp { lhs, rhs, .. }
                    | Inst::FAdd { lhs, rhs, .. }
                    | Inst::FSub { lhs, rhs, .. }
                    | Inst::FMul { lhs, rhs, .. }
                    | Inst::FDiv { lhs, rhs, .. }
                    | Inst::FCmp { lhs, rhs, .. } => {
                        (*lhs == d && *rhs != d) || (*rhs == d && *lhs != d)
                    }
                    _ => false,
                }
            };
            match inst {
                Inst::ConstInt { dst, .. } | Inst::ConstBool { dst, .. } => {
                    cached_only.insert(*dst);
                }
                Inst::LoadSlot { dst, slot } if slot_regs.contains_key(slot) => {
                    cached_only.insert(*dst);
                }
                Inst::Add { dst, .. }
                | Inst::Sub { dst, .. }
                | Inst::Div { dst, .. }
                | Inst::BitAnd { dst, .. }
                | Inst::BitOr { dst, .. }
                | Inst::BitXor { dst, .. }
                | Inst::Shl { dst, .. }
                | Inst::Shr { dst, .. }
                | Inst::FNeg { dst, .. }
                | Inst::FAdd { dst, .. }
                | Inst::FSub { dst, .. }
                | Inst::FMul { dst, .. }
                | Inst::FDiv { dst, .. }
                | Inst::Cast { dst, .. }
                | Inst::Call { dst: Some(dst), .. }
                | Inst::Argc { dst }
                | Inst::StrEq { dst, .. }
                | Inst::StrByteAt { dst, .. }
                    if is_reg_forwarded(*dst) =>
                {
                    cached_only.insert(*dst);
                }
                Inst::ConstStrPtr { dst, .. }
                | Inst::AddrOfSlot { dst, .. }
                | Inst::LoadMem { dst, .. }
                | Inst::WriteStr { dst, .. }
                | Inst::PrintI64 { dst, .. }
                | Inst::SysClose { dst, .. }
                | Inst::RegionAlloc { dst, .. }
                | Inst::VecNew { dst, .. }
                | Inst::SBufNew { dst, .. }
                | Inst::VecGet { dst, .. }
                | Inst::VecLen { dst, .. }
                | Inst::Cmp { dst, .. }
                | Inst::FCmp { dst, .. }
                | Inst::Rem { dst, .. } => {
                    always_spill.insert(*dst);
                }
                Inst::Call2 {
                    dst_tag, dst_val, ..
                }
                | Inst::SysOpenRead {
                    dst_tag, dst_val, ..
                }
                | Inst::SysOpenWrite {
                    dst_tag, dst_val, ..
                }
                | Inst::SysWriteFd {
                    dst_tag, dst_val, ..
                }
                | Inst::SysReadEcho {
                    dst_tag, dst_val, ..
                }
                | Inst::SysReadFd {
                    dst_tag, dst_val, ..
                } => {
                    always_spill.insert(*dst_tag);
                    always_spill.insert(*dst_val);
                }
                Inst::ArgAt {
                    dst_ptr, dst_len, ..
                }
                | Inst::StrSlice {
                    dst_ptr, dst_len, ..
                }
                | Inst::SBufAsStr {
                    dst_ptr, dst_len, ..
                } => {
                    always_spill.insert(*dst_ptr);
                    always_spill.insert(*dst_len);
                }
                _ => {}
            }
        }
    }
    for vid in 0..func.next_vreg {
        let v = VReg(vid);
        if vreg_regs.contains_key(&v) {
            continue;
        }
        let only_cached = cached_only.contains(&v) && !cross_block_vregs.contains(&v);
        if !only_cached
            && (always_spill.contains(&v)
                || cross_block_vregs.contains(&v)
                || vreg_uses.get(&v).copied().unwrap_or(0) > 0)
        {
            needs_vreg_spills = true;
            total_words += 1;
            vreg_disps.insert(v, -(total_words as i32 * 8));
        }
    }
    let _ = vreg_base_words;

    let has_call = func.blocks.iter().any(|bb| {
        bb.insts.iter().any(|inst| {
            matches!(
                inst,
                Inst::Call { .. }
                    | Inst::Call2 { .. }
                    | Inst::PrintI64 { .. }
                    | Inst::SysReadEcho { .. }
                    | Inst::SysOpenRead { .. }
                    | Inst::SysOpenWrite { .. }
                    | Inst::StrEq { .. }
            )
        })
    });

    // Check if we can elide frame setup (no stack slots, no spilled vregs).
    let raw_bytes = total_words * 8;
    let pushed_bytes = used_callee_regs.len() * 8;
    let mut frame_size = (raw_bytes + 15) & !15;
    if (frame_size + pushed_bytes) % 16 != 0 {
        frame_size += 8;
    }
    // Subtract only the bytes BELOW the already-pushed callee-saved registers!
    let sub_rsp_bytes = if needs_stack_slots || needs_vreg_spills {
        frame_size.saturating_sub(pushed_bytes)
    } else if has_call && (pushed_bytes % 16 == 0) {
        8
    } else {
        0
    };

    let slot_disp = |s: SlotId| -> i32 { slot_disps[s.0 as usize] };
    let vreg_disp = |v: VReg| -> i32 {
        *vreg_disps
            .get(&v)
            .unwrap_or_else(|| panic!("missing stack disp for {:?}", v))
    };

    let omit_rbp = !needs_stack_slots && !needs_vreg_spills && func.params.len() <= ARG_REGS.len();

    // Prologue shrink-wrapping: for functions with an early-return base case in bb0
    // (e.g., `if n <= 1 { return n }`), test and return BEFORE pushing callee-saved regs
    // or adjusting `rsp` — cutting ~50% of prologue/epilogue overhead in recursive code!
    let shrink_wrap = detect_shrink_wrap(func, &cross_block_vregs);
    let mut skip_blocks: HashSet<BlockId> = HashSet::new();
    let mut emit_shrink_epilogue_entry: Option<usize> = None;

    if let Some((cmp_param_idx, cmp_op, cmp_imm, ret_val, then_bb, _slow_bb)) = shrink_wrap {
        let param_reg = ARG_REGS[cmp_param_idx];
        enc.emit_cmp_reg_imm32(param_reg, cmp_imm);
        let jcc_op = invert_cmp(cmp_op);
        let jcc_opcode = match jcc_op {
            CmpOp::Eq => 0x74,
            CmpOp::NotEq => 0x75,
            CmpOp::Lt => 0x7C,
            CmpOp::LtEq => 0x7E,
            CmpOp::Gt => 0x7F,
            CmpOp::GtEq => 0x7D,
        };
        let jcc_patch = enc.len() + 1;
        enc.emit(&[jcc_opcode, 0x00]); // short rel8 jcc .slow
        match ret_val {
            ShrinkRet::Param(ridx) => {
                enc.emit_mov_rr(Reg::Rax, ARG_REGS[ridx]);
            }
            ShrinkRet::Imm(c) => {
                enc.emit_mov_r_imm64(Reg::Rax, c);
            }
        }
        enc.emit_ret();
        let slow_label = enc.len();
        enc.code[jcc_patch] = (slow_label - (jcc_patch + 1)) as u8;
        skip_blocks.insert(func.blocks[0].id);
        let then_has_other_pred = func.blocks[1..].iter().any(|b| match b.term {
            Terminator::Br(t) => t == then_bb,
            Terminator::CondBr {
                then_bb: tb,
                else_bb: eb,
                ..
            } => tb == then_bb || eb == then_bb,
            _ => false,
        });
        if !then_has_other_pred {
            skip_blocks.insert(then_bb);
        }
        block_offsets.insert((func_idx, func.blocks[0].id), 0);
        emit_shrink_epilogue_entry = Some(then_bb.0 as usize);
    }

    // Prologue
    if !omit_rbp {
        enc.emit_push_rbp();
        enc.emit_mov_rbp_rsp();
    }
    for &r in &used_callee_regs {
        enc.emit_push_reg(r);
    }
    if sub_rsp_bytes > 0 {
        enc.emit_sub_rsp_imm32(sub_rsp_bytes as i32);
    }
    let _ = emit_shrink_epilogue_entry;

    // Incoming SysV AMD64 parameter registers (0..6) and stack arguments (6..)
    for (i, &(_, slot)) in func.params.iter().enumerate() {
        if i < ARG_REGS.len() {
            if let Some(&r) = slot_regs.get(&slot) {
                if r != ARG_REGS[i] {
                    enc.emit_mov_rr(r, ARG_REGS[i]);
                }
            } else {
                enc.emit_store_rbp_arg(slot_disp(slot), ARG_REGS[i]);
            }
        } else {
            let arg_disp = 16 + ((i - ARG_REGS.len()) as i32 * 8);
            if let Some(&r) = slot_regs.get(&slot) {
                enc.emit_load_reg_rbp(r, arg_disp);
            } else {
                enc.emit_load_reg_rbp(Reg::Rax, arg_disp);
                enc.emit_store_rbp_rax(slot_disp(slot));
            }
        }
    }

    let emit_restore_and_ret = |enc: &mut Encoder| {
        if !omit_rbp {
            if !used_callee_regs.is_empty() {
                if sub_rsp_bytes > 0 {
                    enc.emit_lea_rsp_rbp(-(used_callee_regs.len() as i32 * 8));
                }
                for &r in used_callee_regs.iter().rev() {
                    enc.emit_pop_reg(r);
                }
            } else {
                enc.emit_mov_rsp_rbp();
            }
            enc.emit_pop_rbp();
        } else {
            if sub_rsp_bytes > 0 {
                enc.emit_add_reg_imm32(Reg::Rsp, sub_rsp_bytes as i32);
            }
            for &r in used_callee_regs.iter().rev() {
                enc.emit_pop_reg(r);
            }
        }
        enc.emit_ret();
    };

    for (bb_pos, bb) in func.blocks.iter().enumerate() {
        if skip_blocks.contains(&bb.id) {
            continue;
        }
        block_offsets.insert((func_idx, bb.id), enc.len());
        let next_bb_id = func.blocks.get(bb_pos + 1).map(|b| b.id);

        // Per-block value cache: lets constants and promoted-slot reads stay in regs/imms!
        let mut val_cache: HashMap<VReg, ValLoc> = HashMap::new();
        let resolve = |cache: &HashMap<VReg, ValLoc>, v: VReg| -> ValLoc {
            cache.get(&v).copied().unwrap_or_else(|| ValLoc::Stack(vreg_disp(v)))
        };

        let load_into = |enc: &mut Encoder, reg: Reg, loc: ValLoc| match loc {
            ValLoc::Imm(imm) => enc.emit_mov_r_imm64(reg, imm),
            ValLoc::Reg(src) => {
                if src != reg {
                    enc.emit_mov_rr(reg, src);
                }
            }
            ValLoc::Stack(disp) => enc.emit_load_reg_rbp(reg, disp),
        };

        // Check if last instruction is `Cmp` fused directly into `CondBr`
        let fused_cmp: Option<(CmpOp, VReg, VReg)> = match (&bb.term, bb.insts.last()) {
            (
                Terminator::CondBr { cond, .. },
                Some(Inst::Cmp { dst, op, lhs, rhs }),
            ) if dst == cond && vreg_uses.get(dst).copied().unwrap_or(0) == 1 => {
                Some((*op, *lhs, *rhs))
            }
            _ => None,
        };
        let inst_count = if fused_cmp.is_some() {
            bb.insts.len() - 1
        } else {
            bb.insts.len()
        };

        for (inst_idx, inst) in bb.insts[..inst_count].iter().enumerate() {
            // Helper: true when `d` is used ONLY by the immediately following instruction
            // or block terminator in this same basic block — safe to keep live in `rax` without spilling!
            let used_only_next = |d: VReg| -> bool {
                if vreg_uses.get(&d).copied().unwrap_or(0) != 1 || cross_block_vregs.contains(&d) {
                    return false;
                }
                if inst_idx + 1 == inst_count {
                    return matches!(&bb.term, Terminator::Ret(Some(v)) if *v == d)
                        || matches!(&bb.term, Terminator::CondBr { cond, .. } if *cond == d);
                }
                let next = &bb.insts[inst_idx + 1];
                match next {
                    Inst::StoreSlot { src, .. }
                    | Inst::Neg { src, .. }
                    | Inst::Not { src, .. } => *src == d,
                    Inst::Call { args, .. } => args.len() == 1 && args[0] == d,
                    Inst::Add { lhs, rhs, .. }
                    | Inst::Sub { lhs, rhs, .. }
                    | Inst::Mul { lhs, rhs, .. }
                    | Inst::Cmp { lhs, rhs, .. }
                | Inst::FAdd { lhs, rhs, .. }
                | Inst::FSub { lhs, rhs, .. }
                | Inst::FMul { lhs, rhs, .. }
                | Inst::FDiv { lhs, rhs, .. }
                | Inst::FCmp { lhs, rhs, .. } => {
                        (*lhs == d && *rhs != d) || (*rhs == d && *lhs != d)
                    }
                    _ => false,
                }
            };
            let next_single_arg_call = |d: VReg| -> bool {
                if vreg_uses.get(&d).copied().unwrap_or(0) != 1 || cross_block_vregs.contains(&d) {
                    return false;
                }
                if inst_idx + 1 == inst_count {
                    return false;
                }
                matches!(&bb.insts[inst_idx + 1], Inst::Call { args, .. } if args.len() == 1 && args[0] == d)
            };
            let store_rax_if_needed = |enc: &mut Encoder,
                                       cache: &mut HashMap<VReg, ValLoc>,
                                       dst: VReg| {
                if let Some(&reg) = vreg_regs.get(&dst) {
                    if reg != Reg::Rax {
                        enc.emit_mov_rr(reg, Reg::Rax);
                    }
                    cache.insert(dst, ValLoc::Reg(reg));
                } else if used_only_next(dst) {
                    cache.insert(dst, ValLoc::Reg(Reg::Rax));
                } else if vreg_disps.contains_key(&dst) {
                    enc.emit_store_rbp_rax(vreg_disp(dst));
                }
            };

            match inst {
                Inst::ConstInt { dst, val } => {
                    if cross_block_vregs.contains(dst) {
                        enc.emit_mov_r_imm64(Reg::Rax, *val);
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    } else {
                        val_cache.insert(*dst, ValLoc::Imm(*val));
                    }
                }
                Inst::ConstBool { dst, val } => {
                    let iv = if *val { 1 } else { 0 };
                    if cross_block_vregs.contains(dst) {
                        enc.emit_mov_r_imm64(Reg::Rax, iv);
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    } else {
                        val_cache.insert(*dst, ValLoc::Imm(iv));
                    }
                }
                Inst::ConstStrPtr { dst, str_id } => {
                    enc.emit_mov_rax_str_fixup(*str_id);
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::AddrOfSlot { dst, slot } => {
                    enc.emit_lea_rax_rbp(slot_disp(*slot));
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::LoadSlot { dst, slot } => {
                    if let Some(&reg) = slot_regs.get(slot) {
                        if cross_block_vregs.contains(dst) {
                            enc.emit_mov_rr(Reg::Rax, reg);
                            enc.emit_store_rbp_rax(vreg_disp(*dst));
                        } else {
                            val_cache.insert(*dst, ValLoc::Reg(reg));
                        }
                    } else {
                        enc.emit_load_reg_rbp(Reg::Rax, slot_disp(*slot));
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    let loc = resolve(&val_cache, *src);
                    if let Some(&dst_reg) = slot_regs.get(slot) {
                        load_into(enc, dst_reg, loc);
                        // Invalidate any cached vreg pointing to this mutated register
                        val_cache.retain(|_, v| !matches!(v, ValLoc::Reg(r) if *r == dst_reg));
                    } else {
                        load_into(enc, Reg::Rax, loc);
                        enc.emit_store_rbp_rax(slot_disp(*slot));
                    }
                }
                Inst::LoadMem { dst, ptr, offset } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *ptr));
                    enc.emit_load_rax_mem(*offset);
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::StoreMem { ptr, offset, src } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *ptr));
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *src));
                    enc.emit_store_mem_rcx(*offset);
                }
                Inst::WriteStr { dst, fd, ptr, len } => {
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_sub_rsp_imm32(0x40);
                        load_into(enc, Reg::Rax, resolve(&val_cache, *ptr));
                        enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x30]); // [rsp+0x30] = ptr
                        load_into(enc, Reg::Rax, resolve(&val_cache, *len));
                        enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x38]); // [rsp+0x38] = len
                        let std_handle = if *fd == 2 { -12i64 } else { -11i64 };
                        enc.emit_mov_r_imm64(Reg::Rcx, std_handle);
                        enc.emit_mov_rax_iat_fixup(pe::IAT_GET_STD_HANDLE);
                        enc.emit(&[0xFF, 0x10]); // call [rax] -> rax = HANDLE
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax); // rcx = handle
                        enc.emit(&[0x48, 0x8B, 0x54, 0x24, 0x30]); // rdx = ptr
                        enc.emit(&[0x44, 0x8B, 0x44, 0x24, 0x38]); // r8d = len
                        enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28]); // r9 = &written
                        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]); // [rsp+0x20] = NULL
                        enc.emit_mov_rax_iat_fixup(pe::IAT_WRITE_FILE);
                        enc.emit(&[0xFF, 0x10]); // call [rax]
                        enc.emit(&[0x8B, 0x44, 0x24, 0x28]); // eax = written
                        enc.emit_add_reg_imm32(Reg::Rsp, 0x40);
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    } else {
                        load_into(enc, Reg::Rsi, resolve(&val_cache, *ptr));
                        load_into(enc, Reg::Rdx, resolve(&val_cache, *len));
                        enc.emit_mov_edi_imm32(*fd as u32);
                        enc.emit_mov_eax_imm32(abi.sys_write);
                        enc.emit_syscall();
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    }
                }
                Inst::PrintI64 { dst, val } => {
                    load_into(enc, Reg::Rdi, resolve(&val_cache, *val));
                    enc.emit_call_fixup(FixupTarget::Func("__zev_print_i64".to_string()));
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Exit { code } => {
                    if abi.target == Target::WindowsX86_64 {
                        load_into(enc, Reg::Rcx, resolve(&val_cache, *code));
                        enc.emit_sub_rsp_imm32(0x28);
                        enc.emit_mov_rax_iat_fixup(pe::IAT_EXIT_PROCESS);
                        enc.emit(&[0xFF, 0x10]); // call [rax]
                        enc.emit_ud2();
                    } else {
                        load_into(enc, Reg::Rdi, resolve(&val_cache, *code));
                        enc.emit_mov_eax_imm32(abi.sys_exit);
                        enc.emit_syscall();
                    }
                }
                Inst::SysClose { dst, fd } => {
                    if abi.target == Target::WindowsX86_64 {
                        load_into(enc, Reg::Rcx, resolve(&val_cache, *fd));
                        enc.emit_sub_rsp_imm32(0x28);
                        enc.emit_mov_rax_iat_fixup(pe::IAT_CLOSE_HANDLE);
                        enc.emit(&[0xFF, 0x10]);
                        enc.emit_add_reg_imm32(Reg::Rsp, 0x28);
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    } else {
                        load_into(enc, Reg::Rdi, resolve(&val_cache, *fd));
                        enc.emit_mov_eax_imm32(abi.sys_close);
                        enc.emit_syscall();
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    }
                }
                Inst::SysOpenRead {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                } => {
                    load_into(enc, Reg::Rdi, resolve(&val_cache, *path_ptr));
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *path_len));
                    enc.emit_call_fixup(FixupTarget::Func("__zev_open_read".to_string()));
                    enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                    enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                }
                Inst::SysOpenWrite {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                } => {
                    load_into(enc, Reg::Rdi, resolve(&val_cache, *path_ptr));
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *path_len));
                    enc.emit_call_fixup(FixupTarget::Func("__zev_open_write".to_string()));
                    enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                    enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                }
                Inst::SysWriteFd {
                    dst_tag,
                    dst_val,
                    fd,
                    ptr,
                    len,
                } => {
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_sub_rsp_imm32(0x40);
                        load_into(enc, Reg::Rcx, resolve(&val_cache, *fd));
                        load_into(enc, Reg::Rdx, resolve(&val_cache, *ptr));
                        load_into(enc, Reg::R8, resolve(&val_cache, *len));
                        enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28]); // lea r9, [rsp+0x28] (&written)
                        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]); // [rsp+0x20] = NULL
                        enc.emit_mov_rax_iat_fixup(pe::IAT_WRITE_FILE);
                        enc.emit(&[0xFF, 0x10]); // call [rax] -> BOOL in eax
                        enc.emit_test_rax_rax();
                        enc.emit(&[0x74, 0x0B]); // jz .err (+11: 4+5+2)
                        enc.emit(&[0x8B, 0x54, 0x24, 0x28]); // mov edx, [rsp+0x28] (4 bytes)
                        enc.emit_mov_eax_imm32(1); // tag = 1 (5 bytes)
                        enc.emit(&[0xEB, 0x07]); // jmp .done (+7: 5+2)
                        // .err:
                        enc.emit(&[0xBA, 0x01, 0x00, 0x00, 0x00]); // mov edx, 1 (5 bytes)
                        enc.emit(&[0x31, 0xC0]); // xor eax, eax (2 bytes)
                        // .done:
                        enc.emit_add_reg_imm32(Reg::Rsp, 0x40);
                        enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                        enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                    } else {
                        load_into(enc, Reg::Rdi, resolve(&val_cache, *fd));
                        load_into(enc, Reg::Rsi, resolve(&val_cache, *ptr));
                        load_into(enc, Reg::Rdx, resolve(&val_cache, *len));
                        enc.emit_mov_eax_imm32(abi.sys_write);
                        enc.emit_syscall();
                        enc.emit_test_rax_rax();
                        enc.emit(&[0x79, 0x0A]); // jns +10
                        enc.emit_neg_rax();
                        enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                        enc.emit(&[0x31, 0xC0]); // xor eax, eax (tag = 0)
                        enc.emit(&[0xEB, 0x08]); // jmp +8
                        enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                        enc.emit_mov_eax_imm32(1); // mov eax, 1 (tag = 1)
                        enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                        enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                    }
                }
                Inst::SysReadEcho {
                    dst_tag,
                    dst_val,
                    fd,
                } => {
                    load_into(enc, Reg::Rdi, resolve(&val_cache, *fd));
                    enc.emit_call_fixup(FixupTarget::Func("__zev_read_echo".to_string()));
                    enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                    enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                }
                Inst::SysReadFd {
                    dst_tag,
                    dst_val,
                    fd,
                    buf_ptr,
                } => {
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit(&[0x31, 0xC0]); // xor eax, eax (tag = 0 / Err)
                        enc.emit(&[0xBA, 0x01, 0x00, 0x00, 0x00]); // mov edx, 1
                        enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                        enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                    } else {
                        load_into(enc, Reg::Rdi, resolve(&val_cache, *fd));
                        load_into(enc, Reg::R8, resolve(&val_cache, *buf_ptr));
                        enc.emit(&[0x49, 0x8B, 0x30]); // mov rsi, [r8] (data_ptr)
                        enc.emit(&[0x49, 0x8B, 0x48, 0x08]); // mov rcx, [r8 + 8] (len)
                        enc.emit(&[0x49, 0x8B, 0x50, 0x10]); // mov rdx, [r8 + 16] (cap)
                        enc.emit(&[0x48, 0x01, 0xCE]); // add rsi, rcx (data_ptr + len)
                        enc.emit(&[0x48, 0x29, 0xCA]); // sub rdx, rcx (cap - len)
                        enc.emit(&[0x41, 0x50]); // push r8
                        enc.emit_mov_eax_imm32(abi.sys_read);
                        enc.emit_syscall();
                        enc.emit(&[0x41, 0x58]); // pop r8
                        enc.emit_test_rax_rax();
                        enc.emit(&[0x79, 0x0A]); // jns .ok (+10: 3+3+2+2)
                        enc.emit_neg_rax(); // 3 bytes
                        enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // 3 bytes
                        enc.emit(&[0x31, 0xC0]); // xor eax, eax (tag = 0 / Err) (2 bytes)
                        enc.emit(&[0xEB, 0x0C]); // jmp .done (+12: 4+3+5)
                        // .ok:
                        enc.emit(&[0x49, 0x01, 0x40, 0x08]); // add [r8 + 8], rax (4 bytes)
                        enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // 3 bytes
                        enc.emit_mov_eax_imm32(1); // tag = 1 / Ok (5 bytes)
                        // .done:
                        enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                        enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                    }
                }
                Inst::Argc { dst } => {
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_mov_reg_pe_bss_fixup(Reg::Rcx);
                    } else {
                        enc.emit_mov_r_imm64(Reg::Rcx, BSS_VADDR as i64);
                    }
                    enc.emit(&[0x48, 0x8B, 0x01]); // mov rax, [rcx]
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::ArgAt {
                    dst_ptr,
                    dst_len,
                    idx,
                } => {
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *idx));
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_mov_reg_pe_bss_fixup(Reg::Rdx);
                    } else {
                        enc.emit_mov_r_imm64(Reg::Rdx, BSS_VADDR as i64);
                    }
                    enc.emit(&[0x48, 0x8B, 0x0A]); // mov rcx, [rdx] (argc)
                    enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                    enc.emit_jae_fixup(FixupTarget::Trap); // bounds check: 0 <= idx < argc
                    enc.emit(&[0x48, 0x8B, 0x52, 0x08]); // mov rdx, [rdx + 8] (argv)
                    enc.emit(&[0x48, 0x8B, 0x04, 0xF2]); // mov rax, [rdx + rsi*8] (cstr ptr)
                    // Inline strlen: rcx = len
                    enc.emit(&[0x31, 0xC9]); // xor ecx, ecx
                    enc.emit(&[0x80, 0x3C, 0x08, 0x00]); // cmp byte [rax + rcx], 0
                    enc.emit(&[0x74, 0x06]); // je +6 (.done)
                    enc.emit(&[0x48, 0x83, 0xC1, 0x01]); // add rcx, 1
                    enc.emit(&[0xEB, 0xF4]); // jmp -12 (.len_loop)
                    enc.emit_store_rbp_rax(vreg_disp(*dst_ptr));
                    enc.emit_store_rbp_rcx(vreg_disp(*dst_len));
                }
                Inst::StrEq {
                    dst,
                    a_ptr,
                    a_len,
                    b_ptr,
                    b_len,
                } => {
                    load_into(enc, Reg::Rdi, resolve(&val_cache, *a_ptr));
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *a_len));
                    load_into(enc, Reg::Rdx, resolve(&val_cache, *b_ptr));
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *b_len));
                    enc.emit_call_fixup(FixupTarget::Func("__zev_str_eq".to_string()));
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::StrByteAt { dst, ptr, len, idx } => {
                    load_into(enc, Reg::Rdx, resolve(&val_cache, *ptr));
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *len));
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *idx));
                    enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                    enc.emit_jae_fixup(FixupTarget::Trap); // unsigned(idx) >= unsigned(len) => trap
                    enc.emit(&[0x0F, 0xB6, 0x04, 0x32]); // movzx eax, byte ptr [rdx + rsi]
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::StrSlice {
                    dst_ptr,
                    dst_len,
                    ptr,
                    len,
                    start,
                    end,
                } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *ptr));
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *len));
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *start));
                    load_into(enc, Reg::Rdx, resolve(&val_cache, *end));
                    // Bounds check: unsigned(end) <= unsigned(len) && unsigned(start) <= unsigned(end)
                    enc.emit_cmp_rr(Reg::Rdx, Reg::Rcx);
                    enc.emit_ja_fixup(FixupTarget::Trap);
                    enc.emit_cmp_rr(Reg::Rsi, Reg::Rdx);
                    enc.emit_ja_fixup(FixupTarget::Trap);
                    enc.emit_add_rr(Reg::Rax, Reg::Rsi); // slice_ptr = ptr + start
                    enc.emit_sub_rr(Reg::Rdx, Reg::Rsi); // slice_len = end - start
                    enc.emit_store_rbp_rax(vreg_disp(*dst_ptr));
                    enc.emit_store_rbp_rdx(vreg_disp(*dst_len));
                }
                Inst::SBufNew {
                    dst,
                    state_slot,
                    cap,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *cap));
                    // Guard negative or > SBUF_MAX_CAP bytes in region arena
                    enc.emit_cmp_reg_imm32(Reg::Rcx, SBUF_MAX_CAP);
                    enc.emit_ja_fixup(FixupTarget::Trap);
                    // Align total allocation size up to 8 bytes: (cap + 24 + 7) & !7
                    enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
                    enc.emit_add_reg_imm32(Reg::Rsi, 31);
                    enc.emit(&[0x48, 0x83, 0xE6, 0xF8]); // and rsi, -8
                    enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8); // cursor
                    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    enc.emit_add_rr(Reg::Rdx, Reg::Rsi); // next_cursor
                    enc.emit_load_reg_rbp(Reg::Rsi, base_disp); // base
                    enc.emit_add_reg_imm32(Reg::Rsi, REGION_BYTES); // end
                    enc.emit_cmp_rr(Reg::Rdx, Reg::Rsi);
                    enc.emit_ja_fixup(FixupTarget::Trap);
                    enc.emit(&[0x48, 0x89, 0x95]); // mov [rbp+base+8], rdx
                    enc.emit_i32(base_disp + 8);
                    // Init header: data_ptr = rax+24, len = 0, cap = rcx
                    enc.emit(&[0x48, 0x8D, 0x50, 24]); // lea rdx, [rax + 24]
                    enc.emit(&[0x48, 0x89, 0x10]); // mov [rax], rdx
                    enc.emit(&[0x48, 0xC7, 0x40, 8, 0, 0, 0, 0]); // mov qword [rax + 8], 0
                    enc.emit(&[0x48, 0x89, 0x48, 16]); // mov [rax + 16], rcx
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::SBufPushStr {
                    buf_ptr,
                    str_ptr,
                    str_len,
                } => {
                    load_into(enc, Reg::R8, resolve(&val_cache, *buf_ptr));
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *str_ptr));
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *str_len));
                    // len = [r8+8], cap = [r8+16]; check len + str_len <= cap
                    enc.emit(&[0x49, 0x8B, 0x40, 0x08]); // mov rax, [r8 + 8]
                    enc.emit(&[0x49, 0x8B, 0x50, 0x10]); // mov rdx, [r8 + 16]
                    enc.emit_mov_rr(Reg::R9, Reg::Rax);
                    enc.emit_add_rr(Reg::R9, Reg::Rcx); // new_len
                    enc.emit_jc_fixup(FixupTarget::Trap); // overflow guard
                    enc.emit_cmp_rr(Reg::R9, Reg::Rdx);
                    enc.emit_ja_fixup(FixupTarget::Trap); // new_len > cap => trap
                    // Copy bytes: rdi = [r8] + len, rsi = str_ptr, rcx = str_len
                    enc.emit(&[0x49, 0x8B, 0x38]); // mov rdi, [r8]
                    enc.emit_add_rr(Reg::Rdi, Reg::Rax);
                    enc.emit(&[0xFC]); // cld
                    enc.emit(&[0xF3, 0xA4]); // rep movsb
                    enc.emit(&[0x4D, 0x89, 0x48, 0x08]); // mov [r8 + 8], r9
                }
                Inst::SBufPushByte { buf_ptr, byte } => {
                    load_into(enc, Reg::R8, resolve(&val_cache, *buf_ptr));
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *byte));
                    enc.emit(&[0x49, 0x8B, 0x40, 0x08]); // mov rax, [r8 + 8] (len)
                    enc.emit(&[0x49, 0x8B, 0x50, 0x10]); // mov rdx, [r8 + 16] (cap)
                    enc.emit_cmp_rr(Reg::Rax, Reg::Rdx);
                    enc.emit_jae_fixup(FixupTarget::Trap);
                    enc.emit(&[0x49, 0x8B, 0x08]); // mov rcx, [r8] (data_ptr)
                    enc.emit(&[0x40, 0x88, 0x34, 0x01]); // mov byte ptr [rcx + rax], sil
                    enc.emit_add_reg_imm32(Reg::Rax, 1);
                    enc.emit(&[0x49, 0x89, 0x40, 0x08]); // mov [r8 + 8], rax
                }
                Inst::SBufAsStr {
                    dst_ptr,
                    dst_len,
                    buf_ptr,
                } => {
                    load_into(enc, Reg::R8, resolve(&val_cache, *buf_ptr));
                    enc.emit(&[0x49, 0x8B, 0x00]); // mov rax, [r8] (data_ptr)
                    enc.emit(&[0x49, 0x8B, 0x50, 0x08]); // mov rdx, [r8 + 8] (len)
                    enc.emit_store_rbp_rax(vreg_disp(*dst_ptr));
                    enc.emit_store_rbp_rdx(vreg_disp(*dst_len));
                }
                Inst::Cast { dst, kind, src } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *src));
                    match kind {
                        CastKind::Identity => {}
                        CastKind::TruncU8 => enc.emit(&[0x0F, 0xB6, 0xC0]), // movzx eax, al
                        CastKind::SignI32 => enc.emit(&[0x48, 0x63, 0xC0]), // movsxd rax, eax
                        CastKind::IntToF64 => {
                            enc.emit(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
                            enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                        }
                        CastKind::F64ToInt => {
                            enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                            enc.emit(&[0xF2, 0x48, 0x0F, 0x2C, 0xC0]); // cvttsd2si rax, xmm0
                        }
                    }
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::RegionEnter { state_slot } => {
                    let base_disp = slot_disp(*state_slot);
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_sub_rsp_imm32(0x28);
                        enc.emit(&[0x31, 0xC9]); // xor ecx, ecx (lpAddress = NULL)
                        enc.emit_mov_edx_imm32(REGION_BYTES as u32); // dwSize = 1 MiB
                        enc.emit(&[0x41, 0xB8]); // mov r8d, 0x3000 (MEM_COMMIT | MEM_RESERVE)
                        enc.code.extend_from_slice(&0x3000u32.to_le_bytes());
                        enc.emit(&[0x41, 0xB9]); // mov r9d, 0x04 (PAGE_READWRITE)
                        enc.code.extend_from_slice(&0x04u32.to_le_bytes());
                        enc.emit_mov_rax_iat_fixup(pe::IAT_VIRTUAL_ALLOC);
                        enc.emit(&[0xFF, 0x10]); // call [rax]
                        enc.emit_add_reg_imm32(Reg::Rsp, 0x28);
                        enc.emit_test_rax_rax();
                        enc.emit_jle_fixup(FixupTarget::Trap);
                        enc.emit_store_rbp_rax(base_disp);
                        enc.emit_store_rbp_rax(base_disp + 8);
                    } else {
                        enc.emit_mov_eax_imm32(abi.sys_mmap);
                        enc.emit_xor_edi_edi();
                        enc.emit_mov_esi_imm32(REGION_BYTES as u32);
                        enc.emit_mov_edx_imm32(3); // PROT_READ | PROT_WRITE
                        enc.emit_mov_r10d_imm32(abi.mmap_flags);
                        enc.emit_mov_r8_imm64(-1);
                        enc.emit_xor_r9d_r9d();
                        enc.emit_syscall();
                        enc.emit_test_rax_rax();
                        enc.emit_jle_fixup(FixupTarget::Trap);
                        enc.emit_store_rbp_rax(base_disp);
                        enc.emit_store_rbp_rax(base_disp + 8);
                    }
                }
                Inst::RegionAlloc {
                    dst,
                    state_slot,
                    size,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8);
                    enc.emit_lea_rcx_rax(*size);
                    enc.emit_load_reg_rbp(Reg::Rdx, base_disp);
                    enc.emit_add_rdx_imm32(REGION_BYTES);
                    enc.emit_cmp_rr(Reg::Rcx, Reg::Rdx);
                    enc.emit_ja_fixup(FixupTarget::Trap);
                    enc.emit_store_rbp_rcx(base_disp + 8);
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::RegionExit { state_slot } => {
                    let base_disp = slot_disp(*state_slot);
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_sub_rsp_imm32(0x28);
                        enc.emit_load_reg_rbp(Reg::Rcx, base_disp);
                        enc.emit_xor_edx_edx(); // dwSize = 0
                        enc.emit(&[0x41, 0xB8]); // mov r8d, 0x8000 (MEM_RELEASE)
                        enc.code.extend_from_slice(&0x8000u32.to_le_bytes());
                        enc.emit_mov_rax_iat_fixup(pe::IAT_VIRTUAL_FREE);
                        enc.emit(&[0xFF, 0x10]); // call [rax]
                        enc.emit_add_reg_imm32(Reg::Rsp, 0x28);
                    } else {
                        enc.emit_load_reg_rbp(Reg::Rdi, base_disp);
                        enc.emit_mov_esi_imm32(REGION_BYTES as u32);
                        enc.emit_mov_eax_imm32(abi.sys_munmap);
                        enc.emit_syscall();
                    }
                }
                Inst::VecNew {
                    dst,
                    state_slot,
                    cap,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *cap));
                    // Guard negative or huge capacity (max 8189 elements in 64 KiB arena)
                    enc.emit_cmp_reg_imm32(Reg::Rcx, 8189);
                    enc.emit_ja_fixup(FixupTarget::Trap); // unsigned > 8189 catches negative too!
                    enc.emit(&[0x48, 0x8D, 0x34, 0xCD, 24, 0, 0, 0]); // lea rsi, [rcx*8 + 24]
                    enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8); // cursor
                    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    enc.emit_add_rr(Reg::Rdx, Reg::Rsi); // next_cursor
                    enc.emit_load_reg_rbp(Reg::Rsi, base_disp); // base
                    enc.emit_add_reg_imm32(Reg::Rsi, REGION_BYTES); // end
                    enc.emit_cmp_rr(Reg::Rdx, Reg::Rsi);
                    enc.emit_ja_fixup(FixupTarget::Trap);
                    enc.emit(&[0x48, 0x89, 0x95]); // mov [rbp+base+8], rdx
                    enc.emit_i32(base_disp + 8);
                    // Init header: data_ptr = rax+24, len = 0, cap = rcx
                    enc.emit(&[0x48, 0x8D, 0x50, 24]); // lea rdx, [rax + 24]
                    enc.emit(&[0x48, 0x89, 0x10]); // mov [rax], rdx
                    enc.emit(&[0x48, 0xC7, 0x40, 8, 0, 0, 0, 0]); // mov qword [rax + 8], 0
                    enc.emit(&[0x48, 0x89, 0x48, 16]); // mov [rax + 16], rcx
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::VecPush { vec_ptr, val } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *vec_ptr));
                    enc.emit_load_rax_mem_to(Reg::Rcx, 8); // len
                    enc.emit_load_rax_mem_to(Reg::Rdx, 16); // cap
                    enc.emit_cmp_rr(Reg::Rcx, Reg::Rdx);
                    enc.emit_jae_fixup(FixupTarget::Trap); // len >= cap => trap
                    enc.emit_load_rax_mem_to(Reg::Rdx, 0); // data_ptr
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *val));
                    enc.emit(&[0x48, 0x89, 0x34, 0xCA]); // mov [rdx + rcx*8], rsi
                    enc.emit_add_reg_imm32(Reg::Rcx, 1);
                    enc.emit(&[0x48, 0x89, 0x48, 8]); // mov [rax + 8], rcx
                }
                Inst::VecGet { dst, vec_ptr, idx } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *vec_ptr));
                    enc.emit_load_rax_mem_to(Reg::Rcx, 8); // len
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *idx));
                    enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                    enc.emit_jae_fixup(FixupTarget::Trap); // unsigned(idx) >= unsigned(len) => trap
                    enc.emit_load_rax_mem_to(Reg::Rdx, 0); // data_ptr
                    enc.emit(&[0x48, 0x8B, 0x04, 0xF2]); // mov rax, [rdx + rsi*8]
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::VecSet { vec_ptr, idx, val } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *vec_ptr));
                    enc.emit_load_rax_mem_to(Reg::Rcx, 8); // len
                    load_into(enc, Reg::Rsi, resolve(&val_cache, *idx));
                    enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                    enc.emit_jae_fixup(FixupTarget::Trap); // unsigned(idx) >= unsigned(len) => trap
                    enc.emit_load_rax_mem_to(Reg::Rdx, 0); // data_ptr
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *val));
                    enc.emit(&[0x48, 0x89, 0x0C, 0xF2]); // mov [rdx + rsi*8], rcx
                }
                Inst::VecLen { dst, vec_ptr } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *vec_ptr));
                    enc.emit_load_rax_mem(8);
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Neg { dst, src } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *src));
                    enc.emit_neg_rax();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Not { dst, src } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *src));
                    enc.emit_xor_rax_1();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Add {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    let target_reg = if next_single_arg_call(*dst) {
                        Reg::Rdi
                    } else {
                        Reg::Rax
                    };
                    // Fast path: non-overflow `reg + imm` -> single-uop `lea target, [reg + imm]`
                    if !*check_overflow {
                        if let (ValLoc::Reg(r), ValLoc::Imm(imm)) = (ll, rl)
                            && let Some(i32v) = fits_i32(imm) {
                                enc.emit_lea_reg_base_disp(target_reg, r, i32v);
                                if target_reg == Reg::Rdi {
                                    val_cache.insert(*dst, ValLoc::Reg(Reg::Rdi));
                                } else {
                                    store_rax_if_needed(enc, &mut val_cache, *dst);
                                }
                                continue;
                            }
                        if let (ValLoc::Imm(imm), ValLoc::Reg(r)) = (ll, rl)
                            && let Some(i32v) = fits_i32(imm) {
                                enc.emit_lea_reg_base_disp(target_reg, r, i32v);
                                if target_reg == Reg::Rdi {
                                    val_cache.insert(*dst, ValLoc::Reg(Reg::Rdi));
                                } else {
                                    store_rax_if_needed(enc, &mut val_cache, *dst);
                                }
                                continue;
                            }
                    }
                    // If `rhs` is already in `target_reg`, commute operands so we don't clobber it!
                    let (first, second) = if matches!(rl, ValLoc::Reg(r) if r == target_reg) {
                        (rl, ll)
                    } else {
                        (ll, rl)
                    };
                    load_into(enc, target_reg, first);
                    match second {
                        ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                            enc.emit_add_reg_imm32(target_reg, imm as i32);
                        }
                        ValLoc::Reg(r) => enc.emit_add_rr(target_reg, r),
                        other => {
                            load_into(enc, Reg::Rcx, other);
                            enc.emit_add_rr(target_reg, Reg::Rcx);
                        }
                    }
                    if *check_overflow {
                        enc.emit_jo_fixup(FixupTarget::Trap);
                    }
                    if target_reg == Reg::Rdi {
                        val_cache.insert(*dst, ValLoc::Reg(Reg::Rdi));
                    } else {
                        store_rax_if_needed(enc, &mut val_cache, *dst);
                    }
                }
                Inst::Sub {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    let target_reg = if next_single_arg_call(*dst) {
                        Reg::Rdi
                    } else {
                        Reg::Rax
                    };
                    // Fast path: non-overflow `reg - imm` -> single-uop `lea target, [reg - imm]`
                    if !*check_overflow
                        && let (ValLoc::Reg(r), ValLoc::Imm(imm)) = (ll, rl)
                            && let Some(neg) = imm.checked_neg().and_then(fits_i32) {
                                enc.emit_lea_reg_base_disp(target_reg, r, neg);
                                if target_reg == Reg::Rdi {
                                    val_cache.insert(*dst, ValLoc::Reg(Reg::Rdi));
                                } else {
                                    store_rax_if_needed(enc, &mut val_cache, *dst);
                                }
                                continue;
                            }
                    if matches!(rl, ValLoc::Reg(r) if r == target_reg) {
                        enc.emit_mov_rr(Reg::Rcx, target_reg);
                        load_into(enc, target_reg, ll);
                        enc.emit_sub_rr(target_reg, Reg::Rcx);
                    } else {
                        load_into(enc, target_reg, ll);
                        match rl {
                            ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                                enc.emit_sub_reg_imm32(target_reg, imm as i32);
                            }
                            ValLoc::Reg(r) => enc.emit_sub_rr(target_reg, r),
                            other => {
                                load_into(enc, Reg::Rcx, other);
                                enc.emit_sub_rr(target_reg, Reg::Rcx);
                            }
                        }
                    }
                    if *check_overflow {
                        enc.emit_jo_fixup(FixupTarget::Trap);
                    }
                    if target_reg == Reg::Rdi {
                        val_cache.insert(*dst, ValLoc::Reg(Reg::Rdi));
                    } else {
                        store_rax_if_needed(enc, &mut val_cache, *dst);
                    }
                }
                Inst::Mul {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *lhs));
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *rhs));
                    enc.emit_imul_rax_rcx();
                    if *check_overflow {
                        enc.emit_jo_fixup(FixupTarget::Trap);
                    }
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Div { dst, lhs, rhs } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *lhs));
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *rhs));
                    enc.emit_cqo();
                    enc.emit_idiv_rcx();
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::Rem { dst, lhs, rhs } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *lhs));
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *rhs));
                    enc.emit_cqo();
                    enc.emit_idiv_rcx();
                    enc.emit_store_rbp_rdx(vreg_disp(*dst));
                }
                Inst::BitAnd { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        load_into(enc, Reg::Rax, ll);
                    } else {
                        load_into(enc, Reg::Rax, ll);
                        load_into(enc, Reg::Rcx, rl);
                    }
                    enc.emit(&[0x48, 0x21, 0xC8]); // and rax, rcx
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::BitOr { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        load_into(enc, Reg::Rax, ll);
                    } else {
                        load_into(enc, Reg::Rax, ll);
                        load_into(enc, Reg::Rcx, rl);
                    }
                    enc.emit(&[0x48, 0x09, 0xC8]); // or rax, rcx
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::BitXor { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        load_into(enc, Reg::Rax, ll);
                    } else {
                        load_into(enc, Reg::Rax, ll);
                        load_into(enc, Reg::Rcx, rl);
                    }
                    enc.emit(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::Shl { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if let ValLoc::Imm(k) = rl {
                        load_into(enc, Reg::Rax, ll);
                        enc.emit_shl_rax_imm8((k as u8) & 63);
                    } else {
                        if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                            enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                            load_into(enc, Reg::Rax, ll);
                        } else {
                            load_into(enc, Reg::Rax, ll);
                            load_into(enc, Reg::Rcx, rl);
                        }
                        enc.emit_shlx_rax_rcx(); // BMI2: shlx rax, rax, rcx (1 uop, no flags)
                    }
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::Shr { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if let ValLoc::Imm(k) = rl {
                        load_into(enc, Reg::Rax, ll);
                        enc.emit_sar_rax_imm8((k as u8) & 63);
                    } else {
                        if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                            enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                            load_into(enc, Reg::Rax, ll);
                        } else {
                            load_into(enc, Reg::Rax, ll);
                            load_into(enc, Reg::Rcx, rl);
                        }
                        enc.emit_sarx_rax_rcx(); // BMI2: sarx rax, rax, rcx (1 uop, no flags)
                    }
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::Cmp { dst, op, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    load_into(enc, Reg::Rax, ll);
                    match rl {
                        ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                            enc.emit_cmp_reg_imm32(Reg::Rax, imm as i32);
                        }
                        ValLoc::Reg(r) => enc.emit_cmp_rr(Reg::Rax, r),
                        other => {
                            load_into(enc, Reg::Rcx, other);
                            enc.emit_cmp_rr(Reg::Rax, Reg::Rcx);
                        }
                    }
                    enc.emit_setcc_al(*op);
                    enc.emit_movzx_eax_al();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::FNeg { dst, src } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *src));
                    enc.emit_mov_r_imm64(Reg::Rcx, i64::MIN); // sign bit mask 0x8000_0000_0000_0000
                    enc.emit(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::FAdd { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        load_into(enc, Reg::Rax, ll);
                    } else {
                        load_into(enc, Reg::Rax, ll);
                        load_into(enc, Reg::Rcx, rl);
                    }
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                    enc.emit(&[0xF2, 0x0F, 0x58, 0xC1]); // addsd xmm0, xmm1
                    enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::FSub { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        load_into(enc, Reg::Rax, ll);
                    } else {
                        load_into(enc, Reg::Rax, ll);
                        load_into(enc, Reg::Rcx, rl);
                    }
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                    enc.emit(&[0xF2, 0x0F, 0x5C, 0xC1]); // subsd xmm0, xmm1
                    enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::FMul { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        load_into(enc, Reg::Rax, ll);
                    } else {
                        load_into(enc, Reg::Rax, ll);
                        load_into(enc, Reg::Rcx, rl);
                    }
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                    enc.emit(&[0xF2, 0x0F, 0x59, 0xC1]); // mulsd xmm0, xmm1
                    enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::FDiv { dst, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        load_into(enc, Reg::Rax, ll);
                    } else {
                        load_into(enc, Reg::Rax, ll);
                        load_into(enc, Reg::Rcx, rl);
                    }
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                    enc.emit(&[0xF2, 0x0F, 0x5E, 0xC1]); // divsd xmm0, xmm1
                    enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::FCmp { dst, op, lhs, rhs } => {
                    let ll = resolve(&val_cache, *lhs);
                    let rl = resolve(&val_cache, *rhs);
                    if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        load_into(enc, Reg::Rax, ll);
                    } else {
                        load_into(enc, Reg::Rax, ll);
                        load_into(enc, Reg::Rcx, rl);
                    }
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                    enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                    enc.emit(&[0x66, 0x0F, 0x2E, 0xC1]); // ucomisd xmm0, xmm1
                    let cc = match op {
                        CmpOp::Eq => 0x94,    // sete
                        CmpOp::NotEq => 0x95, // setne
                        CmpOp::Lt => 0x92,    // setb
                        CmpOp::LtEq => 0x96,  // setbe
                        CmpOp::Gt => 0x97,    // seta
                        CmpOp::GtEq => 0x93,  // setae
                    };
                    enc.emit(&[0x0F, cc, 0xC0]);
                    enc.emit_movzx_eax_al();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Call { dst, callee, args } => {
                    let extra = args.len().saturating_sub(ARG_REGS.len());
                    let stack_pad = if extra % 2 != 0 { 8 } else { 0 };
                    if stack_pad > 0 {
                        enc.emit_sub_rsp_imm32(stack_pad as i32);
                    }
                    for arg in args.iter().skip(ARG_REGS.len()).rev() {
                        load_into(enc, Reg::Rax, resolve(&val_cache, *arg));
                        enc.emit_push_reg(Reg::Rax);
                    }
                    for (i, arg) in args.iter().take(ARG_REGS.len()).enumerate() {
                        load_into(enc, ARG_REGS[i], resolve(&val_cache, *arg));
                    }
                    enc.emit_call_fixup(FixupTarget::Func(callee.clone()));
                    let cleanup = extra * 8 + stack_pad;
                    if cleanup > 0 {
                        enc.emit_add_reg_imm32(Reg::Rsp, cleanup as i32);
                    }
                    if let Some(d) = dst {
                        store_rax_if_needed(enc, &mut val_cache, *d);
                    }
                }
                Inst::Call2 {
                    dst_tag,
                    dst_val,
                    callee,
                    args,
                } => {
                    let extra = args.len().saturating_sub(ARG_REGS.len());
                    let stack_pad = if extra % 2 != 0 { 8 } else { 0 };
                    if stack_pad > 0 {
                        enc.emit_sub_rsp_imm32(stack_pad as i32);
                    }
                    for arg in args.iter().skip(ARG_REGS.len()).rev() {
                        load_into(enc, Reg::Rax, resolve(&val_cache, *arg));
                        enc.emit_push_reg(Reg::Rax);
                    }
                    for (i, arg) in args.iter().take(ARG_REGS.len()).enumerate() {
                        load_into(enc, ARG_REGS[i], resolve(&val_cache, *arg));
                    }
                    enc.emit_call_fixup(FixupTarget::Func(callee.clone()));
                    let cleanup = extra * 8 + stack_pad;
                    if cleanup > 0 {
                        enc.emit_add_reg_imm32(Reg::Rsp, cleanup as i32);
                    }
                    enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                    enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                }
            }
        }

        match &bb.term {
            Terminator::Ret(val) => {
                if let Some(v) = val {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *v));
                }
                emit_restore_and_ret(enc);
            }
            Terminator::Ret2(tag, val) => {
                load_into(enc, Reg::Rax, resolve(&val_cache, *tag));
                load_into(enc, Reg::Rdx, resolve(&val_cache, *val));
                emit_restore_and_ret(enc);
            }
            Terminator::Br(target) => {
                if next_bb_id != Some(*target) {
                    enc.emit_jmp_fixup(FixupTarget::Block(func_idx, *target));
                }
            }
            Terminator::CondBr {
                cond,
                then_bb,
                else_bb,
            } => {
                if let Some((op, lhs, rhs)) = fused_cmp {
                    let ll = resolve(&val_cache, lhs);
                    let rl = resolve(&val_cache, rhs);
                    let lhs_reg = match ll {
                        ValLoc::Reg(r) => r,
                        other => {
                            load_into(enc, Reg::Rax, other);
                            Reg::Rax
                        }
                    };
                    match rl {
                        ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                            enc.emit_cmp_reg_imm32(lhs_reg, imm as i32);
                        }
                        ValLoc::Reg(r) => enc.emit_cmp_rr(lhs_reg, r),
                        other => {
                            load_into(enc, Reg::Rcx, other);
                            enc.emit_cmp_rr(lhs_reg, Reg::Rcx);
                        }
                    }
                    if next_bb_id == Some(*then_bb) {
                        enc.emit_jcc_fixup(invert_cmp(op), FixupTarget::Block(func_idx, *else_bb));
                    } else if next_bb_id == Some(*else_bb) {
                        enc.emit_jcc_fixup(op, FixupTarget::Block(func_idx, *then_bb));
                    } else {
                        enc.emit_jcc_fixup(op, FixupTarget::Block(func_idx, *then_bb));
                        enc.emit_jmp_fixup(FixupTarget::Block(func_idx, *else_bb));
                    }
                } else {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *cond));
                    enc.emit_test_rax_rax();
                    enc.emit_je_fixup(FixupTarget::Block(func_idx, *else_bb));
                    if next_bb_id != Some(*then_bb) {
                        enc.emit_jmp_fixup(FixupTarget::Block(func_idx, *then_bb));
                    }
                }
            }
            Terminator::Trap(_) | Terminator::Unreachable => {
                enc.emit_ud2();
            }
        }
    }
}

enum ShrinkRet {
    Param(usize),
    Imm(i64),
}

/// Detect functions whose entry block is solely a parameter-vs-imm32 guard branching to
/// a trivial leaf return block (`return param` or `return const`), with no back-edge to `bb0`.
fn detect_shrink_wrap(
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
) -> Option<(usize, CmpOp, i32, ShrinkRet, BlockId, BlockId)> {
    if func.params.is_empty() || func.params.len() > ARG_REGS.len() || func.blocks.len() < 3 {
        return None;
    }
    let entry = &func.blocks[0];
    if entry.insts.len() != 3 {
        return None;
    }
    // Must have no back-edge to bb0 (e.g. from tail-call optimization).
    let entry_id = entry.id;
    let has_back_edge = func.blocks.iter().any(|b| match b.term {
        Terminator::Br(t) => t == entry_id,
        Terminator::CondBr {
            then_bb, else_bb, ..
        } => then_bb == entry_id || else_bb == entry_id,
        _ => false,
    });
    if has_back_edge {
        return None;
    }
    let (load_dst, load_slot) = match entry.insts[0] {
        Inst::LoadSlot { dst, slot } => (dst, slot),
        _ => return None,
    };
    let (imm_dst, imm_val) = match entry.insts[1] {
        Inst::ConstInt { dst, val } => (dst, val),
        _ => return None,
    };
    let imm32 = fits_i32(imm_val)?;
    let (cmp_dst, cmp_op, cmp_lhs, cmp_rhs) = match entry.insts[2] {
        Inst::Cmp { dst, op, lhs, rhs } => (dst, op, lhs, rhs),
        _ => return None,
    };
    if cmp_lhs != load_dst
        || cmp_rhs != imm_dst
        || cross_block_vregs.contains(&load_dst)
        || cross_block_vregs.contains(&imm_dst)
    {
        return None;
    }
    let (then_bb, else_bb) = match entry.term {
        Terminator::CondBr {
            cond,
            then_bb,
            else_bb,
        } if cond == cmp_dst => (then_bb, else_bb),
        _ => return None,
    };
    let cmp_param_idx = func.params.iter().position(|&(_, s)| s == load_slot)?;

    let then_block = func.blocks.iter().find(|b| b.id == then_bb)?;
    let ret_v = match then_block.term {
        Terminator::Ret(Some(v)) => v,
        _ => return None,
    };
    if then_block.insts.len() != 1 {
        return None;
    }
    let ret_val = match then_block.insts[0] {
        Inst::LoadSlot { dst, slot } if dst == ret_v => {
            let ridx = func.params.iter().position(|&(_, s)| s == slot)?;
            ShrinkRet::Param(ridx)
        }
        Inst::ConstInt { dst, val } if dst == ret_v => ShrinkRet::Imm(val),
        _ => return None,
    };
    let first_slow_bb = func.blocks[1..].iter().find(|b| b.id != then_bb)?.id;
    if first_slow_bb != else_bb {
        return None;
    }
    Some((cmp_param_idx, cmp_op, imm32, ret_val, then_bb, else_bb))
}

fn invert_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Eq => CmpOp::NotEq,
        CmpOp::NotEq => CmpOp::Eq,
        CmpOp::Lt => CmpOp::GtEq,
        CmpOp::LtEq => CmpOp::Gt,
        CmpOp::Gt => CmpOp::LtEq,
        CmpOp::GtEq => CmpOp::Lt,
    }
}

struct Encoder {
    code: Vec<u8>,
    fixups: Vec<Fixup>,
}

impl Encoder {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            fixups: Vec::new(),
        }
    }

    fn len(&self) -> usize {
        self.code.len()
    }

    fn emit(&mut self, bytes: &[u8]) {
        self.code.extend_from_slice(bytes);
    }

    fn emit_i32(&mut self, v: i32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_i64(&mut self, v: i64) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn rex_w(&mut self, reg: Reg, rm: Reg) {
        let mut rex = 0x48;
        if reg.hi() {
            rex |= 0x04; // REX.R
        }
        if rm.hi() {
            rex |= 0x01; // REX.B
        }
        self.emit(&[rex]);
    }

    fn emit_push_rbp(&mut self) {
        self.emit(&[0x55]);
    }

    fn emit_pop_rbp(&mut self) {
        self.emit(&[0x5D]);
    }

    fn emit_push_reg(&mut self, r: Reg) {
        if r.hi() {
            self.emit(&[0x41]);
        }
        self.emit(&[0x50 + r.low()]);
    }

    fn emit_pop_reg(&mut self, r: Reg) {
        if r.hi() {
            self.emit(&[0x41]);
        }
        self.emit(&[0x58 + r.low()]);
    }

    fn emit_mov_rbp_rsp(&mut self) {
        self.emit(&[0x48, 0x89, 0xE5]);
    }

    fn emit_mov_rsp_rbp(&mut self) {
        self.emit(&[0x48, 0x89, 0xEC]);
    }

    fn emit_lea_rsp_rbp(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x8D, 0x65, d8 as u8]); // lea rsp, [rbp + disp8]
        } else {
            self.emit(&[0x48, 0x8D, 0xA5]); // lea rsp, [rbp + disp32]
            self.emit_i32(disp);
        }
    }

    fn emit_lea_reg_base_disp(&mut self, dst: Reg, base: Reg, disp: i32) {
        let rex = 0x48 | if dst.hi() { 0x04 } else { 0 } | if base.hi() { 0x01 } else { 0 };
        let needs_sib = base.low() == 4;
        if disp == 0 && base.low() != 5 {
            self.emit(&[rex, 0x8D, (dst.low() << 3) | base.low()]);
            if needs_sib {
                self.emit(&[0x24]);
            }
        } else if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[rex, 0x8D, 0x40 | (dst.low() << 3) | base.low()]);
            if needs_sib {
                self.emit(&[0x24]);
            }
            self.emit(&[d8 as u8]);
        } else {
            self.emit(&[rex, 0x8D, 0x80 | (dst.low() << 3) | base.low()]);
            if needs_sib {
                self.emit(&[0x24]);
            }
            self.emit_i32(disp);
        }
    }

    fn emit_sub_rsp_imm32(&mut self, imm: i32) {
        self.emit_sub_reg_imm32(Reg::Rsp, imm);
    }

    fn emit_mov_rr(&mut self, dst: Reg, src: Reg) {
        self.rex_w(src, dst);
        self.emit(&[0x89, 0xC0 | (src.low() << 3) | dst.low()]);
    }

    fn emit_mov_edi_imm32(&mut self, imm: u32) {
        self.emit(&[0xBF]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_xor_edi_edi(&mut self) {
        self.emit(&[0x31, 0xFF]);
    }

    fn emit_xor_esi_esi(&mut self) {
        self.emit(&[0x31, 0xF6]);
    }

    fn emit_xor_edx_edx(&mut self) {
        self.emit(&[0x31, 0xD2]);
    }

    fn emit_mov_esi_imm32(&mut self, imm: u32) {
        self.emit(&[0xBE]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_mov_edx_imm32(&mut self, imm: u32) {
        self.emit(&[0xBA]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_mov_r10d_imm32(&mut self, imm: u32) {
        self.emit(&[0x41, 0xBA]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_mov_r8_imm64(&mut self, imm: i64) {
        self.emit(&[0x49, 0xB8]);
        self.emit_i64(imm);
    }

    fn emit_xor_r9d_r9d(&mut self) {
        self.emit(&[0x45, 0x31, 0xC9]);
    }

    fn emit_mov_eax_imm32(&mut self, imm: u32) {
        self.emit(&[0xB8]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_mov_r_imm64(&mut self, dst: Reg, imm: i64) {
        if imm == 0 {
            if dst.hi() {
                self.emit(&[0x45]);
            }
            let r = dst.low();
            self.emit(&[0x31, 0xC0 | (r << 3) | r]); // xor r32, r32
        } else if imm >= 0 && imm <= u32::MAX as i64 {
            if dst.hi() {
                self.emit(&[0x41]);
            }
            self.emit(&[0xB8 + dst.low()]); // mov r32, imm32 (zero-extends to 64-bit)
            self.code.extend_from_slice(&(imm as u32).to_le_bytes());
        } else {
            let rex = if dst.hi() { 0x49 } else { 0x48 };
            self.emit(&[rex, 0xB8 + dst.low()]);
            self.emit_i64(imm);
        }
    }

    fn emit_mov_rax_str_fixup(&mut self, str_id: StrId) {
        self.emit(&[0x48, 0xB8]);
        let patch_offset = self.len();
        self.emit_i64(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: true,
            target: FixupTarget::StrAddr(str_id),
        });
    }

    fn emit_mov_rax_iat_fixup(&mut self, import_idx: usize) {
        self.emit(&[0x48, 0xB8]);
        let patch_offset = self.len();
        self.emit_i64(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: true,
            target: FixupTarget::PeIat(import_idx),
        });
    }

    fn emit_mov_reg_pe_bss_fixup(&mut self, dst: Reg) {
        let rex = if dst.hi() { 0x49 } else { 0x48 };
        self.emit(&[rex, 0xB8 + dst.low()]);
        let patch_offset = self.len();
        self.emit_i64(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: true,
            target: FixupTarget::PeBss,
        });
    }

    fn emit_lea_rax_rbp(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x8D, 0x45, d8 as u8]);
        } else {
            self.emit(&[0x48, 0x8D, 0x85]);
            self.emit_i32(disp);
        }
    }

    fn emit_lea_rcx_rax(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8D, 0x88]);
        self.emit_i32(disp);
    }

    fn emit_load_rax_mem(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8B, 0x80]);
        self.emit_i32(disp);
    }

    fn emit_load_rax_mem_to(&mut self, dst: Reg, disp: i32) {
        let rex = 0x48 | if dst.hi() { 0x04 } else { 0 };
        self.emit(&[rex, 0x8B, 0x80 | (dst.low() << 3)]);
        self.emit_i32(disp);
    }

    fn emit_jae_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x83]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_store_mem_rcx(&mut self, disp: i32) {
        self.emit(&[0x48, 0x89, 0x88]);
        self.emit_i32(disp);
    }

    fn emit_store_rbp_rax(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x89, 0x45, d8 as u8]);
        } else {
            self.emit(&[0x48, 0x89, 0x85]);
            self.emit_i32(disp);
        }
    }

    fn emit_store_rbp_rcx(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x89, 0x4D, d8 as u8]);
        } else {
            self.emit(&[0x48, 0x89, 0x8D]);
            self.emit_i32(disp);
        }
    }

    fn emit_store_rbp_rdx(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x89, 0x55, d8 as u8]);
        } else {
            self.emit(&[0x48, 0x89, 0x95]);
            self.emit_i32(disp);
        }
    }

    fn emit_load_reg_rbp(&mut self, dst: Reg, disp: i32) {
        let rex = 0x48 | if dst.hi() { 0x04 } else { 0 };
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[rex, 0x8B, 0x45 | (dst.low() << 3), d8 as u8]);
        } else {
            self.emit(&[rex, 0x8B, 0x85 | (dst.low() << 3)]);
            self.emit_i32(disp);
        }
    }

    fn emit_store_rbp_arg(&mut self, disp: i32, reg: Reg) {
        let rex = 0x48 | if reg.hi() { 0x04 } else { 0 };
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[rex, 0x89, 0x45 | (reg.low() << 3), d8 as u8]);
        } else {
            self.emit(&[rex, 0x89, 0x85 | (reg.low() << 3)]);
            self.emit_i32(disp);
        }
    }

    fn emit_add_rr(&mut self, dst: Reg, src: Reg) {
        self.rex_w(src, dst);
        self.emit(&[0x01, 0xC0 | (src.low() << 3) | dst.low()]);
    }

    fn emit_sub_rr(&mut self, dst: Reg, src: Reg) {
        self.rex_w(src, dst);
        self.emit(&[0x29, 0xC0 | (src.low() << 3) | dst.low()]);
    }

    fn emit_cmp_rr(&mut self, lhs: Reg, rhs: Reg) {
        self.rex_w(rhs, lhs);
        self.emit(&[0x39, 0xC0 | (rhs.low() << 3) | lhs.low()]);
    }

    fn emit_add_reg_imm32(&mut self, dst: Reg, imm: i32) {
        let rex = 0x48 | if dst.hi() { 0x01 } else { 0 };
        if let Ok(i8v) = i8::try_from(imm) {
            self.emit(&[rex, 0x83, 0xC0 | dst.low(), i8v as u8]);
        } else {
            self.emit(&[rex, 0x81, 0xC0 | dst.low()]);
            self.emit_i32(imm);
        }
    }

    fn emit_sub_reg_imm32(&mut self, dst: Reg, imm: i32) {
        let rex = 0x48 | if dst.hi() { 0x01 } else { 0 };
        if let Ok(i8v) = i8::try_from(imm) {
            self.emit(&[rex, 0x83, 0xE8 | dst.low(), i8v as u8]);
        } else {
            self.emit(&[rex, 0x81, 0xE8 | dst.low()]);
            self.emit_i32(imm);
        }
    }

    fn emit_cmp_reg_imm32(&mut self, lhs: Reg, imm: i32) {
        let rex = 0x48 | if lhs.hi() { 0x01 } else { 0 };
        if let Ok(i8v) = i8::try_from(imm) {
            self.emit(&[rex, 0x83, 0xF8 | lhs.low(), i8v as u8]);
        } else {
            self.emit(&[rex, 0x81, 0xF8 | lhs.low()]);
            self.emit_i32(imm);
        }
    }

    fn emit_add_rdx_imm32(&mut self, imm: i32) {
        self.emit_add_reg_imm32(Reg::Rdx, imm);
    }

    fn emit_imul_rax_rcx(&mut self) {
        self.emit(&[0x48, 0x0F, 0xAF, 0xC1]);
    }

    fn emit_cqo(&mut self) {
        self.emit(&[0x48, 0x99]);
    }

    fn emit_idiv_rcx(&mut self) {
        self.emit(&[0x48, 0xF7, 0xF9]);
    }

    fn emit_neg_rax(&mut self) {
        self.emit(&[0x48, 0xF7, 0xD8]);
    }

    fn emit_xor_rax_1(&mut self) {
        self.emit(&[0x48, 0x83, 0xF0, 0x01]);
    }

    fn emit_setcc_al(&mut self, op: CmpOp) {
        let opcode = match op {
            CmpOp::Eq => 0x94,
            CmpOp::NotEq => 0x95,
            CmpOp::Lt => 0x9C,
            CmpOp::LtEq => 0x9E,
            CmpOp::Gt => 0x9F,
            CmpOp::GtEq => 0x9D,
        };
        self.emit(&[0x0F, opcode, 0xC0]);
    }

    fn emit_movzx_eax_al(&mut self) {
        self.emit(&[0x0F, 0xB6, 0xC0]);
    }

    fn emit_test_rax_rax(&mut self) {
        self.emit(&[0x48, 0x85, 0xC0]);
    }

    fn emit_call_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0xE8]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_jmp_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0xE9]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_jcc_fixup(&mut self, op: CmpOp, target: FixupTarget) {
        let opcode = match op {
            CmpOp::Eq => 0x84,
            CmpOp::NotEq => 0x85,
            CmpOp::Lt => 0x8C,
            CmpOp::LtEq => 0x8E,
            CmpOp::Gt => 0x8F,
            CmpOp::GtEq => 0x8D,
        };
        self.emit(&[0x0F, opcode]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_je_fixup(&mut self, target: FixupTarget) {
        self.emit_jcc_fixup(CmpOp::Eq, target);
    }

    fn emit_jle_fixup(&mut self, target: FixupTarget) {
        self.emit_jcc_fixup(CmpOp::LtEq, target);
    }

    fn emit_ja_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x87]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_jc_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x82]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_jo_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x80]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_syscall(&mut self) {
        self.emit(&[0x0F, 0x05]);
    }

    // x86-64-v3 BMI2 variable shifts (1 uop, non-flag-clobbering)
    fn emit_shlx_rax_rcx(&mut self) {
        self.emit(&[0xC4, 0xE2, 0xF1, 0xF7, 0xC0]); // shlx rax, rax, rcx
    }
    fn emit_sarx_rax_rcx(&mut self) {
        self.emit(&[0xC4, 0xE2, 0xF2, 0xF7, 0xC0]); // sarx rax, rax, rcx
    }
    fn emit_shl_rax_imm8(&mut self, imm: u8) {
        self.emit(&[0x48, 0xC1, 0xE0, imm]); // shl rax, imm8
    }
    fn emit_sar_rax_imm8(&mut self, imm: u8) {
        self.emit(&[0x48, 0xC1, 0xF8, imm]); // sar rax, imm8
    }

    // x86-64-v3 AVX2 256-bit string compare helpers
    fn emit_vmovdqu_ymm0_rdi(&mut self) {
        self.emit(&[0xC5, 0xFE, 0x6F, 0x07]); // vmovdqu ymm0, [rdi]
    }
    fn emit_vpcmpeqb_ymm0_rsi(&mut self) {
        self.emit(&[0xC5, 0xFD, 0x74, 0x06]); // vpcmpeqb ymm0, ymm0, [rsi]
    }
    fn emit_vpmovmskb_eax_ymm0(&mut self) {
        self.emit(&[0xC5, 0xFD, 0xD7, 0xC0]); // vpmovmskb eax, ymm0
    }
    fn emit_vzeroupper(&mut self) {
        self.emit(&[0xC5, 0xF8, 0x77]); // vzeroupper
    }

    fn emit_ud2(&mut self) {
        self.emit(&[0x0F, 0x0B]);
    }

    fn emit_ret(&mut self) {
        self.emit(&[0xC3]);
    }
}

/// Emit `__zev_print_i64(rdi: i64) -> rax: bytes_written` using a 32-byte stack buffer.
/// Handles 0, positive, and negative integers (including i64::MIN via unsigned `div`).
fn emit_print_i64_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(32); // buf at [rbp-32 .. rbp)

    // r8 = sign flag (0 = positive, 1 = negative); rax = unsigned magnitude
    enc.emit(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
    enc.emit_mov_rr(Reg::Rax, Reg::Rdi);
    enc.emit_test_rax_rax();
    let non_neg_patch = enc.len() + 1;
    enc.emit(&[0x79, 0x00]); // jns .pos
    enc.emit(&[0x41, 0xB0, 0x01]); // mov r8b, 1
    enc.emit_neg_rax();
    let pos_label = enc.len();
    enc.code[non_neg_patch] = (pos_label - (non_neg_patch + 1)) as u8;

    // rsi = end of buffer (rbp), rcx = 10
    enc.emit(&[0x48, 0x89, 0xEE]); // mov rsi, rbp
    enc.emit(&[0xB9, 10, 0, 0, 0]); // mov ecx, 10

    // .loop:
    let loop_start = enc.len();
    enc.emit(&[0x48, 0xFF, 0xCE]); // dec rsi
    enc.emit(&[0x31, 0xD2]); // xor edx, edx
    enc.emit(&[0x48, 0xF7, 0xF1]); // div rcx (unsigned: rax = q, rdx = rem)
    enc.emit(&[0x80, 0xC2, b'0']); // add dl, '0'
    enc.emit(&[0x88, 0x16]); // mov [rsi], dl
    enc.emit_test_rax_rax();
    let jnz_rel = (loop_start as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0x75, jnz_rel as u8]); // jnz .loop

    // If negative, prepend '-'
    enc.emit(&[0x45, 0x84, 0xC0]); // test r8b, r8b
    let no_minus_patch = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // jz .write
    enc.emit(&[0x48, 0xFF, 0xCE]); // dec rsi
    enc.emit(&[0xC6, 0x06, b'-']); // mov byte [rsi], '-'
    let write_label = enc.len();
    enc.code[no_minus_patch] = (write_label - (no_minus_patch + 1)) as u8;

    // Write formatted digits from rsi .. rbp
    enc.emit(&[0x48, 0x89, 0xEA]); // mov rdx, rbp
    enc.emit(&[0x48, 0x29, 0xF2]); // sub rdx, rsi
    if abi.target == Target::WindowsX86_64 {
        enc.emit_sub_rsp_imm32(0x40);
        enc.emit(&[0x48, 0x89, 0x74, 0x24, 0x30]); // [rsp+0x30] = buf ptr
        enc.emit(&[0x48, 0x89, 0x54, 0x24, 0x38]); // [rsp+0x38] = len
        enc.emit_mov_r_imm64(Reg::Rcx, -11); // STD_OUTPUT_HANDLE
        enc.emit_mov_rax_iat_fixup(pe::IAT_GET_STD_HANDLE);
        enc.emit(&[0xFF, 0x10]); // call [rax]
        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
        enc.emit(&[0x48, 0x8B, 0x54, 0x24, 0x30]); // rdx = buf ptr
        enc.emit(&[0x44, 0x8B, 0x44, 0x24, 0x38]); // r8d = len
        enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28]); // r9 = &written
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]); // [rsp+0x20] = NULL
        enc.emit_mov_rax_iat_fixup(pe::IAT_WRITE_FILE);
        enc.emit(&[0xFF, 0x10]);
        enc.emit(&[0x8B, 0x44, 0x24, 0x28]); // eax = written
        enc.emit_add_reg_imm32(Reg::Rsp, 0x40);
    } else {
        enc.emit_mov_edi_imm32(1);
        enc.emit_mov_eax_imm32(abi.sys_write);
        enc.emit_syscall();
    }

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `__zev_read_echo(rdi: fd) -> (rax: tag, rdx: total_or_errno)`.
/// Reads in 4096-byte stack chunks and echoes each chunk to stdout.
fn emit_read_echo_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_push_reg(Reg::Rbx); // fd / HANDLE
    enc.emit_push_reg(Reg::R12); // total bytes

    if abi.target == Target::WindowsX86_64 {
        enc.emit_sub_rsp_imm32(0x1040); // [rsp+0x20]=NULL, [rsp+0x28]=count, [rsp+0x40..]=buf
        enc.emit_mov_rr(Reg::Rbx, Reg::Rdi);
        enc.emit_mov_r_imm64(Reg::R12, 0);

        // .loop: ReadFile(rbx, rsp+0x40, 4096, rsp+0x28, NULL)
        let loop_start = enc.len();
        enc.emit_mov_rr(Reg::Rcx, Reg::Rbx);
        enc.emit(&[0x48, 0x8D, 0x54, 0x24, 0x40]); // lea rdx, [rsp+0x40]
        enc.emit(&[0x41, 0xB8]); // mov r8d, 4096
        enc.code.extend_from_slice(&4096u32.to_le_bytes());
        enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28]); // lea r9, [rsp+0x28]
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]); // [rsp+0x20] = NULL
        enc.emit_mov_rax_iat_fixup(pe::IAT_READ_FILE);
        enc.emit(&[0xFF, 0x10]); // call [rax] -> BOOL in eax
        enc.emit_test_rax_rax();
        let err_patch = enc.len() + 1;
        enc.emit(&[0x74, 0x00]); // jz .err
        enc.emit(&[0x8B, 0x44, 0x24, 0x28]); // mov eax, [rsp+0x28] (bytes_read)
        enc.emit_test_rax_rax();
        let eof_patch = enc.len() + 1;
        enc.emit(&[0x74, 0x00]); // jz .eof
        enc.emit_add_rr(Reg::R12, Reg::Rax);

        // GetStdHandle(-11) -> WriteFile(stdout, rsp+0x40, bytes_read, rsp+0x30, NULL)
        enc.emit(&[0x89, 0x44, 0x24, 0x38]); // save bytes_read
        enc.emit_mov_r_imm64(Reg::Rcx, -11);
        enc.emit_mov_rax_iat_fixup(pe::IAT_GET_STD_HANDLE);
        enc.emit(&[0xFF, 0x10]);
        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
        enc.emit(&[0x48, 0x8D, 0x54, 0x24, 0x40]); // lea rdx, [rsp+0x40]
        enc.emit(&[0x44, 0x8B, 0x44, 0x24, 0x38]); // mov r8d, [rsp+0x38]
        enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x30]); // lea r9, [rsp+0x30]
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]);
        enc.emit_mov_rax_iat_fixup(pe::IAT_WRITE_FILE);
        enc.emit(&[0xFF, 0x10]);
        let jmp_back = (loop_start as isize) - ((enc.len() + 2) as isize);
        enc.emit(&[0xEB, jmp_back as u8]); // jmp .loop

        // .eof: return (1, r12)
        let eof_label = enc.len();
        enc.code[eof_patch] = (eof_label - (eof_patch + 1)) as u8;
        enc.emit_mov_eax_imm32(1);
        enc.emit_mov_rr(Reg::Rdx, Reg::R12);
        let done_patch = enc.len() + 1;
        enc.emit(&[0xEB, 0x00]); // jmp .done

        // .err: return (0, 1)
        let err_label = enc.len();
        enc.code[err_patch] = (err_label - (err_patch + 1)) as u8;
        enc.emit(&[0x31, 0xC0]); // xor eax, eax
        enc.emit_mov_edx_imm32(1);

        // .done:
        let done_label = enc.len();
        enc.code[done_patch] = (done_label - (done_patch + 1)) as u8;
        enc.emit_lea_rsp_rbp(-16);
        enc.emit_pop_reg(Reg::R12);
        enc.emit_pop_reg(Reg::Rbx);
        enc.emit_pop_rbp();
        enc.emit_ret();
        return;
    }

    enc.emit_sub_rsp_imm32(4096); // stack buffer at [rsp .. rsp+4096]

    enc.emit_mov_rr(Reg::Rbx, Reg::Rdi);
    enc.emit_mov_r_imm64(Reg::R12, 0);

    // .loop:
    let loop_start = enc.len();
    enc.emit_mov_rr(Reg::Rdi, Reg::Rbx); // fd
    enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp (buf)
    enc.emit_mov_edx_imm32(4096); // count
    enc.emit_mov_eax_imm32(abi.sys_read);
    enc.emit_syscall();

    // If rax == 0 => EOF (done Ok(total))
    enc.emit_test_rax_rax();
    let eof_patch = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .eof
    // If rax < 0 => Err(-rax)
    let err_patch = enc.len() + 1;
    enc.emit(&[0x78, 0x00]); // js .err

    // total += rax; SYS_write(1, rsp, rax)
    enc.emit_add_rr(Reg::R12, Reg::Rax);
    enc.emit(&[0x48, 0x89, 0xC2]); // mov rdx, rax
    enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
    enc.emit_mov_edi_imm32(1); // stdout
    enc.emit_mov_eax_imm32(abi.sys_write);
    enc.emit_syscall();
    let jmp_back = (loop_start as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_back as u8]); // jmp .loop

    // .eof: return (1, r12)
    let eof_label = enc.len();
    enc.code[eof_patch] = (eof_label - (eof_patch + 1)) as u8;
    enc.emit_mov_eax_imm32(1);
    enc.emit_mov_rr(Reg::Rdx, Reg::R12);
    let done_patch = enc.len() + 1;
    enc.emit(&[0xEB, 0x00]); // jmp .done

    // .err: return (0, -rax)
    let err_label = enc.len();
    enc.code[err_patch] = (err_label - (err_patch + 1)) as u8;
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // xor eax, eax

    // .done:
    let done_label = enc.len();
    enc.code[done_patch] = (done_label - (done_patch + 1)) as u8;
    enc.emit_lea_rsp_rbp(-16);
    enc.emit_pop_reg(Reg::R12);
    enc.emit_pop_reg(Reg::Rbx);
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `__zev_open_*(rdi: path_ptr, rsi: path_len) -> (rax: tag, rdx: fd_or_errno)`.
/// Copies up to 4095 bytes into a NUL-terminated stack buffer and opens via OS API.
fn emit_open_helper(enc: &mut Encoder, abi: SysAbi, flags: u32, mode: u32) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(4096);

    // Trap if path_len >= 4096
    enc.emit_cmp_reg_imm32(Reg::Rsi, 4096);
    enc.emit_jae_fixup(FixupTarget::Trap);

    // Copy path_len bytes from rsi/rdi -> rsp using `rep movsb`
    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi); // count = path_len
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdi); // src = path_ptr
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp (dst = buf)
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // mov byte ptr [rdi], 0 (NUL terminator)

    if abi.target == Target::WindowsX86_64 {
        let is_write = flags != 0;
        let access: u32 = if is_write { 0x4000_0000 } else { 0x8000_0000 }; // GENERIC_WRITE / GENERIC_READ
        let disp: u32 = if is_write { 2 } else { 3 }; // CREATE_ALWAYS / OPEN_EXISTING
        enc.emit(&[0x48, 0x89, 0xE1]); // mov rcx, rsp (lpFileName)
        enc.emit_sub_rsp_imm32(0x40); // 32-byte shadow + 3 stack args + alignment
        enc.emit_mov_edx_imm32(access); // dwDesiredAccess
        enc.emit(&[0x41, 0xB8, 1, 0, 0, 0]); // r8d = FILE_SHARE_READ (1)
        enc.emit(&[0x45, 0x31, 0xC9]); // xor r9d, r9d (lpSecurityAttributes = NULL)
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20]); // [rsp+0x20] = dwCreationDisposition
        enc.code.extend_from_slice(&disp.to_le_bytes());
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x28, 0x80, 0, 0, 0]); // [rsp+0x28] = FILE_ATTRIBUTE_NORMAL
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x30, 0, 0, 0, 0]); // [rsp+0x30] = NULL
        enc.emit_mov_rax_iat_fixup(pe::IAT_CREATE_FILE_A);
        enc.emit(&[0xFF, 0x10]); // call [rax] -> HANDLE in rax
        enc.emit_add_reg_imm32(Reg::Rsp, 0x40);

        // INVALID_HANDLE_VALUE (-1) => (0, 1); else => (1, handle)
        enc.emit(&[0x48, 0x83, 0xF8, 0xFF]); // cmp rax, -1
        enc.emit(&[0x75, 0x09]); // jne +9
        enc.emit(&[0x31, 0xC0]); // xor eax, eax (2)
        enc.emit_mov_edx_imm32(1); // mov edx, 1 (5)
        enc.emit(&[0xEB, 0x08]); // jmp +8 (2)
        enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // (3)
        enc.emit_mov_eax_imm32(1); // (5)

        enc.emit_mov_rsp_rbp();
        enc.emit_pop_rbp();
        enc.emit_ret();
        return;
    }

    // SYS_open(rsp, flags, mode)
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    if flags == 0 {
        enc.emit_xor_esi_esi();
    } else {
        enc.emit_mov_esi_imm32(flags);
    }
    if mode == 0 {
        enc.emit_xor_edx_edx();
    } else {
        enc.emit_mov_edx_imm32(mode);
    }
    enc.emit_mov_eax_imm32(abi.sys_open);
    enc.emit_syscall();

    // rax >= 0 => (1, rax); rax < 0 => (0, -rax)
    enc.emit_test_rax_rax();
    enc.emit(&[0x79, 0x0A]); // jns +10
    enc.emit_neg_rax(); // 3 bytes
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // 3 bytes
    enc.emit(&[0x31, 0xC0]); // 2 bytes: xor eax, eax (tag = 0)
    enc.emit(&[0xEB, 0x08]); // 2 bytes: jmp +8
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // 3 bytes
    enc.emit_mov_eax_imm32(1); // 5 bytes: mov eax, 1 (tag = 1)

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `__zev_str_eq(rdi: a_ptr, rsi: a_len, rdx: b_ptr, rcx: b_len) -> rax: 0|1`.
/// Uses an x86-64-v3 AVX2 32-byte chunk fast path with 8-byte and 1-byte scalar tails.
fn emit_str_eq_helper(enc: &mut Encoder) {
    // if a_len != b_len { return 0; }
    enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
    let jne_len = enc.len() + 2;
    enc.emit(&[0x0F, 0x85, 0x00, 0x00, 0x00, 0x00]); // jne .false

    // rsi = b_ptr, rcx = remaining length
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdx);

    // .loop32: while rcx >= 32
    let loop32 = enc.len();
    enc.emit(&[0x48, 0x83, 0xF9, 0x20]); // cmp rcx, 32
    let jb_loop8 = enc.len() + 1;
    enc.emit(&[0x72, 0x00]); // jb .loop8
    enc.emit_vmovdqu_ymm0_rdi(); // vmovdqu ymm0, [rdi]
    enc.emit_vpcmpeqb_ymm0_rsi(); // vpcmpeqb ymm0, ymm0, [rsi]
    enc.emit_vpmovmskb_eax_ymm0(); // vpmovmskb eax, ymm0
    enc.emit(&[0x83, 0xF8, 0xFF]); // cmp eax, -1 (0xFFFFFFFF)
    let jne_avx_false = enc.len() + 1;
    enc.emit(&[0x75, 0x00]); // jne .avx_false
    enc.emit(&[0x48, 0x83, 0xC7, 0x20]); // add rdi, 32
    enc.emit(&[0x48, 0x83, 0xC6, 0x20]); // add rsi, 32
    enc.emit(&[0x48, 0x83, 0xE9, 0x20]); // sub rcx, 32
    let jmp_loop32 = (loop32 as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_loop32 as u8]); // jmp .loop32

    // .loop8: clear upper YMM before scalar ops (safe even if loop32 ran 0 times, fast ~1 cycle).
    let loop8_entry = enc.len();
    enc.code[jb_loop8] = (loop8_entry - (jb_loop8 + 1)) as u8;
    enc.emit_vzeroupper();
    let loop8 = enc.len();
    enc.emit(&[0x48, 0x83, 0xF9, 0x08]); // cmp rcx, 8
    let jb_loop1 = enc.len() + 1;
    enc.emit(&[0x72, 0x00]); // jb .loop1
    enc.emit(&[0x48, 0x8B, 0x07]); // mov rax, [rdi]
    enc.emit(&[0x48, 0x3B, 0x06]); // cmp rax, [rsi]
    let jne_scalar_false1 = enc.len() + 1;
    enc.emit(&[0x75, 0x00]); // jne .false
    enc.emit(&[0x48, 0x83, 0xC7, 0x08]); // add rdi, 8
    enc.emit(&[0x48, 0x83, 0xC6, 0x08]); // add rsi, 8
    enc.emit(&[0x48, 0x83, 0xE9, 0x08]); // sub rcx, 8
    let jmp_loop8 = (loop8 as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_loop8 as u8]); // jmp .loop8

    // .loop1: byte tail
    let loop1 = enc.len();
    enc.code[jb_loop1] = (loop1 - (jb_loop1 + 1)) as u8;
    enc.emit(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    let je_true = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .true
    enc.emit(&[0x0F, 0xB6, 0x07]); // movzx eax, byte ptr [rdi]
    enc.emit(&[0x3A, 0x06]); // cmp al, byte ptr [rsi]
    let jne_scalar_false2 = enc.len() + 1;
    enc.emit(&[0x75, 0x00]); // jne .false
    enc.emit(&[0x48, 0xFF, 0xC7]); // inc rdi
    enc.emit(&[0x48, 0xFF, 0xC6]); // inc rsi
    enc.emit(&[0x48, 0xFF, 0xC9]); // dec rcx
    let jmp_loop1 = (loop1 as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_loop1 as u8]); // jmp .loop1

    // .true:
    let true_lbl = enc.len();
    enc.code[je_true] = (true_lbl - (je_true + 1)) as u8;
    enc.emit(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, 1
    enc.emit(&[0xC3]); // ret

    // .avx_false:
    let avx_false_lbl = enc.len();
    enc.code[jne_avx_false] = (avx_false_lbl - (jne_avx_false + 1)) as u8;
    enc.emit_vzeroupper();

    // .false:
    let false_lbl = enc.len();
    let rel = (false_lbl as isize - (jne_len as isize + 4)) as i32;
    enc.code[jne_len..jne_len + 4].copy_from_slice(&rel.to_le_bytes());
    enc.code[jne_scalar_false1] = (false_lbl - (jne_scalar_false1 + 1)) as u8;
    enc.code[jne_scalar_false2] = (false_lbl - (jne_scalar_false2 + 1)) as u8;
    enc.emit(&[0x31, 0xC0]); // xor eax, eax
    enc.emit(&[0xC3]); // ret
}

/// Emit `__zev_win_init_args()` for Windows PE32+ executables.
/// Calls `kernel32!GetCommandLineA`, splits unquoted spaces/tabs (supporting `"..."`),
/// and writes `(argc, argv)` into the PE `.bss` page using the same layout as Linux/macOS.
fn emit_win_init_args_helper(enc: &mut Encoder) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_push_reg(Reg::Rbx); // src cursor
    enc.emit_push_reg(Reg::R12); // bss base
    enc.emit_push_reg(Reg::R13); // argv write ptr
    enc.emit_push_reg(Reg::R14); // str write ptr
    enc.emit_push_reg(Reg::R15); // argc
    // ret(8) + rbp(8) + 5 regs(40) = 56 -> sub rsp, 0x28 gives 96 (16-byte aligned) + shadow space
    enc.emit_sub_rsp_imm32(0x28);

    // GetCommandLineA() -> rax
    enc.emit_mov_rax_iat_fixup(pe::IAT_GET_COMMAND_LINE_A);
    enc.emit(&[0xFF, 0x10]); // call [rax]
    enc.emit_mov_rr(Reg::Rbx, Reg::Rax);

    enc.emit_mov_reg_pe_bss_fixup(Reg::R12);
    enc.emit(&[0x4D, 0x8D, 0x6C, 0x24, 0x10]); // lea r13, [r12 + 0x10] (argv)
    enc.emit(&[0x4D, 0x8D, 0xB4, 0x24, 0x10, 0x04, 0x00, 0x00]); // lea r14, [r12 + 0x410] (str buf)
    enc.emit_mov_r_imm64(Reg::R15, 0); // argc = 0

    // .outer: skip leading spaces / tabs
    let outer = enc.len();
    enc.emit(&[0x0F, 0xB6, 0x03]); // movzx eax, byte ptr [rbx]
    enc.emit(&[0x84, 0xC0]); // test al, al
    let jz_done1 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .done
    enc.emit(&[0x3C, b' ']); // cmp al, ' '
    let je_skip1 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .skip_ws
    enc.emit(&[0x3C, b'\t']); // cmp al, '\t'
    let je_skip2 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .skip_ws
    let jmp_tok = enc.len() + 1;
    enc.emit(&[0xEB, 0x00]); // jmp .token

    // .skip_ws:
    let skip_ws = enc.len();
    enc.emit(&[0x48, 0xFF, 0xC3]); // inc rbx
    let back_outer = (outer as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, back_outer as u8]);

    // .token: stop if argc >= 127
    let token = enc.len();
    enc.emit(&[0x49, 0x83, 0xFF, 127]); // cmp r15, 127
    let jge_done = enc.len() + 1;
    enc.emit(&[0x7D, 0x00]); // jge .done

    // Check optional opening quote -> ecx = quote_mode (0 or 1)
    enc.emit(&[0x31, 0xC9]); // xor ecx, ecx
    enc.emit(&[0x3C, b'"']); // cmp al, '"'
    let jne_noquote = enc.len() + 1;
    enc.emit(&[0x75, 0x00]);
    enc.emit(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
    enc.emit(&[0x48, 0xFF, 0xC3]); // inc rbx (skip opening '"')
    let noquote = enc.len();

    // Record argv[argc] = r14; argc++
    enc.emit(&[0x4D, 0x89, 0x75, 0x00]); // mov [r13], r14
    enc.emit(&[0x49, 0x83, 0xC5, 0x08]); // add r13, 8
    enc.emit(&[0x49, 0xFF, 0xC7]); // inc r15

    // .copy:
    let copy_loop = enc.len();
    enc.emit(&[0x0F, 0xB6, 0x03]); // movzx eax, byte ptr [rbx]
    enc.emit(&[0x84, 0xC0]); // test al, al
    let jz_end_tok1 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]);
    enc.emit(&[0x85, 0xC9]); // test ecx, ecx
    let jz_unquoted = enc.len() + 1;
    enc.emit(&[0x74, 0x00]);
    // Quoted mode: stop on '"'
    enc.emit(&[0x3C, b'"']);
    let jne_store1 = enc.len() + 1;
    enc.emit(&[0x75, 0x00]);
    enc.emit(&[0x48, 0xFF, 0xC3]); // inc rbx (consume closing '"')
    let jmp_end_tok = enc.len() + 1;
    enc.emit(&[0xEB, 0x00]);

    // .unquoted: stop on space/tab
    let unquoted = enc.len();
    enc.emit(&[0x3C, b' ']);
    let je_end_tok2 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]);
    enc.emit(&[0x3C, b'\t']);
    let je_end_tok3 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]);

    // .store_byte: write byte if r14 < r12 + 0xFF0
    let store_byte = enc.len();
    enc.emit(&[0x49, 0x8D, 0x94, 0x24, 0xF0, 0x0F, 0x00, 0x00]); // lea rdx, [r12 + 0xFF0]
    enc.emit_cmp_rr(Reg::R14, Reg::Rdx);
    let jae_skip_write = enc.len() + 1;
    enc.emit(&[0x73, 0x00]);
    enc.emit(&[0x41, 0x88, 0x06]); // mov byte ptr [r14], al
    enc.emit(&[0x49, 0xFF, 0xC6]); // inc r14
    let skip_write = enc.len();
    enc.emit(&[0x48, 0xFF, 0xC3]); // inc rbx
    let back_copy = (copy_loop as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, back_copy as u8]);

    // .end_tok: NUL-terminate current token and loop back to .outer
    let end_tok = enc.len();
    enc.emit(&[0x41, 0xC6, 0x06, 0x00]); // mov byte ptr [r14], 0
    enc.emit(&[0x49, 0xFF, 0xC6]); // inc r14
    let back_outer2 = (outer as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, back_outer2 as u8]);

    // .done: store argc at [r12] and argv (= r12+0x10) at [r12+8]
    let done = enc.len();
    enc.emit(&[0x4D, 0x89, 0x3C, 0x24]); // mov [r12], r15
    enc.emit(&[0x49, 0x8D, 0x44, 0x24, 0x10]); // lea rax, [r12 + 0x10]
    enc.emit(&[0x49, 0x89, 0x44, 0x24, 0x08]); // mov [r12 + 8], rax

    enc.emit_lea_rsp_rbp(-40);
    enc.emit_pop_reg(Reg::R15);
    enc.emit_pop_reg(Reg::R14);
    enc.emit_pop_reg(Reg::R13);
    enc.emit_pop_reg(Reg::R12);
    enc.emit_pop_reg(Reg::Rbx);
    enc.emit_pop_rbp();
    enc.emit_ret();

    // Patch all rel8 jumps
    let patch = |enc: &mut Encoder, pos: usize, target: usize| {
        let rel = (target as isize) - ((pos + 1) as isize);
        enc.code[pos] = i8::try_from(rel).expect("win_init_args jump out of rel8 range") as u8;
    };
    patch(enc, jz_done1, done);
    patch(enc, je_skip1, skip_ws);
    patch(enc, je_skip2, skip_ws);
    patch(enc, jmp_tok, token);
    patch(enc, jge_done, done);
    patch(enc, jne_noquote, noquote);
    patch(enc, jz_end_tok1, end_tok);
    patch(enc, jz_unquoted, unquoted);
    patch(enc, jne_store1, store_byte);
    patch(enc, jmp_end_tok, end_tok);
    patch(enc, je_end_tok2, end_tok);
    patch(enc, je_end_tok3, end_tok);
    patch(enc, jae_skip_write, skip_write);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_matches_x86_64_bytes() {
        let mut enc = Encoder::new();
        enc.emit_push_rbp();
        enc.emit_mov_rbp_rsp();
        enc.emit_mov_r_imm64(Reg::Rax, 0);
        enc.emit_syscall();
        enc.emit_ret();
        assert_eq!(
            enc.code,
            vec![0x55, 0x48, 0x89, 0xE5, 0x31, 0xC0, 0x0F, 0x05, 0xC3]
        );
    }

    #[test]
    fn encoder_matches_bmi2_and_avx2_bytes() {
        let mut enc = Encoder::new();
        enc.emit_shlx_rax_rcx();
        enc.emit_sarx_rax_rcx();
        enc.emit_shl_rax_imm8(3);
        enc.emit_sar_rax_imm8(2);
        enc.emit_vmovdqu_ymm0_rdi();
        enc.emit_vpcmpeqb_ymm0_rsi();
        enc.emit_vpmovmskb_eax_ymm0();
        enc.emit_vzeroupper();
        assert_eq!(
            enc.code,
            vec![
                0xC4, 0xE2, 0xF1, 0xF7, 0xC0, // shlx rax, rax, rcx
                0xC4, 0xE2, 0xF2, 0xF7, 0xC0, // sarx rax, rax, rcx
                0x48, 0xC1, 0xE0, 0x03,       // shl rax, 3
                0x48, 0xC1, 0xF8, 0x02,       // sar rax, 2
                0xC5, 0xFE, 0x6F, 0x07,       // vmovdqu ymm0, [rdi]
                0xC5, 0xFD, 0x74, 0x06,       // vpcmpeqb ymm0, ymm0, [rsi]
                0xC5, 0xFD, 0xD7, 0xC0,       // vpmovmskb eax, ymm0
                0xC5, 0xF8, 0x77,             // vzeroupper
            ]
        );
    }

    #[test]
    fn encoder_matches_compact_lea_and_disp8() {
        let mut enc = Encoder::new();
        enc.emit_lea_reg_base_disp(Reg::Rdi, Reg::Rbx, -1); // lea rdi, [rbx - 1]
        enc.emit_lea_reg_base_disp(Reg::Rdi, Reg::R12, -2); // lea rdi, [r12 - 2] (SIB)
        enc.emit_load_reg_rbp(Reg::Rax, -8); // mov rax, [rbp - 8]
        enc.emit_store_rbp_rax(-16); // mov [rbp - 16], rax
        assert_eq!(
            enc.code,
            vec![
                0x48, 0x8D, 0x7B, 0xFF,       // lea rdi, [rbx - 1]
                0x49, 0x8D, 0x7C, 0x24, 0xFE, // lea rdi, [r12 - 2]
                0x48, 0x8B, 0x45, 0xF8,       // mov rax, [rbp - 8]
                0x48, 0x89, 0x45, 0xF0,       // mov [rbp - 16], rax
            ]
        );
    }
}
