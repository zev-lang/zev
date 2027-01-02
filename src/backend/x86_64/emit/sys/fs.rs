use crate::Target;
use crate::format::pe;
use crate::ir::*;

use super::super::super::encoder::Reg;
use super::super::super::{Fixup, FixupTarget};
use super::super::EmitCtx;

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_sys_fs(
        &mut self,
        inst: &Inst,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) -> bool {
        match inst {
            Inst::WriteStr { dst, fd, ptr, len } => {
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit_sub_rsp_imm32(0x40);
                    let ptr_loc = self.resolve(*ptr);
                    self.load_into(Reg::Rax, ptr_loc);
                    self.enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x30]); // [rsp+0x30] = ptr
                    let len_loc = self.resolve(*len);
                    self.load_into(Reg::Rax, len_loc);
                    self.enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x38]); // [rsp+0x38] = len
                    let std_handle = if *fd == 2 { -12i64 } else { -11i64 };
                    self.enc.emit_mov_r_imm64(Reg::Rcx, std_handle);
                    self.enc.emit_mov_rax_iat_fixup(pe::IAT_GET_STD_HANDLE);
                    self.enc.emit(&[0xFF, 0x10]); // call [rax] -> rax = HANDLE
                    self.enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
                    self.enc.emit(&[0x48, 0x8B, 0x54, 0x24, 0x30]); // rdx = ptr
                    self.enc.emit(&[0x44, 0x8B, 0x44, 0x24, 0x38]); // r8d = len
                    self.enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28]); // r9 = &written
                    self.enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]);
                    self.enc.emit_mov_rax_iat_fixup(pe::IAT_WRITE_FILE);
                    self.enc.emit(&[0xFF, 0x10]);
                    self.enc.emit(&[0x8B, 0x44, 0x24, 0x28]); // eax = written
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 0x40);
                } else {
                    let ptr_loc = self.resolve(*ptr);
                    let len_loc = self.resolve(*len);
                    self.load_into(Reg::Rsi, ptr_loc);
                    self.load_into(Reg::Rdx, len_loc);
                    self.enc.emit_mov_edi_imm32(*fd as u32);
                    self.enc.emit_mov_eax_imm32(self.abi.sys_write);
                    self.enc.emit_syscall();
                }
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::PrintI64 { dst, val, fd } => {
                let loc = self.resolve(*val);
                self.load_into(Reg::Rdi, loc);
                self.enc.emit_mov_esi_imm32(*fd as u32);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_print_i64".to_string()));
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::Exit { code } => {
                let loc = self.resolve(*code);
                if self.abi.target == Target::WindowsX86_64 {
                    self.load_into(Reg::Rcx, loc);
                    self.enc.emit_sub_rsp_imm32(0x28);
                    self.enc.emit_mov_rax_iat_fixup(pe::IAT_EXIT_PROCESS);
                    self.enc.emit(&[0xFF, 0x10]);
                    self.enc.emit_ud2();
                } else {
                    self.load_into(Reg::Rdi, loc);
                    self.enc.emit_mov_eax_imm32(self.abi.sys_exit);
                    self.enc.emit_syscall();
                }
            }
            Inst::SysClose { dst, fd } => {
                let loc = self.resolve(*fd);
                if self.abi.target == Target::WindowsX86_64 {
                    self.load_into(Reg::Rcx, loc);
                    self.enc.emit_sub_rsp_imm32(0x28);
                    self.enc.emit_mov_rax_iat_fixup(pe::IAT_CLOSE_HANDLE);
                    self.enc.emit(&[0xFF, 0x10]);
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 0x28);
                } else {
                    self.load_into(Reg::Rdi, loc);
                    self.enc.emit_mov_eax_imm32(self.abi.sys_close);
                    self.enc.emit_syscall();
                }
                self.enc.emit_store_rbp_rax(self.vreg_disp(*dst));
            }
            Inst::SysOpenRead {
                dst_tag,
                dst_val,
                path_ptr,
                path_len,
            } => {
                let p_loc = self.resolve(*path_ptr);
                let l_loc = self.resolve(*path_len);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_open_read".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysOpenWrite {
                dst_tag,
                dst_val,
                path_ptr,
                path_len,
            } => {
                let p_loc = self.resolve(*path_ptr);
                let l_loc = self.resolve(*path_len);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_open_write".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysWriteFd {
                dst_tag,
                dst_val,
                fd,
                ptr,
                len,
            } => {
                let fd_loc = self.resolve(*fd);
                let ptr_loc = self.resolve(*ptr);
                let len_loc = self.resolve(*len);
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit_sub_rsp_imm32(0x40);
                    self.load_into(Reg::Rcx, fd_loc);
                    self.load_into(Reg::Rdx, ptr_loc);
                    self.load_into(Reg::R8, len_loc);
                    self.enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28]); // lea r9, [rsp+0x28]
                    self.enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]);
                    self.enc.emit_mov_rax_iat_fixup(pe::IAT_WRITE_FILE);
                    self.enc.emit(&[0xFF, 0x10]);
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x74, 0x0B]); // jz .err
                    self.enc.emit(&[0x8B, 0x54, 0x24, 0x28]); // mov edx, [rsp+0x28]
                    self.enc.emit_mov_eax_imm32(1);
                    self.enc.emit(&[0xEB, 0x07]); // jmp .done
                    self.enc.emit(&[0xBA, 0x01, 0x00, 0x00, 0x00]); // .err
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 0x40);
                } else {
                    self.load_into(Reg::Rdi, fd_loc);
                    self.load_into(Reg::Rsi, ptr_loc);
                    self.load_into(Reg::Rdx, len_loc);
                    self.enc.emit_mov_eax_imm32(self.abi.sys_write);
                    self.enc.emit_syscall();
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x0A]); // jns +10
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xEB, 0x08]);
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit_mov_eax_imm32(1);
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysReadEcho {
                dst_tag,
                dst_val,
                fd,
            } => {
                let loc = self.resolve(*fd);
                self.load_into(Reg::Rdi, loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_read_echo".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysUnlink {
                dst_tag,
                dst_val,
                path_ptr,
                path_len,
            } => {
                let p_loc = self.resolve(*path_ptr);
                let l_loc = self.resolve(*path_len);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_unlink".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysLink {
                dst_tag,
                dst_val,
                old_ptr,
                old_len,
                new_ptr,
                new_len,
            }
            | Inst::SysSymlink {
                dst_tag,
                dst_val,
                old_ptr,
                old_len,
                new_ptr,
                new_len,
            }
            | Inst::SysRename {
                dst_tag,
                dst_val,
                old_ptr,
                old_len,
                new_ptr,
                new_len,
            } => {
                let op_loc = self.resolve(*old_ptr);
                let ol_loc = self.resolve(*old_len);
                let np_loc = self.resolve(*new_ptr);
                let nl_loc = self.resolve(*new_len);
                self.load_into(Reg::Rdi, op_loc);
                self.load_into(Reg::Rsi, ol_loc);
                self.load_into(Reg::Rdx, np_loc);
                self.load_into(Reg::Rcx, nl_loc);
                let sym = match inst {
                    Inst::SysLink { .. } => "__zev_link",
                    Inst::SysSymlink { .. } => "__zev_symlink",
                    _ => "__zev_rename",
                };
                self.enc.emit_call_fixup(FixupTarget::Func(sym.to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysChmod {
                dst_tag,
                dst_val,
                path_ptr,
                path_len,
                mode,
            } => {
                let p_loc = self.resolve(*path_ptr);
                let l_loc = self.resolve(*path_len);
                let m_loc = self.resolve(*mode);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.load_into(Reg::Rdx, m_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_chmod".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysMkdir {
                dst_tag,
                dst_val,
                path_ptr,
                path_len,
            } => {
                let p_loc = self.resolve(*path_ptr);
                let l_loc = self.resolve(*path_len);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_mkdir".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysRmdir {
                dst_tag,
                dst_val,
                path_ptr,
                path_len,
            } => {
                let p_loc = self.resolve(*path_ptr);
                let l_loc = self.resolve(*path_len);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_rmdir".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysStat {
                dst_tag,
                dst_val,
                path_ptr,
                path_len,
                is_dir,
            } => {
                let p_loc = self.resolve(*path_ptr);
                let l_loc = self.resolve(*path_len);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.enc
                    .emit_mov_r_imm64(Reg::Rdx, if *is_dir { 1 } else { 0 });
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_stat".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysReaddir {
                dst_tag,
                dst_val,
                path_ptr,
                path_len,
                buf_ptr,
            } => {
                let p_loc = self.resolve(*path_ptr);
                let l_loc = self.resolve(*path_len);
                let b_loc = self.resolve(*buf_ptr);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.load_into(Reg::Rdx, b_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_readdir".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysReadByte {
                dst_tag,
                dst_val,
                fd,
            } => {
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit(&[0x31, 0xC0]); // Err(ENOSYS=38)
                    self.enc.emit(&[0xBA, 38, 0, 0, 0]);
                } else {
                    let fd_loc = self.resolve(*fd);
                    self.load_into(Reg::Rdi, fd_loc);
                    self.enc.emit_sub_rsp_imm32(16);
                    self.enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
                    self.enc.emit(&[0xBA, 1, 0, 0, 0]); // mov edx, 1
                    self.enc.emit_mov_eax_imm32(self.abi.sys_read);
                    self.enc.emit_syscall();
                    self.enc.emit_test_rax_rax();
                    // jl .err
                    let jl_err = self.enc.len();
                    self.enc.emit(&[0x7C, 0x00]);
                    // je .eof
                    let je_eof = self.enc.len();
                    self.enc.emit(&[0x74, 0x00]);
                    // .byte: Ok(u8)
                    self.enc.emit(&[0x0F, 0xB6, 0x14, 0x24]); // movzx edx, byte [rsp]
                    self.enc.emit_mov_eax_imm32(1);
                    let jmp_done1 = self.enc.len();
                    self.enc.emit(&[0xEB, 0x00]);
                    // .eof: Ok(-1)
                    let eof_lbl = self.enc.len();
                    self.enc.emit(&[0x48, 0xC7, 0xC2, 0xFF, 0xFF, 0xFF, 0xFF]); // mov rdx, -1
                    self.enc.emit_mov_eax_imm32(1);
                    let jmp_done2 = self.enc.len();
                    self.enc.emit(&[0xEB, 0x00]);
                    // .err: Err(-rax)
                    let err_lbl = self.enc.len();
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]);
                    let done_lbl = self.enc.len();
                    self.enc.code[jl_err + 1] =
                        ((err_lbl as isize) - ((jl_err + 2) as isize)) as u8;
                    self.enc.code[je_eof + 1] =
                        ((eof_lbl as isize) - ((je_eof + 2) as isize)) as u8;
                    self.enc.code[jmp_done1 + 1] =
                        ((done_lbl as isize) - ((jmp_done1 + 2) as isize)) as u8;
                    self.enc.code[jmp_done2 + 1] =
                        ((done_lbl as isize) - ((jmp_done2 + 2) as isize)) as u8;
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 16);
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysSpawn {
                dst_tag,
                dst_val,
                cmd_ptr,
                cmd_len,
            } => {
                let p_loc = self.resolve(*cmd_ptr);
                let l_loc = self.resolve(*cmd_len);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_spawn".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysThreadSpawn {
                dst_tag,
                dst_val,
                entry,
                arg,
            } => {
                let e_loc = self.resolve(*entry);
                let a_loc = self.resolve(*arg);
                self.load_into(Reg::Rdi, e_loc);
                self.load_into(Reg::Rsi, a_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_thread_spawn".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysThreadJoin {
                dst_tag,
                dst_val,
                handle,
            } => {
                let h_loc = self.resolve(*handle);
                self.load_into(Reg::Rdi, h_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_thread_join".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysAtomicNew {
                dst_tag,
                dst_val,
                init,
            } => {
                if self.abi.target != Target::LinuxX86_64 {
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xBA, 38, 0, 0, 0]);
                } else {
                    let init_loc = self.resolve(*init);
                    self.load_into(Reg::Rax, init_loc);
                    self.enc.emit(&[0x50]); // push init
                    // mmap(NULL, 4096, PROT_READ|PROT_WRITE=3, MAP_PRIVATE|MAP_ANON=0x22, -1, 0)
                    self.enc.emit_xor_edi_edi();
                    self.enc.emit_mov_esi_imm32(4096);
                    self.enc.emit_mov_edx_imm32(3);
                    self.enc.emit_mov_r10d_imm32(0x22);
                    self.enc.emit_mov_r8_imm64(-1);
                    self.enc.emit_xor_r9d_r9d();
                    self.enc.emit_mov_eax_imm32(9); // SYS_mmap
                    self.enc.emit_syscall();
                    self.enc.emit(&[0x59]); // pop init -> rcx
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x0A]); // jns .ok
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xEB, 0x0B]); // jmp .done (+11: 3+3+5)
                    self.enc.emit(&[0x48, 0x89, 0x08]); // mov [rax], rcx
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // val = ptr
                    self.enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysAtomicLoad { dst, ptr } => {
                let p_loc = self.resolve(*ptr);
                self.load_into(Reg::Rdi, p_loc);
                self.enc.emit(&[0x48, 0x8B, 0x07]); // mov rax, [rdi]
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysAtomicAdd { dst, ptr, delta } => {
                let p_loc = self.resolve(*ptr);
                let d_loc = self.resolve(*delta);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, d_loc);
                self.enc.emit(&[0xF0, 0x48, 0x0F, 0xC1, 0x37]); // lock xadd [rdi], rsi
                self.enc.emit_mov_rr(Reg::Rax, Reg::Rsi); // return old value
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysAtomicCas {
                dst,
                ptr,
                expected,
                desired,
            } => {
                let p_loc = self.resolve(*ptr);
                let e_loc = self.resolve(*expected);
                let d_loc = self.resolve(*desired);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rax, e_loc);
                self.load_into(Reg::Rdx, d_loc);
                self.enc.emit(&[0xF0, 0x48, 0x0F, 0xB1, 0x17]); // lock cmpxchg [rdi], rdx
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysAtomicFree { dst, ptr } => {
                if self.abi.target != Target::LinuxX86_64 {
                    self.enc.emit(&[0x48, 0xC7, 0xC0, 0xDA, 0xFF, 0xFF, 0xFF]); // -38 (ENOSYS)
                } else {
                    let p_loc = self.resolve(*ptr);
                    self.load_into(Reg::Rdi, p_loc);
                    self.enc.emit_mov_esi_imm32(4096);
                    self.enc.emit_mov_eax_imm32(11); // SYS_munmap
                    self.enc.emit_syscall();
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysEnvGet {
                dst_tag,
                dst_ptr,
                dst_len,
                key_ptr,
                key_len,
            } => {
                let p_loc = self.resolve(*key_ptr);
                let l_loc = self.resolve(*key_len);
                self.load_into(Reg::Rdi, p_loc);
                self.load_into(Reg::Rsi, l_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_env_get".to_string()));
                let tag_disp = self.vreg_disp(*dst_tag);
                let ptr_disp = self.vreg_disp(*dst_ptr);
                let len_disp = self.vreg_disp(*dst_len);
                self.enc.emit_store_rbp_rax(tag_disp);
                self.enc.emit_store_rbp_rdx(ptr_disp);
                self.enc.emit_store_rbp_rcx(len_disp);
            }
            Inst::SysReadFd {
                dst_tag,
                dst_val,
                fd,
                buf_ptr,
            } => {
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xBA, 0x01, 0x00, 0x00, 0x00]);
                } else {
                    let fd_loc = self.resolve(*fd);
                    let buf_loc = self.resolve(*buf_ptr);
                    self.load_into(Reg::Rdi, fd_loc);
                    self.load_into(Reg::R8, buf_loc);
                    self.enc.emit(&[0x49, 0x8B, 0x30]); // mov rsi, [r8]
                    self.enc.emit(&[0x49, 0x8B, 0x48, 0x08]); // mov rcx, [r8 + 8]
                    self.enc.emit(&[0x49, 0x8B, 0x50, 0x10]); // mov rdx, [r8 + 16]
                    self.enc.emit(&[0x48, 0x01, 0xCE]); // add rsi, rcx
                    self.enc.emit(&[0x48, 0x29, 0xCA]); // sub rdx, rcx
                    self.enc.emit(&[0x41, 0x50]); // push r8
                    self.enc.emit_mov_eax_imm32(self.abi.sys_read);
                    self.enc.emit_syscall();
                    self.enc.emit(&[0x41, 0x58]); // pop r8
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x0A]); // jns .ok
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xEB, 0x0C]); // jmp .done
                    self.enc.emit(&[0x49, 0x01, 0x40, 0x08]); // add [r8 + 8], rax
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit_mov_eax_imm32(1);
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::Argc { dst } => {
                self.enc.emit_mov_reg_pe_bss_fixup(Reg::Rcx);
                self.enc.emit(&[0x48, 0x8B, 0x01]); // mov rax, [rcx]
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysGetRandom { dst } => {
                if self.abi.target == Target::LinuxX86_64 {
                    // sub rsp, 16; getrandom(rsp, 8, 0)
                    self.enc.emit(&[0x48, 0x83, 0xEC, 0x10]);
                    self.enc.emit(&[0xB8, 0x3E, 0x01, 0x00, 0x00]); // mov eax, 318
                    self.enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
                    self.enc.emit(&[0xBE, 0x08, 0x00, 0x00, 0x00]); // mov esi, 8
                    self.enc.emit(&[0x31, 0xD2]); // xor edx, edx
                    self.enc.emit(&[0x0F, 0x05]); // syscall
                    self.enc.emit(&[0x48, 0x8B, 0x04, 0x24]); // mov rax, [rsp]
                    self.enc.emit(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16
                } else {
                    self.enc.emit(&[0x31, 0xC0]); // xor eax, eax
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysTimeNs { dst } => {
                if self.abi.target == Target::LinuxX86_64 {
                    // sub rsp, 16; __zev_vdso_clock_gettime(CLOCK_MONOTONIC=1, rsp)
                    self.enc.emit(&[0x48, 0x83, 0xEC, 0x10]);
                    self.enc.emit(&[0xBF, 0x01, 0x00, 0x00, 0x00]); // mov edi, 1
                    self.enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
                    self.enc
                        .emit_call_fixup(FixupTarget::Func("__zev_vdso_clock_gettime".to_string()));
                    self.enc.emit(&[0x48, 0x8B, 0x04, 0x24]); // mov rax, [rsp]
                    self.enc.emit(&[0x48, 0x69, 0xC0, 0x00, 0xCA, 0x9A, 0x3B]); // imul rax, rax, 1e9
                    self.enc.emit(&[0x48, 0x03, 0x44, 0x24, 0x08]); // add rax, [rsp+8]
                    self.enc.emit(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16
                } else {
                    self.enc.emit(&[0x31, 0xC0]); // xor eax, eax
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysTimeWallMs { dst } => {
                if self.abi.target == Target::LinuxX86_64 {
                    // sub rsp, 16; __zev_vdso_clock_gettime(CLOCK_REALTIME=0, rsp)
                    self.enc.emit(&[0x48, 0x83, 0xEC, 0x10]);
                    self.enc.emit(&[0x31, 0xFF]); // xor edi, edi (CLOCK_REALTIME=0)
                    self.enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
                    self.enc
                        .emit_call_fixup(FixupTarget::Func("__zev_vdso_clock_gettime".to_string()));
                    self.enc.emit(&[0x48, 0x8B, 0x44, 0x24, 0x08]); // mov rax, [rsp+8] (tv_nsec)
                    self.enc.emit(&[0x31, 0xD2]); // xor edx, edx
                    self.enc.emit(&[0xB9, 0x40, 0x42, 0x0F, 0x00]); // mov ecx, 1_000_000
                    self.enc.emit(&[0x48, 0xF7, 0xF1]); // div rcx
                    self.enc.emit(&[0x48, 0x8B, 0x0C, 0x24]); // mov rcx, [rsp] (tv_sec)
                    self.enc.emit(&[0x48, 0x69, 0xC9, 0xE8, 0x03, 0x00, 0x00]); // imul rcx, rcx, 1000
                    self.enc.emit(&[0x48, 0x01, 0xC8]); // add rax, rcx
                    self.enc.emit(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16
                } else {
                    self.enc.emit(&[0x31, 0xC0]); // xor eax, eax
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysTrapStop { dst } => {
                if self.abi.target == Target::LinuxX86_64 {
                    // Build Linux x86-64 struct sigaction (32 bytes) on stack:
                    //   [rsp+0]  = sa_handler (&__zev_sig_stop_handler)
                    //   [rsp+8]  = sa_flags   (SA_RESTORER = 0x0400_0000)
                    //   [rsp+16] = sa_restorer (&__zev_sig_restorer)
                    //   [rsp+24] = sa_mask    (0)
                    self.enc.emit(&[0x48, 0x83, 0xEC, 0x20]); // sub rsp, 32
                    self.enc.emit(&[0x48, 0x8D, 0x05, 0, 0, 0, 0]); // lea rax, [rip + handler]
                    self.enc.fixups.push(Fixup {
                        patch_offset: self.enc.len() - 4,
                        is_abs64: false,
                        target: FixupTarget::Func("__zev_sig_stop_handler".to_string()),
                    });
                    self.enc.emit(&[0x48, 0x89, 0x04, 0x24]); // mov [rsp], rax
                    self.enc
                        .emit(&[0x48, 0xC7, 0x44, 0x24, 0x08, 0x00, 0x00, 0x00, 0x04]); // SA_RESTORER
                    self.enc.emit(&[0x48, 0x8D, 0x05, 0, 0, 0, 0]); // lea rax, [rip + restorer]
                    self.enc.fixups.push(Fixup {
                        patch_offset: self.enc.len() - 4,
                        is_abs64: false,
                        target: FixupTarget::Func("__zev_sig_restorer".to_string()),
                    });
                    self.enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x10]); // mov [rsp+16], rax
                    self.enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x18, 0, 0, 0, 0]); // sa_mask = 0
                    // rt_sigaction(SIGINT=2, rsp, NULL, 8)
                    self.enc.emit_mov_edi_imm32(2);
                    self.enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
                    self.enc.emit_xor_edx_edx();
                    self.enc.emit(&[0x41, 0xBA, 8, 0, 0, 0]); // mov r10d, 8
                    self.enc.emit_mov_eax_imm32(13); // SYS_rt_sigaction
                    self.enc.emit_syscall();
                    self.enc.emit(&[0x49, 0x89, 0xC0]); // mov r8, rax (preserved across syscall)
                    // rt_sigaction(SIGTERM=15, rsp, NULL, 8)
                    self.enc.emit_mov_edi_imm32(15);
                    self.enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
                    self.enc.emit_xor_edx_edx();
                    self.enc.emit(&[0x41, 0xBA, 8, 0, 0, 0]); // mov r10d, 8
                    self.enc.emit_mov_eax_imm32(13); // SYS_rt_sigaction
                    self.enc.emit_syscall();
                    self.enc.emit(&[0x4C, 0x09, 0xC0]); // or rax, r8 (0 iff both succeeded)
                    self.enc.emit(&[0x48, 0x83, 0xC4, 0x20]); // add rsp, 32
                } else {
                    self.enc.emit(&[0x31, 0xC0]);
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysStopFlag { dst } => {
                if self.abi.target == Target::LinuxX86_64 {
                    self.enc.emit_mov_reg_pe_bss_fixup(Reg::Rax);
                    self.enc.emit(&[0x48, 0x8B, 0x40, 0x40]); // mov rax, [rax + 64]
                } else {
                    self.enc.emit(&[0x31, 0xC0]);
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::SysSleepMs { dst, ms } => {
                let ms_loc = self.resolve(*ms);
                self.load_into(Reg::Rax, ms_loc);
                if self.abi.target == Target::LinuxX86_64 {
                    self.enc.emit(&[0x48, 0x99]); // cqo
                    self.enc.emit(&[0xB9, 0xE8, 0x03, 0x00, 0x00]); // mov ecx, 1000
                    self.enc.emit(&[0x48, 0xF7, 0xF9]); // idiv rcx
                    self.enc.emit(&[0x48, 0x69, 0xD2, 0x40, 0x42, 0x0F, 0x00]); // imul rdx, rdx, 1e6
                    self.enc.emit(&[0x48, 0x83, 0xEC, 0x10]); // sub rsp, 16
                    self.enc.emit(&[0x48, 0x89, 0x04, 0x24]); // mov [rsp], rax
                    self.enc.emit(&[0x48, 0x89, 0x54, 0x24, 0x08]); // mov [rsp+8], rdx
                    self.enc.emit(&[0xB8, 0x23, 0x00, 0x00, 0x00]); // mov eax, 35 (nanosleep)
                    self.enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
                    self.enc.emit(&[0x31, 0xF6]); // xor esi, esi
                    self.enc.emit(&[0x0F, 0x05]); // syscall
                    self.enc.emit(&[0x48, 0x83, 0xC4, 0x10]); // add rsp, 16
                } else {
                    self.enc.emit(&[0x31, 0xC0]); // xor eax, eax
                }
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::ArgAt {
                dst_ptr,
                dst_len,
                idx,
            } => {
                let idx_loc = self.resolve(*idx);
                self.load_into(Reg::Rsi, idx_loc);
                self.enc.emit_mov_reg_pe_bss_fixup(Reg::Rdx);
                self.enc.emit(&[0x48, 0x8B, 0x0A]); // mov rcx, [rdx] (argc)
                self.enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
                self.enc.emit_jae_fixup(FixupTarget::Trap);
                self.enc.emit(&[0x48, 0x8B, 0x52, 0x08]); // mov rdx, [rdx + 8] (argv)
                self.enc.emit(&[0x48, 0x8B, 0x04, 0xF2]); // mov rax, [rdx + rsi*8]
                self.enc.emit(&[0x31, 0xC9]); // xor ecx, ecx
                self.enc.emit(&[0x80, 0x3C, 0x08, 0x00]); // cmp byte [rax + rcx], 0
                self.enc.emit(&[0x74, 0x06]); // je +6
                self.enc.emit(&[0x48, 0x83, 0xC1, 0x01]); // add rcx, 1
                self.enc.emit(&[0xEB, 0xF4]); // jmp -12
                self.emit_store_pair(*dst_ptr, *dst_len, true);
            }
            _ => return false,
        }
        true
    }
}
