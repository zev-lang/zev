use crate::ir::*;

use super::super::encoder::Reg;
use super::super::{ARG_REGS, Fixup, FixupTarget};
use super::{EmitCtx, ValLoc, fits_i32};

struct SignedMagic {
    magic: i64,
    shift: u8,
}

/// Hacker's Delight (Ch. 10, Fig. 10-1) signed 64-bit magic multiplier for `d >= 2`.
fn signed_magic_i64(d: i64) -> Option<SignedMagic> {
    if d < 2 || (d & (d - 1)) == 0 {
        return None;
    }
    let ad = d as u64;
    let t: u64 = 1u64 << 63;
    let anc: u64 = t - 1 - (t % ad);
    let mut p: u32 = 63;
    let mut q1: u64 = t / anc;
    let mut r1: u64 = t - q1 * anc;
    let mut q2: u64 = t / ad;
    let mut r2: u64 = t - q2 * ad;
    loop {
        p += 1;
        q1 = q1.wrapping_mul(2);
        r1 = r1.wrapping_mul(2);
        if r1 >= anc {
            q1 = q1.wrapping_add(1);
            r1 = r1.wrapping_sub(anc);
        }
        q2 = q2.wrapping_mul(2);
        r2 = r2.wrapping_mul(2);
        if r2 >= ad {
            q2 = q2.wrapping_add(1);
            r2 = r2.wrapping_sub(ad);
        }
        let delta = ad - r2;
        if q1 < delta || (q1 == delta && r1 == 0) {
            continue;
        }
        break;
    }
    Some(SignedMagic {
        magic: q2.wrapping_add(1) as i64,
        shift: (p - 64) as u8,
    })
}

impl<'a> EmitCtx<'a> {
    /// Emit `q = rax / d` into `rdx` using a signed magic multiplier. Clobbers `rax, rcx, rdx, r8, r9`.
    fn emit_magic_div_i64(&mut self, d: i64, m: SignedMagic) {
        // Save original n in r9 for later rem or sign fixup.
        self.enc.emit(&[0x49, 0x89, 0xC1]); // mov r9, rax
        self.enc.emit_mov_r_imm64(Reg::Rcx, m.magic);
        self.enc.emit(&[0x48, 0xF7, 0xE9]); // imul rcx (rdx:rax = n * magic)
        if m.magic < 0 {
            self.enc.emit(&[0x4C, 0x01, 0xCA]); // add rdx, r9
        }
        if m.shift > 0 {
            self.enc.emit(&[0x48, 0xC1, 0xFA, m.shift]); // sar rdx, shift
        }
        self.enc.emit(&[0x4D, 0x89, 0xC8]); // mov r8, r9
        self.enc.emit(&[0x49, 0xC1, 0xE8, 63]); // shr r8, 63 (sign bit of n)
        self.enc.emit(&[0x4C, 0x01, 0xC2]); // add rdx, r8 (rdx = q)
        let _ = d;
    }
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
                    CastKind::SignI8 => self.enc.emit(&[0x48, 0x0F, 0xBE, 0xC0]),
                    CastKind::TruncU16 => self.enc.emit(&[0x0F, 0xB7, 0xC0]),
                    CastKind::SignI16 => self.enc.emit(&[0x48, 0x0F, 0xBF, 0xC0]),
                    CastKind::TruncU32 => self.enc.emit(&[0x89, 0xC0]),
                    CastKind::SignI32 => self.enc.emit(&[0x48, 0x63, 0xC0]),
                    CastKind::IntToF64 => {
                        self.enc.emit(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]);
                        self.enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]);
                    }
                    CastKind::F64ToInt => {
                        self.enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]);
                        self.enc.emit(&[0xF2, 0x48, 0x0F, 0x2C, 0xC0]);
                    }
                    CastKind::RoundF32 => {
                        self.enc.emit(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
                        self.enc.emit(&[0xF2, 0x0F, 0x5A, 0xC0]); // cvtsd2ss xmm0, xmm0
                        self.enc.emit(&[0xF3, 0x0F, 0x5A, 0xC0]); // cvtss2sd xmm0, xmm0
                        self.enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                    }
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::Neg { dst, src } => {
                let loc = self.resolve(*src);
                self.load_into(Reg::Rax, loc);
                self.enc.emit_neg_rax();
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::Not { dst, src } => {
                let loc = self.resolve(*src);
                self.load_into(Reg::Rax, loc);
                self.enc.emit_xor_rax_1();
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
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
                    if let (ValLoc::Reg(r1), ValLoc::Reg(r2)) = (ll, rl)
                        && r1 != target_reg
                        && r2 != target_reg
                        && self.enc.emit_lea_add_rr(target_reg, r1, r2)
                    {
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
                    let tgt = self.trap_fixup("integer overflow");
                    self.enc.emit_jo_fixup(tgt);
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
                    let tgt = self.trap_fixup("integer overflow");
                    self.enc.emit_jo_fixup(tgt);
                }
                self.finish_arith(*dst, target_reg, bb, inst_idx, inst_count);
            }
            Inst::Mul {
                dst,
                lhs,
                rhs,
                check_overflow,
            } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                // Direct in-place `imul slot_reg, other` when immediately stored back to the same slot.
                if let Some(sr) = self.inplace_slot_reg(*dst, bb, inst_idx, inst_count) {
                    let (match_imm, other) = if matches!(ll, ValLoc::Reg(r) if r == sr) {
                        (true, rl)
                    } else if matches!(rl, ValLoc::Reg(r) if r == sr) {
                        (true, ll)
                    } else {
                        (false, ll)
                    };
                    if match_imm {
                        match other {
                            ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                                let scale = if !*check_overflow {
                                    match imm {
                                        3 => Some(1),
                                        5 => Some(2),
                                        9 => Some(3),
                                        _ => None,
                                    }
                                } else {
                                    None
                                };
                                if let Some(s) = scale
                                    && self.enc.emit_lea_mul_359(sr, sr, s)
                                {
                                    self.val_cache.insert(*dst, ValLoc::Reg(sr));
                                    return;
                                }
                                self.enc.emit_imul_r_imm32(sr, imm as i32);
                            }
                            ValLoc::Reg(r) => self.enc.emit_imul_rr(sr, r),
                            o => {
                                self.load_into(Reg::Rax, o);
                                self.enc.emit_imul_rr(sr, Reg::Rax);
                            }
                        }
                        if *check_overflow {
                            let tgt = self.trap_fixup("integer overflow");
                            self.enc.emit_jo_fixup(tgt);
                        }
                        self.val_cache.insert(*dst, ValLoc::Reg(sr));
                        return;
                    }
                }
                if !*check_overflow {
                    let (src_loc, imm_opt) = if let ValLoc::Imm(imm) = rl {
                        (ll, Some(imm))
                    } else if let ValLoc::Imm(imm) = ll {
                        (rl, Some(imm))
                    } else {
                        (ll, None)
                    };
                    if let (ValLoc::Reg(r), Some(imm)) = (src_loc, imm_opt) {
                        let scale = match imm {
                            3 => Some(1),
                            5 => Some(2),
                            9 => Some(3),
                            _ => None,
                        };
                        if let Some(s) = scale
                            && self.enc.emit_lea_mul_359(Reg::Rax, r, s)
                        {
                            self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                            return;
                        }
                    }
                }
                if let ValLoc::Imm(imm) = rl
                    && let Some(i32v) = fits_i32(imm)
                {
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit_imul_r_imm32(Reg::Rax, i32v);
                } else if let ValLoc::Imm(imm) = ll
                    && let Some(i32v) = fits_i32(imm)
                {
                    self.load_into(Reg::Rax, rl);
                    self.enc.emit_imul_r_imm32(Reg::Rax, i32v);
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit_imul_rax_rcx();
                }
                if *check_overflow {
                    let tgt = self.trap_fixup("integer overflow");
                    self.enc.emit_jo_fixup(tgt);
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::Div { dst, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if let ValLoc::Imm(d) = rl
                    && d > 0
                    && (d & (d - 1)) == 0
                {
                    let k = d.trailing_zeros() as u8;
                    self.load_into(Reg::Rax, ll);
                    if k == 1 {
                        self.enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                        self.enc.emit(&[0x48, 0xC1, 0xE9, 63]); // shr rcx, 63
                        self.enc.emit_add_rr(Reg::Rax, Reg::Rcx);
                        self.enc.emit_sar_rax_imm8(1);
                    } else {
                        self.enc.emit_cqo();
                        let mask = d - 1;
                        if let Some(m32) = fits_i32(mask) {
                            self.enc.emit(&[0x48, 0x81, 0xE2]); // and rdx, imm32
                            self.enc.emit_i32(m32);
                        } else {
                            self.enc.emit_mov_r_imm64(Reg::Rcx, mask);
                            self.enc.emit(&[0x48, 0x21, 0xCA]); // and rdx, rcx
                        }
                        self.enc.emit_add_rr(Reg::Rax, Reg::Rdx);
                        self.enc.emit_sar_rax_imm8(k);
                    }
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                } else if let ValLoc::Imm(d) = rl
                    && let Some(m) = signed_magic_i64(d)
                {
                    self.load_into(Reg::Rax, ll);
                    self.emit_magic_div_i64(d, m);
                    self.enc.emit_mov_rr(Reg::Rax, Reg::Rdx);
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit_cqo();
                    self.enc.emit_idiv_rcx();
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                }
            }
            Inst::UDiv { dst, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if let ValLoc::Imm(d) = rl
                    && d != 0
                    && (d as u64).is_power_of_two()
                {
                    let k = (d as u64).trailing_zeros() as u8;
                    self.load_into(Reg::Rax, ll);
                    if k > 0 {
                        self.enc.emit(&[0x48, 0xC1, 0xE8, k]); // shr rax, k
                    }
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit(&[0x31, 0xD2]); // xor edx, edx
                    self.enc.emit_div_rcx();
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                }
            }
            Inst::URem { dst, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if let ValLoc::Imm(d) = rl
                    && d != 0
                    && (d as u64).is_power_of_two()
                {
                    let mask = (d as u64) - 1;
                    self.load_into(Reg::Rax, ll);
                    if mask == 0 {
                        self.enc.emit(&[0x31, 0xC0]); // xor eax, eax
                    } else if mask <= 0x7FFF_FFFFu64 {
                        self.enc.emit(&[0x48, 0x25]); // and rax, imm32 (zero-high safe since <= i32::MAX)
                        self.enc.emit_i32(mask as i32);
                    } else {
                        self.enc.emit_mov_r_imm64(Reg::Rcx, mask as i64);
                        self.enc.emit(&[0x48, 0x21, 0xC8]); // and rax, rcx
                    }
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit(&[0x31, 0xD2]); // xor edx, edx
                    self.enc.emit_div_rcx();
                    self.enc.emit_mov_rr(Reg::Rax, Reg::Rdx);
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                }
            }
            Inst::Rem { dst, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if let ValLoc::Imm(d) = rl
                    && d > 0
                    && (d & (d - 1)) == 0
                {
                    let k = d.trailing_zeros() as u8;
                    let mask = d - 1;
                    self.load_into(Reg::Rax, ll);
                    // Branchless exact signed x % 2^k:
                    // rcx = (x >> 63) >> (64 - k)   (0 if x >= 0, 2^k - 1 if x < 0)
                    // rax = ((x + rcx) & (2^k - 1)) - rcx
                    self.enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                    self.enc.emit(&[0x48, 0xC1, 0xF9, 63]); // sar rcx, 63
                    self.enc.emit(&[0x48, 0xC1, 0xE9, 64 - k]); // shr rcx, 64 - k
                    self.enc.emit_add_rr(Reg::Rax, Reg::Rcx);
                    if let Some(m32) = fits_i32(mask) {
                        self.enc.emit(&[0x48, 0x25]); // and rax, imm32
                        self.enc.emit_i32(m32);
                    } else {
                        self.enc.emit_mov_r_imm64(Reg::Rdx, mask);
                        self.enc.emit(&[0x48, 0x21, 0xD0]); // and rax, rdx
                    }
                    self.enc.emit_sub_rr(Reg::Rax, Reg::Rcx);
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                } else if let ValLoc::Imm(d) = rl
                    && let Some(m) = signed_magic_i64(d)
                {
                    self.load_into(Reg::Rax, ll);
                    self.emit_magic_div_i64(d, m);
                    // r = n_orig (r9) - q (rdx) * d
                    if let Some(d32) = fits_i32(d) {
                        self.enc.emit(&[0x48, 0x69, 0xD2]); // imul rdx, rdx, imm32
                        self.enc.emit_i32(d32);
                    } else {
                        self.enc.emit_mov_r_imm64(Reg::Rcx, d);
                        self.enc.emit(&[0x48, 0x0F, 0xAF, 0xD1]); // imul rdx, rcx
                    }
                    self.enc.emit(&[0x4C, 0x89, 0xC8]); // mov rax, r9
                    self.enc.emit(&[0x48, 0x29, 0xD0]); // sub rax, rdx
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit_cqo();
                    self.enc.emit_idiv_rcx();
                    self.enc.emit_mov_rr(Reg::Rax, Reg::Rdx);
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                }
            }
            Inst::BitAnd { dst, lhs, rhs } => {
                self.emit_bit_bin(0x21, 4, *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::BitOr { dst, lhs, rhs } => {
                self.emit_bit_bin(0x09, 1, *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::BitXor { dst, lhs, rhs } => {
                self.emit_bit_bin(0x31, 6, *dst, *lhs, *rhs, bb, inst_idx, inst_count);
            }
            Inst::Shl { dst, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if let ValLoc::Imm(k) = rl {
                    if let Some(sr) = self.inplace_slot_reg(*dst, bb, inst_idx, inst_count)
                        && matches!(ll, ValLoc::Reg(r) if r == sr)
                    {
                        self.enc.emit_shift_r_imm8(4, sr, (k as u8) & 63);
                        self.val_cache.insert(*dst, ValLoc::Reg(sr));
                        return;
                    }
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit_shift_r_imm8(4, Reg::Rax, (k as u8) & 63);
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
                    if let Some(sr) = self.inplace_slot_reg(*dst, bb, inst_idx, inst_count)
                        && matches!(ll, ValLoc::Reg(r) if r == sr)
                    {
                        self.enc.emit_shift_r_imm8(7, sr, (k as u8) & 63);
                        self.val_cache.insert(*dst, ValLoc::Reg(sr));
                        return;
                    }
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit_shift_r_imm8(7, Reg::Rax, (k as u8) & 63);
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
                    if let Some(sr) = self.inplace_slot_reg(*dst, bb, inst_idx, inst_count)
                        && matches!(ll, ValLoc::Reg(r) if r == sr)
                    {
                        self.enc.emit_shift_r_imm8(5, sr, (k as u8) & 63);
                        self.val_cache.insert(*dst, ValLoc::Reg(sr));
                        return;
                    }
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit_shift_r_imm8(5, Reg::Rax, (k as u8) & 63);
                } else {
                    self.load_pair_rax_rcx(*lhs, *rhs);
                    self.enc.emit(&[0x48, 0xD3, 0xE8]); // shr rax, cl
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::RotR32 { dst, src, bits } => {
                let loc = self.resolve(*src);
                if let ValLoc::Reg(r) = loc {
                    if let Some(sr) = self.inplace_slot_reg(*dst, bb, inst_idx, inst_count) {
                        self.enc.emit_rorx32(sr, r, *bits);
                        self.val_cache.insert(*dst, ValLoc::Reg(sr));
                        return;
                    }
                    self.enc.emit_rorx32(Reg::Rax, r, *bits);
                } else {
                    self.load_into(Reg::Rax, loc);
                    self.enc.emit(&[0xC1, 0xC8, bits & 31]); // ror eax, imm8 (zero-extends to rax!)
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::UCmp { dst, op, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                    self.enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit_cmp_rr(Reg::Rax, Reg::Rcx);
                } else {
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
                }
                self.enc.emit_usetcc_al(*op);
                self.enc.emit_movzx_eax_al();
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::Cmp { dst, op, lhs, rhs } => {
                let ll = self.resolve(*lhs);
                let rl = self.resolve(*rhs);
                if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                    self.enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                    self.load_into(Reg::Rax, ll);
                    self.enc.emit_cmp_rr(Reg::Rax, Reg::Rcx);
                } else {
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
                let (a, b, eff_op) = match op {
                    CmpOp::Lt => (*rhs, *lhs, CmpOp::Gt),
                    CmpOp::LtEq => (*rhs, *lhs, CmpOp::GtEq),
                    other => (*lhs, *rhs, *other),
                };
                let ll = self.resolve(a);
                let rl = self.resolve(b);
                if matches!(rl, ValLoc::Xmm(0)) {
                    self.enc.emit_movsd_xx(1, 0);
                    self.load_into_xmm(0, ll);
                } else if matches!(rl, ValLoc::Reg(Reg::Rax)) {
                    self.enc.emit_movq_xmm_gpr(1, Reg::Rax);
                    self.load_into_xmm(0, ll);
                } else {
                    self.load_into_xmm(0, ll);
                    self.load_into_xmm(1, rl);
                }
                self.enc.emit(&[0x66, 0x0F, 0x2E, 0xC1]); // ucomisd xmm0, xmm1
                match eff_op {
                    CmpOp::Eq => {
                        // ZF=1 && PF=0 (false on unordered NaN)
                        self.enc.emit(&[0x0F, 0x94, 0xC0]); // sete al
                        self.enc.emit(&[0x0F, 0x9B, 0xC1]); // setnp cl
                        self.enc.emit(&[0x20, 0xC8]); // and al, cl
                    }
                    CmpOp::NotEq => {
                        // ZF=0 || PF=1 (true on unordered NaN)
                        self.enc.emit(&[0x0F, 0x95, 0xC0]); // setne al
                        self.enc.emit(&[0x0F, 0x9A, 0xC1]); // setp cl
                        self.enc.emit(&[0x08, 0xC8]); // or al, cl
                    }
                    CmpOp::Gt => self.enc.emit(&[0x0F, 0x97, 0xC0]), // seta al (CF=0 && ZF=0)
                    CmpOp::GtEq => self.enc.emit(&[0x0F, 0x93, 0xC0]), // setae al (CF=0)
                    CmpOp::Lt | CmpOp::LtEq => unreachable!(),
                }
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
                self.enc.emit_call_fixup(FixupTarget::Func(callee.clone()));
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
                self.enc.emit_call_fixup(FixupTarget::Func(callee.clone()));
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
                self.enc.emit_call_fixup(FixupTarget::Func(callee.clone()));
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

    fn inplace_slot_reg(
        &self,
        dst: VReg,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) -> Option<Reg> {
        if inst_idx + 1 < inst_count
            && self.vreg_uses.get(&dst).copied().unwrap_or(0) == 1
            && !self.cross_block_vregs.contains(&dst)
            && let Inst::StoreSlot { slot, src } = &bb.insts[inst_idx + 1]
            && *src == dst
        {
            self.slot_regs.get(slot).copied()
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_bit_bin(
        &mut self,
        rr_op: u8,
        imm_ext: u8,
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
        let ll = self.resolve(lhs);
        let rl = self.resolve(rhs);
        if let Some(sr) = self.inplace_slot_reg(dst, bb, inst_idx, inst_count) {
            let other = if matches!(ll, ValLoc::Reg(r) if r == sr) {
                Some(rl)
            } else if matches!(rl, ValLoc::Reg(r) if r == sr) {
                Some(ll)
            } else {
                None
            };
            if let Some(o) = other {
                match o {
                    ValLoc::Imm(imm) if rr_op == 0x21 && imm == 0xFFFF_FFFF => {
                        self.enc.emit_mov_r32_r32(sr, sr);
                    }
                    ValLoc::Imm(imm) if fits_i32(imm).is_some() => {
                        self.enc.emit_bit_r_imm32(imm_ext, sr, imm as i32);
                    }
                    ValLoc::Reg(r) => self.enc.emit_bit_rr(rr_op, sr, r),
                    stk => {
                        self.load_into(Reg::Rax, stk);
                        self.enc.emit_bit_rr(rr_op, sr, Reg::Rax);
                    }
                }
                self.val_cache.insert(dst, ValLoc::Reg(sr));
                return;
            }
        }
        if rr_op == 0x21
            && (matches!(rl, ValLoc::Imm(0xFFFF_FFFF)) || matches!(ll, ValLoc::Imm(0xFFFF_FFFF)))
        {
            let src_loc = if matches!(rl, ValLoc::Imm(0xFFFF_FFFF)) {
                ll
            } else {
                rl
            };
            match src_loc {
                ValLoc::Reg(r) => self.enc.emit_mov_r32_r32(Reg::Rax, r),
                other => {
                    self.load_into(Reg::Rax, other);
                    self.enc.emit_mov_r32_r32(Reg::Rax, Reg::Rax);
                }
            }
            self.store_rax_if_needed(dst, bb, inst_idx, inst_count);
            return;
        }
        if let ValLoc::Imm(imm) = rl
            && let Some(i32v) = fits_i32(imm)
        {
            self.load_into(Reg::Rax, ll);
            self.enc.emit_bit_r_imm32(imm_ext, Reg::Rax, i32v);
        } else if let ValLoc::Imm(imm) = ll
            && let Some(i32v) = fits_i32(imm)
        {
            self.load_into(Reg::Rax, rl);
            self.enc.emit_bit_r_imm32(imm_ext, Reg::Rax, i32v);
        } else {
            self.load_pair_rax_rcx(lhs, rhs);
            self.enc.emit_bit_rr(rr_op, Reg::Rax, Reg::Rcx);
        }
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
        let ll = self.resolve(lhs);
        let rl = self.resolve(rhs);
        // Fast path: direct store to an XMM-promoted slot without GPR round-trip.
        // Safe for multi-use `dst` as long as it stays inside this block and `slot`
        // is not overwritten before the last use of `dst`.
        let direct_slot_xmm = if inst_idx + 1 < inst_count
            && !self.cross_block_vregs.contains(&dst)
            && let Inst::StoreSlot { slot, src } = &bb.insts[inst_idx + 1]
            && *src == dst
            && let Some(&k) = self.xmm_slots.get(slot)
        {
            let mut overwritten = false;
            let mut seen_last_use = false;
            let uses = self.vreg_uses.get(&dst).copied().unwrap_or(0);
            if uses > 1 {
                let mut remaining = uses - 1; // StoreSlot at inst_idx + 1 is 1 use
                for later in &bb.insts[inst_idx + 2..] {
                    if remaining == 0 {
                        seen_last_use = true;
                        break;
                    }
                    later.for_each_use(|u| {
                        if u == dst {
                            remaining = remaining.saturating_sub(1);
                        }
                    });
                    if remaining > 0
                        && matches!(later, Inst::StoreSlot { slot: s, .. } if s == slot)
                    {
                        overwritten = true;
                        break;
                    }
                }
                if !seen_last_use && remaining > 0 {
                    // Check terminator uses (guaranteed after all insts).
                    bb.term.for_each_use(|u| {
                        if u == dst {
                            remaining = remaining.saturating_sub(1);
                        }
                    });
                }
            }
            (!overwritten).then_some(k)
        } else {
            None
        };
        if let Some(k) = direct_slot_xmm
            && !matches!(rl, ValLoc::Xmm(r) if r == k)
            && !matches!(rl, ValLoc::Reg(Reg::Rax))
        {
            self.load_into_xmm(k, ll);
            let rhs_xmm = match rl {
                ValLoc::Xmm(r) => r,
                other => {
                    self.load_into_xmm(1, other);
                    1
                }
            };
            self.enc.emit_sse_bin_xx(sse_op, k, rhs_xmm);
            self.val_cache.insert(dst, ValLoc::Xmm(k));
            return;
        }
        // General path: compute in xmm0, reading RHS directly if already in an XMM reg.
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
        self.enc.emit_sse_bin_xx(sse_op, 0, rhs_xmm); // {add,sub,mul,div}sd xmm0, rhs_xmm
        // Direct store to an XMM-promoted slot without GPR round-trip.
        if let Some(k) = direct_slot_xmm {
            self.enc.emit_movsd_xx(k, 0);
            self.val_cache.insert(dst, ValLoc::Xmm(k));
            return;
        }
        // Keep in xmm0 if immediately consumed by another FP op or fused FCmp.
        if self.vreg_uses.get(&dst).copied().unwrap_or(0) == 1
            && !self.cross_block_vregs.contains(&dst)
        {
            let mut ni = inst_idx + 1;
            while ni < inst_count {
                match &bb.insts[ni] {
                    Inst::ConstInt { .. } | Inst::ConstBool { .. } => ni += 1,
                    Inst::LoadSlot { slot, .. }
                        if self.slot_regs.contains_key(slot)
                            || self.xmm_slots.contains_key(slot) =>
                    {
                        ni += 1;
                    }
                    _ => break,
                }
            }
            let fp_next = if ni < inst_count {
                matches!(
                    &bb.insts[ni],
                    Inst::FAdd { lhs, rhs, .. }
                        | Inst::FSub { lhs, rhs, .. }
                        | Inst::FMul { lhs, rhs, .. }
                        | Inst::FDiv { lhs, rhs, .. }
                        | Inst::FCmp { lhs, rhs, .. }
                        if (*lhs == dst && *rhs != dst) || (*rhs == dst && *lhs != dst)
                )
            } else {
                matches!(bb.insts.last(), Some(Inst::FCmp { lhs, rhs, .. }) if (*lhs == dst && *rhs != dst) || (*rhs == dst && *lhs != dst))
            };
            if fp_next {
                self.val_cache.insert(dst, ValLoc::Xmm(0));
                return;
            }
        }
        self.enc.emit_movq_gpr_xmm(Reg::Rax, 0);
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
