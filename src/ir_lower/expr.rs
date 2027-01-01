use crate::ast::*;
use crate::ir::*;

use super::FuncLowerer;

pub(super) fn is_pair_vec_ty(ty: &Type) -> bool {
    let inner = match ty {
        Type::Ref(t) | Type::Mut(t) => t.as_ref(),
        other => other,
    };
    matches!(
        inner,
        Type::Vec(elem)
            if matches!(
                elem.as_ref(),
                Type::Str | Type::Option(_) | Type::Result(_, _) | Type::Enum(_)
            )
    )
}

pub(super) fn is_u8_vec_ty(ty: &Type) -> bool {
    let inner = match ty {
        Type::Ref(t) | Type::Mut(t) => t.as_ref(),
        other => other,
    };
    matches!(inner, Type::Vec(elem) if matches!(elem.as_ref(), Type::U8))
}

impl<'a> FuncLowerer<'a> {
    pub(super) fn lower_expr(&mut self, expr: &Expr) -> VReg {
        match &expr.kind {
            ExprKind::Int(val) => {
                let dst = self.new_vreg();
                self.emit(Inst::ConstInt { dst, val: *val });
                dst
            }
            ExprKind::FloatBits(bits) => {
                let dst = self.new_vreg();
                self.emit(Inst::ConstInt {
                    dst,
                    val: *bits as i64,
                });
                dst
            }
            ExprKind::Bool(val) => {
                let dst = self.new_vreg();
                self.emit(Inst::ConstBool { dst, val: *val });
                dst
            }
            ExprKind::Str(s) => {
                let (str_id, _) = self.intern_str(s);
                let dst = self.new_vreg();
                self.emit(Inst::ConstStrPtr { dst, str_id });
                dst
            }
            ExprKind::StrInterp(_) => {
                let (ptr, _) = self.lower_pair_expr(expr);
                ptr
            }
            ExprKind::Ident(name) => {
                let dst = self.new_vreg();
                if self.scopes.iter().rev().any(|s| s.contains_key(name)) {
                    let (slot, _) = self.lookup_var(name);
                    self.emit(Inst::LoadSlot { dst, slot });
                } else {
                    self.emit(Inst::FuncAddr {
                        dst,
                        name: name.clone(),
                    });
                }
                dst
            }
            ExprKind::Borrow { name, .. } => {
                let (slot, ty, is_indirect) = self.lookup_var_ext(name);
                let dst = self.new_vreg();
                match ty {
                    Type::Ref(_) | Type::Mut(_) => {
                        self.emit(Inst::LoadSlot { dst, slot });
                    }
                    _ if is_indirect => {
                        self.emit(Inst::LoadSlot { dst, slot });
                    }
                    _ => {
                        self.emit(Inst::AddrOfSlot { dst, slot });
                    }
                }
                dst
            }
            ExprKind::StructInit { name, fields, .. } => {
                let layout = self.structs.get(name).expect("sema validated").clone();
                let words = layout.size.div_ceil(8);
                let slot = self.new_slot(words as u32);
                let ptr = self.new_vreg();
                self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                for (fname, fexpr) in fields {
                    let (fty, off) = layout.field(fname).expect("sema validated");
                    let fty = fty.clone();
                    let val = self.lower_expr(fexpr);
                    self.emit_store_field(ptr, off as i32, val, &fty, Some(name));
                }
                ptr
            }
            ExprKind::Field { base, .. } => {
                let sname = match self.infer_expr_type(base) {
                    Type::Struct(s) => Some(s),
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Struct(s) => Some(s),
                        _ => None,
                    },
                    _ => None,
                };
                let (ptr, off, fty) = self.lower_field_addr(expr);
                let dst = self.new_vreg();
                self.emit_load_field(dst, ptr, off, &fty, sname.as_deref());
                dst
            }
            ExprKind::If {
                cond,
                then_expr,
                else_expr,
            } => {
                let result_slot = self.new_slot(1);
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
                let tv = self.lower_expr(then_expr);
                self.emit(Inst::StoreSlot {
                    slot: result_slot,
                    src: tv,
                });
                self.set_term(Terminator::Br(merge_bb));
                self.cur_bb = else_bb;
                let ev = self.lower_expr(else_expr);
                self.emit(Inst::StoreSlot {
                    slot: result_slot,
                    src: ev,
                });
                self.set_term(Terminator::Br(merge_bb));
                self.cur_bb = merge_bb;
                let dst = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst,
                    slot: result_slot,
                });
                dst
            }
            ExprKind::Unary { op, expr: inner } => {
                let is_float = self.infer_expr_type(inner).is_float();
                let src = self.lower_expr(inner);
                let dst = self.new_vreg();
                match op {
                    UnaryOp::Neg if is_float => self.emit(Inst::FNeg { dst, src }),
                    UnaryOp::Neg => self.emit(Inst::Neg { dst, src }),
                    UnaryOp::Not => self.emit(Inst::Not { dst, src }),
                }
                dst
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    let result_slot = self.new_slot(1);
                    let lv = self.lower_expr(lhs);
                    let rhs_bb = self.new_block();
                    let short_bb = self.new_block();
                    let merge_bb = self.new_block();

                    if matches!(op, BinaryOp::And) {
                        self.set_term(Terminator::CondBr {
                            cond: lv,
                            then_bb: rhs_bb,
                            else_bb: short_bb,
                        });
                        self.cur_bb = short_bb;
                        let f = self.new_vreg();
                        self.emit(Inst::ConstBool { dst: f, val: false });
                        self.emit(Inst::StoreSlot {
                            slot: result_slot,
                            src: f,
                        });
                        self.set_term(Terminator::Br(merge_bb));
                    } else {
                        self.set_term(Terminator::CondBr {
                            cond: lv,
                            then_bb: short_bb,
                            else_bb: rhs_bb,
                        });
                        self.cur_bb = short_bb;
                        let t = self.new_vreg();
                        self.emit(Inst::ConstBool { dst: t, val: true });
                        self.emit(Inst::StoreSlot {
                            slot: result_slot,
                            src: t,
                        });
                        self.set_term(Terminator::Br(merge_bb));
                    }

                    self.cur_bb = rhs_bb;
                    let rv = self.lower_expr(rhs);
                    self.emit(Inst::StoreSlot {
                        slot: result_slot,
                        src: rv,
                    });
                    self.set_term(Terminator::Br(merge_bb));

                    self.cur_bb = merge_bb;
                    let out = self.new_vreg();
                    self.emit(Inst::LoadSlot {
                        dst: out,
                        slot: result_slot,
                    });
                    return out;
                }

                if matches!(op, BinaryOp::Eq | BinaryOp::NotEq)
                    && self.infer_expr_type(lhs) == Type::Str
                {
                    let (a_ptr, a_len) = self.lower_pair_expr(lhs);
                    let (b_ptr, b_len) = self.lower_pair_expr(rhs);
                    let eq = self.new_vreg();
                    self.emit(Inst::StrEq {
                        dst: eq,
                        a_ptr,
                        a_len,
                        b_ptr,
                        b_len,
                    });
                    if matches!(op, BinaryOp::Eq) {
                        return eq;
                    }
                    let neq = self.new_vreg();
                    self.emit(Inst::Not { dst: neq, src: eq });
                    return neq;
                }

                let lhs_ty = self.infer_expr_type(lhs);
                let is_float = lhs_ty.is_float();
                let is_f32 = lhs_ty == Type::F32;
                let l = self.lower_expr(lhs);
                let r = self.lower_expr(rhs);
                let dst = self.new_vreg();
                let is_unsigned = lhs_ty.is_unsigned_int();
                let check = self.check_overflow && !is_unsigned;
                if is_float {
                    let is_arith = matches!(
                        op,
                        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div
                    );
                    match op {
                        BinaryOp::Add => self.emit(Inst::FAdd {
                            dst,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::Sub => self.emit(Inst::FSub {
                            dst,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::Mul => self.emit(Inst::FMul {
                            dst,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::Div => self.emit(Inst::FDiv {
                            dst,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::Eq => self.emit(Inst::FCmp {
                            dst,
                            op: CmpOp::Eq,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::NotEq => self.emit(Inst::FCmp {
                            dst,
                            op: CmpOp::NotEq,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::Lt => self.emit(Inst::FCmp {
                            dst,
                            op: CmpOp::Lt,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::LtEq => self.emit(Inst::FCmp {
                            dst,
                            op: CmpOp::LtEq,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::Gt => self.emit(Inst::FCmp {
                            dst,
                            op: CmpOp::Gt,
                            lhs: l,
                            rhs: r,
                        }),
                        BinaryOp::GtEq => self.emit(Inst::FCmp {
                            dst,
                            op: CmpOp::GtEq,
                            lhs: l,
                            rhs: r,
                        }),
                        _ => unreachable!(),
                    }
                    if is_f32 && is_arith {
                        let rounded = self.new_vreg();
                        self.emit(Inst::Cast {
                            dst: rounded,
                            kind: CastKind::RoundF32,
                            src: dst,
                        });
                        return rounded;
                    }
                    return dst;
                }
                match op {
                    BinaryOp::Add => self.emit(Inst::Add {
                        dst,
                        lhs: l,
                        rhs: r,
                        check_overflow: check,
                    }),
                    BinaryOp::Sub => self.emit(Inst::Sub {
                        dst,
                        lhs: l,
                        rhs: r,
                        check_overflow: check,
                    }),
                    BinaryOp::Mul => self.emit(Inst::Mul {
                        dst,
                        lhs: l,
                        rhs: r,
                        check_overflow: check,
                    }),
                    BinaryOp::Div => {
                        if is_unsigned {
                            self.emit(Inst::UDiv {
                                dst,
                                lhs: l,
                                rhs: r,
                            });
                        } else {
                            self.emit(Inst::Div {
                                dst,
                                lhs: l,
                                rhs: r,
                            });
                        }
                    }
                    BinaryOp::Rem => {
                        if is_unsigned {
                            self.emit(Inst::URem {
                                dst,
                                lhs: l,
                                rhs: r,
                            });
                        } else {
                            self.emit(Inst::Rem {
                                dst,
                                lhs: l,
                                rhs: r,
                            });
                        }
                    }
                    BinaryOp::BitAnd => self.emit(Inst::BitAnd {
                        dst,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::BitOr => self.emit(Inst::BitOr {
                        dst,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::BitXor => self.emit(Inst::BitXor {
                        dst,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::Shl => self.emit(Inst::Shl {
                        dst,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::Shr => {
                        let is_unsigned = self.infer_expr_type(lhs).is_unsigned_int();
                        if is_unsigned {
                            self.emit(Inst::UShr {
                                dst,
                                lhs: l,
                                rhs: r,
                            })
                        } else {
                            self.emit(Inst::Shr {
                                dst,
                                lhs: l,
                                rhs: r,
                            })
                        }
                    }
                    BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                        let cmp_op = match op {
                            BinaryOp::Eq => CmpOp::Eq,
                            BinaryOp::NotEq => CmpOp::NotEq,
                            BinaryOp::Lt => CmpOp::Lt,
                            BinaryOp::LtEq => CmpOp::LtEq,
                            BinaryOp::Gt => CmpOp::Gt,
                            BinaryOp::GtEq => CmpOp::GtEq,
                            _ => unreachable!(),
                        };
                        if is_unsigned {
                            self.emit(Inst::UCmp {
                                dst,
                                op: cmp_op,
                                lhs: l,
                                rhs: r,
                            });
                        } else {
                            self.emit(Inst::Cmp {
                                dst,
                                op: cmp_op,
                                lhs: l,
                                rhs: r,
                            });
                        }
                    }
                    BinaryOp::And | BinaryOp::Or => unreachable!(),
                }
                dst
            }
            ExprKind::VariantInit { .. } => {
                let (t, _) = self.lower_pair_expr(expr);
                t
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                // Built-in direct sys_write stdout (1) / stderr (2) (zero libc!)
                if matches!(
                    callee.as_str(),
                    "write_str" | "eprint_str" | "print" | "println" | "eprintln"
                ) {
                    let fd = if callee == "eprint_str" || callee == "eprintln" {
                        2
                    } else {
                        1
                    };
                    // Zero-allocation streaming for `print` / `println` (fd = 1) and `eprintln` (fd = 2).
                    if matches!(callee.as_str(), "print" | "println" | "eprintln") {
                        let emit_write_lit = |this: &mut Self, s: &str| -> VReg {
                            let (sid, slen) = this.intern_str(s);
                            let ptr = this.new_vreg();
                            this.emit(Inst::ConstStrPtr {
                                dst: ptr,
                                str_id: sid,
                            });
                            let len = this.new_vreg();
                            this.emit(Inst::ConstInt {
                                dst: len,
                                val: slen,
                            });
                            let d = this.new_vreg();
                            this.emit(Inst::WriteStr {
                                dst: d,
                                fd,
                                ptr,
                                len,
                            });
                            d
                        };
                        let emit_bool = |this: &mut Self, e: &Expr| -> VReg {
                            let cond = this.lower_expr(e);
                            let out_slot = this.new_slot(1);
                            let t_bb = this.new_block();
                            let f_bb = this.new_block();
                            let m_bb = this.new_block();
                            this.set_term(Terminator::CondBr {
                                cond,
                                then_bb: t_bb,
                                else_bb: f_bb,
                            });
                            this.cur_bb = t_bb;
                            let dt = emit_write_lit(this, "true");
                            this.emit(Inst::StoreSlot {
                                slot: out_slot,
                                src: dt,
                            });
                            this.set_term(Terminator::Br(m_bb));
                            this.cur_bb = f_bb;
                            let df = emit_write_lit(this, "false");
                            this.emit(Inst::StoreSlot {
                                slot: out_slot,
                                src: df,
                            });
                            this.set_term(Terminator::Br(m_bb));
                            this.cur_bb = m_bb;
                            let res = this.new_vreg();
                            this.emit(Inst::LoadSlot {
                                dst: res,
                                slot: out_slot,
                            });
                            res
                        };
                        let mut acc: Option<VReg> = None;
                        let mut add_acc = |this: &mut Self, d: VReg| {
                            acc = Some(match acc {
                                None => d,
                                Some(prev) => {
                                    let sum = this.new_vreg();
                                    this.emit(Inst::Add {
                                        dst: sum,
                                        lhs: prev,
                                        rhs: d,
                                        check_overflow: false,
                                    });
                                    sum
                                }
                            });
                        };
                        if let ExprKind::StrInterp(parts) = &args[0].kind {
                            for part in parts {
                                match part {
                                    StrPart::Lit(s) if !s.is_empty() => {
                                        let d = emit_write_lit(self, s);
                                        add_acc(self, d);
                                    }
                                    StrPart::Lit(_) => {}
                                    StrPart::Expr(e) => match self.infer_expr_type(e) {
                                        Type::Str => {
                                            let (ptr, len) = self.lower_pair_expr(e);
                                            let d = self.new_vreg();
                                            self.emit(Inst::WriteStr {
                                                dst: d,
                                                fd,
                                                ptr,
                                                len,
                                            });
                                            add_acc(self, d);
                                        }
                                        Type::Bool => {
                                            let d = emit_bool(self, e);
                                            add_acc(self, d);
                                        }
                                        _ => {
                                            let v = self.lower_expr(e);
                                            let d = self.new_vreg();
                                            self.emit(Inst::PrintI64 { dst: d, val: v, fd });
                                            add_acc(self, d);
                                        }
                                    },
                                }
                            }
                            if callee == "println" || callee == "eprintln" {
                                let d = emit_write_lit(self, "\n");
                                add_acc(self, d);
                            }
                            return acc.unwrap_or_else(|| {
                                let z = self.new_vreg();
                                self.emit(Inst::ConstInt { dst: z, val: 0 });
                                z
                            });
                        }
                        let arg_ty = self.infer_expr_type(&args[0]);
                        if arg_ty != Type::Str {
                            let d = if arg_ty == Type::Bool {
                                emit_bool(self, &args[0])
                            } else {
                                let v = self.lower_expr(&args[0]);
                                let d = self.new_vreg();
                                self.emit(Inst::PrintI64 { dst: d, val: v, fd });
                                d
                            };
                            if callee == "println" || callee == "eprintln" {
                                let nl = emit_write_lit(self, "\n");
                                let total = self.new_vreg();
                                self.emit(Inst::Add {
                                    dst: total,
                                    lhs: d,
                                    rhs: nl,
                                    check_overflow: false,
                                });
                                return total;
                            }
                            return d;
                        }
                    }
                    let (ptr, len) = self.lower_pair_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::WriteStr { dst, fd, ptr, len });
                    if callee == "println" || callee == "eprintln" {
                        let (nl_id, nl_len_val) = self.intern_str("\n");
                        let nl_ptr = self.new_vreg();
                        self.emit(Inst::ConstStrPtr {
                            dst: nl_ptr,
                            str_id: nl_id,
                        });
                        let nl_len = self.new_vreg();
                        self.emit(Inst::ConstInt {
                            dst: nl_len,
                            val: nl_len_val,
                        });
                        let nl_dst = self.new_vreg();
                        self.emit(Inst::WriteStr {
                            dst: nl_dst,
                            fd,
                            ptr: nl_ptr,
                            len: nl_len,
                        });
                        let total = self.new_vreg();
                        self.emit(Inst::Add {
                            dst: total,
                            lhs: dst,
                            rhs: nl_dst,
                            check_overflow: false,
                        });
                        return total;
                    }
                    return dst;
                }
                if callee == "str_len" {
                    let (_, len) = self.lower_pair_expr(&args[0]);
                    return len;
                }
                if callee == "str_eq" {
                    let (a_ptr, a_len) = self.lower_pair_expr(&args[0]);
                    let (b_ptr, b_len) = self.lower_pair_expr(&args[1]);
                    let dst = self.new_vreg();
                    self.emit(Inst::StrEq {
                        dst,
                        a_ptr,
                        a_len,
                        b_ptr,
                        b_len,
                    });
                    return dst;
                }
                if callee == "str_byte_at" {
                    let (ptr, len) = self.lower_pair_expr(&args[0]);
                    let idx = self.lower_expr(&args[1]);
                    let dst = self.new_vreg();
                    self.emit(Inst::StrByteAt { dst, ptr, len, idx });
                    return dst;
                }
                if callee == "str_raw_ptr" {
                    let (ptr, _len) = self.lower_pair_expr(&args[0]);
                    return ptr;
                }
                if callee == "ptr_read_u8" {
                    let ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::PtrReadU8 { dst, ptr });
                    return dst;
                }
                if callee == "volatile_read_u8" {
                    let ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::VolatileLoad {
                        dst,
                        ptr,
                        width: 1,
                    });
                    return dst;
                }
                if callee == "ptr_write_u8" {
                    let ptr = self.lower_expr(&args[0]);
                    let src = self.lower_expr(&args[1]);
                    self.emit(Inst::StoreMemN {
                        ptr,
                        offset: 0,
                        src,
                        width: 1,
                        is_f32: false,
                    });
                    let dst = self.new_vreg();
                    self.emit(Inst::ConstInt { dst, val: 0 });
                    return dst;
                }
                if callee == "volatile_write_u8" {
                    let ptr = self.lower_expr(&args[0]);
                    let src = self.lower_expr(&args[1]);
                    self.emit(Inst::VolatileStore {
                        ptr,
                        src,
                        width: 1,
                    });
                    let dst = self.new_vreg();
                    self.emit(Inst::ConstInt { dst, val: 0 });
                    return dst;
                }
                if callee == "ptr_read_u32" {
                    let ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::LoadMemN {
                        dst,
                        ptr,
                        offset: 0,
                        width: 4,
                        signed: false,
                        is_f32: false,
                    });
                    return dst;
                }
                if callee == "volatile_read_u32" {
                    let ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::VolatileLoad {
                        dst,
                        ptr,
                        width: 4,
                    });
                    return dst;
                }
                if callee == "ptr_write_u32" {
                    let ptr = self.lower_expr(&args[0]);
                    let src = self.lower_expr(&args[1]);
                    self.emit(Inst::StoreMemN {
                        ptr,
                        offset: 0,
                        src,
                        width: 4,
                        is_f32: false,
                    });
                    let dst = self.new_vreg();
                    self.emit(Inst::ConstInt { dst, val: 0 });
                    return dst;
                }
                if callee == "volatile_write_u32" {
                    let ptr = self.lower_expr(&args[0]);
                    let src = self.lower_expr(&args[1]);
                    self.emit(Inst::VolatileStore {
                        ptr,
                        src,
                        width: 4,
                    });
                    let dst = self.new_vreg();
                    self.emit(Inst::ConstInt { dst, val: 0 });
                    return dst;
                }
                if callee == "ptr_read_i64" {
                    let ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::LoadMem {
                        dst,
                        ptr,
                        offset: 0,
                    });
                    return dst;
                }
                if callee == "volatile_read_u64" {
                    let ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::VolatileLoad {
                        dst,
                        ptr,
                        width: 8,
                    });
                    return dst;
                }
                if callee == "ptr_write_i64" {
                    let ptr = self.lower_expr(&args[0]);
                    let src = self.lower_expr(&args[1]);
                    self.emit(Inst::StoreMem {
                        ptr,
                        offset: 0,
                        src,
                    });
                    let dst = self.new_vreg();
                    self.emit(Inst::ConstInt { dst, val: 0 });
                    return dst;
                }
                if callee == "volatile_write_u64" {
                    let ptr = self.lower_expr(&args[0]);
                    let src = self.lower_expr(&args[1]);
                    self.emit(Inst::VolatileStore {
                        ptr,
                        src,
                        width: 8,
                    });
                    let dst = self.new_vreg();
                    self.emit(Inst::ConstInt { dst, val: 0 });
                    return dst;
                }
                if callee == "argc" {
                    let dst = self.new_vreg();
                    self.emit(Inst::Argc { dst });
                    return dst;
                }
                if callee == "sys_time_ns" {
                    let dst = self.new_vreg();
                    self.emit(Inst::SysTimeNs { dst });
                    return dst;
                }
                if callee == "sys_time_wall_ms" {
                    let dst = self.new_vreg();
                    self.emit(Inst::SysTimeWallMs { dst });
                    return dst;
                }
                if callee == "f64_to_bits" || callee == "bits_to_f64" {
                    let src = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::Cast {
                        dst,
                        kind: CastKind::Identity,
                        src,
                    });
                    return dst;
                }
                if callee == "sys_trap_stop" {
                    let dst = self.new_vreg();
                    self.emit(Inst::SysTrapStop { dst });
                    return dst;
                }
                if callee == "sys_stop_flag" {
                    let dst = self.new_vreg();
                    self.emit(Inst::SysStopFlag { dst });
                    return dst;
                }
                if callee == "sys_getrandom" {
                    let dst = self.new_vreg();
                    self.emit(Inst::SysGetRandom { dst });
                    return dst;
                }
                if callee == "sys_sleep_ms" {
                    let ms = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::SysSleepMs { dst, ms });
                    return dst;
                }
                if callee == "sys_atomic_load" {
                    let ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::SysAtomicLoad { dst, ptr });
                    return dst;
                }
                if callee == "sys_atomic_add" {
                    let ptr = self.lower_expr(&args[0]);
                    let delta = self.lower_expr(&args[1]);
                    let dst = self.new_vreg();
                    self.emit(Inst::SysAtomicAdd { dst, ptr, delta });
                    return dst;
                }
                if callee == "sys_atomic_cas" {
                    let ptr = self.lower_expr(&args[0]);
                    let expected = self.lower_expr(&args[1]);
                    let desired = self.lower_expr(&args[2]);
                    let dst = self.new_vreg();
                    self.emit(Inst::SysAtomicCas {
                        dst,
                        ptr,
                        expected,
                        desired,
                    });
                    return dst;
                }
                if callee == "sys_atomic_free" {
                    let ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::SysAtomicFree { dst, ptr });
                    return dst;
                }
                if callee == "print_i64" {
                    let val = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::PrintI64 { dst, val, fd: 1 });
                    return dst;
                }
                if callee == "exit" {
                    let code = self.lower_expr(&args[0]);
                    self.emit(Inst::Exit { code });
                    let dummy = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: dummy, val: 0 });
                    return dummy;
                }
                if callee == "sys_close" {
                    let fd = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::SysClose { dst, fd });
                    return dst;
                }

                if callee == "unwrap_or" {
                    let (tag, val) = self.lower_pair_expr(&args[0]);
                    let def_v = self.lower_expr(&args[1]);
                    let res_slot = self.new_slot(1);
                    let ok_bb = self.new_block();
                    let def_bb = self.new_block();
                    let merge_bb = self.new_block();
                    self.set_term(Terminator::CondBr {
                        cond: tag,
                        then_bb: ok_bb,
                        else_bb: def_bb,
                    });
                    self.cur_bb = ok_bb;
                    self.emit(Inst::StoreSlot {
                        slot: res_slot,
                        src: val,
                    });
                    self.set_term(Terminator::Br(merge_bb));
                    self.cur_bb = def_bb;
                    self.emit(Inst::StoreSlot {
                        slot: res_slot,
                        src: def_v,
                    });
                    self.set_term(Terminator::Br(merge_bb));
                    self.cur_bb = merge_bb;
                    let out = self.new_vreg();
                    self.emit(Inst::LoadSlot {
                        dst: out,
                        slot: res_slot,
                    });
                    return out;
                }
                if callee == "is_ok" || callee == "is_some" {
                    let arg_ty = self.infer_pair_type(&args[0]);
                    if arg_ty.is_sret_ty() {
                        let words = self.option_result_words(&arg_ty);
                        let slot = self.new_slot(words);
                        let ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        self.lower_sret_into(ptr, &args[0], &arg_ty);
                        let tag = self.new_vreg();
                        self.emit(Inst::LoadMem {
                            dst: tag,
                            ptr,
                            offset: 0,
                        });
                        return tag;
                    }
                    if arg_ty.is_triple_ty() {
                        let (tag, _, _) = self.lower_triple_expr(&args[0]);
                        return tag;
                    }
                    let (tag, _) = self.lower_pair_expr(&args[0]);
                    return tag;
                }

                if let Some(v) = self.lower_collection_builtin(callee, type_args, args) {
                    return v;
                }

                // Built-in region bump allocation: arena_new(region, Struct { ... })
                if callee == "arena_new" {
                    let rname = match &args[0].kind {
                        ExprKind::Ident(n) => n.clone(),
                        _ => unreachable!(),
                    };
                    let state_slot = self.lookup_region_slot(&rname);
                    let (sname, fields) = match &args[1].kind {
                        ExprKind::StructInit { name, fields, .. } => (name.clone(), fields),
                        _ => unreachable!(),
                    };
                    let layout = self.structs.get(&sname).expect("sema validated").clone();
                    let aligned_size = ((layout.size + 7) & !7) as i32;
                    let ptr = self.new_vreg();
                    self.emit(Inst::RegionAlloc {
                        dst: ptr,
                        state_slot,
                        size: aligned_size,
                    });
                    for (fname, fexpr) in fields {
                        let (fty, off) = layout.field(fname).expect("sema validated");
                        let fty = fty.clone();
                        let val = self.lower_expr(fexpr);
                        self.emit_store_field(ptr, off as i32, val, &fty, Some(&sname));
                    }
                    return ptr;
                }

                if let Some(binding) = self
                    .scopes
                    .iter()
                    .rev()
                    .find_map(|s| s.get(callee))
                    .cloned()
                    && let Type::Fn(params, ret_ast) = binding.ty
                {
                    let callee_ptr = self.new_vreg();
                    self.emit(Inst::LoadSlot {
                        dst: callee_ptr,
                        slot: binding.slot,
                    });
                    let mut arg_regs = Vec::with_capacity(args.len());
                    for (i, a) in args.iter().enumerate() {
                        if matches!(
                            params.get(i),
                            Some(
                                Type::Enum(_)
                                    | Type::Option(_)
                                    | Type::Result(_, _)
                                    | Type::Str
                                    | Type::Slice(_)
                            )
                        ) {
                            let (t, v) = self.lower_pair_expr(a);
                            arg_regs.push(t);
                            arg_regs.push(v);
                        } else {
                            arg_regs.push(self.lower_expr(a));
                        }
                    }
                    return if *ret_ast == Type::Unit {
                        self.emit(Inst::CallIndirect {
                            dst: None,
                            callee_ptr,
                            args: arg_regs,
                        });
                        let dummy = self.new_vreg();
                        self.emit(Inst::ConstInt { dst: dummy, val: 0 });
                        dummy
                    } else {
                        let dst = self.new_vreg();
                        self.emit(Inst::CallIndirect {
                            dst: Some(dst),
                            callee_ptr,
                            args: arg_regs,
                        });
                        dst
                    };
                }

                let (resolved_callee, is_method_call) = self.resolve_call_target(callee, args);
                let callee = &resolved_callee;
                let arg_regs = self.lower_call_args(callee, args, is_method_call);
                let ret_ty = *self.func_ret_tys.get(callee).unwrap_or(&IrType::Void);
                if ret_ty == IrType::Void {
                    self.emit(Inst::Call {
                        dst: None,
                        callee: callee.clone(),
                        args: arg_regs,
                    });
                    let dummy = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: dummy, val: 0 });
                    dummy
                } else {
                    let dst = self.new_vreg();
                    self.emit(Inst::Call {
                        dst: Some(dst),
                        callee: callee.clone(),
                        args: arg_regs,
                    });
                    dst
                }
            }
            ExprKind::Closure { .. } => unreachable!("closures are expanded before IR lowering"),
            ExprKind::Try(inner) => {
                let (tag, val) = self.lower_pair_expr(inner);
                let ok_bb = self.new_block();
                let err_bb = self.new_block();
                self.set_term(Terminator::CondBr {
                    cond: tag,
                    then_bb: ok_bb,
                    else_bb: err_bb,
                });
                self.cur_bb = err_bb;
                let has_defers = self.defers.iter().any(|d| !d.is_empty());
                let (tag, val) = if has_defers {
                    let ts = self.new_slot(1);
                    let vs = self.new_slot(1);
                    self.emit(Inst::StoreSlot { slot: ts, src: tag });
                    self.emit(Inst::StoreSlot { slot: vs, src: val });
                    self.run_defers_from(0);
                    let t2 = self.new_vreg();
                    let v2 = self.new_vreg();
                    self.emit(Inst::LoadSlot { dst: t2, slot: ts });
                    self.emit(Inst::LoadSlot { dst: v2, slot: vs });
                    (t2, v2)
                } else {
                    (tag, val)
                };
                let active: Vec<SlotId> = self.regions.iter().rev().map(|r| r.state_slot).collect();
                for state_slot in active {
                    self.emit(Inst::RegionExit { state_slot });
                }
                self.set_term(Terminator::Ret2(tag, val));
                self.cur_bb = ok_bb;
                val
            }
            ExprKind::Cast {
                expr: inner,
                target,
            } => {
                let src_ty = self.infer_expr_type(inner);
                let src = self.lower_expr(inner);
                let dst = self.new_vreg();
                let narrow_kind = match target {
                    Type::U8 => Some(CastKind::TruncU8),
                    Type::I8 => Some(CastKind::SignI8),
                    Type::U16 => Some(CastKind::TruncU16),
                    Type::I16 => Some(CastKind::SignI16),
                    Type::U32 => Some(CastKind::TruncU32),
                    Type::I32 => Some(CastKind::SignI32),
                    _ => None,
                };
                if src_ty.is_float() && target.is_int() {
                    self.emit(Inst::Cast {
                        dst,
                        kind: CastKind::F64ToInt,
                        src,
                    });
                    if let Some(nk) = narrow_kind {
                        let narrowed = self.new_vreg();
                        self.emit(Inst::Cast {
                            dst: narrowed,
                            kind: nk,
                            src: dst,
                        });
                        narrowed
                    } else {
                        dst
                    }
                } else if *target == Type::F32 && (src_ty.is_int() || src_ty == Type::Bool) {
                    self.emit(Inst::Cast {
                        dst,
                        kind: CastKind::IntToF64,
                        src,
                    });
                    let rounded = self.new_vreg();
                    self.emit(Inst::Cast {
                        dst: rounded,
                        kind: CastKind::RoundF32,
                        src: dst,
                    });
                    rounded
                } else {
                    let kind = match (&src_ty, target) {
                        (s, Type::F64) if s.is_int() || *s == Type::Bool => CastKind::IntToF64,
                        (_, Type::F32) => CastKind::RoundF32,
                        _ => narrow_kind.unwrap_or(CastKind::Identity),
                    };
                    self.emit(Inst::Cast { dst, kind, src });
                    dst
                }
            }
        }
    }

    pub(super) fn resolve_call_target(&self, callee: &str, args: &[Expr]) -> (String, bool) {
        if !self.func_param_tys.contains_key(callee)
            && let Some(a0) = args.first()
        {
            let recv_ty = self.infer_expr_type(a0);
            if let Some(tname) = recv_ty.method_type_name() {
                let mangled = format!("{}__{}", tname, callee);
                if self.func_param_tys.contains_key(&mangled) {
                    return (mangled, true);
                }
            }
        }
        (callee.to_string(), false)
    }

    pub(super) fn lower_call_args(
        &mut self,
        callee: &str,
        args: &[Expr],
        is_method_call: bool,
    ) -> Vec<VReg> {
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
                    Type::Enum(_)
                        | Type::Option(_)
                        | Type::Result(_, _)
                        | Type::Str
                        | Type::Slice(_)
                ) {
                    let (t, v) = self.lower_pair_expr(a);
                    arg_regs.push(t);
                    arg_regs.push(v);
                } else if (matches!(pt, Type::Ref(_) | Type::Struct(_))
                    || (is_method_call && i == 0 && matches!(pt, Type::Mut(_))))
                    && let ExprKind::Ident(name) = &a.kind
                {
                    let (slot, ty, is_indirect) = self.lookup_var_ext(name);
                    let dst = self.new_vreg();
                    match ty {
                        Type::Ref(_) | Type::Mut(_) => {
                            self.emit(Inst::LoadSlot { dst, slot });
                        }
                        _ if is_indirect => {
                            self.emit(Inst::LoadSlot { dst, slot });
                        }
                        _ => {
                            self.emit(Inst::AddrOfSlot { dst, slot });
                        }
                    }
                    arg_regs.push(dst);
                } else {
                    arg_regs.push(self.lower_expr(a));
                }
            } else {
                arg_regs.push(self.lower_expr(a));
            }
        }
        arg_regs
    }
}
