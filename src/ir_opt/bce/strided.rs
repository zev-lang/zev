use std::collections::{HashMap, HashSet};

use crate::ir::*;

use super::{collect_vec_info, find_loop_end};

pub(super) fn eliminate_block_strided_bounds_checks(func: &mut IrFunc) {
    let info = collect_vec_info(func);
    let bad_vec = info.bad_vec;
    let vreg_slot = info.vreg_slot;

    // 1. Find `len_slot` defined once as `vec_len(vslot)`.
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

    // 2. Track slots initialized to 0 and only incremented by positive constants.
    let mut bad_nonneg: HashSet<SlotId> = HashSet::new();
    let mut nonneg_init: HashSet<SlotId> = HashSet::new();
    for bb in &func.blocks {
        let mut consts: HashMap<VReg, i64> = HashMap::new();
        let mut plus_pos: HashMap<VReg, SlotId> = HashMap::new();
        for inst in &bb.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    consts.insert(dst, val);
                }
                Inst::Add { dst, lhs, rhs, .. } => {
                    if let Some(&c) = consts.get(&rhs)
                        && c > 0
                        && let Some(&s) = vreg_slot.get(&lhs)
                    {
                        plus_pos.insert(dst, s);
                    } else if let Some(&c) = consts.get(&lhs)
                        && c > 0
                        && let Some(&s) = vreg_slot.get(&rhs)
                    {
                        plus_pos.insert(dst, s);
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    if consts.get(&src) == Some(&0) {
                        nonneg_init.insert(slot);
                    } else if plus_pos.get(&src) == Some(&slot) {
                        // ok: s = s + k (k > 0)
                    } else {
                        bad_nonneg.insert(slot);
                    }
                }
                _ => {}
            }
        }
    }

    // 3. Find outer loops guarded by `at + 64 <= len_slot`.
    let bb_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();
    let mut outer_loops: Vec<(usize, usize, SlotId, SlotId)> = Vec::new(); // (tpos, max_back, at_slot, vslot)
    for (hpos, hb) in func.blocks.iter().enumerate() {
        let (cmp_dst, then_bb) = match hb.term {
            Terminator::CondBr { cond, then_bb, .. } => (cond, then_bb),
            _ => continue,
        };
        let Some(Inst::Cmp {
            dst,
            op: CmpOp::LtEq,
            lhs,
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
        let Some(&vs) = len_of_vec.get(&ls) else {
            continue;
        };
        let mut consts: HashMap<VReg, i64> = HashMap::new();
        let mut at_slot: Option<SlotId> = None;
        for inst in &hb.insts {
            match *inst {
                Inst::ConstInt { dst: d, val } => {
                    consts.insert(d, val);
                }
                Inst::Add {
                    dst: d,
                    lhs: a,
                    rhs: b,
                    ..
                } if d == *lhs => {
                    if consts.get(&b) == Some(&64) {
                        at_slot = vreg_slot.get(&a).copied();
                    } else if consts.get(&a) == Some(&64) {
                        at_slot = vreg_slot.get(&b).copied();
                    }
                }
                _ => {}
            }
        }
        let Some(at_s) = at_slot else {
            continue;
        };
        if !nonneg_init.contains(&at_s) || bad_nonneg.contains(&at_s) {
            continue;
        }
        let Some(&tpos) = bb_pos.get(&then_bb) else {
            continue;
        };
        if tpos <= hpos {
            continue;
        }
        if let Some(max_back) = find_loop_end(&func.blocks, hb.id, tpos, func.blocks.len() - 1) {
            outer_loops.push((tpos, max_back, at_s, vs));
        }
    }
    if outer_loops.is_empty() {
        return;
    }

    // 4. Inside each outer loop, find inner loops guarded by `t < 16` where `t >= 0`,
    // and clear `checked` on `vslot[at + (t << 2) + k]` for `0 <= k <= 3`.
    for (o_start, o_end, at_s, vs) in outer_loops {
        for hpos in o_start..=o_end {
            let hb = &func.blocks[hpos];
            let (cmp_dst, then_bb) = match hb.term {
                Terminator::CondBr { cond, then_bb, .. } => (cond, then_bb),
                _ => continue,
            };
            let Some(Inst::Cmp {
                dst,
                op: CmpOp::Lt,
                lhs,
                rhs,
            }) = hb.insts.last()
            else {
                continue;
            };
            if *dst != cmp_dst {
                continue;
            }
            let Some(&t_s) = vreg_slot.get(lhs) else {
                continue;
            };
            if !nonneg_init.contains(&t_s) || bad_nonneg.contains(&t_s) {
                continue;
            }
            let mut is_lt16 = false;
            for inst in &hb.insts {
                if let Inst::ConstInt { dst: d, val: 16 } = *inst
                    && d == *rhs
                {
                    is_lt16 = true;
                }
            }
            if !is_lt16 {
                continue;
            }
            let Some(&tpos) = bb_pos.get(&then_bb) else {
                continue;
            };
            if tpos <= hpos || tpos > o_end {
                continue;
            }
            let Some(max_back) = find_loop_end(&func.blocks, hb.id, tpos, o_end) else {
                continue;
            };
            for bb in &mut func.blocks[tpos..=max_back] {
                let mut consts: HashMap<VReg, i64> = HashMap::new();
                let mut shl2: HashSet<VReg> = HashSet::new();
                let mut base_p: HashSet<VReg> = HashSet::new();
                let mut safe_idx: HashSet<VReg> = HashSet::new();
                let mut t_modified = false;
                for inst in &mut bb.insts {
                    match inst {
                        Inst::StoreSlot { slot, .. } if *slot == t_s || *slot == at_s => {
                            t_modified = true;
                        }
                        Inst::ConstInt { dst, val } => {
                            consts.insert(*dst, *val);
                        }
                        Inst::Shl { dst, lhs, rhs }
                            if !t_modified
                                && vreg_slot.get(lhs) == Some(&t_s)
                                && consts.get(rhs) == Some(&2) =>
                        {
                            shl2.insert(*dst);
                        }
                        Inst::Add { dst, lhs, rhs, .. } if !t_modified => {
                            if (vreg_slot.get(lhs) == Some(&at_s) && shl2.contains(rhs))
                                || (vreg_slot.get(rhs) == Some(&at_s) && shl2.contains(lhs))
                            {
                                base_p.insert(*dst);
                                safe_idx.insert(*dst);
                            } else if (base_p.contains(lhs)
                                && consts.get(rhs).is_some_and(|&c| (0..=3).contains(&c)))
                                || (base_p.contains(rhs)
                                    && consts.get(lhs).is_some_and(|&c| (0..=3).contains(&c)))
                            {
                                safe_idx.insert(*dst);
                            }
                        }
                        Inst::VecGet {
                            vec_ptr,
                            idx,
                            checked,
                            ..
                        } if !t_modified
                            && vreg_slot.get(vec_ptr) == Some(&vs)
                            && safe_idx.contains(idx) =>
                        {
                            *checked = false;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

