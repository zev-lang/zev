use std::collections::{HashMap, HashSet};

use crate::ir::*;

#[derive(Clone, Copy)]
enum LenSource {
    Slot(SlotId),
    Const(i64),
}

/// Recognize counted wrapping `i64` sum loops over a hoisted `Vec[i64]` data pointer:
///   `i = 0; while i < n { sum = sum + LoadIdx(base, i, is_u8=false); i = i + 1 }`
/// and replace the inner loop with `Inst::VecSumI64 { dst, base, len }` (AVX2 `vpaddq` on x86-64-v3).
pub(super) fn vectorize_vec_sum(func: &mut IrFunc) {
    if func.blocks.len() < 3 {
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
    let mut pinned: HashSet<SlotId> = HashSet::new();

    for bb in &func.blocks {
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
                _ => {}
            }
        }
    }

    let mut rewrites: Vec<(usize, SlotId, LenSource, SlotId, SlotId, BlockId, bool)> = Vec::new();
    // (hdr_pos, base_slot, len_src, sum_slot, idx_slot, after_id, is_f64)

    for (hpos, hdr_bb) in func.blocks.iter().enumerate() {
        let Terminator::CondBr {
            cond,
            then_bb: body_id,
            else_bb: after_id,
        } = hdr_bb.term
        else {
            continue;
        };
        let Some(&bpos) = bb_pos.get(&body_id) else {
            continue;
        };
        if bpos <= hpos {
            continue;
        }
        let body_bb = &func.blocks[bpos];
        if !matches!(body_bb.term, Terminator::Br(t) if t == hdr_bb.id) {
            continue;
        }
        let Some(Inst::Cmp {
            op: CmpOp::Lt,
            lhs,
            rhs,
            ..
        }) = hdr_bb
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
        let len_src = if let Some(&ls) = slot_origin.get(rhs) {
            if pinned.contains(&ls) || idx_slot == ls {
                continue;
            }
            LenSource::Slot(ls)
        } else if let Some(&c) = const_ints.get(rhs)
            && c >= 0
        {
            LenSource::Const(c)
        } else {
            continue;
        };
        if pinned.contains(&idx_slot) {
            continue;
        }
        // Require a single non-back-edge predecessor that initializes `idx_slot = 0`.
        let preds: Vec<usize> = func
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(p, b)| {
                if p >= hpos {
                    return None;
                }
                matches!(b.term, Terminator::Br(t) if t == hdr_bb.id).then_some(p)
            })
            .collect();
        if preds.len() != 1 {
            continue;
        }
        let init_zero = func.blocks[preds[0]].insts.iter().rev().find_map(|inst| {
            if let Inst::StoreSlot { slot, src } = *inst
                && slot == idx_slot
            {
                return Some(const_ints.get(&src) == Some(&0));
            }
            None
        });
        if init_zero != Some(true) {
            continue;
        }

        // Inspect `body_bb`: must ONLY perform:
        //   elem = LoadIdx(base_slot, idx_slot, is_u8=false)
        //   sum_slot = sum_slot + elem   (Add with check_overflow==false, OR FAdd)
        //   idx_slot = idx_slot + 1
        let mut load_info: Option<(VReg, SlotId)> = None; // (elem_vreg, base_slot)
        let mut add_defs: HashMap<VReg, (VReg, VReg, bool)> = HashMap::new();
        let mut fadd_defs: HashMap<VReg, (VReg, VReg)> = HashMap::new();
        let mut sum_store: Option<(SlotId, bool)> = None;
        let mut idx_inc = false;
        let mut ok = true;

        for inst in &body_bb.insts {
            match *inst {
                Inst::LoadSlot { .. } | Inst::ConstInt { .. } => {}
                Inst::LoadIdx {
                    dst,
                    base,
                    idx,
                    is_u8: false,
                } => {
                    if load_info.is_some() || slot_origin.get(&idx) != Some(&idx_slot) {
                        ok = false;
                        break;
                    }
                    let Some(&bs) = slot_origin.get(&base) else {
                        ok = false;
                        break;
                    };
                    load_info = Some((dst, bs));
                }
                Inst::Add {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    add_defs.insert(dst, (lhs, rhs, check_overflow));
                }
                Inst::FAdd { dst, lhs, rhs } => {
                    fadd_defs.insert(dst, (lhs, rhs));
                }
                Inst::StoreSlot { slot, src } => {
                    if slot == idx_slot {
                        let Some(&(a, b, _)) = add_defs.get(&src) else {
                            ok = false;
                            break;
                        };
                        let is_inc = (slot_origin.get(&a) == Some(&idx_slot)
                            && const_ints.get(&b) == Some(&1))
                            || (slot_origin.get(&b) == Some(&idx_slot)
                                && const_ints.get(&a) == Some(&1));
                        if !is_inc || idx_inc {
                            ok = false;
                            break;
                        }
                        idx_inc = true;
                    } else if let Some((elem_v, _)) = load_info
                        && sum_store.is_none()
                    {
                        if let Some(&(a, b, check_ovf)) = add_defs.get(&src)
                            && !check_ovf
                            && ((slot_origin.get(&a) == Some(&slot) && b == elem_v)
                                || (slot_origin.get(&b) == Some(&slot) && a == elem_v))
                        {
                            sum_store = Some((slot, false));
                        } else if let Some(&(a, b)) = fadd_defs.get(&src)
                            && ((slot_origin.get(&a) == Some(&slot) && b == elem_v)
                                || (slot_origin.get(&b) == Some(&slot) && a == elem_v))
                        {
                            sum_store = Some((slot, true));
                        } else {
                            ok = false;
                            break;
                        }
                    } else {
                        ok = false;
                        break;
                    }
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }

        if ok
            && idx_inc
            && let (Some((_, base_slot)), Some((sum_slot, is_f64))) = (load_info, sum_store)
            && !pinned.contains(&sum_slot)
            && !pinned.contains(&base_slot)
            && sum_slot != idx_slot
            && sum_slot != base_slot
            && !matches!(len_src, LenSource::Slot(ls) if ls == base_slot)
        {
            rewrites.push((
                hpos, base_slot, len_src, sum_slot, idx_slot, after_id, is_f64,
            ));
        }
    }

    for (hpos, base_slot, len_src, sum_slot, idx_slot, after_id, is_f64) in rewrites {
        let bv = VReg(func.next_vreg);
        let lv = VReg(func.next_vreg + 1);
        let pv = VReg(func.next_vreg + 2);
        let sv = VReg(func.next_vreg + 3);
        let nv = VReg(func.next_vreg + 4);
        let lv2 = VReg(func.next_vreg + 5);
        func.next_vreg += 6;

        let load_len1 = match len_src {
            LenSource::Slot(s) => Inst::LoadSlot { dst: lv, slot: s },
            LenSource::Const(val) => Inst::ConstInt { dst: lv, val },
        };
        let load_len2 = match len_src {
            LenSource::Slot(s) => Inst::LoadSlot { dst: lv2, slot: s },
            LenSource::Const(val) => Inst::ConstInt { dst: lv2, val },
        };

        let vec_sum = if is_f64 {
            Inst::VecSumF64 {
                dst: pv,
                base: bv,
                len: lv,
            }
        } else {
            Inst::VecSumI64 {
                dst: pv,
                base: bv,
                len: lv,
            }
        };
        let combine = if is_f64 {
            Inst::FAdd {
                dst: nv,
                lhs: sv,
                rhs: pv,
            }
        } else {
            Inst::Add {
                dst: nv,
                lhs: sv,
                rhs: pv,
                check_overflow: false,
            }
        };

        func.blocks[hpos].insts = vec![
            Inst::LoadSlot {
                dst: bv,
                slot: base_slot,
            },
            load_len1,
            vec_sum,
            Inst::LoadSlot {
                dst: sv,
                slot: sum_slot,
            },
            combine,
            Inst::StoreSlot {
                slot: sum_slot,
                src: nv,
            },
            load_len2,
            Inst::StoreSlot {
                slot: idx_slot,
                src: lv2,
            },
        ];
        func.blocks[hpos].term = Terminator::Br(after_id);
    }
}

/// Recognize counted copy loops over hoisted `Vec` data pointers:
///   `i = 0; while i < n { StoreIdx(dst_base, i, LoadIdx(src_base, i, is_u8), is_u8); i += 1 }`
/// and replace the inner loop with `Inst::VecCopy { dst_base, src_base, len, is_u8 }`.
pub(super) fn vectorize_vec_copy(func: &mut IrFunc) {
    if func.blocks.len() < 3 {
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
    let mut pinned: HashSet<SlotId> = HashSet::new();

    for bb in &func.blocks {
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
                _ => {}
            }
        }
    }

    let mut rewrites: Vec<(usize, SlotId, SlotId, LenSource, SlotId, BlockId, bool)> = Vec::new();
    // (hdr_pos, dst_base_slot, src_base_slot, len_src, idx_slot, after_id, is_u8)

    for (hpos, hdr_bb) in func.blocks.iter().enumerate() {
        let Terminator::CondBr {
            cond,
            then_bb: body_id,
            else_bb: after_id,
        } = hdr_bb.term
        else {
            continue;
        };
        let Some(&bpos) = bb_pos.get(&body_id) else {
            continue;
        };
        if bpos <= hpos {
            continue;
        }
        let body_bb = &func.blocks[bpos];
        if !matches!(body_bb.term, Terminator::Br(t) if t == hdr_bb.id) {
            continue;
        }
        let Some(Inst::Cmp {
            op: CmpOp::Lt,
            lhs,
            rhs,
            ..
        }) = hdr_bb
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
        if pinned.contains(&idx_slot) {
            continue;
        }
        let len_src = if let Some(&ls) = slot_origin.get(rhs) {
            if pinned.contains(&ls) || idx_slot == ls {
                continue;
            }
            LenSource::Slot(ls)
        } else if let Some(&c) = const_ints.get(rhs)
            && c >= 0
        {
            LenSource::Const(c)
        } else {
            continue;
        };
        let preds: Vec<usize> = func
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(p, b)| {
                if p >= hpos {
                    return None;
                }
                matches!(b.term, Terminator::Br(t) if t == hdr_bb.id).then_some(p)
            })
            .collect();
        if preds.len() != 1 {
            continue;
        }
        let init_zero = func.blocks[preds[0]].insts.iter().rev().find_map(|inst| {
            if let Inst::StoreSlot { slot, src } = *inst
                && slot == idx_slot
            {
                return Some(const_ints.get(&src) == Some(&0));
            }
            None
        });
        if init_zero != Some(true) {
            continue;
        }

        let mut load_info: Option<(VReg, SlotId, bool)> = None;
        let mut store_info: Option<(SlotId, bool)> = None;
        let mut add_defs: HashMap<VReg, (VReg, VReg)> = HashMap::new();
        let mut idx_inc = false;
        let mut ok = true;

        for inst in &body_bb.insts {
            match *inst {
                Inst::LoadSlot { .. } | Inst::ConstInt { .. } => {}
                Inst::LoadIdx {
                    dst,
                    base,
                    idx,
                    is_u8,
                } => {
                    if load_info.is_some() || slot_origin.get(&idx) != Some(&idx_slot) {
                        ok = false;
                        break;
                    }
                    let Some(&sb) = slot_origin.get(&base) else {
                        ok = false;
                        break;
                    };
                    load_info = Some((dst, sb, is_u8));
                }
                Inst::StoreIdx {
                    base,
                    idx,
                    val,
                    is_u8,
                } => {
                    if store_info.is_some() || slot_origin.get(&idx) != Some(&idx_slot) {
                        ok = false;
                        break;
                    }
                    let Some((lv, _, l_u8)) = load_info else {
                        ok = false;
                        break;
                    };
                    if val != lv || l_u8 != is_u8 {
                        ok = false;
                        break;
                    }
                    let Some(&db) = slot_origin.get(&base) else {
                        ok = false;
                        break;
                    };
                    store_info = Some((db, is_u8));
                }
                Inst::Add { dst, lhs, rhs, .. } => {
                    add_defs.insert(dst, (lhs, rhs));
                }
                Inst::StoreSlot { slot, src } => {
                    if slot != idx_slot || idx_inc {
                        ok = false;
                        break;
                    }
                    let Some(&(a, b)) = add_defs.get(&src) else {
                        ok = false;
                        break;
                    };
                    let is_inc = (slot_origin.get(&a) == Some(&idx_slot)
                        && const_ints.get(&b) == Some(&1))
                        || (slot_origin.get(&b) == Some(&idx_slot)
                            && const_ints.get(&a) == Some(&1));
                    if !is_inc {
                        ok = false;
                        break;
                    }
                    idx_inc = true;
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }

        if ok
            && idx_inc
            && let (Some((_, src_base, _)), Some((dst_base, is_u8))) = (load_info, store_info)
            && !pinned.contains(&src_base)
            && !pinned.contains(&dst_base)
            && src_base != idx_slot
            && dst_base != idx_slot
        {
            rewrites.push((hpos, dst_base, src_base, len_src, idx_slot, after_id, is_u8));
        }
    }

    for (hpos, dst_base, src_base, len_src, idx_slot, after_id, is_u8) in rewrites {
        let dv = VReg(func.next_vreg);
        let sv = VReg(func.next_vreg + 1);
        let lv = VReg(func.next_vreg + 2);
        let lv2 = VReg(func.next_vreg + 3);
        func.next_vreg += 4;

        let load_len1 = match len_src {
            LenSource::Slot(s) => Inst::LoadSlot { dst: lv, slot: s },
            LenSource::Const(val) => Inst::ConstInt { dst: lv, val },
        };
        let load_len2 = match len_src {
            LenSource::Slot(s) => Inst::LoadSlot { dst: lv2, slot: s },
            LenSource::Const(val) => Inst::ConstInt { dst: lv2, val },
        };

        func.blocks[hpos].insts = vec![
            Inst::LoadSlot {
                dst: dv,
                slot: dst_base,
            },
            Inst::LoadSlot {
                dst: sv,
                slot: src_base,
            },
            load_len1,
            Inst::VecCopy {
                dst_base: dv,
                src_base: sv,
                len: lv,
                is_u8,
            },
            load_len2,
            Inst::StoreSlot {
                slot: idx_slot,
                src: lv2,
            },
        ];
        func.blocks[hpos].term = Terminator::Br(after_id);
    }
}
