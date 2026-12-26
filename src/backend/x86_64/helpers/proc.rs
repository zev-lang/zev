use crate::format::pe;
use crate::Target;

use super::super::encoder::{Encoder, Reg};
use super::super::{BSS_VADDR, FixupTarget, SysAbi};

/// Emit `__zev_win_init_args()` for Windows PE32+ executables.
/// Calls `kernel32!GetCommandLineA`, splits unquoted spaces/tabs (supporting `"..."`),
/// and writes `(argc, argv)` into the PE `.bss` page using the same layout as Linux/macOS.
pub(in crate::backend::x86_64) fn emit_win_init_args_helper(enc: &mut Encoder) {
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

/// Emit `sys_spawn(cmd)` helper `(rdi: cmd_ptr, rsi: cmd_len) -> (rax: tag, rdx: exit_code_or_errno)`.
/// Linux x86-64: runs `/bin/sh -c <cmd>` via `fork(57)` + `execve(59)` + `wait4(61)`.
pub(in crate::backend::x86_64) fn emit_spawn_helper(enc: &mut Encoder, abi: SysAbi) {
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
    enc.emit_mov_r_imm64(Reg::Rdx, (BSS_VADDR + 16) as i64);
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
pub(in crate::backend::x86_64) fn emit_env_get_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // None: rax=0, rdx=0, rcx=0
        enc.emit(&[0x31, 0xD2]);
        enc.emit(&[0x31, 0xC9]);
        enc.emit_ret();
        return;
    }
    // rdi = key_ptr, rsi = key_len, r8 = envp_ptr, r9 = cur_entry, r10 = idx
    enc.emit_mov_r_imm64(Reg::R8, (BSS_VADDR + 16) as i64);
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
