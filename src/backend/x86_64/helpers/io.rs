use crate::Target;
use crate::format::pe;

use super::super::encoder::{Encoder, Reg};
use super::super::{FixupTarget, SysAbi};

/// Emit `__zev_print_i64(rdi: i64, rsi: fd) -> rax: bytes_written` using a 32-byte stack buffer.
pub(in crate::backend::x86_64) fn emit_print_i64_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(32); // buf at [rbp-32 .. rbp)

    // r9 = target fd (1 = stdout, 2 = stderr), r8 = sign flag, rax = unsigned magnitude
    enc.emit(&[0x49, 0x89, 0xF1]); // mov r9, rsi
    enc.emit(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
    enc.emit_mov_rr(Reg::Rax, Reg::Rdi);
    enc.emit_test_rax_rax();
    let non_neg_patch = enc.len() + 1;
    enc.emit(&[0x79, 0x00]); // jns .pos
    enc.emit(&[0x41, 0xB0, 0x01]); // mov r8b, 1
    enc.emit_neg_rax();
    let pos_label = enc.len();
    enc.code[non_neg_patch] = (pos_label - (non_neg_patch + 1)) as u8;

    // rsi = end of buffer (rbp), rcx = 10
    enc.emit(&[0x48, 0x89, 0xEE]); // mov rsi, rbp
    enc.emit(&[0xB9, 10, 0, 0, 0]); // mov ecx, 10

    // .loop:
    let loop_start = enc.len();
    enc.emit(&[0x48, 0xFF, 0xCE]); // dec rsi
    enc.emit(&[0x31, 0xD2]); // xor edx, edx
    enc.emit(&[0x48, 0xF7, 0xF1]); // div rcx (unsigned: rax = q, rdx = rem)
    enc.emit(&[0x80, 0xC2, b'0']); // add dl, '0'
    enc.emit(&[0x88, 0x16]); // mov [rsi], dl
    enc.emit_test_rax_rax();
    let jnz_rel = (loop_start as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0x75, jnz_rel as u8]); // jnz .loop

    // If negative, prepend '-'
    enc.emit(&[0x45, 0x84, 0xC0]); // test r8b, r8b
    let no_minus_patch = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // jz .write
    enc.emit(&[0x48, 0xFF, 0xCE]); // dec rsi
    enc.emit(&[0xC6, 0x06, b'-']); // mov byte [rsi], '-'
    let write_label = enc.len();
    enc.code[no_minus_patch] = (write_label - (no_minus_patch + 1)) as u8;

    // Write formatted digits from rsi .. rbp
    enc.emit(&[0x48, 0x89, 0xEA]); // mov rdx, rbp
    enc.emit(&[0x48, 0x29, 0xF2]); // sub rdx, rsi
    if abi.target == Target::WindowsX86_64 {
        enc.emit_sub_rsp_imm32(0x40);
        enc.emit(&[0x48, 0x89, 0x74, 0x24, 0x30]); // [rsp+0x30] = buf ptr
        enc.emit(&[0x48, 0x89, 0x54, 0x24, 0x38]); // [rsp+0x38] = len
        // STD_OUTPUT_HANDLE (-11) for fd 1, STD_ERROR_HANDLE (-12) for fd 2: -10 - fd
        enc.emit(&[0x48, 0xC7, 0xC1]); // mov rcx, -10
        enc.emit_i32(-10);
        enc.emit(&[0x4C, 0x29, 0xC9]); // sub rcx, r9
        enc.emit_mov_rax_iat_fixup(pe::IAT_GET_STD_HANDLE);
        enc.emit(&[0xFF, 0x10]); // call [rax]
        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
        enc.emit(&[0x48, 0x8B, 0x54, 0x24, 0x30]); // rdx = buf ptr
        enc.emit(&[0x44, 0x8B, 0x44, 0x24, 0x38]); // r8d = len
        enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28]); // r9 = &written
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]); // [rsp+0x20] = NULL
        enc.emit_mov_rax_iat_fixup(pe::IAT_WRITE_FILE);
        enc.emit(&[0xFF, 0x10]);
        enc.emit(&[0x8B, 0x44, 0x24, 0x28]); // eax = written
        enc.emit_add_reg_imm32(Reg::Rsp, 0x40);
    } else {
        enc.emit(&[0x44, 0x89, 0xCF]); // mov edi, r9d
        enc.emit_mov_eax_imm32(abi.sys_write);
        enc.emit_syscall();
    }

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `__zev_read_echo(rdi: fd) -> (rax: tag, rdx: total_or_errno)`.
/// Reads in 4096-byte stack chunks and echoes each chunk to stdout.
pub(in crate::backend::x86_64) fn emit_read_echo_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_push_reg(Reg::Rbx); // fd / HANDLE
    enc.emit_push_reg(Reg::R12); // total bytes

    if abi.target == Target::WindowsX86_64 {
        enc.emit_sub_rsp_imm32(0x1040); // [rsp+0x20]=NULL, [rsp+0x28]=count, [rsp+0x40..]=buf
        enc.emit_mov_rr(Reg::Rbx, Reg::Rdi);
        enc.emit_mov_r_imm64(Reg::R12, 0);

        // .loop: ReadFile(rbx, rsp+0x40, 4096, rsp+0x28, NULL)
        let loop_start = enc.len();
        enc.emit_mov_rr(Reg::Rcx, Reg::Rbx);
        enc.emit(&[0x48, 0x8D, 0x54, 0x24, 0x40]); // lea rdx, [rsp+0x40]
        enc.emit(&[0x41, 0xB8]); // mov r8d, 4096
        enc.code.extend_from_slice(&4096u32.to_le_bytes());
        enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28]); // lea r9, [rsp+0x28]
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]); // [rsp+0x20] = NULL
        enc.emit_mov_rax_iat_fixup(pe::IAT_READ_FILE);
        enc.emit(&[0xFF, 0x10]); // call [rax] -> BOOL in eax
        enc.emit_test_rax_rax();
        let err_patch = enc.len() + 1;
        enc.emit(&[0x74, 0x00]); // jz .err
        enc.emit(&[0x8B, 0x44, 0x24, 0x28]); // mov eax, [rsp+0x28] (bytes_read)
        enc.emit_test_rax_rax();
        let eof_patch = enc.len() + 1;
        enc.emit(&[0x74, 0x00]); // jz .eof
        enc.emit_add_rr(Reg::R12, Reg::Rax);

        // GetStdHandle(-11) -> WriteFile(stdout, rsp+0x40, bytes_read, rsp+0x30, NULL)
        enc.emit(&[0x89, 0x44, 0x24, 0x38]); // save bytes_read
        enc.emit_mov_r_imm64(Reg::Rcx, -11);
        enc.emit_mov_rax_iat_fixup(pe::IAT_GET_STD_HANDLE);
        enc.emit(&[0xFF, 0x10]);
        enc.emit_mov_rr(Reg::Rcx, Reg::Rax);
        enc.emit(&[0x48, 0x8D, 0x54, 0x24, 0x40]); // lea rdx, [rsp+0x40]
        enc.emit(&[0x44, 0x8B, 0x44, 0x24, 0x38]); // mov r8d, [rsp+0x38]
        enc.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x30]); // lea r9, [rsp+0x30]
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]);
        enc.emit_mov_rax_iat_fixup(pe::IAT_WRITE_FILE);
        enc.emit(&[0xFF, 0x10]);
        let jmp_back = (loop_start as isize) - ((enc.len() + 2) as isize);
        enc.emit(&[0xEB, jmp_back as u8]); // jmp .loop

        // .eof: return (1, r12)
        let eof_label = enc.len();
        enc.code[eof_patch] = (eof_label - (eof_patch + 1)) as u8;
        enc.emit_mov_eax_imm32(1);
        enc.emit_mov_rr(Reg::Rdx, Reg::R12);
        let done_patch = enc.len() + 1;
        enc.emit(&[0xEB, 0x00]); // jmp .done

        // .err: return (0, 1)
        let err_label = enc.len();
        enc.code[err_patch] = (err_label - (err_patch + 1)) as u8;
        enc.emit(&[0x31, 0xC0]); // xor eax, eax
        enc.emit_mov_edx_imm32(1);

        // .done:
        let done_label = enc.len();
        enc.code[done_patch] = (done_label - (done_patch + 1)) as u8;
        enc.emit_lea_rsp_rbp(-16);
        enc.emit_pop_reg(Reg::R12);
        enc.emit_pop_reg(Reg::Rbx);
        enc.emit_pop_rbp();
        enc.emit_ret();
        return;
    }

    enc.emit_sub_rsp_imm32(4096); // stack buffer at [rsp .. rsp+4096]

    enc.emit_mov_rr(Reg::Rbx, Reg::Rdi);
    enc.emit_mov_r_imm64(Reg::R12, 0);

    // .loop:
    let loop_start = enc.len();
    enc.emit_mov_rr(Reg::Rdi, Reg::Rbx); // fd
    enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp (buf)
    enc.emit_mov_edx_imm32(4096); // count
    enc.emit_mov_eax_imm32(abi.sys_read);
    enc.emit_syscall();

    // If rax == 0 => EOF (done Ok(total))
    enc.emit_test_rax_rax();
    let eof_patch = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .eof
    // If rax < 0 => Err(-rax)
    let err_patch = enc.len() + 1;
    enc.emit(&[0x78, 0x00]); // js .err

    // total += rax; SYS_write(1, rsp, rax)
    enc.emit_add_rr(Reg::R12, Reg::Rax);
    enc.emit(&[0x48, 0x89, 0xC2]); // mov rdx, rax
    enc.emit(&[0x48, 0x89, 0xE6]); // mov rsi, rsp
    enc.emit_mov_edi_imm32(1); // stdout
    enc.emit_mov_eax_imm32(abi.sys_write);
    enc.emit_syscall();
    let jmp_back = (loop_start as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_back as u8]); // jmp .loop

    // .eof: return (1, r12)
    let eof_label = enc.len();
    enc.code[eof_patch] = (eof_label - (eof_patch + 1)) as u8;
    enc.emit_mov_eax_imm32(1);
    enc.emit_mov_rr(Reg::Rdx, Reg::R12);
    let done_patch = enc.len() + 1;
    enc.emit(&[0xEB, 0x00]); // jmp .done

    // .err: return (0, -rax)
    let err_label = enc.len();
    enc.code[err_patch] = (err_label - (err_patch + 1)) as u8;
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // xor eax, eax

    // .done:
    let done_label = enc.len();
    enc.code[done_patch] = (done_label - (done_patch + 1)) as u8;
    enc.emit_lea_rsp_rbp(-16);
    enc.emit_pop_reg(Reg::R12);
    enc.emit_pop_reg(Reg::Rbx);
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `__zev_open_*(rdi: path_ptr, rsi: path_len) -> (rax: tag, rdx: fd_or_errno)`.
/// Copies up to 4095 bytes into a NUL-terminated stack buffer and opens via OS API.
pub(in crate::backend::x86_64) fn emit_open_helper(
    enc: &mut Encoder,
    abi: SysAbi,
    flags: u32,
    mode: u32,
) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(4096);

    // Trap if path_len >= 4096
    enc.emit_cmp_reg_imm32(Reg::Rsi, 4096);
    enc.emit_jae_fixup(FixupTarget::Trap);

    // Copy path_len bytes from rsi/rdi -> rsp using `rep movsb`
    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi); // count = path_len
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdi); // src = path_ptr
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp (dst = buf)
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // mov byte ptr [rdi], 0 (NUL terminator)

    if abi.target == Target::WindowsX86_64 {
        let is_write = flags != 0;
        let access: u32 = if is_write { 0x4000_0000 } else { 0x8000_0000 }; // GENERIC_WRITE / GENERIC_READ
        let disp: u32 = if is_write { 2 } else { 3 }; // CREATE_ALWAYS / OPEN_EXISTING
        enc.emit(&[0x48, 0x89, 0xE1]); // mov rcx, rsp (lpFileName)
        enc.emit_sub_rsp_imm32(0x40); // 32-byte shadow + 3 stack args + alignment
        enc.emit_mov_edx_imm32(access); // dwDesiredAccess
        enc.emit(&[0x41, 0xB8, 1, 0, 0, 0]); // r8d = FILE_SHARE_READ (1)
        enc.emit(&[0x45, 0x31, 0xC9]); // xor r9d, r9d (lpSecurityAttributes = NULL)
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20]); // [rsp+0x20] = dwCreationDisposition
        enc.code.extend_from_slice(&disp.to_le_bytes());
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x28, 0x80, 0, 0, 0]); // [rsp+0x28] = FILE_ATTRIBUTE_NORMAL
        enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x30, 0, 0, 0, 0]); // [rsp+0x30] = NULL
        enc.emit_mov_rax_iat_fixup(pe::IAT_CREATE_FILE_A);
        enc.emit(&[0xFF, 0x10]); // call [rax] -> HANDLE in rax
        enc.emit_add_reg_imm32(Reg::Rsp, 0x40);

        // INVALID_HANDLE_VALUE (-1) => (0, 1); else => (1, handle)
        enc.emit(&[0x48, 0x83, 0xF8, 0xFF]); // cmp rax, -1
        enc.emit(&[0x75, 0x09]); // jne +9
        enc.emit(&[0x31, 0xC0]); // xor eax, eax (2)
        enc.emit_mov_edx_imm32(1); // mov edx, 1 (5)
        enc.emit(&[0xEB, 0x08]); // jmp +8 (2)
        enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // (3)
        enc.emit_mov_eax_imm32(1); // (5)

        enc.emit_mov_rsp_rbp();
        enc.emit_pop_rbp();
        enc.emit_ret();
        return;
    }

    // SYS_open(rsp, flags, mode)
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    if flags == 0 {
        enc.emit_xor_esi_esi();
    } else {
        enc.emit_mov_esi_imm32(flags);
    }
    if mode == 0 {
        enc.emit_xor_edx_edx();
    } else {
        enc.emit_mov_edx_imm32(mode);
    }
    enc.emit_mov_eax_imm32(abi.sys_open);
    enc.emit_syscall();

    // rax >= 0 => (1, rax); rax < 0 => (0, -rax)
    enc.emit_test_rax_rax();
    enc.emit(&[0x79, 0x0A]); // jns +10
    enc.emit_neg_rax(); // 3 bytes
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // 3 bytes
    enc.emit(&[0x31, 0xC0]); // 2 bytes: xor eax, eax (tag = 0)
    enc.emit(&[0xEB, 0x08]); // 2 bytes: jmp +8
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // 3 bytes
    enc.emit_mov_eax_imm32(1); // 5 bytes: mov eax, 1 (tag = 1)

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit a NUL-terminated stack path syscall helper `(rdi: path_ptr, rsi: path_len) -> (rax: tag, rdx: val_or_errno)`.
/// Used for `sys_unlink` and `sys_mkdir` on POSIX x86-64.
pub(in crate::backend::x86_64) fn emit_path_syscall_helper(
    enc: &mut Encoder,
    abi: SysAbi,
    sysno: u32,
    mode: u32,
) {
    if abi.target == Target::WindowsX86_64 {
        enc.emit(&[0x31, 0xC0]); // Err(ENOSYS=38)
        enc.emit(&[0xBA, 38, 0, 0, 0]);
        enc.emit_ret();
        return;
    }
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(4096);

    enc.emit_cmp_reg_imm32(Reg::Rsi, 4096);
    enc.emit_jae_fixup(FixupTarget::Trap);

    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi);
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdi);
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // NUL terminator

    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp (path)
    if mode != 0 {
        enc.emit_mov_esi_imm32(mode);
    }
    enc.emit_mov_eax_imm32(sysno);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x79, 0x0A]); // jns .ok
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
    enc.emit(&[0xEB, 0x07]); // jmp .done (+7: 2+5)
    enc.emit(&[0x31, 0xD2]); // xor edx, edx (val = 0)
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit a two-path NUL-terminated stack syscall helper:
/// `(rdi: old_ptr, rsi: old_len, rdx: new_ptr, rcx: new_len) -> (rax: tag, rdx: val_or_errno)`.
/// Used for `sys_link`, `sys_symlink`, and `sys_rename` on POSIX x86-64.
pub(in crate::backend::x86_64) fn emit_path2_syscall_helper(
    enc: &mut Encoder,
    abi: SysAbi,
    sysno: u32,
) {
    if abi.target == Target::WindowsX86_64 {
        enc.emit(&[0x31, 0xC0]); // Err(ENOSYS=38)
        enc.emit(&[0xBA, 38, 0, 0, 0]);
        enc.emit_ret();
        return;
    }
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(8192); // [rsp..rsp+4096) = old, [rsp+4096..rsp+8192) = new

    // Save args before rep movsb clobbers rdi/rsi/rcx
    enc.emit(&[0x49, 0x89, 0xD0]); // mov r8, rdx (new_ptr)
    enc.emit(&[0x49, 0x89, 0xC9]); // mov r9, rcx (new_len)

    // Bounds check both lengths < 4096
    enc.emit_cmp_reg_imm32(Reg::Rsi, 4096);
    enc.emit_jae_fixup(FixupTarget::Trap);
    enc.emit(&[0x49, 0x81, 0xF9]); // cmp r9, 4096
    enc.emit_i32(4096);
    enc.emit_jae_fixup(FixupTarget::Trap);

    // Copy old path to [rsp]
    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi);
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdi);
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // NUL terminator

    // Copy new path to [rsp + 4096]
    enc.emit(&[0x4C, 0x89, 0xC9]); // mov rcx, r9
    enc.emit(&[0x4C, 0x89, 0xC6]); // mov rsi, r8
    enc.emit(&[0x48, 0x8D, 0xBC, 0x24]); // lea rdi, [rsp + 4096]
    enc.emit_i32(4096);
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // NUL terminator

    // syscall(old=[rsp], new=[rsp+4096])
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit(&[0x48, 0x8D, 0xB4, 0x24]); // lea rsi, [rsp + 4096]
    enc.emit_i32(4096);
    enc.emit_mov_eax_imm32(sysno);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x79, 0x0A]); // jns .ok
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
    enc.emit(&[0xEB, 0x07]); // jmp .done
    enc.emit(&[0x31, 0xD2]); // xor edx, edx (val = 0)
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `chmod(path, mode)` helper `(rdi: path_ptr, rsi: path_len, rdx: mode) -> (rax: tag, rdx: val_or_errno)`.
pub(in crate::backend::x86_64) fn emit_chmod_syscall_helper(
    enc: &mut Encoder,
    abi: SysAbi,
    sysno: u32,
) {
    if abi.target == Target::WindowsX86_64 {
        enc.emit(&[0x31, 0xC0]); // Err(ENOSYS=38)
        enc.emit(&[0xBA, 38, 0, 0, 0]);
        enc.emit_ret();
        return;
    }
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(4096);

    enc.emit(&[0x49, 0x89, 0xD0]); // mov r8, rdx (mode)
    enc.emit_cmp_reg_imm32(Reg::Rsi, 4096);
    enc.emit_jae_fixup(FixupTarget::Trap);

    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi);
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdi);
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // NUL terminator

    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp (path)
    enc.emit(&[0x4C, 0x89, 0xC6]); // mov rsi, r8 (mode)
    enc.emit_mov_eax_imm32(sysno);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x79, 0x0A]); // jns .ok
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
    enc.emit(&[0xEB, 0x07]); // jmp .done
    enc.emit(&[0x31, 0xD2]); // xor edx, edx (val = 0)
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `stat(path)` helper `(rdi: path_ptr, rsi: path_len, rdx: is_dir) -> (rax: tag, rdx: val_or_errno)`.
/// Linux x86-64: syscall `4`, `st_mode` at offset 24 (`S_IFDIR = 0x4000`), `st_size` at offset 48.
pub(in crate::backend::x86_64) fn emit_stat_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // Err(ENOSYS=38)
        enc.emit(&[0xBA, 38, 0, 0, 0]);
        enc.emit_ret();
        return;
    }
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(4256); // 4096 path buf + 160 stat buf (rsp+4096)

    enc.emit_cmp_reg_imm32(Reg::Rsi, 4096);
    enc.emit_jae_fixup(FixupTarget::Trap);

    // Save is_dir flag in r8
    enc.emit(&[0x49, 0x89, 0xD0]); // mov r8, rdx
    // Copy path to [rsp] and NUL-terminate
    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi);
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdi);
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // mov byte [rdi], 0

    // stat(rsp, rsp + 4096)
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit(&[0x48, 0x8D, 0xB4, 0x24, 0x00, 0x10, 0x00, 0x00]); // lea rsi, [rsp + 4096]
    enc.emit_mov_eax_imm32(4); // SYS_stat
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    let jns_ok = enc.len();
    enc.emit(&[0x79, 0x00]); // jns .ok
    // .err:
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // tag = 0
    let jmp_done = enc.len();
    enc.emit(&[0xEB, 0x00]); // jmp .done
    // .ok:
    let ok_lbl = enc.len();
    enc.emit(&[0x4D, 0x85, 0xC0]); // test r8, r8
    let jnz_dir = enc.len();
    enc.emit(&[0x75, 0x00]); // jnz .is_dir
    // .size: mov rdx, [rsp + 4096 + 48] (st_size)
    enc.emit(&[0x48, 0x8B, 0x94, 0x24, 0x30, 0x10, 0x00, 0x00]);
    let jmp_ok = enc.len();
    enc.emit(&[0xEB, 0x00]); // jmp .ret_ok
    // .is_dir:
    let dir_lbl = enc.len();
    // mov eax, [rsp + 4096 + 24] (st_mode)
    enc.emit(&[0x8B, 0x84, 0x24, 0x18, 0x10, 0x00, 0x00]);
    enc.emit(&[0x25, 0x00, 0xF0, 0x00, 0x00]); // and eax, 0xF000
    enc.emit(&[0x3D, 0x00, 0x40, 0x00, 0x00]); // cmp eax, 0x4000
    enc.emit(&[0x0F, 0x94, 0xC2]); // sete dl
    enc.emit(&[0x0F, 0xB6, 0xD2]); // movzx edx, dl
    // .ret_ok:
    let ret_ok_lbl = enc.len();
    enc.emit_mov_eax_imm32(1); // tag = 1
    // .done:
    let done_lbl = enc.len();
    enc.code[jns_ok + 1] = ((ok_lbl as isize) - ((jns_ok + 2) as isize)) as u8;
    enc.code[jmp_done + 1] = ((done_lbl as isize) - ((jmp_done + 2) as isize)) as u8;
    enc.code[jnz_dir + 1] = ((dir_lbl as isize) - ((jnz_dir + 2) as isize)) as u8;
    enc.code[jmp_ok + 1] = ((ret_ok_lbl as isize) - ((jmp_ok + 2) as isize)) as u8;

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `readdir(path, buf)` helper `(rdi: path_ptr, rsi: path_len, rdx: sbuf_ptr) -> (rax: tag, rdx: count_or_errno)`.
/// Appends each entry name (skipping `.` and `..`) followed by `\n` into `sbuf_ptr` (up to `buf.cap`).
/// Linux x86-64: uses `open(O_RDONLY|O_DIRECTORY)` + `getdents64` (syscall 217) + `close`.
pub(in crate::backend::x86_64) fn emit_readdir_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // Err(ENOSYS=38)
        enc.emit(&[0xBA, 38, 0, 0, 0]);
        enc.emit_ret();
        return;
    }
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    // Callee-saved regs: rbx (fd), r12 (sbuf_ptr), r13 (count), r14 (nread), r15 (off)
    enc.emit(&[0x53]); // push rbx
    enc.emit(&[0x41, 0x54]); // push r12
    enc.emit(&[0x41, 0x55]); // push r13
    enc.emit(&[0x41, 0x56]); // push r14
    enc.emit(&[0x41, 0x57]); // push r15
    enc.emit_sub_rsp_imm32(8192); // [rsp..+4096] path buf, [rsp+4096..+8192] dirent buf

    enc.emit_cmp_reg_imm32(Reg::Rsi, 4096);
    enc.emit_jae_fixup(FixupTarget::Trap);

    enc.emit(&[0x49, 0x89, 0xD4]); // mov r12, rdx (sbuf_ptr)
    enc.emit(&[0x45, 0x31, 0xED]); // xor r13d, r13d (count = 0)

    // Copy path to [rsp] and NUL-terminate
    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi);
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdi);
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // mov byte [rdi], 0

    // fd = open(rsp, O_RDONLY | O_DIRECTORY (0x10000), 0)
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit_mov_esi_imm32(0x10000);
    enc.emit(&[0x31, 0xD2]); // xor edx, edx
    enc.emit_mov_eax_imm32(abi.sys_open);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    let jns_open = enc.len();
    enc.emit(&[0x0F, 0x89, 0, 0, 0, 0]); // jns .opened
    // .open_err:
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // tag = 0
    let jmp_epi_err = enc.len();
    enc.emit(&[0xE9, 0, 0, 0, 0]); // jmp .epilogue

    // .opened:
    let opened_lbl = enc.len();
    enc.emit(&[0x48, 0x89, 0xC3]); // mov rbx, rax (fd)

    // .outer_loop: nread = getdents64(fd, rsp+4096, 4096)
    let outer_lbl = enc.len();
    enc.emit(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    enc.emit(&[0x48, 0x8D, 0xB4, 0x24, 0x00, 0x10, 0x00, 0x00]); // lea rsi, [rsp + 4096]
    enc.emit(&[0xBA, 0x00, 0x10, 0x00, 0x00]); // mov edx, 4096
    enc.emit_mov_eax_imm32(217); // SYS_getdents64
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    let je_eof = enc.len();
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]); // je .close_ok
    let jl_err = enc.len();
    enc.emit(&[0x0F, 0x8C, 0, 0, 0, 0]); // jl .close_err

    enc.emit(&[0x49, 0x89, 0xC6]); // mov r14, rax (nread)
    enc.emit(&[0x45, 0x31, 0xFF]); // xor r15d, r15d (off = 0)

    // .entry_loop: while r15 < r14
    let entry_lbl = enc.len();
    enc.emit(&[0x4D, 0x39, 0xF7]); // cmp r15, r14
    let jge_outer = enc.len();
    enc.emit(&[0x0F, 0x8D, 0, 0, 0, 0]); // jge .outer_loop

    // rsi = &dirent = rsp + 4096 + r15
    enc.emit(&[0x4A, 0x8D, 0xB4, 0x3C, 0x00, 0x10, 0x00, 0x00]); // lea rsi, [rsp + r15 + 4096]
    // rdi = d_name = rsi + 19
    enc.emit(&[0x48, 0x8D, 0x7E, 0x13]); // lea rdi, [rsi + 19]
    // advance r15 += (u16)[rsi + 16] (d_reclen)
    enc.emit(&[0x0F, 0xB7, 0x4E, 0x10]); // movzx ecx, word [rsi + 16]
    enc.emit(&[0x49, 0x01, 0xCF]); // add r15, rcx

    // Skip "." and ".."
    enc.emit(&[0x80, 0x3F, 0x2E]); // cmp byte [rdi], '.'
    let jne_keep1 = enc.len();
    enc.emit(&[0x75, 0x00]); // jne .keep
    enc.emit(&[0x80, 0x7F, 0x01, 0x00]); // cmp byte [rdi + 1], 0
    let je_skip1 = enc.len();
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]); // je .entry_loop
    enc.emit(&[0x80, 0x7F, 0x01, 0x2E]); // cmp byte [rdi + 1], '.'
    let jne_keep2 = enc.len();
    enc.emit(&[0x75, 0x00]); // jne .keep
    enc.emit(&[0x80, 0x7F, 0x02, 0x00]); // cmp byte [rdi + 2], 0
    let je_skip2 = enc.len();
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]); // je .entry_loop

    // .keep:
    let keep_lbl = enc.len();
    // compute strlen(rdi) -> rcx
    enc.emit(&[0x31, 0xC9]); // xor ecx, ecx
    let slen_lbl = enc.len();
    enc.emit(&[0x80, 0x3C, 0x0F, 0x00]); // cmp byte [rdi + rcx], 0
    let je_slen_done = enc.len();
    enc.emit(&[0x74, 0x00]); // je .slen_done
    enc.emit(&[0x48, 0xFF, 0xC1]); // inc rcx
    enc.emit(&[
        0xEB,
        ((slen_lbl as isize) - ((enc.len() + 2) as isize)) as u8,
    ]);
    let slen_done_lbl = enc.len();

    // Check if sbuf has room for rcx + 1 bytes: (len + rcx + 1 <= cap)
    enc.emit(&[0x49, 0x8B, 0x44, 0x24, 0x08]); // mov rax, [r12 + 8] (len)
    enc.emit(&[0x49, 0x8B, 0x54, 0x24, 0x10]); // mov rdx, [r12 + 16] (cap)
    enc.emit(&[0x4C, 0x8D, 0x4C, 0x08, 0x01]); // lea r9, [rax + rcx + 1]
    enc.emit(&[0x49, 0x39, 0xD1]); // cmp r9, rdx
    let ja_skip_copy = enc.len();
    enc.emit(&[0x77, 0x00]); // ja .skip_copy

    // Copy rcx bytes from rdi to data_ptr + len, then '\n', update len
    enc.emit(&[0x48, 0x89, 0xFE]); // mov rsi, rdi (src)
    enc.emit(&[0x49, 0x8B, 0x3C, 0x24]); // mov rdi, [r12] (data_ptr)
    enc.emit(&[0x48, 0x01, 0xC7]); // add rdi, rax (dst)
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x0A]); // mov byte [rdi], '\n'
    enc.emit(&[0x4D, 0x89, 0x4C, 0x24, 0x08]); // mov [r12 + 8], r9 (new len)
    enc.emit(&[0x49, 0xFF, 0xC5]); // inc r13 (count++)

    let skip_copy_lbl = enc.len();
    let jmp_entry = enc.len();
    enc.emit(&[0xE9, 0, 0, 0, 0]); // jmp .entry_loop

    // .close_ok:
    let close_ok_lbl = enc.len();
    enc.emit(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    enc.emit_mov_eax_imm32(abi.sys_close);
    enc.emit_syscall();
    enc.emit(&[0x4C, 0x89, 0xEA]); // mov rdx, r13 (count)
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
    let jmp_epi_ok = enc.len();
    enc.emit(&[0xE9, 0, 0, 0, 0]); // jmp .epilogue

    // .close_err:
    let close_err_lbl = enc.len();
    enc.emit_neg_rax();
    enc.emit(&[0x49, 0x89, 0xC5]); // mov r13, rax (errno)
    enc.emit(&[0x48, 0x89, 0xDF]); // mov rdi, rbx
    enc.emit_mov_eax_imm32(abi.sys_close);
    enc.emit_syscall();
    enc.emit(&[0x4C, 0x89, 0xEA]); // mov rdx, r13 (errno)
    enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)

    // .epilogue:
    let epi_lbl = enc.len();
    enc.emit_add_reg_imm32(Reg::Rsp, 8192);
    enc.emit(&[0x41, 0x5F]); // pop r15
    enc.emit(&[0x41, 0x5E]); // pop r14
    enc.emit(&[0x41, 0x5D]); // pop r13
    enc.emit(&[0x41, 0x5C]); // pop r12
    enc.emit(&[0x5B]); // pop rbx
    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();

    // Patch branches
    let patch_rel32 = |enc: &mut Encoder, pos: usize, target: usize| {
        let rel = (target as isize - (pos + 4) as isize) as i32;
        enc.code[pos..pos + 4].copy_from_slice(&rel.to_le_bytes());
    };
    patch_rel32(enc, jns_open + 2, opened_lbl);
    patch_rel32(enc, jmp_epi_err + 1, epi_lbl);
    patch_rel32(enc, je_eof + 2, close_ok_lbl);
    patch_rel32(enc, jl_err + 2, close_err_lbl);
    patch_rel32(enc, jge_outer + 2, outer_lbl);
    patch_rel32(enc, je_skip1 + 2, entry_lbl);
    patch_rel32(enc, je_skip2 + 2, entry_lbl);
    patch_rel32(enc, jmp_entry + 1, entry_lbl);
    patch_rel32(enc, jmp_epi_ok + 1, epi_lbl);
    enc.code[jne_keep1 + 1] = ((keep_lbl as isize) - ((jne_keep1 + 2) as isize)) as u8;
    enc.code[jne_keep2 + 1] = ((keep_lbl as isize) - ((jne_keep2 + 2) as isize)) as u8;
    enc.code[je_slen_done + 1] = ((slen_done_lbl as isize) - ((je_slen_done + 2) as isize)) as u8;
    enc.code[ja_skip_copy + 1] = ((skip_copy_lbl as isize) - ((ja_skip_copy + 2) as isize)) as u8;
}
