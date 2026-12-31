use crate::ir::{CmpOp, StrId};

use super::{Fixup, FixupTarget};

/// Hardware x86-64 GPR encoding (0..=15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(super) enum Reg {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rbx = 3,
    Rsp = 4,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R10 = 10,
    R11 = 11,
    R12 = 12,
    R13 = 13,
    R14 = 14,
    R15 = 15,
}

impl Reg {
    pub(super) fn low(self) -> u8 {
        (self as u8) & 7
    }
    pub(super) fn hi(self) -> bool {
        (self as u8) >= 8
    }
}

pub(super) struct Encoder {
    pub(super) code: Vec<u8>,
    pub(super) fixups: Vec<Fixup>,
}

impl Encoder {
    pub(super) fn new() -> Self {
        Self {
            code: Vec::new(),
            fixups: Vec::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.code.len()
    }

    pub(super) fn emit(&mut self, bytes: &[u8]) {
        self.code.extend_from_slice(bytes);
    }

    pub(super) fn emit_i32(&mut self, v: i32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    pub(super) fn emit_i64(&mut self, v: i64) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    /// `movsd xmm_dst, xmm_src`
    pub(super) fn emit_movsd_xx(&mut self, dst: u8, src: u8) {
        if dst == src {
            return;
        }
        self.code.push(0xF2);
        let rex = 0x40 | (if dst >= 8 { 4 } else { 0 }) | (if src >= 8 { 1 } else { 0 });
        if rex != 0x40 {
            self.code.push(rex);
        }
        self.code
            .extend_from_slice(&[0x0F, 0x10, 0xC0 | ((dst & 7) << 3) | (src & 7)]);
    }

    /// `{add,sub,mul,div}sd xmm_dst, xmm_src` (`sse_op`: 0x58 add, 0x5C sub, 0x59 mul, 0x5E div).
    pub(super) fn emit_sse_bin_xx(&mut self, sse_op: u8, dst: u8, src: u8) {
        self.code.push(0xF2);
        let rex = 0x40 | (if dst >= 8 { 4 } else { 0 }) | (if src >= 8 { 1 } else { 0 });
        if rex != 0x40 {
            self.code.push(rex);
        }
        self.code
            .extend_from_slice(&[0x0F, sse_op, 0xC0 | ((dst & 7) << 3) | (src & 7)]);
    }

    /// `ucomisd xmm_lhs, xmm_rhs`
    pub(super) fn emit_ucomisd_xx(&mut self, lhs: u8, rhs: u8) {
        self.code.push(0x66);
        let rex = 0x40 | (if lhs >= 8 { 4 } else { 0 }) | (if rhs >= 8 { 1 } else { 0 });
        if rex != 0x40 {
            self.code.push(rex);
        }
        self.code
            .extend_from_slice(&[0x0F, 0x2E, 0xC0 | ((lhs & 7) << 3) | (rhs & 7)]);
    }

    /// `mov r32_dst, r32_src` (zero-extends 32-bit value to 64-bit, equivalent to `and 0xFFFFFFFF`).
    pub(super) fn emit_mov_r32_r32(&mut self, dst: Reg, src: Reg) {
        let rex = 0x40 | (if src.hi() { 4 } else { 0 }) | (if dst.hi() { 1 } else { 0 });
        if rex != 0x40 {
            self.code.push(rex);
        }
        self.code
            .extend_from_slice(&[0x89, 0xC0 | (src.low() << 3) | dst.low()]);
    }

    /// `cmovcc dst, src` (64-bit conditional move).
    pub(super) fn emit_cmovcc_rr(&mut self, op: CmpOp, dst: Reg, src: Reg) {
        let cc = match op {
            CmpOp::Eq => 0x44,
            CmpOp::NotEq => 0x45,
            CmpOp::Lt => 0x4C,
            CmpOp::LtEq => 0x4E,
            CmpOp::Gt => 0x4F,
            CmpOp::GtEq => 0x4D,
        };
        self.rex_w(dst, src);
        self.code
            .extend_from_slice(&[0x0F, cc, 0xC0 | (dst.low() << 3) | src.low()]);
    }

    /// `movq xmm_dst, gpr_src`
    pub(super) fn emit_movq_xmm_gpr(&mut self, xmm: u8, gpr: Reg) {
        self.code.push(0x66);
        let rex = 0x48 | (if xmm >= 8 { 4 } else { 0 }) | (if gpr.hi() { 1 } else { 0 });
        self.code.push(rex);
        self.code
            .extend_from_slice(&[0x0F, 0x6E, 0xC0 | ((xmm & 7) << 3) | gpr.low()]);
    }

    /// `movq gpr_dst, xmm_src`
    pub(super) fn emit_movq_gpr_xmm(&mut self, gpr: Reg, xmm: u8) {
        self.code.push(0x66);
        let rex = 0x48 | (if xmm >= 8 { 4 } else { 0 }) | (if gpr.hi() { 1 } else { 0 });
        self.code.push(rex);
        self.code
            .extend_from_slice(&[0x0F, 0x7E, 0xC0 | ((xmm & 7) << 3) | gpr.low()]);
    }

    pub(super) fn rex_w(&mut self, reg: Reg, rm: Reg) {
        let mut rex = 0x48;
        if reg.hi() {
            rex |= 0x04; // REX.R
        }
        if rm.hi() {
            rex |= 0x01; // REX.B
        }
        self.emit(&[rex]);
    }

    pub(super) fn emit_push_rbp(&mut self) {
        self.emit(&[0x55]);
    }

    pub(super) fn emit_pop_rbp(&mut self) {
        self.emit(&[0x5D]);
    }

    pub(super) fn emit_push_reg(&mut self, r: Reg) {
        if r.hi() {
            self.emit(&[0x41]);
        }
        self.emit(&[0x50 + r.low()]);
    }

    pub(super) fn emit_pop_reg(&mut self, r: Reg) {
        if r.hi() {
            self.emit(&[0x41]);
        }
        self.emit(&[0x58 + r.low()]);
    }

    pub(super) fn emit_mov_rbp_rsp(&mut self) {
        self.emit(&[0x48, 0x89, 0xE5]);
    }

    pub(super) fn emit_mov_rsp_rbp(&mut self) {
        self.emit(&[0x48, 0x89, 0xEC]);
    }

    pub(super) fn emit_lea_rsp_rbp(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x8D, 0x65, d8 as u8]); // lea rsp, [rbp + disp8]
        } else {
            self.emit(&[0x48, 0x8D, 0xA5]); // lea rsp, [rbp + disp32]
            self.emit_i32(disp);
        }
    }

    /// Emit 3-operand non-destructive `lea dst, [base + idx]` (returns false only if both are rsp).
    pub(super) fn emit_lea_add_rr(&mut self, dst: Reg, base: Reg, idx: Reg) -> bool {
        let (b, x) = if idx == Reg::Rsp {
            if base == Reg::Rsp {
                return false;
            }
            (idx, base)
        } else {
            (base, idx)
        };
        let rex = 0x48
            | if dst.hi() { 0x04 } else { 0 }
            | if x.hi() { 0x02 } else { 0 }
            | if b.hi() { 0x01 } else { 0 };
        let sib = (x.low() << 3) | b.low();
        if b.low() == 5 {
            // rbp / r13 as base requires explicit disp8 = 0
            self.emit(&[rex, 0x8D, 0x44 | (dst.low() << 3), sib, 0x00]);
        } else {
            self.emit(&[rex, 0x8D, 0x04 | (dst.low() << 3), sib]);
        }
        true
    }

    pub(super) fn emit_lea_reg_base_disp(&mut self, dst: Reg, base: Reg, disp: i32) {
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

    pub(super) fn emit_sub_rsp_imm32(&mut self, imm: i32) {
        self.emit_sub_reg_imm32(Reg::Rsp, imm);
    }

    pub(super) fn emit_mov_rr(&mut self, dst: Reg, src: Reg) {
        self.rex_w(src, dst);
        self.emit(&[0x89, 0xC0 | (src.low() << 3) | dst.low()]);
    }

    pub(super) fn emit_mov_edi_imm32(&mut self, imm: u32) {
        self.emit(&[0xBF]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    pub(super) fn emit_xor_edi_edi(&mut self) {
        self.emit(&[0x31, 0xFF]);
    }

    pub(super) fn emit_xor_esi_esi(&mut self) {
        self.emit(&[0x31, 0xF6]);
    }

    pub(super) fn emit_xor_edx_edx(&mut self) {
        self.emit(&[0x31, 0xD2]);
    }

    pub(super) fn emit_mov_esi_imm32(&mut self, imm: u32) {
        self.emit(&[0xBE]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    pub(super) fn emit_mov_edx_imm32(&mut self, imm: u32) {
        self.emit(&[0xBA]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    pub(super) fn emit_mov_r10d_imm32(&mut self, imm: u32) {
        self.emit(&[0x41, 0xBA]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    pub(super) fn emit_mov_r8_imm64(&mut self, imm: i64) {
        self.emit(&[0x49, 0xB8]);
        self.emit_i64(imm);
    }

    pub(super) fn emit_xor_r9d_r9d(&mut self) {
        self.emit(&[0x45, 0x31, 0xC9]);
    }

    pub(super) fn emit_mov_eax_imm32(&mut self, imm: u32) {
        self.emit(&[0xB8]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    pub(super) fn emit_mov_r_imm64(&mut self, dst: Reg, imm: i64) {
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

    pub(super) fn emit_mov_rax_str_fixup(&mut self, str_id: StrId) {
        self.emit(&[0x48, 0xB8]);
        let patch_offset = self.len();
        self.emit_i64(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: true,
            target: FixupTarget::StrAddr(str_id),
        });
    }

    pub(super) fn emit_mov_rax_iat_fixup(&mut self, import_idx: usize) {
        self.emit(&[0x48, 0xB8]);
        let patch_offset = self.len();
        self.emit_i64(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: true,
            target: FixupTarget::PeIat(import_idx),
        });
    }

    pub(super) fn emit_mov_reg_pe_bss_fixup(&mut self, dst: Reg) {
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

    pub(super) fn emit_lea_rax_rbp(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x8D, 0x45, d8 as u8]);
        } else {
            self.emit(&[0x48, 0x8D, 0x85]);
            self.emit_i32(disp);
        }
    }

    pub(super) fn emit_lea_rcx_rax(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8D, 0x88]);
        self.emit_i32(disp);
    }

    pub(super) fn emit_load_rax_mem(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8B, 0x80]);
        self.emit_i32(disp);
    }

    pub(super) fn emit_load_rax_mem_to(&mut self, dst: Reg, disp: i32) {
        let rex = 0x48 | if dst.hi() { 0x04 } else { 0 };
        self.emit(&[rex, 0x8B, 0x80 | (dst.low() << 3)]);
        self.emit_i32(disp);
    }

    /// `mov dst, [base + disp]` using compact disp0/disp8 encodings.
    pub(super) fn emit_load_reg_mem_to(&mut self, dst: Reg, base: Reg, disp: i32) {
        let rex = 0x48 | if dst.hi() { 0x04 } else { 0 } | if base.hi() { 0x01 } else { 0 };
        let needs_sib = base.low() == 4;
        if disp == 0 && base.low() != 5 {
            self.emit(&[rex, 0x8B, (dst.low() << 3) | base.low()]);
            if needs_sib {
                self.emit(&[0x24]);
            }
        } else if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[rex, 0x8B, 0x40 | (dst.low() << 3) | base.low()]);
            if needs_sib {
                self.emit(&[0x24]);
            }
            self.emit(&[d8 as u8]);
        } else {
            self.emit(&[rex, 0x8B, 0x80 | (dst.low() << 3) | base.low()]);
            if needs_sib {
                self.emit(&[0x24]);
            }
            self.emit_i32(disp);
        }
    }

    /// `mov rax/eax, [base + idx*(1 or 8)]` (for `base` and `idx` != `rsp`).
    pub(super) fn emit_load_idx_rax(&mut self, base: Reg, idx: Reg, is_u8: bool) {
        let rex = 0x40
            | (if !is_u8 { 8 } else { 0 })
            | (if idx.hi() { 2 } else { 0 })
            | (if base.hi() { 1 } else { 0 });
        let need_disp0 = base.low() == 5;
        let modrm = if need_disp0 { 0x44 } else { 0x04 };
        let sib_scale = if is_u8 { 0x00 } else { 0xC0 };
        let sib = sib_scale | (idx.low() << 3) | base.low();
        if is_u8 {
            if rex != 0x40 {
                self.emit(&[rex]);
            }
            self.emit(&[0x0F, 0xB6, modrm, sib]);
        } else {
            self.emit(&[rex, 0x8B, modrm, sib]);
        }
        if need_disp0 {
            self.emit(&[0x00]);
        }
    }

    /// `mov [base + idx*(1 or 8)], rcx/cl` (for `base` and `idx` != `rsp`).
    pub(super) fn emit_store_idx_rcx(&mut self, base: Reg, idx: Reg, is_u8: bool) {
        let rex = 0x40
            | (if !is_u8 { 8 } else { 0 })
            | (if idx.hi() { 2 } else { 0 })
            | (if base.hi() { 1 } else { 0 });
        let need_disp0 = base.low() == 5;
        let modrm = if need_disp0 { 0x4C } else { 0x0C };
        let sib_scale = if is_u8 { 0x00 } else { 0xC0 };
        let sib = sib_scale | (idx.low() << 3) | base.low();
        if is_u8 {
            if rex != 0x40 {
                self.emit(&[rex]);
            }
            self.emit(&[0x88, modrm, sib]);
        } else {
            self.emit(&[rex, 0x89, modrm, sib]);
        }
        if need_disp0 {
            self.emit(&[0x00]);
        }
    }

    pub(super) fn emit_jae_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x83]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    pub(super) fn emit_store_mem_rcx(&mut self, disp: i32) {
        self.emit(&[0x48, 0x89, 0x88]);
        self.emit_i32(disp);
    }

    pub(super) fn emit_store_rbp_rax(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x89, 0x45, d8 as u8]);
        } else {
            self.emit(&[0x48, 0x89, 0x85]);
            self.emit_i32(disp);
        }
    }

    pub(super) fn emit_store_rbp_rcx(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x89, 0x4D, d8 as u8]);
        } else {
            self.emit(&[0x48, 0x89, 0x8D]);
            self.emit_i32(disp);
        }
    }

    pub(super) fn emit_store_rbp_rdx(&mut self, disp: i32) {
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[0x48, 0x89, 0x55, d8 as u8]);
        } else {
            self.emit(&[0x48, 0x89, 0x95]);
            self.emit_i32(disp);
        }
    }

    pub(super) fn emit_load_reg_rbp(&mut self, dst: Reg, disp: i32) {
        let rex = 0x48 | if dst.hi() { 0x04 } else { 0 };
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[rex, 0x8B, 0x45 | (dst.low() << 3), d8 as u8]);
        } else {
            self.emit(&[rex, 0x8B, 0x85 | (dst.low() << 3)]);
            self.emit_i32(disp);
        }
    }

    pub(super) fn emit_store_rbp_arg(&mut self, disp: i32, reg: Reg) {
        let rex = 0x48 | if reg.hi() { 0x04 } else { 0 };
        if let Ok(d8) = i8::try_from(disp) {
            self.emit(&[rex, 0x89, 0x45 | (reg.low() << 3), d8 as u8]);
        } else {
            self.emit(&[rex, 0x89, 0x85 | (reg.low() << 3)]);
            self.emit_i32(disp);
        }
    }

    pub(super) fn emit_add_rr(&mut self, dst: Reg, src: Reg) {
        self.rex_w(src, dst);
        self.emit(&[0x01, 0xC0 | (src.low() << 3) | dst.low()]);
    }

    pub(super) fn emit_sub_rr(&mut self, dst: Reg, src: Reg) {
        self.rex_w(src, dst);
        self.emit(&[0x29, 0xC0 | (src.low() << 3) | dst.low()]);
    }

    pub(super) fn emit_cmp_rr(&mut self, lhs: Reg, rhs: Reg) {
        self.rex_w(rhs, lhs);
        self.emit(&[0x39, 0xC0 | (rhs.low() << 3) | lhs.low()]);
    }

    pub(super) fn emit_add_reg_imm32(&mut self, dst: Reg, imm: i32) {
        let rex = 0x48 | if dst.hi() { 0x01 } else { 0 };
        if let Ok(i8v) = i8::try_from(imm) {
            self.emit(&[rex, 0x83, 0xC0 | dst.low(), i8v as u8]);
        } else {
            self.emit(&[rex, 0x81, 0xC0 | dst.low()]);
            self.emit_i32(imm);
        }
    }

    pub(super) fn emit_sub_reg_imm32(&mut self, dst: Reg, imm: i32) {
        let rex = 0x48 | if dst.hi() { 0x01 } else { 0 };
        if let Ok(i8v) = i8::try_from(imm) {
            self.emit(&[rex, 0x83, 0xE8 | dst.low(), i8v as u8]);
        } else {
            self.emit(&[rex, 0x81, 0xE8 | dst.low()]);
            self.emit_i32(imm);
        }
    }

    pub(super) fn emit_cmp_reg_imm32(&mut self, lhs: Reg, imm: i32) {
        let rex = 0x48 | if lhs.hi() { 0x01 } else { 0 };
        if let Ok(i8v) = i8::try_from(imm) {
            self.emit(&[rex, 0x83, 0xF8 | lhs.low(), i8v as u8]);
        } else {
            self.emit(&[rex, 0x81, 0xF8 | lhs.low()]);
            self.emit_i32(imm);
        }
    }

    pub(super) fn emit_imul_rax_rcx(&mut self) {
        self.emit(&[0x48, 0x0F, 0xAF, 0xC1]);
    }

    pub(super) fn emit_imul_rr(&mut self, dst: Reg, src: Reg) {
        self.rex_w(dst, src);
        self.emit(&[0x0F, 0xAF, 0xC0 | (dst.low() << 3) | src.low()]);
    }

    pub(super) fn emit_imul_r_imm32(&mut self, dst: Reg, imm: i32) {
        self.rex_w(dst, dst);
        let modrm = 0xC0 | (dst.low() << 3) | dst.low();
        if let Ok(i8v) = i8::try_from(imm) {
            self.emit(&[0x6B, modrm, i8v as u8]);
        } else {
            self.emit(&[0x69, modrm]);
            self.emit_i32(imm);
        }
    }

    /// `and/or/xor dst, src` (`opcode`: 0x21=and, 0x09=or, 0x31=xor).
    pub(super) fn emit_bit_rr(&mut self, opcode: u8, dst: Reg, src: Reg) {
        self.rex_w(src, dst);
        self.emit(&[opcode, 0xC0 | (src.low() << 3) | dst.low()]);
    }

    /// `and/or/xor dst, imm32` (`ext`: 4=and, 1=or, 6=xor).
    pub(super) fn emit_bit_r_imm32(&mut self, ext: u8, dst: Reg, imm: i32) {
        let rex = 0x48 | if dst.hi() { 0x01 } else { 0 };
        let modrm = 0xC0 | (ext << 3) | dst.low();
        if let Ok(i8v) = i8::try_from(imm) {
            self.emit(&[rex, 0x83, modrm, i8v as u8]);
        } else {
            self.emit(&[rex, 0x81, modrm]);
            self.emit_i32(imm);
        }
    }

    /// `shl/shr/sar dst, imm8` (`ext`: 4=shl, 5=shr, 7=sar).
    pub(super) fn emit_shift_r_imm8(&mut self, ext: u8, dst: Reg, imm: u8) {
        let rex = 0x48 | if dst.hi() { 0x01 } else { 0 };
        let modrm = 0xC0 | (ext << 3) | dst.low();
        if imm == 1 {
            self.emit(&[rex, 0xD1, modrm]);
        } else {
            self.emit(&[rex, 0xC1, modrm, imm]);
        }
    }

    /// `lea dst, [src + src * (1 << scale_bits)]` for multipliers 3 (scale=1), 5 (scale=2), 9 (scale=3).
    /// Returns false if `src` is `rsp`/`r12` (cannot be used as a SIB index).
    pub(super) fn emit_lea_mul_359(&mut self, dst: Reg, src: Reg, scale_bits: u8) -> bool {
        if src.low() == 4 {
            return false;
        }
        let rex = 0x48 | if dst.hi() { 0x04 } else { 0 } | if src.hi() { 0x03 } else { 0 }; // REX.X | REX.B
        let sib = (scale_bits << 6) | (src.low() << 3) | src.low();
        if src.low() == 5 {
            self.emit(&[rex, 0x8D, 0x44 | (dst.low() << 3), sib, 0x00]);
        } else {
            self.emit(&[rex, 0x8D, 0x04 | (dst.low() << 3), sib]);
        }
        true
    }

    /// BMI2 `rorx dst32, src32, imm8` (zero-extends to 64-bit, preserves flags).
    pub(super) fn emit_rorx32(&mut self, dst: Reg, src: Reg, imm: u8) {
        let r = if dst.hi() { 0 } else { 0x80 };
        let b = if src.hi() { 0 } else { 0x20 };
        let byte1 = r | 0x40 | b | 0x03; // X=1, mmmmm=0F3A
        let modrm = 0xC0 | (dst.low() << 3) | src.low();
        self.emit(&[0xC4, byte1, 0x7B, 0xF0, modrm, imm & 31]);
    }

    pub(super) fn emit_cqo(&mut self) {
        self.emit(&[0x48, 0x99]);
    }

    pub(super) fn emit_idiv_rcx(&mut self) {
        self.emit(&[0x48, 0xF7, 0xF9]);
    }

    pub(super) fn emit_div_rcx(&mut self) {
        self.emit(&[0x48, 0xF7, 0xF1]);
    }

    pub(super) fn emit_neg_rax(&mut self) {
        self.emit(&[0x48, 0xF7, 0xD8]);
    }

    pub(super) fn emit_xor_rax_1(&mut self) {
        self.emit(&[0x48, 0x83, 0xF0, 0x01]);
    }

    pub(super) fn emit_setcc_al(&mut self, op: CmpOp) {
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

    pub(super) fn emit_usetcc_al(&mut self, op: CmpOp) {
        let opcode = match op {
            CmpOp::Eq => 0x94,
            CmpOp::NotEq => 0x95,
            CmpOp::Lt => 0x92,
            CmpOp::LtEq => 0x96,
            CmpOp::Gt => 0x97,
            CmpOp::GtEq => 0x93,
        };
        self.emit(&[0x0F, opcode, 0xC0]);
    }

    pub(super) fn emit_movzx_eax_al(&mut self) {
        self.emit(&[0x0F, 0xB6, 0xC0]);
    }

    pub(super) fn emit_test_rax_rax(&mut self) {
        self.emit(&[0x48, 0x85, 0xC0]);
    }

    pub(super) fn emit_call_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0xE8]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    pub(super) fn emit_jmp_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0xE9]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    pub(super) fn emit_jcc_fixup(&mut self, op: CmpOp, target: FixupTarget) {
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

    pub(super) fn emit_je_fixup(&mut self, target: FixupTarget) {
        self.emit_jcc_fixup(CmpOp::Eq, target);
    }

    pub(super) fn emit_jle_fixup(&mut self, target: FixupTarget) {
        self.emit_jcc_fixup(CmpOp::LtEq, target);
    }

    pub(super) fn emit_ja_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x87]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    pub(super) fn emit_jc_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x82]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    pub(super) fn emit_jo_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x80]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    pub(super) fn emit_syscall(&mut self) {
        self.emit(&[0x0F, 0x05]);
    }

    // x86-64-v3 BMI2 variable shifts (1 uop, non-flag-clobbering)
    pub(super) fn emit_shlx_rax_rcx(&mut self) {
        self.emit(&[0xC4, 0xE2, 0xF1, 0xF7, 0xC0]); // shlx rax, rax, rcx
    }
    pub(super) fn emit_sarx_rax_rcx(&mut self) {
        self.emit(&[0xC4, 0xE2, 0xF2, 0xF7, 0xC0]); // sarx rax, rax, rcx
    }
    pub(super) fn emit_sar_rax_imm8(&mut self, imm: u8) {
        self.emit(&[0x48, 0xC1, 0xF8, imm]); // sar rax, imm8
    }

    // x86-64-v3 AVX2 256-bit string compare helpers
    pub(super) fn emit_vmovdqu_ymm0_rdi(&mut self) {
        self.emit(&[0xC5, 0xFE, 0x6F, 0x07]); // vmovdqu ymm0, [rdi]
    }
    pub(super) fn emit_vpcmpeqb_ymm0_rsi(&mut self) {
        self.emit(&[0xC5, 0xFD, 0x74, 0x06]); // vpcmpeqb ymm0, ymm0, [rsi]
    }
    pub(super) fn emit_vpmovmskb_eax_ymm0(&mut self) {
        self.emit(&[0xC5, 0xFD, 0xD7, 0xC0]); // vpmovmskb eax, ymm0
    }
    pub(super) fn emit_vzeroupper(&mut self) {
        self.emit(&[0xC5, 0xF8, 0x77]); // vzeroupper
    }

    pub(super) fn emit_ud2(&mut self) {
        self.emit(&[0x0F, 0x0B]);
    }

    pub(super) fn emit_ret(&mut self) {
        self.emit(&[0xC3]);
    }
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
        enc.emit_shift_r_imm8(4, Reg::Rax, 3);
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
                0x48, 0xC1, 0xE0, 0x03, // shl rax, 3
                0x48, 0xC1, 0xF8, 0x02, // sar rax, 2
                0xC5, 0xFE, 0x6F, 0x07, // vmovdqu ymm0, [rdi]
                0xC5, 0xFD, 0x74, 0x06, // vpcmpeqb ymm0, ymm0, [rsi]
                0xC5, 0xFD, 0xD7, 0xC0, // vpmovmskb eax, ymm0
                0xC5, 0xF8, 0x77, // vzeroupper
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
                0x48, 0x8D, 0x7B, 0xFF, // lea rdi, [rbx - 1]
                0x49, 0x8D, 0x7C, 0x24, 0xFE, // lea rdi, [r12 - 2]
                0x48, 0x8B, 0x45, 0xF8, // mov rax, [rbp - 8]
                0x48, 0x89, 0x45, 0xF0, // mov [rbp - 16], rax
            ]
        );
    }

    #[test]
    fn encoder_matches_inplace_alu_and_rorx_bytes() {
        let mut enc = Encoder::new();
        enc.emit_imul_r_imm32(Reg::Rbx, 3);
        enc.emit_bit_r_imm32(4, Reg::R12, 0x7F); // and r12, 0x7f
        enc.emit_shift_r_imm8(4, Reg::R13, 1); // shl r13, 1
        assert!(enc.emit_lea_mul_359(Reg::Rax, Reg::Rbx, 1)); // lea rax, [rbx + rbx*2]
        assert!(enc.emit_lea_mul_359(Reg::Rax, Reg::R13, 2)); // lea rax, [r13 + r13*4 + 0]
        enc.emit_rorx32(Reg::Rax, Reg::Rbx, 7); // rorx eax, ebx, 7
        assert_eq!(
            enc.code,
            vec![
                0x48, 0x6B, 0xDB, 0x03, // imul rbx, rbx, 3
                0x49, 0x83, 0xE4, 0x7F, // and r12, 0x7f
                0x49, 0xD1, 0xE5, // shl r13, 1
                0x48, 0x8D, 0x04, 0x5B, // lea rax, [rbx + rbx*2]
                0x4B, 0x8D, 0x44, 0xAD, 0x00, // lea rax, [r13 + r13*4 + 0]
                0xC4, 0xE3, 0x7B, 0xF0, 0xC3, 0x07, // rorx eax, ebx, 7
            ]
        );
    }
}
