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

    for hpos in 0..func.blocks.len() {
        let fwd_preds: Vec<usize> = preds[hpos].iter().copied().filter(|&p| p < hpos).collect();
        let back_preds: Vec<usize> = preds[hpos].iter().copied().filter(|&p| p >= hpos).collect();
        if fwd_preds.len() != 1 || back_preds.is_empty() {
            continue;
        }
        let pre_pos = fwd_preds[0];
        if !matches!(func.blocks[pre_pos].term, Terminator::Br(t) if t == func.blocks[hpos].id) {
            continue;
        }
        let max_back = *back_preds.iter().max().unwrap();

        // Collect all slots written in [hpos..=max_back] and reject loops with calls/resizes.
        let mut written_slots: HashSet<SlotId> = HashSet::new();
        let mut may_resize = false;
        for bb in func.blocks.iter().take(max_back + 1).skip(hpos) {
            for inst in &bb.insts {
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
        for bpos in hpos..=max_back {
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
