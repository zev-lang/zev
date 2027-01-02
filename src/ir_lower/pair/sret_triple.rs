use crate::ast::*;
use crate::ir::*;

use super::FuncLowerer;

impl<'a> FuncLowerer<'a> {
    pub(in crate::ir_lower) fn lower_sret_into(&mut self, dst_ptr: VReg, expr: &Expr, ty: &Type) {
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
            ExprKind::StructInit { name, fields, .. } => {
                let layout = self.structs.get(name).expect("sema validated").clone();
                for (fname, fexpr) in fields {
                    let off = layout.field(fname).expect("sema validated").1;
                    let val = self.lower_expr(fexpr);
                    self.emit(Inst::StoreMem {
                        ptr: dst_ptr,
                        offset: off as i32,
                        src: val,
                    });
                }
            }
            ExprKind::Ident(name) => {
                let (slot, _, is_indirect) = self.lookup_var_ext(name);
                let src_ptr = self.new_vreg();
                if is_indirect {
                    self.emit(Inst::LoadSlot { dst: src_ptr, slot });
                } else {
                    self.emit(Inst::AddrOfSlot { dst: src_ptr, slot });
                }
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
                            Type::Enum(_)
                                | Type::Option(_)
                                | Type::Result(_, _)
                                | Type::Str
                                | Type::Slice(_)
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
    pub(in crate::ir_lower) fn lower_triple_expr(&mut self, expr: &Expr) -> (VReg, VReg, VReg) {
        match &expr.kind {
            ExprKind::Try(inner) => {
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
                (tag, w1, w2)
            }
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
                if matches!(arg_ty, Type::Str | Type::Enum(_)) {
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
                if matches!(arg_ty, Type::Str | Type::Enum(_)) {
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
                            Type::Enum(_)
                                | Type::Option(_)
                                | Type::Result(_, _)
                                | Type::Str
                                | Type::Slice(_)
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
}
