use crate::ast::*;
use crate::ir::*;

use super::{ActiveRegion, FuncLowerer, LoopTargets};

impl<'a> FuncLowerer<'a> {
    pub(super) fn infer_expr_type(&self, expr: &Expr) -> Type {
        match &expr.kind {
            ExprKind::Int(_) => Type::I64,
            ExprKind::FloatBits(_) => Type::F64,
            ExprKind::Bool(_) => Type::Bool,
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
            ExprKind::Borrow { mutable, name } => {
                let inner = match self.lookup_var(name).1 {
                    Type::Ref(t) | Type::Mut(t) => *t,
                    other => other,
                };
                if *mutable {
                    Type::Mut(Box::new(inner))
                } else {
                    Type::Ref(Box::new(inner))
                }
            }
            ExprKind::StructInit { name, .. } => Type::Struct(name.clone()),
            ExprKind::Field { base, field } => {
                let bt = self.infer_expr_type(base);
                let sname = match bt {
                    Type::Struct(s) => s,
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Struct(s) => s,
                        _ => unreachable!(),
                    },
                    _ => unreachable!(),
                };
                self.structs
                    .get(&sname)
                    .and_then(|l| l.field(field))
                    .map(|(t, _)| t.clone())
                    .expect("sema validated")
            }
            ExprKind::Unary { op, expr } => match op {
                UnaryOp::Neg => self.infer_expr_type(expr),
                UnaryOp::Not => Type::Bool,
            },
            ExprKind::Binary { op, lhs, .. } => match op {
                BinaryOp::Add
                | BinaryOp::Sub
                | BinaryOp::Mul
                | BinaryOp::Div
                | BinaryOp::Rem
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr => self.infer_expr_type(lhs),
                _ => Type::Bool,
            },
            ExprKind::If { then_expr, .. } => self.infer_expr_type(then_expr),
            ExprKind::Closure { .. } => unreachable!("closures are expanded before IR lowering"),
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
            ExprKind::Try(inner) => match self.infer_expr_type(inner) {
                Type::Option(t) => *t,
                Type::Result(t, _) => *t,
                _ => Type::I64,
            },
            ExprKind::Cast { target, .. } => target.clone(),
            ExprKind::Call { callee, args, .. } if callee == "unwrap_or" => {
                if let Some(a1) = args.get(1) {
                    self.infer_expr_type(a1)
                } else {
                    Type::I64
                }
            }
            ExprKind::Call { callee, .. } if callee == "is_ok" || callee == "is_some" => Type::Bool,
            ExprKind::Call {
                callee,
                type_args,
                args,
            } if callee == "vec_new" || callee == "vec_filled" || callee == "vec_from" => {
                let elem = type_args
                    .first()
                    .map(|t| super::norm_enum_ty(t, self.enums))
                    .unwrap_or(Type::I64);
                Type::Vec(Box::new(elem))
            }
            ExprKind::Call { callee, args, .. }
                if callee == "vec_get"
                    || callee == "vec_pop"
                    || (callee == "pop"
                        && !self.func_param_tys.contains_key("pop")
                        && !args.is_empty()) =>
            {
                match self.infer_expr_type(&args[0]) {
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Vec(elem) | Type::Slice(elem) => *elem,
                        _ => Type::I64,
                    },
                    Type::Vec(elem) | Type::Slice(elem) => *elem,
                    _ => Type::I64,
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
                        Type::Str => Type::Str,
                        _ => Type::I64,
                    },
                    Type::Vec(elem) | Type::Slice(elem) => Type::Slice(elem),
                    Type::Str => Type::Str,
                    _ => Type::I64,
                }
            }
            ExprKind::Call { callee, args, .. }
                if callee == "as_str"
                    && !self.func_param_tys.contains_key("as_str")
                    && args.len() == 1 =>
            {
                Type::Str
            }
            ExprKind::Call { callee, args, .. }
                if callee == "is_empty"
                    && !self.func_param_tys.contains_key("is_empty")
                    && args.len() == 1
                    && matches!(
                        self.infer_expr_type(&args[0]),
                        Type::Vec(_) | Type::Str | Type::Slice(_) | Type::Ref(_) | Type::Mut(_)
                    ) =>
            {
                Type::Bool
            }
            ExprKind::Call { callee, args, .. }
                if callee == "vec_push"
                    || callee == "vec_set"
                    || (matches!(callee.as_str(), "push" | "clear")
                        && !self.func_param_tys.contains_key(callee)
                        && !args.is_empty()
                        && matches!(
                            self.infer_expr_type(&args[0]),
                            Type::Vec(_) | Type::Ref(_) | Type::Mut(_)
                        )) =>
            {
                Type::Unit
            }
            ExprKind::Call { callee, args, .. }
                if matches!(callee.as_str(), "len" | "cap")
                    && !self.func_param_tys.contains_key(callee)
                    && !args.is_empty()
                    && matches!(
                        self.infer_expr_type(&args[0]),
                        Type::Vec(_)
                            | Type::StrBuf
                            | Type::Str
                            | Type::Slice(_)
                            | Type::Ref(_)
                            | Type::Mut(_)
                    ) =>
            {
                Type::I64
            }
            ExprKind::Call { callee, args, .. }
                if callee == "as_str"
                    && !self.func_param_tys.contains_key("as_str")
                    && args.len() == 1 =>
            {
                Type::Str
            }
            ExprKind::Call { callee, args, .. }
                if matches!(callee.as_str(), "push_str" | "push_byte")
                    && !self.func_param_tys.contains_key(callee)
                    && args.len() == 2 =>
            {
                Type::Unit
            }
            ExprKind::Call { callee, args, .. } if callee == "arena_new" => {
                if let ExprKind::StructInit { name, .. } = &args[1].kind {
                    Type::Struct(name.clone())
                } else {
                    unreachable!()
                }
            }
            ExprKind::Call { callee, args, .. } => {
                let (resolved, _) = self.resolve_call_target(callee, args);
                self.func_ast_ret_tys
                    .get(&resolved)
                    .cloned()
                    .or_else(|| {
                        self.scopes
                            .iter()
                            .rev()
                            .find_map(|s| s.get(callee))
                            .and_then(|b| match &b.ty {
                                Type::Fn(_, ret) => Some((**ret).clone()),
                                _ => None,
                            })
                    })
                    .unwrap_or(Type::I64)
            }
        }
    }

    pub(super) fn emit_try_err_return(&mut self, tag: VReg, err_w1: VReg, err_w2: Option<VReg>) {
        let has_defers = self.defers.iter().any(|d| !d.is_empty());
        if self.ret_ty.is_sret_ty() || matches!(self.ret_ty, Type::Struct(_)) {
            let (tag, err_w1) = if has_defers {
                let ts = self.new_slot(1);
                let ws = self.new_slot(1);
                self.emit(Inst::StoreSlot { slot: ts, src: tag });
                self.emit(Inst::StoreSlot {
                    slot: ws,
                    src: err_w1,
                });
                self.run_defers_from(0);
                let t2 = self.new_vreg();
                let w2 = self.new_vreg();
                self.emit(Inst::LoadSlot { dst: t2, slot: ts });
                self.emit(Inst::LoadSlot { dst: w2, slot: ws });
                (t2, w2)
            } else {
                (tag, err_w1)
            };
            let sret_slot = self.sret_slot.expect("sret hidden param");
            let dst_ptr = self.new_vreg();
            self.emit(Inst::LoadSlot {
                dst: dst_ptr,
                slot: sret_slot,
            });
            self.emit(Inst::StoreMem {
                ptr: dst_ptr,
                offset: 0,
                src: tag,
            });
            self.emit(Inst::StoreMem {
                ptr: dst_ptr,
                offset: 8,
                src: err_w1,
            });
            let active: Vec<SlotId> = self.regions.iter().rev().map(|r| r.state_slot).collect();
            for state_slot in active {
                self.emit(Inst::RegionExit { state_slot });
            }
            self.set_term(Terminator::Ret(None));
            return;
        }
        if self.ret_ty.is_triple_ty() {
            let w2 = match err_w2 {
                Some(v) => v,
                None => {
                    let z = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: z, val: 0 });
                    z
                }
            };
            let (tag, err_w1, w2) = if has_defers {
                let ts = self.new_slot(1);
                let w1s = self.new_slot(1);
                let w2s = self.new_slot(1);
                self.emit(Inst::StoreSlot { slot: ts, src: tag });
                self.emit(Inst::StoreSlot {
                    slot: w1s,
                    src: err_w1,
                });
                self.emit(Inst::StoreSlot { slot: w2s, src: w2 });
                self.run_defers_from(0);
                let t2 = self.new_vreg();
                let a2 = self.new_vreg();
                let b2 = self.new_vreg();
                self.emit(Inst::LoadSlot { dst: t2, slot: ts });
                self.emit(Inst::LoadSlot { dst: a2, slot: w1s });
                self.emit(Inst::LoadSlot { dst: b2, slot: w2s });
                (t2, a2, b2)
            } else {
                (tag, err_w1, w2)
            };
            let active: Vec<SlotId> = self.regions.iter().rev().map(|r| r.state_slot).collect();
            for state_slot in active {
                self.emit(Inst::RegionExit { state_slot });
            }
            self.set_term(Terminator::Ret3(tag, err_w1, w2));
            return;
        }
        let (tag, err_w1) = if has_defers {
            let ts = self.new_slot(1);
            let vs = self.new_slot(1);
            self.emit(Inst::StoreSlot { slot: ts, src: tag });
            self.emit(Inst::StoreSlot {
                slot: vs,
                src: err_w1,
            });
            self.run_defers_from(0);
            let t2 = self.new_vreg();
            let v2 = self.new_vreg();
            self.emit(Inst::LoadSlot { dst: t2, slot: ts });
            self.emit(Inst::LoadSlot { dst: v2, slot: vs });
            (t2, v2)
        } else {
            (tag, err_w1)
        };
        let active: Vec<SlotId> = self.regions.iter().rev().map(|r| r.state_slot).collect();
        for state_slot in active {
            self.emit(Inst::RegionExit { state_slot });
        }
        self.set_term(Terminator::Ret2(tag, err_w1));
    }

    pub(super) fn lower_stmt(&mut self, stmt: &Stmt) {
        let stmt_span = match stmt {
            Stmt::Let { span, .. }
            | Stmt::Assign { span, .. }
            | Stmt::If { span, .. }
            | Stmt::While { span, .. }
            | Stmt::ForRange { span, .. }
            | Stmt::Match { span, .. }
            | Stmt::Region { span, .. }
            | Stmt::Unsafe { span, .. }
            | Stmt::Defer { span, .. }
            | Stmt::Return { span, .. }
            | Stmt::Break { span }
            | Stmt::Continue { span }
            | Stmt::Expr { span, .. } => *span,
        };
        self.set_stmt_line(stmt_span);
        match stmt {
            Stmt::Let { name, init, ty, .. } => {
                if let ExprKind::Try(inner) = &init.kind
                    && {
                        let inner_ty = self.infer_pair_type(inner);
                        inner_ty.is_triple_ty() || inner_ty.is_sret_ty()
                    }
                {
                    let inner_ty = self.infer_pair_type(inner);
                    let ok_ty = match &inner_ty {
                        Type::Option(t) => (**t).clone(),
                        Type::Result(t, _) => (**t).clone(),
                        _ => unreachable!(),
                    };
                    if inner_ty.is_triple_ty() {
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
                        let slot = self.new_slot(2);
                        let ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 0,
                            src: w1,
                        });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 8,
                            src: w2,
                        });
                        self.define_var(name.clone(), slot, ok_ty);
                    } else {
                        let total_words = self.option_result_words(&inner_ty);
                        let tmp_slot = self.new_slot(total_words);
                        let src_ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot {
                            dst: src_ptr,
                            slot: tmp_slot,
                        });
                        self.lower_sret_into(src_ptr, inner, &inner_ty);
                        let tag = self.new_vreg();
                        self.emit(Inst::LoadMem {
                            dst: tag,
                            ptr: src_ptr,
                            offset: 0,
                        });
                        let ok_bb = self.new_block();
                        let err_bb = self.new_block();
                        self.set_term(Terminator::CondBr {
                            cond: tag,
                            then_bb: ok_bb,
                            else_bb: err_bb,
                        });
                        self.cur_bb = err_bb;
                        let err_val = self.new_vreg();
                        self.emit(Inst::LoadMem {
                            dst: err_val,
                            ptr: src_ptr,
                            offset: 8,
                        });
                        self.emit_try_err_return(tag, err_val, None);
                        self.cur_bb = ok_bb;
                        let payload_words = total_words.saturating_sub(1).max(1);
                        let ok_slot = self.new_slot(payload_words);
                        let dst_ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot {
                            dst: dst_ptr,
                            slot: ok_slot,
                        });
                        for w in 0..payload_words {
                            let tmp = self.new_vreg();
                            self.emit(Inst::LoadMem {
                                dst: tmp,
                                ptr: src_ptr,
                                offset: ((w + 1) * 8) as i32,
                            });
                            self.emit(Inst::StoreMem {
                                ptr: dst_ptr,
                                offset: (w * 8) as i32,
                                src: tmp,
                            });
                        }
                        self.define_var_ext(name.clone(), ok_slot, ok_ty, false);
                    }
                    return;
                }
                if let ExprKind::StructInit {
                    name: sname,
                    fields,
                    ..
                } = &init.kind
                {
                    let layout = self.structs.get(sname).expect("sema validated").clone();
                    let words = layout.size.div_ceil(8);
                    let slot = self.new_slot(words as u32);
                    let ptr = self.new_vreg();
                    self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                    self.lower_struct_fields_into(ptr, 0, sname, fields);
                    self.define_var(name.clone(), slot, Type::Struct(sname.clone()));
                } else if matches!(&init.kind, ExprKind::Call { callee, .. } if callee != "arena_new")
                    && let Type::Struct(sname) = self.infer_expr_type(init)
                    && !self.enums.contains_key(&sname)
                {
                    let pty = Type::Struct(sname);
                    let words = self.option_result_words(&pty);
                    let slot = self.new_slot(words);
                    let ptr = self.new_vreg();
                    self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                    self.lower_sret_into(ptr, init, &pty);
                    self.define_var_ext(name.clone(), slot, pty, false);
                } else if matches!(
                    init.kind,
                    ExprKind::Call { .. }
                        | ExprKind::Ident(_)
                        | ExprKind::Field { .. }
                        | ExprKind::VariantInit { .. }
                        | ExprKind::Str(_)
                        | ExprKind::StrInterp(_)
                        | ExprKind::If { .. }
                ) && matches!(
                    match ty.clone().unwrap_or_else(|| self.infer_pair_type(init)) {
                        Type::Struct(n) if self.enums.contains_key(&n) => Type::Enum(n),
                        other => other,
                    },
                    Type::Option(_)
                        | Type::Result(_, _)
                        | Type::Enum(_)
                        | Type::Str
                        | Type::Slice(_)
                ) {
                    let pty = match ty.clone().unwrap_or_else(|| self.infer_pair_type(init)) {
                        Type::Struct(n) if self.enums.contains_key(&n) => Type::Enum(n),
                        other => other,
                    };
                    if pty.is_sret_ty() {
                        let words = self.option_result_words(&pty);
                        let slot = self.new_slot(words);
                        let ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        self.lower_sret_into(ptr, init, &pty);
                        self.define_var_ext(name.clone(), slot, pty, false);
                    } else if pty.is_triple_ty() {
                        let (tag, w1, w2) = self.lower_triple_expr(init);
                        let slot = self.new_slot(3);
                        let ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 0,
                            src: tag,
                        });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 8,
                            src: w1,
                        });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 16,
                            src: w2,
                        });
                        self.define_var_ext(name.clone(), slot, pty, false);
                    } else {
                        let (tag, val) = self.lower_pair_expr(init);
                        let slot = self.new_slot(2);
                        let ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 0,
                            src: tag,
                        });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 8,
                            src: val,
                        });
                        self.define_var_ext(name.clone(), slot, pty, false);
                    }
                } else if let ExprKind::Call { callee, args, .. } = &init.kind {
                    if callee == "arena_new" {
                        let sname = match &args[1].kind {
                            ExprKind::StructInit { name, .. } => name.clone(),
                            _ => unreachable!(),
                        };
                        let ptr = self.lower_expr(init);
                        let slot = self.new_slot(1);
                        self.define_var_ext(name.clone(), slot, Type::Struct(sname), true);
                        self.emit(Inst::StoreSlot { slot, src: ptr });
                    } else if callee == "sbuf_new" {
                        let ptr = self.lower_expr(init);
                        let slot = self.new_slot(1);
                        self.define_var_ext(name.clone(), slot, Type::StrBuf, true);
                        self.emit(Inst::StoreSlot { slot, src: ptr });
                    } else if callee == "vec_new" || callee == "vec_filled" || callee == "vec_from"
                    {
                        let ptr = self.lower_expr(init);
                        let elem = self.infer_expr_type(init);
                        let slot = self.new_slot(1);
                        self.define_var_ext(name.clone(), slot, elem, true);
                        self.emit(Inst::StoreSlot { slot, src: ptr });
                    } else {
                        let var_ty = ty.clone().unwrap_or_else(|| self.infer_expr_type(init));
                        let val = self.lower_expr(init);
                        let slot = self.new_slot(1);
                        self.define_var(name.clone(), slot, var_ty);
                        self.emit(Inst::StoreSlot { slot, src: val });
                    }
                } else {
                    let var_ty = ty.clone().unwrap_or_else(|| self.infer_expr_type(init));
                    let is_indirect = match &init.kind {
                        ExprKind::Ident(src_name) => self
                            .scopes
                            .iter()
                            .rev()
                            .find_map(|s| s.get(src_name).map(|b| b.is_indirect))
                            .unwrap_or(false),
                        ExprKind::Field { .. } => {
                            matches!(var_ty, Type::Vec(_) | Type::Struct(_))
                        }
                        _ => false,
                    };
                    let val = self.lower_expr(init);
                    let slot = self.new_slot(1);
                    self.define_var_ext(name.clone(), slot, var_ty, is_indirect);
                    self.emit(Inst::StoreSlot { slot, src: val });
                }
            }
            Stmt::Assign { target, value, .. } => match target {
                AssignTarget::Var(name) => {
                    let (slot, vty, is_indirect) = self.lookup_var_ext(name);
                    if vty.is_sret_ty() {
                        let ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        self.lower_sret_into(ptr, value, &vty);
                    } else if let Type::Struct(ref sname) = vty
                        && !self.enums.contains_key(sname)
                    {
                        let ptr = self.new_vreg();
                        if is_indirect {
                            self.emit(Inst::LoadSlot { dst: ptr, slot });
                        } else {
                            self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        }
                        self.lower_sret_into(ptr, value, &vty);
                    } else if vty.is_triple_ty() {
                        let (t, w1, w2) = self.lower_triple_expr(value);
                        let ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 0,
                            src: t,
                        });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 8,
                            src: w1,
                        });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 16,
                            src: w2,
                        });
                    } else if matches!(
                        vty,
                        Type::Str
                            | Type::Slice(_)
                            | Type::Option(_)
                            | Type::Result(_, _)
                            | Type::Enum(_)
                    ) {
                        let (a, b) = self.lower_pair_expr(value);
                        let ptr = self.new_vreg();
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 0,
                            src: a,
                        });
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: 8,
                            src: b,
                        });
                    } else {
                        let val = self.lower_expr(value);
                        self.emit(Inst::StoreSlot { slot, src: val });
                    }
                }
                AssignTarget::Field { base, field } => {
                    let val = self.lower_expr(value);
                    let (slot, bty, is_indirect) = self.lookup_var_ext(base);
                    let (ptr, sname) = match bty {
                        Type::Struct(s) => {
                            let p = self.new_vreg();
                            if is_indirect {
                                self.emit(Inst::LoadSlot { dst: p, slot });
                            } else {
                                self.emit(Inst::AddrOfSlot { dst: p, slot });
                            }
                            (p, s)
                        }
                        Type::Mut(inner) | Type::Ref(inner) => match *inner {
                            Type::Struct(s) => {
                                let p = self.new_vreg();
                                self.emit(Inst::LoadSlot { dst: p, slot });
                                (p, s)
                            }
                            _ => unreachable!(),
                        },
                        _ => unreachable!(),
                    };
                    let (fty, off) = self
                        .structs
                        .get(&sname)
                        .and_then(|l| l.field(field))
                        .map(|(t, o)| (t.clone(), o))
                        .expect("sema validated");
                    self.emit_store_field(ptr, off as i32, val, &fty, Some(&sname));
                }
            },
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                let cond_v = self.lower_expr(cond);
                let t_id = self.new_block();
                let e_id = self.new_block();
                let merge_id = self.new_block();

                self.set_term(Terminator::CondBr {
                    cond: cond_v,
                    then_bb: t_id,
                    else_bb: e_id,
                });

                self.cur_bb = t_id;
                self.lower_block(then_bb);
                if !self.is_terminated() {
                    self.set_term(Terminator::Br(merge_id));
                }

                self.cur_bb = e_id;
                if let Some(eb) = else_bb {
                    self.lower_block(eb);
                }
                if !self.is_terminated() {
                    self.set_term(Terminator::Br(merge_id));
                }

                self.cur_bb = merge_id;
            }
            Stmt::While { cond, body, .. } => {
                let cond_bb = self.new_block();
                let body_bb = self.new_block();
                let exit_bb = self.new_block();

                self.set_term(Terminator::Br(cond_bb));

                self.cur_bb = cond_bb;
                let cond_v = self.lower_expr(cond);
                self.set_term(Terminator::CondBr {
                    cond: cond_v,
                    then_bb: body_bb,
                    else_bb: exit_bb,
                });

                let defer_depth = self.defers.len();
                self.loops.push(LoopTargets {
                    break_bb: exit_bb,
                    continue_bb: cond_bb,
                    defer_depth,
                });
                self.cur_bb = body_bb;
                self.lower_block(body);
                if !self.is_terminated() {
                    self.set_term(Terminator::Br(cond_bb));
                }
                self.loops.pop();

                self.cur_bb = exit_bb;
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
                ..
            } => {
                let start_v = self.lower_expr(start);
                let end_v = self.lower_expr(end);
                let var_slot = self.new_slot(1);
                let end_slot = self.new_slot(1);
                self.emit(Inst::StoreSlot {
                    slot: var_slot,
                    src: start_v,
                });
                self.emit(Inst::StoreSlot {
                    slot: end_slot,
                    src: end_v,
                });

                let cond_bb = self.new_block();
                let body_bb = self.new_block();
                let step_bb = self.new_block();
                let exit_bb = self.new_block();

                self.set_term(Terminator::Br(cond_bb));

                self.cur_bb = cond_bb;
                let cur_v = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: cur_v,
                    slot: var_slot,
                });
                let lim_v = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: lim_v,
                    slot: end_slot,
                });
                let cond_v = self.new_vreg();
                self.emit(Inst::Cmp {
                    dst: cond_v,
                    op: CmpOp::Lt,
                    lhs: cur_v,
                    rhs: lim_v,
                });
                self.set_term(Terminator::CondBr {
                    cond: cond_v,
                    then_bb: body_bb,
                    else_bb: exit_bb,
                });

                self.push_scope();
                self.define_var(var.clone(), var_slot, Type::I64);
                let defer_depth = self.defers.len();
                self.loops.push(LoopTargets {
                    break_bb: exit_bb,
                    continue_bb: step_bb,
                    defer_depth,
                });
                self.cur_bb = body_bb;
                self.lower_block(body);
                if !self.is_terminated() {
                    self.set_term(Terminator::Br(step_bb));
                }
                self.loops.pop();
                self.pop_scope();

                self.cur_bb = step_bb;
                let cur2 = self.new_vreg();
                self.emit(Inst::LoadSlot {
                    dst: cur2,
                    slot: var_slot,
                });
                let one = self.new_vreg();
                self.emit(Inst::ConstInt { dst: one, val: 1 });
                let next_v = self.new_vreg();
                self.emit(Inst::Add {
                    dst: next_v,
                    lhs: cur2,
                    rhs: one,
                    check_overflow: self.check_overflow,
                });
                self.emit(Inst::StoreSlot {
                    slot: var_slot,
                    src: next_v,
                });
                self.set_term(Terminator::Br(cond_bb));

                self.cur_bb = exit_bb;
            }
            Stmt::Match { expr, arms, .. } => {
                let is_variant_match = arms
                    .iter()
                    .any(|a| matches!(a.pattern, Pattern::Variant { .. }));
                let is_str_match = arms.iter().any(|a| matches!(a.pattern, Pattern::Str(_)));
                let match_ty = self.infer_pair_type(expr);
                let is_sret_match = is_variant_match && match_ty.is_sret_ty();
                let is_triple_match = is_variant_match && match_ty.is_triple_ty();
                let sret_match_ptr: Option<VReg> = if is_sret_match {
                    let words = self.option_result_words(&match_ty);
                    let slot = self.new_slot(words);
                    let ptr = self.new_vreg();
                    self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                    self.lower_sret_into(ptr, expr, &match_ty);
                    Some(ptr)
                } else {
                    None
                };
                let (scrut_tag, scrut_payload, scrut_len) = if let Some(sptr) = sret_match_ptr {
                    let t = self.new_vreg();
                    self.emit(Inst::LoadMem {
                        dst: t,
                        ptr: sptr,
                        offset: 0,
                    });
                    (t, None, None)
                } else if is_triple_match {
                    let (t, w1, w2) = self.lower_triple_expr(expr);
                    (t, Some(w1), Some(w2))
                } else if is_variant_match || is_str_match {
                    let (t, p) = self.lower_pair_expr(expr);
                    (t, Some(p), None)
                } else {
                    (self.lower_expr(expr), None, None)
                };
                let merge_bb = self.new_block();
                for arm in arms {
                    match &arm.pattern {
                        Pattern::Wildcard => {
                            self.lower_block(&arm.body);
                            if !self.is_terminated() {
                                self.set_term(Terminator::Br(merge_bb));
                            }
                            break;
                        }
                        Pattern::Variant {
                            enum_name,
                            variant,
                            binding,
                        } => {
                            let (tag_val, payload_ty) =
                                if matches!(match_ty, Type::Option(_)) && enum_name == "Option" {
                                    match variant.as_str() {
                                        "Some" => (1i64, Type::I64),
                                        "None" => (0i64, Type::I64),
                                        _ => panic!("sema validated Option variant"),
                                    }
                                } else if matches!(match_ty, Type::Result(_, _))
                                    && enum_name == "Result"
                                {
                                    match variant.as_str() {
                                        "Ok" => (1i64, Type::I64),
                                        "Err" => (0i64, Type::I64),
                                        _ => panic!("sema validated Result variant"),
                                    }
                                } else {
                                    let resolved_enum = if self.enums.contains_key(enum_name) {
                                        enum_name.clone()
                                    } else {
                                        match self.infer_pair_type(expr) {
                                            Type::Enum(en) => en,
                                            _ => enum_name.clone(),
                                        }
                                    };
                                    let (t, pt) = self
                                        .enums
                                        .get(&resolved_enum)
                                        .and_then(|l| l.variant(variant))
                                        .expect("sema validated variant");
                                    (t, pt.cloned().unwrap_or(Type::I64))
                                };
                            let pat_v = self.new_vreg();
                            self.emit(Inst::ConstInt {
                                dst: pat_v,
                                val: tag_val,
                            });
                            let cmp_v = self.new_vreg();
                            self.emit(Inst::Cmp {
                                dst: cmp_v,
                                op: CmpOp::Eq,
                                lhs: scrut_tag,
                                rhs: pat_v,
                            });
                            let arm_bb = self.new_block();
                            let next_bb = self.new_block();
                            self.set_term(Terminator::CondBr {
                                cond: cmp_v,
                                then_bb: arm_bb,
                                else_bb: next_bb,
                            });
                            self.cur_bb = arm_bb;
                            self.push_scope();
                            if let Some(bname) = binding {
                                let effective_pty = match (&match_ty, variant.as_str()) {
                                    (Type::Option(inner), "Some") => inner.as_ref().clone(),
                                    (Type::Result(ok, _), "Ok") => ok.as_ref().clone(),
                                    (Type::Result(_, err), "Err") => err.as_ref().clone(),
                                    _ => payload_ty.clone(),
                                };
                                if let Some(sptr) = sret_match_ptr {
                                    match effective_pty {
                                        Type::Struct(sname) => {
                                            let words = self
                                                .structs
                                                .get(&sname)
                                                .map(|l| (l.size as u32).div_ceil(8).max(1))
                                                .unwrap_or(1);
                                            let bslot = self.new_slot(words);
                                            let dptr = self.new_vreg();
                                            self.emit(Inst::AddrOfSlot {
                                                dst: dptr,
                                                slot: bslot,
                                            });
                                            for w in 0..words {
                                                let tmp = self.new_vreg();
                                                self.emit(Inst::LoadMem {
                                                    dst: tmp,
                                                    ptr: sptr,
                                                    offset: 8 + (w * 8) as i32,
                                                });
                                                self.emit(Inst::StoreMem {
                                                    ptr: dptr,
                                                    offset: (w * 8) as i32,
                                                    src: tmp,
                                                });
                                            }
                                            self.define_var(
                                                bname.clone(),
                                                bslot,
                                                Type::Struct(sname),
                                            );
                                        }
                                        pty @ (Type::Str | Type::Enum(_)) => {
                                            let p = self.new_vreg();
                                            let l = self.new_vreg();
                                            self.emit(Inst::LoadMem {
                                                dst: p,
                                                ptr: sptr,
                                                offset: 8,
                                            });
                                            self.emit(Inst::LoadMem {
                                                dst: l,
                                                ptr: sptr,
                                                offset: 16,
                                            });
                                            let bslot = self.new_slot(2);
                                            let dptr = self.new_vreg();
                                            self.emit(Inst::AddrOfSlot {
                                                dst: dptr,
                                                slot: bslot,
                                            });
                                            self.emit(Inst::StoreMem {
                                                ptr: dptr,
                                                offset: 0,
                                                src: p,
                                            });
                                            self.emit(Inst::StoreMem {
                                                ptr: dptr,
                                                offset: 8,
                                                src: l,
                                            });
                                            self.define_var(bname.clone(), bslot, pty);
                                        }
                                        other => {
                                            let v = self.new_vreg();
                                            self.emit(Inst::LoadMem {
                                                dst: v,
                                                ptr: sptr,
                                                offset: 8,
                                            });
                                            let bslot = self.new_slot(1);
                                            self.emit(Inst::StoreSlot {
                                                slot: bslot,
                                                src: v,
                                            });
                                            self.define_var(bname.clone(), bslot, other);
                                        }
                                    }
                                } else if let Some(pv) = scrut_payload {
                                    if matches!(effective_pty, Type::Str | Type::Enum(_))
                                        && let Some(lv) = scrut_len
                                    {
                                        let bslot = self.new_slot(2);
                                        let ptr = self.new_vreg();
                                        self.emit(Inst::AddrOfSlot {
                                            dst: ptr,
                                            slot: bslot,
                                        });
                                        self.emit(Inst::StoreMem {
                                            ptr,
                                            offset: 0,
                                            src: pv,
                                        });
                                        self.emit(Inst::StoreMem {
                                            ptr,
                                            offset: 8,
                                            src: lv,
                                        });
                                        self.define_var(bname.clone(), bslot, effective_pty);
                                    } else {
                                        let bslot = self.new_slot(1);
                                        self.emit(Inst::StoreSlot {
                                            slot: bslot,
                                            src: pv,
                                        });
                                        self.define_var(bname.clone(), bslot, effective_pty);
                                    }
                                }
                            }
                            self.lower_block(&arm.body);
                            self.pop_scope();
                            if !self.is_terminated() {
                                self.set_term(Terminator::Br(merge_bb));
                            }
                            self.cur_bb = next_bb;
                        }
                        Pattern::Str(val) => {
                            let (str_id, len_val) = self.intern_str(val);
                            let b_ptr = self.new_vreg();
                            self.emit(Inst::ConstStrPtr { dst: b_ptr, str_id });
                            let b_len = self.new_vreg();
                            self.emit(Inst::ConstInt {
                                dst: b_len,
                                val: len_val,
                            });
                            let cmp_v = self.new_vreg();
                            self.emit(Inst::StrEq {
                                dst: cmp_v,
                                a_ptr: scrut_tag,
                                a_len: scrut_payload.expect("str match scrutinee length"),
                                b_ptr,
                                b_len,
                            });
                            let arm_bb = self.new_block();
                            let next_bb = self.new_block();
                            self.set_term(Terminator::CondBr {
                                cond: cmp_v,
                                then_bb: arm_bb,
                                else_bb: next_bb,
                            });
                            self.cur_bb = arm_bb;
                            self.lower_block(&arm.body);
                            if !self.is_terminated() {
                                self.set_term(Terminator::Br(merge_bb));
                            }
                            self.cur_bb = next_bb;
                        }
                        Pattern::Int(val) => {
                            let pat_v = self.new_vreg();
                            self.emit(Inst::ConstInt {
                                dst: pat_v,
                                val: *val,
                            });
                            let cmp_v = self.new_vreg();
                            self.emit(Inst::Cmp {
                                dst: cmp_v,
                                op: CmpOp::Eq,
                                lhs: scrut_tag,
                                rhs: pat_v,
                            });
                            let arm_bb = self.new_block();
                            let next_bb = self.new_block();
                            self.set_term(Terminator::CondBr {
                                cond: cmp_v,
                                then_bb: arm_bb,
                                else_bb: next_bb,
                            });
                            self.cur_bb = arm_bb;
                            self.lower_block(&arm.body);
                            if !self.is_terminated() {
                                self.set_term(Terminator::Br(merge_bb));
                            }
                            self.cur_bb = next_bb;
                        }
                        Pattern::Bool(val) => {
                            let pat_v = self.new_vreg();
                            self.emit(Inst::ConstBool {
                                dst: pat_v,
                                val: *val,
                            });
                            let cmp_v = self.new_vreg();
                            self.emit(Inst::Cmp {
                                dst: cmp_v,
                                op: CmpOp::Eq,
                                lhs: scrut_tag,
                                rhs: pat_v,
                            });
                            let arm_bb = self.new_block();
                            let next_bb = self.new_block();
                            self.set_term(Terminator::CondBr {
                                cond: cmp_v,
                                then_bb: arm_bb,
                                else_bb: next_bb,
                            });
                            self.cur_bb = arm_bb;
                            self.lower_block(&arm.body);
                            if !self.is_terminated() {
                                self.set_term(Terminator::Br(merge_bb));
                            }
                            self.cur_bb = next_bb;
                        }
                    }
                }
                if !self.is_terminated() {
                    self.set_term(Terminator::Br(merge_bb));
                }
                self.cur_bb = merge_bb;
            }
            Stmt::Unsafe { body, .. } => {
                self.lower_block(body);
            }
            Stmt::Defer { body, .. } => {
                if let Some(top) = self.defers.last_mut() {
                    top.push(body.clone());
                }
            }
            Stmt::Region { name, body, .. } => {
                let state_slot = self.new_slot(3); // [base_ptr, cursor_ptr, end_ptr]
                self.emit(Inst::RegionEnter { state_slot });
                self.regions.push(ActiveRegion {
                    name: name.clone(),
                    state_slot,
                });
                self.lower_block(body);
                self.regions.pop();
                if !self.is_terminated() {
                    self.emit(Inst::RegionExit { state_slot });
                }
            }
            Stmt::Return { value, .. } => {
                if self.ret_ty.is_sret_ty() || matches!(self.ret_ty, Type::Struct(_)) {
                    let expr = value.as_ref().expect("sema checked return value");
                    let sret_slot = self.sret_slot.expect("sret hidden param");
                    let dst_ptr = self.new_vreg();
                    self.emit(Inst::LoadSlot {
                        dst: dst_ptr,
                        slot: sret_slot,
                    });
                    let rt = self.ret_ty.clone();
                    self.lower_sret_into(dst_ptr, expr, &rt);
                    self.run_defers_from(0);
                    let active: Vec<SlotId> =
                        self.regions.iter().rev().map(|r| r.state_slot).collect();
                    for state_slot in active {
                        self.emit(Inst::RegionExit { state_slot });
                    }
                    self.set_term(Terminator::Ret(None));
                    return;
                }
                if self.ret_ty.is_triple_ty() {
                    let expr = value.as_ref().expect("sema checked return value");
                    let (tag, w1, w2) = self.lower_triple_expr(expr);
                    let ts = self.new_slot(1);
                    let w1s = self.new_slot(1);
                    let w2s = self.new_slot(1);
                    let has_defers = self.defers.iter().any(|d| !d.is_empty());
                    let (tag, w1, w2) = if has_defers {
                        self.emit(Inst::StoreSlot { slot: ts, src: tag });
                        self.emit(Inst::StoreSlot { slot: w1s, src: w1 });
                        self.emit(Inst::StoreSlot { slot: w2s, src: w2 });
                        self.run_defers_from(0);
                        let t2 = self.new_vreg();
                        let a2 = self.new_vreg();
                        let b2 = self.new_vreg();
                        self.emit(Inst::LoadSlot { dst: t2, slot: ts });
                        self.emit(Inst::LoadSlot { dst: a2, slot: w1s });
                        self.emit(Inst::LoadSlot { dst: b2, slot: w2s });
                        (t2, a2, b2)
                    } else {
                        (tag, w1, w2)
                    };
                    let active: Vec<SlotId> =
                        self.regions.iter().rev().map(|r| r.state_slot).collect();
                    for state_slot in active {
                        self.emit(Inst::RegionExit { state_slot });
                    }
                    self.set_term(Terminator::Ret3(tag, w1, w2));
                    return;
                }
                if matches!(
                    self.ret_ty,
                    Type::Option(_)
                        | Type::Result(_, _)
                        | Type::Enum(_)
                        | Type::Str
                        | Type::Slice(_)
                ) {
                    let expr = value.as_ref().expect("sema checked return value");
                    let (tag, val) = self.lower_pair_expr(expr);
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
                    let active: Vec<SlotId> =
                        self.regions.iter().rev().map(|r| r.state_slot).collect();
                    for state_slot in active {
                        self.emit(Inst::RegionExit { state_slot });
                    }
                    self.set_term(Terminator::Ret2(tag, val));
                    return;
                }
                let mut v = value.as_ref().map(|e| self.lower_expr(e));
                if !self.ensures.is_empty() {
                    let res_slot = self.new_slot(1);
                    if let Some(rv) = v {
                        self.emit(Inst::StoreSlot {
                            slot: res_slot,
                            src: rv,
                        });
                    }
                    self.push_scope();
                    if self.ret_ty != Type::Unit {
                        self.define_var("result".to_string(), res_slot, self.ret_ty.clone());
                    }
                    let ensures = self.ensures.clone();
                    for ens in &ensures {
                        let cond = self.lower_expr(ens);
                        let ok_bb = self.new_block();
                        let trap_bb = self.new_block();
                        self.set_term(Terminator::CondBr {
                            cond,
                            then_bb: ok_bb,
                            else_bb: trap_bb,
                        });
                        self.cur_bb = trap_bb;
                        self.set_term(Terminator::Trap(TrapKind::Contract));
                        self.cur_bb = ok_bb;
                    }
                    self.pop_scope();
                    if v.is_some() {
                        let reloaded = self.new_vreg();
                        self.emit(Inst::LoadSlot {
                            dst: reloaded,
                            slot: res_slot,
                        });
                        v = Some(reloaded);
                    }
                }
                if self.defers.iter().any(|d| !d.is_empty()) {
                    let res_slot = self.new_slot(1);
                    if let Some(rv) = v {
                        self.emit(Inst::StoreSlot {
                            slot: res_slot,
                            src: rv,
                        });
                    }
                    self.run_defers_from(0);
                    if v.is_some() {
                        let reloaded = self.new_vreg();
                        self.emit(Inst::LoadSlot {
                            dst: reloaded,
                            slot: res_slot,
                        });
                        v = Some(reloaded);
                    }
                }
                // Cleanly unmap all active lexical regions in reverse order before returning
                let active: Vec<SlotId> = self.regions.iter().rev().map(|r| r.state_slot).collect();
                for state_slot in active {
                    self.emit(Inst::RegionExit { state_slot });
                }
                self.set_term(Terminator::Ret(v));
            }
            Stmt::Break { .. } => {
                let (target, defer_depth) = {
                    let lp = self.loops.last().expect("sema checks loop");
                    (lp.break_bb, lp.defer_depth)
                };
                self.run_defers_from(defer_depth);
                self.set_term(Terminator::Br(target));
            }
            Stmt::Continue { .. } => {
                let (target, defer_depth) = {
                    let lp = self.loops.last().expect("sema checks loop");
                    (lp.continue_bb, lp.defer_depth)
                };
                self.run_defers_from(defer_depth);
                self.set_term(Terminator::Br(target));
            }
            Stmt::Expr { expr, .. } => {
                let ety = self.infer_expr_type(expr);
                if ety.is_triple_ty() {
                    let _ = self.lower_triple_expr(expr);
                } else if matches!(
                    ety,
                    Type::Option(_)
                        | Type::Result(_, _)
                        | Type::Enum(_)
                        | Type::Str
                        | Type::Slice(_)
                ) {
                    let _ = self.lower_pair_expr(expr);
                } else {
                    self.lower_expr(expr);
                }
            }
        }
    }
}
