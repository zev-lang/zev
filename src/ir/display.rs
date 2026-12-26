use std::fmt;

use super::IrModule;

impl fmt::Display for IrModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.strings.is_empty() {
            writeln!(f, "rodata:")?;
            for (i, s) in self.strings.iter().enumerate() {
                writeln!(f, "  str{} = {:?}", i, String::from_utf8_lossy(s))?;
            }
            writeln!(f)?;
        }
        for func in &self.funcs {
            writeln!(
                f,
                "fn {} (slots={}) -> {:?}:",
                func.name,
                func.slot_words.len(),
                func.ret_ty
            )?;
            for bb in &func.blocks {
                writeln!(f, "  bb{}:", bb.id.0)?;
                for inst in &bb.insts {
                    writeln!(f, "    {:?}", inst)?;
                }
                writeln!(f, "    {:?}", bb.term)?;
            }
            writeln!(f)?;
        }
        Ok(())
    }
}
