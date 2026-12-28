//! Exact Rust mirror of `include/uapi/linux/hi1910b_npu.h`.
//!
//! All structs are `#[repr(C)]` with C-compatible field types and layout. The
//! ioctl numbers are computed with the Linux asm-generic `_IOC` encoding used on
//! both x86_64 and aarch64.

#![allow(dead_code)] // Complete UAPI mirror; individual tools use a subset.

use core::mem::size_of;

pub const HI1910B_NPU_TEXT_OFFSET: u32 = 0;
pub const HI1910B_NPU_TEXT_SIZE: u32 = 4096;
pub const HI1910B_NPU_ARGS_OFFSET: u32 = 4096;
pub const HI1910B_NPU_ARGS_SIZE: u32 = 4096;
pub const HI1910B_NPU_DATA_OFFSET: u32 = 8192;
pub const HI1910B_NPU_DATA_SIZE: u32 = 57336;
pub const HI1910B_NPU_STACK_OFFSET: u32 = 65536;
pub const HI1910B_NPU_STACK_SIZE: u32 = 65536;
pub const HI1910B_NPU_MAX_BLOCKS: u32 = 1;
pub const HI1910B_NPU_MAX_RELOCS: u32 = 64;
pub const HI1910B_NPU_EXT_MAX_BUFFERS: u32 = 8;
pub const HI1910B_NPU_EXT_MAX_BYTES: u32 = 64 * 1024 * 1024;
pub const HI1910B_NPU_EXT_BUFFER_WRITE: u32 = 1;
pub const HI1910B_NPU_REGISTER_MAX_BUFFERS: u32 = 1024;
pub const HI1910B_NPU_MAX_INFLIGHT: u32 = 64;
pub const HI1910B_NPU_EXT_IOVA_SIZE: u32 = 256 * 1024 * 1024;
pub const HI1910B_NPU_GM_MAX_BYTES: u32 = HI1910B_NPU_EXT_MAX_BYTES;

pub const HI1910B_NPU_COMPLETION_WARNING: u32 = 0x1;

const IOC_NRBITS: usize = 8;
const IOC_TYPEBITS: usize = 8;
const IOC_SIZEBITS: usize = 14;
const IOC_NRSHIFT: usize = 0;
const IOC_TYPESHIFT: usize = IOC_NRSHIFT + IOC_NRBITS;
const IOC_SIZESHIFT: usize = IOC_TYPESHIFT + IOC_TYPEBITS;
const IOC_DIRSHIFT: usize = IOC_SIZESHIFT + IOC_SIZEBITS;
const IOC_WRITE: usize = 1;
const IOC_READ: usize = 2;

pub const fn ioc(dir: usize, ty: u8, nr: u8, size: usize) -> usize {
    (dir << IOC_DIRSHIFT) | ((ty as usize) << IOC_TYPESHIFT) | ((nr as usize) << IOC_NRSHIFT) | (size << IOC_SIZESHIFT)
}

pub const fn iow<T>(ty: u8, nr: u8) -> usize {
    ioc(IOC_WRITE, ty, nr, size_of::<T>())
}

pub const fn ior<T>(ty: u8, nr: u8) -> usize {
    ioc(IOC_READ, ty, nr, size_of::<T>())
}

pub const fn iowr<T>(ty: u8, nr: u8) -> usize {
    ioc(IOC_WRITE | IOC_READ, ty, nr, size_of::<T>())
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Hi1910bAdd64 {
    pub x: [i32; 64],
    pub y: [i32; 64],
    pub sum: [i32; 64],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuReloc {
    pub arg_offset: u32,
    pub data_offset: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuLaunch {
    pub code_ptr: u64,
    pub args_ptr: u64,
    pub relocs_ptr: u64,
    pub data_ptr: u64,
    pub result_ptr: u64,
    pub code_size: u32,
    pub args_size: u32,
    pub reloc_count: u32,
    pub data_size: u32,
    pub result_offset: u32,
    pub result_size: u32,
    pub entry_offset: u32,
    pub stack_size: u32,
    pub blocks: u32,
    pub flags: u32,
    pub cqe_status: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuExtBuffer {
    pub user_ptr: u64,
    pub size: u64,
    pub flags: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuExtReloc {
    pub arg_offset: u32,
    pub buffer_index: u32,
    pub buffer_offset: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuExtLaunch {
    pub code_ptr: u64,
    pub args_ptr: u64,
    pub buffers_ptr: u64,
    pub relocs_ptr: u64,
    pub code_size: u32,
    pub args_size: u32,
    pub buffer_count: u32,
    pub reloc_count: u32,
    pub entry_offset: u32,
    pub stack_size: u32,
    pub blocks: u32,
    pub flags: u32,
    pub cqe_status: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuRegBuf {
    pub user_ptr: u64,
    pub size: u64,
    pub flags: u32,
    pub handle: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuUnregBuf {
    pub handle: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuAllocGm {
    pub size: u64,
    pub flags: u32,
    pub handle: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuFreeGm {
    pub handle: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuRegReloc {
    pub arg_offset: u32,
    pub handle: u32,
    pub buffer_offset: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuRegLaunch {
    pub code_ptr: u64,
    pub args_ptr: u64,
    pub relocs_ptr: u64,
    pub code_size: u32,
    pub args_size: u32,
    pub reloc_count: u32,
    pub entry_offset: u32,
    pub stack_size: u32,
    pub blocks: u32,
    pub cqe_status: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuAsyncLaunch {
    pub code_ptr: u64,
    pub args_ptr: u64,
    pub relocs_ptr: u64,
    pub code_size: u32,
    pub args_size: u32,
    pub reloc_count: u32,
    pub entry_offset: u32,
    pub stack_size: u32,
    pub blocks: u32,
    pub flags: u32,
    pub reserved: u32,
    pub cookie: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuSubmit {
    pub code_handle: u32,
    pub entry_offset: u32,
    pub args_ptr: u64,
    pub relocs_ptr: u64,
    pub args_size: u32,
    pub reloc_count: u32,
    pub stack_size: u32,
    pub blocks: u32,
    pub flags: u32,
    pub reserved: u32,
    pub cookie: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuCompletion {
    pub cookie: u64,
    pub result: i32,
    pub cqe_status: u32,
    pub flags: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuInfo {
    pub total_ram_bytes: u64,
    pub max_mem_bytes: u64,
    pub pinned_bytes: u64,
    pub iova_base: u64,
    pub iova_end: u64,
    pub max_buffers: u32,
    pub max_inflight: u32,
    pub max_relocs: u32,
    pub max_blocks: u32,
    pub api_version: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuReset {
    pub flags: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NpuCtxInfo {
    pub sq_id: u32,
    pub cq_id: u32,
    pub pasid: u32,
    pub max_queues: u32,
    pub active_queues: u32,
    pub reserved: u32,
}

pub const HI1910B_NPU_REGISTER_BUFFER: usize = iowr::<NpuRegBuf>(b'N', 1);
pub const HI1910B_NPU_UNREGISTER_BUFFER: usize = iow::<NpuUnregBuf>(b'N', 2);
pub const HI1910B_NPU_ALLOC_GM: usize = iowr::<NpuAllocGm>(b'N', 3);
pub const HI1910B_NPU_FREE_GM: usize = iow::<NpuFreeGm>(b'N', 4);
pub const HI1910B_NPU_SUBMIT: usize = iowr::<NpuSubmit>(b'N', 5);
pub const HI1910B_NPU_GET_INFO: usize = ior::<NpuInfo>(b'N', 6);
pub const HI1910B_NPU_RESET: usize = iow::<NpuReset>(b'N', 7);
pub const HI1910B_NPU_GET_CTX_INFO: usize = ior::<NpuCtxInfo>(b'N', 8);

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, size_of, MaybeUninit};

    macro_rules! offset_of {
        ($ty:ty, $field:ident) => {{
            let uninit = MaybeUninit::<$ty>::uninit();
            let base = uninit.as_ptr();
            // SAFETY: only computing pointer offset within a repr(C) struct.
            let field = unsafe { core::ptr::addr_of!((*base).$field) };
            (field as usize) - (base as usize)
        }};
    }

    #[test]
    fn struct_sizes_and_alignments_match_c_abi() {
        assert_eq!(size_of::<Hi1910bAdd64>(), 768);
        assert_eq!(align_of::<Hi1910bAdd64>(), 4);

        assert_eq!(size_of::<NpuReloc>(), 8);
        assert_eq!(align_of::<NpuReloc>(), 4);

        assert_eq!(size_of::<NpuLaunch>(), 88);
        assert_eq!(align_of::<NpuLaunch>(), 8);

        assert_eq!(size_of::<NpuExtBuffer>(), 24);
        assert_eq!(align_of::<NpuExtBuffer>(), 8);

        assert_eq!(size_of::<NpuExtReloc>(), 16);
        assert_eq!(align_of::<NpuExtReloc>(), 8);

        assert_eq!(size_of::<NpuExtLaunch>(), 72);
        assert_eq!(align_of::<NpuExtLaunch>(), 8);

        assert_eq!(size_of::<NpuRegBuf>(), 24);
        assert_eq!(align_of::<NpuRegBuf>(), 8);

        assert_eq!(size_of::<NpuUnregBuf>(), 8);
        assert_eq!(align_of::<NpuUnregBuf>(), 4);

        assert_eq!(size_of::<NpuAllocGm>(), 16);
        assert_eq!(align_of::<NpuAllocGm>(), 8);

        assert_eq!(size_of::<NpuFreeGm>(), 8);
        assert_eq!(align_of::<NpuFreeGm>(), 4);

        assert_eq!(size_of::<NpuRegReloc>(), 16);
        assert_eq!(align_of::<NpuRegReloc>(), 8);

        assert_eq!(size_of::<NpuRegLaunch>(), 56);
        assert_eq!(align_of::<NpuRegLaunch>(), 8);

        assert_eq!(size_of::<NpuAsyncLaunch>(), 64);
        assert_eq!(align_of::<NpuAsyncLaunch>(), 8);

        assert_eq!(size_of::<NpuSubmit>(), 56);
        assert_eq!(align_of::<NpuSubmit>(), 8);

        assert_eq!(size_of::<NpuCompletion>(), 24);
        assert_eq!(align_of::<NpuCompletion>(), 8);

        assert_eq!(size_of::<NpuInfo>(), 64);
        assert_eq!(align_of::<NpuInfo>(), 8);

        assert_eq!(size_of::<NpuReset>(), 8);
        assert_eq!(align_of::<NpuReset>(), 4);

        assert_eq!(size_of::<NpuCtxInfo>(), 24);
        assert_eq!(align_of::<NpuCtxInfo>(), 4);
    }

    #[test]
    fn field_offsets_match_python_struct_layouts() {
        assert_eq!(offset_of!(NpuRegBuf, user_ptr), 0);
        assert_eq!(offset_of!(NpuRegBuf, size), 8);
        assert_eq!(offset_of!(NpuRegBuf, flags), 16);
        assert_eq!(offset_of!(NpuRegBuf, handle), 20);

        assert_eq!(offset_of!(NpuSubmit, code_handle), 0);
        assert_eq!(offset_of!(NpuSubmit, entry_offset), 4);
        assert_eq!(offset_of!(NpuSubmit, args_ptr), 8);
        assert_eq!(offset_of!(NpuSubmit, relocs_ptr), 16);
        assert_eq!(offset_of!(NpuSubmit, args_size), 24);
        assert_eq!(offset_of!(NpuSubmit, reloc_count), 28);
        assert_eq!(offset_of!(NpuSubmit, stack_size), 32);
        assert_eq!(offset_of!(NpuSubmit, blocks), 36);
        assert_eq!(offset_of!(NpuSubmit, flags), 40);
        assert_eq!(offset_of!(NpuSubmit, reserved), 44);
        assert_eq!(offset_of!(NpuSubmit, cookie), 48);

        assert_eq!(offset_of!(NpuCompletion, cookie), 0);
        assert_eq!(offset_of!(NpuCompletion, result), 8);
        assert_eq!(offset_of!(NpuCompletion, cqe_status), 12);
        assert_eq!(offset_of!(NpuCompletion, flags), 16);
        assert_eq!(offset_of!(NpuCompletion, reserved), 20);

        assert_eq!(offset_of!(NpuInfo, max_buffers), 40);
        assert_eq!(offset_of!(NpuInfo, max_inflight), 44);
        assert_eq!(offset_of!(NpuInfo, max_relocs), 48);
        assert_eq!(offset_of!(NpuInfo, max_blocks), 52);
        assert_eq!(offset_of!(NpuInfo, api_version), 56);

        assert_eq!(offset_of!(NpuRegReloc, arg_offset), 0);
        assert_eq!(offset_of!(NpuRegReloc, handle), 4);
        assert_eq!(offset_of!(NpuRegReloc, buffer_offset), 8);
    }

    #[test]
    fn ioctl_numbers_match_linux_uapi() {
        assert_eq!(HI1910B_NPU_REGISTER_BUFFER, 0xC0184E01);
        assert_eq!(HI1910B_NPU_UNREGISTER_BUFFER, 0x40084E02);
        assert_eq!(HI1910B_NPU_ALLOC_GM, 0xC0104E03);
        assert_eq!(HI1910B_NPU_FREE_GM, 0x40084E04);
        assert_eq!(HI1910B_NPU_SUBMIT, 0xC0384E05);
        assert_eq!(HI1910B_NPU_GET_INFO, 0x80404E06);
        assert_eq!(HI1910B_NPU_RESET, 0x40084E07);
        assert_eq!(HI1910B_NPU_GET_CTX_INFO, 0x80184E08);
    }
}
