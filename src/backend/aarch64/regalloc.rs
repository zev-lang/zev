use std::collections::{HashMap, HashSet};

use crate::ir::*;

/// Free callee-saved ARM64 general-purpose registers available for local slot promotion.
/// (`X19` is reserved for runtime helpers; `X27`/`X28` hold process `argc`/`argv`;
/// `X29`/`X30` are FP/LR.)
pub(super) const CALLEE_SAVED: [u32; 7] = [20, 21, 22, 23, 24, 25, 26];

/// Promote up to 7 hot non-address-taken 1-word slots into callee-saved registers (`X20..=X26`).
pub(super) fn allocate_slot_regs(func: &IrFunc) -> (HashMap<SlotId, u32>, Vec<u32>) {
    let mut pinned: HashSet<SlotId> = HashSet::new();
    let mut uses: HashMap<SlotId, usize> = HashMap::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            match inst {
                Inst::AddrOfSlot { slot, .. } => {
                    pinned.insert(*slot);
                }
                Inst::RegionEnter { state_slot }
                | Inst::RegionAlloc { state_slot, .. }
                | Inst::RegionExit { state_slot }
                | Inst::VecNew { state_slot, .. }
                | Inst::SBufNew { state_slot, .. } => {
                    pinned.insert(*state_slot);
                }
                Inst::LoadSlot { slot, .. } | Inst::StoreSlot { slot, .. } => {
                    *uses.entry(*slot).or_insert(0) += 1;
                }
                _ => {}
            }
        }
    }

    let mut candidates: Vec<(SlotId, usize)> = func
        .slot_words
        .iter()
        .enumerate()
        .filter_map(|(i, &words)| {
            let sid = SlotId(i as u32);
            if words == 1 && !pinned.contains(&sid) {
                let u = *uses.get(&sid).unwrap_or(&0);
                if u > 0 {
                    return Some((sid, u));
                }
            }
            None
        })
        .collect();

    candidates.sort_by_key(|a| std::cmp::Reverse(a.1));

    let mut map = HashMap::new();
    let mut used_regs = Vec::new();
    for (idx, &reg) in CALLEE_SAVED.iter().enumerate() {
        if let Some((sid, _)) = candidates.get(idx) {
            map.insert(*sid, reg);
            used_regs.push(reg);
        } else {
            break;
        }
    }
    (map, used_regs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotes_hot_non_pinned_slots_to_x20_x26() {
        let func = IrFunc {
            name: "f".to_string(),
            params: Vec::new(),
            ret_ty: IrType::I64,
            slot_words: vec![1, 1, 2, 1],
            next_vreg: 4,
            blocks: vec![BasicBlock {
                id: BlockId(0),
                insts: vec![
                    // slot 0 is address-taken -> must be pinned
                    Inst::AddrOfSlot {
                        dst: VReg(0),
                        slot: SlotId(0),
                    },
                    // slot 3 used twice -> promoted first (X20)
                    Inst::LoadSlot {
                        dst: VReg(1),
                        slot: SlotId(3),
                    },
                    Inst::StoreSlot {
                        slot: SlotId(3),
                        src: VReg(1),
                    },
                    // slot 1 used once -> promoted second (X21)
                    Inst::LoadSlot {
                        dst: VReg(2),
                        slot: SlotId(1),
                    },
                    // slot 2 is 2-word -> never promoted
                    Inst::LoadSlot {
                        dst: VReg(3),
                        slot: SlotId(2),
                    },
                ],
                term: Terminator::Ret(Some(VReg(1))),
            }],
        };

        let (map, used) = allocate_slot_regs(&func);
        assert_eq!(map.get(&SlotId(0)), None);
        assert_eq!(map.get(&SlotId(2)), None);
        assert_eq!(map.get(&SlotId(3)), Some(&20));
        assert_eq!(map.get(&SlotId(1)), Some(&21));
        assert_eq!(used, vec![20, 21]);
    }
}
