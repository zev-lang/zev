use std::collections::{HashMap, HashSet};

use crate::ir::*;

pub(super) fn inline_tiny_leaves(module: &mut IrModule) {
    let mut call_counts: HashMap<String, usize> = HashMap::new();
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                if let Inst::Call { callee, .. }
                | Inst::Call2 { callee, .. }
                | Inst::Call3 { callee, .. } = inst
                {
                    *call_counts.entry(callee.clone()).or_insert(0) += 1;
                }
            }
        }
    }

    let mut single_candidates: HashSet<String> = HashSet::new();
    let mut multi_candidates: HashSet<String> = HashSet::new();

    for f in &module.funcs {
        if f.name == "main" {
            continue;
        }
        if !matches!(f.ret_ty, IrType::I64 | IrType::Bool | IrType::Void) {
            continue;
        }
        if f.params
            .iter()
            .any(|(t, _)| !matches!(t, IrType::I64 | IrType::Bool | IrType::Ptr))
        {
            continue;
        }
        let total_insts: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
        let all_leaf_safe = f.blocks.iter().all(|b| {
            b.insts.iter().all(|inst| {
                matches!(
                    inst,
                    Inst::ConstInt { .. }
                        | Inst::ConstBool { .. }
                        | Inst::LoadSlot { .. }
                        | Inst::StoreSlot { .. }
                        | Inst::Neg { .. }
                        | Inst::FNeg { .. }
                        | Inst::Not { .. }
                        | Inst::Add { .. }
                        | Inst::Sub { .. }
                        | Inst::Mul { .. }
                        | Inst::Div { .. }
                        | Inst::Rem { .. }
                        | Inst::UDiv { .. }
                        | Inst::URem { .. }
                        | Inst::FAdd { .. }
                        | Inst::FSub { .. }
                        | Inst::FMul { .. }
                        | Inst::FDiv { .. }
                        | Inst::BitAnd { .. }
                        | Inst::BitOr { .. }
                        | Inst::BitXor { .. }
                        | Inst::Shl { .. }
                        | Inst::Shr { .. }
                        | Inst::UShr { .. }
                        | Inst::RotR32 { .. }
                        | Inst::Cmp { .. }
                        | Inst::UCmp { .. }
                        | Inst::FCmp { .. }
                        | Inst::VecGet { .. }
                        | Inst::VecSet { .. }
                        | Inst::VecLen { .. }
                        | Inst::VecCap { .. }
                        | Inst::Cast { .. }
                )
            })
        });
        if !all_leaf_safe
            || f.blocks
                .iter()
                .any(|b| matches!(b.term, Terminator::Ret2(_, _) | Terminator::Ret3(_, _, _)))
        {
            continue;
        }

        if f.blocks.len() == 1 {
            let bb = &f.blocks[0];
            let real_ops = bb
                .insts
                .iter()
                .filter(|inst| {
                    !matches!(
                        inst,
                        Inst::ConstInt { .. }
                            | Inst::ConstBool { .. }
                            | Inst::LoadSlot { .. }
                            | Inst::StoreSlot { .. }
                    )
                })
                .count();
            if bb.insts.len() <= 28 && real_ops <= 12 && matches!(bb.term, Terminator::Ret(_)) {
                single_candidates.insert(f.name.clone());
                continue;
            }
        }

        let only_one_call =
            call_counts.get(&f.name).copied().unwrap_or(0) == 1 && f.export_name.is_none();
        if f.blocks.len() >= 2
            && ((f.blocks.len() <= 10 && total_insts <= 96)
                || (only_one_call && f.blocks.len() <= 20 && total_insts <= 180))
        {
            multi_candidates.insert(f.name.clone());
        }
    }
    if single_candidates.is_empty() && multi_candidates.is_empty() {
        return;
    }

    // Only clone leaf functions that are actually called by another function.
    let mut called_single: HashSet<String> = HashSet::new();
    let mut called_multi: HashSet<String> = HashSet::new();
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                if let Inst::Call { callee, .. } = inst
                    && callee != &func.name
                {
                    if single_candidates.contains(callee) {
                        called_single.insert(callee.clone());
                    } else if multi_candidates.contains(callee) {
                        called_multi.insert(callee.clone());
                    }
                }
            }
        }
    }
    if called_single.is_empty() && called_multi.is_empty() {
        return;
    }
    let single_leaves: HashMap<String, IrFunc> = module
        .funcs
        .iter()
        .filter(|f| called_single.contains(&f.name))
        .map(|f| (f.name.clone(), f.clone()))
        .collect();
    let multi_leaves: HashMap<String, IrFunc> = module
        .funcs
        .iter()
        .filter(|f| called_multi.contains(&f.name))
        .map(|f| (f.name.clone(), f.clone()))
        .collect();

    // Pass A: single-block leaves (both value-returning and void).
    if !single_leaves.is_empty() {
        for func in &mut module.funcs {
            let caller_name = func.name.clone();
            for bb in &mut func.blocks {
                let mut new_insts = Vec::with_capacity(bb.insts.len());
                for inst in bb.insts.drain(..) {
                    if let Inst::Call {
                        dst,
                        ref callee,
                        ref args,
                    } = inst
                        && callee != &caller_name
                        && let Some(leaf) = single_leaves.get(callee)
                        && args.len() == leaf.params.len()
                    {
                        let slot_base = func.slot_words.len() as u32;
                        func.slot_words.extend_from_slice(&leaf.slot_words);
                        let vreg_base = func.next_vreg;
                        func.next_vreg += leaf.next_vreg;

                        let map_slot = |s: SlotId| SlotId(slot_base + s.0);
                        let map_vreg = |v: VReg| VReg(vreg_base + v.0);

                        let mut ro_param_args: HashMap<SlotId, VReg> = HashMap::new();
                        for ((_, pslot), &arg_v) in leaf.params.iter().zip(args.iter()) {
                            let mutated = leaf.blocks[0].insts.iter().any(
                                |i| matches!(i, Inst::StoreSlot { slot, .. } if slot == pslot),
                            );
                            if !mutated {
                                ro_param_args.insert(*pslot, arg_v);
                            } else {
                                new_insts.push(Inst::StoreSlot {
                                    slot: map_slot(*pslot),
                                    src: arg_v,
                                });
                            }
                        }

                        let mut ret_v = match leaf.blocks[0].term {
                            Terminator::Ret(rv) => rv.map(map_vreg),
                            _ => unreachable!(),
                        };
                        let is_identity_ret = ret_v.is_some()
                            && leaf.blocks[0].insts.iter().all(|li| {
                                matches!(li, Inst::LoadSlot { slot, .. } if ro_param_args.contains_key(slot))
                            });
                        if is_identity_ret {
                            for ((_, pslot), &arg_v) in leaf.params.iter().zip(args.iter()) {
                                if ro_param_args.contains_key(pslot) {
                                    new_insts.push(Inst::StoreSlot {
                                        slot: map_slot(*pslot),
                                        src: arg_v,
                                    });
                                }
                            }
                            for li in &leaf.blocks[0].insts {
                                let mut remapped = remap_inst(li, &map_slot, &map_vreg);
                                if let (Some(rv), Some(cd)) = (ret_v, dst) {
                                    rewrite_inst_dst_if(&mut remapped, rv, cd);
                                }
                                new_insts.push(remapped);
                            }
                            continue;
                        }
                        let mut copies: HashMap<VReg, VReg> = HashMap::new();
                        for li in &leaf.blocks[0].insts {
                            if let Inst::LoadSlot { dst: ld, slot } = *li
                                && let Some(&arg_v) = ro_param_args.get(&slot)
                            {
                                let mapped_dst = map_vreg(ld);
                                copies.insert(mapped_dst, arg_v);
                                if ret_v == Some(mapped_dst) {
                                    ret_v = Some(arg_v);
                                }
                                continue;
                            }
                            let mut remapped = remap_inst(li, &map_slot, &map_vreg);
                            if !copies.is_empty() {
                                remapped.for_each_use_mut(|u| {
                                    if let Some(&orig) = copies.get(u) {
                                        *u = orig;
                                    }
                                });
                            }
                            if let (Some(rv), Some(cd)) = (ret_v, dst) {
                                rewrite_inst_dst_if(&mut remapped, rv, cd);
                            }
                            new_insts.push(remapped);
                        }
                        continue;
                    }
                    new_insts.push(inst);
                }
                bb.insts = new_insts;
            }
        }
    }

    // Pass B: small multi-block leaves (splits caller block at call site).
    if !multi_leaves.is_empty() {
        for func in &mut module.funcs {
            let caller_name = func.name.clone();
            // Avoid blowing up huge callers; cap total inline expansions per function.
            let mut inlined_count = 0usize;
            let mut bi = 0usize;
            while bi < func.blocks.len() && inlined_count < 16 {
                let hit = func.blocks[bi]
                    .insts
                    .iter()
                    .enumerate()
                    .find_map(|(idx, inst)| {
                        if let Inst::Call { dst, callee, args } = inst
                            && callee != &caller_name
                            && let Some(leaf) = multi_leaves.get(callee)
                            && args.len() == leaf.params.len()
                        {
                            Some((idx, *dst, callee.clone(), args.clone()))
                        } else {
                            None
                        }
                    });
                let Some((call_idx, call_dst, callee, args)) = hit else {
                    bi += 1;
                    continue;
                };
                let leaf = &multi_leaves[&callee];
                // Don't inline a Vec-accessing loop into a caller that resizes Vecs
                // (e.g. `VecPush`), which prevents `hoist_vec_data_ptrs`, range-guard
                // hoisting, and AVX2 `vectorize_vec_sum` from proving backing-buffer invariance.
                let leaf_touches_vec = leaf.blocks.iter().any(|b| {
                    b.insts.iter().any(|i| {
                        matches!(
                            i,
                            Inst::VecLen { .. } | Inst::VecGet { .. } | Inst::VecSet { .. }
                        )
                    })
                });
                let leaf_has_backedge = {
                    let pos: HashMap<BlockId, usize> = leaf
                        .blocks
                        .iter()
                        .enumerate()
                        .map(|(idx, b)| (b.id, idx))
                        .collect();
                    leaf.blocks.iter().enumerate().any(|(from, b)| {
                        let targets = match b.term {
                            Terminator::Br(t) => [Some(t), None],
                            Terminator::CondBr {
                                then_bb, else_bb, ..
                            } => [Some(then_bb), Some(else_bb)],
                            _ => [None, None],
                        };
                        targets
                            .into_iter()
                            .flatten()
                            .any(|t| pos.get(&t).is_some_and(|&to| to <= from))
                    })
                };
                let caller_resizes_vec = func.blocks.iter().any(|b| {
                    b.insts.iter().any(|i| {
                        matches!(
                            i,
                            Inst::VecPush { .. } | Inst::VecPop { .. } | Inst::VecClear { .. }
                        )
                    })
                });
                if leaf_touches_vec && leaf_has_backedge && caller_resizes_vec {
                    bi += 1;
                    continue;
                }
                inlined_count += 1;

                // Split caller block at `call_idx`.
                let mut tail_insts = func.blocks[bi].insts.split_off(call_idx + 1);
                func.blocks[bi].insts.pop(); // remove Inst::Call
                let orig_term =
                    std::mem::replace(&mut func.blocks[bi].term, Terminator::Unreachable);

                let mut next_bb_id = func.blocks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1;
                let cont_id = BlockId(next_bb_id);
                next_bb_id += 1;

                let mut bb_map: HashMap<BlockId, BlockId> = HashMap::new();
                for lb in &leaf.blocks {
                    bb_map.insert(lb.id, BlockId(next_bb_id));
                    next_bb_id += 1;
                }
                let entry_id = bb_map[&leaf.blocks[0].id];

                let slot_base = func.slot_words.len() as u32;
                func.slot_words.extend_from_slice(&leaf.slot_words);
                let vreg_base = func.next_vreg;
                func.next_vreg += leaf.next_vreg;

                let map_slot = |s: SlotId| SlotId(slot_base + s.0);
                let map_vreg = |v: VReg| VReg(vreg_base + v.0);
                let map_bb = |b: BlockId| bb_map[&b];

                let ret_slot = call_dst.map(|_| {
                    let s = SlotId(func.slot_words.len() as u32);
                    func.slot_words.push(1);
                    s
                });

                // Store call args into remapped param slots and jump to inlined entry block.
                for ((_, pslot), &arg_v) in leaf.params.iter().zip(args.iter()) {
                    func.blocks[bi].insts.push(Inst::StoreSlot {
                        slot: map_slot(*pslot),
                        src: arg_v,
                    });
                }
                func.blocks[bi].term = Terminator::Br(entry_id);

                // Clone callee blocks, rewriting Ret -> StoreSlot(ret_slot) + Br(cont_id).
                let mut cloned: Vec<BasicBlock> = Vec::with_capacity(leaf.blocks.len() + 1);
                for lb in &leaf.blocks {
                    let mut insts: Vec<Inst> = lb
                        .insts
                        .iter()
                        .map(|li| remap_inst(li, &map_slot, &map_vreg))
                        .collect();
                    let term = match lb.term {
                        Terminator::Ret(Some(rv)) => {
                            if let Some(rs) = ret_slot {
                                insts.push(Inst::StoreSlot {
                                    slot: rs,
                                    src: map_vreg(rv),
                                });
                            }
                            Terminator::Br(cont_id)
                        }
                        Terminator::Ret(None) => Terminator::Br(cont_id),
                        Terminator::Br(t) => Terminator::Br(map_bb(t)),
                        Terminator::CondBr {
                            cond,
                            then_bb,
                            else_bb,
                        } => Terminator::CondBr {
                            cond: map_vreg(cond),
                            then_bb: map_bb(then_bb),
                            else_bb: map_bb(else_bb),
                        },
                        Terminator::Trap(code) => Terminator::Trap(code),
                        Terminator::Unreachable => Terminator::Unreachable,
                        Terminator::Ret2(_, _) | Terminator::Ret3(_, _, _) => {
                            unreachable!("Ret2/Ret3 filtered out from multi-block inlining")
                        }
                    };
                    cloned.push(BasicBlock {
                        id: map_bb(lb.id),
                        insts,
                        inst_lines: Vec::new(),
                        term,
                    });
                }

                let mut cont_insts = Vec::with_capacity(tail_insts.len() + 1);
                if let (Some(cd), Some(rs)) = (call_dst, ret_slot) {
                    cont_insts.push(Inst::LoadSlot { dst: cd, slot: rs });
                }
                cont_insts.append(&mut tail_insts);
                cloned.push(BasicBlock {
                    id: cont_id,
                    insts: cont_insts,
                    inst_lines: Vec::new(),
                    term: orig_term,
                });

                // Insert right after `bi` to preserve clean block layout order.
                func.blocks.splice((bi + 1)..(bi + 1), cloned);
                bi += 1;
            }
        }
    }
}

fn remap_inst(inst: &Inst, ms: &impl Fn(SlotId) -> SlotId, mv: &impl Fn(VReg) -> VReg) -> Inst {
    let mut out = inst.clone();
    out.for_each_slot_mut(|s| *s = ms(*s));
    out.for_each_def_mut(|d| *d = mv(*d));
    out.for_each_use_mut(|u| *u = mv(*u));
    out
}

fn rewrite_inst_dst_if(inst: &mut Inst, old: VReg, new_dst: VReg) {
    inst.for_each_def_mut(|d| {
        if *d == old {
            *d = new_dst;
        }
    });
}
