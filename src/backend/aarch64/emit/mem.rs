use crate::ir::*;

use super::super::*;
use super::EmitCtx;

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_mem(&mut self, inst: &Inst) -> bool {
        match inst {
                Inst::RegionEnter { state_slot } => {
                    let base_disp = self.slot_disp(*state_slot);
                    self.enc.emit_mov_imm64(X0, 0);
                    self.enc.emit_mov_imm64(X1, REGION_BYTES);
                    self.enc.emit_mov_imm64(X2, 3); // PROT_READ | PROT_WRITE
                    self.enc.emit_mov_imm64(X3, self.abi.mmap_flags as i64);
                    self.enc.emit_mov_imm64(X4, -1);
                    self.enc.emit_mov_imm64(X5, 0);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_mmap as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    self.enc.emit_cmp_reg_imm0(X0);
                    self.enc.emit_bcond_fixup(COND_LE, FixupTarget::Trap);
                    // Init chunk header: [x0 + 0] = prev (0), [x0 + 8] = REGION_BYTES
                    self.enc.emit_str_uimm(XZR, X0, 0);
                    self.enc.emit_mov_imm64(X9, REGION_BYTES);
                    self.enc.emit_str_uimm(X9, X0, 1);
                    self.enc.emit_store_fp(X0, base_disp);
                    self.enc.emit_add_imm12(X9, X0, 16);
                    self.enc.emit_store_fp(X9, base_disp + 8);
                }
                Inst::RegionAlloc {
                    dst,
                    state_slot,
                    size,
                } => {
                    let base_disp = self.slot_disp(*state_slot);
                    self.enc.emit_load_fp(X9, base_disp + 8); // cursor
                    self.enc.emit_mov_imm64(X10, *size as i64);
                    self.enc.emit_add(X12, X9, X10); // next cursor
                    self.enc.emit_load_fp(X11, base_disp); // base
                    self.enc.emit_ldr_uimm(X13, X11, 1); // chunk_size
                    self.enc.emit_add(X11, X11, X13); // end
                    self.enc.emit_cmp_rr(X12, X11);
                    self.enc.emit_bcond_imm(COND_HI, 3); // slow path if > end
                    self.enc.emit_store_fp(X12, base_disp + 8);
                    self.enc.emit_b_imm(5); // skip slow path (4 insns)
                    self.enc.emit_addr_fp(X0, base_disp);
                    self.enc.emit_mov_imm64(X1, *size as i64);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                    self.enc.emit_mov_rr(X9, X0);
                    self.store_vreg( X9, *dst);
                }
                Inst::RegionExit { state_slot } => {
                    let base_disp = self.slot_disp(*state_slot);
                    self.enc.emit_load_fp(X0, base_disp);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_region_free".to_string()));
                }
                Inst::StrEq {
                    dst,
                    a_ptr,
                    a_len,
                    b_ptr,
                    b_len,
                } => {
                    self.load_vreg( X0, *a_ptr);
                    self.load_vreg( X1, *a_len);
                    self.load_vreg( X2, *b_ptr);
                    self.load_vreg( X3, *b_len);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_str_eq".to_string()));
                    self.store_vreg( X0, *dst);
                }
                Inst::StrByteAt { dst, ptr, len, idx } => {
                    self.load_vreg( X9, *ptr);
                    self.load_vreg( X10, *len);
                    self.load_vreg( X11, *idx);
                    self.enc.emit_cmp_rr(X11, X10);
                    self.enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap); // unsigned idx >= len
                    self.enc.emit_u32(0x3860_6800 | (X11 << 16) | (X9 << 5) | X9); // ldrb w9, [x9, x11]
                    self.store_vreg( X9, *dst);
                }
                Inst::PtrReadU8 { dst, ptr } => {
                    self.load_vreg(X9, *ptr);
                    self.enc.emit_u32(0x3940_0000 | (X9 << 5) | X9); // ldrb w9, [x9]
                    self.store_vreg(X9, *dst);
                }
                Inst::StrSlice {
                    dst_ptr,
                    dst_len,
                    ptr,
                    len,
                    start,
                    end,
                } => {
                    self.load_vreg( X9, *ptr);
                    self.load_vreg( X10, *len);
                    self.load_vreg( X11, *start);
                    self.load_vreg( X12, *end);
                    self.enc.emit_cmp_rr(X12, X10);
                    self.enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    self.enc.emit_cmp_rr(X11, X12);
                    self.enc.emit_bcond_fixup(COND_HI, FixupTarget::Trap);
                    self.enc.emit_add(X9, X9, X11);
                    self.enc.emit_sub(X12, X12, X11);
                    self.store_vreg( X9, *dst_ptr);
                    self.store_vreg( X12, *dst_len);
                }
                Inst::VecNew {
                    dst,
                    state_slot,
                    cap,
                    is_u8,
                } => {
                    let base_disp = self.slot_disp(*state_slot);
                    self.load_vreg( X10, *cap);
                    self.enc.emit_cmp_reg_imm0(X10);
                    self.enc.emit_bcond_fixup(COND_LT, FixupTarget::Trap);
                    if *is_u8 {
                        // bytes = ((cap + 7) & !7) + 32
                        self.enc.emit_add_imm12(X11, X10, 7);
                        self.enc.emit_u32(0x927D_F000 | (X11 << 5) | X11); // and x11, x11, #~7
                    } else {
                        // bytes = cap * 8 + 32
                        self.enc.emit_u32(0xD37D_F000 | (X10 << 5) | X11); // lsl x11, x10, #3
                    }
                    self.enc.emit_add_imm12(X11, X11, 32);
                    self.enc.emit_load_fp(X9, base_disp + 8); // cursor
                    self.enc.emit_load_fp(X13, base_disp); // base
                    self.enc.emit_ldr_uimm(X12, X13, 1); // chunk_size
                    self.enc.emit_add(X13, X13, X12); // end
                    self.enc.emit_add(X12, X9, X11); // next cursor
                    self.enc.emit_cmp_rr(X12, X13);
                    self.enc.emit_bcond_imm(COND_HI, 3); // slow path
                    self.enc.emit_store_fp(X12, base_disp + 8);
                    self.enc.emit_b_imm(6); // skip slow path (5 insns)
                    self.enc.emit_addr_fp(X0, base_disp);
                    self.enc.emit_mov_rr(X1, X11);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                    self.enc.emit_mov_rr(X9, X0);
                    self.load_vreg( X10, *cap);
                    // header: [x9+0]=x9+32, [x9+8]=0, [x9+16]=cap, [x9+24]=&state_slot
                    self.enc.emit_add_imm12(X12, X9, 32);
                    self.enc.emit_str_uimm(X12, X9, 0);
                    self.enc.emit_str_uimm(XZR, X9, 1);
                    self.enc.emit_str_uimm(X10, X9, 2);
                    self.enc.emit_addr_fp(X12, base_disp);
                    self.enc.emit_str_uimm(X12, X9, 3);
                    self.store_vreg( X9, *dst);
                }
                Inst::VecPush { vec_ptr, val, is_u8 } => {
                    self.load_vreg( X9, *vec_ptr);
                    self.enc.emit_ldr_uimm(X10, X9, 1); // len
                    self.enc.emit_ldr_uimm(X11, X9, 2); // cap
                    self.enc.emit_cmp_rr(X10, X11);
                    self.enc.emit_bcond_imm(COND_CS, 2); // slow path if len >= cap
                    self.enc.emit_b_imm(if *is_u8 { 6 } else { 5 }); // skip slow path
                    self.enc.emit_mov_rr(X0, X9);
                    if *is_u8 {
                        self.enc.emit_add_imm12(X1, X10, 1);
                        self.enc.emit_bl_fixup(FixupTarget::Func("__zev_sbuf_grow".to_string()));
                    } else {
                        self.enc.emit_bl_fixup(FixupTarget::Func("__zev_vec_grow".to_string()));
                    }
                    self.load_vreg( X9, *vec_ptr);
                    self.enc.emit_ldr_uimm(X10, X9, 1); // reload len
                    self.enc.emit_ldr_uimm(X11, X9, 0); // data_ptr
                    self.load_vreg( X12, *val);
                    if *is_u8 {
                        self.enc.emit_u32(0x3820_6800 | (X10 << 16) | (X11 << 5) | X12); // strb w12, [x11, x10]
                    } else {
                        self.enc.emit_u32(0xF820_7800 | (X10 << 16) | (X11 << 5) | X12); // str x12, [x11, x10, lsl #3]
                    }
                    self.enc.emit_add_imm12(X10, X10, 1);
                    self.enc.emit_str_uimm(X10, X9, 1);
                }
                Inst::VecGet { dst, vec_ptr, idx, is_u8, checked } => {
                    self.load_vreg( X9, *vec_ptr);
                    self.load_vreg( X11, *idx);
                    if *checked {
                        self.enc.emit_ldr_uimm(X10, X9, 1); // len
                        self.enc.emit_cmp_rr(X11, X10);
                        self.enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);
                    }
                    self.enc.emit_ldr_uimm(X10, X9, 0); // data_ptr
                    if *is_u8 {
                        self.enc.emit_u32(0x3860_6800 | (X11 << 16) | (X10 << 5) | X9); // ldrb w9, [x10, x11]
                    } else {
                        self.enc.emit_u32(0xF860_7800 | (X11 << 16) | (X10 << 5) | X9); // ldr x9, [x10, x11, lsl #3]
                    }
                    self.store_vreg( X9, *dst);
                }
                Inst::VecSet { vec_ptr, idx, val, is_u8, checked } => {
                    self.load_vreg( X9, *vec_ptr);
                    self.load_vreg( X11, *idx);
                    if *checked {
                        self.enc.emit_ldr_uimm(X10, X9, 1); // len
                        self.enc.emit_cmp_rr(X11, X10);
                        self.enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);
                    }
                    self.enc.emit_ldr_uimm(X10, X9, 0); // data_ptr
                    self.load_vreg( X12, *val);
                    if *is_u8 {
                        self.enc.emit_u32(0x3820_6800 | (X11 << 16) | (X10 << 5) | X12); // strb w12, [x10, x11]
                    } else {
                        self.enc.emit_u32(0xF820_7800 | (X11 << 16) | (X10 << 5) | X12); // str x12, [x10, x11, lsl #3]
                    }
                }
                Inst::BoundsCheck { idx, len } => {
                    self.load_vreg(X11, *idx);
                    self.load_vreg(X10, *len);
                    self.enc.emit_cmp_rr(X11, X10);
                    self.enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);
                }
                Inst::LoadIdx { dst, base, idx, is_u8 } => {
                    self.load_vreg(X10, *base);
                    self.load_vreg(X11, *idx);
                    if *is_u8 {
                        self.enc.emit_u32(0x3860_6800 | (X11 << 16) | (X10 << 5) | X9); // ldrb w9, [x10, x11]
                    } else {
                        self.enc.emit_u32(0xF860_7800 | (X11 << 16) | (X10 << 5) | X9); // ldr x9, [x10, x11, lsl #3]
                    }
                    self.store_vreg(X9, *dst);
                }
                Inst::StoreIdx { base, idx, val, is_u8 } => {
                    self.load_vreg(X10, *base);
                    self.load_vreg(X11, *idx);
                    self.load_vreg(X12, *val);
                    if *is_u8 {
                        self.enc.emit_u32(0x3820_6800 | (X11 << 16) | (X10 << 5) | X12); // strb w12, [x10, x11]
                    } else {
                        self.enc.emit_u32(0xF820_7800 | (X11 << 16) | (X10 << 5) | X12); // str x12, [x10, x11, lsl #3]
                    }
                }
                Inst::VecLen { dst, vec_ptr } => {
                    self.load_vreg( X9, *vec_ptr);
                    self.enc.emit_ldr_uimm(X9, X9, 1);
                    self.store_vreg( X9, *dst);
                }
                Inst::VecCap { dst, vec_ptr } => {
                    self.load_vreg( X9, *vec_ptr);
                    self.enc.emit_ldr_uimm(X9, X9, 2);
                    self.store_vreg( X9, *dst);
                }
                Inst::VecClear { vec_ptr } => {
                    self.load_vreg( X9, *vec_ptr);
                    self.enc.emit_str_uimm(XZR, X9, 1);
                }
                Inst::VecPop { dst, vec_ptr, is_u8 } => {
                    self.load_vreg( X9, *vec_ptr);
                    self.enc.emit_ldr_uimm(X10, X9, 1); // len
                    self.enc.emit_cmp_reg_imm0(X10);
                    self.enc.emit_bcond_fixup(COND_EQ, FixupTarget::Trap);
                    self.enc.emit_sub_imm12(X10, X10, 1);
                    self.enc.emit_str_uimm(X10, X9, 1);
                    self.enc.emit_ldr_uimm(X11, X9, 0); // data_ptr
                    if *is_u8 {
                        self.enc.emit_u32(0x3860_6800 | (X10 << 16) | (X11 << 5) | X9); // ldrb w9, [x11, x10]
                    } else {
                        self.enc.emit_u32(0xF860_7800 | (X10 << 16) | (X11 << 5) | X9); // ldr x9, [x11, x10, lsl #3]
                    }
                    self.store_vreg( X9, *dst);
                }
                Inst::SBufNew {
                    dst,
                    state_slot,
                    cap,
                } => {
                    let base_disp = self.slot_disp(*state_slot);
                    self.load_vreg( X10, *cap);
                    self.enc.emit_cmp_reg_imm0(X10);
                    self.enc.emit_bcond_fixup(COND_LT, FixupTarget::Trap);
                    // aligned = (cap + 39) & !7 (32-byte header + 8-byte alignment)
                    self.enc.emit_add_imm12(X11, X10, 39);
                    self.enc.emit_mov_imm64(X12, -8);
                    self.enc.emit_and(X11, X11, X12);
                    self.enc.emit_load_fp(X9, base_disp + 8); // cursor
                    self.enc.emit_add(X12, X9, X11); // next cursor
                    self.enc.emit_load_fp(X11, base_disp); // base
                    self.enc.emit_ldr_uimm(X13, X11, 1); // chunk_size
                    self.enc.emit_add(X11, X11, X13); // chunk_end
                    self.enc.emit_cmp_rr(X12, X11);
                    let b_grow = self.enc.word_len();
                    self.enc.emit_bcond_imm(COND_HI, 0);
                    self.enc.emit_store_fp(X12, base_disp + 8);
                    let b_hdr = self.enc.word_len();
                    self.enc.emit_b_imm(0);
                    let grow_lbl = self.enc.word_len();
                    self.enc.emit_addr_fp(X0, base_disp);
                    self.enc.emit_sub_sp(16);
                    self.enc.emit_str_uimm(X10, SP, 0); // save cap
                    self.enc.emit_add_imm12(X1, X10, 39);
                    self.enc.emit_mov_imm64(X12, -8);
                    self.enc.emit_and(X1, X1, X12);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                    self.enc.emit_mov_rr(X9, X0);
                    self.enc.emit_ldr_uimm(X10, SP, 0); // restore cap
                    self.enc.emit_add_sp(16);
                    let hdr_lbl = self.enc.word_len();
                    let rel_grow = (grow_lbl as i32) - (b_grow as i32);
                    let grow_insn = 0x5400_0000u32 | (((rel_grow as u32) & 0x7FFFF) << 5) | COND_HI;
                    self.enc.code[b_grow * 4..b_grow * 4 + 4].copy_from_slice(&grow_insn.to_le_bytes());
                    let rel_hdr = (hdr_lbl as i32) - (b_hdr as i32);
                    let hdr_insn = 0x1400_0000u32 | ((rel_hdr as u32) & 0x03FF_FFFF);
                    self.enc.code[b_hdr * 4..b_hdr * 4 + 4].copy_from_slice(&hdr_insn.to_le_bytes());
                    // 32-byte header: [x9+0]=x9+32, [x9+8]=0, [x9+16]=cap, [x9+24]=&state_slot
                    self.enc.emit_add_imm12(X12, X9, 32);
                    self.enc.emit_str_uimm(X12, X9, 0);
                    self.enc.emit_str_uimm(XZR, X9, 1);
                    self.enc.emit_str_uimm(X10, X9, 2);
                    self.enc.emit_addr_fp(X12, base_disp);
                    self.enc.emit_str_uimm(X12, X9, 3);
                    self.store_vreg( X9, *dst);
                }
                Inst::SBufPushStr {
                    buf_ptr,
                    str_ptr,
                    str_len,
                } => {
                    self.load_vreg( X9, *buf_ptr);
                    self.load_vreg( X10, *str_ptr);
                    self.load_vreg( X11, *str_len);
                    self.enc.emit_ldr_uimm(X12, X9, 1); // len
                    self.enc.emit_ldr_uimm(X13, X9, 2); // cap
                    self.enc.emit_adds(X12, X12, X11); // new_len
                    self.enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap); // unsigned overflow
                    self.enc.emit_cmp_rr(X12, X13);
                    let b_grow = self.enc.word_len();
                    self.enc.emit_bcond_imm(COND_HI, 0);
                    let b_copy = self.enc.word_len();
                    self.enc.emit_b_imm(0);
                    let grow_lbl = self.enc.word_len();
                    self.enc.emit_sub_sp(32);
                    self.enc.emit_str_uimm(X9, SP, 0);
                    self.enc.emit_str_uimm(X10, SP, 1);
                    self.enc.emit_str_uimm(X11, SP, 2);
                    self.enc.emit_str_uimm(X12, SP, 3);
                    self.enc.emit_mov_rr(X0, X9);
                    self.enc.emit_mov_rr(X1, X12);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_sbuf_grow".to_string()));
                    self.enc.emit_ldr_uimm(X9, SP, 0);
                    self.enc.emit_ldr_uimm(X10, SP, 1);
                    self.enc.emit_ldr_uimm(X11, SP, 2);
                    self.enc.emit_ldr_uimm(X12, SP, 3);
                    self.enc.emit_add_sp(32);
                    let copy_lbl = self.enc.word_len();
                    let rel_grow = (grow_lbl as i32) - (b_grow as i32);
                    let grow_insn = 0x5400_0000u32 | (((rel_grow as u32) & 0x7FFFF) << 5) | COND_HI;
                    self.enc.code[b_grow * 4..b_grow * 4 + 4].copy_from_slice(&grow_insn.to_le_bytes());
                    let rel_copy = (copy_lbl as i32) - (b_copy as i32);
                    let copy_insn = 0x1400_0000u32 | ((rel_copy as u32) & 0x03FF_FFFF);
                    self.enc.code[b_copy * 4..b_copy * 4 + 4].copy_from_slice(&copy_insn.to_le_bytes());
                    // dst_byte = data_ptr + old_len
                    self.enc.emit_ldr_uimm(X13, X9, 0); // data_ptr
                    self.enc.emit_ldr_uimm(X0, X9, 1); // old_len
                    self.enc.emit_add(X13, X13, X0);
                    // copy x11 bytes from x10 to x13
                    let cp_loop = self.enc.word_len();
                    self.enc.emit_cmp_reg_imm0(X11);
                    self.enc.emit_bcond_imm(COND_EQ, 6); // skip 5 insns
                    self.enc.emit_u32(0x3940_0000 | (X10 << 5) | X0); // ldrb w0, [x10]
                    self.enc.emit_u32(0x3900_0000 | (X13 << 5) | X0); // strb w0, [x13]
                    self.enc.emit_add_imm12(X10, X10, 1);
                    self.enc.emit_add_imm12(X13, X13, 1);
                    self.enc.emit_sub_imm12(X11, X11, 1);
                    let cp_back = (cp_loop as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_b_imm(cp_back);
                    self.enc.emit_str_uimm(X12, X9, 1); // store new_len
                }
                Inst::VecSumI64 { dst, base, len } => {
                    self.load_vreg(X9, *base);
                    self.load_vreg(X10, *len);
                    self.enc.emit_mov_imm64(X11, 0);
                    let lp = self.enc.word_len();
                    self.enc.emit_cmp_reg_imm0(X10);
                    self.enc.emit_bcond_imm(COND_LE, 5);
                    self.enc.emit_ldr_uimm(X12, X9, 0);
                    self.enc.emit_add(X11, X11, X12);
                    self.enc.emit_add_imm12(X9, X9, 8);
                    self.enc.emit_sub_imm12(X10, X10, 1);
                    let back = (lp as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_b_imm(back);
                    self.store_vreg(X11, *dst);
                }
                Inst::VecSumF64 { dst, base, len } => {
                    self.load_vreg(X9, *base);
                    self.load_vreg(X10, *len);
                    self.enc.emit_mov_imm64(X11, 0);
                    self.enc.emit_u32(0x9E67_0000 | (X11 << 5)); // fmov d0, x11 (0.0)
                    let lp = self.enc.word_len();
                    self.enc.emit_cmp_reg_imm0(X10);
                    self.enc.emit_bcond_imm(COND_LE, 6);
                    self.enc.emit_ldr_uimm(X12, X9, 0);
                    self.enc.emit_u32(0x9E67_0000 | (X12 << 5) | 1); // fmov d1, x12
                    self.enc.emit_u32(0x1E61_2800); // fadd d0, d0, d1
                    self.enc.emit_add_imm12(X9, X9, 8);
                    self.enc.emit_sub_imm12(X10, X10, 1);
                    let back = (lp as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_b_imm(back);
                    self.enc.emit_u32(0x9E66_0000 | X11); // fmov x11, d0
                    self.store_vreg(X11, *dst);
                }
                Inst::VecCopy {
                    dst_base,
                    src_base,
                    len,
                    is_u8,
                } => {
                    self.load_vreg(X9, *dst_base);
                    self.load_vreg(X10, *src_base);
                    self.load_vreg(X11, *len);
                    let lp = self.enc.word_len();
                    self.enc.emit_cmp_reg_imm0(X11);
                    self.enc.emit_bcond_imm(COND_LE, 6);
                    if *is_u8 {
                        self.enc.emit_u32(0x3940_0000 | (X10 << 5) | X12); // ldrb w12, [x10]
                        self.enc.emit_u32(0x3900_0000 | (X9 << 5) | X12); // strb w12, [x9]
                        self.enc.emit_add_imm12(X10, X10, 1);
                        self.enc.emit_add_imm12(X9, X9, 1);
                    } else {
                        self.enc.emit_ldr_uimm(X12, X10, 0);
                        self.enc.emit_str_uimm(X12, X9, 0);
                        self.enc.emit_add_imm12(X10, X10, 8);
                        self.enc.emit_add_imm12(X9, X9, 8);
                    }
                    self.enc.emit_sub_imm12(X11, X11, 1);
                    let back = (lp as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_b_imm(back);
                }
                Inst::SBufClear { buf_ptr } => {
                    self.load_vreg(X9, *buf_ptr);
                    self.enc.emit_str_uimm(XZR, X9, 1); // len = 0
                }
                Inst::SBufPushByte { buf_ptr, byte } => {
                    self.load_vreg( X9, *buf_ptr);
                    self.load_vreg( X10, *byte);
                    self.enc.emit_ldr_uimm(X11, X9, 1); // len
                    self.enc.emit_ldr_uimm(X12, X9, 2); // cap
                    self.enc.emit_cmp_rr(X11, X12);
                    let b_grow = self.enc.word_len();
                    self.enc.emit_bcond_imm(COND_CS, 0);
                    let b_write = self.enc.word_len();
                    self.enc.emit_b_imm(0);
                    let grow_lbl = self.enc.word_len();
                    self.enc.emit_sub_sp(32);
                    self.enc.emit_str_uimm(X9, SP, 0);
                    self.enc.emit_str_uimm(X10, SP, 1);
                    self.enc.emit_str_uimm(X11, SP, 2);
                    self.enc.emit_mov_rr(X0, X9);
                    self.enc.emit_add_imm12(X1, X11, 1);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_sbuf_grow".to_string()));
                    self.enc.emit_ldr_uimm(X9, SP, 0);
                    self.enc.emit_ldr_uimm(X10, SP, 1);
                    self.enc.emit_ldr_uimm(X11, SP, 2);
                    self.enc.emit_add_sp(32);
                    let write_lbl = self.enc.word_len();
                    let rel_grow = (grow_lbl as i32) - (b_grow as i32);
                    let grow_insn = 0x5400_0000u32 | (((rel_grow as u32) & 0x7FFFF) << 5) | COND_CS;
                    self.enc.code[b_grow * 4..b_grow * 4 + 4].copy_from_slice(&grow_insn.to_le_bytes());
                    let rel_write = (write_lbl as i32) - (b_write as i32);
                    let write_insn = 0x1400_0000u32 | ((rel_write as u32) & 0x03FF_FFFF);
                    self.enc.code[b_write * 4..b_write * 4 + 4]
                        .copy_from_slice(&write_insn.to_le_bytes());
                    self.enc.emit_ldr_uimm(X12, X9, 0); // data_ptr
                    self.enc.emit_u32(0x3820_6800 | (X11 << 16) | (X12 << 5) | X10); // strb w10, [x12, x11]
                    self.enc.emit_add_imm12(X11, X11, 1);
                    self.enc.emit_str_uimm(X11, X9, 1);
                }
                Inst::SBufAsStr {
                    dst_ptr,
                    dst_len,
                    buf_ptr,
                } => {
                    self.load_vreg( X9, *buf_ptr);
                    self.enc.emit_ldr_uimm(X10, X9, 0);
                    self.enc.emit_ldr_uimm(X11, X9, 1);
                    self.store_vreg( X10, *dst_ptr);
                    self.store_vreg( X11, *dst_len);
                }
            _ => return false,
        }
        true
    }
}
