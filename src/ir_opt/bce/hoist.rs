use std::collections::{HashMap, HashSet};

use crate::ir::*;

/// Hoist `data_ptr = [vec + 0]` into a dedicated local slot for unresized `Vec`
/// parameters (so `allocate_slot_regs` promotes it to a GPR) and rewrite unchecked
/// `VecGet`/`VecSet` into direct `LoadIdx`/`StoreIdx` instructions.
pub(in crate::ir_opt) fn hoist_vec_data_ptrs(func: &mut IrFunc) {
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
