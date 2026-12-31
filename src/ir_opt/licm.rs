use std::collections::{HashMap, HashSet};

use crate::ir::*;

/// Simple, sound Loop-Invariant Code Motion (LICM) for natural loops:
/// hoists loop-invariant `VecLen` and `VecCap` reads (whose Vec handle slot is
/// never written inside the loop) into the unique forward preheader block when
/// the loop body contains no calls or Vec-resizing operations.
pub(super) fn hoist_loop_invariants(func: &mut IrFunc) {
    if func.blocks.len() < 3 {
        return;
    }

    let id_to_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();

    // Pre-collect predecessors for every block position.
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); func.blocks.len()];
    for (pos, bb) in func.blocks.iter().enumerate() {
        let mut add = |t: BlockId| {
            if let Some(&tp) = id_to_pos.get(&t) {
                preds[tp].push(pos);
            }
        };
        match bb.term {
            Terminator::Br(t) => add(t),
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                add(then_bb);
                add(else_bb);
            }
            Terminator::Ret(_)
            | Terminator::Ret2(_, _)
            | Terminator::Ret3(_, _, _)
            | Terminator::Trap(_)
            | Terminator::Unreachable => {}
        }
    }

    // Track `LoadSlot` origins per VReg (safe across the whole function only when
    // we also verify the source slot is never stored in the loop).
    let mut load_slot_of: HashMap<VReg, SlotId> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::LoadSlot { dst, slot } = *inst {
                load_slot_of.insert(dst, slot);
            }
        }
    }

    let mut next_vreg = func.next_vreg;
    let mut hoisted_count = 0usize;

    // Compute exact dominators over the CFG so only true natural loops
    // (where header `hpos` dominates back-edge source `p`) are considered.
    let n = func.blocks.len();
    let words = n.div_ceil(64);
    let mut reachable = vec![false; n];
    let mut stack = vec![0usize];
    reachable[0] = true;
    while let Some(u) = stack.pop() {
        let mut push_succ = |t: BlockId| {
            if let Some(&tp) = id_to_pos.get(&t)
                && !reachable[tp]
            {
                reachable[tp] = true;
                stack.push(tp);
            }
        };
        match func.blocks[u].term {
            Terminator::Br(t) => push_succ(t),
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                push_succ(then_bb);
                push_succ(else_bb);
            }
            _ => {}
        }
    }
    let mut dom = vec![vec![!0u64; words]; n];
    if let Some(last) = dom[0].last_mut() {
        *last = 0;
    }
    for w in dom[0].iter_mut() {
        *w = 0;
    }
    dom[0][0] = 1;
    let rem = n % 64;
    if rem != 0 {
        let mask = (1u64 << rem) - 1;
        for row in dom.iter_mut().skip(1) {
            row[words - 1] = mask;
        }
    }
    let mut tmp_dom = vec![0u64; words];
    let mut changed = true;
    while changed {
        changed = false;
        for i in 1..n {
            if !reachable[i] {
                continue;
            }
            let mut first = true;
            for &p in &preds[i] {
                if !reachable[p] {
                    continue;
                }
                if first {
                    tmp_dom.copy_from_slice(&dom[p]);
                    first = false;
                } else {
                    for w in 0..words {
                        tmp_dom[w] &= dom[p][w];
                    }
                }
            }
            if first {
                continue;
            }
            tmp_dom[i / 64] |= 1u64 << (i % 64);
            if tmp_dom != dom[i] {
                dom[i].copy_from_slice(&tmp_dom);
                changed = true;
            }
        }
    }
    let dominates = |a: usize, b: usize| -> bool {
        reachable[a] && reachable[b] && (dom[b][a / 64] & (1u64 << (a % 64))) != 0
    };

    for hpos in 0..n {
        if !reachable[hpos] {
            continue;
        }
        let back_preds: Vec<usize> = preds[hpos]
            .iter()
            .copied()
            .filter(|&p| dominates(hpos, p))
            .collect();
        if back_preds.is_empty() {
            continue;
        }
        let fwd_preds: Vec<usize> = preds[hpos]
            .iter()
            .copied()
            .filter(|&p| reachable[p] && !dominates(hpos, p))
            .collect();
        if fwd_preds.len() != 1 {
            continue;
        }
        let pre_pos = fwd_preds[0];
        if !dominates(pre_pos, hpos)
            || !matches!(func.blocks[pre_pos].term, Terminator::Br(t) if t == func.blocks[hpos].id)
        {
            continue;
        }

        // Collect exact natural-loop body blocks by walking predecessors from back-edges to `hpos`.
        let mut loop_blocks: Vec<usize> = vec![hpos];
        let mut in_loop = vec![false; n];
        in_loop[hpos] = true;
        let mut work: Vec<usize> = Vec::new();
        for &bp in &back_preds {
            if !in_loop[bp] {
                in_loop[bp] = true;
                loop_blocks.push(bp);
                work.push(bp);
            }
        }
        while let Some(u) = work.pop() {
            for &p in &preds[u] {
                if reachable[p] && !in_loop[p] {
                    in_loop[p] = true;
                    loop_blocks.push(p);
                    work.push(p);
                }
            }
        }
        loop_blocks.sort_unstable();

        // Collect all slots written inside the loop and reject loops with calls/resizes.
        let mut written_slots: HashSet<SlotId> = HashSet::new();
        let mut may_resize = false;
        for &bpos in &loop_blocks {
            for inst in &func.blocks[bpos].insts {
                match inst {
                    Inst::StoreSlot { slot, .. } => {
                        written_slots.insert(*slot);
                    }
                    Inst::AddrOfSlot { slot, .. } => {
                        written_slots.insert(*slot);
                        may_resize = true;
                    }
                    Inst::Call { .. }
                    | Inst::Call2 { .. }
                    | Inst::Call3 { .. }
                    | Inst::CallIndirect { .. }
                    | Inst::VecPush { .. }
                    | Inst::VecPop { .. }
                    | Inst::VecClear { .. }
                    | Inst::VecNew { .. }
                    | Inst::RegionEnter { .. }
                    | Inst::RegionExit { .. }
                    | Inst::RegionAlloc { .. }
                    | Inst::StoreMem { .. }
                    | Inst::StoreMemN { .. }
                    | Inst::VolatileLoad { .. }
                    | Inst::VolatileStore { .. } => {
                        may_resize = true;
                        break;
                    }
                    _ => {}
                }
            }
            if may_resize {
                break;
            }
        }
        if may_resize {
            continue;
        }

        // Reuse one hoisted slot per (vec_slot, is_cap) pair for this loop.
        let mut hoisted: HashMap<(SlotId, bool), SlotId> = HashMap::new();
        let mut pre_insts: Vec<Inst> = Vec::new();
        for &bpos in &loop_blocks {
            for inst in &mut func.blocks[bpos].insts {
                let (dst, vec_ptr, is_cap) = match *inst {
                    Inst::VecLen { dst, vec_ptr } => (dst, vec_ptr, false),
                    Inst::VecCap { dst, vec_ptr } => (dst, vec_ptr, true),
                    _ => continue,
                };
                let Some(&vec_slot) = load_slot_of.get(&vec_ptr) else {
                    continue;
                };
                if written_slots.contains(&vec_slot) {
                    continue;
                }
                let out_slot = *hoisted.entry((vec_slot, is_cap)).or_insert_with(|| {
                    let s = SlotId(func.slot_words.len() as u32);
                    func.slot_words.push(1);
                    let ptr_v = VReg(next_vreg);
                    next_vreg += 1;
                    let val_v = VReg(next_vreg);
                    next_vreg += 1;
                    pre_insts.push(Inst::LoadSlot {
                        dst: ptr_v,
                        slot: vec_slot,
                    });
                    if is_cap {
                        pre_insts.push(Inst::VecCap {
                            dst: val_v,
                            vec_ptr: ptr_v,
                        });
                    } else {
                        pre_insts.push(Inst::VecLen {
                            dst: val_v,
                            vec_ptr: ptr_v,
                        });
                    }
                    pre_insts.push(Inst::StoreSlot {
                        slot: s,
                        src: val_v,
                    });
                    hoisted_count += 1;
                    s
                });
                *inst = Inst::LoadSlot {
                    dst,
                    slot: out_slot,
                };
            }
        }
        if !pre_insts.is_empty() {
            func.blocks[pre_pos].insts.extend(pre_insts);
        }
    }

    if hoisted_count > 0 {
        func.next_vreg = next_vreg;
    }
}
