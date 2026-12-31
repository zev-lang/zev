use std::collections::{HashMap, HashSet};

use crate::ir::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CapSource {
    Slot(SlotId),
    Const(i64),
}

fn cap_matches(
    cap: CapSource,
    v: VReg,
    slot_origin: &HashMap<VReg, SlotId>,
    const_ints: &HashMap<VReg, i64>,
    slot_copies: &HashMap<SlotId, SlotId>,
) -> bool {
    match cap {
        CapSource::Const(c) => const_ints.get(&v) == Some(&c),
        CapSource::Slot(cs) => slot_origin
            .get(&v)
            .is_some_and(|&s| s == cs || slot_copies.get(&s).copied() == Some(cs)),
    }
}

fn emit_load_cap(cap: CapSource, next_vreg: &mut u32) -> Inst {
    let dst = VReg(*next_vreg);
    *next_vreg += 1;
    match cap {
        CapSource::Const(val) => Inst::ConstInt { dst, val },
        CapSource::Slot(slot) => Inst::LoadSlot { dst, slot },
    }
}

/// 1. Replace counted `i = 0; while i < cap { vec_push(v, val); i += 1 }` loops (when
///    `v = vec_new(r, cap)` with matching `cap`) with unchecked `StoreIdx(data_ptr, i, val)`
///    (since `cap == n` and `0 <= i < n` is proven), and write `v.len = n` once on exit.
/// 2. Any subsequent `k = 0; while k < n { ... vec_get(v, k) ... }` loop (with no further
///    resizes of `v`) is rewritten to unchecked `LoadIdx(data_ptr, k)` / `StoreIdx`.
pub(in crate::ir_opt) fn optimize_counted_vec_fill(func: &mut IrFunc) {
    let bb_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();

    let param_slots: HashSet<SlotId> = func.params.iter().map(|&(_, s)| s).collect();
    let mut slot_origin: HashMap<VReg, SlotId> = HashMap::new();
    let mut slot_copies: HashMap<SlotId, SlotId> = HashMap::new();
    let mut const_ints: HashMap<VReg, i64> = HashMap::new();
    let mut pinned: HashSet<SlotId> = HashSet::new();
    let mut store_counts: HashMap<SlotId, usize> = HashMap::new();
    let mut push_counts: HashMap<SlotId, usize> = HashMap::new();
    let mut bad_vecs: HashSet<SlotId> = HashSet::new();
    let mut vec_new_defs: HashMap<VReg, (CapSource, bool)> = HashMap::new();
    let mut vec_new_slots: Vec<(usize, SlotId, CapSource, bool)> = Vec::new();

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
                Inst::VecNew {
                    dst, cap, is_u8, ..
                } => {
                    if let Some(&cap_slot) = slot_origin.get(&cap) {
                        vec_new_defs.insert(dst, (CapSource::Slot(cap_slot), is_u8));
                    } else if let Some(&c) = const_ints.get(&cap)
                        && c >= 0
                    {
                        vec_new_defs.insert(dst, (CapSource::Const(c), is_u8));
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    *store_counts.entry(slot).or_insert(0) += 1;
                    if let Some(&src_slot) = slot_origin.get(&src) {
                        slot_copies.insert(slot, src_slot);
                    }
                    if let Some(&(cap_src, is_u8)) = vec_new_defs.get(&src) {
                        vec_new_slots.push((pos, slot, cap_src, is_u8));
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

    for (init_pos, vslot, cap_src, is_u8) in vec_new_slots {
        let cap_ok = match cap_src {
            CapSource::Const(_) => true,
            CapSource::Slot(cs) => {
                !pinned.contains(&cs)
                    && (store_counts.get(&cs).copied().unwrap_or(0) == 1
                        || (param_slots.contains(&cs)
                            && store_counts.get(&cs).copied().unwrap_or(0) == 0))
            }
        };
        if pinned.contains(&vslot)
            || !cap_ok
            || bad_vecs.contains(&vslot)
            || store_counts.get(&vslot).copied().unwrap_or(0) != 1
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
        if !cap_matches(cap_src, *rhs, &slot_origin, &const_ints, &slot_copies)
            || pinned.contains(&i_slot)
        {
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
        let load_cap_inst = emit_load_cap(cap_src, &mut func.next_vreg);
        let n_a = VReg(func.next_vreg - 1);
        let mut after_head = vec![
            Inst::LoadSlot {
                dst: vp_a,
                slot: vslot,
            },
            load_cap_inst,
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
            && cap_matches(cap_src, *r2, &slot_origin, &const_ints, &slot_copies)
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
            if !cap_matches(cap_src, *hr, &slot_origin, &const_ints, &slot_copies)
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
