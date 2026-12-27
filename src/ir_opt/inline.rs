use std::collections::{HashMap, HashSet};

use crate::ir::*;

pub(super) fn inline_tiny_leaves(module: &mut IrModule) {
    let mut candidates: HashSet<String> = HashSet::new();
    for f in &module.funcs {
        if f.name == "main" || f.blocks.len() != 1 {
            continue;
        }
        if !matches!(f.ret_ty, IrType::I64 | IrType::Bool) {
            continue;
        }
        if f.params
            .iter()
            .any(|(t, _)| !matches!(t, IrType::I64 | IrType::Bool))
        {
            continue;
        }
        let bb = &f.blocks[0];
        if bb.insts.len() > 10 || !matches!(bb.term, Terminator::Ret(Some(_))) {
            continue;
        }
        let pure = bb.insts.iter().all(|inst| {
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
                    | Inst::Cmp { .. }
                    | Inst::FCmp { .. }
            )
        });
        if pure {
            candidates.insert(f.name.clone());
        }
    }
    if candidates.is_empty() {
        return;
    }

    // Only clone leaf functions that are actually called by another function.
    let mut called_leaves: HashSet<String> = HashSet::new();
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                if let Inst::Call {
                    dst: Some(_),
                    callee,
                    ..
                } = inst
                    && callee != &func.name
                    && candidates.contains(callee)
                {
                    called_leaves.insert(callee.clone());
                }
            }
        }
    }
    if called_leaves.is_empty() {
        return;
    }
    let leaves: HashMap<String, IrFunc> = module
        .funcs
        .iter()
        .filter(|f| called_leaves.contains(&f.name))
        .map(|f| (f.name.clone(), f.clone()))
        .collect();

    for func in &mut module.funcs {
        let caller_name = func.name.clone();
        for bb in &mut func.blocks {
            let mut new_insts = Vec::with_capacity(bb.insts.len());
            for inst in bb.insts.drain(..) {
                if let Inst::Call {
                    dst: Some(call_dst),
                    ref callee,
                    ref args,
                } = inst
                    && callee != &caller_name
                        && let Some(leaf) = leaves.get(callee)
                            && args.len() == leaf.params.len() {
                                // Remap callee's slots and vregs into caller's namespace.
                                let slot_base = func.slot_words.len() as u32;
                                func.slot_words.extend_from_slice(&leaf.slot_words);
                                let vreg_base = func.next_vreg;
                                func.next_vreg += leaf.next_vreg;

                                let map_slot = |s: SlotId| SlotId(slot_base + s.0);
                                let map_vreg = |v: VReg| VReg(vreg_base + v.0);

                                // Copy call args into remapped param slots.
                                for ((_, pslot), &arg_v) in leaf.params.iter().zip(args.iter()) {
                                    new_insts.push(Inst::StoreSlot {
                                        slot: map_slot(*pslot),
                                        src: arg_v,
                                    });
                                }

                                let ret_v = match leaf.blocks[0].term {
                                    Terminator::Ret(Some(rv)) => map_vreg(rv),
                                    _ => unreachable!(),
                                };
                                for li in &leaf.blocks[0].insts {
                                    let mut remapped = remap_inst(li, &map_slot, &map_vreg);
                                    // Direct last-def rewrite to `call_dst` when possible.
                                    rewrite_inst_dst_if(&mut remapped, ret_v, call_dst);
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
