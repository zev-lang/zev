use crate::ast::*;
use crate::ir::*;

use super::FuncLowerer;

impl<'a> FuncLowerer<'a> {
    pub(super) fn infer_pair_type(&self, expr: &Expr) -> Type {
        match &expr.kind {
            ExprKind::Str(_) => Type::Str,
            ExprKind::VariantInit { enum_name, .. } => Type::Enum(enum_name.clone()),
            ExprKind::Ident(name) if name == "None" => {
                Type::Option(Box::new(Type::TypeParam("_".to_string())))
            }
            ExprKind::Ident(name) => self.lookup_var(name).1,
            ExprKind::Call { callee, .. } if callee == "arg_at" || callee == "str_slice" || callee == "sbuf_as_str" => Type::Str,
            ExprKind::Call { callee, .. } if callee == "sbuf_new" => Type::StrBuf,
            ExprKind::Call { callee, .. } if callee == "sbuf_push_str" || callee == "sbuf_push_byte" => Type::Unit,
            ExprKind::Call { callee, .. } if callee == "argc" => Type::I64,
            ExprKind::Call { callee, .. } if callee == "sys_env_get" => {
                Type::Option(Box::new(Type::Str))
            }
            ExprKind::Call { callee, .. }
                if callee == "sys_open_read"
                    || callee == "sys_open_write"
                    || callee == "sys_write_fd"
                    || callee == "sys_read_echo"
                    || callee == "sys_read_fd"
                    || callee == "sys_tcp_listen"
                    || callee == "sys_tcp_accept"
                    || callee == "sys_tcp_connect"
                    || callee == "sys_set_nonblock"
                    || callee == "sys_poll_read"
                    || callee == "sys_epoll_create"
                    || callee == "sys_epoll_ctl"
                    || callee == "sys_epoll_wait_one"
                    || callee == "sys_ev_create"
                    || callee == "sys_ev_ctl"
                    || callee == "sys_ev_wait_one"
                    || callee == "sys_unlink"
                    || callee == "sys_mkdir"
                    || callee == "sys_stat_size"
                    || callee == "sys_stat_is_dir"
                    || callee == "sys_readdir"
                    || callee == "sys_read_byte"
                    || callee == "sys_spawn" =>
            {
                Type::Result(Box::new(Type::I64), Box::new(Type::I64))
            }
            ExprKind::Call { callee, args, .. } if callee == "Some" => {
                let inner = args
                    .first()
                    .map(|a| self.infer_expr_type(a))
                    .unwrap_or(Type::I64);
                Type::Option(Box::new(inner))
            }
            ExprKind::Call { callee, args, .. } if callee == "Ok" => {
                let ok_t = args
                    .first()
                    .map(|a| self.infer_expr_type(a))
                    .unwrap_or(Type::I64);
                Type::Result(Box::new(ok_t), Box::new(Type::TypeParam("_".to_string())))
            }
            ExprKind::Call { callee, args, .. } if callee == "Err" => {
                let err_t = args
                    .first()
                    .map(|a| self.infer_expr_type(a))
                    .unwrap_or(Type::I64);
                Type::Result(Box::new(Type::TypeParam("_".to_string())), Box::new(err_t))
            }
            ExprKind::Call { callee, args, .. } if callee == "unwrap_or" => {
                self.infer_expr_type(&args[1])
            }
            ExprKind::Call { callee, args, .. } if callee == "vec_get" || callee == "vec_pop" => {
                match self.infer_expr_type(&args[0]) {
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Vec(elem) => *elem,
                        other => other,
                    },
                    other => other,
                }
            }
            ExprKind::Call { callee, .. } => {
                if let Some(rt) = self.func_ast_ret_tys.get(callee) {
                    rt.clone()
                } else {
                    Type::I64
                }
            }
            _ => Type::I64,
        }
    }

    pub(super) fn payload_words(&self, ty: &Type) -> u32 {
        match ty {
            Type::Struct(n) => self
                .structs
                .get(n)
                .map(|l| (l.size as u32).div_ceil(8).max(1))
                .unwrap_or(1),
            Type::Str => 2,
            _ => 1,
        }
    }

    pub(super) fn option_result_words(&self, ty: &Type) -> u32 {
        match ty {
            Type::Option(inner) => 1 + self.payload_words(inner),
            Type::Result(ok, err) => 1 + self.payload_words(ok).max(self.payload_words(err)),
            _ => 1,
        }
    }

    /// Lower an `Option[Struct]` / `Result[Struct, E]` / `Result[T, Struct]` expression into a
    /// caller-allocated `dst_ptr` buffer laid out as `[tag: i64, payload_words...]`.
    pub(super) fn lower_sret_into(&mut self, dst_ptr: VReg, expr: &Expr, ty: &Type) {
        match &expr.kind {
            ExprKind::Ident(name) if name == "None" => {
                let z = self.new_vreg();
                self.emit(Inst::ConstInt { dst: z, val: 0 });
                self.emit(Inst::StoreMem {
                    ptr: dst_ptr,
                    offset: 0,
                    src: z,
                });
            }
            ExprKind::Ident(name) => {
                let (slot, _) = self.lookup_var(name);
                let src_ptr = self.new_vreg();
                self.emit(Inst::AddrOfSlot { dst: src_ptr, slot });
                let words = self.option_result_words(ty);
                for w in 0..words {
                    let off = (w * 8) as i32;
                    let tmp = self.new_vreg();
                    self.emit(Inst::LoadMem {
                        dst: tmp,
                        ptr: src_ptr,
                        offset: off,
                    });
                    self.emit(Inst::StoreMem {
                        ptr: dst_ptr,
                        offset: off,
                        src: tmp,
                    });
                }
            }
            ExprKind::Call { callee, args, .. }
                if callee == "Some" || callee == "Ok" || callee == "Err" =>
            {
                let tag_val = if callee == "Err" { 0 } else { 1 };
                let tag = self.new_vreg();
                self.emit(Inst::ConstInt {
                    dst: tag,
                    val: tag_val,
                });
                self.emit(Inst::StoreMem {
                    ptr: dst_ptr,
                    offset: 0,
                    src: tag,
                });
                let payload_expr = &args[0];
                let payload_ty = match (ty, callee.as_str()) {
                    (Type::Option(inner), "Some") => inner.as_ref().clone(),
                    (Type::Result(ok, _), "Ok") => ok.as_ref().clone(),
                    (Type::Result(_, err), "Err") => err.as_ref().clone(),
                    _ => self.infer_expr_type(payload_expr),
                };
                match payload_ty {
                    Type::Struct(sname) => {
                        let words = self
                            .structs
                            .get(&sname)
                            .map(|l| (l.size as u32).div_ceil(8).max(1))
                            .unwrap_or(1);
                        let src_ptr = match &payload_expr.kind {
                            ExprKind::Ident(vname) => {
                                let (slot, _, is_indirect) = self.lookup_var_ext(vname);
                                let p = self.new_vreg();
                                if is_indirect {
                                    self.emit(Inst::LoadSlot { dst: p, slot });
                                } else {
                                    self.emit(Inst::AddrOfSlot { dst: p, slot });
                                }
                                p
                            }
                            _ => self.lower_expr(payload_expr),
                        };
                        for w in 0..words {
                            let tmp = self.new_vreg();
                            self.emit(Inst::LoadMem {
                                dst: tmp,
                                ptr: src_ptr,
                                offset: (w * 8) as i32,
                            });
                            self.emit(Inst::StoreMem {
                                ptr: dst_ptr,
                                offset: 8 + (w * 8) as i32,
                                src: tmp,
                            });
                        }
                    }
                    Type::Str => {
                        let (p, l) = self.lower_pair_expr(payload_expr);
                        self.emit(Inst::StoreMem {
                            ptr: dst_ptr,
                            offset: 8,
                            src: p,
                        });
                        self.emit(Inst::StoreMem {
                            ptr: dst_ptr,
                            offset: 16,
                            src: l,
                        });
                    }
                    _ => {
                        let v = self.lower_expr(payload_expr);
                        self.emit(Inst::StoreMem {
                            ptr: dst_ptr,
                            offset: 8,
                            src: v,
                        });
                    }
                }
            }
            ExprKind::Call { callee, args, .. } => {
                let mut arg_regs = Vec::with_capacity(args.len() + 1);
                arg_regs.push(dst_ptr); // hidden sret destination pointer
                let param_tys = self.func_param_tys.get(callee).cloned().unwrap_or_default();
                for (i, a) in args.iter().enumerate() {
                    if let Some(pt) = param_tys.get(i) {
                        if pt.is_triple_ty() {
                            let (t, w1, w2) = self.lower_triple_expr(a);
                            arg_regs.push(t);
                            arg_regs.push(w1);
                            arg_regs.push(w2);
                        } else if matches!(
                            pt,
                            Type::Enum(_) | Type::Option(_) | Type::Result(_, _) | Type::Str
                        ) {
                            let (t, v) = self.lower_pair_expr(a);
                            arg_regs.push(t);
                            arg_regs.push(v);
                        } else {
                            arg_regs.push(self.lower_expr(a));
                        }
                    } else {
                        arg_regs.push(self.lower_expr(a));
                    }
                }
                self.emit(Inst::Call {
                    dst: None,
                    callee: callee.clone(),
                    args: arg_regs,
                });
            }
            other => panic!("unexpected sret expression: {:?}", other),
        }
    }

    /// Lower a 3-word `Option[str]` / `Result[str, E]` / `Result[T, str]` / `Result[str, str]`
    /// expression to `(tag, w1, w2)`. For `str` payloads, `(w1, w2) = (ptr, len)`.
    /// For 1-word payloads, `(w1, w2) = (val, 0)`. tag = 1 for Some/Ok, 0 for None/Err.
    pub(super) fn lower_triple_expr(&mut self, expr: &Expr) -> (VReg, VReg, VReg) {
        match &expr.kind {
            ExprKind::Ident(name) if name == "None" => {
                let tag = self.new_vreg();
                let w1 = self.new_vreg();
                let w2 = self.new_vreg();
                self.emit(Inst::ConstInt { dst: tag, val: 0 });
                self.emit(Inst::ConstInt { dst: w1, val: 0 });
                self.emit(Inst::ConstInt { dst: w2, val: 0 });
                (tag, w1, w2)
            }
            ExprKind::Ident(name) => {
                let (slot, _) = self.lookup_var(name);
                let ptr = self.new_vreg();
                let tag = self.new_vreg();
                let w1 = self.new_vreg();
                let w2 = self.new_vreg();
                self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                self.emit(Inst::LoadMem {
                    dst: tag,
                    ptr,
                    offset: 0,
                });
                self.emit(Inst::LoadMem {
                    dst: w1,
                    ptr,
                    offset: 8,
                });
                self.emit(Inst::LoadMem {
                    dst: w2,
                    ptr,
                    offset: 16,
                });
                (tag, w1, w2)
            }
            ExprKind::Call { callee, args, .. } if callee == "sys_env_get" => {
                let (key_ptr, key_len) = self.lower_pair_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_ptr = self.new_vreg();
                let dst_len = self.new_vreg();
                self.emit(Inst::SysEnvGet {
                    dst_tag,
                    dst_ptr,
                    dst_len,
                    key_ptr,
                    key_len,
                });
                (dst_tag, dst_ptr, dst_len)
            }
            ExprKind::Call { callee, args, .. } if callee == "Some" || callee == "Ok" => {
                let tag = self.new_vreg();
                self.emit(Inst::ConstInt { dst: tag, val: 1 });
                let arg_ty = self.infer_pair_type(&args[0]);
                if arg_ty == Type::Str {
                    let (p, l) = self.lower_pair_expr(&args[0]);
                    (tag, p, l)
                } else {
                    let v = self.lower_expr(&args[0]);
                    let z = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: z, val: 0 });
                    (tag, v, z)
                }
            }
            ExprKind::Call { callee, args, .. } if callee == "Err" => {
                let tag = self.new_vreg();
                self.emit(Inst::ConstInt { dst: tag, val: 0 });
                let arg_ty = self.infer_pair_type(&args[0]);
                if arg_ty == Type::Str {
                    let (p, l) = self.lower_pair_expr(&args[0]);
                    (tag, p, l)
                } else {
                    let v = self.lower_expr(&args[0]);
                    let z = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: z, val: 0 });
                    (tag, v, z)
                }
            }
            ExprKind::Call { callee, args, .. } => {
                let mut arg_regs = Vec::with_capacity(args.len());
                let param_tys = self.func_param_tys.get(callee).cloned().unwrap_or_default();
                for (i, a) in args.iter().enumerate() {
                    if let Some(pt) = param_tys.get(i) {
                        if pt.is_triple_ty() {
                            let (t, w1, w2) = self.lower_triple_expr(a);
                            arg_regs.push(t);
                            arg_regs.push(w1);
                            arg_regs.push(w2);
                        } else if matches!(
                            pt,
                            Type::Enum(_) | Type::Option(_) | Type::Result(_, _) | Type::Str
                        ) {
                            let (t, v) = self.lower_pair_expr(a);
                            arg_regs.push(t);
                            arg_regs.push(v);
                        } else {
                            arg_regs.push(self.lower_expr(a));
                        }
                    } else {
                        arg_regs.push(self.lower_expr(a));
                    }
                }
                let dst_tag = self.new_vreg();
                let dst_ptr = self.new_vreg();
                let dst_len = self.new_vreg();
                self.emit(Inst::Call3 {
                    dst_tag,
                    dst_ptr,
                    dst_len,
                    callee: callee.clone(),
                    args: arg_regs,
                });
                (dst_tag, dst_ptr, dst_len)
            }
            other => panic!("unexpected triple expression: {:?}", other),
        }
    }

    /// Lower an Option[i64] or Result[i64, i64] expression to `(tag_vreg, payload_vreg)`.
    /// tag = 1 for Some/Ok, tag = 0 for None/Err.
    pub(super) fn lower_pair_expr(&mut self, expr: &Expr) -> (VReg, VReg) {
        match &expr.kind {
            ExprKind::Str(s) => {
                let (str_id, len_val) = self.intern_str(s);
                let ptr = self.new_vreg();
                self.emit(Inst::ConstStrPtr { dst: ptr, str_id });
                let len = self.new_vreg();
                self.emit(Inst::ConstInt { dst: len, val: len_val });
                (ptr, len)
            }
            ExprKind::Ident(name) if name == "None" => {
                let tag = self.new_vreg();
                let val = self.new_vreg();
                self.emit(Inst::ConstInt { dst: tag, val: 0 });
                self.emit(Inst::ConstInt { dst: val, val: 0 });
                (tag, val)
            }
            ExprKind::Ident(name) => {
                let (slot, _) = self.lookup_var(name);
                let ptr = self.new_vreg();
                let tag = self.new_vreg();
                let val = self.new_vreg();
                self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                self.emit(Inst::LoadMem {
                    dst: tag,
                    ptr,
                    offset: 0,
                });
                self.emit(Inst::LoadMem {
                    dst: val,
                    ptr,
                    offset: 8,
                });
                (tag, val)
            }
            ExprKind::VariantInit {
                enum_name,
                variant,
                payload,
                ..
            } => {
                let tag_val = self
                    .enums
                    .get(enum_name)
                    .and_then(|l| l.variant(variant))
                    .map(|(t, _)| t)
                    .expect("sema validated variant");
                let tag = self.new_vreg();
                self.emit(Inst::ConstInt {
                    dst: tag,
                    val: tag_val,
                });
                let val = if let Some(pexpr) = payload {
                    self.lower_expr(pexpr)
                } else {
                    let z = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: z, val: 0 });
                    z
                };
                (tag, val)
            }
            ExprKind::Call { callee, args, .. } if callee == "Some" || callee == "Ok" => {
                let tag = self.new_vreg();
                self.emit(Inst::ConstInt { dst: tag, val: 1 });
                let val = self.lower_expr(&args[0]);
                (tag, val)
            }
            ExprKind::Call { callee, args, .. } if callee == "Err" => {
                let tag = self.new_vreg();
                self.emit(Inst::ConstInt { dst: tag, val: 0 });
                let val = self.lower_expr(&args[0]);
                (tag, val)
            }
            ExprKind::Call { callee, args, .. } if callee == "unwrap_or" => {
                let (tag, p_ok, l_ok) = self.lower_triple_expr(&args[0]);
                let (p_def, l_def) = self.lower_pair_expr(&args[1]);
                let res_slot = self.new_slot(2);
                let ok_bb = self.new_block();
                let def_bb = self.new_block();
                let merge_bb = self.new_block();
                self.set_term(Terminator::CondBr {
                    cond: tag,
                    then_bb: ok_bb,
                    else_bb: def_bb,
                });
                self.cur_bb = ok_bb;
                let ptr1 = self.new_vreg();
                self.emit(Inst::AddrOfSlot {
                    dst: ptr1,
                    slot: res_slot,
                });
                self.emit(Inst::StoreMem {
                    ptr: ptr1,
                    offset: 0,
                    src: p_ok,
                });
                self.emit(Inst::StoreMem {
                    ptr: ptr1,
                    offset: 8,
                    src: l_ok,
                });
                self.set_term(Terminator::Br(merge_bb));
                self.cur_bb = def_bb;
                let ptr2 = self.new_vreg();
                self.emit(Inst::AddrOfSlot {
                    dst: ptr2,
                    slot: res_slot,
                });
                self.emit(Inst::StoreMem {
                    ptr: ptr2,
                    offset: 0,
                    src: p_def,
                });
                self.emit(Inst::StoreMem {
                    ptr: ptr2,
                    offset: 8,
                    src: l_def,
                });
                self.set_term(Terminator::Br(merge_bb));
                self.cur_bb = merge_bb;
                let ptr3 = self.new_vreg();
                let out_p = self.new_vreg();
                let out_l = self.new_vreg();
                self.emit(Inst::AddrOfSlot {
                    dst: ptr3,
                    slot: res_slot,
                });
                self.emit(Inst::LoadMem {
                    dst: out_p,
                    ptr: ptr3,
                    offset: 0,
                });
                self.emit(Inst::LoadMem {
                    dst: out_l,
                    ptr: ptr3,
                    offset: 8,
                });
                (out_p, out_l)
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
            ExprKind::Call { callee, args, .. } if callee == "sbuf_as_str" => {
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
                });
                self.emit(Inst::VecGet {
                    dst: b,
                    vec_ptr,
                    idx: idx1,
                });
                (a, b)
            }
            ExprKind::Call { callee, args, .. } if callee == "vec_pop" => {
                let vec_ptr = self.lower_expr(&args[0]);
                let b = self.new_vreg();
                let a = self.new_vreg();
                self.emit(Inst::VecPop { dst: b, vec_ptr });
                self.emit(Inst::VecPop { dst: a, vec_ptr });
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
            ExprKind::Call { callee, args, .. } if callee == "sys_mkdir" => {
                let (path_ptr, path_len) = self.lower_pair_expr(&args[0]);
                let dst_tag = self.new_vreg();
                let dst_val = self.new_vreg();
                self.emit(Inst::SysMkdir {
                    dst_tag,
                    dst_val,
                    path_ptr,
                    path_len,
                });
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
            ExprKind::Call { callee, args, .. } => {
                let mut arg_regs = Vec::with_capacity(args.len());
                let param_tys = self.func_param_tys.get(callee).cloned().unwrap_or_default();
                for (i, a) in args.iter().enumerate() {
                    if matches!(
                        param_tys.get(i),
                        Some(Type::Enum(_) | Type::Option(_) | Type::Result(_, _) | Type::Str)
                    ) {
                        let (t, v) = self.lower_pair_expr(a);
                        arg_regs.push(t);
                        arg_regs.push(v);
                    } else {
                        arg_regs.push(self.lower_expr(a));
                    }
                }
                let (dst_tag, dst_val) = (self.new_vreg(), self.new_vreg());
                self.emit(Inst::Call2 {
                    dst_tag,
                    dst_val,
                    callee: callee.clone(),
                    args: arg_regs,
                });
                (dst_tag, dst_val)
            }
            other => panic!("unexpected pair expression: {:?}", other),
        }
    }

}
