use std::collections::HashMap;

use crate::diag::{Diagnostic, Span};
use crate::ir::*;

/// SysV AMD64 integer argument registers.
#[derive(Debug, Clone, Copy)]
enum ArgReg {
    Rdi,
    Rsi,
    Rdx,
    Rcx,
    R8,
    R9,
}

const ARG_REGS: [ArgReg; 6] = [
    ArgReg::Rdi,
    ArgReg::Rsi,
    ArgReg::Rdx,
    ArgReg::Rcx,
    ArgReg::R8,
    ArgReg::R9,
];

enum FixupTarget {
    Func(String),
    Block(usize, BlockId), // (func_idx, block_id)
    Trap,
}

struct Fixup {
    /// Byte offset of the 32-bit signed displacement to patch.
    patch_offset: usize,
    target: FixupTarget,
}

pub struct AsmOutput {
    pub code: Vec<u8>,
    pub entry_offset: usize,
}

pub fn compile_module(module: &IrModule) -> Result<AsmOutput, Vec<Diagnostic>> {
    let mut enc = Encoder::new();
    let mut diags = Vec::new();

    // _start stub at offset 0: call main; mov rdi, rax; mov eax, 60; syscall
    let entry_offset = enc.len();
    enc.emit_call_fixup(FixupTarget::Func("main".to_string()));
    enc.emit_mov_rdi_rax();
    enc.emit_mov_eax_imm32(60); // Linux x86-64 SYS_exit
    enc.emit_syscall();

    let mut func_offsets: HashMap<String, usize> = HashMap::new();
    let mut block_offsets: HashMap<(usize, BlockId), usize> = HashMap::new();

    for (func_idx, func) in module.funcs.iter().enumerate() {
        if func.params.len() > ARG_REGS.len() {
            diags.push(Diagnostic::new(
                "Z3001",
                format!(
                    "function '{}' has {} parameters (v0.1 supports up to 6)",
                    func.name,
                    func.params.len()
                ),
                Span::new(0, 0),
            ));
            continue;
        }
        func_offsets.insert(func.name.clone(), enc.len());
        compile_func(&mut enc, func_idx, func, &mut block_offsets, &mut diags);
    }

    // Shared hardware trap stub for checked overflow / div-by-zero
    let trap_offset = enc.len();
    enc.emit_ud2();

    // Patch all relative 32-bit fixups
    for fx in enc.fixups {
        let target_addr = match fx.target {
            FixupTarget::Func(name) => *func_offsets.get(&name).unwrap_or(&trap_offset),
            FixupTarget::Block(fi, bi) => *block_offsets.get(&(fi, bi)).unwrap_or(&trap_offset),
            FixupTarget::Trap => trap_offset,
        };
        let next_ip = fx.patch_offset + 4;
        let rel = (target_addr as i64) - (next_ip as i64);
        let rel32 = i32::try_from(rel).expect("branch target out of rel32 range");
        enc.code[fx.patch_offset..fx.patch_offset + 4].copy_from_slice(&rel32.to_le_bytes());
    }

    if diags.is_empty() {
        Ok(AsmOutput {
            code: enc.code,
            entry_offset,
        })
    } else {
        Err(diags)
    }
}

fn compile_func(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
    diags: &mut Vec<Diagnostic>,
) {
    let slot_count = func.num_slots as usize;
    let vreg_count = func.next_vreg as usize;
    let total_words = slot_count + vreg_count;
    // Maintain 16-byte stack alignment for calls inside this function.
    let raw_bytes = total_words * 8;
    let frame_size = (raw_bytes + 15) & !15;

    let slot_disp = |s: SlotId| -> i32 { -(((s.0 as usize) + 1) as i32 * 8) };
    let vreg_disp = |v: VReg| -> i32 { -((slot_count + (v.0 as usize) + 1) as i32 * 8) };

    // Prologue
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    if frame_size > 0 {
        enc.emit_sub_rsp_imm32(frame_size as i32);
    }

    // Spill incoming SysV AMD64 parameter registers into their local slots
    for (i, &(_, slot)) in func.params.iter().enumerate() {
        enc.emit_store_rbp_arg(slot_disp(slot), ARG_REGS[i]);
    }

    for bb in &func.blocks {
        block_offsets.insert((func_idx, bb.id), enc.len());

        for inst in &bb.insts {
            match inst {
                Inst::ConstInt { dst, val } => {
                    enc.emit_mov_rax_imm64(*val);
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::ConstBool { dst, val } => {
                    enc.emit_mov_rax_imm64(if *val { 1 } else { 0 });
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::LoadSlot { dst, slot } => {
                    enc.emit_load_rax_rbp(slot_disp(*slot));
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::StoreSlot { slot, src } => {
                    enc.emit_load_rax_rbp(vreg_disp(*src));
                    enc.emit_store_rbp_rax(slot_disp(*slot));
                }
                Inst::Neg { dst, src } => {
                    enc.emit_load_rax_rbp(vreg_disp(*src));
                    enc.emit_neg_rax();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Not { dst, src } => {
                    enc.emit_load_rax_rbp(vreg_disp(*src));
                    enc.emit_xor_rax_1();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Add {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    enc.emit_load_rax_rbp(vreg_disp(*lhs));
                    enc.emit_load_rcx_rbp(vreg_disp(*rhs));
                    enc.emit_add_rax_rcx();
                    if *check_overflow {
                        enc.emit_jo_fixup(FixupTarget::Trap);
                    }
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Sub {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    enc.emit_load_rax_rbp(vreg_disp(*lhs));
                    enc.emit_load_rcx_rbp(vreg_disp(*rhs));
                    enc.emit_sub_rax_rcx();
                    if *check_overflow {
                        enc.emit_jo_fixup(FixupTarget::Trap);
                    }
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Mul {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    enc.emit_load_rax_rbp(vreg_disp(*lhs));
                    enc.emit_load_rcx_rbp(vreg_disp(*rhs));
                    enc.emit_imul_rax_rcx();
                    if *check_overflow {
                        enc.emit_jo_fixup(FixupTarget::Trap);
                    }
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Div { dst, lhs, rhs } => {
                    enc.emit_load_rax_rbp(vreg_disp(*lhs));
                    enc.emit_load_rcx_rbp(vreg_disp(*rhs));
                    enc.emit_cqo();
                    enc.emit_idiv_rcx();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Rem { dst, lhs, rhs } => {
                    enc.emit_load_rax_rbp(vreg_disp(*lhs));
                    enc.emit_load_rcx_rbp(vreg_disp(*rhs));
                    enc.emit_cqo();
                    enc.emit_idiv_rcx();
                    enc.emit_store_rbp_rdx(vreg_disp(*dst));
                }
                Inst::Cmp { dst, op, lhs, rhs } => {
                    enc.emit_load_rax_rbp(vreg_disp(*lhs));
                    enc.emit_load_rcx_rbp(vreg_disp(*rhs));
                    enc.emit_cmp_rax_rcx();
                    enc.emit_setcc_al(*op);
                    enc.emit_movzx_eax_al();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::Call { dst, callee, args } => {
                    if args.len() > ARG_REGS.len() {
                        diags.push(Diagnostic::new(
                            "Z3001",
                            format!(
                                "call to '{}' has {} arguments (v0.1 supports up to 6)",
                                callee,
                                args.len()
                            ),
                            Span::new(0, 0),
                        ));
                        continue;
                    }
                    for (i, arg) in args.iter().enumerate() {
                        enc.emit_load_arg_rbp(ARG_REGS[i], vreg_disp(*arg));
                    }
                    enc.emit_call_fixup(FixupTarget::Func(callee.clone()));
                    if let Some(d) = dst {
                        enc.emit_store_rbp_rax(vreg_disp(*d));
                    }
                }
            }
        }

        match &bb.term {
            Terminator::Ret(val) => {
                if let Some(v) = val {
                    enc.emit_load_rax_rbp(vreg_disp(*v));
                }
                enc.emit_mov_rsp_rbp();
                enc.emit_pop_rbp();
                enc.emit_ret();
            }
            Terminator::Br(target) => {
                enc.emit_jmp_fixup(FixupTarget::Block(func_idx, *target));
            }
            Terminator::CondBr {
                cond,
                then_bb,
                else_bb,
            } => {
                enc.emit_load_rax_rbp(vreg_disp(*cond));
                enc.emit_test_rax_rax();
                enc.emit_je_fixup(FixupTarget::Block(func_idx, *else_bb));
                enc.emit_jmp_fixup(FixupTarget::Block(func_idx, *then_bb));
            }
            Terminator::Trap(_) => {
                enc.emit_ud2();
            }
            Terminator::Unreachable => {
                enc.emit_ud2();
            }
        }
    }
}

struct Encoder {
    code: Vec<u8>,
    fixups: Vec<Fixup>,
}

impl Encoder {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            fixups: Vec::new(),
        }
    }

    fn len(&self) -> usize {
        self.code.len()
    }

    fn emit(&mut self, bytes: &[u8]) {
        self.code.extend_from_slice(bytes);
    }

    fn emit_i32(&mut self, v: i32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_i64(&mut self, v: i64) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_push_rbp(&mut self) {
        self.emit(&[0x55]);
    }

    fn emit_pop_rbp(&mut self) {
        self.emit(&[0x5D]);
    }

    fn emit_mov_rbp_rsp(&mut self) {
        self.emit(&[0x48, 0x89, 0xE5]);
    }

    fn emit_mov_rsp_rbp(&mut self) {
        self.emit(&[0x48, 0x89, 0xEC]);
    }

    fn emit_sub_rsp_imm32(&mut self, imm: i32) {
        self.emit(&[0x48, 0x81, 0xEC]);
        self.emit_i32(imm);
    }

    fn emit_mov_rdi_rax(&mut self) {
        self.emit(&[0x48, 0x89, 0xC7]);
    }

    fn emit_mov_eax_imm32(&mut self, imm: u32) {
        self.emit(&[0xB8]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_mov_rax_imm64(&mut self, imm: i64) {
        if imm == 0 {
            self.emit(&[0x31, 0xC0]); // xor eax, eax (zero-extends to rax)
        } else {
            self.emit(&[0x48, 0xB8]);
            self.emit_i64(imm);
        }
    }

    fn emit_store_rbp_rax(&mut self, disp: i32) {
        self.emit(&[0x48, 0x89, 0x85]);
        self.emit_i32(disp);
    }

    fn emit_store_rbp_rdx(&mut self, disp: i32) {
        self.emit(&[0x48, 0x89, 0x95]);
        self.emit_i32(disp);
    }

    fn emit_load_rax_rbp(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8B, 0x85]);
        self.emit_i32(disp);
    }

    fn emit_load_rcx_rbp(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8B, 0x8D]);
        self.emit_i32(disp);
    }

    fn emit_store_rbp_arg(&mut self, disp: i32, reg: ArgReg) {
        match reg {
            ArgReg::Rdi => self.emit(&[0x48, 0x89, 0xBD]),
            ArgReg::Rsi => self.emit(&[0x48, 0x89, 0xB5]),
            ArgReg::Rdx => self.emit(&[0x48, 0x89, 0x95]),
            ArgReg::Rcx => self.emit(&[0x48, 0x89, 0x8D]),
            ArgReg::R8 => self.emit(&[0x4C, 0x89, 0x85]),
            ArgReg::R9 => self.emit(&[0x4C, 0x89, 0x8D]),
        }
        self.emit_i32(disp);
    }

    fn emit_load_arg_rbp(&mut self, reg: ArgReg, disp: i32) {
        match reg {
            ArgReg::Rdi => self.emit(&[0x48, 0x8B, 0xBD]),
            ArgReg::Rsi => self.emit(&[0x48, 0x8B, 0xB5]),
            ArgReg::Rdx => self.emit(&[0x48, 0x8B, 0x95]),
            ArgReg::Rcx => self.emit(&[0x48, 0x8B, 0x8D]),
            ArgReg::R8 => self.emit(&[0x4C, 0x8B, 0x85]),
            ArgReg::R9 => self.emit(&[0x4C, 0x8B, 0x8D]),
        }
        self.emit_i32(disp);
    }

    fn emit_add_rax_rcx(&mut self) {
        self.emit(&[0x48, 0x01, 0xC8]);
    }

    fn emit_sub_rax_rcx(&mut self) {
        self.emit(&[0x48, 0x29, 0xC8]);
    }

    fn emit_imul_rax_rcx(&mut self) {
        self.emit(&[0x48, 0x0F, 0xAF, 0xC1]);
    }

    fn emit_cqo(&mut self) {
        self.emit(&[0x48, 0x99]);
    }

    fn emit_idiv_rcx(&mut self) {
        self.emit(&[0x48, 0xF7, 0xF9]);
    }

    fn emit_neg_rax(&mut self) {
        self.emit(&[0x48, 0xF7, 0xD8]);
    }

    fn emit_xor_rax_1(&mut self) {
        self.emit(&[0x48, 0x83, 0xF0, 0x01]);
    }

    fn emit_cmp_rax_rcx(&mut self) {
        self.emit(&[0x48, 0x39, 0xC8]);
    }

    fn emit_setcc_al(&mut self, op: CmpOp) {
        let opcode = match op {
            CmpOp::Eq => 0x94,    // sete
            CmpOp::NotEq => 0x95, // setne
            CmpOp::Lt => 0x9C,    // setl
            CmpOp::LtEq => 0x9E,  // setle
            CmpOp::Gt => 0x9F,    // setg
            CmpOp::GtEq => 0x9D,  // setge
        };
        self.emit(&[0x0F, opcode, 0xC0]);
    }

    fn emit_movzx_eax_al(&mut self) {
        self.emit(&[0x0F, 0xB6, 0xC0]);
    }

    fn emit_test_rax_rax(&mut self) {
        self.emit(&[0x48, 0x85, 0xC0]);
    }

    fn emit_call_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0xE8]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            target,
        });
    }

    fn emit_jmp_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0xE9]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            target,
        });
    }

    fn emit_je_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x84]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            target,
        });
    }

    fn emit_jo_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x80]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            target,
        });
    }

    fn emit_syscall(&mut self) {
        self.emit(&[0x0F, 0x05]);
    }

    fn emit_ud2(&mut self) {
        self.emit(&[0x0F, 0x0B]);
    }

    fn emit_ret(&mut self) {
        self.emit(&[0xC3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_matches_x86_64_bytes() {
        let mut enc = Encoder::new();
        enc.emit_push_rbp();
        enc.emit_mov_rbp_rsp();
        enc.emit_mov_rax_imm64(0);
        enc.emit_syscall();
        enc.emit_ret();
        assert_eq!(
            enc.code,
            vec![0x55, 0x48, 0x89, 0xE5, 0x31, 0xC0, 0x0F, 0x05, 0xC3]
        );
    }
}
