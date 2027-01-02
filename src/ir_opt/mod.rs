mod bce;
mod cfg;
mod cse;
mod dce;
mod fold;
mod inline;
mod licm;
mod tco;
mod vec_avx2;

use std::collections::{HashMap, HashSet};

use crate::ir::{Inst, IrModule};

use bce::{
    eliminate_bounds_checks, hoist_loop_range_guards, hoist_vec_data_ptrs,
    optimize_counted_vec_fill,
};

use cfg::{merge_blocks, prune_unreachable_blocks, thread_empty_blocks};
use cse::local_cse;
use dce::dead_code_eliminate;
use fold::{fold_and_strength_reduce, propagate_entry_const_slots};
use inline::inline_tiny_leaves;
use licm::hoist_loop_invariants;
use tco::optimize_tail_calls;
use vec_avx2::{vectorize_vec_copy, vectorize_vec_sum};

/// Module-level dead-function elimination (tree-shaking) rooted at `main`.
/// Follows both direct calls (`Inst::Call`) and function pointers (`Inst::FuncAddr`).
fn prune_dead_functions(module: &mut IrModule) {
    let idx_by_name: HashMap<String, usize> = module
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.clone(), i))
        .collect();
    if !idx_by_name.contains_key("main") {
        return;
    }

    let mut reachable: HashSet<String> = HashSet::new();
    let mut work: Vec<String> = vec!["main".to_string()];
    reachable.insert("main".to_string());
    for f in &module.funcs {
        if f.export_name.is_some() && reachable.insert(f.name.clone()) {
            work.push(f.name.clone());
        }
    }

    while let Some(name) = work.pop() {
        let Some(&idx) = idx_by_name.get(&name) else {
            continue;
        };
        for bb in &module.funcs[idx].blocks {
            for inst in &bb.insts {
                match inst {
                    Inst::Call { callee, .. }
                    | Inst::Call2 { callee, .. }
                    | Inst::Call3 { callee, .. } => {
                        if idx_by_name.contains_key(callee) && reachable.insert(callee.clone()) {
                            work.push(callee.clone());
                        }
                    }
                    Inst::FuncAddr { name, .. } => {
                        if idx_by_name.contains_key(name) && reachable.insert(name.clone()) {
                            work.push(name.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    if reachable.len() < module.funcs.len() {
        module.funcs.retain(|f| reachable.contains(&f.name));
    }
}

pub fn optimize(module: &mut IrModule) {
    // Pass 0: tree-shake unreachable functions immediately so Passes 1–5 skip dead code.
    prune_dead_functions(module);

    // Pass 1: constant folding, cross-block entry const prop, algebraic identities, strength reduction, jump threading, block merging, DCE.
    for func in &mut module.funcs {
        propagate_entry_const_slots(func);
        fold_and_strength_reduce(func);
        thread_empty_blocks(func);
        prune_unreachable_blocks(func);
        merge_blocks(func);
        local_cse(func);
        dead_code_eliminate(func);
    }

    // Pass 2: inline tiny pure single-block leaf functions (e.g. abs_i64, bit_get, is_even).
    inline_tiny_leaves(module);

    // Pass 3: self tail-call optimization (turns tail recursion into O(1)-stack loops!).
    for func in &mut module.funcs {
        optimize_tail_calls(func);
    }

    // Pass 4: second inliner pass for newly exposed tiny leaves after Pass 1–3 cleanup.
    inline_tiny_leaves(module);

    // Pass 5: clean up newly exposed constants, copies, empty blocks, merged blocks, and dead insts.
    for func in &mut module.funcs {
        propagate_entry_const_slots(func);
        fold_and_strength_reduce(func);
        thread_empty_blocks(func);
        prune_unreachable_blocks(func);
        merge_blocks(func);
        local_cse(func);
        dead_code_eliminate(func);
        eliminate_bounds_checks(func);
        hoist_loop_range_guards(func);
        optimize_counted_vec_fill(func);
        hoist_vec_data_ptrs(func);
        vectorize_vec_sum(func);
        vectorize_vec_copy(func);
        hoist_loop_invariants(func);
        prune_unreachable_blocks(func);
        dead_code_eliminate(func);
    }

    // Pass 5: drop unreachable functions and unreferenced rodata string literals.
    prune_dead_functions(module);
    prune_dead_strings(module);

    #[cfg(debug_assertions)]
    if let Err(err) = crate::ir::verify_ir(module) {
        panic!("IR verifier failed after optimization: {}", err);
    }
}

/// Remove unreferenced `rodata` string literals left behind by dead-function elimination
/// and remap surviving `Inst::ConstStrPtr` indices densely.
fn prune_dead_strings(module: &mut IrModule) {
    use crate::ir::StrId;
    if module.strings.is_empty() {
        return;
    }
    let mut used = vec![false; module.strings.len()];
    for func in &module.funcs {
        for bb in &func.blocks {
            for inst in &bb.insts {
                if let Inst::ConstStrPtr { str_id, .. } = *inst
                    && let Some(flag) = used.get_mut(str_id.0 as usize)
                {
                    *flag = true;
                }
            }
        }
    }
    let mut remap: Vec<Option<StrId>> = vec![None; module.strings.len()];
    let mut kept: Vec<Vec<u8>> = Vec::with_capacity(module.strings.len());
    for (idx, bytes) in module.strings.drain(..).enumerate() {
        if used[idx] {
            remap[idx] = Some(StrId(kept.len() as u32));
            kept.push(bytes);
        }
    }
    module.strings = kept;
    for func in &mut module.funcs {
        for bb in &mut func.blocks {
            for inst in &mut bb.insts {
                if let Inst::ConstStrPtr { str_id, .. } = inst
                    && let Some(Some(new_id)) = remap.get(str_id.0 as usize)
                {
                    *str_id = *new_id;
                }
            }
        }
    }
}
