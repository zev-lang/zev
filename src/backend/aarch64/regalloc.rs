use std::collections::{HashMap, HashSet};

use crate::ir::*;

/// Free callee-saved ARM64 general-purpose registers available for local slot promotion.
/// (`X19` is reserved for runtime helpers; `X27`/`X28` hold process `argc`/`argv`;
/// `X29`/`X30` are FP/LR.)
pub(super) const CALLEE_SAVED: [u32; 7] = [20, 21, 22, 23, 24, 25, 26];

/// Promote up to 7 hot non-address-taken 1-word slots into callee-saved registers (`X20..=X26`),
/// returning `(slot_regs, used_regs, free_regs)`.
pub(super) fn allocate_slot_regs(func: &IrFunc) -> (HashMap<SlotId, u32>, Vec<u32>, Vec<u32>) {
    crate::backend::regalloc::allocate_slot_regs(func, &CALLEE_SAVED)
}

/// Linear-scan register allocator for single-block scalar VRegs using remaining callee-saved regs.
pub(super) fn linear_scan_vregs(
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
    vreg_uses: &HashMap<VReg, usize>,
    available_regs: &[u32],
) -> (HashMap<VReg, u32>, Vec<u32>) {
    crate::backend::regalloc::linear_scan_vregs(func, cross_block_vregs, vreg_uses, available_regs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotes_hot_non_pinned_slots_to_x20_x26() {
        let func = IrFunc {
            name: "f".to_string(),
            export_name: None,
            file: None,
            line: 0,
            params: Vec::new(),
            wasm_params: Vec::new(),
            wasm_ret: Some(WasmAbiType {
                is_i32: false,
                is_signed: true,
            }),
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
                inst_lines: Vec::new(),
                term: Terminator::Ret(Some(VReg(1))),
            }],
        };

        let (map, used, free) = allocate_slot_regs(&func);
        assert_eq!(map.get(&SlotId(0)), None);
        assert_eq!(map.get(&SlotId(2)), None);
        assert_eq!(map.get(&SlotId(3)), Some(&20));
        assert_eq!(map.get(&SlotId(1)), Some(&21));
        assert_eq!(used, vec![20, 21]);
        assert_eq!(free, vec![22, 23, 24, 25, 26]);
    }
}
