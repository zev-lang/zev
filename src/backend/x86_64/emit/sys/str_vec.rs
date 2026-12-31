use crate::ir::*;

use super::super::super::FixupTarget;
use super::super::super::encoder::Reg;
use super::super::EmitCtx;

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_sys_str_buf(
        &mut self,
        inst: &Inst,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) -> bool {
        match inst {
            Inst::StrEq {
                dst,
                a_ptr,
                a_len,
                b_ptr,
                b_len,
            } => {
                let ap = self.resolve(*a_ptr);
                let al = self.resolve(*a_len);
                let bp = self.resolve(*b_ptr);
                let bl = self.resolve(*b_len);
                self.load_into(Reg::Rdi, ap);
                self.load_into(Reg::Rsi, al);
                self.load_into(Reg::Rdx, bp);
                self.load_into(Reg::Rcx, bl);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_str_eq".to_string()));
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::StrByteAt { dst, ptr, len, idx } => {
                let p_loc = self.resolve(*ptr);
                let l_loc = self.resolve(*len);
                let i_loc = self.resolve(*idx);
                self.load_into(Reg::Rdx, p_loc);
                self.load_into(Reg::Rcx, l_loc);
                self.load_into(Reg::Rsi, i_loc);
                self.enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                self.enc.emit_jae_fixup(FixupTarget::Trap);
                self.enc.emit(&[0x0F, 0xB6, 0x04, 0x32]); // movzx eax, byte ptr [rdx + rsi]
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::PtrReadU8 { dst, ptr } => {
                let p_loc = self.resolve(*ptr);
                self.load_into(Reg::Rdx, p_loc);
                self.enc.emit(&[0x0F, 0xB6, 0x02]); // movzx eax, byte ptr [rdx]
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::StrSlice {
                dst_ptr,
                dst_len,
                ptr,
                len,
                start,
                end,
            } => {
                let p_loc = self.resolve(*ptr);
                let l_loc = self.resolve(*len);
                let s_loc = self.resolve(*start);
                let e_loc = self.resolve(*end);
                self.load_into(Reg::Rax, p_loc);
                self.load_into(Reg::Rcx, l_loc);
                self.load_into(Reg::Rsi, s_loc);
                self.load_into(Reg::Rdx, e_loc);
                self.enc.emit_cmp_rr(Reg::Rdx, Reg::Rcx);
                self.enc.emit_ja_fixup(FixupTarget::Trap);
                self.enc.emit_cmp_rr(Reg::Rsi, Reg::Rdx);
                self.enc.emit_ja_fixup(FixupTarget::Trap);
                self.enc.emit_add_rr(Reg::Rax, Reg::Rsi);
                self.enc.emit_sub_rr(Reg::Rdx, Reg::Rsi);
                self.emit_store_pair(*dst_ptr, *dst_len, false);
            }
            Inst::SBufNew {
                dst,
                state_slot,
                cap,
            } => {
                let base_disp = self.slot_disp(*state_slot);
                let cap_loc = self.resolve(*cap);
                self.load_into(Reg::Rcx, cap_loc);
                self.enc.emit(&[0x48, 0x85, 0xC9]); // test rcx, rcx
                self.enc.emit_jcc_fixup(CmpOp::Lt, FixupTarget::Trap);
                self.enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
                self.enc.emit_add_reg_imm32(Reg::Rsi, 39); // 32-byte header + align 8
                self.enc.emit(&[0x48, 0x83, 0xE6, 0xF8]);
                self.enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8);
                self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                self.enc.emit_add_rr(Reg::Rdx, Reg::Rsi);
                self.enc.emit_load_reg_rbp(Reg::R8, base_disp);
                self.enc.emit(&[0x4D, 0x03, 0x40, 0x08]);
                self.enc.emit_cmp_rr(Reg::Rdx, Reg::R8);
                self.enc.emit(&[0x76, 0x00]); // jbe fast_ok
                let jbe_fast = self.enc.len() - 1;
                self.enc.emit(&[0x51]); // push rcx
                self.enc.emit(&[0x48, 0x8D, 0xBD]); // lea rdi, [rbp + base_disp]
                self.enc.emit_i32(base_disp);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                self.enc.emit(&[0x59]); // pop rcx
                self.enc.emit(&[0xEB, 0x00]); // jmp init_hdr
                let jmp_init = self.enc.len() - 1;
                let fast_ok = self.enc.len();
                self.enc.emit(&[0x48, 0x89, 0x95]);
                self.enc.emit_i32(base_disp + 8);
                let init_hdr = self.enc.len();
                self.enc.code[jbe_fast] =
                    ((fast_ok as isize) - ((jbe_fast + 1) as isize)) as i8 as u8;
                self.enc.code[jmp_init] =
                    ((init_hdr as isize) - ((jmp_init + 1) as isize)) as i8 as u8;
                // 32-byte header: { data_ptr = rax+32, len = 0, cap = rcx, region_state_ptr }
                self.enc.emit(&[0x48, 0x8D, 0x50, 32]); // lea rdx, [rax + 32]
                self.enc.emit(&[0x48, 0x89, 0x10]); // mov [rax], rdx
                self.enc.emit(&[0x48, 0xC7, 0x40, 8, 0, 0, 0, 0]);
                self.enc.emit(&[0x48, 0x89, 0x48, 16]);
                self.enc.emit(&[0x48, 0x8D, 0x95]); // lea rdx, [rbp + base_disp]
                self.enc.emit_i32(base_disp);
                self.enc.emit(&[0x48, 0x89, 0x50, 24]); // mov [rax + 24], rdx
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::SBufPushStr {
                buf_ptr,
                str_ptr,
                str_len,
            } => {
                let b_loc = self.resolve(*buf_ptr);
                let sp_loc = self.resolve(*str_ptr);
                let sl_loc = self.resolve(*str_len);
                self.load_into(Reg::R8, b_loc);
                self.load_into(Reg::Rsi, sp_loc);
                self.load_into(Reg::Rcx, sl_loc);
                self.enc.emit(&[0x49, 0x8B, 0x40, 0x08]); // rax = len
                self.enc.emit(&[0x49, 0x8B, 0x50, 0x10]); // rdx = cap
                self.enc.emit_mov_rr(Reg::R9, Reg::Rax);
                self.enc.emit_add_rr(Reg::R9, Reg::Rcx); // r9 = new_len
                self.enc.emit_jc_fixup(FixupTarget::Trap);
                self.enc.emit_cmp_rr(Reg::R9, Reg::Rdx);
                self.enc.emit(&[0x76, 0x00]); // jbe fast_ok
                let jbe_fast = self.enc.len() - 1;
                // Slow path: save (r8, rsi, rcx, r9) across __zev_sbuf_grow(r8, r9)
                self.enc.emit(&[0x41, 0x50]); // push r8 (buf_ptr)
                self.enc.emit(&[0x56]); // push rsi (str_ptr)
                self.enc.emit(&[0x51]); // push rcx (str_len)
                self.enc.emit(&[0x41, 0x51]); // push r9 (new_len)
                self.enc.emit_mov_rr(Reg::Rdi, Reg::R8);
                self.enc.emit_mov_rr(Reg::Rsi, Reg::R9);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_sbuf_grow".to_string()));
                self.enc.emit(&[0x41, 0x59]); // pop r9
                self.enc.emit(&[0x59]); // pop rcx
                self.enc.emit(&[0x5E]); // pop rsi
                self.enc.emit(&[0x41, 0x58]); // pop r8
                self.enc.emit(&[0x49, 0x8B, 0x40, 0x08]); // reload rax = len
                let fast_ok = self.enc.len();
                self.enc.code[jbe_fast] =
                    ((fast_ok as isize) - ((jbe_fast + 1) as isize)) as i8 as u8;
                self.enc.emit(&[0x49, 0x8B, 0x38]); // rdi = data_ptr
                self.enc.emit_add_rr(Reg::Rdi, Reg::Rax);
                self.enc.emit(&[0xFC]); // cld
                self.enc.emit(&[0xF3, 0xA4]); // rep movsb
                self.enc.emit(&[0x4D, 0x89, 0x48, 0x08]); // [r8 + 8] = new_len
            }
            Inst::SBufClear { buf_ptr } => {
                let b_loc = self.resolve(*buf_ptr);
                self.load_into(Reg::R8, b_loc);
                self.enc.emit(&[0x49, 0xC7, 0x40, 0x08, 0, 0, 0, 0]); // mov qword [r8 + 8], 0
            }
            Inst::SBufPushByte { buf_ptr, byte } => {
                let b_loc = self.resolve(*buf_ptr);
                let byte_loc = self.resolve(*byte);
                self.load_into(Reg::R8, b_loc);
                self.load_into(Reg::Rsi, byte_loc);
                self.enc.emit(&[0x49, 0x8B, 0x40, 0x08]); // rax = len
                self.enc.emit(&[0x49, 0x8B, 0x50, 0x10]); // rdx = cap
                self.enc.emit_cmp_rr(Reg::Rax, Reg::Rdx);
                self.enc.emit(&[0x72, 0x00]); // jb fast_ok
                let jb_fast = self.enc.len() - 1;
                // Slow path: save (r8, rsi) across __zev_sbuf_grow(r8, len + 1)
                self.enc.emit(&[0x41, 0x50]); // push r8
                self.enc.emit(&[0x56]); // push rsi
                self.enc.emit_mov_rr(Reg::Rdi, Reg::R8);
                self.enc.emit_mov_rr(Reg::Rsi, Reg::Rax);
                self.enc.emit_add_reg_imm32(Reg::Rsi, 1);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_sbuf_grow".to_string()));
                self.enc.emit(&[0x5E]); // pop rsi
                self.enc.emit(&[0x41, 0x58]); // pop r8
                self.enc.emit(&[0x49, 0x8B, 0x40, 0x08]); // reload rax = len
                let fast_ok = self.enc.len();
                self.enc.code[jb_fast] =
                    ((fast_ok as isize) - ((jb_fast + 1) as isize)) as i8 as u8;
                self.enc.emit(&[0x49, 0x8B, 0x08]); // rcx = data_ptr
                self.enc.emit(&[0x40, 0x88, 0x34, 0x01]);
                self.enc.emit_add_reg_imm32(Reg::Rax, 1);
                self.enc.emit(&[0x49, 0x89, 0x40, 0x08]);
            }
            Inst::SBufAsStr {
                dst_ptr,
                dst_len,
                buf_ptr,
            } => {
                let b_loc = self.resolve(*buf_ptr);
                self.load_into(Reg::R8, b_loc);
                self.enc.emit(&[0x49, 0x8B, 0x00]);
                self.enc.emit(&[0x49, 0x8B, 0x50, 0x08]);
                self.emit_store_pair(*dst_ptr, *dst_len, false);
            }
            _ => return false,
        }
        true
    }
}
