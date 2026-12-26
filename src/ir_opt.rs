use std::collections::{HashMap, HashSet, VecDeque};

use crate::ir::*;

pub fn optimize(module: &mut IrModule) {
    // Pass 1: constant folding, algebraic identities, strength reduction, branch folding.
    for func in &mut module.funcs {
        fold_and_strength_reduce(func);
        prune_unreachable_blocks(func);
    }

    // Pass 2: inline tiny pure single-block leaf functions (e.g. abs_i64, bit_get, is_even).
    inline_tiny_leaves(module);

    // Pass 3: self tail-call optimization (turns tail recursion into O(1)-stack loops!).
    for func in &mut module.funcs {
        optimize_tail_calls(func);
    }

    // Pass 4: clean up newly exposed constants and dead blocks after inlining/TCO.
    for func in &mut module.funcs {
        fold_and_strength_reduce(func);
        prune_unreachable_blocks(func);
    }
}

/// Remove basic blocks not reachable from the entry block (`blocks[0]`).
/// Shrinks emitted machine code and eliminates dead edges for register allocation.
fn prune_unreachable_blocks(func: &mut IrFunc) {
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
            | Terminator::Trap(_)
            | Terminator::Unreachable => {}
        }
    }

    if reachable.len() < func.blocks.len() {
        func.blocks.retain(|b| reachable.contains(&b.id));
    }
}

/// Returns `Some(k)` if `n` is a positive power of two (`n == 1 << k`).
fn exact_log2(n: i64) -> Option<i64> {
    if n > 0 && (n & (n - 1)) == 0 {
        Some(n.trailing_zeros() as i64)
    } else {
        None
    }
}

fn fold_and_strength_reduce(func: &mut IrFunc) {
    for bb in &mut func.blocks {
        let mut const_ints: HashMap<VReg, i64> = HashMap::new();
        let mut const_bools: HashMap<VReg, bool> = HashMap::new();
        let mut next_temp = func.next_vreg;
        let mut extra_insts: Vec<(usize, Inst)> = Vec::new();

        for (idx, inst) in bb.insts.iter_mut().enumerate() {
            match inst.clone() {
                Inst::ConstInt { dst, val } => {
                    const_ints.insert(dst, val);
                }
                Inst::ConstBool { dst, val } => {
                    const_bools.insert(dst, val);
                }
                Inst::Neg { dst, src } => {
                    if let Some(&v) = const_ints.get(&src) {
                        if let Some(res) = v.checked_neg() {
                            *inst = Inst::ConstInt { dst, val: res };
                            const_ints.insert(dst, res);
                        }
                    }
                }
                Inst::Not { dst, src } => {
                    if let Some(&v) = const_bools.get(&src) {
                        *inst = Inst::ConstBool { dst, val: !v };
                        const_bools.insert(dst, !v);
                    }
                }
                Inst::Add { dst, lhs, rhs, .. } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if let Some(res) = a.checked_add(b) {
                            *inst = Inst::ConstInt { dst, val: res };
                            const_ints.insert(dst, res);
                        }
                    }
                }
                Inst::Sub { dst, lhs, rhs, .. } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if let Some(res) = a.checked_sub(b) {
                            *inst = Inst::ConstInt { dst, val: res };
                            const_ints.insert(dst, res);
                        }
                    }
                }
                Inst::Mul {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if let Some(res) = a.checked_mul(b) {
                            *inst = Inst::ConstInt { dst, val: res };
                            const_ints.insert(dst, res);
                        }
                    } else if !check_overflow {
                        // Strength reduction: `x * 2^k` -> `x << k`, `x * 0` -> `0`, `x * 1` -> `x`
                        if const_ints.get(&rhs) == Some(&0) || const_ints.get(&lhs) == Some(&0) {
                            *inst = Inst::ConstInt { dst, val: 0 };
                            const_ints.insert(dst, 0);
                        } else if let Some(&b) = const_ints.get(&rhs) {
                            if let Some(k) = exact_log2(b) {
                                if k > 0 {
                                    let shift_reg = VReg(next_temp);
                                    next_temp += 1;
                                    extra_insts.push((
                                        idx,
                                        Inst::ConstInt {
                                            dst: shift_reg,
                                            val: k,
                                        },
                                    ));
                                    *inst = Inst::Shl {
                                        dst,
                                        lhs,
                                        rhs: shift_reg,
                                    };
                                }
                            }
                        } else if let Some(&a) = const_ints.get(&lhs) {
                            if let Some(k) = exact_log2(a) {
                                if k > 0 {
                                    let shift_reg = VReg(next_temp);
                                    next_temp += 1;
                                    extra_insts.push((
                                        idx,
                                        Inst::ConstInt {
                                            dst: shift_reg,
                                            val: k,
                                        },
                                    ));
                                    *inst = Inst::Shl {
                                        dst,
                                        lhs: rhs,
                                        rhs: shift_reg,
                                    };
                                }
                            }
                        }
                    }
                }
                Inst::Div { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if b != 0 {
                            if let Some(res) = a.checked_div(b) {
                                *inst = Inst::ConstInt { dst, val: res };
                                const_ints.insert(dst, res);
                            }
                        }
                    }
                }
                Inst::Rem { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if b != 0 {
                            if let Some(res) = a.checked_rem(b) {
                                *inst = Inst::ConstInt { dst, val: res };
                                const_ints.insert(dst, res);
                            }
                        }
                    }
                }
                Inst::BitAnd { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a & b;
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    }
                }
                Inst::BitOr { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a | b;
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    }
                }
                Inst::BitXor { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a ^ b;
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    }
                }
                Inst::Shl { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a.wrapping_shl(b as u32);
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    }
                }
                Inst::Shr { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a.wrapping_shr(b as u32);
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    }
                }
                Inst::Cmp { dst, op, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = match op {
                            CmpOp::Eq => a == b,
                            CmpOp::NotEq => a != b,
                            CmpOp::Lt => a < b,
                            CmpOp::LtEq => a <= b,
                            CmpOp::Gt => a > b,
                            CmpOp::GtEq => a >= b,
                        };
                        *inst = Inst::ConstBool { dst, val: res };
                        const_bools.insert(dst, res);
                    }
                }
                _ => {}
            }
        }

        // Insert any generated shift-amount constants immediately before their Shl.
        for (pos, new_inst) in extra_insts.into_iter().rev() {
            bb.insts.insert(pos, new_inst);
        }
        func.next_vreg = next_temp;

        // Fold constant conditional branches into unconditional branches.
        if let Terminator::CondBr {
            cond,
            then_bb,
            else_bb,
        } = bb.term
        {
            if let Some(&b) = const_bools.get(&cond) {
                bb.term = Terminator::Br(if b { then_bb } else { else_bb });
            }
        }
    }
}

/// Convert direct self tail-calls `Call(self, args); Ret(Some(r))` into parameter updates
/// followed by `Br(entry_bb)` so tail-recursive functions run in O(1) stack space.
fn optimize_tail_calls(func: &mut IrFunc) {
    if func.blocks.is_empty() || !matches!(func.ret_ty, IrType::I64 | IrType::Bool | IrType::Void) {
        return;
    }
    let self_name = func.name.clone();
    let param_slots: Vec<SlotId> = func.params.iter().map(|(_, s)| *s).collect();
    if param_slots.iter().any(|s| func.slot_words[s.0 as usize] != 1) {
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
    let mut needs_tco_header = false;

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
            _ => false,
        };
        if !is_tail_call {
            continue;
        }
        needs_tco_header = true;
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

    let _ = needs_tco_header;
}

/// Inline tiny pure single-block leaf functions (<= 10 instructions, scalar I64/Bool params/ret).
fn inline_tiny_leaves(module: &mut IrModule) {
    let mut leaves: HashMap<String, IrFunc> = HashMap::new();
    for f in &module.funcs {
        if f.name == "main" || f.blocks.len() != 1 {
            continue;
        }
        if !matches!(f.ret_ty, IrType::I64 | IrType::Bool) {
            continue;
        }
        if f.params.iter().any(|(t, _)| !matches!(t, IrType::I64 | IrType::Bool)) {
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
                    | Inst::Cmp { .. }
            )
        });
        if pure {
            leaves.insert(f.name.clone(), f.clone());
        }
    }
    if leaves.is_empty() {
        return;
    }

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
                {
                    if callee != &caller_name {
                        if let Some(leaf) = leaves.get(callee) {
                            if args.len() == leaf.params.len() {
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
                        }
                    }
                }
                new_insts.push(inst);
            }
            bb.insts = new_insts;
        }
    }
}

fn remap_inst(
    inst: &Inst,
    ms: &impl Fn(SlotId) -> SlotId,
    mv: &impl Fn(VReg) -> VReg,
) -> Inst {
    match inst.clone() {
        Inst::ConstInt { dst, val } => Inst::ConstInt { dst: mv(dst), val },
        Inst::ConstBool { dst, val } => Inst::ConstBool { dst: mv(dst), val },
        Inst::LoadSlot { dst, slot } => Inst::LoadSlot {
            dst: mv(dst),
            slot: ms(slot),
        },
        Inst::StoreSlot { slot, src } => Inst::StoreSlot {
            slot: ms(slot),
            src: mv(src),
        },
        Inst::Neg { dst, src } => Inst::Neg {
            dst: mv(dst),
            src: mv(src),
        },
        Inst::Not { dst, src } => Inst::Not {
            dst: mv(dst),
            src: mv(src),
        },
        Inst::Add {
            dst,
            lhs,
            rhs,
            check_overflow,
        } => Inst::Add {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
            check_overflow,
        },
        Inst::Sub {
            dst,
            lhs,
            rhs,
            check_overflow,
        } => Inst::Sub {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
            check_overflow,
        },
        Inst::Mul {
            dst,
            lhs,
            rhs,
            check_overflow,
        } => Inst::Mul {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
            check_overflow,
        },
        Inst::Div { dst, lhs, rhs } => Inst::Div {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
        },
        Inst::Rem { dst, lhs, rhs } => Inst::Rem {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
        },
        Inst::BitAnd { dst, lhs, rhs } => Inst::BitAnd {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
        },
        Inst::BitOr { dst, lhs, rhs } => Inst::BitOr {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
        },
        Inst::BitXor { dst, lhs, rhs } => Inst::BitXor {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
        },
        Inst::Shl { dst, lhs, rhs } => Inst::Shl {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
        },
        Inst::Shr { dst, lhs, rhs } => Inst::Shr {
            dst: mv(dst),
            lhs: mv(lhs),
            rhs: mv(rhs),
        },
        Inst::Cmp { dst, op, lhs, rhs } => Inst::Cmp {
            dst: mv(dst),
            op,
            lhs: mv(lhs),
            rhs: mv(rhs),
        },
        other => other,
    }
}

fn rewrite_inst_dst_if(inst: &mut Inst, old: VReg, new_dst: VReg) {
    let slot = match inst {
        Inst::ConstInt { dst, .. }
        | Inst::ConstBool { dst, .. }
        | Inst::LoadSlot { dst, .. }
        | Inst::Neg { dst, .. }
        | Inst::Not { dst, .. }
        | Inst::Add { dst, .. }
        | Inst::Sub { dst, .. }
        | Inst::Mul { dst, .. }
        | Inst::Div { dst, .. }
        | Inst::Rem { dst, .. }
        | Inst::BitAnd { dst, .. }
        | Inst::BitOr { dst, .. }
        | Inst::BitXor { dst, .. }
        | Inst::Shl { dst, .. }
        | Inst::Shr { dst, .. }
        | Inst::Cmp { dst, .. } => dst,
        _ => return,
    };
    if *slot == old {
        *slot = new_dst;
    }
}
