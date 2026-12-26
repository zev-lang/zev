use std::collections::HashMap;

use crate::ir::*;

use super::dce::rewrite_inst_uses;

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
        let mut copies: HashMap<VReg, VReg> = HashMap::new();
        let mut next_temp = func.next_vreg;
        let mut extra_insts: Vec<(usize, Inst)> = Vec::new();

        for (idx, inst) in bb.insts.iter_mut().enumerate() {
            if !copies.is_empty() {
                rewrite_inst_uses(inst, &copies);
            }
            match inst.clone() {
                Inst::ConstInt { dst, val } => {
                    const_ints.insert(dst, val);
                }
                Inst::ConstBool { dst, val } => {
                    const_bools.insert(dst, val);
                }
                Inst::Neg { dst, src } => {
                    if let Some(&v) = const_ints.get(&src)
                        && let Some(res) = v.checked_neg() {
                            *inst = Inst::ConstInt { dst, val: res };
                            const_ints.insert(dst, res);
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
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                    } else if const_ints.get(&lhs) == Some(&0) {
                        copies.insert(dst, rhs);
                    }
                }
                Inst::Sub {
                    dst,
                    lhs,
                    rhs,
                    check_overflow,
                } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if let Some(res) = a.checked_sub(b) {
                            *inst = Inst::ConstInt { dst, val: res };
                            const_ints.insert(dst, res);
                        }
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                    } else if lhs == rhs && !check_overflow {
                        *inst = Inst::ConstInt { dst, val: 0 };
                        const_ints.insert(dst, 0);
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
                    } else if const_ints.get(&rhs) == Some(&1) {
                        copies.insert(dst, lhs);
                    } else if const_ints.get(&lhs) == Some(&1) {
                        copies.insert(dst, rhs);
                    } else if !check_overflow {
                        // Strength reduction: `x * 2^k` -> `x << k`, `x * 0` -> `0`
                        if const_ints.get(&rhs) == Some(&0) || const_ints.get(&lhs) == Some(&0) {
                            *inst = Inst::ConstInt { dst, val: 0 };
                            const_ints.insert(dst, 0);
                        } else if let Some(&b) = const_ints.get(&rhs) {
                            if let Some(k) = exact_log2(b)
                                && k > 0 {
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
                        } else if let Some(&a) = const_ints.get(&lhs)
                            && let Some(k) = exact_log2(a)
                                && k > 0 {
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
                Inst::Div { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if b != 0
                            && let Some(res) = a.checked_div(b) {
                                *inst = Inst::ConstInt { dst, val: res };
                                const_ints.insert(dst, res);
                            }
                    } else if const_ints.get(&rhs) == Some(&1) {
                        copies.insert(dst, lhs);
                    }
                }
                Inst::Rem { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if b != 0
                            && let Some(res) = a.checked_rem(b) {
                                *inst = Inst::ConstInt { dst, val: res };
                                const_ints.insert(dst, res);
                            }
                    } else if const_ints.get(&rhs) == Some(&1) {
                        *inst = Inst::ConstInt { dst, val: 0 };
                        const_ints.insert(dst, 0);
                    }
                }
                Inst::BitAnd { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a & b;
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    } else if const_ints.get(&rhs) == Some(&0) || const_ints.get(&lhs) == Some(&0) {
                        *inst = Inst::ConstInt { dst, val: 0 };
                        const_ints.insert(dst, 0);
                    } else if const_ints.get(&rhs) == Some(&-1) {
                        copies.insert(dst, lhs);
                    } else if const_ints.get(&lhs) == Some(&-1) {
                        copies.insert(dst, rhs);
                    }
                }
                Inst::BitOr { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a | b;
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    } else if const_ints.get(&rhs) == Some(&-1) || const_ints.get(&lhs) == Some(&-1)
                    {
                        *inst = Inst::ConstInt { dst, val: -1 };
                        const_ints.insert(dst, -1);
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                    } else if const_ints.get(&lhs) == Some(&0) {
                        copies.insert(dst, rhs);
                    }
                }
                Inst::BitXor { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a ^ b;
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    } else if lhs == rhs {
                        *inst = Inst::ConstInt { dst, val: 0 };
                        const_ints.insert(dst, 0);
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                    } else if const_ints.get(&lhs) == Some(&0) {
                        copies.insert(dst, rhs);
                    }
                }
                Inst::Shl { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a.wrapping_shl(b as u32);
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
                    }
                }
                Inst::Shr { dst, lhs, rhs } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        let res = a.wrapping_shr(b as u32);
                        *inst = Inst::ConstInt { dst, val: res };
                        const_ints.insert(dst, res);
                    } else if const_ints.get(&rhs) == Some(&0) {
                        copies.insert(dst, lhs);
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

        // Propagate copies into block terminators too.
        if !copies.is_empty() {
            let rw = |v: &mut VReg| {
                let mut cur = *v;
                for _ in 0..copies.len() {
                    if let Some(&next) = copies.get(&cur) {
                        cur = next;
                    } else {
                        break;
                    }
                }
                *v = cur;
            };
            match &mut bb.term {
                Terminator::Ret(Some(v)) => rw(v),
                Terminator::Ret2(t, v) => {
                    rw(t);
                    rw(v);
                }
                Terminator::Ret3(t, p, l) => {
                    rw(t);
                    rw(p);
                    rw(l);
                }
                Terminator::CondBr { cond, .. } => rw(cond),
                _ => {}
            }
        }

        // Fold constant conditional branches into unconditional branches.
        if let Terminator::CondBr {
            cond,
            then_bb,
            else_bb,
        } = bb.term
            && let Some(&b) = const_bools.get(&cond) {
                bb.term = Terminator::Br(if b { then_bb } else { else_bb });
            }
    }
}
