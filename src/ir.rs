use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VReg(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlotId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StrId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrType {
    I64,
    Bool,
    Ptr,
    /// 2-word tagged union (tag, payload) returned in rax:rdx.
    Pair,
    /// 3-word tagged fat value (tag, ptr, len) returned in rax:rdx:rcx.
    Triple,
    Void,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastKind {
    Identity,
    TruncU8,
    SignI32,
    IntToF64,
    F64ToInt,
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
    Contract,
}

#[derive(Debug, Clone)]
pub struct IrModule {
    pub strings: Vec<Vec<u8>>,
    pub externs: Vec<String>,
    pub funcs: Vec<IrFunc>,
}

#[derive(Debug, Clone)]
pub struct IrFunc {
    pub name: String,
    pub params: Vec<(IrType, SlotId)>,
    pub ret_ty: IrType,
    /// Size in 8-byte words of each stack slot (index = SlotId.0).
    pub slot_words: Vec<u32>,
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
    ConstStrPtr {
        dst: VReg,
        str_id: StrId,
    },
    AddrOfSlot {
        dst: VReg,
        slot: SlotId,
    },
    LoadSlot {
        dst: VReg,
        slot: SlotId,
    },
    StoreSlot {
        slot: SlotId,
        src: VReg,
    },
    LoadMem {
        dst: VReg,
        ptr: VReg,
        offset: i32,
    },
    StoreMem {
        ptr: VReg,
        offset: i32,
        src: VReg,
    },
    WriteStr {
        dst: VReg,
        fd: i32,
        ptr: VReg,
        len: VReg,
    },
    /// Formats a signed 64-bit integer onto stack and writes to stdout via SYS_write.
    PrintI64 {
        dst: VReg,
        val: VReg,
    },
    /// Exits process immediately via Linux SYS_exit.
    Exit {
        code: VReg,
    },
    /// Opens a path fat-pointer `(path_ptr, path_len)` read-only via stack-copied NUL buffer + SYS_open.
    SysOpenRead {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
    },
    /// Opens/creates/truncates a path fat-pointer write-only (O_WRONLY|O_CREAT|O_TRUNC, 0644) -> (tag, fd_or_errno).
    SysOpenWrite {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
    },
    /// Writes a str fat pointer to `fd` via SYS_write -> (tag, bytes_or_errno).
    SysWriteFd {
        dst_tag: VReg,
        dst_val: VReg,
        fd: VReg,
        ptr: VReg,
        len: VReg,
    },
    /// Closes a file descriptor via SYS_close.
    SysClose {
        dst: VReg,
        fd: VReg,
    },
    /// Reads all bytes from fd in 4 KiB stack chunks, echoing to stdout -> (tag, total_or_errno).
    SysReadEcho {
        dst_tag: VReg,
        dst_val: VReg,
        fd: VReg,
    },
    /// Reads up to (cap - len) bytes from fd into StrBuf `buf_ptr`, advancing len -> (tag, n_or_errno).
    SysReadFd {
        dst_tag: VReg,
        dst_val: VReg,
        fd: VReg,
        buf_ptr: VReg,
    },
    /// Opens a TCP listening socket on 0.0.0.0:port (SO_REUSEADDR, backlog 128) -> (tag, fd_or_errno).
    SysTcpListen {
        dst_tag: VReg,
        dst_val: VReg,
        port: VReg,
    },
    /// Accepts an incoming TCP connection on `listen_fd` -> (tag, client_fd_or_errno).
    SysTcpAccept {
        dst_tag: VReg,
        dst_val: VReg,
        listen_fd: VReg,
    },
    SysSetNonblock {
        dst_tag: VReg,
        dst_val: VReg,
        fd: VReg,
    },
    SysPollRead {
        dst_tag: VReg,
        dst_val: VReg,
        fd: VReg,
        timeout_ms: VReg,
    },
    SysEpollCreate {
        dst_tag: VReg,
        dst_val: VReg,
    },
    SysEpollCtl {
        dst_tag: VReg,
        dst_val: VReg,
        epfd: VReg,
        op: VReg,
        fd: VReg,
    },
    SysEpollWaitOne {
        dst_tag: VReg,
        dst_val: VReg,
        epfd: VReg,
        timeout_ms: VReg,
    },
    SysUnlink {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
    },
    SysMkdir {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
    },
    /// Call `stat(path)` -> `(tag, st_size_or_is_dir_or_errno)`.
    SysStat {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
        is_dir: bool,
    },
    /// Read directory entries (newline-separated, skipping `.` and `..`) into `buf_ptr` -> `(tag, count_or_errno)`.
    SysReaddir {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
        buf_ptr: VReg,
    },
    /// Read a single byte from `fd` -> `(tag, byte_or_neg1_eof_or_errno)`.
    SysReadByte {
        dst_tag: VReg,
        dst_val: VReg,
        fd: VReg,
    },
    /// Spawn `/bin/sh -c cmd` and wait for exit -> `(tag, exit_code_or_errno)`.
    SysSpawn {
        dst_tag: VReg,
        dst_val: VReg,
        cmd_ptr: VReg,
        cmd_len: VReg,
    },
    /// Look up environment variable `key` from `envp` -> 3-word Option[str] `(tag, ptr, len)`.
    SysEnvGet {
        dst_tag: VReg,
        dst_ptr: VReg,
        dst_len: VReg,
        key_ptr: VReg,
        key_len: VReg,
    },
    /// Connects to loopback 127.0.0.1:port over TCP -> (tag, fd_or_errno).
    SysTcpConnect {
        dst_tag: VReg,
        dst_val: VReg,
        port: VReg,
    },
    /// Loads process argc from BSS saved by `_start`.
    Argc {
        dst: VReg,
    },
    /// Bounds-checked argv[idx] -> (ptr, len) str fat pointer.
    ArgAt {
        dst_ptr: VReg,
        dst_len: VReg,
        idx: VReg,
    },
    /// Compares two str fat pointers for exact byte equality -> bool.
    StrEq {
        dst: VReg,
        a_ptr: VReg,
        a_len: VReg,
        b_ptr: VReg,
        b_len: VReg,
    },
    /// Bounds-checked byte load from str fat pointer -> i64 (0..=255).
    StrByteAt {
        dst: VReg,
        ptr: VReg,
        len: VReg,
        idx: VReg,
    },
    /// Zero-copy bounds-checked substring slice (0 <= start <= end <= len) -> (ptr, len).
    StrSlice {
        dst_ptr: VReg,
        dst_len: VReg,
        ptr: VReg,
        len: VReg,
        start: VReg,
        end: VReg,
    },
    /// Allocates a StrBuf header (24 bytes: { data_ptr, len, cap }) + byte buffer (cap bytes) in region.
    SBufNew {
        dst: VReg,
        state_slot: SlotId,
        cap: VReg,
    },
    /// Appends a str fat pointer into StrBuf (traps on overflow).
    SBufPushStr {
        buf_ptr: VReg,
        str_ptr: VReg,
        str_len: VReg,
    },
    /// Appends a single byte into StrBuf (traps on overflow).
    SBufPushByte {
        buf_ptr: VReg,
        byte: VReg,
    },
    /// Zero-copy view of StrBuf as (ptr, len) str fat pointer.
    SBufAsStr {
        dst_ptr: VReg,
        dst_len: VReg,
        buf_ptr: VReg,
    },
    /// Allocates a 64 KiB anonymous mmap arena and stores base/cursor in `state_slot` (2 words).
    RegionEnter {
        state_slot: SlotId,
    },
    /// Bump-allocates `size` bytes from `state_slot` arena (traps on OOM).
    RegionAlloc {
        dst: VReg,
        state_slot: SlotId,
        size: i32,
    },
    /// Unmaps the arena in `state_slot` in O(1) via SYS_munmap.
    RegionExit {
        state_slot: SlotId,
    },
    /// Allocates a Vec[i64] header (24 bytes) + backing buffer (cap * 8 bytes) in `state_slot`.
    VecNew {
        dst: VReg,
        state_slot: SlotId,
        cap: VReg,
    },
    VecPush {
        vec_ptr: VReg,
        val: VReg,
    },
    VecGet {
        dst: VReg,
        vec_ptr: VReg,
        idx: VReg,
    },
    VecSet {
        vec_ptr: VReg,
        idx: VReg,
        val: VReg,
    },
    VecLen {
        dst: VReg,
        vec_ptr: VReg,
    },
    VecCap {
        dst: VReg,
        vec_ptr: VReg,
    },
    VecClear {
        vec_ptr: VReg,
    },
    VecPop {
        dst: VReg,
        vec_ptr: VReg,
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
    BitAnd {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    BitOr {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    BitXor {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    Shl {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    Shr {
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
    FAdd {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    FSub {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    FMul {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    FDiv {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    FNeg {
        dst: VReg,
        src: VReg,
    },
    FCmp {
        dst: VReg,
        op: CmpOp,
        lhs: VReg,
        rhs: VReg,
    },
    Cast {
        dst: VReg,
        kind: CastKind,
        src: VReg,
    },
    Call {
        dst: Option<VReg>,
        callee: String,
        args: Vec<VReg>,
    },
    /// Call a function returning a 2-word Pair (tag in rax, payload in rdx).
    Call2 {
        dst_tag: VReg,
        dst_val: VReg,
        callee: String,
        args: Vec<VReg>,
    },
    /// Call a function returning a 3-word Triple (tag in rax, ptr in rdx, len in rcx).
    Call3 {
        dst_tag: VReg,
        dst_ptr: VReg,
        dst_len: VReg,
        callee: String,
        args: Vec<VReg>,
    },
    /// Load address of a named function into `dst`.
    FuncAddr {
        dst: VReg,
        name: String,
    },
    /// Call a function pointer held in `callee_ptr`.
    CallIndirect {
        dst: Option<VReg>,
        callee_ptr: VReg,
        args: Vec<VReg>,
    },
}

#[derive(Debug, Clone)]
pub enum Terminator {
    Ret(Option<VReg>),
    /// Return a 2-word Pair (tag in rax, payload in rdx).
    Ret2(VReg, VReg),
    /// Return a 3-word Triple (tag in rax, ptr in rdx, len in rcx).
    Ret3(VReg, VReg, VReg),
    Br(BlockId),
    CondBr {
        cond: VReg,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Trap(TrapKind),
    Unreachable,
}

impl Inst {
    /// Returns the destination VReg if this instruction is pure and safe to drop when unused.
    pub fn pure_removable_def(&self) -> Option<VReg> {
        match self {
            Inst::ConstInt { dst, .. }
            | Inst::ConstBool { dst, .. }
            | Inst::LoadSlot { dst, .. }
            | Inst::Neg { dst, .. }
            | Inst::FNeg { dst, .. }
            | Inst::Not { dst, .. }
            | Inst::BitAnd { dst, .. }
            | Inst::BitOr { dst, .. }
            | Inst::BitXor { dst, .. }
            | Inst::Shl { dst, .. }
            | Inst::Shr { dst, .. }
            | Inst::Cmp { dst, .. }
            | Inst::FCmp { dst, .. }
            | Inst::FAdd { dst, .. }
            | Inst::FSub { dst, .. }
            | Inst::FMul { dst, .. }
            | Inst::FDiv { dst, .. } => Some(*dst),
            Inst::Add {
                dst,
                check_overflow: false,
                ..
            }
            | Inst::Sub {
                dst,
                check_overflow: false,
                ..
            }
            | Inst::Mul {
                dst,
                check_overflow: false,
                ..
            } => Some(*dst),
            _ => None,
        }
    }

    /// Calls `f` for every VReg defined (written) by this instruction.
    pub fn for_each_def(&self, mut f: impl FnMut(VReg)) {
        match self {
            Inst::ConstInt { dst, .. }
            | Inst::ConstBool { dst, .. }
            | Inst::ConstStrPtr { dst, .. }
            | Inst::AddrOfSlot { dst, .. }
            | Inst::LoadSlot { dst, .. }
            | Inst::LoadMem { dst, .. }
            | Inst::WriteStr { dst, .. }
            | Inst::PrintI64 { dst, .. }
            | Inst::SysClose { dst, .. }
            | Inst::Argc { dst }
            | Inst::StrEq { dst, .. }
            | Inst::StrByteAt { dst, .. }
            | Inst::SBufNew { dst, .. }
            | Inst::RegionAlloc { dst, .. }
            | Inst::VecNew { dst, .. }
            | Inst::VecGet { dst, .. }
            | Inst::VecLen { dst, .. }
            | Inst::VecCap { dst, .. }
            | Inst::VecPop { dst, .. }
            | Inst::Neg { dst, .. }
            | Inst::Not { dst, .. }
            | Inst::Add { dst, .. }
            | Inst::Sub { dst, .. }
            | Inst::Mul { dst, .. }
            | Inst::Div { dst, .. }
            | Inst::Rem { dst, .. }
            | Inst::BitAnd { dst, .. }
            | Inst::BitOr { dst, .. }
            | Inst::BitXor { dst, .. }
            | Inst::Shl { dst, .. }
            | Inst::Shr { dst, .. }
            | Inst::Cmp { dst, .. }
            | Inst::FAdd { dst, .. }
            | Inst::FSub { dst, .. }
            | Inst::FMul { dst, .. }
            | Inst::FDiv { dst, .. }
            | Inst::FNeg { dst, .. }
            | Inst::FCmp { dst, .. }
            | Inst::Cast { dst, .. } => f(*dst),
            Inst::Call { dst: Some(dst), .. } | Inst::CallIndirect { dst: Some(dst), .. } | Inst::FuncAddr { dst, .. } => f(*dst),
            Inst::SysOpenRead {
                dst_tag, dst_val, ..
            }
            | Inst::SysOpenWrite {
                dst_tag, dst_val, ..
            }
            | Inst::SysWriteFd {
                dst_tag, dst_val, ..
            }
            | Inst::SysReadEcho {
                dst_tag, dst_val, ..
            }
            | Inst::SysReadFd {
                dst_tag, dst_val, ..
            }
            | Inst::SysTcpListen {
                dst_tag, dst_val, ..
            }
            | Inst::SysTcpAccept {
                dst_tag, dst_val, ..
            }
            | Inst::SysSetNonblock {
                dst_tag, dst_val, ..
            }
            | Inst::SysPollRead {
                dst_tag, dst_val, ..
            }
            | Inst::SysEpollCreate {
                dst_tag, dst_val, ..
            }
            | Inst::SysEpollCtl {
                dst_tag, dst_val, ..
            }
            | Inst::SysEpollWaitOne {
                dst_tag, dst_val, ..
            }
            | Inst::SysUnlink {
                dst_tag, dst_val, ..
            }
            | Inst::SysMkdir {
                dst_tag, dst_val, ..
            }
            | Inst::SysStat {
                dst_tag, dst_val, ..
            }
            | Inst::SysReaddir {
                dst_tag, dst_val, ..
            }
            | Inst::SysReadByte {
                dst_tag, dst_val, ..
            }
            | Inst::SysSpawn {
                dst_tag, dst_val, ..
            }
            | Inst::SysTcpConnect {
                dst_tag, dst_val, ..
            }
            | Inst::Call2 {
                dst_tag, dst_val, ..
            } => {
                f(*dst_tag);
                f(*dst_val);
            }
            Inst::Call3 {
                dst_tag,
                dst_ptr,
                dst_len,
                ..
            }
            | Inst::SysEnvGet {
                dst_tag,
                dst_ptr,
                dst_len,
                ..
            } => {
                f(*dst_tag);
                f(*dst_ptr);
                f(*dst_len);
            }
            Inst::ArgAt {
                dst_ptr, dst_len, ..
            }
            | Inst::StrSlice {
                dst_ptr, dst_len, ..
            }
            | Inst::SBufAsStr {
                dst_ptr, dst_len, ..
            } => {
                f(*dst_ptr);
                f(*dst_len);
            }
            Inst::StoreSlot { .. }
            | Inst::StoreMem { .. }
            | Inst::Exit { .. }
            | Inst::SBufPushStr { .. }
            | Inst::SBufPushByte { .. }
            | Inst::RegionEnter { .. }
            | Inst::RegionExit { .. }
            | Inst::VecPush { .. }
            | Inst::VecSet { .. }
            | Inst::VecClear { .. }
            | Inst::Call { dst: None, .. }
            | Inst::CallIndirect { dst: None, .. } => {}
        }
    }

    /// Calls `f` mutably for every VReg defined (written) by this instruction.
    pub fn for_each_def_mut(&mut self, mut f: impl FnMut(&mut VReg)) {
        match self {
            Inst::ConstInt { dst, .. }
            | Inst::ConstBool { dst, .. }
            | Inst::ConstStrPtr { dst, .. }
            | Inst::AddrOfSlot { dst, .. }
            | Inst::LoadSlot { dst, .. }
            | Inst::LoadMem { dst, .. }
            | Inst::WriteStr { dst, .. }
            | Inst::PrintI64 { dst, .. }
            | Inst::SysClose { dst, .. }
            | Inst::Argc { dst }
            | Inst::StrEq { dst, .. }
            | Inst::StrByteAt { dst, .. }
            | Inst::SBufNew { dst, .. }
            | Inst::RegionAlloc { dst, .. }
            | Inst::VecNew { dst, .. }
            | Inst::VecGet { dst, .. }
            | Inst::VecLen { dst, .. }
            | Inst::VecCap { dst, .. }
            | Inst::VecPop { dst, .. }
            | Inst::Neg { dst, .. }
            | Inst::Not { dst, .. }
            | Inst::Add { dst, .. }
            | Inst::Sub { dst, .. }
            | Inst::Mul { dst, .. }
            | Inst::Div { dst, .. }
            | Inst::Rem { dst, .. }
            | Inst::BitAnd { dst, .. }
            | Inst::BitOr { dst, .. }
            | Inst::BitXor { dst, .. }
            | Inst::Shl { dst, .. }
            | Inst::Shr { dst, .. }
            | Inst::Cmp { dst, .. }
            | Inst::FAdd { dst, .. }
            | Inst::FSub { dst, .. }
            | Inst::FMul { dst, .. }
            | Inst::FDiv { dst, .. }
            | Inst::FNeg { dst, .. }
            | Inst::FCmp { dst, .. }
            | Inst::Cast { dst, .. } => f(dst),
            Inst::Call { dst: Some(dst), .. } | Inst::CallIndirect { dst: Some(dst), .. } | Inst::FuncAddr { dst, .. } => f(dst),
            Inst::SysOpenRead {
                dst_tag, dst_val, ..
            }
            | Inst::SysOpenWrite {
                dst_tag, dst_val, ..
            }
            | Inst::SysWriteFd {
                dst_tag, dst_val, ..
            }
            | Inst::SysReadEcho {
                dst_tag, dst_val, ..
            }
            | Inst::SysReadFd {
                dst_tag, dst_val, ..
            }
            | Inst::SysTcpListen {
                dst_tag, dst_val, ..
            }
            | Inst::SysTcpAccept {
                dst_tag, dst_val, ..
            }
            | Inst::SysSetNonblock {
                dst_tag, dst_val, ..
            }
            | Inst::SysPollRead {
                dst_tag, dst_val, ..
            }
            | Inst::SysEpollCreate {
                dst_tag, dst_val, ..
            }
            | Inst::SysEpollCtl {
                dst_tag, dst_val, ..
            }
            | Inst::SysEpollWaitOne {
                dst_tag, dst_val, ..
            }
            | Inst::SysUnlink {
                dst_tag, dst_val, ..
            }
            | Inst::SysMkdir {
                dst_tag, dst_val, ..
            }
            | Inst::SysStat {
                dst_tag, dst_val, ..
            }
            | Inst::SysReaddir {
                dst_tag, dst_val, ..
            }
            | Inst::SysReadByte {
                dst_tag, dst_val, ..
            }
            | Inst::SysSpawn {
                dst_tag, dst_val, ..
            }
            | Inst::SysTcpConnect {
                dst_tag, dst_val, ..
            }
            | Inst::Call2 {
                dst_tag, dst_val, ..
            } => {
                f(dst_tag);
                f(dst_val);
            }
            Inst::Call3 {
                dst_tag,
                dst_ptr,
                dst_len,
                ..
            }
            | Inst::SysEnvGet {
                dst_tag,
                dst_ptr,
                dst_len,
                ..
            } => {
                f(dst_tag);
                f(dst_ptr);
                f(dst_len);
            }
            Inst::ArgAt {
                dst_ptr, dst_len, ..
            }
            | Inst::StrSlice {
                dst_ptr, dst_len, ..
            }
            | Inst::SBufAsStr {
                dst_ptr, dst_len, ..
            } => {
                f(dst_ptr);
                f(dst_len);
            }
            Inst::StoreSlot { .. }
            | Inst::StoreMem { .. }
            | Inst::Exit { .. }
            | Inst::SBufPushStr { .. }
            | Inst::SBufPushByte { .. }
            | Inst::RegionEnter { .. }
            | Inst::RegionExit { .. }
            | Inst::VecPush { .. }
            | Inst::VecSet { .. }
            | Inst::VecClear { .. }
            | Inst::Call { dst: None, .. }
            | Inst::CallIndirect { dst: None, .. } => {}
        }
    }

    /// Calls `f` for every VReg operand read (used) by this instruction.
    pub fn for_each_use(&self, mut f: impl FnMut(VReg)) {
        match self {
            Inst::StoreSlot { src, .. }
            | Inst::Neg { src, .. }
            | Inst::FNeg { src, .. }
            | Inst::Not { src, .. }
            | Inst::Cast { src, .. } => f(*src),
            Inst::LoadMem { ptr, .. } => f(*ptr),
            Inst::StoreMem { ptr, src, .. } => {
                f(*ptr);
                f(*src);
            }
            Inst::WriteStr { ptr, len, .. } => {
                f(*ptr);
                f(*len);
            }
            Inst::PrintI64 { val, .. } => f(*val),
            Inst::Exit { code } => f(*code),
            Inst::SysOpenRead {
                path_ptr, path_len, ..
            }
            | Inst::SysOpenWrite {
                path_ptr, path_len, ..
            } => {
                f(*path_ptr);
                f(*path_len);
            }
            Inst::SysWriteFd { fd, ptr, len, .. } => {
                f(*fd);
                f(*ptr);
                f(*len);
            }
            Inst::SysClose { fd, .. } => f(*fd),
            Inst::SysReadEcho { fd, .. } => f(*fd),
            Inst::SysTcpListen { port, .. } | Inst::SysTcpConnect { port, .. } => f(*port),
            Inst::SysTcpAccept { listen_fd, .. } => f(*listen_fd),
            Inst::SysSetNonblock { fd, .. } => f(*fd),
            Inst::SysPollRead { fd, timeout_ms, .. } => {
                f(*fd);
                f(*timeout_ms);
            }
            Inst::SysEpollCreate { .. } => {}
            Inst::SysEpollCtl { epfd, op, fd, .. } => {
                f(*epfd);
                f(*op);
                f(*fd);
            }
            Inst::SysEpollWaitOne {
                epfd, timeout_ms, ..
            } => {
                f(*epfd);
                f(*timeout_ms);
            }
            Inst::SysUnlink {
                path_ptr, path_len, ..
            }
            | Inst::SysMkdir {
                path_ptr, path_len, ..
            }
            | Inst::SysStat {
                path_ptr, path_len, ..
            } => {
                f(*path_ptr);
                f(*path_len);
            }
            Inst::SysReaddir {
                path_ptr,
                path_len,
                buf_ptr,
                ..
            } => {
                f(*path_ptr);
                f(*path_len);
                f(*buf_ptr);
            }
            Inst::SysReadByte { fd, .. } => f(*fd),
            Inst::SysSpawn {
                cmd_ptr, cmd_len, ..
            } => {
                f(*cmd_ptr);
                f(*cmd_len);
            }
            Inst::SysEnvGet {
                key_ptr, key_len, ..
            } => {
                f(*key_ptr);
                f(*key_len);
            }
            Inst::SysReadFd { fd, buf_ptr, .. } => {
                f(*fd);
                f(*buf_ptr);
            }
            Inst::ArgAt { idx, .. } => f(*idx),
            Inst::StrEq {
                a_ptr,
                a_len,
                b_ptr,
                b_len,
                ..
            } => {
                f(*a_ptr);
                f(*a_len);
                f(*b_ptr);
                f(*b_len);
            }
            Inst::StrByteAt { ptr, len, idx, .. } => {
                f(*ptr);
                f(*len);
                f(*idx);
            }
            Inst::StrSlice {
                ptr,
                len,
                start,
                end,
                ..
            } => {
                f(*ptr);
                f(*len);
                f(*start);
                f(*end);
            }
            Inst::SBufNew { cap, .. } => f(*cap),
            Inst::SBufPushStr {
                buf_ptr,
                str_ptr,
                str_len,
            } => {
                f(*buf_ptr);
                f(*str_ptr);
                f(*str_len);
            }
            Inst::SBufPushByte { buf_ptr, byte } => {
                f(*buf_ptr);
                f(*byte);
            }
            Inst::SBufAsStr { buf_ptr, .. } => f(*buf_ptr),
            Inst::Add { lhs, rhs, .. }
            | Inst::Sub { lhs, rhs, .. }
            | Inst::Mul { lhs, rhs, .. }
            | Inst::Div { lhs, rhs, .. }
            | Inst::Rem { lhs, rhs, .. }
            | Inst::BitAnd { lhs, rhs, .. }
            | Inst::BitOr { lhs, rhs, .. }
            | Inst::BitXor { lhs, rhs, .. }
            | Inst::Shl { lhs, rhs, .. }
            | Inst::Shr { lhs, rhs, .. }
            | Inst::Cmp { lhs, rhs, .. }
            | Inst::FAdd { lhs, rhs, .. }
            | Inst::FSub { lhs, rhs, .. }
            | Inst::FMul { lhs, rhs, .. }
            | Inst::FDiv { lhs, rhs, .. }
            | Inst::FCmp { lhs, rhs, .. } => {
                f(*lhs);
                f(*rhs);
            }
            Inst::Call { args, .. } | Inst::Call2 { args, .. } | Inst::Call3 { args, .. } => {
                for a in args {
                    f(*a);
                }
            }
            Inst::CallIndirect {
                callee_ptr, args, ..
            } => {
                f(*callee_ptr);
                for a in args {
                    f(*a);
                }
            }
            Inst::VecNew { cap, .. } => f(*cap),
            Inst::VecPush { vec_ptr, val } => {
                f(*vec_ptr);
                f(*val);
            }
            Inst::VecGet { vec_ptr, idx, .. } => {
                f(*vec_ptr);
                f(*idx);
            }
            Inst::VecSet { vec_ptr, idx, val } => {
                f(*vec_ptr);
                f(*idx);
                f(*val);
            }
            Inst::VecLen { vec_ptr, .. }
            | Inst::VecCap { vec_ptr, .. }
            | Inst::VecClear { vec_ptr }
            | Inst::VecPop { vec_ptr, .. } => f(*vec_ptr),
            Inst::ConstInt { .. }
            | Inst::ConstBool { .. }
            | Inst::ConstStrPtr { .. }
            | Inst::AddrOfSlot { .. }
            | Inst::LoadSlot { .. }
            | Inst::Argc { .. }
            | Inst::RegionEnter { .. }
            | Inst::RegionAlloc { .. }
            | Inst::RegionExit { .. }
            | Inst::FuncAddr { .. } => {}
        }
    }

    /// Calls `f` mutably for every VReg operand read (used) by this instruction.
    pub fn for_each_use_mut(&mut self, mut f: impl FnMut(&mut VReg)) {
        match self {
            Inst::StoreSlot { src, .. }
            | Inst::Neg { src, .. }
            | Inst::FNeg { src, .. }
            | Inst::Not { src, .. }
            | Inst::Cast { src, .. } => f(src),
            Inst::LoadMem { ptr, .. } => f(ptr),
            Inst::StoreMem { ptr, src, .. } => {
                f(ptr);
                f(src);
            }
            Inst::WriteStr { ptr, len, .. } => {
                f(ptr);
                f(len);
            }
            Inst::PrintI64 { val, .. } => f(val),
            Inst::Exit { code } => f(code),
            Inst::SysOpenRead {
                path_ptr, path_len, ..
            }
            | Inst::SysOpenWrite {
                path_ptr, path_len, ..
            } => {
                f(path_ptr);
                f(path_len);
            }
            Inst::SysWriteFd { fd, ptr, len, .. } => {
                f(fd);
                f(ptr);
                f(len);
            }
            Inst::SysClose { fd, .. } => f(fd),
            Inst::SysReadEcho { fd, .. } => f(fd),
            Inst::SysTcpListen { port, .. } | Inst::SysTcpConnect { port, .. } => f(port),
            Inst::SysTcpAccept { listen_fd, .. } => f(listen_fd),
            Inst::SysSetNonblock { fd, .. } => f(fd),
            Inst::SysPollRead { fd, timeout_ms, .. } => {
                f(fd);
                f(timeout_ms);
            }
            Inst::SysEpollCreate { .. } => {}
            Inst::SysEpollCtl { epfd, op, fd, .. } => {
                f(epfd);
                f(op);
                f(fd);
            }
            Inst::SysEpollWaitOne {
                epfd, timeout_ms, ..
            } => {
                f(epfd);
                f(timeout_ms);
            }
            Inst::SysUnlink {
                path_ptr, path_len, ..
            }
            | Inst::SysMkdir {
                path_ptr, path_len, ..
            }
            | Inst::SysStat {
                path_ptr, path_len, ..
            } => {
                f(path_ptr);
                f(path_len);
            }
            Inst::SysReaddir {
                path_ptr,
                path_len,
                buf_ptr,
                ..
            } => {
                f(path_ptr);
                f(path_len);
                f(buf_ptr);
            }
            Inst::SysReadByte { fd, .. } => f(fd),
            Inst::SysSpawn {
                cmd_ptr, cmd_len, ..
            } => {
                f(cmd_ptr);
                f(cmd_len);
            }
            Inst::SysEnvGet {
                key_ptr, key_len, ..
            } => {
                f(key_ptr);
                f(key_len);
            }
            Inst::SysReadFd { fd, buf_ptr, .. } => {
                f(fd);
                f(buf_ptr);
            }
            Inst::ArgAt { idx, .. } => f(idx),
            Inst::StrEq {
                a_ptr,
                a_len,
                b_ptr,
                b_len,
                ..
            } => {
                f(a_ptr);
                f(a_len);
                f(b_ptr);
                f(b_len);
            }
            Inst::StrByteAt { ptr, len, idx, .. } => {
                f(ptr);
                f(len);
                f(idx);
            }
            Inst::StrSlice {
                ptr,
                len,
                start,
                end,
                ..
            } => {
                f(ptr);
                f(len);
                f(start);
                f(end);
            }
            Inst::SBufNew { cap, .. } => f(cap),
            Inst::SBufPushStr {
                buf_ptr,
                str_ptr,
                str_len,
            } => {
                f(buf_ptr);
                f(str_ptr);
                f(str_len);
            }
            Inst::SBufPushByte { buf_ptr, byte } => {
                f(buf_ptr);
                f(byte);
            }
            Inst::SBufAsStr { buf_ptr, .. } => f(buf_ptr),
            Inst::Add { lhs, rhs, .. }
            | Inst::Sub { lhs, rhs, .. }
            | Inst::Mul { lhs, rhs, .. }
            | Inst::Div { lhs, rhs, .. }
            | Inst::Rem { lhs, rhs, .. }
            | Inst::BitAnd { lhs, rhs, .. }
            | Inst::BitOr { lhs, rhs, .. }
            | Inst::BitXor { lhs, rhs, .. }
            | Inst::Shl { lhs, rhs, .. }
            | Inst::Shr { lhs, rhs, .. }
            | Inst::Cmp { lhs, rhs, .. }
            | Inst::FAdd { lhs, rhs, .. }
            | Inst::FSub { lhs, rhs, .. }
            | Inst::FMul { lhs, rhs, .. }
            | Inst::FDiv { lhs, rhs, .. }
            | Inst::FCmp { lhs, rhs, .. } => {
                f(lhs);
                f(rhs);
            }
            Inst::Call { args, .. } | Inst::Call2 { args, .. } | Inst::Call3 { args, .. } => {
                for a in args {
                    f(a);
                }
            }
            Inst::CallIndirect {
                callee_ptr, args, ..
            } => {
                f(callee_ptr);
                for a in args {
                    f(a);
                }
            }
            Inst::VecNew { cap, .. } => f(cap),
            Inst::VecPush { vec_ptr, val } => {
                f(vec_ptr);
                f(val);
            }
            Inst::VecGet { vec_ptr, idx, .. } => {
                f(vec_ptr);
                f(idx);
            }
            Inst::VecSet { vec_ptr, idx, val } => {
                f(vec_ptr);
                f(idx);
                f(val);
            }
            Inst::VecLen { vec_ptr, .. }
            | Inst::VecCap { vec_ptr, .. }
            | Inst::VecClear { vec_ptr }
            | Inst::VecPop { vec_ptr, .. } => f(vec_ptr),
            Inst::ConstInt { .. }
            | Inst::ConstBool { .. }
            | Inst::ConstStrPtr { .. }
            | Inst::AddrOfSlot { .. }
            | Inst::LoadSlot { .. }
            | Inst::Argc { .. }
            | Inst::RegionEnter { .. }
            | Inst::RegionAlloc { .. }
            | Inst::RegionExit { .. }
            | Inst::FuncAddr { .. } => {}
        }
    }

    /// Calls `f` mutably for every SlotId referenced by this instruction.
    pub fn for_each_slot_mut(&mut self, mut f: impl FnMut(&mut SlotId)) {
        match self {
            Inst::AddrOfSlot { slot, .. }
            | Inst::LoadSlot { slot, .. }
            | Inst::StoreSlot { slot, .. } => f(slot),
            Inst::SBufNew { state_slot, .. }
            | Inst::RegionEnter { state_slot }
            | Inst::RegionAlloc { state_slot, .. }
            | Inst::RegionExit { state_slot }
            | Inst::VecNew { state_slot, .. } => f(state_slot),
            _ => {}
        }
    }
}

impl Terminator {
    /// Calls `f` for every VReg operand read by this terminator.
    pub fn for_each_use(&self, mut f: impl FnMut(VReg)) {
        match self {
            Terminator::Ret(Some(v)) => f(*v),
            Terminator::Ret2(t, v) => {
                f(*t);
                f(*v);
            }
            Terminator::Ret3(t, p, l) => {
                f(*t);
                f(*p);
                f(*l);
            }
            Terminator::CondBr { cond, .. } => f(*cond),
            Terminator::Ret(None)
            | Terminator::Br(_)
            | Terminator::Trap(_)
            | Terminator::Unreachable => {}
        }
    }

    /// Calls `f` mutably for every VReg operand read by this terminator.
    pub fn for_each_use_mut(&mut self, mut f: impl FnMut(&mut VReg)) {
        match self {
            Terminator::Ret(Some(v)) => f(v),
            Terminator::Ret2(t, v) => {
                f(t);
                f(v);
            }
            Terminator::Ret3(t, p, l) => {
                f(t);
                f(p);
                f(l);
            }
            Terminator::CondBr { cond, .. } => f(cond),
            Terminator::Ret(None)
            | Terminator::Br(_)
            | Terminator::Trap(_)
            | Terminator::Unreachable => {}
        }
    }
}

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
