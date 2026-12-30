use std::collections::{HashMap, HashSet};

use crate::ir::*;

use super::{collect_vec_info, find_loop_end};

pub(super) fn eliminate_masked_bounds_checks(func: &mut IrFunc) {
    // 1. Exclude slots that are address-taken or resized.
    let info = collect_vec_info(func);
    let bad_vec = info.bad_vec;
    let mut bad_idx: HashSet<SlotId> = bad_vec.clone();
    let vreg_slot = info.vreg_slot;

    // 2. Find `len_slot` defined once as `vec_len(vslot)` (and never overwritten).
    let mut len_stores: HashMap<SlotId, usize> = HashMap::new();
    let mut len_of_vec: HashMap<SlotId, SlotId> = HashMap::new();
    for bb in &func.blocks {
        let mut vl: HashMap<VReg, SlotId> = HashMap::new();
        for inst in &bb.insts {
            match *inst {
                Inst::VecLen { dst, vec_ptr } => {
                    if let Some(&vs) = vreg_slot.get(&vec_ptr)
                        && !bad_vec.contains(&vs)
                    {
                        vl.insert(dst, vs);
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    *len_stores.entry(slot).or_insert(0) += 1;
                    if let Some(&vs) = vl.get(&src) {
                        len_of_vec.insert(slot, vs);
                    }
                }
                _ => {}
            }
        }
    }
    len_of_vec.retain(|ls, _| len_stores.get(ls).copied().unwrap_or(0) == 1);
    if len_of_vec.is_empty() {
        return;
    }

    // 3. Find `idx_slot` where every `StoreSlot` is masked with `len_slot - 1`
    // (keyed by the underlying vector slot `vs`, so inlined copies of `cap` match!).
    let mut idx_bound: HashMap<SlotId, SlotId> = HashMap::new(); // idx_slot -> vec_slot
    for bb in &func.blocks {
        let mut consts: HashMap<VReg, i64> = HashMap::new();
        let mut len_minus1: HashMap<VReg, SlotId> = HashMap::new();
        let mut masked_by: HashMap<VReg, SlotId> = HashMap::new();
        for inst in &bb.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    consts.insert(dst, val);
                }
                Inst::Sub { dst, lhs, rhs, .. }
                    if consts.get(&rhs) == Some(&1)
                        && let Some(&ls) = vreg_slot.get(&lhs)
                        && let Some(&vs) = len_of_vec.get(&ls) =>
                {
                    len_minus1.insert(dst, vs);
                }
                Inst::BitAnd { dst, lhs, rhs } => {
                    if let Some(&vs) = len_minus1.get(&rhs) {
                        masked_by.insert(dst, vs);
                    } else if let Some(&vs) = len_minus1.get(&lhs) {
                        masked_by.insert(dst, vs);
                    }
                }
                Inst::StoreSlot { slot, src } if !bad_idx.contains(&slot) => {
                    if let Some(&vs) = masked_by.get(&src) {
                        match idx_bound.get(&slot) {
                            None => {
                                idx_bound.insert(slot, vs);
                            }
                            Some(&prev) if prev == vs => {}
                            Some(_) => {
                                bad_idx.insert(slot);
                            }
                        }
                    } else {
                        bad_idx.insert(slot);
                    }
                }
                _ => {}
            }
        }
    }
    idx_bound.retain(|is, _| !bad_idx.contains(is));
    if idx_bound.is_empty() {
        return;
    }

    // 4. Find loops guarded by `step < len_slot` (where `len_slot` is proven > 0 inside the body).
    let bb_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();
    let mut guarded_ranges: Vec<(usize, usize, SlotId)> = Vec::new();
    for (hpos, hb) in func.blocks.iter().enumerate() {
        let (cmp_dst, then_bb) = match hb.term {
            Terminator::CondBr { cond, then_bb, .. } => (cond, then_bb),
            _ => continue,
        };
        let Some(Inst::Cmp {
            dst,
            op: CmpOp::Lt,
            lhs: _,
            rhs,
        }) = hb.insts.last()
        else {
            continue;
        };
        if *dst != cmp_dst {
            continue;
        }
        let Some(&ls) = vreg_slot.get(rhs) else {
            continue;
        };
        if !len_of_vec.contains_key(&ls) {
            continue;
        }
        let Some(&tpos) = bb_pos.get(&then_bb) else {
            continue;
        };
        if tpos <= hpos {
            continue;
        }
        if let Some(max_back) = find_loop_end(&func.blocks, hb.id, tpos, func.blocks.len() - 1) {
            guarded_ranges.push((tpos, max_back, ls));
        }
    }

    // 5. Clear `checked` on `vslot[idx_slot]` inside guarded loop bodies.
    for (start_pos, end_pos, ls) in guarded_ranges {
        let Some(&vs) = len_of_vec.get(&ls) else {
            continue;
        };
        for bb in &mut func.blocks[start_pos..=end_pos] {
            for inst in &mut bb.insts {
                if let Inst::VecGet {
                    vec_ptr,
                    idx,
                    checked,
                    ..
                }
                | Inst::VecSet {
                    vec_ptr,
                    idx,
                    checked,
                    ..
                } = inst
                    && vreg_slot.get(vec_ptr) == Some(&vs)
                    && let Some(&is) = vreg_slot.get(idx)
                    && idx_bound.get(&is) == Some(&vs)
                {
                    *checked = false;
                }
            }
        }
    }
}
