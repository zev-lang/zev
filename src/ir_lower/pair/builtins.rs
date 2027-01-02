use crate::ast::*;
use crate::ir::*;

use super::FuncLowerer;

impl<'a> FuncLowerer<'a> {
    pub(super) fn lower_pair_builtin(&mut self, expr: &Expr) -> Option<(VReg, VReg)> {
        let pair = match &expr.kind {
            ExprKind::Call { callee, args, .. }
                if callee == "slice"
                    && !self.func_param_tys.contains_key("slice")
                    && args.len() == 3 =>
            {
                let a0_ty = self.infer_expr_type(&args[0]);
                let base_ty = match &a0_ty {
                    Type::Ref(inner) | Type::Mut(inner) => inner.as_ref(),
                    other => other,
                };
                let (base_ptr, base_len, elem_bytes) = match base_ty {
                    Type::Vec(elem) => {
                        let is_u8 = matches!(elem.as_ref(), Type::U8);
                        let words = if is_u8 {
                            0u32
                        } else if matches!(
                            elem.as_ref(),
                            Type::Str | Type::Option(_) | Type::Result(_, _) | Type::Enum(_)
                        ) {
                            2u32
                        } else if let Type::Struct(sname) = elem.as_ref()
                            && !self.enums.contains_key(sname)
                        {
                            self.structs
                                .get(sname)
                                .map(|l| (l.size as u32).div_ceil(8).max(1))
                                .unwrap_or(1)
                        } else {
                            1u32
                        };
                        let vec_ptr = self.lower_expr(&args[0]);
                        let data_ptr = self.new_vreg();
                        self.emit(Inst::LoadMem {
                            dst: data_ptr,
                            ptr: vec_ptr,
                            offset: 0,
                        });
                        let raw_len = self.new_vreg();
                        self.emit(Inst::VecLen {
                            dst: raw_len,
                            vec_ptr,
                        });
                        let len = if words > 1 {
                            self.emit_div_words(raw_len, words)
                        } else {
                            raw_len
                        };
                        let eb = if is_u8 { 1u32 } else { words * 8 };
                        (data_ptr, len, eb)
                    }
                    Type::Slice(elem) => {
                        let is_u8 = matches!(elem.as_ref(), Type::U8);
                        let words = if is_u8 {
                            0u32
                        } else if matches!(
                            elem.as_ref(),
                            Type::Str | Type::Option(_) | Type::Result(_, _) | Type::Enum(_)
                        ) {
                            2u32
                        } else if let Type::Struct(sname) = elem.as_ref()
                            && !self.enums.contains_key(sname)
                        {
                            self.structs
                                .get(sname)
                                .map(|l| (l.size as u32).div_ceil(8).max(1))
                                .unwrap_or(1)
                        } else {
                            1u32
                        };
                        let (ptr, len) = self.lower_pair_expr(&args[0]);
                        let eb = if is_u8 { 1u32 } else { words * 8 };
                        (ptr, len, eb)
                    }
                    Type::Str => {
                        let (ptr, len) = self.lower_pair_expr(&args[0]);
                        let start = self.lower_expr(&args[1]);
                        let end = self.lower_expr(&args[2]);
                        let dst_ptr = self.new_vreg();
                        let dst_len = self.new_vreg();
                        self.emit(Inst::StrSlice {
                            dst_ptr,
                            dst_len,
                            ptr,
                            len,
                            start,
                            end,
                        });
                        return Some((dst_ptr, dst_len));
                    }
                    other => panic!("unexpected slice receiver type: {:?}", other),
                };
                let start = self.lower_expr(&args[1]);
                let end = self.lower_expr(&args[2]);
                let one = self.new_vreg();
                self.emit(Inst::ConstInt { dst: one, val: 1 });
                let len_p1 = self.new_vreg();
                self.emit(Inst::Add {
                    dst: len_p1,
                    lhs: base_len,
                    rhs: one,
                    check_overflow: false,
                });
                self.emit(Inst::BoundsCheck {
                    idx: end,
                    len: len_p1,
                });
                let end_p1 = self.new_vreg();
                self.emit(Inst::Add {
                    dst: end_p1,
                    lhs: end,
                    rhs: one,
                    check_overflow: false,
                });
                self.emit(Inst::BoundsCheck {
                    idx: start,
                    len: end_p1,
                });
                let byte_off = self.emit_mul_words(start, elem_bytes);
                let dst_ptr = self.new_vreg();
                self.emit(Inst::Add {
                    dst: dst_ptr,
                    lhs: base_ptr,
                    rhs: byte_off,
                    check_overflow: false,
                });
                let dst_len = self.new_vreg();
                self.emit(Inst::Sub {
                    dst: dst_len,
                    lhs: end,
                    rhs: start,
                    check_overflow: false,
                });
                (dst_ptr, dst_len)
            }
            ExprKind::Call { callee, args, .. } if callee == "str_slice" => {
                let (ptr, len) = self.lower_pair_expr(&args[0]);
                let start = self.lower_expr(&args[1]);
                let end = self.lower_expr(&args[2]);
                let dst_ptr = self.new_vreg();
                let dst_len = self.new_vreg();
                self.emit(Inst::StrSlice {
                    dst_ptr,
                    dst_len,
                    ptr,
                    len,
                    start,
                    end,
                });
                (dst_ptr, dst_len)
            }
            ExprKind::Call { callee, args, .. }
                if callee == "sbuf_as_str"
                    || (callee == "as_str"
                        && !self.func_param_tys.contains_key("as_str")
                        && args.len() == 1
                        && matches!(
                            self.infer_expr_type(&args[0]),
                            Type::StrBuf | Type::Ref(_) | Type::Mut(_)
                        )) =>
            {
                let buf_ptr = self.lower_expr(&args[0]);
                let dst_ptr = self.new_vreg();
                let dst_len = self.new_vreg();
                self.emit(Inst::SBufAsStr {
                    dst_ptr,
                    dst_len,
                    buf_ptr,
                });
                (dst_ptr, dst_len)
            }
            ExprKind::Call { callee, args, .. } if callee == "arg_at" => {
                let idx = self.lower_expr(&args[0]);
                let dst_ptr = self.new_vreg();
                let dst_len = self.new_vreg();
                self.emit(Inst::ArgAt {
                    dst_ptr,
                    dst_len,
                    idx,
                });
                (dst_ptr, dst_len)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_open_write" => {
                let (path_ptr, path_len) = self.lower_pair_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysOpenWrite {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_write_fd" => {
                let fd = self.lower_expr(&args[0]);
                let (ptr, len) = self.lower_pair_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysWriteFd {
                    dst_tag,
                    dst_val,
                    fd,
                    ptr,
                    len,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_open_read" => {
                let (path_ptr, path_len) = self.lower_pair_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysOpenRead {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_read_echo" => {
                let fd = self.lower_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysReadEcho {
                    dst_tag,
                    dst_val,
                    fd,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_read_fd" => {
                let fd = self.lower_expr(&args[0]);
                let buf_ptr = self.lower_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysReadFd {
                    dst_tag,
                    dst_val,
                    fd,
                    buf_ptr,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "vec_get" => {
                let a0_ty = self.infer_expr_type(&args[0]);
                let base_ty = match &a0_ty {
                    Type::Ref(inner) | Type::Mut(inner) => inner.as_ref(),
                    other => other,
                };
                if matches!(base_ty, Type::Slice(_)) {
                    let (ptr, len) = self.lower_pair_expr(&args[0]);
                    let idx = self.lower_expr(&args[1]);
                    self.emit(Inst::BoundsCheck { idx, len });
                    let four = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: four, val: 4 });
                    let byte_off = self.new_vreg();
                    self.emit(Inst::Shl {
                        dst: byte_off,
                        lhs: idx,
                        rhs: four,
                    });
                    let elem_ptr = self.new_vreg();
                    self.emit(Inst::Add {
                        dst: elem_ptr,
                        lhs: ptr,
                        rhs: byte_off,
                        check_overflow: false,
                    });
                    let a = self.new_vreg();
                    let b = self.new_vreg();
                    self.emit(Inst::LoadMem {
                        dst: a,
                        ptr: elem_ptr,
                        offset: 0,
                    });
                    self.emit(Inst::LoadMem {
                        dst: b,
                        ptr: elem_ptr,
                        offset: 8,
                    });
                    return Some((a, b));
                }
                let vec_ptr = self.lower_expr(&args[0]);
                let idx = self.lower_expr(&args[1]);
                let one = self.new_vreg();
                self.emit(Inst::ConstInt { dst: one, val: 1 });
                let idx0 = self.new_vreg();
                self.emit(Inst::Shl {
                    dst: idx0,
                    lhs: idx,
                    rhs: one,
                });
                let idx1 = self.new_vreg();
                self.emit(Inst::Add {
                    dst: idx1,
                    lhs: idx0,
                    rhs: one,
                    check_overflow: false,
                });
                let a = self.new_vreg();
                let b = self.new_vreg();
                self.emit(Inst::VecGet {
                    dst: a,
                    vec_ptr,
                    idx: idx0,
                    is_u8: false,
                    checked: true,
                });
                self.emit(Inst::VecGet {
                    dst: b,
                    vec_ptr,
                    idx: idx1,
                    is_u8: false,
                    checked: true,
                });
                (a, b)
            }
            ExprKind::Call { callee, args, .. } if callee == "vec_pop" => {
                let vec_ptr = self.lower_expr(&args[0]);
                let b = self.new_vreg();
                let a = self.new_vreg();
                self.emit(Inst::VecPop {
                    dst: b,
                    vec_ptr,
                    is_u8: false,
                });
                self.emit(Inst::VecPop {
                    dst: a,
                    vec_ptr,
                    is_u8: false,
                });
                (a, b)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_tcp_listen" => {
                let port = self.lower_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysTcpListen {
                    dst_tag,
                    dst_val,
                    port,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_tcp_accept" => {
                let listen_fd = self.lower_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysTcpAccept {
                    dst_tag,
                    dst_val,
                    listen_fd,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_set_nonblock" => {
                let fd = self.lower_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysSetNonblock {
                    dst_tag,
                    dst_val,
                    fd,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_poll_read" => {
                let fd = self.lower_expr(&args[0]);
                let timeout_ms = self.lower_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysPollRead {
                    dst_tag,
                    dst_val,
                    fd,
                    timeout_ms,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, .. }
                if callee == "sys_epoll_create" || callee == "sys_ev_create" =>
            {
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysEpollCreate { dst_tag, dst_val });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. }
                if callee == "sys_epoll_ctl" || callee == "sys_ev_ctl" =>
            {
                let epfd = self.lower_expr(&args[0]);
                let op = self.lower_expr(&args[1]);
                let fd = self.lower_expr(&args[2]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysEpollCtl {
                    dst_tag,
                    dst_val,
                    epfd,
                    op,
                    fd,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. }
                if callee == "sys_epoll_wait_one" || callee == "sys_ev_wait_one" =>
            {
                let epfd = self.lower_expr(&args[0]);
                let timeout_ms = self.lower_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysEpollWaitOne {
                    dst_tag,
                    dst_val,
                    epfd,
                    timeout_ms,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. }
                if callee == "sys_epoll_wait" || callee == "sys_ev_wait" =>
            {
                let epfd = self.lower_expr(&args[0]);
                let vec_ptr = self.lower_expr(&args[1]);
                let max_events = self.lower_expr(&args[2]);
                let timeout_ms = self.lower_expr(&args[3]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysEpollWait {
                    dst_tag,
                    dst_val,
                    epfd,
                    vec_ptr,
                    max_events,
                    timeout_ms,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_thread_spawn" => {
                let entry = self.lower_expr(&args[0]);
                let arg = self.lower_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysThreadSpawn {
                    dst_tag,
                    dst_val,
                    entry,
                    arg,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_thread_join" => {
                let handle = self.lower_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysThreadJoin {
                    dst_tag,
                    dst_val,
                    handle,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_atomic_new" => {
                let init = self.lower_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysAtomicNew {
                    dst_tag,
                    dst_val,
                    init,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_unlink" => {
                let (path_ptr, path_len) = self.lower_pair_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysUnlink {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. }
                if callee == "sys_link" || callee == "sys_symlink" || callee == "sys_rename" =>
            {
                let (old_ptr, old_len) = self.lower_pair_expr(&args[0]);
                let (new_ptr, new_len) = self.lower_pair_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                let inst = match callee.as_str() {
                    "sys_link" => Inst::SysLink {
                        dst_tag,
                        dst_val,
                        old_ptr,
                        old_len,
                        new_ptr,
                        new_len,
                    },
                    "sys_symlink" => Inst::SysSymlink {
                        dst_tag,
                        dst_val,
                        old_ptr,
                        old_len,
                        new_ptr,
                        new_len,
                    },
                    _ => Inst::SysRename {
                        dst_tag,
                        dst_val,
                        old_ptr,
                        old_len,
                        new_ptr,
                        new_len,
                    },
                };
                self.emit(inst);
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_chmod" => {
                let (path_ptr, path_len) = self.lower_pair_expr(&args[0]);
                let mode = self.lower_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysChmod {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                    mode,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. }
                if callee == "sys_mkdir" || callee == "sys_rmdir" =>
            {
                let (path_ptr, path_len) = self.lower_pair_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                if callee == "sys_mkdir" {
                    self.emit(Inst::SysMkdir {
                        dst_tag,
                        dst_val,
                        path_ptr,
                        path_len,
                    });
                } else {
                    self.emit(Inst::SysRmdir {
                        dst_tag,
                        dst_val,
                        path_ptr,
                        path_len,
                    });
                }
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. }
                if callee == "sys_stat_size" || callee == "sys_stat_is_dir" =>
            {
                let (path_ptr, path_len) = self.lower_pair_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysStat {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                    is_dir: callee == "sys_stat_is_dir",
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_readdir" => {
                let (path_ptr, path_len) = self.lower_pair_expr(&args[0]);
                let buf_ptr = self.lower_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysReaddir {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                    buf_ptr,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_read_byte" => {
                let fd = self.lower_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysReadByte {
                    dst_tag,
                    dst_val,
                    fd,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_spawn" => {
                let (cmd_ptr, cmd_len) = self.lower_pair_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysSpawn {
                    dst_tag,
                    dst_val,
                    cmd_ptr,
                    cmd_len,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_tcp_connect" => {
                let port = self.lower_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysTcpConnect {
                    dst_tag,
                    dst_val,
                    port,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_tcp_connect_ip" => {
                let ip_le = self.lower_expr(&args[0]);
                let port = self.lower_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysTcpConnectIp {
                    dst_tag,
                    dst_val,
                    ip_le,
                    port,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_tcp_connect_ip_nb" => {
                let ip_le = self.lower_expr(&args[0]);
                let port = self.lower_expr(&args[1]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysTcpConnectIpNb {
                    dst_tag,
                    dst_val,
                    ip_le,
                    port,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. }
                if !self.func_param_tys.contains_key(callee)
                    && matches!(callee.as_str(), "first" | "last" | "get")
                    && !args.is_empty()
                    && matches!(
                        match self.infer_expr_type(&args[0]) {
                            Type::Ref(inner) | Type::Mut(inner) => *inner,
                            other => other,
                        },
                        Type::Vec(_)
                    ) =>
            {
                let vec_ptr = self.lower_expr(&args[0]);
                let is_u8 = super::super::expr::is_u8_vec_ty(&self.infer_expr_type(&args[0]));
                let len = self.new_vreg();
                self.emit(Inst::VecLen { dst: len, vec_ptr });
                let zero = self.new_vreg();
                self.emit(Inst::ConstInt { dst: zero, val: 0 });
                let idx = match callee.as_str() {
                    "first" => zero,
                    "last" => {
                        let one = self.new_vreg();
                        self.emit(Inst::ConstInt { dst: one, val: 1 });
                        let d = self.new_vreg();
                        self.emit(Inst::Sub {
                            dst: d,
                            lhs: len,
                            rhs: one,
                            check_overflow: false,
                        });
                        d
                    }
                    "get" => self.lower_expr(&args[1]),
                    _ => unreachable!(),
                };
                // Bounds check: 0 <= idx && idx < len
                let ge0 = self.new_vreg();
                self.emit(Inst::Cmp {
                    dst: ge0,
                    op: CmpOp::GtEq,
                    lhs: idx,
                    rhs: zero,
                });
                let lt_len = self.new_vreg();
                self.emit(Inst::Cmp {
                    dst: lt_len,
                    op: CmpOp::Lt,
                    lhs: idx,
                    rhs: len,
                });
                let ok = self.new_vreg();
                self.emit(Inst::BitAnd {
                    dst: ok,
                    lhs: ge0,
                    rhs: lt_len,
                });
                let tag_slot = self.new_slot(1);
                let val_slot = self.new_slot(1);
                let some_bb = self.new_block();
                let none_bb = self.new_block();
                let merge_bb = self.new_block();
                self.set_term(Terminator::CondBr {
                    cond: ok,
                    then_bb: some_bb,
                    else_bb: none_bb,
                });
                self.cur_bb = some_bb;
                let one = self.new_vreg();
                self.emit(Inst::ConstInt { dst: one, val: 1 });
                self.emit(Inst::StoreSlot {
                    slot: tag_slot,
                    src: one,
                });
                let elem = self.new_vreg();
                self.emit(Inst::VecGet {
                    dst: elem,
                    vec_ptr,
                    idx,
                    is_u8,
                    checked: false,
                });
                self.emit(Inst::StoreSlot {
                    slot: val_slot,
                    src: elem,
                });
                self.set_term(Terminator::Br(merge_bb));

                self.cur_bb = none_bb;
                let z = self.new_vreg();
                self.emit(Inst::ConstInt { dst: z, val: 0 });
                self.emit(Inst::StoreSlot {
                    slot: tag_slot,
                    src: z,
                });
                self.emit(Inst::StoreSlot {
                    slot: val_slot,
                    src: z,
                });
                self.set_term(Terminator::Br(merge_bb));

                self.cur_bb = merge_bb;
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: dst_tag,
                    slot: tag_slot,
                });
                self.emit(Inst::LoadSlot {
                    dst: dst_val,
                    slot: val_slot,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_udp_exchange" => {
                let ip_le = self.lower_expr(&args[0]);
                let port = self.lower_expr(&args[1]);
                let (req_ptr, req_len) = self.lower_pair_expr(&args[2]);
                let buf_ptr = self.lower_expr(&args[3]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysUdpExchange {
                    dst_tag,
                    dst_val,
                    ip_le,
                    port,
                    req_ptr,
                    req_len,
                    buf_ptr,
                });
                (dst_tag, dst_val)
            }
            _ => return None,
        };
        Some(pair)
    }
}
