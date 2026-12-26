use std::collections::{HashMap, HashSet};

use crate::Target;
use crate::diag::Diagnostic;
use crate::ir::*;
use crate::pe;

use super::encoder::{Encoder, Reg};
use super::regalloc::{allocate_slot_regs, linear_scan_vregs};
use super::{ARG_REGS, BSS_VADDR, FixupTarget, REGION_BYTES, SBUF_MAX_CAP, SysAbi};

#[derive(Clone, Copy)]
enum ValLoc {
    Imm(i64),
    Reg(Reg),
    Stack(i32),
}

/// True when `d` is used ONLY by the immediately following instruction or block
/// terminator in this same basic block — safe to keep live in `rax` without spilling.
fn is_used_only_next(
    d: VReg,
    bb: &BasicBlock,
    inst_idx: usize,
    inst_count: usize,
    vreg_uses: &HashMap<VReg, usize>,
    cross_block_vregs: &HashSet<VReg>,
) -> bool {
    if vreg_uses.get(&d).copied().unwrap_or(0) != 1 || cross_block_vregs.contains(&d) {
        return false;
    }
    if inst_idx + 1 == inst_count {
        return matches!(&bb.term, Terminator::Ret(Some(v)) if *v == d)
            || matches!(&bb.term, Terminator::CondBr { cond, .. } if *cond == d);
    }
    let next = &bb.insts[inst_idx + 1];
    match next {
        Inst::StoreSlot { src, .. } | Inst::Neg { src, .. } | Inst::Not { src, .. } => *src == d,
        Inst::Call { args, .. } => args.len() == 1 && args[0] == d,
        Inst::Add { lhs, rhs, .. }
        | Inst::Sub { lhs, rhs, .. }
        | Inst::Mul { lhs, rhs, .. }
        | Inst::Cmp { lhs, rhs, .. }
        | Inst::FAdd { lhs, rhs, .. }
        | Inst::FSub { lhs, rhs, .. }
        | Inst::FMul { lhs, rhs, .. }
        | Inst::FDiv { lhs, rhs, .. }
        | Inst::FCmp { lhs, rhs, .. } => (*lhs == d && *rhs != d) || (*rhs == d && *lhs != d),
        _ => false,
    }
}

fn fits_i32(v: i64) -> Option<i32> {
    i32::try_from(v).ok()
}

pub(super) fn compile_func(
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
            inst.for_each_def(|d| {
                vreg_def_bb.insert(d, bb.id);
            });
        }
    }
    let mut record_use = |v: VReg, bb_id: BlockId| {
        *vreg_uses.entry(v).or_insert(0) += 1;
        if let Some(&def_bb) = vreg_def_bb.get(&v)
            && def_bb != bb_id
        {
            cross_block_vregs.insert(v);
        }
    };
    for bb in &func.blocks {
        for inst in &bb.insts {
            inst.for_each_use(|v| record_use(v, bb.id));
        }
        bb.term.for_each_use(|v| record_use(v, bb.id));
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
                is_used_only_next(d, bb, inst_idx, inst_count, &vreg_uses, &cross_block_vregs)
            };
            match inst {
                Inst::ConstInt { dst, .. } | Inst::ConstBool { dst, .. } => {
                    cached_only.insert(*dst);
                }
                Inst::LoadSlot { dst, slot }
                    if slot_regs.contains_key(slot) && {
                        // Safe to keep in `val_cache` unless a `StoreSlot` to the same slot
                        // occurs strictly before `dst`'s last use in this block.
                        let mut last_use = inst_idx;
                        for (j, later) in bb.insts.iter().enumerate().skip(inst_idx + 1) {
                            let mut used = false;
                            later.for_each_use(|u| {
                                if u == *dst {
                                    used = true;
                                }
                            });
                            if used {
                                last_use = j;
                            }
                        }
                        let mut used_in_term = false;
                        bb.term.for_each_use(|u| {
                            if u == *dst {
                                used_in_term = true;
                            }
                        });
                        if used_in_term {
                            last_use = bb.insts.len();
                        }
                        !bb.insts[inst_idx + 1..last_use.min(bb.insts.len())]
                            .iter()
                            .any(|i| matches!(i, Inst::StoreSlot { slot: s, .. } if s == slot))
                    } =>
                {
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
                | Inst::CallIndirect { dst: Some(dst), .. }
                | Inst::Argc { dst }
                | Inst::StrEq { dst, .. }
                | Inst::StrByteAt { dst, .. }
                    if is_reg_forwarded(*dst) =>
                {
                    cached_only.insert(*dst);
                }
                Inst::ConstStrPtr { dst, .. }
                | Inst::FuncAddr { dst, .. }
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
                | Inst::VecCap { dst, .. }
                | Inst::VecPop { dst, .. }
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
                }
                | Inst::SysTcpListen {
                    dst_tag, dst_val, ..
                }
                | Inst::SysTcpAccept {
                    dst_tag, dst_val, ..
                }
                | Inst::SysTcpConnect {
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
                    | Inst::CallIndirect { .. }
                    | Inst::PrintI64 { .. }
                    | Inst::SysReadEcho { .. }
                    | Inst::SysOpenRead { .. }
                    | Inst::SysOpenWrite { .. }
                    | Inst::StrEq { .. }
                    | Inst::SysTcpListen { .. }
                    | Inst::SysTcpConnect { .. }
                    | Inst::RegionEnter { .. }
                    | Inst::RegionExit { .. }
                    | Inst::RegionAlloc { .. }
                    | Inst::SBufNew { .. }
                    | Inst::VecNew { .. }
                    | Inst::VecPush { .. }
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
            cache
                .get(&v)
                .copied()
                .unwrap_or_else(|| ValLoc::Stack(vreg_disp(v)))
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
            (Terminator::CondBr { cond, .. }, Some(Inst::Cmp { dst, op, lhs, rhs }))
                if dst == cond && vreg_uses.get(dst).copied().unwrap_or(0) == 1 =>
            {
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
            let used_only_next = |d: VReg| -> bool {
                is_used_only_next(d, bb, inst_idx, inst_count, &vreg_uses, &cross_block_vregs)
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
            let store_rax_if_needed =
                |enc: &mut Encoder, cache: &mut HashMap<VReg, ValLoc>, dst: VReg| {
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
                        if cross_block_vregs.contains(dst) || vreg_disps.contains_key(dst) {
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
                Inst::SysTcpListen {
                    dst_tag,
                    dst_val,
                    port,
                } => {
                    load_into(enc, Reg::Rdi, resolve(&val_cache, *port));
                    enc.emit_call_fixup(FixupTarget::Func("__zev_tcp_listen".to_string()));
                    enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                    enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                }
                Inst::SysTcpConnect {
                    dst_tag,
                    dst_val,
                    port,
                } => {
                    load_into(enc, Reg::Rdi, resolve(&val_cache, *port));
                    enc.emit_call_fixup(FixupTarget::Func("__zev_tcp_connect".to_string()));
                    enc.emit_store_rbp_rax(vreg_disp(*dst_tag));
                    enc.emit_store_rbp_rdx(vreg_disp(*dst_val));
                }
                Inst::SysTcpAccept {
                    dst_tag,
                    dst_val,
                    listen_fd,
                } => {
                    load_into(enc, Reg::Rdi, resolve(&val_cache, *listen_fd));
                    enc.emit_xor_esi_esi();
                    enc.emit_xor_edx_edx();
                    enc.emit_mov_eax_imm32(43); // SYS_accept
                    enc.emit_syscall();
                    enc.emit_test_rax_rax();
                    enc.emit(&[0x79, 0x0A]); // jns +10
                    enc.emit_neg_rax();
                    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    enc.emit(&[0x31, 0xC0]); // xor eax, eax (tag = 0, Err)
                    enc.emit(&[0xEB, 0x08]); // jmp +8
                    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    enc.emit_mov_eax_imm32(1); // mov eax, 1 (tag = 1, Ok)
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
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_cmp_reg_imm32(Reg::Rcx, SBUF_MAX_CAP);
                        enc.emit_ja_fixup(FixupTarget::Trap);
                        enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
                        enc.emit_add_reg_imm32(Reg::Rsi, 31);
                        enc.emit(&[0x48, 0x83, 0xE6, 0xF8]); // and rsi, -8
                        enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8);
                        enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                        enc.emit_add_rr(Reg::Rdx, Reg::Rsi);
                        enc.emit_load_reg_rbp(Reg::Rsi, base_disp);
                        enc.emit_add_reg_imm32(Reg::Rsi, REGION_BYTES);
                        enc.emit_cmp_rr(Reg::Rdx, Reg::Rsi);
                        enc.emit_ja_fixup(FixupTarget::Trap);
                        enc.emit(&[0x48, 0x89, 0x95]);
                        enc.emit_i32(base_disp + 8);
                    } else {
                        // Guard negative capacity
                        enc.emit(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                        enc.emit_jcc_fixup(CmpOp::Lt, FixupTarget::Trap);
                        enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
                        enc.emit_add_reg_imm32(Reg::Rsi, 31);
                        enc.emit(&[0x48, 0x83, 0xE6, 0xF8]); // and rsi, -8 (need_bytes)
                        enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8); // cursor
                        enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                        enc.emit_add_rr(Reg::Rdx, Reg::Rsi); // next_cursor
                        enc.emit_load_reg_rbp(Reg::R8, base_disp); // base chunk
                        enc.emit(&[0x4D, 0x03, 0x40, 0x08]); // add r8, [r8 + 8] (end = base + chunk_size)
                        enc.emit_cmp_rr(Reg::Rdx, Reg::R8);
                        enc.emit(&[0x76, 0x00]); // jbe fast_ok
                        let jbe_fast = enc.len() - 1;
                        // Slow path: grow region chunk
                        enc.emit(&[0x51]); // push rcx (save cap)
                        enc.emit(&[0x48, 0x8D, 0xBD]); // lea rdi, [rbp + base_disp]
                        enc.emit_i32(base_disp);
                        enc.emit_call_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                        enc.emit(&[0x59]); // pop rcx
                        enc.emit(&[0xEB, 0x00]); // jmp init_hdr
                        let jmp_init = enc.len() - 1;
                        let fast_ok = enc.len();
                        enc.emit(&[0x48, 0x89, 0x95]); // mov [rbp+base+8], rdx
                        enc.emit_i32(base_disp + 8);
                        let init_hdr = enc.len();
                        enc.code[jbe_fast] =
                            ((fast_ok as isize) - ((jbe_fast + 1) as isize)) as i8 as u8;
                        enc.code[jmp_init] =
                            ((init_hdr as isize) - ((jmp_init + 1) as isize)) as i8 as u8;
                    }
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
                        // Init chunk header: [rax + 0] = prev (0), [rax + 8] = size (REGION_BYTES)
                        enc.emit(&[0x48, 0xC7, 0x00, 0, 0, 0, 0]);
                        enc.emit(&[0x48, 0xC7, 0x40, 0x08]);
                        enc.emit_i32(REGION_BYTES);
                        enc.emit_store_rbp_rax(base_disp);
                        enc.emit(&[0x48, 0x83, 0xC0, 16]); // cursor = base + 16
                        enc.emit_store_rbp_rax(base_disp + 8);
                    }
                }
                Inst::RegionAlloc {
                    dst,
                    state_slot,
                    size,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8);
                        enc.emit_lea_rcx_rax(*size);
                        enc.emit_load_reg_rbp(Reg::Rdx, base_disp);
                        enc.emit_add_rdx_imm32(REGION_BYTES);
                        enc.emit_cmp_rr(Reg::Rcx, Reg::Rdx);
                        enc.emit_ja_fixup(FixupTarget::Trap);
                        enc.emit_store_rbp_rcx(base_disp + 8);
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    } else {
                        enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8);
                        enc.emit_lea_rcx_rax(*size);
                        enc.emit_load_reg_rbp(Reg::Rdx, base_disp);
                        enc.emit(&[0x48, 0x03, 0x52, 0x08]); // add rdx, [rdx + 8]
                        enc.emit_cmp_rr(Reg::Rcx, Reg::Rdx);
                        enc.emit(&[0x76, 0x00]); // jbe fast_ok
                        let jbe_fast = enc.len() - 1;
                        enc.emit(&[0x48, 0x8D, 0xBD]); // lea rdi, [rbp + base_disp]
                        enc.emit_i32(base_disp);
                        enc.emit_mov_esi_imm32(*size as u32);
                        enc.emit_call_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                        enc.emit(&[0xEB, 0x00]); // jmp done
                        let jmp_done = enc.len() - 1;
                        let fast_ok = enc.len();
                        enc.emit_store_rbp_rcx(base_disp + 8);
                        let done = enc.len();
                        enc.code[jbe_fast] =
                            ((fast_ok as isize) - ((jbe_fast + 1) as isize)) as i8 as u8;
                        enc.code[jmp_done] =
                            ((done as isize) - ((jmp_done + 1) as isize)) as i8 as u8;
                        enc.emit_store_rbp_rax(vreg_disp(*dst));
                    }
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
                        enc.emit_call_fixup(FixupTarget::Func("__zev_region_free".to_string()));
                    }
                }
                Inst::VecNew {
                    dst,
                    state_slot,
                    cap,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    load_into(enc, Reg::Rcx, resolve(&val_cache, *cap));
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_cmp_reg_imm32(Reg::Rcx, (REGION_BYTES - 24) / 8);
                        enc.emit_ja_fixup(FixupTarget::Trap);
                        enc.emit(&[0x48, 0x8D, 0x34, 0xCD, 24, 0, 0, 0]);
                        enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8);
                        enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                        enc.emit_add_rr(Reg::Rdx, Reg::Rsi);
                        enc.emit_load_reg_rbp(Reg::Rsi, base_disp);
                        enc.emit_add_reg_imm32(Reg::Rsi, REGION_BYTES);
                        enc.emit_cmp_rr(Reg::Rdx, Reg::Rsi);
                        enc.emit_ja_fixup(FixupTarget::Trap);
                        enc.emit(&[0x48, 0x89, 0x95]);
                        enc.emit_i32(base_disp + 8);
                    } else {
                        // Guard negative or absurdly huge capacity
                        enc.emit(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                        enc.emit_jcc_fixup(CmpOp::Lt, FixupTarget::Trap);
                        enc.emit(&[0x48, 0x8D, 0x34, 0xCD, 32, 0, 0, 0]); // lea rsi, [rcx*8 + 32]
                        enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8); // cursor
                        enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                        enc.emit_add_rr(Reg::Rdx, Reg::Rsi); // next_cursor
                        enc.emit_load_reg_rbp(Reg::R8, base_disp); // base chunk
                        enc.emit(&[0x4D, 0x03, 0x40, 0x08]); // add r8, [r8 + 8]
                        enc.emit_cmp_rr(Reg::Rdx, Reg::R8);
                        enc.emit(&[0x76, 0x00]); // jbe fast_ok
                        let jbe_fast = enc.len() - 1;
                        enc.emit(&[0x51]); // push rcx (save cap)
                        enc.emit(&[0x48, 0x8D, 0xBD]); // lea rdi, [rbp + base_disp]
                        enc.emit_i32(base_disp);
                        enc.emit_call_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                        enc.emit(&[0x59]); // pop rcx
                        enc.emit(&[0xEB, 0x00]); // jmp init_hdr
                        let jmp_init = enc.len() - 1;
                        let fast_ok = enc.len();
                        enc.emit(&[0x48, 0x89, 0x95]); // mov [rbp+base+8], rdx
                        enc.emit_i32(base_disp + 8);
                        let init_hdr = enc.len();
                        enc.code[jbe_fast] =
                            ((fast_ok as isize) - ((jbe_fast + 1) as isize)) as i8 as u8;
                        enc.code[jmp_init] =
                            ((init_hdr as isize) - ((jmp_init + 1) as isize)) as i8 as u8;
                    }
                    // Init header: data_ptr = rax+32, len = 0, cap = rcx, region_state_ptr = &state_slot
                    enc.emit(&[0x48, 0x8D, 0x50, 32]); // lea rdx, [rax + 32]
                    enc.emit(&[0x48, 0x89, 0x10]); // mov [rax], rdx
                    enc.emit(&[0x48, 0xC7, 0x40, 8, 0, 0, 0, 0]); // mov qword [rax + 8], 0
                    enc.emit(&[0x48, 0x89, 0x48, 16]); // mov [rax + 16], rcx
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit(&[0x48, 0xC7, 0x40, 24, 0, 0, 0, 0]);
                    } else {
                        enc.emit(&[0x48, 0x8D, 0x95]); // lea rdx, [rbp + base_disp]
                        enc.emit_i32(base_disp);
                        enc.emit(&[0x48, 0x89, 0x50, 24]); // mov [rax + 24], rdx
                    }
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::VecPush { vec_ptr, val } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *vec_ptr));
                    enc.emit_load_rax_mem_to(Reg::Rcx, 8); // len
                    enc.emit_load_rax_mem_to(Reg::Rdx, 16); // cap
                    enc.emit_cmp_rr(Reg::Rcx, Reg::Rdx);
                    if abi.target == Target::WindowsX86_64 {
                        enc.emit_jae_fixup(FixupTarget::Trap);
                    } else {
                        enc.emit(&[0x72, 0x00]); // jb fast_ok
                        let jb_fast = enc.len() - 1;
                        enc.emit(&[0x50]); // push rax (vec_ptr)
                        enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
                        enc.emit_call_fixup(FixupTarget::Func("__zev_vec_grow".to_string()));
                        enc.emit(&[0x58]); // pop rax (vec_ptr)
                        enc.emit_load_rax_mem_to(Reg::Rcx, 8); // reload len
                        let fast_ok = enc.len();
                        enc.code[jb_fast] =
                            ((fast_ok as isize) - ((jb_fast + 1) as isize)) as i8 as u8;
                    }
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
                Inst::VecCap { dst, vec_ptr } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *vec_ptr));
                    enc.emit_load_rax_mem(16);
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::VecClear { vec_ptr } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *vec_ptr));
                    enc.emit(&[0x48, 0xC7, 0x40, 0x08, 0, 0, 0, 0]); // mov qword [rax + 8], 0
                }
                Inst::VecPop { dst, vec_ptr } => {
                    load_into(enc, Reg::Rax, resolve(&val_cache, *vec_ptr));
                    enc.emit_load_rax_mem_to(Reg::Rcx, 8); // len
                    enc.emit(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                    enc.emit_je_fixup(FixupTarget::Trap); // empty vec => trap
                    enc.emit_sub_reg_imm32(Reg::Rcx, 1); // new_len = len - 1
                    enc.emit_store_mem_rcx(8); // [rax + 8] = new_len
                    enc.emit_load_rax_mem_to(Reg::Rdx, 0); // data_ptr
                    enc.emit(&[0x48, 0x8B, 0x04, 0xCA]); // mov rax, [rdx + rcx*8]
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
                            && let Some(i32v) = fits_i32(imm)
                        {
                            enc.emit_lea_reg_base_disp(target_reg, r, i32v);
                            if target_reg == Reg::Rdi {
                                val_cache.insert(*dst, ValLoc::Reg(Reg::Rdi));
                            } else {
                                store_rax_if_needed(enc, &mut val_cache, *dst);
                            }
                            continue;
                        }
                        if let (ValLoc::Imm(imm), ValLoc::Reg(r)) = (ll, rl)
                            && let Some(i32v) = fits_i32(imm)
                        {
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
                        && let Some(neg) = imm.checked_neg().and_then(fits_i32)
                    {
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
                    store_rax_if_needed(enc, &mut val_cache, *dst);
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
                Inst::FuncAddr { dst, name } => {
                    // RIP-relative lea rax, [rip + rel32] to function entry (PIC-safe on ELF/Mach-O/PE).
                    enc.emit(&[0x48, 0x8D, 0x05]);
                    enc.fixups.push(super::Fixup {
                        patch_offset: enc.len(),
                        is_abs64: false,
                        target: FixupTarget::Func(name.clone()),
                    });
                    enc.emit_i32(0);
                    store_rax_if_needed(enc, &mut val_cache, *dst);
                }
                Inst::CallIndirect {
                    dst,
                    callee_ptr,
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
                    load_into(enc, Reg::Rax, resolve(&val_cache, *callee_ptr));
                    enc.emit(&[0xFF, 0xD0]); // call rax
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
