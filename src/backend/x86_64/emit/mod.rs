mod alu;
mod mem;
mod patterns;
mod regpromote;
mod sys;

use std::collections::{HashMap, HashSet};

use crate::diag::Diagnostic;
use crate::ir::*;

use super::encoder::{Encoder, Reg};
use super::regalloc::{allocate_slot_regs, linear_scan_vregs};
use super::{ARG_REGS, FixupTarget, SysAbi};
use patterns::{detect_abs_diamond, detect_parity_step_diamond, emit_shrink_wrap_fast_path};
use regpromote::{
    allocate_xmm_consts, allocate_xmm_slots, clobber_can_reach_fp_op, func_has_call,
    func_has_div_rem, func_is_pure_leaf, promote_call_free_slots_to_r10_r11,
};

#[derive(Clone, Copy)]
pub(super) enum ValLoc {
    Imm(i64),
    Reg(Reg),
    Xmm(u8),
    Stack(i32),
}

/// Per-function emission context shared across instruction lowering modules.
pub(super) struct EmitCtx<'a> {
    pub(super) enc: &'a mut Encoder,
    pub(super) abi: SysAbi,
    pub(super) extern_syms: &'a HashSet<String>,
    pub(super) slot_regs: &'a HashMap<SlotId, Reg>,
    pub(super) xmm_slots: &'a HashMap<SlotId, u8>,
    pub(super) xmm_consts: &'a HashMap<i64, u8>,
    pub(super) slot_disps: &'a [i32],
    pub(super) vreg_regs: &'a HashMap<VReg, Reg>,
    pub(super) vreg_disps: &'a HashMap<VReg, i32>,
    pub(super) vreg_uses: &'a HashMap<VReg, usize>,
    pub(super) cross_block_vregs: &'a HashSet<VReg>,
    pub(super) val_cache: HashMap<VReg, ValLoc>,
    pub(super) use_region_cache: bool,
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

    pub(super) fn vreg_disp(&self, v: VReg) -> i32 {
        *self
            .vreg_disps
            .get(&v)
            .unwrap_or_else(|| panic!("missing stack disp for {:?}", v))
    }

    pub(super) fn resolve(&self, v: VReg) -> ValLoc {
        self.val_cache
            .get(&v)
            .copied()
            .unwrap_or_else(|| ValLoc::Stack(self.vreg_disp(v)))
    }

    pub(super) fn load_into(&mut self, reg: Reg, loc: ValLoc) {
        match loc {
            ValLoc::Imm(imm) => self.enc.emit_mov_r_imm64(reg, imm),
            ValLoc::Reg(src) => {
                if src != reg {
                    self.enc.emit_mov_rr(reg, src);
                }
            }
            ValLoc::Xmm(xmm) => self.enc.emit_movq_gpr_xmm(reg, xmm),
            ValLoc::Stack(disp) => self.enc.emit_load_reg_rbp(reg, disp),
        }
    }

    pub(super) fn load_into_xmm(&mut self, xmm: u8, loc: ValLoc) {
        match loc {
            ValLoc::Xmm(src) => self.enc.emit_movsd_xx(xmm, src),
            ValLoc::Reg(src) => self.enc.emit_movq_xmm_gpr(xmm, src),
            ValLoc::Imm(imm) => {
                self.enc.emit_mov_r_imm64(Reg::Rax, imm);
                self.enc.emit_movq_xmm_gpr(xmm, Reg::Rax);
            }
            ValLoc::Stack(disp) => {
                self.enc.emit_load_reg_rbp(Reg::Rax, disp);
                self.enc.emit_movq_xmm_gpr(xmm, Reg::Rax);
            }
        }
    }

    pub(super) fn store_rax_if_needed(
        &mut self,
        dst: VReg,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
        if let Some(&reg) = self.vreg_regs.get(&dst) {
            if reg != Reg::Rax {
                self.enc.emit_mov_rr(reg, Reg::Rax);
            }
            self.val_cache.insert(dst, ValLoc::Reg(reg));
        } else if is_used_only_next(
            dst,
            bb,
            inst_idx,
            inst_count,
            self.slot_regs,
            self.vreg_uses,
            self.cross_block_vregs,
        ) || is_rhs_of_fused_cmp(
            dst,
            bb,
            inst_idx,
            inst_count,
            self.slot_regs,
            self.vreg_uses,
            self.cross_block_vregs,
            &self.val_cache,
        ) {
            self.val_cache.insert(dst, ValLoc::Reg(Reg::Rax));
        } else if let Some(sr) = forward_store_slot_reg(
            dst,
            bb,
            inst_idx,
            inst_count,
            self.slot_regs,
            self.cross_block_vregs,
        ) {
            self.enc.emit_mov_rr(sr, Reg::Rax);
            self.val_cache.insert(dst, ValLoc::Reg(sr));
        } else if self.vreg_disps.contains_key(&dst) {
            self.enc.emit_store_rbp_rax(self.vreg_disp(dst));
        }
    }

    pub(super) fn next_single_arg_call(
        &self,
        d: VReg,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) -> bool {
        if self.vreg_uses.get(&d).copied().unwrap_or(0) != 1 || self.cross_block_vregs.contains(&d)
        {
            return false;
        }
        if inst_idx + 1 == inst_count {
            return false;
        }
        matches!(&bb.insts[inst_idx + 1], Inst::Call { args, .. } if args.len() == 1 && args[0] == d)
    }

    pub(super) fn emit_store_pair(&mut self, dst_a: VReg, dst_b: VReg, b_is_rcx: bool) {
        self.enc.emit_store_rbp_rax(self.vreg_disp(dst_a));
        if b_is_rcx {
            self.enc.emit_store_rbp_rcx(self.vreg_disp(dst_b));
        } else {
            self.enc.emit_store_rbp_rdx(self.vreg_disp(dst_b));
        }
    }
}

/// True when `d` is used ONLY by the immediately following instruction or block
/// terminator in this same basic block — safe to keep live in `rax` without spilling.
/// Returns `Some(slot_reg)` when `dst` is immediately stored to a promoted `slot_regs`
/// register that is neither overwritten nor call-clobbered before the end of `bb`.
fn forward_store_slot_reg(
    d: VReg,
    bb: &BasicBlock,
    inst_idx: usize,
    inst_count: usize,
    slot_regs: &HashMap<SlotId, Reg>,
    cross_block_vregs: &HashSet<VReg>,
) -> Option<Reg> {
    if cross_block_vregs.contains(&d) || inst_idx + 1 >= inst_count {
        return None;
    }
    let Inst::StoreSlot { slot, src } = bb.insts[inst_idx + 1] else {
        return None;
    };
    if src != d {
        return None;
    }
    let &sr = slot_regs.get(&slot)?;
    if sr == Reg::Rax {
        return None;
    }
    let is_caller_saved = matches!(
        sr,
        Reg::R8 | Reg::R9 | Reg::R10 | Reg::R11 | Reg::Rdi | Reg::Rsi | Reg::Rdx | Reg::Rcx
    );
    for later in &bb.insts[(inst_idx + 2)..inst_count] {
        if matches!(later, Inst::StoreSlot { slot: s, .. } if *s == slot) {
            return None;
        }
        if is_caller_saved
            && matches!(
                later,
                Inst::Call { .. }
                    | Inst::Call2 { .. }
                    | Inst::Call3 { .. }
                    | Inst::CallIndirect { .. }
            )
        {
            return None;
        }
    }
    Some(sr)
}

#[allow(clippy::too_many_arguments)]
fn is_rhs_of_fused_cmp(
    d: VReg,
    bb: &BasicBlock,
    inst_idx: usize,
    inst_count: usize,
    slot_regs: &HashMap<SlotId, Reg>,
    vreg_uses: &HashMap<VReg, usize>,
    cross_block_vregs: &HashSet<VReg>,
    val_cache: &HashMap<VReg, ValLoc>,
) -> bool {
    if vreg_uses.get(&d).copied().unwrap_or(0) != 1 || cross_block_vregs.contains(&d) {
        return false;
    }
    let mut ni = inst_idx + 1;
    while ni < inst_count {
        match &bb.insts[ni] {
            Inst::ConstInt { dst, .. } | Inst::ConstBool { dst, .. }
                if !cross_block_vregs.contains(dst) =>
            {
                ni += 1
            }
            Inst::LoadSlot { dst, slot }
                if !cross_block_vregs.contains(dst) && slot_regs.contains_key(slot) =>
            {
                ni += 1
            }
            _ => break,
        }
    }
    ni == inst_count
        && matches!(
            bb.insts.get(inst_count),
            Some(Inst::Cmp { lhs, rhs, .. })
                if *rhs == d && *lhs != d && matches!(val_cache.get(lhs), Some(ValLoc::Reg(_)))
        )
}

fn match_simple_loop_head(
    bb: &BasicBlock,
    slot_regs: &HashMap<SlotId, Reg>,
) -> Option<(CmpOp, Reg, ValLoc, BlockId, BlockId)> {
    let Terminator::CondBr {
        cond,
        then_bb,
        else_bb,
    } = bb.term
    else {
        return None;
    };
    if bb.insts.len() != 3 {
        return None;
    }
    let Inst::LoadSlot { dst: d0, slot: s0 } = bb.insts[0] else {
        return None;
    };
    let &r0 = slot_regs.get(&s0)?;
    let (d1, loc1) = match bb.insts[1] {
        Inst::LoadSlot { dst, slot } => (dst, ValLoc::Reg(*slot_regs.get(&slot)?)),
        Inst::ConstInt { dst, val } if fits_i32(val).is_some() => (dst, ValLoc::Imm(val)),
        _ => return None,
    };
    let Inst::Cmp { dst, op, lhs, rhs } = bb.insts[2] else {
        return None;
    };
    if dst == cond && lhs == d0 && rhs == d1 {
        Some((op, r0, loc1, then_bb, else_bb))
    } else {
        None
    }
}

fn is_used_only_next(
    d: VReg,
    bb: &BasicBlock,
    inst_idx: usize,
    inst_count: usize,
    slot_regs: &HashMap<SlotId, Reg>,
    vreg_uses: &HashMap<VReg, usize>,
    cross_block_vregs: &HashSet<VReg>,
) -> bool {
    if vreg_uses.get(&d).copied().unwrap_or(0) != 1 || cross_block_vregs.contains(&d) {
        return false;
    }
    // Skip zero-instruction value-cache ops (promoted LoadSlot / ConstInt / ConstBool) that don't clobber rax.
    let mut ni = inst_idx + 1;
    while ni < inst_count {
        match &bb.insts[ni] {
            Inst::ConstInt { dst, .. } | Inst::ConstBool { dst, .. }
                if !cross_block_vregs.contains(dst) =>
            {
                ni += 1
            }
            Inst::LoadSlot { dst, slot }
                if !cross_block_vregs.contains(dst) && slot_regs.contains_key(slot) =>
            {
                ni += 1
            }
            _ => break,
        }
    }
    if ni == inst_count {
        if let Some(Inst::Cmp { lhs, rhs, .. } | Inst::FCmp { lhs, rhs, .. }) =
            bb.insts.get(inst_count)
        {
            return *lhs == d && *rhs != d;
        }
        return matches!(&bb.term, Terminator::Ret(Some(v)) if *v == d)
            || matches!(&bb.term, Terminator::CondBr { cond, .. } if *cond == d);
    }
    let next = &bb.insts[ni];
    match next {
        Inst::StoreSlot { src, .. }
        | Inst::Neg { src, .. }
        | Inst::Not { src, .. }
        | Inst::Cast { src, .. }
        | Inst::RotR32 { src, .. } => *src == d,
        Inst::Call { args, .. } => args.len() == 1 && args[0] == d,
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
        | Inst::UShr { lhs, rhs, .. }
        | Inst::Cmp { lhs, rhs, .. }
        | Inst::FAdd { lhs, rhs, .. }
        | Inst::FSub { lhs, rhs, .. }
        | Inst::FMul { lhs, rhs, .. }
        | Inst::FDiv { lhs, rhs, .. }
        | Inst::FCmp { lhs, rhs, .. } => (*lhs == d && *rhs != d) || (*rhs == d && *lhs != d),
        Inst::VecGet { idx, vec_ptr, .. }
        | Inst::LoadIdx {
            idx, base: vec_ptr, ..
        } => (*idx == d && *vec_ptr != d) || (*vec_ptr == d && *idx != d),
        Inst::StoreIdx { base, idx, val, .. } => *val == d && *base != d && *idx != d,
        _ => false,
    }
}

pub(super) fn fits_i32(v: i64) -> Option<i32> {
    i32::try_from(v).ok()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_func(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    abi: SysAbi,
    extern_syms: &HashSet<String>,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
    _diags: &mut Vec<Diagnostic>,
    use_region_cache: bool,
    freestanding: bool,
    trace: bool,
    trap_msgs: &mut Vec<Vec<u8>>,
    stmt_locs: &mut Vec<(u64, u64, String, u32)>,
) {
    let has_call = func_has_call(func);
    let is_pure_leaf = !has_call && func_is_pure_leaf(func);
    let allow_r8_r9 = is_pure_leaf && func.params.len() <= 4 && !func_has_div_rem(func);
    let (mut slot_regs, mut used_callee_regs, free_callee_regs) =
        allocate_slot_regs(func, is_pure_leaf, allow_r8_r9);
    // In non-leaf functions, promote up to 2 extra loop-hot slots into r10/r11
    // when no call/syscall/helper can execute between their first and last block.
    if !is_pure_leaf {
        promote_call_free_slots_to_r10_r11(func, &mut slot_regs);
    }
    let xmm_slots: HashMap<SlotId, u8> = {
        let xs = allocate_xmm_slots(func, has_call);
        for s in xs.keys() {
            slot_regs.remove(s);
        }
        xs
    };
    let xmm_consts: HashMap<i64, u8> = if !has_call || !clobber_can_reach_fp_op(func) {
        let next_xmm = xmm_slots.values().copied().max().map_or(2, |m| m + 1);
        allocate_xmm_consts(func, next_xmm)
    } else {
        HashMap::new()
    };

    // Count global vreg uses and detect cross-block vregs (must be spilled to stack slot).
    let (vreg_uses, cross_block_vregs) = crate::backend::regalloc::compute_vreg_liveness(func);

    // Run linear-scan VReg allocation on remaining callee-saved registers.
    let (mut vreg_regs, vreg_callee_used) =
        linear_scan_vregs(func, &cross_block_vregs, &vreg_uses, &free_callee_regs);
    used_callee_regs.extend(vreg_callee_used);
    // In call-free basic blocks, also allocate unassigned single-block VRegs into
    // unused caller-saved scratch GPRs (`r9`–`r11`), avoiding any reg held in `slot_regs`
    // and excluding `r9` when `emit_magic_div_i64` may clobber it.
    let has_div = func_has_div_rem(func);
    let block_caller_regs: Vec<Reg> = [Reg::R9, Reg::R10, Reg::R11]
        .into_iter()
        .filter(|r| {
            !(*r == Reg::R9 && has_div)
                && !slot_regs.values().any(|sr| sr == r)
                && !vreg_regs.values().any(|vr| vr == r)
        })
        .collect();
    crate::backend::regalloc::linear_scan_caller_saved_blocks(
        func,
        &cross_block_vregs,
        &vreg_uses,
        &block_caller_regs,
        &mut vreg_regs,
    );
    // Also reuse `rdx` and `rsi` for short single-block scalar intervals that do not cross any
    // clobbering op (calls, div/rem, indexed memory ops, bounds checks).
    for scratch in [Reg::Rdx, Reg::Rsi] {
        if !slot_regs.values().any(|sr| *sr == scratch)
            && !vreg_regs.values().any(|vr| *vr == scratch)
        {
            crate::backend::regalloc::linear_scan_scratch_reg(
                func,
                &cross_block_vregs,
                &vreg_uses,
                scratch,
                &mut vreg_regs,
            );
        }
    }
    // Drop callee-saved regs promoted to XMM and caller-saved leaf scratch regs (Rdi, R8..R11).
    used_callee_regs.retain(|r| {
        !matches!(r, Reg::Rdi | Reg::R8 | Reg::R9 | Reg::R10 | Reg::R11)
            && (slot_regs.values().any(|sr| sr == r) || vreg_regs.values().any(|vr| vr == r))
    });

    // Reserve space for saved callee-saved registers at [rbp - 8*K .. rbp - 8]
    // before allocating non-promoted stack slots and spilled vregs.
    let mut slot_disps: Vec<i32> = Vec::with_capacity(func.slot_words.len());
    let mut total_words: usize = used_callee_regs.len();
    let mut needs_stack_slots = false;
    for (i, &words) in func.slot_words.iter().enumerate() {
        let sid = SlotId(i as u32);
        if slot_regs.contains_key(&sid) || xmm_slots.contains_key(&sid) {
            slot_disps.push(0);
        } else {
            needs_stack_slots = true;
            total_words += words as usize;
            slot_disps.push(-(total_words as i32 * 8));
        }
    }

    let (vreg_disps, needs_vreg_spills) = compute_vreg_spills(
        func,
        &slot_regs,
        &xmm_slots,
        &vreg_regs,
        &vreg_uses,
        &cross_block_vregs,
        &mut total_words,
    );

    let raw_bytes = total_words * 8;
    let pushed_bytes = used_callee_regs.len() * 8;
    let omit_rbp = !needs_stack_slots && !needs_vreg_spills && func.params.len() <= ARG_REGS.len();
    let entry_align = if omit_rbp { 8 } else { 0 };
    let mut sub_rsp_bytes = if needs_stack_slots || needs_vreg_spills {
        raw_bytes.saturating_sub(pushed_bytes)
    } else {
        0
    };
    if needs_stack_slots || needs_vreg_spills || has_call {
        let rem = (entry_align + pushed_bytes + sub_rsp_bytes) % 16;
        if rem != 0 {
            sub_rsp_bytes += 16 - rem;
        }
    }

    let mut skip_blocks: HashSet<BlockId> = HashSet::new();
    emit_shrink_wrap_fast_path(
        enc,
        func_idx,
        func,
        &cross_block_vregs,
        block_offsets,
        &mut skip_blocks,
    );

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

    // Incoming SysV AMD64 parameter registers (0..6) and stack arguments (6..)
    for (i, &(_, slot)) in func.params.iter().enumerate() {
        if i < ARG_REGS.len() {
            if let Some(&xmm) = xmm_slots.get(&slot) {
                enc.emit_movq_xmm_gpr(xmm, ARG_REGS[i]);
            } else if let Some(&r) = slot_regs.get(&slot) {
                if r != ARG_REGS[i] {
                    enc.emit_mov_rr(r, ARG_REGS[i]);
                }
            } else {
                enc.emit_store_rbp_arg(slot_disps[slot.0 as usize], ARG_REGS[i]);
            }
        } else {
            let arg_disp = 16 + ((i - ARG_REGS.len()) as i32 * 8);
            if let Some(&xmm) = xmm_slots.get(&slot) {
                enc.emit_load_reg_rbp(Reg::Rax, arg_disp);
                enc.emit_movq_xmm_gpr(xmm, Reg::Rax);
            } else if let Some(&r) = slot_regs.get(&slot) {
                enc.emit_load_reg_rbp(r, arg_disp);
            } else {
                enc.emit_load_reg_rbp(Reg::Rax, arg_disp);
                enc.emit_store_rbp_rax(slot_disps[slot.0 as usize]);
            }
        }
    }

    // Materialize hoisted f64 constants once in the leaf prologue.
    for (&bits, &xmm) in &xmm_consts {
        enc.emit_mov_r_imm64(Reg::Rax, bits);
        enc.emit_movq_xmm_gpr(xmm, Reg::Rax);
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

    let mut ctx = EmitCtx {
        enc,
        abi,
        extern_syms,
        slot_regs: &slot_regs,
        xmm_slots: &xmm_slots,
        xmm_consts: &xmm_consts,
        slot_disps: &slot_disps,
        vreg_regs: &vreg_regs,
        vreg_disps: &vreg_disps,
        vreg_uses: &vreg_uses,
        cross_block_vregs: &cross_block_vregs,
        val_cache: HashMap::new(),
        use_region_cache,
        freestanding,
        trace,
        func_name: &func.name,
        func_file: func.file.as_deref(),
        func_line: func.line,
        trap_msgs,
    };

    let mut pred_counts: HashMap<BlockId, usize> = HashMap::new();
    let mut block_pos_map: HashMap<BlockId, usize> = HashMap::new();
    for (pos, b) in func.blocks.iter().enumerate() {
        block_pos_map.insert(b.id, pos);
        match b.term {
            Terminator::Br(t) => *pred_counts.entry(t).or_insert(0) += 1,
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                *pred_counts.entry(then_bb).or_insert(0) += 1;
                *pred_counts.entry(else_bb).or_insert(0) += 1;
            }
            _ => {}
        }
    }

    for (bb_pos, bb) in func.blocks.iter().enumerate() {
        if skip_blocks.contains(&bb.id) {
            continue;
        }
        if is_loop_body_block(func, &slot_regs, bb.id) {
            let rem = ctx.enc.len() & 15;
            if rem != 0 {
                let pad = 16 - rem;
                for _ in 0..pad {
                    ctx.enc.emit(&[0x90]);
                }
            }
        }
        block_offsets.insert((func_idx, bb.id), ctx.enc.len());
        let next_bb_id = func.blocks.get(bb_pos + 1).map(|b| b.id);
        ctx.val_cache.clear();

        // Check if last instruction is `Cmp` or `FCmp` fused directly into `CondBr`
        let fused_cmp: Option<(CmpOp, VReg, VReg, bool)> = match (&bb.term, bb.insts.last()) {
            (Terminator::CondBr { cond, .. }, Some(Inst::Cmp { dst, op, lhs, rhs }))
                if dst == cond && vreg_uses.get(dst).copied().unwrap_or(0) == 1 =>
            {
                Some((*op, *lhs, *rhs, false))
            }
            (Terminator::CondBr { cond, .. }, Some(Inst::FCmp { dst, op, lhs, rhs }))
                if dst == cond && vreg_uses.get(dst).copied().unwrap_or(0) == 1 =>
            {
                Some((*op, *lhs, *rhs, true))
            }
            _ => None,
        };
        let inst_count = if fused_cmp.is_some() {
            bb.insts.len() - 1
        } else {
            bb.insts.len()
        };

        // Branchless cmov for `if (s & 1) == 0 { s = s / 2 } else { s = s * 3 + 1 }`
        // where `s` is promoted to a GPR (eliminates 50/50 mispredicted branch in collatz-like loops).
        if let Some((op, lhs, rhs, false)) = fused_cmp
            && let Terminator::CondBr {
                then_bb, else_bb, ..
            } = bb.term
            && let Some((sr, join_bb)) = detect_parity_step_diamond(
                func, &slot_regs, bb, inst_count, op, lhs, rhs, then_bb, else_bb,
            )
        {
            // Compute then_val (exact signed sr / 2) in rdx, else_val (3*sr + 1) in rax.
            ctx.enc.emit_mov_rr(Reg::Rdx, sr);
            ctx.enc.emit_mov_rr(Reg::Rcx, sr);
            ctx.enc.emit(&[0x48, 0xC1, 0xE9, 63]); // shr rcx, 63
            ctx.enc.emit_add_rr(Reg::Rdx, Reg::Rcx);
            ctx.enc.emit(&[0x48, 0xC1, 0xFA, 1]); // sar rdx, 1
            if !ctx.enc.emit_lea_mul_359(Reg::Rax, sr, 1) {
                ctx.enc.emit_mov_rr(Reg::Rax, sr);
                ctx.enc.emit_imul_r_imm32(Reg::Rax, 3);
            }
            ctx.enc.emit_lea_reg_base_disp(Reg::Rax, Reg::Rax, 1);
            ctx.enc.emit(&[
                if sr.hi() { 0x41 } else { 0x40 },
                0xF6,
                0xC0 | sr.low(),
                0x01,
            ]); // test sr_lo8, 1
            // `rdx` is always `sr / 2` (even), `rax` is always `3 * sr + 1` (odd).
            ctx.enc.emit_cmovcc_rr(CmpOp::Eq, Reg::Rax, Reg::Rdx);
            ctx.enc.emit_mov_rr(sr, Reg::Rax);
            if next_bb_id != Some(join_bb) {
                ctx.enc
                    .emit_jmp_fixup(FixupTarget::Block(func_idx, join_bb));
            }
            skip_blocks.insert(then_bb);
            skip_blocks.insert(else_bb);
            continue;
        }

        // Branchless abs for `if x < 0 { x = -x }` (eliminates unpredictable branch in hash functions).
        if let Some((op, lhs, rhs, false)) = fused_cmp
            && let Terminator::CondBr {
                then_bb, else_bb, ..
            } = bb.term
            && let Some(abs_slot) =
                detect_abs_diamond(func, bb, inst_count, op, lhs, rhs, then_bb, else_bb)
        {
            for (inst_idx, inst) in bb.insts[..inst_count].iter().enumerate() {
                ctx.emit_inst(inst, bb, inst_idx, inst_count);
            }
            if let Some(&sr) = ctx.slot_regs.get(&abs_slot) {
                ctx.enc.emit_mov_rr(Reg::Rcx, sr);
                ctx.enc.emit(&[0x48, 0xC1, 0xF9, 63]); // sar rcx, 63
                ctx.enc.emit(&[
                    0x48 | if sr.hi() { 0x01 } else { 0x00 },
                    0x31,
                    0xC8 | sr.low(),
                ]); // xor sr, rcx
                ctx.enc.emit_sub_rr(sr, Reg::Rcx);
            } else {
                let disp = ctx.slot_disp(abs_slot);
                ctx.enc.emit_load_reg_rbp(Reg::Rax, disp);
                ctx.enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                ctx.enc.emit(&[0x48, 0xC1, 0xF9, 63]); // sar rcx, 63
                ctx.enc.emit(&[0x48, 0x31, 0xC8]); // xor rax, rcx
                ctx.enc.emit_sub_rr(Reg::Rax, Reg::Rcx);
                ctx.enc.emit_store_rbp_rax(disp);
            }
            if next_bb_id != Some(else_bb) {
                ctx.enc
                    .emit_jmp_fixup(FixupTarget::Block(func_idx, else_bb));
            }
            skip_blocks.insert(then_bb);
            continue;
        }

        let mut last_line: u32 = 0;
        for (inst_idx, inst) in bb.insts[..inst_count].iter().enumerate() {
            if let Some(ref fp) = func.file
                && let Some(&ln) = bb.inst_lines.get(inst_idx)
                && ln > 0
                && ln != last_line
            {
                let cur_off = ctx.enc.len() as u64;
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
            ctx.emit_inst(inst, bb, inst_idx, inst_count);
        }

        // Hot-loop diamond + bottom-test fusion:
        // Turns `if cond { rare_body } latch; jmp head` (3-4 branches/iter) into
        // `j<inv> .skip; rare_body; .skip: latch; cmp; jl body; jmp exit` (1 taken branch/iter!).
        if bb.inst_lines.is_empty()
            && let Some((op, lhs, rhs, false)) = fused_cmp
            && let Terminator::CondBr {
                then_bb, else_bb, ..
            } = bb.term
            && then_bb != else_bb
            && !skip_blocks.contains(&then_bb)
            && !skip_blocks.contains(&else_bb)
            && pred_counts.get(&then_bb).copied().unwrap_or(0) == 1
            && pred_counts.get(&else_bb).copied().unwrap_or(0) == 2
            && let Some(&then_pos) = block_pos_map.get(&then_bb)
            && let Some(&else_pos) = block_pos_map.get(&else_bb)
            && then_pos > bb_pos
            && else_pos > bb_pos
            && matches!(func.blocks[then_pos].term, Terminator::Br(t) if t == else_bb)
            && func.blocks[then_pos].insts.len() <= 8
            && func.blocks[else_pos].insts.len() <= 8
            && let Terminator::Br(head_bb) = func.blocks[else_pos].term
            && let Some(&head_pos) = block_pos_map.get(&head_bb)
            && let Some((hop, h_lhs_reg, h_rhs_val, h_then, h_else)) =
                match_simple_loop_head(&func.blocks[head_pos], ctx.slot_regs)
            && h_then == bb.id
        {
            // Emit `cmp lhs, rhs; j<inv> else_bb`
            let ll = ctx.resolve(lhs);
            let rl = ctx.resolve(rhs);
            let lhs_reg = match ll {
                ValLoc::Reg(r) => r,
                other => {
                    ctx.load_into(Reg::Rax, other);
                    Reg::Rax
                }
            };
            match rl {
                ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                    ctx.enc.emit_cmp_reg_imm32(lhs_reg, imm as i32);
                }
                ValLoc::Reg(r) => ctx.enc.emit_cmp_rr(lhs_reg, r),
                other => {
                    ctx.load_into(Reg::Rcx, other);
                    ctx.enc.emit_cmp_rr(lhs_reg, Reg::Rcx);
                }
            }
            ctx.enc
                .emit_jcc_fixup(invert_cmp(op), FixupTarget::Block(func_idx, else_bb));

            // Inline rare `then_bb` body
            let tbb = &func.blocks[then_pos];
            block_offsets.insert((func_idx, then_bb), ctx.enc.len());
            ctx.val_cache.clear();
            for (ti, tinst) in tbb.insts.iter().enumerate() {
                ctx.emit_inst(tinst, tbb, ti, tbb.insts.len());
            }

            // Fall through straight into `else_bb` latch
            let ebb = &func.blocks[else_pos];
            block_offsets.insert((func_idx, else_bb), ctx.enc.len());
            ctx.val_cache.clear();
            for (ei, einst) in ebb.insts.iter().enumerate() {
                ctx.emit_inst(einst, ebb, ei, ebb.insts.len());
            }

            // Bottom-tested loop exit/backedge (1 taken branch `j<hop> bb`!)
            match h_rhs_val {
                ValLoc::Reg(hr) => ctx.enc.emit_cmp_rr(h_lhs_reg, hr),
                ValLoc::Imm(imm) => ctx.enc.emit_cmp_reg_imm32(h_lhs_reg, imm as i32),
                _ => unreachable!(),
            }
            ctx.enc
                .emit_jcc_fixup(hop, FixupTarget::Block(func_idx, h_then));
            if next_bb_id != Some(h_else) {
                ctx.enc.emit_jmp_fixup(FixupTarget::Block(func_idx, h_else));
            }
            skip_blocks.insert(then_bb);
            skip_blocks.insert(else_bb);
            continue;
        }

        ctx.emit_term(
            func,
            bb.id,
            &bb.term,
            func_idx,
            next_bb_id,
            fused_cmp,
            &emit_restore_and_ret,
        );
    }
}

impl<'a> EmitCtx<'a> {
    fn emit_inst(&mut self, inst: &Inst, bb: &BasicBlock, inst_idx: usize, inst_count: usize) {
        match inst {
            Inst::ConstInt { dst, val } => {
                if self.cross_block_vregs.contains(dst) {
                    self.enc.emit_mov_r_imm64(Reg::Rax, *val);
                    self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
                } else if let Some(&xmm) = self.xmm_consts.get(val) {
                    self.val_cache.insert(*dst, ValLoc::Xmm(xmm));
                } else {
                    self.val_cache.insert(*dst, ValLoc::Imm(*val));
                }
            }
            Inst::ConstBool { dst, val } => {
                let imm = if *val { 1 } else { 0 };
                if self.cross_block_vregs.contains(dst) {
                    self.enc.emit_mov_r_imm64(Reg::Rax, imm);
                    self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
                } else {
                    self.val_cache.insert(*dst, ValLoc::Imm(imm));
                }
            }
            Inst::ConstStrPtr { dst, str_id } => {
                self.enc.emit_mov_rax_str_fixup(*str_id);
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::AddrOfSlot { dst, slot } => {
                self.enc.emit_lea_rax_rbp(self.slot_disp(*slot));
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::LoadSlot { dst, slot } => {
                if let Some(&xmm) = self.xmm_slots.get(slot) {
                    if self.cross_block_vregs.contains(dst) || self.vreg_disps.contains_key(dst) {
                        self.enc.emit_movq_gpr_xmm(Reg::Rax, xmm);
                        self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
                    } else {
                        self.val_cache.insert(*dst, ValLoc::Xmm(xmm));
                    }
                } else if let Some(&r) = self.slot_regs.get(slot) {
                    if self.cross_block_vregs.contains(dst) || self.vreg_disps.contains_key(dst) {
                        self.enc.emit_mov_rr(Reg::Rax, r);
                        self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
                    } else {
                        self.val_cache.insert(*dst, ValLoc::Reg(r));
                    }
                } else if !self.cross_block_vregs.contains(dst)
                    && !bb.insts[(inst_idx + 1)..inst_count].iter().any(|later| {
                        matches!(later, Inst::StoreSlot { slot: s, .. } if s == slot)
                            || matches!(
                                later,
                                Inst::AddrOfSlot { slot: s, .. } if s == slot
                            )
                            || matches!(
                                later,
                                Inst::Call { .. }
                                    | Inst::Call2 { .. }
                                    | Inst::Call3 { .. }
                                    | Inst::CallIndirect { .. }
                            )
                    })
                {
                    // Reuse the stack slot directly instead of copying slot -> rax -> vreg_disp.
                    self.val_cache
                        .insert(*dst, ValLoc::Stack(self.slot_disp(*slot)));
                } else {
                    self.enc.emit_load_reg_rbp(Reg::Rax, self.slot_disp(*slot));
                    self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
                }
            }
            Inst::StoreSlot { slot, src } => {
                let loc = self.resolve(*src);
                if let Some(&xmm) = self.xmm_slots.get(slot) {
                    self.load_into_xmm(xmm, loc);
                } else if let Some(&r) = self.slot_regs.get(slot) {
                    self.load_into(r, loc);
                } else {
                    self.load_into(Reg::Rax, loc);
                    self.enc.emit_store_rbp_rax(self.slot_disp(*slot));
                }
            }
            Inst::VolatileLoad { dst, ptr, width } => {
                let loc = self.resolve(*ptr);
                self.load_into(Reg::Rcx, loc);
                match *width {
                    1 => self.enc.emit(&[0x0F, 0xB6, 0x01]), // movzx eax, byte ptr [rcx]
                    4 => self.enc.emit(&[0x8B, 0x01]),       // mov eax, dword ptr [rcx]
                    _ => self.enc.emit(&[0x48, 0x8B, 0x01]), // mov rax, qword ptr [rcx]
                }
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::VolatileStore { ptr, src, width } => {
                let ptr_loc = self.resolve(*ptr);
                let src_loc = self.resolve(*src);
                if matches!(ptr_loc, ValLoc::Reg(Reg::Rax)) {
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.load_into(Reg::Rax, src_loc);
                    self.enc.emit_mov_rr(Reg::Rcx, Reg::Rdx);
                } else {
                    self.load_into(Reg::Rax, src_loc);
                    self.load_into(Reg::Rcx, ptr_loc);
                }
                match *width {
                    1 => self.enc.emit(&[0x88, 0x01]),       // mov byte ptr [rcx], al
                    4 => self.enc.emit(&[0x89, 0x01]),       // mov dword ptr [rcx], eax
                    _ => self.enc.emit(&[0x48, 0x89, 0x01]), // mov qword ptr [rcx], rax
                }
            }
            Inst::LoadMem { dst, ptr, offset } => {
                let loc = self.resolve(*ptr);
                self.load_into(Reg::Rax, loc);
                self.enc.emit_load_rax_mem(*offset);
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::StoreMem { ptr, offset, src } => {
                let ptr_loc = self.resolve(*ptr);
                let src_loc = self.resolve(*src);
                self.load_into(Reg::Rax, ptr_loc);
                self.load_into(Reg::Rcx, src_loc);
                self.enc.emit_store_mem_rcx(*offset);
            }
            Inst::LoadMemN {
                dst,
                ptr,
                offset,
                width,
                signed,
                is_f32,
            } => {
                let loc = self.resolve(*ptr);
                self.load_into(Reg::Rcx, loc);
                match (*width, *signed, *is_f32) {
                    (1, false, _) => self.enc.emit(&[0x0F, 0xB6, 0x81]),
                    (1, true, _) => self.enc.emit(&[0x48, 0x0F, 0xBE, 0x81]),
                    (2, false, _) => self.enc.emit(&[0x0F, 0xB7, 0x81]),
                    (2, true, _) => self.enc.emit(&[0x48, 0x0F, 0xBF, 0x81]),
                    (4, _, true) => {
                        self.enc.emit(&[0xF3, 0x0F, 0x10, 0x81]);
                        self.enc.emit_i32(*offset);
                        self.enc.emit(&[0xF3, 0x0F, 0x5A, 0xC0]); // cvtss2sd xmm0, xmm0
                        self.enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                        self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
                        return;
                    }
                    (4, false, false) => self.enc.emit(&[0x8B, 0x81]),
                    (4, true, false) => self.enc.emit(&[0x48, 0x63, 0x81]),
                    _ => self.enc.emit(&[0x48, 0x8B, 0x81]),
                }
                self.enc.emit_i32(*offset);
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::StoreMemN {
                ptr,
                offset,
                src,
                width,
                is_f32,
            } => {
                let ptr_loc = self.resolve(*ptr);
                let src_loc = self.resolve(*src);
                self.load_into(Reg::Rax, src_loc);
                self.load_into(Reg::Rcx, ptr_loc);
                match (*width, *is_f32) {
                    (1, _) => self.enc.emit(&[0x88, 0x81]),
                    (2, _) => self.enc.emit(&[0x66, 0x89, 0x81]),
                    (4, true) => {
                        self.enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                        self.enc.emit(&[0xF2, 0x0F, 0x5A, 0xC0]); // cvtsd2ss xmm0, xmm0
                        self.enc.emit(&[0xF3, 0x0F, 0x11, 0x81]); // movss [rcx+disp32], xmm0
                    }
                    (4, false) => self.enc.emit(&[0x89, 0x81]),
                    _ => self.enc.emit(&[0x48, 0x89, 0x81]),
                }
                self.enc.emit_i32(*offset);
            }
            // Syscalls, I/O, TCP, CLI args, strings, and StrBuf
            Inst::WriteStr { .. }
            | Inst::PrintI64 { .. }
            | Inst::Exit { .. }
            | Inst::SysClose { .. }
            | Inst::SysOpenRead { .. }
            | Inst::SysOpenWrite { .. }
            | Inst::SysWriteFd { .. }
            | Inst::SysReadEcho { .. }
            | Inst::SysTcpListen { .. }
            | Inst::SysTcpConnect { .. }
            | Inst::SysTcpConnectIp { .. }
            | Inst::SysTcpConnectIpNb { .. }
            | Inst::SysUdpExchange { .. }
            | Inst::SysTcpAccept { .. }
            | Inst::SysSetNonblock { .. }
            | Inst::SysPollRead { .. }
            | Inst::SysEpollCreate { .. }
            | Inst::SysEpollCtl { .. }
            | Inst::SysEpollWaitOne { .. }
            | Inst::SysEpollWait { .. }
            | Inst::SysThreadSpawn { .. }
            | Inst::SysThreadJoin { .. }
            | Inst::SysAtomicNew { .. }
            | Inst::SysAtomicLoad { .. }
            | Inst::SysAtomicAdd { .. }
            | Inst::SysAtomicCas { .. }
            | Inst::SysAtomicFree { .. }
            | Inst::SysUnlink { .. }
            | Inst::SysLink { .. }
            | Inst::SysSymlink { .. }
            | Inst::SysRename { .. }
            | Inst::SysChmod { .. }
            | Inst::SysMkdir { .. }
            | Inst::SysRmdir { .. }
            | Inst::SysStat { .. }
            | Inst::SysReaddir { .. }
            | Inst::SysReadByte { .. }
            | Inst::SysSpawn { .. }
            | Inst::SysEnvGet { .. }
            | Inst::SysReadFd { .. }
            | Inst::Argc { .. }
            | Inst::SysTimeNs { .. }
            | Inst::SysTimeWallMs { .. }
            | Inst::SysTrapStop { .. }
            | Inst::SysStopFlag { .. }
            | Inst::SysGetRandom { .. }
            | Inst::SysSleepMs { .. }
            | Inst::ArgAt { .. }
            | Inst::StrEq { .. }
            | Inst::StrByteAt { .. }
            | Inst::PtrReadU8 { .. }
            | Inst::StrSlice { .. }
            | Inst::SBufNew { .. }
            | Inst::SBufPushStr { .. }
            | Inst::SBufPushByte { .. }
            | Inst::SBufClear { .. }
            | Inst::SBufAsStr { .. } => self.emit_sys_or_str(inst, bb, inst_idx, inst_count),
            // Region arenas & Vec
            Inst::RegionEnter { .. }
            | Inst::RegionAlloc { .. }
            | Inst::RegionExit { .. }
            | Inst::VecNew { .. }
            | Inst::VecPush { .. }
            | Inst::VecGet { .. }
            | Inst::VecSet { .. }
            | Inst::LoadIdx { .. }
            | Inst::StoreIdx { .. }
            | Inst::VecSumI64 { .. }
            | Inst::VecSumF64 { .. }
            | Inst::VecCopy { .. }
            | Inst::BoundsCheck { .. }
            | Inst::VecLen { .. }
            | Inst::VecCap { .. }
            | Inst::VecClear { .. }
            | Inst::VecPop { .. } => self.emit_region_or_vec(inst, bb, inst_idx, inst_count),
            // ALU, bitwise, comparisons, floats, casts, and calls
            _ => self.emit_alu_or_call(inst, bb, inst_idx, inst_count),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_term(
        &mut self,
        func: &IrFunc,
        bb_id: BlockId,
        term: &Terminator,
        func_idx: usize,
        next_bb_id: Option<BlockId>,
        fused_cmp: Option<(CmpOp, VReg, VReg, bool)>,
        emit_restore_and_ret: &impl Fn(&mut Encoder),
    ) {
        match term {
            Terminator::Ret(val) => {
                if let Some(v) = val {
                    let loc = self.resolve(*v);
                    self.load_into(Reg::Rax, loc);
                }
                emit_restore_and_ret(self.enc);
            }
            Terminator::Ret2(tag, val) => {
                let tag_loc = self.resolve(*tag);
                let val_loc = self.resolve(*val);
                self.load_into(Reg::Rax, tag_loc);
                self.load_into(Reg::Rdx, val_loc);
                emit_restore_and_ret(self.enc);
            }
            Terminator::Ret3(tag, ptr, len) => {
                let tag_loc = self.resolve(*tag);
                let ptr_loc = self.resolve(*ptr);
                let len_loc = self.resolve(*len);
                // Stage via stack if any register source would be clobbered.
                self.load_into(Reg::Rcx, len_loc);
                self.enc.emit(&[0x51]); // push rcx
                self.load_into(Reg::Rdx, ptr_loc);
                self.enc.emit(&[0x52]); // push rdx
                self.load_into(Reg::Rax, tag_loc);
                self.enc.emit(&[0x5A]); // pop rdx
                self.enc.emit(&[0x59]); // pop rcx
                emit_restore_and_ret(self.enc);
            }
            Terminator::Br(target) => {
                if let Some((op, lhs_reg, rhs_imm_or_reg, exit_bb)) =
                    match_invertible_loop_header(func, self.slot_regs, *target, bb_id)
                {
                    match rhs_imm_or_reg {
                        Ok(imm) => self.enc.emit_cmp_reg_imm32(lhs_reg, imm),
                        Err(r) => self.enc.emit_cmp_rr(lhs_reg, r),
                    }
                    self.enc
                        .emit_jcc_fixup(op, FixupTarget::Block(func_idx, bb_id));
                    if next_bb_id != Some(exit_bb) {
                        self.enc
                            .emit_jmp_fixup(FixupTarget::Block(func_idx, exit_bb));
                    }
                } else if next_bb_id != Some(*target) {
                    self.enc
                        .emit_jmp_fixup(FixupTarget::Block(func_idx, *target));
                }
            }
            Terminator::CondBr {
                cond,
                then_bb,
                else_bb,
            } => {
                if let Some((op, lhs, rhs, is_float)) = fused_cmp {
                    if is_float {
                        // Swap operands for Lt/LtEq so ja/jae (and negated jbe/jb) handle NaN per IEEE-754.
                        let (flhs, frhs, eff_op) = match op {
                            CmpOp::Lt => (rhs, lhs, CmpOp::Gt),
                            CmpOp::LtEq => (rhs, lhs, CmpOp::GtEq),
                            other => (lhs, rhs, other),
                        };
                        let ll = self.resolve(flhs);
                        let rl = self.resolve(frhs);
                        let rhs_xmm = if matches!(rl, ValLoc::Xmm(0)) {
                            self.enc.emit_movsd_xx(1, 0);
                            self.load_into_xmm(0, ll);
                            1
                        } else if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                            self.enc.emit_movq_xmm_gpr(1, Reg::Rax);
                            self.load_into_xmm(0, ll);
                            1
                        } else if let ValLoc::Xmm(rk) = rl {
                            self.load_into_xmm(0, ll);
                            rk
                        } else {
                            self.load_into_xmm(0, ll);
                            self.load_into_xmm(1, rl);
                            1
                        };
                        self.enc.emit_ucomisd_xx(0, rhs_xmm); // ucomisd xmm0, rhs_xmm
                        let emit_fjcc_raw = |enc: &mut Encoder, cc_byte: u8, tgt: FixupTarget| {
                            enc.emit(&[0x0F, cc_byte]);
                            enc.fixups.push(super::Fixup {
                                patch_offset: enc.len(),
                                is_abs64: false,
                                target: tgt,
                            });
                            enc.emit_i32(0);
                        };
                        let emit_fbranch =
                            |enc: &mut Encoder,
                             c: CmpOp,
                             negate: bool,
                             f_idx: usize,
                             b_id: BlockId| {
                                match (c, negate) {
                                    // Gt: true iff CF=0 && ZF=0 (ja); false iff CF=1 || ZF=1 (jbe, catches NaN)
                                    (CmpOp::Gt, false) => {
                                        emit_fjcc_raw(enc, 0x87, FixupTarget::Block(f_idx, b_id))
                                    }
                                    (CmpOp::Gt, true) => {
                                        emit_fjcc_raw(enc, 0x86, FixupTarget::Block(f_idx, b_id))
                                    }
                                    // GtEq: true iff CF=0 (jae); false iff CF=1 (jb, catches NaN)
                                    (CmpOp::GtEq, false) => {
                                        emit_fjcc_raw(enc, 0x83, FixupTarget::Block(f_idx, b_id))
                                    }
                                    (CmpOp::GtEq, true) => {
                                        emit_fjcc_raw(enc, 0x82, FixupTarget::Block(f_idx, b_id))
                                    }
                                    // Eq: true iff ZF=1 && PF=0; false iff ZF=0 || PF=1
                                    (CmpOp::Eq, false) | (CmpOp::NotEq, true) => {
                                        enc.emit(&[0x7A, 0x06]); // jp +6 (skip je rel32 on NaN)
                                        emit_fjcc_raw(enc, 0x84, FixupTarget::Block(f_idx, b_id)); // je tgt
                                    }
                                    // NotEq: true iff ZF=0 || PF=1; false iff ZF=1 && PF=0
                                    (CmpOp::NotEq, false) | (CmpOp::Eq, true) => {
                                        emit_fjcc_raw(enc, 0x8A, FixupTarget::Block(f_idx, b_id)); // jp tgt (NaN)
                                        emit_fjcc_raw(enc, 0x85, FixupTarget::Block(f_idx, b_id)); // jne tgt
                                    }
                                    (CmpOp::Lt | CmpOp::LtEq, _) => unreachable!(),
                                }
                            };
                        if next_bb_id == Some(*then_bb) {
                            emit_fbranch(self.enc, eff_op, true, func_idx, *else_bb);
                        } else if next_bb_id == Some(*else_bb) {
                            emit_fbranch(self.enc, eff_op, false, func_idx, *then_bb);
                        } else {
                            emit_fbranch(self.enc, eff_op, false, func_idx, *then_bb);
                            self.enc
                                .emit_jmp_fixup(FixupTarget::Block(func_idx, *else_bb));
                        }
                    } else {
                        let ll = self.resolve(lhs);
                        let rl = self.resolve(rhs);
                        let lhs_reg = match ll {
                            ValLoc::Reg(r) => r,
                            other => {
                                self.load_into(Reg::Rax, other);
                                Reg::Rax
                            }
                        };
                        match rl {
                            ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                                self.enc.emit_cmp_reg_imm32(lhs_reg, imm as i32);
                            }
                            ValLoc::Reg(r) => self.enc.emit_cmp_rr(lhs_reg, r),
                            other => {
                                self.load_into(Reg::Rcx, other);
                                self.enc.emit_cmp_rr(lhs_reg, Reg::Rcx);
                            }
                        }
                        if next_bb_id == Some(*then_bb) {
                            self.enc.emit_jcc_fixup(
                                invert_cmp(op),
                                FixupTarget::Block(func_idx, *else_bb),
                            );
                        } else if next_bb_id == Some(*else_bb) {
                            self.enc
                                .emit_jcc_fixup(op, FixupTarget::Block(func_idx, *then_bb));
                        } else {
                            self.enc
                                .emit_jcc_fixup(op, FixupTarget::Block(func_idx, *then_bb));
                            self.enc
                                .emit_jmp_fixup(FixupTarget::Block(func_idx, *else_bb));
                        }
                    }
                } else {
                    let loc = self.resolve(*cond);
                    self.load_into(Reg::Rax, loc);
                    self.enc.emit_test_rax_rax();
                    self.enc
                        .emit_je_fixup(FixupTarget::Block(func_idx, *else_bb));
                    if next_bb_id != Some(*then_bb) {
                        self.enc
                            .emit_jmp_fixup(FixupTarget::Block(func_idx, *then_bb));
                    }
                }
            }
            Terminator::Trap(kind) => {
                let reason = match kind {
                    TrapKind::Overflow => "integer overflow",
                    TrapKind::DivByZero => "division by zero",
                    TrapKind::Contract => "contract failure",
                };
                let tgt = self.trap_fixup(reason);
                self.enc.emit(&[0xE9]); // jmp rel32 to trap stub
                let patch_offset = self.enc.len();
                self.enc.emit_i32(0);
                self.enc.fixups.push(super::Fixup {
                    patch_offset,
                    is_abs64: false,
                    target: tgt,
                });
            }
            Terminator::Unreachable => {
                let tgt = self.trap_fixup("unreachable");
                self.enc.emit(&[0xE9]); // jmp rel32 to trap stub
                let patch_offset = self.enc.len();
                self.enc.emit_i32(0);
                self.enc.fixups.push(super::Fixup {
                    patch_offset,
                    is_abs64: false,
                    target: tgt,
                });
            }
        }
    }
}

fn compute_vreg_spills(
    func: &IrFunc,
    slot_regs: &HashMap<SlotId, Reg>,
    xmm_slots: &HashMap<SlotId, u8>,
    vreg_regs: &HashMap<VReg, Reg>,
    vreg_uses: &HashMap<VReg, usize>,
    cross_block_vregs: &HashSet<VReg>,
    total_words: &mut usize,
) -> (HashMap<VReg, i32>, bool) {
    let mut vreg_disps: HashMap<VReg, i32> = HashMap::new();
    let mut needs_vreg_spills = false;
    let mut always_spill: HashSet<VReg> = HashSet::new();
    let mut cached_only: HashSet<VReg> = HashSet::new();

    for bb in &func.blocks {
        let fused_cmp_dst: Option<VReg> = match (&bb.term, bb.insts.last()) {
            (Terminator::CondBr { cond, .. }, Some(Inst::Cmp { dst, .. }))
            | (Terminator::CondBr { cond, .. }, Some(Inst::FCmp { dst, .. }))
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

        // Precompute last use index of each VReg in this block in O(B) instead of O(B^2).
        let mut last_use_in_bb: HashMap<VReg, usize> = HashMap::new();
        for (j, later) in bb.insts.iter().enumerate() {
            later.for_each_use(|u| {
                last_use_in_bb.insert(u, j);
            });
        }
        bb.term.for_each_use(|u| {
            last_use_in_bb.insert(u, bb.insts.len());
        });

        for (inst_idx, inst) in bb.insts[..inst_count].iter().enumerate() {
            let is_reg_forwarded = |d: VReg| -> bool {
                is_used_only_next(
                    d,
                    bb,
                    inst_idx,
                    inst_count,
                    slot_regs,
                    vreg_uses,
                    cross_block_vregs,
                )
            };
            match inst {
                Inst::ConstInt { dst, .. } | Inst::ConstBool { dst, .. } => {
                    cached_only.insert(*dst);
                }
                Inst::LoadSlot { dst, slot }
                    if (slot_regs.contains_key(slot) || xmm_slots.contains_key(slot)) && {
                        let start = inst_idx + 1;
                        let end = last_use_in_bb
                            .get(dst)
                            .copied()
                            .unwrap_or(inst_idx)
                            .min(bb.insts.len());
                        start >= end
                            || !bb.insts[start..end]
                                .iter()
                                .any(|i| matches!(i, Inst::StoreSlot { slot: s, .. } if s == slot))
                    } =>
                {
                    cached_only.insert(*dst);
                }
                Inst::Add { dst, .. }
                | Inst::Sub { dst, .. }
                | Inst::Mul { dst, .. }
                | Inst::Div { dst, .. }
                | Inst::Rem { dst, .. }
                | Inst::UDiv { dst, .. }
                | Inst::URem { dst, .. }
                | Inst::BitAnd { dst, .. }
                | Inst::BitOr { dst, .. }
                | Inst::BitXor { dst, .. }
                | Inst::Shl { dst, .. }
                | Inst::Shr { dst, .. }
                | Inst::UShr { dst, .. }
                | Inst::RotR32 { dst, .. }
                | Inst::FNeg { dst, .. }
                | Inst::FAdd { dst, .. }
                | Inst::FSub { dst, .. }
                | Inst::FMul { dst, .. }
                | Inst::FDiv { dst, .. }
                | Inst::Cast { dst, .. }
                | Inst::VecGet { dst, .. }
                | Inst::LoadIdx { dst, .. }
                | Inst::VecSumI64 { dst, .. }
                | Inst::VecSumF64 { dst, .. }
                | Inst::Call { dst: Some(dst), .. }
                | Inst::CallIndirect { dst: Some(dst), .. }
                | Inst::Argc { dst }
                | Inst::SysTimeNs { dst }
                | Inst::SysTimeWallMs { dst }
                | Inst::SysTrapStop { dst }
                | Inst::SysStopFlag { dst }
                | Inst::SysAtomicLoad { dst, .. }
                | Inst::SysAtomicAdd { dst, .. }
                | Inst::SysAtomicCas { dst, .. }
                | Inst::SysAtomicFree { dst, .. }
                | Inst::SysGetRandom { dst }
                | Inst::SysSleepMs { dst, .. }
                | Inst::StrEq { dst, .. }
                | Inst::StrByteAt { dst, .. }
                | Inst::PtrReadU8 { dst, .. }
                    if is_reg_forwarded(*dst) =>
                {
                    cached_only.insert(*dst);
                }
                Inst::ConstStrPtr { dst, .. }
                | Inst::FuncAddr { dst, .. }
                | Inst::AddrOfSlot { dst, .. }
                | Inst::LoadMem { dst, .. }
                | Inst::LoadMemN { dst, .. }
                | Inst::VolatileLoad { dst, .. }
                | Inst::WriteStr { dst, .. }
                | Inst::PrintI64 { dst, .. }
                | Inst::SysClose { dst, .. }
                | Inst::RegionAlloc { dst, .. }
                | Inst::VecNew { dst, .. }
                | Inst::SBufNew { dst, .. }
                | Inst::VecLen { dst, .. }
                | Inst::VecCap { dst, .. }
                | Inst::VecPop { dst, .. }
                | Inst::Cmp { dst, .. }
                | Inst::UCmp { dst, .. }
                | Inst::FCmp { dst, .. } => {
                    always_spill.insert(*dst);
                }
                Inst::Call3 {
                    dst_tag,
                    dst_ptr,
                    dst_len,
                    ..
                }
                | Inst::SysEnvGet {
                    dst_tag,
                    dst_ptr,
                    dst_len,
                    ..
                } => {
                    always_spill.insert(*dst_tag);
                    always_spill.insert(*dst_ptr);
                    always_spill.insert(*dst_len);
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
                | Inst::SysSetNonblock {
                    dst_tag, dst_val, ..
                }
                | Inst::SysPollRead {
                    dst_tag, dst_val, ..
                }
                | Inst::SysEpollCreate {
                    dst_tag, dst_val, ..
                }
                | Inst::SysEpollCtl {
                    dst_tag, dst_val, ..
                }
                | Inst::SysEpollWaitOne {
                    dst_tag, dst_val, ..
                }
                | Inst::SysEpollWait {
                    dst_tag, dst_val, ..
                }
                | Inst::SysThreadSpawn {
                    dst_tag, dst_val, ..
                }
                | Inst::SysThreadJoin {
                    dst_tag, dst_val, ..
                }
                | Inst::SysAtomicNew {
                    dst_tag, dst_val, ..
                }
                | Inst::SysUnlink {
                    dst_tag, dst_val, ..
                }
                | Inst::SysLink {
                    dst_tag, dst_val, ..
                }
                | Inst::SysSymlink {
                    dst_tag, dst_val, ..
                }
                | Inst::SysRename {
                    dst_tag, dst_val, ..
                }
                | Inst::SysChmod {
                    dst_tag, dst_val, ..
                }
                | Inst::SysMkdir {
                    dst_tag, dst_val, ..
                }
                | Inst::SysRmdir {
                    dst_tag, dst_val, ..
                }
                | Inst::SysStat {
                    dst_tag, dst_val, ..
                }
                | Inst::SysReaddir {
                    dst_tag, dst_val, ..
                }
                | Inst::SysReadByte {
                    dst_tag, dst_val, ..
                }
                | Inst::SysSpawn {
                    dst_tag, dst_val, ..
                }
                | Inst::SysTcpConnect {
                    dst_tag, dst_val, ..
                }
                | Inst::SysTcpConnectIp {
                    dst_tag, dst_val, ..
                }
                | Inst::SysTcpConnectIpNb {
                    dst_tag, dst_val, ..
                }
                | Inst::SysUdpExchange {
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
            *total_words += 1;
            vreg_disps.insert(v, -(*total_words as i32 * 8));
        }
    }

    (vreg_disps, needs_vreg_spills)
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

/// Check if `hdr_id` is a pure single-comparison loop header that enters `body_id` on true
/// and exits to `else_bb` on false, using only promoted GPR slots and `i32` constants.
/// Returns `(cmp_op, lhs_reg, Ok(imm32) | Err(rhs_reg), exit_bb)`.
fn match_invertible_loop_header(
    func: &IrFunc,
    slot_regs: &HashMap<SlotId, Reg>,
    hdr_id: BlockId,
    body_id: BlockId,
) -> Option<(CmpOp, Reg, Result<i32, Reg>, BlockId)> {
    if hdr_id == body_id {
        return None;
    }
    let hdr = func.blocks.iter().find(|b| b.id == hdr_id)?;
    let Terminator::CondBr {
        cond,
        then_bb,
        else_bb,
    } = hdr.term
    else {
        return None;
    };
    if then_bb != body_id || else_bb == body_id {
        return None;
    }
    let Some(Inst::Cmp { dst, op, lhs, rhs }) = hdr.insts.last() else {
        return None;
    };
    if *dst != cond {
        return None;
    }
    let mut vals: HashMap<VReg, Result<i32, Reg>> = HashMap::new();
    for inst in &hdr.insts[..hdr.insts.len() - 1] {
        match *inst {
            Inst::LoadSlot { dst, slot } => {
                let &r = slot_regs.get(&slot)?;
                vals.insert(dst, Err(r));
            }
            Inst::ConstInt { dst, val } => {
                let imm = fits_i32(val)?;
                vals.insert(dst, Ok(imm));
            }
            _ => return None,
        }
    }
    let Err(lhs_reg) = *vals.get(lhs)? else {
        return None;
    };
    let rhs_val = *vals.get(rhs)?;
    Some((*op, lhs_reg, rhs_val, else_bb))
}

/// True if any block `b` branches back to a header that loops into `bb_id`.
fn is_loop_body_block(func: &IrFunc, slot_regs: &HashMap<SlotId, Reg>, bb_id: BlockId) -> bool {
    let Some(bb) = func.blocks.iter().find(|b| b.id == bb_id) else {
        return false;
    };
    matches!(bb.term, Terminator::Br(target) if match_invertible_loop_header(func, slot_regs, target, bb_id).is_some())
}
