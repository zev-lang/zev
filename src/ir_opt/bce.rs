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

    // Step 5: `idx = x & (len - 1)` bounds-check elimination (e.g. open-addressing hash maps).
    eliminate_masked_bounds_checks(func);

    // Step 6: block-strided `while at + 64 <= len { while t < 16 { vec[at + t*4 + 0..3] } }`.
    eliminate_block_strided_bounds_checks(func);

    // Step 7: hoist a single `BoundsCheck(max_k, vec_len(v))` for blocks with >= 2
    // non-negative constant-index accesses on the same unresized Vec (e.g. `h[0..7]`).
    hoist_const_index_bounds_checks(func);
}

/// Eliminate bounds checks on `vec[idx]` when every store to `idx` is masked with
/// `len - 1` (where `len = vec_len(vec)`) and the access executes inside a loop
/// guarded by `step < len` (guaranteeing `len > 0` whenever the body runs).
fn eliminate_masked_bounds_checks(func: &mut IrFunc) {
    // 1. Exclude slots that are address-taken or resized.
    let mut bad_vec: HashSet<SlotId> = HashSet::new();
    let mut bad_idx: HashSet<SlotId> = HashSet::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::AddrOfSlot { slot, .. } = *inst {
                bad_vec.insert(slot);
                bad_idx.insert(slot);
            }
        }
    }
    // Map VRegs loaded from slots across blocks (safe because slot origin is checked per op).
    let mut vreg_slot: HashMap<VReg, SlotId> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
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
        let mut max_back = tpos;
        let mut found = false;
        for (p, b) in func.blocks.iter().enumerate().skip(tpos) {
            if matches!(b.term, Terminator::Br(t) if t == hb.id)
                || matches!(b.term, Terminator::CondBr { then_bb: tb, else_bb: eb, .. } if tb == hb.id || eb == hb.id)
            {
                max_back = p;
                found = true;
            }
        }
        if found {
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

/// Eliminate bounds checks on `vec[at + (t << 2) + k]` (`k in 0..=3`) inside
/// nested block-processing loops of the form:
/// `while at + 64 <= vec_len(vec) { ... var t = 0; while t < 16 { ... } }`
fn eliminate_block_strided_bounds_checks(func: &mut IrFunc) {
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
        let mut max_back = tpos;
        let mut found = false;
        for (p, b) in func.blocks.iter().enumerate().skip(tpos) {
            if matches!(b.term, Terminator::Br(t) if t == hb.id)
                || matches!(b.term, Terminator::CondBr { then_bb: tb, else_bb: eb, .. } if tb == hb.id || eb == hb.id)
            {
                max_back = p;
                found = true;
            }
        }
        if found {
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
            let mut max_back = tpos;
            let mut found = false;
            for (p, b) in func.blocks.iter().enumerate().take(o_end + 1).skip(tpos) {
                if matches!(b.term, Terminator::Br(t) if t == hb.id)
                    || matches!(b.term, Terminator::CondBr { then_bb: tb, else_bb: eb, .. } if tb == hb.id || eb == hb.id)
                {
                    max_back = p;
                    found = true;
                }
            }
            if !found {
                continue;
            }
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

/// For any basic block with >= 2 checked constant-index accesses (`idx >= 0`) on the
/// same unresized `Vec` (e.g. `h[0..7]` in `sha256::digest`), hoist a single
/// `BoundsCheck { idx: max_idx, len: vec_len(vec) }` before the first access and
/// mark all of them `checked: false`.
fn hoist_const_index_bounds_checks(func: &mut IrFunc) {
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

    let mut next_vreg = func.next_vreg;
    for bb in &mut func.blocks {
        let mut consts: HashMap<VReg, i64> = HashMap::new();
        // vslot -> (first_inst_idx, max_idx, count, inst_indices)
        let mut groups: HashMap<SlotId, (usize, i64, Vec<usize>)> = HashMap::new();
        let mut mutated: HashSet<SlotId> = HashSet::new();
        for (idx, inst) in bb.insts.iter().enumerate() {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    consts.insert(dst, val);
                }
                Inst::StoreSlot { slot, .. } => {
                    mutated.insert(slot);
                }
                Inst::Call { .. }
                | Inst::Call2 { .. }
                | Inst::Call3 { .. }
                | Inst::CallIndirect { .. } => {
                    groups.clear();
                }
                Inst::VecGet {
                    vec_ptr,
                    idx: iv,
                    checked: true,
                    ..
                }
                | Inst::VecSet {
                    vec_ptr,
                    idx: iv,
                    checked: true,
                    ..
                } => {
                    if let Some(&vs) = vreg_slot.get(&vec_ptr)
                        && !bad_vec.contains(&vs)
                        && !mutated.contains(&vs)
                        && let Some(&c) = consts.get(&iv)
                        && c >= 0
                    {
                        let entry = groups.entry(vs).or_insert((idx, c, Vec::new()));
                        if c > entry.1 {
                            entry.1 = c;
                        }
                        entry.2.push(idx);
                    }
                }
                _ => {}
            }
        }

        let mut insertions: Vec<(usize, SlotId, i64)> = Vec::new();
        for (vs, (first_idx, max_c, indices)) in groups {
            if indices.len() >= 2 {
                for ii in indices {
                    match &mut bb.insts[ii] {
                        Inst::VecGet { checked, .. } | Inst::VecSet { checked, .. } => {
                            *checked = false;
                        }
                        _ => {}
                    }
                }
                insertions.push((first_idx, vs, max_c));
            }
        }
        insertions.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (pos, vs, max_c) in insertions {
            let vp = VReg(next_vreg);
            let lv = VReg(next_vreg + 1);
            let mv = VReg(next_vreg + 2);
            next_vreg += 3;
            bb.insts.splice(
                pos..pos,
                [
                    Inst::LoadSlot { dst: vp, slot: vs },
                    Inst::VecLen {
                        dst: lv,
                        vec_ptr: vp,
                    },
                    Inst::ConstInt {
                        dst: mv,
                        val: max_c,
                    },
                    Inst::BoundsCheck { idx: mv, len: lv },
                ],
            );
        }
    }
    func.next_vreg = next_vreg;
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
    // Cap hoisted Vec data pointers to 2 when a function already has many hot slots
    // (avoids GPR contention in e.g. sha256::digest while keeping the 2 hottest Vecs hoisted).
    let mut to_hoist: Vec<SlotId> = func
        .params
        .iter()
        .map(|&(_, pslot)| pslot)
        .filter(|pslot| !unsafe_vecs.contains(pslot) && has_access.contains(pslot))
        .collect();
    if to_hoist.is_empty() {
        return;
    }
    if to_hoist.len() >= 3 && func.slot_words.len() >= 12 {
        // Estimate trip count per block from enclosing `var < CONST` loop headers.
        let bb_pos: HashMap<BlockId, usize> = func
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| (b.id, i))
            .collect();
        let mut block_trip: Vec<usize> = vec![1; func.blocks.len()];
        for (hpos, hb) in func.blocks.iter().enumerate() {
            let (cmp_dst, then_bb) = match hb.term {
                Terminator::CondBr { cond, then_bb, .. } => (cond, then_bb),
                _ => continue,
            };
            let Some(Inst::Cmp {
                dst,
                op: CmpOp::Lt,
                rhs,
                ..
            }) = hb.insts.last()
            else {
                continue;
            };
            if *dst != cmp_dst {
                continue;
            }
            let Some(bound) = hb.insts.iter().find_map(|i| match *i {
                Inst::ConstInt { dst: d, val } if d == *rhs && val > 0 => {
                    Some((val as usize).min(1024))
                }
                _ => None,
            }) else {
                continue;
            };
            let Some(&tpos) = bb_pos.get(&then_bb) else {
                continue;
            };
            if tpos <= hpos {
                continue;
            }
            let mut max_back = tpos;
            let mut found = false;
            for (p, b) in func.blocks.iter().enumerate().skip(tpos) {
                if matches!(b.term, Terminator::Br(t) if t == hb.id)
                    || matches!(b.term, Terminator::CondBr { then_bb: tb, else_bb: eb, .. } if tb == hb.id || eb == hb.id)
                {
                    max_back = p;
                    found = true;
                }
            }
            if found {
                for trip in &mut block_trip[tpos..=max_back] {
                    *trip = (*trip).max(bound);
                }
            }
        }
        let mut max_trip: HashMap<SlotId, usize> = HashMap::new();
        let mut total_w: HashMap<SlotId, usize> = HashMap::new();
        for (pos, bb) in func.blocks.iter().enumerate() {
            let w = block_trip[pos];
            for inst in &bb.insts {
                if let Inst::VecGet {
                    vec_ptr,
                    checked: false,
                    ..
                }
                | Inst::VecSet {
                    vec_ptr,
                    checked: false,
                    ..
                } = *inst
                    && let Some(&s) = vec_origin.get(&vec_ptr)
                {
                    let mt = max_trip.entry(s).or_insert(0);
                    *mt = (*mt).max(w);
                    *total_w.entry(s).or_insert(0) += w;
                }
            }
        }
        to_hoist.sort_by_key(|s| {
            std::cmp::Reverse((
                max_trip.get(s).copied().unwrap_or(0),
                total_w.get(s).copied().unwrap_or(0),
            ))
        });
        to_hoist.truncate(2);
    }
    for pslot in to_hoist {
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

        // Also optimize ANY subsequent `while idx < cap_slot` loop (after `after_pos`) where
        // `idx` is strictly non-negative (init const >= 0 or `p * p`) and monotonically increased
        // (by a positive const or by a non-negative monotonic slot `p`). Covers `sieve`'s inner
        // `j = p*p; while j < n { vec_set(composite, j, 1); j = j + p }` and final `i = 2..n` scan!
        let mut mul_defs: HashMap<VReg, (VReg, VReg)> = HashMap::new();
        let mut add_defs_all: HashMap<VReg, (VReg, VReg)> = HashMap::new();
        for bb in &func.blocks {
            for inst in &bb.insts {
                match *inst {
                    Inst::Mul { dst, lhs, rhs, .. } => {
                        mul_defs.insert(dst, (lhs, rhs));
                    }
                    Inst::Add { dst, lhs, rhs, .. } => {
                        add_defs_all.insert(dst, (lhs, rhs));
                    }
                    _ => {}
                }
            }
        }
        let slot_nonneg_const_mono = |blocks: &[BasicBlock], s: SlotId| -> bool {
            if pinned.contains(&s) {
                return false;
            }
            let mut saw = false;
            for bb in blocks {
                for inst in &bb.insts {
                    if let Inst::StoreSlot { slot, src } = *inst
                        && slot == s
                    {
                        saw = true;
                        if const_ints.get(&src).is_some_and(|&c| c >= 0) {
                            continue;
                        }
                        if let Some(&(a, b)) = add_defs_all.get(&src) {
                            let a_self = slot_origin.get(&a) == Some(&s);
                            let b_self = slot_origin.get(&b) == Some(&s);
                            if (a_self && const_ints.get(&b).is_some_and(|&k| k > 0))
                                || (b_self && const_ints.get(&a).is_some_and(|&k| k > 0))
                            {
                                continue;
                            }
                        }
                        return false;
                    }
                }
            }
            saw
        };
        let slot_nonneg_var_step = |blocks: &[BasicBlock], s: SlotId| -> bool {
            if pinned.contains(&s) {
                return false;
            }
            let mut saw = false;
            for bb in blocks {
                for inst in &bb.insts {
                    if let Inst::StoreSlot { slot, src } = *inst
                        && slot == s
                    {
                        saw = true;
                        if const_ints.get(&src).is_some_and(|&c| c >= 0) {
                            continue;
                        }
                        if let Some(&(a, b)) = mul_defs.get(&src)
                            && let (Some(&sa), Some(&sb)) =
                                (slot_origin.get(&a), slot_origin.get(&b))
                            && sa == sb
                            && sa != s
                        {
                            continue;
                        }
                        if let Some(&(a, b)) = add_defs_all.get(&src) {
                            let other = if slot_origin.get(&a) == Some(&s) {
                                Some(b)
                            } else if slot_origin.get(&b) == Some(&s) {
                                Some(a)
                            } else {
                                None
                            };
                            if let Some(o) = other {
                                if const_ints.get(&o).is_some_and(|&k| k > 0) {
                                    continue;
                                }
                                if let Some(&step_slot) = slot_origin.get(&o)
                                    && step_slot != s
                                    && slot_nonneg_const_mono(blocks, step_slot)
                                {
                                    continue;
                                }
                            }
                        }
                        return false;
                    }
                }
            }
            saw
        };

        for hdr_pos in (after_pos + 1)..func.blocks.len() {
            let Terminator::CondBr {
                cond: hc,
                then_bb: bt_id,
                ..
            } = func.blocks[hdr_pos].term
            else {
                continue;
            };
            let Some(&bt_pos) = bb_pos.get(&bt_id) else {
                continue;
            };
            if bt_pos <= hdr_pos {
                continue;
            }
            let Some(Inst::Cmp {
                op: CmpOp::Lt,
                lhs: hl,
                rhs: hr,
                ..
            }) = func.blocks[hdr_pos]
                .insts
                .iter()
                .rev()
                .find(|i| matches!(i, Inst::Cmp { dst, .. } if *dst == hc))
            else {
                continue;
            };
            let Some(&idx_slot) = slot_origin.get(hl) else {
                continue;
            };
            if slot_origin.get(hr) != Some(&cap_slot)
                || !slot_nonneg_var_step(&func.blocks, idx_slot)
            {
                continue;
            }
            let h_id = func.blocks[hdr_pos].id;
            let mut max_back = bt_pos;
            let mut found_back = false;
            for (p, cand) in func.blocks.iter().enumerate().skip(bt_pos) {
                let jumps = match cand.term {
                    Terminator::Br(t) => t == h_id,
                    Terminator::CondBr {
                        then_bb: a,
                        else_bb: b,
                        ..
                    } => a == h_id || b == h_id,
                    _ => false,
                };
                if jumps {
                    max_back = p;
                    found_back = true;
                }
            }
            if !found_back {
                continue;
            }
            for bb in &mut func.blocks[bt_pos..=max_back] {
                let mut modified = false;
                let mut new_insts = Vec::with_capacity(bb.insts.len());
                for inst in bb.insts.drain(..) {
                    match inst {
                        Inst::StoreSlot { slot, src } if slot == idx_slot => {
                            modified = true;
                            new_insts.push(Inst::StoreSlot { slot, src });
                        }
                        Inst::VecGet {
                            dst,
                            vec_ptr,
                            idx,
                            is_u8: g_u8,
                            checked: true,
                        } if !modified
                            && slot_origin.get(&vec_ptr) == Some(&vslot)
                            && slot_origin.get(&idx) == Some(&idx_slot) =>
                        {
                            let dp_r = VReg(func.next_vreg);
                            func.next_vreg += 1;
                            new_insts.push(Inst::LoadSlot {
                                dst: dp_r,
                                slot: data_slot,
                            });
                            new_insts.push(Inst::LoadIdx {
                                dst,
                                base: dp_r,
                                idx,
                                is_u8: g_u8,
                            });
                        }
                        Inst::VecSet {
                            vec_ptr,
                            idx,
                            val,
                            is_u8: s_u8,
                            checked: true,
                        } if !modified
                            && slot_origin.get(&vec_ptr) == Some(&vslot)
                            && slot_origin.get(&idx) == Some(&idx_slot) =>
                        {
                            let dp_r = VReg(func.next_vreg);
                            func.next_vreg += 1;
                            new_insts.push(Inst::LoadSlot {
                                dst: dp_r,
                                slot: data_slot,
                            });
                            new_insts.push(Inst::StoreIdx {
                                base: dp_r,
                                idx,
                                val,
                                is_u8: s_u8,
                            });
                        }
                        other => new_insts.push(other),
                    }
                }
                bb.insts = new_insts;
            }
        }
    }
}

/// Hoist entry/preheader range guards for unresized `Vec` parameters so inner-loop
/// `VecGet`/`VecSet` can drop their per-element bounds checks without adding extra
/// `len_slot` GPR pressure inside loops:
///
/// 1. **Constant-bounded loops** (`idx < C`, `C <= 4096`): covers direct `v[idx]` and
///    offset `v[idx - off]` when `idx >= off` is proven from a preceding loop exit
///    (e.g., `sha256`: `w[t]`, `w[t-15]`, `w[t-2]`, `w[t-16]`, `w[t-7]`, `k[t]`).
/// 2. **Square-matrix loops** (`row + col` where `row = r * n`, `0 <= r < n`, `0 <= col < n`):
///    emits one `if n > 0 { BoundsCheck(n * n - 1, vec_len(v)) }` guard before the outer
///    loop (e.g., `floyd`: eliminates all 4 checks across `n^3` iterations).
pub(super) fn hoist_loop_range_guards(func: &mut IrFunc) {
    if func.blocks.len() < 2 || func.params.is_empty() {
        return;
    }

    let bb_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();

    let mut slot_origin: HashMap<VReg, SlotId> = HashMap::new();
    let mut const_ints: HashMap<VReg, i64> = HashMap::new();
    let mut add_defs: HashMap<VReg, (VReg, VReg)> = HashMap::new();
    let mut sub_defs: HashMap<VReg, (VReg, VReg)> = HashMap::new();
    let mut mul_defs: HashMap<VReg, (VReg, VReg)> = HashMap::new();
    let mut pinned: HashSet<SlotId> = HashSet::new();
    let mut unsafe_vecs: HashSet<SlotId> = HashSet::new();
    let mut store_counts: HashMap<SlotId, usize> = HashMap::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    const_ints.insert(dst, val);
                }
                Inst::LoadSlot { dst, slot } => {
                    slot_origin.insert(dst, slot);
                }
                Inst::Add { dst, lhs, rhs, .. } => {
                    add_defs.insert(dst, (lhs, rhs));
                }
                Inst::Sub { dst, lhs, rhs, .. } => {
                    sub_defs.insert(dst, (lhs, rhs));
                }
                Inst::Mul { dst, lhs, rhs, .. } => {
                    mul_defs.insert(dst, (lhs, rhs));
                }
                Inst::AddrOfSlot { slot, .. } => {
                    pinned.insert(slot);
                    unsafe_vecs.insert(slot);
                }
                Inst::StoreSlot { slot, .. } => {
                    *store_counts.entry(slot).or_insert(0) += 1;
                    unsafe_vecs.insert(slot);
                }
                Inst::VecPush { vec_ptr, .. }
                | Inst::VecPop { vec_ptr, .. }
                | Inst::VecClear { vec_ptr } => {
                    if let Some(&s) = slot_origin.get(&vec_ptr) {
                        unsafe_vecs.insert(s);
                    }
                }
                Inst::Call { ref args, .. }
                | Inst::Call2 { ref args, .. }
                | Inst::Call3 { ref args, .. }
                | Inst::CallIndirect { ref args, .. } => {
                    for a in args {
                        if let Some(&s) = slot_origin.get(a) {
                            unsafe_vecs.insert(s);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let unresized_vec_params: HashSet<SlotId> = func
        .params
        .iter()
        .map(|&(_, s)| s)
        .filter(|s| !unsafe_vecs.contains(s))
        .collect();
    if unresized_vec_params.is_empty() {
        return;
    }

    let is_nonneg_monotonic = |blocks: &[BasicBlock], idx_slot: SlotId| -> bool {
        if pinned.contains(&idx_slot) {
            return false;
        }
        let mut saw_store = false;
        for bb in blocks {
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
                        let lhs_self = slot_origin.get(&lhs) == Some(&idx_slot);
                        let rhs_self = slot_origin.get(&rhs) == Some(&idx_slot);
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

    let find_loop_end =
        |blocks: &[BasicBlock], hpos: usize, h_id: BlockId, tpos: usize| -> Option<usize> {
            let mut max_back = tpos;
            let mut found = false;
            for (p, cand) in blocks.iter().enumerate().skip(tpos) {
                let jumps = match cand.term {
                    Terminator::Br(t) => t == h_id,
                    Terminator::CondBr {
                        then_bb: a,
                        else_bb: b,
                        ..
                    } => a == h_id || b == h_id,
                    _ => false,
                };
                if jumps {
                    max_back = p;
                    found = true;
                }
            }
            let _ = hpos;
            found.then_some(max_back)
        };

    let find_non_back_preds = |blocks: &[BasicBlock], hpos: usize, h_id: BlockId| -> Vec<usize> {
        blocks
            .iter()
            .enumerate()
            .filter_map(|(p, cand)| {
                if p >= hpos {
                    return None;
                }
                let jumps = match cand.term {
                    Terminator::Br(t) => t == h_id,
                    Terminator::CondBr {
                        then_bb: a,
                        else_bb: b,
                        ..
                    } => a == h_id || b == h_id,
                    _ => false,
                };
                jumps.then_some(p)
            })
            .collect()
    };

    // --- Pattern 1: Constant-bounded loops (`while t < C` for small C) ---
    // Maps (preheader_pos, vslot) -> max required constant bound C.
    let mut const_guards: HashMap<(usize, SlotId), i64> = HashMap::new();
    let mut const_clears: Vec<(usize, usize)> = Vec::new(); // (bb_pos, inst_idx)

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
            op: CmpOp::Lt,
            lhs,
            rhs,
            ..
        }) = bb
            .insts
            .iter()
            .rev()
            .find(|i| matches!(i, Inst::Cmp { dst, .. } if *dst == cond))
        else {
            continue;
        };
        let Some(&idx_slot) = slot_origin.get(lhs) else {
            continue;
        };
        let Some(&bound_c) = const_ints.get(rhs) else {
            continue;
        };
        if !(1..=4096).contains(&bound_c) || !is_nonneg_monotonic(&func.blocks, idx_slot) {
            continue;
        }
        let Some(max_back) = find_loop_end(&func.blocks, hpos, bb.id, tpos) else {
            continue;
        };
        let preds = find_non_back_preds(&func.blocks, hpos, bb.id);
        if preds.len() != 1 {
            continue;
        }
        let pred_pos = preds[0];

        // Prove a lower bound `min_idx` at loop entry from the single predecessor:
        // - exiting `while idx < M` (`else_bb == h_id`) => `idx >= M`
        // - `StoreSlot(idx, init_const)` with `init_const >= 0` => `idx >= init_const`
        // Only hoist the guard to `pred_pos` if the loop is guaranteed to enter (`min_idx < bound_c`),
        // and only for `Br(h_id)` predecessors (so we don't fire on the wrong branch edge).
        let mut min_idx: Option<i64> = None;
        let pred_bb = &func.blocks[pred_pos];
        let is_uncond_pred = matches!(pred_bb.term, Terminator::Br(t) if t == bb.id);
        if is_uncond_pred {
            for inst in pred_bb.insts.iter().rev() {
                if let Inst::StoreSlot { slot, src } = *inst
                    && slot == idx_slot
                {
                    if let Some(&c) = const_ints.get(&src)
                        && c >= 0
                    {
                        min_idx = Some(c);
                    }
                    break;
                }
            }
        } else if let Terminator::CondBr {
            cond: pcond,
            else_bb: pe,
            ..
        } = pred_bb.term
            && pe == bb.id
            && let Some(Inst::Cmp {
                op: CmpOp::Lt,
                lhs: pl,
                rhs: pr,
                ..
            }) = pred_bb
                .insts
                .iter()
                .rev()
                .find(|i| matches!(i, Inst::Cmp { dst, .. } if *dst == pcond))
            && slot_origin.get(pl) == Some(&idx_slot)
            && let Some(&m) = const_ints.get(pr)
            && m >= 0
        {
            min_idx = Some(m);
        }

        let Some(min_val) = min_idx else {
            continue;
        };
        if min_val >= bound_c {
            continue;
        }
        // Only insert into an unconditional predecessor (safe without splitting edges).
        // For a conditional predecessor (like `while t < 16` exiting to `while t < 64`),
        // verify it is a single-entry header exiting straight into `h_id` and place the
        // guard right at `tpos`? Better: if `pred` is conditional, find `tpos` guard only
        // for the whole outer loop or place guard in `tpos`? Wait: placing in `tpos` would
        // run per-iteration, so instead check if `pred` itself is preceded by an uncond preheader
        // OR simply skip conditional preds if we don't split! Let's split cleanly if needed:
        // record `(pred_pos, h_id, is_uncond_pred)` and insert a tiny `guard_bb` when conditional!
        let mut matched_vecs: HashSet<SlotId> = HashSet::new();
        for (bpos, body_bb) in func.blocks.iter().enumerate().take(max_back + 1).skip(tpos) {
            let mut idx_modified = false;
            for (iidx, inst) in body_bb.insts.iter().enumerate() {
                match *inst {
                    Inst::StoreSlot { slot, .. } if slot == idx_slot => {
                        idx_modified = true;
                    }
                    Inst::VecGet {
                        vec_ptr,
                        idx,
                        checked: true,
                        ..
                    }
                    | Inst::VecSet {
                        vec_ptr,
                        idx,
                        checked: true,
                        ..
                    } if !idx_modified => {
                        let Some(&vslot) = slot_origin.get(&vec_ptr) else {
                            continue;
                        };
                        if !unresized_vec_params.contains(&vslot) {
                            continue;
                        }
                        let ok = if slot_origin.get(&idx) == Some(&idx_slot) {
                            true
                        } else if let Some(&(sl, sr)) = sub_defs.get(&idx)
                            && slot_origin.get(&sl) == Some(&idx_slot)
                            && let Some(&off) = const_ints.get(&sr)
                        {
                            off > 0 && off <= min_val
                        } else {
                            false
                        };
                        if ok {
                            matched_vecs.insert(vslot);
                            const_clears.push((bpos, iidx));
                        }
                    }
                    _ => {}
                }
            }
        }
        if !matched_vecs.is_empty() {
            for vslot in matched_vecs {
                let entry = const_guards.entry((pred_pos, vslot)).or_insert(0);
                *entry = (*entry).max(bound_c);
            }
        }
    }

    // Apply Pattern 1 clears & insert one guard per (pred_pos, vslot).
    for (bpos, iidx) in const_clears {
        match &mut func.blocks[bpos].insts[iidx] {
            Inst::VecGet { checked, .. } | Inst::VecSet { checked, .. } => *checked = false,
            _ => {}
        }
    }

    // Group constant guards by `pred_pos`.
    let mut guards_by_pred: HashMap<usize, Vec<(SlotId, i64)>> = HashMap::new();
    for ((pred_pos, vslot), bound_c) in const_guards {
        guards_by_pred.entry(pred_pos).or_default().push((vslot, bound_c));
    }
    let mut next_bb_id = func.blocks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1;
    let mut new_blocks: Vec<(usize, BasicBlock)> = Vec::new();
    for (pred_pos, guards) in guards_by_pred {
        let mut guard_insts: Vec<Inst> = Vec::with_capacity(guards.len() * 4);
        for (vslot, bound_c) in guards {
            let vp = VReg(func.next_vreg);
            let lv = VReg(func.next_vreg + 1);
            let cv = VReg(func.next_vreg + 2);
            func.next_vreg += 3;
            guard_insts.push(Inst::LoadSlot {
                dst: vp,
                slot: vslot,
            });
            guard_insts.push(Inst::VecLen {
                dst: lv,
                vec_ptr: vp,
            });
            guard_insts.push(Inst::ConstInt {
                dst: cv,
                val: bound_c - 1,
            });
            guard_insts.push(Inst::BoundsCheck { idx: cv, len: lv });
        }
        if matches!(func.blocks[pred_pos].term, Terminator::Br(_)) {
            func.blocks[pred_pos].insts.append(&mut guard_insts);
        } else if let Terminator::CondBr {
            cond,
            then_bb,
            else_bb,
        } = func.blocks[pred_pos].term
        {
            // Split the `else_bb` exit edge so the guard runs exactly once on loop exit.
            let guard_id = BlockId(next_bb_id);
            next_bb_id += 1;
            func.blocks[pred_pos].term = Terminator::CondBr {
                cond,
                then_bb,
                else_bb: guard_id,
            };
            new_blocks.push((
                pred_pos + 1,
                BasicBlock {
                    id: guard_id,
                    insts: guard_insts,
                    term: Terminator::Br(else_bb),
                },
            ));
        }
    }
    // Insert split blocks in reverse position order so indices remain valid.
    new_blocks.sort_by_key(|(pos, _)| std::cmp::Reverse(*pos));
    for (pos, bb) in new_blocks {
        func.blocks.insert(pos, bb);
    }

    // --- Pattern 2: Square-matrix `n * n` guard (e.g., `floyd::shorten`) ---
    // Refresh block positions in case Pattern 1 inserted a split block.
    let bb_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();

    // Find loop index slots bounded by `idx < n_slot` where `n_slot` is an unmodified param.
    let mut bounded_by: HashMap<SlotId, (SlotId, usize, usize)> = HashMap::new(); // idx_slot -> (n_slot, hpos, max_back)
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
            op: CmpOp::Lt,
            lhs,
            rhs,
            ..
        }) = bb
            .insts
            .iter()
            .rev()
            .find(|i| matches!(i, Inst::Cmp { dst, .. } if *dst == cond))
        else {
            continue;
        };
        let (Some(&idx_slot), Some(&n_slot)) = (slot_origin.get(lhs), slot_origin.get(rhs)) else {
            continue;
        };
        if pinned.contains(&n_slot)
            || store_counts.get(&n_slot).copied().unwrap_or(0) != 0
            || !func.params.iter().any(|&(_, ps)| ps == n_slot)
            || !is_nonneg_monotonic(&func.blocks, idx_slot)
        {
            continue;
        }
        let Some(max_back) = find_loop_end(&func.blocks, hpos, bb.id, tpos) else {
            continue;
        };
        bounded_by.insert(idx_slot, (n_slot, hpos, max_back));
    }

    if bounded_by.is_empty() {
        return;
    }

    // Find single-assignment slots defined as `r_slot * n_slot` inside `r_slot`'s loop.
    let mut row_mul_slots: HashMap<SlotId, (SlotId, SlotId)> = HashMap::new(); // row_slot -> (r_slot, n_slot)
    for (bpos, bb) in func.blocks.iter().enumerate() {
        for inst in &bb.insts {
            if let Inst::StoreSlot { slot, src } = *inst
                && store_counts.get(&slot).copied().unwrap_or(0) == 1
                && !pinned.contains(&slot)
                && let Some(&(ml, mr)) = mul_defs.get(&src)
            {
                let pair = match (slot_origin.get(&ml), slot_origin.get(&mr)) {
                    (Some(&a), Some(&b)) => Some((a, b)),
                    _ => None,
                };
                if let Some((a, b)) = pair {
                    if let Some(&(n_slot, hpos, max_back)) = bounded_by.get(&a)
                        && b == n_slot
                        && bpos > hpos
                        && bpos <= max_back
                    {
                        row_mul_slots.insert(slot, (a, n_slot));
                    } else if let Some(&(n_slot, hpos, max_back)) = bounded_by.get(&b)
                        && a == n_slot
                        && bpos > hpos
                        && bpos <= max_back
                    {
                        row_mul_slots.insert(slot, (b, n_slot));
                    }
                }
            }
        }
    }

    if row_mul_slots.is_empty() {
        return;
    }

    // Find checked VecGet/VecSet on unresized Vec params where idx = row_slot + col_slot
    // with both `row_slot`'s base and `col_slot` bounded by the same `n_slot`.
    let mut matrix_clears: Vec<(usize, usize)> = Vec::new();
    let mut matrix_guards: HashMap<(SlotId, SlotId), usize> = HashMap::new(); // (vslot, n_slot) -> outermost hpos

    for (bpos, bb) in func.blocks.iter().enumerate() {
        for (iidx, inst) in bb.insts.iter().enumerate() {
            let (vec_ptr, idx) = match *inst {
                Inst::VecGet {
                    vec_ptr,
                    idx,
                    checked: true,
                    ..
                }
                | Inst::VecSet {
                    vec_ptr,
                    idx,
                    checked: true,
                    ..
                } => (vec_ptr, idx),
                _ => continue,
            };
            let Some(&vslot) = slot_origin.get(&vec_ptr) else {
                continue;
            };
            if !unresized_vec_params.contains(&vslot) {
                continue;
            }
            let Some(&(al, ar)) = add_defs.get(&idx) else {
                continue;
            };
            let (Some(&sa), Some(&sb)) = (slot_origin.get(&al), slot_origin.get(&ar)) else {
                continue;
            };
            let matched_n = if let Some(&(r_slot, n_slot)) = row_mul_slots.get(&sa)
                && let Some(&(cn, ch, cb)) = bounded_by.get(&sb)
                && cn == n_slot
                && bpos > ch
                && bpos <= cb
            {
                Some((r_slot, n_slot))
            } else if let Some(&(r_slot, n_slot)) = row_mul_slots.get(&sb)
                && let Some(&(cn, ch, cb)) = bounded_by.get(&sa)
                && cn == n_slot
                && bpos > ch
                && bpos <= cb
            {
                Some((r_slot, n_slot))
            } else {
                None
            };
            if let Some((r_slot, n_slot)) = matched_n {
                let Some(&(_, rh, rb)) = bounded_by.get(&r_slot) else {
                    continue;
                };
                if bpos <= rh || bpos > rb {
                    continue;
                }
                // Guard runs in block 0 (entry) only when `n > 0`.
                matrix_guards.entry((vslot, n_slot)).or_insert(0);
                matrix_clears.push((bpos, iidx));
            }
        }
    }

    if matrix_clears.is_empty() {
        return;
    }

    for (bpos, iidx) in matrix_clears {
        match &mut func.blocks[bpos].insts[iidx] {
            Inst::VecGet { checked, .. } | Inst::VecSet { checked, .. } => *checked = false,
            _ => {}
        }
    }

    // Insert one `if n > 0 { let nn = n*n; BoundsCheck(nn - 1, vec_len(v)) }` at function entry.
    for ((vslot, n_slot), _) in matrix_guards {
        let orig_entry_insts = std::mem::take(&mut func.blocks[0].insts);
        let orig_entry_term =
            std::mem::replace(&mut func.blocks[0].term, Terminator::Unreachable);

        let check_id = BlockId(next_bb_id);
        let cont_id = BlockId(next_bb_id + 1);
        next_bb_id += 2;

        let n_v = VReg(func.next_vreg);
        let z_v = VReg(func.next_vreg + 1);
        let cmp_v = VReg(func.next_vreg + 2);
        let n1 = VReg(func.next_vreg + 3);
        let n2 = VReg(func.next_vreg + 4);
        let nn = VReg(func.next_vreg + 5);
        let one = VReg(func.next_vreg + 6);
        let last = VReg(func.next_vreg + 7);
        let vp = VReg(func.next_vreg + 8);
        let lv = VReg(func.next_vreg + 9);
        func.next_vreg += 10;

        func.blocks[0].insts = vec![
            Inst::LoadSlot {
                dst: n_v,
                slot: n_slot,
            },
            Inst::ConstInt { dst: z_v, val: 0 },
            Inst::Cmp {
                dst: cmp_v,
                op: CmpOp::Gt,
                lhs: n_v,
                rhs: z_v,
            },
        ];
        func.blocks[0].term = Terminator::CondBr {
            cond: cmp_v,
            then_bb: check_id,
            else_bb: cont_id,
        };

        let check_bb = BasicBlock {
            id: check_id,
            insts: vec![
                Inst::LoadSlot {
                    dst: n1,
                    slot: n_slot,
                },
                Inst::LoadSlot {
                    dst: n2,
                    slot: n_slot,
                },
                Inst::Mul {
                    dst: nn,
                    lhs: n1,
                    rhs: n2,
                    check_overflow: true,
                },
                Inst::ConstInt { dst: one, val: 1 },
                Inst::Sub {
                    dst: last,
                    lhs: nn,
                    rhs: one,
                    check_overflow: false,
                },
                Inst::LoadSlot {
                    dst: vp,
                    slot: vslot,
                },
                Inst::VecLen {
                    dst: lv,
                    vec_ptr: vp,
                },
                Inst::BoundsCheck { idx: last, len: lv },
            ],
            term: Terminator::Br(cont_id),
        };
        let cont_bb = BasicBlock {
            id: cont_id,
            insts: orig_entry_insts,
            term: orig_entry_term,
        };
        func.blocks.insert(1, cont_bb);
        func.blocks.insert(1, check_bb);
    }
}
