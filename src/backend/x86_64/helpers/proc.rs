use crate::Target;
use crate::format::pe;

use super::super::encoder::{Encoder, Reg};
use super::super::{BSS_VADDR, Fixup, FixupTarget, SysAbi};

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
    emit_env_get_helper_inner(enc, abi, false);
}

/// Object-mode `__zev_env_get`: reads libc's global `environ` via `R_X86_64_GOTPCREL`
/// so `extern "C"` binaries linked with `crt1.o` do real environment lookups.
pub(in crate::backend::x86_64) fn emit_env_get_helper_object(enc: &mut Encoder, abi: SysAbi) {
    emit_env_get_helper_inner(enc, abi, true);
}

fn emit_env_get_helper_inner(enc: &mut Encoder, abi: SysAbi, use_environ_got: bool) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // None: rax=0, rdx=0, rcx=0
        enc.emit(&[0x31, 0xD2]);
        enc.emit(&[0x31, 0xC9]);
        enc.emit_ret();
        return;
    }
    // rdi = key_ptr, rsi = key_len, r8 = envp_ptr, r9 = cur_entry, r10 = idx
    if use_environ_got {
        // mov r8, [rip + GOT(environ)]  -> char ***
        enc.emit(&[0x4C, 0x8B, 0x05]);
        enc.fixups.push(Fixup {
            patch_offset: enc.len(),
            is_abs64: false,
            target: FixupTarget::GotPcrel("environ".to_string()),
        });
        enc.emit_i32(0);
        enc.emit(&[0x4D, 0x85, 0xC0]); // test r8, r8
        // Note: if GOT slot itself were null, guard before dereferencing
        enc.emit(&[0x74, 0x03]); // je +3 (skip mov r8, [r8]; will fall into next test r8, r8)
        enc.emit(&[0x4D, 0x8B, 0x00]); // mov r8, [r8] (char **environ)
    } else {
        enc.emit_mov_r_imm64(Reg::R8, (BSS_VADDR + 16) as i64);
        enc.emit(&[0x4D, 0x8B, 0x00]); // mov r8, [r8] (envp)
    }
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
    enc.emit(&[
        0xEB,
        ((cmp_lbl as isize) - ((enc.len() + 2) as isize)) as u8,
    ]);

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
    enc.emit(&[
        0xEB,
        ((slen_lbl as isize) - ((enc.len() + 2) as isize)) as u8,
    ]);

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

const THREAD_STACK_BYTES: i32 = 1024 * 1024; // 1 MiB per spawned OS thread
const CLONE_THREAD_FLAGS: u32 = 0x003D_0F00; // VM|FS|FILES|SIGHAND|THREAD|SYSVSEM|PARENT_SETTID|CHILD_CLEARTID

/// Emit `__zev_thread_spawn(rdi: entry_fn, rsi: arg) -> (rax: tag, rdx: handle_or_errno)`.
/// Linux x86-64 uses raw `mmap` + `clone` + `SYS_exit` (zero libc/pthread).
pub(in crate::backend::x86_64) fn emit_thread_spawn_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
        enc.emit(&[0xBA, 38, 0, 0, 0]); // ENOSYS = 38
        enc.emit_ret();
        return;
    }

    // Save entry_fn (rdi) and arg (rsi) in r12/r13 across mmap.
    enc.emit(&[0x41, 0x54]); // push r12
    enc.emit(&[0x41, 0x55]); // push r13
    enc.emit(&[0x49, 0x89, 0xFC]); // mov r12, rdi (entry_fn)
    enc.emit(&[0x49, 0x89, 0xF5]); // mov r13, rsi (arg)

    // mmap(NULL, 1 MiB, PROT_READ|PROT_WRITE=3, MAP_PRIVATE|MAP_ANON=0x22, -1, 0)
    enc.emit_xor_edi_edi();
    enc.emit_mov_esi_imm32(THREAD_STACK_BYTES as u32);
    enc.emit_mov_edx_imm32(3); // PROT_READ | PROT_WRITE
    enc.emit_mov_r10d_imm32(0x22); // MAP_PRIVATE | MAP_ANONYMOUS
    enc.emit_mov_r8_imm64(-1);
    enc.emit_xor_r9d_r9d();
    enc.emit_mov_eax_imm32(9); // SYS_mmap
    enc.emit_syscall();
    enc.emit_test_rax_rax();
    enc.emit(&[0x79, 0x00]); // jns .mmap_ok
    let jns_ok = enc.len() - 1;
    // mmap failed -> Err(-rax)
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // tag = 0
    enc.emit(&[0x41, 0x5D]); // pop r13
    enc.emit(&[0x41, 0x5C]); // pop r12
    enc.emit_ret();

    // .mmap_ok: ctrl = rax + 1 MiB - 64 (16-byte aligned)
    let mmap_ok = enc.len();
    enc.code[jns_ok] = ((mmap_ok as isize) - ((jns_ok + 1) as isize)) as u8;
    enc.emit_mov_rr(Reg::Rcx, Reg::Rax); // rcx = stack_base
    enc.emit_add_reg_imm32(Reg::Rax, THREAD_STACK_BYTES - 64); // rax = ctrl
    // [ctrl + 0]  = stack_base
    // [ctrl + 8]  = ctid = 1 (kernel writes TID via PARENT_SETTID, clears to 0 on exit via CHILD_CLEARTID)
    // [ctrl + 16] = result = 0
    // [ctrl + 24] = entry_fn
    // [ctrl + 32] = arg
    enc.emit(&[0x48, 0x89, 0x08]); // mov [rax], rcx
    enc.emit(&[0x48, 0xC7, 0x40, 0x08, 1, 0, 0, 0]); // mov qword ptr [rax+8], 1
    enc.emit(&[0x48, 0xC7, 0x40, 0x10, 0, 0, 0, 0]); // mov qword ptr [rax+16], 0
    enc.emit(&[0x4C, 0x89, 0x60, 0x18]); // mov [rax+24], r12
    enc.emit(&[0x4C, 0x89, 0x68, 0x20]); // mov [rax+32], r13

    // clone(flags, child_stack=ctrl, ptid=ctrl+8, ctid=ctrl+8, tls=0)
    enc.emit_mov_rr(Reg::Rsi, Reg::Rax); // rsi = child_stack = ctrl
    enc.emit(&[0x4C, 0x8D, 0x50, 0x08]); // lea r10, [rax+8] (ctid)
    enc.emit(&[0x48, 0x8D, 0x50, 0x08]); // lea rdx, [rax+8] (ptid)
    enc.emit_mov_edi_imm32(CLONE_THREAD_FLAGS);
    enc.emit(&[0x45, 0x31, 0xC0]); // xor r8d, r8d (tls = 0)
    enc.emit_mov_eax_imm32(56); // SYS_clone
    enc.emit_syscall();

    // Check result: < 0 error, == 0 child, > 0 parent
    enc.emit_test_rax_rax();
    enc.emit(&[0x74, 0x00]); // je .child
    let je_child = enc.len() - 1;
    enc.emit(&[0x78, 0x00]); // js .clone_err
    let js_err = enc.len() - 1;

    // .parent: rsi still holds ctrl! Return Ok(ctrl)
    enc.emit_mov_rr(Reg::Rdx, Reg::Rsi);
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
    enc.emit(&[0x41, 0x5D]); // pop r13
    enc.emit(&[0x41, 0x5C]); // pop r12
    enc.emit_ret();

    // .clone_err: munmap(stack_base, 1 MiB) and return Err(-errno)
    let err_lbl = enc.len();
    enc.code[js_err] = ((err_lbl as isize) - ((js_err + 1) as isize)) as u8;
    enc.emit_neg_rax();
    enc.emit(&[0x49, 0x89, 0xC4]); // mov r12, rax (save errno)
    enc.emit(&[0x48, 0x8B, 0x3E]); // mov rdi, [rsi] (stack_base)
    enc.emit_mov_esi_imm32(THREAD_STACK_BYTES as u32);
    enc.emit_mov_eax_imm32(11); // SYS_munmap
    enc.emit_syscall();
    enc.emit(&[0x4C, 0x89, 0xE2]); // mov rdx, r12
    enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
    enc.emit(&[0x41, 0x5D]); // pop r13
    enc.emit(&[0x41, 0x5C]); // pop r12
    enc.emit_ret();

    // .child: running on new 16-byte aligned stack rsp = ctrl!
    let child_lbl = enc.len();
    enc.code[je_child] = ((child_lbl as isize) - ((je_child + 1) as isize)) as u8;
    enc.emit(&[0x31, 0xED]); // xor ebp, ebp (clean frame)
    enc.emit(&[0x48, 0x8B, 0x44, 0x24, 0x18]); // mov rax, [rsp+24] (entry_fn)
    enc.emit(&[0x48, 0x8B, 0x7C, 0x24, 0x20]); // mov rdi, [rsp+32] (arg)
    enc.emit(&[0xFF, 0xD0]); // call rax
    enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x10]); // mov [rsp+16], rax (ctrl.result)
    enc.emit_xor_edi_edi();
    enc.emit_mov_eax_imm32(60); // SYS_exit (thread-only exit; triggers CLONE_CHILD_CLEARTID futex wake!)
    enc.emit_syscall();
}

/// Emit `__zev_thread_join(rdi: handle) -> (rax: tag, rdx: result_or_errno)`.
pub(in crate::backend::x86_64) fn emit_thread_join_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]); // tag = 0 (Err)
        enc.emit(&[0xBA, 38, 0, 0, 0]); // ENOSYS = 38
        enc.emit_ret();
        return;
    }

    // Reject null handle -> Err(EINVAL=22)
    enc.emit(&[0x48, 0x85, 0xFF]); // test rdi, rdi
    enc.emit(&[0x75, 0x00]); // jne .non_null
    let jne_nn = enc.len() - 1;
    enc.emit(&[0x31, 0xC0]);
    enc.emit_mov_edx_imm32(22);
    enc.emit_ret();

    let nn_lbl = enc.len();
    enc.code[jne_nn] = ((nn_lbl as isize) - ((jne_nn + 1) as isize)) as u8;
    enc.emit(&[0x41, 0x54]); // push r12
    enc.emit(&[0x49, 0x89, 0xFC]); // mov r12, rdi (save ctrl handle)

    // .wait_loop: while dword ptr [r12 + 8] != 0 -> futex(r12+8, FUTEX_WAIT=0, val, NULL)
    let wait_loop = enc.len();
    enc.emit(&[0x41, 0x8B, 0x54, 0x24, 0x08]); // mov edx, [r12+8]
    enc.emit(&[0x85, 0xD2]); // test edx, edx
    enc.emit(&[0x74, 0x00]); // je .done_wait
    let je_done = enc.len() - 1;
    enc.emit(&[0x49, 0x8D, 0x7C, 0x24, 0x08]); // lea rdi, [r12+8]
    enc.emit_xor_esi_esi(); // FUTEX_WAIT = 0
    enc.emit(&[0x45, 0x31, 0xD2]); // xor r10d, r10d (timeout = NULL)
    enc.emit(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
    enc.emit(&[0x45, 0x31, 0xC9]); // xor r9d, r9d
    enc.emit_mov_eax_imm32(202); // SYS_futex
    enc.emit_syscall();
    // Retry on 0, -EAGAIN (-11), -EINTR (-4)
    enc.emit_test_rax_rax();
    enc.emit(&[
        0x74,
        ((wait_loop as isize) - ((enc.len() + 2) as isize)) as i8 as u8,
    ]); // je .wait_loop
    enc.emit(&[0x48, 0x83, 0xF8, 0xF5]); // cmp rax, -11 (EAGAIN)
    enc.emit(&[
        0x74,
        ((wait_loop as isize) - ((enc.len() + 2) as isize)) as i8 as u8,
    ]); // je .wait_loop
    enc.emit(&[0x48, 0x83, 0xF8, 0xFC]); // cmp rax, -4 (EINTR)
    enc.emit(&[
        0x74,
        ((wait_loop as isize) - ((enc.len() + 2) as isize)) as i8 as u8,
    ]); // je .wait_loop
    // Unexpected futex error -> Err(-rax)
    enc.emit_neg_rax();
    enc.emit_mov_rr(Reg::Rdx, Reg::Rax);
    enc.emit(&[0x31, 0xC0]); // tag = 0
    enc.emit(&[0x41, 0x5C]); // pop r12
    enc.emit_ret();

    // .done_wait: read result and stack_base, munmap stack, return Ok(result)
    let done_lbl = enc.len();
    enc.code[je_done] = ((done_lbl as isize) - ((je_done + 1) as isize)) as u8;
    enc.emit(&[0x49, 0x8B, 0x7C, 0x24, 0x00]); // mov rdi, [r12] (stack_base)
    enc.emit(&[0x4D, 0x8B, 0x64, 0x24, 0x10]); // mov r12, [r12+16] (save result)
    enc.emit_mov_esi_imm32(THREAD_STACK_BYTES as u32);
    enc.emit_mov_eax_imm32(11); // SYS_munmap
    enc.emit_syscall();
    enc.emit(&[0x4C, 0x89, 0xE2]); // mov rdx, r12 (result)
    enc.emit_mov_eax_imm32(1); // tag = 1 (Ok)
    enc.emit(&[0x41, 0x5C]); // pop r12
    enc.emit_ret();
}

/// Emit async-signal-safe SIGINT/SIGTERM stop handler (`__zev_bss[64] = 1`).
pub(in crate::backend::x86_64) fn emit_sig_stop_handler_helper(enc: &mut Encoder) {
    enc.emit_mov_reg_pe_bss_fixup(Reg::Rax);
    enc.emit(&[0x48, 0xC7, 0x40, 0x40, 1, 0, 0, 0]); // mov qword ptr [rax + 64], 1
    enc.emit_ret();
}

/// Emit Linux x86-64 `SA_RESTORER` trampoline calling `rt_sigreturn` (syscall 15).
pub(in crate::backend::x86_64) fn emit_sig_restorer_helper(enc: &mut Encoder) {
    enc.emit_mov_eax_imm32(15); // SYS_rt_sigreturn
    enc.emit_syscall();
}

/// Emit `__zev_vdso_clock_gettime(edi: clk_id, rsi: *timespec) -> eax` for Linux x86-64.
/// Lazily resolves `__vdso_clock_gettime` from `AT_SYSINFO_EHDR` (auxv) via `envp` saved at
/// `BSS_VADDR + 0x10`, caches it at `BSS_VADDR + 0x80`, and falls back to `SYS_clock_gettime (228)`.
pub(in crate::backend::x86_64) fn emit_vdso_clock_gettime_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.target != Target::LinuxX86_64 {
        enc.emit(&[0x31, 0xC0]);
        enc.emit_ret();
        return;
    }

    // Fast path: check cached fn pointer at [__zev_bss + 0x80]
    enc.emit_mov_reg_pe_bss_fixup(Reg::Rax);
    enc.emit(&[0x48, 0x8B, 0x80, 0x80, 0x00, 0x00, 0x00]); // mov rax, [rax + 0x80]
    enc.emit(&[0x48, 0x85, 0xC0]); // test rax, rax
    enc.emit(&[0x7E, 0x00]); // jle .not_cached
    let jle_nc = enc.len() - 1;
    enc.emit(&[0xFF, 0xE0]); // jmp rax (tail call into kernel vDSO)

    // .not_cached: if rax < 0 (-1), jump straight to syscall fallback
    let nc_lbl = enc.len();
    enc.code[jle_nc] = ((nc_lbl as isize) - ((jle_nc + 1) as isize)) as u8;
    enc.emit(&[0x48, 0x85, 0xC0]); // test rax, rax
    enc.emit(&[0x0F, 0x88, 0, 0, 0, 0]); // js .syscall_fb (rel32)
    let js_fb_patch = enc.len() - 4;

    // Save callee-saved + args + 32 bytes scratch (16-byte aligned)
    enc.emit(&[0x55]); // push rbp
    enc.emit(&[0x48, 0x89, 0xE5]); // mov rbp, rsp
    enc.emit(&[0x48, 0x83, 0xE4, 0xF0]); // and rsp, -16
    enc.emit(&[0x53]); // push rbx
    enc.emit(&[0x41, 0x54]); // push r12
    enc.emit(&[0x41, 0x55]); // push r13
    enc.emit(&[0x41, 0x56]); // push r14
    enc.emit(&[0x41, 0x57]); // push r15
    enc.emit(&[0x57]); // push rdi (clk_id)
    enc.emit(&[0x56]); // push rsi (timespec*)
    enc.emit(&[0x48, 0x83, 0xEC, 0x20]); // sub rsp, 32 ([rsp+0]=strtab, [rsp+8]=symtab, [rsp+16]=nchain)
    enc.emit(&[0x48, 0xC7, 0x04, 0x24, 0, 0, 0, 0]);
    enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x08, 0, 0, 0, 0]);
    enc.emit(&[0x48, 0xC7, 0x44, 0x24, 0x10, 32, 0, 0, 0]);

    // r8 = envp ([__zev_bss + 0x10])
    enc.emit_mov_reg_pe_bss_fixup(Reg::Rax);
    enc.emit(&[0x4C, 0x8B, 0x40, 0x10]); // mov r8, [rax + 0x10]
    enc.emit(&[0x4D, 0x85, 0xC0]); // test r8, r8
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]); // je .fail
    let mut fail_patches: Vec<usize> = vec![enc.len() - 4];

    // Skip envp entries until NULL
    let env_loop = enc.len();
    enc.emit(&[0x49, 0x8B, 0x00]); // mov rax, [r8]
    enc.emit(&[0x49, 0x83, 0xC0, 0x08]); // add r8, 8
    enc.emit(&[0x48, 0x85, 0xC0]); // test rax, rax
    let jnz_rel = (env_loop as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0x75, jnz_rel as u8]);

    // Walk auxv for AT_SYSINFO_EHDR (33)
    let aux_loop = enc.len();
    enc.emit(&[0x49, 0x8B, 0x00]); // mov rax, [r8]
    enc.emit(&[0x48, 0x85, 0xC0]); // test rax, rax
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]); // je .fail
    fail_patches.push(enc.len() - 4);
    enc.emit(&[0x48, 0x83, 0xF8, 33]); // cmp rax, 33
    enc.emit(&[0x74, 0x00]); // je .found_ehdr
    let je_ehdr = enc.len() - 1;
    enc.emit(&[0x49, 0x83, 0xC0, 0x10]); // add r8, 16
    let jmp_aux = (aux_loop as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_aux as u8]);

    let ehdr_lbl = enc.len();
    enc.code[je_ehdr] = ((ehdr_lbl as isize) - ((je_ehdr + 1) as isize)) as u8;
    enc.emit(&[0x4D, 0x8B, 0x60, 0x08]); // mov r12, [r8 + 8] (ehdr)
    enc.emit(&[0x4D, 0x85, 0xE4]); // test r12, r12
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]); // je .fail
    fail_patches.push(enc.len() - 4);
    enc.emit(&[0x41, 0x81, 0x3C, 0x24, 0x7F, 0x45, 0x4C, 0x46]); // cmp dword [r12], "\x7fELF"
    enc.emit(&[0x0F, 0x85, 0, 0, 0, 0]); // jne .fail
    fail_patches.push(enc.len() - 4);

    // Parse program headers
    enc.emit(&[0x4D, 0x8B, 0x6C, 0x24, 0x20]); // mov r13, [r12 + 0x20] (e_phoff)
    enc.emit(&[0x4D, 0x01, 0xE5]); // add r13, r12
    enc.emit(&[0x41, 0x0F, 0xB7, 0x54, 0x24, 0x36]); // movzx edx, word [r12 + 0x36]
    enc.emit(&[0x41, 0x0F, 0xB7, 0x4C, 0x24, 0x38]); // movzx ecx, word [r12 + 0x38]
    enc.emit(&[0x31, 0xDB]); // has_load = 0
    enc.emit(&[0x45, 0x31, 0xF6]); // load_bias = 0
    enc.emit(&[0x45, 0x31, 0xFF]); // dyn = 0

    let ph_loop = enc.len();
    enc.emit(&[0x85, 0xC9]); // test ecx, ecx
    enc.emit(&[0x74, 0x00]); // je .ph_done
    let je_ph_done = enc.len() - 1;
    enc.emit(&[0x41, 0x8B, 0x45, 0x00]); // mov eax, [r13] (p_type)
    enc.emit(&[0x83, 0xF8, 0x01]); // cmp eax, PT_LOAD (1)
    enc.emit(&[0x75, 0x00]); // jne .chk_dyn
    let jne_cd = enc.len() - 1;
    enc.emit(&[0x85, 0xDB]); // test ebx, ebx
    enc.emit(&[0x75, 0x00]); // jne .ph_next
    let jne_pn1 = enc.len() - 1;
    enc.emit(&[0x4D, 0x89, 0xE6]); // mov r14, r12
    enc.emit(&[0x4D, 0x2B, 0x75, 0x10]); // sub r14, [r13 + 0x10] (ehdr - p_vaddr)
    enc.emit(&[0xBB, 0x01, 0x00, 0x00, 0x00]); // mov ebx, 1
    enc.emit(&[0xEB, 0x00]); // jmp .ph_next
    let jmp_pn = enc.len() - 1;

    let cd_lbl = enc.len();
    enc.code[jne_cd] = ((cd_lbl as isize) - ((jne_cd + 1) as isize)) as u8;
    enc.emit(&[0x83, 0xF8, 0x02]); // cmp eax, PT_DYNAMIC (2)
    enc.emit(&[0x75, 0x00]); // jne .ph_next
    let jne_pn2 = enc.len() - 1;
    enc.emit(&[0x4D, 0x8B, 0x7D, 0x08]); // mov r15, [r13 + 0x08] (p_offset)
    enc.emit(&[0x4D, 0x01, 0xE7]); // add r15, r12

    let pn_lbl = enc.len();
    enc.code[jne_pn1] = ((pn_lbl as isize) - ((jne_pn1 + 1) as isize)) as u8;
    enc.code[jmp_pn] = ((pn_lbl as isize) - ((jmp_pn + 1) as isize)) as u8;
    enc.code[jne_pn2] = ((pn_lbl as isize) - ((jne_pn2 + 1) as isize)) as u8;
    enc.emit(&[0x49, 0x01, 0xD5]); // add r13, rdx
    enc.emit(&[0xFF, 0xC9]); // dec ecx
    let jmp_ph = (ph_loop as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_ph as u8]);

    let ph_done = enc.len();
    enc.code[je_ph_done] = ((ph_done as isize) - ((je_ph_done + 1) as isize)) as u8;
    enc.emit(&[0x85, 0xDB]);
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]);
    fail_patches.push(enc.len() - 4);
    enc.emit(&[0x4D, 0x85, 0xFF]);
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]);
    fail_patches.push(enc.len() - 4);

    // Walk Elf64_Dyn entries at r15
    let dyn_loop = enc.len();
    enc.emit(&[0x49, 0x8B, 0x07]); // mov rax, [r15] (d_tag)
    enc.emit(&[0x48, 0x85, 0xC0]); // test rax, rax
    enc.emit(&[0x74, 0x00]); // je .dyn_done
    let je_dd = enc.len() - 1;
    enc.emit(&[0x49, 0x8B, 0x4F, 0x08]); // mov rcx, [r15 + 8] (d_val)
    enc.emit(&[0x4C, 0x01, 0xF1]); // add rcx, r14 (load_bias)
    enc.emit(&[0x48, 0x83, 0xF8, 0x05]); // DT_STRTAB (5)
    enc.emit(&[0x75, 0x00]);
    let jne_d5 = enc.len() - 1;
    enc.emit(&[0x48, 0x89, 0x0C, 0x24]); // mov [rsp+0], rcx
    enc.emit(&[0xEB, 0x00]);
    let jmp_dn1 = enc.len() - 1;
    let d6_lbl = enc.len();
    enc.code[jne_d5] = ((d6_lbl as isize) - ((jne_d5 + 1) as isize)) as u8;
    enc.emit(&[0x48, 0x83, 0xF8, 0x06]); // DT_SYMTAB (6)
    enc.emit(&[0x75, 0x00]);
    let jne_d6 = enc.len() - 1;
    enc.emit(&[0x48, 0x89, 0x4C, 0x24, 0x08]); // mov [rsp+8], rcx
    enc.emit(&[0xEB, 0x00]);
    let jmp_dn2 = enc.len() - 1;
    let d4_lbl = enc.len();
    enc.code[jne_d6] = ((d4_lbl as isize) - ((jne_d6 + 1) as isize)) as u8;
    enc.emit(&[0x48, 0x83, 0xF8, 0x04]); // DT_HASH (4)
    enc.emit(&[0x75, 0x00]);
    let jne_d4 = enc.len() - 1;
    enc.emit(&[0x8B, 0x41, 0x04]); // mov eax, [rcx + 4] (nchain)
    enc.emit(&[0x48, 0x89, 0x44, 0x24, 0x10]); // mov [rsp+16], rax
    let dn_lbl = enc.len();
    enc.code[jmp_dn1] = ((dn_lbl as isize) - ((jmp_dn1 + 1) as isize)) as u8;
    enc.code[jmp_dn2] = ((dn_lbl as isize) - ((jmp_dn2 + 1) as isize)) as u8;
    enc.code[jne_d4] = ((dn_lbl as isize) - ((jne_d4 + 1) as isize)) as u8;
    enc.emit(&[0x49, 0x83, 0xC7, 0x10]); // add r15, 16
    let jmp_dl = (dyn_loop as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_dl as u8]);

    let dd_lbl = enc.len();
    enc.code[je_dd] = ((dd_lbl as isize) - ((je_dd + 1) as isize)) as u8;
    enc.emit(&[0x48, 0x8B, 0x1C, 0x24]); // mov rbx, [rsp+0] (strtab)
    enc.emit(&[0x4C, 0x8B, 0x6C, 0x24, 0x08]); // mov r13, [rsp+8] (symtab)
    enc.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x10]); // mov rcx, [rsp+16] (nchain)
    enc.emit(&[0x48, 0x85, 0xDB]);
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]);
    fail_patches.push(enc.len() - 4);
    enc.emit(&[0x4D, 0x85, 0xED]);
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]);
    fail_patches.push(enc.len() - 4);

    // Search symtab for "__vdso_clock_gettime\0"
    let w0 = u64::from_le_bytes(*b"__vdso_c") as i64;
    let w1 = u64::from_le_bytes(*b"lock_get") as i64;
    let w2 = u32::from_le_bytes(*b"time");
    enc.emit_mov_r_imm64(Reg::R8, w0);
    enc.emit_mov_r_imm64(Reg::R9, w1);

    let sym_loop = enc.len();
    enc.emit(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    enc.emit(&[0x0F, 0x84, 0, 0, 0, 0]); // je .fail
    fail_patches.push(enc.len() - 4);
    enc.emit(&[0x41, 0x8B, 0x45, 0x00]); // mov eax, [r13] (st_name)
    enc.emit(&[0x48, 0x8D, 0x34, 0x03]); // lea rsi, [rbx + rax]
    enc.emit(&[0x4C, 0x39, 0x06]); // cmp [rsi], r8
    enc.emit(&[0x75, 0x00]);
    let jne_s0 = enc.len() - 1;
    enc.emit(&[0x4C, 0x39, 0x4E, 0x08]); // cmp [rsi + 8], r9
    enc.emit(&[0x75, 0x00]);
    let jne_s1 = enc.len() - 1;
    enc.emit(&[0x81, 0x7E, 0x10]); // cmp dword [rsi + 16], "time"
    enc.emit(&w2.to_le_bytes());
    enc.emit(&[0x75, 0x00]);
    let jne_s2 = enc.len() - 1;
    enc.emit(&[0x80, 0x7E, 0x14, 0x00]); // cmp byte [rsi + 20], 0
    enc.emit(&[0x75, 0x00]);
    let jne_s3 = enc.len() - 1;

    // Found! rax = sym.st_value + load_bias
    enc.emit(&[0x49, 0x8B, 0x45, 0x08]); // mov rax, [r13 + 8]
    enc.emit(&[0x4C, 0x01, 0xF0]); // add rax, r14
    enc.emit_mov_reg_pe_bss_fixup(Reg::Rdx);
    enc.emit(&[0x48, 0x89, 0x82, 0x80, 0x00, 0x00, 0x00]); // mov [rdx + 0x80], rax
    enc.emit(&[0x48, 0x83, 0xC4, 0x20]);
    enc.emit(&[0x5E]);
    enc.emit(&[0x5F]);
    enc.emit(&[0x41, 0x5F]);
    enc.emit(&[0x41, 0x5E]);
    enc.emit(&[0x41, 0x5D]);
    enc.emit(&[0x41, 0x5C]);
    enc.emit(&[0x5B]);
    enc.emit(&[0x48, 0x89, 0xEC]);
    enc.emit(&[0x5D]);
    enc.emit(&[0xFF, 0xE0]); // jmp rax

    let sn_lbl = enc.len();
    enc.code[jne_s0] = ((sn_lbl as isize) - ((jne_s0 + 1) as isize)) as u8;
    enc.code[jne_s1] = ((sn_lbl as isize) - ((jne_s1 + 1) as isize)) as u8;
    enc.code[jne_s2] = ((sn_lbl as isize) - ((jne_s2 + 1) as isize)) as u8;
    enc.code[jne_s3] = ((sn_lbl as isize) - ((jne_s3 + 1) as isize)) as u8;
    enc.emit(&[0x49, 0x83, 0xC5, 0x18]); // add r13, 24
    enc.emit(&[0x48, 0xFF, 0xC9]); // dec rcx
    let jmp_sl = (sym_loop as isize) - ((enc.len() + 2) as isize);
    enc.emit(&[0xEB, jmp_sl as u8]);

    // .fail: cache -1 and restore before syscall fallback
    let fail_lbl = enc.len();
    for p in fail_patches {
        let rel = (fail_lbl as isize) - ((p + 4) as isize);
        enc.code[p..p + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    enc.emit_mov_reg_pe_bss_fixup(Reg::Rax);
    enc.emit(&[
        0x48, 0xC7, 0x80, 0x80, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
    ]); // mov qword [rax + 0x80], -1
    enc.emit(&[0x48, 0x83, 0xC4, 0x20]);
    enc.emit(&[0x5E]);
    enc.emit(&[0x5F]);
    enc.emit(&[0x41, 0x5F]);
    enc.emit(&[0x41, 0x5E]);
    enc.emit(&[0x41, 0x5D]);
    enc.emit(&[0x41, 0x5C]);
    enc.emit(&[0x5B]);
    enc.emit(&[0x48, 0x89, 0xEC]);
    enc.emit(&[0x5D]);

    // .syscall_fb
    let fb_lbl = enc.len();
    let js_rel = (fb_lbl as isize) - ((js_fb_patch + 4) as isize);
    enc.code[js_fb_patch..js_fb_patch + 4].copy_from_slice(&(js_rel as i32).to_le_bytes());
    enc.emit_mov_eax_imm32(228); // SYS_clock_gettime
    enc.emit_syscall();
    enc.emit_ret();
}
