mod fs;
mod net;
mod str_vec;

use crate::ir::*;

use super::EmitCtx;

impl<'a> EmitCtx<'a> {
    pub(super) fn emit_sys_or_str(
        &mut self,
        inst: &Inst,
        bb: &BasicBlock,
        inst_idx: usize,
        inst_count: usize,
    ) {
        if self.emit_sys_fs(inst, bb, inst_idx, inst_count)
            || self.emit_sys_net(inst)
            || self.emit_sys_str_buf(inst, bb, inst_idx, inst_count)
        {
            return;
        }
        panic!("unhandled sys/str instruction: {:?}", inst);
    }
}
