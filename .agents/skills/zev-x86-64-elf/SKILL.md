---
name: zev-x86-64-elf
description: >-
  Direct native Linux x86-64-v3 machine code encoding, System V AMD64 ABI,
  register allocation, direct Linux syscalls, and zero-dependency ELF64
  executable emission. Load when implementing or debugging the x86-64 backend,
  assembler/encoder, or ELF64 writer.
---

# Zev Native Backend: x86-64-v3 & ELF64

Zev emits **raw native x86-64 machine code and standalone ELF64 executables directly** — no `as`, no `ld`, no `clang`, no `cc`, no `libc`.

## Target Baseline: `x86-64-v3` (Modern Hardware Only)
- 64-bit long mode only (never emit 32-bit or x87 instructions).
- Baseline extensions available unconditionally: SSE, SSE2, SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT, AVX, AVX2, BMI1, BMI2, FMA, LZCNT, MOVBE.
- Prefer clean, short, modern encodings (e.g. `xor r32, r32` to zero 64-bit reg, `mov`/`lea`, BMI2 shifts, SSE/AVX scalar float ops instead of x87).

## Calling & Syscall Conventions (Linux x86-64)
- **Internal / System V AMD64 ABI:**
  - Integer/pointer args: `rdi`, `rsi`, `rdx`, `rcx`, `r8`, `r9` (then stack)
  - Return value: `rax` (and `rdx` for 16-byte aggregates)
  - Caller-saved: `rax`, `rcx`, `rdx`, `rsi`, `rdi`, `r8`, `r9`, `r10`, `r11`
  - Callee-saved: `rbx`, `rbp`, `r12`, `r13`, `r14`, `r15`
  - **Stack alignment:** `rsp` must be **16-byte aligned before `call`** (i.e. `rsp % 16 == 0` at call site; on function entry `rsp % 16 == 8` due to return address).
- **Direct Linux Syscall ABI (`syscall` instruction):**
  - Number in `rax`
  - Args: `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9` (**note `r10`, NOT `rcx`** — `syscall` clobbers `rcx` and `r11`!)
  - Return value in `rax` (negative `-errno` on error)
  - Core v0 syscalls:
    - `sys_read = 0`
    - `sys_write = 1`
    - `sys_mmap = 9` (`MAP_PRIVATE | MAP_ANONYMOUS = 0x22`, `PROT_READ | PROT_WRITE = 3`, `fd = -1`, `offset = 0`)
    - `sys_munmap = 11`
    - `sys_exit = 60`

## Minimal ELF64 Executable Emitter
Generate a valid, executable ET_EXEC ELF64 directly in memory:
- ELF64 header (64 bytes): magic `\x7fELF`, class 64-bit (`2`), little-endian (`1`), ABI SysV (`0`), `ET_EXEC` (`2`), `EM_X86_64` (`0x3e`), `e_entry = vaddr_base + code_offset`.
- Program headers (`PT_LOAD`, 56 bytes each):
  - Segment 1 (`.text` + `.rodata`): `PF_R | PF_X` (`5`), page-aligned (`0x1000`), base e.g. `0x400000`.
  - Optional Segment 2 (`.data`/`.bss`): `PF_R | PF_W` (`6`), page-aligned if static writable data exists.
- `_start` stub emitted before `main`:
  ```text
  call main          ; rax = exit code
  mov  rdi, rax      ; arg0 = exit code
  mov  eax, 60       ; SYS_exit
  syscall
  ```
- Write bytes to output path and `chmod 0o755` (`std::os::unix::fs::PermissionsExt`).

## Encoder Engineering Discipline
- Write small, named encoder methods (`emit_mov_r64_imm64`, `emit_add_r64_r64`, `emit_jcc_rel32`, `emit_syscall`) — never scatter magic hex bytes in codegen logic.
- Handle branch/call patching cleanly via a `Vec<Fixup>` resolved once all basic blocks are laid out.
- Use signed displacement helpers (`fits_i8`, `fits_i32`) so jumps and stack offsets never silently truncate.
- Verify every new instruction encoding with unit tests against known bytes or `objdump -d`.

## Debugging Checklist
- Wrong exit code / SIGSEGV? Check:
  1. `readelf -h -l <bin>` — valid entry point & aligned `PT_LOAD` segments (`p_offset % 0x1000 == p_vaddr % 0x1000`).
  2. `objdump -d -M intel <bin>` — inspect exact emitted instructions & jump targets.
  3. Stack alignment (`rsp` 16-byte aligned before `call`) and `rbp` frame save/restore symmetry.
  4. `syscall` clobbering `rcx`/`r11` and using `r10` for arg4.
