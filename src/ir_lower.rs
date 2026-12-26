use std::collections::HashMap;

use crate::ast::*;
use crate::ir::*;
use crate::sema::{EnumLayout, SemaResult, StructLayout};

pub fn lower(program: &Program, sema: &SemaResult, check_overflow: bool) -> IrModule {
    let mut strings: Vec<Vec<u8>> = Vec::new();
    let func_ret_tys: HashMap<String, IrType> = program
        .functions
        .iter()
        .map(|fd| {
            let rt = match &fd.ret_ty {
                Type::Struct(n) if sema.enums.contains_key(n) => IrType::Pair,
                other => lower_type(other),
            };
            (fd.name.clone(), rt)
        })
        .collect();
    let func_ast_ret_tys: HashMap<String, Type> = program
        .functions
        .iter()
        .map(|fd| {
            let rt = match &fd.ret_ty {
                Type::Struct(n) if sema.enums.contains_key(n) => Type::Enum(n.clone()),
                other => other.clone(),
            };
            (fd.name.clone(), rt)
        })
        .collect();

    let func_param_tys: HashMap<String, Vec<Type>> = program
        .functions
        .iter()
        .map(|fd| {
            let pts = fd
                .params
                .iter()
                .map(|p| match &p.ty {
                    Type::Struct(n) if sema.enums.contains_key(n) => Type::Enum(n.clone()),
                    other => other.clone(),
                })
                .collect();
            (fd.name.clone(), pts)
        })
        .collect();

    let mut funcs = Vec::with_capacity(program.functions.len());
    for f in &program.functions {
        let mut lb = FuncLowerer {
            func: IrFunc {
                name: f.name.clone(),
                params: Vec::new(),
                ret_ty: match &f.ret_ty {
                    Type::Struct(n) if sema.enums.contains_key(n) => IrType::Pair,
                    other => lower_type(other),
                },
                slot_words: Vec::new(),
                next_vreg: 0,
                blocks: Vec::new(),
            },
            cur_bb: BlockId(0),
            scopes: vec![HashMap::new()],
            loops: Vec::new(),
            regions: Vec::new(),
            ensures: if check_overflow { f.ensures.clone() } else { Vec::new() },
            ret_ty: match &f.ret_ty {
                Type::Struct(n) if sema.enums.contains_key(n) => Type::Enum(n.clone()),
                other => other.clone(),
            },
            check_overflow,
            func_ret_tys: &func_ret_tys,
            func_ast_ret_tys: &func_ast_ret_tys,
            func_param_tys: &func_param_tys,
            structs: &sema.structs,
            enums: &sema.enums,
            strings: &mut strings,
        };
        let entry = lb.new_block();
        lb.cur_bb = entry;

        for p in &f.params {
            let pty = match &p.ty {
                Type::Struct(n) if sema.enums.contains_key(n) => Type::Enum(n.clone()),
                other => other.clone(),
            };
            if matches!(pty, Type::Enum(_) | Type::Option(_) | Type::Result(_, _) | Type::Str) {
                let tag_slot = lb.new_slot(1);
                let val_slot = lb.new_slot(1);
                lb.func.params.push((IrType::I64, tag_slot));
                lb.func.params.push((IrType::I64, val_slot));
                let pair_slot = lb.new_slot(2);
                let t = lb.new_vreg();
                let v = lb.new_vreg();
                let ptr = lb.new_vreg();
                lb.emit(Inst::LoadSlot { dst: t, slot: tag_slot });
                lb.emit(Inst::LoadSlot { dst: v, slot: val_slot });
                lb.emit(Inst::AddrOfSlot { dst: ptr, slot: pair_slot });
                lb.emit(Inst::StoreMem { ptr, offset: 0, src: t });
                lb.emit(Inst::StoreMem { ptr, offset: 8, src: v });
                lb.define_var(p.name.clone(), pair_slot, pty);
            } else {
                let slot = lb.new_slot(1);
                lb.func.params.push((lower_type(&pty), slot));
                lb.define_var(p.name.clone(), slot, pty);
            }
        }

        if check_overflow {
            for req in &f.requires {
                let cond = lb.lower_expr(req);
                let ok_bb = lb.new_block();
                let trap_bb = lb.new_block();
                lb.set_term(Terminator::CondBr {
                    cond,
                    then_bb: ok_bb,
                    else_bb: trap_bb,
                });
                lb.cur_bb = trap_bb;
                lb.set_term(Terminator::Trap(TrapKind::Contract));
                lb.cur_bb = ok_bb;
            }
        }

        lb.lower_block(&f.body);

        if matches!(lb.cur_block().term, Terminator::Unreachable) && f.ret_ty == Type::Unit {
            lb.set_term(Terminator::Ret(None));
        }

        funcs.push(lb.func);
    }
    IrModule { strings, funcs }
}

fn lower_type(ty: &Type) -> IrType {
    match ty {
        Type::I64 | Type::I32 | Type::U64 | Type::U8 | Type::F64 => IrType::I64,
        Type::Bool => IrType::Bool,
        Type::Option(_) | Type::Result(_, _) | Type::Enum(_) | Type::Str => IrType::Pair,
        Type::Struct(_) | Type::Vec(_) | Type::StrBuf | Type::Ref(_) | Type::Mut(_) => IrType::Ptr,
        Type::Unit => IrType::Void,
        Type::TypeParam(n) => panic!("unmonomorphized type param '{}'", n),
    }
}

struct VarBinding {
    slot: SlotId,
    ty: Type,
    /// True if this slot holds a pointer to a struct (e.g. region-allocated) rather than inline bytes.
    is_indirect: bool,
}

struct LoopTargets {
    break_bb: BlockId,
    continue_bb: BlockId,
}

struct ActiveRegion {
    name: String,
    state_slot: SlotId,
}

struct FuncLowerer<'a> {
    func: IrFunc,
    cur_bb: BlockId,
    scopes: Vec<HashMap<String, VarBinding>>,
    loops: Vec<LoopTargets>,
    regions: Vec<ActiveRegion>,
    ensures: Vec<Expr>,
    ret_ty: Type,
    check_overflow: bool,
    func_ret_tys: &'a HashMap<String, IrType>,
    func_ast_ret_tys: &'a HashMap<String, Type>,
    func_param_tys: &'a HashMap<String, Vec<Type>>,
    structs: &'a HashMap<String, StructLayout>,
    enums: &'a HashMap<String, EnumLayout>,
    strings: &'a mut Vec<Vec<u8>>,
}

impl<'a> FuncLowerer<'a> {
    fn new_vreg(&mut self) -> VReg {
        let v = VReg(self.func.next_vreg);
        self.func.next_vreg += 1;
        v
    }

    fn new_slot(&mut self, words: u32) -> SlotId {
        let s = SlotId(self.func.slot_words.len() as u32);
        self.func.slot_words.push(words.max(1));
        s
    }

    fn intern_str(&mut self, s: &str) -> (StrId, i64) {
        let id = StrId(self.strings.len() as u32);
        let bytes = s.as_bytes().to_vec();
        let len = bytes.len() as i64;
        self.strings.push(bytes);
        (id, len)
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

    fn define_var(&mut self, name: String, slot: SlotId, ty: Type) {
        self.define_var_ext(name, slot, ty, false);
    }

    fn define_var_ext(&mut self, name: String, slot: SlotId, ty: Type, is_indirect: bool) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(
                name,
                VarBinding {
                    slot,
                    ty,
                    is_indirect,
                },
            );
        }
    }

    fn lookup_var(&self, name: &str) -> (SlotId, Type) {
        let (slot, ty, _) = self.lookup_var_ext(name);
        (slot, ty)
    }

    fn lookup_var_ext(&self, name: &str) -> (SlotId, Type, bool) {
        for scope in self.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return (b.slot, b.ty.clone(), b.is_indirect);
            }
        }
        panic!("sema should have validated variable '{}'", name);
    }

    fn lookup_region_slot(&self, name: &str) -> SlotId {
        for r in self.regions.iter().rev() {
            if r.name == name {
                return r.state_slot;
            }
        }
        panic!("sema should have validated region '{}'", name);
    }

    fn struct_offset(&self, struct_name: &str, field: &str) -> usize {
        self.structs
            .get(struct_name)
            .and_then(|l| l.field(field))
            .map(|(_, off)| off)
            .expect("sema validated struct field")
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

    fn infer_expr_type(&self, expr: &Expr) -> Type {
        match &expr.kind {
            ExprKind::Int(_) => Type::I64,
            ExprKind::FloatBits(_) => Type::F64,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Str(_) => Type::Str,
            ExprKind::VariantInit { enum_name, .. } => Type::Enum(enum_name.clone()),
            ExprKind::Ident(name) if name == "None" => {
                Type::Option(Box::new(Type::TypeParam("_".to_string())))
            }
            ExprKind::Ident(name) => self.lookup_var(name).1,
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
                | BinaryOp::Rem => self.infer_expr_type(lhs),
                _ => Type::Bool,
            },
            ExprKind::Call { callee, .. } if callee == "arg_at" || callee == "str_slice" || callee == "sbuf_as_str" => Type::Str,
            ExprKind::Call { callee, .. } if callee == "sbuf_new" => Type::StrBuf,
            ExprKind::Call { callee, .. } if callee == "sbuf_push_str" || callee == "sbuf_push_byte" => Type::Unit,
            ExprKind::Call { callee, .. } if callee == "argc" => Type::I64,
            ExprKind::Call { callee, .. }
                if callee == "sys_open_read"
                    || callee == "sys_open_write"
                    || callee == "sys_write_fd"
                    || callee == "sys_read_echo"
                    || callee == "sys_read_fd" =>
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
            } if callee == "vec_new" => {
                let elem = type_args.first().cloned().unwrap_or(Type::I64);
                Type::Vec(Box::new(elem))
            }
            ExprKind::Call { callee, args, .. } if callee == "vec_get" => {
                match self.infer_expr_type(&args[0]) {
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Vec(elem) => *elem,
                        _ => Type::I64,
                    },
                    Type::Vec(elem) => *elem,
                    _ => Type::I64,
                }
            }
            ExprKind::Call { callee, .. } if callee == "vec_push" || callee == "vec_set" => {
                Type::Unit
            }
            ExprKind::Call { callee, args, .. } if callee == "arena_new" => {
                if let ExprKind::StructInit { name, .. } = &args[1].kind {
                    Type::Struct(name.clone())
                } else {
                    unreachable!()
                }
            }
            ExprKind::Call { callee, .. } => self
                .func_ast_ret_tys
                .get(callee)
                .cloned()
                .unwrap_or(Type::I64),
        }
    }

    fn lower_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let { name, init, ty, .. } => {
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
                } else if matches!(
                    init.kind,
                    ExprKind::Call { .. } | ExprKind::Ident(_) | ExprKind::VariantInit { .. } | ExprKind::Str(_)
                ) && matches!(
                    match ty.clone().unwrap_or_else(|| self.infer_pair_type(init)) {
                        Type::Struct(n) if self.enums.contains_key(&n) => Type::Enum(n),
                        other => other,
                    },
                    Type::Option(_) | Type::Result(_, _) | Type::Enum(_) | Type::Str
                ) {
                    let pty = match ty.clone().unwrap_or_else(|| self.infer_pair_type(init)) {
                        Type::Struct(n) if self.enums.contains_key(&n) => Type::Enum(n),
                        other => other,
                    };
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
                    } else if callee == "vec_new" {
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
                    let val = self.lower_expr(init);
                    let slot = self.new_slot(1);
                    self.define_var(name.clone(), slot, var_ty);
                    self.emit(Inst::StoreSlot { slot, src: val });
                }
            }
            Stmt::Assign { target, value, .. } => match target {
                AssignTarget::Var(name) => {
                    let val = self.lower_expr(value);
                    let (slot, _) = self.lookup_var(name);
                    self.emit(Inst::StoreSlot { slot, src: val });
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
                    let off = self.struct_offset(&sname, field);
                    self.emit(Inst::StoreMem {
                        ptr,
                        offset: off as i32,
                        src: val,
                    });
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
                self.loops.push(LoopTargets {
                    break_bb: exit_bb,
                    continue_bb: step_bb,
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
                let (scrut_tag, scrut_payload) = if is_variant_match {
                    let (t, p) = self.lower_pair_expr(expr);
                    (t, Some(p))
                } else {
                    (self.lower_expr(expr), None)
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
                            let resolved_enum = if self.enums.contains_key(enum_name) {
                                enum_name.clone()
                            } else {
                                match self.infer_pair_type(expr) {
                                    Type::Enum(en) => en,
                                    _ => enum_name.clone(),
                                }
                            };
                            let (tag_val, payload_ty) = self
                                .enums
                                .get(&resolved_enum)
                                .and_then(|l| l.variant(variant))
                                .expect("sema validated variant");
                            let payload_ty = payload_ty.cloned().unwrap_or(Type::I64);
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
                            if let (Some(bname), Some(pv)) = (binding, scrut_payload) {
                                let bslot = self.new_slot(1);
                                self.emit(Inst::StoreSlot {
                                    slot: bslot,
                                    src: pv,
                                });
                                self.define_var(bname.clone(), bslot, payload_ty);
                            }
                            self.lower_block(&arm.body);
                            self.pop_scope();
                            if !self.is_terminated() {
                                self.set_term(Terminator::Br(merge_bb));
                            }
                            self.cur_bb = next_bb;
                        }
                        Pattern::Int(val) => {
                            let pat_v = self.new_vreg();
                            self.emit(Inst::ConstInt { dst: pat_v, val: *val });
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
                            self.emit(Inst::ConstBool { dst: pat_v, val: *val });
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
            Stmt::Region { name, body, .. } => {
                let state_slot = self.new_slot(2); // [base_ptr, cursor_ptr]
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
                if matches!(
                    self.ret_ty,
                    Type::Option(_) | Type::Result(_, _) | Type::Enum(_) | Type::Str
                ) {
                    let expr = value.as_ref().expect("sema checked return value");
                    let (tag, val) = self.lower_pair_expr(expr);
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
                // Cleanly unmap all active lexical regions in reverse order before returning
                let active: Vec<SlotId> = self.regions.iter().rev().map(|r| r.state_slot).collect();
                for state_slot in active {
                    self.emit(Inst::RegionExit { state_slot });
                }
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
            ExprKind::Ident(name) => {
                let (slot, _) = self.lookup_var(name);
                let dst = self.new_vreg();
                self.emit(Inst::LoadSlot { dst, slot });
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
                    let off = layout.field(fname).expect("sema validated").1;
                    let val = self.lower_expr(fexpr);
                    self.emit(Inst::StoreMem {
                        ptr,
                        offset: off as i32,
                        src: val,
                    });
                }
                ptr
            }
            ExprKind::Field { .. } => {
                let (ptr, off, _fty) = self.lower_field_addr(expr);
                let dst = self.new_vreg();
                self.emit(Inst::LoadMem {
                    dst,
                    ptr,
                    offset: off,
                });
                dst
            }
            ExprKind::Unary { op, expr: inner } => {
                let is_float = self.infer_expr_type(inner) == Type::F64;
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

                let is_float = self.infer_expr_type(lhs) == Type::F64;
                let l = self.lower_expr(lhs);
                let r = self.lower_expr(rhs);
                let dst = self.new_vreg();
                let check = self.check_overflow;
                if is_float {
                    match op {
                        BinaryOp::Add => self.emit(Inst::FAdd { dst, lhs: l, rhs: r }),
                        BinaryOp::Sub => self.emit(Inst::FSub { dst, lhs: l, rhs: r }),
                        BinaryOp::Mul => self.emit(Inst::FMul { dst, lhs: l, rhs: r }),
                        BinaryOp::Div => self.emit(Inst::FDiv { dst, lhs: l, rhs: r }),
                        BinaryOp::Eq => self.emit(Inst::FCmp { dst, op: CmpOp::Eq, lhs: l, rhs: r }),
                        BinaryOp::NotEq => self.emit(Inst::FCmp { dst, op: CmpOp::NotEq, lhs: l, rhs: r }),
                        BinaryOp::Lt => self.emit(Inst::FCmp { dst, op: CmpOp::Lt, lhs: l, rhs: r }),
                        BinaryOp::LtEq => self.emit(Inst::FCmp { dst, op: CmpOp::LtEq, lhs: l, rhs: r }),
                        BinaryOp::Gt => self.emit(Inst::FCmp { dst, op: CmpOp::Gt, lhs: l, rhs: r }),
                        BinaryOp::GtEq => self.emit(Inst::FCmp { dst, op: CmpOp::GtEq, lhs: l, rhs: r }),
                        _ => unreachable!(),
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
                    BinaryOp::Shr => self.emit(Inst::Shr {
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
            ExprKind::VariantInit { .. } => {
                let (t, _) = self.lower_pair_expr(expr);
                t
            }
            ExprKind::Call { callee, args, .. } => {
                // Built-in direct Linux sys_write stdout (1) / stderr (2) (zero libc!)
                if callee == "write_str" || callee == "eprint_str" {
                    let fd = if callee == "write_str" { 1 } else { 2 };
                    let (ptr, len) = self.lower_pair_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::WriteStr { dst, fd, ptr, len });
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
                if callee == "argc" {
                    let dst = self.new_vreg();
                    self.emit(Inst::Argc { dst });
                    return dst;
                }
                if callee == "print_i64" {
                    let val = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::PrintI64 { dst, val });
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
                    let (tag, _) = self.lower_pair_expr(&args[0]);
                    return tag;
                }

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
                    return dst;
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
                    return dummy;
                }
                if callee == "sbuf_push_byte" {
                    let buf_ptr = self.lower_expr(&args[0]);
                    let byte = self.lower_expr(&args[1]);
                    self.emit(Inst::SBufPushByte { buf_ptr, byte });
                    let dummy = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: dummy, val: 0 });
                    return dummy;
                }

                if callee == "vec_new" {
                    let rname = match &args[0].kind {
                        ExprKind::Ident(n) => n.clone(),
                        _ => unreachable!(),
                    };
                    let state_slot = self.lookup_region_slot(&rname);
                    let cap = self.lower_expr(&args[1]);
                    let dst = self.new_vreg();
                    self.emit(Inst::VecNew {
                        dst,
                        state_slot,
                        cap,
                    });
                    return dst;
                }
                if callee == "vec_push" {
                    let vec_ptr = self.lower_expr(&args[0]);
                    let val = self.lower_expr(&args[1]);
                    self.emit(Inst::VecPush { vec_ptr, val });
                    let dummy = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: dummy, val: 0 });
                    return dummy;
                }
                if callee == "vec_get" {
                    let vec_ptr = self.lower_expr(&args[0]);
                    let idx = self.lower_expr(&args[1]);
                    let dst = self.new_vreg();
                    self.emit(Inst::VecGet { dst, vec_ptr, idx });
                    return dst;
                }
                if callee == "vec_set" {
                    let vec_ptr = self.lower_expr(&args[0]);
                    let idx = self.lower_expr(&args[1]);
                    let val = self.lower_expr(&args[2]);
                    self.emit(Inst::VecSet { vec_ptr, idx, val });
                    let dummy = self.new_vreg();
                    self.emit(Inst::ConstInt { dst: dummy, val: 0 });
                    return dummy;
                }
                if callee == "vec_len" {
                    let vec_ptr = self.lower_expr(&args[0]);
                    let dst = self.new_vreg();
                    self.emit(Inst::VecLen { dst, vec_ptr });
                    return dst;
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
                        let off = layout.field(fname).expect("sema validated").1;
                        let val = self.lower_expr(fexpr);
                        self.emit(Inst::StoreMem {
                            ptr,
                            offset: off as i32,
                            src: val,
                        });
                    }
                    return ptr;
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
                let active: Vec<SlotId> =
                    self.regions.iter().rev().map(|r| r.state_slot).collect();
                for state_slot in active {
                    self.emit(Inst::RegionExit { state_slot });
                }
                self.set_term(Terminator::Ret2(tag, val));
                self.cur_bb = ok_bb;
                val
            }
            ExprKind::Cast { expr: inner, target } => {
                let src_ty = self.infer_expr_type(inner);
                let src = self.lower_expr(inner);
                let dst = self.new_vreg();
                let kind = match (&src_ty, target) {
                    (s, Type::F64) if s.is_int() || *s == Type::Bool => CastKind::IntToF64,
                    (Type::F64, t) if t.is_int() => CastKind::F64ToInt,
                    (_, Type::U8) => CastKind::TruncU8,
                    (_, Type::I32) => CastKind::SignI32,
                    _ => CastKind::Identity,
                };
                self.emit(Inst::Cast { dst, kind, src });
                if matches!(target, Type::U8) {
                    dst
                } else if matches!(src_ty, Type::F64) && matches!(target, Type::U8) {
                    let masked = self.new_vreg();
                    self.emit(Inst::Cast {
                        dst: masked,
                        kind: CastKind::TruncU8,
                        src: dst,
                    });
                    masked
                } else {
                    dst
                }
            }
        }
    }

    fn infer_pair_type(&self, expr: &Expr) -> Type {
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
            ExprKind::Call { callee, .. }
                if callee == "sys_open_read"
                    || callee == "sys_open_write"
                    || callee == "sys_write_fd"
                    || callee == "sys_read_echo"
                    || callee == "sys_read_fd" =>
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

    /// Lower an Option[i64] or Result[i64, i64] expression to `(tag_vreg, payload_vreg)`.
    /// tag = 1 for Some/Ok, tag = 0 for None/Err.
    fn lower_pair_expr(&mut self, expr: &Expr) -> (VReg, VReg) {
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

    fn lower_struct_fields_into(
        &mut self,
        ptr: VReg,
        base_off: i32,
        sname: &str,
        fields: &[(String, Expr)],
    ) {
        let layout = self.structs.get(sname).expect("sema validated").clone();
        for (fname, fexpr) in fields {
            let (fty, off) = layout.field(fname).expect("sema validated");
            let total_off = base_off + off as i32;
            if let ExprKind::StructInit {
                name: sub_name,
                fields: sub_fields,
                ..
            } = &fexpr.kind
            {
                self.lower_struct_fields_into(ptr, total_off, sub_name, sub_fields);
            } else if matches!(fty, Type::Str | Type::Option(_) | Type::Result(_, _) | Type::Enum(_)) {
                let (w0, w1) = self.lower_pair_expr(fexpr);
                self.emit(Inst::StoreMem {
                    ptr,
                    offset: total_off,
                    src: w0,
                });
                self.emit(Inst::StoreMem {
                    ptr,
                    offset: total_off + 8,
                    src: w1,
                });
            } else {
                let val = self.lower_expr(fexpr);
                self.emit(Inst::StoreMem {
                    ptr,
                    offset: total_off,
                    src: val,
                });
            }
        }
    }

    /// Resolve a potentially chained field access (`r.origin.x`) into `(base_ptr, byte_offset, field_ty)`.
    fn lower_field_addr(&mut self, expr: &Expr) -> (VReg, i32, Type) {
        match &expr.kind {
            ExprKind::Field { base, field } => {
                let (ptr, base_off, base_ty) = self.lower_field_addr(base);
                let sname = match base_ty {
                    Type::Struct(s) => s,
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Struct(s) => s,
                        _ => unreachable!(),
                    },
                    _ => unreachable!(),
                };
                let layout = self.structs.get(&sname).expect("sema validated");
                let (fty, foff) = layout.field(field).expect("sema validated");
                (ptr, base_off + foff as i32, fty.clone())
            }
            ExprKind::Ident(name) => {
                let (slot, bty, is_indirect) = self.lookup_var_ext(name);
                let ptr = self.new_vreg();
                match &bty {
                    Type::Struct(_) if !is_indirect => {
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                    }
                    _ => {
                        self.emit(Inst::LoadSlot { dst: ptr, slot });
                    }
                }
                (ptr, 0, bty)
            }
            _ => {
                let bty = self.infer_expr_type(expr);
                let ptr = self.lower_expr(expr);
                (ptr, 0, bty)
            }
        }
    }
}
