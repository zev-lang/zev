use crate::Target;
use crate::ir::*;
use crate::format::pe;

use super::super::encoder::Reg;
use super::super::{FixupTarget, REGION_BYTES};
use super::{EmitCtx, ValLoc};

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_region_or_vec(
        &mut self,
        inst: &Inst,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
        match inst {
            Inst::RegionEnter { state_slot } => {
                let base_disp = self.slot_disp(*state_slot);
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit_sub_rsp_imm32(0x28);
                    self.enc.emit(&[0x31, 0xC9]); // lpAddress = NULL
                    self.enc.emit_mov_edx_imm32(REGION_BYTES as u32);
                    self.enc.emit(&[0x41, 0xB8]); // MEM_COMMIT | MEM_RESERVE
                    self.enc.code.extend_from_slice(&0x3000u32.to_le_bytes());
                    self.enc.emit(&[0x41, 0xB9]); // PAGE_READWRITE
                    self.enc.code.extend_from_slice(&0x04u32.to_le_bytes());
                    self.enc.emit_mov_rax_iat_fixup(pe::IAT_VIRTUAL_ALLOC);
                    self.enc.emit(&[0xFF, 0x10]);
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 0x28);
                } else {
                    let mut jnz_cached: Vec<usize> = Vec::new();
                    if self.use_region_cache && self.abi.target == Target::LinuxX86_64 {
                        self.enc.emit_mov_r_imm64(
                            Reg::Rcx,
                            super::super::helpers::REGION_CACHE_STD as i64,
                        );
                        for slot_i in 0..4 {
                            self.enc.emit(&[0x31, 0xC0]); // xor eax, eax
                            if slot_i == 0 {
                                self.enc.emit(&[0x48, 0x87, 0x01]); // xchg [rcx], rax
                            } else {
                                self.enc.emit(&[0x48, 0x87, 0x41, (slot_i * 8) as u8]);
                            }
                            self.enc.emit_test_rax_rax();
                            self.enc.emit(&[0x75, 0x00]); // jnz .have_chunk
                            jnz_cached.push(self.enc.len() - 1);
                        }
                    }
                    self.enc.emit_mov_eax_imm32(self.abi.sys_mmap);
                    self.enc.emit_xor_edi_edi();
                    self.enc.emit_mov_esi_imm32(REGION_BYTES as u32);
                    self.enc.emit_mov_edx_imm32(3); // PROT_READ | PROT_WRITE
                    self.enc.emit_mov_r10d_imm32(self.abi.mmap_flags);
                    self.enc.emit_mov_r8_imm64(-1);
                    self.enc.emit_xor_r9d_r9d();
                    self.enc.emit_syscall();
                    self.enc.emit_test_rax_rax();
                    self.enc.emit_jle_fixup(FixupTarget::Trap);
                    if !jnz_cached.is_empty() {
                        let have_chunk = self.enc.len();
                        for jnz in jnz_cached {
                            self.enc.code[jnz] = (have_chunk - (jnz + 1)) as u8;
                        }
                    }
                }
                if !(self.use_region_cache && self.abi.target == Target::LinuxX86_64) {
                    self.enc.emit_test_rax_rax();
                    self.enc.emit_jle_fixup(FixupTarget::Trap);
                }
                // Init linked-chunk header: [rax+0] = prev (0), [rax+8] = chunk_size
                self.enc.emit(&[0x48, 0xC7, 0x00, 0, 0, 0, 0]);
                self.enc.emit(&[0x48, 0xC7, 0x40, 0x08]);
                self.enc.emit_i32(REGION_BYTES);
                self.enc.emit_store_rbp_rax(base_disp);
                self.enc.emit(&[0x48, 0x83, 0xC0, 16]); // cursor = base + 16
                self.enc.emit_store_rbp_rax(base_disp + 8);
            }
            Inst::RegionAlloc {
                dst,
                state_slot,
                size,
            } => {
                let base_disp = self.slot_disp(*state_slot);
                self.enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8);
                self.enc.emit_lea_rcx_rax(*size);
                self.enc.emit_load_reg_rbp(Reg::Rdx, base_disp);
                self.enc.emit(&[0x48, 0x03, 0x52, 0x08]);
                self.enc.emit_cmp_rr(Reg::Rcx, Reg::Rdx);
                self.enc.emit(&[0x76, 0x00]); // jbe fast_ok
                let jbe_fast = self.enc.len() - 1;
                self.enc.emit(&[0x48, 0x8D, 0xBD]);
                self.enc.emit_i32(base_disp);
                self.enc.emit_mov_esi_imm32(*size as u32);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                self.enc.emit(&[0xEB, 0x00]);
                let jmp_done = self.enc.len() - 1;
                let fast_ok = self.enc.len();
                self.enc.emit_store_rbp_rcx(base_disp + 8);
                let done = self.enc.len();
                self.enc.code[jbe_fast] =
                    ((fast_ok as isize) - ((jbe_fast + 1) as isize)) as i8 as u8;
                self.enc.code[jmp_done] =
                    ((done as isize) - ((jmp_done + 1) as isize)) as i8 as u8;
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::RegionExit { state_slot } => {
                let base_disp = self.slot_disp(*state_slot);
                self.enc.emit_load_reg_rbp(Reg::Rdi, base_disp);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_region_free".to_string()));
            }
            Inst::VecNew {
                dst,
                state_slot,
                cap,
                is_u8,
            } => {
                let base_disp = self.slot_disp(*state_slot);
                let cap_loc = self.resolve(*cap);
                self.load_into(Reg::Rcx, cap_loc);
                self.enc.emit(&[0x48, 0x85, 0xC9]);
                self.enc.emit_jcc_fixup(CmpOp::Lt, FixupTarget::Trap);
                if *is_u8 {
                    // rsi = ((cap + 7) & !7) + 32
                    self.enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
                    self.enc.emit_add_reg_imm32(Reg::Rsi, 7);
                    self.enc.emit(&[0x48, 0x83, 0xE6, 0xF8]); // and rsi, -8
                    self.enc.emit_add_reg_imm32(Reg::Rsi, 32);
                } else {
                    self.enc.emit(&[0x48, 0x8D, 0x34, 0xCD, 32, 0, 0, 0]);
                }
                self.enc.emit_load_reg_rbp(Reg::Rax, base_disp + 8);
                self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                self.enc.emit_add_rr(Reg::Rdx, Reg::Rsi);
                self.enc.emit_load_reg_rbp(Reg::R8, base_disp);
                self.enc.emit(&[0x4D, 0x03, 0x40, 0x08]);
                self.enc.emit_cmp_rr(Reg::Rdx, Reg::R8);
                self.enc.emit(&[0x76, 0x00]); // jbe fast_ok
                let jbe_fast = self.enc.len() - 1;
                self.enc.emit(&[0x51]); // push rcx
                self.enc.emit(&[0x48, 0x8D, 0xBD]);
                self.enc.emit_i32(base_disp);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
                self.enc.emit(&[0x59]); // pop rcx
                self.enc.emit(&[0xEB, 0x00]);
                let jmp_init = self.enc.len() - 1;
                let fast_ok = self.enc.len();
                self.enc.emit(&[0x48, 0x89, 0x95]);
                self.enc.emit_i32(base_disp + 8);
                let init_hdr = self.enc.len();
                self.enc.code[jbe_fast] =
                    ((fast_ok as isize) - ((jbe_fast + 1) as isize)) as i8 as u8;
                self.enc.code[jmp_init] =
                    ((init_hdr as isize) - ((jmp_init + 1) as isize)) as i8 as u8;
                self.enc.emit(&[0x48, 0x8D, 0x50, 32]);
                self.enc.emit(&[0x48, 0x89, 0x10]);
                self.enc.emit(&[0x48, 0xC7, 0x40, 8, 0, 0, 0, 0]);
                self.enc.emit(&[0x48, 0x89, 0x48, 16]);
                self.enc.emit(&[0x48, 0x8D, 0x95]);
                self.enc.emit_i32(base_disp);
                self.enc.emit(&[0x48, 0x89, 0x50, 24]);
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::VecPush { vec_ptr, val, is_u8 } => {
                let vp_loc = self.resolve(*vec_ptr);
                let val_loc = self.resolve(*val);
                self.load_into(Reg::Rax, vp_loc);
                self.enc.emit_load_rax_mem_to(Reg::Rcx, 8);
                self.enc.emit_load_rax_mem_to(Reg::Rdx, 16);
                self.enc.emit_cmp_rr(Reg::Rcx, Reg::Rdx);
                self.enc.emit(&[0x72, 0x00]); // jb fast_ok
                let jb_fast = self.enc.len() - 1;
                self.enc.emit(&[0x50]); // push rax
                self.enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
                if *is_u8 {
                    self.enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
                    self.enc.emit_add_reg_imm32(Reg::Rsi, 1);
                    self.enc
                        .emit_call_fixup(FixupTarget::Func("__zev_sbuf_grow".to_string()));
                } else {
                    self.enc
                        .emit_call_fixup(FixupTarget::Func("__zev_vec_grow".to_string()));
                }
                self.enc.emit(&[0x58]); // pop rax
                self.enc.emit_load_rax_mem_to(Reg::Rcx, 8);
                let fast_ok = self.enc.len();
                self.enc.code[jb_fast] =
                    ((fast_ok as isize) - ((jb_fast + 1) as isize)) as i8 as u8;
                self.enc.emit_load_rax_mem_to(Reg::Rdx, 0);
                self.load_into(Reg::Rsi, val_loc);
                if *is_u8 {
                    self.enc.emit(&[0x40, 0x88, 0x34, 0x0A]); // mov [rdx + rcx], sil
                } else {
                    self.enc.emit(&[0x48, 0x89, 0x34, 0xCA]); // mov [rdx + rcx*8], rsi
                }
                self.enc.emit_add_reg_imm32(Reg::Rcx, 1);
                self.enc.emit(&[0x48, 0x89, 0x48, 8]);
            }
            Inst::VecGet {
                dst,
                vec_ptr,
                idx,
                is_u8,
                checked,
            } => {
                let vp_loc = self.resolve(*vec_ptr);
                let idx_loc = self.resolve(*idx);
                if let (ValLoc::Reg(vr), ValLoc::Reg(ir)) = (vp_loc, idx_loc)
                    && vr != Reg::Rcx
                    && vr != Reg::Rdx
                    && ir != Reg::Rcx
                    && ir != Reg::Rdx
                    && ir != Reg::Rsp
                {
                    if *checked {
                        self.enc.emit_load_reg_mem_to(Reg::Rcx, vr, 8);
                        self.enc.emit_cmp_rr(ir, Reg::Rcx);
                        self.enc.emit_jae_fixup(FixupTarget::Trap);
                    }
                    self.enc.emit_load_reg_mem_to(Reg::Rdx, vr, 0);
                    self.enc.emit_load_idx_rax(Reg::Rdx, ir, *is_u8);
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                    return;
                }
                if let ValLoc::Reg(vr) = vp_loc
                    && vr != Reg::Rcx
                    && vr != Reg::Rdx
                    && vr != Reg::Rsi
                {
                    self.load_into(Reg::Rsi, idx_loc);
                    if *checked {
                        self.enc.emit_load_reg_mem_to(Reg::Rcx, vr, 8);
                        self.enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                        self.enc.emit_jae_fixup(FixupTarget::Trap);
                    }
                    self.enc.emit_load_reg_mem_to(Reg::Rdx, vr, 0);
                    self.enc.emit_load_idx_rax(Reg::Rdx, Reg::Rsi, *is_u8);
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                    return;
                }
                self.load_into(Reg::Rsi, idx_loc);
                self.load_into(Reg::Rax, vp_loc);
                if *checked {
                    self.enc.emit_load_reg_mem_to(Reg::Rcx, Reg::Rax, 8);
                    self.enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                    self.enc.emit_jae_fixup(FixupTarget::Trap);
                }
                self.enc.emit_load_reg_mem_to(Reg::Rdx, Reg::Rax, 0);
                self.enc.emit_load_idx_rax(Reg::Rdx, Reg::Rsi, *is_u8);
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::VecSet {
                vec_ptr,
                idx,
                val,
                is_u8,
                checked,
            } => {
                let vp_loc = self.resolve(*vec_ptr);
                let idx_loc = self.resolve(*idx);
                let val_loc = self.resolve(*val);
                if let (ValLoc::Reg(vr), ValLoc::Reg(ir)) = (vp_loc, idx_loc)
                    && vr != Reg::Rcx
                    && vr != Reg::Rdx
                    && ir != Reg::Rcx
                    && ir != Reg::Rdx
                    && ir != Reg::Rsp
                {
                    if *checked {
                        self.enc.emit_load_reg_mem_to(Reg::Rcx, vr, 8);
                        self.enc.emit_cmp_rr(ir, Reg::Rcx);
                        self.enc.emit_jae_fixup(FixupTarget::Trap);
                    }
                    self.enc.emit_load_reg_mem_to(Reg::Rdx, vr, 0);
                    self.load_into(Reg::Rcx, val_loc);
                    self.enc.emit_store_idx_rcx(Reg::Rdx, ir, *is_u8);
                    return;
                }
                self.load_into(Reg::Rsi, idx_loc);
                self.load_into(Reg::Rax, vp_loc);
                if *checked {
                    self.enc.emit_load_reg_mem_to(Reg::Rcx, Reg::Rax, 8);
                    self.enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                    self.enc.emit_jae_fixup(FixupTarget::Trap);
                }
                self.enc.emit_load_reg_mem_to(Reg::Rdx, Reg::Rax, 0);
                self.load_into(Reg::Rcx, val_loc);
                self.enc.emit_store_idx_rcx(Reg::Rdx, Reg::Rsi, *is_u8);
            }
            Inst::BoundsCheck { idx, len } => {
                let idx_loc = self.resolve(*idx);
                let len_loc = self.resolve(*len);
                if let (ValLoc::Reg(ir), ValLoc::Reg(lr)) = (idx_loc, len_loc) {
                    self.enc.emit_cmp_rr(ir, lr);
                } else {
                    self.load_into(Reg::Rsi, idx_loc);
                    self.load_into(Reg::Rcx, len_loc);
                    self.enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                }
                self.enc.emit_jae_fixup(FixupTarget::Trap);
            }
            Inst::LoadIdx {
                dst,
                base,
                idx,
                is_u8,
            } => {
                let base_loc = self.resolve(*base);
                let idx_loc = self.resolve(*idx);
                // Fast path: both base and idx already in hardware registers (zero extra moves!).
                if let (ValLoc::Reg(br), ValLoc::Reg(ir)) = (base_loc, idx_loc)
                    && br != Reg::Rsp
                    && ir != Reg::Rsp
                {
                    self.enc.emit_load_idx_rax(br, ir, *is_u8);
                    self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
                    return;
                }
                self.load_into(Reg::Rsi, idx_loc);
                self.load_into(Reg::Rdx, base_loc);
                if *is_u8 {
                    self.enc.emit(&[0x0F, 0xB6, 0x04, 0x32]); // movzx eax, byte ptr [rdx + rsi]
                } else {
                    self.enc.emit(&[0x48, 0x8B, 0x04, 0xF2]); // mov rax, [rdx + rsi*8]
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::StoreIdx {
                base,
                idx,
                val,
                is_u8,
            } => {
                let base_loc = self.resolve(*base);
                let idx_loc = self.resolve(*idx);
                let val_loc = self.resolve(*val);
                if let (ValLoc::Reg(br), ValLoc::Reg(ir)) = (base_loc, idx_loc)
                    && br != Reg::Rsp
                    && ir != Reg::Rsp
                {
                    self.load_into(Reg::Rcx, val_loc);
                    self.enc.emit_store_idx_rcx(br, ir, *is_u8);
                    return;
                }
                self.load_into(Reg::Rsi, idx_loc);
                self.load_into(Reg::Rdx, base_loc);
                self.load_into(Reg::Rcx, val_loc);
                if *is_u8 {
                    self.enc.emit(&[0x88, 0x0C, 0x32]); // mov [rdx + rsi], cl
                } else {
                    self.enc.emit(&[0x48, 0x89, 0x0C, 0xF2]); // mov [rdx + rsi*8], rcx
                }
            }
            Inst::VecSumI64 { dst, base, len } => {
                let base_loc = self.resolve(*base);
                let len_loc = self.resolve(*len);
                // Stage base in rdi and remaining element count in rsi.
                if matches!(len_loc, ValLoc::Reg(Reg::Rdi)) {
                    self.enc.emit_mov_rr(Reg::Rcx, Reg::Rdi);
                    self.load_into(Reg::Rdi, base_loc);
                    self.enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
                } else {
                    self.load_into(Reg::Rdi, base_loc);
                    self.load_into(Reg::Rsi, len_loc);
                }
                // vpxor ymm0, ymm0, ymm0; vpxor ymm1, ymm1, ymm1
                self.enc.emit(&[0xC5, 0xFD, 0xEF, 0xC0]);
                self.enc.emit(&[0xC5, 0xF5, 0xEF, 0xC9]);
                // .loop8: while rsi >= 8 (64 bytes / iteration)
                let loop8 = self.enc.len();
                self.enc.emit(&[0x48, 0x83, 0xFE, 0x08]); // cmp rsi, 8
                self.enc.emit(&[0x7C, 0x00]); // jl .after8
                let jl_after8 = self.enc.len() - 1;
                self.enc.emit(&[0xC5, 0xFD, 0xD4, 0x07]); // vpaddq ymm0, ymm0, [rdi]
                self.enc.emit(&[0xC5, 0xF5, 0xD4, 0x4F, 0x20]); // vpaddq ymm1, ymm1, [rdi + 32]
                self.enc.emit(&[0x48, 0x83, 0xC7, 0x40]); // add rdi, 64
                self.enc.emit(&[0x48, 0x83, 0xEE, 0x08]); // sub rsi, 8
                let back8 = (loop8 as isize) - ((self.enc.len() + 2) as isize);
                self.enc.emit(&[0xEB, back8 as i8 as u8]);
                let after8 = self.enc.len();
                self.enc.code[jl_after8] = ((after8 as isize) - ((jl_after8 + 1) as isize)) as u8;
                // .loop4: while rsi >= 4 (32 bytes / iteration)
                let loop4 = self.enc.len();
                self.enc.emit(&[0x48, 0x83, 0xFE, 0x04]); // cmp rsi, 4
                self.enc.emit(&[0x7C, 0x00]); // jl .reduce
                let jl_reduce = self.enc.len() - 1;
                self.enc.emit(&[0xC5, 0xFD, 0xD4, 0x07]); // vpaddq ymm0, ymm0, [rdi]
                self.enc.emit(&[0x48, 0x83, 0xC7, 0x20]); // add rdi, 32
                self.enc.emit(&[0x48, 0x83, 0xEE, 0x04]); // sub rsi, 4
                let back4 = (loop4 as isize) - ((self.enc.len() + 2) as isize);
                self.enc.emit(&[0xEB, back4 as i8 as u8]);
                let reduce = self.enc.len();
                self.enc.code[jl_reduce] = ((reduce as isize) - ((jl_reduce + 1) as isize)) as u8;
                // Horizontal sum of ymm0 + ymm1 -> rax
                self.enc.emit(&[0xC5, 0xFD, 0xD4, 0xC1]); // vpaddq ymm0, ymm0, ymm1
                self.enc.emit(&[0xC4, 0xE3, 0x7D, 0x39, 0xC1, 0x01]); // vextracti128 xmm1, ymm0, 1
                self.enc.emit(&[0xC5, 0xF9, 0xD4, 0xC1]); // vpaddq xmm0, xmm0, xmm1
                self.enc.emit(&[0xC5, 0xF9, 0x70, 0xC8, 0xEE]); // vpshufd xmm1, xmm0, 0xEE
                self.enc.emit(&[0xC5, 0xF9, 0xD4, 0xC1]); // vpaddq xmm0, xmm0, xmm1
                self.enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                self.enc.emit_vzeroupper();
                // .tail: while rsi > 0
                let tail = self.enc.len();
                self.enc.emit(&[0x48, 0x85, 0xF6]); // test rsi, rsi
                self.enc.emit(&[0x7E, 0x00]); // jle .done
                let jle_done = self.enc.len() - 1;
                self.enc.emit(&[0x48, 0x03, 0x07]); // add rax, [rdi]
                self.enc.emit(&[0x48, 0x83, 0xC7, 0x08]); // add rdi, 8
                self.enc.emit(&[0x48, 0x83, 0xEE, 0x01]); // sub rsi, 1
                let back_t = (tail as isize) - ((self.enc.len() + 2) as isize);
                self.enc.emit(&[0xEB, back_t as i8 as u8]);
                let done = self.enc.len();
                self.enc.code[jle_done] = ((done as isize) - ((jle_done + 1) as isize)) as u8;
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::VecSumF64 { dst, base, len } => {
                let base_loc = self.resolve(*base);
                let len_loc = self.resolve(*len);
                if matches!(len_loc, ValLoc::Reg(Reg::Rdi)) {
                    self.enc.emit_mov_rr(Reg::Rcx, Reg::Rdi);
                    self.load_into(Reg::Rdi, base_loc);
                    self.enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
                } else {
                    self.load_into(Reg::Rdi, base_loc);
                    self.load_into(Reg::Rsi, len_loc);
                }
                // vpxor ymm0, ymm0, ymm0; vpxor ymm1, ymm1, ymm1
                self.enc.emit(&[0xC5, 0xFD, 0xEF, 0xC0]);
                self.enc.emit(&[0xC5, 0xF5, 0xEF, 0xC9]);
                // .loop8: while rsi >= 8 (64 bytes / iteration)
                let loop8 = self.enc.len();
                self.enc.emit(&[0x48, 0x83, 0xFE, 0x08]); // cmp rsi, 8
                self.enc.emit(&[0x7C, 0x00]); // jl .after8
                let jl_after8 = self.enc.len() - 1;
                self.enc.emit(&[0xC5, 0xFD, 0x58, 0x07]); // vaddpd ymm0, ymm0, [rdi]
                self.enc.emit(&[0xC5, 0xF5, 0x58, 0x4F, 0x20]); // vaddpd ymm1, ymm1, [rdi + 32]
                self.enc.emit(&[0x48, 0x83, 0xC7, 0x40]); // add rdi, 64
                self.enc.emit(&[0x48, 0x83, 0xEE, 0x08]); // sub rsi, 8
                let back8 = (loop8 as isize) - ((self.enc.len() + 2) as isize);
                self.enc.emit(&[0xEB, back8 as i8 as u8]);
                let after8 = self.enc.len();
                self.enc.code[jl_after8] = ((after8 as isize) - ((jl_after8 + 1) as isize)) as u8;
                // .loop4: while rsi >= 4 (32 bytes / iteration)
                let loop4 = self.enc.len();
                self.enc.emit(&[0x48, 0x83, 0xFE, 0x04]); // cmp rsi, 4
                self.enc.emit(&[0x7C, 0x00]); // jl .reduce
                let jl_reduce = self.enc.len() - 1;
                self.enc.emit(&[0xC5, 0xFD, 0x58, 0x07]); // vaddpd ymm0, ymm0, [rdi]
                self.enc.emit(&[0x48, 0x83, 0xC7, 0x20]); // add rdi, 32
                self.enc.emit(&[0x48, 0x83, 0xEE, 0x04]); // sub rsi, 4
                let back4 = (loop4 as isize) - ((self.enc.len() + 2) as isize);
                self.enc.emit(&[0xEB, back4 as i8 as u8]);
                let reduce = self.enc.len();
                self.enc.code[jl_reduce] = ((reduce as isize) - ((jl_reduce + 1) as isize)) as u8;
                // Horizontal sum of ymm0 + ymm1 -> xmm0
                self.enc.emit(&[0xC5, 0xFD, 0x58, 0xC1]); // vaddpd ymm0, ymm0, ymm1
                self.enc.emit(&[0xC4, 0xE3, 0x7D, 0x19, 0xC1, 0x01]); // vextractf128 xmm1, ymm0, 1
                self.enc.emit(&[0xC5, 0xF9, 0x58, 0xC1]); // vaddpd xmm0, xmm0, xmm1
                self.enc.emit(&[0xC5, 0xF9, 0x15, 0xC8]); // vunpckhpd xmm1, xmm0, xmm0
                self.enc.emit(&[0xC5, 0xFB, 0x58, 0xC1]); // vaddsd xmm0, xmm0, xmm1
                self.enc.emit_vzeroupper();
                // .tail: while rsi > 0
                let tail = self.enc.len();
                self.enc.emit(&[0x48, 0x85, 0xF6]); // test rsi, rsi
                self.enc.emit(&[0x7E, 0x00]); // jle .done
                let jle_done = self.enc.len() - 1;
                self.enc.emit(&[0xF2, 0x0F, 0x58, 0x07]); // addsd xmm0, [rdi]
                self.enc.emit(&[0x48, 0x83, 0xC7, 0x08]); // add rdi, 8
                self.enc.emit(&[0x48, 0x83, 0xEE, 0x01]); // sub rsi, 1
                let back_t = (tail as isize) - ((self.enc.len() + 2) as isize);
                self.enc.emit(&[0xEB, back_t as i8 as u8]);
                let done = self.enc.len();
                self.enc.code[jle_done] = ((done as isize) - ((jle_done + 1) as isize)) as u8;
                self.enc.emit(&[0x66, 0x48, 0x0F, 0x7E, 0xC0]); // movq rax, xmm0
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::VecLen { dst, vec_ptr } => {
                let vp_loc = self.resolve(*vec_ptr);
                self.load_into(Reg::Rax, vp_loc);
                self.enc.emit_load_rax_mem(8);
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::VecCap { dst, vec_ptr } => {
                let vp_loc = self.resolve(*vec_ptr);
                self.load_into(Reg::Rax, vp_loc);
                self.enc.emit_load_rax_mem(16);
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::VecClear { vec_ptr } => {
                let vp_loc = self.resolve(*vec_ptr);
                self.load_into(Reg::Rax, vp_loc);
                self.enc.emit(&[0x48, 0xC7, 0x40, 0x08, 0, 0, 0, 0]);
            }
            Inst::VecPop {
                dst,
                vec_ptr,
                is_u8,
            } => {
                let vp_loc = self.resolve(*vec_ptr);
                self.load_into(Reg::Rax, vp_loc);
                self.enc.emit_load_rax_mem_to(Reg::Rcx, 8);
                self.enc.emit(&[0x48, 0x85, 0xC9]);
                self.enc.emit_je_fixup(FixupTarget::Trap);
                self.enc.emit_sub_reg_imm32(Reg::Rcx, 1);
                self.enc.emit_store_mem_rcx(8);
                self.enc.emit_load_rax_mem_to(Reg::Rdx, 0);
                if *is_u8 {
                    self.enc.emit(&[0x0F, 0xB6, 0x04, 0x0A]); // movzx eax, byte ptr [rdx + rcx]
                } else {
                    self.enc.emit(&[0x48, 0x8B, 0x04, 0xCA]); // mov rax, [rdx + rcx*8]
                }
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            _ => unreachable!("non-region/vec instruction passed to emit_region_or_vec"),
        }
    }
}
