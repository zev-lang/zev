use std::collections::HashMap;

use crate::ir::*;

use super::encoder::Encoder;
use super::regalloc::allocate_slot_regs;
use super::*;

pub(super) fn compile_func(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    abi: SysAbi,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
) {
    // Promote hot non-address-taken 1-word slots into callee-saved regs (X20..=X26).
    let (slot_regs, used_callee_regs) = allocate_slot_regs(func);

    // Reserve frame space for saved callee-saved regs right below x29 (FP),
    // followed by non-promoted stack slots and spilled vregs.
    let mut slot_disps: Vec<i32> = Vec::with_capacity(func.slot_words.len());
    let mut total_words: usize = used_callee_regs.len();
    for (i, &words) in func.slot_words.iter().enumerate() {
        let sid = SlotId(i as u32);
        if slot_regs.contains_key(&sid) {
            slot_disps.push(0);
        } else {
            total_words += words as usize;
            slot_disps.push(-(total_words as i32 * 8));
        }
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
    // Save used callee-saved registers at [x29 - 8*(k+1)].
    for (k, &reg) in used_callee_regs.iter().enumerate() {
        enc.emit_store_fp(reg, -((k as i32 + 1) * 8));
    }

    // Store incoming parameters (x0..x7 + stack args at [x29 + 16 + (i-8)*8])
    for (i, &(_, slot)) in func.params.iter().enumerate() {
        if i < ARG_REGS.len() {
            if let Some(&reg) = slot_regs.get(&slot) {
                enc.emit_mov_rr(reg, ARG_REGS[i]);
            } else {
                enc.emit_store_fp(ARG_REGS[i], slot_disp(slot));
            }
        } else {
            let caller_disp = 16 + ((i - ARG_REGS.len()) as i32 * 8);
            if let Some(&reg) = slot_regs.get(&slot) {
                enc.emit_load_fp(reg, caller_disp);
            } else {
                enc.emit_load_fp(X9, caller_disp);
                enc.emit_store_fp(X9, slot_disp(slot));
            }
        }
    }

    let emit_epilogue_ret = |enc: &mut Encoder| {
        for (k, &reg) in used_callee_regs.iter().enumerate() {
            enc.emit_load_fp(reg, -((k as i32 + 1) * 8));
        }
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
                    if let Some(&reg) = slot_regs.get(slot) {
                        enc.emit_store_fp(reg, vreg_disp(*dst));
                    } else {
                        enc.emit_load_fp(X9, slot_disp(*slot));
                        enc.emit_store_fp(X9, vreg_disp(*dst));
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    if let Some(&reg) = slot_regs.get(slot) {
                        enc.emit_load_fp(reg, vreg_disp(*src));
                    } else {
                        enc.emit_load_fp(X9, vreg_disp(*src));
                        enc.emit_store_fp(X9, slot_disp(*slot));
                    }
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
                    // Init chunk header: [x0 + 0] = prev (0), [x0 + 8] = REGION_BYTES
                    enc.emit_str_uimm(XZR, X0, 0);
                    enc.emit_mov_imm64(X9, REGION_BYTES);
                    enc.emit_str_uimm(X9, X0, 1);
                    enc.emit_store_fp(X0, base_disp);
                    enc.emit_add_imm12(X9, X0, 16);
                    enc.emit_store_fp(X9, base_disp + 8);
                }
                Inst::RegionAlloc {
                    dst,
                    state_slot,
                    size,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_fp(X9, base_disp + 8); // cursor
                    enc.emit_mov_imm64(X10, *size as i64);
                    enc.emit_add(X12, X9, X10); // next cursor
                    enc.emit_load_fp(X11, base_disp); // base
                    enc.emit_ldr_uimm(X13, X11, 1); // chunk_size
                    enc.emit_add(X11, X11, X13); // end
                    enc.emit_cmp_rr(X12, X11);
                    enc.emit_bcond_imm(COND_HI, 3); // slow path if > end
                    enc.emit_store_fp(X12, base_disp + 8);
                    enc.emit_b_imm(5); // skip slow path (4 insns)
                    enc.emit_addr_fp(X0, base_disp);
                    enc.emit_mov_imm64(X1, *size as i64);
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                    enc.emit_mov_rr(X9, X0);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::RegionExit { state_slot } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_fp(X0, base_disp);
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_region_free".to_string()));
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
                    enc.emit_cmp_reg_imm0(X10);
                    enc.emit_bcond_fixup(COND_LT, FixupTarget::Trap);
                    // bytes = cap * 8 + 32
                    enc.emit_u32(0xD37D_F000 | (X10 << 5) | X11); // lsl x11, x10, #3
                    enc.emit_add_imm12(X11, X11, 32);
                    enc.emit_load_fp(X9, base_disp + 8); // cursor
                    enc.emit_load_fp(X13, base_disp); // base
                    enc.emit_ldr_uimm(X12, X13, 1); // chunk_size
                    enc.emit_add(X13, X13, X12); // end
                    enc.emit_add(X12, X9, X11); // next cursor
                    enc.emit_cmp_rr(X12, X13);
                    enc.emit_bcond_imm(COND_HI, 3); // slow path
                    enc.emit_store_fp(X12, base_disp + 8);
                    enc.emit_b_imm(6); // skip slow path (5 insns)
                    enc.emit_addr_fp(X0, base_disp);
                    enc.emit_mov_rr(X1, X11);
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                    enc.emit_mov_rr(X9, X0);
                    enc.emit_load_fp(X10, vreg_disp(*cap));
                    // header: [x9+0]=x9+32, [x9+8]=0, [x9+16]=cap, [x9+24]=&state_slot
                    enc.emit_add_imm12(X12, X9, 32);
                    enc.emit_str_uimm(X12, X9, 0);
                    enc.emit_str_uimm(XZR, X9, 1);
                    enc.emit_str_uimm(X10, X9, 2);
                    enc.emit_addr_fp(X12, base_disp);
                    enc.emit_str_uimm(X12, X9, 3);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::VecPush { vec_ptr, val } => {
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_ldr_uimm(X10, X9, 1); // len
                    enc.emit_ldr_uimm(X11, X9, 2); // cap
                    enc.emit_cmp_rr(X10, X11);
                    enc.emit_bcond_imm(COND_CS, 2); // slow path if len >= cap
                    enc.emit_b_imm(5); // skip slow path (4 insns)
                    enc.emit_mov_rr(X0, X9);
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_vec_grow".to_string()));
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_ldr_uimm(X10, X9, 1); // reload len
                    enc.emit_ldr_uimm(X11, X9, 0); // data_ptr
                    enc.emit_load_fp(X12, vreg_disp(*val));
                    enc.emit_u32(0xF820_7800 | (X10 << 16) | (X11 << 5) | X12); // str x12, [x11, x10, lsl #3]
                    enc.emit_add_imm12(X10, X10, 1);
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
                Inst::VecCap { dst, vec_ptr } => {
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_ldr_uimm(X9, X9, 2);
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::VecClear { vec_ptr } => {
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_str_uimm(XZR, X9, 1);
                }
                Inst::VecPop { dst, vec_ptr } => {
                    enc.emit_load_fp(X9, vreg_disp(*vec_ptr));
                    enc.emit_ldr_uimm(X10, X9, 1); // len
                    enc.emit_cmp_reg_imm0(X10);
                    enc.emit_bcond_fixup(COND_EQ, FixupTarget::Trap);
                    enc.emit_sub_imm12(X10, X10, 1);
                    enc.emit_str_uimm(X10, X9, 1);
                    enc.emit_ldr_uimm(X11, X9, 0); // data_ptr
                    enc.emit_u32(0xF860_7800 | (X10 << 16) | (X11 << 5) | X9); // ldr x9, [x11, x10, lsl #3]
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
                Inst::FuncAddr { dst, name } => {
                    enc.emit_adr_fixup(X9, FixupTarget::Func(name.clone()));
                    enc.emit_store_fp(X9, vreg_disp(*dst));
                }
                Inst::CallIndirect {
                    dst,
                    callee_ptr,
                    args,
                } => {
                    emit_call_args(enc, args, &vreg_disp);
                    enc.emit_load_fp(X9, vreg_disp(*callee_ptr));
                    enc.emit_u32(0xD63F_0120); // blr x9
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
                Inst::Call3 {
                    dst_tag,
                    dst_ptr,
                    dst_len,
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
                    enc.emit_store_fp(X1, vreg_disp(*dst_ptr));
                    enc.emit_store_fp(X2, vreg_disp(*dst_len));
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
                Inst::SysTcpListen {
                    dst_tag,
                    dst_val,
                    port,
                } => {
                    enc.emit_load_fp(X0, vreg_disp(*port));
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_tcp_listen".to_string()));
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysTcpConnect {
                    dst_tag,
                    dst_val,
                    port,
                } => {
                    enc.emit_load_fp(X0, vreg_disp(*port));
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_tcp_connect".to_string()));
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysTcpAccept {
                    dst_tag,
                    dst_val,
                    listen_fd,
                } => {
                    enc.emit_load_fp(X0, vreg_disp(*listen_fd));
                    enc.emit_mov_imm64(X1, 0);
                    enc.emit_mov_imm64(X2, 0);
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_accept as i64);
                    enc.emit_svc(abi.svc_imm);
                    if abi.is_macos {
                        enc.emit_bcond_imm(COND_CS, 4); // carry set => errno in x0
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 1);
                        enc.emit_b_imm(3);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 0);
                    } else {
                        enc.emit_cmp_reg_imm0(X0);
                        enc.emit_bcond_imm(COND_GE, 4);
                        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
                        enc.emit_mov_imm64(X0, 0);
                        enc.emit_b_imm(3);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 1);
                    }
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysSetNonblock {
                    dst_tag,
                    dst_val,
                    fd,
                } => {
                    // fcntl(fd, F_GETFL=3, 0) -> flags; fcntl(fd, F_SETFL=4, flags | o_nonblock)
                    enc.emit_load_fp(X0, vreg_disp(*fd));
                    enc.emit_sub_sp(16);
                    enc.emit_str_uimm(X0, SP, 0); // save fd
                    enc.emit_mov_imm64(X1, 3); // F_GETFL
                    enc.emit_mov_imm64(X2, 0);
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_fcntl as i64);
                    enc.emit_svc(abi.svc_imm);
                    if abi.is_macos {
                        enc.emit_bcond_imm(COND_CS, 0);
                    } else {
                        enc.emit_cmp_reg_imm0(X0);
                        enc.emit_bcond_imm(COND_LT, 0);
                    }
                    let err1_pos = enc.word_len() - 1;
                    enc.emit_mov_imm64(X9, abi.o_nonblock as i64);
                    enc.emit_orr(X2, X0, X9); // flags | O_NONBLOCK
                    enc.emit_ldr_uimm(X0, SP, 0); // restore fd
                    enc.emit_mov_imm64(X1, 4); // F_SETFL
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_fcntl as i64);
                    enc.emit_svc(abi.svc_imm);
                    if abi.is_macos {
                        enc.emit_bcond_imm(COND_CS, 0);
                    } else {
                        enc.emit_cmp_reg_imm0(X0);
                        enc.emit_bcond_imm(COND_LT, 0);
                    }
                    let err2_pos = enc.word_len() - 1;
                    // Ok(0)
                    enc.emit_mov_imm64(X0, 1);
                    enc.emit_mov_imm64(X1, 0);
                    let ok_done = enc.word_len();
                    enc.emit_b_imm(0);
                    // Err(errno)
                    let err_lbl = enc.word_len();
                    if abi.is_macos {
                        enc.emit_mov_rr(X1, X0);
                    } else {
                        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
                    }
                    enc.emit_mov_imm64(X0, 0);
                    let done_lbl = enc.word_len();
                    enc.emit_add_sp(16);
                    let err_cond = if abi.is_macos { COND_CS } else { COND_LT };
                    let patch_cond = |enc: &mut Encoder, pos: usize, target: usize| {
                        let rel = (target as i32) - (pos as i32);
                        let insn = 0x5400_0000u32 | (((rel as u32) & 0x7FFFF) << 5) | err_cond;
                        enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                    };
                    patch_cond(enc, err1_pos, err_lbl);
                    patch_cond(enc, err2_pos, err_lbl);
                    let rel_ok = (done_lbl as i32) - (ok_done as i32);
                    let ok_insn = 0x1400_0000u32 | ((rel_ok as u32) & 0x03FF_FFFF);
                    enc.code[ok_done * 4..ok_done * 4 + 4].copy_from_slice(&ok_insn.to_le_bytes());
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysPollRead {
                    dst_tag,
                    dst_val,
                    fd,
                    timeout_ms,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*fd));
                    enc.emit_load_fp(X10, vreg_disp(*timeout_ms));
                    // [sp+0]: struct pollfd { i32 fd; i16 events=1; i16 revents=0; }
                    // [sp+16]: struct timespec { i64 tv_sec; i64 tv_nsec; } (Linux ppoll)
                    enc.emit_sub_sp(32);
                    enc.emit_u32(0xB900_03E0 | X9); // str w9, [sp, #0]
                    enc.emit_mov_imm64(X11, 1); // POLLIN = 1, revents = 0
                    enc.emit_u32(0xB900_07E0 | X11); // str w11, [sp, #4]
                    if abi.is_macos {
                        enc.emit_add_imm12(X0, SP, 0);
                        enc.emit_mov_imm64(X1, 1); // nfds = 1
                        enc.emit_mov_rr(X2, X10); // timeout_ms
                    } else {
                        // tv_sec = timeout_ms / 1000, tv_nsec = (timeout_ms % 1000) * 1_000_000
                        enc.emit_mov_imm64(X11, 1000);
                        enc.emit_sdiv(X12, X10, X11); // tv_sec
                        enc.emit_msub(X13, X12, X11, X10); // rem ms
                        enc.emit_mov_imm64(X11, 1_000_000);
                        enc.emit_mul(X13, X13, X11); // tv_nsec
                        enc.emit_str_uimm(X12, SP, 2); // [sp+16] = tv_sec
                        enc.emit_str_uimm(X13, SP, 3); // [sp+24] = tv_nsec
                        enc.emit_add_imm12(X0, SP, 0); // fds
                        enc.emit_mov_imm64(X1, 1); // nfds = 1
                        enc.emit_add_imm12(X2, SP, 16); // tmo_p
                        enc.emit_mov_imm64(X3, 0); // sigmask = NULL
                        enc.emit_mov_imm64(X4, 8); // sigsetsize = 8
                    }
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_poll as i64);
                    enc.emit_svc(abi.svc_imm);
                    enc.emit_add_sp(32);
                    if abi.is_macos {
                        enc.emit_bcond_imm(COND_CS, 4);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 1);
                        enc.emit_b_imm(3);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 0);
                    } else {
                        enc.emit_cmp_reg_imm0(X0);
                        enc.emit_bcond_imm(COND_GE, 4);
                        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
                        enc.emit_mov_imm64(X0, 0);
                        enc.emit_b_imm(3);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 1);
                    }
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysEpollCreate { dst_tag, dst_val } => {
                    if abi.is_macos {
                        enc.emit_mov_imm64(abi.sys_reg, 362); // SYS_kqueue
                    } else {
                        enc.emit_mov_imm64(X0, 0); // flags = 0
                        enc.emit_mov_imm64(abi.sys_reg, 20); // SYS_epoll_create1
                    }
                    enc.emit_svc(abi.svc_imm);
                    if abi.is_macos {
                        enc.emit_bcond_imm(COND_CS, 4);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 1);
                        enc.emit_b_imm(3);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 0);
                    } else {
                        enc.emit_cmp_reg_imm0(X0);
                        enc.emit_bcond_imm(COND_GE, 4);
                        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
                        enc.emit_mov_imm64(X0, 0);
                        enc.emit_b_imm(3);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 1);
                    }
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysEpollCtl {
                    dst_tag,
                    dst_val,
                    epfd,
                    op,
                    fd,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*epfd));
                    enc.emit_load_fp(X10, vreg_disp(*op));
                    enc.emit_load_fp(X11, vreg_disp(*fd));
                    if abi.is_macos {
                        // 32-byte macOS struct kevent at [sp+0]
                        enc.emit_sub_sp(32);
                        enc.emit_str_uimm(X11, SP, 0); // ident = fd
                        enc.emit_str_uimm(XZR, SP, 1);
                        enc.emit_str_uimm(XZR, SP, 2);
                        enc.emit_str_uimm(XZR, SP, 3);
                        // filter = EVFILT_READ (-1 = 0xFFFF), flags = (op==2 ? 2 : 5)
                        enc.emit_mov_imm64(X12, 0xFFFF);
                        enc.emit_mov_imm64(X13, 5); // EV_ADD | EV_ENABLE
                        enc.emit_mov_imm64(X0, 2);
                        enc.emit_cmp_rr(X10, X0);
                        enc.emit_bcond_imm(COND_NE, 2);
                        enc.emit_mov_imm64(X13, 2); // EV_DELETE
                        enc.emit_u32(0xD370_BC00 | (X13 << 5) | X0); // lsl x0, x13, #16 (UBFM X0, X13, #48, #47)
                        enc.emit_orr(X12, X12, X0);
                        enc.emit_u32(0xB900_0BE0 | X12); // str w12, [sp, #8]
                        // kevent(kq=x9, changelist=sp, nchanges=1, eventlist=0, nevents=0, timeout=0)
                        enc.emit_mov_rr(X0, X9);
                        enc.emit_add_imm12(X1, SP, 0);
                        enc.emit_mov_imm64(X2, 1);
                        enc.emit_mov_imm64(X3, 0);
                        enc.emit_mov_imm64(X4, 0);
                        enc.emit_mov_imm64(X5, 0);
                        enc.emit_mov_imm64(abi.sys_reg, 363); // SYS_kevent
                        enc.emit_svc(abi.svc_imm);
                        enc.emit_add_sp(32);
                        enc.emit_bcond_imm(COND_CS, 4);
                        enc.emit_mov_imm64(X1, 0);
                        enc.emit_mov_imm64(X0, 1);
                        enc.emit_b_imm(3);
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 0);
                    } else {
                        // Linux ARM64 struct epoll_event is 16-byte aligned: events@0, data@8
                        enc.emit_sub_sp(16);
                        enc.emit_mov_imm64(X12, 1); // EPOLLIN = 1
                        enc.emit_u32(0xB900_03E0 | X12); // str w12, [sp, #0]
                        enc.emit_str_uimm(X11, SP, 1); // str x11, [sp, #8] (data.u64 = fd)
                        enc.emit_mov_rr(X0, X9); // epfd
                        enc.emit_mov_rr(X1, X10); // op
                        enc.emit_mov_rr(X2, X11); // fd
                        enc.emit_add_imm12(X3, SP, 0); // &event
                        enc.emit_mov_imm64(abi.sys_reg, 21); // SYS_epoll_ctl
                        enc.emit_svc(abi.svc_imm);
                        enc.emit_add_sp(16);
                        enc.emit_cmp_reg_imm0(X0);
                        enc.emit_bcond_imm(COND_GE, 4);
                        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
                        enc.emit_mov_imm64(X0, 0);
                        enc.emit_b_imm(3);
                        enc.emit_mov_imm64(X1, 0);
                        enc.emit_mov_imm64(X0, 1);
                    }
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysEpollWaitOne {
                    dst_tag,
                    dst_val,
                    epfd,
                    timeout_ms,
                } => {
                    enc.emit_load_fp(X9, vreg_disp(*epfd));
                    enc.emit_load_fp(X10, vreg_disp(*timeout_ms));
                    if abi.is_macos {
                        // [sp+0..32]=kevent, [sp+32..48]=timespec
                        enc.emit_sub_sp(48);
                        enc.emit_mov_imm64(X11, 1000);
                        enc.emit_sdiv(X12, X10, X11); // tv_sec
                        enc.emit_msub(X13, X12, X11, X10); // rem ms
                        enc.emit_mov_imm64(X11, 1_000_000);
                        enc.emit_mul(X13, X13, X11); // tv_nsec
                        enc.emit_str_uimm(X12, SP, 4); // [sp+32] = tv_sec
                        enc.emit_str_uimm(X13, SP, 5); // [sp+40] = tv_nsec
                        enc.emit_mov_rr(X0, X9);
                        enc.emit_mov_imm64(X1, 0);
                        enc.emit_mov_imm64(X2, 0);
                        enc.emit_add_imm12(X3, SP, 0); // eventlist
                        enc.emit_mov_imm64(X4, 1); // nevents = 1
                        enc.emit_add_imm12(X5, SP, 32); // timeout
                        enc.emit_mov_imm64(abi.sys_reg, 363); // SYS_kevent
                        enc.emit_svc(abi.svc_imm);
                        let b_err = enc.word_len();
                        enc.emit_bcond_imm(COND_CS, 0);
                        enc.emit_cmp_reg_imm0(X0);
                        let b_ready = enc.word_len();
                        enc.emit_bcond_imm(COND_NE, 0);
                        // timeout -> Ok(-1)
                        enc.emit_mov_imm64(X1, -1);
                        enc.emit_mov_imm64(X0, 1);
                        let b_done1 = enc.word_len();
                        enc.emit_b_imm(0);
                        // ready -> Ok(kevent.ident)
                        let ready_lbl = enc.word_len();
                        enc.emit_ldr_uimm(X1, SP, 0);
                        enc.emit_mov_imm64(X0, 1);
                        let b_done2 = enc.word_len();
                        enc.emit_b_imm(0);
                        let err_lbl = enc.word_len();
                        enc.emit_mov_rr(X1, X0);
                        enc.emit_mov_imm64(X0, 0);
                        let done_lbl = enc.word_len();
                        enc.emit_add_sp(48);
                        let pc = |enc: &mut Encoder, pos: usize, cond: u32, tgt: usize| {
                            let rel = (tgt as i32) - (pos as i32);
                            let insn = 0x5400_0000u32 | (((rel as u32) & 0x7FFFF) << 5) | cond;
                            enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                        };
                        let pb = |enc: &mut Encoder, pos: usize, tgt: usize| {
                            let rel = (tgt as i32) - (pos as i32);
                            let insn = 0x1400_0000u32 | ((rel as u32) & 0x03FF_FFFF);
                            enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                        };
                        pc(enc, b_err, COND_CS, err_lbl);
                        pc(enc, b_ready, COND_NE, ready_lbl);
                        pb(enc, b_done1, done_lbl);
                        pb(enc, b_done2, done_lbl);
                    } else {
                        // Linux ARM64 epoll_pwait(epfd, &ev, 1, timeout_ms, NULL, 8)
                        enc.emit_sub_sp(16);
                        enc.emit_mov_rr(X0, X9);
                        enc.emit_add_imm12(X1, SP, 0);
                        enc.emit_mov_imm64(X2, 1);
                        enc.emit_mov_rr(X3, X10);
                        enc.emit_mov_imm64(X4, 0);
                        enc.emit_mov_imm64(X5, 8);
                        enc.emit_mov_imm64(abi.sys_reg, 22); // SYS_epoll_pwait
                        enc.emit_svc(abi.svc_imm);
                        enc.emit_cmp_reg_imm0(X0);
                        let b_err = enc.word_len();
                        enc.emit_bcond_imm(COND_LT, 0);
                        let b_ready = enc.word_len();
                        enc.emit_bcond_imm(COND_NE, 0);
                        // timeout -> Ok(-1)
                        enc.emit_mov_imm64(X1, -1);
                        enc.emit_mov_imm64(X0, 1);
                        let b_done1 = enc.word_len();
                        enc.emit_b_imm(0);
                        // ready -> Ok(ev.data at [sp+8])
                        let ready_lbl = enc.word_len();
                        enc.emit_ldr_uimm(X1, SP, 1);
                        enc.emit_mov_imm64(X0, 1);
                        let b_done2 = enc.word_len();
                        enc.emit_b_imm(0);
                        let err_lbl = enc.word_len();
                        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
                        enc.emit_mov_imm64(X0, 0);
                        let done_lbl = enc.word_len();
                        enc.emit_add_sp(16);
                        let pc = |enc: &mut Encoder, pos: usize, cond: u32, tgt: usize| {
                            let rel = (tgt as i32) - (pos as i32);
                            let insn = 0x5400_0000u32 | (((rel as u32) & 0x7FFFF) << 5) | cond;
                            enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                        };
                        let pb = |enc: &mut Encoder, pos: usize, tgt: usize| {
                            let rel = (tgt as i32) - (pos as i32);
                            let insn = 0x1400_0000u32 | ((rel as u32) & 0x03FF_FFFF);
                            enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                        };
                        pc(enc, b_err, COND_LT, err_lbl);
                        pc(enc, b_ready, COND_NE, ready_lbl);
                        pb(enc, b_done1, done_lbl);
                        pb(enc, b_done2, done_lbl);
                    }
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysUnlink {
                    dst_tag, dst_val, ..
                }
                | Inst::SysMkdir {
                    dst_tag, dst_val, ..
                }
                | Inst::SysStat {
                    dst_tag, dst_val, ..
                }
                | Inst::SysReaddir {
                    dst_tag, dst_val, ..
                }
                | Inst::SysSpawn {
                    dst_tag, dst_val, ..
                } => {
                    // Unlink/mkdir/stat/readdir path helpers remain x86-64 POSIX for now.
                    enc.emit_mov_imm64(X0, 0);
                    enc.emit_mov_imm64(X1, 38);
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X1, vreg_disp(*dst_val));
                }
                Inst::SysEnvGet {
                    dst_tag,
                    dst_ptr,
                    dst_len,
                    ..
                } => {
                    // Env lookup stub returns None on AArch64 for now.
                    enc.emit_mov_imm64(X0, 0);
                    enc.emit_store_fp(X0, vreg_disp(*dst_tag));
                    enc.emit_store_fp(X0, vreg_disp(*dst_ptr));
                    enc.emit_store_fp(X0, vreg_disp(*dst_len));
                }
                Inst::SysReadByte {
                    dst_tag,
                    dst_val,
                    fd,
                } => {
                    enc.emit_sub_sp(16);
                    enc.emit_load_fp(X0, vreg_disp(*fd));
                    enc.emit_add_imm12(X1, SP, 0); // mov x1, sp
                    enc.emit_mov_imm64(X2, 1);
                    enc.emit_mov_imm64(abi.sys_reg, abi.sys_read as i64);
                    enc.emit_svc(abi.svc_imm);
                    enc.emit_subs(XZR, X0, XZR);
                    let b_err = enc.code.len();
                    enc.emit_bcond_imm(COND_LT, 0);
                    let b_eof = enc.code.len();
                    enc.emit_bcond_imm(COND_EQ, 0);
                    // .byte: ldrb w1, [sp]; mov x0, #1
                    enc.emit_u32(0x3940_03E0 | X1);
                    enc.emit_mov_imm64(X0, 1);
                    let b_done1 = enc.code.len();
                    enc.emit_b_imm(0);
                    // .eof: Ok(-1)
                    let eof_lbl = enc.code.len();
                    enc.emit_mov_imm64(X1, -1);
                    enc.emit_mov_imm64(X0, 1);
                    let b_done2 = enc.code.len();
                    enc.emit_b_imm(0);
                    // .err: Err(-x0)
                    let err_lbl = enc.code.len();
                    enc.emit_sub(X1, XZR, X0);
                    enc.emit_mov_imm64(X0, 0);
                    let done_lbl = enc.code.len();
                    let pc = |enc: &mut Encoder, pos: usize, cond: u32, target: usize| {
                        let off = (((target as isize) - (pos as isize)) / 4) as i32;
                        enc.code[pos..pos + 4]
                            .copy_from_slice(&(0x5400_0000u32 | (((off & 0x7FFFF) as u32) << 5) | cond).to_le_bytes());
                    };
                    let pb = |enc: &mut Encoder, pos: usize, target: usize| {
                        let off = (((target as isize) - (pos as isize)) / 4) as i32;
                        enc.code[pos..pos + 4]
                            .copy_from_slice(&(0x1400_0000u32 | ((off & 0x03FF_FFFF) as u32)).to_le_bytes());
                    };
                    pc(enc, b_err, COND_LT, err_lbl);
                    pc(enc, b_eof, COND_EQ, eof_lbl);
                    pb(enc, b_done1, done_lbl);
                    pb(enc, b_done2, done_lbl);
                    enc.emit_add_sp(16);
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
                    enc.emit_cmp_reg_imm0(X10);
                    enc.emit_bcond_fixup(COND_LT, FixupTarget::Trap);
                    // aligned = (cap + 39) & !7 (32-byte header + 8-byte alignment)
                    enc.emit_add_imm12(X11, X10, 39);
                    enc.emit_mov_imm64(X12, -8);
                    enc.emit_and(X11, X11, X12);
                    enc.emit_load_fp(X9, base_disp + 8); // cursor
                    enc.emit_add(X12, X9, X11); // next cursor
                    enc.emit_load_fp(X11, base_disp); // base
                    enc.emit_ldr_uimm(X13, X11, 1); // chunk_size
                    enc.emit_add(X11, X11, X13); // chunk_end
                    enc.emit_cmp_rr(X12, X11);
                    let b_grow = enc.word_len();
                    enc.emit_bcond_imm(COND_HI, 0);
                    enc.emit_store_fp(X12, base_disp + 8);
                    let b_hdr = enc.word_len();
                    enc.emit_b_imm(0);
                    let grow_lbl = enc.word_len();
                    enc.emit_addr_fp(X0, base_disp);
                    enc.emit_sub_sp(16);
                    enc.emit_str_uimm(X10, SP, 0); // save cap
                    enc.emit_add_imm12(X1, X10, 39);
                    enc.emit_mov_imm64(X12, -8);
                    enc.emit_and(X1, X1, X12);
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                    enc.emit_mov_rr(X9, X0);
                    enc.emit_ldr_uimm(X10, SP, 0); // restore cap
                    enc.emit_add_sp(16);
                    let hdr_lbl = enc.word_len();
                    let rel_grow = (grow_lbl as i32) - (b_grow as i32);
                    let grow_insn = 0x5400_0000u32 | (((rel_grow as u32) & 0x7FFFF) << 5) | COND_HI;
                    enc.code[b_grow * 4..b_grow * 4 + 4].copy_from_slice(&grow_insn.to_le_bytes());
                    let rel_hdr = (hdr_lbl as i32) - (b_hdr as i32);
                    let hdr_insn = 0x1400_0000u32 | ((rel_hdr as u32) & 0x03FF_FFFF);
                    enc.code[b_hdr * 4..b_hdr * 4 + 4].copy_from_slice(&hdr_insn.to_le_bytes());
                    // 32-byte header: [x9+0]=x9+32, [x9+8]=0, [x9+16]=cap, [x9+24]=&state_slot
                    enc.emit_add_imm12(X12, X9, 32);
                    enc.emit_str_uimm(X12, X9, 0);
                    enc.emit_str_uimm(XZR, X9, 1);
                    enc.emit_str_uimm(X10, X9, 2);
                    enc.emit_addr_fp(X12, base_disp);
                    enc.emit_str_uimm(X12, X9, 3);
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
                    let b_grow = enc.word_len();
                    enc.emit_bcond_imm(COND_HI, 0);
                    let b_copy = enc.word_len();
                    enc.emit_b_imm(0);
                    let grow_lbl = enc.word_len();
                    enc.emit_sub_sp(32);
                    enc.emit_str_uimm(X9, SP, 0);
                    enc.emit_str_uimm(X10, SP, 1);
                    enc.emit_str_uimm(X11, SP, 2);
                    enc.emit_str_uimm(X12, SP, 3);
                    enc.emit_mov_rr(X0, X9);
                    enc.emit_mov_rr(X1, X12);
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_sbuf_grow".to_string()));
                    enc.emit_ldr_uimm(X9, SP, 0);
                    enc.emit_ldr_uimm(X10, SP, 1);
                    enc.emit_ldr_uimm(X11, SP, 2);
                    enc.emit_ldr_uimm(X12, SP, 3);
                    enc.emit_add_sp(32);
                    let copy_lbl = enc.word_len();
                    let rel_grow = (grow_lbl as i32) - (b_grow as i32);
                    let grow_insn = 0x5400_0000u32 | (((rel_grow as u32) & 0x7FFFF) << 5) | COND_HI;
                    enc.code[b_grow * 4..b_grow * 4 + 4].copy_from_slice(&grow_insn.to_le_bytes());
                    let rel_copy = (copy_lbl as i32) - (b_copy as i32);
                    let copy_insn = 0x1400_0000u32 | ((rel_copy as u32) & 0x03FF_FFFF);
                    enc.code[b_copy * 4..b_copy * 4 + 4].copy_from_slice(&copy_insn.to_le_bytes());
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
                    let b_grow = enc.word_len();
                    enc.emit_bcond_imm(COND_CS, 0);
                    let b_write = enc.word_len();
                    enc.emit_b_imm(0);
                    let grow_lbl = enc.word_len();
                    enc.emit_sub_sp(32);
                    enc.emit_str_uimm(X9, SP, 0);
                    enc.emit_str_uimm(X10, SP, 1);
                    enc.emit_str_uimm(X11, SP, 2);
                    enc.emit_mov_rr(X0, X9);
                    enc.emit_add_imm12(X1, X11, 1);
                    enc.emit_bl_fixup(FixupTarget::Func("__zev_sbuf_grow".to_string()));
                    enc.emit_ldr_uimm(X9, SP, 0);
                    enc.emit_ldr_uimm(X10, SP, 1);
                    enc.emit_ldr_uimm(X11, SP, 2);
                    enc.emit_add_sp(32);
                    let write_lbl = enc.word_len();
                    let rel_grow = (grow_lbl as i32) - (b_grow as i32);
                    let grow_insn = 0x5400_0000u32 | (((rel_grow as u32) & 0x7FFFF) << 5) | COND_CS;
                    enc.code[b_grow * 4..b_grow * 4 + 4].copy_from_slice(&grow_insn.to_le_bytes());
                    let rel_write = (write_lbl as i32) - (b_write as i32);
                    let write_insn = 0x1400_0000u32 | ((rel_write as u32) & 0x03FF_FFFF);
                    enc.code[b_write * 4..b_write * 4 + 4]
                        .copy_from_slice(&write_insn.to_le_bytes());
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
            Terminator::Ret3(t, p, l) => {
                enc.emit_load_fp(X0, vreg_disp(*t));
                enc.emit_load_fp(X1, vreg_disp(*p));
                enc.emit_load_fp(X2, vreg_disp(*l));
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
