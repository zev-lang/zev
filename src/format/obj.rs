//! Target-agnostic relocatable object file descriptor shared across
//! ELF64 (`elf_obj.rs`), Mach-O (`macho_obj.rs`), and COFF (`coff_obj.rs`) emitters.

pub struct ObjReloc {
    pub offset: u64,
    pub sym_name: String,
    pub r_type: u32,
    pub addend: i64,
    pub is_rodata: bool,
}

pub struct ObjInput {
    pub text: Vec<u8>,
    pub rodata: Vec<u8>,
    pub data: Vec<u8>,
    pub bss_size: u64,
    pub has_main: bool,
    pub main_offset: u64,
    pub export_syms: Vec<(String, u64)>,
    pub extern_syms: Vec<String>,
    pub relocs: Vec<ObjReloc>,
}
