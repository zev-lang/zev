use std::collections::HashMap;

use crate::ast::*;
use crate::ir::*;

pub fn lower(program: &Program, check_overflow: bool) -> IrModule {
    let mut funcs = Vec::with_capacity(program.functions.len());
    for f in &program.functions {
        let mut lb = FuncLowerer {
            func: IrFunc {
                name: f.name.clone(),
                params: Vec::new(),
                ret_ty: lower_type(f.ret_ty),
                num_slots: 0,
                next_vreg: 0,
                blocks: Vec::new(),
            },
            cur_bb: BlockId(0),
            scopes: vec![HashMap::new()],
            loops: Vec::new(),
            check_overflow,
            func_ret_tys: program
                .functions
                .iter()
                .map(|fd| (fd.name.clone(), lower_type(fd.ret_ty)))
                .collect(),
        };
        let entry = lb.new_block();
        lb.cur_bb = entry;

        for p in &f.params {
            let slot = lb.new_slot();
            lb.func.params.push((lower_type(p.ty), slot));
            lb.define_var(p.name.clone(), slot);
        }

        lb.lower_block(&f.body);

        if matches!(lb.cur_block().term, Terminator::Unreachable) && f.ret_ty == Type::Unit {
            lb.set_term(Terminator::Ret(None));
        }

        funcs.push(lb.func);
    }
    IrModule { funcs }
}

fn lower_type(ty: Type) -> IrType {
    match ty {
        Type::I64 => IrType::I64,
        Type::Bool => IrType::Bool,
        Type::Unit => IrType::Void,
    }
}

struct LoopTargets {
    break_bb: BlockId,
    continue_bb: BlockId,
}

struct FuncLowerer {
    func: IrFunc,
    cur_bb: BlockId,
    scopes: Vec<HashMap<String, SlotId>>,
    loops: Vec<LoopTargets>,
    check_overflow: bool,
    func_ret_tys: HashMap<String, IrType>,
}

impl FuncLowerer {
    fn new_vreg(&mut self) -> VReg {
        let v = VReg(self.func.next_vreg);
        self.func.next_vreg += 1;
        v
    }

    fn new_slot(&mut self) -> SlotId {
        let s = SlotId(self.func.num_slots);
        self.func.num_slots += 1;
        s
    }

    fn new_block(&mut self) -> BlockId {
        let id = BlockId(self.func.blocks.len() as u32);
        self.func.blocks.push(BasicBlock {
            id,
            insts: Vec::new(),
            term: Terminator::Unreachable,
        });
        id
    }

    fn cur_block(&mut self) -> &mut BasicBlock {
        &mut self.func.blocks[self.cur_bb.0 as usize]
    }

    fn emit(&mut self, inst: Inst) {
        if matches!(self.cur_block().term, Terminator::Unreachable) {
            self.cur_block().insts.push(inst);
        }
    }

    fn set_term(&mut self, term: Terminator) {
        if matches!(self.cur_block().term, Terminator::Unreachable) {
            self.cur_block().term = term;
        }
    }

    fn is_terminated(&self) -> bool {
        !matches!(
            self.func.blocks[self.cur_bb.0 as usize].term,
            Terminator::Unreachable
        )
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define_var(&mut self, name: String, slot: SlotId) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, slot);
        }
    }

    fn lookup_var(&self, name: &str) -> SlotId {
        for scope in self.scopes.iter().rev() {
            if let Some(&slot) = scope.get(name) {
                return slot;
            }
        }
        panic!("sema should have validated variable '{}'", name);
    }

    fn lower_block(&mut self, block: &Block) {
        self.push_scope();
        for stmt in &block.stmts {
            if self.is_terminated() {
                break;
            }
            self.lower_stmt(stmt);
        }
        self.pop_scope();
    }

    fn lower_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let { name, init, .. } => {
                let val = self.lower_expr(init);
                let slot = self.new_slot();
                self.define_var(name.clone(), slot);
                self.emit(Inst::StoreSlot { slot, src: val });
            }
            Stmt::Assign { name, value, .. } => {
                let val = self.lower_expr(value);
                let slot = self.lookup_var(name);
                self.emit(Inst::StoreSlot { slot, src: val });
            }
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

                self.loops.push(LoopTargets {
                    break_bb: exit_bb,
                    continue_bb: cond_bb,
                });
                self.cur_bb = body_bb;
                self.lower_block(body);
                if !self.is_terminated() {
                    self.set_term(Terminator::Br(cond_bb));
                }
                self.loops.pop();

                self.cur_bb = exit_bb;
            }
            Stmt::Return { value, .. } => {
                let v = value.as_ref().map(|e| self.lower_expr(e));
                self.set_term(Terminator::Ret(v));
            }
            Stmt::Break { .. } => {
                let target = self.loops.last().expect("sema checks loop").break_bb;
                self.set_term(Terminator::Br(target));
            }
            Stmt::Continue { .. } => {
                let target = self.loops.last().expect("sema checks loop").continue_bb;
                self.set_term(Terminator::Br(target));
            }
            Stmt::Expr { expr, .. } => {
                self.lower_expr(expr);
            }
        }
    }

    fn lower_expr(&mut self, expr: &Expr) -> VReg {
        match &expr.kind {
            ExprKind::Int(val) => {
                let dst = self.new_vreg();
                self.emit(Inst::ConstInt { dst, val: *val });
                dst
            }
            ExprKind::Bool(val) => {
                let dst = self.new_vreg();
                self.emit(Inst::ConstBool { dst, val: *val });
                dst
            }
            ExprKind::Ident(name) => {
                let slot = self.lookup_var(name);
                let dst = self.new_vreg();
                self.emit(Inst::LoadSlot { dst, slot });
                dst
            }
            ExprKind::Unary { op, expr: inner } => {
                let src = self.lower_expr(inner);
                let dst = self.new_vreg();
                match op {
                    UnaryOp::Neg => self.emit(Inst::Neg { dst, src }),
                    UnaryOp::Not => self.emit(Inst::Not { dst, src }),
                }
                dst
            }
            ExprKind::Binary { op, lhs, rhs } => {
                // Short-circuiting && and ||
                if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    let result_slot = self.new_slot();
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

                let l = self.lower_expr(lhs);
                let r = self.lower_expr(rhs);
                let dst = self.new_vreg();
                let check = self.check_overflow;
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
                    BinaryOp::Div => self.emit(Inst::Div {
                        dst,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::Rem => self.emit(Inst::Rem {
                        dst,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::Eq => self.emit(Inst::Cmp {
                        dst,
                        op: CmpOp::Eq,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::NotEq => self.emit(Inst::Cmp {
                        dst,
                        op: CmpOp::NotEq,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::Lt => self.emit(Inst::Cmp {
                        dst,
                        op: CmpOp::Lt,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::LtEq => self.emit(Inst::Cmp {
                        dst,
                        op: CmpOp::LtEq,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::Gt => self.emit(Inst::Cmp {
                        dst,
                        op: CmpOp::Gt,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::GtEq => self.emit(Inst::Cmp {
                        dst,
                        op: CmpOp::GtEq,
                        lhs: l,
                        rhs: r,
                    }),
                    BinaryOp::And | BinaryOp::Or => unreachable!(),
                }
                dst
            }
            ExprKind::Call { callee, args } => {
                let mut arg_regs = Vec::with_capacity(args.len());
                for a in args {
                    arg_regs.push(self.lower_expr(a));
                }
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
        }
    }
}
