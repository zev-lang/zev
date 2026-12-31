mod alu;
mod mem;
mod sys;

use std::collections::HashMap;

use crate::ir::*;

use super::encoder::Encoder;
use super::regalloc::{allocate_slot_regs, linear_scan_vregs};
use super::*;

pub(super) struct EmitCtx<'a> {
    pub(super) enc: &'a mut Encoder,
    pub(super) abi: SysAbi,
    pub(super) slot_regs: &'a HashMap<SlotId, u32>,
    pub(super) slot_disps: &'a [i32],
    pub(super) vreg_regs: &'a HashMap<VReg, u32>,
    pub(super) vreg_disps: &'a [i32],
    pub(super) freestanding: bool,
    pub(super) trace: bool,
    pub(super) func_name: &'a str,
    pub(super) func_file: Option<&'a str>,
    pub(super) func_line: u32,
    pub(super) trap_msgs: &'a mut Vec<Vec<u8>>,
}

impl<'a> EmitCtx<'a> {
    pub(super) fn trap_fixup(&mut self, reason: &str) -> FixupTarget {
        if !self.trace {
            return FixupTarget::Trap;
        }
        let loc = match (self.func_file, self.func_line) {
            (Some(f), l) if l > 0 => format!(" ({}:{})", f, l),
            (Some(f), _) => format!(" ({})", f),
            (None, l) if l > 0 => format!(" (line {})", l),
            _ => String::new(),
        };
        let id = self.trap_msgs.len();
        self.trap_msgs
            .push(format!("zev trap: {} in {}{}\n", reason, self.func_name, loc).into_bytes());
        FixupTarget::TrapStub(id)
    }
    pub(super) fn slot_disp(&self, s: SlotId) -> i32 {
        self.slot_disps[s.0 as usize]
    }

    pub(super) fn load_vreg(&mut self, reg: u32, v: VReg) {
        if let Some(&vr) = self.vreg_regs.get(&v) {
            if vr != reg {
                self.enc.emit_mov_rr(reg, vr);
            }
        } else {
            self.enc.emit_load_fp(reg, self.vreg_disps[v.0 as usize]);
        }
    }

    pub(super) fn store_vreg(&mut self, reg: u32, v: VReg) {
        if let Some(&vr) = self.vreg_regs.get(&v) {
            if vr != reg {
                self.enc.emit_mov_rr(vr, reg);
            }
        } else {
            self.enc.emit_store_fp(reg, self.vreg_disps[v.0 as usize]);
        }
    }

    pub(super) fn emit_call_args(&mut self, args: &[VReg]) {
        let extra = args.len().saturating_sub(ARG_REGS.len());
        if extra > 0 {
            let stack_bytes = ((extra * 8) + 15) & !15;
            self.enc.emit_sub_sp(stack_bytes as i64);
            for (idx, arg) in args.iter().skip(ARG_REGS.len()).enumerate() {
                self.load_vreg(X9, *arg);
                self.enc.emit_str_uimm(X9, SP, idx as u32);
            }
        }
        for (i, arg) in args.iter().take(ARG_REGS.len()).enumerate() {
            self.load_vreg(ARG_REGS[i], *arg);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_func(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    abi: SysAbi,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
    freestanding: bool,
    trace: bool,
    trap_msgs: &mut Vec<Vec<u8>>,
    stmt_locs: &mut Vec<(u64, u64, String, u32)>,
) {
    // Promote hot non-address-taken 1-word slots into callee-saved regs (X20..=X26).
    let (slot_regs, mut used_callee_regs, free_callee_regs) = allocate_slot_regs(func);

    // Run linear-scan VReg allocation on remaining callee-saved registers.
    let (vreg_uses, cross_block_vregs) = crate::backend::regalloc::compute_vreg_liveness(func);
    let (vreg_regs, vreg_callee_used) =
        linear_scan_vregs(func, &cross_block_vregs, &vreg_uses, &free_callee_regs);
    used_callee_regs.extend(vreg_callee_used);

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
    for v_idx in 0..func.next_vreg {
        if vreg_regs.contains_key(&VReg(v_idx)) {
            vreg_disps.push(0);
        } else {
            total_words += 1;
            vreg_disps.push(-(total_words as i32 * 8));
        }
    }

    let raw_bytes = total_words * 8;
    let frame_size = (raw_bytes + 15) & !15;

    // Prologue: stp x29, x30, [sp, #-16]!; mov x29, sp; sub sp, sp, #frame_size
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    if frame_size > 0 {
        enc.emit_sub_sp(frame_size as i64);
    }
    for (k, &reg) in used_callee_regs.iter().enumerate() {
        enc.emit_store_fp(reg, -((k as i32 + 1) * 8));
    }

    let mut ctx = EmitCtx {
        enc,
        abi,
        slot_regs: &slot_regs,
        slot_disps: &slot_disps,
        vreg_regs: &vreg_regs,
        vreg_disps: &vreg_disps,
        freestanding,
        trace,
        func_name: &func.name,
        func_file: func.file.as_deref(),
        func_line: func.line,
        trap_msgs,
    };

    // Store incoming parameters (x0..x7 + stack args at [x29 + 16 + (i-8)*8])
    for (i, &(_, slot)) in func.params.iter().enumerate() {
        if i < ARG_REGS.len() {
            if let Some(&reg) = ctx.slot_regs.get(&slot) {
                ctx.enc.emit_mov_rr(reg, ARG_REGS[i]);
            } else {
                ctx.enc.emit_store_fp(ARG_REGS[i], ctx.slot_disp(slot));
            }
        } else {
            let caller_disp = 16 + ((i - ARG_REGS.len()) as i32 * 8);
            if let Some(&reg) = ctx.slot_regs.get(&slot) {
                ctx.enc.emit_load_fp(reg, caller_disp);
            } else {
                ctx.enc.emit_load_fp(X9, caller_disp);
                ctx.enc.emit_store_fp(X9, ctx.slot_disp(slot));
            }
        }
    }

    for (bb_pos, bb) in func.blocks.iter().enumerate() {
        block_offsets.insert((func_idx, bb.id), ctx.enc.byte_len());
        let next_bb_id = func.blocks.get(bb_pos + 1).map(|b| b.id);

        let mut last_line: u32 = 0;
        for (inst_idx, inst) in bb.insts.iter().enumerate() {
            if let Some(ref fp) = func.file
                && let Some(&ln) = bb.inst_lines.get(inst_idx)
                && ln > 0
                && ln != last_line
            {
                let cur_off = ctx.enc.byte_len() as u64;
                if let Some(prev) = stmt_locs.last_mut()
                    && prev.0 == cur_off
                {
                    prev.2 = fp.clone();
                    prev.3 = ln;
                } else {
                    stmt_locs.push((cur_off, 0, fp.clone(), ln));
                }
                last_line = ln;
            }
            if ctx.emit_alu(inst) || ctx.emit_mem(inst) || ctx.emit_sys(inst) {
                continue;
            }
            match inst {
                Inst::Call { dst, callee, args } => {
                    ctx.emit_call_args(args);
                    ctx.enc.emit_bl_fixup(FixupTarget::Func(callee.clone()));
                    let extra = args.len().saturating_sub(ARG_REGS.len());
                    if extra > 0 {
                        let cleanup = ((extra * 8) + 15) & !15;
                        ctx.enc.emit_add_sp(cleanup as i64);
                    }
                    if let Some(d) = dst {
                        ctx.store_vreg(X0, *d);
                    }
                }
                Inst::FuncAddr { dst, name } => {
                    ctx.enc.emit_adr_fixup(X9, FixupTarget::Func(name.clone()));
                    ctx.store_vreg(X9, *dst);
                }
                Inst::CallIndirect {
                    dst,
                    callee_ptr,
                    args,
                } => {
                    ctx.emit_call_args(args);
                    ctx.load_vreg(X9, *callee_ptr);
                    ctx.enc.emit_u32(0xD63F_0120); // blr x9
                    let extra = args.len().saturating_sub(ARG_REGS.len());
                    if extra > 0 {
                        let cleanup = ((extra * 8) + 15) & !15;
                        ctx.enc.emit_add_sp(cleanup as i64);
                    }
                    if let Some(d) = dst {
                        ctx.store_vreg(X0, *d);
                    }
                }
                Inst::Call2 {
                    dst_tag,
                    dst_val,
                    callee,
                    args,
                } => {
                    ctx.emit_call_args(args);
                    ctx.enc.emit_bl_fixup(FixupTarget::Func(callee.clone()));
                    let extra = args.len().saturating_sub(ARG_REGS.len());
                    if extra > 0 {
                        let cleanup = ((extra * 8) + 15) & !15;
                        ctx.enc.emit_add_sp(cleanup as i64);
                    }
                    ctx.store_vreg(X0, *dst_tag);
                    ctx.store_vreg(X1, *dst_val);
                }
                Inst::Call3 {
                    dst_tag,
                    dst_ptr,
                    dst_len,
                    callee,
                    args,
                } => {
                    ctx.emit_call_args(args);
                    ctx.enc.emit_bl_fixup(FixupTarget::Func(callee.clone()));
                    let extra = args.len().saturating_sub(ARG_REGS.len());
                    if extra > 0 {
                        let cleanup = ((extra * 8) + 15) & !15;
                        ctx.enc.emit_add_sp(cleanup as i64);
                    }
                    ctx.store_vreg(X0, *dst_tag);
                    ctx.store_vreg(X1, *dst_ptr);
                    ctx.store_vreg(X2, *dst_len);
                }
                _ => {}
            }
        }

        match &bb.term {
            Terminator::Ret(val) => {
                if let Some(v) = val {
                    ctx.load_vreg(X0, *v);
                }
                for (k, &reg) in used_callee_regs.iter().enumerate() {
                    ctx.enc.emit_load_fp(reg, -((k as i32 + 1) * 8));
                }
                ctx.enc.emit_u32(0x9100_03BF);
                ctx.enc.emit_u32(0xA8C1_7BFD);
                ctx.enc.emit_u32(0xD65F_03C0);
            }
            Terminator::Ret2(t, v) => {
                ctx.load_vreg(X0, *t);
                ctx.load_vreg(X1, *v);
                for (k, &reg) in used_callee_regs.iter().enumerate() {
                    ctx.enc.emit_load_fp(reg, -((k as i32 + 1) * 8));
                }
                ctx.enc.emit_u32(0x9100_03BF);
                ctx.enc.emit_u32(0xA8C1_7BFD);
                ctx.enc.emit_u32(0xD65F_03C0);
            }
            Terminator::Ret3(t, p, l) => {
                ctx.load_vreg(X0, *t);
                ctx.load_vreg(X1, *p);
                ctx.load_vreg(X2, *l);
                for (k, &reg) in used_callee_regs.iter().enumerate() {
                    ctx.enc.emit_load_fp(reg, -((k as i32 + 1) * 8));
                }
                ctx.enc.emit_u32(0x9100_03BF);
                ctx.enc.emit_u32(0xA8C1_7BFD);
                ctx.enc.emit_u32(0xD65F_03C0);
            }
            Terminator::Br(target) => {
                if next_bb_id != Some(*target) {
                    ctx.enc.emit_b_fixup(FixupTarget::Block(func_idx, *target));
                }
            }
            Terminator::CondBr {
                cond,
                then_bb,
                else_bb,
            } => {
                ctx.load_vreg(X9, *cond);
                ctx.enc.emit_cmp_reg_imm0(X9);
                if next_bb_id == Some(*then_bb) {
                    ctx.enc
                        .emit_bcond_fixup(COND_EQ, FixupTarget::Block(func_idx, *else_bb));
                } else if next_bb_id == Some(*else_bb) {
                    ctx.enc
                        .emit_bcond_fixup(COND_NE, FixupTarget::Block(func_idx, *then_bb));
                } else {
                    ctx.enc
                        .emit_bcond_fixup(COND_NE, FixupTarget::Block(func_idx, *then_bb));
                    ctx.enc.emit_b_fixup(FixupTarget::Block(func_idx, *else_bb));
                }
            }
            Terminator::Trap(kind) => {
                let reason = match kind {
                    TrapKind::Overflow => "integer overflow",
                    TrapKind::DivByZero => "division by zero",
                    TrapKind::Contract => "contract failure",
                };
                let tgt = ctx.trap_fixup(reason);
                ctx.enc.emit_b_fixup(tgt);
            }
            Terminator::Unreachable => {
                let tgt = ctx.trap_fixup("unreachable");
                ctx.enc.emit_b_fixup(tgt);
            }
        }
    }
}

pub(super) fn cmp_to_cond(op: CmpOp) -> u32 {
    match op {
        CmpOp::Eq => COND_EQ,
        CmpOp::NotEq => COND_NE,
        CmpOp::Lt => COND_LT,
        CmpOp::LtEq => COND_LE,
        CmpOp::Gt => COND_GT,
        CmpOp::GtEq => COND_GE,
    }
}
