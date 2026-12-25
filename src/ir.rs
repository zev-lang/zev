use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VReg(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlotId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrType {
    I64,
    Bool,
    Void,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrapKind {
    Overflow,
    DivByZero,
}

#[derive(Debug, Clone)]
pub struct IrModule {
    pub funcs: Vec<IrFunc>,
}

#[derive(Debug, Clone)]
pub struct IrFunc {
    pub name: String,
    pub params: Vec<(IrType, SlotId)>,
    pub ret_ty: IrType,
    pub num_slots: u32,
    pub next_vreg: u32,
    pub blocks: Vec<BasicBlock>,
}

#[derive(Debug, Clone)]
pub struct BasicBlock {
    pub id: BlockId,
    pub insts: Vec<Inst>,
    pub term: Terminator,
}

#[derive(Debug, Clone)]
pub enum Inst {
    ConstInt {
        dst: VReg,
        val: i64,
    },
    ConstBool {
        dst: VReg,
        val: bool,
    },
    LoadSlot {
        dst: VReg,
        slot: SlotId,
    },
    StoreSlot {
        slot: SlotId,
        src: VReg,
    },
    Neg {
        dst: VReg,
        src: VReg,
    },
    Not {
        dst: VReg,
        src: VReg,
    },
    Add {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
        check_overflow: bool,
    },
    Sub {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
        check_overflow: bool,
    },
    Mul {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
        check_overflow: bool,
    },
    Div {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    Rem {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    Cmp {
        dst: VReg,
        op: CmpOp,
        lhs: VReg,
        rhs: VReg,
    },
    Call {
        dst: Option<VReg>,
        callee: String,
        args: Vec<VReg>,
    },
}

#[derive(Debug, Clone)]
pub enum Terminator {
    Ret(Option<VReg>),
    Br(BlockId),
    CondBr {
        cond: VReg,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Trap(TrapKind),
    Unreachable,
}

impl fmt::Display for IrModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for func in &self.funcs {
            writeln!(f, "fn {} (slots={}) -> {:?}:", func.name, func.num_slots, func.ret_ty)?;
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
