mod alu;
mod mem;
mod sys;

use std::collections::{HashMap, HashSet};

use crate::diag::Diagnostic;
use crate::ir::*;

use super::encoder::{Encoder, Reg};
use super::regalloc::{allocate_slot_regs, linear_scan_vregs};
use super::{ARG_REGS, FixupTarget, SysAbi};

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
}

impl<'a> EmitCtx<'a> {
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
        ) {
            self.val_cache.insert(dst, ValLoc::Reg(Reg::Rax));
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
            Inst::LoadSlot { slot, .. } if slot_regs.contains_key(slot) => ni += 1,
            _ => break,
        }
    }
    if ni == inst_count {
        if let Some(last) = bb.insts.get(inst_count) {
            match last {
                Inst::Cmp { lhs, rhs, .. } | Inst::FCmp { lhs, rhs, .. } => {
                    return *lhs == d && *rhs != d;
                }
                _ => {}
            }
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
        _ => false,
    }
}

pub(super) fn fits_i32(v: i64) -> Option<i32> {
    i32::try_from(v).ok()
}

pub(super) fn compile_func(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    abi: SysAbi,
    extern_syms: &HashSet<String>,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
    _diags: &mut Vec<Diagnostic>,
    use_region_cache: bool,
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
    let xmm_slots: HashMap<SlotId, u8> = if !has_call {
        let xs = allocate_xmm_slots(func);
        for s in xs.keys() {
            slot_regs.remove(s);
        }
        xs
    } else {
        HashMap::new()
    };
    let xmm_consts: HashMap<i64, u8> = if !has_call {
        let next_xmm = xmm_slots.values().copied().max().map_or(2, |m| m + 1);
        allocate_xmm_consts(func, next_xmm)
    } else {
        HashMap::new()
    };

    // Count global vreg uses and detect cross-block vregs (must be spilled to stack slot).
    let (vreg_uses, cross_block_vregs) = crate::backend::regalloc::compute_vreg_liveness(func);

    // Run linear-scan VReg allocation on remaining callee-saved registers.
    let (vreg_regs, vreg_callee_used) =
        linear_scan_vregs(func, &cross_block_vregs, &vreg_uses, &free_callee_regs);
    used_callee_regs.extend(vreg_callee_used);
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
    };

    for (bb_pos, bb) in func.blocks.iter().enumerate() {
        if skip_blocks.contains(&bb.id) {
            continue;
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

        for (inst_idx, inst) in bb.insts[..inst_count].iter().enumerate() {
            ctx.emit_inst(inst, bb, inst_idx, inst_count);
        }

        ctx.emit_term(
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
                    if self.cross_block_vregs.contains(dst) {
                        self.enc.emit_movq_gpr_xmm(Reg::Rax, xmm);
                        self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
                    } else {
                        self.val_cache.insert(*dst, ValLoc::Xmm(xmm));
                    }
                } else if let Some(&r) = self.slot_regs.get(slot) {
                    if self.cross_block_vregs.contains(dst) {
                        self.enc.emit_mov_rr(Reg::Rax, r);
                        self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
                    } else {
                        self.val_cache.insert(*dst, ValLoc::Reg(r));
                    }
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
            | Inst::SysMkdir { .. }
            | Inst::SysStat { .. }
            | Inst::SysReaddir { .. }
            | Inst::SysReadByte { .. }
            | Inst::SysSpawn { .. }
            | Inst::SysEnvGet { .. }
            | Inst::SysReadFd { .. }
            | Inst::Argc { .. }
            | Inst::SysTimeNs { .. }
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
            | Inst::BoundsCheck { .. }
            | Inst::VecLen { .. }
            | Inst::VecCap { .. }
            | Inst::VecClear { .. }
            | Inst::VecPop { .. } => self.emit_region_or_vec(inst, bb, inst_idx, inst_count),
            // ALU, bitwise, comparisons, floats, casts, and calls
            _ => self.emit_alu_or_call(inst, bb, inst_idx, inst_count),
        }
    }

    fn emit_term(
        &mut self,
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
                if next_bb_id != Some(*target) {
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
                        let ll = self.resolve(lhs);
                        let rl = self.resolve(rhs);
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
                        let cc = |c: CmpOp| match c {
                            CmpOp::Eq => 0x84,
                            CmpOp::NotEq => 0x85,
                            CmpOp::Lt => 0x82,
                            CmpOp::LtEq => 0x86,
                            CmpOp::Gt => 0x87,
                            CmpOp::GtEq => 0x83,
                        };
                        let emit_fjcc = |enc: &mut Encoder, c: CmpOp, tgt: FixupTarget| {
                            enc.emit(&[0x0F, cc(c)]);
                            enc.fixups.push(super::Fixup {
                                patch_offset: enc.len(),
                                is_abs64: false,
                                target: tgt,
                            });
                            enc.emit_i32(0);
                        };
                        if next_bb_id == Some(*then_bb) {
                            emit_fjcc(
                                self.enc,
                                invert_cmp(op),
                                FixupTarget::Block(func_idx, *else_bb),
                            );
                        } else if next_bb_id == Some(*else_bb) {
                            emit_fjcc(self.enc, op, FixupTarget::Block(func_idx, *then_bb));
                        } else {
                            emit_fjcc(self.enc, op, FixupTarget::Block(func_idx, *then_bb));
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
            Terminator::Trap(_) | Terminator::Unreachable => {
                self.enc.emit_ud2();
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
                | Inst::Call { dst: Some(dst), .. }
                | Inst::CallIndirect { dst: Some(dst), .. }
                | Inst::Argc { dst }
                | Inst::SysTimeNs { dst }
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
                | Inst::SysMkdir {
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

fn func_has_call(func: &IrFunc) -> bool {
    func.blocks.iter().any(|bb| {
        bb.insts.iter().any(|inst| {
            matches!(
                inst,
                Inst::Call { .. }
                    | Inst::Call2 { .. }
                    | Inst::Call3 { .. }
                    | Inst::CallIndirect { .. }
                    | Inst::PrintI64 { .. }
                    | Inst::SysReadEcho { .. }
                    | Inst::SysOpenRead { .. }
                    | Inst::SysOpenWrite { .. }
                    | Inst::SysUnlink { .. }
                    | Inst::SysMkdir { .. }
                    | Inst::SysStat { .. }
                    | Inst::SysReaddir { .. }
                    | Inst::SysSpawn { .. }
                    | Inst::SysThreadSpawn { .. }
                    | Inst::SysThreadJoin { .. }
                    | Inst::SysEnvGet { .. }
                    | Inst::StrEq { .. }
                    | Inst::SysTcpListen { .. }
                    | Inst::SysTcpConnect { .. }
                    | Inst::SysTcpConnectIp { .. }
                    | Inst::SysUdpExchange { .. }
                    | Inst::RegionEnter { .. }
                    | Inst::RegionExit { .. }
                    | Inst::RegionAlloc { .. }
                    | Inst::SBufNew { .. }
                    | Inst::SBufPushStr { .. }
                    | Inst::SBufPushByte { .. }
                    | Inst::SBufClear { .. }
                    | Inst::VecNew { .. }
                    | Inst::VecPush { .. }
            )
        })
    })
}

enum ShrinkRet {
    Param(usize),
    Imm(i64),
}

fn emit_shrink_wrap_fast_path(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
    skip_blocks: &mut HashSet<BlockId>,
) {
    let Some((cmp_param_idx, cmp_op, cmp_imm, ret_val, then_bb, _slow_bb)) =
        detect_shrink_wrap(func, cross_block_vregs)
    else {
        return;
    };
    let param_reg = ARG_REGS[cmp_param_idx];
    enc.emit_cmp_reg_imm32(param_reg, cmp_imm);
    let jcc_opcode = match invert_cmp(cmp_op) {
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
        ShrinkRet::Param(ridx) => enc.emit_mov_rr(Reg::Rax, ARG_REGS[ridx]),
        ShrinkRet::Imm(c) => enc.emit_mov_r_imm64(Reg::Rax, c),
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
}

/// Detect a branchless abs pattern: `if x < 0 { x = -x }` where `then_bb` jumps to `else_bb`.
#[allow(clippy::too_many_arguments)]
fn detect_abs_diamond(
    func: &IrFunc,
    bb: &BasicBlock,
    inst_count: usize,
    op: CmpOp,
    lhs: VReg,
    rhs: VReg,
    then_bb: BlockId,
    else_bb: BlockId,
) -> Option<SlotId> {
    if !matches!(op, CmpOp::Lt | CmpOp::LtEq) || then_bb == else_bb {
        return None;
    }
    // Verify `rhs` is constant 0 in `bb`.
    let rhs_is_zero = bb.insts[..inst_count]
        .iter()
        .any(|i| matches!(*i, Inst::ConstInt { dst, val: 0 } if dst == rhs));
    if !rhs_is_zero {
        return None;
    }
    // `lhs` must originate from a `LoadSlot` or `StoreSlot` of `slot` in `bb` (no later store).
    let mut def_slot: Option<SlotId> = None;
    for inst in &bb.insts[..inst_count] {
        match *inst {
            Inst::LoadSlot { dst, slot } if dst == lhs => def_slot = Some(slot),
            Inst::StoreSlot { slot, src } if src == lhs => def_slot = Some(slot),
            _ => {}
        }
    }
    let slot = def_slot?;
    // Ensure `then_bb` has only 1 predecessor (from `bb`).
    let mut then_preds = 0usize;
    for b in &func.blocks {
        match b.term {
            Terminator::Br(t) if t == then_bb => then_preds += 1,
            Terminator::CondBr {
                then_bb: tb,
                else_bb: eb,
                ..
            } if tb == then_bb || eb == then_bb => then_preds += 1,
            _ => {}
        }
    }
    if then_preds != 1 {
        return None;
    }
    let tb = func.blocks.iter().find(|b| b.id == then_bb)?;
    if !matches!(tb.term, Terminator::Br(j) if j == else_bb) {
        return None;
    }
    // Check `tb.insts` is purely `slot = -slot`.
    let mut loaded: HashSet<VReg> = HashSet::new();
    let mut negated: HashSet<VReg> = HashSet::new();
    let mut stored = false;
    for inst in &tb.insts {
        match *inst {
            Inst::LoadSlot { dst, slot: s } if s == slot => {
                loaded.insert(dst);
            }
            Inst::Neg { dst, src } if loaded.contains(&src) => {
                negated.insert(dst);
            }
            Inst::StoreSlot { slot: s, src } if s == slot && negated.contains(&src) => {
                stored = true;
            }
            _ => return None,
        }
    }
    if stored { Some(slot) } else { None }
}

/// Detect a branchless parity step diamond:
/// `if (s & 1) == 0 { s = s / 2 } else { s = s * 3 + 1 }` (or inverted with `!= 0`).
#[allow(clippy::too_many_arguments)]
fn detect_parity_step_diamond(
    func: &IrFunc,
    slot_regs: &HashMap<SlotId, Reg>,
    bb: &BasicBlock,
    inst_count: usize,
    op: CmpOp,
    lhs: VReg,
    rhs: VReg,
    then_bb: BlockId,
    else_bb: BlockId,
) -> Option<(Reg, BlockId)> {
    if !matches!(op, CmpOp::Eq | CmpOp::NotEq) || then_bb == else_bb {
        return None;
    }
    // Check `bb.insts[..inst_count]` produces `lhs = slot & 1` and `rhs = 0`.
    let mut consts: HashMap<VReg, i64> = HashMap::new();
    let mut loaded_slot: HashMap<VReg, SlotId> = HashMap::new();
    let mut bitand1_slot: HashMap<VReg, SlotId> = HashMap::new();
    for inst in &bb.insts[..inst_count] {
        match *inst {
            Inst::ConstInt { dst, val } => {
                consts.insert(dst, val);
            }
            Inst::LoadSlot { dst, slot } => {
                loaded_slot.insert(dst, slot);
            }
            Inst::BitAnd {
                dst,
                lhs: a,
                rhs: b,
            } => {
                if consts.get(&b) == Some(&1)
                    && let Some(&s) = loaded_slot.get(&a)
                {
                    bitand1_slot.insert(dst, s);
                } else if consts.get(&a) == Some(&1)
                    && let Some(&s) = loaded_slot.get(&b)
                {
                    bitand1_slot.insert(dst, s);
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let slot = if consts.get(&rhs) == Some(&0) {
        *bitand1_slot.get(&lhs)?
    } else if consts.get(&lhs) == Some(&0) {
        *bitand1_slot.get(&rhs)?
    } else {
        return None;
    };
    let sr = *slot_regs.get(&slot)?;

    // Ensure `then_bb` and `else_bb` are only entered from `bb`.
    let (mut then_preds, mut else_preds) = (0usize, 0usize);
    for b in &func.blocks {
        match b.term {
            Terminator::Br(t) => {
                if t == then_bb {
                    then_preds += 1;
                }
                if t == else_bb {
                    else_preds += 1;
                }
            }
            Terminator::CondBr {
                then_bb: tb,
                else_bb: eb,
                ..
            } => {
                if tb == then_bb || eb == then_bb {
                    then_preds += 1;
                }
                if tb == else_bb || eb == else_bb {
                    else_preds += 1;
                }
            }
            _ => {}
        }
    }
    if then_preds != 1 || else_preds != 1 {
        return None;
    }

    let (even_id, odd_id) = if op == CmpOp::Eq {
        (then_bb, else_bb)
    } else {
        (else_bb, then_bb)
    };
    let even_bb = func.blocks.iter().find(|b| b.id == even_id)?;
    let odd_bb = func.blocks.iter().find(|b| b.id == odd_id)?;
    let join_bb = match (&even_bb.term, &odd_bb.term) {
        (Terminator::Br(j1), Terminator::Br(j2)) if j1 == j2 => *j1,
        _ => return None,
    };

    // Match `even_bb`: `slot = slot / 2`.
    let is_div2 = |b: &BasicBlock, s: SlotId| -> bool {
        let mut c: HashMap<VReg, i64> = HashMap::new();
        let mut ls: HashMap<VReg, SlotId> = HashMap::new();
        let mut div2: HashMap<VReg, SlotId> = HashMap::new();
        let mut stored = false;
        for inst in &b.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    c.insert(dst, val);
                }
                Inst::LoadSlot { dst, slot } => {
                    ls.insert(dst, slot);
                }
                Inst::Div { dst, lhs, rhs }
                    if c.get(&rhs) == Some(&2) && ls.get(&lhs) == Some(&s) =>
                {
                    div2.insert(dst, s);
                }
                Inst::StoreSlot { slot, src } if slot == s && div2.get(&src) == Some(&s) => {
                    stored = true;
                }
                _ => return false,
            }
        }
        stored
    };

    // Match `odd_bb`: `slot = slot * 3 + 1` (with `check_overflow: false`).
    let is_3x1 = |b: &BasicBlock, s: SlotId| -> bool {
        let mut c: HashMap<VReg, i64> = HashMap::new();
        let mut ls: HashMap<VReg, SlotId> = HashMap::new();
        let mut mul3: HashMap<VReg, SlotId> = HashMap::new();
        let mut add1: HashMap<VReg, SlotId> = HashMap::new();
        let mut stored = false;
        for inst in &b.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    c.insert(dst, val);
                }
                Inst::LoadSlot { dst, slot } => {
                    ls.insert(dst, slot);
                }
                Inst::Mul {
                    dst,
                    lhs,
                    rhs,
                    check_overflow: false,
                } if (c.get(&rhs) == Some(&3) && ls.get(&lhs) == Some(&s))
                    || (c.get(&lhs) == Some(&3) && ls.get(&rhs) == Some(&s)) =>
                {
                    mul3.insert(dst, s);
                }
                Inst::Add {
                    dst,
                    lhs,
                    rhs,
                    check_overflow: false,
                } if (c.get(&rhs) == Some(&1) && mul3.get(&lhs) == Some(&s))
                    || (c.get(&lhs) == Some(&1) && mul3.get(&rhs) == Some(&s)) =>
                {
                    add1.insert(dst, s);
                }
                Inst::StoreSlot { slot, src } if slot == s && add1.get(&src) == Some(&s) => {
                    stored = true;
                }
                _ => return false,
            }
        }
        stored
    };

    if is_div2(even_bb, slot) && is_3x1(odd_bb, slot) {
        Some((sr, join_bb))
    } else {
        None
    }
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

/// Promote up to 14 non-address-taken 1-word float-only slots into `xmm2..xmm15`
/// inside leaf functions (no calls, so caller-saved XMM registers stay live).
fn allocate_xmm_slots(func: &IrFunc) -> HashMap<SlotId, u8> {
    let n = func.slot_words.len();
    let mut eligible: Vec<bool> = func.slot_words.iter().map(|&w| w == 1).collect();
    let mut seen_fp: Vec<bool> = vec![false; n];
    let mut fp_vregs: HashSet<VReg> = HashSet::new();

    // Mark slots whose address is taken as ineligible.
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::AddrOfSlot { slot, .. } = inst {
                eligible[slot.0 as usize] = false;
            }
            match inst {
                Inst::FAdd { dst, .. }
                | Inst::FSub { dst, .. }
                | Inst::FMul { dst, .. }
                | Inst::FDiv { dst, .. }
                | Inst::FNeg { dst, .. } => {
                    fp_vregs.insert(*dst);
                }
                _ => {}
            }
        }
    }

    // Track VRegs loaded from each slot; promote only if every use is an FP op
    // and every store is an FP result (or zero float constant).
    let mut vreg_origin: HashMap<VReg, SlotId> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::LoadSlot { dst, slot } = inst {
                vreg_origin.insert(*dst, *slot);
            }
        }
    }

    for bb in &func.blocks {
        for inst in &bb.insts {
            match inst {
                Inst::FAdd { lhs, rhs, .. }
                | Inst::FSub { lhs, rhs, .. }
                | Inst::FMul { lhs, rhs, .. }
                | Inst::FDiv { lhs, rhs, .. }
                | Inst::FCmp { lhs, rhs, .. } => {
                    if let Some(&s) = vreg_origin.get(lhs) {
                        seen_fp[s.0 as usize] = true;
                    }
                    if let Some(&s) = vreg_origin.get(rhs) {
                        seen_fp[s.0 as usize] = true;
                    }
                }
                Inst::FNeg { src, .. } => {
                    if let Some(&s) = vreg_origin.get(src) {
                        seen_fp[s.0 as usize] = true;
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    if fp_vregs.contains(src) {
                        seen_fp[slot.0 as usize] = true;
                    }
                }
                Inst::LoadSlot { .. } | Inst::ConstInt { .. } | Inst::ConstBool { .. } => {}
                other => {
                    other.for_each_use(|u| {
                        if let Some(&s) = vreg_origin.get(&u) {
                            eligible[s.0 as usize] = false;
                        }
                    });
                }
            }
        }
        bb.term.for_each_use(|u| {
            if let Some(&s) = vreg_origin.get(&u) {
                eligible[s.0 as usize] = false;
            }
        });
    }

    let mut map: HashMap<SlotId, u8> = HashMap::new();
    let mut next_xmm: u8 = 2; // xmm0, xmm1 are scratch registers
    for i in 0..n {
        if eligible[i] && seen_fp[i] && next_xmm <= 15 {
            map.insert(SlotId(i as u32), next_xmm);
            next_xmm += 1;
        }
    }
    map
}

fn func_has_div_rem(func: &IrFunc) -> bool {
    func.blocks.iter().any(|bb| {
        bb.insts
            .iter()
            .any(|inst| matches!(inst, Inst::Div { .. } | Inst::Rem { .. }))
    })
}

/// Promote up to 2 unallocated 1-word non-address-taken slots in non-leaf functions
/// into `r10`/`r11` if every block between their first and last use is call/syscall-free.
fn promote_call_free_slots_to_r10_r11(func: &IrFunc, slot_regs: &mut HashMap<SlotId, Reg>) {
    let mut pinned: HashSet<SlotId> = HashSet::new();
    // Function parameters are implicitly written at block 0 (entry) before any LoadSlot.
    for &(_, pslot) in &func.params {
        pinned.insert(pslot);
    }
    let mut first_use: HashMap<SlotId, usize> = HashMap::new();
    let mut last_use: HashMap<SlotId, usize> = HashMap::new();
    let mut use_count: HashMap<SlotId, usize> = HashMap::new();
    let mut block_has_clobber: Vec<bool> = Vec::with_capacity(func.blocks.len());

    for (pos, bb) in func.blocks.iter().enumerate() {
        let mut clobbers = false;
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
                    clobbers = true;
                }
                Inst::LoadSlot { slot, .. } | Inst::StoreSlot { slot, .. } => {
                    first_use.entry(*slot).or_insert(pos);
                    last_use.insert(*slot, pos);
                    *use_count.entry(*slot).or_insert(0) += 1;
                }
                Inst::Call { .. }
                | Inst::Call2 { .. }
                | Inst::Call3 { .. }
                | Inst::CallIndirect { .. }
                | Inst::PrintI64 { .. }
                | Inst::WriteStr { .. }
                | Inst::Exit { .. }
                | Inst::VecPush { .. }
                | Inst::SBufPushStr { .. }
                | Inst::SBufPushByte { .. }
                | Inst::StrEq { .. } => {
                    clobbers = true;
                }
                other => {
                    if !matches!(
                        other,
                        Inst::ConstInt { .. }
                            | Inst::ConstBool { .. }
                            | Inst::ConstStrPtr { .. }
                            | Inst::LoadMem { .. }
                            | Inst::StoreMem { .. }
                            | Inst::Neg { .. }
                            | Inst::Not { .. }
                            | Inst::Add { .. }
                            | Inst::Sub { .. }
                            | Inst::Mul { .. }
                            | Inst::Div { .. }
                            | Inst::Rem { .. }
                            | Inst::BitAnd { .. }
                            | Inst::BitOr { .. }
                            | Inst::BitXor { .. }
                            | Inst::Shl { .. }
                            | Inst::Shr { .. }
                            | Inst::UShr { .. }
                            | Inst::RotR32 { .. }
                            | Inst::Cmp { .. }
                            | Inst::Cast { .. }
                            | Inst::FNeg { .. }
                            | Inst::FAdd { .. }
                            | Inst::FSub { .. }
                            | Inst::FMul { .. }
                            | Inst::FDiv { .. }
                            | Inst::FCmp { .. }
                            | Inst::VecGet { .. }
                            | Inst::VecSet { .. }
                            | Inst::LoadIdx { .. }
                            | Inst::StoreIdx { .. }
                            | Inst::BoundsCheck { .. }
                            | Inst::VecLen { .. }
                            | Inst::VecCap { .. }
                            | Inst::VecClear { .. }
                    ) {
                        clobbers = true;
                    }
                }
            }
        }
        block_has_clobber.push(clobbers);
    }

    let mut cands: Vec<(SlotId, usize)> = func
        .slot_words
        .iter()
        .enumerate()
        .filter_map(|(i, &w)| {
            let sid = SlotId(i as u32);
            if w != 1 || pinned.contains(&sid) || slot_regs.contains_key(&sid) {
                return None;
            }
            let (&lo, &hi) = (first_use.get(&sid)?, last_use.get(&sid)?);
            if lo > hi || block_has_clobber[lo..=hi].iter().any(|&c| c) {
                return None;
            }
            Some((sid, *use_count.get(&sid).unwrap_or(&0)))
        })
        .collect();
    cands.sort_by_key(|a| std::cmp::Reverse(a.1));

    for (reg, (sid, _)) in [Reg::R10, Reg::R11].into_iter().zip(cands.into_iter()) {
        slot_regs.insert(sid, reg);
    }
}

/// True when a leaf function executes no calls, syscalls, or runtime helpers that
/// could clobber `r10`/`r11`.
fn func_is_pure_leaf(func: &IrFunc) -> bool {
    func.blocks.iter().all(|bb| {
        bb.insts.iter().all(|inst| {
            matches!(
                inst,
                Inst::ConstInt { .. }
                    | Inst::ConstBool { .. }
                    | Inst::LoadSlot { .. }
                    | Inst::StoreSlot { .. }
                    | Inst::LoadMem { .. }
                    | Inst::StoreMem { .. }
                    | Inst::AddrOfSlot { .. }
                    | Inst::Neg { .. }
                    | Inst::Not { .. }
                    | Inst::Add { .. }
                    | Inst::Sub { .. }
                    | Inst::Mul { .. }
                    | Inst::Div { .. }
                    | Inst::Rem { .. }
                    | Inst::BitAnd { .. }
                    | Inst::BitOr { .. }
                    | Inst::BitXor { .. }
                    | Inst::Shl { .. }
                    | Inst::Shr { .. }
                    | Inst::UShr { .. }
                    | Inst::RotR32 { .. }
                    | Inst::Cmp { .. }
                    | Inst::Cast { .. }
                    | Inst::FNeg { .. }
                    | Inst::FAdd { .. }
                    | Inst::FSub { .. }
                    | Inst::FMul { .. }
                    | Inst::FDiv { .. }
                    | Inst::FCmp { .. }
                    | Inst::VecGet { .. }
                    | Inst::VecSet { .. }
                    | Inst::LoadIdx { .. }
                    | Inst::StoreIdx { .. }
                    | Inst::BoundsCheck { .. }
                    | Inst::VecLen { .. }
                    | Inst::VecCap { .. }
                    | Inst::VecClear { .. }
            )
        })
    })
}

/// Hoist distinct `f64` constants used directly in FP ops into remaining `xmm` registers.
fn allocate_xmm_consts(func: &IrFunc, start_xmm: u8) -> HashMap<i64, u8> {
    let mut const_bits: HashMap<VReg, i64> = HashMap::new();
    let mut fp_const_uses: HashMap<i64, usize> = HashMap::new();
    let mut non_fp_consts: HashSet<i64> = HashSet::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::ConstInt { dst, val } = *inst {
                const_bits.insert(dst, val);
            }
        }
    }
    for bb in &func.blocks {
        for inst in &bb.insts {
            match inst {
                Inst::FAdd { lhs, rhs, .. }
                | Inst::FSub { lhs, rhs, .. }
                | Inst::FMul { lhs, rhs, .. }
                | Inst::FDiv { lhs, rhs, .. }
                | Inst::FCmp { lhs, rhs, .. } => {
                    if let Some(&b) = const_bits.get(lhs) {
                        *fp_const_uses.entry(b).or_insert(0) += 1;
                    }
                    if let Some(&b) = const_bits.get(rhs) {
                        *fp_const_uses.entry(b).or_insert(0) += 1;
                    }
                }
                Inst::ConstInt { .. } | Inst::ConstBool { .. } => {}
                other => {
                    other.for_each_use(|u| {
                        if let Some(&b) = const_bits.get(&u) {
                            non_fp_consts.insert(b);
                        }
                    });
                }
            }
        }
        bb.term.for_each_use(|u| {
            if let Some(&b) = const_bits.get(&u) {
                non_fp_consts.insert(b);
            }
        });
    }

    let mut map = HashMap::new();
    let mut next_xmm = start_xmm;
    for (bits, _count) in fp_const_uses {
        if !non_fp_consts.contains(&bits) && next_xmm <= 15 {
            map.insert(bits, next_xmm);
            next_xmm += 1;
        }
    }
    map
}
