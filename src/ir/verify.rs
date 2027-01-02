//! Lightweight structural verifier for `IrModule` / `IrFunc`.
//!
//! Catches malformed control flow, out-of-range slots/strings/vregs, and
//! undefined virtual register uses before backend codegen runs.

use std::collections::HashSet;

use super::{BlockId, Inst, IrFunc, IrModule, Terminator};

/// Verify all functions in `module`. Returns `Err(reason)` on the first
/// structural violation found.
pub fn verify_ir(module: &IrModule) -> Result<(), String> {
    let n_strings = module.strings.len();
    for func in &module.funcs {
        verify_func(func, n_strings)?;
    }
    Ok(())
}

/// Verify a single `IrFunc` against the owning module's string table length.
pub fn verify_func(func: &IrFunc, n_strings: usize) -> Result<(), String> {
    if func.blocks.is_empty() {
        return Err(format!(
            "ir verify [{}]: function has no basic blocks",
            func.name
        ));
    }

    let n_slots = func.slot_words.len();
    for (_, slot) in &func.params {
        if slot.0 as usize >= n_slots {
            return Err(format!(
                "ir verify [{}]: param slot s{} out of bounds (slot_words.len() == {})",
                func.name, slot.0, n_slots
            ));
        }
    }

    let mut block_ids: HashSet<BlockId> = HashSet::with_capacity(func.blocks.len());
    for bb in &func.blocks {
        if !block_ids.insert(bb.id) {
            return Err(format!(
                "ir verify [{}]: duplicate block id bb{}",
                func.name, bb.id.0
            ));
        }
    }

    let mut defined: HashSet<u32> = HashSet::new();
    for bb in &func.blocks {
        if !bb.inst_lines.is_empty() && bb.inst_lines.len() != bb.insts.len() {
            return Err(format!(
                "ir verify [{}::bb{}]: inst_lines len ({}) != insts len ({})",
                func.name,
                bb.id.0,
                bb.inst_lines.len(),
                bb.insts.len()
            ));
        }
        for inst in &bb.insts {
            if let Inst::ConstStrPtr { str_id, .. } = inst
                && str_id.0 as usize >= n_strings
            {
                return Err(format!(
                    "ir verify [{}::bb{}]: str_id {} out of bounds ({})",
                    func.name, bb.id.0, str_id.0, n_strings
                ));
            }
            let mut bad_def = None;
            inst.for_each_def(|v| {
                if v.0 >= func.next_vreg {
                    bad_def = Some(v.0);
                }
                defined.insert(v.0);
            });
            if let Some(v) = bad_def {
                return Err(format!(
                    "ir verify [{}::bb{}]: def v{} >= next_vreg ({})",
                    func.name, bb.id.0, v, func.next_vreg
                ));
            }
        }
    }

    for bb in &func.blocks {
        for inst in &bb.insts {
            let mut bad_use = None;
            inst.for_each_use(|v| {
                if v.0 >= func.next_vreg || !defined.contains(&v.0) {
                    bad_use = Some(v.0);
                }
            });
            if let Some(v) = bad_use {
                return Err(format!(
                    "ir verify [{}::bb{}]: use of undefined v{} (next_vreg {})",
                    func.name, bb.id.0, v, func.next_vreg
                ));
            }
        }

        let mut bad_use = None;
        bb.term.for_each_use(|v| {
            if v.0 >= func.next_vreg || !defined.contains(&v.0) {
                bad_use = Some(v.0);
            }
        });
        if let Some(v) = bad_use {
            return Err(format!(
                "ir verify [{}::bb{}]: terminator uses undefined v{}",
                func.name, bb.id.0, v
            ));
        }

        match bb.term {
            Terminator::Br(target) => {
                if !block_ids.contains(&target) {
                    return Err(format!(
                        "ir verify [{}::bb{}]: Br target bb{} does not exist",
                        func.name, bb.id.0, target.0
                    ));
                }
            }
            Terminator::CondBr {
                then_bb, else_bb, ..
            } => {
                if !block_ids.contains(&then_bb) {
                    return Err(format!(
                        "ir verify [{}::bb{}]: CondBr then_bb bb{} does not exist",
                        func.name, bb.id.0, then_bb.0
                    ));
                }
                if !block_ids.contains(&else_bb) {
                    return Err(format!(
                        "ir verify [{}::bb{}]: CondBr else_bb bb{} does not exist",
                        func.name, bb.id.0, else_bb.0
                    ));
                }
            }
            Terminator::Ret(_)
            | Terminator::Ret2(_, _)
            | Terminator::Ret3(_, _, _)
            | Terminator::Trap(_)
            | Terminator::Unreachable => {}
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{BasicBlock, IrType, StrId, VReg};

    fn simple_func() -> IrFunc {
        IrFunc {
            name: "f".to_string(),
            export_name: None,
            file: None,
            line: 0,
            params: vec![],
            wasm_params: vec![],
            wasm_ret: None,
            ret_ty: IrType::I64,
            slot_words: vec![],
            next_vreg: 1,
            blocks: vec![BasicBlock {
                id: BlockId(0),
                insts: vec![Inst::ConstInt {
                    dst: VReg(0),
                    val: 42,
                }],
                inst_lines: vec![],
                term: Terminator::Ret(Some(VReg(0))),
            }],
        }
    }

    #[test]
    fn verify_accepts_valid_func() {
        let module = IrModule {
            strings: vec![],
            externs: vec![],
            extern_imports: vec![],
            funcs: vec![simple_func()],
        };
        assert!(verify_ir(&module).is_ok());
    }

    #[test]
    fn verify_rejects_bad_branch_target() {
        let mut f = simple_func();
        f.blocks[0].term = Terminator::Br(BlockId(99));
        let err = verify_func(&f, 0).unwrap_err();
        assert!(err.contains("bb99"), "unexpected err: {err}");
    }

    #[test]
    fn verify_rejects_undefined_vreg() {
        let mut f = simple_func();
        f.next_vreg = 2;
        f.blocks[0].term = Terminator::Ret(Some(VReg(1)));
        let err = verify_func(&f, 0).unwrap_err();
        assert!(err.contains("undefined v1"), "unexpected err: {err}");
    }

    #[test]
    fn verify_rejects_oob_str_id() {
        let mut f = simple_func();
        f.blocks[0].insts.push(Inst::ConstStrPtr {
            dst: VReg(0),
            str_id: StrId(3),
        });
        let err = verify_func(&f, 1).unwrap_err();
        assert!(err.contains("str_id 3"), "unexpected err: {err}");
    }
}
