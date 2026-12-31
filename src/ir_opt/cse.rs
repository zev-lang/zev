use std::collections::HashMap;

use crate::ir::*;

use super::dce::{rewrite_inst_uses, rewrite_term_uses};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ExprKey {
    ConstInt(i64),
    ConstBool(bool),
    Neg(VReg),
    Not(VReg),
    Add(VReg, VReg, bool),
    Sub(VReg, VReg, bool),
    Mul(VReg, VReg, bool),
    BitAnd(VReg, VReg),
    BitOr(VReg, VReg),
    BitXor(VReg, VReg),
    Shl(VReg, VReg),
    Shr(VReg, VReg),
    UShr(VReg, VReg),
    RotR32(VReg, u8),
    AddrOfSlot(SlotId),
}

fn canon_pair(a: VReg, b: VReg) -> (VReg, VReg) {
    if a.0 <= b.0 { (a, b) } else { (b, a) }
}

/// Single-block Common Subexpression Elimination (CSE) & redundant `LoadSlot` elimination.
/// Runs strictly within each basic block so no new cross-block VRegs are introduced.
pub(super) fn local_cse(func: &mut IrFunc) {
    let mut addr_taken: std::collections::HashSet<SlotId> = std::collections::HashSet::new();
    let mut def_bb: HashMap<VReg, BlockId> = HashMap::new();
    let mut cross_block_vregs: std::collections::HashSet<VReg> = std::collections::HashSet::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::AddrOfSlot { slot, .. } = *inst {
                addr_taken.insert(slot);
            }
            inst.for_each_def(|d| {
                def_bb.insert(d, bb.id);
            });
        }
    }
    for bb in &func.blocks {
        for inst in &bb.insts {
            inst.for_each_use(|u| {
                if let Some(&db) = def_bb.get(&u)
                    && db != bb.id
                {
                    cross_block_vregs.insert(u);
                }
            });
        }
        bb.term.for_each_use(|u| {
            if let Some(&db) = def_bb.get(&u)
                && db != bb.id
            {
                cross_block_vregs.insert(u);
            }
        });
    }

    for bb in &mut func.blocks {
        let mut exprs: HashMap<ExprKey, VReg> = HashMap::new();
        let mut slot_vals: HashMap<SlotId, VReg> = HashMap::new();
        let mut copies: HashMap<VReg, VReg> = HashMap::new();
        let mut drop_indices: Vec<usize> = Vec::new();

        for (idx, inst) in bb.insts.iter_mut().enumerate() {
            if !copies.is_empty() {
                rewrite_inst_uses(inst, &copies);
            }

            // Track slot values within the block: forward `StoreSlot -> LoadSlot`
            // for non-address-taken slots and deduplicate repeated `LoadSlot`s.
            match inst {
                Inst::StoreSlot { slot, src } => {
                    if !addr_taken.contains(slot) {
                        slot_vals.insert(*slot, *src);
                    } else {
                        slot_vals.remove(slot);
                    }
                    continue;
                }
                Inst::LoadSlot { dst, slot } => {
                    if let Some(&existing) = slot_vals.get(slot) {
                        if !cross_block_vregs.contains(dst) {
                            copies.insert(*dst, existing);
                            drop_indices.push(idx);
                        }
                    } else {
                        slot_vals.insert(*slot, *dst);
                    }
                    continue;
                }
                Inst::Call { .. }
                | Inst::Call2 { .. }
                | Inst::Call3 { .. }
                | Inst::CallIndirect { .. }
                | Inst::StoreMem { .. }
                | Inst::StoreMemN { .. }
                | Inst::VolatileStore { .. } => {
                    // Calls and raw stores could mutate address-taken slots; keep non-address-taken slots.
                    slot_vals.retain(|s, _| !addr_taken.contains(s));
                    continue;
                }
                _ => {}
            }

            let key_dst: Option<(ExprKey, VReg)> = match *inst {
                Inst::ConstInt { dst, val } => Some((ExprKey::ConstInt(val), dst)),
                Inst::ConstBool { dst, val } => Some((ExprKey::ConstBool(val), dst)),
                Inst::AddrOfSlot { dst, slot } => Some((ExprKey::AddrOfSlot(slot), dst)),
                Inst::Neg { dst, src } => Some((ExprKey::Neg(src), dst)),
                Inst::Not { dst, src } => Some((ExprKey::Not(src), dst)),
                Inst::Add {
                    dst,
                    lhs,
                    rhs,
                    check_overflow: false,
                } => {
                    let (a, b) = canon_pair(lhs, rhs);
                    Some((ExprKey::Add(a, b, false), dst))
                }
                Inst::Sub {
                    dst,
                    lhs,
                    rhs,
                    check_overflow: false,
                } => Some((ExprKey::Sub(lhs, rhs, false), dst)),
                Inst::Mul {
                    dst,
                    lhs,
                    rhs,
                    check_overflow: false,
                } => {
                    let (a, b) = canon_pair(lhs, rhs);
                    Some((ExprKey::Mul(a, b, false), dst))
                }
                Inst::BitAnd { dst, lhs, rhs } => {
                    let (a, b) = canon_pair(lhs, rhs);
                    Some((ExprKey::BitAnd(a, b), dst))
                }
                Inst::BitOr { dst, lhs, rhs } => {
                    let (a, b) = canon_pair(lhs, rhs);
                    Some((ExprKey::BitOr(a, b), dst))
                }
                Inst::BitXor { dst, lhs, rhs } => {
                    let (a, b) = canon_pair(lhs, rhs);
                    Some((ExprKey::BitXor(a, b), dst))
                }
                Inst::Shl { dst, lhs, rhs } => Some((ExprKey::Shl(lhs, rhs), dst)),
                Inst::Shr { dst, lhs, rhs } => Some((ExprKey::Shr(lhs, rhs), dst)),
                Inst::UShr { dst, lhs, rhs } => Some((ExprKey::UShr(lhs, rhs), dst)),
                Inst::RotR32 { dst, src, bits } => Some((ExprKey::RotR32(src, bits), dst)),
                _ => None,
            };

            if let Some((key, dst)) = key_dst {
                if let Some(&existing) = exprs.get(&key) {
                    if !cross_block_vregs.contains(&dst) {
                        copies.insert(dst, existing);
                        drop_indices.push(idx);
                    }
                } else {
                    exprs.insert(key, dst);
                }
            }
        }

        if !copies.is_empty() {
            rewrite_term_uses(&mut bb.term, &copies);
        }
        if !drop_indices.is_empty() {
            let mut keep = vec![true; bb.insts.len()];
            for idx in drop_indices {
                keep[idx] = false;
            }
            let mut k = 0;
            bb.insts.retain(|_| {
                let r = keep[k];
                k += 1;
                r
            });
        }
    }
}
