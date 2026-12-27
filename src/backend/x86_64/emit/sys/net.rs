use crate::ir::*;
use crate::Target;

use super::super::super::encoder::Reg;
use super::super::super::FixupTarget;
use super::super::EmitCtx;

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_sys_net(&mut self, inst: &Inst) -> bool {
        match inst {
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
            Inst::SysTcpConnectIp {
                dst_tag,
                dst_val,
                ip_le,
                port,
            } => {
                let ip_loc = self.resolve(*ip_le);
                let p_loc = self.resolve(*port);
                self.load_into(Reg::Rdi, ip_loc);
                self.load_into(Reg::Rsi, p_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_tcp_connect_ip".to_string()));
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
            _ => return false,
        }
        true
    }
}
