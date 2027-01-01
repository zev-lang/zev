use super::super::SysAbi;
use super::super::encoder::{Encoder, Reg};
use crate::Target;

/// Emit `__zev_tcp_listen(rdi: port) -> (rax: tag, rdx: fd_or_errno)`.
/// Creates AF_INET/SOCK_STREAM socket, sets SO_REUSEADDR, binds 0.0.0.0:port, listens(128).
pub(in crate::backend::x86_64) fn emit_tcp_listen_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 48]); // sub rsp, 48 (16-byte aligned; ip_le at [rbp-40]) (sockaddr_in[16] + one[4] + saved port)
    enc.emit(&[0x66, 0xC1, 0xC7, 8]); // rol di, 8 (htons(port))
    enc.emit(&[0x48, 0x89, 0x7D, 0xF8]); // mov [rbp - 8], rdi (save htons(port))

    // socket(AF_INET=2, SOCK_STREAM=1, 0)
    enc.emit_mov_edi_imm32(2);
    enc.emit_mov_esi_imm32(1);
    enc.emit_xor_edx_edx();
    enc.emit_mov_eax_imm32(abi.sys_socket);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]); // js err_no_close
    let js_err1 = enc.len() - 4;
    enc.emit(&[0x48, 0x89, 0x45, 0xF0]); // mov [rbp - 16], rax (fd)

    // setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, 4)
    enc.emit(&[0xC7, 0x45, 0xFC, 1, 0, 0, 0]); // mov dword [rbp - 4], 1
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]); // mov rdi, [rbp - 16] (fd)
    enc.emit_mov_esi_imm32(abi.sol_socket);
    enc.emit_mov_edx_imm32(abi.so_reuseaddr);
    enc.emit(&[0x4C, 0x8D, 0x55, 0xFC]); // lea r10, [rbp - 4]
    enc.emit_mov_r8_imm64(4); // socklen_t = 4
    enc.emit_mov_eax_imm32(abi.sys_setsockopt);
    enc.emit_syscall();

    // setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &one, 4) — enables multi-worker scaling
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]); // mov rdi, [rbp - 16] (fd)
    enc.emit_mov_esi_imm32(abi.sol_socket);
    enc.emit_mov_edx_imm32(abi.so_reuseport);
    enc.emit(&[0x4C, 0x8D, 0x55, 0xFC]); // lea r10, [rbp - 4]
    enc.emit_mov_r8_imm64(4); // socklen_t = 4
    enc.emit_mov_eax_imm32(abi.sys_setsockopt);
    enc.emit_syscall();

    // Build sockaddr_in at [rbp - 32]: family=2, port=htons(port), addr=0.0.0.0
    enc.emit(&[0x48, 0xC7, 0x45, 0xE0, 0, 0, 0, 0]); // mov qword [rbp - 32], 0
    enc.emit(&[0x48, 0xC7, 0x45, 0xE8, 0, 0, 0, 0]); // mov qword [rbp - 24], 0
    if abi.bsd_sockaddr {
        enc.emit(&[0x66, 0xC7, 0x45, 0xE0, 16, 2]); // sin_len = 16, sin_family = AF_INET (2)
    } else {
        enc.emit(&[0x66, 0xC7, 0x45, 0xE0, 2, 0]); // mov word [rbp - 32], 2 (AF_INET)
    }
    enc.emit(&[0x0F, 0xB7, 0x45, 0xF8]); // movzx eax, word [rbp - 8]
    enc.emit(&[0x66, 0x89, 0x45, 0xE2]); // mov word [rbp - 30], ax (sin_port)

    // bind(fd, [rbp - 32], 16)
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]); // mov rdi, [rbp - 16]
    enc.emit(&[0x48, 0x8D, 0x75, 0xE0]); // lea rsi, [rbp - 32]
    enc.emit_mov_edx_imm32(16);
    enc.emit_mov_eax_imm32(abi.sys_bind);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]); // js err_close
    let js_err2 = enc.len() - 4;

    // listen(fd, 512)
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]); // mov rdi, [rbp - 16]
    enc.emit_mov_esi_imm32(512);
    enc.emit_mov_eax_imm32(abi.sys_listen);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]); // js err_close
    let js_err3 = enc.len() - 4;

    // Ok(fd)
    enc.emit(&[0x48, 0x8B, 0x55, 0xF0]); // mov rdx, [rbp - 16]
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    // err_close: save errno, close fd, return Err(errno)
    let err_close = enc.len();
    enc.emit_neg_rax();
    enc.emit(&[0x48, 0x89, 0x45, 0xF8]); // mov [rbp - 8], rax (errno)
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]); // mov rdi, [rbp - 16] (fd)
    enc.emit_mov_eax_imm32(abi.sys_close);
    enc.emit_syscall();
    enc.emit(&[0x48, 0x8B, 0x55, 0xF8]); // mov rdx, [rbp - 8]
    enc.emit(&[0x31, 0xC0]); // xor eax, eax (tag = 0, Err)
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let err_no_close = enc.len();
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // xor eax, eax (tag = 0, Err)
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let patch = |enc: &mut Encoder, pos: usize, target: usize| {
        let rel = (target as isize) - ((pos + 4) as isize);
        enc.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    };
    patch(enc, js_err1, err_no_close);
    patch(enc, js_err2, err_close);
    patch(enc, js_err3, err_close);
}

/// Emit `__zev_tcp_connect_ip(rdi: ip_le, rsi: port) -> (rax: tag, rdx: fd_or_errno)`.
/// Connects to any IPv4 address (network-byte-order u32 in `rdi`) and `port` in `rsi`.
pub(in crate::backend::x86_64) fn emit_tcp_connect_ip_helper(enc: &mut Encoder, abi: SysAbi) {
    emit_tcp_connect_ip_inner(enc, abi, false);
}

pub(in crate::backend::x86_64) fn emit_tcp_connect_ip_nb_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
        enc.emit(&[0xBA, 38, 0, 0, 0]); // ENOSYS = 38
        enc.emit_ret();
        return;
    }
    emit_tcp_connect_ip_inner(enc, abi, true);
}

fn emit_tcp_connect_ip_inner(enc: &mut Encoder, abi: SysAbi, nonblock: bool) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 48]); // sub rsp, 48 (16-byte aligned; ip_le at [rbp-40])
    enc.emit(&[0x66, 0xC1, 0xC6, 8]); // rol si, 8 (htons(port))
    enc.emit(&[0x48, 0x89, 0x75, 0xF8]); // mov [rbp - 8], rsi (sin_port)
    enc.emit(&[0x48, 0x89, 0x7D, 0xD8]); // mov [rbp - 40], rdi (ip_le, outside sockaddr [rbp-32..rbp-16])

    // socket(AF_INET=2, SOCK_STREAM [| SOCK_NONBLOCK | SOCK_CLOEXEC], 0)
    enc.emit_mov_edi_imm32(2);
    enc.emit_mov_esi_imm32(if nonblock { 1 | 2048 | 524288 } else { 1 });
    enc.emit_xor_edx_edx();
    enc.emit_mov_eax_imm32(abi.sys_socket);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]);
    let js_err1 = enc.len() - 4;
    enc.emit(&[0x48, 0x89, 0x45, 0xF0]); // fd

    enc.emit(&[0x48, 0xC7, 0x45, 0xE0, 0, 0, 0, 0]);
    enc.emit(&[0x48, 0xC7, 0x45, 0xE8, 0, 0, 0, 0]);
    if abi.bsd_sockaddr {
        enc.emit(&[0x66, 0xC7, 0x45, 0xE0, 16, 2]);
    } else {
        enc.emit(&[0x66, 0xC7, 0x45, 0xE0, 2, 0]);
    }
    enc.emit(&[0x0F, 0xB7, 0x45, 0xF8]);
    enc.emit(&[0x66, 0x89, 0x45, 0xE2]); // sin_port
    enc.emit(&[0x8B, 0x45, 0xD8]);
    enc.emit(&[0x89, 0x45, 0xE4]); // sin_addr = ip_le

    // connect(fd, [rbp - 32], 16)
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]);
    enc.emit(&[0x48, 0x8D, 0x75, 0xE0]);
    enc.emit_mov_edx_imm32(16);
    enc.emit_mov_eax_imm32(abi.sys_connect);
    enc.emit_syscall();
    if nonblock {
        // Accept rax >= 0 OR rax == -EINPROGRESS (-115)
        enc.emit_test_rax_rax();
        enc.emit(&[0x79, 0x06]); // jns .ok (+6 skips cmp+je)
        enc.emit(&[0x48, 0x83, 0xF8, 0x8D]); // cmp rax, -115
        enc.emit(&[0x75, 0x00]); // jne err_close
        let jne_err = enc.len() - 1;
        // .ok
        enc.emit(&[0x48, 0x8B, 0x55, 0xF0]);
        enc.emit_mov_eax_imm32(1);
        enc.emit_mov_rsp_rbp();
        enc.emit_pop_rbp();
        enc.emit_ret();
        let err_close = enc.len();
        enc.code[jne_err] = (err_close as isize - (jne_err + 1) as isize) as u8;
        enc.emit_neg_rax();
        enc.emit(&[0x48, 0x89, 0x45, 0xF8]);
        enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]);
        enc.emit_mov_eax_imm32(abi.sys_close);
        enc.emit_syscall();
        enc.emit(&[0x48, 0x8B, 0x55, 0xF8]);
        enc.emit(&[0x31, 0xC0]);
        enc.emit_mov_rsp_rbp();
        enc.emit_pop_rbp();
        enc.emit_ret();

        let err_no_close = enc.len();
        enc.emit_neg_rax();
        enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
        enc.emit(&[0x31, 0xC0]);
        enc.emit_mov_rsp_rbp();
        enc.emit_pop_rbp();
        enc.emit_ret();

        let rel = (err_no_close as isize - (js_err1 + 4) as isize) as i32;
        enc.code[js_err1..js_err1 + 4].copy_from_slice(&rel.to_le_bytes());
        return;
    }
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]);
    let js_err2 = enc.len() - 4;

    enc.emit(&[0x48, 0x8B, 0x55, 0xF0]);
    enc.emit_mov_eax_imm32(1);
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let err_close = enc.len();
    enc.emit_neg_rax();
    enc.emit(&[0x48, 0x89, 0x45, 0xF8]);
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]);
    enc.emit_mov_eax_imm32(abi.sys_close);
    enc.emit_syscall();
    enc.emit(&[0x48, 0x8B, 0x55, 0xF8]);
    enc.emit(&[0x31, 0xC0]);
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let err_no_close = enc.len();
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]);
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let patch = |enc: &mut Encoder, pos: usize, target: usize| {
        let rel = (target as isize - (pos + 4) as isize) as i32;
        enc.code[pos..pos + 4].copy_from_slice(&rel.to_le_bytes());
    };
    patch(enc, js_err1, err_no_close);
    patch(enc, js_err2, err_close);
}

/// Emit `__zev_tcp_connect(rdi: port) -> (rax: tag, rdx: fd_or_errno)`.
/// Connects to loopback 127.0.0.1:port.
pub(in crate::backend::x86_64) fn emit_tcp_connect_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 48]); // sub rsp, 48 (16-byte aligned; ip_le at [rbp-40])
    enc.emit(&[0x66, 0xC1, 0xC7, 8]); // rol di, 8 (htons(port))
    enc.emit(&[0x48, 0x89, 0x7D, 0xF8]); // mov [rbp - 8], rdi

    // socket(AF_INET=2, SOCK_STREAM=1, 0)
    enc.emit_mov_edi_imm32(2);
    enc.emit_mov_esi_imm32(1);
    enc.emit_xor_edx_edx();
    enc.emit_mov_eax_imm32(abi.sys_socket);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]); // js err_no_close
    let js_err1 = enc.len() - 4;
    enc.emit(&[0x48, 0x89, 0x45, 0xF0]); // mov [rbp - 16], rax (fd)

    // sockaddr_in at [rbp - 32]: family=2, port=htons(port), addr=127.0.0.1 (0x0100007F)
    enc.emit(&[0x48, 0xC7, 0x45, 0xE0, 0, 0, 0, 0]);
    enc.emit(&[0x48, 0xC7, 0x45, 0xE8, 0, 0, 0, 0]);
    if abi.bsd_sockaddr {
        enc.emit(&[0x66, 0xC7, 0x45, 0xE0, 16, 2]); // sin_len = 16, sin_family = AF_INET (2)
    } else {
        enc.emit(&[0x66, 0xC7, 0x45, 0xE0, 2, 0]); // AF_INET
    }
    enc.emit(&[0x0F, 0xB7, 0x45, 0xF8]);
    enc.emit(&[0x66, 0x89, 0x45, 0xE2]); // sin_port
    enc.emit(&[0xC7, 0x45, 0xE4, 127, 0, 0, 1]); // sin_addr = 127.0.0.1

    // connect(fd, [rbp - 32], 16)
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]);
    enc.emit(&[0x48, 0x8D, 0x75, 0xE0]);
    enc.emit_mov_edx_imm32(16);
    enc.emit_mov_eax_imm32(abi.sys_connect);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]); // js err_close
    let js_err2 = enc.len() - 4;

    // Ok(fd)
    enc.emit(&[0x48, 0x8B, 0x55, 0xF0]);
    enc.emit_mov_eax_imm32(1);
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let err_close = enc.len();
    enc.emit_neg_rax();
    enc.emit(&[0x48, 0x89, 0x45, 0xF8]);
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]);
    enc.emit_mov_eax_imm32(abi.sys_close);
    enc.emit_syscall();
    enc.emit(&[0x48, 0x8B, 0x55, 0xF8]);
    enc.emit(&[0x31, 0xC0]);
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let err_no_close = enc.len();
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]);
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let patch = |enc: &mut Encoder, pos: usize, target: usize| {
        let rel = (target as isize) - ((pos + 4) as isize);
        enc.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    };
    patch(enc, js_err1, err_no_close);
    patch(enc, js_err2, err_close);
}

/// Emit `__zev_udp_exchange(rdi: ip_le, rsi: port, rdx: req_ptr, rcx: req_len, r8: out_sbuf) -> (rax: tag, rdx: n_or_errno)`.
/// Sends one UDP datagram to `(ip_le, port)` with a 2-second receive timeout and appends the reply to `out_sbuf`.
pub(in crate::backend::x86_64) fn emit_udp_exchange_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
        enc.emit(&[0xBA, 38, 0, 0, 0]); // ENOSYS = 38
        enc.emit_ret();
        return;
    }

    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 64]); // sub rsp, 64
    enc.emit(&[0x66, 0xC1, 0xC6, 8]); // rol si, 8 (htons(port))
    enc.emit(&[0x66, 0x89, 0x75, 0xC0]); // [rbp - 64] = sin_port
    enc.emit(&[0x89, 0x7D, 0xC4]); // [rbp - 60] = ip_le
    enc.emit(&[0x48, 0x89, 0x55, 0xF0]); // [rbp - 16] = req_ptr
    enc.emit(&[0x48, 0x89, 0x4D, 0xE8]); // [rbp - 24] = req_len
    enc.emit(&[0x4C, 0x89, 0x45, 0xE0]); // [rbp - 32] = out_sbuf

    // socket(AF_INET=2, SOCK_DGRAM=2, 0)
    enc.emit_mov_edi_imm32(2);
    enc.emit_mov_esi_imm32(2);
    enc.emit_xor_edx_edx();
    enc.emit_mov_eax_imm32(abi.sys_socket); // 41
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]);
    let js_err1 = enc.len() - 4;
    enc.emit(&[0x48, 0x89, 0x45, 0xF8]); // [rbp - 8] = fd

    // setsockopt(fd, SOL_SOCKET=1, SO_RCVTIMEO=20, {tv_sec=2, tv_usec=0}, 16)
    enc.emit(&[0x48, 0xC7, 0x45, 0xD0, 2, 0, 0, 0]); // tv_sec = 2
    enc.emit(&[0x48, 0xC7, 0x45, 0xD8, 0, 0, 0, 0]); // tv_usec = 0
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF8]); // rdi = fd
    enc.emit_mov_esi_imm32(1); // SOL_SOCKET
    enc.emit_mov_edx_imm32(20); // SO_RCVTIMEO
    enc.emit(&[0x4C, 0x8D, 0x55, 0xD0]); // r10 = &timeval
    enc.emit(&[0x41, 0xB8, 16, 0, 0, 0]); // r8d = 16
    enc.emit_mov_eax_imm32(54); // SYS_setsockopt
    enc.emit_syscall();

    // Build sockaddr_in at [rbp - 48]
    enc.emit(&[0x48, 0xC7, 0x45, 0xD0, 0, 0, 0, 0]);
    enc.emit(&[0x48, 0xC7, 0x45, 0xD8, 0, 0, 0, 0]);
    enc.emit(&[0x66, 0xC7, 0x45, 0xD0, 2, 0]); // AF_INET = 2
    enc.emit(&[0x0F, 0xB7, 0x45, 0xC0]); // sin_port
    enc.emit(&[0x66, 0x89, 0x45, 0xD2]);
    enc.emit(&[0x8B, 0x45, 0xC4]); // sin_addr = ip_le
    enc.emit(&[0x89, 0x45, 0xD4]);

    // sendto(fd, req_ptr, req_len, 0, &sockaddr_in, 16)
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF8]); // rdi = fd
    enc.emit(&[0x48, 0x8B, 0x75, 0xF0]); // rsi = req_ptr
    enc.emit(&[0x48, 0x8B, 0x55, 0xE8]); // rdx = req_len
    enc.emit(&[0x45, 0x31, 0xD2]); // r10d = 0 (flags)
    enc.emit(&[0x4C, 0x8D, 0x45, 0xD0]); // r8 = &sockaddr_in
    enc.emit(&[0x41, 0xB9, 16, 0, 0, 0]); // r9d = 16 (addrlen)
    enc.emit_mov_eax_imm32(44); // SYS_sendto
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]);
    let js_err2 = enc.len() - 4;

    // recvfrom(fd, out.data_ptr + out.len, out.cap - out.len, 0, NULL, NULL)
    enc.emit(&[0x4C, 0x8B, 0x45, 0xE0]); // r8 = out_sbuf
    enc.emit(&[0x49, 0x8B, 0x30]); // rsi = data_ptr
    enc.emit(&[0x49, 0x8B, 0x48, 0x08]); // rcx = len
    enc.emit(&[0x49, 0x8B, 0x50, 0x10]); // rdx = cap
    enc.emit(&[0x48, 0x01, 0xCE]); // rsi = data_ptr + len
    enc.emit(&[0x48, 0x29, 0xCA]); // rdx = cap - len
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF8]); // rdi = fd
    enc.emit(&[0x45, 0x31, 0xD2]); // r10d = 0 (flags)
    enc.emit(&[0x45, 0x31, 0xC0]); // r8d = 0 (src_addr = NULL)
    enc.emit(&[0x45, 0x31, 0xC9]); // r9d = 0 (addrlen = NULL)
    enc.emit_mov_eax_imm32(45); // SYS_recvfrom
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]);
    let js_err3 = enc.len() - 4;

    // out_sbuf.len += n
    enc.emit(&[0x48, 0x89, 0x45, 0xC8]); // [rbp - 56] = n
    enc.emit(&[0x4C, 0x8B, 0x45, 0xE0]); // r8 = out_sbuf
    enc.emit(&[0x49, 0x01, 0x40, 0x08]); // add [r8 + 8], rax
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF8]); // rdi = fd
    enc.emit_mov_eax_imm32(abi.sys_close); // 3
    enc.emit_syscall();
    enc.emit(&[0x48, 0x8B, 0x55, 0xC8]); // rdx = n
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let err_close = enc.len();
    enc.emit_neg_rax();
    enc.emit(&[0x48, 0x89, 0x45, 0xC8]); // save errno
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF8]); // rdi = fd
    enc.emit_mov_eax_imm32(abi.sys_close);
    enc.emit_syscall();
    enc.emit(&[0x48, 0x8B, 0x55, 0xC8]); // rdx = errno
    enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let err_no_close = enc.len();
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]);
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    let patch = |enc: &mut Encoder, pos: usize, target: usize| {
        let rel = (target as isize) - ((pos + 4) as isize);
        enc.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    };
    patch(enc, js_err1, err_no_close);
    patch(enc, js_err2, err_close);
    patch(enc, js_err3, err_close);
}
