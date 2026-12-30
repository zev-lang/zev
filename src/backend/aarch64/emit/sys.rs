use crate::ir::*;

use super::super::*;
use super::EmitCtx;

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_sys(&mut self, inst: &Inst) -> bool {
        match inst {
                Inst::WriteStr { dst, fd, ptr, len } => {
                    self.enc.emit_mov_imm64(X0, *fd as i64);
                    self.load_vreg( X1, *ptr);
                    self.load_vreg( X2, *len);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_write as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    self.store_vreg( X0, *dst);
                }
                Inst::PrintI64 { dst, val, fd } => {
                    self.load_vreg( X0, *val);
                    self.enc.emit_mov_imm64(X1, *fd as i64);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_print_i64".to_string()));
                    self.store_vreg( X0, *dst);
                }
                Inst::Exit { code } => {
                    self.load_vreg( X0, *code);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_exit as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    self.enc.emit_brk0();
                }
                Inst::SysClose { dst, fd } => {
                    self.load_vreg( X0, *fd);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_close as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    self.store_vreg( X0, *dst);
                }
                Inst::SysWriteFd {
                    dst_tag,
                    dst_val,
                    fd,
                    ptr,
                    len,
                } => {
                    self.load_vreg( X0, *fd);
                    self.load_vreg( X1, *ptr);
                    self.load_vreg( X2, *len);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_write as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    self.enc.emit_cmp_reg_imm0(X0);
                    self.enc.emit_bcond_imm(COND_GE, 4); // skip err block (3 insns)
                    self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
                    self.enc.emit_mov_imm64(X0, 0);
                    self.enc.emit_b_imm(3); // skip ok block (2 insns)
                    self.enc.emit_mov_rr(X1, X0);
                    self.enc.emit_mov_imm64(X0, 1);
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysOpenRead {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                } => {
                    self.load_vreg( X0, *path_ptr);
                    self.load_vreg( X1, *path_len);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_open_read".to_string()));
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysOpenWrite {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                } => {
                    self.load_vreg( X0, *path_ptr);
                    self.load_vreg( X1, *path_len);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_open_write".to_string()));
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysReadEcho {
                    dst_tag,
                    dst_val,
                    fd,
                } => {
                    self.load_vreg( X0, *fd);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_read_echo".to_string()));
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysTcpListen {
                    dst_tag,
                    dst_val,
                    port,
                } => {
                    self.load_vreg( X0, *port);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_tcp_listen".to_string()));
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysTcpConnect {
                    dst_tag,
                    dst_val,
                    port,
                } => {
                    self.load_vreg( X0, *port);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_tcp_connect".to_string()));
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysTcpConnectIp {
                    dst_tag,
                    dst_val,
                    ..
                } => {
                    // Fallback ENOSYS on AArch64 for now.
                    self.enc.emit_mov_imm64(X0, 0);
                    self.enc.emit_mov_imm64(X1, 38);
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysTcpAccept {
                    dst_tag,
                    dst_val,
                    listen_fd,
                } => {
                    self.load_vreg( X0, *listen_fd);
                    self.enc.emit_mov_imm64(X1, 0);
                    self.enc.emit_mov_imm64(X2, 0);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_accept as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    if self.abi.is_macos {
                        self.enc.emit_bcond_imm(COND_CS, 4); // carry set => errno in x0
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 1);
                        self.enc.emit_b_imm(3);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 0);
                    } else {
                        self.enc.emit_cmp_reg_imm0(X0);
                        self.enc.emit_bcond_imm(COND_GE, 4);
                        self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
                        self.enc.emit_mov_imm64(X0, 0);
                        self.enc.emit_b_imm(3);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 1);
                    }
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysSetNonblock {
                    dst_tag,
                    dst_val,
                    fd,
                } => {
                    // fcntl(fd, F_GETFL=3, 0) -> flags; fcntl(fd, F_SETFL=4, flags | o_nonblock)
                    self.load_vreg( X0, *fd);
                    self.enc.emit_sub_sp(16);
                    self.enc.emit_str_uimm(X0, SP, 0); // save fd
                    self.enc.emit_mov_imm64(X1, 3); // F_GETFL
                    self.enc.emit_mov_imm64(X2, 0);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_fcntl as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    if self.abi.is_macos {
                        self.enc.emit_bcond_imm(COND_CS, 0);
                    } else {
                        self.enc.emit_cmp_reg_imm0(X0);
                        self.enc.emit_bcond_imm(COND_LT, 0);
                    }
                    let err1_pos = self.enc.word_len() - 1;
                    self.enc.emit_mov_imm64(X9, self.abi.o_nonblock as i64);
                    self.enc.emit_orr(X2, X0, X9); // flags | O_NONBLOCK
                    self.enc.emit_ldr_uimm(X0, SP, 0); // restore fd
                    self.enc.emit_mov_imm64(X1, 4); // F_SETFL
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_fcntl as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    if self.abi.is_macos {
                        self.enc.emit_bcond_imm(COND_CS, 0);
                    } else {
                        self.enc.emit_cmp_reg_imm0(X0);
                        self.enc.emit_bcond_imm(COND_LT, 0);
                    }
                    let err2_pos = self.enc.word_len() - 1;
                    // Ok(0)
                    self.enc.emit_mov_imm64(X0, 1);
                    self.enc.emit_mov_imm64(X1, 0);
                    let ok_done = self.enc.word_len();
                    self.enc.emit_b_imm(0);
                    // Err(errno)
                    let err_lbl = self.enc.word_len();
                    if self.abi.is_macos {
                        self.enc.emit_mov_rr(X1, X0);
                    } else {
                        self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
                    }
                    self.enc.emit_mov_imm64(X0, 0);
                    let done_lbl = self.enc.word_len();
                    self.enc.emit_add_sp(16);
                    let err_cond = if self.abi.is_macos { COND_CS } else { COND_LT };
                    let patch_cond = |enc: &mut Encoder, pos: usize, target: usize| {
                        let rel = (target as i32) - (pos as i32);
                        let insn = 0x5400_0000u32 | (((rel as u32) & 0x7FFFF) << 5) | err_cond;
                        enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                    };
                    patch_cond(self.enc, err1_pos, err_lbl);
                    patch_cond(self.enc, err2_pos, err_lbl);
                    let rel_ok = (done_lbl as i32) - (ok_done as i32);
                    let ok_insn = 0x1400_0000u32 | ((rel_ok as u32) & 0x03FF_FFFF);
                    self.enc.code[ok_done * 4..ok_done * 4 + 4].copy_from_slice(&ok_insn.to_le_bytes());
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysPollRead {
                    dst_tag,
                    dst_val,
                    fd,
                    timeout_ms,
                } => {
                    self.load_vreg( X9, *fd);
                    self.load_vreg( X10, *timeout_ms);
                    // [sp+0]: struct pollfd { i32 fd; i16 events=1; i16 revents=0; }
                    // [sp+16]: struct timespec { i64 tv_sec; i64 tv_nsec; } (Linux ppoll)
                    self.enc.emit_sub_sp(32);
                    self.enc.emit_u32(0xB900_03E0 | X9); // str w9, [sp, #0]
                    self.enc.emit_mov_imm64(X11, 1); // POLLIN = 1, revents = 0
                    self.enc.emit_u32(0xB900_07E0 | X11); // str w11, [sp, #4]
                    if self.abi.is_macos {
                        self.enc.emit_add_imm12(X0, SP, 0);
                        self.enc.emit_mov_imm64(X1, 1); // nfds = 1
                        self.enc.emit_mov_rr(X2, X10); // timeout_ms
                    } else {
                        // tv_sec = timeout_ms / 1000, tv_nsec = (timeout_ms % 1000) * 1_000_000
                        self.enc.emit_mov_imm64(X11, 1000);
                        self.enc.emit_sdiv(X12, X10, X11); // tv_sec
                        self.enc.emit_msub(X13, X12, X11, X10); // rem ms
                        self.enc.emit_mov_imm64(X11, 1_000_000);
                        self.enc.emit_mul(X13, X13, X11); // tv_nsec
                        self.enc.emit_str_uimm(X12, SP, 2); // [sp+16] = tv_sec
                        self.enc.emit_str_uimm(X13, SP, 3); // [sp+24] = tv_nsec
                        self.enc.emit_add_imm12(X0, SP, 0); // fds
                        self.enc.emit_mov_imm64(X1, 1); // nfds = 1
                        self.enc.emit_add_imm12(X2, SP, 16); // tmo_p
                        self.enc.emit_mov_imm64(X3, 0); // sigmask = NULL
                        self.enc.emit_mov_imm64(X4, 8); // sigsetsize = 8
                    }
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_poll as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    self.enc.emit_add_sp(32);
                    if self.abi.is_macos {
                        self.enc.emit_bcond_imm(COND_CS, 4);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 1);
                        self.enc.emit_b_imm(3);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 0);
                    } else {
                        self.enc.emit_cmp_reg_imm0(X0);
                        self.enc.emit_bcond_imm(COND_GE, 4);
                        self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
                        self.enc.emit_mov_imm64(X0, 0);
                        self.enc.emit_b_imm(3);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 1);
                    }
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysEpollCreate { dst_tag, dst_val } => {
                    if self.abi.is_macos {
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 362); // SYS_kqueue
                    } else {
                        self.enc.emit_mov_imm64(X0, 0); // flags = 0
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 20); // SYS_epoll_create1
                    }
                    self.enc.emit_svc(self.abi.svc_imm);
                    if self.abi.is_macos {
                        self.enc.emit_bcond_imm(COND_CS, 4);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 1);
                        self.enc.emit_b_imm(3);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 0);
                    } else {
                        self.enc.emit_cmp_reg_imm0(X0);
                        self.enc.emit_bcond_imm(COND_GE, 4);
                        self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
                        self.enc.emit_mov_imm64(X0, 0);
                        self.enc.emit_b_imm(3);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 1);
                    }
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysEpollCtl {
                    dst_tag,
                    dst_val,
                    epfd,
                    op,
                    fd,
                } => {
                    self.load_vreg( X9, *epfd);
                    self.load_vreg( X10, *op);
                    self.load_vreg( X11, *fd);
                    if self.abi.is_macos {
                        // 32-byte macOS struct kevent at [sp+0]
                        self.enc.emit_sub_sp(32);
                        self.enc.emit_str_uimm(X11, SP, 0); // ident = fd
                        self.enc.emit_str_uimm(XZR, SP, 1);
                        self.enc.emit_str_uimm(XZR, SP, 2);
                        self.enc.emit_str_uimm(XZR, SP, 3);
                        // filter = EVFILT_READ (-1 = 0xFFFF), flags = (op==2 ? 2 : 5)
                        self.enc.emit_mov_imm64(X12, 0xFFFF);
                        self.enc.emit_mov_imm64(X13, 5); // EV_ADD | EV_ENABLE
                        self.enc.emit_mov_imm64(X0, 2);
                        self.enc.emit_cmp_rr(X10, X0);
                        self.enc.emit_bcond_imm(COND_NE, 2);
                        self.enc.emit_mov_imm64(X13, 2); // EV_DELETE
                        self.enc.emit_u32(0xD370_BC00 | (X13 << 5) | X0); // lsl x0, x13, #16 (UBFM X0, X13, #48, #47)
                        self.enc.emit_orr(X12, X12, X0);
                        self.enc.emit_u32(0xB900_0BE0 | X12); // str w12, [sp, #8]
                        // kevent(kq=x9, changelist=sp, nchanges=1, eventlist=0, nevents=0, timeout=0)
                        self.enc.emit_mov_rr(X0, X9);
                        self.enc.emit_add_imm12(X1, SP, 0);
                        self.enc.emit_mov_imm64(X2, 1);
                        self.enc.emit_mov_imm64(X3, 0);
                        self.enc.emit_mov_imm64(X4, 0);
                        self.enc.emit_mov_imm64(X5, 0);
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 363); // SYS_kevent
                        self.enc.emit_svc(self.abi.svc_imm);
                        self.enc.emit_add_sp(32);
                        self.enc.emit_bcond_imm(COND_CS, 4);
                        self.enc.emit_mov_imm64(X1, 0);
                        self.enc.emit_mov_imm64(X0, 1);
                        self.enc.emit_b_imm(3);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 0);
                    } else {
                        // Linux ARM64 struct epoll_event is 16-byte aligned: events@0, data@8
                        self.enc.emit_sub_sp(16);
                        self.enc.emit_mov_imm64(X12, 1); // EPOLLIN = 1
                        self.enc.emit_u32(0xB900_03E0 | X12); // str w12, [sp, #0]
                        self.enc.emit_str_uimm(X11, SP, 1); // str x11, [sp, #8] (data.u64 = fd)
                        self.enc.emit_mov_rr(X0, X9); // epfd
                        self.enc.emit_mov_rr(X1, X10); // op
                        self.enc.emit_mov_rr(X2, X11); // fd
                        self.enc.emit_add_imm12(X3, SP, 0); // &event
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 21); // SYS_epoll_ctl
                        self.enc.emit_svc(self.abi.svc_imm);
                        self.enc.emit_add_sp(16);
                        self.enc.emit_cmp_reg_imm0(X0);
                        self.enc.emit_bcond_imm(COND_GE, 4);
                        self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
                        self.enc.emit_mov_imm64(X0, 0);
                        self.enc.emit_b_imm(3);
                        self.enc.emit_mov_imm64(X1, 0);
                        self.enc.emit_mov_imm64(X0, 1);
                    }
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysEpollWaitOne {
                    dst_tag,
                    dst_val,
                    epfd,
                    timeout_ms,
                } => {
                    self.load_vreg( X9, *epfd);
                    self.load_vreg( X10, *timeout_ms);
                    if self.abi.is_macos {
                        // [sp+0..32]=kevent, [sp+32..48]=timespec
                        self.enc.emit_sub_sp(48);
                        self.enc.emit_mov_imm64(X11, 1000);
                        self.enc.emit_sdiv(X12, X10, X11); // tv_sec
                        self.enc.emit_msub(X13, X12, X11, X10); // rem ms
                        self.enc.emit_mov_imm64(X11, 1_000_000);
                        self.enc.emit_mul(X13, X13, X11); // tv_nsec
                        self.enc.emit_str_uimm(X12, SP, 4); // [sp+32] = tv_sec
                        self.enc.emit_str_uimm(X13, SP, 5); // [sp+40] = tv_nsec
                        self.enc.emit_mov_rr(X0, X9);
                        self.enc.emit_mov_imm64(X1, 0);
                        self.enc.emit_mov_imm64(X2, 0);
                        self.enc.emit_add_imm12(X3, SP, 0); // eventlist
                        self.enc.emit_mov_imm64(X4, 1); // nevents = 1
                        self.enc.emit_add_imm12(X5, SP, 32); // timeout
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 363); // SYS_kevent
                        self.enc.emit_svc(self.abi.svc_imm);
                        let b_err = self.enc.word_len();
                        self.enc.emit_bcond_imm(COND_CS, 0);
                        self.enc.emit_cmp_reg_imm0(X0);
                        let b_ready = self.enc.word_len();
                        self.enc.emit_bcond_imm(COND_NE, 0);
                        // timeout -> Ok(-1)
                        self.enc.emit_mov_imm64(X1, -1);
                        self.enc.emit_mov_imm64(X0, 1);
                        let b_done1 = self.enc.word_len();
                        self.enc.emit_b_imm(0);
                        // ready -> Ok(kevent.ident)
                        let ready_lbl = self.enc.word_len();
                        self.enc.emit_ldr_uimm(X1, SP, 0);
                        self.enc.emit_mov_imm64(X0, 1);
                        let b_done2 = self.enc.word_len();
                        self.enc.emit_b_imm(0);
                        let err_lbl = self.enc.word_len();
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 0);
                        let done_lbl = self.enc.word_len();
                        self.enc.emit_add_sp(48);
                        let pc = |enc: &mut Encoder, pos: usize, cond: u32, tgt: usize| {
                            let rel = (tgt as i32) - (pos as i32);
                            let insn = 0x5400_0000u32 | (((rel as u32) & 0x7FFFF) << 5) | cond;
                            enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                        };
                        let pb = |enc: &mut Encoder, pos: usize, tgt: usize| {
                            let rel = (tgt as i32) - (pos as i32);
                            let insn = 0x1400_0000u32 | ((rel as u32) & 0x03FF_FFFF);
                            enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                        };
                        pc(self.enc, b_err, COND_CS, err_lbl);
                        pc(self.enc, b_ready, COND_NE, ready_lbl);
                        pb(self.enc, b_done1, done_lbl);
                        pb(self.enc, b_done2, done_lbl);
                    } else {
                        // Linux ARM64 epoll_pwait(epfd, &ev, 1, timeout_ms, NULL, 8)
                        self.enc.emit_sub_sp(16);
                        self.enc.emit_mov_rr(X0, X9);
                        self.enc.emit_add_imm12(X1, SP, 0);
                        self.enc.emit_mov_imm64(X2, 1);
                        self.enc.emit_mov_rr(X3, X10);
                        self.enc.emit_mov_imm64(X4, 0);
                        self.enc.emit_mov_imm64(X5, 8);
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 22); // SYS_epoll_pwait
                        self.enc.emit_svc(self.abi.svc_imm);
                        self.enc.emit_cmp_reg_imm0(X0);
                        let b_err = self.enc.word_len();
                        self.enc.emit_bcond_imm(COND_LT, 0);
                        let b_ready = self.enc.word_len();
                        self.enc.emit_bcond_imm(COND_NE, 0);
                        // timeout -> Ok(-1)
                        self.enc.emit_mov_imm64(X1, -1);
                        self.enc.emit_mov_imm64(X0, 1);
                        let b_done1 = self.enc.word_len();
                        self.enc.emit_b_imm(0);
                        // ready -> Ok(ev.data at [sp+8])
                        let ready_lbl = self.enc.word_len();
                        self.enc.emit_ldr_uimm(X1, SP, 1);
                        self.enc.emit_mov_imm64(X0, 1);
                        let b_done2 = self.enc.word_len();
                        self.enc.emit_b_imm(0);
                        let err_lbl = self.enc.word_len();
                        self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
                        self.enc.emit_mov_imm64(X0, 0);
                        let done_lbl = self.enc.word_len();
                        self.enc.emit_add_sp(16);
                        let pc = |enc: &mut Encoder, pos: usize, cond: u32, tgt: usize| {
                            let rel = (tgt as i32) - (pos as i32);
                            let insn = 0x5400_0000u32 | (((rel as u32) & 0x7FFFF) << 5) | cond;
                            enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                        };
                        let pb = |enc: &mut Encoder, pos: usize, tgt: usize| {
                            let rel = (tgt as i32) - (pos as i32);
                            let insn = 0x1400_0000u32 | ((rel as u32) & 0x03FF_FFFF);
                            enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                        };
                        pc(self.enc, b_err, COND_LT, err_lbl);
                        pc(self.enc, b_ready, COND_NE, ready_lbl);
                        pb(self.enc, b_done1, done_lbl);
                        pb(self.enc, b_done2, done_lbl);
                    }
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysEpollWait {
                    dst_tag,
                    dst_val,
                    epfd,
                    vec_ptr,
                    max_events,
                    timeout_ms,
                } => {
                    // Stack layout (16-byte aligned):
                    //   Linux ARM64:  [sp+0..1024]     = 64 * epoll_event (16 bytes each: u32 events, u64 data at +8)
                    //                 [sp+1024..1056]  = saved { vec_ptr, count, idx, pad }
                    //   macOS ARM64:  [sp+0..2048]     = 64 * kevent (32 bytes each: u64 ident at +0)
                    //                 [sp+2048..2064]  = timespec { tv_sec, tv_nsec }
                    //                 [sp+2064..2096]  = saved { vec_ptr, count, idx, pad }
                    let is_macos = self.abi.is_macos;
                    const X14: u32 = 14;
                    const X15: u32 = 15;
                    const COND_CC: u32 = 3; // ARM64 unsigned lower / carry clear
                    let ev_size_words: u32 = if is_macos { 4 } else { 2 };
                    let ev_data_word_off: u32 = if is_macos { 0 } else { 1 };
                    let buf_bytes: i64 = if is_macos { 2048 } else { 1024 };
                    let save_bytes: i64 = if is_macos { 2064 } else { 1024 };
                    let save_w: u32 = (save_bytes / 8) as u32;
                    let ts_w: u32 = (buf_bytes / 8) as u32;
                    let frame_bytes: i64 = save_bytes + 32;

                    let pc = |enc: &mut Encoder, pos: usize, cond: u32, tgt: usize| {
                        let rel = (tgt as i32) - (pos as i32);
                        let insn = 0x5400_0000u32 | (((rel as u32) & 0x7FFFF) << 5) | cond;
                        enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                    };
                    let pb = |enc: &mut Encoder, pos: usize, tgt: usize| {
                        let rel = (tgt as i32) - (pos as i32);
                        let insn = 0x1400_0000u32 | ((rel as u32) & 0x03FF_FFFF);
                        enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&insn.to_le_bytes());
                    };

                    self.load_vreg(X9, *epfd);
                    self.load_vreg(X10, *vec_ptr);
                    self.load_vreg(X11, *max_events);
                    self.load_vreg(X12, *timeout_ms);

                    self.enc.emit_sub_sp(frame_bytes);
                    self.enc.emit_str_uimm(X10, SP, save_w); // save vec_ptr

                    // If max_events <= 0 -> Ok(0); clamp to 64.
                    self.enc.emit_cmp_reg_imm0(X11);
                    let b_le_zero = self.enc.word_len();
                    self.enc.emit_bcond_imm(COND_LE, 0);
                    self.enc.emit_mov_imm64(X13, 64);
                    self.enc.emit_cmp_rr(X11, X13);
                    let b_cap_ok = self.enc.word_len();
                    self.enc.emit_bcond_imm(COND_LE, 0);
                    self.enc.emit_mov_imm64(X11, 64);
                    let cap_ok_lbl = self.enc.word_len();
                    pc(self.enc, b_cap_ok, COND_LE, cap_ok_lbl);

                    let b_err: usize;
                    if is_macos {
                        self.enc.emit_mov_imm64(X13, 1000);
                        self.enc.emit_sdiv(X14, X12, X13); // tv_sec
                        self.enc.emit_msub(X15, X14, X13, X12); // rem ms
                        self.enc.emit_mov_imm64(X13, 1_000_000);
                        self.enc.emit_mul(X15, X15, X13); // tv_nsec
                        self.enc.emit_str_uimm(X14, SP, ts_w);
                        self.enc.emit_str_uimm(X15, SP, ts_w + 1);
                        self.enc.emit_mov_rr(X0, X9);
                        self.enc.emit_mov_imm64(X1, 0);
                        self.enc.emit_mov_imm64(X2, 0);
                        self.enc.emit_add_imm12(X3, SP, 0); // eventlist
                        self.enc.emit_mov_rr(X4, X11); // nevents
                        self.enc.emit_add_imm12(X5, SP, buf_bytes as u32); // timeout
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 363); // SYS_kevent
                        self.enc.emit_svc(self.abi.svc_imm);
                        b_err = self.enc.word_len();
                        self.enc.emit_bcond_imm(COND_CS, 0);
                    } else {
                        self.enc.emit_mov_rr(X0, X9);
                        self.enc.emit_add_imm12(X1, SP, 0);
                        self.enc.emit_mov_rr(X2, X11);
                        self.enc.emit_mov_rr(X3, X12);
                        self.enc.emit_mov_imm64(X4, 0);
                        self.enc.emit_mov_imm64(X5, 8);
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 22); // SYS_epoll_pwait
                        self.enc.emit_svc(self.abi.svc_imm);
                        self.enc.emit_cmp_reg_imm0(X0);
                        b_err = self.enc.word_len();
                        self.enc.emit_bcond_imm(COND_LT, 0);
                    }

                    // If x0 == 0 -> Ok(0)
                    self.enc.emit_cmp_reg_imm0(X0);
                    let b_eq_zero = self.enc.word_len();
                    self.enc.emit_bcond_imm(COND_EQ, 0);

                    // Save count = x0, idx = 0
                    self.enc.emit_str_uimm(X0, SP, save_w + 1);
                    self.enc.emit_mov_imm64(X11, 0);
                    self.enc.emit_str_uimm(X11, SP, save_w + 2);

                    let loop_hdr = self.enc.word_len();
                    self.enc.emit_ldr_uimm(X11, SP, save_w + 2); // idx
                    self.enc.emit_ldr_uimm(X12, SP, save_w + 1); // count
                    self.enc.emit_cmp_rr(X11, X12);
                    let b_loop_done = self.enc.word_len();
                    self.enc.emit_bcond_imm(COND_GE, 0);

                    // Grow vec if len >= cap
                    self.enc.emit_ldr_uimm(X9, SP, save_w); // vec_ptr
                    self.enc.emit_ldr_uimm(X10, X9, 1); // len
                    self.enc.emit_ldr_uimm(X13, X9, 2); // cap
                    self.enc.emit_cmp_rr(X10, X13);
                    let b_fast = self.enc.word_len();
                    self.enc.emit_bcond_imm(COND_CC, 0);
                    self.enc.emit_mov_rr(X0, X9);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_vec_grow".to_string()));
                    let fast_lbl = self.enc.word_len();
                    pc(self.enc, b_fast, COND_CC, fast_lbl);

                    // Load fd from events[idx]
                    self.enc.emit_ldr_uimm(X11, SP, save_w + 2); // idx
                    self.enc.emit_mov_imm64(X13, (ev_size_words * 8) as i64);
                    self.enc.emit_mul(X14, X11, X13); // byte offset
                    self.enc.emit_add_imm12(X15, SP, 0);
                    self.enc.emit_add_rr(X15, X15, X14);
                    self.enc.emit_ldr_uimm(X12, X15, ev_data_word_off); // fd

                    // Push fd to vec_ptr
                    self.enc.emit_ldr_uimm(X9, SP, save_w); // vec_ptr
                    self.enc.emit_ldr_uimm(X10, X9, 1); // len
                    self.enc.emit_ldr_uimm(X13, X9, 0); // data_ptr
                    self.enc.emit_u32(0xF820_7800 | (X10 << 16) | (X13 << 5) | X12); // str x12, [x13, x10, lsl #3]
                    self.enc.emit_add_imm12(X10, X10, 1);
                    self.enc.emit_str_uimm(X10, X9, 1);

                    // idx++
                    self.enc.emit_add_imm12(X11, X11, 1);
                    self.enc.emit_str_uimm(X11, SP, save_w + 2);
                    let b_back = self.enc.word_len();
                    self.enc.emit_b_imm(0);
                    pb(self.enc, b_back, loop_hdr);

                    // .loop_done -> Ok(count)
                    let loop_done = self.enc.word_len();
                    pc(self.enc, b_loop_done, COND_GE, loop_done);
                    self.enc.emit_ldr_uimm(X1, SP, save_w + 1);
                    self.enc.emit_mov_imm64(X0, 1);
                    let b_done1 = self.enc.word_len();
                    self.enc.emit_b_imm(0);

                    // .ret_zero -> Ok(0)
                    let ret_zero = self.enc.word_len();
                    pc(self.enc, b_le_zero, COND_LE, ret_zero);
                    pc(self.enc, b_eq_zero, COND_EQ, ret_zero);
                    self.enc.emit_mov_imm64(X1, 0);
                    self.enc.emit_mov_imm64(X0, 1);
                    let b_done2 = self.enc.word_len();
                    self.enc.emit_b_imm(0);

                    // .err -> Err(errno)
                    let err_lbl = self.enc.word_len();
                    if is_macos {
                        pc(self.enc, b_err, COND_CS, err_lbl);
                        self.enc.emit_mov_rr(X1, X0);
                    } else {
                        pc(self.enc, b_err, COND_LT, err_lbl);
                        self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
                    }
                    self.enc.emit_mov_imm64(X0, 0);

                    let done_lbl = self.enc.word_len();
                    pb(self.enc, b_done1, done_lbl);
                    pb(self.enc, b_done2, done_lbl);
                    self.enc.emit_add_sp(frame_bytes);
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysUnlink {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                } => {
                    self.load_vreg(X0, *path_ptr);
                    self.load_vreg(X1, *path_len);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_unlink".to_string()));
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysLink {
                    dst_tag, dst_val, ..
                }
                | Inst::SysSymlink {
                    dst_tag, dst_val, ..
                }
                | Inst::SysRename {
                    dst_tag, dst_val, ..
                }
                | Inst::SysChmod {
                    dst_tag, dst_val, ..
                } => {
                    // Return Err(ENOSYS=38) on AArch64 until *at helpers are wired.
                    self.enc.emit_mov_imm64(X0, 0);
                    self.enc.emit_mov_imm64(X1, 38);
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysMkdir {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                } => {
                    self.load_vreg(X0, *path_ptr);
                    self.load_vreg(X1, *path_len);
                    self.enc.emit_bl_fixup(FixupTarget::Func("__zev_mkdir".to_string()));
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysStat {
                    dst_tag, dst_val, ..
                }
                | Inst::SysReaddir {
                    dst_tag, dst_val, ..
                }
                | Inst::SysSpawn {
                    dst_tag, dst_val, ..
                }
                | Inst::SysUdpExchange {
                    dst_tag, dst_val, ..
                } => {
                    // stat/readdir/spawn remain x86-64 POSIX for now.
                    self.enc.emit_mov_imm64(X0, 0);
                    self.enc.emit_mov_imm64(X1, 38);
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysThreadSpawn {
                    dst_tag,
                    dst_val,
                    entry,
                    arg,
                } => {
                    self.load_vreg(X0, *entry);
                    self.load_vreg(X1, *arg);
                    self.enc
                        .emit_bl_fixup(FixupTarget::Func("__zev_thread_spawn".to_string()));
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysThreadJoin {
                    dst_tag,
                    dst_val,
                    handle,
                } => {
                    self.load_vreg(X0, *handle);
                    self.enc
                        .emit_bl_fixup(FixupTarget::Func("__zev_thread_join".to_string()));
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysAtomicNew {
                    dst_tag,
                    dst_val,
                    init,
                } => {
                    if self.abi.is_macos {
                        self.enc.emit_mov_imm64(X0, 0);
                        self.enc.emit_mov_imm64(X1, 38);
                    } else {
                        self.load_vreg(X9, *init);
                        self.enc.emit_mov_imm64(X0, 0);
                        self.enc.emit_mov_imm64(X1, 4096);
                        self.enc.emit_mov_imm64(X2, 3); // PROT_READ | PROT_WRITE
                        self.enc.emit_mov_imm64(X3, 0x22); // MAP_PRIVATE | MAP_ANON
                        self.enc.emit_mov_imm64(X4, -1);
                        self.enc.emit_mov_imm64(X5, 0);
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 222); // SYS_mmap
                        self.enc.emit_svc(self.abi.svc_imm);
                        self.enc.emit_cmp_reg_imm0(X0);
                        self.enc.emit_bcond_imm(COND_GE, 4);
                        self.enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
                        self.enc.emit_mov_imm64(X0, 0);
                        self.enc.emit_b_imm(4);
                        self.enc.emit_str_uimm(X9, X0, 0);
                        self.enc.emit_mov_rr(X1, X0);
                        self.enc.emit_mov_imm64(X0, 1);
                    }
                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_val);
                }
                Inst::SysAtomicLoad { dst, ptr } => {
                    self.load_vreg(X9, *ptr);
                    // ldar x0, [x9]
                    self.enc.emit_u32(0xC8DF_FC00 | (X9 << 5) | X0);
                    self.store_vreg(X0, *dst);
                }
                Inst::SysAtomicAdd { dst, ptr, delta } => {
                    self.load_vreg(X9, *ptr);
                    self.load_vreg(X10, *delta);
                    // loop: ldaxr x0, [x9]; add x11, x0, x10; stlxr w12, x11, [x9]; cbnz w12, loop
                    let loop_pos = self.enc.word_len();
                    self.enc.emit_u32(0xC85F_FC00 | (X9 << 5) | X0);
                    self.enc.emit_add_rr(X11, X0, X10);
                    self.enc.emit_u32(0xC800_FC00 | (X12 << 16) | (X9 << 5) | X11);
                    let rel = (loop_pos as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_u32(0x3500_0000 | (((rel as u32) & 0x7FFFF) << 5) | X12);
                    self.store_vreg(X0, *dst);
                }
                Inst::SysAtomicCas {
                    dst,
                    ptr,
                    expected,
                    desired,
                } => {
                    self.load_vreg(X9, *ptr);
                    self.load_vreg(X10, *expected);
                    self.load_vreg(X11, *desired);
                    // loop: ldaxr x0, [x9]; cmp x0, x10; b.ne miss; stlxr w12, x11, [x9]; cbnz w12, loop; b done
                    let loop_pos = self.enc.word_len();
                    self.enc.emit_u32(0xC85F_FC00 | (X9 << 5) | X0);
                    self.enc.emit_cmp_rr(X0, X10);
                    self.enc.emit_bcond_imm(COND_NE, 4); // -> miss (skip stlxr, cbnz, b)
                    self.enc.emit_u32(0xC800_FC00 | (X12 << 16) | (X9 << 5) | X11);
                    let rel = (loop_pos as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_u32(0x3500_0000 | (((rel as u32) & 0x7FFFF) << 5) | X12);
                    self.enc.emit_b_imm(2); // -> done (skip clrex)
                    // miss: clrex
                    self.enc.emit_u32(0xD503_3F5F);
                    self.store_vreg(X0, *dst);
                }
                Inst::SysAtomicFree { dst, ptr } => {
                    if self.abi.is_macos {
                        self.enc.emit_mov_imm64(X0, -38);
                    } else {
                        self.load_vreg(X0, *ptr);
                        self.enc.emit_mov_imm64(X1, 4096);
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 215); // SYS_munmap
                        self.enc.emit_svc(self.abi.svc_imm);
                    }
                    self.store_vreg(X0, *dst);
                }
                Inst::SysEnvGet {
                    dst_tag,
                    dst_ptr,
                    dst_len,
                    key_ptr,
                    key_len,
                } => {
                    // Compute envp = argv (X28) + (argc (X27) + 1) * 8 (zero extra reserved regs).
                    self.load_vreg(X0, *key_ptr);
                    self.load_vreg(X1, *key_len);
                    self.enc.emit_add_imm12(X9, X27, 1);
                    self.enc.emit_u32(0xD340_0000 | (1 << 22) | (61 << 16) | (60 << 10) | (X9 << 5) | X9); // lsl x9, x9, #3
                    self.enc.emit_add_rr(X9, X28, X9);

                    // .env_loop:
                    let env_loop = self.enc.word_len();
                    self.enc.emit_ldr_uimm(X10, X9, 0); // entry = *envp
                    self.enc.emit_add_imm12(X9, X9, 8); // envp++
                    self.enc.emit_cmp_reg_imm0(X10);
                    let beq_not_found = self.enc.word_len();
                    self.enc.emit_u32(0); // placeholder b.eq .not_found

                    // Compare key bytes: x11 = 0..key_len
                    self.enc.emit_mov_imm64(X11, 0);
                    let cmp_loop = self.enc.word_len();
                    self.enc.emit_cmp_rr(X11, X1);
                    let beq_check_eq = self.enc.word_len();
                    self.enc.emit_u32(0); // placeholder b.eq .check_eq
                    self.enc.emit_u32(0x3860_6800 | (X11 << 16) | (X10 << 5) | X12); // ldrb w12, [x10, x11]
                    self.enc.emit_u32(0x3860_6800 | (X11 << 16) | (X0 << 5) | X13); // ldrb w13, [x0, x11]
                    self.enc.emit_cmp_rr(X12, X13);
                    let bne_next = self.enc.word_len();
                    self.enc.emit_u32(0); // placeholder b.ne .env_loop
                    self.enc.emit_add_imm12(X11, X11, 1);
                    let back_cmp = (cmp_loop as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_b_imm(back_cmp);

                    // .check_eq: ensure entry[key_len] == '=' (61)
                    let check_eq_lbl = self.enc.word_len();
                    self.enc.emit_u32(0x3860_6800 | (X1 << 16) | (X10 << 5) | X12); // ldrb w12, [x10, x1]
                    self.enc.emit_u32(0xF100_0000 | (61 << 10) | (X12 << 5) | 31); // cmp x12, #61
                    let bne_next2 = self.enc.word_len();
                    self.enc.emit_u32(0); // placeholder b.ne .env_loop

                    // Found! val_ptr = entry + key_len + 1
                    self.enc.emit_add_rr(X1, X10, X1);
                    self.enc.emit_add_imm12(X1, X1, 1);
                    // Inline strlen(val_ptr) into X2
                    self.enc.emit_mov_imm64(X2, 0);
                    let slen_loop = self.enc.word_len();
                    self.enc.emit_u32(0x3860_6800 | (X2 << 16) | (X1 << 5) | X12); // ldrb w12, [x1, x2]
                    self.enc.emit_cmp_reg_imm0(X12);
                    self.enc.emit_bcond_imm(COND_EQ, 3);
                    self.enc.emit_add_imm12(X2, X2, 1);
                    let back_slen = (slen_loop as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_b_imm(back_slen);
                    self.enc.emit_mov_imm64(X0, 1); // Some
                    let b_done = self.enc.word_len();
                    self.enc.emit_u32(0); // placeholder b .done

                    // .not_found:
                    let not_found_lbl = self.enc.word_len();
                    self.enc.emit_mov_imm64(X0, 0);
                    self.enc.emit_mov_imm64(X1, 0);
                    self.enc.emit_mov_imm64(X2, 0);

                    // .done:
                    let done_lbl = self.enc.word_len();
                    let patch_cond = |enc: &mut Encoder, pos: usize, cond: u32, target: usize| {
                        let off = ((target as isize) - (pos as isize)) as i32;
                        let word = 0x5400_0000u32 | (((off as u32) & 0x7FFFF) << 5) | cond;
                        enc.code[pos * 4..pos * 4 + 4].copy_from_slice(&word.to_le_bytes());
                    };
                    patch_cond(self.enc, beq_not_found, COND_EQ, not_found_lbl);
                    patch_cond(self.enc, beq_check_eq, COND_EQ, check_eq_lbl);
                    patch_cond(self.enc, bne_next, COND_NE, env_loop);
                    patch_cond(self.enc, bne_next2, COND_NE, env_loop);
                    let b_done_off = ((done_lbl as isize) - (b_done as isize)) as i32;
                    let b_word = 0x1400_0000u32 | ((b_done_off as u32) & 0x03FF_FFFF);
                    self.enc.code[b_done * 4..b_done * 4 + 4].copy_from_slice(&b_word.to_le_bytes());

                    self.store_vreg(X0, *dst_tag);
                    self.store_vreg(X1, *dst_ptr);
                    self.store_vreg(X2, *dst_len);
                }
                Inst::SysReadByte {
                    dst_tag,
                    dst_val,
                    fd,
                } => {
                    self.enc.emit_sub_sp(16);
                    self.load_vreg( X0, *fd);
                    self.enc.emit_add_imm12(X1, SP, 0); // mov x1, sp
                    self.enc.emit_mov_imm64(X2, 1);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_read as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    self.enc.emit_subs(XZR, X0, XZR);
                    let b_err = self.enc.code.len();
                    self.enc.emit_bcond_imm(COND_LT, 0);
                    let b_eof = self.enc.code.len();
                    self.enc.emit_bcond_imm(COND_EQ, 0);
                    // .byte: ldrb w1, [sp]; mov x0, #1
                    self.enc.emit_u32(0x3940_03E0 | X1);
                    self.enc.emit_mov_imm64(X0, 1);
                    let b_done1 = self.enc.code.len();
                    self.enc.emit_b_imm(0);
                    // .eof: Ok(-1)
                    let eof_lbl = self.enc.code.len();
                    self.enc.emit_mov_imm64(X1, -1);
                    self.enc.emit_mov_imm64(X0, 1);
                    let b_done2 = self.enc.code.len();
                    self.enc.emit_b_imm(0);
                    // .err: Err(-x0)
                    let err_lbl = self.enc.code.len();
                    self.enc.emit_sub(X1, XZR, X0);
                    self.enc.emit_mov_imm64(X0, 0);
                    let done_lbl = self.enc.code.len();
                    let pc = |enc: &mut Encoder, pos: usize, cond: u32, target: usize| {
                        let off = (((target as isize) - (pos as isize)) / 4) as i32;
                        enc.code[pos..pos + 4]
                            .copy_from_slice(&(0x5400_0000u32 | (((off & 0x7FFFF) as u32) << 5) | cond).to_le_bytes());
                    };
                    let pb = |enc: &mut Encoder, pos: usize, target: usize| {
                        let off = (((target as isize) - (pos as isize)) / 4) as i32;
                        enc.code[pos..pos + 4]
                            .copy_from_slice(&(0x1400_0000u32 | ((off & 0x03FF_FFFF) as u32)).to_le_bytes());
                    };
                    pc(self.enc, b_err, COND_LT, err_lbl);
                    pc(self.enc, b_eof, COND_EQ, eof_lbl);
                    pb(self.enc, b_done1, done_lbl);
                    pb(self.enc, b_done2, done_lbl);
                    self.enc.emit_add_sp(16);
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::SysReadFd {
                    dst_tag,
                    dst_val,
                    fd,
                    buf_ptr,
                } => {
                    // x0 = fd, x9 = buf_ptr, x1 = data_ptr + len, x2 = cap - len
                    self.load_vreg( X0, *fd);
                    self.load_vreg( X9, *buf_ptr);
                    self.enc.emit_ldr_uimm(X1, X9, 0);
                    self.enc.emit_ldr_uimm(X10, X9, 1);
                    self.enc.emit_ldr_uimm(X2, X9, 2);
                    self.enc.emit_add(X1, X1, X10);
                    self.enc.emit_sub(X2, X2, X10);
                    self.enc.emit_mov_imm64(self.abi.sys_reg, self.abi.sys_read as i64);
                    self.enc.emit_svc(self.abi.svc_imm);
                    // cmp x0, xzr
                    self.enc.emit_subs(XZR, X0, XZR);
                    // b.ge .ok (+4 words: sub, movz, b)
                    self.enc.emit_bcond_imm(COND_GE, 4);
                    self.enc.emit_sub(X1, XZR, X0); // val = -errno
                    self.enc.emit_mov_imm64(X0, 0); // tag = 0 (Err)
                    self.enc.emit_b_imm(6); // b .done (+6 words: ldr_fp, ldr, add, str, mov, movz)
                    // .ok:
                    self.load_vreg( X9, *buf_ptr);
                    self.enc.emit_ldr_uimm(X10, X9, 1);
                    self.enc.emit_add(X10, X10, X0);
                    self.enc.emit_str_uimm(X10, X9, 1);
                    self.enc.emit_mov_rr(X1, X0); // val = n
                    self.enc.emit_mov_imm64(X0, 1); // tag = 1 (Ok)
                    // .done:
                    self.store_vreg( X0, *dst_tag);
                    self.store_vreg( X1, *dst_val);
                }
                Inst::Argc { dst } => {
                    self.store_vreg( X27, *dst);
                }
                Inst::SysGetRandom { dst } => {
                    if !self.abi.is_macos {
                        self.enc.emit_sub_sp(16);
                        self.enc.emit_add_imm12(X0, SP, 0);
                        self.enc.emit_mov_imm64(X1, 8);
                        self.enc.emit_mov_imm64(X2, 0);
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 278); // SYS_getrandom (Linux ARM64)
                        self.enc.emit_svc(self.abi.svc_imm);
                        self.enc.emit_ldr_uimm(X0, SP, 0);
                        self.enc.emit_add_sp(16);
                    } else {
                        self.enc.emit_mov_imm64(X0, 0);
                    }
                    self.store_vreg(X0, *dst);
                }
                Inst::SysTimeNs { dst } => {
                    if !self.abi.is_macos {
                        // sub sp, sp, #16; clock_gettime(CLOCK_MONOTONIC=1, sp)
                        self.enc.emit_sub_sp(16);
                        self.enc.emit_mov_imm64(X0, 1);
                        self.enc.emit_add_imm12(X1, SP, 0);
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 113); // SYS_clock_gettime (Linux ARM64)
                        self.enc.emit_svc(self.abi.svc_imm);
                        self.enc.emit_ldr_uimm(X9, SP, 0); // tv_sec
                        self.enc.emit_ldr_uimm(X10, SP, 1); // tv_nsec
                        self.enc.emit_add_sp(16);
                        self.enc.emit_mov_imm64(X11, 1_000_000_000);
                        self.enc.emit_mul(X0, X9, X11);
                        self.enc.emit_add_rr(X0, X0, X10);
                    } else {
                        self.enc.emit_mov_imm64(X0, 0);
                    }
                    self.store_vreg(X0, *dst);
                }
                Inst::SysSleepMs { dst, ms } => {
                    if !self.abi.is_macos {
                        self.load_vreg(X9, *ms);
                        self.enc.emit_mov_imm64(X10, 1000);
                        self.enc.emit_sdiv(X11, X9, X10); // sec = ms / 1000
                        self.enc.emit_mul(X12, X11, X10); // sec * 1000
                        self.enc.emit_sub_rr(X13, X9, X12); // rem_ms
                        self.enc.emit_mov_imm64(X10, 1_000_000);
                        self.enc.emit_mul(X13, X13, X10); // nsec
                        self.enc.emit_sub_sp(16);
                        self.enc.emit_str_uimm(X11, SP, 0); // tv_sec
                        self.enc.emit_str_uimm(X13, SP, 1); // tv_nsec
                        self.enc.emit_add_imm12(X0, SP, 0); // req = sp
                        self.enc.emit_mov_imm64(X1, 0); // rem = NULL
                        self.enc.emit_mov_imm64(self.abi.sys_reg, 101); // SYS_nanosleep (Linux ARM64)
                        self.enc.emit_svc(self.abi.svc_imm);
                        self.enc.emit_add_sp(16);
                    } else {
                        self.enc.emit_mov_imm64(X0, 0);
                    }
                    self.store_vreg(X0, *dst);
                }
                Inst::ArgAt {
                    dst_ptr,
                    dst_len,
                    idx,
                } => {
                    self.load_vreg( X10, *idx);
                    self.enc.emit_cmp_rr(X10, X27);
                    self.enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap); // unsigned idx >= argc
                    self.enc.emit_u32(0xF860_7800 | (X10 << 16) | (X28 << 5) | X9); // ldr x9, [x28, x10, lsl #3]
                    // Inline strlen: x10 = len
                    self.enc.emit_mov_imm64(X10, 0);
                    let len_loop = self.enc.word_len();
                    self.enc.emit_u32(0x3860_6800 | (X10 << 16) | (X9 << 5) | X11); // ldrb w11, [x9, x10]
                    self.enc.emit_cmp_reg_imm0(X11);
                    self.enc.emit_bcond_imm(COND_EQ, 3); // skip add + b
                    self.enc.emit_add_imm12(X10, X10, 1);
                    let back = (len_loop as i32) - (self.enc.word_len() as i32);
                    self.enc.emit_b_imm(back);
                    self.store_vreg( X9, *dst_ptr);
                    self.store_vreg( X10, *dst_len);
                }
            _ => return false,
        }
        true
    }
}
