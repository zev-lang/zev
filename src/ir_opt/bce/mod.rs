mod const_idx;
mod fill;
mod hoist;
mod masked;
mod range_guards;
mod strided;

use std::collections::{HashMap, HashSet};

use crate::ir::*;

pub(super) use fill::optimize_counted_vec_fill;
pub(super) use hoist::hoist_vec_data_ptrs;
pub(super) use range_guards::hoist_loop_range_guards;

use const_idx::hoist_const_index_bounds_checks;
use masked::eliminate_masked_bounds_checks;
use strided::eliminate_block_strided_bounds_checks;

/// Shared slot/vec-alias facts used by BCE passes.
pub(super) struct VecInfo {
    pub(super) bad_vec: HashSet<SlotId>,
    pub(super) vreg_slot: HashMap<VReg, SlotId>,
}

/// Collect `vreg -> slot` from `LoadSlot` and mark address-taken or resized `Vec` slots.
pub(super) fn collect_vec_info(func: &IrFunc) -> VecInfo {
    let mut bad_vec: HashSet<SlotId> = HashSet::new();
    let mut vreg_slot: HashMap<VReg, SlotId> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::AddrOfSlot { slot, .. } = *inst {
                bad_vec.insert(slot);
            }
            if let Inst::LoadSlot { dst, slot } = *inst {
                vreg_slot.insert(dst, slot);
            }
        }
    }
    for bb in &func.blocks {
        for inst in &bb.insts {
            match *inst {
                Inst::VecPush { vec_ptr, .. }
                | Inst::VecPop { vec_ptr, .. }
                | Inst::VecClear { vec_ptr } => {
                    if let Some(&s) = vreg_slot.get(&vec_ptr) {
                        bad_vec.insert(s);
                    }
                }
                _ => {}
            }
        }
    }
    VecInfo { bad_vec, vreg_slot }
}

/// Given a loop header `head_id` and body start index `tpos`, return the last block
/// index (within `..=limit`) that has a back-edge to `head_id`.
pub(super) fn find_loop_end(
    blocks: &[BasicBlock],
    head_id: BlockId,
    tpos: usize,
    limit: usize,
) -> Option<usize> {
    let mut max_back = tpos;
    let mut found = false;
    for (p, b) in blocks.iter().enumerate().take(limit + 1).skip(tpos) {
        if matches!(b.term, Terminator::Br(t) if t == head_id)
            || matches!(
                b.term,
                Terminator::CondBr { then_bb: tb, else_bb: eb, .. }
                    if tb == head_id || eb == head_id
            )
        {
            max_back = p;
            found = true;
        }
    }
    found.then_some(max_back)
}

/// Conservative bounds-check elimination for loops iterating `i = 0; while i < vec_len(v)`.
/// Only clears `checked` on `VecGet`/`VecSet` when `0 <= idx < vec_len(v)` is strictly proven.
pub(super) fn eliminate_bounds_checks(func: &mut IrFunc) {
    let bb_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();

    // Step 1: track slots assigned strictly once from `VecLen(LoadSlot(vec_slot))`
    // and collect slots whose address is taken or whose Vec length may change.
    let mut vec_origin: HashMap<VReg, SlotId> = HashMap::new();
    let mut vec_len_vreg: HashMap<VReg, SlotId> = HashMap::new();
    let mut len_slot_def: HashMap<SlotId, SlotId> = HashMap::new();
    let mut len_slot_stores: HashMap<SlotId, usize> = HashMap::new();
    let mut mutated_vecs: HashSet<SlotId> = HashSet::new();
    let mut pinned: HashSet<SlotId> = HashSet::new();
    let mut const_ints: HashMap<VReg, i64> = HashMap::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    const_ints.insert(dst, val);
                }
                Inst::AddrOfSlot { slot, .. } => {
                    pinned.insert(slot);
                }
                Inst::LoadSlot { dst, slot } => {
                    vec_origin.insert(dst, slot);
                }
                Inst::VecLen { dst, vec_ptr } => {
                    if let Some(&vslot) = vec_origin.get(&vec_ptr) {
                        vec_len_vreg.insert(dst, vslot);
                    }
                }
                Inst::VecPush { vec_ptr, .. }
                | Inst::VecPop { vec_ptr, .. }
                | Inst::VecClear { vec_ptr } => {
                    if let Some(&vslot) = vec_origin.get(&vec_ptr) {
                        mutated_vecs.insert(vslot);
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    *len_slot_stores.entry(slot).or_insert(0) += 1;
                    if let Some(&vslot) = vec_len_vreg.get(&src) {
                        len_slot_def.insert(slot, vslot);
                    }
                    // Overwriting a vec slot conservatively marks it mutated.
                    mutated_vecs.insert(slot);
                }
                _ => {}
            }
        }
    }

    // Keep only bound slots assigned once from VecLen(v) where `v` is never mutated after init.
    // Note: `v` is always assigned once before VecLen in normal code, so allow StoreSlot only
    // when VecPush/VecPop/VecClear never touch `v` and `v` has <= 1 StoreSlot.
    let mut vec_resized: HashSet<SlotId> = HashSet::new();
    let mut vec_stores: HashMap<SlotId, usize> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            match *inst {
                Inst::VecPush { vec_ptr, .. }
                | Inst::VecPop { vec_ptr, .. }
                | Inst::VecClear { vec_ptr } => {
                    if let Some(&vslot) = vec_origin.get(&vec_ptr) {
                        vec_resized.insert(vslot);
                    }
                }
                Inst::StoreSlot { slot, .. } => {
                    *vec_stores.entry(slot).or_insert(0) += 1;
                }
                _ => {}
            }
        }
    }
    let _ = mutated_vecs;

    let mut proven_bound: HashMap<SlotId, SlotId> = HashMap::new();
    for (bound_slot, vslot) in len_slot_def {
        let is_param = func.params.iter().any(|&(_, ps)| ps == vslot);
        let max_stores = if is_param { 0 } else { 1 };
        if !pinned.contains(&bound_slot)
            && !pinned.contains(&vslot)
            && len_slot_stores.get(&bound_slot).copied().unwrap_or(0) == 1
            && !vec_resized.contains(&vslot)
            && vec_stores.get(&vslot).copied().unwrap_or(0) <= max_stores
        {
            proven_bound.insert(bound_slot, vslot);
        }
    }
    if proven_bound.is_empty() {
        return;
    }

    // Step 1b: recognize entry-block early-return length guards:
    //   `if other_vec.len() < bound_slot { return }`
    // Any unresized `other_vec` checked this way satisfies `other_vec.len() >= bound_slot`
    // everywhere reachable after `bb0`'s else branch.
    let mut proven_extra: HashMap<SlotId, Vec<SlotId>> = HashMap::new();
    if let Some(entry) = func.blocks.first()
        && let Terminator::CondBr {
            cond, then_bb, ..
        } = entry.term
        && let Some(&then_pos) = bb_pos.get(&then_bb)
        && matches!(func.blocks[then_pos].term, Terminator::Ret(_))
        && let Some(Inst::Cmp {
            op: CmpOp::Lt,
            lhs,
            rhs,
            ..
        }) = entry
            .insts
            .iter()
            .rev()
            .find(|i| matches!(i, Inst::Cmp { dst, .. } if *dst == cond))
        && let Some(bound_slot) = vec_origin.get(rhs).copied().or_else(|| {
            entry.insts.iter().rev().find_map(|i| match *i {
                Inst::StoreSlot { slot, src } if src == *rhs => Some(slot),
                _ => None,
            })
        })
        && proven_bound.contains_key(&bound_slot)
        && let Some(Inst::VecLen { vec_ptr, .. }) = entry
            .insts
            .iter()
            .rev()
            .find(|i| matches!(i, Inst::VecLen { dst, .. } if *dst == *lhs))
        && let Some(&other_vslot) = vec_origin.get(vec_ptr)
    {
        let is_param = func.params.iter().any(|&(_, ps)| ps == other_vslot);
        let max_stores = if is_param { 0 } else { 1 };
        if !pinned.contains(&other_vslot)
            && !vec_resized.contains(&other_vslot)
            && vec_stores.get(&other_vslot).copied().unwrap_or(0) <= max_stores
        {
            proven_extra
                .entry(bound_slot)
                .or_default()
                .push(other_vslot);
        }
    }

    // Step 2: collect index slots whose every store is either a non-negative const or `idx + k (k > 0)`.
    let slot_is_nonneg_monotonic = |idx_slot: SlotId| -> bool {
        if pinned.contains(&idx_slot) {
            return false;
        }
        let mut saw_store = false;
        let mut add_defs: HashMap<VReg, (VReg, VReg)> = HashMap::new();
        for bb in &func.blocks {
            for inst in &bb.insts {
                if let Inst::Add { dst, lhs, rhs, .. } = *inst {
                    add_defs.insert(dst, (lhs, rhs));
                }
            }
        }
        for bb in &func.blocks {
            for inst in &bb.insts {
                if let Inst::StoreSlot { slot, src } = *inst
                    && slot == idx_slot
                {
                    saw_store = true;
                    if let Some(&c) = const_ints.get(&src)
                        && c >= 0
                    {
                        continue;
                    }
                    if let Some(&(lhs, rhs)) = add_defs.get(&src) {
                        let lhs_self = vec_origin.get(&lhs) == Some(&idx_slot);
                        let rhs_self = vec_origin.get(&rhs) == Some(&idx_slot);
                        let ok = (lhs_self && const_ints.get(&rhs).is_some_and(|&k| k > 0))
                            || (rhs_self && const_ints.get(&lhs).is_some_and(|&k| k > 0));
                        if ok {
                            continue;
                        }
                    }
                    return false;
                }
            }
        }
        saw_store
    };

    // Step 3: find natural loops `header -> then_bb ..= back -> header` guarded by `idx < bound`.
    let mut proven_ranges: Vec<(usize, usize, SlotId, SlotId)> = Vec::new();
    for (hpos, bb) in func.blocks.iter().enumerate() {
        let Terminator::CondBr { cond, then_bb, .. } = bb.term else {
            continue;
        };
        let Some(&tpos) = bb_pos.get(&then_bb) else {
            continue;
        };
        if tpos <= hpos {
            continue;
        }
        let Some(Inst::Cmp {
            dst,
            op: CmpOp::Lt,
            lhs,
            rhs,
        }) = bb
            .insts
            .iter()
            .rev()
            .find(|i| matches!(i, Inst::Cmp { dst, .. } if *dst == cond))
        else {
            continue;
        };
        let _ = dst;
        let Some(&idx_slot) = vec_origin.get(lhs) else {
            continue;
        };
        let Some(&bound_slot) = vec_origin.get(rhs) else {
            continue;
        };
        let Some(&vslot) = proven_bound.get(&bound_slot) else {
            continue;
        };
        if !slot_is_nonneg_monotonic(idx_slot) {
            continue;
        }
        // Find the furthest back-edge to this header block.
        let mut max_back = tpos;
        let mut found_back = false;
        for (p, cand) in func.blocks.iter().enumerate().skip(tpos) {
            let jumps_to_h = match cand.term {
                Terminator::Br(t) => t == bb.id,
                Terminator::CondBr {
                    then_bb: a,
                    else_bb: b,
                    ..
                } => a == bb.id || b == bb.id,
                _ => false,
            };
            if jumps_to_h {
                max_back = p;
                found_back = true;
            }
        }
        if found_back {
            proven_ranges.push((tpos, max_back, idx_slot, vslot));
            if let Some(extras) = proven_extra.get(&bound_slot) {
                for &ev in extras {
                    proven_ranges.push((tpos, max_back, idx_slot, ev));
                }
            }
        }
    }

    // Step 4: clear `checked` on matching VecGet/VecSet inside each proven loop body,
    // before `idx_slot` is modified within the same basic block.
    for (start_pos, end_pos, idx_slot, vslot) in proven_ranges {
        for bb in &mut func.blocks[start_pos..=end_pos] {
            let mut idx_modified = false;
            for inst in &mut bb.insts {
                match inst {
                    Inst::StoreSlot { slot, .. } if *slot == idx_slot => {
                        idx_modified = true;
                    }
                    Inst::VecGet {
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
                    } => {
                        if !idx_modified
                            && vec_origin.get(vec_ptr) == Some(&vslot)
                            && vec_origin.get(idx) == Some(&idx_slot)
                        {
                            *checked = false;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Step 5: `idx = x & (len - 1)` bounds-check elimination (e.g. open-addressing hash maps).
    eliminate_masked_bounds_checks(func);

    // Step 6: block-strided `while at + 64 <= len { while t < 16 { vec[at + t*4 + 0..3] } }`.
    eliminate_block_strided_bounds_checks(func);

    // Step 7: hoist a single `BoundsCheck(max_k, vec_len(v))` for blocks with >= 2
    // non-negative constant-index accesses on the same unresized Vec (e.g. `h[0..7]`).
    hoist_const_index_bounds_checks(func);
}
