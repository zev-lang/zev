use super::{Inst, SlotId, Terminator, VReg};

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
            | Inst::UShr { dst, .. }
            | Inst::RotR32 { dst, .. }
            | Inst::Cmp { dst, .. }
            | Inst::UCmp { dst, .. }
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
            | Inst::LoadMemN { dst, .. }
            | Inst::VolatileLoad { dst, .. }
            | Inst::WriteStr { dst, .. }
            | Inst::PrintI64 { dst, .. }
            | Inst::SysClose { dst, .. }
            | Inst::Argc { dst }
            | Inst::SysTimeNs { dst }
            | Inst::SysTimeWallMs { dst }
            | Inst::SysTrapStop { dst }
            | Inst::SysStopFlag { dst }
            | Inst::SysAtomicLoad { dst, .. }
            | Inst::SysAtomicAdd { dst, .. }
            | Inst::SysAtomicCas { dst, .. }
            | Inst::SysAtomicFree { dst, .. }
            | Inst::SysGetRandom { dst }
            | Inst::SysSleepMs { dst, .. }
            | Inst::StrEq { dst, .. }
            | Inst::StrByteAt { dst, .. }
            | Inst::PtrReadU8 { dst, .. }
            | Inst::SBufNew { dst, .. }
            | Inst::RegionAlloc { dst, .. }
            | Inst::VecNew { dst, .. }
            | Inst::VecGet { dst, .. }
            | Inst::LoadIdx { dst, .. }
            | Inst::VecSumI64 { dst, .. }
            | Inst::VecSumF64 { dst, .. }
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
            | Inst::UDiv { dst, .. }
            | Inst::URem { dst, .. }
            | Inst::BitAnd { dst, .. }
            | Inst::BitOr { dst, .. }
            | Inst::BitXor { dst, .. }
            | Inst::Shl { dst, .. }
            | Inst::Shr { dst, .. }
            | Inst::UShr { dst, .. }
            | Inst::RotR32 { dst, .. }
            | Inst::Cmp { dst, .. }
            | Inst::UCmp { dst, .. }
            | Inst::FAdd { dst, .. }
            | Inst::FSub { dst, .. }
            | Inst::FMul { dst, .. }
            | Inst::FDiv { dst, .. }
            | Inst::FNeg { dst, .. }
            | Inst::FCmp { dst, .. }
            | Inst::Cast { dst, .. } => f(*dst),
            Inst::Call { dst: Some(dst), .. }
            | Inst::CallIndirect { dst: Some(dst), .. }
            | Inst::FuncAddr { dst, .. } => f(*dst),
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
            | Inst::SysEpollWait {
                dst_tag, dst_val, ..
            }
            | Inst::SysThreadSpawn {
                dst_tag, dst_val, ..
            }
            | Inst::SysThreadJoin {
                dst_tag, dst_val, ..
            }
            | Inst::SysAtomicNew {
                dst_tag, dst_val, ..
            }
            | Inst::SysUnlink {
                dst_tag, dst_val, ..
            }
            | Inst::SysLink {
                dst_tag, dst_val, ..
            }
            | Inst::SysSymlink {
                dst_tag, dst_val, ..
            }
            | Inst::SysRename {
                dst_tag, dst_val, ..
            }
            | Inst::SysChmod {
                dst_tag, dst_val, ..
            }
            | Inst::SysMkdir {
                dst_tag, dst_val, ..
            }
            | Inst::SysRmdir {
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
            | Inst::SysTcpConnectIp {
                dst_tag, dst_val, ..
            }
            | Inst::SysTcpConnectIpNb {
                dst_tag, dst_val, ..
            }
            | Inst::SysUdpExchange {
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
            | Inst::StoreMemN { .. }
            | Inst::VolatileStore { .. }
            | Inst::Exit { .. }
            | Inst::SBufPushStr { .. }
            | Inst::SBufPushByte { .. }
            | Inst::SBufClear { .. }
            | Inst::RegionEnter { .. }
            | Inst::RegionExit { .. }
            | Inst::VecPush { .. }
            | Inst::VecSet { .. }
            | Inst::StoreIdx { .. }
            | Inst::BoundsCheck { .. }
            | Inst::VecClear { .. }
            | Inst::Call { dst: None, .. }
            | Inst::VecCopy { .. }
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
            | Inst::LoadMemN { dst, .. }
            | Inst::VolatileLoad { dst, .. }
            | Inst::WriteStr { dst, .. }
            | Inst::PrintI64 { dst, .. }
            | Inst::SysClose { dst, .. }
            | Inst::Argc { dst }
            | Inst::SysTimeNs { dst }
            | Inst::SysTimeWallMs { dst }
            | Inst::SysTrapStop { dst }
            | Inst::SysStopFlag { dst }
            | Inst::SysAtomicLoad { dst, .. }
            | Inst::SysAtomicAdd { dst, .. }
            | Inst::SysAtomicCas { dst, .. }
            | Inst::SysAtomicFree { dst, .. }
            | Inst::SysGetRandom { dst }
            | Inst::SysSleepMs { dst, .. }
            | Inst::StrEq { dst, .. }
            | Inst::StrByteAt { dst, .. }
            | Inst::PtrReadU8 { dst, .. }
            | Inst::SBufNew { dst, .. }
            | Inst::RegionAlloc { dst, .. }
            | Inst::VecNew { dst, .. }
            | Inst::VecGet { dst, .. }
            | Inst::LoadIdx { dst, .. }
            | Inst::VecSumI64 { dst, .. }
            | Inst::VecSumF64 { dst, .. }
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
            | Inst::UDiv { dst, .. }
            | Inst::URem { dst, .. }
            | Inst::BitAnd { dst, .. }
            | Inst::BitOr { dst, .. }
            | Inst::BitXor { dst, .. }
            | Inst::Shl { dst, .. }
            | Inst::Shr { dst, .. }
            | Inst::UShr { dst, .. }
            | Inst::RotR32 { dst, .. }
            | Inst::Cmp { dst, .. }
            | Inst::UCmp { dst, .. }
            | Inst::FAdd { dst, .. }
            | Inst::FSub { dst, .. }
            | Inst::FMul { dst, .. }
            | Inst::FDiv { dst, .. }
            | Inst::FNeg { dst, .. }
            | Inst::FCmp { dst, .. }
            | Inst::Cast { dst, .. } => f(dst),
            Inst::Call { dst: Some(dst), .. }
            | Inst::CallIndirect { dst: Some(dst), .. }
            | Inst::FuncAddr { dst, .. } => f(dst),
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
            | Inst::SysEpollWait {
                dst_tag, dst_val, ..
            }
            | Inst::SysThreadSpawn {
                dst_tag, dst_val, ..
            }
            | Inst::SysThreadJoin {
                dst_tag, dst_val, ..
            }
            | Inst::SysAtomicNew {
                dst_tag, dst_val, ..
            }
            | Inst::SysUnlink {
                dst_tag, dst_val, ..
            }
            | Inst::SysLink {
                dst_tag, dst_val, ..
            }
            | Inst::SysSymlink {
                dst_tag, dst_val, ..
            }
            | Inst::SysRename {
                dst_tag, dst_val, ..
            }
            | Inst::SysChmod {
                dst_tag, dst_val, ..
            }
            | Inst::SysMkdir {
                dst_tag, dst_val, ..
            }
            | Inst::SysRmdir {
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
            | Inst::SysTcpConnectIp {
                dst_tag, dst_val, ..
            }
            | Inst::SysTcpConnectIpNb {
                dst_tag, dst_val, ..
            }
            | Inst::SysUdpExchange {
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
            | Inst::StoreMemN { .. }
            | Inst::VolatileStore { .. }
            | Inst::Exit { .. }
            | Inst::SBufPushStr { .. }
            | Inst::SBufPushByte { .. }
            | Inst::SBufClear { .. }
            | Inst::RegionEnter { .. }
            | Inst::RegionExit { .. }
            | Inst::VecPush { .. }
            | Inst::VecSet { .. }
            | Inst::StoreIdx { .. }
            | Inst::BoundsCheck { .. }
            | Inst::VecClear { .. }
            | Inst::Call { dst: None, .. }
            | Inst::VecCopy { .. }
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
            Inst::LoadMem { ptr, .. }
            | Inst::LoadMemN { ptr, .. }
            | Inst::VolatileLoad { ptr, .. } => f(*ptr),
            Inst::StoreMem { ptr, src, .. }
            | Inst::StoreMemN { ptr, src, .. }
            | Inst::VolatileStore { ptr, src, .. } => {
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
            Inst::SysTcpConnectIp { ip_le, port, .. }
            | Inst::SysTcpConnectIpNb { ip_le, port, .. } => {
                f(*ip_le);
                f(*port);
            }
            Inst::SysUdpExchange {
                ip_le,
                port,
                req_ptr,
                req_len,
                buf_ptr,
                ..
            } => {
                f(*ip_le);
                f(*port);
                f(*req_ptr);
                f(*req_len);
                f(*buf_ptr);
            }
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
            Inst::SysEpollWait {
                epfd,
                vec_ptr,
                max_events,
                timeout_ms,
                ..
            } => {
                f(*epfd);
                f(*vec_ptr);
                f(*max_events);
                f(*timeout_ms);
            }
            Inst::SysThreadSpawn { entry, arg, .. } => {
                f(*entry);
                f(*arg);
            }
            Inst::SysThreadJoin { handle, .. } => {
                f(*handle);
            }
            Inst::SysAtomicNew { init, .. } => {
                f(*init);
            }
            Inst::SysAtomicLoad { ptr, .. } | Inst::SysAtomicFree { ptr, .. } => {
                f(*ptr);
            }
            Inst::SysAtomicAdd { ptr, delta, .. } => {
                f(*ptr);
                f(*delta);
            }
            Inst::SysAtomicCas {
                ptr,
                expected,
                desired,
                ..
            } => {
                f(*ptr);
                f(*expected);
                f(*desired);
            }
            Inst::SysUnlink {
                path_ptr, path_len, ..
            }
            | Inst::SysMkdir {
                path_ptr, path_len, ..
            }
            | Inst::SysRmdir {
                path_ptr, path_len, ..
            }
            | Inst::SysStat {
                path_ptr, path_len, ..
            } => {
                f(*path_ptr);
                f(*path_len);
            }
            Inst::SysLink {
                old_ptr,
                old_len,
                new_ptr,
                new_len,
                ..
            }
            | Inst::SysSymlink {
                old_ptr,
                old_len,
                new_ptr,
                new_len,
                ..
            }
            | Inst::SysRename {
                old_ptr,
                old_len,
                new_ptr,
                new_len,
                ..
            } => {
                f(*old_ptr);
                f(*old_len);
                f(*new_ptr);
                f(*new_len);
            }
            Inst::SysChmod {
                path_ptr,
                path_len,
                mode,
                ..
            } => {
                f(*path_ptr);
                f(*path_len);
                f(*mode);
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
            Inst::SysSleepMs { ms, .. } => f(*ms),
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
            Inst::PtrReadU8 { ptr, .. } => {
                f(*ptr);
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
            Inst::SBufClear { buf_ptr } => f(*buf_ptr),
            Inst::SBufAsStr { buf_ptr, .. } => f(*buf_ptr),
            Inst::Add { lhs, rhs, .. }
            | Inst::Sub { lhs, rhs, .. }
            | Inst::Mul { lhs, rhs, .. }
            | Inst::Div { lhs, rhs, .. }
            | Inst::Rem { lhs, rhs, .. }
            | Inst::UDiv { lhs, rhs, .. }
            | Inst::URem { lhs, rhs, .. }
            | Inst::BitAnd { lhs, rhs, .. }
            | Inst::BitOr { lhs, rhs, .. }
            | Inst::BitXor { lhs, rhs, .. }
            | Inst::Shl { lhs, rhs, .. }
            | Inst::Shr { lhs, rhs, .. }
            | Inst::UShr { lhs, rhs, .. }
            | Inst::Cmp { lhs, rhs, .. }
            | Inst::UCmp { lhs, rhs, .. }
            | Inst::FAdd { lhs, rhs, .. }
            | Inst::FSub { lhs, rhs, .. }
            | Inst::FMul { lhs, rhs, .. }
            | Inst::FDiv { lhs, rhs, .. }
            | Inst::FCmp { lhs, rhs, .. } => {
                f(*lhs);
                f(*rhs);
            }
            Inst::RotR32 { src, .. } => f(*src),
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
            Inst::VecPush { vec_ptr, val, .. } => {
                f(*vec_ptr);
                f(*val);
            }
            Inst::BoundsCheck { idx, len } => {
                f(*idx);
                f(*len);
            }
            Inst::VecGet { vec_ptr, idx, .. }
            | Inst::LoadIdx {
                base: vec_ptr, idx, ..
            }
            | Inst::VecSumI64 {
                base: vec_ptr,
                len: idx,
                ..
            }
            | Inst::VecSumF64 {
                base: vec_ptr,
                len: idx,
                ..
            } => {
                f(*vec_ptr);
                f(*idx);
            }
            Inst::VecCopy {
                dst_base,
                src_base,
                len,
                ..
            } => {
                f(*dst_base);
                f(*src_base);
                f(*len);
            }
            Inst::VecSet {
                vec_ptr, idx, val, ..
            }
            | Inst::StoreIdx {
                base: vec_ptr,
                idx,
                val,
                ..
            } => {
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
            | Inst::SysTimeNs { .. }
            | Inst::SysTimeWallMs { .. }
            | Inst::SysTrapStop { .. }
            | Inst::SysStopFlag { .. }
            | Inst::SysGetRandom { .. }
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
            Inst::LoadMem { ptr, .. }
            | Inst::LoadMemN { ptr, .. }
            | Inst::VolatileLoad { ptr, .. } => f(ptr),
            Inst::StoreMem { ptr, src, .. }
            | Inst::StoreMemN { ptr, src, .. }
            | Inst::VolatileStore { ptr, src, .. } => {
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
            Inst::SysTcpConnectIp { ip_le, port, .. }
            | Inst::SysTcpConnectIpNb { ip_le, port, .. } => {
                f(ip_le);
                f(port);
            }
            Inst::SysUdpExchange {
                ip_le,
                port,
                req_ptr,
                req_len,
                buf_ptr,
                ..
            } => {
                f(ip_le);
                f(port);
                f(req_ptr);
                f(req_len);
                f(buf_ptr);
            }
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
            Inst::SysEpollWait {
                epfd,
                vec_ptr,
                max_events,
                timeout_ms,
                ..
            } => {
                f(epfd);
                f(vec_ptr);
                f(max_events);
                f(timeout_ms);
            }
            Inst::SysThreadSpawn { entry, arg, .. } => {
                f(entry);
                f(arg);
            }
            Inst::SysThreadJoin { handle, .. } => {
                f(handle);
            }
            Inst::SysAtomicNew { init, .. } => {
                f(init);
            }
            Inst::SysAtomicLoad { ptr, .. } | Inst::SysAtomicFree { ptr, .. } => {
                f(ptr);
            }
            Inst::SysAtomicAdd { ptr, delta, .. } => {
                f(ptr);
                f(delta);
            }
            Inst::SysAtomicCas {
                ptr,
                expected,
                desired,
                ..
            } => {
                f(ptr);
                f(expected);
                f(desired);
            }
            Inst::SysUnlink {
                path_ptr, path_len, ..
            }
            | Inst::SysMkdir {
                path_ptr, path_len, ..
            }
            | Inst::SysRmdir {
                path_ptr, path_len, ..
            }
            | Inst::SysStat {
                path_ptr, path_len, ..
            } => {
                f(path_ptr);
                f(path_len);
            }
            Inst::SysLink {
                old_ptr,
                old_len,
                new_ptr,
                new_len,
                ..
            }
            | Inst::SysSymlink {
                old_ptr,
                old_len,
                new_ptr,
                new_len,
                ..
            }
            | Inst::SysRename {
                old_ptr,
                old_len,
                new_ptr,
                new_len,
                ..
            } => {
                f(old_ptr);
                f(old_len);
                f(new_ptr);
                f(new_len);
            }
            Inst::SysChmod {
                path_ptr,
                path_len,
                mode,
                ..
            } => {
                f(path_ptr);
                f(path_len);
                f(mode);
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
            Inst::SysSleepMs { ms, .. } => f(ms),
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
            Inst::PtrReadU8 { ptr, .. } => {
                f(ptr);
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
            Inst::SBufClear { buf_ptr } => f(buf_ptr),
            Inst::SBufAsStr { buf_ptr, .. } => f(buf_ptr),
            Inst::Add { lhs, rhs, .. }
            | Inst::Sub { lhs, rhs, .. }
            | Inst::Mul { lhs, rhs, .. }
            | Inst::Div { lhs, rhs, .. }
            | Inst::Rem { lhs, rhs, .. }
            | Inst::UDiv { lhs, rhs, .. }
            | Inst::URem { lhs, rhs, .. }
            | Inst::BitAnd { lhs, rhs, .. }
            | Inst::BitOr { lhs, rhs, .. }
            | Inst::BitXor { lhs, rhs, .. }
            | Inst::Shl { lhs, rhs, .. }
            | Inst::Shr { lhs, rhs, .. }
            | Inst::UShr { lhs, rhs, .. }
            | Inst::Cmp { lhs, rhs, .. }
            | Inst::UCmp { lhs, rhs, .. }
            | Inst::FAdd { lhs, rhs, .. }
            | Inst::FSub { lhs, rhs, .. }
            | Inst::FMul { lhs, rhs, .. }
            | Inst::FDiv { lhs, rhs, .. }
            | Inst::FCmp { lhs, rhs, .. } => {
                f(lhs);
                f(rhs);
            }
            Inst::RotR32 { src, .. } => f(src),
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
            Inst::VecPush { vec_ptr, val, .. } => {
                f(vec_ptr);
                f(val);
            }
            Inst::BoundsCheck { idx, len } => {
                f(idx);
                f(len);
            }
            Inst::VecGet { vec_ptr, idx, .. }
            | Inst::LoadIdx {
                base: vec_ptr, idx, ..
            }
            | Inst::VecSumI64 {
                base: vec_ptr,
                len: idx,
                ..
            }
            | Inst::VecSumF64 {
                base: vec_ptr,
                len: idx,
                ..
            } => {
                f(vec_ptr);
                f(idx);
            }
            Inst::VecCopy {
                dst_base,
                src_base,
                len,
                ..
            } => {
                f(dst_base);
                f(src_base);
                f(len);
            }
            Inst::VecSet {
                vec_ptr, idx, val, ..
            }
            | Inst::StoreIdx {
                base: vec_ptr,
                idx,
                val,
                ..
            } => {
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
            | Inst::SysTimeNs { .. }
            | Inst::SysTimeWallMs { .. }
            | Inst::SysTrapStop { .. }
            | Inst::SysStopFlag { .. }
            | Inst::SysGetRandom { .. }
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
