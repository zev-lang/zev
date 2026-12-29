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

/// Optimize `v = vec_new(r, n); i = 0; while i < n { vec_push(v, x); i += 1 }`:
/// 1. Replace `VecPush` inside the fill loop with unchecked `StoreIdx(data_ptr, i, x)`
///    (since `cap == n` and `0 <= i < n` is proven), and write `v.len = n` once on exit.
/// 2. Any subsequent `k = 0; while k < n { ... vec_get(v, k) ... }` loop (with no further
///    resizes of `v`) is rewritten to unchecked `LoadIdx(data_ptr, k)` / `StoreIdx`.
pub(super) fn optimize_counted_vec_fill(func: &mut IrFunc) {
    let bb_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();

    let mut slot_origin: HashMap<VReg, SlotId> = HashMap::new();
    let mut const_ints: HashMap<VReg, i64> = HashMap::new();
    let mut pinned: HashSet<SlotId> = HashSet::new();
    let mut store_counts: HashMap<SlotId, usize> = HashMap::new();
    let mut push_counts: HashMap<SlotId, usize> = HashMap::new();
    let mut bad_vecs: HashSet<SlotId> = HashSet::new();
    let mut vec_new_defs: HashMap<VReg, (SlotId, bool)> = HashMap::new(); // dst -> (cap_slot, is_u8)
    let mut vec_new_slots: Vec<(usize, SlotId, SlotId, bool)> = Vec::new(); // (bb_pos, vec_slot, cap_slot, is_u8)

    for (pos, bb) in func.blocks.iter().enumerate() {
        for inst in &bb.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    const_ints.insert(dst, val);
                }
                Inst::LoadSlot { dst, slot } => {
                    slot_origin.insert(dst, slot);
                }
                Inst::AddrOfSlot { slot, .. } => {
                    pinned.insert(slot);
                }
                Inst::VecNew { dst, cap, is_u8, .. } => {
                    if let Some(&cap_slot) = slot_origin.get(&cap) {
                        vec_new_defs.insert(dst, (cap_slot, is_u8));
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    *store_counts.entry(slot).or_insert(0) += 1;
                    if let Some(&(cap_slot, is_u8)) = vec_new_defs.get(&src) {
                        vec_new_slots.push((pos, slot, cap_slot, is_u8));
                    }
                }
                Inst::VecPush { vec_ptr, .. } => {
                    if let Some(&s) = slot_origin.get(&vec_ptr) {
                        *push_counts.entry(s).or_insert(0) += 1;
                    }
                }
                Inst::VecPop { vec_ptr, .. } | Inst::VecClear { vec_ptr } => {
                    if let Some(&s) = slot_origin.get(&vec_ptr) {
                        bad_vecs.insert(s);
                    }
                }
                Inst::Call { ref args, .. }
                | Inst::Call2 { ref args, .. }
                | Inst::Call3 { ref args, .. }
                | Inst::CallIndirect { ref args, .. } => {
                    for a in args {
                        if let Some(&s) = slot_origin.get(a) {
                            bad_vecs.insert(s);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    for (init_pos, vslot, cap_slot, is_u8) in vec_new_slots {
        if pinned.contains(&vslot)
            || pinned.contains(&cap_slot)
            || bad_vecs.contains(&vslot)
            || store_counts.get(&vslot).copied().unwrap_or(0) != 1
            || store_counts.get(&cap_slot).copied().unwrap_or(0) != 1
            || push_counts.get(&vslot).copied().unwrap_or(0) != 1
        {
            continue;
        }
        // Check `init_bb` falls straight into a loop header `hdr_bb`.
        let Terminator::Br(hdr_id) = func.blocks[init_pos].term else {
            continue;
        };
        let Some(&hdr_pos) = bb_pos.get(&hdr_id) else {
            continue;
        };
        if hdr_pos <= init_pos {
            continue;
        }
        let Terminator::CondBr {
            cond,
            then_bb: body_id,
            else_bb: after_id,
        } = func.blocks[hdr_pos].term
        else {
            continue;
        };
        let (Some(&body_pos), Some(&after_pos)) = (bb_pos.get(&body_id), bb_pos.get(&after_id))
        else {
            continue;
        };
        if !matches!(func.blocks[body_pos].term, Terminator::Br(t) if t == hdr_id) {
            continue;
        }
        let Some(Inst::Cmp {
            op: CmpOp::Lt,
            lhs,
            rhs,
            ..
        }) = func.blocks[hdr_pos]
            .insts
            .iter()
            .rev()
            .find(|i| matches!(i, Inst::Cmp { dst, .. } if *dst == cond))
        else {
            continue;
        };
        let Some(&i_slot) = slot_origin.get(lhs) else {
            continue;
        };
        if slot_origin.get(rhs) != Some(&cap_slot) || pinned.contains(&i_slot) {
            continue;
        }
        // Verify `i_slot` is initialized to 0 in `init_bb`.
        let init_zero = func.blocks[init_pos].insts.iter().any(|i| {
            matches!(i, Inst::StoreSlot { slot, src } if *slot == i_slot && const_ints.get(src) == Some(&0))
        });
        if !init_zero || store_counts.get(&i_slot).copied().unwrap_or(0) != 2 {
            continue;
        }
        // Verify `body_bb` has exactly one VecPush(vslot, val) before `i_slot = i_slot + 1`,
        // and no other Vec access on `vslot`.
        let mut push_idx: Option<(usize, VReg)> = None;
        let mut body_ok = true;
        let mut inc_idx: Option<usize> = None;
        let mut add_defs: HashMap<VReg, (VReg, VReg)> = HashMap::new();
        for (idx, inst) in func.blocks[body_pos].insts.iter().enumerate() {
            match *inst {
                Inst::Add { dst, lhs, rhs, .. } => {
                    add_defs.insert(dst, (lhs, rhs));
                }
                Inst::VecPush { vec_ptr, val, .. } => {
                    if slot_origin.get(&vec_ptr) == Some(&vslot) {
                        if push_idx.is_some() || inc_idx.is_some() {
                            body_ok = false;
                        }
                        push_idx = Some((idx, val));
                    }
                }
                Inst::VecGet { vec_ptr, .. }
                | Inst::VecSet { vec_ptr, .. }
                | Inst::VecLen { vec_ptr, .. }
                | Inst::VecCap { vec_ptr, .. } => {
                    if slot_origin.get(&vec_ptr) == Some(&vslot) {
                        body_ok = false;
                    }
                }
                Inst::StoreSlot { slot, src } if slot == i_slot => {
                    let is_inc = add_defs.get(&src).is_some_and(|&(a, b)| {
                        (slot_origin.get(&a) == Some(&i_slot) && const_ints.get(&b) == Some(&1))
                            || (slot_origin.get(&b) == Some(&i_slot)
                                && const_ints.get(&a) == Some(&1))
                    });
                    if !is_inc || inc_idx.is_some() {
                        body_ok = false;
                    }
                    inc_idx = Some(idx);
                }
                _ => {}
            }
        }
        let Some((p_i, push_val)) = push_idx else {
            continue;
        };
        if !body_ok || inc_idx.is_none() {
            continue;
        }

        // Allocate `data_slot` and hoist `data_ptr = [v + 0]` in `init_bb`.
        let data_slot = SlotId(func.slot_words.len() as u32);
        func.slot_words.push(1);
        let vp_v = VReg(func.next_vreg);
        func.next_vreg += 1;
        let dp_v = VReg(func.next_vreg);
        func.next_vreg += 1;
        let mut init_tail = vec![
            Inst::LoadSlot {
                dst: vp_v,
                slot: vslot,
            },
            Inst::LoadMem {
                dst: dp_v,
                ptr: vp_v,
                offset: 0,
            },
            Inst::StoreSlot {
                slot: data_slot,
                src: dp_v,
            },
        ];
        func.blocks[init_pos].insts.append(&mut init_tail);

        // Replace `VecPush` in `body_bb` with `StoreIdx(data_ptr, i, val, is_u8)`.
        let dp_b = VReg(func.next_vreg);
        func.next_vreg += 1;
        let i_b = VReg(func.next_vreg);
        func.next_vreg += 1;
        func.blocks[body_pos].insts.splice(
            p_i..=p_i,
            [
                Inst::LoadSlot {
                    dst: dp_b,
                    slot: data_slot,
                },
                Inst::LoadSlot {
                    dst: i_b,
                    slot: i_slot,
                },
                Inst::StoreIdx {
                    base: dp_b,
                    idx: i_b,
                    val: push_val,
                    is_u8,
                },
            ],
        );

        // Set `v.len = n` once on exit in `after_bb`.
        let vp_a = VReg(func.next_vreg);
        func.next_vreg += 1;
        let n_a = VReg(func.next_vreg);
        func.next_vreg += 1;
        let mut after_head = vec![
            Inst::LoadSlot {
                dst: vp_a,
                slot: vslot,
            },
            Inst::LoadSlot {
                dst: n_a,
                slot: cap_slot,
            },
            Inst::StoreMem {
                ptr: vp_a,
                offset: 8,
                src: n_a,
            },
        ];
        after_head.append(&mut func.blocks[after_pos].insts);
        func.blocks[after_pos].insts = after_head;

        // Also optimize an immediate follow-up read loop `k = 0; while k < n { ... vec_get(v, k) ... }`
        // in `after_bb` -> `hdr2` -> `body2`.
        if let Terminator::Br(hdr2_id) = func.blocks[after_pos].term
            && let Some(&hdr2_pos) = bb_pos.get(&hdr2_id)
            && hdr2_pos > after_pos
            && let Terminator::CondBr {
                cond: cond2,
                then_bb: body2_id,
                ..
            } = func.blocks[hdr2_pos].term
            && let Some(&body2_pos) = bb_pos.get(&body2_id)
            && matches!(func.blocks[body2_pos].term, Terminator::Br(t) if t == hdr2_id)
            && let Some(Inst::Cmp {
                op: CmpOp::Lt,
                lhs: l2,
                rhs: r2,
                ..
            }) = func.blocks[hdr2_pos]
                .insts
                .iter()
                .rev()
                .find(|i| matches!(i, Inst::Cmp { dst, .. } if *dst == cond2))
            && let Some(&k_slot) = slot_origin.get(l2)
            && slot_origin.get(r2) == Some(&cap_slot)
            && !pinned.contains(&k_slot)
            && store_counts.get(&k_slot).copied().unwrap_or(0) == 2
            && func.blocks[after_pos].insts.iter().any(|i| {
                matches!(i, Inst::StoreSlot { slot, src } if *slot == k_slot && const_ints.get(src) == Some(&0))
            })
        {
            let mut new_b2 = Vec::with_capacity(func.blocks[body2_pos].insts.len());
            let mut k_mod = false;
            for inst in func.blocks[body2_pos].insts.drain(..) {
                match inst {
                    Inst::StoreSlot { slot, src } if slot == k_slot => {
                        k_mod = true;
                        new_b2.push(Inst::StoreSlot { slot, src });
                    }
                    Inst::VecGet {
                        dst,
                        vec_ptr,
                        idx,
                        is_u8: g_u8,
                        ..
                    } if !k_mod
                        && slot_origin.get(&vec_ptr) == Some(&vslot)
                        && slot_origin.get(&idx) == Some(&k_slot) =>
                    {
                        let dp_r = VReg(func.next_vreg);
                        func.next_vreg += 1;
                        new_b2.push(Inst::LoadSlot {
                            dst: dp_r,
                            slot: data_slot,
                        });
                        new_b2.push(Inst::LoadIdx {
                            dst,
                            base: dp_r,
                            idx,
                            is_u8: g_u8,
                        });
                    }
                    other => new_b2.push(other),
                }
            }
            func.blocks[body2_pos].insts = new_b2;
        }
    }
}
