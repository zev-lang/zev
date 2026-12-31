use std::collections::{HashMap, HashSet};

use crate::ir::*;

/// 2. **Square-matrix loops** (`row + col` where `row = r * n`, `0 <= r < n`, `0 <= col < n`):
///    emits one `if n > 0 { BoundsCheck(n * n - 1, vec_len(v)) }` guard before the outer
///    loop (e.g., `floyd`: eliminates all 4 checks across `n^3` iterations).
pub(in crate::ir_opt) fn hoist_loop_range_guards(func: &mut IrFunc) {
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
        guards_by_pred
            .entry(pred_pos)
            .or_default()
            .push((vslot, bound_c));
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
                    inst_lines: Vec::new(),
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
        let orig_entry_term = std::mem::replace(&mut func.blocks[0].term, Terminator::Unreachable);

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
            inst_lines: Vec::new(),
            term: Terminator::Br(cont_id),
        };
        let cont_bb = BasicBlock {
            id: cont_id,
            insts: orig_entry_insts,
            inst_lines: Vec::new(),
            term: orig_entry_term,
        };
        func.blocks.insert(1, cont_bb);
        func.blocks.insert(1, check_bb);
    }
}
