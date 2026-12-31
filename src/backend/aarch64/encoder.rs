use super::{Fixup, FixupKind, FixupTarget, SP, X13, X29};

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

    pub(super) fn byte_len(&self) -> usize {
        self.code.len()
    }

    pub(super) fn word_len(&self) -> usize {
        self.code.len() / 4
    }

    pub(super) fn emit_u32(&mut self, insn: u32) {
        self.code.extend_from_slice(&insn.to_le_bytes());
    }

    pub(super) fn emit_svc(&mut self, imm16: u32) {
        self.emit_u32(0xD400_0001 | ((imm16 & 0xFFFF) << 5));
    }

    pub(super) fn emit_brk0(&mut self) {
        self.emit_u32(0xD420_0000);
    }

    pub(super) fn emit_mov_rr(&mut self, dst: u32, src: u32) {
        self.emit_u32(0xAA00_03E0 | (src << 16) | dst);
    }

    pub(super) fn emit_mov_imm64(&mut self, dst: u32, val: i64) {
        let u = val as u64;
        self.emit_u32(0xD280_0000 | ((u & 0xFFFF) as u32) << 5 | dst); // movz
        for hw in 1..4u32 {
            let chunk = ((u >> (hw * 16)) & 0xFFFF) as u32;
            if chunk != 0 {
                self.emit_u32(0xF280_0000 | (hw << 21) | (chunk << 5) | dst); // movk
            }
        }
    }

    pub(super) fn emit_add(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x8B00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_adds(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xAB00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_sub(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xCB00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_subs(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xEB00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_add_imm12(&mut self, dst: u32, src: u32, imm12: u32) {
        self.emit_u32(0x9100_0000 | ((imm12 & 0xFFF) << 10) | (src << 5) | dst);
    }

    pub(super) fn emit_add_rr(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x8B00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_sub_rr(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xCB00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_sub_imm12(&mut self, dst: u32, src: u32, imm12: u32) {
        self.emit_u32(0xD100_0000 | ((imm12 & 0xFFF) << 10) | (src << 5) | dst);
    }

    pub(super) fn emit_sub_sp(&mut self, bytes: i64) {
        if bytes <= 4095 {
            self.emit_sub_imm12(SP, SP, bytes as u32);
        } else {
            self.emit_mov_imm64(X13, bytes);
            self.emit_u32(0xCB20_63E0 | (X13 << 16) | SP); // sub sp, sp, x13
        }
    }

    pub(super) fn emit_add_sp(&mut self, bytes: i64) {
        if bytes <= 4095 {
            self.emit_add_imm12(SP, SP, bytes as u32);
        } else {
            self.emit_mov_imm64(X13, bytes);
            self.emit_u32(0x8B20_63E0 | (X13 << 16) | SP); // add sp, sp, x13
        }
    }

    pub(super) fn emit_mul(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x9B00_7C00 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_sdiv(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x9AC0_0C00 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_udiv(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x9AC0_0800 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_msub(&mut self, dst: u32, n: u32, m: u32, a: u32) {
        self.emit_u32(0x9B00_8000 | (m << 16) | (a << 10) | (n << 5) | dst);
    }

    pub(super) fn emit_and(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0x8A00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_orr(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xAA00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_eor(&mut self, dst: u32, a: u32, b: u32) {
        self.emit_u32(0xCA00_0000 | (b << 16) | (a << 5) | dst);
    }

    pub(super) fn emit_cmp_rr(&mut self, a: u32, b: u32) {
        self.emit_u32(0xEB00_001F | (b << 16) | (a << 5));
    }

    pub(super) fn emit_cmp_reg_imm0(&mut self, a: u32) {
        self.emit_u32(0xF100_001F | (a << 5));
    }

    pub(super) fn emit_cset(&mut self, dst: u32, cond: u32) {
        let inv = cond ^ 1;
        self.emit_u32(0x9A9F_07E0 | (inv << 12) | dst);
    }

    pub(super) fn emit_ldr_uimm(&mut self, rt: u32, rn: u32, word_off: u32) {
        self.emit_u32(0xF940_0000 | ((word_off & 0xFFF) << 10) | (rn << 5) | rt);
    }

    pub(super) fn emit_str_uimm(&mut self, rt: u32, rn: u32, word_off: u32) {
        self.emit_u32(0xF900_0000 | ((word_off & 0xFFF) << 10) | (rn << 5) | rt);
    }

    pub(super) fn emit_ldr_reg_off(&mut self, rt: u32, rn: u32, rm: u32) {
        self.emit_u32(0xF860_6800 | (rm << 16) | (rn << 5) | rt);
    }

    pub(super) fn emit_str_reg_off(&mut self, rt: u32, rn: u32, rm: u32) {
        self.emit_u32(0xF820_6800 | (rm << 16) | (rn << 5) | rt);
    }

    pub(super) fn emit_addr_fp(&mut self, dst: u32, disp: i32) {
        if (0..=4095).contains(&disp) {
            self.emit_add_imm12(dst, X29, disp as u32);
        } else if disp < 0 && -disp <= 4095 {
            self.emit_sub_imm12(dst, X29, (-disp) as u32);
        } else {
            self.emit_mov_imm64(dst, disp as i64);
            self.emit_add(dst, X29, dst);
        }
    }

    pub(super) fn emit_load_fp(&mut self, dst: u32, disp: i32) {
        if (-256..=255).contains(&disp) {
            let imm9 = (disp as u32) & 0x1FF;
            self.emit_u32(0xF840_0000 | (imm9 << 12) | (X29 << 5) | dst); // ldur
        } else {
            self.emit_mov_imm64(X13, disp as i64);
            self.emit_ldr_reg_off(dst, X29, X13);
        }
    }

    pub(super) fn emit_store_fp(&mut self, src: u32, disp: i32) {
        if (-256..=255).contains(&disp) {
            let imm9 = (disp as u32) & 0x1FF;
            self.emit_u32(0xF800_0000 | (imm9 << 12) | (X29 << 5) | src); // stur
        } else {
            self.emit_mov_imm64(X13, disp as i64);
            self.emit_str_reg_off(src, X29, X13);
        }
    }

    pub(super) fn emit_b_imm(&mut self, rel_words: i32) {
        self.emit_u32(0x1400_0000 | ((rel_words as u32) & 0x03FF_FFFF));
    }

    pub(super) fn emit_bcond_imm(&mut self, cond: u32, rel_words: i32) {
        self.emit_u32(0x5400_0000 | (((rel_words as u32) & 0x7_FFFF) << 5) | cond);
    }

    pub(super) fn emit_b_fixup(&mut self, target: FixupTarget) {
        let word_offset = self.word_len();
        self.emit_u32(0);
        self.fixups.push(Fixup {
            word_offset,
            kind: FixupKind::B,
            target,
        });
    }

    pub(super) fn emit_bl_fixup(&mut self, target: FixupTarget) {
        let word_offset = self.word_len();
        self.emit_u32(0);
        self.fixups.push(Fixup {
            word_offset,
            kind: FixupKind::Bl,
            target,
        });
    }

    pub(super) fn emit_bcond_fixup(&mut self, cond: u32, target: FixupTarget) {
        let word_offset = self.word_len();
        self.emit_u32(0);
        self.fixups.push(Fixup {
            word_offset,
            kind: FixupKind::BCond(cond),
            target,
        });
    }

    pub(super) fn emit_adr_fixup(&mut self, rd: u32, target: FixupTarget) {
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
    use super::{super::X0, Encoder};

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
