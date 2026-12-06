pub(super) const LLVM_SLICE: &str = "{ ptr, i64 }";
pub(super) const LLVM_TENSOR: &str = "{ ptr, i64, i64, i64 }";
pub(super) const LLVM_CLOSURE: &str = "{ ptr, ptr }";
pub(super) const LLVM_PTR: &str = "ptr";
pub(super) const LLVM_I64: &str = "i64";
pub(super) const LLVM_I32: &str = "i32";
pub(super) const LLVM_I1: &str = "i1";

pub(super) const RT_GPU_PARALLEL_FOR: &str = "@zev_gpu_parallel_for";
pub(super) const RT_VK_DISPATCH: &str = "@zev_vk_dispatch";
