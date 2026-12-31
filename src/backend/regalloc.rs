use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::ir::*;

/// Count global VReg uses and detect cross-block VRegs (which must be spilled to stack slots).
pub(super) fn compute_vreg_liveness(func: &IrFunc) -> (HashMap<VReg, usize>, HashSet<VReg>) {
    let mut vreg_def_bb: HashMap<VReg, BlockId> = HashMap::new();
    let mut vreg_uses: HashMap<VReg, usize> = HashMap::new();
    let mut cross_block_vregs: HashSet<VReg> = HashSet::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            inst.for_each_def(|d| {
                vreg_def_bb.insert(d, bb.id);
            });
        }
    }
    let mut record_use = |v: VReg, bb_id: BlockId| {
        *vreg_uses.entry(v).or_insert(0) += 1;
        if let Some(&def_bb) = vreg_def_bb.get(&v)
            && def_bb != bb_id
        {
            cross_block_vregs.insert(v);
        }
    };
    for bb in &func.blocks {
        for inst in &bb.insts {
            inst.for_each_use(|v| record_use(v, bb.id));
        }
        bb.term.for_each_use(|v| record_use(v, bb.id));
    }
    (vreg_uses, cross_block_vregs)
}

/// Promote hot non-address-taken 1-word slots into callee-saved registers,
/// weighted by loop nesting depth so inner-loop variables win over outer-loop setup.
/// Returns `(slot_to_reg, used_regs, remaining_free_regs)`.
pub(super) fn allocate_slot_regs<R: Copy>(
    func: &IrFunc,
    callee_saved: &[R],
) -> (HashMap<SlotId, R>, Vec<R>, Vec<R>) {
    let mut pinned: HashSet<SlotId> = HashSet::new();
    let mut uses: HashMap<SlotId, usize> = HashMap::new();

    // Estimate loop nesting depth per block using back-edges in layout order.
    let bb_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();
    let mut loop_depth: Vec<u32> = vec![0; func.blocks.len()];
    for (from_pos, bb) in func.blocks.iter().enumerate() {
        let targets: [Option<BlockId>; 2] = match bb.term {
            Terminator::Br(t) => [Some(t), None],
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => [Some(then_bb), Some(else_bb)],
            _ => [None, None],
        };
        for t in targets.into_iter().flatten() {
            if let Some(&to_pos) = bb_pos.get(&t)
                && to_pos <= from_pos
            {
                for d in &mut loop_depth[to_pos..=from_pos] {
                    *d = (*d + 1).min(4);
                }
            }
        }
    }

    for (pos, bb) in func.blocks.iter().enumerate() {
        let weight = 1usize << (loop_depth[pos] * 4); // 1, 16, 256, 4096, 65536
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
                    *uses.entry(*slot).or_insert(0) += weight;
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
    let mut free_regs = Vec::new();
    for (idx, &reg) in callee_saved.iter().enumerate() {
        if let Some((sid, _)) = candidates.get(idx) {
            map.insert(*sid, reg);
            used_regs.push(reg);
        } else {
            free_regs.push(reg);
        }
    }
    (map, used_regs, free_regs)
}

/// Classic Poletto-Sarkar linear-scan register allocator for single-block scalar VRegs
/// using remaining callee-saved registers (so values survive across `call` instructions!).
pub(super) fn linear_scan_vregs<R: Copy + Eq + Hash>(
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
    vreg_uses: &HashMap<VReg, usize>,
    available_regs: &[R],
) -> (HashMap<VReg, R>, Vec<R>) {
    let mut assigned = HashMap::new();
    let mut used_by_vregs = Vec::new();
    if available_regs.is_empty() {
        return (assigned, used_by_vregs);
    }

    let mut intervals: Vec<(VReg, usize, usize)> = Vec::new();
    let mut global_idx = 0usize;

    for bb in &func.blocks {
        let mut defs: HashMap<VReg, usize> = HashMap::new();
        let mut last_use: HashMap<VReg, usize> = HashMap::new();
        let mut has_call_between: HashSet<VReg> = HashSet::new();
        let mut calls_seen: Vec<usize> = Vec::new();

        for inst in &bb.insts {
            let cur = global_idx;
            // Pure value-cache ops emit no instructions and do not clobber scratch regs.
            if !matches!(
                inst,
                Inst::LoadSlot { .. } | Inst::ConstInt { .. } | Inst::ConstBool { .. }
            ) {
                global_idx += 1;
            }

            let record = |v: VReg,
                          defs: &HashMap<VReg, usize>,
                          last_use: &mut HashMap<VReg, usize>,
                          has_call_between: &mut HashSet<VReg>,
                          calls_seen: &[usize]| {
                if let Some(&d) = defs.get(&v) {
                    last_use.insert(v, cur);
                    if calls_seen.iter().any(|&c| c > d && c < cur) {
                        has_call_between.insert(v);
                    }
                }
            };

            match inst {
                Inst::StoreSlot { src, .. }
                | Inst::Neg { src, .. }
                | Inst::FNeg { src, .. }
                | Inst::Not { src, .. } => {
                    record(
                        *src,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                }
                Inst::Add { lhs, rhs, .. }
                | Inst::Sub { lhs, rhs, .. }
                | Inst::Mul { lhs, rhs, .. }
                | Inst::Div { lhs, rhs, .. }
                | Inst::Rem { lhs, rhs, .. }
                | Inst::BitAnd { lhs, rhs, .. }
                | Inst::BitOr { lhs, rhs, .. }
                | Inst::BitXor { lhs, rhs, .. }
                | Inst::Shl { lhs, rhs, .. }
                | Inst::Shr { lhs, rhs, .. }
                | Inst::UShr { lhs, rhs, .. }
                | Inst::FAdd { lhs, rhs, .. }
                | Inst::FSub { lhs, rhs, .. }
                | Inst::FMul { lhs, rhs, .. }
                | Inst::FDiv { lhs, rhs, .. }
                | Inst::Cmp { lhs, rhs, .. }
                | Inst::FCmp { lhs, rhs, .. } => {
                    record(
                        *lhs,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                    record(
                        *rhs,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                }
                Inst::RotR32 { src, .. } => {
                    record(
                        *src,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                }
                Inst::VecGet { vec_ptr, idx, .. }
                | Inst::LoadIdx {
                    base: vec_ptr, idx, ..
                }
                | Inst::BoundsCheck { idx, len: vec_ptr } => {
                    record(
                        *vec_ptr,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                    record(
                        *idx,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                }
                Inst::VecSet {
                    vec_ptr, idx, val, ..
                }
                | Inst::StoreIdx {
                    base: vec_ptr,
                    idx,
                    val,
                    ..
                } => {
                    record(
                        *vec_ptr,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                    record(
                        *idx,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                    record(
                        *val,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                }
                Inst::VecLen { vec_ptr, .. } | Inst::VecCap { vec_ptr, .. } => {
                    record(
                        *vec_ptr,
                        &defs,
                        &mut last_use,
                        &mut has_call_between,
                        &calls_seen,
                    );
                }
                Inst::Call { args, .. } | Inst::Call2 { args, .. } | Inst::Call3 { args, .. } => {
                    for a in args {
                        record(*a, &defs, &mut last_use, &mut has_call_between, &calls_seen);
                    }
                    calls_seen.push(cur);
                }
                _ => {}
            }

            let def = match inst {
                Inst::Add { dst, .. }
                | Inst::Sub { dst, .. }
                | Inst::Mul { dst, .. }
                | Inst::Div { dst, .. }
                | Inst::Rem { dst, .. }
                | Inst::Neg { dst, .. }
                | Inst::Not { dst, .. }
                | Inst::Cast { dst, .. }
                | Inst::VecGet { dst, .. }
                | Inst::VecLen { dst, .. }
                | Inst::VecCap { dst, .. }
                | Inst::LoadIdx { dst, .. }
                | Inst::FNeg { dst, .. }
                | Inst::FAdd { dst, .. }
                | Inst::FSub { dst, .. }
                | Inst::FMul { dst, .. }
                | Inst::FDiv { dst, .. }
                | Inst::Call { dst: Some(dst), .. }
                | Inst::BitAnd { dst, .. }
                | Inst::BitOr { dst, .. }
                | Inst::BitXor { dst, .. }
                | Inst::Shl { dst, .. }
                | Inst::Shr { dst, .. }
                | Inst::UShr { dst, .. }
                | Inst::RotR32 { dst, .. } => Some(*dst),
                _ => None,
            };
            if let Some(d) = def
                && !cross_block_vregs.contains(&d)
                && vreg_uses.get(&d).copied().unwrap_or(0) >= 1
            {
                defs.insert(d, cur);
            }
        }

        let term_idx = global_idx;
        global_idx += 1;
        if let Terminator::Ret(Some(v)) = &bb.term
            && let Some(&d) = defs.get(v)
        {
            last_use.insert(*v, term_idx);
            if calls_seen.iter().any(|&c| c > d && c < term_idx) {
                has_call_between.insert(*v);
            }
        }

        for (v, d) in defs {
            if let Some(&u) = last_use.get(&v)
                && (has_call_between.contains(&v) || u > d + 1)
            {
                intervals.push((v, d, u));
            }
        }
    }

    intervals.sort_by_key(|&(_, start, _)| start);
    let mut free_pool: Vec<R> = available_regs.to_vec();
    let mut active: Vec<(VReg, usize, R)> = Vec::new();
    let mut ever_used: HashSet<R> = HashSet::new();

    for (v, start, end) in intervals {
        let mut i = 0;
        while i < active.len() {
            if active[i].1 < start {
                let (_, _, r) = active.remove(i);
                free_pool.push(r);
            } else {
                i += 1;
            }
        }
        if let Some(reg) = free_pool.pop() {
            assigned.insert(v, reg);
            active.push((v, end, reg));
            if ever_used.insert(reg) {
                used_by_vregs.push(reg);
            }
        }
    }

    (assigned, used_by_vregs)
}

/// Allocate unassigned single-block scalar VRegs inside call/helper-free basic blocks
/// into caller-saved scratch GPRs (`r9`–`r11` on x86-64) that are never touched by
/// pure ALU, shift, rotate, memory, or unchecked index emitters.
pub(super) fn linear_scan_caller_saved_blocks<R: Copy + Eq + Hash>(
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
    vreg_uses: &HashMap<VReg, usize>,
    caller_regs: &[R],
    assigned: &mut HashMap<VReg, R>,
) {
    if caller_regs.is_empty() {
        return;
    }

    for bb in &func.blocks {
        let is_pure_bb = bb.insts.iter().all(|inst| {
            matches!(
                inst,
                Inst::ConstInt { .. }
                    | Inst::ConstBool { .. }
                    | Inst::LoadSlot { .. }
                    | Inst::StoreSlot { .. }
                    | Inst::LoadMem { .. }
                    | Inst::StoreMem { .. }
                    | Inst::LoadIdx { .. }
                    | Inst::StoreIdx { .. }
                    | Inst::VecLen { .. }
                    | Inst::VecCap { .. }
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
            )
        });
        if !is_pure_bb {
            continue;
        }

        let mut defs: HashMap<VReg, usize> = HashMap::new();
        let mut last_use: HashMap<VReg, usize> = HashMap::new();
        let mut idx = 0usize;

        for inst in &bb.insts {
            let cur = idx;
            if !matches!(
                inst,
                Inst::LoadSlot { .. } | Inst::ConstInt { .. } | Inst::ConstBool { .. }
            ) {
                idx += 1;
            }
            inst.for_each_use(|u| {
                if defs.contains_key(&u) {
                    last_use.insert(u, cur);
                }
            });
            let def = match inst {
                Inst::Add { dst, .. }
                | Inst::Sub { dst, .. }
                | Inst::Mul { dst, .. }
                | Inst::Div { dst, .. }
                | Inst::Rem { dst, .. }
                | Inst::Neg { dst, .. }
                | Inst::Not { dst, .. }
                | Inst::Cast { dst, .. }
                | Inst::BitAnd { dst, .. }
                | Inst::BitOr { dst, .. }
                | Inst::BitXor { dst, .. }
                | Inst::Shl { dst, .. }
                | Inst::Shr { dst, .. }
                | Inst::UShr { dst, .. }
                | Inst::RotR32 { dst, .. }
                | Inst::LoadIdx { dst, .. } => Some(*dst),
                _ => None,
            };
            if let Some(d) = def
                && !assigned.contains_key(&d)
                && !cross_block_vregs.contains(&d)
                && vreg_uses.get(&d).copied().unwrap_or(0) >= 1
            {
                defs.insert(d, cur);
            }
        }
        let term_idx = idx;
        bb.term.for_each_use(|u| {
            if defs.contains_key(&u) {
                last_use.insert(u, term_idx);
            }
        });

        let mut intervals: Vec<(VReg, usize, usize)> = defs
            .into_iter()
            .filter_map(|(v, d)| {
                let u = *last_use.get(&v)?;
                (u > d + 1 || vreg_uses.get(&v).copied().unwrap_or(0) > 1).then_some((v, d, u))
            })
            .collect();
        intervals.sort_by_key(|&(_, start, _)| start);

        let mut free_pool: Vec<R> = caller_regs.to_vec();
        let mut active: Vec<(usize, R)> = Vec::new();
        for (v, start, end) in intervals {
            let mut i = 0;
            while i < active.len() {
                if active[i].0 < start {
                    let (_, r) = active.remove(i);
                    free_pool.push(r);
                } else {
                    i += 1;
                }
            }
            if let Some(reg) = free_pool.pop() {
                assigned.insert(v, reg);
                active.push((end, reg));
            }
        }
    }
}

/// Allocate unassigned single-block scalar VRegs into `rdx` for short intervals
/// that do not cross any instruction which clobbers `rdx` (calls, div/rem, memory
/// index ops, bounds checks, etc.). Huge win for register-pressured pure leaf
/// loops like `sha256::digest` where `r9..r11` are all occupied by loop slots.
pub(super) fn linear_scan_scratch_reg<R: Copy + Eq + Hash>(
    func: &IrFunc,
    cross_block_vregs: &HashSet<VReg>,
    vreg_uses: &HashMap<VReg, usize>,
    scratch_reg: R,
    assigned: &mut HashMap<VReg, R>,
) {
    for bb in &func.blocks {
        let mut defs: HashMap<VReg, usize> = HashMap::new();
        let mut last_use: HashMap<VReg, usize> = HashMap::new();
        let mut clobbers: Vec<usize> = Vec::new();
        let mut idx = 0usize;

        for inst in &bb.insts {
            let cur = idx;
            if !matches!(
                inst,
                Inst::LoadSlot { .. } | Inst::ConstInt { .. } | Inst::ConstBool { .. }
            ) {
                idx += 1;
            }
            inst.for_each_use(|u| {
                if defs.contains_key(&u) {
                    last_use.insert(u, cur);
                }
            });
            let safe_op = matches!(
                inst,
                Inst::ConstInt { .. }
                    | Inst::ConstBool { .. }
                    | Inst::LoadSlot { .. }
                    | Inst::StoreSlot { .. }
                    | Inst::Neg { .. }
                    | Inst::Not { .. }
                    | Inst::Add { .. }
                    | Inst::Sub { .. }
                    | Inst::Mul { .. }
                    | Inst::BitAnd { .. }
                    | Inst::BitOr { .. }
                    | Inst::BitXor { .. }
                    | Inst::Shl { .. }
                    | Inst::Shr { .. }
                    | Inst::UShr { .. }
                    | Inst::RotR32 { .. }
                    | Inst::Cmp { .. }
                    | Inst::Cast { .. }
            );
            if !safe_op {
                clobbers.push(cur);
            }
            let def = match inst {
                Inst::Add { dst, .. }
                | Inst::Sub { dst, .. }
                | Inst::Mul { dst, .. }
                | Inst::Neg { dst, .. }
                | Inst::Not { dst, .. }
                | Inst::Cast { dst, .. }
                | Inst::BitAnd { dst, .. }
                | Inst::BitOr { dst, .. }
                | Inst::BitXor { dst, .. }
                | Inst::Shl { dst, .. }
                | Inst::Shr { dst, .. }
                | Inst::UShr { dst, .. }
                | Inst::RotR32 { dst, .. } => Some(*dst),
                _ => None,
            };
            if let Some(d) = def
                && !assigned.contains_key(&d)
                && !cross_block_vregs.contains(&d)
                && vreg_uses.get(&d).copied().unwrap_or(0) >= 1
            {
                defs.insert(d, cur);
            }
        }
        let term_idx = idx;
        bb.term.for_each_use(|u| {
            if defs.contains_key(&u) {
                last_use.insert(u, term_idx);
            }
        });

        let mut intervals: Vec<(VReg, usize, usize)> = defs
            .into_iter()
            .filter_map(|(v, d)| {
                let u = *last_use.get(&v)?;
                if !(u > d + 1 || vreg_uses.get(&v).copied().unwrap_or(0) > 1) {
                    return None;
                }
                if clobbers.iter().any(|&c| c > d && c <= u) {
                    return None;
                }
                Some((v, d, u))
            })
            .collect();
        intervals.sort_by_key(|&(_, start, _)| start);

        let mut busy_until: Option<usize> = None;
        for (v, start, end) in intervals {
            if busy_until.is_some_and(|e| start <= e) {
                continue;
            }
            assigned.insert(v, scratch_reg);
            busy_until = Some(end);
        }
    }
}
