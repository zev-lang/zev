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
                    | Inst::SysLink { .. }
                    | Inst::SysSymlink { .. }
                    | Inst::SysRename { .. }
                    | Inst::SysChmod { .. }
                    | Inst::SysMkdir { .. }
                    | Inst::SysRmdir { .. }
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
                    | Inst::SysTcpConnectIpNb { .. }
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

/// Promote up to 14 non-address-taken 1-word float-only slots into `xmm2..xmm15`.
/// In non-leaf functions (`restrict_call_free = true`), only slots whose CFG live
/// range never crosses a call/syscall/helper block are eligible.
pub(super) fn allocate_xmm_slots(func: &IrFunc, restrict_call_free: bool) -> HashMap<SlotId, u8> {
    let call_free = restrict_call_free.then(|| call_free_slots(func));
    let n = func.slot_words.len();
    let mut eligible: Vec<bool> = func.slot_words.iter().map(|&w| w == 1).collect();
    if let Some(ref cf) = call_free {
        for (i, flag) in eligible.iter_mut().enumerate() {
            if !cf.contains(&SlotId(i as u32)) {
                *flag = false;
            }
        }
    }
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
            .any(|inst| {
                matches!(
                    inst,
                    Inst::Div { .. } | Inst::Rem { .. } | Inst::UDiv { .. } | Inst::URem { .. }
                )
            })
    })
}

/// Promote up to 2 unallocated 1-word non-address-taken slots in non-leaf functions
/// into `r10`/`r11` if every block between their first and last use is call/syscall-free.
pub(super) fn promote_call_free_slots_to_r10_r11(
    func: &IrFunc,
    slot_regs: &mut HashMap<SlotId, Reg>,
) {
    let mut pinned: HashSet<SlotId> = HashSet::new();
    // Function parameters are implicitly written at block 0 (entry) before any LoadSlot.
    for &(_, pslot) in &func.params {
        pinned.insert(pslot);
    }
    let mut use_blocks: HashMap<SlotId, Vec<usize>> = HashMap::new();
    let mut def_blocks: HashMap<SlotId, Vec<usize>> = HashMap::new();
    let mut use_count: HashMap<SlotId, usize> = HashMap::new();
    let mut block_has_clobber: Vec<bool> = Vec::with_capacity(func.blocks.len());
    let id_to_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, bb)| (bb.id, i))
        .collect();

    // Estimate loop nesting depth per block from back-edges so inner-loop vars win r10/r11.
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
            if let Some(&to_pos) = id_to_pos.get(&t)
                && to_pos <= from_pos
            {
                for d in &mut loop_depth[to_pos..=from_pos] {
                    *d = (*d + 1).min(4);
                }
            }
        }
    }

    for (pos, bb) in func.blocks.iter().enumerate() {
        let weight = 1usize << (loop_depth[pos] * 4);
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
                Inst::LoadSlot { slot, .. } => {
                    use_blocks.entry(*slot).or_default().push(pos);
                    *use_count.entry(*slot).or_insert(0) += weight;
                }
                Inst::StoreSlot { slot, .. } => {
                    def_blocks.entry(*slot).or_default().push(pos);
                    use_blocks.entry(*slot).or_default().push(pos);
                    *use_count.entry(*slot).or_insert(0) += weight;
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

    // Build CFG adjacency lists so r10/r11 promotion respects loop backedges and branches.
    let n_blocks = func.blocks.len();
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
    for (pos, bb) in func.blocks.iter().enumerate() {
        let add_edge = |target: BlockId, succs: &mut [Vec<usize>], preds: &mut [Vec<usize>]| {
            if let Some(&t) = id_to_pos.get(&target) {
                succs[pos].push(t);
                preds[t].push(pos);
            }
        };
        match bb.term {
            Terminator::Br(t) => add_edge(t, &mut succs, &mut preds),
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                add_edge(then_bb, &mut succs, &mut preds);
                add_edge(else_bb, &mut succs, &mut preds);
            }
            Terminator::Ret(_)
            | Terminator::Ret2(_, _)
            | Terminator::Ret3(_, _, _)
            | Terminator::Trap(_)
            | Terminator::Unreachable => {}
        }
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
            let ublocks = use_blocks.get(&sid)?;
            let dblocks = def_blocks.get(&sid)?;
            if ublocks.iter().any(|&b| block_has_clobber[b]) {
                return None;
            }
            // Forward reachability from definitions.
            let mut from_def = vec![false; n_blocks];
            let mut stack: Vec<usize> = Vec::new();
            for &b in dblocks {
                if !from_def[b] {
                    from_def[b] = true;
                    stack.push(b);
                }
            }
            while let Some(b) = stack.pop() {
                for &s in &succs[b] {
                    if !from_def[s] {
                        from_def[s] = true;
                        stack.push(s);
                    }
                }
            }
            // Backward reachability from uses (includes loop bodies that return to a use header).
            let mut to_use = vec![false; n_blocks];
            for &b in ublocks {
                if !to_use[b] {
                    to_use[b] = true;
                    stack.push(b);
                }
            }
            while let Some(b) = stack.pop() {
                for &p in &preds[b] {
                    if !to_use[p] {
                        to_use[p] = true;
                        stack.push(p);
                    }
                }
            }
            if (0..n_blocks).any(|b| from_def[b] && to_use[b] && block_has_clobber[b]) {
                return None;
            }
            Some((sid, *use_count.get(&sid).unwrap_or(&0)))
        })
        .collect();
    cands.sort_by_key(|a| std::cmp::Reverse(a.1));

    // Build CFG-safe set of non-pinned 1-word slots whose live range never crosses a clobber.
    for (reg, (sid, _)) in [Reg::R10, Reg::R11].into_iter().zip(cands) {
        slot_regs.insert(sid, reg);
    }
}

/// Compute non-address-taken, non-parameter 1-word slots whose CFG live range
/// (forward-reachable from defs AND backward-reachable from uses) contains no
/// call/syscall/helper block. Safe for caller-saved XMM promotion in non-leaf functions.
fn call_free_slots(func: &IrFunc) -> HashSet<SlotId> {
    let n_blocks = func.blocks.len();
    let mut pinned: HashSet<SlotId> = HashSet::new();
    for &(_, pslot) in &func.params {
        pinned.insert(pslot);
    }
    let mut use_blocks: HashMap<SlotId, Vec<usize>> = HashMap::new();
    let mut def_blocks: HashMap<SlotId, Vec<usize>> = HashMap::new();
    let mut block_has_clobber: Vec<bool> = Vec::with_capacity(n_blocks);
    let id_to_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, bb)| (bb.id, i))
        .collect();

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
                Inst::LoadSlot { slot, .. } => {
                    use_blocks.entry(*slot).or_default().push(pos);
                }
                Inst::StoreSlot { slot, .. } => {
                    def_blocks.entry(*slot).or_default().push(pos);
                    use_blocks.entry(*slot).or_default().push(pos);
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

    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
    for (pos, bb) in func.blocks.iter().enumerate() {
        let mut add_edge = |target: BlockId| {
            if let Some(&t) = id_to_pos.get(&target) {
                succs[pos].push(t);
                preds[t].push(pos);
            }
        };
        match bb.term {
            Terminator::Br(t) => add_edge(t),
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                add_edge(then_bb);
                add_edge(else_bb);
            }
            _ => {}
        }
    }

    let mut out = HashSet::new();
    for (i, &w) in func.slot_words.iter().enumerate() {
        let sid = SlotId(i as u32);
        if w != 1 || pinned.contains(&sid) {
            continue;
        }
        let (Some(ublocks), Some(dblocks)) = (use_blocks.get(&sid), def_blocks.get(&sid)) else {
            continue;
        };
        if ublocks.iter().any(|&b| block_has_clobber[b]) {
            continue;
        }
        let mut from_def = vec![false; n_blocks];
        let mut stack = Vec::new();
        for &b in dblocks {
            if !from_def[b] {
                from_def[b] = true;
                stack.push(b);
            }
        }
        while let Some(b) = stack.pop() {
            for &s in &succs[b] {
                if !from_def[s] {
                    from_def[s] = true;
                    stack.push(s);
                }
            }
        }
        let mut to_use = vec![false; n_blocks];
        for &b in ublocks {
            if !to_use[b] {
                to_use[b] = true;
                stack.push(b);
            }
        }
        while let Some(b) = stack.pop() {
            for &p in &preds[b] {
                if !to_use[p] {
                    to_use[p] = true;
                    stack.push(p);
                }
            }
        }
        if !(0..n_blocks).any(|b| from_def[b] && to_use[b] && block_has_clobber[b]) {
            out.insert(sid);
        }
    }
    out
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

/// True when any call/syscall/helper block can reach a block that executes an FP op.
/// When false, prologue-hoisted `xmm_consts` remain valid at every FP op site even in non-leaf functions.
pub(super) fn clobber_can_reach_fp_op(func: &IrFunc) -> bool {
    let n_blocks = func.blocks.len();
    let id_to_pos: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, bb)| (bb.id, i))
        .collect();
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
    let mut has_clobber = vec![false; n_blocks];
    let mut has_fp = vec![false; n_blocks];

    for (pos, bb) in func.blocks.iter().enumerate() {
        for inst in &bb.insts {
            if matches!(
                inst,
                Inst::FAdd { .. }
                    | Inst::FSub { .. }
                    | Inst::FMul { .. }
                    | Inst::FDiv { .. }
                    | Inst::FNeg { .. }
                    | Inst::FCmp { .. }
            ) {
                has_fp[pos] = true;
            }
            if !matches!(
                inst,
                Inst::ConstInt { .. }
                    | Inst::ConstBool { .. }
                    | Inst::ConstStrPtr { .. }
                    | Inst::LoadSlot { .. }
                    | Inst::StoreSlot { .. }
                    | Inst::AddrOfSlot { .. }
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
                has_clobber[pos] = true;
            }
        }
        let mut add_edge = |target: BlockId| {
            if let Some(&t) = id_to_pos.get(&target) {
                succs[pos].push(t);
            }
        };
        match bb.term {
            Terminator::Br(t) => add_edge(t),
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                add_edge(then_bb);
                add_edge(else_bb);
            }
            _ => {}
        }
    }

    let mut visited = vec![false; n_blocks];
    let mut stack: Vec<usize> = Vec::new();
    for (pos, &c) in has_clobber.iter().enumerate() {
        if c {
            visited[pos] = true;
            stack.push(pos);
        }
    }
    while let Some(b) = stack.pop() {
        if has_fp[b] {
            return true;
        }
        for &s in &succs[b] {
            if !visited[s] {
                visited[s] = true;
                stack.push(s);
            }
        }
    }
    false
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
                Inst::FNeg { src, .. } => {
                    if let Some(&b) = const_bits.get(src) {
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
