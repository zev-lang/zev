use std::collections::{HashMap, HashSet};

use crate::ir::*;

/// Remove pure side-effect-free instructions whose destination VReg is never used,
/// and remove `StoreSlot` writes to non-address-taken slots that are never loaded.
pub(super) fn dead_code_eliminate(func: &mut IrFunc) {
    let mut pinned_slots: HashSet<SlotId> = HashSet::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            match *inst {
                Inst::LoadSlot { slot, .. } | Inst::AddrOfSlot { slot, .. } => {
                    pinned_slots.insert(slot);
                }
                Inst::RegionEnter { state_slot }
                | Inst::RegionAlloc { state_slot, .. }
                | Inst::RegionExit { state_slot }
                | Inst::VecNew { state_slot, .. }
                | Inst::SBufNew { state_slot, .. } => {
                    pinned_slots.insert(state_slot);
                }
                _ => {}
            }
        }
    }
    for bb in &mut func.blocks {
        bb.insts.retain(|inst| match inst {
            Inst::StoreSlot { slot, .. } => pinned_slots.contains(slot),
            _ => true,
        });
    }

    let mut used: HashSet<VReg> = HashSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        used.clear();
        for bb in &func.blocks {
            for inst in &bb.insts {
                inst.for_each_use(|v| {
                    used.insert(v);
                });
            }
            bb.term.for_each_use(|v| {
                used.insert(v);
            });
        }
        for bb in &mut func.blocks {
            let before = bb.insts.len();
            bb.insts.retain(|inst| match inst.pure_removable_def() {
                Some(dst) => used.contains(&dst),
                None => true,
            });
            if bb.insts.len() < before {
                changed = true;
            }
        }
    }
}

pub(super) fn resolve_copy(mut v: VReg, map: &HashMap<VReg, VReg>) -> VReg {
    for _ in 0..map.len() {
        if let Some(&next) = map.get(&v) {
            v = next;
        } else {
            break;
        }
    }
    v
}

pub(super) fn rewrite_inst_uses(inst: &mut Inst, map: &HashMap<VReg, VReg>) {
    inst.for_each_use_mut(|v| *v = resolve_copy(*v, map));
}

pub(super) fn rewrite_term_uses(term: &mut Terminator, map: &HashMap<VReg, VReg>) {
    term.for_each_use_mut(|v| *v = resolve_copy(*v, map));
}
