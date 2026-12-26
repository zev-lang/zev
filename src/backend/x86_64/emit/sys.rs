use crate::Target;
use crate::ir::*;
use crate::format::pe;

use super::super::encoder::Reg;
use super::super::{BSS_VADDR, FixupTarget};
use super::EmitCtx;

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_sys_or_str(
        &mut self,
        inst: &Inst,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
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
                    self.enc
                        .emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]);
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
            Inst::PrintI64 { dst, val } => {
                let loc = self.resolve(*val);
                self.load_into(Reg::Rdi, loc);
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
                    self.enc
                        .emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]);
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
            Inst::SysTcpListen {
                dst_tag,
                dst_val,
                port,
            } => {
                let loc = self.resolve(*port);
                self.load_into(Reg::Rdi, loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_tcp_listen".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysTcpConnect {
                dst_tag,
                dst_val,
                port,
            } => {
                let loc = self.resolve(*port);
                self.load_into(Reg::Rdi, loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_tcp_connect".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysTcpAccept {
                dst_tag,
                dst_val,
                listen_fd,
            } => {
                let loc = self.resolve(*listen_fd);
                self.load_into(Reg::Rdi, loc);
                self.enc.emit_xor_esi_esi();
                self.enc.emit_xor_edx_edx();
                self.enc.emit_mov_eax_imm32(self.abi.sys_accept);
                self.enc.emit_syscall();
                self.enc.emit_test_rax_rax();
                self.enc.emit(&[0x79, 0x0A]); // jns +10
                self.enc.emit_neg_rax();
                self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                self.enc.emit(&[0x31, 0xC0]);
                self.enc.emit(&[0xEB, 0x08]);
                self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                self.enc.emit_mov_eax_imm32(1);
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysSetNonblock {
                dst_tag,
                dst_val,
                fd,
            } => {
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
                    self.enc.emit(&[0xBA, 0x01, 0x00, 0x00, 0x00]); // errno = 1
                } else {
                    let fd_loc = self.resolve(*fd);
                    self.load_into(Reg::Rdi, fd_loc);
                    self.enc.emit(&[0x57]); // push rdi (save fd)
                    self.enc.emit_mov_esi_imm32(3); // F_GETFL
                    self.enc.emit_xor_edx_edx();
                    self.enc.emit_mov_eax_imm32(self.abi.sys_fcntl);
                    self.enc.emit_syscall();
                    self.enc.emit(&[0x5F]); // pop rdi (restore fd)
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x00]); // jns .set
                    let jns_set = self.enc.len() - 1;
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
                    self.enc.emit(&[0xEB, 0x00]); // jmp .done
                    let jmp_done1 = self.enc.len() - 1;
                    // .set: fcntl(fd, F_SETFL=4, flags | o_nonblock)
                    let set_lbl = self.enc.len();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x48, 0x81, 0xCA]); // or rdx, imm32
                    self.enc
                        .code
                        .extend_from_slice(&self.abi.o_nonblock.to_le_bytes());
                    self.enc.emit_mov_esi_imm32(4); // F_SETFL
                    self.enc.emit_mov_eax_imm32(self.abi.sys_fcntl);
                    self.enc.emit_syscall();
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x00]); // jns .ok
                    let jns_ok = self.enc.len() - 1;
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]); // xor eax, eax
                    self.enc.emit(&[0xEB, 0x00]); // jmp .done
                    let jmp_done2 = self.enc.len() - 1;
                    // .ok:
                    let ok_lbl = self.enc.len();
                    self.enc.emit(&[0x31, 0xD2]); // xor edx, edx
                    self.enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
                    let done_lbl = self.enc.len();
                    self.enc.code[jns_set] = ((set_lbl as isize) - ((jns_set + 1) as isize)) as u8;
                    self.enc.code[jmp_done1] =
                        ((done_lbl as isize) - ((jmp_done1 + 1) as isize)) as u8;
                    self.enc.code[jns_ok] = ((ok_lbl as isize) - ((jns_ok + 1) as isize)) as u8;
                    self.enc.code[jmp_done2] =
                        ((done_lbl as isize) - ((jmp_done2 + 1) as isize)) as u8;
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysPollRead {
                dst_tag,
                dst_val,
                fd,
                timeout_ms,
            } => {
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xBA, 0x01, 0x00, 0x00, 0x00]);
                } else {
                    let fd_loc = self.resolve(*fd);
                    let t_loc = self.resolve(*timeout_ms);
                    self.load_into(Reg::Rax, fd_loc);
                    self.load_into(Reg::Rdx, t_loc);
                    // Build struct pollfd { int fd; short events; short revents; } on stack (16B aligned).
                    self.enc.emit_sub_rsp_imm32(16);
                    self.enc.emit(&[0x89, 0x04, 0x24]); // mov [rsp], eax (fd)
                    self.enc.emit(&[0x66, 0xC7, 0x44, 0x24, 0x04, 1, 0]); // events = POLLIN (1)
                    self.enc.emit(&[0x66, 0xC7, 0x44, 0x24, 0x06, 0, 0]); // revents = 0
                    self.enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
                    self.enc.emit_mov_esi_imm32(1); // nfds = 1
                    self.enc.emit_mov_eax_imm32(self.abi.sys_poll);
                    self.enc.emit_syscall();
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 16);
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x0A]); // jns .ok
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
                    self.enc.emit(&[0xEB, 0x08]); // jmp .done
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // val = ready count (0 or 1)
                    self.enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysEpollCreate { dst_tag, dst_val } => {
                if self.abi.target == Target::MacosX86_64 {
                    self.enc.emit_mov_eax_imm32(0x200_016A); // SYS_kqueue (362)
                    self.enc.emit_syscall();
                    self.enc.emit(&[0x73, 0x00]); // jnc .ok
                    let jnc_ok = self.enc.len() - 1;
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // errno in rax on macOS
                    self.enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
                    self.enc.emit(&[0xEB, 0x00]); // jmp .done
                    let jmp_done = self.enc.len() - 1;
                    let ok_lbl = self.enc.len();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // val = kq fd
                    self.enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
                    let done_lbl = self.enc.len();
                    self.enc.code[jnc_ok] = ((ok_lbl as isize) - ((jnc_ok + 1) as isize)) as u8;
                    self.enc.code[jmp_done] =
                        ((done_lbl as isize) - ((jmp_done + 1) as isize)) as u8;
                } else if self.abi.target != Target::LinuxX86_64 {
                    self.enc.emit(&[0x31, 0xC0]); // Err(ENOSYS=38)
                    self.enc.emit(&[0xBA, 38, 0, 0, 0]);
                } else {
                    self.enc.emit_xor_edi_edi(); // flags = 0
                    self.enc.emit_mov_eax_imm32(291); // SYS_epoll_create1
                    self.enc.emit_syscall();
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x0A]); // jns .ok
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xEB, 0x08]);
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit_mov_eax_imm32(1);
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysEpollCtl {
                dst_tag,
                dst_val,
                epfd,
                op,
                fd,
            } => {
                if self.abi.target == Target::MacosX86_64 {
                    let ep_loc = self.resolve(*epfd);
                    let op_loc = self.resolve(*op);
                    let fd_loc = self.resolve(*fd);
                    self.load_into(Reg::Rdi, ep_loc);
                    self.load_into(Reg::Rcx, op_loc);
                    self.load_into(Reg::Rdx, fd_loc);
                    // Build 32-byte macOS struct kevent on stack:
                    // [0..8] ident=fd, [8..10] filter=EVFILT_READ(-1), [10..12] flags=(EV_ADD|EV_ENABLE=5 | EV_DELETE=2)
                    self.enc.emit_sub_rsp_imm32(32);
                    self.enc.emit(&[0x48, 0x89, 0x14, 0x24]); // mov [rsp], rdx (ident = fd)
                    self.enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x08, 0, 0, 0, 0]);
                    self.enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x10, 0, 0, 0, 0]);
                    self.enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x18, 0, 0, 0, 0]);
                    self.enc.emit(&[0x66, 0xC7, 0x44, 0x24, 0x08, 0xFF, 0xFF]); // EVFILT_READ = -1
                    // flags = if op == 2 { EV_DELETE(2) } else { EV_ADD|EV_ENABLE(5) }
                    self.enc.emit(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                    self.enc.emit(&[0xB8, 0x05, 0x00, 0x00, 0x00]); // mov eax, 5
                    self.enc.emit(&[0x75, 0x05]); // jne +5
                    self.enc.emit(&[0xB8, 0x02, 0x00, 0x00, 0x00]); // mov eax, 2
                    self.enc.emit(&[0x66, 0x89, 0x44, 0x24, 0x0A]); // mov [rsp+10], ax (flags)
                    // kevent(kq=rdi, changelist=rsp, nchanges=1, eventlist=0, nevents=0, timeout=0)
                    self.enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
                    self.enc.emit_mov_edx_imm32(1); // nchanges = 1
                    self.enc.emit(&[0x45, 0x31, 0xD2]); // xor r10d, r10d (eventlist = NULL)
                    self.enc.emit(&[0x45, 0x31, 0xC0]); // xor r8d, r8d (nevents = 0)
                    self.enc.emit_xor_r9d_r9d(); // timeout = NULL
                    self.enc.emit_mov_eax_imm32(0x200_016B); // SYS_kevent (363)
                    self.enc.emit_syscall();
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 32);
                    self.enc.emit(&[0x73, 0x00]); // jnc .ok
                    let jnc_ok = self.enc.len() - 1;
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xEB, 0x00]); // jmp .done
                    let jmp_done = self.enc.len() - 1;
                    let ok_lbl = self.enc.len();
                    self.enc.emit(&[0x31, 0xD2]); // val = 0
                    self.enc.emit_mov_eax_imm32(1); // tag = 1
                    let done_lbl = self.enc.len();
                    self.enc.code[jnc_ok] = ((ok_lbl as isize) - ((jnc_ok + 1) as isize)) as u8;
                    self.enc.code[jmp_done] =
                        ((done_lbl as isize) - ((jmp_done + 1) as isize)) as u8;
                } else if self.abi.target != Target::LinuxX86_64 {
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xBA, 38, 0, 0, 0]);
                } else {
                    let ep_loc = self.resolve(*epfd);
                    let op_loc = self.resolve(*op);
                    let fd_loc = self.resolve(*fd);
                    self.load_into(Reg::Rdi, ep_loc);
                    self.load_into(Reg::Rsi, op_loc);
                    self.load_into(Reg::Rdx, fd_loc);
                    // Packed Linux x86-64 struct epoll_event { u32 events; u64 data; } (12 bytes)
                    self.enc.emit_sub_rsp_imm32(16);
                    self.enc.emit(&[0xC7, 0x04, 0x24, 1, 0, 0, 0]); // events = EPOLLIN (1)
                    self.enc.emit(&[0x48, 0x89, 0x54, 0x24, 0x04]); // data.u64 = fd
                    self.enc.emit(&[0x49, 0x89, 0xE2]); // mov r10, rsp
                    self.enc.emit_mov_eax_imm32(233); // SYS_epoll_ctl
                    self.enc.emit_syscall();
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 16);
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x0A]); // jns .ok
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xEB, 0x07]); // jmp .done (+7: 2+5)
                    self.enc.emit(&[0x31, 0xD2]); // xor edx, edx (val = 0)
                    self.enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
                }
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysEpollWaitOne {
                dst_tag,
                dst_val,
                epfd,
                timeout_ms,
            } => {
                if self.abi.target == Target::MacosX86_64 {
                    let ep_loc = self.resolve(*epfd);
                    let t_loc = self.resolve(*timeout_ms);
                    self.load_into(Reg::Rax, t_loc);
                    self.load_into(Reg::Rdi, ep_loc);
                    // Convert timeout_ms -> struct timespec { tv_sec, tv_nsec } at [rsp+32]
                    self.enc.emit_sub_rsp_imm32(48); // [rsp..32]=kevent, [rsp+32..48]=timespec
                    self.enc.emit_mov_r_imm64(Reg::Rcx, 1000);
                    self.enc.emit_cqo();
                    self.enc.emit_idiv_rcx(); // rax = tv_sec, rdx = rem_ms
                    self.enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x20]); // [rsp+32] = tv_sec
                    self.enc.emit_mov_r_imm64(Reg::Rcx, 1_000_000);
                    self.enc.emit_mov_rr(Reg::Rax, Reg::Rdx);
                    self.enc.emit_imul_rax_rcx(); // rax = tv_nsec
                    self.enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x28]); // [rsp+40] = tv_nsec
                    // kevent(kq=rdi, changelist=NULL, nchanges=0, eventlist=rsp, nevents=1, timeout=rsp+32)
                    self.enc.emit_xor_esi_esi();
                    self.enc.emit_xor_edx_edx();
                    self.enc.emit(&[0x49, 0x89, 0xE2]); // mov r10, rsp (eventlist)
                    self.enc.emit(&[0x41, 0xB8, 1, 0, 0, 0]); // mov r8d, 1 (nevents)
                    self.enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x20]); // lea r9, [rsp+32] (timeout)
                    self.enc.emit_mov_eax_imm32(0x200_016B); // SYS_kevent (363)
                    self.enc.emit_syscall();
                    self.enc.emit(&[0x73, 0x00]); // jnc .non_err
                    let jnc_ok = self.enc.len() - 1;
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xEB, 0x00]); // jmp .done
                    let jmp_done1 = self.enc.len() - 1;
                    let nn_lbl = self.enc.len();
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x75, 0x00]); // jnz .ready
                    let jnz_ready = self.enc.len() - 1;
                    self.enc.emit_mov_r_imm64(Reg::Rdx, -1); // timeout -> -1
                    self.enc.emit_mov_eax_imm32(1);
                    self.enc.emit(&[0xEB, 0x00]); // jmp .done
                    let jmp_done2 = self.enc.len() - 1;
                    let ready_lbl = self.enc.len();
                    self.enc.emit(&[0x48, 0x8B, 0x14, 0x24]); // mov rdx, [rsp] (kevent.ident)
                    self.enc.emit_mov_eax_imm32(1);
                    let done_lbl = self.enc.len();
                    self.enc.code[jnc_ok] = ((nn_lbl as isize) - ((jnc_ok + 1) as isize)) as u8;
                    self.enc.code[jmp_done1] =
                        ((done_lbl as isize) - ((jmp_done1 + 1) as isize)) as u8;
                    self.enc.code[jnz_ready] =
                        ((ready_lbl as isize) - ((jnz_ready + 1) as isize)) as u8;
                    self.enc.code[jmp_done2] =
                        ((done_lbl as isize) - ((jmp_done2 + 1) as isize)) as u8;
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 48);
                } else if self.abi.target != Target::LinuxX86_64 {
                    self.enc.emit(&[0x31, 0xC0]);
                    self.enc.emit(&[0xBA, 38, 0, 0, 0]);
                } else {
                    let ep_loc = self.resolve(*epfd);
                    let t_loc = self.resolve(*timeout_ms);
                    self.load_into(Reg::Rax, t_loc);
                    self.enc.emit(&[0x49, 0x89, 0xC2]); // mov r10, rax (timeout_ms)
                    self.load_into(Reg::Rdi, ep_loc);
                    self.enc.emit_sub_rsp_imm32(16);
                    self.enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp (&ev)
                    self.enc.emit_mov_edx_imm32(1); // maxevents = 1
                    self.enc.emit_mov_eax_imm32(232); // SYS_epoll_wait
                    self.enc.emit_syscall();
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x79, 0x00]); // jns .non_neg
                    let jns_non_neg = self.enc.len() - 1;
                    self.enc.emit_neg_rax();
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                    self.enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
                    self.enc.emit(&[0xEB, 0x00]); // jmp .done
                    let jmp_done1 = self.enc.len() - 1;
                    // .non_neg: if rax == 0 => Ok(-1) else Ok([rsp+4])
                    let nn_lbl = self.enc.len();
                    self.enc.emit_test_rax_rax();
                    self.enc.emit(&[0x75, 0x00]); // jnz .ready
                    let jnz_ready = self.enc.len() - 1;
                    self.enc.emit_mov_r_imm64(Reg::Rdx, -1); // timeout -> -1
                    self.enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
                    self.enc.emit(&[0xEB, 0x00]); // jmp .done
                    let jmp_done2 = self.enc.len() - 1;
                    let ready_lbl = self.enc.len();
                    self.enc.emit(&[0x48, 0x8B, 0x54, 0x24, 0x04]); // mov rdx, [rsp+4] (ev.data.u64)
                    self.enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
                    let done_lbl = self.enc.len();
                    self.enc.code[jns_non_neg] =
                        ((nn_lbl as isize) - ((jns_non_neg + 1) as isize)) as u8;
                    self.enc.code[jmp_done1] =
                        ((done_lbl as isize) - ((jmp_done1 + 1) as isize)) as u8;
                    self.enc.code[jnz_ready] =
                        ((ready_lbl as isize) - ((jnz_ready + 1) as isize)) as u8;
                    self.enc.code[jmp_done2] =
                        ((done_lbl as isize) - ((jmp_done2 + 1) as isize)) as u8;
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 16);
                }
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
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit_mov_reg_pe_bss_fixup(Reg::Rcx);
                } else {
                    self.enc.emit_mov_r_imm64(Reg::Rcx, BSS_VADDR as i64);
                }
                self.enc.emit(&[0x48, 0x8B, 0x01]); // mov rax, [rcx]
                self.store_rax_if_needed(*dst, bb, inst_idx, inst_count);
            }
            Inst::ArgAt {
                dst_ptr,
                dst_len,
                idx,
            } => {
                let idx_loc = self.resolve(*idx);
                self.load_into(Reg::Rsi, idx_loc);
                if self.abi.target == Target::WindowsX86_64 {
                    self.enc.emit_mov_reg_pe_bss_fixup(Reg::Rdx);
                } else {
                    self.enc.emit_mov_r_imm64(Reg::Rdx, BSS_VADDR as i64);
                }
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
            _ => unreachable!("non-sys/str instruction passed to emit_sys_or_str"),
        }
    }
}
