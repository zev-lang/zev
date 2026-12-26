use std::collections::{HashMap, HashSet};

use crate::ir::*;

use super::encoder::Reg;
use super::CALLEE_SAVED;

/// Promote up to 5 non-address-taken 1-word slots into callee-saved registers,
/// and return the remaining free callee-saved registers for linear-scan VReg allocation.
pub(super) fn allocate_slot_regs(func: &IrFunc) -> (HashMap<SlotId, Reg>, Vec<Reg>, Vec<Reg>) {
    crate::backend::regalloc::allocate_slot_regs(func, &CALLEE_SAVED)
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
