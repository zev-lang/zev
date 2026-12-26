use std::collections::{HashMap, HashSet};

use crate::ir::*;

/// Remove pure side-effect-free instructions whose destination VReg is never used.
pub(super) fn dead_code_eliminate(func: &mut IrFunc) {
    let mut changed = true;
    while changed {
        changed = false;
        let mut used: HashSet<VReg> = HashSet::new();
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

pub(super) fn rewrite_inst_uses(inst: &mut Inst, map: &HashMap<VReg, VReg>) {
    inst.for_each_use_mut(|v| {
        let mut cur = *v;
        for _ in 0..map.len() {
            if let Some(&next) = map.get(&cur) {
                cur = next;
            } else {
                break;
            }
        }
        *v = cur;
    });
}
