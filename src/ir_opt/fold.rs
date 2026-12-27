use std::collections::HashMap;

use crate::ir::*;

use super::dce::{rewrite_inst_uses, rewrite_term_uses};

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
                    } else {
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
}
