use crate::Target;
use crate::ir::*;

use super::super::super::FixupTarget;
use super::super::super::encoder::{Encoder, Reg};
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
            Inst::SysTcpConnectIpNb {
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
                    .emit_call_fixup(FixupTarget::Func("__zev_tcp_connect_ip_nb".to_string()));
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            Inst::SysUdpExchange {
                dst_tag,
                dst_val,
                ip_le,
                port,
                req_ptr,
                req_len,
                buf_ptr,
            } => {
                let ip_loc = self.resolve(*ip_le);
                let port_loc = self.resolve(*port);
                let rp_loc = self.resolve(*req_ptr);
                let rl_loc = self.resolve(*req_len);
                let b_loc = self.resolve(*buf_ptr);
                self.load_into(Reg::Rdi, ip_loc);
                self.load_into(Reg::Rsi, port_loc);
                self.load_into(Reg::Rdx, rp_loc);
                self.load_into(Reg::Rcx, rl_loc);
                self.load_into(Reg::R8, b_loc);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_udp_exchange".to_string()));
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
                self.enc.emit(&[0x79, 0x00]); // jns .ok
                let jns_ok = self.enc.len() - 1;
                self.enc.emit_neg_rax();
                self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                self.enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
                self.enc.emit(&[0xEB, 0x00]); // jmp .done
                let jmp_done = self.enc.len() - 1;
                let ok_lbl = self.enc.len();
                if self.abi.target == Target::LinuxX86_64 || self.abi.target == Target::MacosX86_64
                {
                    // Enable TCP_NODELAY on accepted sockets to avoid Nagle/delayed-ACK stalls.
                    self.enc.emit_sub_rsp_imm32(16);
                    self.enc.emit(&[0x48, 0x89, 0x04, 0x24]); // mov [rsp], rax (save cfd)
                    self.enc.emit(&[0xC7, 0x44, 0x24, 0x08, 1, 0, 0, 0]); // one = 1
                    self.enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
                    self.enc.emit_mov_esi_imm32(6); // IPPROTO_TCP
                    self.enc.emit_mov_edx_imm32(1); // TCP_NODELAY
                    self.enc.emit(&[0x4C, 0x8D, 0x54, 0x24, 0x08]); // lea r10, [rsp+8]
                    self.enc.emit_mov_r8_imm64(4);
                    self.enc.emit_mov_eax_imm32(self.abi.sys_setsockopt);
                    self.enc.emit_syscall();
                    self.enc.emit(&[0x48, 0x8B, 0x14, 0x24]); // mov rdx, [rsp]
                    self.enc.emit_add_reg_imm32(Reg::Rsp, 16);
                } else {
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                }
                self.enc.emit_mov_eax_imm32(1);
                let done_lbl = self.enc.len();
                self.enc.code[jns_ok] = ((ok_lbl as isize) - ((jns_ok + 1) as isize)) as u8;
                self.enc.code[jmp_done] = ((done_lbl as isize) - ((jmp_done + 1) as isize)) as u8;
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
                    // filter: op >= 3 => EVFILT_WRITE (-2 = 0xFFFE), else EVFILT_READ (-1 = 0xFFFF)
                    self.enc.emit(&[0x66, 0xC7, 0x44, 0x24, 0x08, 0xFF, 0xFF]); // EVFILT_READ = -1
                    self.enc.emit(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
                    self.enc.emit(&[0x7C, 0x07]); // jl +7
                    self.enc.emit(&[0x66, 0xC7, 0x44, 0x24, 0x08, 0xFE, 0xFF]); // EVFILT_WRITE = -2
                    // flags = if op == 2 || op == 4 { EV_DELETE(2) } else { EV_ADD|EV_ENABLE(5) }
                    self.enc.emit(&[0xB8, 0x05, 0x00, 0x00, 0x00]); // mov eax, 5
                    self.enc.emit(&[0x48, 0x83, 0xF9, 0x02]); // cmp rcx, 2
                    self.enc.emit(&[0x74, 0x06]); // je .del (+6)
                    self.enc.emit(&[0x48, 0x83, 0xF9, 0x04]); // cmp rcx, 4
                    self.enc.emit(&[0x75, 0x05]); // jne .set_flags (+5)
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
                    // op: 1=ADD(IN), 2=DEL, 3=MOD(IN|OUT), 4=MOD(IN)
                    self.enc.emit(&[0x41, 0xB8, 1, 0, 0, 0]); // mov r8d, EPOLLIN (1)
                    self.enc.emit(&[0x48, 0x83, 0xFE, 0x03]); // cmp rsi, 3
                    self.enc.emit(&[0x75, 0x00]); // jne .chk4
                    let jne_chk4 = self.enc.len() - 1;
                    self.enc.emit(&[0x41, 0xB8, 5, 0, 0, 0]); // mov r8d, EPOLLIN|EPOLLOUT (5)
                    self.enc.emit(&[0xEB, 0x00]); // jmp .do_ctl
                    let jmp_do1 = self.enc.len() - 1;
                    let chk4_lbl = self.enc.len();
                    self.enc.emit(&[0x48, 0x83, 0xFE, 0x04]); // cmp rsi, 4
                    self.enc.emit(&[0x75, 0x00]); // jne .do_ctl
                    let jne_do2 = self.enc.len() - 1;
                    self.enc.emit_mov_esi_imm32(3); // EPOLL_CTL_MOD
                    let do_ctl_lbl = self.enc.len();
                    self.enc.code[jne_chk4] =
                        ((chk4_lbl as isize) - ((jne_chk4 + 1) as isize)) as u8;
                    self.enc.code[jmp_do1] =
                        ((do_ctl_lbl as isize) - ((jmp_do1 + 1) as isize)) as u8;
                    self.enc.code[jne_do2] =
                        ((do_ctl_lbl as isize) - ((jne_do2 + 1) as isize)) as u8;
                    // Packed Linux x86-64 struct epoll_event { u32 events; u64 data; } (12 bytes)
                    self.enc.emit_sub_rsp_imm32(16);
                    self.enc.emit(&[0x44, 0x89, 0x04, 0x24]); // mov [rsp], r8d (events)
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
            Inst::SysEpollWait {
                dst_tag,
                dst_val,
                epfd,
                vec_ptr,
                max_events,
                timeout_ms,
            } => {
                if self.abi.target != Target::LinuxX86_64 && self.abi.target != Target::MacosX86_64
                {
                    self.enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
                    self.enc.emit(&[0xBA, 38, 0, 0, 0]); // ENOSYS = 38
                    self.emit_store_pair(*dst_tag, *dst_val, false);
                    return true;
                }
                let is_macos = self.abi.target == Target::MacosX86_64;
                // Stack layout (16-byte aligned before call __zev_vec_grow):
                //   Linux x86-64:  [rsp+0..768]   = 64 * epoll_event (12 bytes each: u32 events, u64 data at +4)
                //                  [rsp+768..800] = saved { vec_ptr, count, idx, pad }
                //   macOS x86-64:  [rsp+0..2048]  = 64 * kevent (32 bytes each: u64 ident at +0)
                //                  [rsp+2048..2064] = timespec { tv_sec, tv_nsec }
                //                  [rsp+2064..2096] = saved { vec_ptr, count, idx, pad }
                let ev_size: i32 = if is_macos { 32 } else { 12 };
                let ev_data_off: i32 = if is_macos { 0 } else { 4 };
                let buf_bytes: i32 = ev_size * 64;
                let save_base: i32 = if is_macos { buf_bytes + 16 } else { buf_bytes };
                let frame_bytes: i32 = save_base + 32; // multiple of 16 (800 or 2096)

                let ep_loc = self.resolve(*epfd);
                let vp_loc = self.resolve(*vec_ptr);
                let me_loc = self.resolve(*max_events);
                let t_loc = self.resolve(*timeout_ms);

                self.enc.emit_sub_rsp_imm32(frame_bytes);
                let store_rsp_rax = |enc: &mut Encoder, disp: i32| {
                    enc.emit(&[0x48, 0x89, 0x84, 0x24]);
                    enc.emit_i32(disp);
                };
                let store_rsp_rcx = |enc: &mut Encoder, disp: i32| {
                    enc.emit(&[0x48, 0x89, 0x8C, 0x24]);
                    enc.emit_i32(disp);
                };
                let load_rsp_rax = |enc: &mut Encoder, disp: i32| {
                    enc.emit(&[0x48, 0x8B, 0x84, 0x24]);
                    enc.emit_i32(disp);
                };
                let load_rsp_rcx = |enc: &mut Encoder, disp: i32| {
                    enc.emit(&[0x48, 0x8B, 0x8C, 0x24]);
                    enc.emit_i32(disp);
                };
                let emit_jcc32 = |enc: &mut Encoder, op2: u8| -> usize {
                    enc.emit(&[0x0F, op2, 0, 0, 0, 0]);
                    enc.len() - 4
                };
                let emit_jmp32 = |enc: &mut Encoder| -> usize {
                    enc.emit(&[0xE9, 0, 0, 0, 0]);
                    enc.len() - 4
                };
                let patch32 = |enc: &mut Encoder, pos: usize, target: usize| {
                    let rel = (target as isize) - ((pos + 4) as isize);
                    enc.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
                };

                // Load max_events into rax; if <= 0 return Ok(0); clamp to 64.
                self.load_into(Reg::Rax, me_loc);
                self.enc.emit_test_rax_rax();
                let jle_zero = emit_jcc32(self.enc, 0x8E); // jle .ret_zero
                self.enc.emit_cmp_reg_imm32(Reg::Rax, 64);
                let jle_cap = emit_jcc32(self.enc, 0x8E); // jle .cap_ok
                self.enc.emit_mov_eax_imm32(64);
                let cap_ok = self.enc.len();
                patch32(self.enc, jle_cap, cap_ok);
                store_rsp_rax(self.enc, save_base + 16); // temp store clamped max_events

                // Save vec_ptr into [rsp + save_base + 0]
                self.load_into(Reg::Rax, vp_loc);
                store_rsp_rax(self.enc, save_base);

                // Invoke OS wait syscall

                let j_err: usize = if is_macos {
                    self.load_into(Reg::Rax, t_loc);
                    self.enc.emit_mov_r_imm64(Reg::Rcx, 1000);
                    self.enc.emit_cqo();
                    self.enc.emit_idiv_rcx(); // rax = tv_sec, rdx = rem_ms
                    store_rsp_rax(self.enc, buf_bytes); // tv_sec
                    self.enc.emit_mov_r_imm64(Reg::Rcx, 1_000_000);
                    self.enc.emit_mov_rr(Reg::Rax, Reg::Rdx);
                    self.enc.emit_imul_rax_rcx();
                    store_rsp_rax(self.enc, buf_bytes + 8); // tv_nsec
                    self.load_into(Reg::Rdi, ep_loc);
                    load_rsp_rax(self.enc, save_base + 16); // max_events
                    self.enc.emit(&[0x49, 0x89, 0xC0]); // mov r8, rax (nevents)
                    self.enc.emit_xor_esi_esi(); // changelist = NULL
                    self.enc.emit_xor_edx_edx(); // nchanges = 0
                    self.enc.emit(&[0x49, 0x89, 0xE2]); // mov r10, rsp (eventlist)
                    self.enc.emit(&[0x4C, 0x8D, 0x8C, 0x24]); // lea r9, [rsp + buf_bytes]
                    self.enc.emit_i32(buf_bytes);
                    self.enc.emit_mov_eax_imm32(0x200_016B); // SYS_kevent (363)
                    self.enc.emit_syscall();
                    emit_jcc32(self.enc, 0x82) // jc .err_macos
                } else {
                    self.load_into(Reg::Rax, t_loc);
                    self.enc.emit(&[0x49, 0x89, 0xC2]); // mov r10, rax (timeout_ms)
                    self.load_into(Reg::Rdi, ep_loc);
                    load_rsp_rax(self.enc, save_base + 16); // max_events
                    self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // maxevents
                    self.enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp (&events)
                    self.enc.emit_mov_eax_imm32(232); // SYS_epoll_wait
                    self.enc.emit_syscall();
                    self.enc.emit_test_rax_rax();
                    emit_jcc32(self.enc, 0x88) // js .err_linux
                };

                // If rax == 0 -> Ok(0)
                self.enc.emit_test_rax_rax();
                let je_zero = emit_jcc32(self.enc, 0x84); // je .ret_zero

                // Save count = rax, idx = 0
                store_rsp_rax(self.enc, save_base + 8); // count
                self.enc.emit_xor_edx_edx();
                self.enc.emit(&[0x48, 0x89, 0x94, 0x24]); // mov [rsp + save_base + 16], rdx (idx = 0)
                self.enc.emit_i32(save_base + 16);

                // Loop: for i in 0..count
                let loop_hdr = self.enc.len();
                load_rsp_rax(self.enc, save_base + 16); // idx
                load_rsp_rcx(self.enc, save_base + 8); // count
                self.enc.emit_cmp_rr(Reg::Rax, Reg::Rcx);
                let jge_loop_done = emit_jcc32(self.enc, 0x8D); // jge .loop_done

                // Ensure out.len < out.cap, else call __zev_vec_grow(vec_ptr)
                load_rsp_rax(self.enc, save_base); // vec_ptr
                self.enc.emit_load_rax_mem_to(Reg::Rcx, 8); // len
                self.enc.emit_load_rax_mem_to(Reg::Rdx, 16); // cap
                self.enc.emit_cmp_rr(Reg::Rcx, Reg::Rdx);
                let jb_fast = emit_jcc32(self.enc, 0x82); // jb .fast_push
                self.enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
                self.enc
                    .emit_call_fixup(FixupTarget::Func("__zev_vec_grow".to_string()));
                let fast_push = self.enc.len();
                patch32(self.enc, jb_fast, fast_push);

                // Load fd from events[idx]
                load_rsp_rax(self.enc, save_base + 16); // idx
                self.enc.emit_mov_r_imm64(Reg::Rcx, ev_size as i64);
                self.enc.emit_imul_rax_rcx(); // rax = idx * ev_size
                if ev_data_off == 0 {
                    self.enc.emit(&[0x48, 0x8B, 0x34, 0x04]); // mov rsi, [rsp + rax]
                } else {
                    self.enc.emit(&[0x48, 0x8B, 0x74, 0x04, ev_data_off as u8]); // mov rsi, [rsp + rax + 4]
                }

                // Append rsi to vec_ptr
                load_rsp_rax(self.enc, save_base); // vec_ptr
                self.enc.emit_load_rax_mem_to(Reg::Rcx, 8); // len
                self.enc.emit_load_rax_mem_to(Reg::Rdx, 0); // data_ptr
                self.enc.emit(&[0x48, 0x89, 0x34, 0xCA]); // mov [rdx + rcx*8], rsi
                self.enc.emit_add_reg_imm32(Reg::Rcx, 1);
                self.enc.emit(&[0x48, 0x89, 0x48, 8]); // vec_ptr.len = len + 1

                // idx++
                load_rsp_rcx(self.enc, save_base + 16);
                self.enc.emit_add_reg_imm32(Reg::Rcx, 1);
                store_rsp_rcx(self.enc, save_base + 16);
                let jmp_loop = emit_jmp32(self.enc);
                patch32(self.enc, jmp_loop, loop_hdr);

                // .loop_done -> Ok(count)
                let loop_done = self.enc.len();
                patch32(self.enc, jge_loop_done, loop_done);
                load_rsp_rcx(self.enc, save_base + 8);
                self.enc.emit_mov_rr(Reg::Rdx, Reg::Rcx); // val = count
                self.enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
                let jmp_done1 = emit_jmp32(self.enc);

                // .ret_zero -> Ok(0)
                let ret_zero = self.enc.len();
                patch32(self.enc, jle_zero, ret_zero);
                patch32(self.enc, je_zero, ret_zero);
                self.enc.emit_xor_edx_edx();
                self.enc.emit_mov_eax_imm32(1);
                let jmp_done2 = emit_jmp32(self.enc);

                // .err -> Err(errno)
                let err_lbl = self.enc.len();
                patch32(self.enc, j_err, err_lbl);
                if !is_macos {
                    self.enc.emit_neg_rax();
                }
                self.enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
                self.enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)

                let done_lbl = self.enc.len();
                patch32(self.enc, jmp_done1, done_lbl);
                patch32(self.enc, jmp_done2, done_lbl);
                self.enc.emit_add_reg_imm32(Reg::Rsp, frame_bytes);
                self.emit_store_pair(*dst_tag, *dst_val, false);
            }
            _ => return false,
        }
        true
    }
}
