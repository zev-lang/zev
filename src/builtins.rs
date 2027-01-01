use crate::ast::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinParam {
    I64,
    F64,
    Str,
    RefStrBuf,
    MutStrBuf,
    MutVecI64,
    FnI64I64,
}

impl BuiltinParam {
    pub fn to_ast_type(self) -> Type {
        match self {
            Self::I64 => Type::I64,
            Self::F64 => Type::F64,
            Self::Str => Type::Str,
            Self::RefStrBuf => Type::Ref(Box::new(Type::StrBuf)),
            Self::MutStrBuf => Type::Mut(Box::new(Type::StrBuf)),
            Self::MutVecI64 => Type::Mut(Box::new(Type::Vec(Box::new(Type::I64)))),
            Self::FnI64I64 => Type::Fn(vec![Type::I64], Box::new(Type::I64)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinRet {
    Unit,
    I64,
    F64,
    Bool,
    Str,
    StrBuf,
    ResultI64I64,
    OptionStr,
}

impl BuiltinRet {
    pub fn to_ast_type(self) -> Type {
        match self {
            Self::Unit => Type::Unit,
            Self::I64 => Type::I64,
            Self::F64 => Type::F64,
            Self::Bool => Type::Bool,
            Self::Str => Type::Str,
            Self::StrBuf => Type::StrBuf,
            Self::ResultI64I64 => Type::Result(Box::new(Type::I64), Box::new(Type::I64)),
            Self::OptionStr => Type::Option(Box::new(Type::Str)),
        }
    }
}

pub struct BuiltinDef {
    pub name: &'static str,
    pub signature: &'static str,
    /// Concrete sema parameter signature (`None` for polymorphic/intrinsic builtins handled specially).
    pub params: Option<&'static [BuiltinParam]>,
    pub ret: Option<BuiltinRet>,
}

const P_EMPTY: &[BuiltinParam] = &[];
const P_I64: &[BuiltinParam] = &[BuiltinParam::I64];
const P_F64: &[BuiltinParam] = &[BuiltinParam::F64];
const P_I64_I64: &[BuiltinParam] = &[BuiltinParam::I64, BuiltinParam::I64];
const P_I64_I64_I64: &[BuiltinParam] = &[BuiltinParam::I64, BuiltinParam::I64, BuiltinParam::I64];
const P_STR: &[BuiltinParam] = &[BuiltinParam::Str];
const P_STR_STR: &[BuiltinParam] = &[BuiltinParam::Str, BuiltinParam::Str];
const P_STR_I64: &[BuiltinParam] = &[BuiltinParam::Str, BuiltinParam::I64];
const P_STR_I64_I64: &[BuiltinParam] = &[BuiltinParam::Str, BuiltinParam::I64, BuiltinParam::I64];
const P_I64_STR: &[BuiltinParam] = &[BuiltinParam::I64, BuiltinParam::Str];
const P_REF_SBUF: &[BuiltinParam] = &[BuiltinParam::RefStrBuf];
const P_MUT_SBUF: &[BuiltinParam] = &[BuiltinParam::MutStrBuf];
const P_MUT_SBUF_STR: &[BuiltinParam] = &[BuiltinParam::MutStrBuf, BuiltinParam::Str];
const P_MUT_SBUF_I64: &[BuiltinParam] = &[BuiltinParam::MutStrBuf, BuiltinParam::I64];
const P_STR_MUT_SBUF: &[BuiltinParam] = &[BuiltinParam::Str, BuiltinParam::MutStrBuf];
const P_I64_MUT_SBUF: &[BuiltinParam] = &[BuiltinParam::I64, BuiltinParam::MutStrBuf];
const P_I64_MUT_VEC_I64_I64_I64: &[BuiltinParam] = &[
    BuiltinParam::I64,
    BuiltinParam::MutVecI64,
    BuiltinParam::I64,
    BuiltinParam::I64,
];
const P_FN_I64_I64_I64: &[BuiltinParam] = &[BuiltinParam::FnI64I64, BuiltinParam::I64];
const P_I64_I64_I64_ATOMIC: &[BuiltinParam] =
    &[BuiltinParam::I64, BuiltinParam::I64, BuiltinParam::I64];
const P_UDP_EXCHANGE: &[BuiltinParam] = &[
    BuiltinParam::I64,
    BuiltinParam::I64,
    BuiltinParam::Str,
    BuiltinParam::MutStrBuf,
];

/// Builtins that perform unchecked raw memory access and must be inside `unsafe { ... }`.
pub fn is_unsafe_builtin(name: &str) -> bool {
    matches!(
        name,
        "str_raw_ptr"
            | "ptr_read_u8"
            | "ptr_write_u8"
            | "ptr_read_u32"
            | "ptr_write_u32"
            | "ptr_read_i64"
            | "ptr_write_i64"
            | "volatile_read_u8"
            | "volatile_write_u8"
            | "volatile_read_u32"
            | "volatile_write_u32"
            | "volatile_read_u64"
            | "volatile_write_u64"
    )
}

/// Canonical catalog of all Zev built-in functions shared across sema, IR lowering, and LSP.
pub const ALL: &[BuiltinDef] = &[
    // I/O & process
    BuiltinDef {
        name: "print",
        signature: "fn print(v: str | bool | i64 | i32 | u64 | u8) -> i64",
        params: None,
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "println",
        signature: "fn println(v: str | bool | i64 | i32 | u64 | u8) -> i64",
        params: None,
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "eprintln",
        signature: "fn eprintln(v: str | bool | i64 | i32 | u64 | u8) -> i64",
        params: None,
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "write_str",
        signature: "fn write_str(s: str) -> i64",
        params: Some(P_STR),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "eprint_str",
        signature: "fn eprint_str(s: str) -> i64",
        params: Some(P_STR),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "print_i64",
        signature: "fn print_i64(n: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "exit",
        signature: "fn exit(code: i64) -> ()",
        params: Some(P_I64),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "argc",
        signature: "fn argc() -> i64",
        params: Some(P_EMPTY),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "arg_at",
        signature: "fn arg_at(i: i64) -> str",
        params: Some(P_I64),
        ret: Some(BuiltinRet::Str),
    },
    // Strings & StrBuf
    BuiltinDef {
        name: "str_len",
        signature: "fn str_len(s: str) -> i64",
        params: Some(P_STR),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "str_eq",
        signature: "fn str_eq(a: str, b: str) -> bool",
        params: Some(P_STR_STR),
        ret: Some(BuiltinRet::Bool),
    },
    BuiltinDef {
        name: "str_byte_at",
        signature: "fn str_byte_at(s: str, idx: i64) -> i64",
        params: Some(P_STR_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "str_raw_ptr",
        signature: "fn str_raw_ptr(s: str) -> i64",
        params: Some(P_STR),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "ptr_read_u8",
        signature: "fn ptr_read_u8(ptr: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "ptr_write_u8",
        signature: "fn ptr_write_u8(ptr: i64, val: i64) -> ()",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "ptr_read_u32",
        signature: "fn ptr_read_u32(ptr: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "ptr_write_u32",
        signature: "fn ptr_write_u32(ptr: i64, val: i64) -> ()",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "ptr_read_i64",
        signature: "fn ptr_read_i64(ptr: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "ptr_write_i64",
        signature: "fn ptr_write_i64(ptr: i64, val: i64) -> ()",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "volatile_read_u8",
        signature: "fn volatile_read_u8(ptr: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "volatile_write_u8",
        signature: "fn volatile_write_u8(ptr: i64, val: i64) -> ()",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "volatile_read_u32",
        signature: "fn volatile_read_u32(ptr: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "volatile_write_u32",
        signature: "fn volatile_write_u32(ptr: i64, val: i64) -> ()",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "volatile_read_u64",
        signature: "fn volatile_read_u64(ptr: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "volatile_write_u64",
        signature: "fn volatile_write_u64(ptr: i64, val: i64) -> ()",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "str_slice",
        signature: "fn str_slice(s: str, start: i64, end: i64) -> str",
        params: Some(P_STR_I64_I64),
        ret: Some(BuiltinRet::Str),
    },
    BuiltinDef {
        name: "sbuf_new",
        signature: "fn sbuf_new(r: region, cap: i64) -> StrBuf",
        params: None,
        ret: Some(BuiltinRet::StrBuf),
    },
    BuiltinDef {
        name: "sbuf_push_str",
        signature: "fn sbuf_push_str(buf: mut StrBuf, s: str) -> ()",
        params: Some(P_MUT_SBUF_STR),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "sbuf_push_byte",
        signature: "fn sbuf_push_byte(buf: mut StrBuf, b: i64) -> ()",
        params: Some(P_MUT_SBUF_I64),
        ret: Some(BuiltinRet::Unit),
    },
    BuiltinDef {
        name: "sbuf_as_str",
        signature: "fn sbuf_as_str(buf: ref StrBuf) -> str",
        params: Some(P_REF_SBUF),
        ret: Some(BuiltinRet::Str),
    },
    BuiltinDef {
        name: "sbuf_len",
        signature: "fn sbuf_len(buf: ref StrBuf) -> i64",
        params: Some(P_REF_SBUF),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sbuf_clear",
        signature: "fn sbuf_clear(buf: mut StrBuf) -> ()",
        params: Some(P_MUT_SBUF),
        ret: Some(BuiltinRet::Unit),
    },
    // Polymorphic Vec intrinsics (typechecked specially in sema)
    BuiltinDef {
        name: "vec_new",
        signature: "fn vec_new[T](r: region, cap: i64) -> Vec[T]",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_filled",
        signature: "fn vec_filled[T](r: region, count: i64, val: T) -> Vec[T]",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_from",
        signature: "fn vec_from[T](r: region, elems: [T, ...]) -> Vec[T]",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_push",
        signature: "fn vec_push[T](v: mut Vec[T], val: T) -> ()",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_get",
        signature: "fn vec_get[T](v: ref Vec[T], idx: i64) -> T",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_set",
        signature: "fn vec_set[T](v: mut Vec[T], idx: i64, val: T) -> ()",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_len",
        signature: "fn vec_len[T](v: ref Vec[T]) -> i64",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_cap",
        signature: "fn vec_cap[T](v: ref Vec[T]) -> i64",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_clear",
        signature: "fn vec_clear[T](v: mut Vec[T]) -> ()",
        params: None,
        ret: None,
    },
    BuiltinDef {
        name: "vec_pop",
        signature: "fn vec_pop[T](v: mut Vec[T]) -> T",
        params: None,
        ret: None,
    },
    // Filesystem, env, process, and network syscalls
    BuiltinDef {
        name: "sys_open_read",
        signature: "fn sys_open_read(path: str) -> Result[i64, i64]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_open_write",
        signature: "fn sys_open_write(path: str) -> Result[i64, i64]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_write_fd",
        signature: "fn sys_write_fd(fd: i64, s: str) -> Result[i64, i64]",
        params: Some(P_I64_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_read_echo",
        signature: "fn sys_read_echo(fd: i64) -> Result[i64, i64]",
        params: Some(P_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_read_fd",
        signature: "fn sys_read_fd(fd: i64, buf: mut StrBuf) -> Result[i64, i64]",
        params: Some(P_I64_MUT_SBUF),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_read_byte",
        signature: "fn sys_read_byte(fd: i64) -> Result[i64, i64]",
        params: Some(P_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_close",
        signature: "fn sys_close(fd: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_tcp_listen",
        signature: "fn sys_tcp_listen(port: i64) -> Result[i64, i64]",
        params: Some(P_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_tcp_accept",
        signature: "fn sys_tcp_accept(listen_fd: i64) -> Result[i64, i64]",
        params: Some(P_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_tcp_connect",
        signature: "fn sys_tcp_connect(port: i64) -> Result[i64, i64]",
        params: Some(P_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_tcp_connect_ip",
        signature: "fn sys_tcp_connect_ip(ip_le: i64, port: i64) -> Result[i64, i64]",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_tcp_connect_ip_nb",
        signature: "fn sys_tcp_connect_ip_nb(ip_le: i64, port: i64) -> Result[i64, i64]",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_udp_exchange",
        signature: "fn sys_udp_exchange(ip_le: i64, port: i64, req: str, out: mut StrBuf) -> Result[i64, i64]",
        params: Some(P_UDP_EXCHANGE),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_set_nonblock",
        signature: "fn sys_set_nonblock(fd: i64) -> Result[i64, i64]",
        params: Some(P_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_poll_read",
        signature: "fn sys_poll_read(fd: i64, timeout_ms: i64) -> Result[i64, i64]",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_epoll_create",
        signature: "fn sys_epoll_create() -> Result[i64, i64]",
        params: Some(P_EMPTY),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_epoll_ctl",
        signature: "fn sys_epoll_ctl(epfd: i64, op: i64, fd: i64) -> Result[i64, i64]",
        params: Some(P_I64_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_epoll_wait_one",
        signature: "fn sys_epoll_wait_one(epfd: i64, timeout_ms: i64) -> Result[i64, i64]",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_epoll_wait",
        signature: "fn sys_epoll_wait(epfd: i64, out: mut Vec[i64], max_events: i64, timeout_ms: i64) -> Result[i64, i64]",
        params: Some(P_I64_MUT_VEC_I64_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_ev_create",
        signature: "fn sys_ev_create() -> Result[i64, i64]",
        params: Some(P_EMPTY),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_ev_ctl",
        signature: "fn sys_ev_ctl(evfd: i64, op: i64, fd: i64) -> Result[i64, i64]",
        params: Some(P_I64_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_ev_wait_one",
        signature: "fn sys_ev_wait_one(evfd: i64, timeout_ms: i64) -> Result[i64, i64]",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_ev_wait",
        signature: "fn sys_ev_wait(evfd: i64, out: mut Vec[i64], max_events: i64, timeout_ms: i64) -> Result[i64, i64]",
        params: Some(P_I64_MUT_VEC_I64_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_unlink",
        signature: "fn sys_unlink(path: str) -> Result[i64, i64]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_link",
        signature: "fn sys_link(old_path: str, new_path: str) -> Result[i64, i64]",
        params: Some(P_STR_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_symlink",
        signature: "fn sys_symlink(target: str, link_path: str) -> Result[i64, i64]",
        params: Some(P_STR_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_rename",
        signature: "fn sys_rename(old_path: str, new_path: str) -> Result[i64, i64]",
        params: Some(P_STR_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_chmod",
        signature: "fn sys_chmod(path: str, mode: i64) -> Result[i64, i64]",
        params: Some(P_STR_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_mkdir",
        signature: "fn sys_mkdir(path: str) -> Result[i64, i64]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_rmdir",
        signature: "fn sys_rmdir(path: str) -> Result[i64, i64]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_stat_size",
        signature: "fn sys_stat_size(path: str) -> Result[i64, i64]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_stat_is_dir",
        signature: "fn sys_stat_is_dir(path: str) -> Result[i64, i64]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_readdir",
        signature: "fn sys_readdir(path: str, out: mut StrBuf) -> Result[i64, i64]",
        params: Some(P_STR_MUT_SBUF),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_spawn",
        signature: "fn sys_spawn(cmd: str) -> Result[i64, i64]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_env_get",
        signature: "fn sys_env_get(key: str) -> Option[str]",
        params: Some(P_STR),
        ret: Some(BuiltinRet::OptionStr),
    },
    BuiltinDef {
        name: "sys_time_ns",
        signature: "fn sys_time_ns() -> i64",
        params: Some(P_EMPTY),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_time_wall_ms",
        signature: "fn sys_time_wall_ms() -> i64",
        params: Some(P_EMPTY),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "f64_to_bits",
        signature: "fn f64_to_bits(x: f64) -> i64",
        params: Some(P_F64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "bits_to_f64",
        signature: "fn bits_to_f64(bits: i64) -> f64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::F64),
    },
    BuiltinDef {
        name: "sys_trap_stop",
        signature: "fn sys_trap_stop() -> i64",
        params: Some(P_EMPTY),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_stop_flag",
        signature: "fn sys_stop_flag() -> i64",
        params: Some(P_EMPTY),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_getrandom",
        signature: "fn sys_getrandom() -> i64",
        params: Some(P_EMPTY),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_sleep_ms",
        signature: "fn sys_sleep_ms(ms: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_thread_spawn",
        signature: "fn sys_thread_spawn(entry: fn(i64) -> i64, arg: i64) -> Result[i64, i64]",
        params: Some(P_FN_I64_I64_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_thread_join",
        signature: "fn sys_thread_join(handle: i64) -> Result[i64, i64]",
        params: Some(P_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_atomic_new",
        signature: "fn sys_atomic_new(init: i64) -> Result[i64, i64]",
        params: Some(P_I64),
        ret: Some(BuiltinRet::ResultI64I64),
    },
    BuiltinDef {
        name: "sys_atomic_load",
        signature: "fn sys_atomic_load(ptr: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_atomic_add",
        signature: "fn sys_atomic_add(ptr: i64, delta: i64) -> i64",
        params: Some(P_I64_I64),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_atomic_cas",
        signature: "fn sys_atomic_cas(ptr: i64, expected: i64, desired: i64) -> i64",
        params: Some(P_I64_I64_I64_ATOMIC),
        ret: Some(BuiltinRet::I64),
    },
    BuiltinDef {
        name: "sys_atomic_free",
        signature: "fn sys_atomic_free(ptr: i64) -> i64",
        params: Some(P_I64),
        ret: Some(BuiltinRet::I64),
    },
];

/// Return the signature string for a built-in function, if known.
pub fn find_signature(name: &str) -> Option<&'static str> {
    ALL.iter().find(|b| b.name == name).map(|b| b.signature)
}

/// Return the concrete AST return type for a non-polymorphic built-in, if known.
pub fn return_type(name: &str) -> Option<Type> {
    ALL.iter()
        .find(|b| b.name == name)
        .and_then(|b| b.ret)
        .map(BuiltinRet::to_ast_type)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn no_duplicate_builtin_names() {
        let mut seen = HashSet::new();
        for b in ALL {
            assert!(seen.insert(b.name), "duplicate builtin '{}'", b.name);
            assert!(
                b.signature.starts_with("fn "),
                "invalid signature for '{}': {}",
                b.name,
                b.signature
            );
        }
        assert!(find_signature("sys_stat_size").is_some());
        assert!(find_signature("sys_spawn").is_some());
        assert!(find_signature("sys_env_get").is_some());
        assert!(find_signature("sbuf_new").is_some());
    }
}
