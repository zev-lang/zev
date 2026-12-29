use std::collections::{HashMap, HashSet};

use crate::ir::*;

use super::encoder::Reg;
use super::{CALLEE_SAVED, LEAF_ALLOC_REGS};

/// Promote up to 5 (or 7 in pure leaf functions with `r10`, `r11`) non-address-taken
/// 1-word slots into hardware registers, and return remaining free registers.
pub(super) fn allocate_slot_regs(
    func: &IrFunc,
    is_pure_leaf: bool,
) -> (HashMap<SlotId, Reg>, Vec<Reg>, Vec<Reg>) {
    let pool: &[Reg] = if is_pure_leaf {
        &LEAF_ALLOC_REGS
    } else {
        &CALLEE_SAVED
    };
    crate::backend::regalloc::allocate_slot_regs(func, pool)
}

/// Classic Poletto-Sarkar linear-scan register allocator for single-block scalar VRegs
/// using remaining callee-saved registers (so values survive across `call` instructions!).
pub(super) fn linear_scan_vregs(
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
    vreg_uses: &HashMap<VReg, usize>,
    available_regs: &[Reg],
) -> (HashMap<VReg, Reg>, Vec<Reg>) {
    crate::backend::regalloc::linear_scan_vregs(func, cross_block_vregs, vreg_uses, available_regs)
}
