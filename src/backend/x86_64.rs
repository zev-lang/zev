use std::collections::HashMap;

use crate::diag::{Diagnostic, Span};
use crate::ir::*;

const VADDR_BASE: u64 = 0x0040_0000;
const CODE_OFFSET: u64 = 0x1000;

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
    Block(usize, BlockId),
    Trap,
    StrAddr(StrId),
}

struct Fixup {
    /// Byte offset of the displacement or imm64 to patch.
    patch_offset: usize,
    is_abs64: bool,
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

    // Append .rodata string literals right after .text inside the same PT_LOAD segment
    let mut str_offsets: Vec<usize> = Vec::with_capacity(module.strings.len());
    for s in &module.strings {
        str_offsets.push(enc.len());
        enc.emit(s);
    }

    // Patch all fixups (rel32 branches/calls and abs64 rodata string addresses)
    for fx in enc.fixups {
        if fx.is_abs64 {
            let StrId(sid) = match fx.target {
                FixupTarget::StrAddr(id) => id,
                _ => unreachable!(),
            };
            let vaddr = VADDR_BASE + CODE_OFFSET + str_offsets[sid as usize] as u64;
            enc.code[fx.patch_offset..fx.patch_offset + 8].copy_from_slice(&vaddr.to_le_bytes());
        } else {
            let target_addr = match fx.target {
                FixupTarget::Func(name) => *func_offsets.get(&name).unwrap_or(&trap_offset),
                FixupTarget::Block(fi, bi) => *block_offsets.get(&(fi, bi)).unwrap_or(&trap_offset),
                FixupTarget::Trap => trap_offset,
                FixupTarget::StrAddr(_) => unreachable!(),
            };
            let next_ip = fx.patch_offset + 4;
            let rel = (target_addr as i64) - (next_ip as i64);
            let rel32 = i32::try_from(rel).expect("branch target out of rel32 range");
            enc.code[fx.patch_offset..fx.patch_offset + 4].copy_from_slice(&rel32.to_le_bytes());
        }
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
    // Compute byte displacement from rbp for each variable slot (grows downward).
    // Slot occupies [rbp - slot_base_end, rbp - slot_base_start); lowest address is rbp - cumul.
    let mut slot_disps: Vec<i32> = Vec::with_capacity(func.slot_words.len());
    let mut total_words: usize = 0;
    for &words in &func.slot_words {
        total_words += words as usize;
        slot_disps.push(-(total_words as i32 * 8));
    }
    let vreg_base_words = total_words;
    total_words += func.next_vreg as usize;

    // Maintain 16-byte stack alignment for calls inside this function.
    let raw_bytes = total_words * 8;
    let frame_size = (raw_bytes + 15) & !15;

    let slot_disp = |s: SlotId| -> i32 { slot_disps[s.0 as usize] };
    let vreg_disp = |v: VReg| -> i32 { -((vreg_base_words + (v.0 as usize) + 1) as i32 * 8) };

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
                Inst::ConstStrPtr { dst, str_id } => {
                    enc.emit_mov_rax_str_fixup(*str_id);
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::AddrOfSlot { dst, slot } => {
                    enc.emit_lea_rax_rbp(slot_disp(*slot));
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
                Inst::LoadMem { dst, ptr, offset } => {
                    enc.emit_load_rax_rbp(vreg_disp(*ptr));
                    enc.emit_load_rax_mem(*offset);
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::StoreMem { ptr, offset, src } => {
                    enc.emit_load_rax_rbp(vreg_disp(*ptr));
                    enc.emit_load_rcx_rbp(vreg_disp(*src));
                    enc.emit_store_mem_rcx(*offset);
                }
                Inst::WriteStr { dst, ptr, len } => {
                    // Direct Linux x86-64 SYS_write(fd=1, buf=ptr, count=len)
                    enc.emit_load_arg_rbp(ArgReg::Rsi, vreg_disp(*ptr));
                    enc.emit_load_arg_rbp(ArgReg::Rdx, vreg_disp(*len));
                    enc.emit_mov_edi_imm32(1); // stdout
                    enc.emit_mov_eax_imm32(1); // SYS_write
                    enc.emit_syscall();
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::RegionEnter { state_slot } => {
                    // Direct Linux x86-64 SYS_mmap(0, 65536, PROT_RW=3, MAP_PRIVATE|MAP_ANON=0x22, -1, 0)
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_mov_eax_imm32(9); // SYS_mmap
                    enc.emit_xor_edi_edi(); // addr = NULL
                    enc.emit_mov_esi_imm32(65536); // len = 64 KiB
                    enc.emit_mov_edx_imm32(3); // PROT_READ | PROT_WRITE
                    enc.emit_mov_r10d_imm32(0x22); // MAP_PRIVATE | MAP_ANONYMOUS
                    enc.emit_mov_r8_imm64(-1); // fd = -1
                    enc.emit_xor_r9d_r9d(); // offset = 0
                    enc.emit_syscall();
                    // Check mmap failure (negative errno or 0)
                    enc.emit_test_rax_rax();
                    enc.emit_jle_fixup(FixupTarget::Trap);
                    enc.emit_store_rbp_rax(base_disp); // base
                    enc.emit_store_rbp_rax(base_disp + 8); // cursor = base
                }
                Inst::RegionAlloc {
                    dst,
                    state_slot,
                    size,
                } => {
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_rax_rbp(base_disp + 8); // current cursor (returned ptr)
                    enc.emit_lea_rcx_rax(*size); // next cursor = cursor + size
                    enc.emit_load_rdx_rbp(base_disp); // base
                    enc.emit_add_rdx_imm32(65536); // end = base + 64 KiB
                    enc.emit_cmp_rcx_rdx();
                    enc.emit_ja_fixup(FixupTarget::Trap); // OOM trap
                    enc.emit_store_rbp_rcx(base_disp + 8); // update cursor
                    enc.emit_store_rbp_rax(vreg_disp(*dst));
                }
                Inst::RegionExit { state_slot } => {
                    // Direct Linux x86-64 SYS_munmap(base, 65536)
                    let base_disp = slot_disp(*state_slot);
                    enc.emit_load_arg_rbp(ArgReg::Rdi, base_disp);
                    enc.emit_mov_esi_imm32(65536);
                    enc.emit_mov_eax_imm32(11); // SYS_munmap
                    enc.emit_syscall();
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
            Terminator::Trap(_) | Terminator::Unreachable => {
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

    fn emit_mov_edi_imm32(&mut self, imm: u32) {
        self.emit(&[0xBF]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_xor_edi_edi(&mut self) {
        self.emit(&[0x31, 0xFF]); // xor edi, edi
    }

    fn emit_mov_esi_imm32(&mut self, imm: u32) {
        self.emit(&[0xBE]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_mov_edx_imm32(&mut self, imm: u32) {
        self.emit(&[0xBA]);
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_mov_r10d_imm32(&mut self, imm: u32) {
        self.emit(&[0x41, 0xBA]); // mov r10d, imm32
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn emit_mov_r8_imm64(&mut self, imm: i64) {
        self.emit(&[0x49, 0xB8]); // movabs r8, imm64
        self.emit_i64(imm);
    }

    fn emit_xor_r9d_r9d(&mut self) {
        self.emit(&[0x45, 0x31, 0xC9]); // xor r9d, r9d
    }

    fn emit_lea_rcx_rax(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8D, 0x88]); // lea rcx, [rax + disp32]
        self.emit_i32(disp);
    }

    fn emit_load_rdx_rbp(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8B, 0x95]); // mov rdx, [rbp + disp32]
        self.emit_i32(disp);
    }

    fn emit_add_rdx_imm32(&mut self, imm: i32) {
        self.emit(&[0x48, 0x81, 0xC2]); // add rdx, imm32
        self.emit_i32(imm);
    }

    fn emit_cmp_rcx_rdx(&mut self) {
        self.emit(&[0x48, 0x39, 0xD1]); // cmp rcx, rdx
    }

    fn emit_store_rbp_rcx(&mut self, disp: i32) {
        self.emit(&[0x48, 0x89, 0x8D]); // mov [rbp + disp32], rcx
        self.emit_i32(disp);
    }

    fn emit_jle_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x8E]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_ja_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x87]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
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

    fn emit_mov_rax_str_fixup(&mut self, str_id: StrId) {
        self.emit(&[0x48, 0xB8]); // movabs rax, imm64
        let patch_offset = self.len();
        self.emit_i64(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: true,
            target: FixupTarget::StrAddr(str_id),
        });
    }

    fn emit_lea_rax_rbp(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8D, 0x85]); // lea rax, [rbp + disp32]
        self.emit_i32(disp);
    }

    fn emit_load_rax_mem(&mut self, disp: i32) {
        self.emit(&[0x48, 0x8B, 0x80]); // mov rax, [rax + disp32]
        self.emit_i32(disp);
    }

    fn emit_store_mem_rcx(&mut self, disp: i32) {
        self.emit(&[0x48, 0x89, 0x88]); // mov [rax + disp32], rcx
        self.emit_i32(disp);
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
            CmpOp::Eq => 0x94,
            CmpOp::NotEq => 0x95,
            CmpOp::Lt => 0x9C,
            CmpOp::LtEq => 0x9E,
            CmpOp::Gt => 0x9F,
            CmpOp::GtEq => 0x9D,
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
            is_abs64: false,
            target,
        });
    }

    fn emit_jmp_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0xE9]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_je_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x84]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
            target,
        });
    }

    fn emit_jo_fixup(&mut self, target: FixupTarget) {
        self.emit(&[0x0F, 0x80]);
        let patch_offset = self.len();
        self.emit_i32(0);
        self.fixups.push(Fixup {
            patch_offset,
            is_abs64: false,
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
