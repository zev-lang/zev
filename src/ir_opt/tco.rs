use crate::ir::*;

pub(super) fn optimize_tail_calls(func: &mut IrFunc) {
    if func.blocks.is_empty() || !matches!(func.ret_ty, IrType::I64 | IrType::Bool | IrType::Void) {
        return;
    }
    let self_name = func.name.clone();
    let param_slots: Vec<SlotId> = func.params.iter().map(|(_, s)| *s).collect();
    if param_slots
        .iter()
        .any(|s| func.slot_words[s.0 as usize] != 1)
    {
        return;
    }
    // Skip functions whose address-taken slots or active regions require cleanup.
    for bb in &func.blocks {
        for inst in &bb.insts {
            if matches!(inst, Inst::RegionEnter { .. } | Inst::RegionExit { .. }) {
                return;
            }
        }
    }

    let entry_id = func.blocks[0].id;

    for bb in &mut func.blocks {
        let is_tail_call = match (&bb.term, bb.insts.last()) {
            (
                Terminator::Ret(Some(ret_v)),
                Some(Inst::Call {
                    dst: Some(call_dst),
                    callee,
                    args,
                }),
            ) => ret_v == call_dst && callee == &self_name && args.len() == param_slots.len(),
            (
                Terminator::Ret(None),
                Some(Inst::Call {
                    dst: None,
                    callee,
                    args,
                }),
            ) => callee == &self_name && args.len() == param_slots.len(),
            _ => false,
        };
        if !is_tail_call {
            continue;
        }
        let args = match bb.insts.pop().unwrap() {
            Inst::Call { args, .. } => args,
            _ => unreachable!(),
        };
        // Stage args into fresh temp slots first to avoid clobbering during swaps like gcd(b, a % b).
        let mut temp_slots = Vec::with_capacity(args.len());
        for arg in args {
            let tmp = SlotId(func.slot_words.len() as u32);
            func.slot_words.push(1);
            bb.insts.push(Inst::StoreSlot {
                slot: tmp,
                src: arg,
            });
            temp_slots.push(tmp);
        }
        for (tmp, param_slot) in temp_slots.into_iter().zip(param_slots.iter().copied()) {
            let v = VReg(func.next_vreg);
            func.next_vreg += 1;
            bb.insts.push(Inst::LoadSlot { dst: v, slot: tmp });
            bb.insts.push(Inst::StoreSlot {
                slot: param_slot,
                src: v,
            });
        }
        bb.term = Terminator::Br(entry_id);
    }
}
