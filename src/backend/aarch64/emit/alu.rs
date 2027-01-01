use crate::ir::*;

use super::super::*;
use super::{EmitCtx, cmp_to_cond};

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_alu(&mut self, inst: &Inst) -> bool {
        match inst {
            Inst::ConstInt { dst, val } => {
                self.enc.emit_mov_imm64(X9, *val);
                self.store_vreg(X9, *dst);
            }
            Inst::ConstBool { dst, val } => {
                self.enc.emit_mov_imm64(X9, if *val { 1 } else { 0 });
                self.store_vreg(X9, *dst);
            }
            Inst::ConstStrPtr { dst, str_id } => {
                self.enc.emit_adr_fixup(X9, FixupTarget::StrAddr(*str_id));
                self.store_vreg(X9, *dst);
            }
            Inst::AddrOfSlot { dst, slot } => {
                self.enc.emit_addr_fp(X9, self.slot_disp(*slot));
                self.store_vreg(X9, *dst);
            }
            Inst::LoadSlot { dst, slot } => {
                if let Some(&reg) = self.slot_regs.get(slot) {
                    self.store_vreg(reg, *dst);
                } else {
                    self.enc.emit_load_fp(X9, self.slot_disp(*slot));
                    self.store_vreg(X9, *dst);
                }
            }
            Inst::StoreSlot { slot, src } => {
                if let Some(&reg) = self.slot_regs.get(slot) {
                    self.load_vreg(reg, *src);
                } else {
                    self.load_vreg(X9, *src);
                    self.enc.emit_store_fp(X9, self.slot_disp(*slot));
                }
            }
            Inst::VolatileLoad { dst, ptr, width } => {
                self.load_vreg(X9, *ptr);
                match *width {
                    1 => self.enc.emit_u32(0x3940_0000 | (X9 << 5) | X11),
                    4 => self.enc.emit_u32(0xB940_0000 | (X9 << 5) | X11),
                    _ => self.enc.emit_u32(0xF940_0000 | (X9 << 5) | X11),
                }
                self.store_vreg(X11, *dst);
            }
            Inst::VolatileStore { ptr, src, width } => {
                self.load_vreg(X9, *ptr);
                self.load_vreg(X11, *src);
                match *width {
                    1 => self.enc.emit_u32(0x3900_0000 | (X9 << 5) | X11),
                    4 => self.enc.emit_u32(0xB900_0000 | (X9 << 5) | X11),
                    _ => self.enc.emit_u32(0xF900_0000 | (X9 << 5) | X11),
                }
            }
            Inst::LoadMem { dst, ptr, offset } => {
                self.load_vreg(X9, *ptr);
                self.enc.emit_mov_imm64(X10, *offset as i64);
                self.enc.emit_ldr_reg_off(X9, X9, X10);
                self.store_vreg(X9, *dst);
            }
            Inst::StoreMem { ptr, offset, src } => {
                self.load_vreg(X9, *ptr);
                self.load_vreg(X10, *src);
                self.enc.emit_mov_imm64(X11, *offset as i64);
                self.enc.emit_str_reg_off(X10, X9, X11);
            }
            Inst::LoadMemN {
                dst,
                ptr,
                offset,
                width,
                signed,
                is_f32,
            } => {
                self.load_vreg(X9, *ptr);
                self.enc.emit_mov_imm64(X10, *offset as i64);
                self.enc.emit_add(X9, X9, X10);
                match (*width, *signed, *is_f32) {
                    (1, false, _) => self.enc.emit_u32(0x3940_0000 | (X9 << 5) | X11),
                    (1, true, _) => self.enc.emit_u32(0x3980_0000 | (X9 << 5) | X11),
                    (2, false, _) => self.enc.emit_u32(0x7940_0000 | (X9 << 5) | X11),
                    (2, true, _) => self.enc.emit_u32(0x7980_0000 | (X9 << 5) | X11),
                    (4, _, true) => {
                        self.enc.emit_u32(0xBD40_0000 | (X9 << 5)); // ldr s0, [x9]
                        self.enc.emit_u32(0x1E22_C000); // fcvt d0, s0
                        self.enc.emit_u32(0x9E66_0000 | X11); // fmov x11, d0
                    }
                    (4, false, false) => self.enc.emit_u32(0xB940_0000 | (X9 << 5) | X11),
                    (4, true, false) => self.enc.emit_u32(0xB980_0000 | (X9 << 5) | X11),
                    _ => self.enc.emit_u32(0xF940_0000 | (X9 << 5) | X11),
                }
                self.store_vreg(X11, *dst);
            }
            Inst::StoreMemN {
                ptr,
                offset,
                src,
                width,
                is_f32,
            } => {
                self.load_vreg(X9, *ptr);
                self.enc.emit_mov_imm64(X10, *offset as i64);
                self.enc.emit_add(X9, X9, X10);
                self.load_vreg(X11, *src);
                match (*width, *is_f32) {
                    (1, _) => self.enc.emit_u32(0x3900_0000 | (X9 << 5) | X11),
                    (2, _) => self.enc.emit_u32(0x7900_0000 | (X9 << 5) | X11),
                    (4, true) => {
                        self.enc.emit_u32(0x9E67_0000 | (X11 << 5)); // fmov d0, x11
                        self.enc.emit_u32(0x1E62_4000); // fcvt s0, d0
                        self.enc.emit_u32(0xBD00_0000 | (X9 << 5)); // str s0, [x9]
                    }
                    (4, false) => self.enc.emit_u32(0xB900_0000 | (X9 << 5) | X11),
                    _ => self.enc.emit_u32(0xF900_0000 | (X9 << 5) | X11),
                }
            }
            Inst::Neg { dst, src } => {
                self.load_vreg(X9, *src);
                self.enc.emit_u32(0xCB00_03E0 | (X9 << 16) | X9); // neg x9, x9
                self.store_vreg(X9, *dst);
            }
            Inst::Not { dst, src } => {
                self.load_vreg(X9, *src);
                self.enc.emit_mov_imm64(X10, 1);
                self.enc.emit_eor(X9, X9, X10);
                self.store_vreg(X9, *dst);
            }
            Inst::Add {
                dst,
                lhs,
                rhs,
                check_overflow,
            } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                if *check_overflow {
                    let tgt = self.trap_fixup("integer overflow");
                    self.enc.emit_adds(X9, X9, X10);
                    self.enc.emit_bcond_fixup(COND_VS, tgt);
                } else {
                    self.enc.emit_add(X9, X9, X10);
                }
                self.store_vreg(X9, *dst);
            }
            Inst::Sub {
                dst,
                lhs,
                rhs,
                check_overflow,
            } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                if *check_overflow {
                    let tgt = self.trap_fixup("integer overflow");
                    self.enc.emit_subs(X9, X9, X10);
                    self.enc.emit_bcond_fixup(COND_VS, tgt);
                } else {
                    self.enc.emit_sub(X9, X9, X10);
                }
                self.store_vreg(X9, *dst);
            }
            Inst::Mul {
                dst,
                lhs,
                rhs,
                check_overflow,
            } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_mul(X11, X9, X10);
                if *check_overflow {
                    // smulh x12, x9, x10; cmp x12, x11, asr #63; b.ne trap
                    self.enc
                        .emit_u32(0x9B40_7C00 | (X10 << 16) | (X9 << 5) | X12);
                    self.enc.emit_u32(0xEB8B_FC1F | (X12 << 5)); // cmp x12, x11, asr #63
                    let tgt = self.trap_fixup("integer overflow");
                    self.enc.emit_bcond_fixup(COND_NE, tgt);
                }
                self.store_vreg(X11, *dst);
            }
            Inst::UDiv { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_cmp_reg_imm0(X10);
                let tgt = self.trap_fixup("division by zero");
                self.enc.emit_bcond_fixup(COND_EQ, tgt);
                self.enc.emit_udiv(X9, X9, X10);
                self.store_vreg(X9, *dst);
            }
            Inst::URem { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_cmp_reg_imm0(X10);
                let tgt = self.trap_fixup("division by zero");
                self.enc.emit_bcond_fixup(COND_EQ, tgt);
                self.enc.emit_udiv(X11, X9, X10);
                self.enc.emit_msub(X12, X11, X10, X9);
                self.store_vreg(X12, *dst);
            }
            Inst::UCmp { dst, op, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_cmp_rr(X9, X10);
                let cond = match op {
                    CmpOp::Eq => COND_EQ,
                    CmpOp::NotEq => COND_NE,
                    CmpOp::Lt => COND_CC,
                    CmpOp::LtEq => COND_LS,
                    CmpOp::Gt => COND_HI,
                    CmpOp::GtEq => COND_CS,
                };
                self.enc.emit_cset(X9, cond);
                self.store_vreg(X9, *dst);
            }
            Inst::Div { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_cmp_reg_imm0(X10);
                let tgt = self.trap_fixup("division by zero");
                self.enc.emit_bcond_fixup(COND_EQ, tgt);
                self.enc.emit_sdiv(X9, X9, X10);
                self.store_vreg(X9, *dst);
            }
            Inst::Rem { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_cmp_reg_imm0(X10);
                let tgt = self.trap_fixup("division by zero");
                self.enc.emit_bcond_fixup(COND_EQ, tgt);
                self.enc.emit_sdiv(X11, X9, X10);
                self.enc.emit_msub(X12, X11, X10, X9); // x12 = x9 - x11 * x10
                self.store_vreg(X12, *dst);
            }
            Inst::BitAnd { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_and(X9, X9, X10);
                self.store_vreg(X9, *dst);
            }
            Inst::BitOr { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_orr(X9, X9, X10);
                self.store_vreg(X9, *dst);
            }
            Inst::BitXor { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_eor(X9, X9, X10);
                self.store_vreg(X9, *dst);
            }
            Inst::Shl { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc
                    .emit_u32(0x9AC0_2000 | (X10 << 16) | (X9 << 5) | X9); // lslv
                self.store_vreg(X9, *dst);
            }
            Inst::Shr { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc
                    .emit_u32(0x9AC0_2800 | (X10 << 16) | (X9 << 5) | X9); // asrv
                self.store_vreg(X9, *dst);
            }
            Inst::UShr { dst, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc
                    .emit_u32(0x9AC0_2400 | (X10 << 16) | (X9 << 5) | X9); // lsrv
                self.store_vreg(X9, *dst);
            }
            Inst::RotR32 { dst, src, bits } => {
                let b = (*bits as u32) & 31;
                self.load_vreg(X9, *src);
                // extr w9, w9, w9, #b (ROR w9, w9, #b)
                self.enc
                    .emit_u32(0x1380_0000 | (X9 << 16) | (b << 10) | (X9 << 5) | X9);
                self.store_vreg(X9, *dst);
            }
            Inst::Cmp { dst, op, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_cmp_rr(X9, X10);
                self.enc.emit_cset(X9, cmp_to_cond(*op));
                self.store_vreg(X9, *dst);
            }
            Inst::FNeg { dst, src } => {
                self.load_vreg(X9, *src);
                self.enc.emit_mov_imm64(X10, i64::MIN);
                self.enc.emit_eor(X9, X9, X10);
                self.store_vreg(X9, *dst);
            }
            Inst::FAdd { dst, lhs, rhs } => {
                self.emit_fbin(0x1E60_2800, *dst, *lhs, *rhs);
            }
            Inst::FSub { dst, lhs, rhs } => {
                self.emit_fbin(0x1E60_3800, *dst, *lhs, *rhs);
            }
            Inst::FMul { dst, lhs, rhs } => {
                self.emit_fbin(0x1E60_0800, *dst, *lhs, *rhs);
            }
            Inst::FDiv { dst, lhs, rhs } => {
                self.emit_fbin(0x1E60_1800, *dst, *lhs, *rhs);
            }
            Inst::FCmp { dst, op, lhs, rhs } => {
                self.load_vreg(X9, *lhs);
                self.load_vreg(X10, *rhs);
                self.enc.emit_u32(0x9E67_0000 | (X9 << 5)); // fmov d0, x9
                self.enc.emit_u32(0x9E67_0000 | (X10 << 5) | 1); // fmov d1, x10
                self.enc.emit_u32(0x1E61_2000); // fcmp d0, d1
                // On AArch64 fcmp, NaN sets NZCV=0011 (N=0, Z=0, C=1, V=1).
                // Use MI (N==1) for `<` and LS (C==0 || Z==1) for `<=` so NaN yields false.
                let cond = match op {
                    CmpOp::Lt => COND_MI,
                    CmpOp::LtEq => COND_LS,
                    _ => cmp_to_cond(*op),
                };
                self.enc.emit_cset(X9, cond);
                self.store_vreg(X9, *dst);
            }
            Inst::Cast { dst, kind, src } => {
                self.load_vreg(X9, *src);
                match kind {
                    CastKind::Identity => {}
                    CastKind::TruncU8 => self.enc.emit_u32(0xD340_1C00 | (X9 << 5) | X9),
                    CastKind::SignI8 => self.enc.emit_u32(0x9340_1C00 | (X9 << 5) | X9),
                    CastKind::TruncU16 => self.enc.emit_u32(0xD340_3C00 | (X9 << 5) | X9),
                    CastKind::SignI16 => self.enc.emit_u32(0x9340_3C00 | (X9 << 5) | X9),
                    CastKind::TruncU32 => self.enc.emit_u32(0xD340_7C00 | (X9 << 5) | X9),
                    CastKind::SignI32 => self.enc.emit_u32(0x9340_7C00 | (X9 << 5) | X9),
                    CastKind::IntToF64 => {
                        self.enc.emit_u32(0x9E62_0000 | (X9 << 5)); // scvtf d0, x9
                        self.enc.emit_u32(0x9E66_0000 | X9); // fmov x9, d0
                    }
                    CastKind::F64ToInt => {
                        self.enc.emit_u32(0x9E67_0000 | (X9 << 5)); // fmov d0, x9
                        self.enc.emit_u32(0x9E78_0000 | X9); // fcvtzs x9, d0
                    }
                    CastKind::RoundF32 => {
                        self.enc.emit_u32(0x9E67_0000 | (X9 << 5)); // fmov d0, x9
                        self.enc.emit_u32(0x1E62_4000); // fcvt s0, d0
                        self.enc.emit_u32(0x1E22_C000); // fcvt d0, s0
                        self.enc.emit_u32(0x9E66_0000 | X9); // fmov x9, d0
                    }
                }
                self.store_vreg(X9, *dst);
            }
            _ => return false,
        }
        true
    }

    fn emit_fbin(&mut self, op_base: u32, dst: VReg, lhs: VReg, rhs: VReg) {
        self.load_vreg(X9, lhs);
        self.load_vreg(X10, rhs);
        self.enc.emit_u32(0x9E67_0000 | (X9 << 5)); // fmov d0, x9
        self.enc.emit_u32(0x9E67_0000 | (X10 << 5) | 1); // fmov d1, x10
        self.enc.emit_u32(op_base | (1 << 16)); // fop d0, d0, d1
        self.enc.emit_u32(0x9E66_0000 | X9); // fmov x9, d0
        self.store_vreg(X9, dst);
    }
}
