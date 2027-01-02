use crate::Target;
use crate::format::pe;

use super::super::encoder::{Encoder, Reg};
use super::super::{
    BSS_VADDR, FREESTANDING_REGION_BYTES, FixupTarget, REGION_BYTES, SysAbi,
};

pub(in crate::backend::x86_64) const REGION_CACHE_SLOTS: usize = 4;
pub(in crate::backend::x86_64) const REGION_CACHE_STD: u64 = BSS_VADDR + 0x18; // 4 * 8 = 32 bytes
pub(in crate::backend::x86_64) const REGION_CACHE_LARGE: u64 = BSS_VADDR + 0x38; // 4 * 8 = 32 bytes

/// Emit `__zev_str_eq(rdi: a_ptr, rsi: a_len, rdx: b_ptr, rcx: b_len) -> rax: 0|1`.
/// Uses an x86-64-v3 AVX2 32-byte chunk fast path with 8-byte and 1-byte scalar tails.
pub(in crate::backend::x86_64) fn emit_str_eq_helper(enc: &mut Encoder) {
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

/// Emit `__zev_region_grow(rdi: state_ptr, rsi: need_bytes) -> rax: alloc_ptr`.
/// Allocates a new anonymous mmap chunk of size `max(REGION_BYTES, align_4k(need_bytes + 16))`,
/// links `[new+0] = old_base`, `[new+8] = chunk_size`, updates `[state_ptr+0]` and `[state_ptr+8]`.
pub(in crate::backend::x86_64) fn emit_region_grow_helper(
    enc: &mut Encoder,
    abi: SysAbi,
    use_cache: bool,
    freestanding: bool,
) {
    let min_chunk = if freestanding {
        FREESTANDING_REGION_BYTES
    } else {
        REGION_BYTES
    };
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
    enc.emit_cmp_reg_imm32(Reg::Rax, min_chunk);
    enc.emit(&[0x73, 0x05]); // jae +5
    enc.emit_mov_eax_imm32(min_chunk as u32);
    enc.emit(&[0x48, 0x89, 0x45, 0xE8]); // [rbp - 24] = chunk_size

    let mut have_jumps: Vec<usize> = Vec::new();
    if use_cache && !freestanding && abi.target == Target::LinuxX86_64 {
        // Choose lock-free 4-slot cache: REGION_CACHE_STD for 1 MiB, REGION_CACHE_LARGE otherwise.
        enc.emit_cmp_reg_imm32(Reg::Rax, REGION_BYTES);
        enc.emit(&[0x75, 0x00]); // jne .large_slot
        let jne_large = enc.len() - 1;
        enc.emit_mov_r_imm64(Reg::Rcx, REGION_CACHE_STD as i64);
        enc.emit(&[0xEB, 0x00]); // jmp .try_pop
        let jmp_try_pop = enc.len() - 1;
        let large_slot = enc.len();
        enc.code[jne_large] = (large_slot - (jne_large + 1)) as u8;
        enc.emit_mov_r_imm64(Reg::Rcx, REGION_CACHE_LARGE as i64);
        let try_pop = enc.len();
        enc.code[jmp_try_pop] = (try_pop - (jmp_try_pop + 1)) as u8;

        // Scan up to REGION_CACHE_SLOTS entries for a chunk >= chunk_size.
        for slot_i in 0..REGION_CACHE_SLOTS {
            enc.emit(&[0x31, 0xC0]); // xor eax, eax
            if slot_i == 0 {
                enc.emit(&[0x48, 0x87, 0x01]); // xchg [rcx], rax
            } else {
                enc.emit(&[0x48, 0x87, 0x41, (slot_i * 8) as u8]); // xchg [rcx + slot_i*8], rax
            }
            enc.emit_test_rax_rax();
            enc.emit(&[0x74, 0x00]); // jz .next_slot
            let jz_next = enc.len() - 1;

            enc.emit(&[0x48, 0x8B, 0x50, 0x08]); // mov rdx, [rax + 8] (cached_size)
            enc.emit(&[0x48, 0x3B, 0x55, 0xE8]); // cmp rdx, [rbp - 24]
            enc.emit(&[0x72, 0x00]); // jb .munmap_small
            let jb_small = enc.len() - 1;
            // Cached chunk fits! Preserve its real size in [rbp - 24].
            enc.emit(&[0x48, 0x89, 0x55, 0xE8]); // mov [rbp - 24], rdx
            enc.emit(&[0xE9, 0, 0, 0, 0]); // jmp rel32 .have_chunk
            have_jumps.push(enc.len() - 4);

            let munmap_small = enc.len();
            enc.code[jb_small] = (munmap_small - (jb_small + 1)) as u8;
            enc.emit(&[0x51]); // push rcx
            enc.emit_mov_rr(Reg::Rdi, Reg::Rax);
            enc.emit_mov_rr(Reg::Rsi, Reg::Rdx);
            enc.emit_mov_eax_imm32(abi.sys_munmap);
            enc.emit_syscall();
            enc.emit(&[0x59]); // pop rcx

            let next_slot = enc.len();
            enc.code[jz_next] = (next_slot - (jz_next + 1)) as u8;
        }
        // Cache miss: restore chunk_size into rax and fall through to mmap.
        enc.emit(&[0x48, 0x8B, 0x45, 0xE8]); // mov rax, [rbp - 24] (chunk_size)
    }

    // Allocate new chunk (freestanding hook, VirtualAlloc on Windows, or mmap on POSIX)
    if freestanding {
        enc.emit_mov_rr(Reg::Rdi, Reg::Rax); // size = chunk_size
        enc.emit_call_fixup(FixupTarget::Func("__zev_alloc_pages".to_string()));
        enc.emit_test_rax_rax();
        enc.emit_je_fixup(FixupTarget::Trap);
    } else if abi.target == Target::WindowsX86_64 {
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
        enc.emit_test_rax_rax();
        enc.emit_jle_fixup(FixupTarget::Trap);
    } else {
        enc.emit_mov_rr(Reg::Rsi, Reg::Rax);
        enc.emit_xor_edi_edi();
        enc.emit_mov_edx_imm32(3);
        enc.emit_mov_r10d_imm32(abi.mmap_flags);
        enc.emit_mov_r8_imm64(-1);
        enc.emit_xor_r9d_r9d();
        enc.emit_mov_eax_imm32(abi.sys_mmap);
        enc.emit_syscall();
        enc.emit_test_rax_rax();
        enc.emit_jle_fixup(FixupTarget::Trap);
    }

    if !have_jumps.is_empty() {
        let have_chunk = enc.len();
        for patch in have_jumps {
            let rel = (have_chunk as isize - (patch as isize + 4)) as i32;
            enc.code[patch..patch + 4].copy_from_slice(&rel.to_le_bytes());
        }
    }

    // Link chunk header: [new + 0] = old_base, [new + 8] = chunk_size
    enc.emit(&[0x48, 0x8B, 0x4D, 0xF8]); // rcx = state_ptr
    enc.emit(&[0x48, 0x8B, 0x11]); // rdx = [rcx] (old_base)
    enc.emit(&[0x48, 0x89, 0x10]); // [new + 0] = old_base
    enc.emit(&[0x48, 0x8B, 0x55, 0xE8]); // rdx = chunk_size
    enc.emit(&[0x48, 0x89, 0x50, 0x08]); // [new + 8] = chunk_size
    enc.emit_add_rr(Reg::Rdx, Reg::Rax); // rdx = new + chunk_size (end)
    enc.emit(&[0x48, 0x89, 0x51, 0x10]); // [state_ptr + 16] = end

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

/// Emit `__zev_region_free(rdi: head_chunk)` — releases every linked chunk (`__zev_free_pages`, `VirtualFree`, or `SYS_munmap`).
pub(in crate::backend::x86_64) fn emit_region_free_helper(
    enc: &mut Encoder,
    abi: SysAbi,
    use_cache: bool,
    freestanding: bool,
) {
    if freestanding {
        let loop_top = enc.len();
        enc.emit(&[0x48, 0x85, 0xFF]); // test rdi, rdi
        enc.emit(&[0x74, 0x00]); // jz done
        let jz_done = enc.len() - 1;
        enc.emit(&[0x48, 0x8B, 0x07]); // mov rax, [rdi + 0] (prev)
        enc.emit(&[0x48, 0x8B, 0x77, 0x08]); // mov rsi, [rdi + 8] (size)
        enc.emit(&[0x50]); // push rax (saves prev & aligns rsp to 16 bytes for C call)
        enc.emit_call_fixup(FixupTarget::Func("__zev_free_pages".to_string()));
        enc.emit(&[0x5F]); // pop rdi (prev)
        let rel = (loop_top as isize) - ((enc.len() + 2) as isize);
        enc.emit(&[0xEB, rel as i8 as u8]); // jmp loop_top
        let done = enc.len();
        enc.code[jz_done] = ((done as isize) - ((jz_done + 1) as isize)) as i8 as u8;
        enc.emit_ret();
        return;
    }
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
    enc.emit(&[0x50]); // push rax (save prev across cache/syscall)
    if use_cache && abi.target == Target::LinuxX86_64 {
        // Atomically park chunk in lock-free 4-slot cache; munmap only if all 4 slots are full.
        enc.emit_cmp_reg_imm32(Reg::Rsi, REGION_BYTES);
        enc.emit(&[0x75, 0x00]); // jne .large_slot
        let jne_large = enc.len() - 1;
        enc.emit_mov_r_imm64(Reg::Rcx, REGION_CACHE_STD as i64);
        enc.emit(&[0xEB, 0x00]); // jmp .swap
        let jmp_swap = enc.len() - 1;
        let large_slot = enc.len();
        enc.code[jne_large] = (large_slot - (jne_large + 1)) as u8;
        enc.emit_mov_r_imm64(Reg::Rcx, REGION_CACHE_LARGE as i64);
        let swap = enc.len();
        enc.code[jmp_swap] = (swap - (jmp_swap + 1)) as u8;

        let mut jz_nexts = Vec::with_capacity(REGION_CACHE_SLOTS);
        for slot_i in 0..REGION_CACHE_SLOTS {
            if slot_i == 0 {
                enc.emit(&[0x48, 0x87, 0x39]); // xchg [rcx], rdi
            } else {
                enc.emit(&[0x48, 0x87, 0x79, (slot_i * 8) as u8]); // xchg [rcx + slot_i*8], rdi
            }
            enc.emit(&[0x48, 0x85, 0xFF]); // test rdi, rdi
            enc.emit(&[0x74, 0x00]); // jz .next
            jz_nexts.push(enc.len() - 1);
        }
        // All slots occupied: unmap the final displaced chunk.
        enc.emit(&[0x48, 0x8B, 0x77, 0x08]); // mov rsi, [rdi + 8] (displaced size)
        enc.emit_mov_eax_imm32(abi.sys_munmap);
        enc.emit_syscall();
        let next = enc.len();
        for jz in jz_nexts {
            enc.code[jz] = (next - (jz + 1)) as u8;
        }
    } else {
        enc.emit_mov_eax_imm32(abi.sys_munmap);
        enc.emit_syscall();
    }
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
pub(in crate::backend::x86_64) fn emit_vec_grow_helper(enc: &mut Encoder) {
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
pub(in crate::backend::x86_64) fn emit_sbuf_grow_helper(enc: &mut Encoder) {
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
