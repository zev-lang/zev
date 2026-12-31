use super::encoder::Encoder;
use super::*;

/// Emit `__zev_print_i64(x0: i64, x1: fd) -> x0: bytes_written` using a 32-byte stack buffer.
pub(super) fn emit_print_i64_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(32);

    // x14 = target fd (1 = stdout, 2 = stderr), x12 = sign flag, x9 = unsigned magnitude
    enc.emit_mov_rr(14, X1);
    enc.emit_mov_imm64(X12, 0);
    enc.emit_mov_rr(X9, X0);
    enc.emit_cmp_reg_imm0(X9);
    enc.emit_bcond_imm(COND_GE, 3); // skip neg + flag
    enc.emit_mov_imm64(X12, 1);
    enc.emit_u32(0xCB00_03E0 | (X9 << 16) | X9); // neg x9, x9

    // x10 = end of buffer (x29), x11 = 10
    enc.emit_u32(0x9100_03AA); // add x10, x29, #0 (mov x10, x29)
    enc.emit_mov_imm64(X11, 10);

    // .loop:
    let loop_idx = enc.word_len();
    enc.emit_sub_imm12(X10, X10, 1);
    enc.emit_u32(0x9AC0_0800 | (X11 << 16) | (X9 << 5) | X13); // udiv x13, x9, x11
    enc.emit_msub(X0, X13, X11, X9); // rem = x9 - x13 * 10
    enc.emit_add_imm12(X0, X0, b'0' as u32);
    enc.emit_u32(0x3900_0140); // strb w0, [x10]
    enc.emit_mov_rr(X9, X13);
    enc.emit_cmp_reg_imm0(X9);
    let back_rel = (loop_idx as i32) - (enc.word_len() as i32);
    enc.emit_bcond_imm(COND_NE, back_rel);

    // If negative, prepend '-'
    enc.emit_cmp_reg_imm0(X12);
    enc.emit_bcond_imm(COND_EQ, 4); // skip 3 insns
    enc.emit_sub_imm12(X10, X10, 1);
    enc.emit_mov_imm64(X0, b'-' as i64);
    enc.emit_u32(0x3900_0140); // strb w0, [x10]

    // SYS_write(fd, x10, x29 - x10)
    enc.emit_u32(0x9100_03A2); // mov x2, x29
    enc.emit_sub(X2, X2, X10);
    enc.emit_mov_rr(X1, X10);
    enc.emit_mov_rr(X0, 14);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_write as i64);
    enc.emit_svc(abi.svc_imm);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit `__zev_str_eq(x0: a_ptr, x1: a_len, x2: b_ptr, x3: b_len) -> x0: 0|1`.
pub(super) fn emit_str_eq_helper(enc: &mut Encoder) {
    enc.emit_cmp_rr(X1, X3);
    let ne_len_patch = enc.word_len();
    enc.emit_u32(0); // b.ne .false

    // Loop x1 bytes comparing [x0] and [x2]
    let loop_idx = enc.word_len();
    enc.emit_cmp_reg_imm0(X1);
    let eq_true_patch = enc.word_len();
    enc.emit_u32(0); // b.eq .true
    enc.emit_u32(0x3940_0009); // ldrb w9, [x0]
    enc.emit_u32(0x3940_004A); // ldrb w10, [x2]
    enc.emit_cmp_rr(X9, X10);
    let ne_byte_patch = enc.word_len();
    enc.emit_u32(0); // b.ne .false
    enc.emit_add_imm12(X0, X0, 1);
    enc.emit_add_imm12(X2, X2, 1);
    enc.emit_sub_imm12(X1, X1, 1);
    let back_rel = (loop_idx as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(back_rel);

    // .true:
    let true_idx = enc.word_len();
    enc.emit_mov_imm64(X0, 1);
    enc.emit_u32(0xD65F_03C0); // ret

    // .false:
    let false_idx = enc.word_len();
    enc.emit_mov_imm64(X0, 0);
    enc.emit_u32(0xD65F_03C0); // ret

    let patch_bcond = |enc: &mut Encoder, from: usize, to: usize, cond: u32| {
        let rel = (to as i32) - (from as i32);
        let insn = 0x5400_0000 | (((rel as u32) & 0x7_FFFF) << 5) | cond;
        enc.code[from * 4..from * 4 + 4].copy_from_slice(&insn.to_le_bytes());
    };
    patch_bcond(enc, ne_len_patch, false_idx, COND_NE);
    patch_bcond(enc, eq_true_patch, true_idx, COND_EQ);
    patch_bcond(enc, ne_byte_patch, false_idx, COND_NE);
}

/// Emit `__zev_read_echo(x0: fd) -> (x0: tag, x1: total_or_errno)`.
/// Reads 4096-byte stack chunks via SYS_read and echoes each chunk to stdout via SYS_write.
pub(super) fn emit_read_echo_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    // Save callee-saved x19 (total) & x20 (fd) -> 16 bytes
    enc.emit_u32(0xA9BF_53F3); // stp x19, x20, [sp, #-16]!
    enc.emit_sub_sp(4096); // buf at [sp .. sp+4096]

    enc.emit_mov_rr(X19, XZR); // total = 0
    enc.emit_mov_rr(20, X0); // fd = x0

    // .loop:
    let loop_idx = enc.word_len();
    enc.emit_mov_rr(X0, 20);
    enc.emit_add_imm12(X1, SP, 0);
    enc.emit_mov_imm64(X2, 4096);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_read as i64);
    enc.emit_svc(abi.svc_imm);

    enc.emit_cmp_reg_imm0(X0);
    let eof_patch = enc.word_len();
    enc.emit_u32(0); // b.eq .eof
    let err_patch = enc.word_len();
    enc.emit_u32(0); // b.lt .err

    // total += x0; SYS_write(1, sp, x0)
    enc.emit_add(X19, X19, X0);
    enc.emit_mov_rr(X2, X0);
    enc.emit_add_imm12(X1, SP, 0);
    enc.emit_mov_imm64(X0, 1);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_write as i64);
    enc.emit_svc(abi.svc_imm);
    let back_rel = (loop_idx as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(back_rel);

    // .eof: return (1, x19)
    let eof_idx = enc.word_len();
    enc.emit_mov_imm64(X0, 1);
    enc.emit_mov_rr(X1, X19);
    let done_patch = enc.word_len();
    enc.emit_u32(0); // b .done

    // .err: return (0, -x0)
    let err_idx = enc.word_len();
    enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
    enc.emit_mov_imm64(X0, 0);

    // .done:
    let done_idx = enc.word_len();
    enc.emit_add_sp(4096);
    enc.emit_u32(0xA8C1_53F3); // ldp x19, x20, [sp], #16
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret

    let patch_bcond = |enc: &mut Encoder, from: usize, to: usize, cond: u32| {
        let rel = (to as i32) - (from as i32);
        let insn = 0x5400_0000 | (((rel as u32) & 0x7_FFFF) << 5) | cond;
        enc.code[from * 4..from * 4 + 4].copy_from_slice(&insn.to_le_bytes());
    };
    patch_bcond(enc, eof_patch, eof_idx, COND_EQ);
    patch_bcond(enc, err_patch, err_idx, COND_LT);
    let done_rel = (done_idx as i32) - (done_patch as i32);
    let done_insn = 0x1400_0000 | ((done_rel as u32) & 0x03FF_FFFF);
    enc.code[done_patch * 4..done_patch * 4 + 4].copy_from_slice(&done_insn.to_le_bytes());
}

/// Emit `__zev_open_*(x0: path_ptr, x1: path_len) -> (x0: tag, x1: fd_or_errno)`.
/// Copies up to 4095 bytes into a NUL-terminated stack buffer and calls `open` / `openat`.
pub(super) fn emit_open_helper(enc: &mut Encoder, abi: SysAbi, flags: u64, mode: u64) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(4096); // buf at [sp .. sp+4096]

    // Trap if path_len >= 4096
    enc.emit_mov_imm64(X9, 4096);
    enc.emit_cmp_rr(X1, X9);
    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);

    // Copy x1 bytes from x0 to sp, NUL-terminate
    enc.emit_add_imm12(X9, SP, 0); // dst
    enc.emit_mov_rr(X10, X0); // src
    enc.emit_mov_rr(X11, X1); // remaining
    let cp_loop = enc.word_len();
    enc.emit_cmp_reg_imm0(X11);
    enc.emit_bcond_imm(COND_EQ, 6);
    enc.emit_u32(0x3940_0000 | (X10 << 5) | X12); // ldrb w12, [x10]
    enc.emit_u32(0x3900_0000 | (X9 << 5) | X12); // strb w12, [x9]
    enc.emit_add_imm12(X10, X10, 1);
    enc.emit_add_imm12(X9, X9, 1);
    enc.emit_sub_imm12(X11, X11, 1);
    let back = (cp_loop as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(back);
    enc.emit_u32(0x3900_0000 | (X9 << 5) | XZR); // strb wzr, [x9]

    if abi.is_macos {
        // open(path, flags, mode)
        enc.emit_add_imm12(X0, SP, 0);
        enc.emit_mov_imm64(X1, flags as i64);
        enc.emit_mov_imm64(X2, mode as i64);
    } else {
        // openat(AT_FDCWD = -100, path, flags, mode)
        enc.emit_mov_imm64(X0, -100);
        enc.emit_add_imm12(X1, SP, 0);
        enc.emit_mov_imm64(X2, flags as i64);
        enc.emit_mov_imm64(X3, mode as i64);
    }
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_open as i64);
    enc.emit_svc(abi.svc_imm);

    // x0 >= 0 => (1, x0); x0 < 0 => (0, -x0)
    enc.emit_cmp_reg_imm0(X0);
    enc.emit_bcond_imm(COND_GE, 4); // skip err block (3 insns)
    enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
    enc.emit_mov_imm64(X0, 0);
    enc.emit_b_imm(3); // skip ok block (2 insns)
    enc.emit_mov_rr(X1, X0);
    enc.emit_mov_imm64(X0, 1);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit a NUL-terminated stack path syscall helper `(x0: path_ptr, x1: path_len) -> (x0: tag, x1: val_or_errno)`.
/// Used for `sys_unlink` and `sys_mkdir` on Linux AArch64 (`*at(AT_FDCWD, ...)`) and macOS ARM64.
pub(super) fn emit_path_syscall_helper(enc: &mut Encoder, abi: SysAbi, sysno: u64, mode: u64) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(4096);

    enc.emit_mov_imm64(X9, 4096);
    enc.emit_cmp_rr(X1, X9);
    enc.emit_bcond_fixup(COND_CS, FixupTarget::Trap);

    enc.emit_add_imm12(X9, SP, 0); // dst
    enc.emit_mov_rr(X10, X0); // src
    enc.emit_mov_rr(X11, X1); // remaining
    let cp_loop = enc.word_len();
    enc.emit_cmp_reg_imm0(X11);
    enc.emit_bcond_imm(COND_EQ, 6);
    enc.emit_u32(0x3940_0000 | (X10 << 5) | X12); // ldrb w12, [x10]
    enc.emit_u32(0x3900_0000 | (X9 << 5) | X12); // strb w12, [x9]
    enc.emit_add_imm12(X10, X10, 1);
    enc.emit_add_imm12(X9, X9, 1);
    enc.emit_sub_imm12(X11, X11, 1);
    let back = (cp_loop as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(back);
    enc.emit_u32(0x3900_0000 | (X9 << 5) | XZR); // strb wzr, [x9]

    if abi.is_macos {
        // unlink(path) or mkdir(path, mode)
        enc.emit_add_imm12(X0, SP, 0);
        enc.emit_mov_imm64(X1, mode as i64);
    } else {
        // unlinkat(AT_FDCWD, path, 0) or mkdirat(AT_FDCWD, path, mode)
        enc.emit_mov_imm64(X0, -100);
        enc.emit_add_imm12(X1, SP, 0);
        enc.emit_mov_imm64(X2, mode as i64);
    }
    enc.emit_mov_imm64(abi.sys_reg, sysno as i64);
    enc.emit_svc(abi.svc_imm);

    if abi.is_macos {
        enc.emit_bcond_imm(COND_CS, 4); // error: carry set, x0 = positive errno
        enc.emit_mov_rr(X1, X0);
        enc.emit_mov_imm64(X0, 1);
        enc.emit_b_imm(3);
        enc.emit_mov_rr(X1, X0);
        enc.emit_mov_imm64(X0, 0);
    } else {
        enc.emit_cmp_reg_imm0(X0);
        enc.emit_bcond_imm(COND_GE, 4);
        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
        enc.emit_mov_imm64(X0, 0);
        enc.emit_b_imm(3);
        enc.emit_mov_rr(X1, X0);
        enc.emit_mov_imm64(X0, 1);
    }

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit `__zev_region_grow(x0: state_ptr, x1: need_bytes) -> x0: alloc_ptr`.
/// Allocates a new chunk of size `max(min_chunk, align_4k(need_bytes + 16))`,
/// links `[new+0] = old_base`, `[new+8] = chunk_size`, updates `[state_ptr+0]` and `[state_ptr+8]`.
pub(super) fn emit_region_grow_helper(enc: &mut Encoder, abi: SysAbi, freestanding: bool) {
    let min_chunk = if freestanding {
        FREESTANDING_REGION_BYTES
    } else {
        REGION_BYTES
    };
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(32);

    enc.emit_store_fp(X0, -8); // state_ptr
    enc.emit_store_fp(X1, -16); // need_bytes

    // chunk_size = max(min_chunk, (need_bytes + 16 + 4095) & !4095)
    enc.emit_mov_imm64(X9, 16 + 4095);
    enc.emit_add(X1, X1, X9);
    enc.emit_mov_imm64(X9, -4096);
    enc.emit_and(X1, X1, X9);
    enc.emit_mov_imm64(X9, min_chunk);
    enc.emit_cmp_rr(X1, X9);
    enc.emit_bcond_imm(COND_CS, 2); // if x1 >= min_chunk skip next insn
    enc.emit_mov_rr(X1, X9);
    enc.emit_store_fp(X1, -24); // chunk_size

    if freestanding {
        enc.emit_mov_rr(X0, X1); // size = chunk_size
        enc.emit_bl_fixup(FixupTarget::Func("__zev_alloc_pages".to_string()));
        enc.emit_cmp_reg_imm0(X0);
        enc.emit_bcond_fixup(COND_EQ, FixupTarget::Trap);
    } else {
        // mmap(0, chunk_size, PROT_READ|PROT_WRITE, MAP_PRIVATE|MAP_ANON, -1, 0)
        enc.emit_mov_imm64(X0, 0);
        enc.emit_mov_imm64(X2, 3);
        enc.emit_mov_imm64(X3, abi.mmap_flags as i64);
        enc.emit_mov_imm64(X4, -1);
        enc.emit_mov_imm64(X5, 0);
        enc.emit_mov_imm64(abi.sys_reg, abi.sys_mmap as i64);
        enc.emit_svc(abi.svc_imm);
        enc.emit_cmp_reg_imm0(X0);
        enc.emit_bcond_fixup(COND_LE, FixupTarget::Trap);
    }

    // Link header: [new + 0] = old_base, [new + 8] = chunk_size
    enc.emit_load_fp(X9, -8); // state_ptr
    enc.emit_ldr_uimm(X10, X9, 0); // old_base
    enc.emit_str_uimm(X10, X0, 0);
    enc.emit_load_fp(X10, -24); // chunk_size
    enc.emit_str_uimm(X10, X0, 1);

    // Update state: base = new, cursor = new + 16 + need_bytes; return new + 16
    enc.emit_str_uimm(X0, X9, 0);
    enc.emit_add_imm12(X10, X0, 16); // alloc_ptr
    enc.emit_load_fp(X11, -16); // need_bytes
    enc.emit_add(X11, X10, X11);
    enc.emit_str_uimm(X11, X9, 1);
    enc.emit_mov_rr(X0, X10);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit `__zev_region_free(x0: head_chunk)` — walks linked chunks and releases each via `__zev_free_pages` or SYS_munmap.
pub(super) fn emit_region_free_helper(enc: &mut Encoder, abi: SysAbi, freestanding: bool) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(16);

    let loop_top = enc.word_len();
    enc.emit_cmp_reg_imm0(X0);
    let cbz_done = enc.word_len();
    enc.emit_bcond_imm(COND_EQ, 0);
    enc.emit_ldr_uimm(X9, X0, 0); // prev
    enc.emit_store_fp(X9, -8);
    enc.emit_ldr_uimm(X1, X0, 1); // size
    if freestanding {
        enc.emit_bl_fixup(FixupTarget::Func("__zev_free_pages".to_string()));
    } else {
        enc.emit_mov_imm64(abi.sys_reg, abi.sys_munmap as i64);
        enc.emit_svc(abi.svc_imm);
    }
    enc.emit_load_fp(X0, -8); // prev
    let rel_back = (loop_top as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(rel_back);

    let done = enc.word_len();
    let rel_done = (done as i32) - (cbz_done as i32);
    let insn = 0x5400_0000u32 | (((rel_done as u32) & 0x7FFFF) << 5) | COND_EQ;
    let b = cbz_done * 4;
    enc.code[b..b + 4].copy_from_slice(&insn.to_le_bytes());

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit `__zev_vec_grow(x0: vec_ptr)` — doubles Vec capacity (min 8) inside its owning region.
pub(super) fn emit_vec_grow_helper(enc: &mut Encoder) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(32);

    enc.emit_store_fp(X0, -8); // vec_ptr
    enc.emit_ldr_uimm(X10, X0, 2); // old_cap
    enc.emit_cmp_reg_imm0(X10);
    enc.emit_bcond_imm(COND_NE, 3); // skip mov x10, #8
    enc.emit_mov_imm64(X10, 8);
    enc.emit_b_imm(2); // skip lsl
    enc.emit_u32(0xD37F_F800 | (X10 << 5) | X10); // lsl x10, x10, #1
    enc.emit_store_fp(X10, -16); // new_cap

    enc.emit_u32(0xD37D_F000 | (X10 << 5) | X1); // lsl x1, x10, #3 (need_bytes)
    enc.emit_ldr_uimm(X0, X0, 3); // region_state_ptr
    enc.emit_bl_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
    enc.emit_store_fp(X0, -24); // new_data_ptr

    // Copy old_len words from old_data_ptr -> new_data_ptr
    enc.emit_load_fp(X9, -8); // vec_ptr
    enc.emit_ldr_uimm(X10, X9, 0); // old_data_ptr
    enc.emit_ldr_uimm(X11, X9, 1); // old_len
    enc.emit_mov_imm64(X12, 0); // i = 0
    let lh = enc.word_len();
    enc.emit_cmp_rr(X12, X11);
    let jge_done = enc.word_len();
    enc.emit_bcond_imm(COND_GE, 0);
    enc.emit_u32(0xF860_7800 | (X12 << 16) | (X10 << 5) | X13); // ldr x13, [x10, x12, lsl #3]
    enc.emit_u32(0xF820_7800 | (X12 << 16) | (X0 << 5) | X13); // str x13, [x0, x12, lsl #3]
    enc.emit_add_imm12(X12, X12, 1);
    let rel_back = (lh as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(rel_back);
    let done = enc.word_len();
    let rel_done = (done as i32) - (jge_done as i32);
    let insn = 0x5400_0000u32 | (((rel_done as u32) & 0x7FFFF) << 5) | COND_GE;
    let b = jge_done * 4;
    enc.code[b..b + 4].copy_from_slice(&insn.to_le_bytes());

    // Update header: data_ptr, cap
    enc.emit_load_fp(X10, -24);
    enc.emit_str_uimm(X10, X9, 0);
    enc.emit_load_fp(X10, -16);
    enc.emit_str_uimm(X10, X9, 2);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit `__zev_tcp_listen(x0: port) -> (x0: tag, x1: fd_or_errno)` (Linux & macOS AArch64).
/// Creates AF_INET/SOCK_STREAM socket, sets SO_REUSEADDR, binds 0.0.0.0:port, listens(128).
pub(super) fn emit_tcp_listen_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(32);

    // Save htons(port) at [fp - 8]
    enc.emit_u32(0x5A00_0409 | (X0 << 5)); // rev16 w9, w0
    enc.emit_store_fp(X9, -8);

    // socket(AF_INET=2, SOCK_STREAM=1, 0)
    enc.emit_mov_imm64(X0, 2);
    enc.emit_mov_imm64(X1, 1);
    enc.emit_mov_imm64(X2, 0);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_socket as i64);
    enc.emit_svc(abi.svc_imm);
    let err_no_close_jumps = emit_sys_err_branch(enc, abi);
    enc.emit_store_fp(X0, -16); // fd

    // setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, 4)
    enc.emit_mov_imm64(X9, 1);
    enc.emit_store_fp(X9, -24);
    enc.emit_load_fp(X0, -16);
    enc.emit_mov_imm64(X1, abi.sol_socket as i64);
    enc.emit_mov_imm64(X2, abi.so_reuseaddr as i64);
    enc.emit_addr_fp(X3, -24);
    enc.emit_mov_imm64(X4, 4);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_setsockopt as i64);
    enc.emit_svc(abi.svc_imm);

    // setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &one, 4) — enables multi-worker scaling
    enc.emit_load_fp(X0, -16);
    enc.emit_mov_imm64(X1, abi.sol_socket as i64);
    enc.emit_mov_imm64(X2, abi.so_reuseport as i64);
    enc.emit_addr_fp(X3, -24);
    enc.emit_mov_imm64(X4, 4);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_setsockopt as i64);
    enc.emit_svc(abi.svc_imm);

    // sockaddr_in at [sp + 0]: macOS has (sin_len=16, family=2), Linux has (family=2u16)
    enc.emit_str_uimm(XZR, SP, 0);
    enc.emit_str_uimm(XZR, SP, 1);
    enc.emit_load_fp(X9, -8); // htons(port) in bits 0..15
    enc.emit_u32(0xD370_3D29); // lsl x9, x9, #16
    let fam_word = if abi.is_macos { 0x0210i64 } else { 0x0002i64 };
    enc.emit_mov_imm64(X10, fam_word);
    enc.emit_orr(X9, X9, X10);
    enc.emit_str_uimm(X9, SP, 0);

    // bind(fd, sp, 16)
    enc.emit_load_fp(X0, -16);
    enc.emit_add_imm12(X1, SP, 0);
    enc.emit_mov_imm64(X2, 16);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_bind as i64);
    enc.emit_svc(abi.svc_imm);
    let err_close_1 = emit_sys_err_branch(enc, abi);

    // listen(fd, 128)
    enc.emit_load_fp(X0, -16);
    enc.emit_mov_imm64(X1, 128);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_listen as i64);
    enc.emit_svc(abi.svc_imm);
    let err_close_2 = emit_sys_err_branch(enc, abi);

    // Ok(fd)
    enc.emit_load_fp(X1, -16);
    enc.emit_mov_imm64(X0, 1);
    let ok_done = enc.word_len();
    enc.emit_b_imm(0);

    // err_close: save errno, close fd, return Err(errno)
    let err_close = enc.word_len();
    if !abi.is_macos {
        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X0); // neg x0, x0
    }
    enc.emit_store_fp(X0, -8);
    enc.emit_load_fp(X0, -16);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_close as i64);
    enc.emit_svc(abi.svc_imm);
    enc.emit_load_fp(X1, -8);
    enc.emit_mov_imm64(X0, 0);
    let err_close_done = enc.word_len();
    enc.emit_b_imm(0);

    // err_no_close: return Err(errno)
    let err_no_close = enc.word_len();
    if abi.is_macos {
        enc.emit_mov_rr(X1, X0);
    } else {
        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
    }
    enc.emit_mov_imm64(X0, 0);

    let epilogue = enc.word_len();
    patch_bcond(
        enc,
        err_no_close_jumps.0,
        err_no_close_jumps.1,
        err_no_close,
    );
    patch_bcond(enc, err_close_1.0, err_close_1.1, err_close);
    patch_bcond(enc, err_close_2.0, err_close_2.1, err_close);
    patch_b(enc, ok_done, epilogue);
    patch_b(enc, err_close_done, epilogue);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit `__zev_tcp_connect(x0: port) -> (x0: tag, x1: fd_or_errno)` (Linux & macOS AArch64).
/// Connects to loopback 127.0.0.1:port.
pub(super) fn emit_tcp_connect_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(32);

    enc.emit_u32(0x5A00_0409 | (X0 << 5)); // rev16 w9, w0
    enc.emit_store_fp(X9, -8);

    // socket(AF_INET=2, SOCK_STREAM=1, 0)
    enc.emit_mov_imm64(X0, 2);
    enc.emit_mov_imm64(X1, 1);
    enc.emit_mov_imm64(X2, 0);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_socket as i64);
    enc.emit_svc(abi.svc_imm);
    let err_no_close_jumps = emit_sys_err_branch(enc, abi);
    enc.emit_store_fp(X0, -16); // fd

    // sockaddr_in at [sp + 0]: family + htons(port) + 127.0.0.1 (0x0100_007F)
    enc.emit_str_uimm(XZR, SP, 0);
    enc.emit_str_uimm(XZR, SP, 1);
    enc.emit_load_fp(X9, -8);
    enc.emit_u32(0xD370_3D29); // lsl x9, x9, #16
    let fam_word = if abi.is_macos { 0x0210i64 } else { 0x0002i64 };
    enc.emit_mov_imm64(X10, fam_word);
    enc.emit_orr(X9, X9, X10);
    enc.emit_mov_imm64(X10, 0x0100_007Fi64 << 32);
    enc.emit_orr(X9, X9, X10);
    enc.emit_str_uimm(X9, SP, 0);

    // connect(fd, sp, 16)
    enc.emit_load_fp(X0, -16);
    enc.emit_add_imm12(X1, SP, 0);
    enc.emit_mov_imm64(X2, 16);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_connect as i64);
    enc.emit_svc(abi.svc_imm);
    let err_close_1 = emit_sys_err_branch(enc, abi);

    enc.emit_load_fp(X1, -16);
    enc.emit_mov_imm64(X0, 1);
    let ok_done = enc.word_len();
    enc.emit_b_imm(0);

    let err_close = enc.word_len();
    if !abi.is_macos {
        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X0);
    }
    enc.emit_store_fp(X0, -8);
    enc.emit_load_fp(X0, -16);
    enc.emit_mov_imm64(abi.sys_reg, abi.sys_close as i64);
    enc.emit_svc(abi.svc_imm);
    enc.emit_load_fp(X1, -8);
    enc.emit_mov_imm64(X0, 0);
    let err_close_done = enc.word_len();
    enc.emit_b_imm(0);

    let err_no_close = enc.word_len();
    if abi.is_macos {
        enc.emit_mov_rr(X1, X0);
    } else {
        enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1);
    }
    enc.emit_mov_imm64(X0, 0);

    let epilogue = enc.word_len();
    patch_bcond(
        enc,
        err_no_close_jumps.0,
        err_no_close_jumps.1,
        err_no_close,
    );
    patch_bcond(enc, err_close_1.0, err_close_1.1, err_close);
    patch_b(enc, ok_done, epilogue);
    patch_b(enc, err_close_done, epilogue);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

/// Emit `__zev_sbuf_grow(x0: buf_ptr, x1: min_need_len)` — grows StrBuf capacity
/// (`max(max(old_cap * 2, 64), min_need_len)`) inside its owning region and copies existing bytes.
pub(super) fn emit_sbuf_grow_helper(enc: &mut Encoder) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(32);

    enc.emit_store_fp(X0, -8); // buf_ptr
    enc.emit_ldr_uimm(X10, X0, 2); // old_cap
    enc.emit_u32(0xD37F_F800 | (X10 << 5) | X10); // lsl x10, x10, #1
    enc.emit_mov_imm64(X11, 64);
    enc.emit_cmp_rr(X10, X11);
    enc.emit_bcond_imm(COND_CS, 2); // if >= 64, keep x10
    enc.emit_mov_rr(X10, X11);
    enc.emit_cmp_rr(X10, X1);
    enc.emit_bcond_imm(COND_CS, 2); // if >= min_need_len, keep x10
    enc.emit_mov_rr(X10, X1);
    enc.emit_store_fp(X10, -16); // new_cap

    // need_bytes = (new_cap + 7) & !7
    enc.emit_add_imm12(X1, X10, 7);
    enc.emit_mov_imm64(X11, -8);
    enc.emit_and(X1, X1, X11);
    enc.emit_ldr_uimm(X0, X0, 3); // region_state_ptr
    enc.emit_bl_fixup(FixupTarget::Func("__zev_region_grow".to_string()));
    enc.emit_store_fp(X0, -24); // new_data_ptr

    // Copy old_len bytes from old_data_ptr (x10) -> new_data_ptr (x0)
    enc.emit_load_fp(X9, -8); // buf_ptr
    enc.emit_ldr_uimm(X10, X9, 0); // old_data_ptr
    enc.emit_ldr_uimm(X11, X9, 1); // old_len
    let cp_loop = enc.word_len();
    enc.emit_cmp_reg_imm0(X11);
    let cbz_cp = enc.word_len();
    enc.emit_bcond_imm(COND_EQ, 0);
    enc.emit_u32(0x3940_0000 | (X10 << 5) | X12); // ldrb w12, [x10]
    enc.emit_u32(0x3900_0000 | (X0 << 5) | X12); // strb w12, [x0]
    enc.emit_add_imm12(X10, X10, 1);
    enc.emit_add_imm12(X0, X0, 1);
    enc.emit_sub_imm12(X11, X11, 1);
    let rel_back = (cp_loop as i32) - (enc.word_len() as i32);
    enc.emit_b_imm(rel_back);
    let cp_done = enc.word_len();
    patch_bcond(enc, cbz_cp, COND_EQ, cp_done);

    // Update header: data_ptr, cap
    enc.emit_load_fp(X10, -24); // new_data_ptr
    enc.emit_str_uimm(X10, X9, 0);
    enc.emit_load_fp(X10, -16); // new_cap
    enc.emit_str_uimm(X10, X9, 2);

    enc.emit_u32(0x9100_03BF); // mov sp, x29
    enc.emit_u32(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
    enc.emit_u32(0xD65F_03C0); // ret
}

fn emit_sys_err_branch(enc: &mut Encoder, abi: SysAbi) -> (usize, u32) {
    let cond = if abi.is_macos {
        COND_CS
    } else {
        enc.emit_cmp_reg_imm0(X0);
        COND_LT
    };
    let pos = enc.word_len();
    enc.emit_bcond_imm(cond, 0);
    (pos, cond)
}

fn patch_bcond(enc: &mut Encoder, pos: usize, cond: u32, target: usize) {
    let rel = (target as i32) - (pos as i32);
    let insn = 0x5400_0000u32 | (((rel as u32) & 0x7FFFF) << 5) | cond;
    let b = pos * 4;
    enc.code[b..b + 4].copy_from_slice(&insn.to_le_bytes());
}

fn patch_b(enc: &mut Encoder, pos: usize, target: usize) {
    let rel = (target as i32) - (pos as i32);
    let insn = 0x1400_0000u32 | ((rel as u32) & 0x03FF_FFFF);
    let b = pos * 4;
    enc.code[b..b + 4].copy_from_slice(&insn.to_le_bytes());
}

const THREAD_STACK_BYTES: i64 = 1024 * 1024; // 1 MiB per spawned OS thread
const CLONE_THREAD_FLAGS: i64 = 0x003D_0F00; // VM|FS|FILES|SIGHAND|THREAD|SYSVSEM|PARENT_SETTID|CHILD_CLEARTID
const FP: u32 = 29;
const LR: u32 = 30;

fn emit_bcond_placeholder(enc: &mut Encoder, cond: u32) -> (usize, u32) {
    let pos = enc.word_len();
    enc.emit_bcond_imm(cond, 0);
    (pos, cond)
}

fn emit_b_placeholder(enc: &mut Encoder) -> usize {
    let pos = enc.word_len();
    enc.emit_b_imm(0);
    pos
}

/// Emit `__zev_thread_spawn(x0: entry_fn, x1: arg) -> (x0: tag, x1: handle_or_errno)`.
/// Linux ARM64 uses raw `mmap` + `clone` + `SYS_exit` (zero libc/pthread).
pub(super) fn emit_thread_spawn_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.is_macos {
        enc.emit_mov_imm64(X0, 0);
        enc.emit_mov_imm64(X1, 38); // ENOSYS
        enc.emit_u32(0xD65F_03C0); // ret
        return;
    }

    const X19: u32 = 19;
    const X20: u32 = 20;

    // Save x19, x20, x30 (LR) on caller stack (16-byte aligned).
    enc.emit_sub_sp(32);
    enc.emit_str_uimm(X19, SP, 0);
    enc.emit_str_uimm(X20, SP, 1);
    enc.emit_str_uimm(LR, SP, 2);
    enc.emit_mov_rr(X19, X0); // entry_fn
    enc.emit_mov_rr(X20, X1); // arg

    // mmap(NULL, 1 MiB, PROT_READ|PROT_WRITE=3, MAP_PRIVATE|MAP_ANON=0x22, -1, 0)
    enc.emit_mov_imm64(X0, 0);
    enc.emit_mov_imm64(X1, THREAD_STACK_BYTES);
    enc.emit_mov_imm64(X2, 3);
    enc.emit_mov_imm64(X3, 0x22);
    enc.emit_mov_imm64(X4, -1);
    enc.emit_mov_imm64(X5, 0);
    enc.emit_mov_imm64(abi.sys_reg, 222); // SYS_mmap
    enc.emit_svc(abi.svc_imm);
    enc.emit_cmp_reg_imm0(X0);
    let b_mmap_err = emit_bcond_placeholder(enc, COND_LT);

    // ctrl = x0 + 1 MiB - 64 (16-byte aligned)
    enc.emit_mov_rr(X9, X0); // stack_base
    enc.emit_mov_imm64(X10, THREAD_STACK_BYTES - 64);
    enc.emit_add_rr(X10, X0, X10); // ctrl
    enc.emit_str_uimm(X9, X10, 0); // [ctrl + 0] = stack_base
    enc.emit_mov_imm64(X11, 1);
    enc.emit_str_uimm(X11, X10, 1); // [ctrl + 8] = ctid = 1
    enc.emit_mov_imm64(X11, 0);
    enc.emit_str_uimm(X11, X10, 2); // [ctrl + 16] = result = 0
    enc.emit_str_uimm(X19, X10, 3); // [ctrl + 24] = entry_fn
    enc.emit_str_uimm(X20, X10, 4); // [ctrl + 32] = arg
    enc.emit_mov_rr(X19, X10); // keep ctrl in callee-saved x19

    // Linux AArch64 clone(flags=x0, stack=x1, ptid=x2, tls=x3, ctid=x4)
    enc.emit_mov_imm64(X0, CLONE_THREAD_FLAGS);
    enc.emit_mov_rr(X1, X19); // child stack = ctrl
    enc.emit_add_imm12(X2, X19, 8); // ptid = ctrl + 8
    enc.emit_mov_imm64(X3, 0); // tls = 0
    enc.emit_add_imm12(X4, X19, 8); // ctid = ctrl + 8
    enc.emit_mov_imm64(abi.sys_reg, 220); // SYS_clone
    enc.emit_svc(abi.svc_imm);

    enc.emit_cmp_reg_imm0(X0);
    let b_child = emit_bcond_placeholder(enc, COND_EQ);
    let b_clone_err = emit_bcond_placeholder(enc, COND_LT);

    // .parent: return Ok(ctrl)
    enc.emit_mov_rr(X1, X19);
    enc.emit_mov_imm64(X0, 1);
    let b_ret_ok = emit_b_placeholder(enc);

    // .clone_err: munmap(stack_base, 1 MiB) and return Err(-errno)
    let clone_err_lbl = enc.word_len();
    patch_bcond(enc, b_clone_err.0, b_clone_err.1, clone_err_lbl);
    enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X20); // neg x20, x0 (errno)
    enc.emit_ldr_uimm(X0, X19, 0); // stack_base
    enc.emit_mov_imm64(X1, THREAD_STACK_BYTES);
    enc.emit_mov_imm64(abi.sys_reg, 215); // SYS_munmap
    enc.emit_svc(abi.svc_imm);
    enc.emit_mov_rr(X1, X20);
    enc.emit_mov_imm64(X0, 0);
    let b_ret_err = emit_b_placeholder(enc);

    // .mmap_err: return Err(-errno)
    let mmap_err_lbl = enc.word_len();
    patch_bcond(enc, b_mmap_err.0, b_mmap_err.1, mmap_err_lbl);
    enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
    enc.emit_mov_imm64(X0, 0);

    // .ret:
    let ret_lbl = enc.word_len();
    patch_b(enc, b_ret_ok, ret_lbl);
    patch_b(enc, b_ret_err, ret_lbl);
    enc.emit_ldr_uimm(X19, SP, 0);
    enc.emit_ldr_uimm(X20, SP, 1);
    enc.emit_ldr_uimm(LR, SP, 2);
    enc.emit_add_sp(32);
    enc.emit_u32(0xD65F_03C0); // ret

    // .child: running on new 16-byte aligned stack sp = ctrl
    let child_lbl = enc.word_len();
    patch_bcond(enc, b_child.0, b_child.1, child_lbl);
    enc.emit_mov_imm64(FP, 0); // clean frame pointer
    enc.emit_ldr_uimm(X9, SP, 3); // entry_fn
    enc.emit_ldr_uimm(X0, SP, 4); // arg
    enc.emit_u32(0xD63F_0000 | (X9 << 5)); // blr x9
    enc.emit_str_uimm(X0, SP, 2); // ctrl.result = return value
    enc.emit_mov_imm64(X0, 0);
    enc.emit_mov_imm64(abi.sys_reg, 93); // SYS_exit (thread-only; triggers CLONE_CHILD_CLEARTID futex wake)
    enc.emit_svc(abi.svc_imm);
}

/// Emit `__zev_thread_join(x0: handle) -> (x0: tag, x1: result_or_errno)`.
pub(super) fn emit_thread_join_helper(enc: &mut Encoder, abi: SysAbi) {
    if abi.is_macos {
        enc.emit_mov_imm64(X0, 0);
        enc.emit_mov_imm64(X1, 38); // ENOSYS
        enc.emit_u32(0xD65F_03C0); // ret
        return;
    }

    const X19: u32 = 19;

    // Reject null handle -> Err(EINVAL=22)
    enc.emit_cmp_reg_imm0(X0);
    let b_nn = emit_bcond_placeholder(enc, COND_NE);
    enc.emit_mov_imm64(X0, 0);
    enc.emit_mov_imm64(X1, 22);
    enc.emit_u32(0xD65F_03C0); // ret

    let nn_lbl = enc.word_len();
    patch_bcond(enc, b_nn.0, b_nn.1, nn_lbl);
    enc.emit_sub_sp(16);
    enc.emit_str_uimm(X19, SP, 0);
    enc.emit_mov_rr(X19, X0); // save ctrl handle

    // .wait_loop: while *(u32*)(x19 + 8) != 0 -> futex(x19+8, FUTEX_WAIT=0, val, NULL, 0, 0)
    let wait_loop = enc.word_len();
    enc.emit_u32(0xB940_0800 | (X19 << 5) | X2); // ldr w2, [x19, #8]
    enc.emit_cmp_reg_imm0(X2);
    let b_done = emit_bcond_placeholder(enc, COND_EQ);
    enc.emit_add_imm12(X0, X19, 8); // uaddr
    enc.emit_mov_imm64(X1, 0); // FUTEX_WAIT = 0
    enc.emit_mov_imm64(X3, 0); // timeout = NULL
    enc.emit_mov_imm64(X4, 0);
    enc.emit_mov_imm64(X5, 0);
    enc.emit_mov_imm64(abi.sys_reg, 98); // SYS_futex
    enc.emit_svc(abi.svc_imm);
    enc.emit_cmp_reg_imm0(X0);
    let b_retry0 = emit_bcond_placeholder(enc, COND_EQ);
    enc.emit_mov_imm64(X9, -11); // EAGAIN
    enc.emit_cmp_rr(X0, X9);
    let b_retry1 = emit_bcond_placeholder(enc, COND_EQ);
    enc.emit_mov_imm64(X9, -4); // EINTR
    enc.emit_cmp_rr(X0, X9);
    let b_retry2 = emit_bcond_placeholder(enc, COND_EQ);
    patch_bcond(enc, b_retry0.0, b_retry0.1, wait_loop);
    patch_bcond(enc, b_retry1.0, b_retry1.1, wait_loop);
    patch_bcond(enc, b_retry2.0, b_retry2.1, wait_loop);

    // Unexpected futex error -> Err(-errno)
    enc.emit_u32(0xCB00_03E0 | (X0 << 16) | X1); // neg x1, x0
    enc.emit_mov_imm64(X0, 0);
    let b_ret_err = emit_b_placeholder(enc);

    // .done_wait: read stack_base & result, munmap stack, return Ok(result)
    let done_lbl = enc.word_len();
    patch_bcond(enc, b_done.0, b_done.1, done_lbl);
    enc.emit_ldr_uimm(X0, X19, 0); // stack_base
    enc.emit_ldr_uimm(X19, X19, 2); // save result
    enc.emit_mov_imm64(X1, THREAD_STACK_BYTES);
    enc.emit_mov_imm64(abi.sys_reg, 215); // SYS_munmap
    enc.emit_svc(abi.svc_imm);
    enc.emit_mov_rr(X1, X19);
    enc.emit_mov_imm64(X0, 1);

    let ret_lbl = enc.word_len();
    patch_b(enc, b_ret_err, ret_lbl);
    enc.emit_ldr_uimm(X19, SP, 0);
    enc.emit_add_sp(16);
    enc.emit_u32(0xD65F_03C0); // ret
}
