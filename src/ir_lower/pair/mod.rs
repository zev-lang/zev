mod builtins;
mod sret_triple;

use crate::ast::*;
use crate::ir::*;

use super::FuncLowerer;

impl<'a> FuncLowerer<'a> {
    pub(super) fn infer_pair_type(&self, expr: &Expr) -> Type {
        match &expr.kind {
            ExprKind::Try(inner) => match self.infer_pair_type(inner) {
                Type::Option(t) => *t,
                Type::Result(t, _) => *t,
                _ => Type::I64,
            },
            ExprKind::If { then_expr, .. } => self.infer_pair_type(then_expr),
            ExprKind::Field { .. } => self.infer_expr_type(expr),
            ExprKind::Str(_) | ExprKind::StrInterp(_) => Type::Str,
            ExprKind::VariantInit { enum_name, .. } => Type::Enum(enum_name.clone()),
            ExprKind::Ident(name) if name == "None" => {
                Type::Option(Box::new(Type::TypeParam("_".to_string())))
            }
            ExprKind::Ident(name) => self
                .scopes
                .iter()
                .rev()
                .find_map(|s| s.get(name))
                .map(|b| b.ty.clone())
                .unwrap_or_else(|| {
                    if let Some(ptys) = self.func_param_tys.get(name) {
                        let rty = self
                            .func_ast_ret_tys
                            .get(name)
                            .cloned()
                            .unwrap_or(Type::Unit);
                        Type::Fn(ptys.clone(), Box::new(rty))
                    } else {
                        Type::I64
                    }
                }),
            ExprKind::Call { callee, args, .. }
                if callee == "as_str"
                    && !self.func_param_tys.contains_key("as_str")
                    && args.len() == 1
                    && matches!(
                        self.infer_expr_type(&args[0]),
                        Type::StrBuf | Type::Ref(_) | Type::Mut(_)
                    ) =>
            {
                Type::Str
            }
            ExprKind::Call { callee, args, .. }
                if callee == "as_str"
                    && !self.func_param_tys.contains_key("as_str")
                    && args.len() == 1 =>
            {
                Type::Str
            }
            ExprKind::Call { callee, args, .. }
                if callee == "slice"
                    && !self.func_param_tys.contains_key("slice")
                    && args.len() == 3
                    && self.infer_pair_type(&args[0]) == Type::Str =>
            {
                Type::Str
            }
            ExprKind::Call { callee, .. } if crate::builtins::return_type(callee).is_some() => {
                crate::builtins::return_type(callee).unwrap()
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
                        Type::Vec(elem) | Type::Slice(elem) => *elem,
                        other => other,
                    },
                    Type::Vec(elem) | Type::Slice(elem) => *elem,
                    other => other,
                }
            }
            ExprKind::Call { callee, args, .. }
                if callee == "slice"
                    && !self.func_param_tys.contains_key("slice")
                    && args.len() == 3 =>
            {
                match self.infer_expr_type(&args[0]) {
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Vec(elem) | Type::Slice(elem) => Type::Slice(elem),
                        other => other,
                    },
                    Type::Vec(elem) | Type::Slice(elem) => Type::Slice(elem),
                    other => other,
                }
            }
            ExprKind::Call { callee, args, .. } => {
                let (resolved, _) = self.resolve_call_target(callee, args);
                if let Some(rt) = self.func_ast_ret_tys.get(&resolved) {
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
            Type::Struct(_) => self.payload_words(ty),
            _ => 1,
        }
    }

    /// Lower an `Option[Struct]` / `Result[Struct, E]` / `Result[T, Struct]` expression into a
    /// Lower an Option[i64] or Result[i64, i64] expression to `(tag_vreg, payload_vreg)`.
    /// tag = 1 for Some/Ok, tag = 0 for None/Err.
    pub(super) fn lower_pair_expr(&mut self, expr: &Expr) -> (VReg, VReg) {
        match &expr.kind {
            ExprKind::Try(inner) => {
                if self.infer_pair_type(inner).is_triple_ty() {
                    let (tag, w1, w2) = self.lower_triple_expr(inner);
                    let ok_bb = self.new_block();
                    let err_bb = self.new_block();
                    self.set_term(Terminator::CondBr {
                        cond: tag,
                        then_bb: ok_bb,
                        else_bb: err_bb,
                    });
                    self.cur_bb = err_bb;
                    self.emit_try_err_return(tag, w1, Some(w2));
                    self.cur_bb = ok_bb;
                    (w1, w2)
                } else {
                    let (tag, val) = self.lower_pair_expr(inner);
                    let ok_bb = self.new_block();
                    let err_bb = self.new_block();
                    self.set_term(Terminator::CondBr {
                        cond: tag,
                        then_bb: ok_bb,
                        else_bb: err_bb,
                    });
                    self.cur_bb = err_bb;
                    self.emit_try_err_return(tag, val, None);
                    self.cur_bb = ok_bb;
                    let z = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: z, val: 0 });
                    (val, z)
                }
            }
            ExprKind::If {
                cond,
                then_expr,
                else_expr,
            } => {
                let result_slot = self.new_slot(2);
                let cv = self.lower_expr(cond);
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();
                self.set_term(Terminator::CondBr {
                    cond: cv,
                    then_bb,
                    else_bb,
                });
                self.cur_bb = then_bb;
                let (t1, t2) = self.lower_pair_expr(then_expr);
                let tp = self.new_vreg();
                self.emit(Inst::AddrOfSlot {
                    dst: tp,
                    slot: result_slot,
                });
                self.emit(Inst::StoreMem {
                    ptr: tp,
                    offset: 0,
                    src: t1,
                });
                self.emit(Inst::StoreMem {
                    ptr: tp,
                    offset: 8,
                    src: t2,
                });
                self.set_term(Terminator::Br(merge_bb));
                self.cur_bb = else_bb;
                let (e1, e2) = self.lower_pair_expr(else_expr);
                let ep = self.new_vreg();
                self.emit(Inst::AddrOfSlot {
                    dst: ep,
                    slot: result_slot,
                });
                self.emit(Inst::StoreMem {
                    ptr: ep,
                    offset: 0,
                    src: e1,
                });
                self.emit(Inst::StoreMem {
                    ptr: ep,
                    offset: 8,
                    src: e2,
                });
                self.set_term(Terminator::Br(merge_bb));
                self.cur_bb = merge_bb;
                let mp = self.new_vreg();
                let r1 = self.new_vreg();
                let r2 = self.new_vreg();
                self.emit(Inst::AddrOfSlot {
                    dst: mp,
                    slot: result_slot,
                });
                self.emit(Inst::LoadMem {
                    dst: r1,
                    ptr: mp,
                    offset: 0,
                });
                self.emit(Inst::LoadMem {
                    dst: r2,
                    ptr: mp,
                    offset: 8,
                });
                (r1, r2)
            }
            ExprKind::Str(s) => {
                let (str_id, len_val) = self.intern_str(s);
                let ptr = self.new_vreg();
                self.emit(Inst::ConstStrPtr { dst: ptr, str_id });
                let len = self.new_vreg();
                self.emit(Inst::ConstInt {
                    dst: len,
                    val: len_val,
                });
                (ptr, len)
            }
            ExprKind::StrInterp(parts) => {
                let state_slot = self
                    .regions
                    .last()
                    .expect("sema validated enclosing region")
                    .state_slot;
                let init_cap = self.new_vreg();
                self.emit(Inst::ConstInt {
                    dst: init_cap,
                    val: 64,
                });
                let buf_ptr = self.new_vreg();
                self.emit(Inst::SBufNew {
                    dst: buf_ptr,
                    state_slot,
                    cap: init_cap,
                });
                let buf_slot = self.new_slot(1);
                self.emit(Inst::StoreSlot {
                    slot: buf_slot,
                    src: buf_ptr,
                });
                for part in parts {
                    match part {
                        StrPart::Lit(s) => {
                            if !s.is_empty() {
                                let (str_id, len_val) = self.intern_str(s);
                                let sp = self.new_vreg();
                                self.emit(Inst::ConstStrPtr { dst: sp, str_id });
                                let sl = self.new_vreg();
                                self.emit(Inst::ConstInt {
                                    dst: sl,
                                    val: len_val,
                                });
                                let bp = self.new_vreg();
                                self.emit(Inst::LoadSlot {
                                    dst: bp,
                                    slot: buf_slot,
                                });
                                self.emit(Inst::SBufPushStr {
                                    buf_ptr: bp,
                                    str_ptr: sp,
                                    str_len: sl,
                                });
                            }
                        }
                        StrPart::Expr(e) => {
                            let ety = self.infer_expr_type(e);
                            match ety {
                                Type::Str => {
                                    let (sp, sl) = self.lower_pair_expr(e);
                                    let bp = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: bp,
                                        slot: buf_slot,
                                    });
                                    self.emit(Inst::SBufPushStr {
                                        buf_ptr: bp,
                                        str_ptr: sp,
                                        str_len: sl,
                                    });
                                }
                                Type::Bool => {
                                    let cond = self.lower_expr(e);
                                    let t_bb = self.new_block();
                                    let f_bb = self.new_block();
                                    let m_bb = self.new_block();
                                    self.set_term(Terminator::CondBr {
                                        cond,
                                        then_bb: t_bb,
                                        else_bb: f_bb,
                                    });
                                    self.cur_bb = t_bb;
                                    let (tid, tlen) = self.intern_str("true");
                                    let tp = self.new_vreg();
                                    self.emit(Inst::ConstStrPtr {
                                        dst: tp,
                                        str_id: tid,
                                    });
                                    let tl = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: tl, val: tlen });
                                    let bp = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: bp,
                                        slot: buf_slot,
                                    });
                                    self.emit(Inst::SBufPushStr {
                                        buf_ptr: bp,
                                        str_ptr: tp,
                                        str_len: tl,
                                    });
                                    self.set_term(Terminator::Br(m_bb));

                                    self.cur_bb = f_bb;
                                    let (fid, flen) = self.intern_str("false");
                                    let fp = self.new_vreg();
                                    self.emit(Inst::ConstStrPtr {
                                        dst: fp,
                                        str_id: fid,
                                    });
                                    let fl = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: fl, val: flen });
                                    let bp2 = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: bp2,
                                        slot: buf_slot,
                                    });
                                    self.emit(Inst::SBufPushStr {
                                        buf_ptr: bp2,
                                        str_ptr: fp,
                                        str_len: fl,
                                    });
                                    self.set_term(Terminator::Br(m_bb));

                                    self.cur_bb = m_bb;
                                }
                                _ => {
                                    // Integer interpolation: inline top-down base-10 emitter (zero heap, zero scratch array).
                                    let raw_v = self.lower_expr(e);
                                    let v_slot = self.new_slot(1);
                                    self.emit(Inst::StoreSlot {
                                        slot: v_slot,
                                        src: raw_v,
                                    });

                                    // Handle i64::MIN explicitly so negation never overflows.
                                    let min_v = self.new_vreg();
                                    self.emit(Inst::ConstInt {
                                        dst: min_v,
                                        val: i64::MIN,
                                    });
                                    let is_min = self.new_vreg();
                                    self.emit(Inst::Cmp {
                                        dst: is_min,
                                        op: CmpOp::Eq,
                                        lhs: raw_v,
                                        rhs: min_v,
                                    });
                                    let min_bb = self.new_block();
                                    let norm_bb = self.new_block();
                                    let done_bb = self.new_block();
                                    self.set_term(Terminator::CondBr {
                                        cond: is_min,
                                        then_bb: min_bb,
                                        else_bb: norm_bb,
                                    });

                                    self.cur_bb = min_bb;
                                    let (mid, mlen) = self.intern_str("-9223372036854775808");
                                    let mp = self.new_vreg();
                                    self.emit(Inst::ConstStrPtr {
                                        dst: mp,
                                        str_id: mid,
                                    });
                                    let ml = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: ml, val: mlen });
                                    let mbp = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: mbp,
                                        slot: buf_slot,
                                    });
                                    self.emit(Inst::SBufPushStr {
                                        buf_ptr: mbp,
                                        str_ptr: mp,
                                        str_len: ml,
                                    });
                                    self.set_term(Terminator::Br(done_bb));

                                    self.cur_bb = norm_bb;
                                    let v_check = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: v_check,
                                        slot: v_slot,
                                    });
                                    let zero = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: zero, val: 0 });
                                    let is_neg = self.new_vreg();
                                    self.emit(Inst::Cmp {
                                        dst: is_neg,
                                        op: CmpOp::Lt,
                                        lhs: v_check,
                                        rhs: zero,
                                    });
                                    let neg_bb = self.new_block();
                                    let pos_bb = self.new_block();
                                    self.set_term(Terminator::CondBr {
                                        cond: is_neg,
                                        then_bb: neg_bb,
                                        else_bb: pos_bb,
                                    });

                                    self.cur_bb = neg_bb;
                                    let minus_b = self.new_vreg();
                                    self.emit(Inst::ConstInt {
                                        dst: minus_b,
                                        val: 45,
                                    });
                                    let nbp = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: nbp,
                                        slot: buf_slot,
                                    });
                                    self.emit(Inst::SBufPushByte {
                                        buf_ptr: nbp,
                                        byte: minus_b,
                                    });
                                    let nv0 = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: nv0,
                                        slot: v_slot,
                                    });
                                    let nz = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: nz, val: 0 });
                                    let nv1 = self.new_vreg();
                                    self.emit(Inst::Sub {
                                        dst: nv1,
                                        lhs: nz,
                                        rhs: nv0,
                                        check_overflow: false,
                                    });
                                    self.emit(Inst::StoreSlot {
                                        slot: v_slot,
                                        src: nv1,
                                    });
                                    self.set_term(Terminator::Br(pos_bb));

                                    self.cur_bb = pos_bb;
                                    let div_slot = self.new_slot(1);
                                    let one = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: one, val: 1 });
                                    self.emit(Inst::StoreSlot {
                                        slot: div_slot,
                                        src: one,
                                    });
                                    let div_cond_bb = self.new_block();
                                    let div_body_bb = self.new_block();
                                    let emit_cond_bb = self.new_block();
                                    let emit_body_bb = self.new_block();
                                    self.set_term(Terminator::Br(div_cond_bb));

                                    // while v / div >= 10 { div *= 10 }
                                    self.cur_bb = div_cond_bb;
                                    let cv = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: cv,
                                        slot: v_slot,
                                    });
                                    let cd = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: cd,
                                        slot: div_slot,
                                    });
                                    let cq = self.new_vreg();
                                    self.emit(Inst::Div {
                                        dst: cq,
                                        lhs: cv,
                                        rhs: cd,
                                    });
                                    let nine = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: nine, val: 9 });
                                    let more = self.new_vreg();
                                    self.emit(Inst::Cmp {
                                        dst: more,
                                        op: CmpOp::Gt,
                                        lhs: cq,
                                        rhs: nine,
                                    });
                                    self.set_term(Terminator::CondBr {
                                        cond: more,
                                        then_bb: div_body_bb,
                                        else_bb: emit_cond_bb,
                                    });

                                    self.cur_bb = div_body_bb;
                                    let bd = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: bd,
                                        slot: div_slot,
                                    });
                                    let bten = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: bten, val: 10 });
                                    let nd = self.new_vreg();
                                    self.emit(Inst::Mul {
                                        dst: nd,
                                        lhs: bd,
                                        rhs: bten,
                                        check_overflow: false,
                                    });
                                    self.emit(Inst::StoreSlot {
                                        slot: div_slot,
                                        src: nd,
                                    });
                                    self.set_term(Terminator::Br(div_cond_bb));

                                    // while div > 0 { push('0' + v/div); v %= div; div /= 10 }
                                    self.cur_bb = emit_cond_bb;
                                    let ed = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: ed,
                                        slot: div_slot,
                                    });
                                    let ez = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: ez, val: 0 });
                                    let ehas = self.new_vreg();
                                    self.emit(Inst::Cmp {
                                        dst: ehas,
                                        op: CmpOp::Gt,
                                        lhs: ed,
                                        rhs: ez,
                                    });
                                    self.set_term(Terminator::CondBr {
                                        cond: ehas,
                                        then_bb: emit_body_bb,
                                        else_bb: done_bb,
                                    });

                                    self.cur_bb = emit_body_bb;
                                    let ev = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: ev,
                                        slot: v_slot,
                                    });
                                    let ebd = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: ebd,
                                        slot: div_slot,
                                    });
                                    let dig = self.new_vreg();
                                    self.emit(Inst::Div {
                                        dst: dig,
                                        lhs: ev,
                                        rhs: ebd,
                                    });
                                    let z48 = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: z48, val: 48 });
                                    let ch = self.new_vreg();
                                    self.emit(Inst::Add {
                                        dst: ch,
                                        lhs: z48,
                                        rhs: dig,
                                        check_overflow: false,
                                    });
                                    let ebp = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: ebp,
                                        slot: buf_slot,
                                    });
                                    self.emit(Inst::SBufPushByte {
                                        buf_ptr: ebp,
                                        byte: ch,
                                    });
                                    let ev2 = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: ev2,
                                        slot: v_slot,
                                    });
                                    let ebd2 = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: ebd2,
                                        slot: div_slot,
                                    });
                                    let rem = self.new_vreg();
                                    self.emit(Inst::Rem {
                                        dst: rem,
                                        lhs: ev2,
                                        rhs: ebd2,
                                    });
                                    self.emit(Inst::StoreSlot {
                                        slot: v_slot,
                                        src: rem,
                                    });
                                    let ebd3 = self.new_vreg();
                                    self.emit(Inst::LoadSlot {
                                        dst: ebd3,
                                        slot: div_slot,
                                    });
                                    let eten = self.new_vreg();
                                    self.emit(Inst::ConstInt { dst: eten, val: 10 });
                                    let next_d = self.new_vreg();
                                    self.emit(Inst::Div {
                                        dst: next_d,
                                        lhs: ebd3,
                                        rhs: eten,
                                    });
                                    self.emit(Inst::StoreSlot {
                                        slot: div_slot,
                                        src: next_d,
                                    });
                                    self.set_term(Terminator::Br(emit_cond_bb));

                                    self.cur_bb = done_bb;
                                }
                            }
                        }
                    }
                }
                let final_bp = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: final_bp,
                    slot: buf_slot,
                });
                let dst_ptr = self.new_vreg();
                let dst_len = self.new_vreg();
                self.emit(Inst::SBufAsStr {
                    dst_ptr,
                    dst_len,
                    buf_ptr: final_bp,
                });
                (dst_ptr, dst_len)
            }
            ExprKind::Ident(name) if name == "None" => {
                let tag = self.new_vreg();
                let val = self.new_vreg();
                self.emit(Inst::ConstInt { dst: tag, val: 0 });
                self.emit(Inst::ConstInt { dst: val, val: 0 });
                (tag, val)
            }
            ExprKind::Borrow { name, .. } => {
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
            ExprKind::Call { callee, args, .. } => {
                if let Some(pair) = self.lower_pair_builtin(expr) {
                    return pair;
                }
                let (resolved_callee, is_method_call) = self.resolve_call_target(callee, args);
                let arg_regs = self.lower_call_args(&resolved_callee, args, is_method_call);
                let (dst_tag, dst_val) = (self.new_vreg(), self.new_vreg());
                self.emit(Inst::Call2 {
                    dst_tag,
                    dst_val,
                    callee: resolved_callee,
                    args: arg_regs,
                });
                (dst_tag, dst_val)
            }
            ExprKind::Field { .. } => {
                let (ptr, off, _fty) = self.lower_field_addr(expr);
                let a = self.new_vreg();
                let b = self.new_vreg();
                self.emit(Inst::LoadMem {
                    dst: a,
                    ptr,
                    offset: off,
                });
                self.emit(Inst::LoadMem {
                    dst: b,
                    ptr,
                    offset: off + 8,
                });
                (a, b)
            }
            other => panic!("unexpected pair expression: {:?}", other),
        }
    }
}
