use std::collections::{HashMap, HashSet, VecDeque};

use crate::ir::*;

/// Forward jumps targeting empty trampoline blocks (`bb: Br(target)`) directly to `target`.
pub(super) fn thread_empty_blocks(func: &mut IrFunc) {
    if func.blocks.len() <= 1 {
        return;
    }
    let entry_id = func.blocks[0].id;
    let mut forward: HashMap<BlockId, BlockId> = HashMap::new();
    for bb in &func.blocks {
        if bb.id != entry_id && bb.insts.is_empty()
            && let Terminator::Br(target) = bb.term
                && target != bb.id {
                    forward.insert(bb.id, target);
                }
    }
    if forward.is_empty() {
        return;
    }
    let resolve = |mut bid: BlockId| -> BlockId {
        for _ in 0..forward.len() {
            if let Some(&next) = forward.get(&bid) {
                if next == bid {
                    break;
                }
                bid = next;
            } else {
                break;
            }
        }
        bid
    };
    for bb in &mut func.blocks {
        match &mut bb.term {
            Terminator::Br(target) => *target = resolve(*target),
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                *then_bb = resolve(*then_bb);
                *else_bb = resolve(*else_bb);
            }
            _ => {}
        }
    }
}


/// Shrinks emitted machine code and eliminates dead edges for register allocation.
pub(super) fn prune_unreachable_blocks(func: &mut IrFunc) {
    if func.blocks.len() <= 1 {
        return;
    }
    let id_to_idx: HashMap<BlockId, usize> = func
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();
    let mut reachable: HashSet<BlockId> = HashSet::new();
    let mut queue: VecDeque<BlockId> = VecDeque::new();
    let entry = func.blocks[0].id;
    reachable.insert(entry);
    queue.push_back(entry);

    while let Some(bid) = queue.pop_front() {
        let Some(&idx) = id_to_idx.get(&bid) else {
            continue;
        };
        match func.blocks[idx].term {
            Terminator::Br(target) => {
                if reachable.insert(target) {
                    queue.push_back(target);
                }
            }
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                if reachable.insert(then_bb) {
                    queue.push_back(then_bb);
                }
                if reachable.insert(else_bb) {
                    queue.push_back(else_bb);
                }
            }
            Terminator::Ret(_)
            | Terminator::Ret2(_, _)
            | Terminator::Ret3(_, _, _)
            | Terminator::Trap(_)
            | Terminator::Unreachable => {}
        }
    }

    if reachable.len() < func.blocks.len() {
        func.blocks.retain(|b| reachable.contains(&b.id));
    }
}

/// Merge linear block chains (`A: ...; Br(B)` where `B != entry` and `B` has exactly one predecessor).
/// Exposes larger basic blocks for constant folding, value caching, and backend instruction fusion.
pub(super) fn merge_blocks(func: &mut IrFunc) {
    if func.blocks.len() <= 1 {
        return;
    }
    let entry_id = func.blocks[0].id;
    let mut changed = true;
    while changed {
        changed = false;
        let mut pred_count: HashMap<BlockId, usize> = HashMap::new();
        for bb in &func.blocks {
            match bb.term {
                Terminator::Br(t) => *pred_count.entry(t).or_insert(0) += 1,
                Terminator::CondBr {
                    then_bb, else_bb, ..
                } => {
                    *pred_count.entry(then_bb).or_insert(0) += 1;
                    *pred_count.entry(else_bb).or_insert(0) += 1;
                }
                _ => {}
            }
        }
        let id_to_idx: HashMap<BlockId, usize> = func
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| (b.id, i))
            .collect();

        let mut merge_pair: Option<(usize, usize)> = None;
        for (i, bb) in func.blocks.iter().enumerate() {
            if let Terminator::Br(target) = bb.term
                && target != entry_id
                && target != bb.id
                && pred_count.get(&target).copied().unwrap_or(0) == 1
                && let Some(&t_idx) = id_to_idx.get(&target)
            {
                merge_pair = Some((i, t_idx));
                break;
            }
        }

        if let Some((a_idx, b_idx)) = merge_pair {
            let b_block = func.blocks.remove(b_idx);
            let adj_a = if b_idx < a_idx { a_idx - 1 } else { a_idx };
            func.blocks[adj_a].insts.extend(b_block.insts);
            func.blocks[adj_a].term = b_block.term;
            changed = true;
        }
    }
}
