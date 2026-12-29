use std::collections::{HashMap, HashSet};

use crate::ir::*;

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
}

/// Hoist `data_ptr = [vec + 0]` into a dedicated local slot for unresized `Vec`
/// parameters (so `allocate_slot_regs` promotes it to a GPR) and rewrite unchecked
/// `VecGet`/`VecSet` into direct `LoadIdx`/`StoreIdx` instructions.
pub(super) fn hoist_vec_data_ptrs(func: &mut IrFunc) {
    if func.blocks.is_empty() {
        return;
    }

    let mut vec_origin: HashMap<VReg, SlotId> = HashMap::new();
    let mut unsafe_vecs: HashSet<SlotId> = HashSet::new();
    // Hoist `data_ptr = [vec + 0]` only for unresized Vecs that have proven-unchecked
    // accesses (avoids allocating extra len_slot/data_slot that contend for GPRs).
    let mut has_access: HashSet<SlotId> = HashSet::new();
    let needs_len: HashSet<SlotId> = HashSet::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            match *inst {
                Inst::LoadSlot { dst, slot } => {
                    vec_origin.insert(dst, slot);
                }
                Inst::AddrOfSlot { slot, .. } | Inst::StoreSlot { slot, .. } => {
                    unsafe_vecs.insert(slot);
                }
                Inst::VecPush { vec_ptr, .. }
                | Inst::VecPop { vec_ptr, .. }
                | Inst::VecClear { vec_ptr } => {
                    if let Some(&s) = vec_origin.get(&vec_ptr) {
                        unsafe_vecs.insert(s);
                    }
                }
                Inst::Call { ref args, .. }
                | Inst::Call2 { ref args, .. }
                | Inst::Call3 { ref args, .. }
                | Inst::CallIndirect { ref args, .. } => {
                    for a in args {
                        if let Some(&s) = vec_origin.get(a) {
                            unsafe_vecs.insert(s);
                        }
                    }
                }
                Inst::VecGet {
                    vec_ptr,
                    checked: false,
                    ..
                }
                | Inst::VecSet {
                    vec_ptr,
                    checked: false,
                    ..
                } => {
                    if let Some(&s) = vec_origin.get(&vec_ptr) {
                        has_access.insert(s);
                    }
                }
                _ => {}
            }
        }
    }

    let mut hoisted: HashMap<SlotId, (SlotId, Option<SlotId>)> = HashMap::new();
    let mut prelude: Vec<Inst> = Vec::new();
    for &(_, pslot) in &func.params {
        if !unsafe_vecs.contains(&pslot) && has_access.contains(&pslot) {
            let data_slot = SlotId(func.slot_words.len() as u32);
            func.slot_words.push(1);
            let vp = VReg(func.next_vreg);
            func.next_vreg += 1;
            let dp = VReg(func.next_vreg);
            func.next_vreg += 1;
            prelude.push(Inst::LoadSlot {
                dst: vp,
                slot: pslot,
            });
            prelude.push(Inst::LoadMem {
                dst: dp,
                ptr: vp,
                offset: 0,
            });
            prelude.push(Inst::StoreSlot {
                slot: data_slot,
                src: dp,
            });
            let len_slot = if needs_len.contains(&pslot) {
                let ls = SlotId(func.slot_words.len() as u32);
                func.slot_words.push(1);
                let lv = VReg(func.next_vreg);
                func.next_vreg += 1;
                prelude.push(Inst::LoadMem {
                    dst: lv,
                    ptr: vp,
                    offset: 8,
                });
                prelude.push(Inst::StoreSlot { slot: ls, src: lv });
                Some(ls)
            } else {
                None
            };
            hoisted.insert(pslot, (data_slot, len_slot));
        }
    }
    if hoisted.is_empty() {
        return;
    }

    // Insert preloads at function entry.
    let mut entry = prelude;
    entry.append(&mut func.blocks[0].insts);
    func.blocks[0].insts = entry;

    // Rewrite VecGet/VecSet on hoisted Vecs to (optional BoundsCheck +) LoadIdx/StoreIdx.
    for bb in &mut func.blocks {
        let mut new_insts = Vec::with_capacity(bb.insts.len());
        for inst in bb.insts.drain(..) {
            match inst {
                Inst::VecGet {
                    dst,
                    vec_ptr,
                    idx,
                    is_u8,
                    checked,
                } => {
                    if let Some(&vslot) = vec_origin.get(&vec_ptr)
                        && let Some(&(data_slot, len_slot)) = hoisted.get(&vslot)
                    {
                        if checked && let Some(ls) = len_slot {
                            let lv = VReg(func.next_vreg);
                            func.next_vreg += 1;
                            new_insts.push(Inst::LoadSlot { dst: lv, slot: ls });
                            new_insts.push(Inst::BoundsCheck { idx, len: lv });
                        }
                        let dp = VReg(func.next_vreg);
                        func.next_vreg += 1;
                        new_insts.push(Inst::LoadSlot {
                            dst: dp,
                            slot: data_slot,
                        });
                        new_insts.push(Inst::LoadIdx {
                            dst,
                            base: dp,
                            idx,
                            is_u8,
                        });
                        continue;
                    }
                    new_insts.push(Inst::VecGet {
                        dst,
                        vec_ptr,
                        idx,
                        is_u8,
                        checked,
                    });
                }
                Inst::VecSet {
                    vec_ptr,
                    idx,
                    val,
                    is_u8,
                    checked,
                } => {
                    if let Some(&vslot) = vec_origin.get(&vec_ptr)
                        && let Some(&(data_slot, len_slot)) = hoisted.get(&vslot)
                    {
                        if checked && let Some(ls) = len_slot {
                            let lv = VReg(func.next_vreg);
                            func.next_vreg += 1;
                            new_insts.push(Inst::LoadSlot { dst: lv, slot: ls });
                            new_insts.push(Inst::BoundsCheck { idx, len: lv });
                        }
                        let dp = VReg(func.next_vreg);
                        func.next_vreg += 1;
                        new_insts.push(Inst::LoadSlot {
                            dst: dp,
                            slot: data_slot,
                        });
                        new_insts.push(Inst::StoreIdx {
                            base: dp,
                            idx,
                            val,
                            is_u8,
                        });
                        continue;
                    }
                    new_insts.push(Inst::VecSet {
                        vec_ptr,
                        idx,
                        val,
                        is_u8,
                        checked,
                    });
                }
                other => new_insts.push(other),
            }
        }
        bb.insts = new_insts;
    }
}
