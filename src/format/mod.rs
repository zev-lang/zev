pub(crate) mod coff_obj;
pub mod elf;
pub(crate) mod elf_obj;
pub(crate) mod macho;
pub(crate) mod macho_obj;
pub(crate) mod obj;
pub(crate) mod pe;

pub use elf::write_executable;

#[inline]
pub(super) fn write_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

#[inline]
pub(super) fn write_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

#[inline]
pub(super) fn write_u64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}
