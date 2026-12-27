use crate::ir::*;

use super::super::encoder::Reg;
use super::super::{ARG_REGS, Fixup, FixupTarget};
use super::{EmitCtx, ValLoc, fits_i32};

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_alu_or_call(
        &mut self,
        inst: &Inst,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
        match inst {
            Inst::Cast { dst, kind, src } => {
                let loc = self.resolve(*src);
                self.load_into(Reg::Rax, loc);
                match kind {
                    CastKind::Identity => {}
                    CastKind::TruncU8 => self.enc.emit(&[0x0F, 0xB6, 0xC0]),
                    CastKind::SignI32 => self.enc.emit(&[0x48, 0x63, 0xC0]),
                    CastKind::IntToF64 => {
                        self.enc.emit(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]);
                        self.enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]);
                    }
                    CastKind::F64ToInt => {
                        self.enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]);
                        self.enc.emit(&[0xF2, 0x48, 0x0F, 0x2C, 0xC0]);
                    }
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::Neg { dst, src } => {
                let loc = self.resolve(*src);
                self.load_into(Reg::Rax, loc);
                self.enc.emit_neg_rax();
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::Not { dst, src } => {
                let loc = self.resolve(*src);
                self.load_into(Reg::Rax, loc);
                self.enc.emit_xor_rax_1();
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::Add {
                dst,
                lhs,
                rhs,
                check_overflow,
            } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                let target_reg = if self.next_single_arg_call(*dst, bb, inst_idx, inst_count) {
                    Reg::Rdi
                } else {
                    Reg::Rax
                };
                if !*check_overflow {
                    // Direct in-place `add slot_reg, other` when immediately stored back to the same slot.
                    if inst_idx + 1 < inst_count
                        && self.vreg_uses.get(dst).copied().unwrap_or(0) == 1
                        && !self.cross_block_vregs.contains(dst)
                        && let Inst::StoreSlot { slot, src } = &bb.insts[inst_idx + 1]
                        && *src == *dst
                        && let Some(&sr) = self.slot_regs.get(slot)
                    {
                        if matches!(ll, ValLoc::Reg(r) if r == sr) {
                            match rl {
                                ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                                    self.enc.emit_add_reg_imm32(sr, imm as i32);
                                }
                                ValLoc::Reg(r) => self.enc.emit_add_rr(sr, r),
                                other => {
                                    self.load_into(Reg::Rax, other);
                                    self.enc.emit_add_rr(sr, Reg::Rax);
                                }
                            }
                            self.val_cache.insert(*dst, ValLoc::Reg(sr));
                            return;
                        }
                        if matches!(rl, ValLoc::Reg(r) if r == sr) {
                            match ll {
                                ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                                    self.enc.emit_add_reg_imm32(sr, imm as i32);
                                }
                                ValLoc::Reg(r) => self.enc.emit_add_rr(sr, r),
                                other => {
                                    self.load_into(Reg::Rax, other);
                                    self.enc.emit_add_rr(sr, Reg::Rax);
                                }
                            }
                            self.val_cache.insert(*dst, ValLoc::Reg(sr));
                            return;
                        }
                    }
                    if let (ValLoc::Reg(r), ValLoc::Imm(imm)) = (ll, rl)
                        && let Some(i32v) = fits_i32(imm)
                    {
                        self.enc.emit_lea_reg_base_disp(target_reg, r, i32v);
                        self.finish_arith(*dst, target_reg, bb, inst_idx, inst_count);
                        return;
                    }
                    if let (ValLoc::Imm(imm), ValLoc::Reg(r)) = (ll, rl)
                        && let Some(i32v) = fits_i32(imm)
                    {
                        self.enc.emit_lea_reg_base_disp(target_reg, r, i32v);
                        self.finish_arith(*dst, target_reg, bb, inst_idx, inst_count);
                        return;
                    }
                }
                let (first, second) = if matches!(rl, ValLoc::Reg(r) if r == target_reg) {
                    (rl, ll)
                } else {
                    (ll, rl)
                };
                self.load_into(target_reg, first);
                match second {
                    ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                        self.enc.emit_add_reg_imm32(target_reg, imm as i32);
                    }
                    ValLoc::Reg(r) => self.enc.emit_add_rr(target_reg, r),
                    other => {
                        self.load_into(Reg::Rcx, other);
                        self.enc.emit_add_rr(target_reg, Reg::Rcx);
                    }
                }
                if *check_overflow {
                    self.enc.emit_jo_fixup(FixupTarget::Trap);
                }
                self.finish_arith(*dst, target_reg, bb, inst_idx, inst_count);
            }
            Inst::Sub {
                dst,
                lhs,
                rhs,
                check_overflow,
            } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                let target_reg = if self.next_single_arg_call(*dst, bb, inst_idx, inst_count) {
                    Reg::Rdi
                } else {
                    Reg::Rax
                };
                if !*check_overflow
                    && inst_idx + 1 < inst_count
                    && self.vreg_uses.get(dst).copied().unwrap_or(0) == 1
                    && !self.cross_block_vregs.contains(dst)
                    && let Inst::StoreSlot { slot, src } = &bb.insts[inst_idx + 1]
                    && *src == *dst
                    && let Some(&sr) = self.slot_regs.get(slot)
                    && matches!(ll, ValLoc::Reg(r) if r == sr)
                {
                    match rl {
                        ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                            self.enc.emit_sub_reg_imm32(sr, imm as i32);
                        }
                        ValLoc::Reg(r) => self.enc.emit_sub_rr(sr, r),
                        other => {
                            self.load_into(Reg::Rax, other);
                            self.enc.emit_sub_rr(sr, Reg::Rax);
                        }
                    }
                    self.val_cache.insert(*dst, ValLoc::Reg(sr));
                    return;
                }
                if !*check_overflow
                    && let (ValLoc::Reg(r), ValLoc::Imm(imm)) = (ll, rl)
                    && let Some(neg) = imm.checked_neg().and_then(fits_i32)
                {
                    self.enc.emit_lea_reg_base_disp(target_reg, r, neg);
                    self.finish_arith(*dst, target_reg, bb, inst_idx, inst_count);
                    return;
                }
                if matches!(rl, ValLoc::Reg(r) if r == target_reg) {
                    self.enc.emit_mov_rr(Reg::Rcx, target_reg);
                    self.load_into(target_reg, ll);
                    self.enc.emit_sub_rr(target_reg, Reg::Rcx);
                } else {
                    self.load_into(target_reg, ll);
                    match rl {
                        ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                            self.enc.emit_sub_reg_imm32(target_reg, imm as i32);
                        }
                        ValLoc::Reg(r) => self.enc.emit_sub_rr(target_reg, r),
                        other => {
                            self.load_into(Reg::Rcx, other);
                            self.enc.emit_sub_rr(target_reg, Reg::Rcx);
                        }
                    }
                }
                if *check_overflow {
                    self.enc.emit_jo_fixup(FixupTarget::Trap);
                }
                self.finish_arith(*dst, target_reg, bb, inst_idx, inst_count);
            }
            Inst::Mul {
                dst,
                lhs,
                rhs,
                check_overflow,
            } => {
                self.load_pair_rax_rcx(*lhs, *rhs);
                self.enc.emit_imul_rax_rcx();
                if *check_overflow {
                    self.enc.emit_jo_fixup(FixupTarget::Trap);
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::Div { dst, lhs, rhs } => {
                self.load_pair_rax_rcx(*lhs, *rhs);
                self.enc.emit_cqo();
                self.enc.emit_idiv_rcx();
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::Rem { dst, lhs, rhs } => {
                self.load_pair_rax_rcx(*lhs, *rhs);
                self.enc.emit_cqo();
                self.enc.emit_idiv_rcx();
                self.enc.emit_store_rbp_rdx(self.vreg_disp(*dst));
            }
            Inst::BitAnd { dst, lhs, rhs } => {
                self.emit_bit_bin([0x48, 0x21, 0xC8], *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::BitOr { dst, lhs, rhs } => {
                self.emit_bit_bin([0x48, 0x09, 0xC8], *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::BitXor { dst, lhs, rhs } => {
                self.emit_bit_bin([0x48, 0x31, 0xC8], *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::Shl { dst, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if let ValLoc::Imm(k) = rl {
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit_shl_rax_imm8((k as u8) & 63);
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit_shlx_rax_rcx();
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::Shr { dst, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if let ValLoc::Imm(k) = rl {
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit_sar_rax_imm8((k as u8) & 63);
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit_sarx_rax_rcx();
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::UShr { dst, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if let ValLoc::Imm(k) = rl {
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit(&[0x48, 0xC1, 0xE8, (k as u8) & 63]); // shr rax, imm8
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit(&[0x48, 0xD3, 0xE8]); // shr rax, cl
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::Cmp { dst, op, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                self.load_into(Reg::Rax, ll);
                match rl {
                    ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                        self.enc.emit_cmp_reg_imm32(Reg::Rax, imm as i32);
                    }
                    ValLoc::Reg(r) => self.enc.emit_cmp_rr(Reg::Rax, r),
                    other => {
                        self.load_into(Reg::Rcx, other);
                        self.enc.emit_cmp_rr(Reg::Rax, Reg::Rcx);
                    }
                }
                self.enc.emit_setcc_al(*op);
                self.enc.emit_movzx_eax_al();
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::FNeg { dst, src } => {
                let loc = self.resolve(*src);
                self.load_into(Reg::Rax, loc);
                self.enc.emit_mov_r_imm64(Reg::Rcx, i64::MIN);
                self.enc.emit(&[0x48, 0x31, 0xC8]);
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::FAdd { dst, lhs, rhs } => {
                self.emit_fbin(0x58, *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::FSub { dst, lhs, rhs } => {
                self.emit_fbin(0x5C, *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::FMul { dst, lhs, rhs } => {
                self.emit_fbin(0x59, *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::FDiv { dst, lhs, rhs } => {
                self.emit_fbin(0x5E, *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::FCmp { dst, op, lhs, rhs } => {
                self.load_pair_rax_rcx(*lhs, *rhs);
                self.enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]);
                self.enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]);
                self.enc.emit(&[0x66, 0x0F, 0x2E, 0xC1]);
                let cc = match op {
                    CmpOp::Eq => 0x94,
                    CmpOp::NotEq => 0x95,
                    CmpOp::Lt => 0x92,
                    CmpOp::LtEq => 0x96,
                    CmpOp::Gt => 0x97,
                    CmpOp::GtEq => 0x93,
                };
                self.enc.emit(&[0x0F, cc, 0xC0]);
                self.enc.emit_movzx_eax_al();
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::Call { dst, callee, args } => {
                let is_win64_extern = self.abi.target == crate::Target::WindowsX86_64
                    && self.extern_syms.contains(callee);
                let cleanup = if is_win64_extern {
                    self.emit_call_args_win64(args)
                } else {
                    self.emit_call_args(args)
                };
                self.enc
                    .emit_call_fixup(FixupTarget::Func(callee.clone()));
                if cleanup > 0 {
                    self.enc.emit_add_reg_imm32(Reg::Rsp, cleanup as i32);
                }
                if let Some(d) = dst {
                    self.store_rax_if_needed(*d, bb, inst_idx, inst_count);
                }
            }
            Inst::FuncAddr { dst, name } => {
                self.enc.emit(&[0x48, 0x8D, 0x05]);
                self.enc.fixups.push(Fixup {
                    patch_offset: self.enc.len(),
                    is_abs64: false,
                    target: FixupTarget::Func(name.clone()),
                });
                self.enc.emit_i32(0);
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::CallIndirect {
                dst,
                callee_ptr,
                args,
            } => {
                let cleanup = self.emit_call_args(args);
                let ptr_loc = self.resolve(*callee_ptr);
                self.load_into(Reg::Rax, ptr_loc);
                self.enc.emit(&[0xFF, 0xD0]); // call rax
                if cleanup > 0 {
                    self.enc.emit_add_reg_imm32(Reg::Rsp, cleanup as i32);
                }
                if let Some(d) = dst {
                    self.store_rax_if_needed(*d, bb, inst_idx, inst_count);
                }
            }
            Inst::Call2 {
                dst_tag,
                dst_val,
                callee,
                args,
            } => {
                let cleanup = self.emit_call_args(args);
                self.enc
                    .emit_call_fixup(FixupTarget::Func(callee.clone()));
                if cleanup > 0 {
                    self.enc.emit_add_reg_imm32(Reg::Rsp, cleanup as i32);
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::Call3 {
                dst_tag,
                dst_ptr,
                dst_len,
                callee,
                args,
            } => {
                let cleanup = self.emit_call_args(args);
                self.enc
                    .emit_call_fixup(FixupTarget::Func(callee.clone()));
                if cleanup > 0 {
                    self.enc.emit_add_reg_imm32(Reg::Rsp, cleanup as i32);
                }
                let tag_disp = self.vreg_disp(*dst_tag);
                let ptr_disp = self.vreg_disp(*dst_ptr);
                let len_disp = self.vreg_disp(*dst_len);
                self.enc.emit_store_rbp_rax(tag_disp);
                self.enc.emit_store_rbp_rdx(ptr_disp);
                self.enc.emit_store_rbp_rcx(len_disp);
            }
            _ => unreachable!("non-alu/call instruction passed to emit_alu_or_call"),
        }
    }

    fn finish_arith(
        &mut self,
        dst: VReg,
        target_reg: Reg,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
        if target_reg == Reg::Rdi {
            self.val_cache.insert(dst, ValLoc::Reg(Reg::Rdi));
        } else {
            self.store_rax_if_needed(dst, bb, inst_idx, inst_count);
        }
    }

    fn load_pair_rax_rcx(&mut self, lhs: VReg, rhs: VReg) {
        let ll = self.resolve(lhs);
        let rl = self.resolve(rhs);
        if matches!(rl, ValLoc::Reg(Reg::Rax)) {
            self.enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
            self.load_into(Reg::Rax, ll);
        } else {
            self.load_into(Reg::Rax, ll);
            self.load_into(Reg::Rcx, rl);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_bit_bin(
        &mut self,
        op: [u8; 3],
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
        self.load_pair_rax_rcx(lhs, rhs);
        self.enc.emit(&op);
        self.store_rax_if_needed(dst, bb, inst_idx, inst_count);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_fbin(
        &mut self,
        sse_op: u8,
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
        self.load_pair_rax_rcx(lhs, rhs);
        self.enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
        self.enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
        self.enc.emit(&[0xF2, 0x0F, sse_op, 0xC1]); // {add,sub,mul,div}sd xmm0, xmm1
        self.enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
        self.store_rax_if_needed(dst, bb, inst_idx, inst_count);
    }

    fn emit_call_args(&mut self, args: &[VReg]) -> usize {
        let extra = args.len().saturating_sub(ARG_REGS.len());
        let stack_pad = if extra % 2 != 0 { 8 } else { 0 };
        if stack_pad > 0 {
            self.enc.emit_sub_rsp_imm32(stack_pad as i32);
        }
        for arg in args.iter().skip(ARG_REGS.len()).rev() {
            let loc = self.resolve(*arg);
            self.load_into(Reg::Rax, loc);
            self.enc.emit_push_reg(Reg::Rax);
        }
        for (i, arg) in args.iter().take(ARG_REGS.len()).enumerate() {
            let loc = self.resolve(*arg);
            self.load_into(ARG_REGS[i], loc);
        }
        extra * 8 + stack_pad
    }

    /// Microsoft x64 ABI for `extern "C"` calls on Windows:
    /// args 0..4 in `rcx, rdx, r8, r9`, args 4.. on stack above 32-byte shadow space.
    fn emit_call_args_win64(&mut self, args: &[VReg]) -> usize {
        const WIN64_ARGS: [Reg; 4] = [Reg::Rcx, Reg::Rdx, Reg::R8, Reg::R9];
        let extra = args.len().saturating_sub(WIN64_ARGS.len());
        let stack_pad = if extra % 2 != 0 { 8 } else { 0 };
        if stack_pad > 0 {
            self.enc.emit_sub_rsp_imm32(stack_pad as i32);
        }
        for arg in args.iter().skip(WIN64_ARGS.len()).rev() {
            let loc = self.resolve(*arg);
            self.load_into(Reg::Rax, loc);
            self.enc.emit_push_reg(Reg::Rax);
        }
        // Reserve 32-byte shadow (home) space immediately above the return address.
        self.enc.emit_sub_rsp_imm32(32);
        for (i, arg) in args.iter().take(WIN64_ARGS.len()).enumerate() {
            let loc = self.resolve(*arg);
            self.load_into(WIN64_ARGS[i], loc);
        }
        32 + extra * 8 + stack_pad
    }
}
