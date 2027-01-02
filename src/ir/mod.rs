mod display;
mod verify;
mod visit;

pub use verify::{verify_func, verify_ir};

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
    SignI8,
    TruncU16,
    SignI16,
    TruncU32,
    SignI32,
    IntToF64,
    F64ToInt,
    RoundF32,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmAbiType {
    pub is_i32: bool,
    pub is_signed: bool,
}

#[derive(Debug, Clone)]
pub struct IrExternImport {
    pub module: String,
    pub name: String,
    pub params: Vec<WasmAbiType>,
    pub ret: Option<WasmAbiType>,
}

#[derive(Debug, Clone)]
pub struct IrModule {
    pub strings: Vec<Vec<u8>>,
    pub externs: Vec<String>,
    pub extern_imports: Vec<IrExternImport>,
    pub funcs: Vec<IrFunc>,
}

#[derive(Debug, Clone)]
pub struct IrFunc {
    pub name: String,
    pub export_name: Option<String>,
    pub file: Option<String>,
    pub line: u32,
    pub params: Vec<(IrType, SlotId)>,
    pub wasm_params: Vec<WasmAbiType>,
    pub wasm_ret: Option<WasmAbiType>,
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
    /// Optional 1-indexed source line for each instruction (populated only under `--symbols`).
    pub inst_lines: Vec<u32>,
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
    LoadMemN {
        dst: VReg,
        ptr: VReg,
        offset: i32,
        width: u8,
        signed: bool,
        is_f32: bool,
    },
    StoreMemN {
        ptr: VReg,
        offset: i32,
        src: VReg,
        width: u8,
        is_f32: bool,
    },
    WriteStr {
        dst: VReg,
        fd: i32,
        ptr: VReg,
        len: VReg,
    },
    /// Formats a signed 64-bit integer onto stack and writes to `fd` (1 = stdout, 2 = stderr) via SYS_write.
    PrintI64 {
        dst: VReg,
        val: VReg,
        fd: i32,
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
    /// Wait for up to `max_events` (clamped to 64) ready fds and append them into `vec_ptr` (`Vec[i64]`).
    SysEpollWait {
        dst_tag: VReg,
        dst_val: VReg,
        epfd: VReg,
        vec_ptr: VReg,
        max_events: VReg,
        timeout_ms: VReg,
    },
    /// Spawn a native OS thread running `entry(arg)` -> `(tag, handle_or_errno)`.
    SysThreadSpawn {
        dst_tag: VReg,
        dst_val: VReg,
        entry: VReg,
        arg: VReg,
    },
    /// Join a native OS thread handle -> `(tag, entry_return_or_errno)`.
    SysThreadJoin {
        dst_tag: VReg,
        dst_val: VReg,
        handle: VReg,
    },
    /// Allocate a page-backed shared atomic `i64` slot initialized to `init` -> `(tag, ptr_or_errno)`.
    SysAtomicNew {
        dst_tag: VReg,
        dst_val: VReg,
        init: VReg,
    },
    /// Atomic sequentially-consistent load of `i64` at `ptr`.
    SysAtomicLoad {
        dst: VReg,
        ptr: VReg,
    },
    /// Atomic fetch-add (`lock xadd`) on `i64` at `ptr`, returning the previous value.
    SysAtomicAdd {
        dst: VReg,
        ptr: VReg,
        delta: VReg,
    },
    /// Atomic compare-exchange (`lock cmpxchg`) on `i64` at `ptr`, returning the previous value.
    SysAtomicCas {
        dst: VReg,
        ptr: VReg,
        expected: VReg,
        desired: VReg,
    },
    /// Free a shared atomic `i64` slot previously allocated by `SysAtomicNew`.
    SysAtomicFree {
        dst: VReg,
        ptr: VReg,
    },
    SysUnlink {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
    },
    SysLink {
        dst_tag: VReg,
        dst_val: VReg,
        old_ptr: VReg,
        old_len: VReg,
        new_ptr: VReg,
        new_len: VReg,
    },
    SysSymlink {
        dst_tag: VReg,
        dst_val: VReg,
        old_ptr: VReg,
        old_len: VReg,
        new_ptr: VReg,
        new_len: VReg,
    },
    SysRename {
        dst_tag: VReg,
        dst_val: VReg,
        old_ptr: VReg,
        old_len: VReg,
        new_ptr: VReg,
        new_len: VReg,
    },
    SysChmod {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
        mode: VReg,
    },
    SysMkdir {
        dst_tag: VReg,
        dst_val: VReg,
        path_ptr: VReg,
        path_len: VReg,
    },
    SysRmdir {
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
    /// Connects to arbitrary IPv4 (network-byte-order `ip_le`) and `port` over TCP -> (tag, fd_or_errno).
    SysTcpConnectIp {
        dst_tag: VReg,
        dst_val: VReg,
        ip_le: VReg,
        port: VReg,
    },
    /// Non-blocking TCP connect to IPv4 `ip_le`:`port` -> (tag, fd_or_errno); treats EINPROGRESS as Ok(fd).
    SysTcpConnectIpNb {
        dst_tag: VReg,
        dst_val: VReg,
        ip_le: VReg,
        port: VReg,
    },
    /// Send a UDP datagram to `(ip_le, port)` and receive one reply into `buf_ptr` (`StrBuf`).
    SysUdpExchange {
        dst_tag: VReg,
        dst_val: VReg,
        ip_le: VReg,
        port: VReg,
        req_ptr: VReg,
        req_len: VReg,
        buf_ptr: VReg,
    },
    /// Loads process argc from BSS saved by `_start`.
    Argc {
        dst: VReg,
    },
    /// Monotonic clock in nanoseconds (`clock_gettime(CLOCK_MONOTONIC)`).
    SysTimeNs {
        dst: VReg,
    },
    /// Wall-clock Unix epoch time in milliseconds (`clock_gettime(CLOCK_REALTIME)`).
    SysTimeWallMs {
        dst: VReg,
    },
    /// Install async-signal-safe SIGINT/SIGTERM stop flag handler (returns 0 on ok, -errno on err).
    SysTrapStop {
        dst: VReg,
    },
    /// Read the process stop flag set by SIGINT/SIGTERM (0 or 1).
    SysStopFlag {
        dst: VReg,
    },
    /// 8 cryptographically secure random bytes (`getrandom`).
    SysGetRandom {
        dst: VReg,
    },
    /// Blocking sleep for `ms` milliseconds (`nanosleep`).
    SysSleepMs {
        dst: VReg,
        ms: VReg,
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
    /// Raw byte load from a C pointer -> i64 (0..=255). Used for FFI C-strings.
    PtrReadU8 {
        dst: VReg,
        ptr: VReg,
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
    /// Resets StrBuf length to 0 in O(1) without freeing backing storage.
    SBufClear {
        buf_ptr: VReg,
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
    /// Allocates a Vec[T] header (32 bytes) + backing buffer (cap * (1 if is_u8 else 8) bytes) in `state_slot`.
    VecNew {
        dst: VReg,
        state_slot: SlotId,
        cap: VReg,
        is_u8: bool,
    },
    VecPush {
        vec_ptr: VReg,
        val: VReg,
        is_u8: bool,
    },
    VecGet {
        dst: VReg,
        vec_ptr: VReg,
        idx: VReg,
        is_u8: bool,
        checked: bool,
    },
    VecSet {
        vec_ptr: VReg,
        idx: VReg,
        val: VReg,
        is_u8: bool,
        checked: bool,
    },
    /// Traps if unsigned `idx >= len`.
    BoundsCheck {
        idx: VReg,
        len: VReg,
    },
    /// Raw indexed load from a hoisted base pointer: `dst = *(base + idx * (1 if is_u8 else 8))`.
    LoadIdx {
        dst: VReg,
        base: VReg,
        idx: VReg,
        is_u8: bool,
    },
    /// Raw indexed store to a hoisted base pointer: `*(base + idx * (1 if is_u8 else 8)) = val`.
    StoreIdx {
        base: VReg,
        idx: VReg,
        val: VReg,
        is_u8: bool,
    },
    /// Vectorized (AVX2 on x86-64-v3) wrapping sum of `len` `i64` elements at `base`.
    VecSumI64 {
        dst: VReg,
        base: VReg,
        len: VReg,
    },
    /// Vectorized (AVX2 `vaddpd` on x86-64-v3) sum of `len` `f64` elements at `base`.
    VecSumF64 {
        dst: VReg,
        base: VReg,
        len: VReg,
    },
    /// Vectorized (AVX2 `vmovdqu` on x86-64-v3) forward copy of `len` elements from `src_base` to `dst_base`.
    VecCopy {
        dst_base: VReg,
        src_base: VReg,
        len: VReg,
        is_u8: bool,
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
        is_u8: bool,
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
    /// Logical (unsigned) right shift for `u64`/`u8`.
    UShr {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    /// Zero-extended 32-bit rotate right: `dst = (src as u32).rotate_right(bits as u32) as u64`.
    RotR32 {
        dst: VReg,
        src: VReg,
        bits: u8,
    },
    /// Unsigned 64-bit integer division (traps on division by zero).
    UDiv {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    /// Unsigned 64-bit integer remainder (traps on division by zero).
    URem {
        dst: VReg,
        lhs: VReg,
        rhs: VReg,
    },
    /// Volatile MMIO load of `width` bytes (1, 4, or 8) at `ptr` (never dropped, CSE'd, or hoisted).
    VolatileLoad {
        dst: VReg,
        ptr: VReg,
        width: u8,
    },
    /// Volatile MMIO store of `width` bytes (1, 4, or 8) to `ptr` (never dropped, CSE'd, or hoisted).
    VolatileStore {
        ptr: VReg,
        src: VReg,
        width: u8,
    },
    /// Signed 64-bit integer comparison (`Eq`, `NotEq`, `Lt`, `LtEq`, `Gt`, `GtEq`).
    Cmp {
        dst: VReg,
        op: CmpOp,
        lhs: VReg,
        rhs: VReg,
    },
    /// Unsigned 64-bit integer comparison (`Eq`, `NotEq`, `Lt`, `LtEq`, `Gt`, `GtEq`).
    UCmp {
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
