use std::collections::{HashMap, HashSet};

use crate::ir::*;

use super::collect_vec_info;

pub(super) fn hoist_const_index_bounds_checks(func: &mut IrFunc) {
    let info = collect_vec_info(func);
    let bad_vec = info.bad_vec;
    let vreg_slot = info.vreg_slot;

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
