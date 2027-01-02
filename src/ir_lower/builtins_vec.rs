use crate::ast::*;
use crate::ir::*;

use super::FuncLowerer;
use super::expr::{is_pair_vec_ty, is_u8_vec_ty};

impl<'a> FuncLowerer<'a> {
    fn vec_struct_words(&self, vty: &Type) -> Option<u32> {
        let inner = match vty {
            Type::Ref(t) | Type::Mut(t) => t.as_ref(),
            other => other,
        };
        if let Type::Vec(elem) = inner
            && let Type::Struct(sname) = elem.as_ref()
            && !self.enums.contains_key(sname)
        {
            return self
                .structs
                .get(sname)
                .map(|l| (l.size as u32).div_ceil(8).max(1));
        }
        None
    }

    pub(super) fn emit_mul_words(&mut self, idx: VReg, words: u32) -> VReg {
        if words == 1 {
            return idx;
        }
        let w = self.new_vreg();
        if words.is_power_of_two() {
            self.emit(Inst::ConstInt {
                dst: w,
                val: words.trailing_zeros() as i64,
            });
            let dst = self.new_vreg();
            self.emit(Inst::Shl {
                dst,
                lhs: idx,
                rhs: w,
            });
            dst
        } else {
            self.emit(Inst::ConstInt {
                dst: w,
                val: words as i64,
            });
            let dst = self.new_vreg();
            self.emit(Inst::Mul {
                dst,
                lhs: idx,
                rhs: w,
                check_overflow: false,
            });
            dst
        }
    }

    pub(super) fn emit_div_words(&mut self, raw: VReg, words: u32) -> VReg {
        if words == 1 {
            return raw;
        }
        let w = self.new_vreg();
        if words.is_power_of_two() {
            self.emit(Inst::ConstInt {
                dst: w,
                val: words.trailing_zeros() as i64,
            });
            let dst = self.new_vreg();
            self.emit(Inst::Shr {
                dst,
                lhs: raw,
                rhs: w,
            });
            dst
        } else {
            self.emit(Inst::ConstInt {
                dst: w,
                val: words as i64,
            });
            let dst = self.new_vreg();
            self.emit(Inst::Div {
                dst,
                lhs: raw,
                rhs: w,
            });
            dst
        }
    }

    pub(super) fn lower_collection_builtin(
        &mut self,
        callee: &str,
        type_args: &[Type],
        args: &[Expr],
    ) -> Option<VReg> {
        // Dot-method sugar for Vec[T], StrBuf, and str
        let callee = if !self.func_param_tys.contains_key(callee)
            && let Some(a0) = args.first()
        {
            let recv_ty = match self.infer_expr_type(a0) {
                Type::Ref(inner) | Type::Mut(inner) => *inner,
                other => other,
            };
            match recv_ty {
                Type::Vec(_) => match callee {
                    "len" => "vec_len",
                    "cap" => "vec_cap",
                    "push" => "vec_push",
                    "pop" => "vec_pop",
                    "clear" => "vec_clear",
                    "is_empty" => {
                        let is_pair = is_pair_vec_ty(&self.infer_expr_type(a0));
                        let vec_ptr = self.lower_expr(a0);
                        let raw_len = self.new_vreg();
                        self.emit(Inst::VecLen {
                            dst: raw_len,
                            vec_ptr,
                        });
                        let len = if is_pair {
                            let one = self.new_vreg();
                            self.emit(Inst::ConstInt { dst: one, val: 1 });
                            let half = self.new_vreg();
                            self.emit(Inst::Shr {
                                dst: half,
                                lhs: raw_len,
                                rhs: one,
                            });
                            half
                        } else {
                            raw_len
                        };
                        let zero = self.new_vreg();
                        self.emit(Inst::ConstInt { dst: zero, val: 0 });
                        let dst = self.new_vreg();
                        self.emit(Inst::Cmp {
                            dst,
                            op: CmpOp::Eq,
                            lhs: len,
                            rhs: zero,
                        });
                        return Some(dst);
                    }
                    _ => callee,
                },
                Type::StrBuf => match callee {
                    "len" => "sbuf_len",
                    "is_empty" => {
                        let buf_ptr = self.lower_expr(a0);
                        let len = self.new_vreg();
                        self.emit(Inst::LoadMem {
                            dst: len,
                            ptr: buf_ptr,
                            offset: 8,
                        });
                        let zero = self.new_vreg();
                        self.emit(Inst::ConstInt { dst: zero, val: 0 });
                        let dst = self.new_vreg();
                        self.emit(Inst::Cmp {
                            dst,
                            op: CmpOp::Eq,
                            lhs: len,
                            rhs: zero,
                        });
                        return Some(dst);
                    }
                    "push_str" => "sbuf_push_str",
                    "push_byte" => "sbuf_push_byte",
                    "clear" => "sbuf_clear",
                    _ => callee,
                },
                Type::Slice(_) => match callee {
                    "len" => {
                        let (_p, l) = self.lower_pair_expr(a0);
                        return Some(l);
                    }
                    "is_empty" => {
                        let (_p, l) = self.lower_pair_expr(a0);
                        let zero = self.new_vreg();
                        self.emit(Inst::ConstInt { dst: zero, val: 0 });
                        let dst = self.new_vreg();
                        self.emit(Inst::Cmp {
                            dst,
                            op: CmpOp::Eq,
                            lhs: l,
                            rhs: zero,
                        });
                        return Some(dst);
                    }
                    _ => callee,
                },
                Type::Str => match callee {
                    "len" => {
                        let (_p, l) = self.lower_pair_expr(a0);
                        return Some(l);
                    }
                    "eq" => {
                        let (a_ptr, a_len) = self.lower_pair_expr(a0);
                        let (b_ptr, b_len) = self.lower_pair_expr(&args[1]);
                        let dst = self.new_vreg();
                        self.emit(Inst::StrEq {
                            dst,
                            a_ptr,
                            a_len,
                            b_ptr,
                            b_len,
                        });
                        return Some(dst);
                    }
                    "is_empty" => {
                        let (_p, l) = self.lower_pair_expr(a0);
                        let zero = self.new_vreg();
                        self.emit(Inst::ConstInt { dst: zero, val: 0 });
                        let dst = self.new_vreg();
                        self.emit(Inst::Cmp {
                            dst,
                            op: CmpOp::Eq,
                            lhs: l,
                            rhs: zero,
                        });
                        return Some(dst);
                    }
                    "byte_at" => {
                        let (ptr, len) = self.lower_pair_expr(a0);
                        let idx = self.lower_expr(&args[1]);
                        let dst = self.new_vreg();
                        self.emit(Inst::StrByteAt { dst, ptr, len, idx });
                        return Some(dst);
                    }
                    _ => callee,
                },
                _ => callee,
            }
        } else {
            callee
        };
        if callee == "sbuf_new" {
            let rname = match &args[0].kind {
                ExprKind::Ident(n) => n.clone(),
                _ => unreachable!(),
            };
            let state_slot = self.lookup_region_slot(&rname);
            let cap = self.lower_expr(&args[1]);
            let dst = self.new_vreg();
            self.emit(Inst::SBufNew {
                dst,
                state_slot,
                cap,
            });
            return Some(dst);
        }
        if callee == "sbuf_push_str" {
            let buf_ptr = self.lower_expr(&args[0]);
            let (str_ptr, str_len) = self.lower_pair_expr(&args[1]);
            self.emit(Inst::SBufPushStr {
                buf_ptr,
                str_ptr,
                str_len,
            });
            let dummy = self.new_vreg();
            self.emit(Inst::ConstInt { dst: dummy, val: 0 });
            return Some(dummy);
        }
        if callee == "sbuf_push_byte" {
            let buf_ptr = self.lower_expr(&args[0]);
            let byte = self.lower_expr(&args[1]);
            self.emit(Inst::SBufPushByte { buf_ptr, byte });
            let dummy = self.new_vreg();
            self.emit(Inst::ConstInt { dst: dummy, val: 0 });
            return Some(dummy);
        }
        if callee == "sbuf_clear" {
            let buf_ptr = self.lower_expr(&args[0]);
            self.emit(Inst::SBufClear { buf_ptr });
            let dummy = self.new_vreg();
            self.emit(Inst::ConstInt { dst: dummy, val: 0 });
            return Some(dummy);
        }
        if callee == "sbuf_len" {
            let buf_ptr = self.lower_expr(&args[0]);
            let dst = self.new_vreg();
            self.emit(Inst::LoadMem {
                dst,
                ptr: buf_ptr,
                offset: 8,
            });
            return Some(dst);
        }

        if callee == "vec_from" {
            let rname = match &args[0].kind {
                ExprKind::Ident(n) => n.clone(),
                _ => unreachable!(),
            };
            let state_slot = self.lookup_region_slot(&rname);
            let is_pair = type_args.first().is_some_and(|t| {
                matches!(
                    t,
                    Type::Str | Type::Option(_) | Type::Result(_, _) | Type::Enum(_)
                )
            });
            let struct_words = type_args.first().and_then(|t| {
                if let Type::Struct(sname) = t
                    && !self.enums.contains_key(sname)
                {
                    self.structs
                        .get(sname)
                        .map(|l| (l.size as u32).div_ceil(8).max(1))
                } else {
                    None
                }
            });
            let is_u8 = type_args.first().is_some_and(|t| matches!(t, Type::U8));
            let count = args.len() - 1;
            let cap_words = if let Some(sw) = struct_words {
                (count * sw as usize).max(sw as usize)
            } else if is_pair {
                count * 2
            } else {
                count.max(1)
            };
            let cap = self.new_vreg();
            self.emit(Inst::ConstInt {
                dst: cap,
                val: cap_words as i64,
            });
            let dst = self.new_vreg();
            self.emit(Inst::VecNew {
                dst,
                state_slot,
                cap,
                is_u8,
            });
            let vec_slot = self.new_slot(1);
            self.emit(Inst::StoreSlot {
                slot: vec_slot,
                src: dst,
            });
            for elem in &args[1..] {
                if let Some(words) = struct_words {
                    let elem_ty = type_args[0].clone();
                    let src_slot = self.new_slot(words);
                    let src_ptr = self.new_vreg();
                    self.emit(Inst::AddrOfSlot {
                        dst: src_ptr,
                        slot: src_slot,
                    });
                    self.lower_sret_into(src_ptr, elem, &elem_ty);
                    for w in 0..words {
                        let val = self.new_vreg();
                        self.emit(Inst::LoadMem {
                            dst: val,
                            ptr: src_ptr,
                            offset: (w * 8) as i32,
                        });
                        let vp = self.new_vreg();
                        self.emit(Inst::LoadSlot {
                            dst: vp,
                            slot: vec_slot,
                        });
                        self.emit(Inst::VecPush {
                            vec_ptr: vp,
                            val,
                            is_u8: false,
                        });
                    }
                } else if is_pair {
                    let (t, v) = self.lower_pair_expr(elem);
                    let vp1 = self.new_vreg();
                    self.emit(Inst::LoadSlot {
                        dst: vp1,
                        slot: vec_slot,
                    });
                    self.emit(Inst::VecPush {
                        vec_ptr: vp1,
                        val: t,
                        is_u8: false,
                    });
                    let vp2 = self.new_vreg();
                    self.emit(Inst::LoadSlot {
                        dst: vp2,
                        slot: vec_slot,
                    });
                    self.emit(Inst::VecPush {
                        vec_ptr: vp2,
                        val: v,
                        is_u8: false,
                    });
                } else {
                    let val = self.lower_expr(elem);
                    let vp = self.new_vreg();
                    self.emit(Inst::LoadSlot {
                        dst: vp,
                        slot: vec_slot,
                    });
                    self.emit(Inst::VecPush {
                        vec_ptr: vp,
                        val,
                        is_u8,
                    });
                }
            }
            let out_v = self.new_vreg();
            self.emit(Inst::LoadSlot {
                dst: out_v,
                slot: vec_slot,
            });
            return Some(out_v);
        }
        if callee == "vec_new" || callee == "vec_filled" {
            let is_filled = callee == "vec_filled";
            let rname = match &args[0].kind {
                ExprKind::Ident(n) => n.clone(),
                _ => unreachable!(),
            };
            let state_slot = self.lookup_region_slot(&rname);
            let is_pair = type_args.first().is_some_and(|t| {
                matches!(
                    t,
                    Type::Str | Type::Option(_) | Type::Result(_, _) | Type::Enum(_)
                )
            });
            let struct_words = type_args.first().and_then(|t| {
                if let Type::Struct(sname) = t
                    && !self.enums.contains_key(sname)
                {
                    self.structs
                        .get(sname)
                        .map(|l| (l.size as u32).div_ceil(8).max(1))
                } else {
                    None
                }
            });
            let count_v = self.lower_expr(&args[1]);
            let mut cap = count_v;
            if is_pair {
                cap = self.emit_mul_words(cap, 2);
            } else if let Some(sw) = struct_words {
                cap = self.emit_mul_words(cap, sw);
            }
            let is_u8 = type_args.first().is_some_and(|t| matches!(t, Type::U8));
            let dst = self.new_vreg();
            self.emit(Inst::VecNew {
                dst,
                state_slot,
                cap,
                is_u8,
            });
            if is_filled {
                let vec_slot = self.new_slot(1);
                self.emit(Inst::StoreSlot {
                    slot: vec_slot,
                    src: dst,
                });
                let n_slot = self.new_slot(1);
                self.emit(Inst::StoreSlot {
                    slot: n_slot,
                    src: count_v,
                });
                let idx_slot = self.new_slot(1);
                let zero = self.new_vreg();
                self.emit(Inst::ConstInt { dst: zero, val: 0 });
                self.emit(Inst::StoreSlot {
                    slot: idx_slot,
                    src: zero,
                });
                let (val_w1, val_w2) = if is_pair {
                    let (t, v) = self.lower_pair_expr(&args[2]);
                    (t, Some(v))
                } else {
                    (self.lower_expr(&args[2]), None)
                };
                let val_slot = self.new_slot(1);
                self.emit(Inst::StoreSlot {
                    slot: val_slot,
                    src: val_w1,
                });
                let val2_slot = val_w2.map(|v| {
                    let s = self.new_slot(1);
                    self.emit(Inst::StoreSlot { slot: s, src: v });
                    s
                });
                let head_bb = self.new_block();
                let body_bb = self.new_block();
                let exit_bb = self.new_block();
                self.set_term(Terminator::Br(head_bb));

                self.cur_bb = head_bb;
                let iv = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: iv,
                    slot: idx_slot,
                });
                let nv = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: nv,
                    slot: n_slot,
                });
                let cond = self.new_vreg();
                self.emit(Inst::Cmp {
                    dst: cond,
                    op: CmpOp::Lt,
                    lhs: iv,
                    rhs: nv,
                });
                self.set_term(Terminator::CondBr {
                    cond,
                    then_bb: body_bb,
                    else_bb: exit_bb,
                });

                self.cur_bb = body_bb;
                let vp = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: vp,
                    slot: vec_slot,
                });
                let v1 = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: v1,
                    slot: val_slot,
                });
                self.emit(Inst::VecPush {
                    vec_ptr: vp,
                    val: v1,
                    is_u8,
                });
                if let Some(vs2) = val2_slot {
                    let vp2 = self.new_vreg();
                    self.emit(Inst::LoadSlot {
                        dst: vp2,
                        slot: vec_slot,
                    });
                    let v2 = self.new_vreg();
                    self.emit(Inst::LoadSlot { dst: v2, slot: vs2 });
                    self.emit(Inst::VecPush {
                        vec_ptr: vp2,
                        val: v2,
                        is_u8: false,
                    });
                }
                let iv2 = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: iv2,
                    slot: idx_slot,
                });
                let one = self.new_vreg();
                self.emit(Inst::ConstInt { dst: one, val: 1 });
                let next_i = self.new_vreg();
                self.emit(Inst::Add {
                    dst: next_i,
                    lhs: iv2,
                    rhs: one,
                    check_overflow: false,
                });
                self.emit(Inst::StoreSlot {
                    slot: idx_slot,
                    src: next_i,
                });
                self.set_term(Terminator::Br(head_bb));

                self.cur_bb = exit_bb;
                let out_v = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: out_v,
                    slot: vec_slot,
                });
                return Some(out_v);
            }
            return Some(dst);
        }
        if callee == "vec_push" {
            let vty = self.infer_expr_type(&args[0]);
            let is_pair = is_pair_vec_ty(&vty);
            let struct_words = self.vec_struct_words(&vty);
            let is_u8 = is_u8_vec_ty(&vty);
            let vec_ptr = self.lower_expr(&args[0]);
            if let Some(words) = struct_words {
                let elem_ty = match &vty {
                    Type::Ref(t) | Type::Mut(t) => match t.as_ref() {
                        Type::Vec(e) => e.as_ref().clone(),
                        other => other.clone(),
                    },
                    Type::Vec(e) => e.as_ref().clone(),
                    other => other.clone(),
                };
                let src_slot = self.new_slot(words);
                let src_ptr = self.new_vreg();
                self.emit(Inst::AddrOfSlot {
                    dst: src_ptr,
                    slot: src_slot,
                });
                self.lower_sret_into(src_ptr, &args[1], &elem_ty);
                for w in 0..words {
                    let val = self.new_vreg();
                    self.emit(Inst::LoadMem {
                        dst: val,
                        ptr: src_ptr,
                        offset: (w * 8) as i32,
                    });
                    self.emit(Inst::VecPush {
                        vec_ptr,
                        val,
                        is_u8: false,
                    });
                }
            } else if is_pair {
                let (a, b) = self.lower_pair_expr(&args[1]);
                self.emit(Inst::VecPush {
                    vec_ptr,
                    val: a,
                    is_u8: false,
                });
                self.emit(Inst::VecPush {
                    vec_ptr,
                    val: b,
                    is_u8: false,
                });
            } else {
                let val = self.lower_expr(&args[1]);
                self.emit(Inst::VecPush {
                    vec_ptr,
                    val,
                    is_u8,
                });
            }
            let dummy = self.new_vreg();
            self.emit(Inst::ConstInt { dst: dummy, val: 0 });
            return Some(dummy);
        }
        if callee == "vec_get" {
            let a0_ty = self.infer_expr_type(&args[0]);
            let base_ty = match &a0_ty {
                Type::Ref(inner) | Type::Mut(inner) => inner.as_ref(),
                other => other,
            };
            if let Type::Slice(elem) = base_ty {
                let is_u8 = matches!(elem.as_ref(), Type::U8);
                let (ptr, len) = match &args[0].kind {
                    ExprKind::Borrow { name, .. } | ExprKind::Ident(name) => {
                        let (slot, _) = self.lookup_var(name);
                        let sp = self.new_vreg();
                        let p = self.new_vreg();
                        let l = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: sp, slot });
                        self.emit(Inst::LoadMem {
                            dst: p,
                            ptr: sp,
                            offset: 0,
                        });
                        self.emit(Inst::LoadMem {
                            dst: l,
                            ptr: sp,
                            offset: 8,
                        });
                        (p, l)
                    }
                    _ => self.lower_pair_expr(&args[0]),
                };
                let idx = self.lower_expr(&args[1]);
                self.emit(Inst::BoundsCheck { idx, len });
                let dst = self.new_vreg();
                self.emit(Inst::LoadIdx {
                    dst,
                    base: ptr,
                    idx,
                    is_u8,
                });
                return Some(dst);
            }
            let is_u8 = is_u8_vec_ty(&a0_ty);
            let vec_ptr = self.lower_expr(&args[0]);
            let idx = self.lower_expr(&args[1]);
            let dst = self.new_vreg();
            self.emit(Inst::VecGet {
                dst,
                vec_ptr,
                idx,
                is_u8,
                checked: true,
            });
            return Some(dst);
        }
        if callee == "vec_set" {
            let vty = self.infer_expr_type(&args[0]);
            let is_pair = is_pair_vec_ty(&vty);
            let struct_words = self.vec_struct_words(&vty);
            let is_u8 = is_u8_vec_ty(&vty);
            let vec_ptr = self.lower_expr(&args[0]);
            let idx = self.lower_expr(&args[1]);
            if let Some(words) = struct_words {
                let elem_ty = match &vty {
                    Type::Ref(t) | Type::Mut(t) => match t.as_ref() {
                        Type::Vec(e) => e.as_ref().clone(),
                        other => other.clone(),
                    },
                    Type::Vec(e) => e.as_ref().clone(),
                    other => other.clone(),
                };
                let src_slot = self.new_slot(words);
                let src_ptr = self.new_vreg();
                self.emit(Inst::AddrOfSlot {
                    dst: src_ptr,
                    slot: src_slot,
                });
                self.lower_sret_into(src_ptr, &args[2], &elem_ty);
                let base_idx = self.emit_mul_words(idx, words);
                for w in 0..words {
                    let w_idx = if w == 0 {
                        base_idx
                    } else {
                        let c = self.new_vreg();
                        self.emit(Inst::ConstInt {
                            dst: c,
                            val: w as i64,
                        });
                        let sum = self.new_vreg();
                        self.emit(Inst::Add {
                            dst: sum,
                            lhs: base_idx,
                            rhs: c,
                            check_overflow: false,
                        });
                        sum
                    };
                    let val = self.new_vreg();
                    self.emit(Inst::LoadMem {
                        dst: val,
                        ptr: src_ptr,
                        offset: (w * 8) as i32,
                    });
                    self.emit(Inst::VecSet {
                        vec_ptr,
                        idx: w_idx,
                        val,
                        is_u8: false,
                        checked: true,
                    });
                }
            } else if is_pair {
                let (a, b) = self.lower_pair_expr(&args[2]);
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
                self.emit(Inst::VecSet {
                    vec_ptr,
                    idx: idx0,
                    val: a,
                    is_u8: false,
                    checked: true,
                });
                self.emit(Inst::VecSet {
                    vec_ptr,
                    idx: idx1,
                    val: b,
                    is_u8: false,
                    checked: true,
                });
            } else {
                let val = self.lower_expr(&args[2]);
                self.emit(Inst::VecSet {
                    vec_ptr,
                    idx,
                    val,
                    is_u8,
                    checked: true,
                });
            }
            let dummy = self.new_vreg();
            self.emit(Inst::ConstInt { dst: dummy, val: 0 });
            return Some(dummy);
        }
        if callee == "vec_len" {
            let vty = self.infer_expr_type(&args[0]);
            let is_pair = is_pair_vec_ty(&vty);
            let struct_words = self.vec_struct_words(&vty);
            let vec_ptr = self.lower_expr(&args[0]);
            let dst = self.new_vreg();
            self.emit(Inst::VecLen { dst, vec_ptr });
            if let Some(words) = struct_words {
                return Some(self.emit_div_words(dst, words));
            }
            if is_pair {
                return Some(self.emit_div_words(dst, 2));
            }
            return Some(dst);
        }
        if callee == "vec_cap" {
            let vty = self.infer_expr_type(&args[0]);
            let is_pair = is_pair_vec_ty(&vty);
            let struct_words = self.vec_struct_words(&vty);
            let vec_ptr = self.lower_expr(&args[0]);
            let dst = self.new_vreg();
            self.emit(Inst::VecCap { dst, vec_ptr });
            if let Some(words) = struct_words {
                return Some(self.emit_div_words(dst, words));
            }
            if is_pair {
                return Some(self.emit_div_words(dst, 2));
            }
            return Some(dst);
        }
        if callee == "vec_clear" {
            let vec_ptr = self.lower_expr(&args[0]);
            self.emit(Inst::VecClear { vec_ptr });
            let dummy = self.new_vreg();
            self.emit(Inst::ConstInt { dst: dummy, val: 0 });
            return Some(dummy);
        }
        if callee == "vec_pop" {
            let is_u8 = is_u8_vec_ty(&self.infer_expr_type(&args[0]));
            let vec_ptr = self.lower_expr(&args[0]);
            let dst = self.new_vreg();
            self.emit(Inst::VecPop {
                dst,
                vec_ptr,
                is_u8,
            });
            return Some(dst);
        }
        None
    }
}
