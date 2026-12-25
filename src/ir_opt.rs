use std::collections::HashMap;

use crate::ir::*;

pub fn optimize(module: &mut IrModule) {
    for func in &mut module.funcs {
        fold_constants(func);
    }
}

fn fold_constants(func: &mut IrFunc) {
    for bb in &mut func.blocks {
        let mut const_ints: HashMap<VReg, i64> = HashMap::new();
        let mut const_bools: HashMap<VReg, bool> = HashMap::new();

        for inst in &mut bb.insts {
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
                Inst::Mul { dst, lhs, rhs, .. } => {
                    if let (Some(&a), Some(&b)) = (const_ints.get(&lhs), const_ints.get(&rhs)) {
                        if let Some(res) = a.checked_mul(b) {
                            *inst = Inst::ConstInt { dst, val: res };
                            const_ints.insert(dst, res);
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

        // Fold constant conditional branches into unconditional branches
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
