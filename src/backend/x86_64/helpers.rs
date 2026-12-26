use crate::pe;
use crate::Target;

use super::encoder::{Encoder, Reg};
use super::{FixupTarget, SysAbi};

/// Emit `__zev_print_i64(rdi: i64) -> rax: bytes_written` using a 32-byte stack buffer.
pub(super) fn emit_print_i64_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(32); // buf at [rbp-32 .. rbp)

    // r8 = sign flag (0 = positive, 1 = negative); rax = unsigned magnitude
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
        enc.emit_mov_r_imm64(Reg::Rcx, -11); // STD_OUTPUT_HANDLE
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
        enc.emit_mov_edi_imm32(1);
        enc.emit_mov_eax_imm32(abi.sys_write);
        enc.emit_syscall();
    }

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `__zev_read_echo(rdi: fd) -> (rax: tag, rdx: total_or_errno)`.
/// Reads in 4096-byte stack chunks and echoes each chunk to stdout.
pub(super) fn emit_read_echo_helper(enc: &mut Encoder, abi: SysAbi) {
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
pub(super) fn emit_open_helper(enc: &mut Encoder, abi: SysAbi, flags: u32, mode: u32) {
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

/// Emit `__zev_str_eq(rdi: a_ptr, rsi: a_len, rdx: b_ptr, rcx: b_len) -> rax: 0|1`.
/// Uses an x86-64-v3 AVX2 32-byte chunk fast path with 8-byte and 1-byte scalar tails.
pub(super) fn emit_str_eq_helper(enc: &mut Encoder) {
    // if a_len != b_len { return 0; }
    enc.emit_cmp_rr(Reg::Rsi, Reg::Rcx);
    let jne_len = enc.len() + 2;
    enc.emit(&[0x0F, 0x85, 0x00, 0x00, 0x00, 0x00]); // jne .false

    // rsi = b_ptr, rcx = remaining length
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdx);

    // .loop32: while rcx >= 32
    let loop32 = enc.len();
    enc.emit(&[0x48, 0x83, 0xF9, 0x20]); // cmp rcx, 32
    let jb_loop8 = enc.len() + 1;
    enc.emit(&[0x72, 0x00]); // jb .loop8
    enc.emit_vmovdqu_ymm0_rdi(); // vmovdqu ymm0, [rdi]
    enc.emit_vpcmpeqb_ymm0_rsi(); // vpcmpeqb ymm0, ymm0, [rsi]
    enc.emit_vpmovmskb_eax_ymm0(); // vpmovmskb eax, ymm0
    enc.emit(&[0x83, 0xF8, 0xFF]); // cmp eax, -1 (0xFFFFFFFF)
    let jne_avx_false = enc.len() + 1;
    enc.emit(&[0x75, 0x00]); // jne .avx_false
    enc.emit(&[0x48, 0x83, 0xC7, 0x20]); // add rdi, 32
    enc.emit(&[0x48, 0x83, 0xC6, 0x20]); // add rsi, 32
    enc.emit(&[0x48, 0x83, 0xE9, 0x20]); // sub rcx, 32
    let jmp_loop32 = (loop32 as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_loop32 as u8]); // jmp .loop32

    // .loop8: clear upper YMM before scalar ops (safe even if loop32 ran 0 times, fast ~1 cycle).
    let loop8_entry = enc.len();
    enc.code[jb_loop8] = (loop8_entry - (jb_loop8 + 1)) as u8;
    enc.emit_vzeroupper();
    let loop8 = enc.len();
    enc.emit(&[0x48, 0x83, 0xF9, 0x08]); // cmp rcx, 8
    let jb_loop1 = enc.len() + 1;
    enc.emit(&[0x72, 0x00]); // jb .loop1
    enc.emit(&[0x48, 0x8B, 0x07]); // mov rax, [rdi]
    enc.emit(&[0x48, 0x3B, 0x06]); // cmp rax, [rsi]
    let jne_scalar_false1 = enc.len() + 1;
    enc.emit(&[0x75, 0x00]); // jne .false
    enc.emit(&[0x48, 0x83, 0xC7, 0x08]); // add rdi, 8
    enc.emit(&[0x48, 0x83, 0xC6, 0x08]); // add rsi, 8
    enc.emit(&[0x48, 0x83, 0xE9, 0x08]); // sub rcx, 8
    let jmp_loop8 = (loop8 as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_loop8 as u8]); // jmp .loop8

    // .loop1: byte tail
    let loop1 = enc.len();
    enc.code[jb_loop1] = (loop1 - (jb_loop1 + 1)) as u8;
    enc.emit(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    let je_true = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .true
    enc.emit(&[0x0F, 0xB6, 0x07]); // movzx eax, byte ptr [rdi]
    enc.emit(&[0x3A, 0x06]); // cmp al, byte ptr [rsi]
    let jne_scalar_false2 = enc.len() + 1;
    enc.emit(&[0x75, 0x00]); // jne .false
    enc.emit(&[0x48, 0xFF, 0xC7]); // inc rdi
    enc.emit(&[0x48, 0xFF, 0xC6]); // inc rsi
    enc.emit(&[0x48, 0xFF, 0xC9]); // dec rcx
    let jmp_loop1 = (loop1 as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_loop1 as u8]); // jmp .loop1

    // .true:
    let true_lbl = enc.len();
    enc.code[je_true] = (true_lbl - (je_true + 1)) as u8;
    enc.emit(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, 1
    enc.emit(&[0xC3]); // ret

    // .avx_false:
    let avx_false_lbl = enc.len();
    enc.code[jne_avx_false] = (avx_false_lbl - (jne_avx_false + 1)) as u8;
    enc.emit_vzeroupper();

    // .false:
    let false_lbl = enc.len();
    let rel = (false_lbl as isize - (jne_len as isize + 4)) as i32;
    enc.code[jne_len..jne_len + 4].copy_from_slice(&rel.to_le_bytes());
    enc.code[jne_scalar_false1] = (false_lbl - (jne_scalar_false1 + 1)) as u8;
    enc.code[jne_scalar_false2] = (false_lbl - (jne_scalar_false2 + 1)) as u8;
    enc.emit(&[0x31, 0xC0]); // xor eax, eax
    enc.emit(&[0xC3]); // ret
}

/// Emit `__zev_win_init_args()` for Windows PE32+ executables.
/// Calls `kernel32!GetCommandLineA`, splits unquoted spaces/tabs (supporting `"..."`),
/// and writes `(argc, argv)` into the PE `.bss` page using the same layout as Linux/macOS.
pub(super) fn emit_win_init_args_helper(enc: &mut Encoder) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_push_reg(Reg::Rbx); // src cursor
    enc.emit_push_reg(Reg::R12); // bss base
    enc.emit_push_reg(Reg::R13); // argv write ptr
    enc.emit_push_reg(Reg::R14); // str write ptr
    enc.emit_push_reg(Reg::R15); // argc
    // ret(8) + rbp(8) + 5 regs(40) = 56 -> sub rsp, 0x28 gives 96 (16-byte aligned) + shadow space
    enc.emit_sub_rsp_imm32(0x28);

    // GetCommandLineA() -> rax
    enc.emit_mov_rax_iat_fixup(pe::IAT_GET_COMMAND_LINE_A);
    enc.emit(&[0xFF, 0x10]); // call [rax]
    enc.emit_mov_rr(Reg::Rbx, Reg::Rax);

    enc.emit_mov_reg_pe_bss_fixup(Reg::R12);
    enc.emit(&[0x4D, 0x8D, 0x6C, 0x24, 0x10]); // lea r13, [r12 + 0x10] (argv)
    enc.emit(&[0x4D, 0x8D, 0xB4, 0x24, 0x10, 0x04, 0x00, 0x00]); // lea r14, [r12 + 0x410] (str buf)
    enc.emit_mov_r_imm64(Reg::R15, 0); // argc = 0

    // .outer: skip leading spaces / tabs
    let outer = enc.len();
    enc.emit(&[0x0F, 0xB6, 0x03]); // movzx eax, byte ptr [rbx]
    enc.emit(&[0x84, 0xC0]); // test al, al
    let jz_done1 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .done
    enc.emit(&[0x3C, b' ']); // cmp al, ' '
    let je_skip1 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .skip_ws
    enc.emit(&[0x3C, b'\t']); // cmp al, '\t'
    let je_skip2 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]); // je .skip_ws
    let jmp_tok = enc.len() + 1;
    enc.emit(&[0xEB, 0x00]); // jmp .token

    // .skip_ws:
    let skip_ws = enc.len();
    enc.emit(&[0x48, 0xFF, 0xC3]); // inc rbx
    let back_outer = (outer as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, back_outer as u8]);

    // .token: stop if argc >= 127
    let token = enc.len();
    enc.emit(&[0x49, 0x83, 0xFF, 127]); // cmp r15, 127
    let jge_done = enc.len() + 1;
    enc.emit(&[0x7D, 0x00]); // jge .done

    // Check optional opening quote -> ecx = quote_mode (0 or 1)
    enc.emit(&[0x31, 0xC9]); // xor ecx, ecx
    enc.emit(&[0x3C, b'"']); // cmp al, '"'
    let jne_noquote = enc.len() + 1;
    enc.emit(&[0x75, 0x00]);
    enc.emit(&[0xB9, 0x01, 0x00, 0x00, 0x00]); // mov ecx, 1
    enc.emit(&[0x48, 0xFF, 0xC3]); // inc rbx (skip opening '"')
    let noquote = enc.len();

    // Record argv[argc] = r14; argc++
    enc.emit(&[0x4D, 0x89, 0x75, 0x00]); // mov [r13], r14
    enc.emit(&[0x49, 0x83, 0xC5, 0x08]); // add r13, 8
    enc.emit(&[0x49, 0xFF, 0xC7]); // inc r15

    // .copy:
    let copy_loop = enc.len();
    enc.emit(&[0x0F, 0xB6, 0x03]); // movzx eax, byte ptr [rbx]
    enc.emit(&[0x84, 0xC0]); // test al, al
    let jz_end_tok1 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]);
    enc.emit(&[0x85, 0xC9]); // test ecx, ecx
    let jz_unquoted = enc.len() + 1;
    enc.emit(&[0x74, 0x00]);
    // Quoted mode: stop on '"'
    enc.emit(&[0x3C, b'"']);
    let jne_store1 = enc.len() + 1;
    enc.emit(&[0x75, 0x00]);
    enc.emit(&[0x48, 0xFF, 0xC3]); // inc rbx (consume closing '"')
    let jmp_end_tok = enc.len() + 1;
    enc.emit(&[0xEB, 0x00]);

    // .unquoted: stop on space/tab
    let unquoted = enc.len();
    enc.emit(&[0x3C, b' ']);
    let je_end_tok2 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]);
    enc.emit(&[0x3C, b'\t']);
    let je_end_tok3 = enc.len() + 1;
    enc.emit(&[0x74, 0x00]);

    // .store_byte: write byte if r14 < r12 + 0xFF0
    let store_byte = enc.len();
    enc.emit(&[0x49, 0x8D, 0x94, 0x24, 0xF0, 0x0F, 0x00, 0x00]); // lea rdx, [r12 + 0xFF0]
    enc.emit_cmp_rr(Reg::R14, Reg::Rdx);
    let jae_skip_write = enc.len() + 1;
    enc.emit(&[0x73, 0x00]);
    enc.emit(&[0x41, 0x88, 0x06]); // mov byte ptr [r14], al
    enc.emit(&[0x49, 0xFF, 0xC6]); // inc r14
    let skip_write = enc.len();
    enc.emit(&[0x48, 0xFF, 0xC3]); // inc rbx
    let back_copy = (copy_loop as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, back_copy as u8]);

    // .end_tok: NUL-terminate current token and loop back to .outer
    let end_tok = enc.len();
    enc.emit(&[0x41, 0xC6, 0x06, 0x00]); // mov byte ptr [r14], 0
    enc.emit(&[0x49, 0xFF, 0xC6]); // inc r14
    let back_outer2 = (outer as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, back_outer2 as u8]);

    // .done: store argc at [r12] and argv (= r12+0x10) at [r12+8]
    let done = enc.len();
    enc.emit(&[0x4D, 0x89, 0x3C, 0x24]); // mov [r12], r15
    enc.emit(&[0x49, 0x8D, 0x44, 0x24, 0x10]); // lea rax, [r12 + 0x10]
    enc.emit(&[0x49, 0x89, 0x44, 0x24, 0x08]); // mov [r12 + 8], rax

    enc.emit_lea_rsp_rbp(-40);
    enc.emit_pop_reg(Reg::R15);
    enc.emit_pop_reg(Reg::R14);
    enc.emit_pop_reg(Reg::R13);
    enc.emit_pop_reg(Reg::R12);
    enc.emit_pop_reg(Reg::Rbx);
    enc.emit_pop_rbp();
    enc.emit_ret();

    // Patch all rel8 jumps
    let patch = |enc: &mut Encoder, pos: usize, target: usize| {
        let rel = (target as isize) - ((pos + 1) as isize);
        enc.code[pos] = i8::try_from(rel).expect("win_init_args jump out of rel8 range") as u8;
    };
    patch(enc, jz_done1, done);
    patch(enc, je_skip1, skip_ws);
    patch(enc, je_skip2, skip_ws);
    patch(enc, jmp_tok, token);
    patch(enc, jge_done, done);
    patch(enc, jne_noquote, noquote);
    patch(enc, jz_end_tok1, end_tok);
    patch(enc, jz_unquoted, unquoted);
    patch(enc, jne_store1, store_byte);
    patch(enc, jmp_end_tok, end_tok);
    patch(enc, je_end_tok2, end_tok);
    patch(enc, je_end_tok3, end_tok);
    patch(enc, jae_skip_write, skip_write);
}

/// Emit `__zev_tcp_listen(rdi: port) -> (rax: tag, rdx: fd_or_errno)`.
/// Creates AF_INET/SOCK_STREAM socket, sets SO_REUSEADDR, binds 0.0.0.0:port, listens(128).
pub(super) fn emit_tcp_listen_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 32]); // sub rsp, 32 (sockaddr_in[16] + one[4] + saved port)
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

    // listen(fd, 128)
    enc.emit(&[0x48, 0x8B, 0x7D, 0xF0]); // mov rdi, [rbp - 16]
    enc.emit_mov_esi_imm32(128);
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

/// Emit `__zev_tcp_connect(rdi: port) -> (rax: tag, rdx: fd_or_errno)`.
/// Connects to loopback 127.0.0.1:port.
pub(super) fn emit_tcp_connect_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 32]); // sub rsp, 32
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

/// Emit `__zev_region_grow(rdi: state_ptr, rsi: need_bytes) -> rax: alloc_ptr`.
/// Allocates a new anonymous mmap chunk of size `max(REGION_BYTES, align_4k(need_bytes + 16))`,
/// links `[new+0] = old_base`, `[new+8] = chunk_size`, updates `[state_ptr+0]` and `[state_ptr+8]`.
pub(super) fn emit_region_grow_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 32]); // sub rsp, 32
    enc.emit(&[0x48, 0x89, 0x7D, 0xF8]); // [rbp - 8] = state_ptr
    enc.emit(&[0x48, 0x89, 0x75, 0xF0]); // [rbp - 16] = need_bytes

    // chunk_size = (need_bytes + 16 + 4095) & !4095
    enc.emit_mov_rr(Reg::Rax, Reg::Rsi);
    enc.emit_add_reg_imm32(Reg::Rax, 16 + 4095);
    enc.emit(&[0x48, 0x25]); // and rax, -4096
    enc.code.extend_from_slice(&(-4096i32).to_le_bytes());
    enc.emit_cmp_reg_imm32(Reg::Rax, super::REGION_BYTES);
    enc.emit(&[0x73, 0x05]); // jae +5
    enc.emit_mov_eax_imm32(super::REGION_BYTES as u32);
    enc.emit(&[0x48, 0x89, 0x45, 0xE8]); // [rbp - 24] = chunk_size

    // Allocate new chunk (VirtualAlloc on Windows, mmap on POSIX)
    if abi.target == Target::WindowsX86_64 {
        enc.emit_sub_rsp_imm32(0x28);
        enc.emit_mov_rr(Reg::Rdx, Reg::Rax); // dwSize = chunk_size
        enc.emit(&[0x31, 0xC9]); // lpAddress = NULL
        enc.emit(&[0x41, 0xB8]); // MEM_COMMIT | MEM_RESERVE
        enc.code.extend_from_slice(&0x3000u32.to_le_bytes());
        enc.emit(&[0x41, 0xB9]); // PAGE_READWRITE
        enc.code.extend_from_slice(&0x04u32.to_le_bytes());
        enc.emit_mov_rax_iat_fixup(pe::IAT_VIRTUAL_ALLOC);
        enc.emit(&[0xFF, 0x10]); // call [rax]
        enc.emit_add_reg_imm32(Reg::Rsp, 0x28);
    } else {
        enc.emit_mov_rr(Reg::Rsi, Reg::Rax);
        enc.emit_xor_edi_edi();
        enc.emit_mov_edx_imm32(3);
        enc.emit_mov_r10d_imm32(abi.mmap_flags);
        enc.emit_mov_r8_imm64(-1);
        enc.emit_xor_r9d_r9d();
        enc.emit_mov_eax_imm32(abi.sys_mmap);
        enc.emit_syscall();
    }
    enc.emit_test_rax_rax();
    enc.emit_jle_fixup(FixupTarget::Trap);

    // Link chunk header: [new + 0] = old_base, [new + 8] = chunk_size
    enc.emit(&[0x48, 0x8B, 0x4D, 0xF8]); // rcx = state_ptr
    enc.emit(&[0x48, 0x8B, 0x11]); // rdx = [rcx] (old_base)
    enc.emit(&[0x48, 0x89, 0x10]); // [new + 0] = old_base
    enc.emit(&[0x48, 0x8B, 0x55, 0xE8]); // rdx = chunk_size
    enc.emit(&[0x48, 0x89, 0x50, 0x08]); // [new + 8] = chunk_size

    // Update state: base = new, cursor = new + 16 + need_bytes; return new + 16
    enc.emit(&[0x48, 0x89, 0x01]); // [state_ptr + 0] = new
    enc.emit(&[0x48, 0x8D, 0x50, 16]); // rdx = new + 16 (alloc_ptr)
    enc.emit(&[0x48, 0x8B, 0x75, 0xF0]); // rsi = need_bytes
    enc.emit_add_rr(Reg::Rsi, Reg::Rdx); // new_cursor = alloc_ptr + need_bytes
    enc.emit(&[0x48, 0x89, 0x71, 0x08]); // [state_ptr + 8] = new_cursor
    enc.emit_mov_rr(Reg::Rax, Reg::Rdx); // return alloc_ptr

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `__zev_region_free(rdi: head_chunk)` — releases every linked chunk (`VirtualFree` / `SYS_munmap`).
pub(super) fn emit_region_free_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target == Target::WindowsX86_64 {
        enc.emit_push_rbp();
        enc.emit_mov_rbp_rsp();
        enc.emit_sub_rsp_imm32(0x30); // [rbp-8] = prev + 0x20 shadow + alignment
        enc.emit_mov_rr(Reg::Rax, Reg::Rdi); // cur = head_chunk
        let loop_top = enc.len();
        enc.emit_test_rax_rax();
        enc.emit(&[0x74, 0x00]); // jz done
        let jz_done = enc.len() - 1;
        enc.emit(&[0x48, 0x8B, 0x08]); // mov rcx, [rax + 0] (prev)
        enc.emit(&[0x48, 0x89, 0x4D, 0xF8]); // mov [rbp - 8], rcx
        enc.emit_mov_rr(Reg::Rcx, Reg::Rax); // lpAddress = cur
        enc.emit_xor_edx_edx(); // dwSize = 0
        enc.emit(&[0x41, 0xB8]); // MEM_RELEASE
        enc.code.extend_from_slice(&0x8000u32.to_le_bytes());
        enc.emit_mov_rax_iat_fixup(pe::IAT_VIRTUAL_FREE);
        enc.emit(&[0xFF, 0x10]); // call [rax]
        enc.emit(&[0x48, 0x8B, 0x45, 0xF8]); // mov rax, [rbp - 8] (prev)
        let rel = (loop_top as isize) - ((enc.len() + 2) as isize);
        enc.emit(&[0xEB, rel as i8 as u8]); // jmp loop_top
        let done = enc.len();
        enc.code[jz_done] = ((done as isize) - ((jz_done + 1) as isize)) as i8 as u8;
        enc.emit_mov_rsp_rbp();
        enc.emit_pop_rbp();
        enc.emit_ret();
        return;
    }
    let loop_top = enc.len();
    enc.emit(&[0x48, 0x85, 0xFF]); // test rdi, rdi
    enc.emit(&[0x74, 0x00]); // jz done
    let jz_done = enc.len() - 1;
    enc.emit(&[0x48, 0x8B, 0x07]); // mov rax, [rdi + 0] (prev)
    enc.emit(&[0x48, 0x8B, 0x77, 0x08]); // mov rsi, [rdi + 8] (size)
    enc.emit(&[0x50]); // push rax (save prev across syscall)
    enc.emit_mov_eax_imm32(abi.sys_munmap);
    enc.emit_syscall();
    enc.emit(&[0x5F]); // pop rdi (prev)
    let rel = (loop_top as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, rel as i8 as u8]); // jmp loop_top
    let done = enc.len();
    let done_rel = (done as isize) - ((jz_done + 1) as isize);
    enc.code[jz_done] = done_rel as i8 as u8;
    enc.emit_ret();
}

/// Emit `__zev_vec_grow(rdi: vec_ptr)` — doubles Vec capacity (min 8) inside its owning region,
/// copies existing elements, and updates `data_ptr` and `cap` in place.
pub(super) fn emit_vec_grow_helper(enc: &mut Encoder) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 32]); // sub rsp, 32
    enc.emit(&[0x48, 0x89, 0x7D, 0xF8]); // [rbp - 8] = vec_ptr

    // new_cap = if old_cap == 0 { 8 } else { old_cap * 2 }
    enc.emit(&[0x48, 0x8B, 0x4F, 0x10]); // mov rcx, [rdi + 16] (old_cap)
    enc.emit(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    enc.emit(&[0x75, 0x07]); // jne +7
    enc.emit(&[0xB9, 8, 0, 0, 0]); // mov ecx, 8
    enc.emit(&[0xEB, 0x03]); // jmp +3 (skip shl rcx, 1)
    enc.emit(&[0x48, 0xD1, 0xE1]); // shl rcx, 1
    enc.emit(&[0x48, 0x89, 0x4D, 0xF0]); // [rbp - 16] = new_cap

    // need_bytes = new_cap * 8; call __zev_region_grow(vec.region_state_ptr, need_bytes)
    enc.emit(&[0x48, 0x8D, 0x34, 0xCD, 0, 0, 0, 0]); // lea rsi, [rcx * 8]
    enc.emit(&[0x48, 0x8B, 0x7F, 0x18]); // mov rdi, [rdi + 24] (region_state_ptr)
    enc.emit_call_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
    enc.emit(&[0x48, 0x89, 0x45, 0xE8]); // [rbp - 24] = new_data_ptr

    // Copy old_len qwords from old_data_ptr -> new_data_ptr
    enc.emit(&[0x4C, 0x8B, 0x45, 0xF8]); // mov r8, [rbp - 8] (vec_ptr)
    enc.emit(&[0x49, 0x8B, 0x30]); // mov rsi, [r8 + 0] (old_data_ptr)
    enc.emit(&[0x49, 0x8B, 0x48, 0x08]); // mov rcx, [r8 + 8] (old_len)
    enc.emit_mov_rr(Reg::Rdi, Reg::Rax); // rdi = new_data_ptr
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0x48, 0xA5]); // rep movsq

    // Update header: data_ptr, cap
    enc.emit(&[0x48, 0x8B, 0x45, 0xE8]); // mov rax, [rbp - 24]
    enc.emit(&[0x49, 0x89, 0x00]); // mov [r8 + 0], rax
    enc.emit(&[0x48, 0x8B, 0x4D, 0xF0]); // mov rcx, [rbp - 16]
    enc.emit(&[0x49, 0x89, 0x48, 0x10]); // mov [r8 + 16], rcx

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `__zev_sbuf_grow(rdi: buf_ptr, rsi: min_need_len)` — grows StrBuf capacity
/// (`max(max(old_cap * 2, 64), min_need_len)`) inside its owning region, copies existing
/// bytes, and updates `data_ptr` and `cap` in place.
pub(super) fn emit_sbuf_grow_helper(enc: &mut Encoder) {
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit(&[0x48, 0x83, 0xEC, 32]); // sub rsp, 32
    enc.emit(&[0x48, 0x89, 0x7D, 0xF8]); // [rbp - 8] = buf_ptr

    // new_cap = old_cap * 2; if new_cap < 64 { new_cap = 64 }; if new_cap < min_need_len { new_cap = min_need_len }
    enc.emit(&[0x48, 0x8B, 0x4F, 0x10]); // mov rcx, [rdi + 16] (old_cap)
    enc.emit(&[0x48, 0xD1, 0xE1]); // shl rcx, 1
    enc.emit_cmp_reg_imm32(Reg::Rcx, 64);
    enc.emit(&[0x73, 0x05]); // jae +5
    enc.emit(&[0xB9, 64, 0, 0, 0]); // mov ecx, 64
    enc.emit_cmp_rr(Reg::Rcx, Reg::Rsi);
    enc.emit(&[0x73, 0x03]); // jae +3
    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi); // mov rcx, rsi
    enc.emit(&[0x48, 0x89, 0x4D, 0xF0]); // [rbp - 16] = new_cap

    // need_bytes = (new_cap + 7) & !7; call __zev_region_grow(buf.region_state_ptr, need_bytes)
    enc.emit_mov_rr(Reg::Rsi, Reg::Rcx);
    enc.emit_add_reg_imm32(Reg::Rsi, 7);
    enc.emit(&[0x48, 0x83, 0xE6, 0xF8]); // and rsi, -8
    enc.emit(&[0x48, 0x8B, 0x7F, 0x18]); // mov rdi, [rdi + 24] (region_state_ptr)
    enc.emit_call_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
    enc.emit(&[0x48, 0x89, 0x45, 0xE8]); // [rbp - 24] = new_data_ptr

    // Copy old_len bytes from old_data_ptr -> new_data_ptr
    enc.emit(&[0x4C, 0x8B, 0x45, 0xF8]); // mov r8, [rbp - 8] (buf_ptr)
    enc.emit(&[0x49, 0x8B, 0x30]); // mov rsi, [r8 + 0] (old_data_ptr)
    enc.emit(&[0x49, 0x8B, 0x48, 0x08]); // mov rcx, [r8 + 8] (old_len)
    enc.emit_mov_rr(Reg::Rdi, Reg::Rax); // rdi = new_data_ptr
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb

    // Update header: data_ptr, cap
    enc.emit(&[0x48, 0x8B, 0x45, 0xE8]); // mov rax, [rbp - 24]
    enc.emit(&[0x49, 0x89, 0x00]); // mov [r8 + 0], rax
    enc.emit(&[0x48, 0x8B, 0x4D, 0xF0]); // mov rcx, [rbp - 16]
    enc.emit(&[0x49, 0x89, 0x48, 0x10]); // mov [r8 + 16], rcx

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}


/// Emit a NUL-terminated stack path syscall helper `(rdi: path_ptr, rsi: path_len) -> (rax: tag, rdx: val_or_errno)`.
/// Used for `sys_unlink` and `sys_mkdir` on POSIX x86-64.
pub(super) fn emit_path_syscall_helper(enc: &mut Encoder, abi: SysAbi, sysno: u32, mode: u32) {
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

/// Emit `stat(path)` helper `(rdi: path_ptr, rsi: path_len, rdx: is_dir) -> (rax: tag, rdx: val_or_errno)`.
/// Linux x86-64: syscall `4`, `st_mode` at offset 24 (`S_IFDIR = 0x4000`), `st_size` at offset 48.
pub(super) fn emit_stat_helper(enc: &mut Encoder, abi: SysAbi) {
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
pub(super) fn emit_readdir_helper(enc: &mut Encoder, abi: SysAbi) {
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
    enc.emit(&[0xEB, ((slen_lbl as isize) - ((enc.len() + 2) as isize)) as u8]);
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

/// Emit `sys_spawn(cmd)` helper `(rdi: cmd_ptr, rsi: cmd_len) -> (rax: tag, rdx: exit_code_or_errno)`.
/// Linux x86-64: runs `/bin/sh -c <cmd>` via `fork(57)` + `execve(59)` + `wait4(61)`.
pub(super) fn emit_spawn_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // Err(ENOSYS=38)
        enc.emit(&[0xBA, 38, 0, 0, 0]);
        enc.emit_ret();
        return;
    }
    enc.emit_push_rbp();
    enc.emit_mov_rbp_rsp();
    enc.emit_sub_rsp_imm32(4192);

    enc.emit_cmp_reg_imm32(Reg::Rsi, 4096);
    enc.emit_jae_fixup(FixupTarget::Trap);

    // Copy cmd string to [rsp] and NUL-terminate
    enc.emit_mov_rr(Reg::Rcx, Reg::Rsi);
    enc.emit_mov_rr(Reg::Rsi, Reg::Rdi);
    enc.emit(&[0x48, 0x89, 0xE7]); // mov rdi, rsp
    enc.emit(&[0xFC]); // cld
    enc.emit(&[0xF3, 0xA4]); // rep movsb
    enc.emit(&[0xC6, 0x07, 0x00]); // mov byte [rdi], 0

    // Write "/bin/sh\0" at [rsp + 4096]
    enc.emit_mov_r_imm64(Reg::Rax, 0x0068_732F_6E69_622F_i64);
    enc.emit(&[0x48, 0x89, 0x84, 0x24, 0x00, 0x10, 0x00, 0x00]); // mov [rsp+4096], rax
    // Write "-c\0" at [rsp + 4104]
    enc.emit_mov_r_imm64(Reg::Rax, 0x0000_0000_0000_632D_i64);
    enc.emit(&[0x48, 0x89, 0x84, 0x24, 0x08, 0x10, 0x00, 0x00]); // mov [rsp+4104], rax
    // argv at [rsp + 4112]: { "/bin/sh", "-c", cmd, NULL }
    enc.emit(&[0x48, 0x8D, 0x84, 0x24, 0x00, 0x10, 0x00, 0x00]); // lea rax, [rsp+4096]
    enc.emit(&[0x48, 0x89, 0x84, 0x24, 0x10, 0x10, 0x00, 0x00]); // mov [rsp+4112], rax
    enc.emit(&[0x48, 0x8D, 0x84, 0x24, 0x08, 0x10, 0x00, 0x00]); // lea rax, [rsp+4104]
    enc.emit(&[0x48, 0x89, 0x84, 0x24, 0x18, 0x10, 0x00, 0x00]); // mov [rsp+4120], rax
    enc.emit(&[0x48, 0x89, 0xA4, 0x24, 0x20, 0x10, 0x00, 0x00]); // mov [rsp+4128], rsp
    enc.emit(&[0x48, 0xC7, 0x84, 0x24, 0x28, 0x10, 0x00, 0x00, 0, 0, 0, 0]); // mov qword [rsp+4136], 0
    // envp at [rsp + 4144]: { NULL }
    enc.emit(&[0x48, 0xC7, 0x84, 0x24, 0x30, 0x10, 0x00, 0x00, 0, 0, 0, 0]); // mov qword [rsp+4144], 0

    // pid = fork() (SYS_fork = 57)
    enc.emit_mov_eax_imm32(57);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    let jl_fork_err = enc.len();
    enc.emit(&[0x0F, 0x8C, 0, 0, 0, 0]); // jl .err
    let jz_child = enc.len();
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]); // je .child

    // .parent: wait4(pid=rax, status=&[rsp+4152], options=0, rusage=NULL) (SYS_wait4 = 61)
    enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
    enc.emit(&[0x48, 0x8D, 0xB4, 0x24, 0x38, 0x10, 0x00, 0x00]); // lea rsi, [rsp+4152]
    enc.emit(&[0x31, 0xD2]); // xor edx, edx
    enc.emit(&[0x45, 0x31, 0xD2]); // xor r10d, r10d
    enc.emit_mov_eax_imm32(61);
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    let jl_wait_err = enc.len();
    enc.emit(&[0x0F, 0x8C, 0, 0, 0, 0]); // jl .err

    // Decode wait status: if (status & 0x7F) == 0 -> (status >> 8) & 0xFF else 128 + (status & 0x7F)
    enc.emit(&[0x8B, 0x84, 0x24, 0x38, 0x10, 0x00, 0x00]); // mov eax, [rsp+4152]
    enc.emit(&[0x89, 0xC2]); // mov edx, eax
    enc.emit(&[0x83, 0xE2, 0x7F]); // and edx, 0x7F
    let jz_normal = enc.len();
    enc.emit(&[0x74, 0x00]); // je .normal
    // .signal: rdx = 128 + sig
    enc.emit(&[0x81, 0xC2, 0x80, 0x00, 0x00, 0x00]); // add edx, 128
    let jmp_ok = enc.len();
    enc.emit(&[0xEB, 0x00]); // jmp .ok
    // .normal:
    let normal_lbl = enc.len();
    enc.emit(&[0x89, 0xC2]); // mov edx, eax
    enc.emit(&[0xC1, 0xEA, 8]); // shr edx, 8
    enc.emit(&[0x81, 0xE2, 0xFF, 0x00, 0x00, 0x00]); // and edx, 0xFF
    // .ok:
    let ok_lbl = enc.len();
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
    let jmp_done = enc.len();
    enc.emit(&[0xE9, 0, 0, 0, 0]); // jmp .done

    // .child: execve("/bin/sh", argv, envp) (SYS_execve = 59)
    // Inherit parent process envp saved at BSS_VADDR + 16 by `_start`.
    let child_lbl = enc.len();
    enc.emit(&[0x48, 0x8D, 0xBC, 0x24, 0x00, 0x10, 0x00, 0x00]); // lea rdi, [rsp+4096]
    enc.emit(&[0x48, 0x8D, 0xB4, 0x24, 0x10, 0x10, 0x00, 0x00]); // lea rsi, [rsp+4112]
    enc.emit_mov_r_imm64(Reg::Rdx, (super::BSS_VADDR + 16) as i64);
    enc.emit(&[0x48, 0x8B, 0x12]); // mov rdx, [rdx]
    enc.emit_mov_eax_imm32(59);
    enc.emit_syscall();
    // execve failed -> exit(127)
    enc.emit(&[0xBF, 127, 0, 0, 0]); // mov edi, 127
    enc.emit_mov_eax_imm32(60);
    enc.emit_syscall();

    // .err:
    let err_lbl = enc.len();
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)

    // .done:
    let done_lbl = enc.len();
    let patch_rel32 = |enc: &mut Encoder, pos: usize, target: usize| {
        let rel = (target as isize - (pos + 4) as isize) as i32;
        enc.code[pos..pos + 4].copy_from_slice(&rel.to_le_bytes());
    };
    patch_rel32(enc, jl_fork_err + 2, err_lbl);
    patch_rel32(enc, jz_child + 2, child_lbl);
    patch_rel32(enc, jl_wait_err + 2, err_lbl);
    patch_rel32(enc, jmp_done + 1, done_lbl);
    enc.code[jz_normal + 1] = ((normal_lbl as isize) - ((jz_normal + 2) as isize)) as u8;
    enc.code[jmp_ok + 1] = ((ok_lbl as isize) - ((jmp_ok + 2) as isize)) as u8;

    enc.emit_mov_rsp_rbp();
    enc.emit_pop_rbp();
    enc.emit_ret();
}

/// Emit `sys_env_get(key)` helper `(rdi: key_ptr, rsi: key_len) -> (rax: tag, rdx: val_ptr, rcx: val_len)`.
/// Scans `envp` saved at `BSS_VADDR + 16` by `_start`. Zero allocation, zero libc, zero syscall.
pub(super) fn emit_env_get_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // None: rax=0, rdx=0, rcx=0
        enc.emit(&[0x31, 0xD2]);
        enc.emit(&[0x31, 0xC9]);
        enc.emit_ret();
        return;
    }
    // rdi = key_ptr, rsi = key_len, r8 = envp_ptr, r9 = cur_entry, r10 = idx
    enc.emit_mov_r_imm64(Reg::R8, (super::BSS_VADDR + 16) as i64);
    enc.emit(&[0x4D, 0x8B, 0x00]); // mov r8, [r8] (envp)
    enc.emit(&[0x4D, 0x85, 0xC0]); // test r8, r8
    let jz_none1 = enc.len();
    enc.emit(&[0x74, 0x00]); // je .none

    // .entry_loop:
    let entry_lbl = enc.len();
    enc.emit(&[0x4D, 0x8B, 0x08]); // mov r9, [r8]
    enc.emit(&[0x4D, 0x85, 0xC9]); // test r9, r9
    let jz_none2 = enc.len();
    enc.emit(&[0x74, 0x00]); // je .none
    enc.emit(&[0x49, 0x83, 0xC0, 0x08]); // add r8, 8

    // Compare key_len bytes: r9[0..rsi] == rdi[0..rsi]
    enc.emit(&[0x45, 0x31, 0xD2]); // xor r10d, r10d (idx = 0)
    let cmp_lbl = enc.len();
    enc.emit(&[0x49, 0x39, 0xF2]); // cmp r10, rsi
    let jge_eq_check = enc.len();
    enc.emit(&[0x7D, 0x00]); // jge .eq_check
    enc.emit(&[0x43, 0x0F, 0xB6, 0x04, 0x11]); // movzx eax, byte [r9 + r10]
    enc.emit(&[0x84, 0xC0]); // test al, al
    let jz_next1 = enc.len();
    enc.emit(&[0x74, 0x00]); // je .entry_loop
    enc.emit(&[0x42, 0x0F, 0xB6, 0x0C, 0x17]); // movzx ecx, byte [rdi + r10]
    enc.emit(&[0x38, 0xC8]); // cmp al, cl
    let jne_next2 = enc.len();
    enc.emit(&[0x75, 0x00]); // jne .entry_loop
    enc.emit(&[0x49, 0xFF, 0xC2]); // inc r10
    enc.emit(&[0xEB, ((cmp_lbl as isize) - ((enc.len() + 2) as isize)) as u8]);

    // .eq_check: r9[rsi] must be '=' (0x3D)
    let eq_lbl = enc.len();
    enc.emit(&[0x41, 0x80, 0x3C, 0x31, 0x3D]); // cmp byte [r9 + rsi], '='
    let jne_next3 = enc.len();
    enc.emit(&[0x75, 0x00]); // jne .entry_loop

    // Match! val_ptr = r9 + rsi + 1; compute strlen -> rcx
    enc.emit(&[0x49, 0x8D, 0x54, 0x31, 0x01]); // lea rdx, [r9 + rsi + 1] (REX.WB, index=rsi)
    enc.emit(&[0x31, 0xC9]); // xor ecx, ecx
    let slen_lbl = enc.len();
    enc.emit(&[0x80, 0x3C, 0x0A, 0x00]); // cmp byte [rdx + rcx], 0
    let je_found = enc.len();
    enc.emit(&[0x74, 0x00]); // je .found
    enc.emit(&[0x48, 0xFF, 0xC1]); // inc rcx
    enc.emit(&[0xEB, ((slen_lbl as isize) - ((enc.len() + 2) as isize)) as u8]);

    // .found: rax = 1, rdx = val_ptr, rcx = val_len
    let found_lbl = enc.len();
    enc.emit_mov_eax_imm32(1);
    enc.emit_ret();

    // .none: rax = 0, rdx = 0, rcx = 0
    let none_lbl = enc.len();
    enc.emit(&[0x31, 0xC0]);
    enc.emit(&[0x31, 0xD2]);
    enc.emit(&[0x31, 0xC9]);
    enc.emit_ret();

    enc.code[jz_none1 + 1] = ((none_lbl as isize) - ((jz_none1 + 2) as isize)) as u8;
    enc.code[jz_none2 + 1] = ((none_lbl as isize) - ((jz_none2 + 2) as isize)) as u8;
    enc.code[jge_eq_check + 1] = ((eq_lbl as isize) - ((jge_eq_check + 2) as isize)) as u8;
    enc.code[jz_next1 + 1] = ((entry_lbl as isize) - ((jz_next1 + 2) as isize)) as u8;
    enc.code[jne_next2 + 1] = ((entry_lbl as isize) - ((jne_next2 + 2) as isize)) as u8;
    enc.code[jne_next3 + 1] = ((entry_lbl as isize) - ((jne_next3 + 2) as isize)) as u8;
    enc.code[je_found + 1] = ((found_lbl as isize) - ((je_found + 2) as isize)) as u8;
}
