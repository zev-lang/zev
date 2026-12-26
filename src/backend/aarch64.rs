//! Direct zero-dependency AArch64 (ARM64) machine code backend.
//!
//! Targets both **macOS Apple Silicon (`macos-aarch64`)** and **Linux ARM64 (`linux-aarch64`)**.
//! All instructions are fixed 32-bit little-endian ARMv8-A encodings with no external assembler.

use std::collections::HashMap;

use crate::backend::x86_64::AsmOutput;
use crate::diag::Diagnostic;
use crate::ir::*;
use crate::Target;

/// Hardware AArch64 general-purpose registers (0..=31).
const REGION_BYTES: i64 = 1024 * 1024; // 1 MiB lexical bump arena
const SBUF_MAX_CAP: i64 = REGION_BYTES - 32;

const X0: u32 = 0;
const X1: u32 = 1;
const X2: u32 = 2;
const X3: u32 = 3;
const X4: u32 = 4;
const X5: u32 = 5;
const X6: u32 = 6;
const X7: u32 = 7;
const X8: u32 = 8; // Linux AArch64 syscall number register
const X9: u32 = 9; // scratch
const X10: u32 = 10; // scratch
const X11: u32 = 11; // scratch
const X12: u32 = 12; // scratch
const X13: u32 = 13; // scratch
const X16: u32 = 16; // macOS AArch64 syscall number register
const X19: u32 = 19; // callee-saved helper reg
const X27: u32 = 27; // reserved process argc (saved at _start)
const X28: u32 = 28; // reserved process argv (saved at _start)
const X29: u32 = 29; // FP
const SP: u32 = 31;
const XZR: u32 = 31;

const ARG_REGS: [u32; 8] = [X0, X1, X2, X3, X4, X5, X6, X7];

/// ARM64 condition codes (`B.cond`, `CSET`).
const COND_EQ: u32 = 0x0;
const COND_NE: u32 = 0x1;
const COND_CS: u32 = 0x2; // unsigned >= (HS)
const COND_VS: u32 = 0x6; // overflow
const COND_HI: u32 = 0x8; // unsigned >
const COND_GE: u32 = 0xA;
const COND_LT: u32 = 0xB;
const COND_GT: u32 = 0xC;
const COND_LE: u32 = 0xD;

#[derive(Clone, Copy)]
struct SysAbi {
    is_macos: bool,
    sys_reg: u32,
    svc_imm: u32,
    sys_read: u64,
    sys_write: u64,
    sys_open: u64,
    sys_close: u64,
    sys_exit: u64,
    sys_mmap: u64,
    sys_munmap: u64,
    mmap_flags: u64,
    o_wronly_creat_trunc: u64,
}

impl SysAbi {
    fn for_target(target: Target) -> Self {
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
                mmap_flags: 0x22, // MAP_PRIVATE | MAP_ANONYMOUS (Linux)
                o_wronly_creat_trunc: 0x241,
            },
        }
    }
}

enum FixupTarget {
    Func(String),
    Block(usize, BlockId),
    Trap,
    StrAddr(StrId),
}

enum FixupKind {
    B,
    Bl,
    BCond(u32),
    Adr(u32),
}

struct Fixup {
    word_offset: usize,
    kind: FixupKind,
    target: FixupTarget,
}

pub fn compile_module_for_target(
    module: &IrModule,
    target: Target,
) -> Result<AsmOutput, Vec<Diagnostic>> {
    let abi = SysAbi::for_target(target);
    let mut enc = Encoder::new();

    // _start stub at offset 0: save argc/argv in x27/x28, call main, sys_exit(x0)
    let entry_offset = enc.byte_len();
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

    let mut func_offsets: HashMap<String, usize> = HashMap::new();
    let mut block_offsets: HashMap<(usize, BlockId), usize> = HashMap::new();

    for (func_idx, func) in module.funcs.iter().enumerate() {
        func_offsets.insert(func.name.clone(), enc.byte_len());
        compile_func(&mut enc, func_idx, func, abi, &mut block_offsets);
    }

    // Shared hardware trap stub
    let trap_offset = enc.byte_len();
    enc.emit_brk0();

    // Dead-strip runtime helpers
    let mut needs_print_i64 = false;
    let mut needs_str_eq = false;
    let mut needs_read_echo = false;
    let mut needs_open_read = false;
    let mut needs_open_write = false;
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                match inst {
                    Inst::PrintI64 { .. } => needs_print_i64 = true,
                    Inst::StrEq { .. } => needs_str_eq = true,
                    Inst::SysReadEcho { .. } => needs_read_echo = true,
                    Inst::SysOpenRead { .. } => needs_open_read = true,
                    Inst::SysOpenWrite { .. } => needs_open_write = true,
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

    // Append .rodata string literals (4-byte aligned)
    let mut str_offsets: Vec<usize> = Vec::with_capacity(module.strings.len());
    for s in &module.strings {
        str_offsets.push(enc.byte_len());
        enc.code.extend_from_slice(s);
        while enc.code.len() % 4 != 0 {
            enc.code.push(0);
        }
    }

    // Patch all PC-relative fixups
    for fx in enc.fixups {
        let target_byte = match fx.target {
            FixupTarget::Func(name) => *func_offsets.get(&name).unwrap_or(&trap_offset),
            FixupTarget::Block(fi, bi) => *block_offsets.get(&(fi, bi)).unwrap_or(&trap_offset),
            FixupTarget::Trap => trap_offset,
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

    Ok(AsmOutput {
        code: enc.code,
        entry_offset,
    })
}

fn compile_func(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    abi: SysAbi,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
) {
    // Allocate every slot and vreg sequentially below x29 (FP).
    let mut slot_disps: Vec<i32> = Vec::with_capacity(func.slot_words.len());
    let mut total_words: usize = 0;
    for &words in &func.slot_words {
        total_words += words as usize;
        slot_disps.push(-(total_words as i32 * 8));
    }
    let mut vreg_disps: Vec<i32> = Vec::with_capacity(func.next_vreg as usize);
    for _ in 0..func.next_vreg {
        total_words += 1;
        vreg_disps.push(-(total_words as i32 * 8));
    }

    let raw_bytes = total_words * 8;
    let frame_size = (raw_bytes + 15) & !15;

    let slot_disp = |s: SlotId| -> i32 { slot_disps[s.0 as usize] };
    let vreg_disp = |v: VReg| -> i32 { vreg_disps[v.0 as usize] };

    // Prologue: stp x29, x30, [sp, #-16]!; mov x29, sp; sub sp, sp, #frame_size
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    if frame_size > 0 {
        enc.emit_sub_sp(frame_size as i64);
    }

    // Store incoming parameters (x0..x7 + stack args at [x29 + 16 + (i-8)*8])
    for (i, &(_, slot)) in func.params.iter().enumerate() {
        if i < ARG_REGS.len() {
            enc.emit_store_fp(ARG_REGS[i], slot_disp(slot));
        } else {
            let caller_disp = 16 + ((i - ARG_REGS.len()) as i32 * 8);
            enc.emit_load_fp(X9, caller_disp);
            enc.emit_store_fp(X9, slot_disp(slot));
        }
    }

    let emit_epilogue_ret = |enc: &mut Encoder| {
        enc.emit_u32(0x9100_03BF); // mov sp, x29
        enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
        enc.emit_u32(0xD65F_03C0); // ret
    };

    for (bb_pos, bb) in func.blocks.iter().enumerate() {
        block_offsets.insert((func_idx, bb.id), enc.byte_len());
        let next_bb_id = func.blocks.get(bb_pos + 1).map(|b| b.id);

        for inst in &bb.insts {
            match inst {
                Inst::ConstInt { dst, val } => {
                    enc.emit_mov_imm64(X9, *val);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::ConstBool { dst, val } => {
                    enc.emit_mov_imm64(X9, if *val { 1 } else { 0 });
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::ConstStrPtr { dst, str_id } => {
                    enc.emit_adr_fixup(X9, FixupTarget::StrAddr(*str_id));
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::AddrOfSlot { dst, slot } => {
                    enc.emit_addr_fp(X9, slot_disp(*slot));
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::LoadSlot { dst, slot } => {
                    enc.emit_load_fp(X9, slot_disp(*slot));
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::StoreSlot { slot, src } => {
                    enc.emit_load_fp(X9, vreg_disp(*src));
                    enc.emit_store_fp(X9, slot_disp(*slot));
                }
                Inst::LoadMem { dst, ptr, offset } => {
                    enc.emit_load_fp(X9, vreg_disp(*ptr));
                    enc.emit_mov_imm64(X10, *offset as i64);
                    enc.emit_ldr_reg_off(X9, X9, X10);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::StoreMem { ptr, offset, src } => {
                    enc.emit_load_fp(X9, vreg_disp(*ptr));
                    enc.emit_load_fp(X10, vreg_disp(*src));
                    enc.emit_mov_imm64(X11, *offset as i64);
                    enc.emit_str_reg_off(X10, X9, X11);
                }
                Inst::Neg { dst, src } => {
                    enc.emit_load_fp(X9, vreg_disp(*src));
                    enc.emit_u32(0xCB00_03E0 | (X9 << 16) | X9); // neg x9, x9
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Not { dst, src } => {
                    enc.emit_load_fp(X9, vreg_disp(*src));
                    enc.emit_mov_imm64(X10, 1);
                    enc.emit_eor(X9, X9, X10);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Add {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    if *check_overflow {
                        enc.emit_adds(X9, X9, X10);
                        enc.emit_bcond_fixup(COND_VS, FixupTarget::Trap);
                    } else {
                        enc.emit_add(X9, X9, X10);
                    }
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Sub {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    if *check_overflow {
                        enc.emit_subs(X9, X9, X10);
                        enc.emit_bcond_fixup(COND_VS, FixupTarget::Trap);
                    } else {
                        enc.emit_sub(X9, X9, X10);
                    }
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Mul {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_mul(X11, X9, X10);
                    if *check_overflow {
                        // smulh x12, x9, x10; cmp x12, x11, asr #63; b.ne trap
                        enc.emit_u32(0x9B40_7C00 | (X10 << 16) | (X9 << 5) | X12);
                        enc.emit_u32(0xEB8B_FC1F | (X12 << 5)); // cmp x12, x11, asr #63
                        enc.emit_bcond_fixup(COND_NE, FixupTarget::Trap);
                    }
                    enc.emit_store_fp(X11, vreg_disp(*dst));
                }
                Inst::Div { dst, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_cmp_reg_imm0(X10);
                    enc.emit_bcond_fixup(COND_EQ, FixupTarget::Trap);
                    enc.emit_sdiv(X9, X9, X10);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Rem { dst, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_cmp_reg_imm0(X10);
                    enc.emit_bcond_fixup(COND_EQ, FixupTarget::Trap);
                    enc.emit_sdiv(X11, X9, X10);
                    enc.emit_msub(X12, X11, X10, X9); // x12 = x9 - x11 * x10
                    enc.emit_store_fp(X12, vreg_disp(*dst));
                }
                Inst::BitAnd { dst, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_and(X9, X9, X10);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::BitOr { dst, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_orr(X9, X9, X10);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::BitXor { dst, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_eor(X9, X9, X10);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Shl { dst, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_u32(0x9AC0_2000 | (X10 << 16) | (X9 << 5) | X9); // lslv
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Shr { dst, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_u32(0x9AC0_2800 | (X10 << 16) | (X9 << 5) | X9); // asrv
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Cmp { dst, op, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_cmp_rr(X9, X10);
                    enc.emit_cset(X9, cmp_to_cond(*op));
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::FNeg { dst, src } => {
                    enc.emit_load_fp(X9, vreg_disp(*src));
                    enc.emit_mov_imm64(X10, i64::MIN);
                    enc.emit_eor(X9, X9, X10);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::FAdd { dst, lhs, rhs } => {
                    emit_fbin(enc, 0x1E60_2800, *dst, *lhs, *rhs, &vreg_disp);
                }
                Inst::FSub { dst, lhs, rhs } => {
                    emit_fbin(enc, 0x1E60_3800, *dst, *lhs, *rhs, &vreg_disp);
                }
                Inst::FMul { dst, lhs, rhs } => {
                    emit_fbin(enc, 0x1E60_0800, *dst, *lhs, *rhs, &vreg_disp);
                }
                Inst::FDiv { dst, lhs, rhs } => {
                    emit_fbin(enc, 0x1E60_1800, *dst, *lhs, *rhs, &vreg_disp);
                }
                Inst::FCmp { dst, op, lhs, rhs } => {
                    enc.emit_load_fp(X9, vreg_disp(*lhs));
                    enc.emit_load_fp(X10, vreg_disp(*rhs));
                    enc.emit_u32(0x9E67_0000 | (X9 << 5)); // fmov d0, x9
                    enc.emit_u32(0x9E67_0000 | (X10 << 5) | 1); // fmov d1, x10
                    enc.emit_u32(0x1E61_2000); // fcmp d0, d1
                    enc.emit_cset(X9, cmp_to_cond(*op));
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Cast { dst, kind, src } => {
                    enc.emit_load_fp(X9, vreg_disp(*src));
                    match kind {
                        CastKind::Identity => {}
                        CastKind::TruncU8 => enc.emit_u32(0xD340_1C00 | (X9 << 5) | X9),
                        CastKind::SignI32 => enc.emit_u32(0x9340_7C00 | (X9 << 5) | X9),
                        CastKind::IntToF64 => {
                            enc.emit_u32(0x9E62_0000 | (X9 << 5)); // scvtf d0, x9
                            enc.emit_u32(0x9E66_0000 | X9); // fmov x9, d0
                        }
                        CastKind::F64ToInt => {
                            enc.emit_u32(0x9E67_0000 | (X9 << 5)); // fmov d0, x9
                            enc.emit_u32(0x9E78_0000 | X9); // fcvtzs x9, d0
                        }
                    }
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::WriteStr { dst, fd, ptr, len } => {
                    enc.emit_mov_imm64(X0, *fd as i64);
                    enc.emit_load_fp(X1, vreg_disp(*ptr));
                    enc.emit_load_fp(X2, vreg_disp(*len));
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_write as i64);
                    enc.emit_svc(abi.svc_imm);
                    enc.emit_store_fp(X0, vreg_disp(*dst));
                }
                Inst::PrintI64 { dst, val } => {
                    enc.emit_load_fp(X0, vreg_disp(*val));
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_print_i64".to_string()));
                    enc.emit_store_fp(X0, vreg_disp(*dst));
                }
                Inst::Exit { code } => {
                    enc.emit_load_fp(X0, vreg_disp(*code));
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_exit as i64);
                    enc.emit_svc(abi.svc_imm);
                    enc.emit_brk0();
                }
                Inst::SysClose { dst, fd } => {
                    enc.emit_load_fp(X0, vreg_disp(*fd));
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_close as i64);
                    enc.emit_svc(abi.svc_imm);
                    enc.emit_store_fp(X0, vreg_disp(*dst));
                }
                Inst::SysWriteFd {
                    dst_tag,
                    dst_val,
                    fd,
                    ptr,
                    len,
                } => {
                    enc.emit_load_fp(X0, vreg_disp(*fd));
                    enc.emit_load_fp(X1, vreg_disp(*ptr));
                    enc.emit_load_fp(X2, vreg_disp(*len));
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_write as i64);
                    enc.emit_svc(abi.svc_imm);
                    enc.emit_cmp_reg_imm0(X0);
                    enc.emit_bcond_imm(COND_GE, 4); // skip err block (3 insns)
                    enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
                    enc.emit_mov_imm64(X0, 0);
                    enc.emit_b_imm(3); // skip ok block (2 insns)
                    enc.emit_mov_rr(X1, X0);
                    enc.emit_mov_imm64(X0, 1);
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::RegionEnter { state_slot } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_mov_imm64(X0, 0);
                    enc.emit_mov_imm64(X1, REGION_BYTES);
                    enc.emit_mov_imm64(X2, 3); // PROT_READ | PROT_WRITE
                    enc.emit_mov_imm64(X3, abi.mmap_flags as i64);
                    enc.emit_mov_imm64(X4, -1);
                    enc.emit_mov_imm64(X5, 0);
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_mmap as i64);
                    enc.emit_svc(abi.svc_imm);
                    enc.emit_cmp_reg_imm0(X0);
                    enc.emit_bcond_fixup(COND_LE, FixupTarget::Trap);
                    enc.emit_store_fp(X0, base_disp);
                    enc.emit_store_fp(X0, base_disp + 8);
                }
                Inst::RegionAlloc {
                    dst,
                    state_slot,
                    size,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_fp(X9, base_disp + 8); // cursor
                    enc.emit_mov_imm64(X10, *size as i64);
                    enc.emit_add(X10, X9, X10); // next cursor
                    enc.emit_load_fp(X11, base_disp); // base
                    enc.emit_mov_imm64(X12, REGION_BYTES);
                    enc.emit_add(X11, X11, X12); // end
                    enc.emit_cmp_rr(X10, X11);
                    enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    enc.emit_store_fp(X10, base_disp + 8);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::RegionExit { state_slot } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_fp(X0, base_disp);
                    enc.emit_mov_imm64(X1, REGION_BYTES);
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_munmap as i64);
                    enc.emit_svc(abi.svc_imm);
                }
                Inst::StrEq {
                    dst,
                    a_ptr,
                    a_len,
                    b_ptr,
                    b_len,
                } => {
                    enc.emit_load_fp(X0, vreg_disp(*a_ptr));
                    enc.emit_load_fp(X1, vreg_disp(*a_len));
                    enc.emit_load_fp(X2, vreg_disp(*b_ptr));
                    enc.emit_load_fp(X3, vreg_disp(*b_len));
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_str_eq".to_string()));
                    enc.emit_store_fp(X0, vreg_disp(*dst));
                }
                Inst::StrByteAt { dst, ptr, len, idx } => {
                    enc.emit_load_fp(X9, vreg_disp(*ptr));
                    enc.emit_load_fp(X10, vreg_disp(*len));
                    enc.emit_load_fp(X11, vreg_disp(*idx));
                    enc.emit_cmp_rr(X11, X10);
                    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap); // unsigned idx >= len
                    enc.emit_u32(0x3860_6800 | (X11 << 16) | (X9 << 5) | X9); // ldrb w9, [x9, x11]
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::StrSlice {
                    dst_ptr,
                    dst_len,
                    ptr,
                    len,
                    start,
                    end,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*ptr));
                    enc.emit_load_fp(X10, vreg_disp(*len));
                    enc.emit_load_fp(X11, vreg_disp(*start));
                    enc.emit_load_fp(X12, vreg_disp(*end));
                    enc.emit_cmp_rr(X12, X10);
                    enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    enc.emit_cmp_rr(X11, X12);
                    enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    enc.emit_add(X9, X9, X11);
                    enc.emit_sub(X12, X12, X11);
                    enc.emit_store_fp(X9, vreg_disp(*dst_ptr));
                    enc.emit_store_fp(X12, vreg_disp(*dst_len));
                }
                Inst::VecNew {
                    dst,
                    state_slot,
                    cap,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_fp(X10, vreg_disp(*cap));
                    enc.emit_mov_imm64(X11, 8189);
                    enc.emit_cmp_rr(X10, X11);
                    enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    // bytes = cap * 8 + 24
                    enc.emit_u32(0xD37D_F000 | (X10 << 5) | X11); // lsl x11, x10, #3
                    enc.emit_mov_imm64(X12, 24);
                    enc.emit_add(X11, X11, X12);
                    enc.emit_load_fp(X9, base_disp + 8); // cursor
                    enc.emit_add(X12, X9, X11); // next cursor
                    enc.emit_load_fp(X11, base_disp); // base
                    enc.emit_mov_imm64(X13, REGION_BYTES);
                    enc.emit_add(X11, X11, X13);
                    enc.emit_cmp_rr(X12, X11);
                    enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    enc.emit_store_fp(X12, base_disp + 8);
                    // header: [x9+0]=x9+24, [x9+8]=0, [x9+16]=cap
                    enc.emit_mov_imm64(X11, 24);
                    enc.emit_add(X12, X9, X11);
                    enc.emit_str_uimm(X12, X9, 0);
                    enc.emit_str_uimm(XZR, X9, 1);
                    enc.emit_str_uimm(X10, X9, 2);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::VecPush { vec_ptr, val } => {
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_ldr_uimm(X10, X9, 1); // len
                    enc.emit_ldr_uimm(X11, X9, 2); // cap
                    enc.emit_cmp_rr(X10, X11);
                    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);
                    enc.emit_ldr_uimm(X11, X9, 0); // data_ptr
                    enc.emit_load_fp(X12, vreg_disp(*val));
                    enc.emit_u32(0xF820_7800 | (X10 << 16) | (X11 << 5) | X12); // str x12, [x11, x10, lsl #3]
                    enc.emit_mov_imm64(X12, 1);
                    enc.emit_add(X10, X10, X12);
                    enc.emit_str_uimm(X10, X9, 1);
                }
                Inst::VecGet { dst, vec_ptr, idx } => {
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_ldr_uimm(X10, X9, 1); // len
                    enc.emit_load_fp(X11, vreg_disp(*idx));
                    enc.emit_cmp_rr(X11, X10);
                    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);
                    enc.emit_ldr_uimm(X10, X9, 0); // data_ptr
                    enc.emit_u32(0xF860_7800 | (X11 << 16) | (X10 << 5) | X9); // ldr x9, [x10, x11, lsl #3]
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::VecSet { vec_ptr, idx, val } => {
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_ldr_uimm(X10, X9, 1); // len
                    enc.emit_load_fp(X11, vreg_disp(*idx));
                    enc.emit_cmp_rr(X11, X10);
                    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);
                    enc.emit_ldr_uimm(X10, X9, 0); // data_ptr
                    enc.emit_load_fp(X12, vreg_disp(*val));
                    enc.emit_u32(0xF820_7800 | (X11 << 16) | (X10 << 5) | X12); // str x12, [x10, x11, lsl #3]
                }
                Inst::VecLen { dst, vec_ptr } => {
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_ldr_uimm(X9, X9, 1);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::Call { dst, callee, args } => {
                    emit_call_args(enc, args, &vreg_disp);
                    enc.emit_bl_fixup(FixupTarget::Func(callee.clone()));
                    let extra = args.len().saturating_sub(ARG_REGS.len());
                    if extra > 0 {
                        let cleanup = ((extra * 8) + 15) & !15;
                        enc.emit_add_sp(cleanup as i64);
                    }
                    if let Some(d) = dst {
                        enc.emit_store_fp(X0, vreg_disp(*d));
                    }
                }
                Inst::Call2 {
                    dst_tag,
                    dst_val,
                    callee,
                    args,
                } => {
                    emit_call_args(enc, args, &vreg_disp);
                    enc.emit_bl_fixup(FixupTarget::Func(callee.clone()));
                    let extra = args.len().saturating_sub(ARG_REGS.len());
                    if extra > 0 {
                        let cleanup = ((extra * 8) + 15) & !15;
                        enc.emit_add_sp(cleanup as i64);
                    }
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysOpenRead {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                } => {
                    enc.emit_load_fp(X0, vreg_disp(*path_ptr));
                    enc.emit_load_fp(X1, vreg_disp(*path_len));
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_open_read".to_string()));
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysOpenWrite {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                } => {
                    enc.emit_load_fp(X0, vreg_disp(*path_ptr));
                    enc.emit_load_fp(X1, vreg_disp(*path_len));
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_open_write".to_string()));
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysReadEcho {
                    dst_tag,
                    dst_val,
                    fd,
                } => {
                    enc.emit_load_fp(X0, vreg_disp(*fd));
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_read_echo".to_string()));
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysReadFd {
                    dst_tag,
                    dst_val,
                    fd,
                    buf_ptr,
                } => {
                    // x0 = fd, x9 = buf_ptr, x1 = data_ptr + len, x2 = cap - len
                    enc.emit_load_fp(X0, vreg_disp(*fd));
                    enc.emit_load_fp(X9, vreg_disp(*buf_ptr));
                    enc.emit_ldr_uimm(X1, X9, 0);
                    enc.emit_ldr_uimm(X10, X9, 1);
                    enc.emit_ldr_uimm(X2, X9, 2);
                    enc.emit_add(X1, X1, X10);
                    enc.emit_sub(X2, X2, X10);
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_read as i64);
                    enc.emit_svc(abi.svc_imm);
                    // cmp x0, xzr
                    enc.emit_subs(XZR, X0, XZR);
                    // b.ge .ok (+4 words: sub, movz, b)
                    enc.emit_bcond_imm(COND_GE, 4);
                    enc.emit_sub(X1, XZR, X0); // val = -errno
                    enc.emit_mov_imm64(X0, 0); // tag = 0 (Err)
                    enc.emit_b_imm(6); // b .done (+6 words: ldr_fp, ldr, add, str, mov, movz)
                    // .ok:
                    enc.emit_load_fp(X9, vreg_disp(*buf_ptr));
                    enc.emit_ldr_uimm(X10, X9, 1);
                    enc.emit_add(X10, X10, X0);
                    enc.emit_str_uimm(X10, X9, 1);
                    enc.emit_mov_rr(X1, X0); // val = n
                    enc.emit_mov_imm64(X0, 1); // tag = 1 (Ok)
                    // .done:
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::Argc { dst } => {
                    enc.emit_store_fp(X27, vreg_disp(*dst));
                }
                Inst::ArgAt {
                    dst_ptr,
                    dst_len,
                    idx,
                } => {
                    enc.emit_load_fp(X10, vreg_disp(*idx));
                    enc.emit_cmp_rr(X10, X27);
                    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap); // unsigned idx >= argc
                    enc.emit_u32(0xF860_7800 | (X10 << 16) | (X28 << 5) | X9); // ldr x9, [x28, x10, lsl #3]
                    // Inline strlen: x10 = len
                    enc.emit_mov_imm64(X10, 0);
                    let len_loop = enc.word_len();
                    enc.emit_u32(0x3860_6800 | (X10 << 16) | (X9 << 5) | X11); // ldrb w11, [x9, x10]
                    enc.emit_cmp_reg_imm0(X11);
                    enc.emit_bcond_imm(COND_EQ, 3); // skip add + b
                    enc.emit_add_imm12(X10, X10, 1);
                    let back = (len_loop as i32) - (enc.word_len() as i32);
                    enc.emit_b_imm(back);
                    enc.emit_store_fp(X9, vreg_disp(*dst_ptr));
                    enc.emit_store_fp(X10, vreg_disp(*dst_len));
                }
                Inst::SBufNew {
                    dst,
                    state_slot,
                    cap,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_fp(X10, vreg_disp(*cap));
                    enc.emit_mov_imm64(X11, SBUF_MAX_CAP);
                    enc.emit_cmp_rr(X10, X11);
                    enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    // aligned = (cap + 31) & !7
                    enc.emit_add_imm12(X11, X10, 31);
                    enc.emit_mov_imm64(X12, -8);
                    enc.emit_and(X11, X11, X12);
                    enc.emit_load_fp(X9, base_disp + 8); // cursor
                    enc.emit_add(X12, X9, X11); // next cursor
                    enc.emit_load_fp(X11, base_disp); // base
                    enc.emit_mov_imm64(X13, REGION_BYTES);
                    enc.emit_add(X11, X11, X13);
                    enc.emit_cmp_rr(X12, X11);
                    enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    enc.emit_store_fp(X12, base_disp + 8);
                    // header: [x9+0]=x9+24, [x9+8]=0, [x9+16]=cap
                    enc.emit_add_imm12(X12, X9, 24);
                    enc.emit_str_uimm(X12, X9, 0);
                    enc.emit_str_uimm(XZR, X9, 1);
                    enc.emit_str_uimm(X10, X9, 2);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::SBufPushStr {
                    buf_ptr,
                    str_ptr,
                    str_len,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*buf_ptr));
                    enc.emit_load_fp(X10, vreg_disp(*str_ptr));
                    enc.emit_load_fp(X11, vreg_disp(*str_len));
                    enc.emit_ldr_uimm(X12, X9, 1); // len
                    enc.emit_ldr_uimm(X13, X9, 2); // cap
                    enc.emit_adds(X12, X12, X11); // new_len
                    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap); // unsigned overflow
                    enc.emit_cmp_rr(X12, X13);
                    enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    // dst_byte = data_ptr + old_len
                    enc.emit_ldr_uimm(X13, X9, 0); // data_ptr
                    enc.emit_ldr_uimm(X0, X9, 1); // old_len
                    enc.emit_add(X13, X13, X0);
                    // copy x11 bytes from x10 to x13
                    let cp_loop = enc.word_len();
                    enc.emit_cmp_reg_imm0(X11);
                    enc.emit_bcond_imm(COND_EQ, 6); // skip 5 insns
                    enc.emit_u32(0x3940_0000 | (X10 << 5) | X0); // ldrb w0, [x10]
                    enc.emit_u32(0x3900_0000 | (X13 << 5) | X0); // strb w0, [x13]
                    enc.emit_add_imm12(X10, X10, 1);
                    enc.emit_add_imm12(X13, X13, 1);
                    enc.emit_sub_imm12(X11, X11, 1);
                    let cp_back = (cp_loop as i32) - (enc.word_len() as i32);
                    enc.emit_b_imm(cp_back);
                    enc.emit_str_uimm(X12, X9, 1); // store new_len
                }
                Inst::SBufPushByte { buf_ptr, byte } => {
                    enc.emit_load_fp(X9, vreg_disp(*buf_ptr));
                    enc.emit_load_fp(X10, vreg_disp(*byte));
                    enc.emit_ldr_uimm(X11, X9, 1); // len
                    enc.emit_ldr_uimm(X12, X9, 2); // cap
                    enc.emit_cmp_rr(X11, X12);
                    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);
                    enc.emit_ldr_uimm(X12, X9, 0); // data_ptr
                    enc.emit_u32(0x3820_6800 | (X11 << 16) | (X12 << 5) | X10); // strb w10, [x12, x11]
                    enc.emit_add_imm12(X11, X11, 1);
                    enc.emit_str_uimm(X11, X9, 1);
                }
                Inst::SBufAsStr {
                    dst_ptr,
                    dst_len,
                    buf_ptr,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*buf_ptr));
                    enc.emit_ldr_uimm(X10, X9, 0);
                    enc.emit_ldr_uimm(X11, X9, 1);
                    enc.emit_store_fp(X10, vreg_disp(*dst_ptr));
                    enc.emit_store_fp(X11, vreg_disp(*dst_len));
                }
            }
        }

        match &bb.term {
            Terminator::Ret(val) => {
                if let Some(v) = val {
                    enc.emit_load_fp(X0, vreg_disp(*v));
                }
                emit_epilogue_ret(enc);
            }
            Terminator::Ret2(t, v) => {
                enc.emit_load_fp(X0, vreg_disp(*t));
                enc.emit_load_fp(X1, vreg_disp(*v));
                emit_epilogue_ret(enc);
            }
            Terminator::Br(target) => {
                if next_bb_id != Some(*target) {
                    enc.emit_b_fixup(FixupTarget::Block(func_idx, *target));
                }
            }
            Terminator::CondBr {
                cond,
                then_bb,
                else_bb,
            } => {
                enc.emit_load_fp(X9, vreg_disp(*cond));
                enc.emit_cmp_reg_imm0(X9);
                if next_bb_id == Some(*then_bb) {
                    enc.emit_bcond_fixup(COND_EQ, FixupTarget::Block(func_idx, *else_bb));
                } else if next_bb_id == Some(*else_bb) {
                    enc.emit_bcond_fixup(COND_NE, FixupTarget::Block(func_idx, *then_bb));
                } else {
                    enc.emit_bcond_fixup(COND_NE, FixupTarget::Block(func_idx, *then_bb));
                    enc.emit_b_fixup(FixupTarget::Block(func_idx, *else_bb));
                }
            }
            Terminator::Trap(_) | Terminator::Unreachable => {
                enc.emit_brk0();
            }
        }
    }
}

fn emit_call_args(enc: &mut Encoder, args: &[VReg], vreg_disp: &impl Fn(VReg) -> i32) {
    let extra = args.len().saturating_sub(ARG_REGS.len());
    if extra > 0 {
        let stack_bytes = ((extra * 8) + 15) & !15;
        enc.emit_sub_sp(stack_bytes as i64);
        for (idx, arg) in args.iter().skip(ARG_REGS.len()).enumerate() {
            enc.emit_load_fp(X9, vreg_disp(*arg));
            enc.emit_str_uimm(X9, SP, idx as u32);
        }
    }
    for (i, arg) in args.iter().take(ARG_REGS.len()).enumerate() {
        enc.emit_load_fp(ARG_REGS[i], vreg_disp(*arg));
    }
}

fn emit_fbin(
    enc: &mut Encoder,
    op_base: u32,
    dst: VReg,
    lhs: VReg,
    rhs: VReg,
    vreg_disp: &impl Fn(VReg) -> i32,
) {
    enc.emit_load_fp(X9, vreg_disp(lhs));
    enc.emit_load_fp(X10, vreg_disp(rhs));
    enc.emit_u32(0x9E67_0000 | (X9 << 5)); // fmov d0, x9
    enc.emit_u32(0x9E67_0000 | (X10 << 5) | 1); // fmov d1, x10
    enc.emit_u32(op_base | (1 << 16)); // fop d0, d0, d1
    enc.emit_u32(0x9E66_0000 | X9); // fmov x9, d0
    enc.emit_store_fp(X9, vreg_disp(dst));
}

fn cmp_to_cond(op: CmpOp) -> u32 {
    match op {
        CmpOp::Eq => COND_EQ,
        CmpOp::NotEq => COND_NE,
        CmpOp::Lt => COND_LT,
        CmpOp::LtEq => COND_LE,
        CmpOp::Gt => COND_GT,
        CmpOp::GtEq => COND_GE,
    }
}

/// Emit `__zev_print_i64(x0: i64) -> x0: bytes_written` using a 32-byte stack buffer.
fn emit_print_i64_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(32);

    // x12 = sign flag, x9 = unsigned magnitude
    enc.emit_mov_imm64(X12, 0);
    enc.emit_mov_rr(X9, X0);
    enc.emit_cmp_reg_imm0(X9);
    enc.emit_bcond_imm(COND_GE, 3); // skip neg + flag
    enc.emit_mov_imm64(X12, 1);
    enc.emit_u32(0xCB00_03E0 | (X9 << 16) | X9); // neg x9, x9

    // x10 = end of buffer (x29), x11 = 10
    enc.emit_u32(0x9100_03AA); // add x10, x29, #0 (mov x10, x29)
    enc.emit_mov_imm64(X11, 10);

    // .loop:
    let loop_idx = enc.word_len();
    enc.emit_sub_imm12(X10, X10, 1);
    enc.emit_u32(0x9AC0_0800 | (X11 << 16) | (X9 << 5) | X13); // udiv x13, x9, x11
    enc.emit_msub(X0, X13, X11, X9); // rem = x9 - x13 * 10
    enc.emit_add_imm12(X0, X0, b'0' as u32);
    enc.emit_u32(0x3900_0140); // strb w0, [x10]
    enc.emit_mov_rr(X9, X13);
    enc.emit_cmp_reg_imm0(X9);
    let back_rel = (loop_idx as i32) - (enc.word_len() as i32);
    enc.emit_bcond_imm(COND_NE, back_rel);

    // If negative, prepend '-'
    enc.emit_cmp_reg_imm0(X12);
    enc.emit_bcond_imm(COND_EQ, 4); // skip 3 insns
    enc.emit_sub_imm12(X10, X10, 1);
    enc.emit_mov_imm64(X0, b'-' as i64);
    enc.emit_u32(0x3900_0140); // strb w0, [x10]

    // SYS_write(1, x10, x29 - x10)
    enc.emit_u32(0x9100_03A2); // mov x2, x29
    enc.emit_sub(X2, X2, X10);
    enc.emit_mov_rr(X1, X10);
    enc.emit_mov_imm64(X0, 1);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_write as i64);
    enc.emit_svc(abi.svc_imm);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit `__zev_str_eq(x0: a_ptr, x1: a_len, x2: b_ptr, x3: b_len) -> x0: 0|1`.
fn emit_str_eq_helper(enc: &mut Encoder) {
    enc.emit_cmp_rr(X1, X3);
    let ne_len_patch = enc.word_len();
    enc.emit_u32(0); // b.ne .false

    // Loop x1 bytes comparing [x0] and [x2]
    let loop_idx = enc.word_len();
    enc.emit_cmp_reg_imm0(X1);
    let eq_true_patch = enc.word_len();
    enc.emit_u32(0); // b.eq .true
    enc.emit_u32(0x3940_0009); // ldrb w9, [x0]
    enc.emit_u32(0x3940_004A); // ldrb w10, [x2]
    enc.emit_cmp_rr(X9, X10);
    let ne_byte_patch = enc.word_len();
    enc.emit_u32(0); // b.ne .false
    enc.emit_add_imm12(X0, X0, 1);
    enc.emit_add_imm12(X2, X2, 1);
    enc.emit_sub_imm12(X1, X1, 1);
    let back_rel = (loop_idx as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(back_rel);

    // .true:
    let true_idx = enc.word_len();
    enc.emit_mov_imm64(X0, 1);
    enc.emit_u32(0xD65F_03C0); // ret

    // .false:
    let false_idx = enc.word_len();
    enc.emit_mov_imm64(X0, 0);
    enc.emit_u32(0xD65F_03C0); // ret

    let patch_bcond = |enc: &mut Encoder, from: usize, to: usize, cond: u32| {
        let rel = (to as i32) - (from as i32);
        let insn = 0x5400_0000 | (((rel as u32) & 0x7_FFFF) << 5) | cond;
        enc.code[from * 4..from * 4 + 4].copy_from_slice(&insn.to_le_bytes());
    };
    patch_bcond(enc, ne_len_patch, false_idx, COND_NE);
    patch_bcond(enc, eq_true_patch, true_idx, COND_EQ);
    patch_bcond(enc, ne_byte_patch, false_idx, COND_NE);
}

/// Emit `__zev_read_echo(x0: fd) -> (x0: tag, x1: total_or_errno)`.
/// Reads 4096-byte stack chunks via SYS_read and echoes each chunk to stdout via SYS_write.
fn emit_read_echo_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    // Save callee-saved x19 (total) & x20 (fd) -> 16 bytes
    enc.emit_u32(0xA9BF_53F3); // stp x19, x20, [sp, #-16]!
    enc.emit_sub_sp(4096); // buf at [sp .. sp+4096]

    enc.emit_mov_rr(X19, XZR); // total = 0
    enc.emit_mov_rr(20, X0); // fd = x0

    // .loop:
    let loop_idx = enc.word_len();
    enc.emit_mov_rr(X0, 20);
    enc.emit_add_imm12(X1, SP, 0);
    enc.emit_mov_imm64(X2, 4096);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_read as i64);
    enc.emit_svc(abi.svc_imm);

    enc.emit_cmp_reg_imm0(X0);
    let eof_patch = enc.word_len();
    enc.emit_u32(0); // b.eq .eof
    let err_patch = enc.word_len();
    enc.emit_u32(0); // b.lt .err

    // total += x0; SYS_write(1, sp, x0)
    enc.emit_add(X19, X19, X0);
    enc.emit_mov_rr(X2, X0);
    enc.emit_add_imm12(X1, SP, 0);
    enc.emit_mov_imm64(X0, 1);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_write as i64);
    enc.emit_svc(abi.svc_imm);
    let back_rel = (loop_idx as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(back_rel);

    // .eof: return (1, x19)
    let eof_idx = enc.word_len();
    enc.emit_mov_imm64(X0, 1);
    enc.emit_mov_rr(X1, X19);
    let done_patch = enc.word_len();
    enc.emit_u32(0); // b .done

    // .err: return (0, -x0)
    let err_idx = enc.word_len();
    enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
    enc.emit_mov_imm64(X0, 0);

    // .done:
    let done_idx = enc.word_len();
    enc.emit_add_sp(4096);
    enc.emit_u32(0xA8C1_53F3); // ldp x19, x20, [sp], #16
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret

    let patch_bcond = |enc: &mut Encoder, from: usize, to: usize, cond: u32| {
        let rel = (to as i32) - (from as i32);
        let insn = 0x5400_0000 | (((rel as u32) & 0x7_FFFF) << 5) | cond;
        enc.code[from * 4..from * 4 + 4].copy_from_slice(&insn.to_le_bytes());
    };
    patch_bcond(enc, eof_patch, eof_idx, COND_EQ);
    patch_bcond(enc, err_patch, err_idx, COND_LT);
    let done_rel = (done_idx as i32) - (done_patch as i32);
    let done_insn = 0x1400_0000 | ((done_rel as u32) & 0x03FF_FFFF);
    enc.code[done_patch * 4..done_patch * 4 + 4].copy_from_slice(&done_insn.to_le_bytes());
}

/// Emit `__zev_open_*(x0: path_ptr, x1: path_len) -> (x0: tag, x1: fd_or_errno)`.
/// Copies up to 4095 bytes into a NUL-terminated stack buffer and calls `open` / `openat`.
fn emit_open_helper(enc: &mut Encoder, abi: SysAbi, flags: u64, mode: u64) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(4096); // buf at [sp .. sp+4096]

    // Trap if path_len >= 4096
    enc.emit_mov_imm64(X9, 4096);
    enc.emit_cmp_rr(X1, X9);
    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);

    // Copy x1 bytes from x0 to sp, NUL-terminate
    enc.emit_add_imm12(X9, SP, 0); // dst
    enc.emit_mov_rr(X10, X0); // src
    enc.emit_mov_rr(X11, X1); // remaining
    let cp_loop = enc.word_len();
    enc.emit_cmp_reg_imm0(X11);
    enc.emit_bcond_imm(COND_EQ, 6);
    enc.emit_u32(0x3940_0000 | (X10 << 5) | X12); // ldrb w12, [x10]
    enc.emit_u32(0x3900_0000 | (X9 << 5) | X12); // strb w12, [x9]
    enc.emit_add_imm12(X10, X10, 1);
    enc.emit_add_imm12(X9, X9, 1);
    enc.emit_sub_imm12(X11, X11, 1);
    let back = (cp_loop as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(back);
    enc.emit_u32(0x3900_0000 | (X9 << 5) | XZR); // strb wzr, [x9]

    if abi.is_macos {
        // open(path, flags, mode)
        enc.emit_add_imm12(X0, SP, 0);
        enc.emit_mov_imm64(X1, flags as i64);
        enc.emit_mov_imm64(X2, mode as i64);
    } else {
        // openat(AT_FDCWD = -100, path, flags, mode)
        enc.emit_mov_imm64(X0, -100);
        enc.emit_add_imm12(X1, SP, 0);
        enc.emit_mov_imm64(X2, flags as i64);
        enc.emit_mov_imm64(X3, mode as i64);
    }
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_open as i64);
    enc.emit_svc(abi.svc_imm);

    // x0 >= 0 => (1, x0); x0 < 0 => (0, -x0)
    enc.emit_cmp_reg_imm0(X0);
    enc.emit_bcond_imm(COND_GE, 4); // skip err block (3 insns)
    enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
    enc.emit_mov_imm64(X0, 0);
    enc.emit_b_imm(3); // skip ok block (2 insns)
    enc.emit_mov_rr(X1, X0);
    enc.emit_mov_imm64(X0, 1);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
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

    fn byte_len(&self) -> usize {
        self.code.len()
    }

    fn word_len(&self) -> usize {
        self.code.len() / 4
    }

    fn emit_u32(&mut self, insn: u32) {
        self.code.extend_from_slice(&insn.to_le_bytes());
    }

    fn emit_svc(&mut self, imm16: u32) {
        self.emit_u32(0xD400_0001 | ((imm16 & 0xFFFF) << 5));
    }

    fn emit_brk0(&mut self) {
        self.emit_u32(0xD420_0000);
    }

    fn emit_mov_rr(&mut self, dst: u32, src: u32) {
        self.emit_u32(0xAA00_03E0 | (src << 16) | dst);
    }

    fn emit_mov_imm64(&mut self, dst: u32, val: i64) {
        let u = val as u64;
        self.emit_u32(0xD280_0000 | ((u & 0xFFFF) as u32) << 5 | dst); // movz
        for hw in 1..4u32 {
            let chunk = ((u >> (hw * 16)) & 0xFFFF) as u32;
            if chunk != 0 {
                self.emit_u32(0xF280_0000 | (hw << 21) | (chunk << 5) | dst); // movk
            }
        }
    }

    fn emit_add(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x8B00_0000 | (b << 16) | (a << 5) | dst);
    }

    fn emit_adds(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xAB00_0000 | (b << 16) | (a << 5) | dst);
    }

    fn emit_sub(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xCB00_0000 | (b << 16) | (a << 5) | dst);
    }

    fn emit_subs(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xEB00_0000 | (b << 16) | (a << 5) | dst);
    }

    fn emit_add_imm12(&mut self, dst: u32, src: u32, imm12: u32) {
        self.emit_u32(0x9100_0000 | ((imm12 & 0xFFF) << 10) | (src << 5) | dst);
    }

    fn emit_sub_imm12(&mut self, dst: u32, src: u32, imm12: u32) {
        self.emit_u32(0xD100_0000 | ((imm12 & 0xFFF) << 10) | (src << 5) | dst);
    }

    fn emit_sub_sp(&mut self, bytes: i64) {
        if bytes <= 4095 {
            self.emit_sub_imm12(SP, SP, bytes as u32);
        } else {
            self.emit_mov_imm64(X13, bytes);
            self.emit_u32(0xCB20_63E0 | (X13 << 16) | SP); // sub sp, sp, x13
        }
    }

    fn emit_add_sp(&mut self, bytes: i64) {
        if bytes <= 4095 {
            self.emit_add_imm12(SP, SP, bytes as u32);
        } else {
            self.emit_mov_imm64(X13, bytes);
            self.emit_u32(0x8B20_63E0 | (X13 << 16) | SP); // add sp, sp, x13
        }
    }

    fn emit_mul(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x9B00_7C00 | (b << 16) | (a << 5) | dst);
    }

    fn emit_sdiv(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x9AC0_0C00 | (b << 16) | (a << 5) | dst);
    }

    fn emit_msub(&mut self, dst: u32, n: u32, m: u32, a: u32) {
        self.emit_u32(0x9B00_8000 | (m << 16) | (a << 10) | (n << 5) | dst);
    }

    fn emit_and(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x8A00_0000 | (b << 16) | (a << 5) | dst);
    }

    fn emit_orr(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xAA00_0000 | (b << 16) | (a << 5) | dst);
    }

    fn emit_eor(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xCA00_0000 | (b << 16) | (a << 5) | dst);
    }

    fn emit_cmp_rr(&mut self, a: u32, b: u32) {
        self.emit_u32(0xEB00_001F | (b << 16) | (a << 5));
    }

    fn emit_cmp_reg_imm0(&mut self, a: u32) {
        self.emit_u32(0xF100_001F | (a << 5));
    }

    fn emit_cset(&mut self, dst: u32, cond: u32) {
        let inv = cond ^ 1;
        self.emit_u32(0x9A9F_07E0 | (inv << 12) | dst);
    }

    fn emit_ldr_uimm(&mut self, rt: u32, rn: u32, word_off: u32) {
        self.emit_u32(0xF940_0000 | ((word_off & 0xFFF) << 10) | (rn << 5) | rt);
    }

    fn emit_str_uimm(&mut self, rt: u32, rn: u32, word_off: u32) {
        self.emit_u32(0xF900_0000 | ((word_off & 0xFFF) << 10) | (rn << 5) | rt);
    }

    fn emit_ldr_reg_off(&mut self, rt: u32, rn: u32, rm: u32) {
        self.emit_u32(0xF860_6800 | (rm << 16) | (rn << 5) | rt);
    }

    fn emit_str_reg_off(&mut self, rt: u32, rn: u32, rm: u32) {
        self.emit_u32(0xF820_6800 | (rm << 16) | (rn << 5) | rt);
    }

    fn emit_addr_fp(&mut self, dst: u32, disp: i32) {
        if (0..=4095).contains(&disp) {
            self.emit_add_imm12(dst, X29, disp as u32);
        } else if disp < 0 && -disp <= 4095 {
            self.emit_sub_imm12(dst, X29, (-disp) as u32);
        } else {
            self.emit_mov_imm64(dst, disp as i64);
            self.emit_add(dst, X29, dst);
        }
    }

    fn emit_load_fp(&mut self, dst: u32, disp: i32) {
        if (-256..=255).contains(&disp) {
            let imm9 = (disp as u32) & 0x1FF;
            self.emit_u32(0xF840_0000 | (imm9 << 12) | (X29 << 5) | dst); // ldur
        } else {
            self.emit_mov_imm64(X13, disp as i64);
            self.emit_ldr_reg_off(dst, X29, X13);
        }
    }

    fn emit_store_fp(&mut self, src: u32, disp: i32) {
        if (-256..=255).contains(&disp) {
            let imm9 = (disp as u32) & 0x1FF;
            self.emit_u32(0xF800_0000 | (imm9 << 12) | (X29 << 5) | src); // stur
        } else {
            self.emit_mov_imm64(X13, disp as i64);
            self.emit_str_reg_off(src, X29, X13);
        }
    }

    fn emit_b_imm(&mut self, rel_words: i32) {
        self.emit_u32(0x1400_0000 | ((rel_words as u32) & 0x03FF_FFFF));
    }

    fn emit_bcond_imm(&mut self, cond: u32, rel_words: i32) {
        self.emit_u32(0x5400_0000 | (((rel_words as u32) & 0x7_FFFF) << 5) | cond);
    }

    fn emit_b_fixup(&mut self, target: FixupTarget) {
        let word_offset = self.word_len();
        self.emit_u32(0);
        self.fixups.push(Fixup {
            word_offset,
            kind: FixupKind::B,
            target,
        });
    }

    fn emit_bl_fixup(&mut self, target: FixupTarget) {
        let word_offset = self.word_len();
        self.emit_u32(0);
        self.fixups.push(Fixup {
            word_offset,
            kind: FixupKind::Bl,
            target,
        });
    }

    fn emit_bcond_fixup(&mut self, cond: u32, target: FixupTarget) {
        let word_offset = self.word_len();
        self.emit_u32(0);
        self.fixups.push(Fixup {
            word_offset,
            kind: FixupKind::BCond(cond),
            target,
        });
    }

    fn emit_adr_fixup(&mut self, rd: u32, target: FixupTarget) {
        let word_offset = self.word_len();
        self.emit_u32(0);
        self.fixups.push(Fixup {
            word_offset,
            kind: FixupKind::Adr(rd),
            target,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_matches_arm64_instructions() {
        let mut enc = Encoder::new();
        enc.emit_mov_imm64(X0, 42);
        enc.emit_svc(0);
        enc.emit_svc(0x80);
        enc.emit_u32(0xD65F_03C0); // ret
        assert_eq!(
            enc.code,
            vec![
                0x40, 0x05, 0x80, 0xD2, // movz x0, #42
                0x01, 0x00, 0x00, 0xD4, // svc #0
                0x01, 0x10, 0x00, 0xD4, // svc #0x80
                0xC0, 0x03, 0x5F, 0xD6, // ret
            ]
        );
    }
}
