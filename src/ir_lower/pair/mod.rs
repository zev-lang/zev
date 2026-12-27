mod builtins;
mod sret_triple;

use crate::ast::*;
use crate::ir::*;

use super::FuncLowerer;

impl<'a> FuncLowerer<'a> {
    pub(super) fn infer_pair_type(&self, expr: &Expr) -> Type {
        match &expr.kind {
            ExprKind::If { then_expr, .. } => self.infer_pair_type(then_expr),
            ExprKind::Str(_) => Type::Str,
            ExprKind::VariantInit { enum_name, .. } => Type::Enum(enum_name.clone()),
            ExprKind::Ident(name) if name == "None" => {
                Type::Option(Box::new(Type::TypeParam("_".to_string())))
            }
            ExprKind::Ident(name) => self.lookup_var(name).1,
            ExprKind::Call { callee, .. }
                if crate::builtins::return_type(callee).is_some() =>
            {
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
            Type::Struct(_) => self.payload_words(ty),
            _ => 1,
        }
    }

    /// Lower an `Option[Struct]` / `Result[Struct, E]` / `Result[T, Struct]` expression into a
    /// Lower an Option[i64] or Result[i64, i64] expression to `(tag_vreg, payload_vreg)`.
    /// tag = 1 for Some/Ok, tag = 0 for None/Err.
    pub(super) fn lower_pair_expr(&mut self, expr: &Expr) -> (VReg, VReg) {
        match &expr.kind {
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
            ExprKind::Call { callee, args, .. } => {
                if let Some(pair) = self.lower_pair_builtin(expr) {
                    return pair;
                }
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
