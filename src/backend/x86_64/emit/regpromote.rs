use std::collections::{HashMap, HashSet};

use crate::ir::*;

use super::super::encoder::Reg;

pub(super) fn func_has_call(func: &IrFunc) -> bool {
    func.blocks.iter().any(|bb| {
        bb.insts.iter().any(|inst| {
            matches!(
                inst,
                Inst::Call { .. }
                    | Inst::Call2 { .. }
                    | Inst::Call3 { .. }
                    | Inst::CallIndirect { .. }
                    | Inst::PrintI64 { .. }
                    | Inst::SysReadEcho { .. }
                    | Inst::SysOpenRead { .. }
                    | Inst::SysOpenWrite { .. }
                    | Inst::SysUnlink { .. }
                    | Inst::SysMkdir { .. }
                    | Inst::SysStat { .. }
                    | Inst::SysReaddir { .. }
                    | Inst::SysSpawn { .. }
                    | Inst::SysThreadSpawn { .. }
                    | Inst::SysThreadJoin { .. }
                    | Inst::SysEnvGet { .. }
                    | Inst::StrEq { .. }
                    | Inst::SysTcpListen { .. }
                    | Inst::SysTcpConnect { .. }
                    | Inst::SysTcpConnectIp { .. }
                    | Inst::SysUdpExchange { .. }
                    | Inst::RegionEnter { .. }
                    | Inst::RegionExit { .. }
                    | Inst::RegionAlloc { .. }
                    | Inst::SBufNew { .. }
                    | Inst::SBufPushStr { .. }
                    | Inst::SBufPushByte { .. }
                    | Inst::SBufClear { .. }
                    | Inst::VecNew { .. }
                    | Inst::VecPush { .. }
            )
        })
    })
}


/// Promote up to 14 non-address-taken 1-word float-only slots into `xmm2..xmm15`
/// inside leaf functions (no calls, so caller-saved XMM registers stay live).
pub(super) fn allocate_xmm_slots(func: &IrFunc) -> HashMap<SlotId, u8> {
    let n = func.slot_words.len();
    let mut eligible: Vec<bool> = func.slot_words.iter().map(|&w| w == 1).collect();
    let mut seen_fp: Vec<bool> = vec![false; n];
    let mut fp_vregs: HashSet<VReg> = HashSet::new();

    // Mark slots whose address is taken as ineligible.
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::AddrOfSlot { slot, .. } = inst {
                eligible[slot.0 as usize] = false;
            }
            match inst {
                Inst::FAdd { dst, .. }
                | Inst::FSub { dst, .. }
                | Inst::FMul { dst, .. }
                | Inst::FDiv { dst, .. }
                | Inst::FNeg { dst, .. } => {
                    fp_vregs.insert(*dst);
                }
                _ => {}
            }
        }
    }

    // Track VRegs loaded from each slot; promote only if every use is an FP op
    // and every store is an FP result (or zero float constant).
    let mut vreg_origin: HashMap<VReg, SlotId> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::LoadSlot { dst, slot } = inst {
                vreg_origin.insert(*dst, *slot);
            }
        }
    }

    for bb in &func.blocks {
        for inst in &bb.insts {
            match inst {
                Inst::FAdd { lhs, rhs, .. }
                | Inst::FSub { lhs, rhs, .. }
                | Inst::FMul { lhs, rhs, .. }
                | Inst::FDiv { lhs, rhs, .. }
                | Inst::FCmp { lhs, rhs, .. } => {
                    if let Some(&s) = vreg_origin.get(lhs) {
                        seen_fp[s.0 as usize] = true;
                    }
                    if let Some(&s) = vreg_origin.get(rhs) {
                        seen_fp[s.0 as usize] = true;
                    }
                }
                Inst::FNeg { src, .. } => {
                    if let Some(&s) = vreg_origin.get(src) {
                        seen_fp[s.0 as usize] = true;
                    }
                }
                Inst::StoreSlot { slot, src } => {
                    if fp_vregs.contains(src) {
                        seen_fp[slot.0 as usize] = true;
                    }
                }
                Inst::LoadSlot { .. } | Inst::ConstInt { .. } | Inst::ConstBool { .. } => {}
                other => {
                    other.for_each_use(|u| {
                        if let Some(&s) = vreg_origin.get(&u) {
                            eligible[s.0 as usize] = false;
                        }
                    });
                }
            }
        }
        bb.term.for_each_use(|u| {
            if let Some(&s) = vreg_origin.get(&u) {
                eligible[s.0 as usize] = false;
            }
        });
    }

    let mut map: HashMap<SlotId, u8> = HashMap::new();
    let mut next_xmm: u8 = 2; // xmm0, xmm1 are scratch registers
    for i in 0..n {
        if eligible[i] && seen_fp[i] && next_xmm <= 15 {
            map.insert(SlotId(i as u32), next_xmm);
            next_xmm += 1;
        }
    }
    map
}

pub(super) fn func_has_div_rem(func: &IrFunc) -> bool {
    func.blocks.iter().any(|bb| {
        bb.insts
            .iter()
            .any(|inst| matches!(inst, Inst::Div { .. } | Inst::Rem { .. }))
    })
}

/// Promote up to 2 unallocated 1-word non-address-taken slots in non-leaf functions
/// into `r10`/`r11` if every block between their first and last use is call/syscall-free.
pub(super) fn promote_call_free_slots_to_r10_r11(func: &IrFunc, slot_regs: &mut HashMap<SlotId, Reg>) {
    let mut pinned: HashSet<SlotId> = HashSet::new();
    // Function parameters are implicitly written at block 0 (entry) before any LoadSlot.
    for &(_, pslot) in &func.params {
        pinned.insert(pslot);
    }
    let mut first_use: HashMap<SlotId, usize> = HashMap::new();
    let mut last_use: HashMap<SlotId, usize> = HashMap::new();
    let mut use_count: HashMap<SlotId, usize> = HashMap::new();
    let mut block_has_clobber: Vec<bool> = Vec::with_capacity(func.blocks.len());

    for (pos, bb) in func.blocks.iter().enumerate() {
        let mut clobbers = false;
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
                    clobbers = true;
                }
                Inst::LoadSlot { slot, .. } | Inst::StoreSlot { slot, .. } => {
                    first_use.entry(*slot).or_insert(pos);
                    last_use.insert(*slot, pos);
                    *use_count.entry(*slot).or_insert(0) += 1;
                }
                Inst::Call { .. }
                | Inst::Call2 { .. }
                | Inst::Call3 { .. }
                | Inst::CallIndirect { .. }
                | Inst::PrintI64 { .. }
                | Inst::WriteStr { .. }
                | Inst::Exit { .. }
                | Inst::VecPush { .. }
                | Inst::SBufPushStr { .. }
                | Inst::SBufPushByte { .. }
                | Inst::StrEq { .. } => {
                    clobbers = true;
                }
                other => {
                    if !matches!(
                        other,
                        Inst::ConstInt { .. }
                            | Inst::ConstBool { .. }
                            | Inst::ConstStrPtr { .. }
                            | Inst::LoadMem { .. }
                            | Inst::StoreMem { .. }
                            | Inst::Neg { .. }
                            | Inst::Not { .. }
                            | Inst::Add { .. }
                            | Inst::Sub { .. }
                            | Inst::Mul { .. }
                            | Inst::Div { .. }
                            | Inst::Rem { .. }
                            | Inst::BitAnd { .. }
                            | Inst::BitOr { .. }
                            | Inst::BitXor { .. }
                            | Inst::Shl { .. }
                            | Inst::Shr { .. }
                            | Inst::UShr { .. }
                            | Inst::RotR32 { .. }
                            | Inst::Cmp { .. }
                            | Inst::Cast { .. }
                            | Inst::FNeg { .. }
                            | Inst::FAdd { .. }
                            | Inst::FSub { .. }
                            | Inst::FMul { .. }
                            | Inst::FDiv { .. }
                            | Inst::FCmp { .. }
                            | Inst::VecGet { .. }
                            | Inst::VecSet { .. }
                            | Inst::LoadIdx { .. }
                            | Inst::StoreIdx { .. }
                            | Inst::BoundsCheck { .. }
                            | Inst::VecLen { .. }
                            | Inst::VecCap { .. }
                            | Inst::VecClear { .. }
                    ) {
                        clobbers = true;
                    }
                }
            }
        }
        block_has_clobber.push(clobbers);
    }

    let mut cands: Vec<(SlotId, usize)> = func
        .slot_words
        .iter()
        .enumerate()
        .filter_map(|(i, &w)| {
            let sid = SlotId(i as u32);
            if w != 1 || pinned.contains(&sid) || slot_regs.contains_key(&sid) {
                return None;
            }
            let (&lo, &hi) = (first_use.get(&sid)?, last_use.get(&sid)?);
            if lo > hi || block_has_clobber[lo..=hi].iter().any(|&c| c) {
                return None;
            }
            Some((sid, *use_count.get(&sid).unwrap_or(&0)))
        })
        .collect();
    cands.sort_by_key(|a| std::cmp::Reverse(a.1));

    for (reg, (sid, _)) in [Reg::R10, Reg::R11].into_iter().zip(cands.into_iter()) {
        slot_regs.insert(sid, reg);
    }
}

/// True when a leaf function executes no calls, syscalls, or runtime helpers that
/// could clobber `r10`/`r11`.
pub(super) fn func_is_pure_leaf(func: &IrFunc) -> bool {
    func.blocks.iter().all(|bb| {
        bb.insts.iter().all(|inst| {
            matches!(
                inst,
                Inst::ConstInt { .. }
                    | Inst::ConstBool { .. }
                    | Inst::LoadSlot { .. }
                    | Inst::StoreSlot { .. }
                    | Inst::LoadMem { .. }
                    | Inst::StoreMem { .. }
                    | Inst::AddrOfSlot { .. }
                    | Inst::Neg { .. }
                    | Inst::Not { .. }
                    | Inst::Add { .. }
                    | Inst::Sub { .. }
                    | Inst::Mul { .. }
                    | Inst::Div { .. }
                    | Inst::Rem { .. }
                    | Inst::BitAnd { .. }
                    | Inst::BitOr { .. }
                    | Inst::BitXor { .. }
                    | Inst::Shl { .. }
                    | Inst::Shr { .. }
                    | Inst::UShr { .. }
                    | Inst::RotR32 { .. }
                    | Inst::Cmp { .. }
                    | Inst::Cast { .. }
                    | Inst::FNeg { .. }
                    | Inst::FAdd { .. }
                    | Inst::FSub { .. }
                    | Inst::FMul { .. }
                    | Inst::FDiv { .. }
                    | Inst::FCmp { .. }
                    | Inst::VecGet { .. }
                    | Inst::VecSet { .. }
                    | Inst::LoadIdx { .. }
                    | Inst::StoreIdx { .. }
                    | Inst::BoundsCheck { .. }
                    | Inst::VecLen { .. }
                    | Inst::VecCap { .. }
                    | Inst::VecClear { .. }
            )
        })
    })
}

/// Hoist distinct `f64` constants used directly in FP ops into remaining `xmm` registers.
pub(super) fn allocate_xmm_consts(func: &IrFunc, start_xmm: u8) -> HashMap<i64, u8> {
    let mut const_bits: HashMap<VReg, i64> = HashMap::new();
    let mut fp_const_uses: HashMap<i64, usize> = HashMap::new();
    let mut non_fp_consts: HashSet<i64> = HashSet::new();

    for bb in &func.blocks {
        for inst in &bb.insts {
            if let Inst::ConstInt { dst, val } = *inst {
                const_bits.insert(dst, val);
            }
        }
    }
    for bb in &func.blocks {
        for inst in &bb.insts {
            match inst {
                Inst::FAdd { lhs, rhs, .. }
                | Inst::FSub { lhs, rhs, .. }
                | Inst::FMul { lhs, rhs, .. }
                | Inst::FDiv { lhs, rhs, .. }
                | Inst::FCmp { lhs, rhs, .. } => {
                    if let Some(&b) = const_bits.get(lhs) {
                        *fp_const_uses.entry(b).or_insert(0) += 1;
                    }
                    if let Some(&b) = const_bits.get(rhs) {
                        *fp_const_uses.entry(b).or_insert(0) += 1;
                    }
                }
                Inst::ConstInt { .. } | Inst::ConstBool { .. } => {}
                other => {
                    other.for_each_use(|u| {
                        if let Some(&b) = const_bits.get(&u) {
                            non_fp_consts.insert(b);
                        }
                    });
                }
            }
        }
        bb.term.for_each_use(|u| {
            if let Some(&b) = const_bits.get(&u) {
                non_fp_consts.insert(b);
            }
        });
    }

    let mut map = HashMap::new();
    let mut next_xmm = start_xmm;
    for (bits, _count) in fp_const_uses {
        if !non_fp_consts.contains(&bits) && next_xmm <= 15 {
            map.insert(bits, next_xmm);
            next_xmm += 1;
        }
    }
    map
}
