use super::encoder::Encoder;
use super::*;

/// Emit `__zev_print_i64(x0: i64) -> x0: bytes_written` using a 32-byte stack buffer.
pub(super) fn emit_print_i64_helper(enc: &mut Encoder, abi: SysAbi) {
    enc.emit_u32(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
    enc.emit_u32(0x9100_03FD); // mov x29, sp
    enc.emit_sub_sp(32);

    // x12 = sign flag, x9 = unsigned magnitude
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

    // SYS_write(1, x10, x29 - x10)
    enc.emit_u32(0x9100_03A2); // mov x2, x29
    enc.emit_sub(X2, X2, X10);
    enc.emit_mov_rr(X1, X10);
    enc.emit_mov_imm64(X0, 1);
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
