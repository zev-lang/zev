mod cfg;
mod dce;
mod fold;
mod inline;
mod tco;

use crate::ir::IrModule;

use cfg::{merge_blocks, prune_unreachable_blocks, thread_empty_blocks};
use dce::dead_code_eliminate;
use fold::fold_and_strength_reduce;
use inline::inline_tiny_leaves;
use tco::optimize_tail_calls;

pub fn optimize(module: &mut IrModule) {
    // Pass 1: constant folding, algebraic identities, strength reduction, jump threading, block merging, DCE.
    for func in &mut module.funcs {
        fold_and_strength_reduce(func);
        thread_empty_blocks(func);
        prune_unreachable_blocks(func);
        merge_blocks(func);
        dead_code_eliminate(func);
    }

    // Pass 2: inline tiny pure single-block leaf functions (e.g. abs_i64, bit_get, is_even).
    inline_tiny_leaves(module);

    // Pass 3: self tail-call optimization (turns tail recursion into O(1)-stack loops!).
    for func in &mut module.funcs {
        optimize_tail_calls(func);
    }

    // Pass 4: clean up newly exposed constants, copies, empty blocks, merged blocks, and dead insts.
    for func in &mut module.funcs {
        fold_and_strength_reduce(func);
        thread_empty_blocks(func);
        prune_unreachable_blocks(func);
        merge_blocks(func);
        dead_code_eliminate(func);
    }
}

