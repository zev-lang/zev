mod builtins_vec;
mod expr;
mod pair;
mod place;
mod stmt;

use std::collections::HashMap;

use crate::ast::*;
use crate::ir::*;
use crate::sema::{EnumLayout, SemaResult, StructLayout};

pub(super) fn norm_enum_ty<V>(ty: &Type, enums: &HashMap<String, V>) -> Type {
    match ty {
        Type::Struct(n) if enums.contains_key(n) => Type::Enum(n.clone()),
        Type::Ref(inner) => Type::Ref(Box::new(norm_enum_ty(inner, enums))),
        Type::Mut(inner) => Type::Mut(Box::new(norm_enum_ty(inner, enums))),
        Type::Vec(inner) => Type::Vec(Box::new(norm_enum_ty(inner, enums))),
        Type::Slice(inner) => Type::Slice(Box::new(norm_enum_ty(inner, enums))),
        Type::Option(inner) => Type::Option(Box::new(norm_enum_ty(inner, enums))),
        Type::Result(ok, err) => Type::Result(
            Box::new(norm_enum_ty(ok, enums)),
            Box::new(norm_enum_ty(err, enums)),
        ),
        Type::Fn(params, ret) => Type::Fn(
            params.iter().map(|p| norm_enum_ty(p, enums)).collect(),
            Box::new(norm_enum_ty(ret, enums)),
        ),
        other => other.clone(),
    }
}

pub fn lower(program: &Program, sema: &SemaResult, check_overflow: bool) -> IrModule {
    lower_with_lines(program, sema, check_overflow, false)
}

pub fn lower_with_lines(
    program: &Program,
    sema: &SemaResult,
    check_overflow: bool,
    record_lines: bool,
) -> IrModule {
    let mut strings: Vec<Vec<u8>> = Vec::new();
    let mut line_starts_cache: HashMap<String, Vec<usize>> = HashMap::new();
    if record_lines {
        for fd in &program.functions {
            if let Some(ref fp) = fd.file
                && !line_starts_cache.contains_key(fp)
                && let Ok(src) = std::fs::read_to_string(fp)
            {
                let mut starts = vec![0usize];
                for (idx, b) in src.bytes().enumerate() {
                    if b == b'\n' {
                        starts.push(idx + 1);
                    }
                }
                line_starts_cache.insert(fp.clone(), starts);
            }
        }
    }
    let mut func_ret_tys: HashMap<String, IrType> = program
        .functions
        .iter()
        .map(|fd| {
            let rt = match &fd.ret_ty {
                Type::Struct(n) if sema.enums.contains_key(n) => IrType::Pair,
                Type::Struct(_) => IrType::Void,
                other => lower_type(other),
            };
            (fd.name.clone(), rt)
        })
        .collect();
    for ef in &program.externs {
        func_ret_tys.insert(ef.name.clone(), lower_type(&ef.ret_ty));
    }
    let mut func_ast_ret_tys: HashMap<String, Type> = program
        .functions
        .iter()
        .map(|fd| (fd.name.clone(), norm_enum_ty(&fd.ret_ty, &sema.enums)))
        .collect();
    for ef in &program.externs {
        func_ast_ret_tys.insert(ef.name.clone(), ef.ret_ty.clone());
    }

    let mut func_param_tys: HashMap<String, Vec<Type>> = program
        .functions
        .iter()
        .map(|fd| {
            let pts = fd
                .params
                .iter()
                .map(|p| norm_enum_ty(&p.ty, &sema.enums))
                .collect();
            (fd.name.clone(), pts)
        })
        .collect();
    for ef in &program.externs {
        func_param_tys.insert(
            ef.name.clone(),
            ef.params.iter().map(|p| p.ty.clone()).collect(),
        );
    }

    let mut funcs = Vec::with_capacity(program.functions.len());
    for f in &program.functions {
        let mut lb = FuncLowerer {
            func: IrFunc {
                name: f.name.clone(),
                export_name: f.export_name.clone(),
                file: f.file.clone(),
                line: f.line,
                params: Vec::new(),
                wasm_params: f
                    .params
                    .iter()
                    .filter_map(|p| wasm_abi_type(&p.ty))
                    .collect(),
                wasm_ret: wasm_abi_type(&f.ret_ty),
                ret_ty: match &f.ret_ty {
                    Type::Struct(n) if sema.enums.contains_key(n) => IrType::Pair,
                    Type::Struct(_) => IrType::Void,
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
            defers: Vec::new(),
            ensures: if check_overflow {
                f.ensures.clone()
            } else {
                Vec::new()
            },
            ret_ty: norm_enum_ty(&f.ret_ty, &sema.enums),
            sret_slot: None,
            check_overflow,
            record_lines,
            cur_line: f.line,
            cur_file_line_starts: if record_lines {
                f.file.as_ref().and_then(|fp| line_starts_cache.get(fp))
            } else {
                None
            },
            func_ret_tys: &func_ret_tys,
            func_ast_ret_tys: &func_ast_ret_tys,
            func_param_tys: &func_param_tys,
            structs: &sema.structs,
            enums: &sema.enums,
            strings: &mut strings,
        };
        let entry = lb.new_block();
        lb.cur_bb = entry;

        if lb.ret_ty.is_sret_ty() || matches!(lb.ret_ty, Type::Struct(_)) {
            let sret_slot = lb.new_slot(1);
            lb.func.params.push((IrType::Ptr, sret_slot));
            lb.sret_slot = Some(sret_slot);
        }

        for p in &f.params {
            let pty = norm_enum_ty(&p.ty, &sema.enums);
            if pty.is_triple_ty() {
                let s0 = lb.new_slot(1);
                let s1 = lb.new_slot(1);
                let s2 = lb.new_slot(1);
                lb.func.params.push((IrType::I64, s0));
                lb.func.params.push((IrType::I64, s1));
                lb.func.params.push((IrType::I64, s2));
                let triple_slot = lb.new_slot(3);
                let t = lb.new_vreg();
                let w1 = lb.new_vreg();
                let w2 = lb.new_vreg();
                let ptr = lb.new_vreg();
                lb.emit(Inst::LoadSlot { dst: t, slot: s0 });
                lb.emit(Inst::LoadSlot { dst: w1, slot: s1 });
                lb.emit(Inst::LoadSlot { dst: w2, slot: s2 });
                lb.emit(Inst::AddrOfSlot {
                    dst: ptr,
                    slot: triple_slot,
                });
                lb.emit(Inst::StoreMem {
                    ptr,
                    offset: 0,
                    src: t,
                });
                lb.emit(Inst::StoreMem {
                    ptr,
                    offset: 8,
                    src: w1,
                });
                lb.emit(Inst::StoreMem {
                    ptr,
                    offset: 16,
                    src: w2,
                });
                lb.define_var(p.name.clone(), triple_slot, pty);
            } else if matches!(
                pty,
                Type::Enum(_) | Type::Option(_) | Type::Result(_, _) | Type::Str | Type::Slice(_)
            ) {
                let tag_slot = lb.new_slot(1);
                let val_slot = lb.new_slot(1);
                lb.func.params.push((IrType::I64, tag_slot));
                lb.func.params.push((IrType::I64, val_slot));
                let pair_slot = lb.new_slot(2);
                let t = lb.new_vreg();
                let v = lb.new_vreg();
                let ptr = lb.new_vreg();
                lb.emit(Inst::LoadSlot {
                    dst: t,
                    slot: tag_slot,
                });
                lb.emit(Inst::LoadSlot {
                    dst: v,
                    slot: val_slot,
                });
                lb.emit(Inst::AddrOfSlot {
                    dst: ptr,
                    slot: pair_slot,
                });
                lb.emit(Inst::StoreMem {
                    ptr,
                    offset: 0,
                    src: t,
                });
                lb.emit(Inst::StoreMem {
                    ptr,
                    offset: 8,
                    src: v,
                });
                lb.define_var(p.name.clone(), pair_slot, pty);
            } else if matches!(pty, Type::Struct(_)) {
                let slot = lb.new_slot(1);
                lb.func.params.push((IrType::Ptr, slot));
                lb.define_var_ext(p.name.clone(), slot, pty, true);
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

        let is_result_main = f.name == "main"
            && matches!(
                &f.ret_ty,
                Type::Result(ok, err) if **ok == Type::I64 && **err == Type::I64
            );
        if is_result_main {
            let user_main_name = "__zev_user_main".to_string();
            let mut user_main = lb.func;
            user_main.name = user_main_name.clone();
            funcs.push(user_main);

            let wrap = IrFunc {
                name: "main".to_string(),
                export_name: f.export_name.clone(),
                file: f.file.clone(),
                line: f.line,
                params: Vec::new(),
                wasm_params: Vec::new(),
                wasm_ret: Some(WasmAbiType {
                    is_i32: false,
                    is_signed: true,
                }),
                ret_ty: IrType::I64,
                slot_words: Vec::new(),
                next_vreg: 3,
                blocks: vec![
                    BasicBlock {
                        id: BlockId(0),
                        insts: vec![Inst::Call2 {
                            dst_tag: VReg(0),
                            dst_val: VReg(1),
                            callee: user_main_name,
                            args: Vec::new(),
                        }],
                        inst_lines: vec![f.line],
                        term: Terminator::CondBr {
                            cond: VReg(0),
                            then_bb: BlockId(1),
                            else_bb: BlockId(2),
                        },
                    },
                    BasicBlock {
                        id: BlockId(1),
                        insts: Vec::new(),
                        inst_lines: Vec::new(),
                        term: Terminator::Ret(Some(VReg(1))),
                    },
                    BasicBlock {
                        id: BlockId(2),
                        insts: Vec::new(),
                        inst_lines: Vec::new(),
                        term: Terminator::CondBr {
                            cond: VReg(1),
                            then_bb: BlockId(3),
                            else_bb: BlockId(4),
                        },
                    },
                    BasicBlock {
                        id: BlockId(3),
                        insts: Vec::new(),
                        inst_lines: Vec::new(),
                        term: Terminator::Ret(Some(VReg(1))),
                    },
                    BasicBlock {
                        id: BlockId(4),
                        insts: vec![Inst::ConstInt {
                            dst: VReg(2),
                            val: 1,
                        }],
                        inst_lines: vec![f.line],
                        term: Terminator::Ret(Some(VReg(2))),
                    },
                ],
            };
            funcs.push(wrap);
        } else {
            funcs.push(lb.func);
        }
    }
    let externs = program.externs.iter().map(|e| e.name.clone()).collect();
    let extern_imports = program
        .externs
        .iter()
        .map(|e| IrExternImport {
            module: e.abi.clone(),
            name: e.name.clone(),
            params: e
                .params
                .iter()
                .filter_map(|p| wasm_abi_type(&p.ty))
                .collect(),
            ret: wasm_abi_type(&e.ret_ty),
        })
        .collect();
    IrModule {
        strings,
        externs,
        extern_imports,
        funcs,
    }
}

fn wasm_abi_type(ty: &Type) -> Option<WasmAbiType> {
    match ty {
        Type::Unit => None,
        Type::I8 | Type::I16 | Type::I32 => Some(WasmAbiType {
            is_i32: true,
            is_signed: true,
        }),
        Type::U8 | Type::U16 | Type::U32 | Type::Bool => Some(WasmAbiType {
            is_i32: true,
            is_signed: false,
        }),
        _ => Some(WasmAbiType {
            is_i32: false,
            is_signed: true,
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ValueRepr {
    Scalar,
    Pair,
    Triple,
    Sret(u32),
}

pub(super) fn lower_type(ty: &Type) -> IrType {
    match ty {
        Type::I64
        | Type::Isize
        | Type::I32
        | Type::I16
        | Type::I8
        | Type::U64
        | Type::Usize
        | Type::U32
        | Type::U16
        | Type::U8
        | Type::F64
        | Type::F32 => IrType::I64,
        Type::Bool => IrType::Bool,
        t if t.is_sret_ty() => IrType::Void,
        t if t.is_triple_ty() => IrType::Triple,
        Type::Option(_) | Type::Result(_, _) | Type::Enum(_) | Type::Str | Type::Slice(_) => {
            IrType::Pair
        }
        Type::Struct(_)
        | Type::Vec(_)
        | Type::StrBuf
        | Type::Ref(_)
        | Type::Mut(_)
        | Type::Fn(_, _) => IrType::Ptr,
        Type::Unit => IrType::Void,
        Type::TypeParam(n) => panic!("unmonomorphized type param '{}'", n),
    }
}

#[derive(Clone)]
pub(super) struct VarBinding {
    pub(super) slot: SlotId,
    pub(super) ty: Type,
    /// True if this slot holds a pointer to a struct (e.g. region-allocated) rather than inline bytes.
    pub(super) is_indirect: bool,
}

pub(super) struct LoopTargets {
    pub(super) break_bb: BlockId,
    pub(super) continue_bb: BlockId,
    pub(super) defer_depth: usize,
}

pub(super) struct ActiveRegion {
    pub(super) name: String,
    pub(super) state_slot: SlotId,
}

pub(super) struct FuncLowerer<'a> {
    pub(super) func: IrFunc,
    pub(super) cur_bb: BlockId,
    pub(super) scopes: Vec<HashMap<String, VarBinding>>,
    pub(super) loops: Vec<LoopTargets>,
    pub(super) regions: Vec<ActiveRegion>,
    pub(super) defers: Vec<Vec<Block>>,
    pub(super) ensures: Vec<Expr>,
    pub(super) ret_ty: Type,
    pub(super) sret_slot: Option<SlotId>,
    pub(super) check_overflow: bool,
    pub(super) record_lines: bool,
    pub(super) cur_line: u32,
    pub(super) cur_file_line_starts: Option<&'a Vec<usize>>,
    pub(super) func_ret_tys: &'a HashMap<String, IrType>,
    pub(super) func_ast_ret_tys: &'a HashMap<String, Type>,
    pub(super) func_param_tys: &'a HashMap<String, Vec<Type>>,
    pub(super) structs: &'a HashMap<String, StructLayout>,
    pub(super) enums: &'a HashMap<String, EnumLayout>,
    pub(super) strings: &'a mut Vec<Vec<u8>>,
}

impl<'a> FuncLowerer<'a> {
    pub(super) fn new_vreg(&mut self) -> VReg {
        let v = VReg(self.func.next_vreg);
        self.func.next_vreg += 1;
        v
    }

    pub(super) fn new_slot(&mut self, words: u32) -> SlotId {
        let s = SlotId(self.func.slot_words.len() as u32);
        self.func.slot_words.push(words.max(1));
        s
    }

    pub(super) fn intern_str(&mut self, s: &str) -> (StrId, i64) {
        let id = StrId(self.strings.len() as u32);
        let bytes = s.as_bytes().to_vec();
        let len = bytes.len() as i64;
        self.strings.push(bytes);
        (id, len)
    }

    pub(super) fn new_block(&mut self) -> BlockId {
        let id = BlockId(self.func.blocks.len() as u32);
        self.func.blocks.push(BasicBlock {
            id,
            insts: Vec::new(),
            inst_lines: Vec::new(),
            term: Terminator::Unreachable,
        });
        id
    }

    pub(super) fn set_stmt_line(&mut self, span: crate::diag::Span) {
        if !self.record_lines {
            return;
        }
        if let Some(starts) = self.cur_file_line_starts {
            let off = span.start as usize;
            let idx = starts.partition_point(|&s| s <= off);
            self.cur_line = idx.max(1) as u32;
        }
    }

    pub(super) fn value_repr(&self, ty: &Type) -> ValueRepr {
        match ty {
            Type::Struct(n) if self.enums.contains_key(n) => ValueRepr::Pair,
            Type::Struct(_) => ValueRepr::Sret(self.option_result_words(ty)),
            t if t.is_sret_ty() => ValueRepr::Sret(self.option_result_words(t)),
            t if t.is_triple_ty() => ValueRepr::Triple,
            Type::Str | Type::Slice(_) | Type::Option(_) | Type::Result(_, _) | Type::Enum(_) => {
                ValueRepr::Pair
            }
            _ => ValueRepr::Scalar,
        }
    }

    pub(super) fn slot_addr_or_load(&mut self, slot: SlotId, is_indirect: bool) -> VReg {
        let ptr = self.new_vreg();
        if is_indirect {
            self.emit(Inst::LoadSlot { dst: ptr, slot });
        } else {
            self.emit(Inst::AddrOfSlot { dst: ptr, slot });
        }
        ptr
    }

    pub(super) fn emit_store_words(&mut self, ptr: VReg, words: &[VReg]) {
        for (i, &src) in words.iter().enumerate() {
            self.emit(Inst::StoreMem {
                ptr,
                offset: (i * 8) as i32,
                src,
            });
        }
    }

    pub(super) fn store_expr_into_slot(
        &mut self,
        slot: SlotId,
        is_indirect: bool,
        ty: &Type,
        expr: &Expr,
    ) {
        match self.value_repr(ty) {
            ValueRepr::Sret(_) => {
                let ptr = self.slot_addr_or_load(slot, is_indirect);
                self.lower_sret_into(ptr, expr, ty);
            }
            ValueRepr::Triple => {
                let (w0, w1, w2) = self.lower_triple_expr(expr);
                let ptr = self.new_vreg();
                self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                self.emit_store_words(ptr, &[w0, w1, w2]);
            }
            ValueRepr::Pair => {
                let (w0, w1) = self.lower_pair_expr(expr);
                let ptr = self.new_vreg();
                self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                self.emit_store_words(ptr, &[w0, w1]);
            }
            ValueRepr::Scalar => {
                let val = self.lower_expr(expr);
                self.emit(Inst::StoreSlot { slot, src: val });
            }
        }
    }

    pub(super) fn cur_block(&mut self) -> &mut BasicBlock {
        &mut self.func.blocks[self.cur_bb.0 as usize]
    }

    pub(super) fn emit(&mut self, inst: Inst) {
        if matches!(self.cur_block().term, Terminator::Unreachable) {
            let line = self.cur_line;
            let rec = self.record_lines;
            let bb = self.cur_block();
            bb.insts.push(inst);
            if rec {
                bb.inst_lines.push(line);
            }
        }
    }

    pub(super) fn set_term(&mut self, term: Terminator) {
        if matches!(self.cur_block().term, Terminator::Unreachable) {
            self.cur_block().term = term;
        }
    }

    pub(super) fn is_terminated(&self) -> bool {
        !matches!(
            self.func.blocks[self.cur_bb.0 as usize].term,
            Terminator::Unreachable
        )
    }

    pub(super) fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    pub(super) fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    pub(super) fn define_var(&mut self, name: String, slot: SlotId, ty: Type) {
        self.define_var_ext(name, slot, ty, false);
    }

    pub(super) fn define_var_ext(
        &mut self,
        name: String,
        slot: SlotId,
        ty: Type,
        is_indirect: bool,
    ) {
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

    pub(super) fn lookup_var(&self, name: &str) -> (SlotId, Type) {
        let (slot, ty, _) = self.lookup_var_ext(name);
        (slot, ty)
    }

    pub(super) fn lookup_var_ext(&self, name: &str) -> (SlotId, Type, bool) {
        for scope in self.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return (b.slot, b.ty.clone(), b.is_indirect);
            }
        }
        panic!("sema should have validated variable '{}'", name);
    }

    pub(super) fn lookup_region_slot(&self, name: &str) -> SlotId {
        for r in self.regions.iter().rev() {
            if r.name == name {
                return r.state_slot;
            }
        }
        panic!("sema should have validated region '{}'", name);
    }

    pub(super) fn run_defers_from(&mut self, from_depth: usize) {
        if self.defers.len() <= from_depth {
            return;
        }
        let saved: Vec<Vec<Block>> = self.defers[from_depth..].to_vec();
        let keep: Vec<Vec<Block>> = self.defers[..from_depth].to_vec();
        let prev_defers = std::mem::replace(&mut self.defers, keep);
        for scope in saved.into_iter().rev() {
            for body in scope.into_iter().rev() {
                if self.is_terminated() {
                    break;
                }
                self.lower_block(&body);
            }
        }
        self.defers = prev_defers;
    }

    pub(super) fn emit_load_field(
        &mut self,
        dst: VReg,
        ptr: VReg,
        offset: i32,
        fty: &Type,
        struct_name: Option<&str>,
    ) {
        let is_c = struct_name
            .and_then(|n| self.structs.get(n))
            .is_some_and(|l| l.c_layout.is_some());
        if is_c
            && let Some((sz, _)) = fty.c_scalar_size_align()
            && sz < 8
        {
            let signed = matches!(fty, Type::I8 | Type::I16 | Type::I32);
            let is_f32 = *fty == Type::F32;
            self.emit(Inst::LoadMemN {
                dst,
                ptr,
                offset,
                width: sz as u8,
                signed,
                is_f32,
            });
            return;
        }
        self.emit(Inst::LoadMem { dst, ptr, offset });
    }

    pub(super) fn emit_store_field(
        &mut self,
        ptr: VReg,
        offset: i32,
        src: VReg,
        fty: &Type,
        struct_name: Option<&str>,
    ) {
        let is_c = struct_name
            .and_then(|n| self.structs.get(n))
            .is_some_and(|l| l.c_layout.is_some());
        if is_c
            && let Some((sz, _)) = fty.c_scalar_size_align()
            && sz < 8
        {
            let is_f32 = *fty == Type::F32;
            self.emit(Inst::StoreMemN {
                ptr,
                offset,
                src,
                width: sz as u8,
                is_f32,
            });
            return;
        }
        self.emit(Inst::StoreMem { ptr, offset, src });
    }

    pub(super) fn lower_block(&mut self, block: &Block) {
        self.push_scope();
        self.defers.push(Vec::new());
        for stmt in &block.stmts {
            if self.is_terminated() {
                break;
            }
            self.lower_stmt(stmt);
        }
        let scope_defers = self.defers.pop().unwrap_or_default();
        if !self.is_terminated() {
            for body in scope_defers.into_iter().rev() {
                if self.is_terminated() {
                    break;
                }
                self.lower_block(&body);
            }
        }
        self.pop_scope();
    }
}
