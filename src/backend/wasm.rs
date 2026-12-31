//! Direct zero-dependency WebAssembly 1.0 (MVP) binary encoder.
//!
//! Targets `wasm32-unknown-unknown` (`--target wasm32`) without LLVM, Clang,
//! or `wasm-ld`. Emits standalone `.wasm` modules exporting linear `memory`,
//! `main` (when present), and every `@export("sym")` function.
//!
//! Every Zev 1-word scalar/bool/f64/f32/ptr lives in an `i64` WASM local.
//! Multi-word slots (`AddrOfSlot`) and lexical `region` arenas bump-allocate
//! inside linear memory via mutable global `0` (`$heap`).

use std::collections::HashMap;

use crate::diag::{Diagnostic, Span};
use crate::ir::*;

const VAL_I32: u8 = 0x7F;
const VAL_I64: u8 = 0x7E;
const FUNC_REF: u8 = 0x70;
const GLOBAL_HEAP: u32 = 0;
const GLOBAL_RET1: u32 = 1;
const GLOBAL_RET2: u32 = 2;

#[derive(Clone, PartialEq, Eq, Hash)]
struct WasmTypeKey {
    params: Vec<u8>,
    ret: Option<u8>,
}

struct TypePool {
    list: Vec<WasmTypeKey>,
    map: HashMap<WasmTypeKey, u32>,
}

impl TypePool {
    fn new() -> Self {
        Self {
            list: Vec::new(),
            map: HashMap::new(),
        }
    }

    fn intern(&mut self, params: Vec<u8>, ret: Option<u8>) -> u32 {
        let key = WasmTypeKey { params, ret };
        if let Some(&idx) = self.map.get(&key) {
            return idx;
        }
        let idx = self.list.len() as u32;
        self.map.insert(key.clone(), idx);
        self.list.push(key);
        idx
    }
}

fn abi_val_ty(t: WasmAbiType) -> u8 {
    if t.is_i32 { VAL_I32 } else { VAL_I64 }
}

fn push_uleb(buf: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        buf.push(b);
        if v == 0 {
            break;
        }
    }
}

fn push_sleb(buf: &mut Vec<u8>, mut v: i64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
        if !done {
            b |= 0x80;
        }
        buf.push(b);
        if done {
            break;
        }
    }
}

fn push_str(buf: &mut Vec<u8>, s: &str) {
    push_uleb(buf, s.len() as u64);
    buf.extend_from_slice(s.as_bytes());
}

fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    push_uleb(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

fn emit_i64_const(c: &mut Vec<u8>, v: i64) {
    c.push(0x42);
    push_sleb(c, v);
}

fn emit_i32_const(c: &mut Vec<u8>, v: i32) {
    c.push(0x41);
    push_sleb(c, v as i64);
}

fn emit_lget(c: &mut Vec<u8>, idx: u32) {
    c.push(0x20);
    push_uleb(c, idx as u64);
}

fn emit_lset(c: &mut Vec<u8>, idx: u32) {
    c.push(0x21);
    push_uleb(c, idx as u64);
}

fn emit_gget(c: &mut Vec<u8>, idx: u32) {
    c.push(0x23);
    push_uleb(c, idx as u64);
}

fn emit_gset(c: &mut Vec<u8>, idx: u32) {
    c.push(0x24);
    push_uleb(c, idx as u64);
}

/// Ensure linear memory covers `[0, end_i32)` bytes, calling `memory.grow` if needed.
/// Preserves `end_i32` on the local stack (`tmp_i32` is NOT clobbered; uses `mem_tmp_i32`).
fn emit_ensure_heap(c: &mut Vec<u8>, need_end_local: u32, cur_pages_local: u32) {
    // if (need_end_local as u32) > (memory.size * 65536) {
    emit_lget(c, need_end_local);
    c.extend_from_slice(&[0x3F, 0x00]); // memory.size (mem 0)
    emit_i32_const(c, 16);
    c.push(0x74); // i32.shl (* 65536)
    c.push(0x4B); // i32.gt_u
    c.extend_from_slice(&[0x04, 0x40]); // if
    // target_pages = ((need_end_local + 65535) >> 16)
    emit_lget(c, need_end_local);
    emit_i32_const(c, 65535);
    c.push(0x6A); // i32.add
    emit_i32_const(c, 16);
    c.push(0x76); // i32.shr_u
    emit_lset(c, cur_pages_local);
    // delta = target_pages - memory.size
    emit_lget(c, cur_pages_local);
    c.extend_from_slice(&[0x3F, 0x00]); // memory.size
    c.push(0x6B); // i32.sub
    c.extend_from_slice(&[0x40, 0x00]); // memory.grow (mem 0)
    emit_i32_const(c, -1);
    c.push(0x46); // i32.eq (OOM -> unreachable)
    c.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]);
    c.push(0x0B); // end if
}

/// Convert an `i64` byte-address local to a 32-bit effective address with `offset` added.
fn emit_addr(c: &mut Vec<u8>, ptr_local: u32, offset: i32) {
    emit_lget(c, ptr_local);
    c.push(0xA7); // i32.wrap_i64
    if offset != 0 {
        emit_i32_const(c, offset);
        c.push(0x6A); // i32.add
    }
}

fn emit_cmp_op(c: &mut Vec<u8>, op: CmpOp) {
    let byte = match op {
        CmpOp::Eq => 0x51,
        CmpOp::NotEq => 0x52,
        CmpOp::Lt => 0x53,
        CmpOp::Gt => 0x55,
        CmpOp::LtEq => 0x57,
        CmpOp::GtEq => 0x59,
    };
    c.push(byte);
    c.push(0xAD); // i64.extend_i32_u
}

fn emit_ucmp_op(c: &mut Vec<u8>, op: CmpOp) {
    let byte = match op {
        CmpOp::Eq => 0x51,
        CmpOp::NotEq => 0x52,
        CmpOp::Lt => 0x54,
        CmpOp::Gt => 0x56,
        CmpOp::LtEq => 0x58,
        CmpOp::GtEq => 0x5A,
    };
    c.push(byte);
    c.push(0xAD); // i64.extend_i32_u
}

fn emit_fcmp_op(c: &mut Vec<u8>, op: CmpOp) {
    let byte = match op {
        CmpOp::Eq => 0x61,
        CmpOp::NotEq => 0x62,
        CmpOp::Lt => 0x63,
        CmpOp::Gt => 0x64,
        CmpOp::LtEq => 0x65,
        CmpOp::GtEq => 0x66,
    };
    c.push(byte);
    c.push(0xAD); // i64.extend_i32_u
}

pub fn compile_module_wasm_with_opts(
    module: &IrModule,
    max_pages: Option<u32>,
) -> Result<Vec<u8>, Vec<Diagnostic>> {
    let mut diags = Vec::new();
    let needs_wasi_fd_write = module.funcs.iter().any(|f| {
        f.blocks.iter().any(|bb| {
            bb.insts
                .iter()
                .any(|inst| matches!(inst, Inst::WriteStr { .. } | Inst::PrintI64 { .. }))
        })
    });
    let wasi_count: u32 = if needs_wasi_fd_write { 1 } else { 0 };
    let import_count: u32 = module.extern_imports.len() as u32;
    let func_base: u32 = wasi_count + import_count;
    let rodata_base: u32 = if needs_wasi_fd_write { 64 } else { 16 };

    let mut types = TypePool::new();
    let wasi_type_idx = if needs_wasi_fd_write {
        Some(types.intern(vec![VAL_I32, VAL_I32, VAL_I32, VAL_I32], Some(VAL_I32)))
    } else {
        None
    };

    let mut import_info: HashMap<&str, (u32, &IrExternImport)> = HashMap::new();
    let mut import_type_indices: Vec<u32> = Vec::with_capacity(module.extern_imports.len());
    for (i, imp) in module.extern_imports.iter().enumerate() {
        let p_tys: Vec<u8> = imp.params.iter().copied().map(abi_val_ty).collect();
        let r_ty = imp.ret.map(abi_val_ty);
        import_type_indices.push(types.intern(p_tys, r_ty));
        import_info.insert(imp.name.as_str(), (wasi_count + i as u32, imp));
    }

    let mut func_idx: HashMap<&str, u32> = HashMap::new();
    let mut def_type_indices: Vec<u32> = Vec::with_capacity(module.funcs.len());
    for (i, f) in module.funcs.iter().enumerate() {
        let p_tys = vec![VAL_I64; f.params.len()];
        let r_ty = if f.ret_ty == IrType::Void {
            None
        } else {
            Some(VAL_I64)
        };
        def_type_indices.push(types.intern(p_tys, r_ty));
        func_idx.insert(f.name.as_str(), func_base + i as u32);
    }

    // Collect indirect-call signatures and referenced function addresses (sorted for determinism).
    let mut indirect_type_map: HashMap<(usize, bool), u32> = HashMap::new();
    let mut table_funcs: Vec<String> = Vec::new();
    for f in &module.funcs {
        for bb in &f.blocks {
            for inst in &bb.insts {
                match inst {
                    Inst::FuncAddr { name, .. } => {
                        if !table_funcs.contains(name) {
                            table_funcs.push(name.clone());
                        }
                    }
                    Inst::CallIndirect { dst, args, .. } => {
                        let key = (args.len(), dst.is_some());
                        indirect_type_map.entry(key).or_insert_with(|| {
                            types.intern(
                                vec![VAL_I64; args.len()],
                                if dst.is_some() { Some(VAL_I64) } else { None },
                            )
                        });
                    }
                    _ => {}
                }
            }
        }
    }
    table_funcs.sort();
    let mut table_slots: HashMap<String, u32> = HashMap::new();
    let mut elem_func_indices: Vec<u32> = Vec::with_capacity(table_funcs.len());
    for name in &table_funcs {
        if let Some(&fidx) = func_idx.get(name.as_str()) {
            let slot = (elem_func_indices.len() + 1) as u32; // 1-based so 0 is invalid
            table_slots.insert(name.clone(), slot);
            elem_func_indices.push(fidx);
        } else {
            diags.push(Diagnostic::new(
                "Z3003",
                format!("wasm32 FuncAddr target '{}' not found", name),
                Span::new(0, 0),
            ));
        }
    }

    // Build typed export trampolines for @export / main functions whose ABI includes i32 params/ret.
    let mut exports: Vec<(String, u8, u32)> = vec![("memory".to_string(), 0x02, 0)];
    let mut tramp_type_indices: Vec<u32> = Vec::new();
    let mut tramp_bodies: Vec<Vec<u8>> = Vec::new();
    let tramp_base = func_base + module.funcs.len() as u32;
    for (i, f) in module.funcs.iter().enumerate() {
        let fidx = func_base + i as u32;
        let export_sym = if let Some(ref sym) = f.export_name {
            Some(sym.clone())
        } else if f.name == "main" {
            Some("main".to_string())
        } else {
            None
        };
        let Some(sym) = export_sym else {
            continue;
        };
        let scalar_ret = matches!(
            f.ret_ty,
            IrType::I64 | IrType::Bool | IrType::Ptr | IrType::Void
        );
        let needs_tramp = scalar_ret
            && f.wasm_params.len() == f.params.len()
            && (f.wasm_params.iter().any(|p| p.is_i32)
                || matches!(f.wasm_ret, Some(r) if r.is_i32));
        if needs_tramp {
            let p_tys: Vec<u8> = f.wasm_params.iter().copied().map(abi_val_ty).collect();
            let r_ty = if f.ret_ty == IrType::Void {
                None
            } else {
                f.wasm_ret.map(abi_val_ty).or(Some(VAL_I64))
            };
            let tidx = types.intern(p_tys, r_ty);
            let mut body = vec![0x00]; // 0 extra locals
            for (pidx, &pabi) in f.wasm_params.iter().enumerate() {
                emit_lget(&mut body, pidx as u32);
                if pabi.is_i32 {
                    body.push(if pabi.is_signed { 0xAC } else { 0xAD });
                }
            }
            body.push(0x10); // call internal fidx
            push_uleb(&mut body, fidx as u64);
            if f.ret_ty != IrType::Void && matches!(f.wasm_ret, Some(r) if r.is_i32) {
                body.push(0xA7); // i32.wrap_i64
            }
            body.push(0x0B); // end
            let tramp_fidx = tramp_base + tramp_bodies.len() as u32;
            tramp_type_indices.push(tidx);
            tramp_bodies.push(body);
            exports.push((sym, 0x00, tramp_fidx));
        } else {
            exports.push((sym, 0x00, fidx));
        }
    }

    // Build rodata data segment starting at `rodata_base` (reserving 0..64 when WASI scratch is used).
    let mut rodata: Vec<u8> = Vec::new();
    let mut str_offsets: Vec<u32> = Vec::with_capacity(module.strings.len());
    for s in &module.strings {
        let off = rodata_base + rodata.len() as u32;
        str_offsets.push(off);
        rodata.extend_from_slice(s);
    }
    let heap_base = (rodata_base as usize + rodata.len() + 7) & !7;
    let initial_pages = 16u32.max(heap_base.div_ceil(65536) as u32);
    if let Some(max) = max_pages
        && max < initial_pages
    {
        diags.push(Diagnostic::new(
            "Z3003",
            format!(
                "wasm max pages ({}) is smaller than required initial pages ({})",
                max, initial_pages
            ),
            Span::new(0, 0),
        ));
    }

    // 1. Type section (deduplicated).
    let mut type_sec = Vec::new();
    push_uleb(&mut type_sec, types.list.len() as u64);
    for t in &types.list {
        type_sec.push(0x60);
        push_uleb(&mut type_sec, t.params.len() as u64);
        type_sec.extend_from_slice(&t.params);
        if let Some(r) = t.ret {
            push_uleb(&mut type_sec, 1);
            type_sec.push(r);
        } else {
            push_uleb(&mut type_sec, 0);
        }
    }

    // 2. Import section (optional WASI fd_write + custom extern "<mod>" imports).
    let mut import_sec = Vec::new();
    let total_imports = wasi_count as usize + module.extern_imports.len();
    if total_imports > 0 {
        push_uleb(&mut import_sec, total_imports as u64);
        if let Some(wt) = wasi_type_idx {
            push_str(&mut import_sec, "wasi_snapshot_preview1");
            push_str(&mut import_sec, "fd_write");
            import_sec.push(0x00); // func import
            push_uleb(&mut import_sec, wt as u64);
        }
        for (imp, &tidx) in module.extern_imports.iter().zip(import_type_indices.iter()) {
            push_str(&mut import_sec, &imp.module);
            push_str(&mut import_sec, &imp.name);
            import_sec.push(0x00); // func import
            push_uleb(&mut import_sec, tidx as u64);
        }
    }

    // 3. Function section (defined functions + optional typed export trampolines).
    let mut func_sec = Vec::new();
    push_uleb(
        &mut func_sec,
        (def_type_indices.len() + tramp_type_indices.len()) as u64,
    );
    for &tidx in def_type_indices.iter().chain(tramp_type_indices.iter()) {
        push_uleb(&mut func_sec, tidx as u64);
    }

    // 4. Optional Table section (only emitted when FuncAddr/CallIndirect uses table slots).
    let mut table_sec = Vec::new();
    if !elem_func_indices.is_empty() {
        let sz = (elem_func_indices.len() + 1) as u64;
        push_uleb(&mut table_sec, 1);
        table_sec.push(FUNC_REF);
        table_sec.push(0x01); // min + max
        push_uleb(&mut table_sec, sz);
        push_uleb(&mut table_sec, sz);
    }

    // 5. Memory section (`initial_pages` initial, optional `max_pages` cap).
    let mut mem_sec = Vec::new();
    push_uleb(&mut mem_sec, 1);
    if let Some(max) = max_pages {
        mem_sec.push(0x01); // min + max
        push_uleb(&mut mem_sec, initial_pages as u64);
        push_uleb(&mut mem_sec, max as u64);
    } else {
        mem_sec.push(0x00); // min only
        push_uleb(&mut mem_sec, initial_pages as u64);
    }

    // 6. Global section (global 0: i32 $heap, global 1: i64 $ret1, global 2: i64 $ret2).
    let mut glob_sec = Vec::new();
    push_uleb(&mut glob_sec, 3);
    glob_sec.push(VAL_I32);
    glob_sec.push(0x01); // mutable
    emit_i32_const(&mut glob_sec, heap_base as i32);
    glob_sec.push(0x0B);
    for _ in 0..2 {
        glob_sec.push(VAL_I64);
        glob_sec.push(0x01); // mutable
        emit_i64_const(&mut glob_sec, 0);
        glob_sec.push(0x0B);
    }

    // 7. Export section (`memory`, `main`, and all `@export("sym")` funcs).
    let mut exp_sec = Vec::new();
    push_uleb(&mut exp_sec, exports.len() as u64);
    for (name, kind, idx) in &exports {
        push_str(&mut exp_sec, name);
        exp_sec.push(*kind);
        push_uleb(&mut exp_sec, *idx as u64);
    }

    // 9. Optional Element section populating table slots 1..=N.
    let mut elem_sec = Vec::new();
    if !elem_func_indices.is_empty() {
        push_uleb(&mut elem_sec, 1);
        elem_sec.push(0x00); // active segment, table 0
        emit_i32_const(&mut elem_sec, 1);
        elem_sec.push(0x0B);
        push_uleb(&mut elem_sec, elem_func_indices.len() as u64);
        for &fidx in &elem_func_indices {
            push_uleb(&mut elem_sec, fidx as u64);
        }
    }

    // 10. Code section (defined functions + export trampolines).
    let mut code_sec = Vec::new();
    push_uleb(
        &mut code_sec,
        (module.funcs.len() + tramp_bodies.len()) as u64,
    );
    for f in &module.funcs {
        let body = emit_func(
            f,
            &func_idx,
            &import_info,
            &table_slots,
            &indirect_type_map,
            &str_offsets,
            &mut diags,
        );
        push_uleb(&mut code_sec, body.len() as u64);
        code_sec.extend_from_slice(&body);
    }
    for body in &tramp_bodies {
        push_uleb(&mut code_sec, body.len() as u64);
        code_sec.extend_from_slice(body);
    }

    if !diags.is_empty() {
        return Err(diags);
    }

    // Assemble final binary (strict Wasm 1.0 MVP section ordering).
    let mut out = Vec::new();
    out.extend_from_slice(b"\0asm\x01\0\0\0");
    push_section(&mut out, 1, &type_sec);
    if total_imports > 0 {
        push_section(&mut out, 2, &import_sec);
    }
    push_section(&mut out, 3, &func_sec);
    if !table_sec.is_empty() {
        push_section(&mut out, 4, &table_sec);
    }
    push_section(&mut out, 5, &mem_sec);
    push_section(&mut out, 6, &glob_sec);
    push_section(&mut out, 7, &exp_sec);
    if !elem_sec.is_empty() {
        push_section(&mut out, 9, &elem_sec);
    }
    push_section(&mut out, 10, &code_sec);

    if !rodata.is_empty() {
        let mut data_sec = Vec::new();
        push_uleb(&mut data_sec, 1);
        data_sec.push(0x00); // active segment, memory 0
        emit_i32_const(&mut data_sec, rodata_base as i32);
        data_sec.push(0x0B); // end offset expr
        push_uleb(&mut data_sec, rodata.len() as u64);
        data_sec.extend_from_slice(&rodata);
        push_section(&mut out, 11, &data_sec);
    }

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn emit_func(
    f: &IrFunc,
    func_idx: &HashMap<&str, u32>,
    import_info: &HashMap<&str, (u32, &IrExternImport)>,
    table_slots: &HashMap<String, u32>,
    indirect_type_map: &HashMap<(usize, bool), u32>,
    str_offsets: &[u32],
    diags: &mut Vec<Diagnostic>,
) -> Vec<u8> {
    let n_params = f.params.len() as u32;
    let n_slots = f.slot_words.len() as u32;
    let n_vregs = f.next_vreg;

    // Local layout:
    //   0 .. n_params                      : params (i64)
    //   n_params .. n_params + n_slots     : slots (i64)
    //   slot_end .. slot_end + n_vregs     : vregs (i64)
    //   pc_local                           : i32
    //   frame_base_local                   : i32
    //   tmp_local                          : i64
    let slot_base = n_params;
    let vreg_base = slot_base + n_slots;
    let pc_local = vreg_base + n_vregs;
    let frame_base_local = pc_local + 1;
    let tmp_i32 = frame_base_local + 1;
    let mem_end_i32 = tmp_i32 + 1;
    let mem_tmp_i32 = mem_end_i32 + 1;
    let tmp_local = mem_tmp_i32 + 1;
    let tmp2_local = tmp_local + 1;
    let tmp3_local = tmp2_local + 1;
    let tmp4_local = tmp3_local + 1;

    let slot_loc = |s: SlotId| slot_base + s.0;
    let vreg_loc = |v: VReg| vreg_base + v.0;

    // Compute shadow-stack offsets for address-taken slots.
    let mut slot_stack_off: HashMap<SlotId, i32> = HashMap::new();
    let mut frame_bytes: i32 = 0;
    for bb in &f.blocks {
        for inst in &bb.insts {
            if let Inst::AddrOfSlot { slot, .. } = *inst
                && !slot_stack_off.contains_key(&slot)
            {
                let words = f.slot_words.get(slot.0 as usize).copied().unwrap_or(1) as i32;
                slot_stack_off.insert(slot, frame_bytes);
                frame_bytes += words * 8;
            }
        }
    }

    let mut c = Vec::new();
    // Prologue: copy params into their slot locals.
    for (pidx, &(_, pslot)) in f.params.iter().enumerate() {
        emit_lget(&mut c, pidx as u32);
        emit_lset(&mut c, slot_loc(pslot));
    }
    if frame_bytes > 0 {
        emit_gget(&mut c, 0);
        emit_lset(&mut c, frame_base_local);
        emit_gget(&mut c, 0);
        emit_i32_const(&mut c, (frame_bytes + 7) & !7);
        c.push(0x6A); // i32.add
        emit_lset(&mut c, mem_end_i32);
        emit_ensure_heap(&mut c, mem_end_i32, mem_tmp_i32);
        emit_lget(&mut c, mem_end_i32);
        emit_gset(&mut c, 0);
    }

    let bb_map: HashMap<BlockId, usize> = f
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();
    let n_blocks = f.blocks.len();

    let emit_ret_epilogue = |c: &mut Vec<u8>| {
        if frame_bytes > 0 {
            emit_lget(c, frame_base_local);
            emit_gset(c, 0);
        }
    };

    let emit_block_body =
        |c: &mut Vec<u8>, bb: &BasicBlock, bidx: usize, diags: &mut Vec<Diagnostic>| {
            for inst in &bb.insts {
                match inst {
                    Inst::ConstInt { dst, val } => {
                        emit_i64_const(c, *val);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::ConstBool { dst, val } => {
                        emit_i64_const(c, if *val { 1 } else { 0 });
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::ConstStrPtr { dst, str_id } => {
                        let off = str_offsets.get(str_id.0 as usize).copied().unwrap_or(16);
                        emit_i64_const(c, off as i64);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::LoadSlot { dst, slot } => {
                        emit_lget(c, slot_loc(*slot));
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::StoreSlot { slot, src } => {
                        emit_lget(c, vreg_loc(*src));
                        emit_lset(c, slot_loc(*slot));
                    }
                    Inst::AddrOfSlot { dst, slot } => {
                        let off = slot_stack_off.get(slot).copied().unwrap_or(0);
                        emit_lget(c, frame_base_local);
                        if off != 0 {
                            emit_i32_const(c, off);
                            c.push(0x6A); // i32.add
                        }
                        c.push(0xAD); // i64.extend_i32_u
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::VolatileLoad { dst, ptr, width } => {
                        emit_addr(c, vreg_loc(*ptr), 0);
                        match *width {
                            1 => c.extend_from_slice(&[0x31, 0x00, 0x00]), // i64.load8_u
                            4 => c.extend_from_slice(&[0x35, 0x00, 0x00]), // i64.load32_u
                            _ => c.extend_from_slice(&[0x29, 0x00, 0x00]), // i64.load
                        }
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::VolatileStore { ptr, src, width } => {
                        emit_addr(c, vreg_loc(*ptr), 0);
                        emit_lget(c, vreg_loc(*src));
                        match *width {
                            1 => c.extend_from_slice(&[0x3C, 0x00, 0x00]), // i64.store8
                            4 => c.extend_from_slice(&[0x3E, 0x00, 0x00]), // i64.store32
                            _ => c.extend_from_slice(&[0x37, 0x00, 0x00]), // i64.store
                        }
                    }
                    Inst::LoadMem { dst, ptr, offset } => {
                        emit_addr(c, vreg_loc(*ptr), *offset);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]); // i64.load align=8 offset=0
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::StoreMem { ptr, offset, src } => {
                        emit_addr(c, vreg_loc(*ptr), *offset);
                        emit_lget(c, vreg_loc(*src));
                        c.extend_from_slice(&[0x37, 0x03, 0x00]); // i64.store align=8 offset=0
                    }
                    Inst::LoadMemN {
                        dst,
                        ptr,
                        offset,
                        width,
                        signed,
                        is_f32,
                    } => {
                        emit_addr(c, vreg_loc(*ptr), *offset);
                        match (*width, *signed, *is_f32) {
                            (1, false, _) => c.extend_from_slice(&[0x31, 0x00, 0x00]),
                            (1, true, _) => c.extend_from_slice(&[0x30, 0x00, 0x00]),
                            (2, false, _) => c.extend_from_slice(&[0x33, 0x00, 0x00]),
                            (2, true, _) => c.extend_from_slice(&[0x32, 0x00, 0x00]),
                            (4, _, true) => {
                                c.extend_from_slice(&[0x2A, 0x00, 0x00]); // f32.load align=1
                                c.push(0xBB); // f64.promote_f32
                                c.push(0xBD); // i64.reinterpret_f64
                            }
                            (4, false, false) => c.extend_from_slice(&[0x35, 0x00, 0x00]),
                            (4, true, false) => c.extend_from_slice(&[0x34, 0x00, 0x00]),
                            _ => c.extend_from_slice(&[0x29, 0x00, 0x00]),
                        }
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::StoreMemN {
                        ptr,
                        offset,
                        src,
                        width,
                        is_f32,
                    } => {
                        emit_addr(c, vreg_loc(*ptr), *offset);
                        emit_lget(c, vreg_loc(*src));
                        match (*width, *is_f32) {
                            (1, _) => c.extend_from_slice(&[0x3C, 0x00, 0x00]),
                            (2, _) => c.extend_from_slice(&[0x3D, 0x00, 0x00]),
                            (4, true) => {
                                c.push(0xBF); // f64.reinterpret_i64
                                c.push(0xB6); // f32.demote_f64
                                c.extend_from_slice(&[0x38, 0x00, 0x00]); // f32.store align=1
                            }
                            (4, false) => c.extend_from_slice(&[0x3E, 0x00, 0x00]),
                            _ => c.extend_from_slice(&[0x37, 0x00, 0x00]),
                        }
                    }
                    Inst::Add { dst, lhs, rhs, .. } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x7C);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Sub { dst, lhs, rhs, .. } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x7D);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Mul { dst, lhs, rhs, .. } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x7E);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::UDiv { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x80); // i64.div_u
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::URem { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x82); // i64.rem_u
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::UCmp { dst, op, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        emit_ucmp_op(c, *op);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Div { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x7F);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Rem { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x81);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Neg { dst, src } => {
                        emit_i64_const(c, 0);
                        emit_lget(c, vreg_loc(*src));
                        c.push(0x7D);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Not { dst, src } => {
                        emit_lget(c, vreg_loc(*src));
                        c.push(0x50); // i64.eqz
                        c.push(0xAD); // i64.extend_i32_u
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::BitAnd { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x83);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::BitOr { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x84);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::BitXor { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x85);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Shl { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x86);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Shr { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x87);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::UShr { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0x88);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::RotR32 { dst, src, bits } => {
                        emit_lget(c, vreg_loc(*src));
                        c.push(0xA7); // i32.wrap_i64
                        emit_i32_const(c, *bits as i32);
                        c.push(0x78); // i32.rotr
                        c.push(0xAD); // i64.extend_i32_u
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Cmp { dst, op, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        emit_lget(c, vreg_loc(*rhs));
                        emit_cmp_op(c, *op);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::FNeg { dst, src } => {
                        emit_lget(c, vreg_loc(*src));
                        c.push(0xBF);
                        c.push(0x9A);
                        c.push(0xBD);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::FAdd { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        c.push(0xBF);
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0xBF);
                        c.push(0xA0);
                        c.push(0xBD);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::FSub { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        c.push(0xBF);
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0xBF);
                        c.push(0xA1);
                        c.push(0xBD);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::FMul { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        c.push(0xBF);
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0xBF);
                        c.push(0xA2);
                        c.push(0xBD);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::FDiv { dst, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        c.push(0xBF);
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0xBF);
                        c.push(0xA3);
                        c.push(0xBD);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::FCmp { dst, op, lhs, rhs } => {
                        emit_lget(c, vreg_loc(*lhs));
                        c.push(0xBF);
                        emit_lget(c, vreg_loc(*rhs));
                        c.push(0xBF);
                        emit_fcmp_op(c, *op);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::Cast { dst, kind, src } => {
                        emit_lget(c, vreg_loc(*src));
                        match kind {
                            CastKind::Identity => {}
                            CastKind::TruncU8 => {
                                emit_i64_const(c, 0xFF);
                                c.push(0x83);
                            }
                            CastKind::SignI8 => {
                                emit_i64_const(c, 56);
                                c.push(0x86);
                                emit_i64_const(c, 56);
                                c.push(0x87);
                            }
                            CastKind::TruncU16 => {
                                emit_i64_const(c, 0xFFFF);
                                c.push(0x83);
                            }
                            CastKind::SignI16 => {
                                emit_i64_const(c, 48);
                                c.push(0x86);
                                emit_i64_const(c, 48);
                                c.push(0x87);
                            }
                            CastKind::TruncU32 => {
                                emit_i64_const(c, 0xFFFF_FFFF);
                                c.push(0x83);
                            }
                            CastKind::SignI32 => {
                                emit_i64_const(c, 32);
                                c.push(0x86);
                                emit_i64_const(c, 32);
                                c.push(0x87);
                            }
                            CastKind::IntToF64 => {
                                c.push(0xB9); // f64.convert_i64_s
                                c.push(0xBD); // i64.reinterpret_f64
                            }
                            CastKind::F64ToInt => {
                                c.push(0xBF); // f64.reinterpret_i64
                                c.push(0xB0); // i64.trunc_f64_s
                            }
                            CastKind::RoundF32 => {
                                c.push(0xBF); // f64.reinterpret_i64
                                c.push(0xB6); // f32.demote_f64
                                c.push(0xBB); // f64.promote_f32
                                c.push(0xBD); // i64.reinterpret_f64
                            }
                        }
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::RegionEnter { state_slot } => {
                        emit_gget(c, 0);
                        c.push(0xAD); // i64.extend_i32_u
                        emit_lset(c, slot_loc(*state_slot));
                    }
                    Inst::RegionAlloc { dst, size, .. } => {
                        let aligned = (*size + 7) & !7;
                        emit_gget(c, 0);
                        c.push(0xAD);
                        emit_lset(c, vreg_loc(*dst));
                        emit_gget(c, 0);
                        emit_i32_const(c, aligned);
                        c.push(0x6A);
                        emit_lset(c, mem_end_i32);
                        emit_ensure_heap(c, mem_end_i32, mem_tmp_i32);
                        emit_lget(c, mem_end_i32);
                        emit_gset(c, 0);
                    }
                    Inst::RegionExit { state_slot } => {
                        emit_lget(c, slot_loc(*state_slot));
                        c.push(0xA7); // i32.wrap_i64
                        emit_gset(c, 0);
                    }
                    Inst::Call { dst, callee, args } => {
                        if let Some(&(imp_idx, imp)) = import_info.get(callee.as_str()) {
                            for (ai, a) in args.iter().enumerate() {
                                emit_lget(c, vreg_loc(*a));
                                if imp.params.get(ai).is_some_and(|p| p.is_i32) {
                                    c.push(0xA7); // i32.wrap_i64
                                }
                            }
                            c.push(0x10);
                            push_uleb(c, imp_idx as u64);
                            if let Some(d) = dst {
                                if let Some(ret) = imp.ret {
                                    if ret.is_i32 {
                                        c.push(if ret.is_signed { 0xAC } else { 0xAD });
                                    }
                                    emit_lset(c, vreg_loc(*d));
                                } else {
                                    emit_i64_const(c, 0);
                                    emit_lset(c, vreg_loc(*d));
                                }
                            } else if imp.ret.is_some() {
                                c.push(0x1A); // drop unused return value
                            }
                            continue;
                        }
                        let Some(&target_idx) = func_idx.get(callee.as_str()) else {
                            diags.push(Diagnostic::new(
                                "Z3003",
                                format!(
                                    "wasm32 backend cannot call external/unknown function '{}'",
                                    callee
                                ),
                                Span::new(0, 0),
                            ));
                            continue;
                        };
                        for a in args {
                            emit_lget(c, vreg_loc(*a));
                        }
                        c.push(0x10);
                        push_uleb(c, target_idx as u64);
                        if let Some(d) = dst {
                            emit_lset(c, vreg_loc(*d));
                        }
                    }
                    Inst::Call2 {
                        dst_tag,
                        dst_val,
                        callee,
                        args,
                    } => {
                        let Some(&target_idx) = func_idx.get(callee.as_str()) else {
                            diags.push(Diagnostic::new(
                                "Z3003",
                                format!(
                                    "wasm32 backend cannot call external/unknown function '{}'",
                                    callee
                                ),
                                Span::new(0, 0),
                            ));
                            continue;
                        };
                        for a in args {
                            emit_lget(c, vreg_loc(*a));
                        }
                        c.push(0x10);
                        push_uleb(c, target_idx as u64);
                        emit_lset(c, vreg_loc(*dst_tag));
                        emit_gget(c, GLOBAL_RET1);
                        emit_lset(c, vreg_loc(*dst_val));
                    }
                    Inst::Call3 {
                        dst_tag,
                        dst_ptr,
                        dst_len,
                        callee,
                        args,
                    } => {
                        let Some(&target_idx) = func_idx.get(callee.as_str()) else {
                            diags.push(Diagnostic::new(
                                "Z3003",
                                format!(
                                    "wasm32 backend cannot call external/unknown function '{}'",
                                    callee
                                ),
                                Span::new(0, 0),
                            ));
                            continue;
                        };
                        for a in args {
                            emit_lget(c, vreg_loc(*a));
                        }
                        c.push(0x10);
                        push_uleb(c, target_idx as u64);
                        emit_lset(c, vreg_loc(*dst_tag));
                        emit_gget(c, GLOBAL_RET1);
                        emit_lset(c, vreg_loc(*dst_ptr));
                        emit_gget(c, GLOBAL_RET2);
                        emit_lset(c, vreg_loc(*dst_len));
                    }
                    Inst::FuncAddr { dst, name } => {
                        let slot = table_slots.get(name).copied().unwrap_or(0);
                        emit_i64_const(c, slot as i64);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::CallIndirect {
                        dst,
                        callee_ptr,
                        args,
                    } => {
                        let key = (args.len(), dst.is_some());
                        let tidx = indirect_type_map.get(&key).copied().unwrap_or(0);
                        for a in args {
                            emit_lget(c, vreg_loc(*a));
                        }
                        emit_lget(c, vreg_loc(*callee_ptr));
                        c.push(0xA7); // i32.wrap_i64
                        c.push(0x11); // call_indirect
                        push_uleb(c, tidx as u64);
                        c.push(0x00); // table 0
                        if let Some(d) = dst {
                            emit_lset(c, vreg_loc(*d));
                        }
                    }
                    Inst::StrEq {
                        dst,
                        a_ptr,
                        a_len,
                        b_ptr,
                        b_len,
                    } => {
                        emit_lget(c, vreg_loc(*a_len));
                        emit_lget(c, vreg_loc(*b_len));
                        c.push(0x52); // i64.ne
                        c.extend_from_slice(&[0x04, 0x40]); // if a_len != b_len
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp2_local);
                        c.push(0x05); // else
                        emit_i64_const(c, 1);
                        emit_lset(c, tmp2_local);
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp_local);
                        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]); // block $done { loop $lp {
                        emit_lget(c, tmp_local);
                        emit_lget(c, vreg_loc(*a_len));
                        c.push(0x5A); // i64.ge_u
                        c.extend_from_slice(&[0x0D, 0x01]); // br_if $done
                        emit_lget(c, vreg_loc(*a_ptr));
                        c.push(0xA7);
                        emit_lget(c, tmp_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        c.extend_from_slice(&[0x31, 0x00, 0x00]); // i64.load8_u
                        emit_lget(c, vreg_loc(*b_ptr));
                        c.push(0xA7);
                        emit_lget(c, tmp_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        c.extend_from_slice(&[0x31, 0x00, 0x00]); // i64.load8_u
                        c.push(0x52); // i64.ne
                        c.extend_from_slice(&[0x04, 0x40]); // if byte mismatch
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x0C, 0x02]); // br $done
                        c.push(0x0B); // end if
                        emit_lget(c, tmp_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C); // i64.add
                        emit_lset(c, tmp_local);
                        c.extend_from_slice(&[0x0C, 0x00, 0x0B, 0x0B]); // br $lp; end; end
                        c.push(0x0B); // end outer if
                        emit_lget(c, tmp2_local);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::StrByteAt { dst, ptr, len, idx } => {
                        emit_lget(c, vreg_loc(*idx));
                        emit_lget(c, vreg_loc(*len));
                        c.push(0x5A); // i64.ge_u
                        c.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]); // trap if oob
                        emit_lget(c, vreg_loc(*ptr));
                        c.push(0xA7);
                        emit_lget(c, vreg_loc(*idx));
                        c.push(0xA7);
                        c.push(0x6A);
                        c.extend_from_slice(&[0x31, 0x00, 0x00]); // i64.load8_u
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::StrSlice {
                        dst_ptr,
                        dst_len,
                        ptr,
                        len,
                        start,
                        end,
                    } => {
                        emit_lget(c, vreg_loc(*end));
                        emit_lget(c, vreg_loc(*len));
                        c.push(0x56); // i64.gt_u
                        c.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]);
                        emit_lget(c, vreg_loc(*start));
                        emit_lget(c, vreg_loc(*end));
                        c.push(0x56); // i64.gt_u
                        c.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]);
                        emit_lget(c, vreg_loc(*ptr));
                        emit_lget(c, vreg_loc(*start));
                        c.push(0x7C); // i64.add
                        emit_lset(c, vreg_loc(*dst_ptr));
                        emit_lget(c, vreg_loc(*end));
                        emit_lget(c, vreg_loc(*start));
                        c.push(0x7D); // i64.sub
                        emit_lset(c, vreg_loc(*dst_len));
                    }
                    Inst::SBufNew { dst, cap, .. } => {
                        emit_gget(c, GLOBAL_HEAP);
                        c.push(0xAD);
                        emit_lset(c, vreg_loc(*dst));
                        emit_gget(c, GLOBAL_HEAP);
                        emit_i32_const(c, 32);
                        c.push(0x6A);
                        emit_lset(c, tmp_i32); // data_ptr
                        emit_lget(c, tmp_i32);
                        emit_lget(c, vreg_loc(*cap));
                        c.push(0xA7);
                        c.push(0x6A);
                        emit_i32_const(c, 7);
                        c.push(0x6A);
                        emit_i32_const(c, !7);
                        c.push(0x71);
                        emit_lset(c, mem_end_i32);
                        emit_ensure_heap(c, mem_end_i32, mem_tmp_i32);
                        emit_lget(c, mem_end_i32);
                        emit_gset(c, GLOBAL_HEAP);
                        // 32-byte header: { data_ptr, len=0, cap, region_state=0 }
                        emit_addr(c, vreg_loc(*dst), 0);
                        emit_lget(c, tmp_i32);
                        c.push(0xAD);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_addr(c, vreg_loc(*dst), 8);
                        emit_i64_const(c, 0);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_addr(c, vreg_loc(*dst), 16);
                        emit_lget(c, vreg_loc(*cap));
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_addr(c, vreg_loc(*dst), 24);
                        emit_i64_const(c, 0);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                    }
                    Inst::SBufClear { buf_ptr } => {
                        emit_addr(c, vreg_loc(*buf_ptr), 8);
                        emit_i64_const(c, 0);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                    }
                    Inst::SBufAsStr {
                        dst_ptr,
                        dst_len,
                        buf_ptr,
                    } => {
                        emit_addr(c, vreg_loc(*buf_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, vreg_loc(*dst_ptr));
                        emit_addr(c, vreg_loc(*buf_ptr), 8);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, vreg_loc(*dst_len));
                    }
                    Inst::SBufPushStr {
                        buf_ptr,
                        str_ptr,
                        str_len,
                    } => {
                        // tmp_local = len, tmp2_local = cap, tmp3_local = new_len
                        emit_addr(c, vreg_loc(*buf_ptr), 8);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, tmp_local);
                        emit_addr(c, vreg_loc(*buf_ptr), 16);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, tmp2_local);
                        emit_lget(c, tmp_local);
                        emit_lget(c, vreg_loc(*str_len));
                        c.push(0x7C); // i64.add
                        emit_lset(c, tmp3_local);
                        // if new_len >u cap { grow }
                        emit_lget(c, tmp3_local);
                        emit_lget(c, tmp2_local);
                        c.push(0x56); // i64.gt_u
                        c.extend_from_slice(&[0x04, 0x40]);
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 2);
                        c.push(0x7E);
                        emit_lset(c, tmp2_local);
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 64);
                        c.push(0x54); // lt_u
                        c.extend_from_slice(&[0x04, 0x40]);
                        emit_i64_const(c, 64);
                        emit_lset(c, tmp2_local);
                        c.push(0x0B);
                        emit_lget(c, tmp2_local);
                        emit_lget(c, tmp3_local);
                        c.push(0x54); // lt_u
                        c.extend_from_slice(&[0x04, 0x40]);
                        emit_lget(c, tmp3_local);
                        emit_lset(c, tmp2_local);
                        c.push(0x0B);
                        emit_gget(c, GLOBAL_HEAP);
                        emit_lset(c, tmp_i32); // new_data
                        emit_gget(c, GLOBAL_HEAP);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        emit_i32_const(c, 7);
                        c.push(0x6A);
                        emit_i32_const(c, !7);
                        c.push(0x71);
                        emit_lset(c, mem_end_i32);
                        emit_ensure_heap(c, mem_end_i32, mem_tmp_i32);
                        emit_lget(c, mem_end_i32);
                        emit_gset(c, GLOBAL_HEAP);
                        // Copy old len bytes
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp4_local);
                        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
                        emit_lget(c, tmp4_local);
                        emit_lget(c, tmp_local);
                        c.push(0x5A); // ge_u
                        c.extend_from_slice(&[0x0D, 0x01]);
                        emit_lget(c, tmp_i32);
                        emit_lget(c, tmp4_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        emit_addr(c, vreg_loc(*buf_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, tmp4_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        c.extend_from_slice(&[0x31, 0x00, 0x00, 0x3C, 0x00, 0x00]);
                        emit_lget(c, tmp4_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        emit_lset(c, tmp4_local);
                        c.extend_from_slice(&[0x0C, 0x00, 0x0B, 0x0B]);
                        emit_addr(c, vreg_loc(*buf_ptr), 0);
                        emit_lget(c, tmp_i32);
                        c.push(0xAD);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_addr(c, vreg_loc(*buf_ptr), 16);
                        emit_lget(c, tmp2_local);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        c.push(0x0B); // end grow
                        // Copy str_len bytes from str_ptr to data_ptr + len
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp4_local);
                        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
                        emit_lget(c, tmp4_local);
                        emit_lget(c, vreg_loc(*str_len));
                        c.push(0x5A); // ge_u
                        c.extend_from_slice(&[0x0D, 0x01]);
                        emit_addr(c, vreg_loc(*buf_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, tmp_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        emit_lget(c, tmp4_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        emit_lget(c, vreg_loc(*str_ptr));
                        c.push(0xA7);
                        emit_lget(c, tmp4_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        c.extend_from_slice(&[0x31, 0x00, 0x00, 0x3C, 0x00, 0x00]);
                        emit_lget(c, tmp4_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        emit_lset(c, tmp4_local);
                        c.extend_from_slice(&[0x0C, 0x00, 0x0B, 0x0B]);
                        emit_addr(c, vreg_loc(*buf_ptr), 8);
                        emit_lget(c, tmp3_local);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                    }
                    Inst::SBufPushByte { buf_ptr, byte } => {
                        emit_addr(c, vreg_loc(*buf_ptr), 8);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, tmp_local); // len
                        emit_addr(c, vreg_loc(*buf_ptr), 16);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, tmp2_local); // cap
                        emit_lget(c, tmp_local);
                        emit_lget(c, tmp2_local);
                        c.push(0x5A); // ge_u
                        c.extend_from_slice(&[0x04, 0x40]);
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 2);
                        c.push(0x7E);
                        emit_lset(c, tmp2_local);
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 64);
                        c.push(0x54);
                        c.extend_from_slice(&[0x04, 0x40]);
                        emit_i64_const(c, 64);
                        emit_lset(c, tmp2_local);
                        c.push(0x0B);
                        emit_gget(c, GLOBAL_HEAP);
                        emit_lset(c, tmp_i32);
                        emit_gget(c, GLOBAL_HEAP);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        emit_i32_const(c, 7);
                        c.push(0x6A);
                        emit_i32_const(c, !7);
                        c.push(0x71);
                        emit_lset(c, mem_end_i32);
                        emit_ensure_heap(c, mem_end_i32, mem_tmp_i32);
                        emit_lget(c, mem_end_i32);
                        emit_gset(c, GLOBAL_HEAP);
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp4_local);
                        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
                        emit_lget(c, tmp4_local);
                        emit_lget(c, tmp_local);
                        c.push(0x5A);
                        c.extend_from_slice(&[0x0D, 0x01]);
                        emit_lget(c, tmp_i32);
                        emit_lget(c, tmp4_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        emit_addr(c, vreg_loc(*buf_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, tmp4_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        c.extend_from_slice(&[0x31, 0x00, 0x00, 0x3C, 0x00, 0x00]);
                        emit_lget(c, tmp4_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        emit_lset(c, tmp4_local);
                        c.extend_from_slice(&[0x0C, 0x00, 0x0B, 0x0B]);
                        emit_addr(c, vreg_loc(*buf_ptr), 0);
                        emit_lget(c, tmp_i32);
                        c.push(0xAD);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_addr(c, vreg_loc(*buf_ptr), 16);
                        emit_lget(c, tmp2_local);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        c.push(0x0B); // end grow
                        emit_addr(c, vreg_loc(*buf_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, tmp_local);
                        c.push(0xA7);
                        c.push(0x6A);
                        emit_lget(c, vreg_loc(*byte));
                        c.extend_from_slice(&[0x3C, 0x00, 0x00]);
                        emit_addr(c, vreg_loc(*buf_ptr), 8);
                        emit_lget(c, tmp_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                    }
                    Inst::PtrReadU8 { dst, ptr } => {
                        emit_addr(c, vreg_loc(*ptr), 0);
                        c.extend_from_slice(&[0x31, 0x00, 0x00]); // i64.load8_u align=1 offset=0
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::BoundsCheck { idx, len } => {
                        emit_lget(c, vreg_loc(*idx));
                        emit_lget(c, vreg_loc(*len));
                        c.push(0x54); // i64.lt_u
                        c.push(0x45); // i32.eqz
                        c.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]); // if { unreachable }
                    }
                    Inst::VecNew {
                        dst, cap, is_u8, ..
                    } => {
                        emit_gget(c, 0);
                        c.push(0xAD);
                        emit_lset(c, vreg_loc(*dst));
                        emit_gget(c, 0);
                        emit_i32_const(c, 32);
                        c.push(0x6A);
                        emit_lset(c, tmp_i32);
                        emit_lget(c, tmp_i32);
                        emit_lget(c, vreg_loc(*cap));
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        emit_i32_const(c, 7);
                        c.push(0x6A);
                        emit_i32_const(c, !7);
                        c.push(0x71);
                        emit_lset(c, mem_end_i32);
                        emit_ensure_heap(c, mem_end_i32, mem_tmp_i32);
                        emit_lget(c, mem_end_i32);
                        emit_gset(c, 0);
                        emit_addr(c, vreg_loc(*dst), 0);
                        emit_lget(c, tmp_i32);
                        c.push(0xAD);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_addr(c, vreg_loc(*dst), 8);
                        emit_i64_const(c, 0);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_addr(c, vreg_loc(*dst), 16);
                        emit_lget(c, vreg_loc(*cap));
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                    }
                    Inst::VecLen { dst, vec_ptr } => {
                        emit_addr(c, vreg_loc(*vec_ptr), 8);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::VecCap { dst, vec_ptr } => {
                        emit_addr(c, vreg_loc(*vec_ptr), 16);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::VecClear { vec_ptr } => {
                        emit_addr(c, vreg_loc(*vec_ptr), 8);
                        emit_i64_const(c, 0);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                    }
                    Inst::VecPush {
                        vec_ptr,
                        val,
                        is_u8,
                    } => {
                        emit_addr(c, vreg_loc(*vec_ptr), 8);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, tmp_local);
                        emit_addr(c, vreg_loc(*vec_ptr), 16);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, tmp2_local);
                        emit_lget(c, tmp_local);
                        emit_lget(c, tmp2_local);
                        c.push(0x5A); // i64.ge_u
                        c.extend_from_slice(&[0x04, 0x40]);
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 2);
                        c.push(0x7E);
                        emit_lset(c, tmp2_local);
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 8);
                        c.push(0x54);
                        c.extend_from_slice(&[0x04, 0x40]);
                        emit_i64_const(c, 8);
                        emit_lset(c, tmp2_local);
                        c.push(0x0B);
                        emit_gget(c, 0);
                        emit_lset(c, tmp_i32);
                        emit_gget(c, 0);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        emit_i32_const(c, 7);
                        c.push(0x6A);
                        emit_i32_const(c, !7);
                        c.push(0x71);
                        emit_lset(c, mem_end_i32);
                        emit_ensure_heap(c, mem_end_i32, mem_tmp_i32);
                        emit_lget(c, mem_end_i32);
                        emit_gset(c, 0);
                        emit_addr(c, vreg_loc(*vec_ptr), 16);
                        emit_lget(c, tmp2_local);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
                        emit_lget(c, tmp2_local);
                        emit_lget(c, tmp_local);
                        c.push(0x5A); // i64.ge_u
                        c.extend_from_slice(&[0x0D, 0x01]);
                        emit_lget(c, tmp_i32);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        emit_addr(c, vreg_loc(*vec_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        if *is_u8 {
                            c.extend_from_slice(&[0x31, 0x00, 0x00, 0x3C, 0x00, 0x00]);
                        } else {
                            c.extend_from_slice(&[0x29, 0x03, 0x00, 0x37, 0x03, 0x00]);
                        }
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x0C, 0x00, 0x0B, 0x0B]);
                        emit_addr(c, vreg_loc(*vec_ptr), 0);
                        emit_lget(c, tmp_i32);
                        c.push(0xAD);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        c.push(0x0B);
                        emit_addr(c, vreg_loc(*vec_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, tmp_local);
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        emit_lget(c, vreg_loc(*val));
                        if *is_u8 {
                            c.extend_from_slice(&[0x3C, 0x00, 0x00]);
                        } else {
                            c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        }
                        emit_addr(c, vreg_loc(*vec_ptr), 8);
                        emit_lget(c, tmp_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                    }
                    Inst::VecGet {
                        dst,
                        vec_ptr,
                        idx,
                        is_u8,
                        checked,
                    } => {
                        if *checked {
                            emit_lget(c, vreg_loc(*idx));
                            emit_addr(c, vreg_loc(*vec_ptr), 8);
                            c.extend_from_slice(&[0x29, 0x03, 0x00]);
                            c.push(0x54);
                            c.push(0x45);
                            c.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]);
                        }
                        emit_addr(c, vreg_loc(*vec_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, vreg_loc(*idx));
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        if *is_u8 {
                            c.extend_from_slice(&[0x31, 0x00, 0x00]);
                        } else {
                            c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        }
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::VecSet {
                        vec_ptr,
                        idx,
                        val,
                        is_u8,
                        checked,
                    } => {
                        if *checked {
                            emit_lget(c, vreg_loc(*idx));
                            emit_addr(c, vreg_loc(*vec_ptr), 8);
                            c.extend_from_slice(&[0x29, 0x03, 0x00]);
                            c.push(0x54);
                            c.push(0x45);
                            c.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]);
                        }
                        emit_addr(c, vreg_loc(*vec_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, vreg_loc(*idx));
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        emit_lget(c, vreg_loc(*val));
                        if *is_u8 {
                            c.extend_from_slice(&[0x3C, 0x00, 0x00]);
                        } else {
                            c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        }
                    }
                    Inst::VecPop {
                        dst,
                        vec_ptr,
                        is_u8,
                    } => {
                        emit_addr(c, vreg_loc(*vec_ptr), 8);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        emit_lset(c, tmp_local);
                        emit_lget(c, tmp_local);
                        c.push(0x50);
                        c.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]);
                        emit_lget(c, tmp_local);
                        emit_i64_const(c, 1);
                        c.push(0x7D);
                        emit_lset(c, tmp_local);
                        emit_addr(c, vreg_loc(*vec_ptr), 8);
                        emit_lget(c, tmp_local);
                        c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        emit_addr(c, vreg_loc(*vec_ptr), 0);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xA7);
                        emit_lget(c, tmp_local);
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        if *is_u8 {
                            c.extend_from_slice(&[0x31, 0x00, 0x00]);
                        } else {
                            c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        }
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::LoadIdx {
                        dst,
                        base,
                        idx,
                        is_u8,
                    } => {
                        emit_lget(c, vreg_loc(*base));
                        c.push(0xA7);
                        emit_lget(c, vreg_loc(*idx));
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        if *is_u8 {
                            c.extend_from_slice(&[0x31, 0x00, 0x00]);
                        } else {
                            c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        }
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::StoreIdx {
                        base,
                        idx,
                        val,
                        is_u8,
                    } => {
                        emit_lget(c, vreg_loc(*base));
                        c.push(0xA7);
                        emit_lget(c, vreg_loc(*idx));
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        emit_lget(c, vreg_loc(*val));
                        if *is_u8 {
                            c.extend_from_slice(&[0x3C, 0x00, 0x00]);
                        } else {
                            c.extend_from_slice(&[0x37, 0x03, 0x00]);
                        }
                    }
                    Inst::VecSumI64 { dst, base, len } => {
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp_local);
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
                        emit_lget(c, tmp2_local);
                        emit_lget(c, vreg_loc(*len));
                        c.push(0x59);
                        c.extend_from_slice(&[0x0D, 0x01]);
                        emit_lget(c, tmp_local);
                        emit_lget(c, vreg_loc(*base));
                        c.push(0xA7);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        emit_i32_const(c, 3);
                        c.push(0x74);
                        c.push(0x6A);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0x7C);
                        emit_lset(c, tmp_local);
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x0C, 0x00, 0x0B, 0x0B]);
                        emit_lget(c, tmp_local);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::VecSumF64 { dst, base, len } => {
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp_local);
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
                        emit_lget(c, tmp2_local);
                        emit_lget(c, vreg_loc(*len));
                        c.push(0x59);
                        c.extend_from_slice(&[0x0D, 0x01]);
                        emit_lget(c, tmp_local);
                        c.push(0xBF);
                        emit_lget(c, vreg_loc(*base));
                        c.push(0xA7);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        emit_i32_const(c, 3);
                        c.push(0x74);
                        c.push(0x6A);
                        c.extend_from_slice(&[0x29, 0x03, 0x00]);
                        c.push(0xBF);
                        c.push(0xA0);
                        c.push(0xBD);
                        emit_lset(c, tmp_local);
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x0C, 0x00, 0x0B, 0x0B]);
                        emit_lget(c, tmp_local);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::VecCopy {
                        dst_base,
                        src_base,
                        len,
                        is_u8,
                    } => {
                        emit_i64_const(c, 0);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
                        emit_lget(c, tmp2_local);
                        emit_lget(c, vreg_loc(*len));
                        c.push(0x59);
                        c.extend_from_slice(&[0x0D, 0x01]);
                        emit_lget(c, vreg_loc(*dst_base));
                        c.push(0xA7);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        emit_lget(c, vreg_loc(*src_base));
                        c.push(0xA7);
                        emit_lget(c, tmp2_local);
                        c.push(0xA7);
                        if !*is_u8 {
                            emit_i32_const(c, 3);
                            c.push(0x74);
                        }
                        c.push(0x6A);
                        if *is_u8 {
                            c.extend_from_slice(&[0x31, 0x00, 0x00, 0x3C, 0x00, 0x00]);
                        } else {
                            c.extend_from_slice(&[0x29, 0x03, 0x00, 0x37, 0x03, 0x00]);
                        }
                        emit_lget(c, tmp2_local);
                        emit_i64_const(c, 1);
                        c.push(0x7C);
                        emit_lset(c, tmp2_local);
                        c.extend_from_slice(&[0x0C, 0x00, 0x0B, 0x0B]);
                    }
                    Inst::WriteStr { dst, fd, ptr, len } => {
                        // iovec at linear memory 0..8, nwritten at 8..12.
                        emit_i32_const(c, 0);
                        emit_lget(c, vreg_loc(*ptr));
                        c.push(0xA7); // i32.wrap_i64
                        c.extend_from_slice(&[0x36, 0x02, 0x00]); // i32.store
                        emit_i32_const(c, 4);
                        emit_lget(c, vreg_loc(*len));
                        c.push(0xA7); // i32.wrap_i64
                        c.extend_from_slice(&[0x36, 0x02, 0x00]); // i32.store
                        emit_i32_const(c, *fd);
                        emit_i32_const(c, 0);
                        emit_i32_const(c, 1);
                        emit_i32_const(c, 8);
                        c.extend_from_slice(&[0x10, 0x00]); // call wasi fd_write (func 0)
                        c.push(0x45); // i32.eqz (errno == 0)
                        c.extend_from_slice(&[0x04, VAL_I64]);
                        emit_i32_const(c, 8);
                        c.extend_from_slice(&[0x28, 0x02, 0x00]); // i32.load nwritten
                        c.push(0xAD); // i64.extend_i32_u
                        c.push(0x05);
                        emit_i64_const(c, -1);
                        c.push(0x0B);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    Inst::PrintI64 { dst, val, fd } => {
                        // Format signed i64 right-to-left into scratch bytes 16..48.
                        emit_lget(c, vreg_loc(*val));
                        emit_lset(c, tmp_local);
                        emit_i32_const(c, 0);
                        emit_lset(c, mem_end_i32); // neg flag
                        emit_lget(c, tmp_local);
                        emit_i64_const(c, 0);
                        c.push(0x53); // i64.lt_s
                        c.extend_from_slice(&[0x04, 0x40]);
                        emit_i32_const(c, 1);
                        emit_lset(c, mem_end_i32);
                        emit_i64_const(c, 0);
                        emit_lget(c, tmp_local);
                        c.push(0x7D); // i64.sub
                        emit_lset(c, tmp_local);
                        c.push(0x0B);
                        emit_i32_const(c, 48);
                        emit_lset(c, tmp_i32);
                        c.extend_from_slice(&[0x03, 0x40]); // loop
                        emit_lget(c, tmp_i32);
                        emit_i32_const(c, 1);
                        c.push(0x6B); // i32.sub
                        emit_lset(c, tmp_i32);
                        emit_lget(c, tmp_i32);
                        emit_lget(c, tmp_local);
                        emit_i64_const(c, 10);
                        c.push(0x82); // i64.rem_u
                        emit_i64_const(c, 48);
                        c.push(0x7C); // i64.add
                        c.push(0xA7); // i32.wrap_i64
                        c.extend_from_slice(&[0x3A, 0x00, 0x00]); // i32.store8
                        emit_lget(c, tmp_local);
                        emit_i64_const(c, 10);
                        c.push(0x80); // i64.div_u
                        emit_lset(c, tmp_local);
                        emit_lget(c, tmp_local);
                        emit_i64_const(c, 0);
                        c.push(0x52); // i64.ne
                        c.extend_from_slice(&[0x0D, 0x00]); // br_if 0
                        c.push(0x0B); // end loop
                        emit_lget(c, mem_end_i32);
                        c.extend_from_slice(&[0x04, 0x40]); // if neg
                        emit_lget(c, tmp_i32);
                        emit_i32_const(c, 1);
                        c.push(0x6B);
                        emit_lset(c, tmp_i32);
                        emit_lget(c, tmp_i32);
                        emit_i32_const(c, 45); // '-'
                        c.extend_from_slice(&[0x3A, 0x00, 0x00]);
                        c.push(0x0B);
                        // iovec { buf: tmp_i32, len: 48 - tmp_i32 }
                        emit_i32_const(c, 0);
                        emit_lget(c, tmp_i32);
                        c.extend_from_slice(&[0x36, 0x02, 0x00]);
                        emit_i32_const(c, 4);
                        emit_i32_const(c, 48);
                        emit_lget(c, tmp_i32);
                        c.push(0x6B);
                        c.extend_from_slice(&[0x36, 0x02, 0x00]);
                        emit_i32_const(c, *fd);
                        emit_i32_const(c, 0);
                        emit_i32_const(c, 1);
                        emit_i32_const(c, 8);
                        c.extend_from_slice(&[0x10, 0x00]); // call fd_write
                        c.push(0x45);
                        c.extend_from_slice(&[0x04, VAL_I64]);
                        emit_i32_const(c, 8);
                        c.extend_from_slice(&[0x28, 0x02, 0x00]);
                        c.push(0xAD);
                        c.push(0x05);
                        emit_i64_const(c, -1);
                        c.push(0x0B);
                        emit_lset(c, vreg_loc(*dst));
                    }
                    other => {
                        diags.push(Diagnostic::new(
                            "Z3003",
                            format!(
                                "wasm32 MVP backend does not yet support IR instruction {:?}",
                                std::mem::discriminant(other)
                            ),
                            Span::new(0, 0),
                        ));
                    }
                }
            }

            // Terminator
            match &bb.term {
                Terminator::Ret(None) => {
                    emit_ret_epilogue(c);
                    c.push(0x0F); // return
                }
                Terminator::Ret(Some(v)) => {
                    emit_lget(c, vreg_loc(*v));
                    emit_lset(c, tmp_local);
                    emit_ret_epilogue(c);
                    emit_lget(c, tmp_local);
                    c.push(0x0F); // return
                }
                Terminator::Br(target) => {
                    if n_blocks > 1 {
                        let tidx = bb_map.get(target).copied().unwrap_or(0) as i32;
                        emit_i32_const(c, tidx);
                        emit_lset(c, pc_local);
                        c.push(0x0C); // br $dispatch
                        push_uleb(c, (n_blocks - 1 - bidx) as u64);
                    }
                }
                Terminator::CondBr {
                    cond,
                    then_bb,
                    else_bb,
                } => {
                    let tidx = bb_map.get(then_bb).copied().unwrap_or(0) as i32;
                    let eidx = bb_map.get(else_bb).copied().unwrap_or(0) as i32;
                    emit_lget(c, vreg_loc(*cond));
                    c.push(0xA7); // i32.wrap_i64
                    c.extend_from_slice(&[0x04, 0x40]); // if
                    emit_i32_const(c, tidx);
                    emit_lset(c, pc_local);
                    c.push(0x05); // else
                    emit_i32_const(c, eidx);
                    emit_lset(c, pc_local);
                    c.push(0x0B); // end
                    if n_blocks > 1 {
                        c.push(0x0C); // br $dispatch
                        push_uleb(c, (n_blocks - 1 - bidx) as u64);
                    }
                }
                Terminator::Trap(_) | Terminator::Unreachable => {
                    c.push(0x00); // unreachable
                }
                Terminator::Ret2(w0, w1) => {
                    emit_lget(c, vreg_loc(*w1));
                    emit_gset(c, GLOBAL_RET1);
                    emit_lget(c, vreg_loc(*w0));
                    emit_lset(c, tmp_local);
                    emit_ret_epilogue(c);
                    emit_lget(c, tmp_local);
                    c.push(0x0F); // return
                }
                Terminator::Ret3(w0, w1, w2) => {
                    emit_lget(c, vreg_loc(*w1));
                    emit_gset(c, GLOBAL_RET1);
                    emit_lget(c, vreg_loc(*w2));
                    emit_gset(c, GLOBAL_RET2);
                    emit_lget(c, vreg_loc(*w0));
                    emit_lset(c, tmp_local);
                    emit_ret_epilogue(c);
                    emit_lget(c, tmp_local);
                    c.push(0x0F); // return
                }
            }
        };

    if n_blocks == 1 {
        emit_block_body(&mut c, &f.blocks[0], 0, diags);
    } else if n_blocks > 1 {
        emit_i32_const(&mut c, 0);
        emit_lset(&mut c, pc_local);
        c.extend_from_slice(&[0x02, 0x40]); // block $exit
        c.extend_from_slice(&[0x03, 0x40]); // loop $dispatch
        for _ in 0..n_blocks {
            c.extend_from_slice(&[0x02, 0x40]); // block $b_k
        }
        emit_lget(&mut c, pc_local);
        c.push(0x0E); // br_table
        push_uleb(&mut c, n_blocks as u64);
        for k in 0..n_blocks {
            push_uleb(&mut c, k as u64);
        }
        push_uleb(&mut c, (n_blocks + 1) as u64); // default -> $exit
        for (i, bb) in f.blocks.iter().enumerate() {
            c.push(0x0B); // end $b_i
            emit_block_body(&mut c, bb, i, diags);
        }
        c.push(0x0B); // end $dispatch
        c.push(0x0B); // end $exit
    }
    if f.ret_ty != IrType::Void {
        c.push(0x00); // unreachable (every valid path returns)
    }
    c.push(0x0B); // end function

    // Local declaration header (3 groups: i64 slots+vregs, i32 pc+frame_base, i64 tmp).
    let n_i64_vars = n_slots + n_vregs;
    let mut locals = Vec::new();
    let mut groups: Vec<(u32, u8)> = Vec::new();
    if n_i64_vars > 0 {
        groups.push((n_i64_vars, VAL_I64));
    }
    groups.push((5, VAL_I32)); // pc_local, frame_base_local, tmp_i32, mem_end_i32, mem_tmp_i32
    groups.push((4, VAL_I64)); // tmp_local, tmp2_local, tmp3_local, tmp4_local
    push_uleb(&mut locals, groups.len() as u64);
    for (cnt, vt) in groups {
        push_uleb(&mut locals, cnt as u64);
        locals.push(vt);
    }

    let mut full = Vec::with_capacity(locals.len() + c.len());
    full.extend_from_slice(&locals);
    full.extend_from_slice(&c);
    full
}
