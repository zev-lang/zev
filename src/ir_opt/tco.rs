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

    optimize_accumulator_tail_calls(func);
}

/// Convert associative additive tail-recursion (`return expr + self(args)` or `return self(args) + expr`)
/// into a loop with an accumulator slot (`acc += expr; params = args; br loop_entry`).
/// Halves call count and stack depth for double recursion like `fib(n)`.
fn optimize_accumulator_tail_calls(func: &mut IrFunc) {
    if func.ret_ty != IrType::I64 || func.blocks.len() < 2 {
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

    // Find blocks ending in: Call(self, args) ; Add(call_dst, other, check_overflow: false) ; Ret(Some(add_dst))
    let mut matches_idx: Vec<(usize, VReg)> = Vec::new();
    for (bi, bb) in func.blocks.iter().enumerate() {
        let len = bb.insts.len();
        if len < 2 {
            continue;
        }
        if let (
            Terminator::Ret(Some(ret_v)),
            Inst::Add {
                dst: add_dst,
                lhs,
                rhs,
                check_overflow: false,
            },
            Inst::Call {
                dst: Some(call_dst),
                callee,
                args,
            },
        ) = (&bb.term, &bb.insts[len - 1], &bb.insts[len - 2])
        {
            if ret_v == add_dst && callee == &self_name && args.len() == param_slots.len() {
                let other = if lhs == call_dst && rhs != call_dst {
                    Some(*rhs)
                } else if rhs == call_dst && lhs != call_dst {
                    Some(*lhs)
                } else {
                    None
                };
                if let Some(other_v) = other {
                    matches_idx.push((bi, other_v));
                }
            }
        }
    }
    if matches_idx.is_empty() {
        return;
    }

    // Allocate accumulator slot and prepend an init block that sets acc = 0 and jumps to loop_entry.
    let loop_entry = func.blocks[0].id;
    let acc_slot = SlotId(func.slot_words.len() as u32);
    func.slot_words.push(1);
    let init_id = BlockId(func.blocks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1);
    let zero_v = VReg(func.next_vreg);
    func.next_vreg += 1;
    let init_bb = BasicBlock {
        id: init_id,
        insts: vec![
            Inst::ConstInt {
                dst: zero_v,
                val: 0,
            },
            Inst::StoreSlot {
                slot: acc_slot,
                src: zero_v,
            },
        ],
        term: Terminator::Br(loop_entry),
    };

    // Transform matching accumulator tail-call blocks into loop back-edges.
    for (bi, other_v) in matches_idx {
        let bb = &mut func.blocks[bi];
        bb.insts.pop(); // Add
        let args = match bb.insts.pop().unwrap() {
            Inst::Call { args, .. } => args,
            _ => unreachable!(),
        };
        let old_acc = VReg(func.next_vreg);
        func.next_vreg += 1;
        let new_acc = VReg(func.next_vreg);
        func.next_vreg += 1;
        bb.insts.push(Inst::LoadSlot {
            dst: old_acc,
            slot: acc_slot,
        });
        bb.insts.push(Inst::Add {
            dst: new_acc,
            lhs: old_acc,
            rhs: other_v,
            check_overflow: false,
        });
        bb.insts.push(Inst::StoreSlot {
            slot: acc_slot,
            src: new_acc,
        });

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
        bb.term = Terminator::Br(loop_entry);
    }

    // Rewrite every remaining Ret(Some(v)) to return acc + v.
    for bb in &mut func.blocks {
        if let Terminator::Ret(Some(v)) = bb.term {
            let old_acc = VReg(func.next_vreg);
            func.next_vreg += 1;
            let sum_v = VReg(func.next_vreg);
            func.next_vreg += 1;
            bb.insts.push(Inst::LoadSlot {
                dst: old_acc,
                slot: acc_slot,
            });
            bb.insts.push(Inst::Add {
                dst: sum_v,
                lhs: old_acc,
                rhs: v,
                check_overflow: false,
            });
            bb.term = Terminator::Ret(Some(sum_v));
        }
    }

    func.blocks.insert(0, init_bb);
}
