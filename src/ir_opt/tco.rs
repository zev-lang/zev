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
            && ret_v == add_dst
            && callee == &self_name
            && args.len() == param_slots.len()
        {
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
    let mut init_bb = BasicBlock {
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
        inst_lines: Vec::new(),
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

        // If `other_v` was defined before trailing pure argument-prep instructions (e.g. `fib`:
        // `v7 = call fib(n-1); v8 = load n; v9 = 2; v10 = sub v8, v9`), emit `acc += v7` right
        // after `other_v`'s def so `v7` and `v10` don't overlap and consume two extra callee-saved regs!
        let other_def_pos = bb.insts.iter().position(|inst| {
            let mut defs_other = false;
            inst.for_each_def(|d| {
                if d == other_v {
                    defs_other = true;
                }
            });
            defs_other
        });
        let can_hoist_acc = args.len() == 1
            && other_def_pos.is_some_and(|p| {
                p + 1 < bb.insts.len()
                    && bb.insts[p + 1..].iter().all(|inst| {
                        matches!(
                            inst,
                            Inst::LoadSlot { slot, .. } if *slot != acc_slot
                        ) || matches!(
                            inst,
                            Inst::ConstInt { .. }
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
                        )
                    })
            });

        if can_hoist_acc {
            let insert_at = other_def_pos.unwrap() + 1;
            bb.insts.insert(
                insert_at,
                Inst::StoreSlot {
                    slot: acc_slot,
                    src: new_acc,
                },
            );
            bb.insts.insert(
                insert_at,
                Inst::Add {
                    dst: new_acc,
                    lhs: old_acc,
                    rhs: other_v,
                    check_overflow: false,
                },
            );
            bb.insts.insert(
                insert_at,
                Inst::LoadSlot {
                    dst: old_acc,
                    slot: acc_slot,
                },
            );
        } else {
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
        }

        if args.len() == 1 {
            // Single-parameter tail recursion: write directly without temp slot (avoids extra reg/movs).
            bb.insts.push(Inst::StoreSlot {
                slot: param_slots[0],
                src: args[0],
            });
        } else {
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

    // Peel a shrink-wrappable base-case fast path before `init_bb` when the original entry
    // block is `if param <= imm { return param|const } else { ... }`.
    // Eliminates ALL callee-saved push/pop traffic on millions of base-case calls (e.g. fib(0)/fib(1)).
    let peeled_fast: Option<(BasicBlock, BasicBlock, BlockId)> = (|| {
        let entry = &func.blocks[0];
        if entry.insts.len() != 3 {
            return None;
        }
        let (load_dst, load_slot) = match entry.insts[0] {
            Inst::LoadSlot { dst, slot } => (dst, slot),
            _ => return None,
        };
        if !param_slots.contains(&load_slot) {
            return None;
        }
        let (imm_dst, imm_val) = match entry.insts[1] {
            Inst::ConstInt { dst, val } => (dst, val),
            _ => return None,
        };
        let (cmp_dst, cmp_op, cmp_lhs, cmp_rhs) = match entry.insts[2] {
            Inst::Cmp { dst, op, lhs, rhs } => (dst, op, lhs, rhs),
            _ => return None,
        };
        if cmp_lhs != load_dst || cmp_rhs != imm_dst {
            return None;
        }
        let (then_bb, else_bb) = match entry.term {
            Terminator::CondBr {
                cond,
                then_bb,
                else_bb,
            } if cond == cmp_dst => (then_bb, else_bb),
            _ => return None,
        };
        let then_block = func.blocks.iter().find(|b| b.id == then_bb)?;
        // After rewriting above, base block has `[orig_ret_inst, LoadSlot(acc), Add(acc, orig)]`
        if then_block.insts.len() != 3 {
            return None;
        }
        let fast_ret_inst = match then_block.insts[0] {
            Inst::LoadSlot { slot, .. } if param_slots.contains(&slot) => {
                let d = VReg(func.next_vreg);
                func.next_vreg += 1;
                (Inst::LoadSlot { dst: d, slot }, d)
            }
            Inst::ConstInt { val, .. } => {
                let d = VReg(func.next_vreg);
                func.next_vreg += 1;
                (Inst::ConstInt { dst: d, val }, d)
            }
            _ => return None,
        };
        let fast_entry_id = BlockId(init_id.0 + 1);
        let fast_ret_id = BlockId(init_id.0 + 2);
        let p_v = VReg(func.next_vreg);
        func.next_vreg += 1;
        let i_v = VReg(func.next_vreg);
        func.next_vreg += 1;
        let c_v = VReg(func.next_vreg);
        func.next_vreg += 1;
        let fast_entry = BasicBlock {
            id: fast_entry_id,
            insts: vec![
                Inst::LoadSlot {
                    dst: p_v,
                    slot: load_slot,
                },
                Inst::ConstInt {
                    dst: i_v,
                    val: imm_val,
                },
                Inst::Cmp {
                    dst: c_v,
                    op: cmp_op,
                    lhs: p_v,
                    rhs: i_v,
                },
            ],
            inst_lines: Vec::new(),
            term: Terminator::CondBr {
                cond: c_v,
                then_bb: fast_ret_id,
                else_bb: init_id,
            },
        };
        let fast_ret = BasicBlock {
            id: fast_ret_id,
            insts: vec![fast_ret_inst.0],
            inst_lines: Vec::new(),
            term: Terminator::Ret(Some(fast_ret_inst.1)),
        };
        Some((fast_entry, fast_ret, else_bb))
    })();

    if let Some((fast_entry, fast_ret, else_bb)) = peeled_fast {
        // Skip the redundant base-case compare on the first iteration since `fast_entry`
        // already proved the condition is false, and place `else_bb` immediately after
        // `init_bb` so both entry and loop-exit become zero-overhead fallthroughs.
        if let Some(pos) = func.blocks.iter().position(|b| b.id == else_bb) {
            let loop_bb = func.blocks.remove(pos);
            func.blocks.insert(0, loop_bb);
        }
        init_bb.term = Terminator::Br(else_bb);
        func.blocks.insert(0, init_bb);
        func.blocks.insert(0, fast_ret);
        func.blocks.insert(0, fast_entry);
    } else {
        func.blocks.insert(0, init_bb);
    }
}
