use std::collections::{HashMap, HashSet};

use crate::ir::*;

use super::dce::{rewrite_inst_uses, rewrite_term_uses};

#[derive(Clone, Copy)]
enum EntryConst {
    Int(i64),
    Bool(bool),
}

/// Cross-block constant propagation for single-def, non-address-taken slots
/// initialized to a constant in the entry block (which dominates every other block).
pub(super) fn propagate_entry_const_slots(func: &mut IrFunc) {
    if func.blocks.len() < 2 {
        return;
    }

    let mut pinned: HashSet<SlotId> = HashSet::new();
    for &(_, pslot) in &func.params {
        pinned.insert(pslot);
    }

    let mut store_count: HashMap<SlotId, usize> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            match *inst {
                Inst::AddrOfSlot { slot, .. } => {
                    pinned.insert(slot);
                }
                Inst::RegionEnter { state_slot }
                | Inst::RegionAlloc { state_slot, .. }
                | Inst::RegionExit { state_slot }
                | Inst::VecNew { state_slot, .. }
                | Inst::SBufNew { state_slot, .. } => {
                    pinned.insert(state_slot);
                }
                Inst::StoreSlot { slot, .. } => {
                    *store_count.entry(slot).or_insert(0) += 1;
                }
                _ => {}
            }
        }
    }

    let mut entry_ints: HashMap<VReg, i64> = HashMap::new();
    let mut entry_bools: HashMap<VReg, bool> = HashMap::new();
    let mut const_slots: HashMap<SlotId, EntryConst> = HashMap::new();
    for inst in &func.blocks[0].insts {
        match *inst {
            Inst::ConstInt { dst, val } => {
                entry_ints.insert(dst, val);
            }
            Inst::ConstBool { dst, val } => {
                entry_bools.insert(dst, val);
            }
            Inst::StoreSlot { slot, src }
                if !pinned.contains(&slot) && store_count.get(&slot).copied() == Some(1) =>
            {
                if let Some(&v) = entry_ints.get(&src) {
                    const_slots.insert(slot, EntryConst::Int(v));
                } else if let Some(&b) = entry_bools.get(&src) {
                    const_slots.insert(slot, EntryConst::Bool(b));
                }
            }
            _ => {}
        }
    }

    if const_slots.is_empty() {
        return;
    }

    for bb in &mut func.blocks {
        for inst in &mut bb.insts {
            if let Inst::LoadSlot { dst, slot } = *inst
                && let Some(&c) = const_slots.get(&slot)
            {
                *inst = match c {
                    EntryConst::Int(val) => Inst::ConstInt { dst, val },
                    EntryConst::Bool(val) => Inst::ConstBool { dst, val },
                };
            }
        }
    }
}

fn exact_log2(n: i64) -> Option<i64> {
    if n > 0 && (n & (n - 1)) == 0 {
        Some(n.trailing_zeros() as i64)
    } else {
        None
    }
}

pub(super) fn fold_and_strength_reduce(func: &mut IrFunc) {
    for bb in &mut func.blocks {
        let mut const_ints: HashMap<VReg, i64> = HashMap::new();
        let mut const_bools: HashMap<VReg, bool> = HashMap::new();
        let mut const_floats: HashMap<VReg, f64> = HashMap::new();
        let mut u8_vregs: std::collections::HashSet<VReg> = std::collections::HashSet::new();
        let mut copies: HashMap<VReg, VReg> = HashMap::new();
        let mut next_temp = func.next_vreg;
        let mut extra_insts: Vec<(usize, Inst)> = Vec::new();

        for (idx, inst) in bb.insts.iter_mut().enumerate() {
            if !copies.is_empty() {
                rewrite_inst_uses(inst, &copies);
            }
            let replacement: Option<Inst> = match *inst {
                Inst::ConstInt { dst, val } => {
                    const_ints.insert(dst, val);
                    None
                }
                Inst::ConstBool { dst, val } => {
                    const_bools.insert(dst, val);
                    None
                }
                Inst::StrByteAt { dst, .. } | Inst::PtrReadU8 { dst, .. } => {
                    u8_vregs.insert(dst);
                    None
                }
                Inst::Neg { dst, src } => const_ints
                    .get(&src)
                    .and_then(|v| v.checked_neg())
                    .map(|res| {
                        const_ints.insert(dst, res);
                        Inst::ConstInt { dst, val: res }
                    })
                    .or_else(|| {
                        const_floats.get(&src).copied().map(|v| {
                            let res = -v;
                            const_floats.insert(dst, res);
                            Inst::ConstInt {
                                dst,
                                val: res.to_bits() as i64,
                            }
                        })
                    }),
                Inst::FNeg { dst, src } => const_floats.get(&src).copied().map(|v| {
                    let res = -v;
                    const_floats.insert(dst, res);
                    Inst::ConstInt {
                        dst,
                        val: res.to_bits() as i64,
                    }
                }),
                Inst::FAdd { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_floats.get(&lhs), const_floats.get(&rhs)) {
                        let res = a + b;
                        if res.is_finite() {
                            const_floats.insert(dst, res);
                            Some(Inst::ConstInt {
                                dst,
                                val: res.to_bits() as i64,
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                Inst::FSub { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_floats.get(&lhs), const_floats.get(&rhs)) {
                        let res = a - b;
                        if res.is_finite() {
                            const_floats.insert(dst, res);
                            Some(Inst::ConstInt {
                                dst,
                                val: res.to_bits() as i64,
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                Inst::FMul { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_floats.get(&lhs), const_floats.get(&rhs)) {
                        let res = a * b;
                        if res.is_finite() {
                            const_floats.insert(dst, res);
                            Some(Inst::ConstInt {
                                dst,
                                val: res.to_bits() as i64,
                            })
                        } else {
                            None
                        }
                    } else if const_floats.get(&lhs) == Some(&2.0) {
                        // IEEE 754: 2.0 * x is bit-for-bit identical to x + x (avoids mulsd + const load).
                        Some(Inst::FAdd { dst, lhs: rhs, rhs })
                    } else if const_floats.get(&rhs) == Some(&2.0) {
                        Some(Inst::FAdd { dst, lhs, rhs: lhs })
                    } else {
                        None
                    }
                }
                Inst::FDiv { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_floats.get(&lhs), const_floats.get(&rhs)) {
                        let res = a / b;
                        if res.is_finite() {
                            const_floats.insert(dst, res);
                            Some(Inst::ConstInt {
                                dst,
                                val: res.to_bits() as i64,
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                Inst::FCmp { dst, op, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_floats.get(&lhs), const_floats.get(&rhs)) {
                        let res = match op {
                            CmpOp::Eq => a == b,
                            CmpOp::NotEq => a != b,
                            CmpOp::Lt => a < b,
                            CmpOp::LtEq => a <= b,
                            CmpOp::Gt => a > b,
                            CmpOp::GtEq => a >= b,
                        };
                        const_bools.insert(dst, res);
                        Some(Inst::ConstBool { dst, val: res })
                    } else {
                        None
                    }
                }
                Inst::Not { dst, src } => const_bools.get(&src).copied().map(|v| {
                    const_bools.insert(dst, !v);
                    Inst::ConstBool { dst, val: !v }
                }),
                Inst::Add { dst, lhs, rhs, .. } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        a.checked_add(b).map(|res| {
                            const_ints.insert(dst, res);
                            Inst::ConstInt { dst, val: res }
                        })
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                        None
                    } else if const_ints.get(&lhs) == Some(&0) {
                        copies.insert(dst, rhs);
                        None
                    } else {
                        None
                    }
                }
                Inst::Sub {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        a.checked_sub(b).map(|res| {
                            const_ints.insert(dst, res);
                            Inst::ConstInt { dst, val: res }
                        })
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                        None
                    } else if lhs == rhs && !check_overflow {
                        const_ints.insert(dst, 0);
                        Some(Inst::ConstInt { dst, val: 0 })
                    } else {
                        None
                    }
                }
                Inst::Mul {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        a.checked_mul(b).map(|res| {
                            const_ints.insert(dst, res);
                            Inst::ConstInt { dst, val: res }
                        })
                    } else if const_ints.get(&rhs) == Some(&1) {
                        copies.insert(dst, lhs);
                        None
                    } else if const_ints.get(&lhs) == Some(&1) {
                        copies.insert(dst, rhs);
                        None
                    } else if !check_overflow {
                        // Strength reduction: `x * 2^k` -> `x << k`, `x * 0` -> `0`
                        if const_ints.get(&rhs) == Some(&0) || const_ints.get(&lhs) == Some(&0) {
                            const_ints.insert(dst, 0);
                            Some(Inst::ConstInt { dst, val: 0 })
                        } else if let Some(&b) = const_ints.get(&rhs)
                            && let Some(k) = exact_log2(b)
                            && k > 0
                        {
                            let shift_reg = VReg(next_temp);
                            next_temp += 1;
                            extra_insts.push((
                                idx,
                                Inst::ConstInt {
                                    dst: shift_reg,
                                    val: k,
                                },
                            ));
                            Some(Inst::Shl {
                                dst,
                                lhs,
                                rhs: shift_reg,
                            })
                        } else if let Some(&a) = const_ints.get(&lhs)
                            && let Some(k) = exact_log2(a)
                            && k > 0
                        {
                            let shift_reg = VReg(next_temp);
                            next_temp += 1;
                            extra_insts.push((
                                idx,
                                Inst::ConstInt {
                                    dst: shift_reg,
                                    val: k,
                                },
                            ));
                            Some(Inst::Shl {
                                dst,
                                lhs: rhs,
                                rhs: shift_reg,
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                Inst::UDiv { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if b != 0 {
                            let res = ((a as u64) / (b as u64)) as i64;
                            const_ints.insert(dst, res);
                            Some(Inst::ConstInt { dst, val: res })
                        } else {
                            None
                        }
                    } else if const_ints.get(&rhs) == Some(&1) {
                        copies.insert(dst, lhs);
                        None
                    } else {
                        None
                    }
                }
                Inst::URem { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if b != 0 {
                            let res = ((a as u64) % (b as u64)) as i64;
                            const_ints.insert(dst, res);
                            Some(Inst::ConstInt { dst, val: res })
                        } else {
                            None
                        }
                    } else if const_ints.get(&rhs) == Some(&1) {
                        const_ints.insert(dst, 0);
                        Some(Inst::ConstInt { dst, val: 0 })
                    } else {
                        None
                    }
                }
                Inst::Div { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if b != 0 {
                            a.checked_div(b).map(|res| {
                                const_ints.insert(dst, res);
                                Inst::ConstInt { dst, val: res }
                            })
                        } else {
                            None
                        }
                    } else if const_ints.get(&rhs) == Some(&1) {
                        copies.insert(dst, lhs);
                        None
                    } else {
                        None
                    }
                }
                Inst::Rem { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if b != 0 {
                            a.checked_rem(b).map(|res| {
                                const_ints.insert(dst, res);
                                Inst::ConstInt { dst, val: res }
                            })
                        } else {
                            None
                        }
                    } else if const_ints.get(&rhs) == Some(&1) {
                        const_ints.insert(dst, 0);
                        Some(Inst::ConstInt { dst, val: 0 })
                    } else {
                        None
                    }
                }
                Inst::BitAnd { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a & b;
                        const_ints.insert(dst, res);
                        Some(Inst::ConstInt { dst, val: res })
                    } else if const_ints.get(&rhs) == Some(&0) || const_ints.get(&lhs) == Some(&0) {
                        const_ints.insert(dst, 0);
                        Some(Inst::ConstInt { dst, val: 0 })
                    } else if const_ints.get(&rhs) == Some(&-1) {
                        copies.insert(dst, lhs);
                        None
                    } else if const_ints.get(&lhs) == Some(&-1) {
                        copies.insert(dst, rhs);
                        None
                    } else if const_ints.get(&rhs) == Some(&255) && u8_vregs.contains(&lhs) {
                        // StrByteAt / PtrReadU8 are already zero-extended to 0..=255.
                        copies.insert(dst, lhs);
                        u8_vregs.insert(dst);
                        None
                    } else if const_ints.get(&lhs) == Some(&255) && u8_vregs.contains(&rhs) {
                        copies.insert(dst, rhs);
                        u8_vregs.insert(dst);
                        None
                    } else {
                        if matches!(const_ints.get(&rhs), Some(0..=255))
                            || matches!(const_ints.get(&lhs), Some(0..=255))
                        {
                            u8_vregs.insert(dst);
                        }
                        None
                    }
                }
                Inst::BitOr { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a | b;
                        const_ints.insert(dst, res);
                        Some(Inst::ConstInt { dst, val: res })
                    } else if const_ints.get(&rhs) == Some(&-1) || const_ints.get(&lhs) == Some(&-1)
                    {
                        const_ints.insert(dst, -1);
                        Some(Inst::ConstInt { dst, val: -1 })
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                        None
                    } else if const_ints.get(&lhs) == Some(&0) {
                        copies.insert(dst, rhs);
                        None
                    } else {
                        None
                    }
                }
                Inst::BitXor { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a ^ b;
                        const_ints.insert(dst, res);
                        Some(Inst::ConstInt { dst, val: res })
                    } else if lhs == rhs {
                        const_ints.insert(dst, 0);
                        Some(Inst::ConstInt { dst, val: 0 })
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                        None
                    } else if const_ints.get(&lhs) == Some(&0) {
                        copies.insert(dst, rhs);
                        None
                    } else {
                        None
                    }
                }
                Inst::Shl { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a.wrapping_shl(b as u32);
                        const_ints.insert(dst, res);
                        Some(Inst::ConstInt { dst, val: res })
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                        None
                    } else {
                        None
                    }
                }
                Inst::Shr { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a.wrapping_shr(b as u32);
                        const_ints.insert(dst, res);
                        Some(Inst::ConstInt { dst, val: res })
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                        None
                    } else {
                        None
                    }
                }
                Inst::UShr { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = (a as u64).wrapping_shr(b as u32) as i64;
                        const_ints.insert(dst, res);
                        Some(Inst::ConstInt { dst, val: res })
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                        None
                    } else {
                        None
                    }
                }
                Inst::UCmp { dst, op, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let (ua, ub) = (a as u64, b as u64);
                        let res = match op {
                            CmpOp::Eq => ua == ub,
                            CmpOp::NotEq => ua != ub,
                            CmpOp::Lt => ua < ub,
                            CmpOp::LtEq => ua <= ub,
                            CmpOp::Gt => ua > ub,
                            CmpOp::GtEq => ua >= ub,
                        };
                        const_bools.insert(dst, res);
                        Some(Inst::ConstBool { dst, val: res })
                    } else {
                        None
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
                        const_bools.insert(dst, res);
                        Some(Inst::ConstBool { dst, val: res })
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(new_inst) = replacement {
                *inst = new_inst;
            }
        }

        // Insert any generated shift-amount constants immediately before their Shl.
        for (pos, new_inst) in extra_insts.into_iter().rev() {
            bb.insts.insert(pos, new_inst);
        }
        func.next_vreg = next_temp;

        // Propagate copies into block terminators too.
        if !copies.is_empty() {
            rewrite_term_uses(&mut bb.term, &copies);
        }

        // Fold constant conditional branches into unconditional branches.
        if let Terminator::CondBr {
            cond,
            then_bb,
            else_bb,
        } = bb.term
            && let Some(&b) = const_bools.get(&cond)
        {
            bb.term = Terminator::Br(if b { then_bb } else { else_bb });
        }
    }

    // Match `((x >> n) | (x << (32 - n))) & 0xFFFF_FFFF` -> `RotR32 { dst, src: x, bits: n }`.
    // Track slot versions so two `LoadSlot`s of the same unmodified slot match.
    for bb in &mut func.blocks {
        let mut consts: HashMap<VReg, i64> = HashMap::new();
        let mut shr_defs: HashMap<VReg, (VReg, u8)> = HashMap::new();
        let mut shl_defs: HashMap<VReg, (VReg, u8)> = HashMap::new();
        let mut or_rotr: HashMap<VReg, (VReg, u8)> = HashMap::new();
        let mut slot_ver: HashMap<SlotId, u32> = HashMap::new();
        let mut vreg_origin: HashMap<VReg, (SlotId, u32)> = HashMap::new();

        for inst in &mut bb.insts {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    consts.insert(dst, val);
                }
                Inst::LoadSlot { dst, slot } => {
                    let ver = *slot_ver.entry(slot).or_insert(0);
                    vreg_origin.insert(dst, (slot, ver));
                }
                Inst::StoreSlot { slot, .. } => {
                    *slot_ver.entry(slot).or_insert(0) += 1;
                }
                Inst::Shr { dst, lhs, rhs } | Inst::UShr { dst, lhs, rhs } => {
                    if let Some(&n) = consts.get(&rhs)
                        && (1..=31).contains(&n)
                    {
                        shr_defs.insert(dst, (lhs, n as u8));
                    }
                }
                Inst::Shl { dst, lhs, rhs } => {
                    if let Some(&m) = consts.get(&rhs)
                        && (1..=31).contains(&m)
                    {
                        shl_defs.insert(dst, (lhs, m as u8));
                    }
                }
                Inst::BitOr { dst, lhs, rhs } => {
                    let pair = shr_defs
                        .get(&lhs)
                        .and_then(|&(x1, n)| shl_defs.get(&rhs).map(|&(x2, m)| (x1, n, x2, m)))
                        .or_else(|| {
                            shr_defs.get(&rhs).and_then(|&(x1, n)| {
                                shl_defs.get(&lhs).map(|&(x2, m)| (x1, n, x2, m))
                            })
                        });
                    if let Some((x1, n, x2, m)) = pair {
                        let same = x1 == x2
                            || matches!(
                                (vreg_origin.get(&x1), vreg_origin.get(&x2)),
                                (Some(a), Some(b)) if a == b
                            );
                        if same && n + m == 32 {
                            or_rotr.insert(dst, (x1, n));
                        }
                    }
                }
                Inst::BitAnd { dst, lhs, rhs } => {
                    let hit = if consts.get(&rhs) == Some(&0xFFFF_FFFF) {
                        or_rotr.get(&lhs).copied()
                    } else if consts.get(&lhs) == Some(&0xFFFF_FFFF) {
                        or_rotr.get(&rhs).copied()
                    } else {
                        None
                    };
                    if let Some((src, bits)) = hit {
                        *inst = Inst::RotR32 { dst, src, bits };
                    }
                }
                _ => {}
            }
        }
    }

    // Simplify `(x % 2) == 0` / `(x % 2) != 0` to `(x & 1) == 0` / `(x & 1) != 0`.
    // Exact for all signed i64 (including negative values and i64::MIN).
    let mut use_counts: HashMap<VReg, usize> = HashMap::new();
    for bb in &func.blocks {
        for inst in &bb.insts {
            inst.for_each_use(|u| *use_counts.entry(u).or_insert(0) += 1);
        }
        bb.term
            .for_each_use(|u| *use_counts.entry(u).or_insert(0) += 1);
    }
    let mut next_temp = func.next_vreg;
    for bb in &mut func.blocks {
        let mut consts: HashMap<VReg, i64> = HashMap::new();
        let mut rem2_idx: HashMap<VReg, (usize, VReg)> = HashMap::new();
        let mut to_rewrite: Vec<(usize, VReg, VReg)> = Vec::new();
        for (idx, inst) in bb.insts.iter().enumerate() {
            match *inst {
                Inst::ConstInt { dst, val } => {
                    consts.insert(dst, val);
                }
                Inst::Rem { dst, lhs, rhs }
                    if consts.get(&rhs) == Some(&2)
                        && use_counts.get(&dst).copied().unwrap_or(0) == 1 =>
                {
                    rem2_idx.insert(dst, (idx, lhs));
                }
                Inst::Cmp {
                    op: CmpOp::Eq | CmpOp::NotEq,
                    lhs,
                    rhs,
                    ..
                } => {
                    if consts.get(&rhs) == Some(&0)
                        && let Some(&(ridx, src_x)) = rem2_idx.get(&lhs)
                    {
                        to_rewrite.push((ridx, lhs, src_x));
                    } else if consts.get(&lhs) == Some(&0)
                        && let Some(&(ridx, src_x)) = rem2_idx.get(&rhs)
                    {
                        to_rewrite.push((ridx, rhs, src_x));
                    }
                }
                _ => {}
            }
        }
        // Apply in reverse index order so earlier insertion indices stay valid.
        to_rewrite.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (ridx, dst, src_x) in to_rewrite {
            let mask_v = VReg(next_temp);
            next_temp += 1;
            bb.insts[ridx] = Inst::BitAnd {
                dst,
                lhs: src_x,
                rhs: mask_v,
            };
            bb.insts.insert(
                ridx,
                Inst::ConstInt {
                    dst: mask_v,
                    val: 1,
                },
            );
        }
    }
    func.next_vreg = next_temp;
}
