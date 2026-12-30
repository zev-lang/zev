use std::collections::{HashMap, HashSet};

use crate::ir::*;

use super::super::encoder::{Encoder, Reg};
use super::super::ARG_REGS;
use super::{fits_i32, invert_cmp};

enum ShrinkRet {
    Param(usize),
    Imm(i64),
}

pub(super) fn emit_shrink_wrap_fast_path(
    enc: &mut Encoder,
    func_idx: usize,
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
    block_offsets: &mut HashMap<(usize, BlockId), usize>,
    skip_blocks: &mut HashSet<BlockId>,
) {
    let Some((cmp_param_idx, cmp_op, cmp_imm, ret_val, then_bb, _slow_bb)) =
        detect_shrink_wrap(func, cross_block_vregs)
    else {
        return;
    };
    let param_reg = ARG_REGS[cmp_param_idx];
    enc.emit_cmp_reg_imm32(param_reg, cmp_imm);
    let jcc_opcode = match invert_cmp(cmp_op) {
        CmpOp::Eq => 0x74,
        CmpOp::NotEq => 0x75,
        CmpOp::Lt => 0x7C,
        CmpOp::LtEq => 0x7E,
        CmpOp::Gt => 0x7F,
        CmpOp::GtEq => 0x7D,
    };
    let jcc_patch = enc.len() + 1;
    enc.emit(&[jcc_opcode, 0x00]); // short rel8 jcc .slow
    match ret_val {
        ShrinkRet::Param(ridx) => enc.emit_mov_rr(Reg::Rax, ARG_REGS[ridx]),
        ShrinkRet::Imm(c) => enc.emit_mov_r_imm64(Reg::Rax, c),
    }
    enc.emit_ret();
    let slow_label = enc.len();
    enc.code[jcc_patch] = (slow_label - (jcc_patch + 1)) as u8;
    skip_blocks.insert(func.blocks[0].id);
    let then_has_other_pred = func.blocks[1..].iter().any(|b| match b.term {
        Terminator::Br(t) => t == then_bb,
        Terminator::CondBr {
            then_bb: tb,
            else_bb: eb,
            ..
        } => tb == then_bb || eb == then_bb,
        _ => false,
    });
    if !then_has_other_pred {
        skip_blocks.insert(then_bb);
    }
    block_offsets.insert((func_idx, func.blocks[0].id), 0);
}

/// Detect a branchless abs pattern: `if x < 0 { x = -x }` where `then_bb` jumps to `else_bb`.
#[allow(clippy::too_many_arguments)]
pub(super) fn detect_abs_diamond(
    func: &IrFunc,
    bb: &BasicBlock,
    inst_count: usize,
    op: CmpOp,
    lhs: VReg,
    rhs: VReg,
    then_bb: BlockId,
    else_bb: BlockId,
) -> Option<SlotId> {
    if !matches!(op, CmpOp::Lt | CmpOp::LtEq) || then_bb == else_bb {
        return None;
    }
    // Verify `rhs` is constant 0 in `bb`.
    let rhs_is_zero = bb.insts[..inst_count]
        .iter()
        .any(|i| matches!(*i, Inst::ConstInt { dst, val: 0 } if dst == rhs));
    if !rhs_is_zero {
        return None;
    }
    // `lhs` must originate from a `LoadSlot` or `StoreSlot` of `slot` in `bb` (no later store).
    let mut def_slot: Option<SlotId> = None;
    for inst in &bb.insts[..inst_count] {
        match *inst {
            Inst::LoadSlot { dst, slot } if dst == lhs => def_slot = Some(slot),
            Inst::StoreSlot { slot, src } if src == lhs => def_slot = Some(slot),
            _ => {}
        }
    }
    let slot = def_slot?;
    // Ensure `then_bb` has only 1 predecessor (from `bb`).
    let mut then_preds = 0usize;
    for b in &func.blocks {
        match b.term {
            Terminator::Br(t) if t == then_bb => then_preds += 1,
            Terminator::CondBr {
                then_bb: tb,
                else_bb: eb,
                ..
            } if tb == then_bb || eb == then_bb => then_preds += 1,
            _ => {}
        }
    }
    if then_preds != 1 {
        return None;
    }
    let tb = func.blocks.iter().find(|b| b.id == then_bb)?;
    if !matches!(tb.term, Terminator::Br(j) if j == else_bb) {
        return None;
    }
    // Check `tb.insts` is purely `slot = -slot`.
    let mut loaded: HashSet<VReg> = HashSet::new();
    let mut negated: HashSet<VReg> = HashSet::new();
    let mut stored = false;
    for inst in &tb.insts {
        match *inst {
            Inst::LoadSlot { dst, slot: s } if s == slot => {
                loaded.insert(dst);
            }
            Inst::Neg { dst, src } if loaded.contains(&src) => {
                negated.insert(dst);
            }
            Inst::StoreSlot { slot: s, src } if s == slot && negated.contains(&src) => {
                stored = true;
            }
            _ => return None,
        }
    }
    if stored { Some(slot) } else { None }
}

/// Detect a branchless parity step diamond:
/// `if (s & 1) == 0 { s = s / 2 } else { s = s * 3 + 1 }` (or inverted with `!= 0`).
#[allow(clippy::too_many_arguments)]
pub(super) fn detect_parity_step_diamond(
    func: &IrFunc,
    slot_regs: &HashMap<SlotId, Reg>,
    bb: &BasicBlock,
    inst_count: usize,
    op: CmpOp,
    lhs: VReg,
    rhs: VReg,
    then_bb: BlockId,
    else_bb: BlockId,
) -> Option<(Reg, BlockId)> {
    if !matches!(op, CmpOp::Eq | CmpOp::NotEq) || then_bb == else_bb {
        return None;
    }
    // Check `bb.insts[..inst_count]` produces `lhs = slot & 1` and `rhs = 0`.
    let mut consts: HashMap<VReg, i64> = HashMap::new();
    let mut loaded_slot: HashMap<VReg, SlotId> = HashMap::new();
    let mut bitand1_slot: HashMap<VReg, SlotId> = HashMap::new();
    for inst in &bb.insts[..inst_count] {
        match *inst {
            Inst::ConstInt { dst, val } => {
                consts.insert(dst, val);
            }
            Inst::LoadSlot { dst, slot } => {
                loaded_slot.insert(dst, slot);
            }
            Inst::BitAnd {
                dst,
                lhs: a,
                rhs: b,
            } => {
                if consts.get(&b) == Some(&1)
                    && let Some(&s) = loaded_slot.get(&a)
                {
                    bitand1_slot.insert(dst, s);
                } else if consts.get(&a) == Some(&1)
                    && let Some(&s) = loaded_slot.get(&b)
                {
                    bitand1_slot.insert(dst, s);
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let slot = if consts.get(&rhs) == Some(&0) {
        *bitand1_slot.get(&lhs)?
    } else if consts.get(&lhs) == Some(&0) {
        *bitand1_slot.get(&rhs)?
    } else {
        return None;
    };
    let sr = *slot_regs.get(&slot)?;

    // Ensure `then_bb` and `else_bb` are only entered from `bb`.
    let (mut then_preds, mut else_preds) = (0usize, 0usize);
    for b in &func.blocks {
        match b.term {
            Terminator::Br(t) => {
                if t == then_bb {
                    then_preds += 1;
                }
                if t == else_bb {
                    else_preds += 1;
                }
            }
            Terminator::CondBr {
                then_bb: tb,
                else_bb: eb,
                ..
            } => {
                if tb == then_bb || eb == then_bb {
                    then_preds += 1;
                }
                if tb == else_bb || eb == else_bb {
                    else_preds += 1;
                }
            }
            _ => {}
        }
    }
    if then_preds != 1 || else_preds != 1 {
        return None;
    }

    let (even_id, odd_id) = if op == CmpOp::Eq {
        (then_bb, else_bb)
    } else {
        (else_bb, then_bb)
    };
    let even_bb = func.blocks.iter().find(|b| b.id == even_id)?;
    let odd_bb = func.blocks.iter().find(|b| b.id == odd_id)?;
    let join_bb = match (&even_bb.term, &odd_bb.term) {
        (Terminator::Br(j1), Terminator::Br(j2)) if j1 == j2 => *j1,
        _ => return None,
    };

    // Match `even_bb`: `slot = slot / 2`.
    let is_div2 = |b: &BasicBlock, s: SlotId| -> bool {
        let mut c: HashMap<VReg, i64> = HashMap::new();
        let mut ls: HashMap<VReg, SlotId> = HashMap::new();
        let mut div2: HashMap<VReg, SlotId> = HashMap::new();
        let mut stored = false;
        for inst in &b.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    c.insert(dst, val);
                }
                Inst::LoadSlot { dst, slot } => {
                    ls.insert(dst, slot);
                }
                Inst::Div { dst, lhs, rhs }
                    if c.get(&rhs) == Some(&2) && ls.get(&lhs) == Some(&s) =>
                {
                    div2.insert(dst, s);
                }
                Inst::StoreSlot { slot, src } if slot == s && div2.get(&src) == Some(&s) => {
                    stored = true;
                }
                _ => return false,
            }
        }
        stored
    };

    // Match `odd_bb`: `slot = slot * 3 + 1` (with `check_overflow: false`).
    let is_3x1 = |b: &BasicBlock, s: SlotId| -> bool {
        let mut c: HashMap<VReg, i64> = HashMap::new();
        let mut ls: HashMap<VReg, SlotId> = HashMap::new();
        let mut mul3: HashMap<VReg, SlotId> = HashMap::new();
        let mut add1: HashMap<VReg, SlotId> = HashMap::new();
        let mut stored = false;
        for inst in &b.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    c.insert(dst, val);
                }
                Inst::LoadSlot { dst, slot } => {
                    ls.insert(dst, slot);
                }
                Inst::Mul {
                    dst,
                    lhs,
                    rhs,
                    check_overflow: false,
                } if (c.get(&rhs) == Some(&3) && ls.get(&lhs) == Some(&s))
                    || (c.get(&lhs) == Some(&3) && ls.get(&rhs) == Some(&s)) =>
                {
                    mul3.insert(dst, s);
                }
                Inst::Add {
                    dst,
                    lhs,
                    rhs,
                    check_overflow: false,
                } if (c.get(&rhs) == Some(&1) && mul3.get(&lhs) == Some(&s))
                    || (c.get(&lhs) == Some(&1) && mul3.get(&rhs) == Some(&s)) =>
                {
                    add1.insert(dst, s);
                }
                Inst::StoreSlot { slot, src } if slot == s && add1.get(&src) == Some(&s) => {
                    stored = true;
                }
                _ => return false,
            }
        }
        stored
    };

    if is_div2(even_bb, slot) && is_3x1(odd_bb, slot) {
        Some((sr, join_bb))
    } else {
        None
    }
}

/// Detect functions whose entry block is solely a parameter-vs-imm32 guard branching to
/// a trivial leaf return block (`return param` or `return const`), with no back-edge to `bb0`.
fn detect_shrink_wrap(
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
) -> Option<(usize, CmpOp, i32, ShrinkRet, BlockId, BlockId)> {
    if func.params.is_empty() || func.params.len() > ARG_REGS.len() || func.blocks.len() < 3 {
        return None;
    }
    let entry = &func.blocks[0];
    if entry.insts.len() != 3 {
        return None;
    }
    let entry_id = entry.id;
    let has_back_edge = func.blocks.iter().any(|b| match b.term {
        Terminator::Br(t) => t == entry_id,
        Terminator::CondBr {
            then_bb, else_bb, ..
        } => then_bb == entry_id || else_bb == entry_id,
        _ => false,
    });
    if has_back_edge {
        return None;
    }
    let (load_dst, load_slot) = match entry.insts[0] {
        Inst::LoadSlot { dst, slot } => (dst, slot),
        _ => return None,
    };
    let (imm_dst, imm_val) = match entry.insts[1] {
        Inst::ConstInt { dst, val } => (dst, val),
        _ => return None,
    };
    let imm32 = fits_i32(imm_val)?;
    let (cmp_dst, cmp_op, cmp_lhs, cmp_rhs) = match entry.insts[2] {
        Inst::Cmp { dst, op, lhs, rhs } => (dst, op, lhs, rhs),
        _ => return None,
    };
    if cmp_lhs != load_dst
        || cmp_rhs != imm_dst
        || cross_block_vregs.contains(&load_dst)
        || cross_block_vregs.contains(&imm_dst)
    {
        return None;
    }
    let (then_bb, else_bb) = match entry.term {
        Terminator::CondBr {
            cond,
            then_bb,
            else_bb,
        } if cond == cmp_dst => (then_bb, else_bb),
        _ => return None,
    };
    let cmp_param_idx = func.params.iter().position(|&(_, s)| s == load_slot)?;

    let then_block = func.blocks.iter().find(|b| b.id == then_bb)?;
    let ret_v = match then_block.term {
        Terminator::Ret(Some(v)) => v,
        _ => return None,
    };
    if then_block.insts.len() != 1 {
        return None;
    }
    let ret_val = match then_block.insts[0] {
        Inst::LoadSlot { dst, slot } if dst == ret_v => {
            let ridx = func.params.iter().position(|&(_, s)| s == slot)?;
            ShrinkRet::Param(ridx)
        }
        Inst::ConstInt { dst, val } if dst == ret_v => ShrinkRet::Imm(val),
        _ => return None,
    };
    let first_slow_bb = func.blocks[1..].iter().find(|b| b.id != then_bb)?.id;
    if first_slow_bb != else_bb {
        return None;
    }
    Some((cmp_param_idx, cmp_op, imm32, ret_val, then_bb, else_bb))
}

